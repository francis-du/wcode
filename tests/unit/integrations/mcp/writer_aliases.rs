use super::*;

fn bound_execution(
    workspace_id: &str,
) -> (
    ReconciliationPlan,
    ReconciliationExecution,
    ReconciliationTaskRun,
) {
    let plan = writer_plan(workspace_id);
    let mut execution = ReconciliationExecution::from_plan(&plan).unwrap();
    let binding = owner_binding("owner-a");
    let run = execution
        .claim_task_with_owner_binding(
            "writer-a",
            &[ReconciliationTaskKind::Implementation],
            Some("RT-writer"),
            Some(&binding),
        )
        .unwrap();
    (plan, execution, run)
}

#[test]
fn a_runtime_alias_matches_the_same_canonical_durable_workspace() {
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
    let (_, workspace) = workspaces.select(Some(&canonical_id)).unwrap();
    let alias = format!("{}/project", workspaces.default_id());
    let runtime = WriterRuntime::default();
    let (plan, execution, run) = bound_execution(&canonical_id);
    let reservation = runtime
        .reserve(
            &workspaces,
            &alias,
            &workspace,
            "owner-a",
            &plan.id,
            "writer-a",
        )
        .unwrap();
    crate::reconciliation_execution_store::persist(&workspace, &execution).unwrap();
    runtime.finalize(&reservation, &run).unwrap().unwrap();

    let status = runtime.status(&workspaces, &workspace).unwrap();
    assert!(status.active);
    assert!(!status.recovery_required);
    runtime
        .enforce_mutation(&workspaces, &workspace, "owner-a")
        .unwrap();
    assert!(runtime
        .enforce_mutation(&workspaces, &workspace, "owner-b")
        .unwrap_err()
        .contains("writer_lease_mismatch"));

    let domain = workspace.mutation_domain_root().unwrap();
    runtime.leases.lock().unwrap().get_mut(&domain).unwrap()[0].owner_binding =
        owner_binding("owner-b");
    assert!(
        runtime
            .status(&workspaces, &workspace)
            .unwrap()
            .recovery_required
    );
}

#[test]
fn different_workspace_roots_in_one_git_domain_do_not_share_durable_ownership() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    let left = root.path().join("left");
    let right = root.path().join("right");
    fs::create_dir(&left).unwrap();
    fs::create_dir(&right).unwrap();
    let workspaces = Workspaces::new([left.as_path(), right.as_path()], true, false).unwrap();
    let roots = workspaces.roots();
    let (left_id, left_workspace) = workspaces.select(Some(&roots[0].0)).unwrap();
    let (right_id, right_workspace) = workspaces.select(Some(&roots[1].0)).unwrap();
    assert_ne!(left_workspace.root(), right_workspace.root());
    assert_eq!(
        left_workspace.mutation_domain_root().unwrap(),
        right_workspace.mutation_domain_root().unwrap()
    );
    let runtime = WriterRuntime::default();
    let (plan, left_execution, left_run) = bound_execution(&left_id);
    let (_, right_execution, _) = bound_execution(&right_id);
    let reservation = runtime
        .reserve(
            &workspaces,
            &left_id,
            &left_workspace,
            "owner-a",
            &plan.id,
            "writer-a",
        )
        .unwrap();
    crate::reconciliation_execution_store::persist(&left_workspace, &left_execution).unwrap();
    crate::reconciliation_execution_store::persist(&right_workspace, &right_execution).unwrap();
    runtime.finalize(&reservation, &left_run).unwrap().unwrap();

    assert!(
        runtime
            .status(&workspaces, &left_workspace)
            .unwrap()
            .recovery_required
    );
    assert!(runtime
        .enforce_mutation(&workspaces, &left_workspace, "owner-a")
        .unwrap_err()
        .contains("writer_lease_recovery_required"));
}
