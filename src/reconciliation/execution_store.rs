use crate::evidence_store::workspace_state_directory;
use crate::reconcile::{
    ReconciliationClaimMode, ReconciliationExecution, ReconciliationPlan, ReconciliationRunStatus,
    ReconciliationTaskRun,
};
use crate::workspace::Workspace;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

const MAX_EXECUTION_SNAPSHOTS: usize = 1_024;
const MAX_EXECUTION_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EXECUTION_TRANSACTION_LOCKS: usize = 256;

fn transaction_locks() -> &'static Mutex<HashMap<PathBuf, Weak<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn transaction_lock(workspace: &Workspace, plan_id: &str) -> Result<Arc<Mutex<()>>> {
    validate_plan_id(plan_id)?;
    transaction_lock_at(execution_directory(workspace)?.join(format!(".transaction-{plan_id}")))
}

fn transaction_lock_at(key: PathBuf) -> Result<Arc<Mutex<()>>> {
    let mut locks = transaction_locks()
        .lock()
        .map_err(|_| anyhow::anyhow!("reconciliation execution transaction registry poisoned"))?;
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return Ok(lock);
    }
    locks.retain(|_, lock| lock.strong_count() > 0);
    if locks.len() >= MAX_EXECUTION_TRANSACTION_LOCKS {
        bail!("reconciliation execution transaction capacity exceeded");
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    Ok(lock)
}

pub(crate) fn update_existing<T>(
    workspace: &Workspace,
    plan_id: &str,
    mutate: impl FnOnce(&mut ReconciliationExecution) -> Result<T>,
) -> Result<T> {
    let lock = transaction_lock(workspace, plan_id)?;
    let _guard = lock
        .lock()
        .map_err(|_| anyhow::anyhow!("reconciliation execution transaction lock poisoned"))?;
    let mut execution = load(workspace, plan_id)?
        .ok_or_else(|| anyhow::anyhow!("reconciliation execution state does not exist"))?;
    let result = mutate(&mut execution)?;
    persist(workspace, &execution)?;
    Ok(result)
}

pub(crate) fn update_or_insert<T>(
    workspace: &Workspace,
    plan: &ReconciliationPlan,
    mutate: impl FnOnce(&mut ReconciliationExecution) -> Result<T>,
) -> Result<T> {
    let lock = transaction_lock(workspace, &plan.id)?;
    let _guard = lock
        .lock()
        .map_err(|_| anyhow::anyhow!("reconciliation execution transaction lock poisoned"))?;
    let mut execution = match load(workspace, &plan.id)? {
        Some(execution) => execution,
        None => ReconciliationExecution::from_plan(plan)?,
    };
    let result = mutate(&mut execution)?;
    persist(workspace, &execution)?;
    Ok(result)
}

pub(crate) fn persist(workspace: &Workspace, execution: &ReconciliationExecution) -> Result<()> {
    execution.validate()?;
    let bytes = serde_json::to_vec(execution).context("cannot encode reconciliation execution")?;
    if bytes.len() as u64 > MAX_EXECUTION_BYTES {
        bail!("reconciliation execution exceeds the persistent store size bound");
    }
    let directory = execution_directory(workspace)?;
    fs::create_dir_all(&directory).with_context(|| {
        format!(
            "cannot create reconciliation execution store {}",
            directory.display()
        )
    })?;
    // Different plan transactions share one admission/publication/pruning lock.
    // Plan locks are always acquired first; this path never acquires a plan lock.
    let lock = transaction_lock_at(directory.clone())?;
    let _guard = lock
        .lock()
        .map_err(|_| anyhow::anyhow!("reconciliation execution store lock poisoned"))?;
    let digest = digest_bytes(&bytes);
    let path = directory.join(format!(
        "{:020}-{}-{}.json",
        execution.updated_at_ms,
        execution.plan_id,
        &digest[..16]
    ));
    if path.exists() {
        return Ok(());
    }
    let paths = execution_paths(&directory)?;
    let victims = retention_victims(workspace, &paths, &execution.plan_id)?;
    let temporary = directory.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = (|| -> Result<()> {
        let mut file = options
            .open(&temporary)
            .context("cannot create reconciliation execution temporary snapshot")?;
        file.write_all(&bytes)
            .context("cannot write reconciliation execution snapshot")?;
        file.sync_all()
            .context("cannot sync reconciliation execution snapshot")?;
        // A reader can only observe the fully written immutable JSON file.
        fs::hard_link(&temporary, &path)
            .context("cannot publish reconciliation execution snapshot")?;
        Ok(())
    })();
    let cleanup = fs::remove_file(&temporary);
    written?;
    if let Err(error) = cleanup {
        let _ = fs::remove_file(&path);
        return Err(error).context("cannot remove reconciliation execution temporary snapshot");
    }
    for victim in victims {
        if let Err(error) = fs::remove_file(&victim) {
            // Incoming-plan predecessors are removed last, oldest first. Until
            // all removals succeed its previous latest state remains available.
            let rollback = fs::remove_file(&path);
            return Err(error).with_context(|| {
                format!(
                    "cannot prune reconciliation execution snapshot {}; publication rollback: {:?}",
                    victim.display(),
                    rollback.err()
                )
            });
        }
    }
    Ok(())
}

pub(crate) fn load(
    workspace: &Workspace,
    plan_id: &str,
) -> Result<Option<ReconciliationExecution>> {
    validate_plan_id(plan_id)?;
    let directory = execution_directory(workspace)?;
    if !directory.exists() {
        return Ok(None);
    }
    for path in execution_paths(&directory)?.into_iter().rev() {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if execution_snapshot_plan_id(name) != Some(plan_id) {
            continue;
        }
        if let Some(execution) = read_execution(&path)? {
            if execution.plan_id == plan_id {
                return Ok(Some(execution));
            }
        }
    }
    Ok(None)
}

pub(crate) fn load_many(
    workspace: &Workspace,
    plan_ids: &[String],
) -> Result<BTreeMap<String, ReconciliationExecution>> {
    let mut remaining = BTreeSet::new();
    for plan_id in plan_ids {
        validate_plan_id(plan_id)?;
        remaining.insert(plan_id.clone());
    }
    if remaining.is_empty() {
        return Ok(BTreeMap::new());
    }
    let directory = execution_directory(workspace)?;
    if !directory.exists() {
        return Ok(BTreeMap::new());
    }
    let mut found = BTreeMap::new();
    for path in execution_paths(&directory)?.into_iter().rev() {
        if remaining.is_empty() {
            break;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(plan_id) = execution_snapshot_plan_id(name) else {
            continue;
        };
        if !remaining.contains(plan_id) {
            continue;
        }
        let Some(execution) = read_execution(&path)? else {
            continue;
        };
        if remaining.remove(&execution.plan_id) {
            found.insert(execution.plan_id.clone(), execution);
        }
    }
    Ok(found)
}

pub(crate) fn claimed_writer_records(
    workspace: &Workspace,
) -> Result<Vec<(String, ReconciliationTaskRun)>> {
    let directory = execution_directory(workspace)?;
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut seen_plans = BTreeSet::new();
    let mut claimed = Vec::new();
    for path in execution_paths(&directory)?.into_iter().rev() {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(plan_id) = execution_snapshot_plan_id(name) else {
            continue;
        };
        if seen_plans.contains(plan_id) {
            continue;
        }
        let Some(execution) = read_execution(&path)? else {
            continue;
        };
        seen_plans.insert(execution.plan_id.clone());
        for run in execution.tasks.into_iter().filter(|run| {
            run.status == ReconciliationRunStatus::Claimed
                && run.ownership.as_ref().is_some_and(|ownership| {
                    ownership.mode == ReconciliationClaimMode::SharedWriter
                })
        }) {
            claimed.push((execution.plan_id.clone(), run));
        }
    }
    Ok(claimed)
}

pub(crate) fn capabilities() -> serde_json::Value {
    serde_json::json!({
        "persistent": true,
        "format": "immutable-execution-snapshots",
        "scope": "per-workspace",
        "max_snapshots": MAX_EXECUTION_SNAPSHOTS,
        "max_snapshot_bytes": MAX_EXECUTION_BYTES
    })
}

fn validate_plan_id(plan_id: &str) -> Result<()> {
    if plan_id.trim().is_empty()
        || plan_id.len() > 160
        || plan_id.contains('/')
        || plan_id.contains('\\')
    {
        bail!("reconciliation plan id is invalid");
    }
    Ok(())
}

fn execution_snapshot_plan_id(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".json")?;
    let (_, rest) = stem.split_once('-')?;
    let (plan_id, digest) = rest.rsplit_once('-')?;
    (!plan_id.is_empty() && !digest.is_empty()).then_some(plan_id)
}

fn execution_directory(workspace: &Workspace) -> Result<PathBuf> {
    Ok(workspace_state_directory(workspace)?.join("reconciliation-execution"))
}

fn execution_paths(directory: &Path) -> Result<Vec<PathBuf>> {
    let metadata = fs::symlink_metadata(directory).with_context(|| {
        format!(
            "cannot inspect reconciliation execution store {}",
            directory.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("reconciliation execution store path is not a regular directory");
    }
    let mut paths = fs::read_dir(directory)
        .with_context(|| {
            format!(
                "cannot list reconciliation execution store {}",
                directory.display()
            )
        })?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            name.ends_with(".json").then(|| entry.path())
        })
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

fn read_execution(path: &Path) -> Result<Option<ReconciliationExecution>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return Ok(None),
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > MAX_EXECUTION_BYTES
    {
        return Ok(None);
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(None),
    };
    let execution: ReconciliationExecution = match serde_json::from_slice(&bytes) {
        Ok(execution) => execution,
        Err(_) => return Ok(None),
    };
    if execution.validate().is_err() {
        return Ok(None);
    }
    Ok(Some(execution))
}

fn retention_victims(
    workspace: &Workspace,
    paths: &[PathBuf],
    incoming_plan_id: &str,
) -> Result<Vec<PathBuf>> {
    let excess = paths
        .len()
        .saturating_add(1)
        .saturating_sub(MAX_EXECUTION_SNAPSHOTS);
    if excess == 0 {
        return Ok(Vec::new());
    }
    let mut groups: BTreeMap<&str, Vec<&PathBuf>> = BTreeMap::new();
    let mut candidates = BTreeSet::new();
    for path in paths {
        match path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(execution_snapshot_plan_id)
        {
            Some(plan_id) => groups.entry(plan_id).or_default().push(path),
            None => {
                candidates.insert(path.clone());
            }
        }
    }
    let updating = groups.contains_key(incoming_plan_id);
    // Reclaim superseded versions first. Only duplicate groups need decoding;
    // updating a full store normally reads no other plan's execution at all.
    for (plan_id, snapshots) in &groups {
        if *plan_id == incoming_plan_id {
            candidates.extend(snapshots.iter().map(|path| (*path).clone()));
        } else if snapshots.len() > 1 {
            let mut latest_valid = None;
            for path in snapshots.iter().rev() {
                if read_execution(path)?.is_some_and(|execution| execution.plan_id == *plan_id) {
                    latest_valid = Some(*path);
                    break;
                }
            }
            candidates.extend(
                snapshots
                    .iter()
                    .filter(|path| Some(**path) != latest_valid)
                    .map(|path| (*path).clone()),
            );
        }
    }
    if candidates.len() < excess {
        let mut referenced = crate::reconciliation_store::retained_plan_ids(workspace)?;
        let current = crate::execution::stored_status(workspace)?;
        if let Some(plan_id) = current
            .pointer("/checkpoint/reconciliation_plan_id")
            .and_then(|id| id.as_str())
        {
            referenced.insert(plan_id.to_owned());
        }
        for path in paths {
            if candidates.contains(path) {
                continue;
            }
            let Some(plan_id) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(execution_snapshot_plan_id)
            else {
                continue;
            };
            if referenced.contains(plan_id) {
                continue;
            }
            if read_execution(path)?.is_some_and(|execution| {
                execution.plan_id == plan_id
                    && execution
                        .tasks
                        .iter()
                        .all(|run| run.status == ReconciliationRunStatus::Completed)
            }) {
                candidates.insert(path.clone());
                if candidates.len() >= excess {
                    break;
                }
            }
        }
    }
    if candidates.len() < excess && !updating {
        bail!("reconciliation execution snapshot capacity reached; finish or release retained plans before starting another");
    }
    // Legacy stores may already contain >1024 unfinished/referenced plans.
    // Preserve those states and allow existing work to advance, without growth.
    let mut victims = candidates.into_iter().take(excess).collect::<Vec<_>>();
    victims.sort_by_key(|path| {
        (
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(execution_snapshot_plan_id)
                == Some(incoming_plan_id),
            path.clone(),
        )
    });
    Ok(victims)
}

fn digest_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
#[path = "../../tests/unit/reconciliation/execution.rs"]
mod tests;
