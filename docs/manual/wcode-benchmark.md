---
layout: docs
title: WCode Capability Benchmark
description: Reproducible model-free code evidence and guarded-tool capability evaluation
lang: en
alternate: /zh/docs/wcode-benchmark/
permalink: /docs/wcode-benchmark/
---

# WCode capability benchmark

This benchmark evaluates WCode's **code evidence and guarded tooling**, using
authored source fixtures and deterministic expectations. It makes zero model
calls. It is not an end-to-end score for an LLM coding agent, a substitute for
real language-server evaluation, or proof of exhaustive indexing of arbitrary
repositories.

## Run

From the repository root, with the repository's normal Rust dependencies and
Python 3.9 or newer available:

```sh
python3 tests/wcode_benchmark.py
```

The default is three measured samples per cold/warm row, plus a separate warmup.
It runs the capability suite and reuses the existing Engineering Fitness
agent_context suite at budgets 1000, 2000 and 4000. It does not install software,
contact an LLM, start a real LSP server, change Git revisions, or restart WCode.

A failed capability assertion returns a nonzero exit code **after saving the
complete report**. Compilation, setup and persistence failures also return a
nonzero exit code. The runner prints the absolute report path. Rust emits its
original report to a unique, create-only target/wcode-capability-*.json file.
Reports larger than 2 MiB use a small JSON manifest and sibling 512 KiB
.jsonpart files. Each chunk and the reconstructed report have SHA-256 checksums.
The manifest is published last; incomplete or altered chunks cause a load
failure. Every write stays within Workspace's existing file-size bound.

The runner automatically verifies and reconstructs both formats, including
--baseline and --output. Keep a manifest together with all of its named chunks.
For other Python consumers, import load_report from tests/wcode_benchmark.py;
ordinary json.load only reads the manifest, not its reconstructed report.
Small existing Engineering Fitness projections still produce JSON, Markdown
and Observatory summaries. Oversized legacy projections are explicitly omitted;
all their original case rows remain in the unified capability report.

For a quick development trial:

```sh
python3 tests/wcode_benchmark.py --samples 1
```

For a deliberate index/tooling ablation without agent_context:

```sh
python3 tests/wcode_benchmark.py --samples 1 --index-only
```

The omitted capability is recorded as not_measured, not pass. Debug and release
runs must be compared separately. Add --release for a release test binary.

## Preserve a failing baseline and compare a fix

Run against the original production code with the final benchmark corpus and
evaluator already installed:

```sh
python3 tests/wcode_benchmark.py --samples 1 --allow-fail \
  --output target/wcode-baseline-v1-before-index-fixes.json
```

The explicit --allow-fail permits retaining a red baseline. Its JSON retains
passed=false, per-case failures, and missing/unexpected evidence. It does not
turn the baseline into a successful result. A compile or report-emission failure
cannot be accepted this way.

After applying a fix, run the identical benchmark:

```sh
python3 tests/wcode_benchmark.py --samples 1 \
  --baseline target/wcode-baseline-v1-before-index-fixes.json \
  --output target/wcode-v1-after-index-fixes.json
```

Output paths must not already exist; historical evidence is never overwritten.
The comparison records dimensions, case outcomes, context-quality measurements,
and descriptive latency ratios. A newly failing direct case is a regression.
Timing variation alone is not a failure gate.

The comparison rejects mismatched contract, corpus hash, evaluator hash, seed,
sample count, context inclusion, build profile, OS or architecture. It also
rejects a run whose source changed during measurement. Source revisions and test
binary hashes are expected to differ when comparing an implementation fix.
OS/architecture equality does not establish identical hardware or machine load;
latency still needs careful interpretation.

For implementation ablations, preserve the same fixture/evaluator and change
one implementation feature at a time. --index-only is explicitly a different
measurement scope and cannot be treated as a like-for-like full-suite result.

### Evaluator correction during initial development

The first exploratory report,
target/wcode-baseline-before-index-fixes.json, is retained unchanged but is not
the official comparable baseline. Its new guarded-edit control incorrectly
treated read_file's line view as raw bytes: the view intentionally omits the
final line terminator, while its SHA covers the complete file. That control
therefore failed even though the write was correct.

The corrected evaluator compares raw fixture bytes through fs::read, checks
the line view against its documented convention, and validates SHA against raw
bytes. The official v1 baseline uses
target/wcode-baseline-v1-before-index-fixes.json with the corrected evaluator.
The earlier control failure must never be credited as a production fix.
The evaluator hash prevents accidental comparison across that correction.

## Coverage and authored expectations

The v1 direct corpus has 28 static cases, each evaluated cold and warm, and
four add/edit/delete sequences. That yields 32 logical cases and 60 rows.
Two additional controls cover writes and explicit tool errors. A static row
can have multiple measured samples. The existing Fitness corpus remains a
separately identified part of the JSON.

| Dimension | What is measured | Expected behavior |
| --- | --- | --- |
| Syntax call graph | Rust, Go, PHP and JavaScript local and cross-file calls | Exact authored caller/target identities, syntax precision |
| Name disambiguation | Cross-language homonyms, Rust qualified calls, JS/PHP receivers, Go package boundaries | Unsupported or unrelated candidates must not become call edges |
| Long call line | A receiver call after a long string literal | Evidence must not depend on the 240-character display excerpt |
| Symbol location | All four languages, same-name file selection, Go receiver methods | Exact path and qualified name; comments are not definitions |
| Text retrieval | Literal matches and a near-match decoy | Exact expected file set |
| Freshness | External add, equal-length rename, then deletion, on one CodeIndex | Every stage reflects current files; removed identities disappear |
| Large repository | 510 source files and 1005 symbols | Expanded budgets retrieve the complete authored set |
| Truncation honesty | 500-file/1000-symbol budgets, text result limit, source larger than 1 MiB | Correct returned subset and explicit partial coverage |
| Guarded writes | Valid SHA edit, byte-for-byte readback, SHA verification, stale SHA rejection | Correct edit applies; rejected edit preserves bytes |
| Tool errors | Missing file, empty symbol query, invalid regex | An explicit error, never a successful empty response |
| agent_context | Existing frozen Fitness corpus under three budgets | Gold identity recall, complete source, current SHA, edit inputs, ranking, noise, budget and latency |

Cross-file positives have explicit Rust use, JS named import, PHP require_once,
or matching Go package context. The graph layer is still reported at syntax
precision: these examples do not prove complete ESM, Composer, type, overload or
dynamic-dispatch resolution.

The PHP/JS receiver negatives deliberately include a top-level function with the
same bare name. The long-line case has real non-whitespace content before the
receiver, so display whitespace normalization cannot accidentally remove the
boundary condition. Negative and positive examples are independent: returning
no edges cannot pass the positive examples.

The oversized-source case is an honesty test. It does not demand that WCode
remove its file-size limit. Returning no target is acceptable only when coverage
is explicitly incomplete; its missing target still appears in FN and recall.
Similarly, a bounded graph can pass the budget contract while reporting recall
below 1. Full-budget cases separately require complete retrieval.

## Scoring and failure policy

Every direct observation carries the full expected and observed identity sets,
TP, FP, FN, missing items, unexpected items, error and elapsed time.

- TP is an observed identity present in authored gold.
- FP is an observed identity absent from gold.
- FN is an authored identity absent from the observation.
- Precision is TP / (TP + FP), or null when no items were returned.
- Recall is TP / (TP + FN), or null when the gold set is empty.

A correct empty negative can pass its contract, but it contributes no invented
perfect precision or recall. A failed query cannot become a passing negative.
The small evaluator tests explicitly check these failure modes. Rust and Python
storage tests additionally cover large Unicode report reconstruction, chunk
limits, tamper detection and create-only behavior. Run them with:

```sh
cargo test --locked --lib engineering_fitness::capability::checks -- --test-threads=1
python3 -B -m unittest discover -s tests -p wcode_benchmark_test.py
```

For exact direct cases, passing requires exact identity equality, honest
precision and complete coverage. Bounded cases require the declared count,
no false positives, and explicit partial coverage. The oversized-source case
requires either explicit incompleteness or complete gold retrieval.

Freshness is a sequence, not independent cold/warm retrieval. Each stage has
its own expected identities. Timings for individual queries and the whole
mutation sequence are reported separately.

The agent_context suite reuses its established scorer and includes all of its
case rows, control observations and per-budget/phase summaries. Recall,
complete-body recall and fresh-SHA recall are measured quality outcomes;
there is no invented universal 100% quality threshold for tight budgets.
Its hard gates cover successful calls, budget compliance, and the existing
controls, including guarded edits and cache invalidation. The comparison shows
quality changes so a passing hard gate is not mistaken for unchanged retrieval
quality.

There is no composite 'WCode intelligence score'. Results must be read by
dimension, with partial-coverage policy and missing capabilities visible.

## Reproducibility and latency

The report identifies:

- contract wcode-capabilities-v1 and fixed fixture seed 20261119;
- corpus and evaluator SHA-256;
- WCode package version, Git revision and dirty status;
- source snapshots before/after the run and test binary SHA-256;
- Rust compiler, OS, architecture, debug/release profile and repeat count.

Fixture bytes and gold are authored or deterministically generated. Expectations
are never copied from the implementation's first response. No random data,
clock-based labels, or provider output define gold.

Cold means a new CodeIndex for each measured sample. It does **not** mean an
empty operating-system file cache or newly initialized process-wide parser.
Warm means the same CodeIndex after an explicitly recorded warmup. Static-case
timing includes the in-process API call and conversion into observable identity
sets; it excludes fixture creation, grading and report serialization.
The reused Fitness suite retains its own documented timing definition.

p50 and p95 are descriptive. With very few samples p95 is the maximum observed
sample, not a reliable estimate of production tail latency. Shared-machine
measurements are not CPU, memory, network or service-level benchmarks.

## Explicitly not measured

Real LSP semantic navigation is not exercised by this deterministic suite. A
future live adapter must use a real initialized language server and authored
definition/reference gold. Missing, unavailable, unvalidated or unsupported
servers must produce skip/inconclusive outcomes; a syntax fallback cannot
receive semantic credit. Mock JSON-RPC protocol tests must remain separately
labelled and cannot count as live-provider success.

The suite also does not measure LLM task understanding, independently verified
patch success, dynamic runtime dependencies, every build configuration,
production-repository recall, MCP transport latency, CPU or RSS.

Existing semantic-provider protocol tests and ordinary unit/integration tests
remain separate verification gates. This benchmark does not replace them.


## Recorded v1 baseline

The reports recorded during this change describe the initial correction snapshot.
Final integrated-source results must be confirmed against their own source identity.
The baseline measurements below do not claim whole-repository verification passed.

The official pre-fix report is
target/wcode-baseline-v1-before-index-fixes.json. It used WCode source version
0.9.16, a debug test binary, macOS/aarch64, and one measured sample per phase.
The worktree was dirty, so the source and executed-binary hashes are more
specific evidence than Git HEAD alone. Source remained stable during the run.

- Corpus SHA-256: 270903e21d34ae97d4946f0327161ee4b250f979a8b41e6e0521817389589048
- Evaluator SHA-256: 6c58bf55d04e406911a347cadff425115ef7fdd8df9eb46b7b5ac51f963d9146
- Pre-fix source SHA-256: 0964b299376e820882279158b0b3d62ccd61b58d126030cf0d8548c2b6f53cf2
- Executed test binary SHA-256: 24ab2f8e5cc0bdcbf69eab9d609c4cbf4c19157b87fe843e7b82db4a164c988e

| Direct dimension | Rows | Failed rows | TP | FP | FN | Precision | Recall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Syntax call graph | 30 | 14 | 12 | 10 | 4 | 54.55% | 75.00% |
| Symbol location | 12 | 2 | 10 | 2 | 4 | 83.33% | 71.43% |
| Freshness | 4 | 0 | 24 | 0 | 0 | 100% | 100% |
| Large repository, expanded budgets | 4 | 0 | 3030 | 0 | 0 | 100% | 100% |
| Text retrieval | 2 | 0 | 4 | 0 | 0 | 100% | 100% |
| Truncation honesty | 8 | 2 | 3002 | 0 | 34 | 100% | 98.88% |

The 18 failed rows represent nine logical cases repeated cold/warm: two missing
PHP call cases, five spurious-edge cases, Go receiver-name collapse, and silent
omission of oversized source. The two direct controls and eleven reused Fitness
controls passed. The initial exploratory evaluator's readback error is absent.

The bounded cases intentionally retain their missing gold in FN. The 34 missed
identities in the truncation dimension comprise 20 from the file budget, 10 from
the symbol budget, two from text pagination and two from oversized source.
Fixing disclosure alone should not erase those misses or claim full retrieval.

The reused agent_context corpus has 60 cases in Rust, Go, TypeScript and Python.
It produced 360 measured requests across three budgets and two phases. Every
group had 100% authored identity recall, complete-body recall and current-SHA
recall, with zero query errors or over-budget responses. This does not establish
PHP or JavaScript agent_context recall, real-repository completeness, or LLM task
success.

| Context budget | Cold p50 | Warm p50 | Mean NDCG@10, both phases |
| ---: | ---: | ---: | ---: |
| 1000 | 17.396 ms | 10.259 ms | 0.8963 |
| 2000 | 15.519 ms | 8.502 ms | 0.9295 |
| 4000 | 13.244 ms | 6.449 ms | 0.9346 |

These latency medians aggregate different synthetic cases, with one observation
per case/phase, and are descriptive rather than a production performance claim.
