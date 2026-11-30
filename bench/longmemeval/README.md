# Offline LongMemEval result validation

`validate.py` checks artifact integrity before scoring or resuming a run. Python
3.10+ standard library only; it sends no requests, starts no engine and modifies
no datasets/results. This is a validator, not an evaluator or benchmark runner.
It does not reconstruct missing historical provenance.

## Freeze a run

Supply the existing LongMemEval dataset JSON array and a separate run-config JSON
object. The full dataset defines expected IDs: use a separately prepared dataset
subset when intentionally evaluating a subset. No benchmark data belongs in Git.

The run config must contain the following named fields (manifest schema v2):

| Field | Required value |
|---|---|
| `engine_sha`, `harness_sha` | Full lowercase hexadecimal Git object IDs (40 or 64 characters) |
| `reader_prompt_sha256`, `judge_prompt_sha256` | SHA-256 of the exact frozen prompt artifacts, 64 lowercase hexadecimal characters |
| `execution_config_sha256` | SHA-256 of the frozen execution-settings artifact, 64 lowercase hexadecimal characters |
| `reader_model`, `judge_model`, `embedding_model` | Nonempty model identifiers; use immutable snapshots where available |
| `context_budget_tokens` | Positive integer, not a JSON boolean |
| `seed` | Integer, not a JSON boolean |

Compute actual hashes from the frozen files/commits; do not substitute example
hashes. Execution settings should record effective engine configuration,
generation parameters, clock, worker/readiness policy, cache state, dependency
versions and hardware. Keep the hashed artifacts alongside the run. Additional
config fields are allowed and also bound by the manifest. Never put credentials
or private endpoints in these artifacts. The validator enforces presence and
format, but cannot prove a referenced artifact exists or that a runner actually
used it. This minimum metadata gate alone does not certify a publishable result.

```sh
python3 bench/longmemeval/validate.py manifest \
  --dataset /absolute/path/longmemeval_s_cleaned.json \
  --config /absolute/path/run-config.json \
  --manifest /absolute/path/run-manifest.json
```

The command creates a new manifest exclusively (existing paths are rejected) and
prints its canonical `manifest_sha256`. Dataset bytes, sorted expected IDs and
canonical config contents are bound to the manifest. Changes to config values or
dataset bytes require a new run. Reordering config keys preserves identity.

## Result contract

Each JSONL record must carry a unique dataset question ID and the printed manifest
hash. A completed record contains a **JSON boolean** `correct`, or the official
`autoeval_label` object containing boolean `label`, but never both. For example:

```json
{"question_id":"synthetic_a","manifest_sha256":"HASH_FROM_MANIFEST_COMMAND","status":"completed","correct":true}
```

For infrastructure failures record `status: "failed"` and a nonempty
`failure_stage` (e.g. `ingest`, `readiness`, `retrieval`, `reader`, `judge`), with
no judge label. Failures stay in the denominator and do not masquerade as reader
abstention. If supplied, `question_type` must match the dataset. Extra fields such
as hypothesis or usage are permitted but not interpreted or printed.

```sh
python3 bench/longmemeval/validate.py validate \
  --dataset /absolute/path/longmemeval_s_cleaned.json \
  --config /absolute/path/run-config.json \
  --manifest /absolute/path/run-manifest.json \
  --results /absolute/path/results.jsonl
```

Exit 0 means the requested validation passed; exit 2 means invalid artifacts.
Malformed/blank lines, duplicate keys/IDs, unknown IDs, nonboolean labels,
conflicting labels, category mismatches and manifest mismatches always fail.
Missing IDs fail unless `--allow-incomplete` is explicitly supplied for resume
inspection. That mode returns `accepted_complete_run: false` until all expected
IDs are represented. Empty files are valid only for initial resume inspection.

The summary always uses **all expected questions** as denominator, including
missing/failed rows; it reports completion, failure and missing counts separately. `completed_qa_accuracy` is correct answers divided only by
completed, judged answers; it is a diagnostic metric and must not replace the
full-denominator `accuracy`. Failed and missing rows contribute zero correct
answers to that main score. Any metric with zero denominator (e.g. no abstention
questions or no completed answers) is JSON `null`, never a misleading zero.
`accepted_complete_run` means full record coverage, not 100% completion: a full
run containing explicit failures has lower completion and accuracy. Categories
come from the dataset; `_abs` is a separate overlapping slice. Output includes
file SHA-256 hashes, safe-to-skip completed IDs, failed IDs to retry and missing
IDs. A failed retry must replace its prior row in a newly materialized result
file, not append a duplicate; this tool never rewrites results.

Historical files without manifest bindings or with numeric 0/1 labels are
intentionally rejected. Do not add a current manifest hash to old rows and claim
reproducibility. Explicit migration needs independently established provenance.
Hashes detect accidental mismatches, not fabricated or malicious records.

Tests use synthetic data only:

```sh
python3 -m unittest discover -s bench/longmemeval -p 'test_*.py' -v
```

## Offline source/fact representation experiment

`representations.py` provides `build_records(question, mode, facts=None)` for
`raw`, `facts`, and `dual`. The same history supplies stable question-scoped
record IDs and explicit session/zero-based turn references, speaker role and
session date (not event date). Facts must be supplied as a separate JSON list of
`{"content": "…", "sources": [{"session_id": "…", "turn_index": 0}]}`; optional
`role` and `date` are copied only when explicitly present. Empty/missing `sources`
means unknown legacy provenance; it never reconstructs a source from a fact.
References to nonexistent turns and ambiguous session/date alignment are rejected.
This is an offline benchmark representation, not a change to product retention,
extraction, deletion policy or storage. Use synthetic or authorized data only.

`serialize_records(records)` allowlists evidence fields: neither `answer` nor
`has_answer` nor other gold metadata is copied into generation input. External
fact text must itself come from a label-blind extraction process; code cannot
prove how a supplied fixture was authored. Source text is untrusted data and must
be framed as such by the reader prompt.

`pack_records(records, budget_tokens, count_tokens)` requires the caller's actual
model-tokenizer callback and counts the entire serialized evidence array,
including IDs and metadata. It preserves full content, skips oversized records,
and suppresses only records with identical content, provenance, kind, role and
date. It returns the exact selected records/context, callback count and dropped
IDs. Even the empty envelope must fit. This is an evidence-context budget;
question, system prompt and completion need separate accounting. Test callbacks
using character counts validate the packing contract only, not real token costs.
No built-in approximation is presented as a model tokenizer.

Evaluation is separate from generation. Given one question JSON object and the
JSON array of records actually selected for context:

```sh
python3 bench/longmemeval/evidence.py \
  --question /absolute/path/question.json \
  --records /absolute/path/selected-records.json
```

Diagnostics report session provenance recall, turn provenance recall and whether
**all** supporting IDs are present. `full_source_turn` counts only source records
whose entire text matches the original labeled turn. A linked fact can omit a
negation or exception: provenance alone never certifies semantic support.
Missing labels, empty support sets and incomplete/unknown record provenance yield
`null` rather than fabricated zero/one scores. `semantic_support` remains
`not_measured`; these diagnostics are not QA accuracy. Synthetic PL/EN tests cover
omitted exceptions, chronology, negation in later sentences, duplicate content
across different origins, partial support and strict budget behavior.

## Local retrieval runner (experimental)

`runner.py` runs **ingest → readiness → retrieval only**, using Python's standard
library. It never invokes a reader/judge, computes QA accuracy, or enforces a
reader token budget. Its JSONL is an ID-only diagnostic sidecar, **not** scored
results accepted by `validate.py`. Successful rows use `retrieval_complete`;
failures carry their actual stage and produce exit 2. No wipe/delete/purge API
exists in this runner. Use public benchmark or synthetic data only.

Add a `runner` object to the frozen run config before creating its manifest:

- `endpoint`: literal loopback HTTP URL with explicit port (no DNS, path,
  credentials, proxies or redirects).
- `instance_id`, `run_id`: explicit nonempty experiment identities.
- `data_dir`: absolute experiment-only output directory.
- `mode`: `raw`, `facts`, or `dual`; `top_k`: positive integer.
- For `facts`/`dual`, add `facts_path` and `facts_sha256`. The UTF-8 JSON file maps
  question IDs to externally supplied fact lists accepted by `representations.py`.
  Facts are never inferred from gold answers. The file hash is checked before I/O.

```sh
python3 bench/longmemeval/runner.py \
  --dataset /absolute/path/dataset.json --config /absolute/path/run-config.json \
  --manifest /absolute/path/run-manifest.json --trace /absolute/path/trace.jsonl \
  --dry-run
```

Dry-run validates the manifest, frozen artifacts and every source projection. It
makes no network requests, launches no processes and creates no output. Remove
`--dry-run` to execute. `--resume` rejects mismatched manifests, duplicate/unknown
IDs, malformed stages and out-of-scope IDs. It skips **both successes and explicit
failures**, preventing accidental replay after partial writes. Retry failures
with a new output sidecar (and, for an external adapter, a new isolated run).
An interrupted run can leave missing IDs; resume processes those IDs. Never
append a replacement for an existing question.

### Owned Loomem process

For an actual engine run, add `local_engine` inside `runner` with exactly:
`binary`, `binary_sha256`, `template`, `template_sha256`, `model_dir`,
`model_onnx_sha256`, `tokenizer_sha256`. Paths must be absolute. Hash the actual
server executable, config template, `model.onnx`, and `tokenizer.json`. Use the
local multilingual-e5-small model (384 dimensions). The endpoint must be
`http://127.0.0.1:PORT`; an occupied port is rejected.

`runner_local.py` creates an exclusive random invocation directory and a **fresh
DB per question**, launches the supplied executable, and terminates only that
owned process after each question. It retains databases/configs for inspection;
it never removes or reuses previous data. The subprocess receives fresh HOME,
random local authentication and no inherited API credentials/proxies. Generated
configuration forces local embeddings, empty completion credentials, isolated
WAL/event paths and empty entity/synonym files; it disables scheduler, extraction,
dream, contradiction, content typing, reranking and query expansion. This is a
**raw-store representation experiment**, not a test of full online extraction or
consolidation. Network isolation is achieved by the controlled engine config and
credential removal, not an operating-system network sandbox; the supplied binary
and template must be trusted.

Readiness requires exact equality of expected successful stores, persisted chunk
count, Tantivy count and embedding count. This barrier applies only to the
controlled raw-store configuration with other writers disabled. It must not be
reused as proof of general extraction/consolidation readiness. Startup and
indexing deadlines are 45 seconds; failures never become empty successful reads.

### External local adapter contract

Without `local_engine`, the runner requires an explicitly provided benchmark
adapter; this is **not** the ordinary Loomem REST API. It checks `GET /identity`
returns exactly `{schema_version:1, dedicated:true, network_policy:"offline",
paid_calls_enabled:false, instance_id, data_dir, run_id}`, matching frozen config.
This is an adapter attestation, not independent process verification.

`POST /ingest` receives `{scope, records}` and must return
`{status:"complete", accepted_ids:[...]}` with every supplied record ID exactly
once. `POST /ready` receives `{scope, expected_ids}` and must return
`{ready:true, pending_jobs:0, indexes_ready:true, indexed_ids:[...]}` covering all
records. `POST /search` receives only `{scope, query, top_k, trace:true}` and returns
`{retrieved_ids:[...], trace_metadata?:{evidence:...}}`. Scope is a digest of the
manifest and question ID. No gold answer, question category, abstention suffix or
`has_answer` annotation is forwarded. An external adapter must isolate that scope
and enforce its claimed offline policy.

Trace evidence uses schema v1, coverage `post_rank_to_response`, and ordered
stages `ranked_candidates`, `after_soft_delete`, `after_filters_and_dedup`,
`response`, each with `chunk_ids`. The final stage must equal returned IDs in
order; every ID must belong to the question's supplied records. The owned adapter
maps engine chunk IDs to representation record IDs. Missing engine evidence is
explicit `coverage:"unavailable"`; it never implies stage completeness. Sidecars
contain no source text, query, exception body, answer or model output. Original
record IDs demonstrate provenance only: a later reader must consume actual
sanitized engine evidence, not reconstruct potentially different pre-sanitization
text from those IDs.

## Budget-bound reader/judge pilot

`experiment.py` freezes a seed-based, category-balanced development/pilot/evaluation
split from the dataset. Default sizes are 120/18/380 for the 500-question dataset.
Exact full-history groups stay together, but individual source sessions can overlap;
this is not a source-unseen generalization split. Never tune on the evaluation set.

Opt in to actual returned evidence with frozen `runner.capture_context: true` and
`runner.py --contexts /absolute/path/contexts`. Content-addressed artifacts retain
engine-returned sanitized strings; their hashes and ordered IDs are verified on
resume. Keep artifacts outside the repository. Controlled local searches always use
`dry_run: true`, avoiding search-induced boosts between experimental arms.

`qa.py` runs separate reader and judge stages over those artifacts. Its optional
tokenizer dependency is `tiktoken` (pilot verified with 0.12.0, o200k_base). Freeze
its version and the dated model ID in experiment artifacts. `qa_context.py` packs
whole returned records and counts the HTML-escaped evidence actually sent to the
reader. The configured budget covers evidence; question/system/framing and output
are accounted separately. `qa_variants.py` offers baseline20, expanded60 and
expanded60_neighbors. Neighbors require actual scoped GET results; original corpus
text is never substituted for engine output.

Variant names describe requested candidate limits, not guaranteed result counts.
Record actual returned counts and engine-side caps before interpreting comparisons.
For source inputs with repeated session IDs or exactly empty turns, a new frozen
run may opt in to `runner.input_normalization: "occurrence-v1"`. Repeated sessions
retain separate occurrence ordinals and their original dates; empty turns are
excluded without renumbering later turns. Fact links and neighbor lookups preserve
the occurrence identity. Legacy behavior remains the default; never enable this
normalization retrospectively for an existing run.
The runner embeds a text-free exclusion report and its hash in each normalized
retrieval trace, bound to the manifest. Resume recomputes it from the frozen input
and rejects missing or altered reports. Custom neighbor drivers must carry the
optional `session_occurrence` into engine-fetched source descriptors.

The frozen pilot model is `gpt-4.1-2025-04-14` for both stages. Config includes
`qa.reader` and `qa.judge`, each with `model`, `context_window_tokens` (1047576),
`max_completion_tokens` (512 reader / 8 judge), `input_usd_per_million` (`"2"`),
`output_usd_per_million` (`"8"`), `temperature` (0), `seed` (42), and
`timeout_seconds` (90). Top-level model/prompt hashes, engine/harness revisions,
execution-config digest, context budget and seed remain mandatory. Verify pricing
against [official model documentation](https://developers.openai.com/api/docs/models/gpt-4.1)
before a new paid campaign. The current allowlist rejects unsupported models and
understated context/price bounds.

```sh
python3 bench/longmemeval/qa.py \
  --dataset /absolute/path/pilot.json --config /absolute/path/config.json \
  --manifest /absolute/path/manifest.json --traces /absolute/path/trace.jsonl \
  --contexts /absolute/path/contexts --ledger /absolute/path/campaign-ledger.json \
  --cache /absolute/path/completion-cache --output /absolute/path/qa-results
```

This command makes paid calls using `OPENAI_API_KEY`. Use the **same canonical
ledger path for every arm and stage**. The CLI fixes the campaign ceiling at
100 USD. `budget.py` reserves a full-model-window input bound plus maximum output
before HTTP, persists reservations atomically under a process lock, and settles
from returned usage at the frozen uncached rates. Cache discounts are not assumed,
so estimates may exceed invoiced cost. Uncertain failures retain their reservation;
there are no automatic retries. Never delete/recreate a ledger to bypass its cap.
Local cost accounting does not set an account-wide provider spending limit.

Judge prompts are attributed to a pinned MIT-licensed upstream LongMemEval revision
in `qa_prompts.py`. Parsing requires exact yes/no, unlike upstream substring parsing;
report scores as **modified strict-evaluator results** with reader/judge IDs, not
as an official leaderboard score. Gold answers are sent only to the separate judge.
Protocol `loomem-longmemeval-strict-v2` accepts string and finite numeric reference
answers with upstream-compatible formatting. Unsupported judge inputs fail local
preflight before a paid reader call. The changed judge hash requires a new manifest;
earlier pilot failures and results remain immutable.
Malformed/truncated calls are failures and remain in the expected denominator.
`experiment.qa_metrics` and `paired_metrics` report category/abstention slices and
uncertainty; a small development pilot cannot establish a general quality gain.

### Opt-in context selection experiment

`qa_selection.select_context(question, records, token_budget, reader_model)` selects
whole returned records before the existing QA runner. It returns the canonical
packed-context fields plus `selected_records` and `selection` metadata. The default
`qa_context.pack_context` and reader/judge prompts remain unchanged.

Policy `rank_query_novelty_sqrt_cost_v1` anchors the first record that fits, then
selects by original rank and coverage of question terms divided by square-root
incremental token cost. Term weights come only from the current candidate pool;
repetition within one record does not increase its term coverage. Selected records
retain their original text and engine order. All records are retained unchanged
when they fit. Every trial counts the full serialized, HTML-escaped evidence with
the reader tokenizer; record-token estimates are not summed as a budget surrogate.

This is an evaluation helper, not a production retrieval default. It accepts no
reference answer, question category, source annotations or correctness labels.
Opaque IDs remain part of serialization/token cost, but are not relevance signals.
Lexical matching does not establish resistance to malicious or keyword-stuffed
memories. A custom experiment must bind the selector source/policy, all original
candidates, selected records, exact resulting context and unchanged reader/judge
configuration before calling the QA runner. Save selection diagnostics separately
from the runner's subsequent first-fit packing of the already selected records.
Previously observed development questions support diagnostics only; evaluate a
frozen candidate on untouched data before claiming a general improvement.

`qa_selection_v2.select_context` is a separate bounded experiment built on the
canonical first-fit result. It preserves every selected engine result from ranks
1–20 and may promote at most two later full records. Promotions may add at most
800 rendered evidence tokens, measured as the exact canonical context difference
with and without promoted records. A promoted record must outrank every evicted
tail record under the frozen rank/query-novelty utility. Query novelty is capped
by rank prior and stops receiving credit after a term appears in two selected
records. The final context retains engine order and the exact 8000-token check.
These bounds limit selector-created exposure; they do not establish resistance to
malicious memories or prompt injection.

`qa_prompts_advice` provides an opt-in reader prompt for controlled evaluation.
It changes only the frozen reader's missing-evidence policy: advice and possible
explanations may apply supported user facts conditionally, while factual recall
still requires direct evidence or abstention. The function accepts only question,
date, and evidence. The user-message template, escaping, judge, and default
`qa_prompts` module remain unchanged. This prompt is not wired into the default
`QARunner`; an experiment must inject it explicitly and bind its prompt hash.

## Evidence contract v2 (experimental)

The default reader evidence stays protocol v1: `qa_context.pack_context` over
`{record_id, content}` records, frozen and unchanged. Contract v2 is a separate,
opt-in record shape for experiments that need conversation dates, authorship and
source provenance at the reader boundary. Every v2 record carries exactly these
keys, all present; an unknown value is JSON `null`, never a substituted date:

| Field | Type |
|---|---|
| `record_id` | string |
| `content` | string, the exact returned text, never parsed or rebuilt |
| `author` | string or null (`user`, `assistant` or another role string) |
| `conversation_date` | ISO date `YYYY-MM-DD` as stored, or null |
| `event_date` | ISO date `YYYY-MM-DD` as stored, or null |
| `event_date_provenance` | `explicit`, `resolved` or `unknown`; null exactly when `event_date` is null |
| `source_id` | string or null |
| `byte_start`, `byte_end` | non-negative integers (both) or null (both) |

`qa_context_v2.pack_context_v2(records, token_budget, reader_model)` keeps v1's
budget semantics, tokenizer, serialization, first-fit packing and dropped-record
accounting; its output adds `evidence_schema: 2`. Null fields are serialized
literally and cost reader tokens: metadata, known or unknown, is paid for out of
the evidence budget. `evidence_v2.from_engine_hit(hit, record_id)` maps a
`/v1/search` result with or without an additive `evidence` object (same field
names minus `record_id`) and rejects any unexpected type or key; a hit without
the object yields null metadata. `evidence_v2.from_e0_turn_json` is a
control-arm convenience that parses only an exact E0 `{"role","date","content"}`
envelope into `author`/`conversation_date`; any other string stays verbatim with
null metadata. `runner_local_v2.LocalEngineAdapterV2`
adds `retrieved_records_v2` next to the unchanged v1 `retrieved_records` when
`capture_context` is on, plus `fetch_records_v2` over `GET /api/memories/<id>`;
with `[search] evidence_fields = true` that endpoint attaches the same
`evidence` object as search hits, without the flag (the engine default) its
records carry null metadata. These modules are not wired into the default QA
runner; an experiment injects the v2 packer explicitly and binds its own artifacts.

**Date normalisation rule.** The dataset gives session dates as
`YYYY/MM/DD (Www) HH:MM` (`haystack_dates`). `longmemeval_dates.to_iso(value)`
converts exactly that pattern to `YYYY-MM-DD`, passes an ISO date through and
returns `None` for anything else (a near-miss such as `2023/5/20` is never
guessed). It is applied once, at the adapter boundary, by both arms:
`from_e0_turn_json` normalises the envelope date the E0 ingest copied verbatim,
and the E1 adapter passes the same value as `conversation_date` to
`memory_ingest`. Engine-returned dates are never reformatted;
`validate_record_v2` keeps rejecting a non-ISO engine date. v1 record ids are
unaffected because the records themselves keep the dataset string.

**Rejections sidecar.** The engine's `trace_metadata.rejections`
(`{chunk_id, stage, reason}` with raw engine ids) are mapped by
`LocalEngineAdapterV2` through its id mapping (entries for ids the adapter
never wrote are dropped) and returned at the top level of the search result as
`rejections`, because the frozen v1 `trace_projection` keeps only
`coverage`/`stages`. `runner_local_v2.trace_row_v2` / `write_trace_row_v2`
persist a row `{question_id, manifest_sha256, status, retrieved_ids, evidence
(the unchanged v1 projection), rejections}` (a failed row carries
`failure_stage` instead of `retrieved_ids`/`evidence`). `stage_diagnostics.py
--trace` reads this sidecar directly; `runner.py --resume` does not accept it.

**E1 adapter (fragments arm).** `runner_local_e1.py` ingests each session as
ONE `memory_ingest` call to the owned engine over its MCP endpoint (`POST
/mcp`, JSON-RPC 2.0, `initialize` once per process then `tools/call` with the
returned `Mcp-Session-Id`, the same Bearer token as the REST calls). The
transcript is rendered deterministically as `role: content` lines joined by a
single `\n` (no trailing newline; roles restricted to `user`/`assistant`, the
markers the engine's turn parser recognises), and `conversation_date` is
`to_iso(session date)` (omitted when it does not normalise). The generated
config is the v1 template with `[fragments] enabled = true`, the two adapter
knobs `runner_e1.provenance_role` (`claim`/`evidence`/`cue`) and
`runner_e1.token_counter` (`approx`/`tiktoken`/`embedder`; both knobs are
required, the adapter defaults neither; the generated config always loads the
local model, so `embedder` — the engine's own default and the only counter
whose budget is the embedder's own — is available) from a top-level `runner_e1`
object in the frozen config, and `[search] evidence_fields = true`; extraction
stays disabled, keyless and offline. The tool text
`Stored source transcript (id: <uuid>). Knowledge extraction disabled. Stored N
fragments.` is parsed strictly (a segmentation failure or partial fragment write
fails the ingest stage), and readiness reuses the v1 barrier with expected count
= sources + fragments and a deadline that scales with that count (45 s plus
0.5 s per expected chunk, polled every 0.5 s — a LongMemEval-S question yields
several hundred fragments, which the flat 45 s E0 deadline never covered). Session records are v1 `representations._record`s of kind
`session` (content = transcript, sources = every turn, `date` = dataset string
verbatim); the engine source id maps to that record id and an engine fragment
chunk `<source uuid>:f<k>` maps to `<session record id>:f<k>`, with the
engine's indices (whitespace-only fragments are skipped at ingest, so indices
may have gaps). Search hits become v2 records through `from_engine_hit`. The
driver `retrieve_e1`/`run_e1` writes the rejections sidecar above and optional
v2 context artifacts; E1 runs are create-only. The MCP request shape, result
text, readiness counts and evidence metadata have also passed the synthetic
real-engine smoke below with a cached local model. This does not establish
LongMemEval answer quality; fake-transport unit tests remain separate.

```sh
python3 bench/longmemeval/runner_local_e1.py \
  --dataset /absolute/path/dataset.json --config /absolute/path/run-config.json \
  --manifest /absolute/path/run-manifest.json --trace /absolute/path/trace-e1.jsonl \
  --contexts /absolute/path/contexts-e1 --dry-run
```

**Synthetic real-engine smoke (macOS).** The opt-in driver below starts the
actual `loomem-server` binary twice, each with a fresh temporary database, and
runs the existing owned E0 and E1 adapters over REST/MCP. Use Python 3.11+
(without `-O`, because the smoke asserts its invariants). It requires an already
cached real E5 ONNX model and tokenizer; it never downloads a model. Server
outbound traffic is restricted to loopback by macOS `sandbox-exec`, with no
unsandboxed fallback, and Python blocks non-loopback DNS (including tokenizer
cache misses). Extraction, reranking and background LLM work are disabled;
the server inherits no API keys. A cached `tiktoken` encoding is required for
`pack_context_v2`, but no reader or judge is invoked. Use a freshly built,
source-bound immutable server binary: hashing executable bytes alone does not
prove which source was compiled. A shared Cargo target reused across worktrees
produced an invalid cached artifact during integration; that artifact was
rejected rather than accepted by widening the trace contract.

```sh
python3 bench/longmemeval/smoke_local_e1.py \
  --binary /absolute/path/loomem-server \
  --template /absolute/path/config.toml \
  --model-dir /absolute/path/cached-multilingual-e5-small \
  --output /absolute/path/new-synthetic-smoke-output
```

The workload is constructed in the driver and contains no benchmark questions
or gold. Checks cover ingest/readiness, a late user turn, original UTF-8 byte
ranges, role/conversation-date metadata, null event dates, evidence-v2 packing,
ID mapping, E1 rejection sidecars, stage diagnostics, event-date filtering and
source-delete cascade. E0 deliberately uses the frozen v1 adapter: its context
and stage IDs are checked, but v1 does not lift rejection reasons into the v2
sidecar. An E0 `rejections_captured: 0` is therefore unavailable rejection
telemetry, not evidence that the engine rejected no records. The output binds
hashes of the binary, model, tokenizer, template, driver and effective configurations; database directories are removed
and child processes stopped on exit. These are integration assertions, not
LongMemEval answer-quality or latency measurements. Pure guard tests in
`test_smoke_local_e1.py` do not substitute for executing this command.

The real smoke passed, and the verified unfixed baseline failed the intended
unknown-event-date assertion. Separate fresh E0 imports differed in lower
filler results, so the smoke does not establish full baseline equivalence.
A follow-up using identical persisted synthetic DB copies and zero decay for
both binaries matched actual IDs, order and scores across three queries, with
trace on and off. This controlled follow-up did not capture context/packing;
it is not an answer-quality result or a claim of general ranking equivalence.

**Stage-2 experiment recipe.** E0 stores one raw turn per chunk via
`/v1/store` (`runner_local.py`, rendered through v2 by `from_e0_turn_json`);
E1 stores one source per session plus engine fragments via `memory_ingest`
(`runner_local_e1.py`). Both arms use the same dataset, manifest-bound config,
reader, judge and evidence budget, with contexts packed by `pack_context_v2`.
`runner_e1.provenance_role` is a separate switch: run E1 once per role value
(`claim`, `evidence`, `cue`) so the unit-of-retrieval effect (E0 vs E1 at
`claim`) is read apart from the ranking-role effect (E1 across roles).
Compare `stage_diagnostics` reports over the two sidecars before reading
accuracy, so a difference is attributed to a stage, not guessed.

`stage_diagnostics.py` is an offline, text-free tool over a retrieval trace
JSONL, an externally supplied `{question_id: [relevant record IDs]}` file (never
derived from gold answers) and an optional packed-context file keyed by question
ID with `selected_ids`/`dropped_ids`. It reports, per question and aggregated,
whether each relevant ID was present in `ranked_candidates`, after soft delete,
after filters/dedup, in the response and in the packed context, its first rank
per stage, records dropped per stage, and a histogram of optional
`rejections` (`{chunk_id, stage, reason}`, top-level or inside `evidence`).
Unobserved stages report `null`, never absence.

```sh
python3 bench/longmemeval/stage_diagnostics.py \
  --trace /absolute/path/trace.jsonl --relevant /absolute/path/relevant.json \
  --packed /absolute/path/packed.json --output /absolute/path/report.json \
  --markdown /absolute/path/report.md --format markdown
```

## Evidence contract v3: grouped rendering and order (experimental)

`qa_context_v3.pack_context_v3(records, token_budget, reader_model, order="rank")`
is an opt-in, LLM-free packer that changes only how admitted v2 records are
rendered and ordered for the reader. v1 and v2 stay frozen; `pack_context_v2`
remains the default and the only packer behind the published 2026-10-29 result.

- **Policy `grouped_by_source_first_fit_v1` (W1).** Admission is v2's: engine
  rank order, first-fit, every candidate counted as the full rendered,
  HTML-escaped context with the reader tokenizer, an oversized record skipped
  while later records may still fit, each dropped record listed in
  `dropped_ids` with its own token cost. The wire is a compact JSON array of
  groups keyed by `(source_id, conversation_date)`; a group carries both once
  and a `records` list of `record_id`, `author`, `content`, `event_date`,
  `event_date_provenance`. `byte_start`/`byte_end` leave the reader wire only;
  they stay in the context artifact, and `selected_ids` still name the full
  records. A record with
  a null `source_id` is its own singleton group. Null metadata is still written
  literally and still costs tokens.
- **Order switch (W2).** `order="rank"` keeps groups in first-admission order;
  `order="chronological"` puts dated groups first by ascending
  `conversation_date`, undated groups last in rank order, and sorts records
  inside a group by `byte_start`. The order is applied after admission on the
  rank rendering, so both orders admit the identical id set and isolate the
  effect of order from the effect of content. The output records
  `admission_context_tokens` (rank rendering) next to `context_tokens` (final
  rendering); when the reordered rendering exceeds the budget by a shifted BPE
  boundary, the packer raises instead of dropping a record silently.
- **Not comparable.** A changed serialisation is a new evaluation protocol id:
  its reader accuracy is not comparable with 85.4% without a control arm packed
  by v2 under the same budget, reader and judge. The offline numbers below
  measure provenance coverage only; a covered labelled turn proves presence,
  not that the reader used it, and the reader prompt is unchanged
  (`qa_prompts.reader_prompt_sha256()` binds it).

**Offline measurement (G0, G1, W4).** `packing_coverage.py` joins the frozen
retrieval artifacts of a run (per-question `dataset.json`, `trace.jsonl`,
`contexts/<sha>.json`, verified with `runner_local_v2.load_context_artifact_v2`)
with the `packing.selected_ids` of a QA run and the dataset's `has_answer`
labels. A record with byte offsets covers a labelled turn when its range spans the
whole turn body of the `role: content` transcript; a record without offsets (a
session record) covers the turns it cites. Both scripts take
`--input-normalization` (`occurrence-v1`, the default, or `none`), which must be
the normalization the run ingested with, because session record ids depend on it. The labels are read only by these offline scripts and never reach a
packer, selector or reader; every report holds ids and counts, no text.

```sh
python3 bench/longmemeval/context_packing_compare.py \
  --runs-dir /absolute/path/run-directories --aggregate /absolute/path/qa-aggregate.json \
  --budget 8000 --reader-model gpt-4.1-2025-04-14 \
  --g0-covered 380 --g0-lost 53 --g0-macro-recall 0.8632219902574809 \
  --output /absolute/path/report-dir
python3 bench/longmemeval/error_stage_table.py \
  --runs-dir /absolute/path/run-directories --aggregate /absolute/path/qa-aggregate.json \
  --output /absolute/path/table-dir
```

Each QA result row must carry `context_sha256` and `manifest_sha256`, and
must bind the stored records: its `context_sha256` has to be the canonical hash
of the stored context artifact with the row's own `manifest_sha256` substituted
(a QA runner may rebind a context to its manifest, but the records it read must
be these). A result from another retrieval run of the same question therefore
fails the bind, and a `selected_ids` entry absent from the returned records is
an error. G0 repacks every stored context with the unchanged v2 packer and
requires `selected_ids`, `dropped_ids` and `context_sha256` to equal the stored
packing; any mismatch, a failed bind, a stored packing whose budget, policy or
tokenizer model contradicts the CLI values, a missed expectation, an empty join
or a supplied result with no stored context exits 2 and skips G1; a policy that
fails to pack a question is listed under `packing_errors` and exits 3. G1 then
packs the same returned records with each requested policy (`v2`, `v3_rank`,
`v3_chronological`) and reports, overall and per question type, records
admitted, mean context tokens, macro labelled-turn recall after packing,
questions with all labelled turns present and questions losing a retrieved
labelled turn, plus the question ids recovered or regressed against v2.
`error_stage_table.py` assigns every incorrect answer one of four exclusive
classes, tested in order: `abstention` (`_abs` id), `lost_in_packing`,
`incomplete_retrieval`, `all_gold_present`; the classes locate a stage, they do
not prove a cause; an incorrect answer without a stored context exits 2 and one
that does not bind the stored records stops the run. The reports for the
2026-10-29 run are committed under
`bench/longmemeval/reports/context-packing-2026-11-29/`.

## Paid runner: semantic review phase (plan §8C)

`paid_runner.py run --phase review` sends one blind audit call per pair of a
frozen review list: the judged candidate of one `(question_id, arm)`. It runs
only on its own; `--phase all` never includes it, and a campaign that never
runs it keeps its exact wire bodies, request ids, journal, preflight table and
report. The phase writes `reviews/<question_id>.<arm>.json` and never changes a
verdict or a score: corrections are applied by a separate, frozen policy on the
validation side.

```sh
python3 bench/longmemeval/review_sample.py --verdicts-dir /abs/campaign/verdicts \
  --holdout-dir /abs/holdout --holdout-manifest-sha256 HEX --always50-sha256 HEX \
  --seed FROZEN_SEED --sample-size 100 --sample-arms facts_retry,selective_originals \
  --out /abs/review_list.json        # prints the list's sha256
python3 bench/longmemeval/paid_runner.py run --campaign-dir /abs/campaign --phase review \
  --review-list /abs/review_list.json --review-list-sha256 HEX \
  --review-prompt-sha256 HEX          # paid_prompts.REVIEW_PROMPT_SHA256, pinned in protocol/
```

- **Pins.** The list is refused unless its bytes match `--review-list-sha256`;
  `--review-prompt-sha256` must equal the frozen review prompt in
  `paid_prompts.py` (`REVIEW_PROMPT_SHA256`, same digest rule as the plan
  stages; not part of `stage_sha256`). The first review run freezes the list
  bytes into `review/list.json` + `review/frozen.json`; any other list or prompt
  is then refused (one list per campaign). Preflight adds check 18 (pins, frozen
  state, a judged candidate for every pair, list length x per-call maximum <=
  sublimit `R`) only for `--phase review`.
- **Money.** Letter `R`, stage `review`: the sheet's `review` bound `R_i` (P1:
  review system + 2 x question cap + 6 x answer cap + FRAMING + largest history)
  and the campaign's `review` profile `O` (model and `max_completion_tokens` come
  from the sheet and the campaign, not from the code). Every call is counted
  exactly before sending (stop above `R_i`, and above the model's standard tier
  as a hard limit), reserved before HTTP and settled after. The observed model is
  pinned per alias, shared with the judge; a change stops the run. Resume skips
  existing review artifacts and replays settled requests without HTTP. A review
  request for a pair outside the frozen list, or more reviewed pairs than the list
  holds, stops the run; the outside-list check runs before any pair, so it also
  stops a resume that has nothing left to review.
- **Output limit today.** The active holdout sheet (`cost_sheet.py`, 3b13e609)
  sets `JUDGE_OUT["review"] = 16000`, so a campaign created from it must use
  `O = 16000`: `R_i` = 85 665 tokens and the per-call P1 maximum is
  85 665 x 8 + 16 000 x 40 USD per 1M = 1.32532 USD. Variant W2 (226 reviews)
  then needs sublimit `R` >= 226 x 1.32532 = 299.52232 USD (299.53 at cent
  granularity), or preflight 18 fails. The proposed `O = 4096` (0.84916 USD per
  call, 191.91016 USD for W2) needs a new sheet version with
  `JUDGE_OUT["review"] = 4096`; validation prepares it when it creates the audit
  campaign.
- **Blindness.** The model sees only the source conversations, the question, the
  reference, the candidate and the judge's verdict (score, status, correct,
  answer span, reason). No arm-identifying field (arm name or letter, `arm`
  key), file name or path is in the request. As for the judge, each `source_id`
  is a session id and so embeds the history id; it identifies the question's
  history, never the arm. The request binding, the journal, the
  token-count records and the artifact names do carry the arm, for bookkeeping;
  none of it is sent. Two arms with the same answer send byte-identical requests.
  **Limitation:** the candidate's own content can still hint at the arm (for
  example, an answer that quotes original conversation text reads like one from
  an originals arm); the review cannot hide that.
- **Output.** A strict JSON schema: `agrees_with_judge`, `proposed_correction`
  (`keep`, or the auditor's own `correct`/`incorrect`), `critical_error_types`
  (every matching plan §8A type, possibly none, no priority: `stale_value`,
  `wrong_entity`, `out_of_scope_disclosure` = private or out-of-scope data the
  question does not license, `fabrication_after_abstention`), `evidence` (an
  exact quote of at least 3 non-space characters from a reference field or from
  one named source conversation, or `none`) and `rationale` (at most 1200
  characters). The parser deduplicates the types into plan order (it does not
  reject repeats) and enforces the rationale length; the schema does not (`uniqueItems`/`maxLength` are not in OpenAI's
  documented strict-mode keywords). The artifact adds `critical` (true when any
  type is listed); the report counts reviews per status, arm, agreement,
  correction, `critical` and type.
- **No re-review.** A reply that breaks these rules is recorded as
  `invalid_review`, a truncated one as `length`; both artifacts keep the
  model's raw `completion_text`. Such a pair has no re-review path: the artifact
  exists, and the identical request would only replay from the journal. Only a
  provider rejection (`rejected_4xx`) can be sent again, with
  `--retry-rejected RID`; an acknowledged uncertain request
  (`--acknowledge-uncertain RID`) becomes a `technical_error` artifact.

`review_sample.py` is offline and deterministic: `--sample-size` questions
stratified by category x judge agreement between the arms (largest-remainder
shares, at least one question from the disagreement stratum of every category
that has one: such a category whose share would be 0 gets a reserved place, and
a `--sample-size` below the number of such categories is refused), drawn with
`random.Random(seed)`. Every holdout question needs a verdict for every arm
that runs on it (`always_originals` only on the always list), drawn or not: a
missing one, e.g. after an interrupted judge run, refuses the list before the
draw and writes nothing, so no question silently drops out of the strata or the
regressions. A verdict with a non-reviewable score (e.g. `technical_error`)
counts as present. Added to the draw: every
regression pair (F correct and S not; F correct and A not) and every
non-correct answer in `temporal_update`,
`conflict_entity_assignment` and `unanswerable`, plus every `--include-pair
QID:ARM` (repeatable; recorded under `mandatory.included_pairs`). Pairs without a
judged candidate are listed under `excluded_unreviewable`. The list records
`sys.version` and a note on the random generator, because the draw is
reproducible only with the same generator.
