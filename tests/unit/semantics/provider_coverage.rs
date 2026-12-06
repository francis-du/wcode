use super::*;
use crate::graph_provider_store::{self, GraphProviderFreshness};
use std::sync::OnceLock;

fn mock_executable() -> &'static Path {
    static MOCK: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &MOCK
        .get_or_init(|| {
            let tools = tempfile::tempdir().unwrap();
            let executable = tools.path().join(if cfg!(windows) {
                "coverage-mock.exe"
            } else {
                "coverage-mock"
            });
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let result = std::process::Command::new(rustc)
                .args(["--edition=2021", "-C", "debuginfo=0"])
                .arg(
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lsp_mock_server.rs"),
                )
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            (tools, executable)
        })
        .1
}

fn provider() -> ProviderCandidate {
    PROVIDERS
        .iter()
        .copied()
        .find(|provider| provider.id == "rust-analyzer")
        .unwrap()
}

fn prepare(
    workspace: &Workspace,
    paths: &[&str],
) -> (Vec<PreparedSemanticSource>, GraphProviderCoverage) {
    let files = paths
        .iter()
        .map(|path| ((*path).to_owned(), SemanticLanguage::Rust))
        .collect::<Vec<_>>();
    let sources = prepare_sources(workspace, &files).unwrap();
    let (mut coverage, inputs) = capture_inputs(workspace, ".", false).unwrap();
    coverage.files_discovered = sources.len();
    coverage.files_selected = sources.len();
    coverage.dependency_fingerprint =
        dependency_fingerprint(&inputs, &sources, &coverage.configuration_fingerprint);
    (sources, coverage)
}

async fn build(
    workspace: &Workspace,
    paths: &[&str],
    symbols: usize,
) -> (GraphProviderImport, SemanticProviderRun, bool) {
    let (sources, coverage) = prepare(workspace, paths);
    let revision = provider_revision(provider(), mock_executable(), symbols, &sources, &coverage);
    build_provider_import(
        &SemanticSessionPool::default(),
        workspace,
        provider(),
        mock_executable(),
        &sources,
        symbols,
        (revision, coverage),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn semantic_coverage_marks_more_than_96_candidates_and_preserves_cached_partial() {
    let root = tempfile::tempdir().unwrap();
    let code = (0..100)
        .map(|index| format!("fn f{index}() {{}}\n"))
        .collect::<String>();
    std::fs::write(root.path().join("many.rs"), code).unwrap();
    let workspace = Workspace::new(root.path(), false, true).unwrap();
    let (import, run, truncated) = build(&workspace, &["many.rs"], 1_000).await;
    assert_eq!(run.coverage.call_candidates, 100);
    assert_eq!(run.coverage.call_queries, 96);
    assert_eq!(run.coverage.implementation_candidates, 100);
    assert_eq!(run.coverage.implementation_queries, 96);
    assert!(truncated && !run.coverage.complete);
    assert!(run
        .coverage
        .truncation_reasons
        .iter()
        .any(|reason| reason == "call_candidate_limit"));
    assert!(run
        .coverage
        .truncation_reasons
        .iter()
        .any(|reason| reason == "implementation_candidate_limit"));

    graph_provider_store::persist(&workspace, &import).unwrap();
    let stored = graph_provider_store::load_latest(&workspace)
        .unwrap()
        .remove(0)
        .import;
    let (sources, _) = prepare(&workspace, &["many.rs"]);
    let cached = cached_provider_run(&stored, &sources).unwrap();
    assert!(cached.cached && cached.coverage.truncated && !cached.coverage.complete);
    assert!(cached.call_hierarchy && cached.implementation_resolution);
    assert_eq!(cached.coverage.call_queries, 96);
    assert_eq!(cached.coverage.scope, ".");
    assert_eq!(
        serde_json::to_value(cached.coverage).unwrap(),
        serde_json::to_value(run.coverage).unwrap()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn semantic_coverage_retains_symbol_budget_truncation_in_cached_runs() {
    let root = tempfile::tempdir().unwrap();
    let code = (0..100)
        .map(|index| format!("fn f{index}() {{}}\n"))
        .collect::<String>();
    std::fs::write(root.path().join("many.rs"), code).unwrap();
    let workspace = Workspace::new(root.path(), false, true).unwrap();
    let (import, _, truncated) = build(&workspace, &["many.rs"], 3).await;
    assert!(truncated);
    assert_eq!(import.nodes.len(), 3);
    let decoded: GraphProviderImport =
        serde_json::from_slice(&serde_json::to_vec(&import).unwrap()).unwrap();
    let (sources, _) = prepare(&workspace, &["many.rs"]);
    let cached = cached_provider_run(&decoded, &sources).unwrap();
    assert!(cached
        .coverage
        .truncation_reasons
        .iter()
        .any(|reason| reason == "symbol_limit"));
    assert!(cached.coverage.truncated && !cached.coverage.complete);
}

#[tokio::test(flavor = "current_thread")]
async fn semantic_coverage_reports_each_lsp_failure_stage_and_does_not_cache_failures() {
    for (file, stage, file_failures, call_failures, implementation_failures) in [
        ("document_failure.rs", "documentSymbol", 1, 0, 0),
        ("prepare_failure.rs", "prepareCallHierarchy", 0, 1, 0),
        ("calls_failure.rs", "outgoingCalls", 0, 1, 0),
        ("implementation_failure.rs", "implementation", 0, 0, 1),
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("good.rs"), "fn f0() {}\n").unwrap();
        std::fs::write(root.path().join(file), "fn f0() {}\n").unwrap();
        let workspace = Workspace::new(root.path(), false, true).unwrap();
        let (import, run, _) = build(&workspace, &["good.rs", file], 1_000).await;
        assert_eq!(run.coverage.files_selected, 2, "{file}");
        assert_eq!(run.coverage.files_failed, file_failures, "{file}");
        assert_eq!(
            run.coverage.document_symbol_queries_failed, file_failures,
            "{file}"
        );
        assert_eq!(run.coverage.files_indexed, 2 - file_failures, "{file}");
        assert_eq!(run.files, run.coverage.files_indexed, "{file}");
        assert_eq!(run.coverage.call_queries_failed, call_failures, "{file}");
        assert_eq!(
            run.coverage.call_prepare_queries_failed,
            usize::from(file == "prepare_failure.rs"),
            "{file}"
        );
        assert_eq!(
            run.coverage.call_outgoing_queries_failed,
            usize::from(file == "calls_failure.rs"),
            "{file}"
        );
        assert_eq!(
            run.coverage.implementation_queries_failed, implementation_failures,
            "{file}"
        );
        assert!(!run.coverage.complete, "{file}");
        assert!(
            run.coverage
                .failures
                .iter()
                .any(|failure| failure.path == file && failure.error.contains(stage)),
            "{file}"
        );
        let (sources, _) = prepare(&workspace, &["good.rs", file]);
        assert!(
            cached_provider_run(&import, &sources).is_none(),
            "transient failures must be retried: {file}"
        );
    }
}

#[test]
fn semantic_relation_decoders_distinguish_invalid_and_excluded_targets() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    std::fs::write(root.path().join("inside.rs"), "fn inside() {}\n").unwrap();
    let range = json!({"start":{"line":0,"character":0}, "end":{"line":0,"character":1}});
    let inside = Url::from_file_path(workspace.root().join("inside.rs")).unwrap();
    let external = Url::from_file_path(workspace.root().with_extension("rs")).unwrap();
    let resolved = implementation_locations(
        &workspace,
        &json!([
            {"uri": inside.as_str(), "range": range},
            {"uri": external.as_str(), "range": range},
            {}
        ]),
    )
    .unwrap();
    assert_eq!(resolved.excluded, 1);
    assert_eq!(resolved.invalid, 1);
    assert_eq!(resolved.locations, [("inside.rs".to_owned(), 0, 0)]);
    assert!(implementation_locations(&workspace, &json!("invalid")).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn semantic_coverage_accepts_empty_prepare_results_and_reports_external_exclusions() {
    for file in [
        "prepare_null.rs",
        "prepare_empty.rs",
        "calls_external.rs",
        "implementation_external.rs",
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(file), "fn f0() {}\n").unwrap();
        let workspace = Workspace::new(root.path(), false, true).unwrap();
        let (import, run, truncated) = build(&workspace, &[file], 1_000).await;
        assert!(run.coverage.complete && !truncated, "{file}");
        assert_eq!(run.coverage.call_queries_failed, 0, "{file}");
        assert_eq!(run.coverage.relation_targets_failed, 0, "{file}");
        assert_eq!(
            run.coverage.relation_targets_excluded,
            usize::from(file.contains("external")),
            "{file}"
        );
        assert!(cached_provider_run(&import, &[]).is_some(), "{file}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn semantic_coverage_never_claims_malformed_or_unreadable_results_complete() {
    for file in [
        "document_malformed.rs",
        "prepare_malformed.rs",
        "prepare_ambiguous.rs",
        "calls_malformed.rs",
        "calls_missing.rs",
        "implementation_malformed.rs",
        "implementation_invalid.rs",
        "implementation_missing.rs",
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(file), "fn f0() {}\n").unwrap();
        let workspace = Workspace::new(root.path(), false, true).unwrap();
        let (import, run, _) = build(&workspace, &[file], 1_000).await;
        assert!(!run.coverage.complete, "{file}");
        assert!(!run.coverage.failures.is_empty(), "{file}");
        assert!(cached_provider_run(&import, &[]).is_none(), "{file}");
        assert_eq!(run.coverage.relation_targets_excluded, 0, "{file}");
    }
}

#[test]
fn semantic_input_revision_tracks_scope_configs_and_directory_membership() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/a.rs"), "fn a() {}\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let first = input_state(&workspace, ".", false).unwrap();
    assert_eq!(
        first.input_fingerprint,
        input_state(&workspace, "./", false)
            .unwrap()
            .input_fingerprint
    );
    assert_ne!(
        first.input_fingerprint,
        input_state(&workspace, "src", false)
            .unwrap()
            .input_fingerprint
    );
    assert!(input_state(&workspace, "../outside", false).is_err());
    for path in [
        "go.mod",
        "go.sum",
        "go.work",
        "go.work.sum",
        "composer.json",
        "composer.lock",
        "Cargo.toml",
        "Cargo.lock",
    ] {
        let before = input_state(&workspace, ".", false)
            .unwrap()
            .input_fingerprint;
        std::fs::write(root.path().join(path), "initial\n").unwrap();
        let added = input_state(&workspace, ".", false)
            .unwrap()
            .input_fingerprint;
        assert_ne!(before, added, "new config: {path}");
        std::fs::write(root.path().join(path), "changed dependency version\n").unwrap();
        assert_ne!(
            added,
            input_state(&workspace, ".", false)
                .unwrap()
                .input_fingerprint,
            "edited config: {path}"
        );
    }
    let before = input_state(&workspace, ".", false)
        .unwrap()
        .input_fingerprint;
    std::fs::write(root.path().join("src/added.rs"), "fn added() {}\n").unwrap();
    let added = input_state(&workspace, ".", false)
        .unwrap()
        .input_fingerprint;
    assert_ne!(before, added);
    std::fs::remove_file(root.path().join("src/added.rs")).unwrap();
    assert_eq!(
        before,
        input_state(&workspace, ".", false)
            .unwrap()
            .input_fingerprint
    );
}

#[test]
fn semantic_dependencies_distinguish_selected_edits_from_dependency_changes() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(root.path().join("dependency.rs"), "fn dependency() {}\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let (_, original) = prepare(&workspace, &["a.rs"]);
    std::fs::write(root.path().join("a.rs"), "fn a_changed() {}\n").unwrap();
    let (_, selected_changed) = prepare(&workspace, &["a.rs"]);
    assert_ne!(
        original.input_fingerprint,
        selected_changed.input_fingerprint
    );
    assert_eq!(
        original.dependency_fingerprint,
        selected_changed.dependency_fingerprint
    );
    std::fs::write(
        root.path().join("dependency.rs"),
        "fn dependency_changed() {}\n",
    )
    .unwrap();
    let (_, dependency_changed) = prepare(&workspace, &["a.rs"]);
    assert_ne!(
        selected_changed.dependency_fingerprint,
        dependency_changed.dependency_fingerprint
    );
}

#[test]
fn semantic_input_revision_tracks_explicit_ignored_scope() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".gitignore"), "ignored/\n").unwrap();
    std::fs::create_dir(root.path().join("ignored")).unwrap();
    std::fs::write(root.path().join("ignored/a.rs"), "fn a() {}\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let first = input_state(&workspace, "ignored", false).unwrap();
    std::fs::write(root.path().join("ignored/added.rs"), "fn added() {}\n").unwrap();
    let changed = input_state(&workspace, "ignored", false).unwrap();
    assert_ne!(first.input_fingerprint, changed.input_fingerprint);
}

#[test]
fn semantic_provider_revision_changes_for_dependencies_and_scope_without_source_edits() {
    let root = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir().unwrap();
    let executable = tools.path().join("fixture");
    std::fs::write(&executable, "fixture-binary").unwrap();
    std::fs::write(root.path().join("a.rs"), "fn a() {}\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let (sources, original) = prepare(&workspace, &["a.rs"]);
    let first = provider_revision(provider(), &executable, 1_000, &sources, &original);
    std::fs::write(root.path().join("go.mod"), "module example.test/changed\n").unwrap();
    let (_, changed) = prepare(&workspace, &["a.rs"]);
    assert_ne!(
        first,
        provider_revision(provider(), &executable, 1_000, &sources, &changed)
    );
    let scoped = input_state(&workspace, "a.rs", false).unwrap();
    assert_ne!(
        provider_revision(provider(), &executable, 1_000, &sources, &changed),
        provider_revision(provider(), &executable, 1_000, &sources, &scoped)
    );
}

#[test]
fn semantic_configuration_content_hash_survives_restored_mtime() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.rs"), "fn a() {}\n").unwrap();
    let config = root.path().join("go.mod");
    std::fs::write(&config, "module a\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let (_, original) = prepare(&workspace, &["a.rs"]);
    let metadata = std::fs::metadata(&config).unwrap();
    std::fs::write(&config, "module b\n").unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&config)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(metadata.modified().unwrap()))
        .unwrap();
    assert_eq!(metadata.len(), std::fs::metadata(&config).unwrap().len());
    assert_eq!(
        metadata.modified().unwrap(),
        std::fs::metadata(&config).unwrap().modified().unwrap()
    );
    let (_, changed) = prepare(&workspace, &["a.rs"]);
    assert_eq!(changed.configuration_files_hashed, 1);
    assert_ne!(
        original.configuration_fingerprint,
        changed.configuration_fingerprint
    );
    assert_ne!(
        original.dependency_fingerprint,
        changed.dependency_fingerprint
    );
    assert_ne!(original.input_fingerprint, changed.input_fingerprint);
}

#[test]
fn semantic_configuration_read_failure_is_partial_without_relaxing_read_limits() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("composer.lock"),
        "x".repeat(1024 * 1024 + 1),
    )
    .unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let mut coverage = input_state(&workspace, ".", false).unwrap();
    finish(&mut coverage);
    assert!(coverage.input_scan_truncated && coverage.truncated);
    assert!(!coverage.complete && !cacheable(&coverage));
    assert_eq!(coverage.configuration_files_hashed, 0);
    assert!(coverage
        .truncation_reasons
        .iter()
        .any(|reason| reason == "configuration_read_failed"));
    assert_eq!(coverage.failures[0].path, "composer.lock");
}

#[test]
fn semantic_input_scan_limit_is_partial_and_never_fresh_cache_proof() {
    let root = tempfile::tempdir().unwrap();
    for file in ["a.rs", "b.rs", "c.rs"] {
        std::fs::write(root.path().join(file), "fn f0() {}\n").unwrap();
    }
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    for background in [false, true] {
        let (mut coverage, inputs) =
            capture_inputs_with_limit(&workspace, ".", background, 2).unwrap();
        assert_eq!(inputs.len(), 2);
        assert!(coverage.input_scan_truncated && coverage.truncated);
        finish(&mut coverage);
        assert!(!coverage.complete && !cacheable(&coverage));
        let import = GraphProviderImport {
            provider: "lsp:fixture".into(),
            precision: GraphPrecision::Semantic,
            revision: "fixture".into(),
            coverage: Some(coverage),
            nodes: vec![],
            edges: vec![],
        };
        assert_eq!(
            graph_provider_store::freshness(&workspace, &import),
            GraphProviderFreshness::Stale
        );
        assert!(cached_provider_run(&import, &[]).is_none());
    }
}

#[test]
fn semantic_cache_rechecks_expanded_target_source_hashes() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("caller.rs"), "fn caller() { target(); }\n").unwrap();
    std::fs::write(root.path().join("target.rs"), "fn target() {}\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let mut cached = GraphProviderImport {
        provider: "lsp:fixture".into(),
        precision: GraphPrecision::Semantic,
        revision: "fixture-cache".into(),
        coverage: Some(input_state(&workspace, ".", false).unwrap()),
        nodes: ["caller.rs", "target.rs"]
            .iter()
            .map(|path| GraphImportNode {
                id: format!("semantic:{path}"),
                kind: NodeKind::Function,
                label: path.to_string(),
                attributes: BTreeMap::from([
                    ("path".into(), json!(path)),
                    (
                        "source_sha256".into(),
                        json!(workspace.load_source(path).unwrap().sha256),
                    ),
                ]),
            })
            .collect(),
        edges: vec![GraphImportEdge {
            from: "semantic:caller.rs".into(),
            to: "semantic:target.rs".into(),
            kind: EdgeKind::Calls,
        }],
    };
    assert!(cached_provider_is_reusable(
        &workspace,
        &cached,
        "fixture-cache"
    ));
    std::fs::write(
        root.path().join("target.rs"),
        "fn target() { changed(); }\n",
    )
    .unwrap();
    // Hold the directory proof current to isolate the independent SHA guard for
    // an expanded relation target that was not in the selected source revision.
    cached.coverage = Some(input_state(&workspace, ".", false).unwrap());
    assert!(!cached_provider_is_reusable(
        &workspace,
        &cached,
        "fixture-cache"
    ));
}

#[test]
fn semantic_legacy_coverage_is_unknown_and_new_files_invalidate_persisted_freshness() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.rs"), "fn a() {}\n").unwrap();
    let workspace = Workspace::new(root.path(), false, false).unwrap();
    let source = workspace.load_source("a.rs").unwrap();
    let legacy = json!({
        "provider":"lsp:fixture", "precision":"semantic", "revision":"fixture-v1",
        "nodes":[{"id":"semantic:a", "kind":"function", "label":"a", "attributes":{
            "path":"a.rs", "source_sha256":source.sha256
        }}], "edges":[]
    });
    let mut import: GraphProviderImport = serde_json::from_value(legacy).unwrap();
    assert!(import.coverage.is_none());
    assert!(cached_provider_run(&import, &[]).is_none());
    assert_eq!(
        graph_provider_store::freshness(&workspace, &import),
        GraphProviderFreshness::Stale
    );
    import.coverage = Some(input_state(&workspace, ".", false).unwrap());
    assert!(!import.coverage.as_ref().unwrap().complete);
    assert_eq!(
        graph_provider_store::freshness(&workspace, &import),
        GraphProviderFreshness::Fresh
    );
    std::fs::write(
        root.path().join("dependency.rs"),
        "fn new_dependency() {}\n",
    )
    .unwrap();
    assert_eq!(
        graph_provider_store::freshness(&workspace, &import),
        GraphProviderFreshness::Stale
    );
}
