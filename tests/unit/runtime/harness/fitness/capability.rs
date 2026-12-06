//! Deterministic, model-free capability benchmark. Run via tests/wcode_benchmark.py.
use super::{controls, report, scoring};
use crate::code_index::CodeIndex;
use crate::graph::{EdgeKind, GraphPrecision};
use crate::workspace::{SearchMode, SearchRequest, Workspace};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[path = "capability_checks.rs"]
mod checks;
#[path = "capability_corpus.rs"]
mod corpus;
use corpus::{Case, Operation, Policy};

#[derive(Debug, Serialize)]
struct Observation {
    items: BTreeSet<String>,
    partial: bool,
    precision_honest: bool,
    details: Value,
}

#[derive(Debug, Serialize)]
struct Sample {
    elapsed_us: u64,
    passed: bool,
    tp: usize,
    fp: usize,
    fn_count: usize,
    precision: Option<f64>,
    recall: Option<f64>,
    missing: Vec<String>,
    unexpected: Vec<String>,
    observation: Option<Observation>,
    error: Option<String>,
}

fn elapsed(start: Instant) -> u64 {
    start.elapsed().as_micros().min(u64::MAX as u128) as u64
}

fn grade(
    expected: &BTreeSet<String>,
    policy: &Policy,
    result: Result<Observation>,
    us: u64,
) -> Sample {
    let (observation, error) = match result {
        Ok(value) => (Some(value), None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    let empty = BTreeSet::new();
    let actual = observation.as_ref().map(|o| &o.items).unwrap_or(&empty);
    let tp = expected.intersection(actual).count();
    let fp = actual.difference(expected).count();
    let fn_count = expected.difference(actual).count();
    let passed = observation.as_ref().is_some_and(|o| {
        o.precision_honest
            && fp == 0
            && match policy {
                Policy::Exact => fn_count == 0 && !o.partial,
                Policy::Bounded { count } => o.partial && actual.len() == *count,
                Policy::ReportIncomplete => o.partial || fn_count == 0,
            }
    });
    Sample {
        elapsed_us: us,
        passed,
        tp,
        fp,
        fn_count,
        precision: (!actual.is_empty()).then(|| tp as f64 / actual.len() as f64),
        recall: (!expected.is_empty()).then(|| tp as f64 / expected.len() as f64),
        missing: expected.difference(actual).cloned().collect(),
        unexpected: actual.difference(expected).cloned().collect(),
        observation,
        error,
    }
}

fn instantiate(case: &Case) -> Result<(tempfile::TempDir, Workspace)> {
    let root = tempfile::tempdir()?;
    for (path, source) in &case.files {
        let target = root.path().join(path);
        fs::create_dir_all(target.parent().context("fixture parent")?)?;
        fs::write(target, source)?;
    }
    let workspace = Workspace::new(root.path(), true, false)?;
    Ok((root, workspace))
}

fn partial(value: &Value) -> bool {
    ["truncated", "scan_truncated", "results_truncated"]
        .iter()
        .any(|key| value[*key].as_bool() == Some(true))
        || value["coverage_complete"].as_bool() == Some(false)
        || ["files_failed", "failed_files", "skipped_files"]
            .iter()
            .any(|key| value[*key].as_u64().unwrap_or(0) > 0)
}

fn observe(index: &CodeIndex, workspace: &Workspace, case: &Case) -> Result<Observation> {
    let mut items = BTreeSet::new();
    match &case.operation {
        Operation::Calls | Operation::GraphSymbols { .. } => {
            let (max_files, max_symbols) = match &case.operation {
                Operation::GraphSymbols {
                    max_files,
                    max_symbols,
                } => (*max_files, *max_symbols),
                _ => (100, 2000),
            };
            let graph =
                index.software_graph("capability", workspace, "src", max_files, max_symbols)?;
            let mut precision_honest = true;
            if matches!(case.operation, Operation::Calls) {
                for edge in graph
                    .graph
                    .edges
                    .iter()
                    .filter(|e| e.kind == EdgeKind::Calls)
                {
                    precision_honest &= edge.provenance.precision == GraphPrecision::Syntax;
                    let from = graph
                        .graph
                        .nodes
                        .get(&edge.from)
                        .context("missing edge source")?;
                    let to = graph
                        .graph
                        .nodes
                        .get(&edge.to)
                        .context("missing edge target")?;
                    let path = |node: &crate::graph::GraphNode| {
                        node.attributes
                            .get("path")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string()
                    };
                    items.insert(corpus::edge(&path(from), &from.label, &path(to), &to.label));
                }
            } else {
                for node in graph
                    .graph
                    .nodes
                    .values()
                    .filter(|n| n.attributes.contains_key("symbol_kind"))
                {
                    precision_honest &= node.provenance.precision == GraphPrecision::Syntax;
                    let path = node
                        .attributes
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    items.insert(corpus::symbol(path, &node.label));
                }
            }
            Ok(Observation {
                items,
                partial: graph.truncated || graph.scan_truncated || graph.files_failed > 0,
                precision_honest,
                details: json!({"provider":"tree-sitter","precision":"syntax",
                    "files_considered":graph.files_considered,"files_indexed":graph.files_indexed,
                    "files_failed":graph.files_failed,"failures":graph.failures,
                    "truncated":graph.truncated,"scan_truncated":graph.scan_truncated,
                    "limits":{"files":max_files,"symbols":max_symbols}}),
            })
        }
        Operation::Symbols { query, path, limit } => {
            let value = index.find_symbol("capability", workspace, query, path, None, *limit)?;
            for symbol in value["results"]
                .as_array()
                .context("symbol results missing")?
            {
                items.insert(corpus::symbol(
                    symbol["path"].as_str().context("symbol path missing")?,
                    symbol["qualified_name"]
                        .as_str()
                        .context("qualified name missing")?,
                ));
            }
            Ok(Observation {
                items,
                partial: partial(&value),
                precision_honest: value["precision"] == "syntax",
                details: json!({"provider":value["provider"],"precision":value["precision"],
                    "files_considered":value["files_considered"],"files_parsed":value["files_parsed"],
                    "file_cache_hits":value["file_cache_hits"],"files_failed":value["files_failed"],
                    "failures":value["failures"],"scan_truncated":value["scan_truncated"],
                    "truncated":value["truncated"],"total_matches":value["total_matches"]}),
            })
        }
        Operation::Text { query, limit } => {
            let request = SearchRequest {
                queries: vec![query.clone()],
                path: "src".into(),
                mode: SearchMode::Exact,
                context_lines: 0,
                include_comments: true,
                max_results: *limit,
                offset: 0,
                output_mode: "files_with_matches".into(),
            };
            let value =
                workspace
                    .search_report(&request)?
                    .into_value("capability", &request, false);
            for file in value["files"].as_array().context("text files missing")? {
                items.insert(
                    file["path"]
                        .as_str()
                        .context("text file path missing")?
                        .into(),
                );
            }
            Ok(Observation {
                items,
                partial: partial(&value),
                precision_honest: value["precision"] == "text",
                details: value,
            })
        }
    }
}

fn row(case: &Case, phase: &str, repeats: usize) -> Result<Value> {
    let (_root, workspace) = instantiate(case)?;
    let warm = CodeIndex::new()?;
    let warmup = if phase == "warm" {
        let started = Instant::now();
        Some(grade(
            &case.expected,
            &case.policy,
            observe(&warm, &workspace, case),
            elapsed(started),
        ))
    } else {
        None
    };
    let mut samples = Vec::new();
    for _ in 0..repeats {
        let cold;
        let index = if phase == "warm" {
            &warm
        } else {
            cold = CodeIndex::new()?;
            &cold
        };
        let started = Instant::now();
        let result = observe(index, &workspace, case);
        samples.push(grade(
            &case.expected,
            &case.policy,
            result,
            elapsed(started),
        ));
    }
    let latency = report::distribution(&samples.iter().map(|s| s.elapsed_us).collect::<Vec<_>>());
    Ok(json!({
        "case_id":case.id,"language":case.language,"dimension":case.dimension,
        "fixture_sha256":scoring::digest(&serde_json::to_vec(case)?),
        "phase":phase,"policy":case.policy,"expected":case.expected,
        "warmup":warmup,"latency":latency,"samples":samples,
    }))
}

fn source(language: &str, name: &str) -> String {
    match language {
        "go" => format!("package fixture\nfunc {name}() int {{ return 7 }}\n"),
        "php" => format!("<?php\nfunction {name}() {{ return 7; }}\n"),
        "javascript" => format!("export function {name}() {{ return 7; }}\n"),
        _ => format!("pub fn {name}() -> i32 {{ 7 }}\n"),
    }
}

fn freshness_gold(path: &str, added_path: &str) -> BTreeSet<String> {
    [
        ("initial", path, "fresh_old"),
        ("add", path, "fresh_old"),
        ("add", added_path, "fresh_added"),
        ("edit_same_length", path, "fresh_new"),
        ("edit_same_length", added_path, "fresh_added"),
        ("delete", path, "fresh_new"),
    ]
    .into_iter()
    .map(|(stage, path, name)| format!("{stage}:{}", corpus::symbol(path, name)))
    .collect()
}

fn freshness(language: &str, extension: &str) -> Result<Value> {
    let path = format!("src/main.{extension}");
    let added_path = format!("src/added.{extension}");
    let mut case = Case {
        id: format!("{language}-add-edit-delete"),
        language: language.into(),
        dimension: "freshness".into(),
        files: BTreeMap::from([(path.clone(), source(language, "fresh_old"))]),
        operation: Operation::Symbols {
            query: "fresh_".into(),
            path: "src".into(),
            limit: 20,
        },
        expected: BTreeSet::new(),
        policy: Policy::Exact,
    };
    let (root, workspace) = instantiate(&case)?;
    let index = CodeIndex::new()?;
    let mut actual = BTreeSet::new();
    let expected = freshness_gold(&path, &added_path);
    let mut stages = Vec::new();
    let mut is_partial = false;
    let mut precision_honest = true;
    let started = Instant::now();
    for stage in ["initial", "add", "edit_same_length", "delete"] {
        match stage {
            "add" => fs::write(
                root.path().join(&added_path),
                source(language, "fresh_added"),
            )?,
            "edit_same_length" => {
                fs::write(root.path().join(&path), source(language, "fresh_new"))?
            }
            "delete" => fs::remove_file(root.path().join(&added_path))?,
            _ => {}
        }
        let query_started = Instant::now();
        let result = observe(&index, &workspace, &case)?;
        let query_us = elapsed(query_started);
        is_partial |= result.partial;
        precision_honest &= result.precision_honest;
        actual.extend(result.items.iter().map(|item| format!("{stage}:{item}")));
        stages.push(json!({"stage":stage,"elapsed_us":query_us,"observation":result}));
    }
    let sample = grade(
        &expected,
        &Policy::Exact,
        Ok(Observation {
            items: actual,
            partial: is_partial,
            precision_honest,
            details: json!({"stages":stages,"cache":"one CodeIndex across external add/edit/delete",
            "same_length_edit":true}),
        }),
        elapsed(started),
    );
    case.expected = expected;
    Ok(
        json!({"case_id":case.id,"language":language,"dimension":"freshness",
        "phase":"mutation_sequence","expected":case.expected,"policy":Policy::Exact,
        "samples":[sample],"latency_scope":"whole mutation sequence; stage timings are query-only"}),
    )
}

fn control(id: &str, run: impl FnOnce() -> Result<Value>) -> Value {
    let started = Instant::now();
    match run() {
        Ok(observation) => {
            json!({"id":id,"passed":true,"elapsed_us":elapsed(started),"observation":observation})
        }
        Err(error) => {
            json!({"id":id,"passed":false,"elapsed_us":elapsed(started),"error":format!("{error:#}")})
        }
    }
}

fn direct_controls() -> Vec<Value> {
    vec![
        control("guarded-edit-readback-stale-sha", || {
            let root = tempfile::tempdir()?;
            fs::write(root.path().join("source.rs"), "pub fn before() {}\n")?;
            let workspace = Workspace::new(root.path(), true, false)?;
            let before = workspace.read_file("source.rs", 1, None)?;
            let edit = workspace.replace_text("source.rs", "before", "after", &before.sha256)?;
            let after = workspace.read_file("source.rs", 1, None)?;
            let bytes = fs::read(root.path().join("source.rs"))?;
            ensure!(
                bytes == b"pub fn after() {}\n",
                "guarded edit raw readback mismatch"
            );
            ensure!(
                after.content == "pub fn after() {}",
                "line-view readback mismatch"
            );
            ensure!(
                after.sha256 == scoring::digest(&bytes),
                "whole-file SHA mismatch"
            );
            ensure!(
                after.sha256 == edit.sha256_after,
                "edit result SHA mismatch"
            );
            let stale = workspace.replace_text("source.rs", "after", "wrong", &before.sha256);
            ensure!(stale.is_err(), "stale SHA accepted");
            ensure!(
                workspace.read_file("source.rs", 1, None)?.sha256 == after.sha256,
                "rejected stale edit changed bytes"
            );
            Ok(
                json!({"edit_applied":true,"raw_readback_exact":true,"line_view_matches_contract":true,"sha_matches_raw_bytes":true,
                "stale_sha_rejected":true,"rejection_preserved_bytes":true}),
            )
        }),
        control("tool-errors-are-errors", || {
            let root = tempfile::tempdir()?;
            fs::write(root.path().join("main.rs"), "pub fn target() {}\n")?;
            let workspace = Workspace::new(root.path(), true, false)?;
            let index = CodeIndex::new()?;
            let missing = workspace.read_file("missing.rs", 1, None);
            let empty = index.find_symbol("capability", &workspace, "", ".", None, 20);
            let request = SearchRequest {
                queries: vec!["[".into()],
                path: ".".into(),
                mode: SearchMode::Regex,
                context_lines: 0,
                include_comments: true,
                max_results: 20,
                offset: 0,
                output_mode: "content".into(),
            };
            let invalid_regex = workspace.search_report(&request);
            ensure!(
                missing.is_err() && empty.is_err() && invalid_regex.is_err(),
                "missing file, empty query, or invalid regex became a successful empty response"
            );
            Ok(
                json!({"missing_file_rejected":true,"empty_symbol_query_rejected":true,
                "invalid_regex_rejected":true}),
            )
        }),
    ]
}

fn snapshot() -> Result<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut manifest = BTreeMap::new();
    for directory in ["src", "tests"] {
        for entry in walkdir::WalkDir::new(root.join(directory)).follow_links(false) {
            let entry = entry?;
            if entry.file_type().is_file() {
                let relative = entry
                    .path()
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .to_string();
                manifest.insert(relative, scoring::digest(&fs::read(entry.path())?));
            }
        }
    }
    for name in ["Cargo.toml", "Cargo.lock"] {
        manifest.insert(name.into(), scoring::digest(&fs::read(root.join(name))?));
    }
    Ok(scoring::digest(&serde_json::to_vec(&manifest)?))
}

fn command(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn dimensions(rows: &[Value]) -> Vec<Value> {
    let names: BTreeSet<_> = rows
        .iter()
        .filter_map(|r| r["dimension"].as_str())
        .collect();
    names.into_iter().map(|name| {
        let selected: Vec<_> = rows.iter().filter(|r| r["dimension"] == name).collect();
        let samples: Vec<_> = selected.iter().flat_map(|r| r["samples"].as_array().into_iter().flatten()).collect();
        let sum = |key: &str| samples.iter().map(|s| s[key].as_u64().unwrap_or(0)).sum::<u64>();
        let tp = sum("tp");
        let fp = sum("fp");
        let fn_count = sum("fn_count");
        json!({"dimension":name,"status":"measured","rows":selected.len(),"samples":samples.len(),
            "passed_samples":samples.iter().filter(|s| s["passed"] == true).count(),
            "failed_samples":samples.iter().filter(|s| s["passed"] != true).count(),
            "tp":tp,"fp":fp,"fn_count":fn_count,
            "precision":(tp+fp>0).then(||tp as f64/(tp+fp) as f64),
            "recall":(tp+fn_count>0).then(||tp as f64/(tp+fn_count) as f64)})
    }).collect()
}

fn context_passed(context: &Value) -> bool {
    context["status"] == "measured"
        && context["legacy_projection"]["status"] != "error"
        && context["report"]["metadata"]["source_stable_during_run"] == true
        && context["report"]["controls"]
            .as_array()
            .is_some_and(|controls| controls.iter().all(|c| c["passed"] == true))
        && context["report"]["rows"].as_array().is_some_and(|rows| {
            rows.iter().all(|row| {
                row["samples"].as_array().is_some_and(|samples| {
                    samples.iter().all(|sample| {
                        sample["error"].is_null() && sample["score"]["within_budget"] == true
                    })
                })
            })
        })
}

fn collect(repeats: usize, include_context: bool) -> Result<Value> {
    ensure!(
        (1..=30).contains(&repeats),
        "samples must be between 1 and 30"
    );
    let before = snapshot()?;
    let cases = corpus::corpus();
    let corpus_sha = scoring::digest(&serde_json::to_vec(&cases)?);
    let evaluator_sha = scoring::digest(
        concat!(
            include_str!("capability.rs"),
            include_str!("capability_corpus.rs"),
            include_str!("capability_checks.rs"),
            include_str!("corpus.rs"),
            include_str!("scoring.rs"),
            include_str!("report.rs"),
            include_str!("controls.rs"),
            include_str!("checks.rs"),
            include_str!("challenges.rs"),
            include_str!("report_checks.rs"),
            include_str!("graph_checks.rs"),
            include_str!("packing.rs"),
            include_str!("delivery.rs"),
            include_str!("delivery_checks.rs"),
            include_str!("tight.rs"),
            include_str!("multitarget.rs"),
            include_str!("breakdown.rs"),
            include_str!("snapshot.rs"),
            include_str!("../../../../wcode_benchmark.py"),
            include_str!("../../../../wcode_benchmark_test.py")
        )
        .as_bytes(),
    );
    let mut rows = Vec::new();
    for (n, case) in cases.iter().enumerate() {
        let phases = if n % 2 == 0 {
            ["cold", "warm"]
        } else {
            ["warm", "cold"]
        };
        for phase in phases {
            match row(case, phase, repeats) {
                Ok(row) => rows.push(row),
                Err(error) => {
                    let sample = grade(&case.expected, &case.policy, Err(error), 0);
                    rows.push(json!({"case_id":case.id,"language":case.language,
                        "dimension":case.dimension,"phase":phase,"expected":case.expected,
                        "policy":case.policy,"setup_failed":true,"samples":[sample]}));
                }
            }
        }
    }
    for (language, extension) in [
        ("rust", "rs"),
        ("go", "go"),
        ("php", "php"),
        ("javascript", "js"),
    ] {
        match freshness(language, extension) {
            Ok(row) => rows.push(row),
            Err(error) => {
                let expected = freshness_gold(
                    &format!("src/main.{extension}"),
                    &format!("src/added.{extension}"),
                );
                let sample = grade(&expected, &Policy::Exact, Err(error), 0);
                rows.push(json!({"case_id":format!("{language}-add-edit-delete"),
                    "language":language,"dimension":"freshness","phase":"mutation_sequence",
                    "expected":expected,"policy":Policy::Exact,"sequence_failed":true,"samples":[sample]}));
            }
        }
    }
    let direct_controls = direct_controls();
    let context = if include_context {
        match report::collect(repeats) {
            Ok(report) => {
                let projection = if serde_json::to_vec_pretty(&report)?.len()
                    <= MAX_INLINE_REPORT_BYTES
                {
                    match report::persist(&report) {
                        Ok(paths) => json!({"status":"emitted","report_files":paths}),
                        Err(error) => json!({"status":"error","error":format!("{error:#}")}),
                    }
                } else {
                    json!({"status":"not_emitted","reason":"large legacy projection omitted; every row is preserved in the capability report"})
                };
                json!({"status":"measured","report":report,"legacy_projection":projection})
            }
            Err(error) => json!({"status":"error","error":format!("{error:#}")}),
        }
    } else {
        json!({"status":"not_measured","reason":"explicit --index-only ablation"})
    };
    let after = snapshot()?;
    let dimensions = dimensions(&rows);
    let passed = before == after
        && rows.iter().all(|r| {
            r["samples"]
                .as_array()
                .is_some_and(|samples| samples.iter().all(|s| s["passed"] == true))
        })
        && direct_controls.iter().all(|c| c["passed"] == true)
        && (!include_context || context_passed(&context));
    Ok(json!({
        "schema_version":1,"contract":corpus::CONTRACT,"passed":passed,
        "metadata":{
            "version":env!("CARGO_PKG_VERSION"),"fixture_seed":corpus::SEED,
            "corpus_sha256":corpus_sha,"evaluator_sha256":evaluator_sha,
            "source_sha256_before":before,"source_sha256_after":after,
            "source_stable_during_run":before==after,"git_revision":command("git",&["rev-parse","HEAD"]),
            "git_dirty":command("git",&["status","--porcelain"]).map(|s|!s.is_empty()),
            "test_binary_sha256":std::env::current_exe().ok().and_then(|p|fs::read(p).ok()).map(|b|scoring::digest(&b)),
            "rustc":command("rustc",&["--version"]),"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
            "profile":if cfg!(debug_assertions) {"debug"} else {"release"},"samples_per_phase":repeats,
            "context_included":include_context,"fixture_cases":cases.len(),"model_calls":0,
            "latency_scope":"in-process API query including result extraction; fixture creation, grading and JSON serialization excluded",
            "cold_definition":"new CodeIndex per sample; OS page cache and process-wide grammar state are not reset",
            "warm_definition":"same CodeIndex after one separately recorded warmup",
            "freshness_latency":"single mutation sequence plus per-stage query timings; no cold/warm aggregate",
            "gold_policy":"authored fixture identities; expected values never learned from evaluated output",
            "score_policy":"no overall score; exact sets gate normal cases; bounded cases require correct count, no false positives and explicit partial",
            "null_metrics":"precision null when no predicted items; recall null when gold empty; never replace null with 1",
            "agent_context_quality_policy":{
                "observed":["required_recall","complete_body_recall","fresh_sha_recall","ranking","noise","edit_input_rate"],
                "hard_gates":["successful queries","requested budget compliance","existing controls","stable source"],
                "quality_threshold":"no universal recall/body/SHA threshold across tight budgets; inspect per-budget baseline deltas"
            }
        },
        "dimensions":dimensions,"cases":rows,"controls":direct_controls,"agent_context":context,
        "coverage":{
            "guarded_edit":{"status":"measured","controls":["guarded-edit-readback-stale-sha"]},
            "tool_error_honesty":{"status":"measured","controls":["tool-errors-are-errors"]},
            "live_lsp":{"status":"not_measured","reason":"no real language-server session is started by this deterministic suite; unavailable providers must be reported skip/inconclusive by a live adapter","mock_protocol_results_counted":false},
            "mock_lsp_protocol":{"status":"not_measured","reason":"existing semantic-provider unit tests are a separate protocol gate, not evidence of live language understanding"},
            "llm_end_to_end_patch_success":{"status":"not_measured","reason":"no model, task execution or independently validated patches"},
            "production_repository_recall":{"status":"not_measured","reason":"synthetic authored corpus, not an exhaustive oracle for arbitrary repositories"},
            "network_transport_cpu_rss":{"status":"not_measured","reason":"in-process functional measurements only"}
        }
    }))
}

const MAX_INLINE_REPORT_BYTES: usize = 2 * 1024 * 1024;
const REPORT_CHUNK_BYTES: usize = 512 * 1024;

fn persist_report(workspace: &Workspace, path: &str, value: &Value) -> Result<()> {
    let encoded = serde_json::to_string_pretty(value)?;
    if encoded.len() <= MAX_INLINE_REPORT_BYTES {
        workspace.create_file(path, &encoded)?;
        return Ok(());
    }
    // Every create remains below Workspace's write bound; publish the manifest last.
    let (parent, filename) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = filename.strip_suffix(".json").unwrap_or(filename);
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < encoded.len() {
        let mut end = start.saturating_add(REPORT_CHUNK_BYTES).min(encoded.len());
        while !encoded.is_char_boundary(end) {
            end -= 1;
        }
        let content = &encoded[start..end];
        let name = format!("{stem}-part-{:04}.jsonpart", chunks.len());
        let chunk_path = if parent.is_empty() {
            name.clone()
        } else {
            format!("{parent}/{name}")
        };
        workspace.create_file(&chunk_path, content)?;
        chunks.push(
            json!({"path":name,"bytes":content.len(),"sha256":scoring::digest(content.as_bytes())}),
        );
        start = end;
    }
    let manifest = json!({
        "storage_format":"wcode-json-chunks-v1","report_bytes":encoded.len(),
        "report_sha256":scoring::digest(encoded.as_bytes()),"chunks":chunks,
        "summary":{"contract":value["contract"],"passed":value["passed"],
            "metadata":value["metadata"],"dimensions":value["dimensions"]}
    });
    workspace.create_file(path, &serde_json::to_string_pretty(&manifest)?)?;
    Ok(())
}

fn persist(value: &Value) -> Result<String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = format!(
        "target/wcode-capability-{stamp}-{}.json",
        std::process::id()
    );
    persist_report(&controls::report_workspace()?, &path, value)?;
    Ok(path)
}

#[test]
#[ignore = "explicit capability benchmark; emits complete JSON before asserting; timing is descriptive"]
fn wcode_capability_benchmark() {
    let repeats = std::env::var("WCODE_BENCHMARK_SAMPLES")
        .ok()
        .map(|s| {
            s.parse::<usize>()
                .expect("WCODE_BENCHMARK_SAMPLES must be an integer")
        })
        .unwrap_or(3);
    let include_context = std::env::var("WCODE_BENCHMARK_INDEX_ONLY").ok().as_deref() != Some("1");
    let value =
        collect(repeats, include_context).expect("benchmark collection failed before persistence");
    let path = persist(&value).expect("benchmark report could not be persisted");
    println!(
        "WCODE_CAPABILITY_REPORT {}",
        json!({"json":path,"passed":value["passed"],
        "dimensions":value["dimensions"],"source_stable_during_run":value["metadata"]["source_stable_during_run"]})
    );
    assert!(
        value["passed"] == true,
        "capability regression: full results saved to {path}"
    );
}
