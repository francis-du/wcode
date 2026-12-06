use std::io::{self, BufRead, Read, Write};

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let mut opened = 0u64;
    let mut changed = 0u64;
    let mut closed = 0u64;

    while let Some(body) = read_message(&mut input)? {
        let method = json_string_field(&body, "method").unwrap_or_default();
        let id = json_u64_field(&body, "id");
        match method.as_str() {
            "initialize" => {
                let Some(id) = id else { continue };
                respond(
                    &mut output,
                    &format!(
                        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"capabilities":{{"positionEncoding":"utf-8","textDocumentSync":{{"openClose":true,"change":2}},"documentSymbolProvider":true,"definitionProvider":true,"referencesProvider":true,"implementationProvider":true,"hoverProvider":true,"callHierarchyProvider":true,"renameProvider":{{"prepareProvider":true}},"codeActionProvider":{{"resolveProvider":true}}}}}}}}"#
                    ),
                )?;
            }
            "textDocument/didOpen" => {
                opened += 1;
                if let Some(uri) = json_string_field(&body, "uri") {
                    publish_diagnostics(&mut output, &uri, 1)?;
                }
            }
            "textDocument/didChange" => {
                changed += 1;
                if let Some(uri) = json_string_field(&body, "uri") {
                    let version = json_u64_field(&body, "version").unwrap_or(2);
                    publish_diagnostics(&mut output, &uri, version)?;
                }
            }
            "textDocument/didClose" => closed += 1,
            "textDocument/documentSymbol" => {
                if let Some(id) = id {
                    let uri = json_string_field(&body, "uri").unwrap_or_default();
                    if uri.contains("document_failure.rs") {
                        respond_error(&mut output, id)?;
                        continue;
                    }
                    let count = if uri.contains("many.rs") { 100 } else { 1 };
                    let mut symbols = (0..count).map(|line| {
                        let end = 3 + format!("f{line}").len();
                        let range_end = format!("fn f{line}() {{}}").len();
                        format!(r#"{{"name":"f{line}","kind":12,"range":{{"start":{{"line":{line},"character":0}},"end":{{"line":{line},"character":{range_end}}}}},"selectionRange":{{"start":{{"line":{line},"character":3}},"end":{{"line":{line},"character":{end}}}}}}}"#)
                    }).collect::<Vec<_>>().join(",");
                    if uri.contains("document_malformed.rs") {
                        symbols.push_str(",{}");
                    }
                    respond(
                        &mut output,
                        &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":[{symbols}]}}"#),
                    )?;
                }
            }
            "textDocument/prepareCallHierarchy" => {
                if let Some(id) = id {
                    let uri = json_string_field(&body, "uri").unwrap_or_default();
                    if uri.contains("prepare_failure.rs") {
                        respond_error(&mut output, id)?;
                        continue;
                    }
                    let line = json_u64_field(&body, "line").unwrap_or(0);
                    let item = call_item(&uri, line);
                    let result = if uri.contains("prepare_null.rs") {
                        "null".to_owned()
                    } else if uri.contains("prepare_empty.rs") {
                        "[]".to_owned()
                    } else if uri.contains("prepare_malformed.rs") {
                        "[{}]".to_owned()
                    } else if uri.contains("prepare_ambiguous.rs") {
                        format!("[{item},{item}]")
                    } else {
                        format!("[{item}]")
                    };
                    respond_result(&mut output, id, &result)?;
                }
            }
            "callHierarchy/outgoingCalls" | "textDocument/implementation" => {
                if let Some(id) = id {
                    let uri = json_string_field(&body, "uri").unwrap_or_default();
                    if (method == "callHierarchy/outgoingCalls" && uri.contains("calls_failure.rs"))
                        || (method == "textDocument/implementation"
                            && uri.contains("implementation_failure.rs"))
                    {
                        respond_error(&mut output, id)?;
                        continue;
                    }
                    let stem = if method == "callHierarchy/outgoingCalls" {
                        "calls"
                    } else {
                        "implementation"
                    };
                    let result = if uri.contains(&format!("{stem}_malformed.rs")) {
                        "[{}]".to_owned()
                    } else if uri.contains(&format!("{stem}_invalid.rs")) {
                        "false".to_owned()
                    } else if uri.contains(&format!("{stem}_external.rs"))
                        || uri.contains(&format!("{stem}_missing.rs"))
                    {
                        let target = if uri.contains("_external.rs") {
                            if cfg!(windows) {
                                "file:///C:/wcode-external/does-not-need-to-exist.rs".to_owned()
                            } else {
                                "file:///wcode-external/does-not-need-to-exist.rs".to_owned()
                            }
                        } else {
                            uri.replace(&format!("{stem}_missing.rs"), "missing_target.rs")
                        };
                        if stem == "calls" {
                            let item = call_item(&target, 0);
                            format!(r#"[{{"to":{item},"fromRanges":[]}}]"#)
                        } else {
                            format!(
                                r#"[{{"uri":"{target}","range":{{"start":{{"line":0,"character":3}},"end":{{"line":0,"character":5}}}}}}]"#
                            )
                        }
                    } else {
                        "[]".to_owned()
                    };
                    respond_result(&mut output, id, &result)?;
                }
            }
            "textDocument/hover" => {
                if let Some(id) = id {
                    respond(
                        &mut output,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"contents":"mock-hover"}}}}"#
                        ),
                    )?;
                }
            }
            "textDocument/prepareRename" => {
                if let Some(id) = id {
                    respond(
                        &mut output,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":3}}}},"placeholder":"one"}}}}"#
                        ),
                    )?;
                }
            }
            "textDocument/rename" => {
                if let Some(id) = id {
                    let uri = json_string_field(&body, "uri")
                        .unwrap_or_else(|| "file:///wcode-conformance/mock.txt".to_owned());
                    let new_name =
                        json_string_field(&body, "newName").unwrap_or_else(|| "renamed".to_owned());
                    respond(
                        &mut output,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"changes":{{"{uri}":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":3}}}},"newText":"{new_name}"}}]}}}}}}"#
                        ),
                    )?;
                }
            }
            "textDocument/codeAction" => {
                if let Some(id) = id {
                    let uri = json_string_field(&body, "uri")
                        .unwrap_or_else(|| "file:///wcode-conformance/mock.txt".to_owned());
                    let (title, kind, new_text) = if body.contains("\"quickfix\"") {
                        ("Quick Fix", "quickfix", "fixed")
                    } else {
                        ("Organize Imports", "source.organizeImports", "two")
                    };
                    respond(
                        &mut output,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"result":[{{"title":"{title}","kind":"{kind}","isPreferred":true,"edit":{{"changes":{{"{uri}":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":3}}}},"newText":"{new_text}"}}]}}}}}}]}}"#
                        ),
                    )?;
                }
            }
            "mock/state" => {
                if let Some(id) = id {
                    respond(
                        &mut output,
                        &format!(
                            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"opened":{opened},"changed":{changed},"closed":{closed}}}}}"#
                        ),
                    )?;
                }
            }
            "shutdown" => {
                if let Some(id) = id {
                    respond(
                        &mut output,
                        &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":null}}"#),
                    )?;
                }
            }
            _ => {
                if let Some(id) = id {
                    respond(
                        &mut output,
                        &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":null}}"#),
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn read_message(input: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let bytes = input.read_line(&mut line)?;
        if bytes == 0 {
            return Ok(None);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            );
        }
    }
    let length = content_length
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length"))?;
    let mut body = vec![0u8; length];
    input.read_exact(&mut body)?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn publish_diagnostics(output: &mut impl Write, uri: &str, version: u64) -> io::Result<()> {
    respond(
        output,
        &format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","version":{version},"diagnostics":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":3}}}},"severity":1,"code":"mock.quickfix","source":"wcode-mock","message":"mock diagnostic","data":{{"fix":"mock"}}}}]}}}}"#
        ),
    )
}

fn respond(output: &mut impl Write, body: &str) -> io::Result<()> {
    write!(output, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    output.flush()
}

fn call_item(uri: &str, line: u64) -> String {
    let end = 3 + format!("f{line}").len();
    let range_end = format!("fn f{line}() {{}}").len();
    format!(
        r#"{{"name":"f{line}","kind":12,"uri":"{uri}","range":{{"start":{{"line":{line},"character":0}},"end":{{"line":{line},"character":{range_end}}}}},"selectionRange":{{"start":{{"line":{line},"character":3}},"end":{{"line":{line},"character":{end}}}}}}}"#
    )
}

fn respond_result(output: &mut impl Write, id: u64, result: &str) -> io::Result<()> {
    respond(
        output,
        &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#),
    )
}

fn respond_error(output: &mut impl Write, id: u64) -> io::Result<()> {
    respond(
        output,
        &format!(
            r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32603,"message":"fixture request failure"}}}}"#
        ),
    )
}

fn json_string_field(body: &str, field: &str) -> Option<String> {
    let marker = format!(r#""{field}":""#);
    let start = body.find(&marker)? + marker.len();
    let tail = &body[start..];
    let end = tail.find('"')?;
    Some(tail[..end].to_owned())
}

fn json_u64_field(body: &str, field: &str) -> Option<u64> {
    let marker = format!(r#""{field}":"#);
    let start = body.find(&marker)? + marker.len();
    let digits = body[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}
