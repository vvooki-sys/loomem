# timefmt-golden-gen

Evidence tool for `loomem-core/src/timefmt.rs`. It writes the golden fixture
`loomem-core/tests/fixtures/timefmt_golden.json` with the **reference
implementation**: the `timefmt` functions as they were when they called
`chrono` 0.4.45 (`src/timefmt.rs`, kept verbatim), run over the corpora in
`src/main.rs`. The engine's `timefmt` no longer uses chrono; its golden test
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

Never regenerate the committed fixture, and never generate it from the
engine's current `timefmt`: its value is that it records what chrono did, so
the in-tree implementation can be proved against it. The fixture header still
names the ignored test (`timefmt::tests::regenerate_timefmt_golden`) this code
lived in when it produced the file. To pin new inputs, add a new fixture next
to the existing one and keep the existing one in the test suite.
