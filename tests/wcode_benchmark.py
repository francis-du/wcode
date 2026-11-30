#!/usr/bin/env python3
"""Run the real WCode capability tests and compare compatible JSON observations."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

MARKER = "WCODE_CAPABILITY_REPORT "
COMPATIBLE = (
    "fixture_seed", "corpus_sha256", "evaluator_sha256", "profile",
    "samples_per_phase", "context_included", "os", "arch",
)


STORAGE_FORMAT = "wcode-json-chunks-v1"
INLINE_BYTES = 2 * 1024 * 1024
CHUNK_BYTES = 512 * 1024


def load_report(path):
    """Verify and reconstruct either a full JSON report or its bounded manifest."""
    path = Path(path).resolve()
    document = json.loads(path.read_bytes())
    if document.get("storage_format") != STORAGE_FORMAT:
        return document
    payload = bytearray()
    for chunk in document["chunks"]:
        name = Path(chunk["path"])
        if name.is_absolute() or name.name != str(name):
            raise ValueError("Report chunk must be a sibling filename")
        target = (path.parent / name).resolve()
        if target.parent != path.parent:
            raise ValueError("Report chunk escapes its manifest directory")
        data = target.read_bytes()
        if len(data) != chunk["bytes"] or hashlib.sha256(data).hexdigest() != chunk["sha256"]:
            raise ValueError(f"Report chunk is incomplete or changed: {name}")
        payload.extend(data)
    if len(payload) != document["report_bytes"] or hashlib.sha256(payload).hexdigest() != document["report_sha256"]:
        raise ValueError("Report is incomplete or changed")
    return json.loads(payload)


def write_report(path, report):
    """Create bounded files without overwriting prior evidence; manifest comes last."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = json.dumps(report, indent=2, ensure_ascii=False).encode("utf-8")
    if len(payload) <= INLINE_BYTES:
        with path.open("xb") as stream:
            stream.write(payload)
        return
    chunks = []
    start = 0
    while start < len(payload):
        end = min(start + CHUNK_BYTES, len(payload))
        while end < len(payload) and payload[end] & 0xC0 == 0x80:
            end -= 1
        data = payload[start:end]
        target = path.with_name(f"{path.stem}-part-{len(chunks):04}.jsonpart")
        with target.open("xb") as stream:
            stream.write(data)
        chunks.append({"path": target.name, "bytes": len(data),
                       "sha256": hashlib.sha256(data).hexdigest()})
        start = end
    manifest = {
        "storage_format": STORAGE_FORMAT, "report_bytes": len(payload),
        "report_sha256": hashlib.sha256(payload).hexdigest(), "chunks": chunks,
        "summary": {key: report.get(key) for key in ("contract", "passed", "metadata", "dimensions")},
    }
    encoded_manifest = json.dumps(manifest, indent=2).encode("utf-8")
    if len(encoded_manifest) > INLINE_BYTES:
        raise ValueError("Report manifest exceeds the bounded artifact limit")
    with path.open("xb") as stream:
        stream.write(encoded_manifest)


def compare(baseline, current):
    mismatches = []
    if baseline.get("contract") != current.get("contract"):
        mismatches.append("contract")
    for key in COMPATIBLE:
        if baseline.get("metadata", {}).get(key) != current.get("metadata", {}).get(key):
            mismatches.append(key)
    if mismatches:
        return {"status": "incomparable", "mismatches": mismatches,
                "reason": "Use identical evaluator, fixtures, sample count, profile and environment."}
    if not all(report["metadata"].get("source_stable_during_run") for report in (baseline, current)):
        return {"status": "incomparable", "reason": "Source changed during an observed run."}
    previous = {row["dimension"]: row for row in baseline["dimensions"]}
    changes = []
    for row in current["dimensions"]:
        old = previous.get(row["dimension"])
        if old is None:
            continue
        changes.append({
            "dimension": row["dimension"],
            "before": {key: old.get(key) for key in ("tp", "fp", "fn_count", "precision", "recall", "failed_samples")},
            "after": {key: row.get(key) for key in ("tp", "fp", "fn_count", "precision", "recall", "failed_samples")},
        })
    old_cases = {(r["case_id"], r["phase"]): r for r in baseline["cases"]}
    cases = []
    for row in current["cases"]:
        old = old_cases.get((row["case_id"], row["phase"]))
        if old is None:
            continue
        before_pass = all(sample["passed"] for sample in old["samples"])
        after_pass = all(sample["passed"] for sample in row["samples"])
        before_us = old.get("latency", {}).get("p50_us")
        after_us = row.get("latency", {}).get("p50_us")
        cases.append({
            "case_id": row["case_id"], "phase": row["phase"],
            "before_passed": before_pass, "after_passed": after_pass,
            "change": "regression" if before_pass and not after_pass else
                      "improvement" if after_pass and not before_pass else "unchanged",
            "before_p50_us": before_us, "after_p50_us": after_us,
            "latency_ratio": after_us / before_us if before_us and after_us is not None else None,
        })
    context_metrics = (
        "required_recall", "complete_body_recall", "fresh_sha_recall",
        "mean_ndcg_at_10", "mean_non_gold_symbol_fraction",
        "all_required_edit_inputs_rate", "all_required_unique_patch_preconditions_rate",
        "required_gold_count", "required_hits", "complete_body_hits", "missing_current_sha_count",
        "errors", "over_budget",
    )
    before_context = baseline.get("agent_context", {})
    after_context = current.get("agent_context", {})
    context = {"status": "not_measured", "groups": []}
    if before_context.get("status") == after_context.get("status") == "measured":
        previous_groups = {
            (group["budget"], group["phase"]): group
            for group in before_context["report"]["summary"]
        }
        groups = []
        for group in after_context["report"]["summary"]:
            old = previous_groups.get((group["budget"], group["phase"]))
            if old is None:
                continue
            metrics = {}
            for key in context_metrics:
                before_value = old.get(key)
                after_value = group.get(key)
                metrics[key] = {
                    "before": before_value, "after": after_value,
                    "delta": after_value - before_value
                    if isinstance(before_value, (int, float)) and isinstance(after_value, (int, float))
                    else None,
                }
            groups.append({"budget": group["budget"], "phase": group["phase"], "metrics": metrics,
                           "before_latency": old.get("latency_across_tasks"),
                           "after_latency": group.get("latency_across_tasks")})
        context = {"status": "measured", "groups": groups,
                   "quality_policy": "Recall/body/SHA/ranking changes are observations; hard gates cover query errors, budget, controls and stable source."}
    elif before_context.get("status") != after_context.get("status"):
        context = {"status": "inconclusive", "before": before_context.get("status"),
                   "after": after_context.get("status")}
    return {"status": "comparable", "dimensions": changes, "cases": cases,
            "agent_context": context,
            "latency_note": "Descriptive only; shared-machine noise is not a latency regression gate."}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--samples", type=int, default=3, choices=range(1, 31), metavar="1..30")
    parser.add_argument("--index-only", action="store_true", help="Explicit ablation: skip agent_context Fitness.")
    parser.add_argument("--release", action="store_true", help="Use a release test binary (compare like profiles).")
    parser.add_argument("--allow-fail", action="store_true", help="Capture a failing baseline; JSON still says passed=false.")
    parser.add_argument("--baseline", type=Path, help="Existing report to compare; never switches or edits source.")
    parser.add_argument("--output", type=Path, help="Copy the emitted full report to this previously absent path.")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    if args.output and args.output.exists():
        parser.error("--output already exists; choose a new path so prior evidence is preserved")
    command = ["cargo", "test", "--locked", "--lib"]
    if args.release:
        command.append("--release")
    command += ["wcode_capability_benchmark", "--", "--ignored", "--nocapture", "--test-threads=1"]
    environment = os.environ.copy()
    environment["WCODE_BENCHMARK_SAMPLES"] = str(args.samples)
    environment["WCODE_BENCHMARK_INDEX_ONLY"] = "1" if args.index_only else "0"
    print("Running:", " ".join(command), flush=True)
    try:
        process = subprocess.Popen(command, cwd=root, env=environment, stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT, text=True)
    except OSError as error:
        print(f"Could not start benchmark: {error}", file=sys.stderr)
        return 2
    report_path = None
    assert process.stdout is not None
    for line in process.stdout:
        print(line, end="", flush=True)
        position = line.find(MARKER)
        if position >= 0:
            payload = json.loads(line[position + len(MARKER):])
            candidate = (root / payload["json"]).resolve()
            if not candidate.is_relative_to((root / "target").resolve()):
                raise RuntimeError("Benchmark report was not emitted inside target/")
            report_path = candidate
    returncode = process.wait()
    if report_path is None or not report_path.is_file():
        print("No report emitted: compilation, setup, or persistence failed; this is not a passing run.",
              file=sys.stderr)
        return returncode or 2
    try:
        current = load_report(report_path)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"Invalid or incomplete benchmark report: {error}", file=sys.stderr)
        return 2
    if args.output:
        output = args.output if args.output.is_absolute() else root / args.output
        write_report(output, current)
        report_path = output.resolve()
    print(f"Report: {report_path}")
    print(f"Result: {'PASS' if current['passed'] else 'FAIL'}")
    if args.baseline:
        baseline_path = args.baseline if args.baseline.is_absolute() else root / args.baseline
        try:
            baseline = load_report(baseline_path)
        except (OSError, ValueError, KeyError, TypeError) as error:
            print(f"Invalid or incomplete baseline report: {error}", file=sys.stderr)
            return 2
        comparison = compare(baseline, current)
        comparison_path = report_path.with_name(report_path.stem + "-comparison.json")
        with comparison_path.open("x", encoding="utf-8") as stream:
            json.dump(comparison, stream, indent=2)
            stream.write("\n")
        print(f"Comparison: {comparison_path} ({comparison['status']})")
        if comparison["status"] != "comparable":
            return 2
        if any(case["change"] == "regression" for case in comparison["cases"]):
            return 1
    if current["passed"]:
        return returncode
    if args.allow_fail:
        print("Failing baseline retained by explicit --allow-fail; no passing claim is made.")
        return 0
    return returncode or 1


if __name__ == "__main__":
    sys.exit(main())
