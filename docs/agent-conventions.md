# Agent conventions — full rationale

Companion to [`CLAUDE.md`](../CLAUDE.md). `CLAUDE.md` carries the load-bearing rules and loads into context every session; this file holds the longer rationale, complexity carve-outs, and edge cases that don't need to be in front of the model on every turn. When the two disagree, `CLAUDE.md` wins.

---

## Agent behavior (Karpathy principles)

Four habits that address the most common LLM coding failures. They favor caution over speed; for trivial work (a typo, an obvious one-liner) use judgment, not full ceremony.

**Think before coding.** Don't guess, don't hide doubt, show trade-offs. Name assumptions explicitly; if you're unsure, ask. Surface multiple interpretations when there's ambiguity instead of silently picking one. Push back when a simpler approach exists. Stop when confused and name what's unclear.

**Simplicity first.** Minimal code that solves the problem, nothing speculative. No features beyond what was asked, no abstractions for single-use code, no "flexibility"/"configurability" nobody requested, no error handling for impossible cases. If you wrote 200 lines where 50 would do, rewrite. Test: would a senior engineer call it over-engineered? This is the floor; the complexity limits below are the ceiling.

**Surgical changes.** Touch only what you must, clean up only after yourself. Don't "improve" neighboring code, comments, or formatting; don't refactor things that aren't broken; match the existing style even if you'd do it differently. Report unrelated dead code, don't delete it. Only remove imports/vars/functions *your* change made unused. Test: every changed line must trace to a specific request.

**Goal-driven execution.** Define success criteria, then loop until verified. Turn "add validation" into "write tests for invalid inputs, then make them pass"; "fix the bug" into "write a test reproducing it, then make it pass." For multi-step work, state a short plan with a verification check per step.

Signals it's working: smaller diffs, less rewriting from over-engineering, clarifying questions *before* implementation, clean minimal PRs with no drive-by refactors.

---

## Complexity limits — detail

Per function: CC ≤ 10, COG ≤ 15, SLOC ≤ 100 (excl. doc comments), args ≤ 6 (more → a `Request`/`Params` struct). Per file: SLOC ≤ 700, MI ≥ 40. A function or file already over a limit must not get worse — your change must reduce the metric, not raise it.

**Orchestrator vs helper (during refactors).** Helpers extracted while iteratively refactoring may exceed limits in the first pass *if*: the orchestrator hits the hard limits (CC ≤ 10, COG ≤ 15, MI ≥ 40); each over-limit helper has an explicit follow-up declared at cycle close; and the helper stays within relaxed limits (CC ≤ 35, COG ≤ 50, MI ≥ 30, args ≤ 6). A helper that busts even the relaxed limits means the refactor isn't finished.

**Carve-out: declarative tables (CC = 1).** A function whose body is a *declarative registration chain of uniform shape* — `Router::new().route(p1,h1).route(p2,h2)…`, a `match` with one-line arms, a fixture list, an error-message catalog — with measured CC = 1 and zero branching is exempt from SLOC ≤ 100, provided: `lizard` reports CC = 1; every non-setup line is a repeated entry of the same shape; and there's no `if`/`match`/`for`/`while`/`?`/`&&`/`||` in the body. Requires the annotation `// §complexity carve-out: declarative table, CC=1`. If CC ever rises above 1, the carve-out no longer applies. *Not* a carve-out: any function with imperative logic (CC > 1), even if it "looks declarative."

> A note on carve-outs: they're legitimate, but they also hand the model ready-made language for rationalizing a limit breach ("it's a declarative table"). The CC=1 / annotation requirement is the guard. If you find yourself reaching for a carve-out, double-check `lizard` actually reports CC = 1 — the rule is hard, not vibes.

---

## Enforcement reality (aspirational vs actual)

**Actually enforced (CI + pre-commit hook), with `RUSTFLAGS: "-D warnings"`,** for the jobs the diff selects (§ Test levels):

```bash
cargo check  --workspace              # "rust" jobs
cargo test   --workspace --lib --bins # unit + bin unit tests, no integration tests
cargo clippy --workspace -- -D warnings
cargo clippy -p loomem-server --features evaluation -- -D warnings
cargo fmt --all -- --check
cargo audit --deny warnings           # "audit" job
python -m unittest discover -s bench/longmemeval -p 'test_*.py'   # "bench" job
```

That clippy run uses **default lints minus `too_many_arguments`** (the one entry in `[workspace.lints.clippy]`). It does **not** include pedantic/nursery/cargo, nor deny rules for `unwrap_used` / `expect_used` / `panic` / `todo` / `unimplemented` / `as_conversions`. For commits that can affect Rust, the pre-commit hook (`scripts/hooks/pre-commit`) is byte-identical to the CI fmt + clippy (workspace) commands; it skips the rest.

**Not checked by CI — enforced by review only:**

- **Complexity limits** — there is no `check-complexity.sh` in this repo (Engram has one; Loomem doesn't yet). A critic pass verifies CC/COG/MI/SLOC with `lizard` / `rust-code-analysis-cli`. *Follow-up: port the complexity script + add gates to CI.*
- **Error/cast antipatterns** — a critic greps the diff of new lines (`git diff origin/main...HEAD -- <file>`), not the whole file. There's no block on pre-existing antipatterns sitting in `main`; a cycle that touches such a file must not make them worse, but isn't obligated to fix the neighborhood (fix bug = fix bug; refactor = separate change).
- **clippy pedantic/nursery** — a long-term goal, blocked by pre-existing `.unwrap()` in prod code (turning on `unwrap_used = "deny"` would instantly red the CI). Path forward: per-module upgrade cycles.

**One-off aspirational scan** (use as a tactical per-module scan, output is long):

```bash
cargo clippy --workspace --all-targets -- \
  -D clippy::unwrap_used -D clippy::expect_used \
  -D clippy::panic -D clippy::todo -D clippy::unimplemented
```

---

## Test levels

Each change is checked by what it can actually break. Escaped bugs must still surface before merge; the levels only decide how much runs and who runs it. `scripts/ci-scope.cjs` is the single source of the path rules: CI selects jobs with it, `CI gate` verifies with it, and the pre-commit hook asks it whether the staged paths can affect Rust.

| Level | Paths | CI jobs | Local, once per push |
| --- | --- | --- | --- |
| presentation | top-level `*.md`, `docs/**` | website (for `docs/**` only) | nothing to build |
| dashboard | `loomem-dashboard/**` | dashboard | `npm run lint && npm test && npm run build` |
| bench | `bench/longmemeval/**` (other `bench/` trees are unclassified until the job covers them) | bench (Python `unittest`) | see below |
| rust | `loomem-{core,server,cli,migrate}/**`, `.cargo/**`, `config.toml`, toolchain/fmt/clippy config, `loomem-dashboard/dist/` and `loomem-dashboard/.gitignore` (the server embeds `dist/`) | check + `test --lib --bins`, clippy ×2, fmt, bench (+ dashboard for the dashboard paths) | `cargo check -p <crate>` and `cargo test -p <crate>` (unit, bin and integration tests) for the changed crate and its dependent crates; a full `cargo test --workspace` for `config.toml`, `.cargo/**` and toolchain files, which belong to no crate |
| dependencies | `Cargo.toml` (any crate), `Cargo.lock`, `deny.toml`, `.cargo/audit.toml`, `.cargo/config.toml` | rust + audit | as rust, plus a full `cargo test --workspace` |
| ci/infra | `.github/**`, `scripts/**`, `Dockerfile`, `.dockerignore`, `install.sh` | all | the checks of every level the change affects; `node scripts/test-ci-scope.cjs` for scope or gate changes |

**Fail closed.** A diff spanning several levels runs the union of their jobs. A path no rule claims, an empty diff, an unknown event or any classification error runs everything. Rust paths also run the bench job, because the bench tests read `config.toml` and `loomem-server` fixtures.

**`CI gate`** is the required check. It fails unless every selected job succeeded and every other job was skipped, so a selected job that was skipped or cancelled, or an unselected job that ran, both fail it.

**Audit** runs when the dependency files change, on every push to `main`, and weekly on a schedule, so new RUSTSEC advisories surface without a change. Those runs block no PR, so a red audit on `main` or on the schedule must be triaged at once: fix it, or accept the advisory in `.cargo/audit.toml` with a reason. `release.yml` stays full and is not scoped.

**High-risk Rust.** A full `cargo test --workspace` once before opening the PR, not per push, when the change touches the public `loomem-core` API, storage or structs persisted in RocksDB, search or fusion, `crypto/` or `encrypt_backfill/`, a god file, dependencies, or the `evaluation` feature. Hot-path refactors add the live smoke test below.

**Bench.** Run the tests of the changed modules and of the modules that import them directly. Run the full harness once before the last push only when the change touches the shared money or runner path (`paid_completion`, the call journal, reservations, precount). Make a new dry-run only when the `harness_sha256()` aggregate changes and the campaign needs that evidence, and check byte identity of existing phases only when the change can reach them. The CI job needs the o200k `tiktoken` cache and fails if the tokenizer-gated tests would skip. Tests that need macOS `sandbox-exec` skip on Linux (`skipUnless(SANDBOX_PRESENT)`), so after changing the paid runner, preflight or review phase (`test_paid_runner.py`, `test_paid_preflight.py`, `test_paid_review.py`) run them locally on a Mac.

**Roles.** The implementer runs its level once per push. The critic does not repeat the full suite: it reads the diff, runs the new and changed tests, and checks that they fail on the old code. CI is the verifier; a local full run is needed only where the level's CI jobs do not cover the change (integration tests, `sandbox-exec` tests). `loomem-server` keeps its unit tests in its library, so `--lib` runs them; `loomem-cli` and `loomem-migrate` are binary-only crates whose unit tests run under `--bins`, which CI adds. Locally, `cargo test -p <crate>` without `--lib` runs every target, integration tests included. Batch fixes into one push: each push starts a CI run and a Greptile re-review.

---

## Error handling — detail

No `.unwrap()` in production code; allowed only in `#[cfg(test)]`, `tests/`, `benches/`, `examples/`, and at the very end of `main()` after a full error. Same for `.expect("…")` — if something truly can't be `None`/`Err`, document why in a comment. No `panic!` / `todo!` / `unimplemented!` in production; TODOs go to the issue tracker, not the code. Propagate with `?` **plus context** (`.context("failed to parse user query")?`), not a bare `?`. New error types: `thiserror` in the domain layer (`loomem-core`), `anyhow` in handlers — follow whatever the crate already uses.

**Refactor scope:** antipattern checks apply to the diff only, not the whole file. Relocating a pre-existing antipattern into an extracted helper without changing semantics is allowed if documented at cycle close.

---

## Live smoke test — hot-path refactors

A refactor touching a hot path (HTTP handler, `mcp/`, search, storage, consolidation, crypto) needs, before merge:

- **Tier A (static):** the high-risk Rust level (§ Test levels): CI green and a full `cargo test --workspace` once before opening the PR.
- **Tier B (sanity):** release build, server started against a live DB, ≥ 3 fixture queries across different branches (simple, temporal/time-aware, complex/multi-query). Expect HTTP 200, valid JSON, zero panics in the log, sensible non-empty results.
- **Tier C (identity):** build `main` on a separate port, run the same queries, `diff` the top-k IDs after normalizing out `latency_ms` / `cache_hit` / `trace_id`. **Top-k IDs identical in count and order.** Only float-ULP / `time_decay` differences (time elapsed between runs) are acceptable.

Skip B/C for docs-only and internal cycles (test refactors, clippy batches, behavior-neutral dependency bumps). **ACCEPT-WITH-NOTES** when Tier C isn't feasible (no live DB/fixtures): do Tier B at minimum and flag it explicitly at cycle close.

---

## Schema evolution / serde backward-compat

`Chunk`, `ExtractionMeta`, `FactType` and friends are serialized into RocksDB. Existing databases hold old serializations. Therefore **every new field on a persisted struct must be `#[serde(default)]`** (or `Option<T>`), or deserializing an existing DB fails. This is already the pattern in `config.rs` and `audit.rs` — follow it. When in doubt about whether a struct is persisted, check whether it crosses the storage boundary in `loomem-core/src/storage.rs`.

The other direction is a rollback: an older binary reading a row a newer one wrote. `Chunk` and the structs nested in a chunk row (`ExtractionMeta`, `FragmentMeta`, `SourceTag`) keep fields they do not know in `extra` (`#[serde(flatten)]`) and write them back on every read-modify-write. **A new struct nested in a chunk row must do the same.** Consequence for new fields: an older binary *keeps* a newer field while it rewrites the known fields around it, so a field derived from other fields can go stale after a rollback and needs its own staleness check (for example, a hash or version of the inputs it was derived from). A new enum variant is **not** rollback-safe: an unknown variant fails to decode, and the older binary cannot read the row at all.

---

## `config.toml` — required keys and the model-inheritance exception

`CLAUDE.md` says `config.toml` is "all settings required, no hardcoded defaults": a new parameter goes into both `config.toml` and the loader. There is **one deliberate exception**: the per-feature `model` keys (`[knowledge_extraction]`, `[entity_extraction]`, `[memory_generator]`, `[contradiction]`, `[profile]`, `[manifest]`, `[dream]`, `[content_type]`) are optional. A missing or empty value inherits `[llm] compression_model` (`Config::inherit_feature_models` in `loomem-core/src/config/feature_models.rs`, called from `Config::load`), so the shipped `config.toml` leaves them commented out. The value comes from another required key, not from a hardcoded default. A new per-feature model key joins the list in `inherit_feature_models`. Do not extend the exception to other kinds of keys without owner confirmation.

---

## Architecture decisions

Loomem has no formal ADR directory yet. Look for decision context in this order: `CHANGELOG.md` → `docs/architecture.md` and `docs/architecture/` → git history (`git log -p <file>`). Rule: if a decision you don't understand is documented, don't override it without owner confirmation — say so explicitly ("this reverts loomem/005, the file-layer removal — continue?"). For significant new decisions (storage, search pipeline, data format, product scope), propose a short rationale entry in `CHANGELOG.md` or `docs/architecture.md`.

---

*Companion to `CLAUDE.md`. Same change discipline applies: deliberate edits, not drive-by.*
