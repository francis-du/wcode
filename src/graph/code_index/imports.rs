use super::symbols::syntax_path_text;
use super::*;

pub(super) fn extract_imports(
    language: LanguageId,
    root: Node<'_>,
    source: &str,
) -> Vec<SyntaxImport> {
    let mut imports = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        match (language, node.kind()) {
            (LanguageId::Rust, "use_declaration") => {
                if let Some(argument) = node.child_by_field_name("argument") {
                    rust_imports(argument, "", import_scope(node), source, &mut imports);
                }
            }
            (
                LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx,
                "import_statement",
            ) => javascript_imports(node, source, &mut imports),
            (LanguageId::Python, "import_from_statement") => {
                python_imports(node, source, &mut imports)
            }
            (
                LanguageId::Php,
                "require_expression"
                | "require_once_expression"
                | "include_expression"
                | "include_once_expression",
            ) => {
                let argument = node
                    .child_by_field_name("argument")
                    .or_else(|| node.named_child(0));
                if let Some(path) = argument.and_then(|argument| literal_path(argument, source)) {
                    imports.push(SyntaxImport {
                        source: path,
                        name: None,
                        alias: None,
                        scope: import_scope(node),
                    });
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        pending.extend(node.named_children(&mut cursor));
    }
    imports
}

fn import_scope(node: Node<'_>) -> (usize, usize) {
    let mut current = node;
    while let Some(parent) = current.parent() {
        current = parent;
        if matches!(
            current.kind(),
            "block"
                | "statement_block"
                | "compound_statement"
                | "declaration_list"
                | "program"
                | "source_file"
        ) {
            break;
        }
    }
    (current.start_byte(), current.end_byte())
}

fn rust_imports(
    node: Node<'_>,
    prefix: &str,
    scope: (usize, usize),
    source: &str,
    imports: &mut Vec<SyntaxImport>,
) {
    let joined = |path: &str| {
        if prefix.is_empty() {
            path.to_owned()
        } else if path == "self" {
            prefix.to_owned()
        } else {
            format!("{prefix}::{path}")
        }
    };
    match node.kind() {
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                rust_imports(child, prefix, scope, source, imports);
            }
        }
        "scoped_use_list" => {
            let path = node
                .child_by_field_name("path")
                .and_then(|path| syntax_path_text(LanguageId::Rust, path, source));
            if let (Some(path), Some(list)) = (path, node.child_by_field_name("list")) {
                rust_imports(list, &joined(&path), scope, source, imports);
            }
        }
        "use_as_clause" => {
            let path = node
                .child_by_field_name("path")
                .and_then(|path| syntax_path_text(LanguageId::Rust, path, source));
            let alias = node
                .child_by_field_name("alias")
                .and_then(|alias| syntax_path_text(LanguageId::Rust, alias, source));
            if let (Some(path), Some(alias)) = (path, alias) {
                imports.push(SyntaxImport {
                    source: joined(&path),
                    name: None,
                    alias: Some(alias),
                    scope,
                });
            }
        }
        "use_wildcard" => {
            let path = source.get(node.byte_range()).unwrap_or_default();
            let path = path
                .trim()
                .trim_end_matches('*')
                .trim_end_matches("::")
                .trim();
            let path = joined(path).trim_end_matches("::").to_owned();
            if !path.is_empty() {
                imports.push(SyntaxImport {
                    source: path,
                    name: None,
                    alias: None,
                    scope,
                });
            }
        }
        _ => {
            if let Some(path) = syntax_path_text(LanguageId::Rust, node, source) {
                let path = joined(&path);
                let alias = path.rsplit("::").next().map(str::to_owned);
                imports.push(SyntaxImport {
                    source: path,
                    name: None,
                    alias,
                    scope,
                });
            }
        }
    }
}

fn python_imports(node: Node<'_>, source: &str, imports: &mut Vec<SyntaxImport>) {
    if node.has_error() {
        return;
    }
    let Some(module) = node.child_by_field_name("module_name") else {
        return;
    };
    let Some(path) = source.get(module.byte_range()) else {
        return;
    };
    let path = path.split_whitespace().collect::<String>();
    if !path.starts_with('.') {
        // Absolute imports depend on sys.path and the environment.
        return;
    }
    let Some(parent) = node.parent() else {
        return;
    };
    let scope = match parent.kind() {
        "module" => (parent.start_byte(), parent.end_byte()),
        "block"
            if parent
                .parent()
                .is_some_and(|owner| owner.kind() == "function_definition") =>
        {
            (node.end_byte(), parent.end_byte())
        }
        // Class attributes and conditional bindings do not establish a
        // lexical import for an arbitrary call inside their source range.
        _ => return,
    };
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let (name, alias) = match child.kind() {
            "dotted_name" if child.id() != module.id() => (Some(child), None),
            "aliased_import" => (
                child.child_by_field_name("name"),
                child.child_by_field_name("alias"),
            ),
            _ => continue,
        };
        let Some(name) = name.and_then(|name| syntax_path_text(LanguageId::Python, name, source))
        else {
            continue;
        };
        let alias = alias
            .and_then(|alias| syntax_path_text(LanguageId::Python, alias, source))
            .unwrap_or_else(|| name.clone());
        imports.push(SyntaxImport {
            source: path.clone(),
            name: Some(name),
            alias: Some(alias),
            scope,
        });
    }
}

fn literal_path(mut node: Node<'_>, source: &str) -> Option<String> {
    if node.kind() == "parenthesized_expression" {
        node = node.named_child(0)?;
    }
    if node.kind() == "binary_expression" {
        let left = node.child_by_field_name("left")?;
        let right = node.child_by_field_name("right")?;
        let mut cursor = node.walk();
        let concatenation = node.children(&mut cursor).any(|child| child.kind() == ".");
        if concatenation
            && source
                .get(left.byte_range())
                .is_some_and(|value| value.eq_ignore_ascii_case("__DIR__"))
        {
            let suffix = literal_path(right, source)?;
            return suffix.starts_with('/').then(|| format!(".{suffix}"));
        }
        return None;
    }
    let text = source.get(node.byte_range())?;
    let quote = text.chars().next()?;
    if !matches!(quote, '\'' | '"') || !text.ends_with(quote) || text.len() < 2 {
        return None;
    }
    let path = &text[1..text.len() - 1];
    (!path.is_empty() && !path.contains(['\\', '$', '\n', '\r'])).then(|| path.to_owned())
}

fn javascript_imports(node: Node<'_>, source: &str, imports: &mut Vec<SyntaxImport>) {
    let Some(path) = node
        .child_by_field_name("source")
        .and_then(|value| literal_path(value, source))
    else {
        return;
    };
    let scope = import_scope(node);
    let mut pending = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "import_clause" {
            let mut clause_cursor = child.walk();
            for binding in child.named_children(&mut clause_cursor) {
                if binding.kind() == "identifier" {
                    imports.push(SyntaxImport {
                        source: path.clone(),
                        name: Some("default".to_owned()),
                        alias: source.get(binding.byte_range()).map(str::to_owned),
                        scope,
                    });
                } else {
                    pending.push(binding);
                }
            }
        }
    }
    while let Some(binding) = pending.pop() {
        if binding.kind() == "import_specifier" {
            let name = binding
                .child_by_field_name("name")
                .and_then(|name| source.get(name.byte_range()));
            let alias = binding
                .child_by_field_name("alias")
                .and_then(|alias| source.get(alias.byte_range()))
                .or(name);
            if let (Some(name), Some(alias)) = (name, alias) {
                imports.push(SyntaxImport {
                    source: path.clone(),
                    name: Some(name.to_owned()),
                    alias: Some(alias.to_owned()),
                    scope,
                });
            }
        } else if binding.kind() == "namespace_import" {
            let alias = binding
                .named_child(0)
                .and_then(|name| source.get(name.byte_range()));
            if let Some(alias) = alias {
                imports.push(SyntaxImport {
                    source: path.clone(),
                    name: None,
                    alias: Some(alias.to_owned()),
                    scope,
                });
            }
        } else {
            let mut cursor = binding.walk();
            pending.extend(binding.named_children(&mut cursor));
        }
    }
}

pub(super) fn extract_exports(
    language: LanguageId,
    root: Node<'_>,
    source: &str,
) -> HashMap<String, String> {
    let mut exports = HashMap::new();
    if !matches!(
        language,
        LanguageId::JavaScript | LanguageId::TypeScript | LanguageId::Tsx
    ) {
        return exports;
    }
    let mut cursor = root.walk();
    for node in root.named_children(&mut cursor) {
        if node.kind() != "export_statement" || node.child_by_field_name("source").is_some() {
            continue;
        }
        let mut export_cursor = node.walk();
        let is_default = node
            .children(&mut export_cursor)
            .any(|child| child.kind() == "default");
        if let Some(declaration) = node.child_by_field_name("declaration") {
            let mut declarations = vec![declaration];
            while let Some(declaration) = declarations.pop() {
                if let Some(name) = declaration
                    .child_by_field_name("name")
                    .and_then(|name| source.get(name.byte_range()))
                {
                    exports.insert(
                        if is_default { "default" } else { name }.to_owned(),
                        name.to_owned(),
                    );
                } else if matches!(
                    declaration.kind(),
                    "lexical_declaration" | "variable_declaration"
                ) {
                    let mut cursor = declaration.walk();
                    declarations.extend(declaration.named_children(&mut cursor));
                }
            }
        }
        let mut pending = vec![node];
        while let Some(binding) = pending.pop() {
            if binding.kind() == "export_specifier" {
                if let Some(name) = binding
                    .child_by_field_name("name")
                    .and_then(|name| source.get(name.byte_range()))
                {
                    let alias = binding
                        .child_by_field_name("alias")
                        .and_then(|alias| source.get(alias.byte_range()))
                        .unwrap_or(name);
                    exports.insert(alias.to_owned(), name.to_owned());
                }
            } else {
                let mut cursor = binding.walk();
                pending.extend(binding.named_children(&mut cursor));
            }
        }
    }
    exports
}
