# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `[llm.providers.<name>] timeout_floor_secs` raises the per-request timeout
  of the background LLM calls (knowledge extraction, entity NER, compression,
  profile, dream, memory generator, reflect, manifest) to at least this
  value, for a slow local model such as Ollama on CPU. The request-path
  calls with a fallback (contradiction check, multi-query, rerank, semantic
  context, content type, the event date of `memory_store`) keep their short
  budgets. The default `0` changes nothing. The startup line shows
  `timeout_floor=<n>s` when it is set. A consolidation pass stays bounded by
  `[worker.consolidation] timeout_secs`, so set it above the floor.
- `[llm.providers.<name>] structured_output = true` makes knowledge
  extraction (`memory_ingest` and the admin reprocess) send its reply format
  as a strict `response_format: json_schema`. A server that enforces it,
  such as Ollama (checked with 0.21.2), then returns every fact field: small local models such as
  qwen2.5:3b otherwise leave out `confidence`, and the whole chunk fails to
  parse. The reply still goes through the same strict parse. A server that
  rejects the field fails the extraction call with its status; there is no
  retry without the schema. The default `false` sends the request unchanged.
  The startup line shows `structured_output=on` when it is set. Other LLM
  calls do not use the flag.
- `loomem-server` can be embedded in an application (the host) that
  authenticates requests itself. The `server` module exposes `build_state`,
  `BuiltState`, `api_router` (every API and MCP route with its layers and
  request tracing, without the dashboard fallback), `serve` and `AuthMode`.
  In `AuthMode::External` the router assigns no identity of its own: it
  resolves no token, mounts no OAuth routes and does not read the
  `Authorization` header; a protected route, MCP included, answers 401
  unless the host attached an `AuthContext` to the request; an attached
  context that is malformed or inconsistent is refused with 500 and an
  ERROR line on the `audit` target naming the failed check.
  Well formed means stream ids and `user_id` in the key alphabet (letters,
  digits, `_ - . @`, 1 to 128 bytes) and memberships that include the
  context's own stream. Consistent means no stream id listed twice in the
  memberships, and a membership on the context's own stream with the
  context's role and with its scope as source (`AuthContext::single_stream`
  always builds such a context). The admin flag is independent of the
  role, and memberships on other streams may carry any role and source.
  Any well-formed, consistent context is accepted: its stream,
  memberships, role and admin flag are the host's decision, and every
  protected route checks the caller's authority against them (see the
  route authority and shared-scope role entries under Security, including
  what they leave as they are: instance-wide diagnostic counters,
  `DELETE /mcp` by session id, the error answer of MCP `memory_history` and
  `memory_delete` for an unreadable chunk, and the behaviours the
  shared-scope role entry lists). Guarantee for the primary stream: REST
  decides by the context's global role and scope while MCP decides by the
  membership's role and source when a call names a `stream`; because an
  inconsistent context is refused, both use the same role and scope inputs
  for the primary stream. The guarantee applies to that stream. For a
  caller without the admin flag, a
  membership on another stream is reachable over MCP (decided by
  that membership) but not over REST, except through the reads of
  `POST /v1/ambient` and `scope=shared`; with the admin flag, REST acts on
  any stream with the global role and scope while MCP acts only on
  membership streams with the membership's role and source, so the two can
  disagree on write, delete and dream for a stream other than the primary
  one; and `scope=private` resolves a stored user record by `user_id`,
  independently of memberships. When a database contains user records
  from another system, a host must remove those records before admitting
  `scope=private`. An ordinary
  profile read (`memory_profile`,
  `POST /v1/context-pack`) regenerates a
  missing, expired or stale cached profile with a model call for any
  caller who can read, so a host that wants to bound that cost has to
  bound it itself. Over MCP an admin context is bound to its memberships
  like any caller (stream resolution does not consult the admin flag), so
  a host that needs an admin to act on another stream over MCP must attach
  a context holding a membership on it; REST admin routes are not limited
  this way. Until now the only way to run that way was
  `LOOMEM_ALLOW_UNAUTH=1`, which
  makes every request that reaches the server an admin. The stock binary
  and the default `AuthMode::BearerToken` are unchanged. Loomem creates and
  manages no accounts: the role on an attached context is the host's, and
  the router accepts a ready `AuthContext` or refuses.

- Hosted shared engine: `status` reports the scope's at-rest encryption state
  (`encryption`, the non-secret snapshot of `GET /v1/encryption/status`) and
  `undecodable_chunks`; the scoped jobs `encrypt_backfill` and
  `rekey_name_index` run the ADR-013 backfill and the name-index rekey for one
  quiesced scope over the JSONL protocol, with the result delivered by `await`;
  `revoke` waits for a running maintenance job instead of aborting it. The
  backfill requires a checkpoint of the generation or a valid `snapshot_token`
  and records a `failed` progress entry on error. Each
  scope open logs the encryption startup line. A scope the current key cannot
  decode is refused at `open_scope`, which the new tests pin down.

### Changed

- `loomem-core` no longer depends on `chrono`, which is unmaintained
  (RUSTSEC-2026-0543); neither does `loomem-server`. Time formatting, date
  parsing and calendar arithmetic live in `loomem_core::timefmt`, and every
  stored or exposed time string is byte-identical. The trade-off: the engine
  now owns a few hundred lines of calendar code instead of a dependency. It
  is pinned by goldens recorded from the previous chrono-based
  implementation (the generator is kept in `tools/timefmt-golden-gen`) and
  by round-trip tests over every day within ±10,000 years of 1970. One
  behaviour change, in `date_resolver`: every relative-date phrase (days,
  weeks, months, yesterday/tomorrow, last week/month, last weekday) is now
  checked. A phrase whose shift leaves the supported calendar or whose
  amount does not fit ("99999999999 days ago", "3000000000 months ago",
  "yesterday" on the earliest date) resolves to no date instead of
  panicking. A week or month count that overflowed used to panic in debug
  builds and, in release builds, wrap to a wrong date (for months even a
  future one); it now resolves to no date. A month shift that crosses into
  a negative year ("24316 months ago"), which used to panic in debug builds
  and resolve to no date in release builds, now gives that proleptic date.
  Four public functions now take primitive values:
  `search::operation::plan` takes the reference time as
  `timefmt::UnixInstant` (unix seconds and nanoseconds, a leap second as
  nanoseconds of one billion or more, so a reference such as
  `23:59:60Z` selects the same days as before),
  `HybridSearchEngine::with_fixed_time` (feature `evaluation`) takes unix
  seconds, and `event_date::extract_event_date` and
  `date_resolver::resolve_date` use `timefmt::Ymd` dates.

- `loomem-server` no longer depends on `chrono` either, so it has left the
  workspace and `Cargo.lock` (with `iana-time-zone`,
  `iana-time-zone-haiku`, `android_system_properties` and the
  `windows-core` family it pulled in), and `.cargo/audit.toml` no longer
  accepts RUSTSEC-2026-0543. No behaviour change: every time string the
  server stores, returns, logs to audit files, puts in file names, sends to
  a model or uses in a cache key is byte-identical, and every date it
  parses is accepted or refused as before. Six golden tables recorded from
  chrono 0.4.45 pin what the server used beyond the existing ones
  (millisecond timestamps, the `Debug` and serde spelling of a UTC time,
  day differences, more RFC 3339 inputs, and a client reference time
  carried through the parse into every read of it, leap second included),
  and request-level tests pin the search date filters, cache identities
  and explicit bounds derived from such references. Inputs that used to
  panic: a system clock before 1970 or past the calendar range made every
  clock read panic. Now a write stamped with a clock before 1970 fails
  instead of storing a wrong timestamp, and nothing is written:
  `POST /v1/store` and `POST /v1/stats/feedback` answer 500, and MCP
  `memory_store` answers with a tool error. The legacy reprocess job skips
  such a source chunk before extraction (no model call), counts it as an
  error and leaves the chunk as it was, so it can be retried. Feedback
  rating events record the clock's true, negative milliseconds. Reads that
  only feed a response (stream stats, ranking, decay, filter bounds) take
  the negative seconds, wrapped or clamped to `0` where the code converted
  to `u64`. Past the calendar range the snapshot-token checks refuse with an
  error and an existing checkpoint counts as not fresh. Two public functions
  take primitive values:
  `handlers::date_filter::extract_date_filter_at` takes the reference time
  as `timefmt::UnixInstant`, and
  `handlers::backfill_encrypt::validate_snapshot_token` takes today as
  `timefmt::Ymd`. The chrono 0.4.45 reference stays only in the standalone
  generator `tools/timefmt-golden-gen`, outside the workspace.

- A failed LLM chat call writes one WARN line, not two or more. The
  provider-level `LLM chat failed: …` line (transport error or non-2xx
  status) is now DEBUG, like the `LLM chat: …` line, and keeps provider,
  model, site and latency. The call site writes the WARN. Retry attempts of
  `llm.compress` and `llm_ner` log at DEBUG; their final failure logs one
  WARN. A non-2xx reply to `multi_query` now logs its own WARN and keeps
  the original query. The reprocess contradiction check and MCP
  `memory_profile` now log their own WARN, and so does the semantic
  evidence selector (`semantic_context`) for a transport error or a non-2xx
  status. Call-site WARN lines show the full error chain. Log filters that
  match `LLM chat failed` at WARN no longer see these lines.

- `loomem-server` builds both of its binaries on one library. Its modules
  were compiled twice, from `main.rs` for the stock binary and from `lib.rs`
  for the hosted engine, with two `AppState` definitions, and the library
  ran no tests. `lib.rs` is now the only module tree: `main.rs` only sets up
  logging, loads the config and starts the server or the `--reembed` mode,
  the unit tests run in the library (`cargo test --lib`), and one
  constructor assembles `AppState` for the server and the hosted engine.
  No behaviour change: snapshot tests pin the route table and the MCP
  `tools/list` result.
  The startup log lines keep their text and level, but their `target` is now
  under `loomem_server::server::…` instead of `loomem_server`; prefix filters
  such as `loomem_server=…` still match.

### Fixed

- A timestamp later than the clock (the clock was stepped back, data came
  from another host, or ingest was stamped by a fixed evaluation clock set
  ahead) no longer breaks time arithmetic. The decay worker leaves such a
  chunk as it is for the cycle instead of panicking in debug builds or, in
  release builds, wrapping its age, scoring it 0 and marking it dormant. The
  implicit-boost cooldown counts a future `last_implicit_boost` as a boost
  just now, so no boost is applied, instead of panicking or ignoring the
  cooldown. The cached-profile age written to the debug log saturates at 0
  instead of panicking debug builds with debug logging on. Search time decay
  treats a future timestamp as age 0, so its factor is at most 1 and a
  future-dated chunk no longer outranks an identical current one.

- With `[llm] fallback_to_regex = true` (the shipped default),
  consolidation now uses regex compression for every failed compression
  call, as documented: also for a non-retryable 4xx (for example a 404 for
  a model the provider does not know), which failed before without the
  fallback, and for a 2xx reply that does not parse, has no choice or is
  cut at the output cap. Such chunks were counted as consolidation errors
  and failed again on every run. Every final failure is now counted in
  `llm_failures_recent`. With `fallback_to_regex = false` the error goes to
  consolidation as before, with one WARN line.
- Rewriting a chunk no longer drops fields this binary does not know.
  Unknown chunk fields were ignored on read, so any read-modify-write (the
  access count bumped on retrieval, a boost, consolidation) silently
  deleted data that a newer release, a fork or an embedding binary had
  written, for example after a rollback. `Chunk` and the structs nested in
  a chunk row (`ExtractionMeta`, `FragmentMeta`, `SourceTag`) now keep them
  in a new public field `extra` (`#[serde(flatten)]`, a JSON map) and write
  them back, on the plaintext and the encrypted path. Their values are
  kept, not their bytes: on rewrite unknown keys follow the known fields
  in sorted key order, numbers are re-serialized (`2.50` becomes `2.5`, an
  integer outside the 64-bit range loses precision), and of a duplicated
  unknown key the last value wins. A row without unknown fields serializes
  byte-identically, and legacy rows decode as before, including the legacy
  string form of `source`.
  - With at-rest encryption on, only `content`, `metadata` and
    `extraction_meta` (including its unknown fields) are inside the
    encrypted payload. Unknown top-level, `source` and `fragment` fields
    stay outside it in plaintext, also after the encrypt backfill.
  - Equality of `SourceTag` and `FragmentMeta` now includes unknown
    fields: two values that differ only there are no longer equal.
  - Limits: an unknown enum variant (for example a new fact type) still
    fails to decode; the encrypted payload's shape cannot be extended this
    way; other row types (graph rows, for example) are not covered; and
    the protection applies only when the older binary already contains
    this change.
  - The positional (JSON array) form of these structs, which the engine
    never wrote, is no longer accepted.
  - New `RocksDbStore::decode_chunk_envelope` decodes a stored row without
    decrypting it (field values as stored, no envelope key in `extra`);
    the `/admin/streams/stats` scan uses it.
  - Code that builds any of these four structs with a struct literal must
    add `extra: Default::default()`. A chunk whose unknown fields contain
    the reserved envelope key `encrypted_payload` is refused on write
    instead of being stored. The evaluation ingest-readiness receipt still
    rejects unknown fields inside its nested objects.

### Security

- Protected HTTP routes now check the caller's authority themselves instead
  of relying on every authenticated caller being an admin. Twenty routes
  checked nothing beyond an authenticated request, and a few checked the
  wrong thing. The stock server authenticates every caller as admin (the one
  API key, or no key on loopback), so none of its responses change; a refusal
  answers 403 (400 for a malformed stream id).
  - Admin only: `GET /v1/status`, `/v1/namespaces`, `/v1/generate-memory-md`,
    `/v1/health/index-sync`, `/v1/graph/stats` and
    `/v1/advisory/effectiveness`, and `POST /v1/retag-all`,
    `/v1/embed-missing`, `/v1/score-all`, `/v1/build-graph`,
    `/v1/extract-entities`, `/v1/re-embed-all`, `/v1/rebuild-tantivy`,
    `/v1/reprocess-legacy`, `/v1/reset-backfill`, `/v1/reset-importance`,
    `/v1/advisory/outcome`, `/v1/advisory/adjust-weights` and
    `/v1/associations/consumed`.
  - `POST /v1/boost` and `/v1/tag-tier` change only a chunk in the caller's
    own stream, and a Reader on a shared-scope key may not use them (the
    rule of `/v1/store`). `POST /v1/dream` runs only on the caller's own
    stream, and on a shared-scope key only for an Admin (the rule of MCP
    `memory_dream`).
  - `POST /v1/ambient` checks the `stream` it retrieves from, keeps only
    chunks of streams the caller holds a membership on (it compared a
    free-form tag before), and serves its response cache to admins only.
  - `scope=shared` (`GET /api/dashboard/memory`, `POST /v1/search`) needs a
    membership on the shared stream, as MCP requires.
  - A chunk the store cannot read has no known owner: `POST /v1/purge/{id}`,
    `POST /v1/delete`, `DELETE /api/memories/{id}` and
    `GET /v1/memory-chain/{id}` refuse a non-admin caller for it, with the
    route's own ownership refusal, and keep the row. An admin gets the same
    answer as before, so an admin can still purge an unreadable row.
  - Not covered: instance-wide diagnostic counters (LLM failure counts,
    undecodable rows, association clusters) stay visible in
    `GET /v1/my/stream-stats` and the MCP `memory_status` and `memory_stats`
    tools; `DELETE /mcp` ends any MCP session whose id the caller knows; and
    MCP `memory_history` and `memory_delete` answer an error, not a refusal,
    when the chunk cannot be read (the row is kept).
  - A new test drives a non-admin caller over every protected route and
    every MCP tool, over an index that holds other streams' chunks, and
    fails for a route added without an authority decision.
- The shared-scope role rules now hold on every write and delete route and
  MCP tool whose rule follows from existing code. A caller on a
  shared-scope key needs a role that can write to write, and the Admin role
  to delete; a private-scope key is not limited by role. Four routes lacked
  their rule: `PUT /api/memories/{id}` (now the write rule of `/v1/store`),
  `POST /v1/purge-namespace` and `POST /api/namespace/{ns}/purge` (now the
  Admin-role rule of `/v1/purge/{id}`), and `POST /v1/associate` (now the
  write rule MCP `memory_associate` already applies). A refusal answers 403
  with the message of the route the rule comes from. The stock server's
  caller is an Admin, so none of its responses change. One side effect for
  other callers: a shared-scope Reader now gets 403 on `POST /v1/associate`
  whether or not the associator is enabled; with it disabled, it used to get
  200 with an empty list.
  - Left as they are, because neither the role model nor MCP settles them:
    - `GET /v1/advisory` records a decay-history entry whenever it computes
      a decay adjustment, and with `refresh` rewrites the stream's cached
      advisories, which `POST /v1/search` shows to every holder of the
      stream.
    - `POST /v1/search` raises the importance of its top three results
      (+0.1, capped at 1.5, at most once per chunk per day) and, with the
      shipped `config.toml`, resets their score and counts their access, for
      any role, a shared-scope Reader included: the one way a Reader shifts
      shared ranking, bounded by design. MCP `memory_search` and
      `memory_context` have none of these side effects.
    - `PUT /api/memories/{id}` lets a shared-scope Writer overwrite content
      in place with no earlier version kept, where MCP `memory_store` with
      `supersedes` keeps it.
    - Ratings (`POST /v1/feedback`, MCP `memory_feedback`) rewrite a chunk's
      rating tally for any role. Nothing reads the tally for ranking today;
      if it ever feeds ranking or decay, ratings need the write rule in REST
      and MCP.
    - `POST /v1/stats/feedback` (usage records and the stream's MRR),
      `POST /v1/dream/trigger` (latent associations), MCP `memory_profile`
      with `refresh` (regenerates the profile or manifest with a model call;
      an ordinary `memory_profile` call and `POST /v1/context-pack`
      regenerate it too when the cached one is missing, expired or marked
      stale by a newly stored memory), and `DELETE /mcp`.
    - Where the role comes from: REST uses the caller's global role and
      primary stream; MCP uses the membership role when a call names a
      `stream` and the global role otherwise, so a caller whose global role
      and membership role on its own stream differ is decided differently
      by the two.
  - A new test drives seven callers (a private-scope and a shared-scope
    Reader, Writer and Admin-role caller, and an admin) over every protected
    route and every MCP tool, plus callers with memberships of mixed scope or
    role, and checks that a refused request leaves every row of the default
    column family as it was.

## [0.6.0] - 2026-12-01

Everything on `main` since v0.5.5. The minor bump is for the shipped
`config.toml`: the four quality levers of the holdout-200 "candidate"
configuration are now on (`vector_fill_missing`, `state_followup_enabled`,
`tolerate_trailing_json`, `prompt_variant = "relations_v2"`), after an A/B on
the same 200 questions against the previous defaults (see Changed). The code
defaults are unchanged, so an installed `config.toml` that does not name these
keys keeps its previous behaviour until they are added, and existing databases
load unchanged. The rest of the release ships off by default and byte-identical
when left so: the other search and extraction levers from the holdout work
(latest-state and event-date boosts, synchronous rerank, exact-content dedup,
reranker document levers, temporal grounding, the `relations` prompt variant),
two `memory_search` rendering options (predecessor line, group headers), the
paid-path benchmark runner with its offline packing experiments, CI that runs
only the jobs a change can break, and the grouped dependency bumps, including
the move off the yanked `sha2` 0.11.2.

### Added

- `memory_search` can render the direct predecessor of an updated hit on a
  `↳ previously [date]: …` line under it, charged to `max_context_tokens`,
  behind `[mcp] search_include_predecessor` (default off, byte-identical).
- `[search] event_date_proximity_boost` boosts chunks whose event date is
  inside or near the query date range (default 0.0 = off, byte-identical).
- `[search] latest_state_boost` promotes later statements for questions
  about the current state ("now", "currently", "still", "so far", …): each
  positive candidate score is multiplied by a factor from 1.0 (oldest
  distinct statement time in the fused pool, by rank) to the boost (newest),
  so an update can outrank the earlier state it changes (default 1.0 = off,
  byte-identical). It lifts every later statement whatever its topic, so
  A/B it before enabling; chunks without a conversation date
  (`memory_store` writes, dream/consolidation output) fall back to their
  write timestamp and usually rank as newest. It only reorders the fused
  pool (3 × `top_k`); it is skipped when the request carries a date filter;
  it is largely inert for Temporal-class queries (their final order is by
  timestamp); with the cross-encoder reranker on, the reranker reorders its
  head slice, but the promotion decides which candidates enter it;
  graph-only and multi-query candidates added after it are not boosted.
- `[search] vector_fill_missing` gives fused candidates that came in through
  a non-vector lane (BM25, rare-term lane) but sit below the vector lane's
  cut their real query cosine instead of a vector score of 0.0: the same
  query embedding and embedding list as the vector lane, the same
  `vector_similarity_floor`, divided by the lane's max and clamped to
  [0, 1] (default `false` = off, byte-identical, no extra work). It only
  rescores candidates already in the pool: a fact in no lane stays out.
  It lifts stale candidates as well as updates, so it was A/B'd before
  becoming the default (see Changed below);
  with the shipped `decay_match_relief = 0.70`, a filled vector score also
  feeds the match-quality decay relief, so filled older candidates lose
  part of their age penalty too. It costs one pass over the in-memory
  embedding list and one cosine per filled candidate, with no storage read.
  Vector-only hits get no BM25 fill. BM25 sub-query hits
  (`multi_query_enabled`) join the BM25 lane before fusion and are filled;
  graph, vector multi-query and operation-lane candidates added after
  fusion are not. It applies to `/v1/search` (and MCP `memory_search`) and
  the hosted compat search; the ambient path is not filled.
- `[search] state_followup_*` (six keys, master switch
  `state_followup_enabled`, `false` = off when introduced, on since the
  Changed entry below; byte-identical when off: no store
  read, no embedding, no re-sort) adds a state follow-up lane after the
  first hybrid fusion: up to `state_followup_max_seeds` (3) state facts are
  taken in rank order from the requested top-k of the fused pool
  (`extraction_meta.fact_type` in `state_followup_fact_types`, default
  `["project_state", "event"]`, latest, not superseded, not soft-deleted),
  each seed's stored vector is reused (a fresh embedding with the query
  embedder only when the vector is missing, one embedder call per such
  seed; no LLM) and ranked against the already filtered embedding list
  (`state_followup_hits_per_seed`, 60), and the hits join the fused pool:
  the seed itself, ids already in the pool and soft-deleted chunks are
  skipped (existing candidates keep their exact scores), hits below
  `vector_similarity_floor` are skipped, the rest are normalized by the
  seed's best non-seed cosine and scored `hybrid_weights.vector x
  normalized cosine x state_followup_weight` (1.0) with the same decay
  relief, trust/provenance and attribution multipliers as fusion; the pool
  is then re-sorted and re-cut to 3 x max(`top_k`, request top_k), so
  follow-up hits can push lower-ranked candidates out and change the top-k
  membership (A/B before enabling). Skipped under a date filter unless
  `state_followup_with_date_filter = true` and for Simple-class queries;
  without an embedder a seed without a stored vector is skipped. Applies
  to `/v1/search` and MCP `memory_search`; not to the hosted compat search
  or the ambient path. `debug_channels` responses gain a `state_followup`
  object (seeds, injected ids, seeds from store, embedded count) only when
  the step ran. Motivation: r5 holdout diagnosis § B.15
  (the update of a state is far from the question but close to the stale
  fact that is in the top-k; seeding with the stale fact pulled the update
  into the top 60 in 8 of 9 measurable cases); cost measured offline on
  the r5 DB copies in a follow-up report, needs a holdout A/B.
- Reranker document text levers, off by default and byte-identical when left
  so: `[search] rerank_date_prefix` dates each reranker document like
  `memory_search`, `rerank_llm_max_chars` sets the LLM reranker's
  per-document cap (200 = previous), `rerank_onnx_max_tokens` truncates ONNX
  cross-encoder pairs (0 = none, otherwise at least 16).
- `memory_search` can insert `## <key>` group headers (per source session or
  per day; order and numbering unchanged, none for aggregation queries),
  behind `[mcp] search_group_by` (default `"none"`, byte-identical).
- `[search] content_dedup = "exact"` collapses only byte-identical search
  results (plain chunks of at least 30 bytes, never fragments), so an update
  or negation after a long shared opening is no longer hidden. The default
  `"prefix"` keeps the previous rule (a leading run over 80% of the shorter
  150-char lowercase prefix, both at least 30 bytes, with the fragment
  exceptions) byte-identical; drops keep the `content_prefix_dedup` reason.
- `[search] rerank_sync` reranks on the request path, so the fresh
  `/v1/search` response already carries the reranked order; on error or
  after `rerank_sync_timeout_ms` (default 2000) it keeps the fused order
  (default off = async-to-cache only, byte-identical).
- `[knowledge_extraction] temporal_grounding` drops extracted facts whose
  relative time ("three weeks ago", "yesterday") or `event_date_context` is
  not in the source chunk: `"filter"` keeps the prompt unchanged,
  `"prompt_and_filter"` also adds a grounding notice to the extraction prompt
  (default `"off"`, byte-identical).
- `[knowledge_extraction] tolerate_trailing_json` admits the first complete
  `{"facts": […]}` object of an extraction reply when the rest, whitespace
  trimmed, is at most 8 characters of `}` and `]`; the discarded tail is
  logged by length only. Any other parse error still rejects the chunk. Found
  in the 2026-11-25 holdout run: a `finish_reason: stop` reply with a stray
  `]}` after a valid object lost every fact of its chunk (off when
  introduced, on since the Changed entry below;
  byte-identical).
- `[knowledge_extraction] prompt_variant = "relations"` prepends a RELATIONS
  AND VALUES notice to the extraction prompt: keep a stated cause in the fact
  it explains, the direction of a change (never inverted), and numbers,
  amounts, currencies and dates with their entity. Output format and parser
  are unchanged. Found in the 2026-11 holdout r5 diagnosis: a valuation
  never reached a fact, a reason was dropped, and a state change came out
  inverted (default `"default"`, byte-identical).
- `[knowledge_extraction] prompt_variant = "relations_v2"` is the `relations`
  notice followed by a SCOPE clause (a condition stated in the next sentence
  stays in the fact it restricts, with its referent named) and a SPEAKER
  clause (a named third party who warned, advised or proposed is named in the
  fact as the one who did; `attributed_to` unchanged). Output format and
  parser are unchanged; the `relations` prompt is byte-identical. Found in the
  offline diagnosis of holdout r5: a condition and a warning's source were
  lost. Introduced as evaluation-only; the shipped default since the
  Changed entry below.
- Benchmark tooling in `bench/longmemeval` (Python, no engine change; the
  tests make no network and no paid calls): the paid-path validation runner
  on top of the 0.5.5 core, with engine driver, provider proxy, retrieval
  contexts, arms F/S/A, judge, report and the `create-campaign` /
  `preflight` / `dry-run` / `run` CLI (#179); a `control` phase that sends
  only the control call (#191); a fact-limit-capped extraction recorded as
  `extraction_capped` instead of stopping the run (#192); OpenAI's
  output-limit HTTP 400 counted as `length` (#193); `run --retry-rejected`
  for requests settled `rejected_4xx` (#194); the plan § 8C `review` phase,
  one blind auditor call per frozen (question, arm) pair with a pinned
  prompt, plus an offline stratified sampler that refuses a list built from
  incomplete verdicts (#201, #210); explicit engine levers recorded in
  `campaign.json` and review dispute counters (#212); reader-context packing
  experiments, with the grouped packer `qa_context_v3`, a rank/chronological
  order switch, the offline G0/G1 comparison, packing coverage, an
  error-stage table and the 2026-11-29 reports (#215).

### Changed

- The shipped `config.toml` turns on the four quality levers of the
  "candidate" configuration that won the 2026-11-27 holdout-200 A/B:
  `[search] vector_fill_missing = true`, `[search] state_followup_enabled =
  true` (the other five `state_followup_*` keys keep their shipped values),
  `[knowledge_extraction] tolerate_trailing_json = true` and
  `[knowledge_extraction] prompt_variant = "relations_v2"` (#219). Measured
  on the same 200 questions against the previous defaults (run r5, 2026-11-25;
  engine `gpt-6-luna`, judge `gpt-6.2-astra`, neither with a dated
  snapshot): arm F (`facts_retry`) 165 → 176/200 (19 fixed, 8 broken,
  McNemar p = 0.052, net gain 95 % CI [+0.005; +0.110]), arm S
  (`selective_originals`) 172 → 183/200 (13 fixed, 2 broken, p = 0.007,
  CI [+0.020; +0.095]), arm A (`always_originals`) 45 → 45/50. No F or S
  category lost 2 pp or more. The one category that fell is A temporal,
  9 → 8/10: `ho-e-05-q05` on an invalid judge verdict and `ho-a-04-q01` on
  a changed answer, while two other A questions were fixed; arm A reads
  original turns, so the levers reach it only through fragment selection.
  The code defaults for a config that omits these keys stay off (`false`,
  `"default"`), so an older `config.toml` keeps its previous behaviour until
  the keys are added. `relations_v2` changes the extraction prompt of new
  ingests only; stored facts are not re-extracted.
- CI runs only the jobs a change can break (#202): `scripts/ci-scope.cjs`
  maps every changed path to the jobs it can affect (rust, audit, dashboard,
  website, bench) and stays fail closed for unknown paths; `CI gate` checks
  that every selected job succeeded and every other job was skipped; a new
  `Bench harness (Python)` job runs the `bench/longmemeval` unit tests; Audit
  runs on dependency changes, on every push to `main` and weekly; the Rust
  job also runs the server binary's unit tests (`--bins`). The pre-commit
  hook asks the same script and skips fmt and clippy only when no staged path
  can affect Rust. `CLAUDE.md` and `docs/agent-conventions.md` carry the test
  levels (#200, #202).
- Dependency bumps without code adaptations: `toml` 1.2.3, `clap` 4.6.10,
  `anyhow` 1.0.105, `blake3` 1.8.8 and `sha2` 0.11.3 (#181, #218, #220; the
  0.11.2 that #218 pinned had been yanked on crates.io, which turned the
  Audit job red until #220 moved to 0.11.3);
  `taiki-e/install-action` 2.90.8 in CI (#216); in the embedded dashboard
  `lucide-react` 1.78.0, `react-router-dom` 7.18.6, `vitest` 5.1.1 with
  `@vitest/ui` and `@vitest/coverage-v8`, `@testing-library/user-event`
  14.6.13 and `jsdom` 31.0.1 (#180, #217). No intended UI change.
- The `loomem-core` forgetting evaluation test writes its baseline fixture
  back only with `LOOMEM_TEST_WRITE_BASELINE=1`; a plain `cargo test` no
  longer rewrites `forgetting_baseline.json` (#197).

### Docs

- The configuration and API reference guides (EN and PL, `.md` and `.html`)
  document the quality-lever keys and the `reranked` drop reason (#190); the
  search and extraction keys added in this release are described in
  `config.toml` next to their defaults.
- README and both landing pages show 0.6.0 in the `/health` example.

### Fixed

- The semantic evidence selector fails closed again for an unpriced model on
  OpenAI (the built-in `openai` provider, or any provider whose `base_url`
  host is `api.openai.com` or a subdomain of it, in any letter case and with
  or without `:443`), for example `gpt-5-mini`. In 0.5.5 such a model ran
  without a selector budget reservation, but OpenAI bills it at a rate the
  price table does not know. An unpriced model on another provider, for
  example local Ollama, still runs for $0 without a reservation. A paid
  gateway other than OpenAI (for example OpenRouter) with a model outside the
  price table also runs without a selector reservation, like all other LLM
  calls for an unknown model. The selector logs "Unknown model for cost
  tracking" once per model, both when it skips the model and when it calls
  it for $0.

### Docs

- `docs/agent-conventions.md` records the per-feature `model` inheritance as
  the one exception to the "all settings required" rule for `config.toml`.

## [0.5.5] - 2026-11-22

Everything on `main` since v0.5.4: every LLM chat call goes through the active
`llm.provider`, `gpt-6-luna` is the default chat model with per-provider
request options, chunked knowledge extraction is the shipped default, two
ingest/context fixes, the evaluation readiness endpoints behind a cargo
feature, a scheduled dream pass editable from the dashboard, the search
quality-lever flags (all off), the MSRV and dependency round (tract 0.23,
aes-gcm 0.11, rocksdb 0.25, Vite 8, Tailwind 4) and the Polish website.
Existing databases and configurations load unchanged; the new defaults apply
to the shipped `config.toml` only (see Changed).

### Added

- Search quality-lever flags, all off/neutral by default and byte-identical
  when left so: `[search] rerank_date_prefix`, `rerank_llm_max_chars` (200),
  `rerank_onnx_max_tokens` (0 = none), `rerank_sync`, `rerank_sync_timeout_ms`
  (2000), `event_date_proximity_boost` (0.0); `[mcp] search_include_predecessor`,
  `predecessor_max_chars` (400), `search_group_by` (`none`). Only the config
  surface lands here; the levers themselves follow in separate PRs.
- Scheduled dream: a periodic dream pass over every active stream, once a day
  by default, editable from the dashboard Settings page (admin only; the
  override is stored in the engine's database and survives restarts). New
  endpoints `GET` and `PUT /v1/dream/schedule` and `POST
  /v1/dream/schedule/run` (admin only), and new `[dream]` keys
  `schedule_enabled`, `schedule_interval_secs` (`86400`, allowed `3600` to
  `2592000`) and `schedule_timeout_secs` (`3600`, minimum `60`, a soft
  deadline: no new stream starts after it and the stream in progress
  finishes). It needs both `[dream] enabled` and `[scheduler] enabled`; manual
  `memory_dream` / `POST /v1/dream` and the count-based auto-trigger still
  work, and all entry points are mutually exclusive per store and stream (a
  second run on a busy stream returns at once: `POST /v1/dream` reports
  `skipped_busy: true`, `memory_dream` says it was skipped, the scheduled pass
  counts it in `last_result.streams_skipped_busy`).
  A run that became due while the engine was stopped runs once at the first
  poll after start (a restart does not re-anchor), and a pass cut off by
  `schedule_timeout_secs` resumes at the first unstarted stream next time.
  The schedule response also carries `running` and `paused`.
  Upgrade note: the code default of `schedule_enabled` is `false`, so a config
  written before this key existed stays on-demand; the shipped `config.toml`
  sets it to `true`, which turns the daily pass on for new installs.
- Per-provider chat request options on `[llm.providers.<name>]`, all off by
  default: `omit_temperature` (drop `temperature`), `max_completion_tokens`
  (send the output cap as `max_completion_tokens` instead of the deprecated
  `max_tokens`), `completion_tokens_floor` (raise any per-call cap below it;
  `0` = unchanged) and `reasoning_effort` (`none`, `minimal`, `low`, `medium`,
  `high`, `xhigh`, `max`). An entry with none set sends exactly the request
  the built-in provider sends, byte for byte. An entry named `openai` refines
  the built-in provider: its own `api_key_env` wins, and only the inline
  `llm.api_key` is a fallback — the legacy `llm.api_key_env` is never read
  for the entry, so an `openai` entry pointed at a proxy with its own, unset
  env var fails closed instead of sending the real OpenAI key there.
- `gpt-6-luna` is priced in the cost tracker and the evidence selector
  (0.10 USD/1M input, 0.50 USD/1M output; developers.openai.com/api/docs/pricing,
  2026-11-22). Cached input (0.01) is not tracked separately: the whole prompt
  is charged at the input price, an upper bound.
- Compression, reflect, dream, profile, contradiction classification and
  rewrite, memory formatting, event-date extraction, reranking and multi-query
  decomposition now send their chat calls to the active `llm.provider`
  (`<base_url>/chat/completions`). A keyless provider gets no `Authorization`
  header. Each call logs provider, model, call site, status and latency at
  DEBUG, and a WARN on a transport error or a non-2xx status. With the default
  `openai` provider the requests are unchanged.
- Knowledge extraction (`memory_ingest`), the semantic evidence selector, LLM
  NER (entity worker and the extract-entities backfill), content-type
  classification and manifest generation also use the active `llm.provider`.
  The entity worker, the backfill and `memory_ingest` extraction now start on
  a keyless provider such as local Ollama; before, they needed an OpenAI key.
  Evaluation builds keep the `LOOMEM_EVALUATION_*_URL` loopback overrides.
  Embeddings still use `embedding_provider` and the OpenAI key, as before.
- `POST /v1/evaluation/readiness`, `/v1/evaluation/ingest-readiness` and
  `/v1/evaluation/ingest-readiness-v2` behind the `evaluation` cargo feature
  (#169): per-source chunk, vector and document readiness probes for the
  benchmark runner, plus a structured `ingest_receipt` on `memory_ingest` in
  that build. The routes are mounted only when the binary is built with
  `--features evaluation`, `LOOMEM_EVALUATION_READINESS=1` is set at startup
  and an admin token is configured; otherwise they answer 404. The default
  build is byte-identical, including `memory_ingest` responses. CI runs
  clippy with the feature.
- Hosted shared engine behind the `hosted-engine` cargo feature (#99, #123,
  #125, #141–#145): one long-lived process serves the full `memory_*`
  dispatcher and background jobs for explicitly passed actor/scope/epoch
  contexts, each scope with its own state, RocksDB and Tantivy; requests are
  served concurrently and scope revocation signals every scoped job before
  waiting on it. The code lives under `loomem-server/src/hosted/` (the POC
  worker in `loomem-core/examples/`) and is compiled out of the default
  build. The public server is unchanged and stays single-user.
- Benchmark tooling in `bench/longmemeval` (Python, no engine change): the
  E1 runner admits only the IDs named in the structured `ingest_receipt` and
  polls `/v1/evaluation/readiness` for per-ID evidence instead of the old
  count barrier (#170); paid-path runner core — call journal, campaign
  ledger, an OpenAI wire that records a reservation before every request,
  and a loopback fake provider — whose tests make no network and no paid
  calls (#173).

### Changed

- The default chat model is `gpt-6-luna` (was `gpt-4.1-mini`, which OpenAI
  retires on 2027-01-14), still through the built-in `openai` provider and
  `OPENAI_API_KEY`. The shipped `config.toml` sets
  `compression_model = "gpt-6-luna"` and adds an `[llm.providers.openai]`
  entry with `max_completion_tokens = true`, `reasoning_effort = "low"` and
  `omit_temperature = true`, which every chat call follows. The code default
  (`LlmConfig::default()`) names the same model.
  **Existing installations:** the installer never overwrites `config.toml`,
  so an installed config keeps `gpt-4.1-mini` and the old request shape
  until you edit it. To move to the new default: set
  `compression_model = "gpt-6-luna"`, remove any per-feature
  `model = "gpt-4.1-mini"` lines, and add the `[llm.providers.openai]` entry
  from the shipped `config.toml`. Once the entry exists, its `api_key_env`
  takes precedence over an inline `llm.api_key`; the inline key remains the
  fallback. To stay on OpenAI's older models, change nothing before
  2027-01-14. Docker/Railway images keep `OPENAI_API_KEY` for
  both completions and embeddings.
- The startup fail-closed check and the `/health` field `llm_key_present`
  follow the active `llm.provider`, not the legacy OpenAI key. A named
  provider with its own `api_key_env` is checked against that variable, and
  the startup error names it; a provider without `api_key_env` (local
  Ollama) counts as present, so it starts without `LOOMEM_ALLOW_KEYLESS=1`.
- A chat completion with `finish_reason = "length"` is now an explicit error
  on every chat path (compress, reflect, dream, profile, contradiction,
  memory formatting, event-date extraction, reranking, multi-query, LLM NER,
  content-type classification, manifest generation), naming the finish
  reason, the model and the output cap that was sent. Before, these paths
  parsed the cut content, which failed later or was admitted as a partial
  result. Knowledge extraction and the evidence selector already rejected
  such replies. This applies to `provider = "openai"` as well.
- Dream and consolidation take their per-run cost from the shared price
  table instead of a hardcoded 0.15/0.60 USD per 1M. Unchanged for
  `gpt-4o-mini` and `gpt-4.1-mini`; a model without a known price now adds
  $0 to the run cost, as the cost tracker already recorded it.
- The evidence selector (`[search.operation]`, off by default) stays
  OpenAI-only (`service_tier`, `json_schema`, `seed`); with `gpt-6-luna` it
  prices calls from the new table. Its request does not go through the
  per-provider options: it still sends `temperature: 0` and
  `max_completion_tokens: 1024` and no `reasoning_effort` (follow-up).
- When the active provider cannot be resolved, `memory_ingest` returns
  "Extraction failed: LLM provider unavailable. No facts stored." (before:
  "API key unavailable"). `ExtractionError::NoApiKey` is replaced by
  `ExtractionError::Provider`, which carries the provider error text.
- The per-feature `model` keys (`[knowledge_extraction]`, `[entity_extraction]`,
  `[memory_generator]`, `[contradiction]`, `[profile]`, `[manifest]`, `[dream]`,
  `[content_type]`) are now optional. A missing or empty `model` uses
  `[llm] compression_model`, so a switch to another provider needs only one
  model setting. The shipped `config.toml` leaves them unset. An explicit
  `model` still wins: an existing config that names `gpt-4.1-mini` in these
  sections keeps it, so remove those lines when you switch to a provider that
  does not serve that model.
- The semantic evidence selector now runs with a model that has no known
  price, for example a local Ollama model. Such a call costs $0, as in the
  general cost tracker, and reserves no selector budget. Priced OpenAI models
  keep the full budget reservation. Before, the selector skipped every
  unpriced model and returned the original results.
- An unpriced model now logs "Unknown model for cost tracking" once per model,
  not on every call.
- Chunked knowledge extraction is the shipped default (owner decision
  2026-11-22, deliberately without an A/B — the validation pilot is the
  measurement). `[knowledge_extraction]` in the shipped `config.toml` now
  sets `max_facts_per_chunk = 20`, `max_tokens = 16384` (sent as
  `max_completion_tokens` through the `openai` entry; reasoning tokens share
  it), `input_chunk_tokens = 4000` and `split_on_truncation = true`.
  Before: one call per transcript up to 20K tokens, a 2000-token completion
  cap and 20 facts per transcript. `max_facts_per_chunk` replaces
  `max_facts_per_transcript` and caps the admitted facts per transcript
  chunk (one planned input chunk, including its split retries), applied
  after the confidence filter; the prompt's "Maximum N facts per
  conversation" rule carries the same number per call. Every chunk is
  processed: a chunk's excess is counted in `discarded_facts` and never
  stops later chunks. Before, the cap was transcript-wide and stopped input
  processing once reached, so a long transcript lost everything past 20
  facts. Old configs are unchanged: the code defaults for omitted keys stay
  at the legacy values (20 / 2000 / 0 / false), `max_facts_per_transcript`
  is still accepted as an alias (a config with both keys is rejected), and
  with `input_chunk_tokens = 0` the transcript is one chunk, where the
  per-chunk cap is the former cap, fact for fact. The one visible change
  for such a config: a transcript over `max_transcript_tokens` on the
  legacy overlapping-window path now gets the cap per window.
- The shipped `[llm.providers.openai]` entry sets
  `completion_tokens_floor = 2000`. Smoke test on the real API (2026-11-22,
  `reasoning_effort = "low"`): the NER batch (cap 1000) and the LLM rerank
  (cap 100) returned `finish_reason = "length"` with empty content; with
  the floor at 2000 both completed (NER, 15 chunks: 1696/2000 tokens, 235
  of them reasoning; rerank: 171). The cap is a limit, not a spend.
  Knowledge extraction has its own cap above the floor, so the floor never
  touches it. The same test showed that `gpt-6-luna` rejects a
  `temperature` other than 1 and `max_tokens`, each with a 400, so the
  entry's `omit_temperature` and `max_completion_tokens` are required for
  it, not optional.
- `[entity_extraction] batch_size` in the shipped `config.toml` is 10 (was
  20): with `reasoning_effort = "low"` a 14–15 chunk batch used 1696 of
  its 2000 output tokens, and 10 leaves headroom for the reasoning tokens
  that share the cap.
- "Async rerank failed (non-blocking)" is logged at WARN (was DEBUG), so a
  truncated rerank is visible at the default log level.
- MSRV raised from 1.93.1 to 1.99.0 to match the Docker builder image
  (`rust:1.99-trixie`); the Docker dashboard build stage is
  `node:26-trixie-slim` (#104, #105, #146).
- Dependency upgrades with code adaptations: `tract-onnx` 0.23 for local
  embeddings and the optional ONNX reranker (#131), `hmac` 0.13 and `sha2`
  0.11 (#132, #135), `aes-gcm` 0.11 (#133), `rocksdb` 0.25 (#118),
  `tokenizers` 0.23, `tiktoken-rs` 0.12 and `tower-http` 0.7 (#113, #115,
  #116), plus the grouped minor and patch bumps (#112, #162). At-rest
  encryption stays AES-256-GCM with the existing v1 blob and wrapped-key
  formats; blobs written by the previous `aes-gcm` are covered by fixtures.
  A failure of the system random source during nonce generation now
  surfaces as `CryptoError::EncryptionFailed` instead of a panic inside the
  RNG (#133).
- Embedded dashboard toolchain: React 19 and the test stack moved together
  (#124), ESLint 9 flat config (#137), Vite 8 with the unused `recharts`
  dependency removed (#138), Tailwind CSS 4 through `@tailwindcss/vite`
  (#139), and the grouped npm bumps (#107, #111, #149, #150, #151, #163).
  No intended UI change. The dashboard build now requires Node 20.19+ or
  22.12+ (Vite 8); the release runners and the Docker stage satisfy that.
- CI: Rust jobs are skipped for presentation-only changes (Markdown, text,
  CSS, PNG) and a `CI gate` job reports the expected outcomes (#134);
  Dependabot covers cargo, GitHub Actions, npm and Docker, with a cooldown
  before version-update PRs (#103, #106, #121, #147, #156).

### Fixed

- Release builds of the embedded dashboard resolve dependencies on npm 10
  again (`@eslint/js` back on the ESLint 9 line; CI and release pin Node 22).
- The embedding queue worker never spins on a zero batch size or flush
  interval: both are clamped to 1 before the loop uses them. With `0` the
  collect loop broke before awaiting the channel and the deadline was
  always past, so the worker spun without receiving work or the shutdown
  signal. The server builds the queue from `EmbeddingQueueConfig::default()`
  (50 / 5 s), so this is defense in depth for callers that construct the
  config themselves.
- The shipped `config.toml` and the configuration docs say that `gpt-6-luna`
  rejects `reasoning_effort = "minimal"` with a 400 (API response,
  2026-11-22). The config check still accepts the full API list (`none`,
  `minimal`, `low`, `medium`, `high`, `xhigh`, `max`) on purpose: it is the
  union of the documented values, other OpenAI-compatible providers may
  accept other subsets, and the model's own answer is the final word.
- `memory_ingest` keeps the sanitized text as the canonical chunk content
  whenever the sanitizer changed it, not only when HTML stripping, injection
  detection or PII redaction fired (#167). Entity decoding (`&amp;` → `&`)
  and whitespace normalization set no flag, so the chunk kept the raw bytes
  while Tantivy, entity extraction and the embedding queue got the
  normalized text; the embedding target check then treated the request as
  obsolete and the vector was never published, leaving the chunk findable by
  BM25 only. Untouched text is stored byte-identically, as before.
- `memory_context` skips a hit that does not fit the remaining section
  budget and keeps packing the smaller hits behind it, instead of ending the
  section at the first oversized hit (#168). The biggest chunks tend to rank
  first, so one long top hit used to empty the whole `relevant` or `recent`
  section. The budget check is unchanged and a section is reported as
  truncated once.
- `scripts/install-hooks.sh` works from a linked worktree: it resolves the
  shared hooks directory through `git rev-parse --git-path hooks`
  (respecting `core.hooksPath`, which it never writes) and installs a
  wrapper that runs `scripts/hooks/pre-commit` of the committing checkout
  (#166).

### Security

- `libz-sys` 1.1.28 → 1.1.31 (RUSTSEC-2026-0418, build-script environment
  leak; #102) and → 1.1.33 (RUSTSEC-2026-0544; #161), `rustix` 1.1.6
  (RUSTSEC-2026-0486) and `quinn-udp` 0.5.16 (RUSTSEC-2026-0538) (#161),
  `url` 2.5.9 (RUSTSEC-2026-0592; #164) — lockfile only. `.cargo/audit.toml`
  accepts RUSTSEC-2026-0543 (`chrono` unmaintained, informational, no
  patched release; a migration is a separate change) (#161).

### Docs

- Polish website and guides under `docs/pl/`: the language follows the
  browser and an explicit EN/PL choice is remembered, static language links
  work without JavaScript, and language-selection tests run in CI (#100,
  #136, #140, #152).
- LongMemEval diagnostic results published on the benchmarks page (85.4%,
  run of 2026-10-29) and synced to `llms.txt`, `llms-full.txt` and the
  sitemap; hosted Loomem Lite announced on the landing pages (EN and PL).
- README and both landing pages show the current version in the `/health`
  example (#98 for 0.5.4; 0.5.5 in this release). `CLAUDE.md` carries the
  agent workflow and evaluation rules (#165).
- Previously unlisted search and extraction behaviour, shipped in earlier
  releases and documented here for completeness:
  - `[mcp]` `search_default_top_k` (5), `search_max_top_k` (20),
    `aggregation_default_top_k` (30) and `aggregation_max_top_k` (30) set
    the `memory_search` `top_k` default and cap per query class; an explicit
    caller value is kept and only clamped to the cap, and `tools/list` shows
    the live limits (since 0.5.2, #46).
  - BM25 query parsing never hard-fails: the raw query is tried first
    (quoted phrases keep their meaning), then a form with Tantivy operator
    metacharacters and smart quotes mapped to spaces, then that form
    lowercased to neutralise bare `AND`/`OR`; only if all three fail is the
    lexical leg skipped, and the vector and graph legs still answer (since
    0.5.0, #23; hardened in 0.5.2, #45, #47).
  - `[search] user_state_boost` and `agent_fact_damp` (both `1.0` = off)
    multiply the fused score of user- and assistant-attributed
    preference/decision and project-state facts (since 0.5.0, #25).
  - Extraction emits an `event` fact type for dated personal experiences;
    `event_date` is set only from an explicit or resolvable temporal cue,
    never from the conversation date (since 0.5.0, #22).
  - `[search] multi_query_enabled` (default `false`) decomposes a query of
    more than three words into 2–3 LLM sub-queries merged into the BM25 leg
    (and into the vector leg with `vector_multi_query`, default `true`);
    `[search.graph] max_hops` (default `1`) adds 2-hop entity neighbours at
    a lower proximity weight (0.25, against 0.5 for 1-hop) when set to `2`
    (since 0.2.0).

## [0.5.4] - 2026-10-27

Catch-up release for everything that landed on `main` since v0.5.3: the embedded
dashboard, the MCP 2026-07-28 stateless path, Windows builds, fail-closed startup
without an LLM key or a local embedding model, source fragments with an evidence
contract, named OpenAI-compatible LLM providers, and a run of dependency advisories.
Existing databases and configurations load unchanged.

### Added

- Embedded dashboard v1 (#60): the React SPA in `loomem-dashboard/` is compiled
  into `loomem-server` (rust-embed) and served at `/` on every instance. Screens:
  Connect (MCP endpoint from the page origin, unlock-token reveal, per-client
  recipes for Claude Desktop / Claude Code / ChatGPT / Cursor, live `/v1/status`
  probe), Memory (server-paginated list, substring and semantic search, inline
  edit/delete, version history, related entities) and Settings. Login is a token
  unlock over the existing auth middleware and `/v1/whoami`. New
  `GET /api/dashboard/memory` and `GET /v1/memory-chain/:id`. The release workflow
  and the Dockerfile build the SPA before `cargo`; with an unbuilt `dist/` the
  server still compiles and `/` answers 404.
- MCP 2026-07-28 revision (#63): a stateless protocol path selected by the
  `MCP-Protocol-Version: 2026-07-28` header — no sessions read or minted,
  per-request `_meta` validation, mirrored `Mcp-Method` / `Mcp-Name` header
  checks (SEP-2243) and `server/discover` carrying supported versions,
  capabilities, server info and instructions. Requests without the header, or
  with an initialize-era version, take the existing session path byte-identically.
- OAuth (#62): RFC 9207 `iss` on the authorization success redirect, advertised
  through `authorization_response_iss_parameter_supported` in the AS metadata,
  and `application_type` (web / native) accepted, validated and echoed by dynamic
  client registration.
- Windows support (#83, #85): `loomem-server` builds and runs on Windows (shutdown
  now goes through `tokio::signal`, same behaviour on Unix); `INSTALL_WINDOWS.md`
  documents the build. Release archives still cover Linux and macOS only.
- Search WS-1 (#59): `[search] vector_similarity_floor` (raw-cosine floor for
  the vector channel, `0.0` = off), `[search] decay_match_relief` (a strong
  lexical/vector match relieves the age penalty) and `[search.tier1]` direct
  entity→attribute lookup that answers a factual query from the entity chunk
  index without embeddings, fusion or an LLM, stamping `"tier": 1` (REST) /
  `[tier:1]` (MCP). After the cycle/015 freshness gate `decay_match_relief`
  ships at `0.70` (#75); the floor and Tier-1 stay off.
- `memory_store` accepts an optional `supersedes: <chunk_id>` (#76): the target
  must be alive, in the caller's stream and the head of its chain; a chunk that
  already has a newer version is refused with that id instead of forking the
  chain.
- `/health` reports `llm_key_present: bool` (never the key or a prefix) so
  operators and benchmark pre-flights can detect keyless mode with one GET (#73).
- Named completion providers: `[llm.providers.<name>]` with `base_url` and an
  optional `api_key_env`, selected by `llm.provider`. Every provider uses the
  OpenAI chat-completions format. `api_key_env` set → that env var must hold
  the key; omitted → the provider takes no key (e.g. Ollama, vLLM, a
  gateway). Without the table, `"openai"` keeps resolving to
  `https://api.openai.com/v1` with the existing `api_key` / `api_key_env`.
  This change adds the config, validation and `LlmConfig::active_provider()`
  only; LLM calls still go to OpenAI until the call sites move to it. The
  startup log shows the active provider and where its key comes from (never
  the key itself) (#95).
- `fragments` domain module: deterministic segmentation of a canonical
  conversation source into turn-level fragments (long turns split further at
  paragraph, sentence and whitespace boundaries) that carry the author role,
  the conversation date and an exact byte range into the source. Line-prefix
  turn markers are trusted only when at least two marker lines are present
  and one of them is `user`/`human`; a lone `AI:` bullet inside prose stays
  one unlabelled turn. New `[fragments]` config section (`enabled = false`
  by default) and an optional `fragment` provenance field on stored chunks;
  existing databases and configurations load unchanged. `Config::validate`
  rejects `max_fragment_tokens = 0` and, with `embedding_provider = "local"`,
  a `max_fragment_tokens + prefix_reserve_tokens` above the local embedder's
  512-token window. (`prefix_reserve_tokens` is headroom above the text
  budget — the embedder adds only its two special tokens; Loomem prepends
  no `passage:` prefix.)
- Opt-in fragment persistence on `memory_ingest` (`[fragments] enabled = true`):
  right after the canonical source is stored, its fragments are persisted as
  level-0 chunks (`"{source_id}:f{index}"`, marker kind `fragment`, linked to
  the source through `source_ids` and `fragment`) through the same sink,
  before extraction. Byte ranges index into the source *as persisted*: the
  ingest content is sanitised to a fixpoint up front (this applies to every
  `memory_ingest` call; input that keeps changing after four passes, e.g.
  deeply nested HTML entity encoding, is refused with nothing stored, and
  extraction now sees exactly the persisted text), the source is read back
  from storage before
  segmentation, and a slice the sink would trim is stored with its range
  narrowed to the surviving bytes. Fragments are additive: a failed fragment
  write is reported in the tool text (`Stored N fragments, M fragment writes
  failed.`) and never blocks fact extraction. Like the source, fragments are
  `consolidated` from birth, so raw turns never enter L0 consolidation, the
  pending-L0 counter or the `memory_context` "recent" section; their index
  event date is unknown (never the storage timestamp) and their `memory_search`
  line carries the source's `observed:`/`recorded:` date. New keys
  `provenance_role` (`"claim"` default | `"evidence"` | `"cue"`, the ranking
  knob for fragment chunks; it affects ranking only on fused (vector)
  retrieval — BM25-only queries, i.e. under 5 words without a routing keyword
  or `vector_enabled = false`, apply no provenance multiplier) and
  `token_counter` (`"embedder"` default — the loaded local embedding
  model's own tokenizer, the only counter whose budget is the embedder's;
  with fragments enabled it requires `embedding_provider = "local"` at
  config load, and it fails segmentation loudly instead of falling back if
  no local model is loaded | `"approx"` | `"tiktoken"`, the model-free
  counters for non-local embedding providers and offline tests); unknown
  values fail config load. In search, the content-prefix dedup never
  collapses a fragment against its own source (the source begins with turn
  0, so the two share a prefix) nor fragments of different sources against
  each other. Fragments
  share the source's lifecycle: deleting the source tombstones them with the
  facts, and the startup event-date index repair covers them. With fragments
  disabled (the default) the ingest path performs exactly the writes and
  returns exactly the text it did before.
- Opt-in knowledge extraction controls in `[knowledge_extraction]`:
  `input_chunk_tokens` splits a transcript at line boundaries into smaller
  per-call chunks, and `split_on_truncation` re-extracts a chunk whose
  completion hit the output token limit as two line-aligned halves (at most
  four extra calls per chunk). Both default off; `max_tokens` is now spelled
  out in `config.toml` at its existing default. Extraction outcomes report
  attempted, completed and truncated calls. A truncated reply is still never
  admitted.
- Shared evidence renderer behind the new `[search] evidence_fields` flag
  (default `false`, responses unchanged). When enabled, every `/v1/search`
  hit (cold and cached) and `GET /api/memories/:id` item carries an
  additive `evidence` object with exactly `author`, `conversation_date`,
  `event_date`, `event_date_provenance`, `source_id`, `byte_start` and
  `byte_end` (unknowns are `null`, never a substituted date; only
  calendar-valid ISO dates are emitted), and `memory_search` lines carry
  the same facts, minus the byte range, as a compact bracketed tag before
  the score.
  `event_date_provenance` is `resolved` when the engine recorded the
  temporal cue the date came from and `unknown` otherwise; `explicit` is
  reserved until the extractor persists that distinction.
- Stage diagnostics: a traced search (`trace: true`) now reports
  `trace_metadata.rejections`, one `{chunk_id, stage, reason}` per candidate
  dropped between the existing evidence stages (soft delete, event-date,
  bitemporal and supersession filters, extraction-metadata filters, prefix
  and aggregation dedup, source-agent filters, top-k truncation). The
  `evidence` block itself is unchanged.

### Changed

- **`llm.provider` must name a known provider** (breaking for misconfigured
  setups only). Previously any value was accepted and ignored — completions
  always went to OpenAI. Now a value other than `"openai"` must match a
  `[llm.providers.<name>]` entry, or the config fails to load with
  `llm.provider "<name>" is not defined in [llm.providers]`. Configs with
  `provider = "openai"` (the shipped default) load unchanged. The startup log
  line `LLM: provider=…, model=…` is replaced by `LLM completions: …` and
  `LLM embeddings: …`; the old line printed the embedding model as the
  completion model (#95).
- Startup fails closed without an LLM key (#73, #69, #87): when any of
  `entity_extraction`, `knowledge_extraction` or `dream` is enabled and no API key
  resolves (an empty `OPENAI_API_KEY` counts as missing), the server refuses to
  start and names the env var to export. `LOOMEM_ALLOW_KEYLESS=1` downgrades the
  refusal to a WARN; in that mode `memory_ingest` returns a missing-key error and
  stores nothing, entity extraction is off and dream/consolidation fail, while
  `memory_store` and search keep working. The warning and the config comments no
  longer claim a regex fallback — `fallback_to_regex` only covers consolidation
  compression when the completions call itself fails.
- Startup fails closed when `embedding_provider = "local"` and the model does not
  load ("refusing cloud fallback"), with or without an API key (#89). Neither
  `install.sh`, the release archive nor the Docker image ships the model, so the
  install and deployment docs now include the model fetch or set
  `LOOMEM_EMBEDDING_PROVIDER=openai` / `LOOMEM_EMBEDDING_DIM=1536` (#92).
- `bincode` replaced by an in-tree persisted-row codec (#79, #81): the three
  fixed-shape rows it encoded (embedding vectors, associator centroids, wrapped
  per-scope DEKs) keep the exact wire format, so every row written by earlier
  releases decodes and new rows are byte-identical. No migration. The fixture
  generator lives outside the workspace in `tools/legacy-fixture-gen`.
- `tantivy` is consumed as a pinned git dependency on the `vvooki-sys` fork
  (0.25.0 plus dependency bumps) because no crates.io release clears the `lru`
  and `zstd` advisories (#80, #96); `deny.toml` allows that one git source.
- `GET /api/dashboard/memory` hides superseded versions by default;
  `include_superseded=true` opts in and rows carry `is_latest` /
  `superseded_by` (#76).
- BM25 date-range and entity lanes apply stream scoping at index-query time
  like the vector, graph and plain-BM25 lanes, with a fail-closed guard behind
  them (#61).
- HTML tag stripping in the ingress sanitizer no longer matches across lines.
  Previously a lone `<` early in a multi-turn transcript and a `>` many turns
  later were treated as one tag and everything between them was deleted from
  the stored content. This applies on the default path to every ingress —
  `memory_ingest`, `/v1/store` and every other write or LLM-input path that
  goes through the sanitizer. Single-line tags (`<b>bold</b>`) are stripped as before; a tag
  broken across lines (`<div\nclass="x">`) is now left in place, an accepted
  trade-off since stored content is read by LLMs, not browsers. Entity
  decoding, whitespace collapsing and the `html_stripped` flag are unchanged.
- Knowledge extraction rejects explicitly truncated or refused model completions
  before admitting facts, while retaining the stored conversation source and
  reporting partial extraction failures. Completion metadata omitted by legacy
  compatible providers retains its existing behavior.

- MCP conversation ingestion now preserves a sanitized, searchable source before
  extraction and links each derived fact to it. Extraction failure or cancellation
  retains that source; responses report its ID and any incomplete fact writes.
  Source-linked content and provenance are immutable: correct them by deleting
  the source and ingesting the corrected conversation.
- New ingestion records distinguish event dates, conversation dates (`observed`),
  and storage dates (`recorded`). Missing event dates remain unknown; unresolved
  relative dates without a conversation date are not anchored to the current day.
  Existing records retain their previous date rendering. Date-range searches for
  recognized versioned ingestion records require known event dates, including
  cached, vector and graph results. Legacy unmarked records retain existing event
  dates and their recorded-time fallback when undated. Startup repairs older
  versioned index entries in place without resetting the index; repair failures
  prevent serving stale temporal data. The separate `valid_at` scope is unchanged.
- Deleting an ingestion source atomically tombstones its same-stream descendants
  before retryable index cleanup. Deleting one derived fact retains the source
  and sibling facts and reports that retention. Tombstones retain the existing
  recovery/purge lifecycle; this operation does not promise immediate physical erasure.
  Existing databases require no schema migration; historical provenance is not inferred.
- Cached search results, associations, and context packing check current record
  visibility before returning text, so stale derived indexes cannot override tombstones.
- Graph lookup and display require live per-memory contributions for names,
  aliases and relations, bound to their owner, stream and content generation and
  stored through the existing encryption provider. Legacy support uses explicit
  per-memory entity names and relation tuples; unproven aliases stay hidden until
  re-extraction, and legacy entity types may appear as Unknown.
- Content or stream edits invalidate entity, relation and extraction-completion
  caches. Startup removes obsolete raw JSON extraction-completion hints without
  deleting canonical memories or making model calls. New completion hints contain
  only a static marker.
- Existing encryption backfill covers graph label and relation sidecars; upgrading
  from plaintext still requires the separate name-index rekey step. Physical purge
  removes associated graph sidecars in batched namespace scans. Source-family
  deletion still uses full-store discovery; no reverse index or source-family deletion speedup
  is claimed.

### Fixed

- Local embedder: input is truncated to the checkpoint's 512-token window and a
  failing chunk no longer aborts its whole batch; one oversized chunk used to
  cost up to 50 chunks their embedding, the mechanism behind the "buried entity"
  incident (#68).
- `memory_history` / `GET /v1/memory-chain/:id` traverse soft-deleted versions
  for linkage but never return them, and the chain always contains the queried
  id (the old root-first walk dropped side branches) (#76).
- The reprocess-legacy path persisted the original chunk instead of the linked
  successor returned by `apply_supersede`, leaving a dangling half-link (#77).
- Phone redaction spares whitespace-separated numeric series (chart data,
  measurement columns) and drops the last global replaces (#74).
- Date-range searches apply the authoritative unknown-event-date rule to source
  fragments in vector admission and final filtering, matching the lexical index.
  Conversation and storage dates do not substitute for unknown event dates;
  unfiltered and legacy-record behavior is unchanged (#94).
- Traced search's final `response` snapshot is captured after operation-policy
  finalization and the last event-date check. Returned IDs and order match the
  actual response; restored records are not reported as rejected. The existing
  four-stage evidence contract is preserved, with an additive
  `operation_finalization` rejection reason for displaced primary results (#94).
- Benchmark E1 adapter: the readiness deadline scales with the fragment corpus
  (45 s floor plus 0.5 s per expected chunk) and polls every 500 ms (#93).
- Clippy 1.98 lints and the Audit job unblocked on `main` (#72).

### Security

- `tokio` locked to 1.51.6, RUSTSEC-2026-0386 (`AsyncFd` I/O safety), without
  suppressing the dependency audit.
- `tract` family 0.22.1 → 0.22.2, RUSTSEC-2026-0217 (#64).
- `rustls` 0.23.38 → 0.23.45 (RUSTSEC-2026-0285) and `rand` 0.8.5 → 0.8.8
  (RUSTSEC-2026-0097), lockfile only (#78).
- `lru` ≥ 0.18.2 via the tantivy fork, RUSTSEC-2026-0002 / -0253 (#80).
- `rustls` 0.23.46, `quinn-proto` 0.11.19, `rustls-webpki` 0.103.16,
  `webpki-root-certs` 1.0.10 (RUSTSEC-2026-0338..0349, -0382, -0383), lockfile
  only; `anymap2` accepted as unmaintained (#86).
- `zstd` 0.14.3 / `zstd-safe` 8.2 / `zstd-sys` 2.1.2 via the tantivy fork,
  RUSTSEC-2026-0391 and related (#96).

### Docs

- Ring mark v2: triple weave-gradient ring across the docs site, 3D hero
  animation aligned with the headline (#55, #56, #57).
- `memory_*` tool count synced to 15 across the landing page, MCP instructions,
  tools reference and `llms.txt`; `memory_stats` added to the reference.
- README, landing page, configuration, deployment and `llms-full.txt` no longer
  claim that LLM steps fall back to regex without an API key (#88, #92).
- Install, Docker, Docker Compose and Railway instructions aligned with the
  fail-closed model and key checks (#92); Mem0 comparison clarifies library vs
  server storage requirements.

## [0.5.3] - 2026-07-07

Search-quality release: rare-term guarantee lane with per-channel diagnostics.

### Added

- Rare-term guarantee lane plus per-channel search diagnostics (#53).

### Changed

- Two-tone wordmark as the primary logo, with weave-C gradient ramps warming the ink surfaces (#51, #52).

### Fixed

- Phone-redaction guard against digit runs inside identifiers (#50).

### Security

- Bump `crossbeam-epoch` past RUSTSEC-2026-0204 (#54).

## [0.5.2] - 2026-07-06

Per-stream statistics endpoint.

### Added

- Per-stream statistics endpoint with REST (admin + user), MCP tool `memory_stats`, and CLI `stats` subcommand (#48). Metrics span **health** (chunk/entity/edge counts, index freshness), **retrieval** (search-surface sizing), **consolidation** (dream/merge activity), **distribution** (fact-type and stream spread), **activity** (ingest/access recency), **extraction** (facts-per-chunk yield), and **meta** (schema/version) — all counts and aggregates. Privacy invariant: **no chunk content is ever returned.**

## [0.5.1] - 2026-07-04

Second security-audit remediation round (2026-07-03 audit @96db3a9): findings
F1–F6 fixed, plus supply-chain and container hardening.

### Security

- **OAuth authorization-code flow hardened** (audit F1). `redirect_uri` must exact-match the registered allowlist at authorize and token time, PKCE is mandatory (S256 only, `plain` removed), the auth code is bound to `client_id` + `redirect_uri`, and confidential clients must present their secret (constant-time compare). Registration rejects unsupported `token_endpoint_auth_method` values and empty `redirect_uris`. (#37)
- **Unauthenticated Dynamic Client Registration is bounded** (audit F2). The client store is hard-capped (1000 clients) with LRU-by-last-use eviction and a 10-minute mid-flow grace period matching the auth-code lifetime: at capacity stale clients are evicted, a store full of fresh clients sheds load with 429, redirect validation and the last-used refresh happen atomically, and `/oauth/register` is rate-limited per source (20/min). Behind a reverse proxy, set `LOOMEM_TRUST_FORWARDED_FOR=1` to key the limiter on the proxy-appended `X-Forwarded-For` client instead of the proxy's own address (see the deployment checklist). (#39)
- **Stored content is delimited as data in LLM prompts** (audit F3). Extraction and consolidation wrap chunk text in explicit data/instruction boundaries, and the regex consolidation fallback strips `[CHUNK]` markers, blunting second-order prompt injection via memory content. (#42)
- **`stream_id` charset validation** prevents key-prefix collisions in storage keys (audit F5); MCP ingress is guarded and the charset covers email-derived ids. (#40)
- **Installer fails closed** when the release checksum cannot be verified, instead of warning and installing anyway (audit F4). (#38)
- **Docker image drops privileges**: the server runs as non-root via a gosu entrypoint drop (volumes stay root-owned for existing fleets), the builder image is pinned, and command overrides route through the drop. (#36)
- **`memory_store` preview echoes redacted content**, not the raw argument. (#35)
- **CI actions pinned to full commit SHAs** with an explicit `toolchain: stable` (audit F6). (#41)

### Added

- `cargo-deny` supply-chain policy (`deny.toml`), with advisory ignores aligned to `.cargo/audit.toml`. (#43, #44)
- Forgetting-correctness baseline eval (cycle/010 Phase A): supersede, purge and retention-release behavior locked in fixtures. (#34)

## [0.5.0] - 2026-07-01

Security hardening release — implements items 1–7 of the 2026-07-01 security
& performance audit (PR #32).

### Security

- **Startup fail-safe: an unauthenticated non-loopback bind now refuses to start.** The Docker image binds `0.0.0.0`, so a container without `LOOMEM_AUTH_TOKEN` used to expose the full admin API; it now fails fast with an actionable error. Deliberate opt-out: `LOOMEM_ALLOW_UNAUTH=1` (e.g. behind an authenticating reverse proxy). (#32)
- **No more silent plaintext at rest.** A missing master key logs a prominent PLAINTEXT warning, and the Docker image sets `LOOMEM_AT_REST_EXPECT_ENABLED=1` — networked deployments must provide `LOOMEM_AT_REST_MASTER_KEY` or explicitly opt out. (#32)
- **Per-stream rate limiting on hot paths.** The previously dead `RateLimiter` is wired into `/v1`/`/api` (429 + `Retry-After`) and the MCP dispatcher (tool error): `[rate_limit]` in `config.toml`, off by default, enabled in the Docker image. Applies to every caller — no admin exemption (single-user: everyone is admin). (#32)
- **Constant-time bearer-token comparison** (`subtle::ConstantTimeEq`) closes a theoretical timing side-channel on the API key. (#32)
- **Master key and cached DEKs are zeroized** on provider drop, FIFO eviction, and `flush_cache` (defense-in-depth for after-teardown memory). (#32)

### Added

- Vector search now warns loudly when stored embeddings mismatch the query dimension (silent BM25-only degradation before), naming the `--reembed` remedy. (#32)

### Changed

- **HTTP connection-pool settings for the shared OpenAI client are now config-driven** (`[llm].pool_max_idle_per_host`, `pool_idle_timeout_secs`, `tcp_keepalive_secs`) instead of hardcoded, and a single `LlmConfig::build_http_client` is used by both the server and the CLI re-embed path. The idle pool is bounded and actively recycled so long-running instances don't accumulate stale keep-alive sockets (silent ingest degradation). **Note:** the idle-timeout/keep-alive defaults are 30s/30s — more aggressive recycling than the previous hardcoded 90s/60s (#24); deployments upgrading without the new config keys will pick up the shorter intervals via `#[serde(default)]`. (#29)
- Extraction now separates a successful-but-empty result (2xx, zero facts) from a real transport/parse failure: a windowed `extraction_empty` counter (surfaced in `memory_status` / `llm_failures_recent`, excluded from the failure total) plus a debug log carrying HTTP status and response body length, so silent "Extracted 0 facts" degradation is visible. (#29)

## [0.4.1] - 2026-06-23

### Security

- **MCP callers can no longer self-elevate trust.** `memory_store` derived the trust tier from the caller-supplied `source` with no authority check (introduced in 0.4.0, #9), so any client — including a prompt-injected LLM — could request full-trust `a1`. MCP writes are now clamped to at most `a2` unless the instance opts in via the new `server.honor_caller_trust_source` setting (default `false`). Single-user/dogfood instances can enable it; cloud/multi-client stays safe by default. (#12)

### Fixed

- `memory_search` now emits a `[trust:?]` sentinel when a result's chunk cannot be loaded (read error / index-vs-store desync), instead of silently dropping the trust tag. (#12)
- Filled `provenance_role` in integration-test fixtures missed by #6, so `cargo test -p <crate>` compiles cleanly. (#12)

## [0.4.0] - 2026-06-23

### Added

- **`relations` parameter on `memory_store`** — callers can supply explicit subject/relation/object triples that are injected as deterministic graph edges (graph-only, capped, aliases resolved from `entities.toml`), instead of relying solely on extraction. (#10)
- **MCP trust tier derived from source** — `memory_store` now derives the trust level from the write source rather than hardcoding it, and `memory_search` surfaces each result's trust tier and score multiplier, so full-trust memories visibly outrank derived ones. (#9)

### Fixed

- **Consolidated chunks are now embedded** — both background consolidation (`L1:` chunks) and `memory_dream` (`dream:` chunks) route the merged chunk through the configured embedder / shared embedding queue, so consolidated facts receive a vector instead of being stuck permanently "pending" in `memory_status` (retrievable by BM25 only). The embedder is selected the same way as everywhere else (local-first, OpenAI fallback), keeping the vector dimension consistent with the index. (#7)
- **`/v1/embed-missing` back-fill works without an OpenAI key** — the back-fill now embeds through the configured embedder and requires an API key only when no local embedder is available, so chunks left without a vector (e.g. previously-stuck consolidated chunks) can be recovered on keyless/local instances. (#8, #11)

## [0.3.0] - 2026-06-23

### Added

- **MemIR trust-provenance scoring** — chunks now carry a `ProvenanceRole` (`Claim`/`Evidence`/`Cue`, default `Claim`), and hybrid retrieval applies a trust + provenance multiplier to the fused score before ranking, so full-trust (`a1`) memories outrank derived (`a2`) ones for equally relevant content. Backward-compatible: existing databases deserialize unchanged via `#[serde(default)]`, no migration. (#6)
- **Auto-dream consolidation trigger** — opt-in background consolidation fires after a configurable number of new chunks per stream; the configured shared stream is excluded and a cooldown prevents thrashing. (#3)
- **`chunk_id` exposed in search results** plus per-stream embedding readiness in `memory_status`, so callers can trace, rate, and inspect specific chunks. (#4)
- **Environment overrides** for the embedding provider/dimension and the consolidation interval, easing per-deployment configuration.
- **Branded OAuth authorize page** rendered in the Loomem layout.

### Fixed

- Orphan entity nodes are pruned on `memory_delete`, keeping the entity graph GDPR-correct.
- Auto-dream is opt-in and excludes the configured shared stream.
- Cheaper embedding-existence probe and a standalone id suffix in search results.

### Changed

- Bumped `quinn-proto` and `memmap2` to address RUSTSEC-2026-0185 and -0186.
- Added `CLAUDE.md` + agent-conventions for AI code generators; refreshed landing/Quickstart/ChatGPT-Apps documentation.

## [0.2.2] - 2026-06-17

### Added

- **Custom extraction topics are filterable** — operator-configured `[knowledge_extraction].topics` keys (e.g. `risk_item`, `contact`) are preserved in the new `ExtractionMeta.topic` field instead of silently collapsing to `fact`, and the `/v1/search` `fact_type` filter matches them. (Greptile P1)

### Fixed

- **Consolidation prompt** now advertises the `experience` type, so procedural lessons keep `FactType::Experience` through L1 consolidation instead of being relabeled `event`/`fact`/`preference`. (Greptile P1)
- **Docs** — added Codex to the "Which LLM clients" FAQ (README + landing page, visible and JSON-LD) to match the hero/persona/architecture lists; made the installation guide public-first and demoted the private-fork `gh`/`GH_TOKEN` flow to an optional note. (Greptile P2)

## [0.2.1] - 2026-06-17

### Added

- **Native stdio↔HTTP MCP bridge** — `loomem-cli mcp-stdio --url http://127.0.0.1:<port>` proxies a stdio MCP client (the Claude desktop app, Cowork, Cursor, …) to the server's HTTP `/mcp` endpoint, with **no Node/npx required** (a drop-in replacement for `npx mcp-remote`). It reads newline-delimited JSON-RPC on stdin, POSTs each message to `/mcp`, captures and echoes the `mcp-session-id`, and writes replies to stdout; notifications get no reply. `--url` is now a global flag.
- **Installer port selection** — `install.sh` and the macOS turnkey installer detect a busy port, suggest a free one, and prompt for it (works under `curl | sh` via `/dev/tty`); set `LOOMEM_PORT` to skip the prompt. The chosen port is written into `config.toml`.

### Fixed

- **Robust `/dev/tty` probe** in the installers: the port prompt no longer prints a spurious error when there is no controlling terminal (CI, pipes), and cleanly falls back to auto-selecting a free port.

### Changed

- **Docs** — the Claude desktop app / Cowork connection is now documented as a stdio bridge (native `loomem-cli mcp-stdio` recommended, `mcp-remote` as the universal fallback) across the README, landing page, quick-start, and user guide, clarifying that the desktop app cannot use a bare `http://localhost` connector.

## [0.2.0] - 2026-06-16

First public release.

### Removed

- **Dashboard** (cycle/004): the React web UI, `/api/dashboard/*` REST endpoints, static file serving, and the Node build stage. Loomem is now a headless engine (MCP + REST + CLI). The dashboard will return as a separate project.
- **File registry** (cycle/005): the 8 `file_*` MCP tools, `/v1/files*` REST endpoints, the `loomem-parsers` crate, memory↔file links (`file_refs`), and the `doc_abstract` search signal. MCP now exposes 14 `memory_*` tools. Existing databases remain readable (the removed fields are ignored on deserialization).

### Added

- **Release pipeline** (cycle/006): tagged releases (`v*`) publish prebuilt binaries for Linux (x86_64, aarch64) and macOS (aarch64, x86_64) with SHA256SUMS.
- **`install.sh`** (cycle/006): one-line installer for prebuilt binaries (no sudo, `~/.loomem` by default).
- README: install matrix and MCP client recipes (Claude Code, claude.ai remote connector, ChatGPT custom connector, OpenClaw).
- **Private-repo install support** (cycle/009): `install.sh` picks a download source automatically — `LOOMEM_BASE_URL` mirror → `GH_TOKEN`/`GITHUB_TOKEN` (GitHub API assets) → logged-in `gh` CLI → public URLs. Verified end-to-end against a simulated release.
- **Docs** (cycle/009): full [installation guide](docs/installation.md) (verify, PATH, upgrade, uninstall, troubleshooting) and a maintainer [release runbook](docs/release-runbook.md).
- **Local embeddings, keyless by default** (cycle/010): fresh installs compute embeddings on-device via a bundled ONNX model (`multilingual-e5-small`, 384-dim) using the pure-Rust `tract` runtime — no API key, nothing leaves the machine. New `[llm].embedding_provider` (`"local"`/`"openai"`) separates embeddings from the completions provider; `embedding_model_path` and `scripts/fetch-embedding-model.sh` (sha256-verified) manage the model. The completions LLM stays optional (regex fallback without a key).
- **Embedding-dimension guard** (cycle/010): the server records the dimension a database was built with and refuses to start on a mismatch (e.g. switching provider/model) instead of silently mixing vector sizes.
- **`loomem-server --reembed`** (cycle/010): offline maintenance mode that recomputes all vectors with the configured provider and records the new dimension.
- **macOS turnkey installer** (cycle/011): a self-extracting single-file `.command` for Apple Silicon — no terminal, no API key. Extracts binaries + the int8 local embedding model (~113 MB) to `~/.loomem`, runs the server as a background LaunchAgent (auto-start at login), and wires up Claude Code. Builder `scripts/make-macos-installer.sh`, stub, LaunchAgent template, and `~/.loomem/uninstall.command` (keeps `data/` by default). See [docs/macos-install.md](docs/macos-install.md). Not yet codesigned/notarized — install uses a one-time right-click→Open.

### Changed

- **Default embedding provider is now `local`** (cycle/010), with `embedding_dim = 384`. **Breaking for existing databases:** a database built with OpenAI embeddings (1536-dim) will refuse to start under the new default until re-embedded (`loomem-server --reembed`) or until the config is set back to `embedding_provider = "openai"` / `embedding_dim = 1536`. Configs that predate the `embedding_provider` key are read as `"openai"`, so in-place upgrades keep their current behavior unless the config is changed.

### Fixed

- **Release workflow** (cycle/009): Intel macOS builds moved from the retired `macos-13` runner to `macos-15-intel` (would have failed on first live run); Linux builds pinned to `ubuntu-22.04` so binaries run on glibc ≥ 2.35 (24.04 builds required `GLIBC_2.39`, verified live with v0.2.0-rc1); checksums use `sha256sum` when available; `-rc`/`-beta`/`-alpha` tags are published as prereleases so unpinned installs never receive them.
- **First run** (cycle/009): the installer seeds `entities.toml` from the example — the server requires it at startup, so a fresh install now boots without manual steps.

### Changed

- `scripts/railway-entrypoint.sh` renamed to `scripts/docker-entrypoint.sh`; `railway.toml` removed from the repo (inline example remains in the deployment docs).
- `synonyms.toml` is now gitignored (personal vocabulary); a generic `synonyms.toml.example` ships instead.
