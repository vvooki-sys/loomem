#!/usr/bin/env python3
"""Offline packing comparison over frozen retrieval outputs (G0 and G1); no model calls.

G0 replays the unchanged `pack_context_v2` on every stored question context and
checks it reproduces the QA run's `packing.selected_ids`, `dropped_ids` and
`context_sha256` exactly; the published coverage numbers are then recomputed
from the stored ids. Every QA result must bind the stored records (its
`context_sha256` is their canonical hash under its own `manifest_sha256`),
every supplied result must have a stored context, and at least one question
must join. A G0 mismatch is reported and the exit status is 2: no comparison
is valid until the baseline reproduces.

G1 packs the same returned records with every requested policy and reports,
overall and per question type, records admitted, context tokens, gold-turn
recall after packing, questions with all labelled turns present and questions
losing at least one retrieved labelled turn. Gold labels are read only here,
offline, through `packing_coverage`; they never reach a packer. The report
contains ids and counts, no question or evidence text, and no accuracy: a new
serialisation is a new protocol whose accuracy needs a paired paid run.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sys

from packing_coverage import (NORMALIZATIONS, aggregate_result_paths, coverage_summary, load_results,
                              load_run_questions, question_coverage, result_binds_context, summary_by_type)
from qa_context_v2 import pack_context_v2

BASELINE = "v2"
V2_POLICY = "ranked_full_records_first_fit_v1"  # the packing_policy value pack_context_v2 writes
G0_KEYS = ("selected_ids", "dropped_ids", "context_sha256")
EXIT_G0_FAILED = 2
EXIT_PACKING_ERRORS = 3


def _v3(order):
    def pack(records, budget, reader_model):
        from qa_context_v3 import pack_context_v3  # opt-in module; imported only when requested
        return pack_context_v3(records, budget, reader_model, order=order)
    return pack


POLICIES = {BASELINE: pack_context_v2, "v3_rank": _v3("rank"), "v3_chronological": _v3("chronological")}


def join(questions, results):
    """Question ids present on both sides, plus the ids present on one side only."""
    joined = sorted(set(questions) & set(results))
    return joined, {"questions_without_result": sorted(set(questions) - set(results)),
                    "results_without_question": sorted(set(results) - set(questions))}


def _stored_config_mismatch(stored, budget, reader_model):
    """Stored packing settings that contradict the CLI values (when the row carries them)."""
    expected = {"context_token_budget": budget, "packing_policy": V2_POLICY}
    fields = [key for key, value in expected.items() if key in stored and stored[key] != value]
    tokenizer = stored.get("tokenizer")
    if isinstance(tokenizer, dict) and tokenizer.get("reader_model") not in (None, reader_model):
        fields.append("tokenizer.reader_model")
    return fields


def replay_g0(questions, results, joined, budget, reader_model, normalization="occurrence-v1"):
    """Repack with v2 and compare against the stored packing of each result row."""
    mismatches, rows = [], []
    for question_id in joined:
        entry, stored = questions[question_id], results[question_id]["packing"]
        packed = pack_context_v2(entry["records"], budget, reader_model)
        binding = [] if result_binds_context(entry, results[question_id]) else ["context_binding"]
        differing = (binding + [key for key in G0_KEYS if packed[key] != stored.get(key)]
                     + _stored_config_mismatch(stored, budget, reader_model))
        if differing:
            mismatches.append({"question_id": question_id, "fields": differing})
        rows.append(question_coverage(entry["question"], entry["records"], stored["selected_ids"], normalization))
    return {"questions": len(joined), "pack_mismatches": mismatches,
            "coverage_from_stored_ids": coverage_summary(rows),
            "coverage_by_type": summary_by_type(rows)}, rows


def join_failures(g0, unjoined):
    """G0 cannot pass on an empty join or on supplied results that no stored context replays."""
    failed = {}
    if g0["questions"] == 0:
        failed["questions_joined"] = {"expected": "> 0", "actual": 0}
    if unjoined["results_without_question"]:
        failed["results_without_question"] = {"expected": [], "actual": unjoined["results_without_question"]}
    return failed


def g0_expectation_met(g0, args):
    summary = g0["coverage_from_stored_ids"]
    checks = {"all_gold_turns_covered_after_packing": args.g0_covered,
              "questions_with_gold_turns_lost_in_packing": args.g0_lost}
    failed = {key: {"expected": expected, "actual": summary[key]}
              for key, expected in checks.items() if expected is not None and summary[key] != expected}
    if args.g0_macro_recall is not None:
        actual = summary["macro_turn_recall_after_packing"]
        if actual is None or abs(actual - args.g0_macro_recall) > 5e-7:
            failed["macro_turn_recall_after_packing"] = {"expected": args.g0_macro_recall, "actual": actual}
    return failed


def pack_policy(name, questions, joined, budget, reader_model, normalization="occurrence-v1"):
    """Per-question coverage rows for one policy; a packing error is recorded, never skipped silently."""
    rows, errors = [], []
    for question_id in joined:
        entry = questions[question_id]
        try:
            packed = POLICIES[name](entry["records"], budget, reader_model)
        except ValueError as error:
            errors.append({"question_id": question_id, "error": str(error)})
            continue
        row = question_coverage(entry["question"], entry["records"], packed["selected_ids"], normalization)
        row["context_tokens"] = packed["context_tokens"]
        row["dropped_records"] = len(packed["dropped_ids"])
        rows.append(row)
    return rows, errors


def _lost_change(before, row):
    """'recovered', 'regressed' or None for one question's loss in packing against v2."""
    if before["gold_turns_lost_in_packing"] > 0 and row["gold_turns_lost_in_packing"] == 0:
        return "recovered"
    if row["gold_turns_lost_in_packing"] > before["gold_turns_lost_in_packing"]:
        return "regressed"
    return None


def _deltas(baseline_rows, rows):
    """Per-question changes against v2 over the questions BOTH packings produced."""
    base = {row["question_id"]: row for row in baseline_rows}
    rows = [row for row in rows if row["question_id"] in base]
    changes = {"recovered": [], "regressed": []}
    same_count, token_delta = 0, 0
    for row in rows:
        before = base[row["question_id"]]
        change = _lost_change(before, row)
        if change:
            changes[change].append(row["question_id"])
        same_count += row["selected_records"] == before["selected_records"]
        token_delta += row["context_tokens"] - before["context_tokens"]
    return {"recovered_question_ids": changes["recovered"], "regressed_question_ids": changes["regressed"],
            "questions_compared": len(rows),
            "questions_not_packed": sorted(set(base) - {row["question_id"] for row in rows}),
            "questions_with_same_admitted_count": same_count,
            "mean_context_tokens_delta": token_delta / len(rows) if rows else None}


def _policy_summary(rows):
    """Coverage summary plus the mean context tokens of the packed rows."""
    summary = coverage_summary(rows)
    summary["mean_context_tokens"] = (sum(row["context_tokens"] for row in rows) / len(rows)) if rows else None
    return summary


def compare_g1(questions, joined, policies, budget, reader_model, normalization="occurrence-v1"):
    report = {}
    baseline_rows = None
    for name in policies:
        rows, errors = pack_policy(name, questions, joined, budget, reader_model, normalization)
        report[name] = {"summary": _policy_summary(rows), "by_type": summary_by_type(rows, _policy_summary),
                        "packing_errors": errors, "rows": rows}
        if name == BASELINE:
            baseline_rows = rows
    if baseline_rows is not None:
        for name in policies:
            if name != BASELINE:
                report[name]["delta_vs_v2"] = _deltas(baseline_rows, report[name]["rows"])
    return report


def _lost_cell(summary):
    return (f"{summary['questions_with_gold_turns_lost_in_packing']} / "
            f"{summary['all_gold_turns_covered_after_packing']} of {summary['turn_metric_questions']}")


def _type_table(g1, title, cell, legend):
    """Markdown table with one row per question type and one column per policy."""
    names = list(g1)
    lines = ["", f"### {title}", "", "| Question type | " + " | ".join(names) + " |", "|---|" + "---:|" * len(names)]
    for kind in sorted({kind for block in g1.values() for kind in block["by_type"]}):
        cells = [("-" if g1[name]["by_type"].get(kind) is None else cell(g1[name]["by_type"][kind])) for name in names]
        lines.append(f"| {kind} | " + " | ".join(cells) + " |")
    return lines + ["", legend, ""]


def _pct(value):
    return "-" if value is None else f"{100 * value:.2f}%"


def _num(value, digits=1):
    return "-" if value is None else f"{value:.{digits}f}"


def markdown_report(report):
    g0 = report["g0"]
    cov = g0["coverage_from_stored_ids"]
    lines = ["## G0 — replay of the unchanged v2 packer", "",
             f"Questions joined: {g0['questions']}; pack mismatches: {len(g0['pack_mismatches'])}; "
             f"G0 passed: {report['g0_passed']}.", "",
             "| Metric (from the stored selected ids) | Value |", "|---|---:|",
             f"| Macro labelled-turn recall after packing | {_pct(cov['macro_turn_recall_after_packing'])} |",
             f"| Questions with all labelled turns sent to the reader | "
             f"{cov['all_gold_turns_covered_after_packing']} / {cov['turn_metric_questions']} |",
             f"| Questions losing at least one retrieved labelled turn in packing | "
             f"{cov['questions_with_gold_turns_lost_in_packing']} / {cov['turn_metric_questions']} |", ""]
    g1 = report["g1"]
    lines += ["## G1 — policies over the same returned records", "",
              "| Policy | Mean admitted | Mean context tokens | Macro recall after packing | "
              "All labelled turns present | Lost in packing | Packing errors |", "|---|---:|---:|---:|---:|---:|---:|"]
    for name, block in g1.items():
        s = block["summary"]
        lines.append(f"| {name} | {_num(s['mean_selected_records'])} | {_num(s['mean_context_tokens'])} | "
                     f"{_pct(s['macro_turn_recall_after_packing'])} | "
                     f"{s['all_gold_turns_covered_after_packing']} / {s['turn_metric_questions']} | "
                     f"{s['questions_with_gold_turns_lost_in_packing']} | {len(block['packing_errors'])} |")
    names = list(g1)
    lines += _type_table(g1, "Lost in packing, per question type", _lost_cell,
                         "Cells read `lost / all present of questions with labelled turns`.")
    lines += _type_table(g1, "Mean context tokens, per question type",
                         lambda s: _num(s["mean_context_tokens"]), "Cells are the mean over the type's questions.")
    for name in names:
        delta = g1[name].get("delta_vs_v2")
        if delta:
            lines += [f"### {name} versus v2", "",
                      f"Recovered (lost in v2, complete here): {len(delta['recovered_question_ids'])}; "
                      f"regressed (more lost than v2): {len(delta['regressed_question_ids'])}; "
                      f"mean context tokens delta: {_num(delta['mean_context_tokens_delta'])}.", ""]
    return "\n".join(lines)


def _parser():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--runs-dir", required=True, type=Path, help="Directory with one run directory per question")
    parser.add_argument("--results", action="append", default=[], type=Path, help="QA results.jsonl (repeatable)")
    parser.add_argument("--aggregate", type=Path, help="QA aggregate JSON listing result files")
    parser.add_argument("--budget", required=True, type=int, help="Reader evidence budget in tokens")
    parser.add_argument("--reader-model", required=True, help="Dated reader model id for the tokenizer")
    parser.add_argument("--policies", default=",".join(POLICIES), help="Comma-separated policy names")
    parser.add_argument("--input-normalization", default="occurrence-v1", choices=sorted(NORMALIZATIONS),
                        help="Input normalization the run ingested with (session record ids depend on it)")
    parser.add_argument("--g0-covered", type=int, help="Expected questions with all labelled turns sent to the reader")
    parser.add_argument("--g0-lost", type=int, help="Expected questions losing a retrieved labelled turn")
    parser.add_argument("--g0-macro-recall", type=float, help="Expected macro labelled-turn recall after packing")
    parser.add_argument("--output", required=True, type=Path, help="Directory for report.json and report.md")
    return parser


def _inputs(args):
    """Validated policy list and result paths, or an error message."""
    policies = [name.strip() for name in args.policies.split(",") if name.strip()]
    if (any(name not in POLICIES for name in policies) or policies[:1] != [BASELINE]
            or len(set(policies)) != len(policies)):
        return None, None, f"policies must start with {BASELINE}, be distinct and among {sorted(POLICIES)}"
    result_paths = list(args.results) + (aggregate_result_paths(args.aggregate) if args.aggregate else [])
    if not result_paths:
        return None, None, "supply --results or --aggregate"
    return policies, result_paths, None


def _write(output, report):
    output.mkdir(parents=True, exist_ok=True)
    (output / "report.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=1, allow_nan=False) + "\n", encoding="utf-8")
    (output / "report.md").write_text(markdown_report(report) if report["g0_passed"] else
                                      "G0 failed; see report.json\n", encoding="utf-8")


def _provenance(runs_dir, result_paths):
    """Input identities for the report: directory names and result file hashes, no content."""
    return {"runs_dir": Path(runs_dir).name,
            "results": [{"file": Path(path).name, "sha256": hashlib.sha256(Path(path).read_bytes()).hexdigest()}
                        for path in result_paths]}


def main(argv=None):
    args = _parser().parse_args(argv)
    policies, result_paths, problem = _inputs(args)
    if problem:
        print(f"invalid: {problem}", file=sys.stderr)
        return 2
    normalization = NORMALIZATIONS[args.input_normalization]
    questions, skipped = load_run_questions(args.runs_dir)
    results = load_results(result_paths)
    joined, unjoined = join(questions, results)
    g0, _ = replay_g0(questions, results, joined, args.budget, args.reader_model, normalization)
    failed = {**join_failures(g0, unjoined), **g0_expectation_met(g0, args)}
    g0_passed = not g0["pack_mismatches"] and not failed
    g1 = compare_g1(questions, joined, policies, args.budget, args.reader_model, normalization) if g0_passed else {}
    packing_errors = {name: len(block["packing_errors"]) for name, block in g1.items()}
    report = {"schema_version": 1, "budget_tokens": args.budget, "reader_model": args.reader_model,
              "input_normalization": args.input_normalization, "inputs": _provenance(args.runs_dir, result_paths),
              "skipped_run_dirs": skipped, "unjoined": unjoined,
              "g0": g0, "g0_expectation_failures": failed, "g0_passed": g0_passed, "g1": g1}
    _write(args.output, report)
    print(json.dumps({"g0_passed": g0_passed, "pack_mismatches": len(g0["pack_mismatches"]),
                      "g0_expectation_failures": failed, "packing_errors": packing_errors,
                      "skipped_run_dirs": len(skipped),
                      "unjoined": {key: len(value) for key, value in unjoined.items()}}, indent=2))
    if not g0_passed:
        return EXIT_G0_FAILED
    return EXIT_PACKING_ERRORS if any(packing_errors.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
