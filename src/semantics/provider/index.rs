use super::*;
use std::collections::{HashMap, HashSet};

pub(super) async fn build_provider_import(
    sessions: &SemanticSessionPool,
    workspace: &Workspace,
    provider: ProviderCandidate,
    executable: &Path,
    files: &[PreparedSemanticSource],
    max_symbols: usize,
    input: (String, GraphProviderCoverage),
) -> Result<(GraphProviderImport, SemanticProviderRun, bool)> {
    let (revision, mut coverage) = input;
    let handle = sessions.handle(workspace, provider, executable)?;
    handle.ensure_started(workspace, provider).await?;
    let mut guard = handle.lock().await;
    let session = guard
        .as_mut()
        .ok_or_else(|| anyhow!("LSP session failed to initialize"))?;
    let call_hierarchy = session
        .capabilities
        .get("callHierarchyProvider")
        .is_some_and(|value| value.as_bool().unwrap_or(!value.is_null()));
    let implementation_resolution = session
        .capabilities
        .get("implementationProvider")
        .is_some_and(|value| value.as_bool().unwrap_or(!value.is_null()));
    let open_paths = files
        .iter()
        .map(|source| source.source.path.clone())
        .collect::<BTreeSet<_>>();
    session.retain_documents(&open_paths).await?;

    let mut nodes = BTreeMap::<String, GraphImportNode>::new();
    let mut edges = Vec::<GraphImportEdge>::new();
    let mut edge_keys = HashSet::<(String, String, EdgeKind)>::new();
    let mut node_by_location = HashMap::<(String, u64, u64), String>::new();
    let mut source_sha_by_path = files
        .iter()
        .map(|prepared| {
            (
                prepared.source.path.clone(),
                Some(prepared.source.sha256.clone()),
            )
        })
        .collect::<HashMap<_, _>>();
    let mut document_uris = Vec::<String>::with_capacity(files.len());
    let mut symbol_positions = Vec::new();
    coverage.call_hierarchy = call_hierarchy;
    coverage.implementation_resolution = implementation_resolution;

    for prepared in files {
        if nodes.len() >= max_symbols {
            coverage::mark_truncated(&mut coverage, "symbol_limit");
            break;
        }
        let source = &prepared.source;
        let language = prepared.language;
        let (uri, _) = match session.sync_document(workspace, source, language).await {
            Ok(result) => result,
            Err(_) => {
                coverage.files_failed += 1;
                coverage::failure(
                    &mut coverage,
                    &source.path,
                    "document synchronization failed",
                );
                continue;
            }
        };
        let uri_index = document_uris.len();
        let result = match session
            .request(
                "textDocument/documentSymbol",
                json!({"textDocument":{"uri":uri}}),
            )
            .await
        {
            Ok(value) => value,
            Err(_) => {
                coverage.files_failed += 1;
                coverage.document_symbol_queries_failed += 1;
                coverage::failure(&mut coverage, &source.path, "documentSymbol request failed");
                continue;
            }
        };
        if !result.is_null() && !result.is_array() {
            coverage.files_failed += 1;
            coverage.document_symbol_queries_failed += 1;
            coverage::failure(
                &mut coverage,
                &source.path,
                "documentSymbol returned an invalid result",
            );
            continue;
        }
        let mut symbols = Vec::new();
        if flatten_document_symbols(&result, &source.path, None, &mut symbols) > 0 {
            coverage.files_failed += 1;
            coverage.document_symbol_queries_failed += 1;
            coverage::failure(
                &mut coverage,
                &source.path,
                "documentSymbol omitted malformed symbols",
            );
        } else {
            coverage.files_indexed += 1;
        }
        for symbol in symbols {
            if nodes.len() >= max_symbols {
                coverage::mark_truncated(&mut coverage, "symbol_limit");
                break;
            }
            let id = semantic_node_id(
                provider.id,
                &symbol.path,
                symbol.line,
                symbol.character,
                &symbol.name,
            );
            node_by_location
                .entry((symbol.path.clone(), symbol.line, symbol.character))
                .or_insert_with(|| id.clone());
            let mut attributes = BTreeMap::new();
            attributes.insert("path".into(), json!(symbol.path));
            attributes.insert("source_sha256".into(), json!(source.sha256.as_str()));
            attributes.insert("name".into(), json!(symbol.name));
            attributes.insert("qualified_name".into(), json!(symbol.qualified_name));
            attributes.insert("lsp_kind".into(), json!(symbol.kind));
            attributes.insert("line".into(), json!(symbol.line + 1));
            attributes.insert("character".into(), json!(symbol.character + 1));
            nodes.entry(id.clone()).or_insert(GraphImportNode {
                id: id.clone(),
                kind: lsp_node_kind(symbol.kind),
                label: symbol.qualified_name.clone(),
                attributes,
            });
            symbol_positions.push((id, uri_index, symbol.line, symbol.character, symbol.kind));
        }
        document_uris.push(uri);
    }

    coverage.call_candidates = symbol_positions
        .iter()
        .filter(|(_, _, _, _, kind)| call_hierarchy_candidate(*kind))
        .count();
    coverage.implementation_candidates = symbol_positions
        .iter()
        .filter(|(_, _, _, _, kind)| implementation_candidate(*kind))
        .count();
    if coverage.call_candidates > MAX_PROVIDER_RELATION_SYMBOLS.min(max_symbols) && call_hierarchy {
        coverage::mark_truncated(&mut coverage, "call_candidate_limit");
    }
    if coverage.implementation_candidates > MAX_PROVIDER_RELATION_SYMBOLS.min(max_symbols)
        && implementation_resolution
    {
        coverage::mark_truncated(&mut coverage, "implementation_candidate_limit");
    }
    if !call_hierarchy && coverage.call_candidates > 0 {
        coverage.unsupported.push("call_hierarchy".to_owned());
    }
    if !implementation_resolution && coverage.implementation_candidates > 0 {
        coverage.unsupported.push("implementations".to_owned());
    }
    if call_hierarchy {
        for (from_id, uri_index, line, character, _) in symbol_positions
            .iter()
            .filter(|(_, _, _, _, kind)| call_hierarchy_candidate(*kind))
            .take(MAX_PROVIDER_RELATION_SYMBOLS.min(max_symbols))
        {
            if edges.len() >= MAX_PROVIDER_EDGES {
                coverage::mark_truncated(&mut coverage, "edge_limit");
                break;
            }
            let uri = &document_uris[*uri_index];
            let source_path = nodes
                .get(from_id)
                .and_then(|node| node.attributes.get("path"))
                .and_then(Value::as_str)
                .unwrap_or(".")
                .to_owned();
            coverage.call_queries += 1;
            let prepared = match session
                .request(
                    "textDocument/prepareCallHierarchy",
                    json!({
                        "textDocument":{"uri":uri},
                        "position":{"line":line,"character":character}
                    }),
                )
                .await
            {
                Ok(value) => value,
                Err(_) => {
                    coverage.call_queries_failed += 1;
                    coverage.call_prepare_queries_failed += 1;
                    coverage::failure(
                        &mut coverage,
                        &source_path,
                        "prepareCallHierarchy request failed",
                    );
                    continue;
                }
            };
            if prepared.is_null() || prepared.as_array().is_some_and(Vec::is_empty) {
                continue;
            }
            let Some(item) = prepared
                .as_array()
                .filter(|items| items.len() == 1)
                .and_then(|items| items.first())
                .cloned()
            else {
                coverage.call_queries_failed += 1;
                coverage.call_prepare_queries_failed += 1;
                coverage::failure(
                    &mut coverage,
                    &source_path,
                    "prepareCallHierarchy returned ambiguous or invalid items",
                );
                continue;
            };
            match call_hierarchy_node(workspace, provider.id, &item, &mut source_sha_by_path) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    coverage.relation_targets_excluded += 1;
                    continue;
                }
                Err(_) => {
                    coverage.call_queries_failed += 1;
                    coverage.call_prepare_queries_failed += 1;
                    coverage.relation_targets_failed += 1;
                    coverage::failure(
                        &mut coverage,
                        &source_path,
                        "prepareCallHierarchy returned malformed or unreadable item",
                    );
                    continue;
                }
            }
            let outgoing = match session
                .request("callHierarchy/outgoingCalls", json!({"item":item}))
                .await
            {
                Ok(value) => value,
                Err(_) => {
                    coverage.call_queries_failed += 1;
                    coverage.call_outgoing_queries_failed += 1;
                    coverage::failure(&mut coverage, &source_path, "outgoingCalls request failed");
                    continue;
                }
            };
            if !outgoing.is_null() && !outgoing.is_array() {
                coverage.call_queries_failed += 1;
                coverage.call_outgoing_queries_failed += 1;
                coverage::failure(
                    &mut coverage,
                    &source_path,
                    "outgoingCalls returned an invalid result",
                );
                continue;
            }
            let failed_before = coverage.relation_targets_failed;
            for call in outgoing.as_array().into_iter().flatten() {
                if edges.len() >= MAX_PROVIDER_EDGES {
                    coverage::mark_truncated(&mut coverage, "edge_limit");
                    break;
                }
                let target_node = match call
                    .get("to")
                    .ok_or_else(|| anyhow!("missing outgoing call target"))
                    .and_then(|target| {
                        call_hierarchy_node(workspace, provider.id, target, &mut source_sha_by_path)
                    }) {
                    Ok(Some(node)) => node,
                    Ok(None) => {
                        coverage.relation_targets_excluded += 1;
                        continue;
                    }
                    Err(_) => {
                        coverage.relation_targets_failed += 1;
                        coverage::failure(
                            &mut coverage,
                            &source_path,
                            "outgoingCalls omitted malformed or unreadable target",
                        );
                        continue;
                    }
                };
                let to_id = target_node.id.clone();
                if !nodes.contains_key(&to_id) && nodes.len() >= max_symbols {
                    coverage::mark_truncated(&mut coverage, "symbol_limit");
                    continue;
                }
                if let Some(location) = graph_import_node_location(&target_node) {
                    node_by_location
                        .entry(location)
                        .or_insert_with(|| to_id.clone());
                }
                nodes.entry(to_id.clone()).or_insert(target_node);
                if from_id != &to_id
                    && edge_keys.insert((from_id.clone(), to_id.clone(), EdgeKind::Calls))
                {
                    edges.push(GraphImportEdge {
                        from: from_id.clone(),
                        to: to_id,
                        kind: EdgeKind::Calls,
                    });
                }
            }
            if coverage.relation_targets_failed > failed_before {
                coverage.call_queries_failed += 1;
                coverage.call_outgoing_queries_failed += 1;
            }
        }
    }

    if implementation_resolution {
        for (interface_id, uri_index, line, character, _) in symbol_positions
            .iter()
            .filter(|(_, _, _, _, kind)| implementation_candidate(*kind))
            .take(MAX_PROVIDER_RELATION_SYMBOLS.min(max_symbols))
        {
            if edges.len() >= MAX_PROVIDER_EDGES {
                coverage::mark_truncated(&mut coverage, "edge_limit");
                break;
            }
            let Some(interface) = nodes.get(interface_id).cloned() else {
                continue;
            };
            let uri = &document_uris[*uri_index];
            let source_path = interface
                .attributes
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or(".")
                .to_owned();
            coverage.implementation_queries += 1;
            let implementations = match session
                .request(
                    "textDocument/implementation",
                    json!({
                        "textDocument":{"uri":uri},
                        "position":{"line":line,"character":character}
                    }),
                )
                .await
            {
                Ok(value) => value,
                Err(_) => {
                    coverage.implementation_queries_failed += 1;
                    coverage::failure(&mut coverage, &source_path, "implementation request failed");
                    continue;
                }
            };
            let resolved = match implementation_locations(workspace, &implementations) {
                Ok(resolved) => resolved,
                Err(_) => {
                    coverage.implementation_queries_failed += 1;
                    coverage::failure(
                        &mut coverage,
                        &source_path,
                        "implementation returned an invalid result",
                    );
                    continue;
                }
            };
            let failed_before = coverage.relation_targets_failed;
            coverage.relation_targets_excluded += resolved.excluded;
            coverage.relation_targets_failed += resolved.invalid;
            if resolved.invalid > 0 {
                coverage::failure(
                    &mut coverage,
                    &source_path,
                    "implementation omitted malformed or unreadable targets",
                );
            }
            for (path, target_line, target_character) in resolved.locations {
                if edges.len() >= MAX_PROVIDER_EDGES {
                    coverage::mark_truncated(&mut coverage, "edge_limit");
                    break;
                }
                let existing_target = node_by_location
                    .get(&(path.clone(), target_line, target_character))
                    .cloned();
                let target_id = existing_target.unwrap_or_else(|| {
                    semantic_node_id(
                        provider.id,
                        &path,
                        target_line,
                        target_character,
                        &interface.label,
                    )
                });
                if !nodes.contains_key(&target_id) {
                    if nodes.len() >= max_symbols {
                        coverage::mark_truncated(&mut coverage, "symbol_limit");
                        continue;
                    }
                    let source_sha256 = source_sha_by_path
                        .entry(path.clone())
                        .or_insert_with(|| {
                            workspace
                                .load_source(&path)
                                .ok()
                                .map(|source| source.sha256)
                        })
                        .clone();
                    let Some(source_sha256) = source_sha256 else {
                        coverage.relation_targets_failed += 1;
                        coverage::failure(
                            &mut coverage,
                            &source_path,
                            "implementation target source is unreadable",
                        );
                        continue;
                    };
                    let mut attributes = BTreeMap::new();
                    attributes.insert("path".into(), json!(path));
                    attributes.insert("source_sha256".into(), json!(source_sha256));
                    attributes.insert("name".into(), json!(interface.label));
                    attributes.insert("qualified_name".into(), json!(interface.label));
                    attributes.insert("line".into(), json!(target_line + 1));
                    attributes.insert("character".into(), json!(target_character + 1));
                    nodes.insert(
                        target_id.clone(),
                        GraphImportNode {
                            id: target_id.clone(),
                            kind: interface.kind,
                            label: format!("implementation of {}", interface.label),
                            attributes,
                        },
                    );
                    node_by_location.insert(
                        (path.clone(), target_line, target_character),
                        target_id.clone(),
                    );
                }
                if target_id != *interface_id
                    && edge_keys.insert((
                        target_id.clone(),
                        interface_id.clone(),
                        EdgeKind::Implements,
                    ))
                {
                    edges.push(GraphImportEdge {
                        from: target_id,
                        to: interface_id.clone(),
                        kind: EdgeKind::Implements,
                    });
                }
            }
            if coverage.relation_targets_failed > failed_before {
                coverage.implementation_queries_failed += 1;
            }
        }
    }

    if nodes.is_empty() {
        bail!(
            "LSP server returned no semantic document symbols ({} files indexed, {} failed)",
            coverage.files_indexed,
            coverage.files_failed
        );
    }
    if coverage::input_state(workspace, &coverage.scope, false)?.input_fingerprint
        != coverage.input_fingerprint
    {
        bail!("workspace inputs changed during LSP indexing; retry the request");
    }
    coverage::finish(&mut coverage);
    let truncated = coverage.truncated;
    let import = GraphProviderImport {
        provider: format!("lsp:{}", provider.id),
        precision: GraphPrecision::Semantic,
        revision: revision.clone(),
        coverage: Some(coverage.clone()),
        nodes: nodes.into_values().collect(),
        edges,
    };
    import.validate()?;
    let languages = files
        .iter()
        .map(|source| source.language)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let run = SemanticProviderRun {
        provider: import.provider.clone(),
        languages,
        files: coverage.files_indexed,
        nodes: import.nodes.len(),
        edges: import.edges.len(),
        call_hierarchy,
        implementation_resolution,
        cached: false,
        revision,
        coverage,
    };
    Ok((import, run, truncated))
}

fn graph_import_node_location(node: &GraphImportNode) -> Option<(String, u64, u64)> {
    Some((
        node.attributes.get("path")?.as_str()?.to_owned(),
        node.attributes.get("line")?.as_u64()?.checked_sub(1)?,
        node.attributes.get("character")?.as_u64()?.checked_sub(1)?,
    ))
}
