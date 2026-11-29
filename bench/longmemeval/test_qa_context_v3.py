import copy
import hashlib
import json
import unittest
from unittest import mock

import qa_context_v3
from qa_context import count_text
from qa_context_v2 import pack_context_v2, validate_records_v2
from qa_context_v3 import (GROUP_FIELDS_V3, ORDERS, POLICY, RECORD_FIELDS_V3, group_records_v3,
                           order_groups_v3, pack_context_v3, render_evidence_v3, serialize_evidence_v3)

MODEL = "gpt-4.1-2025-04-14"


def _tokenizer_problem():
    try:
        import tiktoken
        tiktoken.encoding_for_model(MODEL)
    except Exception as error:  # ImportError, or the o200k cache missing offline
        return f"tiktoken / cached encoding for {MODEL} unavailable: {error}"
    return None


TOKENIZER_PROBLEM = _tokenizer_problem()


def record(record_id, content, source_id=None, conversation_date=None, byte_start=None,
           author="user", event_date=None, provenance=None):
    """Synthetic v2 record; byte_end follows byte_start so the range is always valid."""
    return {"record_id": record_id, "content": content, "author": author,
            "conversation_date": conversation_date, "event_date": event_date,
            "event_date_provenance": provenance, "source_id": source_id,
            "byte_start": byte_start, "byte_end": None if byte_start is None else byte_start + len(content)}


def rendered_tokens(records):
    return count_text(render_evidence_v3(serialize_evidence_v3(group_records_v3(records))), MODEL)


def two_source_records():
    return [record("a1", "Cena wzrosła do 120 zł.", "s-a", "2026-05-03", 40),
            record("b1", "Spotkanie przeniesione na 9:15.", "s-b", "2026-05-01", 10),
            record("a2", "Dostawa w czwartek.", "s-a", "2026-05-03", 5),
            record("b2", "Faktura zapłacona.", "s-b", "2026-05-01", 90)]


@unittest.skipIf(TOKENIZER_PROBLEM, TOKENIZER_PROBLEM)
class AdmissionTests(unittest.TestCase):
    def test_exact_budget_boundary(self):
        records = two_source_records()
        loose = pack_context_v3(records, 10_000, MODEL)
        self.assertEqual(loose["selected_ids"], ["a1", "b1", "a2", "b2"])
        exact = pack_context_v3(records, loose["context_tokens"], MODEL)
        self.assertEqual(exact["selected_ids"], loose["selected_ids"])
        self.assertEqual(exact["context_tokens"], exact["context_token_budget"])
        one_less = pack_context_v3(records, loose["context_tokens"] - 1, MODEL)
        self.assertEqual(one_less["selected_ids"], ["a1", "b1", "a2"])
        self.assertEqual(one_less["dropped_ids"], ["b2"])
        self.assertEqual(one_less["context_tokens"], rendered_tokens(records[:3]))

    def test_oversized_record_is_skipped_and_later_records_still_fit(self):
        records = [record("large", " correction 12345" * 1000, "s-x", "2026-05-01", 0),
                   record("second", "whole correction", "s-x", "2026-05-01", 10),
                   record("third", "another whole correction")]
        budget = rendered_tokens(records[1:])
        packed = pack_context_v3(records, budget, MODEL)
        self.assertEqual(packed["selected_ids"], ["second", "third"])
        self.assertEqual(packed["dropped_ids"], ["large"])
        self.assertEqual(packed["context"], serialize_evidence_v3(group_records_v3(validate_records_v2(records[1:]))))
        alone = rendered_tokens(records[:1])
        self.assertGreater(alone, budget)
        self.assertEqual(packed["dropped_record_tokens"], {"large": alone})
        self.assertFalse(packed["empty"])

    def test_nothing_fits_is_explicit_and_input_is_not_mutated(self):
        records = two_source_records()
        original = copy.deepcopy(records)
        packed = pack_context_v3(records, 16, MODEL)
        self.assertEqual(packed["context"], "[]")
        self.assertTrue(packed["empty"])
        self.assertEqual(packed["dropped_ids"], ["a1", "b1", "a2", "b2"])
        self.assertEqual(packed["groups"], [])
        self.assertEqual(packed["rendered_ids"], [])
        self.assertEqual(records, original)


class GroupingTests(unittest.TestCase):
    def test_group_order_follows_first_record_and_members_keep_rank(self):
        groups = group_records_v3(validate_records_v2([
            record("r1", "x", "A", "2026-05-01", 30), record("r2", "y", "B", "2026-05-01", 1),
            record("r3", "z", "A", "2026-05-01", 2)]))
        self.assertEqual([(g["source_id"], [r["record_id"] for r in g["records"]]) for g in groups],
                         [("A", ["r1", "r3"]), ("B", ["r2"])])
        self.assertTrue(all(list(g) == list(GROUP_FIELDS_V3) for g in groups))

    def test_null_source_records_are_singletons(self):
        groups = group_records_v3(validate_records_v2([
            record("n1", "x", None, "2026-05-01"), record("n2", "y", None, "2026-05-01"),
            record("n3", "z", None, None)]))
        self.assertEqual([g["source_id"] for g in groups], [None, None, None])
        self.assertEqual([[r["record_id"] for r in g["records"]] for g in groups], [["n1"], ["n2"], ["n3"]])

    def test_same_source_different_conversation_date_splits_groups(self):
        groups = group_records_v3(validate_records_v2([
            record("d1", "x", "A", "2026-05-01"), record("d2", "y", "A", "2026-05-02"),
            record("d3", "z", "A", None), record("d4", "w", "A", "2026-05-01")]))
        self.assertEqual([(g["source_id"], g["conversation_date"], [r["record_id"] for r in g["records"]])
                          for g in groups],
                         [("A", "2026-05-01", ["d1", "d4"]), ("A", "2026-05-02", ["d2"]), ("A", None, ["d3"])])

    def test_rank_order_returns_equal_groups_and_invalid_order_raises(self):
        groups = group_records_v3(validate_records_v2(two_source_records()))
        self.assertEqual(order_groups_v3(groups, "rank"), groups)
        with self.assertRaises(ValueError):
            order_groups_v3(groups, "chrono")
        self.assertEqual(ORDERS, ("rank", "chronological"))


@unittest.skipIf(TOKENIZER_PROBLEM, TOKENIZER_PROBLEM)
class OrderTests(unittest.TestCase):
    def mixed_records(self):
        return [record("r1", "late in S1", "S1", "2026-05-03", 50),
                record("r2", "only S2", "S2", "2026-05-01", 10),
                record("r3", "early in S1", "S1", "2026-05-03", 20),
                record("r4", "no source, dated", None, "2026-05-02"),
                record("big", " far too large" * 1500, "S9", "2026-01-01", 0),
                record("r5", "S1 without offset", "S1", "2026-05-03", None),
                record("r6", "undated S3", "S3", None, 3),
                record("r8", "undated S4", "S4", None, 1)]

    def test_order_switch_keeps_admission_and_changes_wire_order(self):
        records = self.mixed_records()
        small = [r for r in records if r["record_id"] != "big"]
        rank_groups = group_records_v3(validate_records_v2(small))
        chronological_groups = order_groups_v3(rank_groups, "chronological")
        rank_tokens = count_text(render_evidence_v3(serialize_evidence_v3(rank_groups)), MODEL)
        chronological_tokens = count_text(render_evidence_v3(serialize_evidence_v3(chronological_groups)), MODEL)
        budget = max(rank_tokens, chronological_tokens)
        by_rank = pack_context_v3(records, budget, MODEL, order="rank")
        by_date = pack_context_v3(records, budget, MODEL, order="chronological")
        self.assertEqual(by_rank["selected_ids"], ["r1", "r2", "r3", "r4", "r5", "r6", "r8"])
        self.assertEqual(by_date["selected_ids"], by_rank["selected_ids"])
        self.assertEqual(by_date["dropped_ids"], by_rank["dropped_ids"])
        self.assertEqual(by_date["dropped_ids"], ["big"])
        self.assertEqual(by_date["dropped_record_tokens"], by_rank["dropped_record_tokens"])
        self.assertEqual(by_rank["rendered_ids"], ["r1", "r3", "r5", "r2", "r4", "r6", "r8"])
        self.assertEqual(by_date["rendered_ids"], ["r2", "r4", "r3", "r1", "r5", "r6", "r8"])
        self.assertNotEqual(by_rank["rendered_ids"], by_date["rendered_ids"])
        self.assertEqual([(g["source_id"], g["conversation_date"], g["record_ids"]) for g in by_date["groups"]],
                         [("S2", "2026-05-01", ["r2"]), (None, "2026-05-02", ["r4"]),
                          ("S1", "2026-05-03", ["r3", "r1", "r5"]), ("S3", None, ["r6"]), ("S4", None, ["r8"])])
        self.assertEqual(by_rank["order"], "rank")
        self.assertEqual(by_date["order"], "chronological")
        self.assertEqual(by_rank["admission_context_tokens"], by_rank["context_tokens"])
        self.assertEqual(by_date["admission_context_tokens"], by_rank["context_tokens"])
        self.assertEqual(by_date["context_tokens"], chronological_tokens)
        self.assertEqual(json.loads(by_date["context"]), json.loads(serialize_evidence_v3(chronological_groups)))
        self.assertNotEqual(by_date["context_sha256"], by_rank["context_sha256"])

    def test_chronological_rendering_over_budget_raises_instead_of_dropping(self):
        records = two_source_records()
        budget = pack_context_v3(records, 10_000, MODEL)["context_tokens"]
        chronological = render_evidence_v3(serialize_evidence_v3(
            order_groups_v3(group_records_v3(validate_records_v2(records)), "chronological")))
        real = count_text

        def inflated(text, reader_model):
            return budget + 1 if text == chronological else real(text, reader_model)

        with mock.patch.object(qa_context_v3, "count_text", inflated):
            self.assertEqual(pack_context_v3(records, budget, MODEL, order="rank")["selected_ids"],
                             ["a1", "b1", "a2", "b2"])
            with self.assertRaisesRegex(ValueError, "Chronological rendering exceeded the budget after admission"):
                pack_context_v3(records, budget, MODEL, order="chronological")


@unittest.skipIf(TOKENIZER_PROBLEM, TOKENIZER_PROBLEM)
class WireShapeTests(unittest.TestCase):
    def test_null_metadata_literal_and_offsets_absent_from_records(self):
        records = [record("a", "x", "s-a", "2026-05-01", 12, author=None),
                   record("b", "y", "s-a", "2026-05-01", 3, event_date="2026-04-30", provenance="resolved")]
        packed = pack_context_v3(records, 1000, MODEL)
        groups = json.loads(packed["context"])
        self.assertEqual(len(groups), 1)
        self.assertEqual(list(groups[0]), list(GROUP_FIELDS_V3))
        for wire_record in groups[0]["records"]:
            self.assertEqual(list(wire_record), list(RECORD_FIELDS_V3))
        self.assertEqual(groups[0]["records"][0]["author"], None)
        self.assertIn('"event_date":null', packed["context"])
        self.assertIn('"author":null', packed["context"])
        self.assertEqual(groups[0]["records"][1]["event_date"], "2026-04-30")
        for absent in ("byte_start", "byte_end"):
            self.assertNotIn(absent, packed["context"])
        self.assertEqual(packed["context"].count('"source_id"'), 1)
        self.assertEqual(packed["context"].count('"conversation_date"'), 1)

    def test_html_escaping_and_hashes(self):
        content = 'Reader sees <EVIDENCE>&amp;</EVIDENCE> & "quotes" żółć 🦊'
        packed = pack_context_v3([record("h", content, "<s&>", "2026-05-01", 0)], 1000, MODEL)
        rendered = render_evidence_v3(packed["context"])
        self.assertIn("&lt;EVIDENCE&gt;&amp;amp;&lt;/EVIDENCE&gt; &amp; \\\"quotes\\\"", rendered)
        self.assertIn('"source_id":"&lt;s&amp;&gt;"', rendered)
        self.assertEqual(json.loads(packed["context"])[0]["records"][0]["content"], content)
        self.assertEqual(packed["context_sha256"], hashlib.sha256(packed["context"].encode("utf-8")).hexdigest())
        self.assertEqual(packed["rendered_context_sha256"], hashlib.sha256(rendered.encode("utf-8")).hexdigest())
        self.assertEqual(packed["context_tokens"], count_text(rendered, MODEL))
        self.assertEqual(packed["serialization"], "compact_json_then_html_escape_quote_false")
        self.assertEqual(packed["budget_scope"], "rendered_evidence_only")

    def test_deterministic_hashes_and_token_savings_over_v2(self):
        records = two_source_records()
        first = pack_context_v3(records, 10_000, MODEL)
        second = pack_context_v3(copy.deepcopy(records), 10_000, MODEL)
        self.assertEqual(first["context_sha256"], second["context_sha256"])
        self.assertEqual(first["rendered_context_sha256"], second["rendered_context_sha256"])
        v2 = pack_context_v2(records, 10_000, MODEL)
        self.assertEqual(first["selected_ids"], v2["selected_ids"])
        self.assertLess(first["context_tokens"], v2["context_tokens"])
        self.assertLess(count_text(render_evidence_v3(first["context"]), MODEL), v2["context_tokens"])

    def test_output_keys_and_metadata(self):
        packed = pack_context_v3([], 100, MODEL)
        v2 = pack_context_v2([], 100, MODEL)
        self.assertEqual(set(packed) - set(v2), {"order", "admission_context_tokens", "rendered_ids", "groups"})
        self.assertEqual(set(v2) - set(packed), set())
        self.assertEqual(packed["packing_policy"], POLICY)
        self.assertEqual(packed["evidence_schema"], 3)
        self.assertEqual(packed["schema_version"], 1)
        self.assertEqual(packed["tokenizer"], v2["tokenizer"])
        self.assertEqual(packed["context"], "[]")
        self.assertTrue(packed["empty"])


@unittest.skipIf(TOKENIZER_PROBLEM, TOKENIZER_PROBLEM)
class RejectionTests(unittest.TestCase):
    def test_invalid_order_rejected(self):
        for order in ("chrono", "", None, "RANK"):
            with self.subTest(order=order), self.assertRaises(ValueError):
                pack_context_v3(two_source_records(), 1000, MODEL, order=order)

    def test_non_v2_records_rejected(self):
        missing = record("a", "x", "s", "2026-05-01", 1)
        del missing["byte_end"]
        v1_shape = {"record_id": "a", "content": "x"}
        extra = dict(record("a", "x"), answer="leak")
        for records in ([missing], [v1_shape], [extra], [record("a", "x"), record("a", "y")], "not a list"):
            with self.subTest(records=records), self.assertRaises(ValueError):
                pack_context_v3(records, 1000, MODEL)

    def test_budget_validation(self):
        # "[]" costs one token with this tokenizer, so no positive budget fails the
        # empty-array guard; non-positive and non-int budgets are rejected as in v2.
        for budget in (0, -1, True, 10.5, "100"):
            with self.subTest(budget=budget), self.assertRaises(ValueError):
                pack_context_v3([], budget, MODEL)
        with self.assertRaises(ValueError):
            pack_context_v3([], 100, "gpt-4o")


if __name__ == "__main__":
    unittest.main()


@unittest.skipIf(TOKENIZER_PROBLEM, TOKENIZER_PROBLEM)
class CriticFollowUpTests(unittest.TestCase):
    def test_tight_budget_admits_a_record_v2_drops(self):
        """W1 claim: at the budget where v2 drops the last record, v3 still admits it."""
        records = two_source_records()
        v2_full = pack_context_v2(records, 10_000, MODEL)
        v2_tight = pack_context_v2(records, v2_full["context_tokens"] - 1, MODEL)
        self.assertEqual(v2_tight["dropped_ids"], ["b2"])
        v3_tight = pack_context_v3(records, v2_full["context_tokens"] - 1, MODEL)
        self.assertEqual(v3_tight["selected_ids"], ["a1", "b1", "a2", "b2"])
        self.assertEqual(v3_tight["dropped_ids"], [])

    def test_equal_conversation_date_ties_keep_rank_order(self):
        records = [record("x1", "one", "s-x", "2026-01-02", 0), record("y1", "two", "s-y", "2026-01-02", 0),
                   record("z1", "three", "s-z", "2026-01-01", 0)]
        packed = pack_context_v3(records, 10_000, MODEL, order="chronological")
        self.assertEqual([group["source_id"] for group in packed["groups"]], ["s-z", "s-x", "s-y"])

    def test_dropped_record_is_costed_alone_as_a_singleton_group(self):
        records = [record("a1", "short", "s-a", "2026-05-03", 0),
                   record("a2", "much longer text that would join the existing group " * 5, "s-a", "2026-05-03", 10)]
        alone = count_text(render_evidence_v3(serialize_evidence_v3(group_records_v3(records[1:]))), MODEL)
        packed = pack_context_v3(records, rendered_tokens(records[:1]), MODEL)
        self.assertEqual(packed["dropped_ids"], ["a2"])
        self.assertEqual(packed["dropped_record_tokens"], {"a2": alone})
        self.assertEqual(len(packed["groups"]), 1)
