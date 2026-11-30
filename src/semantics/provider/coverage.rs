use super::*;

const MAX_INPUT_FILES: usize = 50_000;
const MAX_FAILURE_EXAMPLES: usize = 64;
const MAX_CONFIGURATION_FILES: usize = 512;
const MAX_CONFIGURATION_BYTES: u64 = 16 * 1024 * 1024;

/// Fingerprint the authorized workspace input set, not just the selected output
/// files. This catches additions, deletions, manifest/lockfile changes, and edits
/// to dependencies outside the current snapshot's scope. Recognized manifests,
/// lockfiles and configuration files are also hashed from bounded source reads;
/// other unselected bodies retain metadata identity, not a full-content proof.
/// A bounded scan is explicitly incomplete and is never reused as fresh proof.
pub(crate) fn input_state(
    workspace: &Workspace,
    scope: &str,
    background: bool,
) -> Result<GraphProviderCoverage> {
    Ok(capture_inputs(workspace, scope, background)?.0)
}

pub(super) fn capture_inputs(
    workspace: &Workspace,
    scope: &str,
    background: bool,
) -> Result<(GraphProviderCoverage, Vec<StampedSourcePath>)> {
    capture_inputs_with_limit(workspace, scope, background, MAX_INPUT_FILES)
}

fn capture_inputs_with_limit(
    workspace: &Workspace,
    scope: &str,
    background: bool,
    max_files: usize,
) -> Result<(GraphProviderCoverage, Vec<StampedSourcePath>)> {
    let max_files = max_files.clamp(1, MAX_INPUT_FILES);
    let scope = normalized_scope(scope)?;
    let (mut paths, mut truncated) = if background {
        workspace.source_paths_background_with_stamps(".", max_files)?
    } else {
        workspace.source_paths_with_stamps(".", max_files)?
    };
    if scope != "." {
        let (scoped, scoped_truncated) = if background {
            workspace.source_paths_background_with_stamps(&scope, max_files)?
        } else {
            workspace.source_paths_with_stamps(&scope, max_files)?
        };
        paths.extend(scoped);
        truncated |= scoped_truncated;
    }
    paths.sort_by(|left, right| left.0.cmp(&right.0));
    paths.dedup_by(|left, right| left.0 == right.0);
    if paths.len() > max_files {
        truncated = true;
        paths.truncate(max_files);
    }
    let mut coverage = GraphProviderCoverage {
        scope,
        input_fingerprint_basis: "workspace_metadata_and_recognized_configuration_sha256"
            .to_owned(),
        input_files: paths.len(),
        input_scan_truncated: truncated,
        ..GraphProviderCoverage::default()
    };
    if truncated {
        mark_truncated(&mut coverage, "input_scan_limit");
    }
    capture_configuration(workspace, &paths, background, &mut coverage)?;
    let mut hasher = Sha256::new();
    hasher.update(b"semantic-workspace-inputs-v2\n");
    hasher.update(coverage.scope.as_bytes());
    hasher.update(b"\n");
    for (path, stamp) in &paths {
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        stamp.update_sha256(&mut hasher);
        hasher.update(b"\n");
    }
    hasher.update(coverage.configuration_fingerprint.as_bytes());
    hasher.update([u8::from(coverage.input_scan_truncated)]);
    coverage.input_fingerprint = format!("sha256:{:x}", hasher.finalize());
    Ok((coverage, paths))
}

fn capture_configuration(
    workspace: &Workspace,
    paths: &[StampedSourcePath],
    background: bool,
    coverage: &mut GraphProviderCoverage,
) -> Result<()> {
    let mut selected = Vec::new();
    let mut bytes = 0u64;
    for (path, stamp) in paths.iter().filter(|(path, _)| configuration_path(path)) {
        if selected.len() >= MAX_CONFIGURATION_FILES
            || bytes.saturating_add(stamp.len()) > MAX_CONFIGURATION_BYTES
        {
            coverage.input_scan_truncated = true;
            mark_truncated(coverage, "configuration_read_budget");
            continue;
        }
        bytes = bytes.saturating_add(stamp.len());
        selected.push(path);
    }
    let work_class = if background {
        crate::resource::WorkClass::Background
    } else {
        crate::resource::WorkClass::Interactive
    };
    let hashes = crate::resource::parallel_io(&selected, |path| {
        let _cpu = crate::resource::cpu_work(work_class);
        workspace.load_source(path).map(|source| source.sha256)
    })?;
    let mut hasher = Sha256::new();
    hasher.update(b"semantic-project-configuration-v1\n");
    for (path, result) in selected.into_iter().zip(hashes) {
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        match result {
            Ok(hash) => {
                coverage.configuration_files_hashed += 1;
                hasher.update(hash.as_bytes());
            }
            Err(_) => {
                coverage.input_scan_truncated = true;
                mark_truncated(coverage, "configuration_read_failed");
                failure(
                    coverage,
                    path,
                    "configuration content could not be fingerprinted",
                );
                hasher.update(b"unreadable");
            }
        }
        hasher.update(b"\n");
    }
    coverage.configuration_fingerprint = format!("sha256:{:x}", hasher.finalize());
    Ok(())
}

fn configuration_path(path: &str) -> bool {
    let name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    matches!(
        name,
        "go.mod"
            | "go.sum"
            | "go.work"
            | "go.work.sum"
            | "composer.json"
            | "package.json"
            | "package-lock.json"
            | "npm-shrinkwrap.json"
            | "pnpm-lock.yaml"
            | "Pipfile"
            | "setup.py"
            | "setup.cfg"
            | "pyrightconfig.json"
            | "Gemfile"
            | "build.gradle"
            | "build.gradle.kts"
            | "settings.gradle"
            | "settings.gradle.kts"
            | "pom.xml"
            | "build.sbt"
            | "CMakeLists.txt"
            | "Makefile"
            | "meson.build"
            | "compile_commands.json"
            | "compile_flags.txt"
            | ".clangd"
            | "global.json"
            | "Directory.Build.props"
            | "Directory.Build.targets"
            | "Package.swift"
            | "Package.resolved"
            | "pubspec.yaml"
            | "rust-toolchain"
            | ".gitignore"
            | ".ignore"
    ) || name.ends_with(".toml")
        || name.ends_with(".lock")
        || name.ends_with(".config")
        || name.contains(".config.")
        || name.starts_with("tsconfig")
        || name.starts_with("jsconfig")
        || (name.starts_with("requirements") && name.ends_with(".txt"))
        || path.ends_with(".cargo/config")
        || path.ends_with(".vscode/settings.json")
}

pub(super) fn dependency_fingerprint(
    paths: &[StampedSourcePath],
    sources: &[PreparedSemanticSource],
    configuration_fingerprint: &str,
) -> String {
    let selected = sources
        .iter()
        .map(|source| source.source.path.as_str())
        .collect::<BTreeSet<_>>();
    let mut hasher = Sha256::new();
    hasher.update(b"semantic-dependency-inputs-v1\n");
    hasher.update(configuration_fingerprint.as_bytes());
    hasher.update(b"\n");
    for (path, stamp) in paths {
        if selected.contains(path.as_str()) {
            continue;
        }
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        stamp.update_sha256(&mut hasher);
        hasher.update(b"\n");
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn normalized_scope(scope: &str) -> Result<String> {
    let scope = Workspace::normalize_relative_scope(scope)?;
    Ok(if scope.is_empty() {
        ".".to_owned()
    } else {
        scope
    })
}

pub(super) fn mark_truncated(coverage: &mut GraphProviderCoverage, reason: &str) {
    coverage.truncated = true;
    coverage.complete = false;
    if !coverage
        .truncation_reasons
        .iter()
        .any(|item| item == reason)
    {
        coverage.truncation_reasons.push(reason.to_owned());
    }
}

pub(super) fn failure(coverage: &mut GraphProviderCoverage, path: &str, stage: &str) {
    coverage.complete = false;
    if coverage.failures.len() < MAX_FAILURE_EXAMPLES {
        coverage.failures.push(crate::graph::GraphBuildFailure {
            path: path.chars().take(256).collect(),
            error: stage.to_owned(),
        });
    } else {
        coverage.failures_omitted += 1;
    }
}

pub(super) fn finish(coverage: &mut GraphProviderCoverage) {
    coverage.complete = !coverage.truncated
        && !coverage.input_scan_truncated
        && coverage.files_discovered == coverage.files_selected
        && coverage.files_selected == coverage.files_indexed
        && coverage.files_failed == 0
        && coverage.call_candidates == coverage.call_queries
        && coverage.call_queries_failed == 0
        && coverage.implementation_candidates == coverage.implementation_queries
        && coverage.implementation_queries_failed == 0
        && coverage.relation_targets_failed == 0
        && coverage.unsupported.is_empty()
        && coverage.failures.is_empty()
        && coverage.failures_omitted == 0;
}

pub(super) fn cacheable(coverage: &GraphProviderCoverage) -> bool {
    !coverage.input_scan_truncated
        && coverage.files_failed == 0
        && coverage.call_queries_failed == 0
        && coverage.implementation_queries_failed == 0
        && coverage.relation_targets_failed == 0
        && coverage.failures.is_empty()
        && coverage.failures_omitted == 0
}

#[cfg(test)]
#[path = "../../../tests/unit/semantics/provider_coverage.rs"]
mod tests;
