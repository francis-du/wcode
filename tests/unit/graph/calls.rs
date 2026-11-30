use super::*;

#[test]
fn graph_budget_ambiguity_cross_file_is_not_erased_by_truncation() {
    let dir = tempfile::tempdir().unwrap();
    for (path, source) in [
        ("a_target.rs", "pub fn shared_feature() {}\n"),
        ("b_caller.rs", "pub fn invoke() { shared_feature(); }\n"),
        ("z_shadow.rs", "pub fn shared_feature() {}\n"),
    ] {
        fs::write(dir.path().join(path), source).unwrap();
    }
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    for budget in [3, 2] {
        let snapshot = index
            .software_graph_from_paths(
                &workspace,
                vec![
                    "a_target.rs".into(),
                    "b_caller.rs".into(),
                    "z_shadow.rs".into(),
                ],
                false,
                budget,
                &HashSet::new(),
                &HashSet::new(),
            )
            .unwrap();
        assert_eq!(snapshot.truncated, budget < 3);
        assert!(
            !snapshot
                .graph
                .edges
                .iter()
                .any(|edge| edge.kind == EdgeKind::Calls),
            "budget={budget}: an omitted homonym cannot manufacture a unique call target"
        );
    }
}

#[test]
fn graph_budget_qualified_same_file_does_not_redirect_to_unqualified_homonym() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "fn helper() {}\nfn invoke() { hidden::helper(); }\nmod hidden { pub fn helper() {} }\n",
    )
    .unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    for budget in [100, 2] {
        let snapshot = index
            .software_graph("demo", &workspace, ".", 10, budget)
            .unwrap();
        let calls = snapshot
            .graph
            .edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::Calls)
            .collect::<Vec<_>>();
        assert!(
            calls
                .iter()
                .all(|edge| snapshot.graph.nodes[&edge.to].label == "hidden::helper"),
            "budget={budget}: a truncated nested homonym must not redirect a call"
        );
        assert_eq!(calls.len(), usize::from(budget == 100));
    }
}

#[test]
fn graph_budget_ambiguity_omitted_inner_caller_is_not_attributed_to_parent() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "fn wrapper() {\n    fn inner() { helper(); }\n}\nfn helper() {}\n",
    )
    .unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    let mut priorities = HashSet::new();
    for name in ["wrapper", "helper"] {
        let found = index
            .find_symbol("demo", &workspace, name, ".", None, 10)
            .unwrap();
        priorities.insert(found["results"][0]["id"].as_str().unwrap().to_owned());
    }
    let snapshot = index
        .software_graph_from_paths(
            &workspace,
            vec!["main.rs".into()],
            false,
            2,
            &priorities,
            &HashSet::new(),
        )
        .unwrap();
    assert!(snapshot.truncated);
    assert!(
        !snapshot
            .graph
            .edges
            .iter()
            .any(|edge| edge.kind == EdgeKind::Calls),
        "the omitted inner function owns the call, not the retained wrapper"
    );
}

#[test]
fn graph_budget_ambiguity_preserves_explicit_cross_file_target() {
    let dir = tempfile::tempdir().unwrap();
    for (path, source) in [
        ("a_target.rs", "pub fn shared_feature() {}\n"),
        (
            "b_caller.rs",
            "pub fn invoke() { a_target::shared_feature(); }\n",
        ),
        ("z_shadow.rs", "pub fn shared_feature() {}\n"),
    ] {
        fs::write(dir.path().join(path), source).unwrap();
    }
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    for budget in [3, 2] {
        let snapshot = index
            .software_graph_from_paths(
                &workspace,
                vec![
                    "a_target.rs".into(),
                    "b_caller.rs".into(),
                    "z_shadow.rs".into(),
                ],
                false,
                budget,
                &HashSet::new(),
                &HashSet::new(),
            )
            .unwrap();
        let calls = snapshot
            .graph
            .edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::Calls)
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 1, "budget={budget}: keep the qualified target");
        assert_eq!(
            snapshot.graph.nodes[&calls[0].to].attributes["path"],
            "a_target.rs"
        );
        assert_eq!(calls[0].provenance.precision, GraphPrecision::Syntax);
    }
}

#[test]
fn software_graph_reuses_indexed_symbols_and_marks_syntax_precision() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("engine.rs"),
        "fn helper() -> u8 { 1 }\nfn compute() -> u8 { helper() }\n",
    )
    .unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();

    let snapshot = index
        .software_graph("demo", &workspace, ".", 100, 100)
        .unwrap();
    assert_eq!(snapshot.provider, "tree-sitter");
    assert_eq!(snapshot.precision, GraphPrecision::Syntax);
    assert_eq!(snapshot.files_indexed, 1);
    assert!(!snapshot.truncated);

    let file = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.kind == NodeKind::File)
        .unwrap();
    let helper = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.label == "helper")
        .unwrap();
    let compute = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.label == "compute")
        .unwrap();
    assert_eq!(helper.provenance.precision, GraphPrecision::Syntax);
    assert!(snapshot.graph.edges.iter().any(|edge| {
        edge.kind == EdgeKind::Defines && edge.from == file.id && edge.to == helper.id
    }));
    assert!(snapshot.graph.edges.iter().any(|edge| {
        edge.kind == EdgeKind::Calls && edge.from == compute.id && edge.to == helper.id
    }));
}

#[test]
fn software_graph_resolves_imported_cross_file_calls_at_syntax_precision() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("helper.rs"),
        "pub fn helper() -> u8 { 1 }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "use helper::helper;\nfn compute() -> u8 { helper() }\n",
    )
    .unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();

    let snapshot = index
        .software_graph("demo", &workspace, ".", 100, 100)
        .unwrap();
    let helper = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.label == "helper")
        .unwrap();
    let compute = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.label == "compute")
        .unwrap();
    let edge = snapshot
        .graph
        .edges
        .iter()
        .find(|edge| {
            edge.kind == EdgeKind::Calls && edge.from == compute.id && edge.to == helper.id
        })
        .expect("unique cross-file call edge");
    assert_eq!(edge.provenance.precision, GraphPrecision::Syntax);
    assert_eq!(
        edge.provenance.provider,
        "tree-sitter/rust-import-resolution"
    );
}

#[test]
fn software_graph_does_not_guess_untyped_receiver_method_calls() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "struct Worker;\nimpl Worker { fn flush(&self) {} }\nstruct Cache;\nfn run(cache: &Cache) { cache.flush(); }\n",
    )
    .unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();

    let snapshot = index
        .software_graph("demo", &workspace, ".", 100, 100)
        .unwrap();
    let flush = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.label == "Worker::flush")
        .or_else(|| {
            snapshot
                .graph
                .nodes
                .values()
                .find(|node| node.label == "flush")
        })
        .unwrap();
    let run = snapshot
        .graph
        .nodes
        .values()
        .find(|node| node.label == "run")
        .unwrap();
    assert!(
        !snapshot.graph.edges.iter().any(|edge| {
            edge.kind == EdgeKind::Calls && edge.from == run.id && edge.to == flush.id
        }),
        "syntax-only graph must not infer receiver type from a unique method name"
    );
}

fn graph_fixture(sources: &[(&str, &str)]) -> SoftwareGraphSnapshot {
    let dir = tempfile::tempdir().unwrap();
    for (path, source) in sources {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    CodeIndex::new()
        .unwrap()
        .software_graph("calls", &workspace, ".", 100, 200)
        .unwrap()
}

fn has_call(graph: &SoftwareGraphSnapshot, from: (&str, &str), to: (&str, &str)) -> bool {
    graph.graph.edges.iter().any(|edge| {
        edge.kind == EdgeKind::Calls
            && graph.graph.nodes[&edge.from].attributes["path"] == from.0
            && graph.graph.nodes[&edge.from].label == from.1
            && graph.graph.nodes[&edge.to].attributes["path"] == to.0
            && graph.graph.nodes[&edge.to].label == to.1
    })
}

#[test]
fn ast_call_resolution_preserves_direct_calls_but_rejects_long_line_receivers() {
    let source = r#"
function join() {}
function receiver() { const xs = ["PADDING"]; return xs.join(""); }
function direct() { return join(); }
function textDoesNotChangeResolution() { const marker = ".join"; return join(); }
"#
    .replace("PADDING", &"x".repeat(400));
    let graph = graph_fixture(&[("main.js", &source)]);
    assert!(!has_call(
        &graph,
        ("main.js", "receiver"),
        ("main.js", "join")
    ));
    assert!(has_call(&graph, ("main.js", "direct"), ("main.js", "join")));
    assert!(has_call(
        &graph,
        ("main.js", "textDoesNotChangeResolution"),
        ("main.js", "join"),
    ));
}

#[test]
fn ast_call_resolution_rejects_cross_language_names_and_external_associated_calls() {
    let graph = graph_fixture(&[
        (
            "main.rs",
            "fn entry() { foreign(); TcpListener::bind(\"address\"); }\n",
        ),
        (
            "helper.js",
            "function foreign() {}\nfunction outer() { const bind = () => 1; bind(); }\n",
        ),
    ]);
    assert!(graph
        .graph
        .edges
        .iter()
        .filter(|edge| edge.kind == EdgeKind::Calls)
        .all(|edge| {
            graph.graph.nodes[&edge.from].attributes["language"]
                == graph.graph.nodes[&edge.to].attributes["language"]
        }));
    assert!(!has_call(
        &graph,
        ("main.rs", "entry"),
        ("helper.js", "outer.bind")
    ));
    assert!(has_call(
        &graph,
        ("helper.js", "outer"),
        ("helper.js", "outer.bind")
    ));
}

#[test]
fn ast_call_resolution_keeps_nested_scope_and_shadowing() {
    let graph = graph_fixture(&[(
        "main.js",
        "function helper() {}\nfunction outer() { function helper() {} helper(); }\nfunction other() { helper(); }\nfunction isolated() { function localOnly() {} localOnly(); }\nfunction outside() { localOnly(); }\n",
    )]);
    assert!(has_call(
        &graph,
        ("main.js", "outer"),
        ("main.js", "outer.helper")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "other"),
        ("main.js", "helper")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "isolated"),
        ("main.js", "isolated.localOnly")
    ));
    assert!(!has_call(
        &graph,
        ("main.js", "outside"),
        ("main.js", "isolated.localOnly")
    ));
}

#[test]
fn ast_call_resolution_uses_rust_paths_import_aliases_and_import_scope() {
    let main = r#"
fn qualified() { let padding = "PADDING"; alpha::helper(); }
fn bare() { helper(); }
fn scoped() { use alpha::helper as only_here; only_here(); }
fn outside() { only_here(); }
"#
    .replace("PADDING", &"x".repeat(400));
    let graph = graph_fixture(&[
        ("main.rs", &main),
        ("alpha.rs", "pub fn helper() {}\n"),
        ("beta.rs", "pub fn helper() {}\n"),
        (
            "imported.rs",
            "use alpha::{helper as renamed};\nfn imported() { renamed(); }\n",
        ),
        (
            "glob.rs",
            "use alpha::*;\nfn imported_glob() { helper(); }\n",
        ),
    ]);
    for (path, caller) in [
        ("main.rs", "qualified"),
        ("main.rs", "scoped"),
        ("imported.rs", "imported"),
        ("glob.rs", "imported_glob"),
    ] {
        assert!(
            has_call(&graph, (path, caller), ("alpha.rs", "helper")),
            "{path}::{caller}"
        );
        assert!(!has_call(&graph, (path, caller), ("beta.rs", "helper")));
    }
    assert!(!has_call(
        &graph,
        ("main.rs", "bare"),
        ("alpha.rs", "helper")
    ));
    assert!(!has_call(
        &graph,
        ("main.rs", "outside"),
        ("alpha.rs", "helper")
    ));
}

#[test]
fn ast_call_resolution_requires_javascript_imports_and_exported_names() {
    let graph = graph_fixture(&[
        (
            "main.js",
            "import {helper as alias} from './target.js';\nimport * as ns from './target.js';\nimport defaultAlias from './target.js';\nfunction named() { alias(); }\nfunction namespaced() { ns.helper(); }\nfunction defaultCall() { defaultAlias(); }\nfunction invisible() { implementation(); }\n",
        ),
        (
            "target.js",
            "function implementation() {}\nexport {implementation as helper};\nexport default function defaultFn() {}\n",
        ),
        ("unrelated.js", "export function implementation() {}\n"),
    ]);
    assert!(has_call(
        &graph,
        ("main.js", "named"),
        ("target.js", "implementation")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "namespaced"),
        ("target.js", "implementation")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "defaultCall"),
        ("target.js", "defaultFn")
    ));
    assert!(!has_call(
        &graph,
        ("main.js", "invisible"),
        ("target.js", "implementation")
    ));
    assert!(!has_call(
        &graph,
        ("main.js", "named"),
        ("unrelated.js", "implementation")
    ));
}

#[test]
fn ast_call_resolution_php_queries_keep_local_static_and_required_calls() {
    let graph = graph_fixture(&[
        (
            "main.php",
            "<?php\nrequire_once __DIR__ . '/remote.php';\nfunction helper() {}\nclass Util { public static function helper() {} }\nfunction local_call() { helper(); }\nfunction static_call() { Util::helper(); }\nfunction imported_call() { remote(); }\nfunction external_call() { External::remote(); }\nfunction receiver_call($client) { $client->remote(); }\n",
        ),
        ("remote.php", "<?php function remote() {}\n"),
        ("unrelated.php", "<?php function remote() {}\n"),
    ]);
    assert!(has_call(
        &graph,
        ("main.php", "local_call"),
        ("main.php", "helper")
    ));
    assert!(has_call(
        &graph,
        ("main.php", "static_call"),
        ("main.php", "Util::helper")
    ));
    assert!(has_call(
        &graph,
        ("main.php", "imported_call"),
        ("remote.php", "remote")
    ));
    for caller in ["external_call", "receiver_call"] {
        assert!(!has_call(
            &graph,
            ("main.php", caller),
            ("remote.php", "remote")
        ));
        assert!(!has_call(
            &graph,
            ("main.php", caller),
            ("unrelated.php", "remote")
        ));
    }
    assert!(!has_call(
        &graph,
        ("main.php", "imported_call"),
        ("unrelated.php", "remote")
    ));
}

#[test]
fn ast_call_resolution_php_namespaces_do_not_alias_global_function_names() {
    let graph = graph_fixture(&[
        (
            "main.php",
            "<?php namespace Right; require './left.php'; function invoke() { target(); }\n",
        ),
        ("left.php", "<?php namespace Left; function target() {}\n"),
    ]);
    assert!(!graph
        .graph
        .edges
        .iter()
        .any(|edge| edge.kind == EdgeKind::Calls));
}

#[test]
fn ast_call_resolution_go_preserves_receiver_names_and_package_visibility() {
    let source = "package demo\ntype Alpha struct{}\ntype Beta struct{}\nfunc (a *Alpha) Run() { shared() }\nfunc (b Beta) Run() { shared() }\nfunc entry() {\n shared()\n unrelated()\n var a Alpha\n a.Run()\n}\n";
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.go"), source).unwrap();
    let workspace = Workspace::new(dir.path(), false, false).unwrap();
    let index = CodeIndex::new().unwrap();
    let outline = index
        .file_outline("go", &workspace, "main.go", 100)
        .unwrap();
    let names = outline["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|symbol| symbol["name"] == "Run")
        .map(|symbol| symbol["qualified_name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(names, BTreeSet::from(["Alpha.Run", "Beta.Run"]));

    let graph = graph_fixture(&[
        ("main.go", source),
        ("helper.go", "package demo\nfunc shared() {}\n"),
        (
            "external_test.go",
            "package demo_test\nfunc shared() {}\nfunc unrelated() {}\n",
        ),
        ("other/helper.go", "package demo\nfunc shared() {}\n"),
    ]);
    for caller in ["Alpha.Run", "Beta.Run", "entry"] {
        assert!(has_call(
            &graph,
            ("main.go", caller),
            ("helper.go", "shared")
        ));
        assert!(!has_call(
            &graph,
            ("main.go", caller),
            ("external_test.go", "shared")
        ));
        assert!(!has_call(
            &graph,
            ("main.go", caller),
            ("other/helper.go", "shared")
        ));
    }
    assert!(!has_call(
        &graph,
        ("main.go", "entry"),
        ("external_test.go", "unrelated")
    ));
    assert!(!has_call(
        &graph,
        ("main.go", "entry"),
        ("main.go", "Alpha.Run")
    ));
    assert!(!has_call(
        &graph,
        ("main.go", "entry"),
        ("main.go", "Beta.Run")
    ));
}

#[test]
fn ast_call_resolution_respects_parameter_shadowing_without_losing_direct_calls() {
    let graph = graph_fixture(&[
        (
            "main.rs",
            "fn target() {}\nfn invoke(target: fn()) { target(); }\nfn direct() { target(); }\n",
        ),
        (
            "main.go",
            "package demo\nfunc target() {}\nfunc invoke(target func()) { target() }\nfunc direct() { target() }\n",
        ),
        (
            "main.js",
            "import {target} from './dep.js';\nimport * as ns from './dep.js';\nfunction invoke(target) { target(); }\nfunction direct() { target(); }\nfunction shadowNamespace(ns) { ns.helper(); }\nfunction directNamespace() { ns.helper(); }\nfunction defaultValue(value = target) { target(); }\n",
        ),
        ("dep.js", "export function target() {}\nexport function helper() {}\n"),
    ]);
    for path in ["main.rs", "main.go"] {
        assert!(!has_call(&graph, (path, "invoke"), (path, "target")));
        assert!(has_call(&graph, (path, "direct"), (path, "target")));
    }
    assert!(!has_call(
        &graph,
        ("main.js", "invoke"),
        ("dep.js", "target")
    ));
    assert!(!has_call(
        &graph,
        ("main.js", "shadowNamespace"),
        ("dep.js", "helper")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "direct"),
        ("dep.js", "target")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "directNamespace"),
        ("dep.js", "helper")
    ));
    assert!(has_call(
        &graph,
        ("main.js", "defaultValue"),
        ("dep.js", "target")
    ));
}

#[test]
fn ast_call_resolution_distinguishes_php_namespace_functions_from_static_methods() {
    let graph = graph_fixture(&[(
        "main.php",
        "<?php namespace Util { function helper() {} }\nnamespace { function valid() { \\Util\\helper(); } function invalid() { Util::helper(); } }\n",
    )]);
    assert!(
        has_call(&graph, ("main.php", "valid"), ("main.php", "Util::helper")),
        "PHP namespace call must resolve: nodes={:?}; edges={:?}",
        graph
            .graph
            .nodes
            .values()
            .map(|node| &node.label)
            .collect::<Vec<_>>(),
        graph.graph.edges,
    );
    assert!(!has_call(
        &graph,
        ("main.php", "invalid"),
        ("main.php", "Util::helper")
    ));
}

#[test]
fn ast_call_resolution_rust_self_super_and_module_visibility() {
    let graph = graph_fixture(&[
        (
            "main.rs",
            "use dep::external;\nfn target() {}\nfn root_call() { external(); }\nmod inner { pub fn target() {} pub fn invoke() { self::target(); } mod child { pub fn upward() { super::target(); } } }\nmod isolated { pub fn invalid() { target(); external(); } }\n",
        ),
        ("dep.rs", "pub fn external() {}\n"),
    ]);
    assert!(has_call(
        &graph,
        ("main.rs", "inner::invoke"),
        ("main.rs", "inner::target")
    ));
    assert!(has_call(
        &graph,
        ("main.rs", "inner::child::upward"),
        ("main.rs", "inner::target")
    ));
    assert!(has_call(
        &graph,
        ("main.rs", "root_call"),
        ("dep.rs", "external")
    ));
    assert!(!has_call(
        &graph,
        ("main.rs", "isolated::invalid"),
        ("main.rs", "target")
    ));
    assert!(!has_call(
        &graph,
        ("main.rs", "isolated::invalid"),
        ("dep.rs", "external")
    ));
}

#[test]
fn ast_call_resolution_python_attribute_is_not_a_bare_function() {
    let graph = graph_fixture(&[(
        "main.py",
        "def helper():\n    return 1\n\ndef receiver(obj):\n    return obj.helper()\n\ndef direct():\n    return helper()\n",
    )]);
    assert!(has_call(
        &graph,
        ("main.py", "direct"),
        ("main.py", "helper")
    ));
    assert!(!has_call(
        &graph,
        ("main.py", "receiver"),
        ("main.py", "helper")
    ));

    let graph = graph_fixture(&[
        (
            "pkg/decoder.py",
            "def decode_frame():\n    return 1\n",
        ),
        (
            "other/decoder.py",
            "def decode_frame():\n    return 2\n",
        ),
        (
            "pkg/server.py",
            "from .decoder import decode_frame as decode\ndef imported():\n    return decode()\ndef shadowed(decode):\n    return decode()\ndef typed_shadowed(decode: object):\n    return decode()\ndef default_shadowed(decode=None):\n    return decode()\ndef default_value(other=decode):\n    return decode()\ndef variadic_shadowed(*decode):\n    return decode()\ndef keyword_shadowed(**decode):\n    return decode()\ndef receiver(obj):\n    return obj.decode()\n",
        ),
        (
            "pkg/nested/caller.py",
            "from ..decoder import decode_frame\ndef parent_relative():\n    return decode_frame()\n",
        ),
        (
            "pkg/local.py",
            "def local_import():\n    from .decoder import decode_frame\n    return decode_frame()\ndef outside():\n    return decode_frame()\n",
        ),
        (
            "pkg/unbound.py",
            "def unbound():\n    return decode_frame()\n",
        ),
        (
            "pkg/absolute.py",
            "from decoder import decode_frame\ndef absolute():\n    return decode_frame()\n",
        ),
        (
            "pkg/star.py",
            "from .decoder import *\ndef wildcard():\n    return decode_frame()\n",
        ),
        (
            "pkg/classes.py",
            "class Loader:\n    from .decoder import decode_frame\n    def method(self):\n        return decode_frame()\n",
        ),
    ]);
    for from in [
        ("pkg/server.py", "imported"),
        ("pkg/server.py", "default_value"),
        ("pkg/nested/caller.py", "parent_relative"),
        ("pkg/local.py", "local_import"),
    ] {
        assert!(
            has_call(&graph, from, ("pkg/decoder.py", "decode_frame")),
            "{from:?}"
        );
        assert!(
            !has_call(&graph, from, ("other/decoder.py", "decode_frame")),
            "{from:?}"
        );
    }
    for from in [
        ("pkg/server.py", "shadowed"),
        ("pkg/server.py", "typed_shadowed"),
        ("pkg/server.py", "default_shadowed"),
        ("pkg/server.py", "variadic_shadowed"),
        ("pkg/server.py", "keyword_shadowed"),
        ("pkg/server.py", "receiver"),
        ("pkg/local.py", "outside"),
        ("pkg/unbound.py", "unbound"),
        ("pkg/absolute.py", "absolute"),
        ("pkg/star.py", "wildcard"),
        ("pkg/classes.py", "Loader.method"),
    ] {
        assert!(
            graph
                .graph
                .nodes
                .values()
                .any(|node| { node.attributes["path"] == from.0 && node.label == from.1 }),
            "negative-case caller must be indexed: {from:?}"
        );
        assert!(
            !has_call(&graph, from, ("pkg/decoder.py", "decode_frame")),
            "{from:?}"
        );
    }
}
