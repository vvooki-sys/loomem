#!/usr/bin/env python3
"""Offline gold-turn coverage of packed reader contexts; standard library only.

Joins the frozen artifacts of a retrieval run (per-question `dataset.json`,
`trace.jsonl`, `contexts/<sha>.json`) with the packed-context ids of a QA run
and the dataset's labelled answer turns (`has_answer`). The labels are read
HERE ONLY, after the fact, for diagnostics: nothing in this module is imported
by a packer, selector or reader, and no question or evidence text leaves it.
Reports carry ids and counts.

Coverage rule (the rule of the published 2026-10-29 analysis): a fragment
record covers a labelled turn when its UTF-8 byte range spans the whole turn
body inside the session transcript (`role: content` lines joined by "\\n",
exactly-empty turns excluded under `occurrence-v1`); a session record without
byte offsets covers every labelled turn it cites. Provenance coverage is not
semantic support: a covered turn proves presence, not that the reader used it.
"""
from collections import Counter, defaultdict
import hashlib
from pathlib import Path

from qa_prompts import is_abstention
from runner_local_e1 import session_records
from runner_local_v2 import load_context_artifact_v2
from validate import canonical_hash, decode

ERROR_CLASSES = ("abstention", "lost_in_packing", "incomplete_retrieval", "all_gold_present")
RESULT_FIELDS = ("question_id", "question_type", "correct", "packing", "context_sha256", "manifest_sha256")
NORMALIZATIONS = {"occurrence-v1": "occurrence-v1", "none": None}


def occurrences(question):
    """`(session_id, occurrence, session)` per haystack session; occurrence is
    None for a session id that appears once (the `occurrence-v1` convention)."""
    ids, sessions = question["haystack_session_ids"], question["haystack_sessions"]
    if len(ids) != len(sessions):
        raise ValueError("haystack_session_ids and haystack_sessions differ in length")
    counts, seen, result = Counter(ids), defaultdict(int), []
    for session_id, session in zip(ids, sessions):
        occurrence = seen[session_id] if counts[session_id] > 1 else None
        seen[session_id] += 1
        result.append((session_id, occurrence, session))
    return result


def labelled_turns(question):
    """Gold labels: the `(session_id, occurrence, turn_index)` of every `has_answer` turn."""
    return {(session_id, occurrence, index)
            for session_id, occurrence, session in occurrences(question)
            for index, turn in enumerate(session) if turn.get("has_answer") is True}


def build_index(question, input_normalization="occurrence-v1"):
    """Session records by id and original sessions by `(session_id, occurrence)`."""
    by_id = {record["record_id"]: record for record in session_records(question, input_normalization)}
    original = {(session_id, occurrence): session
                for session_id, occurrence, session in occurrences(question)}
    return by_id, original


def _cited_turns(refs, expected):
    """A session record without offsets covers every labelled turn it cites."""
    return {item for item in expected if any(
        item[0] == ref["session_id"] and item[1] == ref.get("session_occurrence")
        and item[2] == ref["turn_index"] for ref in refs)}


def _spanned_turns(record, refs, original, expected):
    """Labelled turns whose whole body lies inside the record's byte range."""
    hits, offset = set(), 0
    for ref in refs:
        key = (ref["session_id"], ref.get("session_occurrence"))
        turn = original[key][ref["turn_index"]]
        body_start = offset + len(f"{turn['role']}: ".encode("utf-8"))
        body_end = body_start + len(turn["content"].encode("utf-8"))
        item = (*key, ref["turn_index"])
        if item in expected and record["byte_start"] <= body_start and record["byte_end"] >= body_end:
            hits.add(item)
        offset = body_end + 1
    return hits


def covered_turns(record, by_id, original, expected):
    """Labelled turns this record covers (see the module docstring for the rule)."""
    record_id = record["record_id"]
    source = by_id.get(record_id.split(":f")[0])
    if source is None:
        raise ValueError(f"record {record_id!r} cites no session record of this question "
                         "(wrong question, or the run used another input normalization)")
    if record.get("byte_start") is None:
        return _cited_turns(source["sources"], expected)
    return _spanned_turns(record, source["sources"], original, expected)


def question_coverage(question, records, selected_ids, input_normalization="occurrence-v1"):
    """Per-question counts: labelled turns returned by retrieval and sent to the reader.

    `input_normalization` must be the one the run ingested with (its session
    record ids depend on it); a mismatch fails on the first fragment."""
    if not isinstance(selected_ids, list) or any(not isinstance(item, str) for item in selected_ids):
        raise ValueError("selected_ids must be a list of record ids")
    by_id, original = build_index(question, input_normalization)
    expected = labelled_turns(question)
    selected, covered_retrieval, covered_reader = set(selected_ids), set(), set()
    unknown = selected - {record["record_id"] for record in records}
    if unknown:
        raise ValueError(f"selected ids absent from the returned records: {sorted(unknown)}")
    for record in records:
        hits = covered_turns(record, by_id, original, expected)
        covered_retrieval |= hits
        if record["record_id"] in selected:
            covered_reader |= hits
    return {"question_id": question["question_id"], "question_type": question["question_type"],
            "gold_turns": len(expected),
            "retrieval_covered": len(covered_retrieval), "reader_covered": len(covered_reader),
            "reader_turn_recall": len(covered_reader) / len(expected) if expected else None,
            "gold_turns_lost_in_packing": len(covered_retrieval - covered_reader),
            "returned_records": len(records), "selected_records": len(selected_ids)}


def _mean(values):
    return sum(values) / len(values) if values else None


def coverage_summary(rows):
    """Aggregate over rows; turn metrics use only questions with labelled turns."""
    with_turns = [row for row in rows if row["gold_turns"]]
    return {"questions": len(rows), "turn_metric_questions": len(with_turns),
            "macro_turn_recall_before_packing": _mean(
                [row["retrieval_covered"] / row["gold_turns"] for row in with_turns]),
            "macro_turn_recall_after_packing": _mean([row["reader_turn_recall"] for row in with_turns]),
            "all_gold_turns_covered_before_packing": sum(
                row["retrieval_covered"] == row["gold_turns"] for row in with_turns),
            "all_gold_turns_covered_after_packing": sum(
                row["reader_covered"] == row["gold_turns"] for row in with_turns),
            "questions_with_gold_turns_lost_in_packing": sum(
                row["gold_turns_lost_in_packing"] > 0 for row in with_turns),
            "mean_selected_records": _mean([row["selected_records"] for row in rows])}


def summary_by_type(rows, summarize=coverage_summary):
    types = sorted({row["question_type"] for row in rows})
    return {kind: summarize([row for row in rows if row["question_type"] == kind]) for kind in types}


def error_class(row):
    """One of ERROR_CLASSES, mutually exclusive, tested in this order.

    A non-abstention question without labelled turns cannot be placed: its
    labels are missing, not "all present", so it is an error, never a class."""
    if is_abstention(row["question_id"]):
        return "abstention"
    if row["gold_turns"] == 0:
        raise ValueError(f"question {row['question_id']!r} has no labelled turn and is not an abstention")
    if row["gold_turns_lost_in_packing"] > 0:
        return "lost_in_packing"
    if row["retrieval_covered"] < row["gold_turns"]:
        return "incomplete_retrieval"
    return "all_gold_present"


def _load_json(path):
    return decode(Path(path).read_text(encoding="utf-8"), str(path))


def _run_entry(run_dir):
    """`(entry, None)` for a completed question directory, else `(None, reason)`."""
    trace_path = run_dir / "trace.jsonl"
    if not trace_path.is_file():
        return None, "no trace.jsonl"
    lines = [line for line in trace_path.read_text(encoding="utf-8").splitlines() if line.strip()]
    if len(lines) != 1:
        return None, f"{len(lines)} trace rows, expected 1"
    trace = decode(lines[0], str(trace_path))
    if trace.get("status") != "retrieval_complete":
        return None, f"status {trace.get('status')!r}"
    question_id = trace["question_id"]
    matches = [q for q in _load_json(run_dir / "dataset.json") if q.get("question_id") == question_id]
    if len(matches) != 1:
        return None, "question not found once in dataset.json"
    # Verified exactly as the QA runner verified it: scope, manifest binding, canonical hash.
    context = load_context_artifact_v2(run_dir / "contexts" / f"{trace['context_sha256']}.json",
                                       trace, trace["manifest_sha256"])
    return {"question": matches[0], "records": context["records"], "artifact": context, "trace": trace,
            "run_dir": run_dir.name}, None


def result_binds_context(entry, row):
    """True when the QA row's `context_sha256` is the canonical hash of the stored
    records under the row's own `manifest_sha256`. A QA runner may rebind a
    context to its manifest; the records it read must still be these, so a
    result from another retrieval run of the same question fails here."""
    rebound = {**entry["artifact"], "manifest_sha256": row["manifest_sha256"]}
    return canonical_hash(rebound) == row["context_sha256"]


def load_run_questions(runs_dir):
    """`{question_id: {question, records, artifact, trace, run_dir}}` from one directory per
    question, plus every subdirectory that was skipped and why (none silently)."""
    questions, skipped = {}, []
    for run_dir in sorted(path for path in Path(runs_dir).iterdir() if path.is_dir()):
        entry, reason = _run_entry(run_dir)
        if entry is None:
            skipped.append({"run_dir": run_dir.name, "reason": reason})
            continue
        question_id = entry["question"]["question_id"]
        if question_id in questions:
            raise ValueError(f"question {question_id!r} appears in more than one run directory")
        questions[question_id] = entry
    return questions, skipped


def _result_row(line, where):
    row = decode(line, where)
    if not isinstance(row, dict) or any(field not in row for field in RESULT_FIELDS):
        raise ValueError(f"{where}: result row lacks {RESULT_FIELDS}")
    if not isinstance(row["correct"], bool):
        raise ValueError(f"{where}: correct must be a JSON boolean")
    packing = row["packing"]
    if not isinstance(packing, dict) or not isinstance(packing.get("selected_ids"), list):
        raise ValueError(f"{where}: packing.selected_ids missing")
    if any(not isinstance(row[field], str) for field in ("context_sha256", "manifest_sha256")):
        raise ValueError(f"{where}: context_sha256 and manifest_sha256 must be strings")
    return row


def load_results(paths):
    """QA result rows keyed by question id; each needs the RESULT_FIELDS."""
    rows = {}
    for path in paths:
        for number, line in enumerate(Path(path).read_text(encoding="utf-8").splitlines(), 1):
            if not line.strip():
                continue
            row = _result_row(line, f"{path}:{number}")
            if row["question_id"] in rows:
                raise ValueError(f"{path}:{number}: duplicate question {row['question_id']!r}")
            rows[row["question_id"]] = row
    return rows


def _set_results_path(aggregate_path, index, block):
    provenance = block.get("provenance") if isinstance(block, dict) else None
    if (not isinstance(provenance, dict) or not isinstance(provenance.get("results_path"), str)
            or not isinstance(provenance.get("results_sha256"), str)):
        raise ValueError(f"{aggregate_path}: set {index} lacks provenance.results_path/results_sha256")
    path = Path(aggregate_path).parent / provenance["results_path"]
    if not path.is_file():
        raise ValueError(f"{aggregate_path}: set {index} results file {path} is missing")
    if hashlib.sha256(path.read_bytes()).hexdigest() != provenance["results_sha256"]:
        raise ValueError(f"{path}: hash differs from the aggregate's record")
    return path


def aggregate_result_paths(aggregate_path):
    """Result files of a QA aggregate: `sets[*].provenance.{results_path, results_sha256}`.

    This is the shape of the 2026-10-29 run's aggregate (`aggregate_qa500_kimi.py`,
    outside the repository), not of `validate.py` summaries, which carry no set
    list. Every set needs both fields; a relative path is resolved against the
    aggregate's directory; a hash mismatch or a missing file raises."""
    aggregate = _load_json(aggregate_path)
    sets = aggregate.get("sets") if isinstance(aggregate, dict) else None
    if not isinstance(sets, list) or not sets:
        raise ValueError(f"{aggregate_path}: aggregate has no non-empty sets list")
    return [_set_results_path(aggregate_path, index, block) for index, block in enumerate(sets)]
