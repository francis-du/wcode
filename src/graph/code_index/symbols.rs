use super::*;

pub(super) fn remove_file_record(state: &mut IndexState, key: &FileKey) {
    if let Some(record) = state.files.remove(key) {
        let mut exact_keys = HashSet::new();
        for symbol in &record.symbols {
            if state.symbol_files.get(&symbol.id) == Some(key) {
                state.symbol_files.remove(&symbol.id);
            }
            if symbol.is_definition {
                exact_keys.insert(symbol.name.to_ascii_lowercase());
                exact_keys.insert(symbol.qualified_name.to_ascii_lowercase());
            }
        }
        for exact_key in exact_keys {
            let remove_entry = state
                .exact_symbol_files
                .get_mut(&exact_key)
                .is_some_and(|files| {
                    files.remove(key);
                    files.is_empty()
                });
            if remove_entry {
                state.exact_symbol_files.remove(&exact_key);
            }
        }
    }
    state.file_access.remove(key);
    state.ast_cache.remove(key);
}

pub(super) fn prune_ast_cache(state: &mut IndexState) {
    let limits = crate::resource::limits();
    prune_ast_cache_to(
        state,
        limits.ast_file_limit().min(MAX_AST_CACHE_FILES),
        limits.ast_byte_limit(),
    );
}

pub(super) fn prune_ast_cache_to(state: &mut IndexState, file_limit: usize, byte_limit: usize) {
    let file_limit = file_limit.max(1);
    let byte_limit = byte_limit.max(1);
    let mut remaining_bytes = ast_cache_bytes(state);
    if state.ast_cache.len() <= file_limit && remaining_bytes <= byte_limit {
        return;
    }

    // Sort eviction candidates once. The previous loop rescanned the whole
    // cache both for total bytes and the oldest entry after every eviction,
    // making memory-pressure trimming quadratic in the cache size.
    let mut candidates = state
        .ast_cache
        .iter()
        .map(|(key, entry)| {
            (
                entry.last_used,
                key.clone(),
                entry.source_bytes.saturating_mul(3),
            )
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable_by_key(|(last_used, _, _)| *last_used);

    let mut remaining_files = state.ast_cache.len();
    for (_, key, bytes) in candidates {
        if remaining_files <= file_limit && remaining_bytes <= byte_limit {
            break;
        }
        if state.ast_cache.remove(&key).is_some() {
            remaining_files = remaining_files.saturating_sub(1);
            remaining_bytes = remaining_bytes.saturating_sub(bytes);
        }
    }
}

pub(super) fn prune_file_cache(state: &mut IndexState, target: usize) {
    let target = target.max(1);
    let excess = state.files.len().saturating_sub(target);
    if excess == 0 {
        return;
    }

    // Access stamps are stable for this trim pass, so rank once instead of
    // finding the minimum again after every removal.
    let mut candidates = state
        .files
        .keys()
        .map(|key| {
            (
                state.file_access.get(key).copied().unwrap_or_default(),
                key.clone(),
            )
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable_by_key(|(last_used, _)| *last_used);
    for (_, key) in candidates.into_iter().take(excess) {
        remove_file_record(state, &key);
    }
}

fn ast_cache_bytes(state: &IndexState) -> usize {
    state
        .ast_cache
        .values()
        .map(|entry| entry.source_bytes.saturating_mul(3))
        .sum()
}

pub(super) fn matching_symbols_many(
    record: &FileRecord,
    queries: &[String],
    kind: Option<&str>,
) -> Vec<(usize, u8, CodeSymbol)> {
    // Rank every keyword before materializing a candidate. An early broad
    // term must not duplicate or outrank a later exact definition.
    // Path evidence depends only on the file, so score it once per query
    // instead of once per symbol in the record.
    let path_scores = queries
        .iter()
        .map(|query| path_symbol_score(&record.path, query))
        .collect::<Vec<_>>();
    record
        .symbols
        .iter()
        .filter(|symbol| symbol.is_definition)
        .filter(|symbol| kind.is_none_or(|kind| symbol.kind.eq_ignore_ascii_case(kind)))
        .filter_map(|symbol| {
            queries
                .iter()
                .enumerate()
                .filter_map(|(index, query)| {
                    symbol_score(symbol, query)
                        .or(path_scores[index])
                        .map(|score| (score.saturating_sub(1), index, score))
                })
                .min()
                .map(|(_, index, score)| (index, score, symbol.clone()))
        })
        .collect()
}

pub(super) fn matching_symbols(
    record: &FileRecord,
    query: &str,
    kind: Option<&str>,
) -> Vec<(u8, CodeSymbol)> {
    record
        .symbols
        .iter()
        .filter(|symbol| symbol.is_definition)
        .filter(|symbol| kind.is_none_or(|kind| symbol.kind.eq_ignore_ascii_case(kind)))
        .filter_map(|symbol| {
            symbol_score(symbol, query)
                .filter(|score| *score < 4)
                .map(|score| (score, symbol.clone()))
        })
        .collect()
}

pub(super) fn path_symbol_score(path: &str, query: &str) -> Option<u8> {
    let leaf = symbol_query_leaf(query).trim();
    if leaf.chars().count() < 3 {
        return None;
    }
    path.split(['/', '\\', '.', '_', '-'])
        .any(|part| part.eq_ignore_ascii_case(leaf))
        .then_some(5)
}

pub(super) fn symbol_score(symbol: &CodeSymbol, query: &str) -> Option<u8> {
    if symbol.name == query || symbol.qualified_name == query {
        return Some(0);
    }
    if query.is_ascii() && symbol.name.is_ascii() && symbol.qualified_name.is_ascii() {
        if symbol.name.eq_ignore_ascii_case(query)
            || symbol.qualified_name.eq_ignore_ascii_case(query)
        {
            return Some(1);
        }
        if starts_with_ascii_case_insensitive(&symbol.name, query)
            || starts_with_ascii_case_insensitive(&symbol.qualified_name, query)
        {
            return Some(2);
        }
        if contains_ascii_case_insensitive(symbol.name.as_bytes(), query.as_bytes())
            || contains_ascii_case_insensitive(symbol.qualified_name.as_bytes(), query.as_bytes())
        {
            return Some(3);
        }
        if contains_ascii_case_insensitive(symbol.signature.as_bytes(), query.as_bytes()) {
            return Some(4);
        }
        return None;
    }

    let query = query.to_lowercase();
    let name = symbol.name.to_lowercase();
    let qualified = symbol.qualified_name.to_lowercase();
    let signature = symbol.signature.to_lowercase();
    if name == query || qualified == query {
        Some(1)
    } else if name.starts_with(&query) || qualified.starts_with(&query) {
        Some(2)
    } else if name.contains(&query) || qualified.contains(&query) {
        Some(3)
    } else if signature.contains(&query) {
        Some(4)
    } else {
        None
    }
}

pub(super) fn normalize_symbol_kind(kind: &str) -> &str {
    match kind {
        "send" => "call",
        _ => kind,
    }
}

pub(super) fn semantic_extent<'tree>(
    language: LanguageId,
    node: Node<'tree>,
    kind: &str,
    is_definition: bool,
) -> Node<'tree> {
    if !is_definition
        || !matches!(language, LanguageId::C | LanguageId::Cpp)
        || !matches!(kind, "function" | "method")
    {
        return node;
    }

    let mut current = Some(node);
    while let Some(candidate) = current {
        if matches!(
            candidate.kind(),
            "function_definition" | "declaration" | "field_declaration"
        ) {
            return candidate;
        }
        if candidate.kind() == "translation_unit" {
            break;
        }
        current = candidate.parent();
    }
    node
}

pub(super) fn symbol_query_leaf(query: &str) -> &str {
    query
        .rsplit([':', '.', '#', '/', '\\'])
        .find(|segment| !segment.is_empty())
        .unwrap_or(query)
}

pub(super) fn contains_case_insensitive(content: &str, query: &str) -> bool {
    if content.contains(query) {
        return true;
    }
    if content.is_ascii() && query.is_ascii() {
        return contains_ascii_case_insensitive(content.as_bytes(), query.as_bytes());
    }
    content.to_lowercase().contains(&query.to_lowercase())
}

pub(super) fn starts_with_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
}

pub(super) fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }

    let lower = needle[0].to_ascii_lowercase();
    let upper = needle[0].to_ascii_uppercase();
    let mut offset = 0usize;
    while offset + needle.len() <= haystack.len() {
        let remaining = &haystack[offset..];
        let next = if lower == upper {
            memchr(lower, remaining)
        } else {
            memchr2(lower, upper, remaining)
        };
        let Some(relative) = next else {
            return false;
        };
        let start = offset + relative;
        let end = start + needle.len();
        if end > haystack.len() {
            return false;
        }
        if haystack[start..end].eq_ignore_ascii_case(needle) {
            return true;
        }
        offset = start + 1;
    }
    false
}

pub(super) fn assign_containers(language: LanguageId, symbols: &mut [CodeSymbol]) {
    let mut definitions = symbols
        .iter()
        .enumerate()
        .filter(|(_, symbol)| symbol.is_definition)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    definitions.sort_by(|left, right| {
        symbols[*left]
            .start_byte
            .cmp(&symbols[*right].start_byte)
            .then_with(|| symbols[*right].end_byte.cmp(&symbols[*left].end_byte))
    });

    let mut stack = Vec::<usize>::new();
    for index in definitions {
        while stack
            .last()
            .is_some_and(|parent| symbols[*parent].end_byte <= symbols[index].start_byte)
        {
            stack.pop();
        }
        let nested_parent = stack.last().copied().filter(|parent| {
            symbols[*parent].start_byte <= symbols[index].start_byte
                && symbols[*parent].end_byte >= symbols[index].end_byte
                && (symbols[*parent].start_byte != symbols[index].start_byte
                    || symbols[*parent].end_byte != symbols[index].end_byte)
        });
        let container = nested_parent
            .map(|parent| symbols[parent].qualified_name.clone())
            .or_else(|| symbols[index].container_hint.clone());
        if let Some(container) = container {
            symbols[index].container = Some(container.clone());
            symbols[index].qualified_name = format!(
                "{container}{}{}",
                language.qualifier_separator(),
                symbols[index].name
            );
        }
        stack.push(index);
    }
}

pub(super) fn syntactic_container_hint(
    language: LanguageId,
    node: Node<'_>,
    source: &str,
) -> Option<String> {
    if language == LanguageId::Php {
        // A namespace declares its own scope; it is not contained in itself.
        if node.kind() == "namespace_definition" {
            return None;
        }
        let mut current = node;
        while let Some(parent) = current.parent() {
            if parent.kind() == "namespace_definition" {
                return parent
                    .child_by_field_name("name")
                    .and_then(|name| syntax_path_text(language, name, source));
            }
            current = parent;
        }
        let mut cursor = current.walk();
        return current
            .named_children(&mut cursor)
            .take_while(|candidate| candidate.start_byte() <= node.start_byte())
            .filter(|candidate| candidate.kind() == "namespace_definition")
            .last()
            .and_then(|namespace| namespace.child_by_field_name("name"))
            .and_then(|name| syntax_path_text(language, name, source));
    }
    if language == LanguageId::Go && node.kind() == "method_declaration" {
        let receiver = node.child_by_field_name("receiver")?.named_child(0)?;
        let receiver_type = receiver.child_by_field_name("type")?;
        let name = source
            .get(receiver_type.byte_range())?
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>();
        return name
            .trim_start_matches('*')
            .split('[')
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
    }
    if language != LanguageId::Rust {
        return None;
    }
    let mut ancestor = node.parent();
    while let Some(parent) = ancestor {
        if parent.kind() == "impl_item" {
            return parent
                .child_by_field_name("type")
                .and_then(|node| source.get(node.byte_range()))
                .map(collapse_whitespace)
                .filter(|value| !value.is_empty());
        }
        ancestor = parent.parent();
    }
    None
}

// Call classification uses the actual callee node, never a display excerpt.
// Unknown/dynamic receivers remain unresolved until a semantic provider can
// establish their type. Import paths share this representation with calls.
pub(super) fn syntax_reference_path(
    language: LanguageId,
    tag_node: Node<'_>,
    name_node: Node<'_>,
    source: &str,
    kind: &str,
) -> Option<String> {
    let path = syntax_reference_target(language, tag_node, name_node, source, kind)?;
    if matches!(kind, "call" | "send")
        && parameter_shadows_reference(language, name_node, &path, source)
    {
        return None;
    }
    Some(path)
}

fn parameter_shadows_reference(
    language: LanguageId,
    node: Node<'_>,
    path: &str,
    source: &str,
) -> bool {
    if !matches!(
        language,
        LanguageId::Rust
            | LanguageId::Go
            | LanguageId::JavaScript
            | LanguageId::TypeScript
            | LanguageId::Tsx
            | LanguageId::Python
    ) || (language == LanguageId::Rust && path.contains("::"))
    {
        return false;
    }
    let name = path.split("::").next().unwrap_or(path);
    let mut ancestor = node.parent();
    while let Some(current) = ancestor {
        for field in ["parameters", "parameter", "receiver"] {
            if let Some(parameters) = current.child_by_field_name(field) {
                if parameter_pattern_binds(parameters, name, source) {
                    return true;
                }
            }
        }
        ancestor = current.parent();
    }
    false
}

fn parameter_pattern_binds(node: Node<'_>, name: &str, source: &str) -> bool {
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            source.get(node.byte_range()) == Some(name)
        }
        "parameter"
        | "required_parameter"
        | "optional_parameter"
        | "default_parameter"
        | "typed_default_parameter" => node
            .child_by_field_name("pattern")
            .or_else(|| node.child_by_field_name("name"))
            .is_some_and(|pattern| parameter_pattern_binds(pattern, name, source)),
        "assignment_pattern" => node
            .child_by_field_name("left")
            .is_some_and(|pattern| parameter_pattern_binds(pattern, name, source)),
        "pair_pattern" => node
            .child_by_field_name("value")
            .is_some_and(|pattern| parameter_pattern_binds(pattern, name, source)),
        "rest_pattern"
        | "rest_parameter"
        | "mut_pattern"
        | "reference_pattern"
        | "typed_parameter"
        | "list_splat_pattern"
        | "dictionary_splat_pattern" => node
            .named_child(0)
            .is_some_and(|pattern| parameter_pattern_binds(pattern, name, source)),
        "parameter_declaration" | "variadic_parameter_declaration" => {
            let mut cursor = node.walk();
            let found = node.named_children(&mut cursor).any(|child| {
                child.kind() == "identifier" && source.get(child.byte_range()) == Some(name)
            });
            found
        }
        "formal_parameters" | "parameters" | "parameter_list" | "closure_parameters"
        | "lambda_parameters" | "object_pattern" | "array_pattern" | "tuple_pattern"
        | "slice_pattern" => {
            let mut cursor = node.walk();
            let found = node
                .named_children(&mut cursor)
                .any(|pattern| parameter_pattern_binds(pattern, name, source));
            found
        }
        _ => false,
    }
}

fn syntax_reference_target(
    language: LanguageId,
    tag_node: Node<'_>,
    name_node: Node<'_>,
    source: &str,
    kind: &str,
) -> Option<String> {
    if kind == "import" {
        return syntax_path_text(language, tag_node, source);
    }
    if !matches!(kind, "call" | "send") {
        return None;
    }
    let mut current = name_node;
    loop {
        match current.kind() {
            "member_call_expression" | "nullsafe_member_call_expression" => return None,
            "scoped_call_expression" => {
                let scope = current.child_by_field_name("scope")?;
                let scope = syntax_path_text(language, scope, source)?;
                let name = syntax_path_text(language, name_node, source)?;
                return Some(format!("{scope}::{name}"));
            }
            "call_expression"
            | "function_call_expression"
            | "invocation_expression"
            | "function_call" => {
                let callee = current
                    .child_by_field_name("function")
                    .or_else(|| current.child_by_field_name("name"))?;
                return syntax_callee_path(language, callee, source);
            }
            "method_invocation" | "call" => {
                if let Some(function) = current.child_by_field_name("function") {
                    return syntax_callee_path(language, function, source);
                }
                if current.child_by_field_name("object").is_some()
                    || current.child_by_field_name("receiver").is_some()
                {
                    return None;
                }
                return syntax_path_text(language, name_node, source);
            }
            _ => {}
        }
        if current.id() == tag_node.id() {
            break;
        }
        current = current.parent()?;
    }
    syntax_callee_path(language, name_node, source)
}

fn syntax_callee_path(language: LanguageId, node: Node<'_>, source: &str) -> Option<String> {
    if matches!(node.kind(), "generic_function" | "template_function") {
        let function = node
            .child_by_field_name("function")
            .or_else(|| node.child_by_field_name("name"))?;
        return syntax_callee_path(language, function, source);
    }
    if node.kind() == "member_expression"
        && matches!(
            language,
            LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx
        )
    {
        let object = node.child_by_field_name("object")?;
        let property = node.child_by_field_name("property")?;
        if !matches!(object.kind(), "identifier" | "member_expression")
            || property.kind() != "property_identifier"
        {
            return None;
        }
        let object = syntax_callee_path(language, object, source)?;
        let property = syntax_path_text(language, property, source)?;
        return Some(format!("{object}::{property}"));
    }
    if matches!(
        node.kind(),
        "member_expression"
            | "field_expression"
            | "selector_expression"
            | "attribute"
            | "member_access_expression"
            | "pointer_expression"
            | "field_access"
            | "method_index_expression"
            | "dot_index_expression"
            | "variable_name"
            | "dynamic_variable_name"
    ) {
        return None;
    }
    syntax_path_text(language, node, source)
}

pub(super) fn syntax_path_text(
    language: LanguageId,
    node: Node<'_>,
    source: &str,
) -> Option<String> {
    if matches!(node.kind(), "variable_name" | "dynamic_variable_name") {
        return None;
    }
    let mut path = source
        .get(node.byte_range())?
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();
    if language == LanguageId::Php {
        path = path.replace('\\', "::");
    }
    let absolute = language == LanguageId::Php && path.starts_with("::");
    let path = path.trim_start_matches("::");
    (!path.is_empty()
        && path.split("::").all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|character| character.is_alphanumeric() || matches!(character, '_' | '$'))
        }))
    .then(|| {
        if absolute {
            format!("::{path}")
        } else {
            path.to_owned()
        }
    })
}

pub(super) fn node_range(node: Node<'_>) -> SourceRange {
    let start = node.start_position();
    let end = node.end_position();
    SourceRange {
        start_line: start.row + 1,
        start_column: start.column + 1,
        end_line: end.row + 1,
        end_column: end.column + 1,
        end_exclusive: true,
    }
}

pub(super) fn inclusive_end_line(start: Point, end: Point) -> usize {
    if end.column == 0 && end.row > start.row {
        end.row.max(1)
    } else {
        end.row + 1
    }
}

pub(super) fn line_excerpt(source: &str, byte: usize, max_chars: usize) -> String {
    let bytes = source.as_bytes();
    let byte = byte.min(bytes.len());
    let mut start = byte;
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut end = byte;
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    let line = source.get(start..end).unwrap_or_default();
    truncate_chars(&collapse_whitespace(line), max_chars)
}

pub(super) fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    let mut output = value
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    output.push('…');
    output
}

pub(super) fn symbol_id(
    root: &Path,
    path: &str,
    name: &str,
    kind: &str,
    is_definition: bool,
    start: usize,
    end: usize,
) -> String {
    let mut digest = Sha256::new();
    digest.update(root.to_string_lossy().as_bytes());
    digest.update([0]);
    digest.update(path.as_bytes());
    digest.update([0]);
    digest.update(name.as_bytes());
    digest.update([0]);
    digest.update(kind.as_bytes());
    digest.update([u8::from(is_definition)]);
    digest.update(start.to_le_bytes());
    digest.update(end.to_le_bytes());
    let encoded = format!("{:x}", digest.finalize());
    format!("ts:{}", &encoded[..24])
}
