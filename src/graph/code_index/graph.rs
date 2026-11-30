use super::*;

// Reserve the bounded graph budget across the whole input, not one file at a
// time. Exact targets precede their callers; unrelated definitions only use
// what remains. A large early file cannot starve a later explicit target.
pub(super) fn select_graph_definitions<'a>(
    records: &'a [Arc<FileRecord>],
    max_symbols: usize,
    priority_symbol_ids: &HashSet<String>,
    priority_symbol_names: &HashSet<String>,
) -> Vec<HashSet<&'a str>> {
    let mut selected = vec![HashSet::new(); records.len()];
    let mut remaining = max_symbols;

    for phase in 0..2 {
        if remaining == 0 {
            break;
        }
        if (phase == 0 && priority_symbol_ids.is_empty())
            || (phase == 1 && priority_symbol_names.is_empty())
        {
            continue;
        }
        for (file_index, record) in records.iter().enumerate() {
            for symbol in &record.symbols {
                if remaining == 0 {
                    break;
                }
                let candidate = match phase {
                    0 if symbol.is_definition && priority_symbol_ids.contains(&symbol.id) => {
                        Some(symbol)
                    }
                    1 if !symbol.is_definition
                        && symbol.kind == "call"
                        && priority_symbol_names.contains(&symbol.name)
                        && !has_untyped_receiver(symbol) =>
                    {
                        record
                            .symbols
                            .iter()
                            .filter(|definition| {
                                definition.is_definition
                                    && definition.start_byte <= symbol.start_byte
                                    && definition.end_byte >= symbol.end_byte
                            })
                            .min_by_key(|definition| {
                                definition.end_byte.saturating_sub(definition.start_byte)
                            })
                    }
                    _ => None,
                };
                if let Some(candidate) = candidate {
                    if selected[file_index].insert(candidate.id.as_str()) {
                        remaining -= 1;
                    }
                }
            }
        }
    }

    // Exact entries keep their directly observed call endpoints ahead of
    // unrelated definitions. Only one hop is reserved, after all exact entries
    // and requested callers; the same hard budget and call resolution apply.
    if remaining > 0 && !priority_symbol_ids.is_empty() {
        let targets_by_name = call_target_index(records.iter().map(Arc::as_ref));
        let file_indices = records
            .iter()
            .enumerate()
            .map(|(index, record)| (record.path.as_str(), index))
            .collect::<HashMap<_, _>>();
        'files: for (file_index, record) in records.iter().enumerate() {
            let definitions = record
                .symbols
                .iter()
                .filter(|symbol| symbol.is_definition)
                .collect::<Vec<_>>();
            for call in record
                .symbols
                .iter()
                .filter(|symbol| !symbol.is_definition && symbol.kind == "call")
            {
                if has_untyped_receiver(call) {
                    continue;
                }
                let Some(caller) = definitions
                    .iter()
                    .copied()
                    .filter(|symbol| {
                        symbol.start_byte <= call.start_byte && symbol.end_byte >= call.end_byte
                    })
                    .min_by_key(|symbol| symbol.end_byte.saturating_sub(symbol.start_byte))
                else {
                    continue;
                };
                if !priority_symbol_ids.contains(&caller.id)
                    || !selected[file_index].contains(caller.id.as_str())
                {
                    continue;
                }
                let targets = candidate_call_targets(record, call, &targets_by_name);
                // Reserve only the same target that edge construction can
                // resolve; budget fallback must not bypass scope checks.
                let target = resolve_call_target(record, call, &targets)
                    .map(|(target_record, target, _)| (target_record, target));
                if let Some((target_record, target)) = target {
                    let target_index = file_indices[target_record.path.as_str()];
                    if selected[target_index].insert(target.id.as_str()) {
                        remaining -= 1;
                        if remaining == 0 {
                            break 'files;
                        }
                    }
                }
            }
        }
    }

    // Fill the non-priority budget fairly across files. A sequential fill lets
    // one large early file consume the entire remaining budget, leaving later
    // modules with only their file node in the Code Graph. Round-robin keeps
    // the total bound unchanged while giving every indexed file a chance to
    // contribute definitions before any one file receives its next symbol.
    let mut cursors = vec![0usize; records.len()];
    while remaining > 0 {
        let mut progressed = false;
        for (file_index, record) in records.iter().enumerate() {
            while cursors[file_index] < record.symbols.len() {
                let symbol = &record.symbols[cursors[file_index]];
                cursors[file_index] += 1;
                if !symbol.is_definition || selected[file_index].contains(symbol.id.as_str()) {
                    continue;
                }
                selected[file_index].insert(symbol.id.as_str());
                remaining -= 1;
                progressed = true;
                break;
            }
            if remaining == 0 {
                break;
            }
        }
        if !progressed {
            break;
        }
    }
    selected
}

// This private builder emits unique definition edges and explicitly deduplicated
// call edges. software_graph_from_paths validates the complete graph once;
// per-edge add_edge validation would repeatedly rescan the growing edge list.
pub(super) fn append_file_graph(
    graph: &mut SoftwareGraph,
    record: &FileRecord,
    selected: &HashSet<&str>,
) -> Result<usize> {
    let _cpu = crate::resource::cpu_work(crate::resource::WorkClass::Interactive);
    let provenance = graph_provenance(record);
    let file_id = format!("file:{}", record.path);
    let mut file_attributes = BTreeMap::new();
    file_attributes.insert("path".to_owned(), json!(record.path));
    file_attributes.insert("language".to_owned(), json!(record.language.as_str()));
    file_attributes.insert("sha256".to_owned(), json!(record.sha256));
    file_attributes.insert("source_bytes".to_owned(), json!(record.source_bytes));
    file_attributes.insert("line_count".to_owned(), json!(record.line_count));
    file_attributes.insert(
        "generated_source".to_owned(),
        json!(record.generated_source),
    );
    file_attributes.insert("parse_errors".to_owned(), json!(record.parse_errors));
    graph.add_node(GraphNode {
        id: file_id.clone(),
        kind: NodeKind::File,
        label: record.path.clone(),
        attributes: file_attributes,
        provenance: provenance.clone(),
    })?;

    // Budgeting controls emitted nodes, not the evidence used to resolve calls.
    // Omitted homonyms and nested callers still make selected targets ambiguous.
    let all_definitions = record
        .symbols
        .iter()
        .filter(|symbol| symbol.is_definition)
        .collect::<Vec<_>>();
    let definitions = all_definitions
        .iter()
        .copied()
        .filter(|symbol| selected.contains(symbol.id.as_str()))
        .collect::<Vec<_>>();
    let targets_by_name = call_target_index(std::iter::once(record));
    for symbol in &definitions {
        let node_id = graph_symbol_id(symbol);
        let mut attributes = BTreeMap::new();
        attributes.insert("path".to_owned(), json!(symbol.path));
        attributes.insert("name".to_owned(), json!(symbol.name));
        attributes.insert("qualified_name".to_owned(), json!(symbol.qualified_name));
        attributes.insert("signature".to_owned(), json!(symbol.signature));
        attributes.insert("symbol_kind".to_owned(), json!(symbol.kind));
        attributes.insert(
            "source_kind".to_owned(),
            json!(normalized_source_kind(symbol)),
        );
        attributes.insert("language".to_owned(), json!(symbol.language));
        attributes.insert("range".to_owned(), serde_json::to_value(&symbol.range)?);
        graph.add_node(GraphNode {
            id: node_id.clone(),
            kind: graph_node_kind(symbol),
            label: symbol.qualified_name.clone(),
            attributes,
            provenance: provenance.clone(),
        })?;
        graph.edges.push(GraphEdge {
            from: file_id.clone(),
            to: node_id,
            kind: EdgeKind::Defines,
            provenance: provenance.clone(),
        });
    }

    let included = definitions
        .iter()
        .map(|symbol| symbol.id.as_str())
        .collect::<HashSet<_>>();
    let mut call_edges = HashSet::new();
    for call in record
        .symbols
        .iter()
        .filter(|symbol| !symbol.is_definition && symbol.kind == "call")
    {
        if has_untyped_receiver(call) {
            continue;
        }
        let Some(caller) = all_definitions
            .iter()
            .copied()
            .filter(|symbol| {
                symbol.start_byte <= call.start_byte && symbol.end_byte >= call.end_byte
            })
            .min_by_key(|symbol| symbol.end_byte.saturating_sub(symbol.start_byte))
        else {
            continue;
        };
        let targets = candidate_call_targets(record, call, &targets_by_name);
        let Some((_, target, _)) = resolve_call_target(record, call, &targets) else {
            continue;
        };
        if caller.id == target.id
            || !included.contains(caller.id.as_str())
            || !included.contains(target.id.as_str())
            || !call_edges.insert((caller.id.as_str(), target.id.as_str()))
        {
            continue;
        }
        graph.edges.push(GraphEdge {
            from: graph_symbol_id(caller),
            to: graph_symbol_id(target),
            kind: EdgeKind::Calls,
            provenance: provenance.clone(),
        });
    }

    Ok(definitions.len())
}

pub(super) fn append_cross_file_call_edges(
    graph: &mut SoftwareGraph,
    records: &[Arc<FileRecord>],
) -> Result<()> {
    // Omitted definitions still participate in name resolution; output budgets
    // must not manufacture uniqueness or erase an imported alias.
    let targets_by_name = call_target_index(records.iter().map(Arc::as_ref));

    let mut existing = graph
        .edges
        .iter()
        .filter(|edge| edge.kind == EdgeKind::Calls)
        .map(|edge| (edge.from.clone(), edge.to.clone()))
        .collect::<HashSet<_>>();

    for record in records {
        let _cpu = crate::resource::cpu_work(crate::resource::WorkClass::Interactive);
        let definitions = record
            .symbols
            .iter()
            .filter(|symbol| symbol.is_definition)
            .collect::<Vec<_>>();
        for call in record
            .symbols
            .iter()
            .filter(|symbol| !symbol.is_definition && symbol.kind == "call")
        {
            if has_untyped_receiver(call) {
                continue;
            }
            let Some(caller) = definitions
                .iter()
                .copied()
                .filter(|symbol| {
                    symbol.start_byte <= call.start_byte && symbol.end_byte >= call.end_byte
                })
                .min_by_key(|symbol| symbol.end_byte.saturating_sub(symbol.start_byte))
            else {
                continue;
            };
            let targets = candidate_call_targets(record, call, &targets_by_name);
            let Some((target_record, target, provider)) =
                resolve_call_target(record, call, &targets)
            else {
                continue;
            };
            if record.path == target_record.path {
                continue;
            }
            let from = graph_symbol_id(caller);
            let to = graph_symbol_id(target);
            if from == to
                || !graph.nodes.contains_key(&from)
                || !graph.nodes.contains_key(&to)
                || !existing.insert((from.clone(), to.clone()))
            {
                continue;
            }
            graph.edges.push(GraphEdge {
                from,
                to,
                kind: EdgeKind::Calls,
                provenance: GraphProvenance {
                    provider: provider.to_owned(),
                    precision: GraphPrecision::Syntax,
                    revision: format!(
                        "caller:{};target:{}",
                        &record.sha256[..record.sha256.len().min(64)],
                        &target_record.sha256[..target_record.sha256.len().min(64)]
                    ),
                },
            });
        }
    }
    Ok(())
}

fn call_target_index<'a>(
    records: impl Iterator<Item = &'a FileRecord>,
) -> HashMap<&'a str, Vec<(&'a FileRecord, &'a CodeSymbol)>> {
    let mut index = HashMap::<&str, Vec<(&FileRecord, &CodeSymbol)>>::new();
    for record in records {
        for symbol in record.symbols.iter().filter(|symbol| symbol.is_definition) {
            index
                .entry(&symbol.name)
                .or_default()
                .push((record, symbol));
            for (exported, local) in &record.exports {
                if local == &symbol.qualified_name && exported != &symbol.name {
                    index.entry(exported).or_default().push((record, symbol));
                }
            }
        }
    }
    index
}

fn candidate_call_targets<'a>(
    record: &FileRecord,
    call: &CodeSymbol,
    index: &HashMap<&str, Vec<(&'a FileRecord, &'a CodeSymbol)>>,
) -> Vec<(&'a FileRecord, &'a CodeSymbol)> {
    let mut names = vec![call.name.as_str()];
    for import in &record.imports {
        if import.alias.as_deref() != Some(call.name.as_str()) {
            continue;
        }
        match record.language {
            LanguageId::Rust => {
                if let Some(name) = import.source.rsplit("::").next() {
                    names.push(name);
                }
            }
            LanguageId::JavaScript
            | LanguageId::TypeScript
            | LanguageId::Tsx
            | LanguageId::Python => {
                if let Some(name) = import.name.as_deref() {
                    names.push(name);
                }
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter_map(|name| index.get(name))
        .flatten()
        .copied()
        .filter(|(_, target)| seen.insert(target.id.as_str()))
        .collect()
}

fn resolve_call_target<'a>(
    record: &FileRecord,
    call: &CodeSymbol,
    targets: &[(&'a FileRecord, &'a CodeSymbol)],
) -> Option<(&'a FileRecord, &'a CodeSymbol, &'static str)> {
    let path = call.reference_path.as_deref()?;
    let reference = if record.language == LanguageId::Php {
        if path.starts_with("::") {
            path.trim_start_matches("::").to_owned()
        } else if let Some(namespace) = &call.container_hint {
            format!("{namespace}::{path}")
        } else {
            path.to_owned()
        }
    } else {
        path.to_owned()
    };
    let compatible = |target: &&(&FileRecord, &CodeSymbol)| {
        compatible_languages(record.language, target.0.language)
            && (record.language != LanguageId::Php
                || php_call_form_matches(call, target.0, target.1))
    };
    if path.contains("::") || record.language == LanguageId::Php {
        let provider = if record.language == LanguageId::Rust {
            "tree-sitter/rust-path-resolution"
        } else {
            "tree-sitter/qualified-import-resolution"
        };
        return unique_call_target(targets.iter().filter(compatible).copied().filter(
            |(target_record, target)| {
                qualified_target_matches(record, call, &reference, target_record, target)
                    || import_resolves_call(record, call, &reference, target_record, target)
            },
        ))
        .map(|(target_record, target)| (target_record, target, provider));
    }

    // The closest visible lexical definition shadows a wider declaration.
    // A closure or nested function must never escape its containing scope.
    let mut local = targets
        .iter()
        .filter(compatible)
        .copied()
        .filter_map(|(target_record, target)| {
            local_target_scope(record, call, target_record, target)
                .map(|scope| (scope, target_record, target))
        })
        .collect::<Vec<_>>();
    local.sort_unstable_by_key(|(scope, _, _)| *scope);
    if let Some((scope, target_record, target)) = local.first().copied() {
        if local.get(1).is_none_or(|candidate| candidate.0 != scope) {
            return Some((target_record, target, "tree-sitter"));
        }
        return None;
    }

    if let Some((target_record, target)) =
        unique_call_target(targets.iter().filter(compatible).copied().filter(
            |(target_record, target)| {
                import_resolves_call(record, call, &reference, target_record, target)
            },
        ))
    {
        let provider = if record.language == LanguageId::Rust {
            "tree-sitter/rust-import-resolution"
        } else {
            "tree-sitter/import-resolution"
        };
        return Some((target_record, target, provider));
    }

    // Go files in one directory and package share top-level declarations.
    // Other languages require an explicit path/import; a unique leaf name in
    // the scanned subset is not evidence of cross-file visibility.
    if record.language != LanguageId::Go || record.package.is_none() {
        return None;
    }
    unique_call_target(targets.iter().filter(compatible).copied().filter(
        |(target_record, target)| {
            target_record.path != record.path
                && same_source_directory(record, target_record)
                && target.container.is_none()
                && !is_nested_definition(target_record, target)
                && record.package == target_record.package
        },
    ))
    .map(|(target_record, target)| (target_record, target, "tree-sitter/go-package-resolution"))
}

fn import_resolves_call(
    record: &FileRecord,
    call: &CodeSymbol,
    reference: &str,
    target_record: &FileRecord,
    target: &CodeSymbol,
) -> bool {
    if is_nested_definition(target_record, target) {
        return false;
    }
    record.imports.iter().any(|import| {
        if call.start_byte < import.scope.0 || call.end_byte > import.scope.1 {
            return false;
        }
        let parts = reference.split("::").collect::<Vec<_>>();
        match record.language {
            LanguageId::Rust => {
                if rust_inline_module_scope(record, import.scope.0, import.scope.1)
                    != rust_inline_module_scope(record, call.start_byte, call.end_byte)
                {
                    return false;
                }
                let qualified = match import.alias.as_deref() {
                    Some(alias) if parts.first() == Some(&alias) => {
                        let tail = parts[1..].join("::");
                        if tail.is_empty() {
                            import.source.clone()
                        } else {
                            format!("{}::{tail}", import.source)
                        }
                    }
                    None if parts.len() == 1 => format!("{}::{reference}", import.source),
                    _ => return false,
                };
                qualified_target_matches(record, call, &qualified, target_record, target)
            }
            LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx => {
                if !imported_file_matches(record, target_record, &import.source, true)
                    || import.alias.as_deref() != parts.first().copied()
                {
                    return false;
                }
                let (exported, rest) = if let Some(name) = import.name.as_deref() {
                    (name, &parts[1..])
                } else if parts.len() >= 2 {
                    (parts[1], &parts[2..])
                } else {
                    return false;
                };
                let Some(local) = target_record.exports.get(exported) else {
                    return false;
                };
                let target_name = if rest.is_empty() {
                    local.clone()
                } else {
                    format!("{local}.{}", rest.join("."))
                };
                target.qualified_name == target_name
            }
            LanguageId::Python => {
                parts.len() == 1
                    && import.alias.as_deref() == Some(reference)
                    && target.container.is_none()
                    && import.name.as_deref() == Some(target.name.as_str())
                    && python_imported_file_matches(record, target_record, &import.source)
            }
            LanguageId::Php => {
                imported_file_matches(record, target_record, &import.source, false)
                    && target.qualified_name.replace('\\', "::") == reference
            }
            _ => false,
        }
    })
}

fn python_imported_file_matches(record: &FileRecord, target: &FileRecord, source: &str) -> bool {
    let level = source
        .chars()
        .take_while(|character| *character == '.')
        .count();
    if level == 0 {
        return false;
    }
    let prefix = "../".repeat(level - 1);
    let module = source[level..].replace('.', "/");
    if !module.is_empty()
        && imported_file_matches(record, target, &format!("{prefix}{module}.py"), false)
    {
        return true;
    }
    let initializer = if module.is_empty() {
        format!("{prefix}__init__.py")
    } else {
        format!("{prefix}{module}/__init__.py")
    };
    imported_file_matches(record, target, &initializer, false)
}

fn imported_file_matches(
    record: &FileRecord,
    target: &FileRecord,
    source: &str,
    javascript: bool,
) -> bool {
    if source.starts_with('/') || (javascript && !source.starts_with('.')) {
        return false;
    }
    let mut components = Path::new(&record.path)
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .to_string_lossy()
        .split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if components.pop().is_none() {
                    return false;
                }
            }
            _ => components.push(part.to_owned()),
        }
    }
    let path = components.join("/");
    if path == target.path {
        return true;
    }
    javascript
        && Path::new(&path).extension().is_none()
        && ["js", "mjs", "cjs", "ts", "tsx", "mts", "cts"]
            .iter()
            .any(|extension| {
                target.path == format!("{path}.{extension}")
                    || target.path == format!("{path}/index.{extension}")
            })
}

fn unique_call_target<'a>(
    mut candidates: impl Iterator<Item = (&'a FileRecord, &'a CodeSymbol)>,
) -> Option<(&'a FileRecord, &'a CodeSymbol)> {
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

fn compatible_languages(left: LanguageId, right: LanguageId) -> bool {
    left == right
        || (matches!(
            left,
            LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx
        ) && matches!(
            right,
            LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx
        ))
}

fn same_source_directory(left: &FileRecord, right: &FileRecord) -> bool {
    Path::new(&left.path).parent() == Path::new(&right.path).parent()
}

fn enclosing_definition<'a>(record: &'a FileRecord, target: &CodeSymbol) -> Option<&'a CodeSymbol> {
    record
        .symbols
        .iter()
        .filter(|parent| {
            parent.is_definition
                && parent.id != target.id
                && parent.start_byte <= target.start_byte
                && parent.end_byte >= target.end_byte
        })
        .min_by_key(|parent| parent.end_byte.saturating_sub(parent.start_byte))
}

fn is_nested_definition(record: &FileRecord, target: &CodeSymbol) -> bool {
    enclosing_definition(record, target)
        .is_some_and(|parent| matches!(parent.kind.as_str(), "function" | "method"))
}

fn local_target_scope(
    record: &FileRecord,
    call: &CodeSymbol,
    target_record: &FileRecord,
    target: &CodeSymbol,
) -> Option<usize> {
    if record.path != target_record.path || call.name != target.name {
        return None;
    }
    if record.language == LanguageId::Rust
        && rust_inline_module_scope(record, call.start_byte, call.end_byte)
            != rust_inline_module_scope(target_record, target.start_byte, target.end_byte)
    {
        return None;
    }
    if let Some(parent) = enclosing_definition(target_record, target) {
        if parent.start_byte > call.start_byte || parent.end_byte < call.end_byte {
            return None;
        }
        if matches!(
            parent.kind.as_str(),
            "class" | "interface" | "type" | "trait"
        ) && !matches!(
            record.language,
            LanguageId::Java | LanguageId::CSharp | LanguageId::Ruby
        ) {
            return None;
        }
        return Some(parent.end_byte.saturating_sub(parent.start_byte));
    }
    target.container.is_none().then_some(usize::MAX)
}

fn qualified_target_matches(
    record: &FileRecord,
    call: &CodeSymbol,
    reference: &str,
    target_record: &FileRecord,
    target: &CodeSymbol,
) -> bool {
    if is_nested_definition(target_record, target) {
        return false;
    }
    if record.path == target_record.path
        && reference == target.qualified_name.replace('\\', "::")
        && matches!(record.language, LanguageId::Rust | LanguageId::Php)
    {
        return true;
    }
    if record.language != LanguageId::Rust {
        return false;
    }

    let mut target_path = rust_module_path(&target_record.path);
    target_path.extend(target.qualified_name.split("::").map(str::to_owned));
    let parts = reference.split("::").map(str::to_owned).collect::<Vec<_>>();
    let mut relative = rust_module_path(&record.path);
    relative.extend(rust_inline_module_scope(
        record,
        call.start_byte,
        call.end_byte,
    ));
    let mut start = 0usize;
    match parts.first().map(String::as_str) {
        Some("crate") => {
            relative.clear();
            start = 1;
        }
        Some("self") => start = 1,
        Some("super") => {
            while parts.get(start).is_some_and(|part| part == "super") {
                if relative.pop().is_none() {
                    return false;
                }
                start += 1;
            }
        }
        _ => {
            if parts == target_path {
                return true;
            }
        }
    }
    relative.extend(parts[start..].iter().cloned());
    relative == target_path
}

fn php_call_form_matches(call: &CodeSymbol, record: &FileRecord, target: &CodeSymbol) -> bool {
    let method = target.kind == "method"
        || enclosing_definition(record, target)
            .is_some_and(|parent| matches!(parent.kind.as_str(), "class" | "interface" | "trait"));
    call.static_call == method
}

fn rust_inline_module_scope(record: &FileRecord, start: usize, end: usize) -> Vec<String> {
    record
        .symbols
        .iter()
        .filter(|symbol| {
            symbol.is_definition
                && symbol.kind == "module"
                && symbol.start_byte <= start
                && symbol.end_byte >= end
        })
        .min_by_key(|symbol| symbol.end_byte.saturating_sub(symbol.start_byte))
        .map(|symbol| {
            symbol
                .qualified_name
                .split("::")
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn rust_module_path(path: &str) -> Vec<String> {
    let mut parts = path
        .trim_end_matches(".rs")
        .split('/')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if parts.first().is_some_and(|part| part == "src") {
        parts.remove(0);
    }
    if parts
        .last()
        .is_some_and(|part| matches!(part.as_str(), "lib" | "main" | "mod"))
    {
        parts.pop();
    }
    parts
}

fn has_untyped_receiver(call: &CodeSymbol) -> bool {
    call.reference_path.is_none()
}

pub(super) fn graph_provenance(record: &FileRecord) -> GraphProvenance {
    GraphProvenance {
        provider: "tree-sitter".to_owned(),
        precision: GraphPrecision::Syntax,
        revision: format!("sha256:{}", record.sha256),
    }
}

pub(super) fn graph_symbol_id(symbol: &CodeSymbol) -> String {
    format!("symbol:{}", symbol.id)
}

fn normalized_source_kind(symbol: &CodeSymbol) -> &str {
    if symbol.language == "rust" && matches!(symbol.kind.as_str(), "class" | "interface") {
        let has_keyword = |keyword: &str| {
            symbol
                .signature
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .any(|part| part == keyword)
        };
        if has_keyword("struct") {
            return "struct";
        }
        if has_keyword("trait") {
            return "trait";
        }
        if has_keyword("enum") {
            return "enum";
        }
    }
    symbol.kind.as_str()
}

pub(super) fn graph_node_kind(symbol: &CodeSymbol) -> NodeKind {
    match normalized_source_kind(symbol) {
        "function" | "method" => NodeKind::Function,
        "module" => NodeKind::Module,
        "struct" => NodeKind::Struct,
        "trait" => NodeKind::Trait,
        "class" => NodeKind::Class,
        "enum" => NodeKind::Enum,
        "interface" => NodeKind::Interface,
        _ => NodeKind::Symbol,
    }
}

pub(super) fn definition_count(record: &FileRecord) -> usize {
    record
        .symbols
        .iter()
        .filter(|symbol| symbol.is_definition)
        .count()
}
