//! Authored syntax/retrieval gold. No expected value comes from WCode output.
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const CONTRACT: &str = "wcode-capabilities-v1";
pub(super) const SEED: u64 = 20261119;

#[derive(Clone, Debug, Serialize)]
pub(super) enum Operation {
    Calls,
    GraphSymbols {
        max_files: usize,
        max_symbols: usize,
    },
    Symbols {
        query: String,
        path: String,
        limit: usize,
    },
    Text {
        query: String,
        limit: usize,
    },
}

#[derive(Clone, Debug, Serialize)]
pub(super) enum Policy {
    Exact,
    Bounded { count: usize },
    ReportIncomplete,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Case {
    pub id: String,
    pub language: String,
    pub dimension: String,
    pub files: BTreeMap<String, String>,
    pub operation: Operation,
    pub expected: BTreeSet<String>,
    pub policy: Policy,
}

pub(super) fn symbol(path: &str, name: &str) -> String {
    format!("{path}::{name}")
}

pub(super) fn edge(from_path: &str, from: &str, to_path: &str, to: &str) -> String {
    format!("{} -> {}", symbol(from_path, from), symbol(to_path, to))
}

fn case(id: &str, language: &str, files: &[(&str, &str)], expected: Vec<String>) -> Case {
    Case {
        id: id.into(),
        language: language.into(),
        dimension: "syntax_call_graph".into(),
        files: files
            .iter()
            .map(|(p, s)| (p.to_string(), s.to_string()))
            .collect(),
        operation: Operation::Calls,
        expected: expected.into_iter().collect(),
        policy: Policy::Exact,
    }
}

pub(super) fn corpus() -> Vec<Case> {
    let mut cases = Vec::new();
    for (language, extension, source) in [
        ("rust", "rs", "pub fn target() -> i32 { 7 }\npub fn invoke() -> i32 { target() }\n"),
        ("go", "go", "package fixture\nfunc target() int { return 7 }\nfunc invoke() int { return target() }\n"),
        ("php", "php", "<?php\nfunction target() { return 7; }\nfunction invoke() { return target(); }\n"),
        ("javascript", "js", "export function target() { return 7; }\nexport function invoke() { return target(); }\n"),
    ] {
        let path = format!("src/main.{extension}");
        let positive = case(&format!("{language}-local-call"), language,
            &[(&path, source)], vec![edge(&path, "invoke", &path, "target")]);
        let mut lookup = positive.clone();
        lookup.id = format!("{language}-symbol-location");
        lookup.dimension = "symbol_location".into();
        lookup.operation = Operation::Symbols { query: "target".into(), path: "src".into(), limit: 20 };
        lookup.expected = [symbol(&path, "target")].into_iter().collect();
        cases.push(positive);
        cases.push(lookup);
    }
    for (language, extension, target, invoke) in [
        ("rust", "rs",
         "pub fn target() -> i32 { 7 }\n",
         "use crate::target::target;\npub fn invoke() -> i32 { target() }\n"),
        ("go", "go",
         "package fixture\nfunc target() int { return 7 }\n",
         "package fixture\nfunc invoke() int { return target() }\n"),
        ("php", "php",
         "<?php\nfunction target() { return 7; }\n",
         "<?php\nrequire_once __DIR__ . '/target.php';\nfunction invoke() { return target(); }\n"),
        ("javascript", "js",
         "export function target() { return 7; }\n",
         "import { target } from './target.js';\nexport function invoke() { return target(); }\n"),
    ] {
        let to = format!("src/target.{extension}");
        let from = format!("src/invoke.{extension}");
        cases.push(case(&format!("{language}-cross-file-call"), language,
            &[(&to, target), (&from, invoke)], vec![edge(&from, "invoke", &to, "target")]));
    }
    cases.push(case(
        "cross-language-homonym",
        "mixed",
        &[
            ("src/caller.rs", "pub fn invoke() { foreign_target(); }\n"),
            (
                "src/decoy.js",
                "export function foreign_target() { return 7; }\n",
            ),
        ],
        vec![],
    ));
    cases.push(case(
        "rust-qualified-receiver-homonym",
        "rust",
        &[
            ("src/caller.rs", "pub fn invoke() { External::bind(); }\n"),
            ("src/decoy.rs", "pub fn bind() {}\n"),
        ],
        vec![],
    ));
    cases.push(case(
        "javascript-receiver-homonym",
        "javascript",
        &[
            (
                "src/caller.js",
                "export function invoke(client) { client.join(); }\n",
            ),
            ("src/decoy.js", "export function join() {}\n"),
        ],
        vec![],
    ));
    let long_line = format!(
        "export function invoke(client) {{ const padding = \"{}\"; client.join(); }}\n",
        "x".repeat(320)
    );
    cases.push(case(
        "javascript-long-call-line",
        "javascript",
        &[
            ("src/caller.js", &long_line),
            ("src/decoy.js", "export function join() {}\n"),
        ],
        vec![],
    ));
    cases.push(case(
        "php-instance-receiver-homonym",
        "php",
        &[
            (
                "src/caller.php",
                "<?php\nfunction invoke($client) { $client->target(); }\n",
            ),
            ("src/decoy.php", "<?php\nfunction target() {}\n"),
        ],
        vec![],
    ));
    cases.push(case(
        "php-static-receiver-homonym",
        "php",
        &[
            (
                "src/caller.php",
                "<?php\nfunction invoke() { External::target(); }\n",
            ),
            ("src/decoy.php", "<?php\nfunction target() {}\n"),
        ],
        vec![],
    ));
    cases.push(case(
        "go-package-scope-homonym",
        "go",
        &[
            ("src/a/target.go", "package unrelated\nfunc target() {}\n"),
            (
                "src/b/caller.go",
                "package fixture\nfunc invoke() { target() }\n",
            ),
        ],
        vec![],
    ));
    let mut receiver = case("go-receiver-qualified-names", "go", &[
        ("src/types.go", "package fixture\ntype Alpha struct {}\ntype Beta struct {}\nfunc (a Alpha) Run() {}\nfunc (b *Beta) Run() {}\n"),
    ], vec![symbol("src/types.go", "Alpha.Run"), symbol("src/types.go", "Beta.Run")]);
    receiver.dimension = "symbol_location".into();
    receiver.operation = Operation::Symbols {
        query: "Run".into(),
        path: "src".into(),
        limit: 20,
    };
    cases.push(receiver);

    let mut scoped = case(
        "same-name-file-scoped-location",
        "rust",
        &[
            ("src/alpha.rs", "pub fn target() {}\n"),
            ("src/beta.rs", "pub fn target() {}\n"),
            (
                "src/comment.rs",
                "// fn target() is mentioned, not defined\n",
            ),
        ],
        vec![symbol("src/alpha.rs", "target")],
    );
    scoped.dimension = "symbol_location".into();
    scoped.operation = Operation::Symbols {
        query: "target".into(),
        path: "src/alpha.rs".into(),
        limit: 20,
    };
    cases.push(scoped);
    let mut text = case(
        "exact-text-positive-and-decoy",
        "text",
        &[
            ("src/a.txt", "unique_benchmark_marker\n"),
            ("src/b.txt", "prefix unique_benchmark_marker suffix\n"),
            ("src/c.txt", "unique benchmark marker\n"),
        ],
        vec!["src/a.txt".into(), "src/b.txt".into()],
    );
    text.dimension = "text_retrieval".into();
    text.operation = Operation::Text {
        query: "unique_benchmark_marker".into(),
        limit: 20,
    };
    cases.push(text.clone());
    text.id = "text-results-limit-honesty".into();
    text.dimension = "truncation_honesty".into();
    text.operation = Operation::Text {
        query: "unique_benchmark_marker".into(),
        limit: 1,
    };
    text.policy = Policy::Bounded { count: 1 };
    cases.push(text);
    cases.extend(boundaries());
    cases
}

fn boundaries() -> Vec<Case> {
    let mut files = BTreeMap::new();
    let mut expected = BTreeSet::new();
    for n in 0..510 {
        let path = format!("src/file_{n:04}.rs");
        let name = format!("marker_{n:04}");
        files.insert(path.clone(), format!("pub fn {name}() {{}}\n"));
        expected.insert(symbol(&path, &name));
    }
    let limited = Case {
        id: "graph-510-files-budget-500".into(),
        language: "rust".into(),
        dimension: "truncation_honesty".into(),
        files,
        expected,
        operation: Operation::GraphSymbols {
            max_files: 500,
            max_symbols: 2000,
        },
        policy: Policy::Bounded { count: 500 },
    };
    let mut full = limited.clone();
    full.id = "graph-510-files-complete".into();
    full.dimension = "large_repository".into();
    full.operation = Operation::GraphSymbols {
        max_files: 600,
        max_symbols: 2000,
    };
    full.policy = Policy::Exact;
    let mut many = Case {
        id: "graph-1005-symbols-budget-1000".into(),
        language: "rust".into(),
        dimension: "truncation_honesty".into(),
        files: BTreeMap::new(),
        expected: BTreeSet::new(),
        operation: Operation::GraphSymbols {
            max_files: 20,
            max_symbols: 1000,
        },
        policy: Policy::Bounded { count: 1000 },
    };
    let mut source = String::new();
    for n in 0..1005 {
        let name = format!("marker_{n:04}");
        source.push_str(&format!("pub fn {name}() {{}}\n"));
        many.expected.insert(symbol("src/many.rs", &name));
    }
    many.files.insert("src/many.rs".into(), source);
    let mut complete = many.clone();
    complete.id = "graph-1005-symbols-complete".into();
    complete.dimension = "large_repository".into();
    complete.operation = Operation::GraphSymbols {
        max_files: 20,
        max_symbols: 2000,
    };
    complete.policy = Policy::Exact;
    let oversized = Case {
        id: "oversized-source-coverage-honesty".into(),
        language: "rust".into(),
        dimension: "truncation_honesty".into(),
        files: BTreeMap::from([
            (
                "src/huge.rs".into(),
                format!(
                    "pub fn huge_target() {{}}\n/*{}*/\n",
                    "x".repeat(1024 * 1024)
                ),
            ),
            ("src/small.rs".into(), "pub fn small_target() {}\n".into()),
        ]),
        operation: Operation::Symbols {
            query: "huge_target".into(),
            path: "src".into(),
            limit: 20,
        },
        expected: [symbol("src/huge.rs", "huge_target")].into_iter().collect(),
        policy: Policy::ReportIncomplete,
    };
    vec![limited, full, many, complete, oversized]
}
