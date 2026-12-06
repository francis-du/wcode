use super::mcp_writer::ActiveWriterLease;
use crate::reconcile::ReconciliationTaskRun;
use crate::workspace::Workspaces;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub(super) fn writer_consistency_counts(
    workspaces: &Workspaces,
    domain: &Path,
    active: &[ActiveWriterLease],
) -> Result<(usize, usize), String> {
    let durable = durable_writer_records(workspaces, domain)?;
    let active_roots = active
        .iter()
        .map(|lease| {
            workspaces
                .select(Some(&lease.workspace))
                .ok()
                .map(|(_, workspace)| workspace.root().to_path_buf())
        })
        .collect::<Vec<_>>();
    let orphaned = durable
        .iter()
        .filter(|(workspace_root, plan_id, run)| {
            !active.iter().zip(&active_roots).any(|(lease, root)| {
                lease_matches_run(lease, root.as_deref(), workspace_root, plan_id, run)
            })
        })
        .count();
    let stale = active
        .iter()
        .zip(&active_roots)
        .filter(|(lease, root)| {
            lease.task_id.is_some()
                && lease.durable_owner_bound
                && !durable.iter().any(|(workspace_root, plan_id, run)| {
                    lease_matches_run(lease, root.as_deref(), workspace_root, plan_id, run)
                })
        })
        .count();
    Ok((orphaned, stale))
}

fn durable_writer_records(
    workspaces: &Workspaces,
    domain: &Path,
) -> Result<Vec<(PathBuf, String, ReconciliationTaskRun)>, String> {
    let mut durable = Vec::new();
    let mut seen_roots = HashSet::new();
    for (workspace_id, _) in workspaces.roots() {
        let (_, workspace) = workspaces
            .select(Some(&workspace_id))
            .map_err(|error| error.to_string())?;
        if workspace
            .mutation_domain_root()
            .map_err(|error| error.to_string())?
            != domain
        {
            continue;
        }
        // Aliases share one durable store. Distinct workspace roots stay
        // distinct even when they belong to the same Git mutation domain.
        if !seen_roots.insert(workspace.root().to_path_buf()) {
            continue;
        }
        for (plan_id, run) in
            crate::reconciliation_execution_store::claimed_writer_records(&workspace)
                .map_err(|error| error.to_string())?
        {
            durable.push((workspace.root().to_path_buf(), plan_id, run));
        }
    }
    Ok(durable)
}

fn lease_matches_run(
    lease: &ActiveWriterLease,
    lease_root: Option<&Path>,
    workspace_root: &Path,
    plan_id: &str,
    run: &ReconciliationTaskRun,
) -> bool {
    let durable_owner = run
        .ownership
        .as_ref()
        .and_then(|ownership| ownership.owner_binding.as_deref());
    lease_root == Some(workspace_root)
        && lease.plan_id == plan_id
        && lease.task_id.as_deref() == Some(run.task.id.as_str())
        && lease.executor == run.claimed_by.as_deref().unwrap_or_default()
        && durable_owner.is_none_or(|binding| lease.owner_binding == binding)
}

#[cfg(test)]
#[path = "../../../tests/unit/integrations/mcp/writer_recovery.rs"]
mod tests;
