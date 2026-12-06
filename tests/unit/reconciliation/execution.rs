use super::*;
use crate::reconcile::{
    ReconciliationExecution, ReconciliationPlan, ReconciliationTask, ReconciliationTaskKind,
};
use crate::risk::RiskLevel;
use crate::verification::VerificationPlan;

#[test]
fn execution_state_survives_a_fresh_load() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let plan = ReconciliationPlan {
        id: "RP-exec".into(),
        workspace: "demo".into(),
        risk_level: RiskLevel::Low,
        design_changes: vec![],
        drift_ids: vec![],
        impacted_components: vec![],
        impacted_symbols: vec![],
        impacted_tests: vec![],
        impacted_acceptance: vec![],
        implementation_tasks: vec![ReconciliationTask {
            id: "RT-1".into(),
            kind: ReconciliationTaskKind::Implementation,
            subject: "component:a".into(),
            description: "Implement change.".into(),
            write_scopes: vec![],
            depends_on: vec![],
        }],
        change_intents: vec![],
        worklist_item_ids: Vec::new(),
        verification_plan: VerificationPlan {
            id: "VP-exec".into(),
            workspace: "demo".into(),
            subject: "change:fixture".into(),
            revision: None,
            risk_level: RiskLevel::Low,
            policy: "risk-adaptive/v1/low".into(),
            deterministic_level: "quick".into(),
            required_checks: None,
            deterministic_checks: vec![],
            reviewer_roles: vec![],
            require_property: false,
            require_mutation: false,
            require_fuzz: false,
            require_human_approval: false,
            stage_targets: vec![],
            automation_gaps: vec![],
            job_ids: vec![],
        },
    };
    let execution = ReconciliationExecution::from_plan(&plan).unwrap();
    persist(&workspace, &execution).unwrap();
    assert_eq!(
        load(&workspace, &plan.id).unwrap().unwrap().plan_id,
        plan.id
    );
}

#[test]
fn batch_load_uses_one_exact_latest_snapshot_per_plan() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let plan = ReconciliationPlan {
        id: "RP-exec".into(),
        workspace: "demo".into(),
        risk_level: RiskLevel::Low,
        design_changes: vec![],
        drift_ids: vec![],
        impacted_components: vec![],
        impacted_symbols: vec![],
        impacted_tests: vec![],
        impacted_acceptance: vec![],
        implementation_tasks: vec![ReconciliationTask {
            id: "RT-1".into(),
            kind: ReconciliationTaskKind::Implementation,
            subject: "component:a".into(),
            description: "Implement change.".into(),
            write_scopes: vec![],
            depends_on: vec![],
        }],
        change_intents: vec![],
        worklist_item_ids: Vec::new(),
        verification_plan: VerificationPlan {
            id: "VP-exec".into(),
            workspace: "demo".into(),
            subject: "change:fixture".into(),
            revision: None,
            risk_level: RiskLevel::Low,
            policy: "risk-adaptive/v1/low".into(),
            deterministic_level: "quick".into(),
            required_checks: None,
            deterministic_checks: vec![],
            reviewer_roles: vec![],
            require_property: false,
            require_mutation: false,
            require_fuzz: false,
            require_human_approval: false,
            stage_targets: vec![],
            automation_gaps: vec![],
            job_ids: vec![],
        },
    };
    let first = ReconciliationExecution::from_plan(&plan).unwrap();
    persist(&workspace, &first).unwrap();
    let mut newer = first.clone();
    newer.updated_at_ms = newer.updated_at_ms.saturating_add(1);
    persist(&workspace, &newer).unwrap();

    let mut overlapping = plan.clone();
    overlapping.id = "RP-exec-long".into();
    overlapping.verification_plan.id = "VP-exec-long".into();
    let overlapping_execution = ReconciliationExecution::from_plan(&overlapping).unwrap();
    persist(&workspace, &overlapping_execution).unwrap();

    let ids = vec![plan.id.clone(), overlapping.id.clone()];
    let loaded = load_many(&workspace, &ids).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[&plan.id].updated_at_ms, newer.updated_at_ms);
    assert_eq!(loaded[&overlapping.id].plan_id, overlapping.id);
}

#[test]
fn concurrent_scoped_claim_transactions_preserve_both_writers_and_monotonic_revision() {
    use crate::reconcile::ReconciliationRunStatus;
    use std::sync::{Arc, Barrier};
    use std::thread;

    let dir = tempfile::tempdir().unwrap();
    let workspace = Arc::new(Workspace::new(dir.path(), false, false).unwrap());
    let plan = ReconciliationPlan {
        id: "RP-concurrent-writers".into(),
        workspace: "demo".into(),
        risk_level: RiskLevel::Low,
        design_changes: vec![],
        drift_ids: vec![],
        impacted_components: vec![],
        impacted_symbols: vec![],
        impacted_tests: vec![],
        impacted_acceptance: vec![],
        implementation_tasks: vec![
            ReconciliationTask {
                id: "RT-src".into(),
                kind: ReconciliationTaskKind::Implementation,
                subject: "src".into(),
                description: "Edit source lane.".into(),
                write_scopes: vec!["src".into()],
                depends_on: vec![],
            },
            ReconciliationTask {
                id: "RT-tests".into(),
                kind: ReconciliationTaskKind::Implementation,
                subject: "tests".into(),
                description: "Edit test lane.".into(),
                write_scopes: vec!["tests".into()],
                depends_on: vec![],
            },
        ],
        change_intents: vec![],
        worklist_item_ids: Vec::new(),
        verification_plan: VerificationPlan {
            id: "VP-concurrent-writers".into(),
            workspace: "demo".into(),
            subject: "change:concurrent-writers".into(),
            revision: None,
            risk_level: RiskLevel::Low,
            policy: "risk-adaptive/v1/low".into(),
            deterministic_level: "quick".into(),
            required_checks: None,
            deterministic_checks: vec![],
            reviewer_roles: vec![],
            require_property: false,
            require_mutation: false,
            require_fuzz: false,
            require_human_approval: false,
            stage_targets: vec![],
            automation_gaps: vec![],
            job_ids: vec![],
        },
    };
    let initial = ReconciliationExecution::from_plan(&plan).unwrap();
    let initial_revision = initial.updated_at_ms;
    persist(&workspace, &initial).unwrap();

    let barrier = Arc::new(Barrier::new(3));
    let mut joins = Vec::new();
    for (task_id, executor) in [("RT-src", "writer-src"), ("RT-tests", "writer-tests")] {
        let workspace = workspace.clone();
        let barrier = barrier.clone();
        let plan_id = plan.id.clone();
        joins.push(thread::spawn(move || {
            barrier.wait();
            update_existing(&workspace, &plan_id, |execution| {
                Ok(execution.claim_task(
                    executor,
                    &[ReconciliationTaskKind::Implementation],
                    Some(task_id),
                )?)
            })
            .unwrap();
        }));
    }
    barrier.wait();
    for join in joins {
        join.join().unwrap();
    }

    let loaded = load(&workspace, &plan.id).unwrap().unwrap();
    assert!(loaded.updated_at_ms >= initial_revision.saturating_add(2));
    for (task_id, executor) in [("RT-src", "writer-src"), ("RT-tests", "writer-tests")] {
        let run = loaded
            .tasks
            .iter()
            .find(|run| run.task.id == task_id)
            .unwrap();
        assert_eq!(run.status, ReconciliationRunStatus::Claimed);
        assert_eq!(run.claimed_by.as_deref(), Some(executor));
    }
}

#[test]
fn prune_keeps_the_newest_snapshot_of_every_plan() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let plan = prune_plan("RP-prune");
    let lone = prune_plan("RP-prune-lone");
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    // The lone plan's only snapshot is the oldest in the store, so an unscoped
    // prune deletes it and the next update recreates it with every task Pending.
    write_snapshot(&directory, &lone, 1);
    for timestamp in 2..=MAX_EXECUTION_SNAPSHOTS as u64 + 1 {
        write_snapshot(&directory, &plan, timestamp);
    }
    persist(
        &workspace,
        &ReconciliationExecution::from_plan(&plan).unwrap(),
    )
    .unwrap();
    let paths = execution_paths(&directory).unwrap();
    assert!(
        paths.len() <= MAX_EXECUTION_SNAPSHOTS,
        "the store bound must hold"
    );
    assert!(
        load(&workspace, &lone.id).unwrap().is_some(),
        "the newest snapshot of a plan must survive pruning"
    );
}

#[test]
fn distinct_unfinished_plans_reject_the_1025th_without_losing_progress() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    for index in 0..MAX_EXECUTION_SNAPSHOTS {
        let plan = prune_plan(&format!("RP-capacity-{index:04}"));
        persist(
            &workspace,
            &ReconciliationExecution::from_plan(&plan).unwrap(),
        )
        .unwrap();
    }
    let extra = prune_plan("RP-capacity-extra");
    let error = persist(
        &workspace,
        &ReconciliationExecution::from_plan(&extra).unwrap(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("snapshot capacity reached"));
    assert!(load(&workspace, &extra.id).unwrap().is_none());
    let directory = execution_directory(&workspace).unwrap();
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS
    );
    assert_eq!(
        std::fs::read_dir(&directory).unwrap().count(),
        MAX_EXECUTION_SNAPSHOTS
    );
    update_existing(&workspace, "RP-capacity-0000", |execution| {
        execution.claim("continuing-worker", &[])?;
        Ok(())
    })
    .unwrap();
    let resumed = load(&workspace, "RP-capacity-0000").unwrap().unwrap();
    assert_eq!(resumed.tasks[0].status, ReconciliationRunStatus::Claimed);
    assert_eq!(
        resumed.tasks[0].claimed_by.as_deref(),
        Some("continuing-worker")
    );
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS
    );
}

#[test]
fn completed_orphans_are_reclaimed_but_retained_plans_keep_their_result() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    for index in 0..MAX_EXECUTION_SNAPSHOTS {
        let plan = prune_plan(&format!("RP-complete-{index:04}"));
        let mut execution = ReconciliationExecution::from_plan(&plan).unwrap();
        execution.tasks[0].status = ReconciliationRunStatus::Completed;
        execution.tasks[0].summary = Some("finished".into());
        write_execution_snapshot(&directory, &execution, index as u64 + 1);
        if index == 0 {
            crate::reconciliation_store::persist(&workspace, &plan).unwrap();
        }
    }
    let extra = prune_plan("RP-complete-new");
    persist(
        &workspace,
        &ReconciliationExecution::from_plan(&extra).unwrap(),
    )
    .unwrap();
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS
    );
    assert_eq!(
        load(&workspace, "RP-complete-0000").unwrap().unwrap().tasks[0].status,
        ReconciliationRunStatus::Completed
    );
    assert!(load(&workspace, "RP-complete-0001").unwrap().is_none());
    assert!(load(&workspace, &extra.id).unwrap().is_some());
}

#[test]
fn concurrent_new_plans_share_the_last_capacity_slot() {
    use std::sync::Barrier;
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    for index in 0..MAX_EXECUTION_SNAPSHOTS - 1 {
        write_snapshot(
            &directory,
            &prune_plan(&format!("RP-race-{index:04}")),
            index as u64 + 1,
        );
    }
    let barrier = Arc::new(Barrier::new(3));
    let workers = (0..2)
        .map(|index| {
            let workspace = workspace.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let plan = prune_plan(&format!("RP-race-new-{index}"));
                barrier.wait();
                persist(
                    &workspace,
                    &ReconciliationExecution::from_plan(&plan).unwrap(),
                )
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let results = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS
    );
}

#[test]
fn a_corrupt_newest_version_does_not_evict_the_last_valid_progress() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    let plan = prune_plan("RP-corrupt");
    let mut execution = ReconciliationExecution::from_plan(&plan).unwrap();
    execution.claim("worker", &[]).unwrap();
    write_execution_snapshot(&directory, &execution, 1);
    std::fs::write(
        directory.join("00000000000000000002-RP-corrupt-bad.json"),
        b"{",
    )
    .unwrap();
    for index in 0..MAX_EXECUTION_SNAPSHOTS - 2 {
        write_snapshot(
            &directory,
            &prune_plan(&format!("RP-other-{index:04}")),
            index as u64 + 3,
        );
    }
    persist(
        &workspace,
        &ReconciliationExecution::from_plan(&prune_plan("RP-new")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        load(&workspace, &plan.id).unwrap().unwrap().tasks[0].status,
        ReconciliationRunStatus::Claimed
    );
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS
    );
}

#[test]
fn an_existing_over_capacity_store_can_finish_work_without_growing() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    for index in 0..=MAX_EXECUTION_SNAPSHOTS {
        write_snapshot(
            &directory,
            &prune_plan(&format!("RP-legacy-{index:04}")),
            index as u64 + 1,
        );
    }
    update_existing(&workspace, "RP-legacy-0000", |execution| {
        execution.claim("recovering-worker", &[])?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS + 1
    );
    assert_eq!(
        load(&workspace, "RP-legacy-0000").unwrap().unwrap().tasks[0].status,
        ReconciliationRunStatus::Claimed
    );
    let extra = ReconciliationExecution::from_plan(&prune_plan("RP-legacy-extra")).unwrap();
    assert!(persist(&workspace, &extra)
        .unwrap_err()
        .to_string()
        .contains("snapshot capacity"));
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS + 1
    );
}

#[test]
fn current_execution_reference_survives_after_its_plan_file_is_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let harness = crate::harness::ToolHarness::new(1).unwrap();
    let mut plan = prune_plan("RP-pinned");
    plan.verification_plan.revision = Some(harness.current_revision(&workspace).unwrap());
    crate::reconciliation_store::persist(&workspace, &plan).unwrap();
    crate::worklist::update(
        &workspace,
        crate::worklist::WorklistUpdate {
            expected_revision: 0,
            goal: Some("retain current progress".into()),
            restart: false,
            items: vec![crate::worklist::WorkItemPatch {
                id: "active".into(),
                title: Some("finish current plan".into()),
                status: Some(crate::worklist::WorkItemStatus::InProgress),
                write_paths: None,
                depends_on: None,
                note: None,
            }],
        },
    )
    .unwrap();
    let status = crate::execution::refresh(&harness, "demo", &workspace, false).unwrap();
    assert_eq!(status["checkpoint"]["reconciliation_plan_id"], "RP-pinned");
    std::fs::remove_dir_all(
        workspace_state_directory(&workspace)
            .unwrap()
            .join("reconciliation"),
    )
    .unwrap();
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    for index in 0..MAX_EXECUTION_SNAPSHOTS {
        let plan = if index == 0 {
            plan.clone()
        } else {
            prune_plan(&format!("RP-orphan-{index:04}"))
        };
        let mut execution = ReconciliationExecution::from_plan(&plan).unwrap();
        execution.tasks[0].status = ReconciliationRunStatus::Completed;
        write_execution_snapshot(&directory, &execution, index as u64 + 1);
    }
    persist(
        &workspace,
        &ReconciliationExecution::from_plan(&prune_plan("RP-next")).unwrap(),
    )
    .unwrap();
    assert!(load(&workspace, "RP-pinned").unwrap().is_some());
    assert!(load(&workspace, "RP-orphan-0001").unwrap().is_none());
    assert_eq!(
        execution_paths(&directory).unwrap().len(),
        MAX_EXECUTION_SNAPSHOTS
    );
}

#[test]
fn failed_pruning_rolls_back_publication_without_a_partial_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let directory = execution_directory(&workspace).unwrap();
    std::fs::create_dir_all(directory.join("00000000000000000000-invalid.json")).unwrap();
    for index in 0..MAX_EXECUTION_SNAPSHOTS - 1 {
        write_snapshot(
            &directory,
            &prune_plan(&format!("RP-existing-{index:04}")),
            index as u64 + 1,
        );
    }
    let new_plan = prune_plan("RP-failed-publication");
    let result = persist(
        &workspace,
        &ReconciliationExecution::from_plan(&new_plan).unwrap(),
    );
    assert!(result.unwrap_err().to_string().contains("cannot prune"));
    assert!(load(&workspace, &new_plan.id).unwrap().is_none());
    assert_eq!(
        std::fs::read_dir(&directory).unwrap().count(),
        MAX_EXECUTION_SNAPSHOTS
    );
}

fn prune_plan(id: &str) -> ReconciliationPlan {
    ReconciliationPlan {
        id: id.into(),
        workspace: "demo".into(),
        risk_level: RiskLevel::Low,
        design_changes: vec![],
        drift_ids: vec![],
        impacted_components: vec![],
        impacted_symbols: vec![],
        impacted_tests: vec![],
        impacted_acceptance: vec![],
        implementation_tasks: vec![ReconciliationTask {
            id: format!("RT-{id}"),
            kind: ReconciliationTaskKind::Implementation,
            subject: "component:a".into(),
            description: "Implement change.".into(),
            write_scopes: vec![],
            depends_on: vec![],
        }],
        change_intents: vec![],
        worklist_item_ids: Vec::new(),
        verification_plan: VerificationPlan {
            id: format!("VP-{id}"),
            workspace: "demo".into(),
            subject: "change:fixture".into(),
            revision: None,
            risk_level: RiskLevel::Low,
            policy: "risk-adaptive/v1/low".into(),
            deterministic_level: "quick".into(),
            required_checks: None,
            deterministic_checks: vec![],
            reviewer_roles: vec![],
            require_property: false,
            require_mutation: false,
            require_fuzz: false,
            require_human_approval: false,
            stage_targets: vec![],
            automation_gaps: vec![],
            job_ids: vec![],
        },
    }
}

fn write_snapshot(directory: &std::path::Path, plan: &ReconciliationPlan, timestamp: u64) {
    let execution = ReconciliationExecution::from_plan(plan).unwrap();
    write_execution_snapshot(directory, &execution, timestamp);
}

fn write_execution_snapshot(
    directory: &std::path::Path,
    execution: &ReconciliationExecution,
    timestamp: u64,
) {
    let bytes = serde_json::to_vec(execution).unwrap();
    let digest = digest_bytes(&bytes);
    let path = directory.join(format!(
        "{:020}-{}-{}.json",
        timestamp,
        execution.plan_id,
        &digest[..16]
    ));
    std::fs::write(path, bytes).unwrap();
}
