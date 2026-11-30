# Context packing, offline diagnostics of the 2026-10-29 LongMemEval run

Diagnostic artefact for the reader-context packing experiments (G0, G1, W4).
Ids and counts only: no question text, no evidence text, no answers. Produced
on 2026-11-29 from the frozen retrieval and QA artefacts of the published
2026-10-29 run (E1 fragments, `pack_context_v2`, 8000 reader tokens, 60
returned records per question), which stay outside the repository.

| Item | Value |
|---|---|
| Run harness commit (`harness_sha` in every run config) | `e3ae528ef2bee2b4fa794546c93424b8cb0ae6e8`; its `execution-settings.json` records `source_tree_dirty: true` |
| Packer replayed | `qa_context_v2.pack_context_v2`, identical bytes at that commit and at `f203b309` |
| Tokenizer | tiktoken 0.12.0, `o200k_base` for `gpt-4.1-2025-04-14`, the tokenizer the run packed with (the QA aggregate records `reader_model: k3-256k` for the reader itself) |
| Questions | 500 joined; the 19 other subdirectories of the run root (QA sets, smoke runs, data, binaries, one control run) hold no single completed trace and are listed under `skipped_run_dirs` |
| Gold labels | dataset `has_answer` turns, read only by the offline scripts |
| QA result binding | all 500 rows bind their stored context: the row's `context_sha256` is the canonical hash of the stored records under the row's own `manifest_sha256` (the QA runner rebound each context to a per-batch manifest) |

Files:

- `g0-g1-report.{json,md}`: `context_packing_compare.py`. G0 replays v2 on
  every stored context: 0 of 500 packings differ from the stored
  `selected_ids`, `dropped_ids` and `context_sha256`, and the stored ids give
  86.32 % macro labelled-turn recall after packing, 380 / 479 questions with
  every labelled turn sent to the reader, 53 / 479 losing a retrieved labelled
  turn, as published. G1 packs the same records with `v3_rank` and
  `v3_chronological` (`qa_context_v3`): both orders admit the identical ids on
  all 500 questions and also render to the same token count on every question;
  the admitted set grows by 1 to 13 records per question (mean 5.1), 18
  questions recover every retrieved labelled turn, none regresses, and 35 / 479
  still lose a retrieved labelled turn (7 of the 35 lost-in-packing incorrect
  answers are recovered, 28 remain lost: 20 multi-session, 6
  temporal-reasoning, 2 single-session-preference).
- `error-stage-table.{json,md}`: `error_stage_table.py`. One exclusive class per
  incorrect answer. For multi-session it reproduces the published 22 / 11 / 4 / 3
  split; over all 73 errors: 35 lost in packing, 19 incomplete retrieval, 14
  all labelled turns present, 5 abstention.

These are provenance-coverage numbers, not accuracy. A covered labelled turn
proves that the turn reached the reader, not that the reader used it, and the
v3 serialisation is a new evaluation protocol: its accuracy needs a paired
paid run with a v2 control arm (plan step G3, owner decision).
