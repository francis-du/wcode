use super::super::mcp_writer::{owner_binding, WriterRuntime};
use super::*;
use crate::reconcile::{
    ReconciliationClaimMode, ReconciliationClaimOwnership, ReconciliationExecution,
    ReconciliationRunStatus, ReconciliationTask, ReconciliationTaskKind,
};
use std::fs;

#[test]
fn legacy_duplicate_roots_read_one_durable_claim_and_keep_writer_owner() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::create_dir(project.join(".git")).unwrap();
    let workspaces = Workspaces::new([root.path(), project.as_path()], true, false).unwrap();
    let canonical_root = project.canonicalize().unwrap();
    let canonical_id = workspaces
        .roots()
        .into_iter()
        .find(|(_, path)| path == &canonical_root)
        .unwrap()
        .0;
    let alias_id = format!("{}/project", workspaces.default_id());
    workspaces
        .insert_legacy_duplicate_root_for_test(&canonical_id, &alias_id)
        .unwrap();
    let duplicate_count = || {
        workspaces
            .roots()
            .iter()
            .filter(|(_, path)| path == &canonical_root)
            .count()
    };
    assert_eq!(duplicate_count(), 2);

    let (_, workspace) = workspaces.select(Some(&canonical_id)).unwrap();
    let runtime = WriterRuntime::default();
    let plan_id = "RP-legacy-alias";
    let reservation = runtime
        .reserve(
            &workspaces,
            &canonical_id,
            &workspace,
            "owner-a",
            plan_id,
            "writer-a",
        )
        .unwrap();
    let run = ReconciliationTaskRun {
        task: ReconciliationTask {
            id: "RT-legacy-alias".into(),
            kind: ReconciliationTaskKind::Implementation,
            subject: "owned.rs".into(),
            description: "Exercise a legacy canonical-root alias.".into(),
            write_scopes: Vec::new(),
            depends_on: Vec::new(),
        },
        status: ReconciliationRunStatus::Claimed,
        claimed_by: Some("writer-a".into()),
        ownership: Some(ReconciliationClaimOwnership {
            mode: ReconciliationClaimMode::SharedWriter,
            owner_binding: Some(owner_binding("owner-a")),
        }),
        summary: None,
        artifact_digest: None,
    };
    let execution = ReconciliationExecution {
        plan_id: plan_id.into(),
        workspace: canonical_id.clone(),
        tasks: vec![run.clone()],
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    crate::reconciliation_execution_store::persist(&workspace, &execution).unwrap();
    runtime.finalize(&reservation, &run).unwrap().unwrap();

    let domain = workspace.mutation_domain_root().unwrap();
    let records = durable_writer_records(&workspaces, &domain).unwrap();
    assert_eq!(
        records.len(),
        1,
        "one canonical store contributes one claim"
    );
    assert_eq!(records[0].1, plan_id);
    assert_eq!(records[0].2.task.id, "RT-legacy-alias");
    let status = runtime.status(&workspaces, &workspace).unwrap();
    assert_eq!(status.active_writers, 1);
    assert!(!status.recovery_required);
    runtime
        .enforce_mutation(&workspaces, &workspace, "owner-a")
        .unwrap();
    workspace
        .create_file("owned.rs", "pub fn owned() {}\n")
        .unwrap();
    assert!(project.join("owned.rs").is_file());
    assert!(runtime
        .enforce_mutation(&workspaces, &workspace, "owner-b")
        .unwrap_err()
        .contains("writer_lease_mismatch"));
    // Recovery must tolerate the legacy entries, not quietly delete them to
    // make the consistency assertion pass.
    assert_eq!(duplicate_count(), 2);
}
