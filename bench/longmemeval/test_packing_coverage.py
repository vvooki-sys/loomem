"""Synthetic tests for offline gold-turn coverage, the error stage table and the
G0/G1 comparison; no benchmark data, no network."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
import unittest.mock

import context_packing_compare as compare
import error_stage_table as stages
import packing_coverage as cov
from qa_context_v2 import pack_context_v2
from runner_local_e1 import render_transcript, session_records
from validate import canonical_hash

MODEL = "gpt-4.1-2025-04-14"
MANIFEST = "a" * 64


def question(question_id="synthetic_q1", question_type="multi-session", labelled=True):
    q = {"question_id": question_id, "question_type": question_type,
            "haystack_session_ids": ["s1", "s2"],
            "haystack_dates": ["2023/05/20 (Sat) 10:00", "2023/05/21 (Sun) 10:00"],
            "haystack_sessions": [
                [{"role": "user", "content": "I adopted a cat called Mila.", "has_answer": True},
                 {"role": "assistant", "content": "Lovely name."}],
                [{"role": "user", "content": "What did I say?"},
                 {"role": "assistant", "content": "You adopted Mila last week.", "has_answer": True}]],
            "answer": "Mila"}
    if not labelled:
        for session in q["haystack_sessions"]:
            for turn in session:
                turn.pop("has_answer", None)
    return q


def body_range(session, turn_index):
    """UTF-8 byte range of one turn body inside the rendered transcript."""
    offset = 0
    for index, turn in enumerate(session):
        start = offset + len(f"{turn['role']}: ".encode())
        end = start + len(turn["content"].encode())
        if index == turn_index:
            return start, end
        offset = end + 1
    raise AssertionError("turn index outside the session")


def v2_record(record_id, content, source_id, date, start, end, author="user"):
    return {"record_id": record_id, "content": content, "author": author, "conversation_date": date,
            "event_date": None, "event_date_provenance": None, "source_id": source_id,
            "byte_start": start, "byte_end": end}


def fixture(question_id="synthetic_q1", question_type="multi-session"):
    """Four records: exact gold span, partial gold span, full second gold, session record."""
    q = question(question_id, question_type)
    sessions = {record["sources"][0]["session_id"]: record for record in session_records(q, "occurrence-v1")}
    s1, s2 = sessions["s1"], sessions["s2"]
    transcript1, transcript2 = render_transcript(q["haystack_sessions"][0]), render_transcript(q["haystack_sessions"][1])
    a_start, a_end = body_range(q["haystack_sessions"][0], 0)
    b_start, b_end = body_range(q["haystack_sessions"][1], 1)
    records = [
        v2_record(f"{s1['record_id']}:f0", transcript1.encode()[a_start:a_end].decode(), "src-1", "2023-05-20", a_start, a_end),
        v2_record(f"{s2['record_id']}:f1", transcript2.encode()[b_start + 4:b_end].decode(), "src-2", "2023-05-21", b_start + 4, b_end, "assistant"),
        v2_record(f"{s2['record_id']}:f2", transcript2.encode()[b_start - 3:b_end].decode(), "src-2", "2023-05-21", b_start - 3, b_end, "assistant"),
        v2_record(s2["record_id"], transcript2, "src-2", "2023-05-21", None, None, None),
    ]
    return q, records


class CoverageTests(unittest.TestCase):
    def test_labelled_turns_and_occurrences(self):
        q = question()
        self.assertEqual(cov.labelled_turns(q), {("s1", None, 0), ("s2", None, 1)})
        q["haystack_session_ids"] = ["s1", "s1"]
        self.assertEqual([(sid, occ) for sid, occ, _ in cov.occurrences(q)], [("s1", 0), ("s1", 1)])
        self.assertEqual(cov.labelled_turns(q), {("s1", 0, 0), ("s1", 1, 1)})

    def test_exact_span_partial_span_and_session_record(self):
        q, records = fixture()
        by_id, original = cov.build_index(q)
        expected = cov.labelled_turns(q)
        self.assertEqual(cov.covered_turns(records[0], by_id, original, expected), {("s1", None, 0)})
        self.assertEqual(cov.covered_turns(records[1], by_id, original, expected), set())
        self.assertEqual(cov.covered_turns(records[2], by_id, original, expected), {("s2", None, 1)})
        self.assertEqual(cov.covered_turns(records[3], by_id, original, expected), {("s2", None, 1)})
        with self.assertRaises(ValueError):
            cov.covered_turns(v2_record("unknown:f0", "x", None, None, 0, 1), by_id, original, expected)

    def test_question_coverage_counts_loss_in_packing(self):
        q, records = fixture()
        full = cov.question_coverage(q, records, [r["record_id"] for r in records])
        self.assertEqual((full["gold_turns"], full["retrieval_covered"], full["reader_covered"]), (2, 2, 2))
        self.assertEqual(full["gold_turns_lost_in_packing"], 0)
        partial = cov.question_coverage(q, records, [records[0]["record_id"], records[1]["record_id"]])
        self.assertEqual((partial["reader_covered"], partial["gold_turns_lost_in_packing"]), (1, 1))
        self.assertEqual(partial["reader_turn_recall"], 0.5)
        with self.assertRaises(ValueError):
            cov.question_coverage(q, records, "not-a-list")
        with self.assertRaisesRegex(ValueError, "absent"):
            cov.question_coverage(q, records, [records[0]["record_id"], "unknown:f9"])

    def test_summary_and_classes(self):
        q, records = fixture()
        lost = cov.question_coverage(q, records, [records[0]["record_id"]])
        complete = cov.question_coverage(q, records, [r["record_id"] for r in records])
        incomplete = cov.question_coverage(q, records[:1], [records[0]["record_id"]])
        no_gold = cov.question_coverage(question("q_abs", "single-session-user", labelled=False), [], [])
        summary = cov.coverage_summary([lost, complete, incomplete, no_gold])
        self.assertEqual(summary["questions"], 4)
        self.assertEqual(summary["turn_metric_questions"], 3)
        self.assertEqual(summary["all_gold_turns_covered_after_packing"], 1)
        self.assertEqual(summary["all_gold_turns_covered_before_packing"], 2)
        self.assertEqual(summary["questions_with_gold_turns_lost_in_packing"], 1)
        self.assertAlmostEqual(summary["macro_turn_recall_after_packing"], (0.5 + 1 + 0.5) / 3)
        self.assertEqual(cov.error_class(lost), "lost_in_packing")
        self.assertEqual(cov.error_class(complete), "all_gold_present")
        self.assertEqual(cov.error_class(incomplete), "incomplete_retrieval")
        self.assertEqual(cov.error_class(no_gold), "abstention")
        self.assertIsNone(cov.coverage_summary([])["macro_turn_recall_after_packing"])

    def test_load_results_rejects_bad_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "results.jsonl"
            row = {"question_id": "q1", "question_type": "t", "correct": True, "packing": {"selected_ids": []},
                   "context_sha256": "0" * 64, "manifest_sha256": MANIFEST}
            path.write_text(json.dumps(row) + "\n" + json.dumps(row) + "\n")
            with self.assertRaises(ValueError):
                cov.load_results([path])
            path.write_text(json.dumps({key: value for key, value in row.items() if key != "context_sha256"}) + "\n")
            with self.assertRaisesRegex(ValueError, "context_sha256"):
                cov.load_results([path])
            path.write_text(json.dumps({**row, "manifest_sha256": None}) + "\n")
            with self.assertRaisesRegex(ValueError, "manifest_sha256"):
                cov.load_results([path])
            path.write_text(json.dumps({**row, "correct": 1}) + "\n")
            with self.assertRaises(ValueError):
                cov.load_results([path])
            path.write_text(json.dumps(row) + "\n\n")
            self.assertEqual(list(cov.load_results([path])), ["q1"])


def write_run(root, q, records, name):
    run = Path(root) / name
    (run / "contexts").mkdir(parents=True)
    artifact = {"schema_version": 2, "question_id": q["question_id"], "manifest_sha256": MANIFEST,
                "records": records}
    digest = canonical_hash(artifact)
    (run / "contexts" / f"{digest}.json").write_text(json.dumps(artifact))
    (run / "dataset.json").write_text(json.dumps([q]))
    trace = {"question_id": q["question_id"], "manifest_sha256": MANIFEST, "status": "retrieval_complete",
             "retrieved_ids": [r["record_id"] for r in records], "context_sha256": digest}
    (run / "trace.jsonl").write_text(json.dumps(trace) + "\n")
    return run


def artifact_hash(q, records, manifest=MANIFEST):
    return canonical_hash({"schema_version": 2, "question_id": q["question_id"], "manifest_sha256": manifest,
                           "records": records})


def bound(q, records, packing, correct=True, manifest=MANIFEST):
    """A QA result row bound to `records` under `manifest` (a QA runner may rebind the manifest)."""
    return {"question_id": q["question_id"], "question_type": q["question_type"], "correct": correct,
            "packing": packing, "context_sha256": artifact_hash(q, records, manifest), "manifest_sha256": manifest}


class ArtifactTests(unittest.TestCase):
    def test_load_run_questions_skips_and_verifies(self):
        q, records = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            write_run(tmp, q, records, "run-q000")
            (Path(tmp) / "empty").mkdir()
            (Path(tmp) / "empty" / "trace.jsonl").write_text("")
            questions, skipped = cov.load_run_questions(tmp)
            self.assertEqual(list(questions), [q["question_id"]])
            self.assertEqual(len(questions[q["question_id"]]["records"]), 4)
            self.assertEqual(skipped, [{"run_dir": "empty", "reason": "0 trace rows, expected 1"}])
            write_run(tmp, q, records, "run-dup")
            with self.assertRaises(ValueError):
                cov.load_run_questions(tmp)

    def test_g0_replay_and_stage_table_end_to_end(self):
        q, records = fixture()
        wrong, wrong_records = fixture("synthetic_q2", "temporal-reasoning")
        packed = pack_context_v2(records, 8000, MODEL)
        with tempfile.TemporaryDirectory() as tmp:
            write_run(tmp, q, records, "run-q000")
            write_run(tmp, wrong, wrong_records[:1], "run-q001")
            results = Path(tmp) / "results.jsonl"
            stored = {key: packed[key] for key in ("selected_ids", "dropped_ids", "context_sha256")}
            rows = [bound(q, records, stored),
                    bound(wrong, wrong_records[:1], {"selected_ids": [], "dropped_ids": [wrong_records[0]["record_id"]],
                                                     "context_sha256": "stale"}, correct=False)]
            results.write_text("".join(json.dumps(row) + "\n" for row in rows))
            questions = cov.load_run_questions(tmp)[0]
            loaded = cov.load_results([results])
            joined, unjoined = compare.join(questions, loaded)
            self.assertEqual(joined, ["synthetic_q1", "synthetic_q2"])
            self.assertEqual(unjoined, {"questions_without_result": [], "results_without_question": []})
            g0, _ = compare.replay_g0(questions, loaded, joined, 8000, MODEL)
            self.assertEqual([m["question_id"] for m in g0["pack_mismatches"]], ["synthetic_q2"])
            self.assertEqual(g0["coverage_from_stored_ids"]["questions_with_gold_turns_lost_in_packing"], 1)
            error_rows, missing = stages.classify_errors(questions, loaded)
            self.assertEqual(missing, [])
            self.assertEqual([r["error_class"] for r in error_rows], ["lost_in_packing"])
            table = stages.stage_table(error_rows)
            self.assertEqual(table["temporal-reasoning"]["lost_in_packing"], 1)
            self.assertEqual(table["total"]["errors"], 1)
            self.assertEqual(stages.ids_by_class(error_rows)["lost_in_packing"], ["synthetic_q2"])
            self.assertIn("| **total** | 0 | 1 | 0 | 0 | 1 |", stages.markdown_table(table))

    def test_g0_expectations_and_deltas(self):
        class Args:
            g0_covered, g0_lost, g0_macro_recall = 1, 0, 0.75
        g0 = {"coverage_from_stored_ids": {"all_gold_turns_covered_after_packing": 1,
                                           "questions_with_gold_turns_lost_in_packing": 1,
                                           "macro_turn_recall_after_packing": 0.75}}
        self.assertEqual(list(compare.g0_expectation_met(g0, Args)), ["questions_with_gold_turns_lost_in_packing"])
        base = [{"question_id": "a", "gold_turns_lost_in_packing": 1, "selected_records": 3, "context_tokens": 100},
                {"question_id": "b", "gold_turns_lost_in_packing": 0, "selected_records": 2, "context_tokens": 50}]
        new = [{"question_id": "a", "gold_turns_lost_in_packing": 0, "selected_records": 4, "context_tokens": 90},
               {"question_id": "b", "gold_turns_lost_in_packing": 1, "selected_records": 2, "context_tokens": 60}]
        delta = compare._deltas(base, new)
        self.assertEqual(delta["recovered_question_ids"], ["a"])
        self.assertEqual(delta["regressed_question_ids"], ["b"])
        self.assertEqual(delta["questions_with_same_admitted_count"], 1)
        self.assertEqual(delta["mean_context_tokens_delta"], 0.0)
        self.assertEqual(compare.join_failures({"questions": 0}, {"results_without_question": ["x"]}),
                         {"questions_joined": {"expected": "> 0", "actual": 0},
                          "results_without_question": {"expected": [], "actual": ["x"]}})
        self.assertEqual(compare.join_failures({"questions": 1}, {"results_without_question": []}), {})

    def test_results_must_bind_the_stored_records(self):
        q, records = fixture()
        packed = pack_context_v2(records, 8000, MODEL)
        stored = {key: packed[key] for key in ("selected_ids", "dropped_ids", "context_sha256")}
        with tempfile.TemporaryDirectory() as tmp:
            write_run(tmp, q, records, "run-q000")
            questions = cov.load_run_questions(tmp)[0]
            entry = questions[q["question_id"]]
            # A QA runner that rebinds the context to its own manifest still binds the same records.
            self.assertTrue(cov.result_binds_context(entry, bound(q, records, stored, manifest="b" * 64)))
            # A result from another retrieval run of the same question (other records) does not.
            other = bound(q, records[:3], stored)
            self.assertFalse(cov.result_binds_context(entry, other))
            g0, _ = compare.replay_g0(questions, {q["question_id"]: other}, [q["question_id"]], 8000, MODEL)
            self.assertEqual(g0["pack_mismatches"], [{"question_id": q["question_id"], "fields": ["context_binding"]}])
            with self.assertRaisesRegex(ValueError, "bind"):
                stages.classify_errors(questions, {q["question_id"]: {**other, "correct": False}})

    def test_policy_list_must_start_with_v2(self):
        with tempfile.TemporaryDirectory() as tmp:
            code = compare.main(["--runs-dir", tmp, "--results", tmp, "--budget", "10", "--reader-model", MODEL,
                                 "--policies", "v3_rank", "--output", tmp])
        self.assertEqual(code, 2)


if __name__ == "__main__":
    unittest.main()


def repeated_session_question(question_id="synthetic_rep"):
    """Two occurrences of one session id; the first has an exactly-empty turn and
    multibyte text before the labelled turn."""
    return {"question_id": question_id, "question_type": "multi-session",
            "haystack_session_ids": ["s1", "s1"],
            "haystack_dates": ["2023/05/20 (Sat) 10:00", "2023/05/21 (Sun) 10:00"],
            "haystack_sessions": [
                [{"role": "user", "content": "Zażółć gęślą jaźń 🙂"},
                 {"role": "assistant", "content": ""},
                 {"role": "user", "content": "Mój kot ma na imię Mila.", "has_answer": True}],
                [{"role": "user", "content": "Jak nazywa się mój kot?"},
                 {"role": "assistant", "content": "Mila.", "has_answer": True}]],
            "answer": "Mila"}


class OffsetRuleTests(unittest.TestCase):
    def test_empty_turn_multibyte_and_repeated_session(self):
        q = repeated_session_question()
        records = session_records(q, "occurrence-v1")
        first = records[0]
        self.assertEqual([ref["turn_index"] for ref in first["sources"]], [0, 2])
        self.assertEqual(first["sources"][0]["session_occurrence"], 0)
        by_id, original = cov.build_index(q)
        expected = cov.labelled_turns(q)
        self.assertEqual(expected, {("s1", 0, 2), ("s1", 1, 1)})
        # The rule's byte range must select exactly the labelled turn body of the ingested transcript.
        transcript = first["content"].encode()
        body = q["haystack_sessions"][0][2]["content"].encode()
        start = transcript.index(body)
        self.assertEqual(transcript[start:start + len(body)], body)
        exact = v2_record(f"{first['record_id']}:f0", body.decode(), "src", "2023-05-20", start, start + len(body))
        self.assertEqual(cov.covered_turns(exact, by_id, original, expected), {("s1", 0, 2)})
        short = v2_record(f"{first['record_id']}:f1", body[:-1].decode(), "src", "2023-05-20", start, start + len(body) - 1)
        self.assertEqual(cov.covered_turns(short, by_id, original, expected), set())
        second = records[1]
        whole = v2_record(second["record_id"], second["content"], "src2", "2023-05-21", None, None, None)
        self.assertEqual(cov.covered_turns(whole, by_id, original, expected), {("s1", 1, 1)})
        # Repeated session ids are only representable under occurrence-v1; the plain path fails closed,
        # and a fragment whose session record is unknown names the likely cause.
        with self.assertRaises(ValueError):
            cov.question_coverage(q, [exact], [exact["record_id"]], input_normalization=None)
        with self.assertRaisesRegex(ValueError, "normalization"):
            cov.covered_turns(v2_record("unknown:f0", "x", None, None, 0, 1), by_id, original, expected)

    def test_abstention_beats_lost_and_unlabelled_rows_are_errors(self):
        lost_abs = {"question_id": "q1_abs", "gold_turns": 1, "retrieval_covered": 1, "reader_covered": 0,
                    "gold_turns_lost_in_packing": 1}
        self.assertEqual(cov.error_class(lost_abs), "abstention")
        with self.assertRaises(ValueError):
            cov.error_class({"question_id": "q2", "gold_turns": 0, "retrieval_covered": 0, "reader_covered": 0,
                             "gold_turns_lost_in_packing": 0})


class CliTests(unittest.TestCase):
    def setUp(self):
        quiet = contextlib.redirect_stdout(io.StringIO())
        quiet.__enter__()
        self.addCleanup(quiet.__exit__, None, None, None)

    def _results(self, tmp, rows):
        path = Path(tmp) / "results.jsonl"
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
        return path

    def test_skipped_directories_are_named(self):
        q, records = fixture()
        with tempfile.TemporaryDirectory() as tmp:
            write_run(tmp, q, records, "run-q000")
            (Path(tmp) / "no-trace").mkdir()
            failed = write_run(tmp, *fixture("synthetic_q9"), "run-failed")
            (failed / "trace.jsonl").write_text(json.dumps({"question_id": "synthetic_q9", "status": "failed",
                                                             "failure_stage": "ingest"}) + "\n")
            (Path(tmp) / "stray.txt").write_text("not a directory")
            questions, skipped = cov.load_run_questions(tmp)
            self.assertEqual(list(questions), ["synthetic_q1"])
            self.assertEqual(skipped, [{"run_dir": "no-trace", "reason": "no trace.jsonl"},
                                       {"run_dir": "run-failed", "reason": "status 'failed'"}])

    def test_aggregate_result_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            results = self._results(tmp, [])
            digest = __import__("hashlib").sha256(results.read_bytes()).hexdigest()
            aggregate = Path(tmp) / "aggregate.json"
            aggregate.write_text(json.dumps({"sets": [{"provenance": {"results_path": "results.jsonl",
                                                                       "results_sha256": digest}}]}))
            self.assertEqual(cov.aggregate_result_paths(aggregate), [Path(tmp) / "results.jsonl"])
            aggregate.write_text(json.dumps({"sets": [{"provenance": {"results_path": "results.jsonl"}}]}))
            with self.assertRaisesRegex(ValueError, "results_sha256"):
                cov.aggregate_result_paths(aggregate)
            aggregate.write_text(json.dumps({"results_sha256": digest}))
            with self.assertRaisesRegex(ValueError, "sets"):
                cov.aggregate_result_paths(aggregate)
            aggregate.write_text(json.dumps({"sets": [{"provenance": {"results_path": "results.jsonl",
                                                                       "results_sha256": "0" * 64}}]}))
            with self.assertRaisesRegex(ValueError, "hash differs"):
                cov.aggregate_result_paths(aggregate)

    def test_compare_main_g0_failure_and_packing_errors(self):
        q, records = fixture()
        packed = pack_context_v2(records, 8000, MODEL)
        stored = {key: packed[key] for key in ("selected_ids", "dropped_ids", "context_sha256")}
        with tempfile.TemporaryDirectory() as tmp:
            write_run(tmp, q, records, "run-q000")
            out = Path(tmp) / "out"
            stale = self._results(tmp, [bound(q, records, {**stored, "context_token_budget": 4000})])
            code = compare.main(["--runs-dir", tmp, "--results", str(stale), "--budget", "8000",
                                 "--reader-model", MODEL, "--policies", "v2", "--output", str(out)])
            report = json.loads((out / "report.json").read_text())
            self.assertEqual(code, compare.EXIT_G0_FAILED)
            self.assertEqual(report["g0"]["pack_mismatches"], [{"question_id": "synthetic_q1",
                                                                "fields": ["context_token_budget"]}])
            self.assertEqual(report["g1"], {})
            self.assertEqual((out / "report.md").read_text(), "G0 failed; see report.json\n")
            good = self._results(tmp, [bound(q, records, stored)])
            argv = ["--runs-dir", tmp, "--results", str(good), "--budget", "8000", "--reader-model", MODEL,
                    "--policies", "v2,v3_rank", "--output", str(out)]
            self.assertEqual(compare.main(argv), 0)
            report = json.loads((out / "report.json").read_text())
            self.assertEqual(report["g1"]["v3_rank"]["delta_vs_v2"]["questions_compared"], 1)
            self.assertEqual(report["inputs"]["results"][0]["file"], "results.jsonl")
            by_type = report["g1"]["v2"]["by_type"]["multi-session"]
            self.assertEqual(by_type["mean_context_tokens"], report["g1"]["v2"]["summary"]["mean_context_tokens"])
            self.assertEqual(by_type["mean_context_tokens"], packed["context_tokens"])
            self.assertIn("### Mean context tokens, per question type", (out / "report.md").read_text())

            def failing(records, budget, reader_model):
                raise ValueError("synthetic packing failure")
            with unittest.mock.patch.dict(compare.POLICIES, {"v3_rank": failing}):
                self.assertEqual(compare.main(argv), compare.EXIT_PACKING_ERRORS)
            report = json.loads((out / "report.json").read_text())
            self.assertEqual(report["g1"]["v3_rank"]["packing_errors"],
                             [{"question_id": "synthetic_q1", "error": "synthetic packing failure"}])
            self.assertEqual(report["g1"]["v3_rank"]["delta_vs_v2"]["questions_not_packed"], ["synthetic_q1"])
            self.assertIn("| v3_rank | - | - | - | 0 / 0 | 0 | 1 |", (out / "report.md").read_text())

    def test_compare_main_fails_on_an_empty_or_partial_join(self):
        q, records = fixture()
        packed = pack_context_v2(records, 8000, MODEL)
        stored = {key: packed[key] for key in ("selected_ids", "dropped_ids", "context_sha256")}
        with tempfile.TemporaryDirectory() as tmp:
            out, empty = Path(tmp) / "out", Path(tmp) / "empty-runs"
            empty.mkdir()
            results = self._results(tmp, [bound(q, records, stored)])
            argv = ["--runs-dir", str(empty), "--results", str(results), "--budget", "8000",
                    "--reader-model", MODEL, "--policies", "v2", "--output", str(out)]
            self.assertEqual(compare.main(argv), compare.EXIT_G0_FAILED)
            report = json.loads((out / "report.json").read_text())
            self.assertEqual(sorted(report["g0_expectation_failures"]), ["questions_joined", "results_without_question"])
            self.assertEqual(report["g0_expectation_failures"]["results_without_question"]["actual"], ["synthetic_q1"])
            write_run(empty, q, records, "run-q000")
            results = self._results(tmp, [bound(q, records, stored), bound(question("ghost"), [], stored)])
            self.assertEqual(compare.main(argv), compare.EXIT_G0_FAILED)
            report = json.loads((out / "report.json").read_text())
            self.assertEqual(list(report["g0_expectation_failures"]), ["results_without_question"])
            self.assertEqual(report["g1"], {})

    def test_stage_table_main_exit_codes(self):
        q, records = fixture()
        row = bound(q, records, {"selected_ids": [records[0]["record_id"]]}, correct=False)
        with tempfile.TemporaryDirectory() as tmp:
            write_run(tmp, q, records, "run-q000")
            out = Path(tmp) / "out"
            results = self._results(tmp, [row, {**row, "question_id": "ghost"}])
            self.assertEqual(stages.main(["--runs-dir", tmp, "--results", str(results), "--output", str(out)]), 2)
            report = json.loads((out / "table.json").read_text())
            self.assertEqual(report["incorrect_without_context"], ["ghost"])
            self.assertEqual(report["table"]["total"]["lost_in_packing"], 1)
            results = self._results(tmp, [row])
            self.assertEqual(stages.main(["--runs-dir", tmp, "--results", str(results), "--output", str(out)]), 0)
