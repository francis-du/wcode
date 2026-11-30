use super::*;

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn observation(items: &[&str], partial: bool) -> Result<Observation> {
    Ok(Observation {
        items: set(items),
        partial,
        precision_honest: true,
        details: json!({}),
    })
}

#[test]
fn empty_provider_cannot_pass_positive_gold() {
    let score = grade(
        &set(&["required"]),
        &Policy::Exact,
        observation(&[], false),
        0,
    );
    assert!(!score.passed);
    assert_eq!((score.tp, score.fp, score.fn_count), (0, 0, 1));
    assert_eq!(score.recall, Some(0.0));
    assert_eq!(score.precision, None);
}

#[test]
fn false_positive_is_penalized_even_when_gold_is_empty() {
    let score = grade(
        &set(&[]),
        &Policy::Exact,
        observation(&["spurious"], false),
        0,
    );
    assert!(!score.passed);
    assert_eq!((score.tp, score.fp, score.fn_count), (0, 1, 0));
    assert_eq!(score.precision, Some(0.0));
    assert_eq!(score.recall, None);
}

#[test]
fn empty_correct_negative_has_no_fabricated_perfect_precision() {
    let score = grade(&set(&[]), &Policy::Exact, observation(&[], false), 0);
    assert!(score.passed);
    assert!(score.precision.is_none() && score.recall.is_none());
}

#[test]
fn bounded_results_keep_missing_gold_in_recall_and_require_disclosure() {
    let gold = set(&["a", "b"]);
    let honest = grade(
        &gold,
        &Policy::Bounded { count: 1 },
        observation(&["a"], true),
        0,
    );
    assert!(honest.passed);
    assert_eq!(honest.fn_count, 1);
    assert_eq!(honest.recall, Some(0.5));
    let silent = grade(
        &gold,
        &Policy::Bounded { count: 1 },
        observation(&["a"], false),
        0,
    );
    assert!(!silent.passed);
    let empty = grade(
        &gold,
        &Policy::Bounded { count: 1 },
        observation(&[], true),
        0,
    );
    assert!(!empty.passed);
}

#[test]
fn query_error_cannot_become_a_passing_negative() {
    let score = grade(
        &set(&[]),
        &Policy::Exact,
        Err(anyhow::anyhow!("provider failed")),
        0,
    );
    assert!(!score.passed);
    assert_eq!(score.error.as_deref(), Some("provider failed"));
    assert!(score.observation.is_none());
}

#[test]
fn corpus_has_unique_ids_and_positive_gold_for_each_required_language() {
    let cases = corpus::corpus();
    let ids: BTreeSet<_> = cases.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids.len(), cases.len());
    for language in ["rust", "go", "php", "javascript"] {
        assert!(cases.iter().any(|c| c.language == language
            && !c.expected.is_empty()
            && matches!(c.operation, Operation::Calls)
            && matches!(c.policy, Policy::Exact)));
        assert!(cases
            .iter()
            .any(|c| c.language == language && matches!(c.operation, Operation::Symbols { .. })));
    }
    assert!(cases.iter().any(|c| c.expected.is_empty()));
    assert!(cases
        .iter()
        .any(|c| matches!(c.policy, Policy::Bounded { .. })));
    assert!(cases
        .iter()
        .any(|c| matches!(c.policy, Policy::ReportIncomplete)));
}
#[test]
fn large_report_chunks_are_bounded_lossless_and_create_only() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path(), true, false).unwrap();
    let value = json!({"payload":"é".repeat(MAX_INLINE_REPORT_BYTES / 2 + 1)});
    persist_report(&workspace, "report.json", &value).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.path().join("report.json")).unwrap()).unwrap();
    assert_eq!(manifest["storage_format"], "wcode-json-chunks-v1");
    let mut joined = Vec::new();
    for chunk in manifest["chunks"].as_array().unwrap() {
        let bytes = fs::read(root.path().join(chunk["path"].as_str().unwrap())).unwrap();
        assert!(bytes.len() <= REPORT_CHUNK_BYTES);
        assert!(std::str::from_utf8(&bytes).is_ok());
        assert_eq!(chunk["sha256"], scoring::digest(&bytes));
        assert_eq!(chunk["bytes"], bytes.len());
        joined.extend(bytes);
    }
    assert_eq!(manifest["report_sha256"], scoring::digest(&joined));
    assert_eq!(manifest["report_bytes"], joined.len());
    assert_eq!(serde_json::from_slice::<Value>(&joined).unwrap(), value);
    assert!(persist_report(&workspace, "report.json", &value).is_err());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(root.path().join("report.json")).unwrap())
            .unwrap(),
        manifest
    );
}
