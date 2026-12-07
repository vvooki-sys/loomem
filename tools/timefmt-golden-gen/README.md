# timefmt-golden-gen

Evidence tool for `loomem-core/src/timefmt.rs`. It writes the golden fixture
`loomem-core/tests/fixtures/timefmt_golden.json` with the **reference
implementation**: the `timefmt` functions as they were when they called
`chrono` 0.4.45 (`src/timefmt.rs`, kept verbatim), plus the chrono
expressions `loomem-server` evaluated before it dropped chrono
(`src/server.rs`), run over the corpora in `src/main.rs`. The engine's `timefmt` no longer uses chrono; its golden test
compares the in-tree implementation against the committed fixture.

It is deliberately **not** a workspace member (`exclude` in the root
`Cargo.toml`, own `[workspace]` table, own untracked `Cargo.lock`): `chrono`
is unmaintained (RUSTSEC-2026-0543) and must not re-enter the engine's
dependency graph or its audit through this tool.

## Run

```sh
cargo run --manifest-path tools/timefmt-golden-gen/Cargo.toml -- /tmp/timefmt_golden.json
cmp /tmp/timefmt_golden.json loomem-core/tests/fixtures/timefmt_golden.json
```

The output reproduces the committed fixture byte for byte; any difference
means the reference behaviour or the corpora changed.

## Versioning rule

Never generate the committed fixture from the engine's current `timefmt`,
only from this tool: its value is that it records what chrono did, so
the in-tree implementation can be proved against it. The fixture header still
names the ignored test (`timefmt::tests::regenerate_timefmt_golden`) this code
lived in when it produced the file. To pin new inputs or operations, add
tables after the existing ones, generated here from chrono: the existing
tables and rows must come out byte for byte unchanged (`git diff` shows
only added lines, apart from the comma after the previously last table).
