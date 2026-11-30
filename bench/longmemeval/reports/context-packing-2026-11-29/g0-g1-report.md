## G0 — replay of the unchanged v2 packer

Questions joined: 500; pack mismatches: 0; G0 passed: True.

| Metric (from the stored selected ids) | Value |
|---|---:|
| Macro labelled-turn recall after packing | 86.32% |
| Questions with all labelled turns sent to the reader | 380 / 479 |
| Questions losing at least one retrieved labelled turn in packing | 53 / 479 |

## G1 — policies over the same returned records

| Policy | Mean admitted | Mean context tokens | Macro recall after packing | All labelled turns present | Lost in packing | Packing errors |
|---|---:|---:|---:|---:|---:|---:|
| v2 | 30.5 | 7949.6 | 86.32% | 380 / 479 | 53 | 0 |
| v3_rank | 35.6 | 7964.6 | 88.41% | 396 / 479 | 35 | 0 |
| v3_chronological | 35.6 | 7964.6 | 88.41% | 396 / 479 | 35 | 0 |

### Lost in packing, per question type

| Question type | v2 | v3_rank | v3_chronological |
|---|---:|---:|---:|
| knowledge-update | 3 / 66 of 72 | 1 / 68 of 72 | 1 / 68 of 72 |
| multi-session | 27 / 84 of 125 | 22 / 87 of 125 | 22 / 87 of 125 |
| single-session-assistant | 0 / 41 of 56 | 0 / 41 of 56 | 0 / 41 of 56 |
| single-session-preference | 6 / 21 of 30 | 2 / 25 of 30 | 2 / 25 of 30 |
| single-session-user | 2 / 59 of 64 | 2 / 59 of 64 | 2 / 59 of 64 |
| temporal-reasoning | 15 / 109 of 132 | 8 / 116 of 132 | 8 / 116 of 132 |

Cells read `lost / all present of questions with labelled turns`.


### Mean context tokens, per question type

| Question type | v2 | v3_rank | v3_chronological |
|---|---:|---:|---:|
| knowledge-update | 7943.4 | 7961.6 | 7961.6 |
| multi-session | 7952.1 | 7966.5 | 7966.5 |
| single-session-assistant | 7943.3 | 7971.7 | 7971.7 |
| single-session-preference | 7957.0 | 7959.0 | 7959.0 |
| single-session-user | 7960.7 | 7963.7 | 7963.7 |
| temporal-reasoning | 7945.9 | 7963.0 | 7963.0 |

Cells are the mean over the type's questions.

### v3_rank versus v2

Recovered (lost in v2, complete here): 18; regressed (more lost than v2): 0; mean context tokens delta: 15.0.

### v3_chronological versus v2

Recovered (lost in v2, complete here): 18; regressed (more lost than v2): 0; mean context tokens delta: 15.0.
