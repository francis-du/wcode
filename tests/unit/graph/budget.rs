use super::*;

#[path = "budget_perf.rs"]
mod budget_perf;

fn exact_ids(
    index: &CodeIndex,
    workspace: &Workspace,
    targets: &[(&str, &str)],
) -> HashSet<String> {
    targets
        .iter()
        .map(|(path, name)| {
            index
                .resolve_symbol(workspace, path, name)
                .unwrap()
                .expect("fixture symbol")
                .id
        })
        .collect()
}

#[test]
fn graph_budget_reserves_priority_across_files() {
    for (fillers, budget) in [(16, 3), (6_200, 5_000)] {
        let root = tempfile::tempdir().unwrap();
        let mut source = "pub fn first_target() -> usize { 1 }\n".to_owned();
        for index in 0..fillers {
            source.push_str(&format!("pub fn filler_{index:04}() {{}}\n"));
        }
        fs::write(root.path().join("first.rs"), source).unwrap();
        fs::write(
            root.path().join("second.rs"),
            "pub fn second_target() -> usize { 2 }\n",
        )
        .unwrap();
        fs::write(
            root.path().join("caller.rs"),
            "use first::first_target;\nuse second::second_target;\npub fn invokes_both() -> usize {\n    first_target() + second_target()\n}\n",
        )
        .unwrap();
        let workspace = Workspace::new(root.path(), false, false).unwrap();
        let index = CodeIndex::new().unwrap();
        let ids = exact_ids(
            &index,
            &workspace,
            &[("first.rs", "first_target"), ("second.rs", "second_target")],
        );
        let names = HashSet::from(["first_target".to_owned(), "second_target".to_owned()]);
        for paths in [
            ["first.rs", "second.rs", "caller.rs"],
            ["caller.rs", "first.rs", "second.rs"],
            ["second.rs", "caller.rs", "first.rs"],
        ] {
            let graph = index
                .software_graph_from_paths(
                    &workspace,
                    paths.map(str::to_owned).to_vec(),
                    false,
                    budget,
                    &ids,
                    &names,
                )
                .unwrap();
            for expected in ["first_target", "second_target", "invokes_both"] {
                assert!(
                    graph
                        .graph
                        .nodes
                        .values()
                        .any(|node| node.label == expected),
                    "missing {expected}: budget={budget}, order={paths:?}"
                );
            }
            assert_eq!(
                graph
                    .graph
                    .nodes
                    .values()
                    .filter(|node| node.kind != NodeKind::File)
                    .count(),
                budget
            );
            assert_eq!(
                graph
                    .graph
                    .edges
                    .iter()
                    .filter(|edge| edge.kind == EdgeKind::Calls)
                    .count(),
                2
            );
            assert!(graph.truncated);
        }
    }
}

#[test]
fn graph_budget_round_robins_unprioritized_definitions_across_files() {
    let root = tempfile::tempdir().unwrap();
    let mut large = String::new();
    for index in 0..64 {
        large.push_str(&format!("pub fn early_{index:02}() {{}}\n"));
    }
    fs::write(root.path().join("a_large.rs"), large).unwrap();
    fs::write(
        root.path().join("z_late.rs"),
        "pub fn late_target() {}\npub fn late_neighbor() {}\n",
    )
    .unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    let graph = index
        .software_graph_from_paths(
            &workspace,
            vec!["a_large.rs".to_owned(), "z_late.rs".to_owned()],
            false,
            2,
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap();

    assert!(graph
        .graph
        .nodes
        .values()
        .any(|node| node.label == "early_00"));
    assert!(
        graph.graph.nodes.values().any(|node| node.label == "late_target"),
        "later files must retain at least one definition before an early file receives a second unprioritized slot"
    );
    assert!(!graph
        .graph
        .nodes
        .values()
        .any(|node| node.label == "early_01"));
    assert!(graph.truncated);
}

#[test]
fn graph_budget_keeps_exact_target_ahead_of_many_callers() {
    let root = tempfile::tempdir().unwrap();
    let mut source = (0..10)
        .map(|n| format!("pub fn caller_{n}() {{\n    target_feature();\n}}\n"))
        .collect::<String>();
    source.push_str("pub fn target_feature() {}\n");
    fs::write(root.path().join("all.rs"), source).unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    let ids = exact_ids(&index, &workspace, &[("all.rs", "target_feature")]);
    let names = HashSet::from(["target_feature".to_owned()]);
    let graph = index
        .software_graph_from_paths(
            &workspace,
            vec!["all.rs".to_owned()],
            false,
            2,
            &ids,
            &names,
        )
        .unwrap();
    assert!(
        graph
            .graph
            .nodes
            .values()
            .any(|node| node.label == "target_feature"),
        "exact definition must precede callers even at the end of a file"
    );
    assert_eq!(
        graph
            .graph
            .nodes
            .values()
            .filter(|node| node.kind != NodeKind::File)
            .count(),
        2
    );
    assert_eq!(
        graph
            .graph
            .edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::Calls)
            .count(),
        1
    );
    assert!(graph.truncated);
}

#[test]
fn graph_budget_preserves_unprioritized_order_and_hard_limit() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("all.rs"),
        "pub fn first() {}\npub fn second() {}\npub fn third() {}\n",
    )
    .unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    let ids = exact_ids(
        &index,
        &workspace,
        &[
            ("all.rs", "first"),
            ("all.rs", "second"),
            ("all.rs", "third"),
        ],
    );
    for priorities in [HashSet::new(), ids] {
        let graph = index
            .software_graph_from_paths(
                &workspace,
                vec!["all.rs".to_owned()],
                false,
                2,
                &priorities,
                &HashSet::new(),
            )
            .unwrap();
        assert!(graph.graph.nodes.values().any(|node| node.label == "first"));
        assert!(graph
            .graph
            .nodes
            .values()
            .any(|node| node.label == "second"));
        assert!(!graph.graph.nodes.values().any(|node| node.label == "third"));
        assert!(graph.truncated);
    }
}

#[test]
fn graph_budget_prioritizes_qualified_callee_without_erasing_omitted_homonym() {
    let root = tempfile::tempdir().unwrap();
    let noise = (0..16)
        .map(|n| format!("mod noise_{n};\n"))
        .collect::<String>();
    fs::write(
        root.path().join("main.rs"),
        format!("{noise}pub fn entry() {{ alpha::helper(); }}\nfn helper() {{}}\n"),
    )
    .unwrap();
    for file in ["alpha.rs", "beta.rs"] {
        fs::write(root.path().join(file), "pub fn helper() {}\n").unwrap();
    }
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    let ids = exact_ids(&index, &workspace, &[("main.rs", "entry")]);
    let graph = index
        .software_graph_from_paths(
            &workspace,
            vec!["main.rs".into(), "beta.rs".into(), "alpha.rs".into()],
            false,
            2,
            &ids,
            &HashSet::new(),
        )
        .unwrap();
    assert_eq!(
        graph
            .graph
            .nodes
            .values()
            .filter(|node| node.kind != NodeKind::File)
            .count(),
        2
    );
    let calls = graph
        .graph
        .edges
        .iter()
        .filter(|edge| edge.kind == EdgeKind::Calls)
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 1);
    assert_eq!(graph.graph.nodes[&calls[0].from].label, "entry");
    assert_eq!(
        graph.graph.nodes[&calls[0].to].attributes["path"],
        "alpha.rs"
    );
    assert_eq!(
        calls[0].provenance.provider,
        "tree-sitter/rust-path-resolution"
    );
    assert!(graph.truncated);
}
