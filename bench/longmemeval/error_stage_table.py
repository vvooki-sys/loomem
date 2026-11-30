#!/usr/bin/env python3
"""Stage table for every incorrect answer of a QA run (W4); offline, no model calls.

Joins the judge verdicts of a QA run with gold-turn coverage before and after
packing (`packing_coverage`) and assigns each incorrect answer exactly one of
four classes, tested in this order:

1. `abstention`: the question id carries the dataset's `_abs` suffix;
2. `lost_in_packing`: at least one retrieved labelled turn was dropped by packing;
3. `incomplete_retrieval`: a labelled turn was never returned, nothing lost in packing;
4. `all_gold_present`: every labelled turn reached the reader and the answer was still wrong.

The classes locate the stage to investigate; they do not prove the cause of a
wrong answer, and provenance coverage is not semantic support. Gold labels are
read only here, offline. The output is one `question type x class` table plus
the question ids per class: ids and counts, no text.
"""
import argparse
import json
from pathlib import Path
import sys

from packing_coverage import (ERROR_CLASSES, NORMALIZATIONS, aggregate_result_paths, error_class,
                              load_results, load_run_questions, question_coverage, result_binds_context)


def classify_errors(questions, results, normalization="occurrence-v1"):
    """Rows for every incorrect result that has a stored context; unjoined ids are listed.

    A result whose `context_sha256` does not bind the stored records (another
    retrieval run of the same question) raises: its classes would be wrong."""
    rows, missing = [], []
    for question_id in sorted(results):
        row = results[question_id]
        if row["correct"]:
            continue
        entry = questions.get(question_id)
        if entry is None:
            missing.append(question_id)
            continue
        if not result_binds_context(entry, row):
            raise ValueError(f"result {question_id!r}: context_sha256 does not bind the stored records "
                             "under its manifest_sha256; is --runs-dir the run the QA results came from?")
        coverage = question_coverage(entry["question"], entry["records"], row["packing"]["selected_ids"],
                                     normalization)
        coverage["error_class"] = error_class(coverage)
        rows.append(coverage)
    return rows, missing


def stage_table(rows):
    """`{question_type: {class: count}}` with a `total` row; every class is present."""
    types = sorted({row["question_type"] for row in rows})
    table = {kind: {cls: 0 for cls in ERROR_CLASSES} for kind in types + ["total"]}
    for row in rows:
        table[row["question_type"]][row["error_class"]] += 1
        table["total"][row["error_class"]] += 1
    for kind in table:
        table[kind]["errors"] = sum(table[kind][cls] for cls in ERROR_CLASSES)
    return table


def ids_by_class(rows):
    return {cls: sorted(row["question_id"] for row in rows if row["error_class"] == cls)
            for cls in ERROR_CLASSES}


def markdown_table(table):
    lines = ["| Question type | " + " | ".join(ERROR_CLASSES) + " | errors |",
             "|---|" + "---:|" * (len(ERROR_CLASSES) + 1)]
    for kind, counts in table.items():
        label = f"**{kind}**" if kind == "total" else kind
        lines.append(f"| {label} | " + " | ".join(str(counts[cls]) for cls in ERROR_CLASSES)
                     + f" | {counts['errors']} |")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--runs-dir", required=True, type=Path, help="Directory with one run directory per question")
    parser.add_argument("--results", action="append", default=[], type=Path, help="QA results.jsonl (repeatable)")
    parser.add_argument("--aggregate", type=Path, help="QA aggregate JSON listing result files")
    parser.add_argument("--input-normalization", default="occurrence-v1", choices=sorted(NORMALIZATIONS),
                        help="Input normalization the run ingested with (session record ids depend on it)")
    parser.add_argument("--output", required=True, type=Path, help="Directory for table.json and table.md")
    args = parser.parse_args(argv)
    result_paths = list(args.results) + (aggregate_result_paths(args.aggregate) if args.aggregate else [])
    if not result_paths:
        print("invalid: supply --results or --aggregate", file=sys.stderr)
        return 2
    questions, skipped = load_run_questions(args.runs_dir)
    results = load_results(result_paths)
    rows, missing = classify_errors(questions, results, NORMALIZATIONS[args.input_normalization])
    report = {"schema_version": 1, "classes": list(ERROR_CLASSES),
              "input_normalization": args.input_normalization,
              "results": len(results), "incorrect": sum(not row["correct"] for row in results.values()),
              "classified": len(rows), "incorrect_without_context": missing,
              "skipped_run_dirs": skipped, "table": stage_table(rows),
              "question_ids_by_class": ids_by_class(rows), "rows": rows}
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "table.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=1, allow_nan=False) + "\n", encoding="utf-8")
    (args.output / "table.md").write_text(markdown_table(report["table"]), encoding="utf-8")
    sys.stdout.write(markdown_table(report["table"]))
    if missing:
        print(f"incorrect answers without a stored context: {len(missing)}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
