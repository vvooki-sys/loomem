"""Evidence contract v3: admitted v2 records grouped by source on the reader wire.

Opt-in experiment. The frozen v1 `qa_context` and v2 `qa_context_v2` modules,
their hashes and signatures stay untouched; this module only changes how the
records that v2 would admit are RENDERED and ORDERED for the reader. Input is
a list of v2 records (validated by `qa_context_v2.validate_records_v2`, never
re-implemented here). Admission keeps v2 semantics: engine rank order,
first-fit, every candidate counted as the FULL serialized, HTML-escaped array
(BPE counts are not additive), an oversized record is skipped and later
smaller records may still fit, each dropped record is measured alone.

Wire shape (W1): a compact JSON array of groups, one per
`(source_id, conversation_date)`; a record whose source_id is null is its own
singleton group. Each group carries source_id and conversation_date ONCE and a
`records` list of RECORD_FIELDS_V3 objects, so byte_start/byte_end never reach
the reader and source_id/conversation_date are not repeated per record. Null
author/event_date/event_date_provenance are still written literally, as in v2.

Ordering (W2): `order="rank"` keeps groups in first-admission order with
records in rank order; `order="chronological"` puts dated groups first by
ascending conversation_date (stable), undated groups last in rank order, and
sorts records inside a group by byte_start (null offsets after the located
ones). Admission is computed on the rank rendering for BOTH orders, so the two
orders always admit the identical id set; the order is applied afterwards. A
chronological re-rendering can shift BPE boundaries by a token or two; if it
exceeds the budget, `pack_context_v3` raises ValueError instead of dropping
anything silently.

A changed serialization is a new evaluation protocol: v3 reader accuracy is not
comparable with v2 results without a control arm run under the same budget.
"""
import hashlib

from qa_context import count_text, render_evidence, serialize_evidence, tokenizer_identity
from qa_context_v2 import validate_records_v2

POLICY = "grouped_by_source_first_fit_v1"
ORDERS = ("rank", "chronological")
GROUP_FIELDS_V3 = ("source_id", "conversation_date", "records")
RECORD_FIELDS_V3 = ("record_id", "author", "content", "event_date", "event_date_provenance")


def _group_key(record):
    """Grouping identity; None means the record never shares a group."""
    if record["source_id"] is None:
        return None
    return (record["source_id"], record["conversation_date"])


def _open_group(record):
    return {"source_id": record["source_id"], "conversation_date": record["conversation_date"],
            "records": [record]}


def _with_record(groups, record):
    """New group list with `record` added to its group, or a new group opened last; never mutates."""
    key = _group_key(record)
    if key is not None:
        for index, group in enumerate(groups):
            if (group["source_id"], group["conversation_date"]) == key:
                extended = list(groups)
                extended[index] = dict(group, records=group["records"] + [record])
                return extended
    return groups + [_open_group(record)]


def group_records_v3(records):
    """Group already-validated v2 records in rank order (W1).

    Group order is the rank of each group's first record; records inside a
    group keep rank order. The returned groups have exactly GROUP_FIELDS_V3,
    but `records` holds the full v2 records so that `order_groups_v3` can read
    byte_start; `serialize_evidence_v3` projects them to RECORD_FIELDS_V3.
    """
    groups = []
    for record in records:
        groups = _with_record(groups, record)
    return groups


def _by_offset(records):
    located = sorted((r for r in records if r["byte_start"] is not None), key=lambda r: r["byte_start"])
    return located + [r for r in records if r["byte_start"] is None]


def order_groups_v3(groups, order):
    """Apply a wire order (W2) to grouped records; "rank" returns the groups unchanged."""
    if order not in ORDERS:
        raise ValueError(f"order must be one of {ORDERS}")
    if order == "rank":
        return list(groups)
    dated = sorted((g for g in groups if g["conversation_date"] is not None),
                   key=lambda g: g["conversation_date"])
    undated = [g for g in groups if g["conversation_date"] is None]
    return [dict(group, records=_by_offset(group["records"])) for group in dated + undated]


def _project_group(group):
    return {"source_id": group["source_id"], "conversation_date": group["conversation_date"],
            "records": [{field: record[field] for field in RECORD_FIELDS_V3} for record in group["records"]]}


def serialize_evidence_v3(groups):
    """Compact JSON array of groups (same json.dumps arguments as v1), records projected to RECORD_FIELDS_V3."""
    return serialize_evidence([_project_group(group) for group in groups])


def render_evidence_v3(context):
    """Same reader wire escaping as v1/v2 (html.escape, quote=False)."""
    return render_evidence(context)


def _rendered_tokens(groups, reader_model):
    return count_text(render_evidence_v3(serialize_evidence_v3(groups)), reader_model)


def _record_ids(group):
    return [record["record_id"] for record in group["records"]]


def _group_summary(groups):
    """Wire-order group listing for the result: ids only, no content."""
    return [{"source_id": g["source_id"], "conversation_date": g["conversation_date"],
             "record_ids": _record_ids(g)} for g in groups]


def _admit(records, token_budget, reader_model):
    """First-fit admission on the rank rendering; returns groups, their tokens and the id accounting."""
    groups = []
    admission_tokens = _rendered_tokens(groups, reader_model)
    if admission_tokens > token_budget:
        raise ValueError("Budget cannot fit the empty serialized evidence array")
    selected, dropped, dropped_tokens = [], [], {}
    for record in records:
        candidate = _with_record(groups, record)
        tokens = _rendered_tokens(candidate, reader_model)
        if tokens <= token_budget:
            groups, admission_tokens = candidate, tokens
            selected.append(record["record_id"])
        else:
            dropped.append(record["record_id"])
            dropped_tokens[record["record_id"]] = _rendered_tokens([_open_group(record)], reader_model)
    return groups, admission_tokens, selected, dropped, dropped_tokens


def pack_context_v3(records, token_budget, reader_model, order="rank"):
    """Rank-stable first-fit admission of v2 records, rendered as grouped v3 evidence.

    Admission iterates the validated records in input order and counts each
    candidate as the FULL rank-ordered rendering, so `selected_ids` and
    `dropped_ids` do not depend on `order` and compare 1:1 with v2. The
    chosen order is applied after admission; `context_tokens` counts the final
    rendering and `admission_context_tokens` the rank rendering (equal when
    order is "rank"). If the chronological rendering exceeds `token_budget`,
    ValueError is raised rather than dropping a record silently.
    """
    if type(token_budget) is not int or token_budget <= 0:
        raise ValueError("Context token budget must be a positive integer")
    if order not in ORDERS:
        raise ValueError(f"order must be one of {ORDERS}")
    groups, admission_tokens, selected, dropped, dropped_tokens = _admit(
        validate_records_v2(records), token_budget, reader_model)
    ordered = order_groups_v3(groups, order)
    context = serialize_evidence_v3(ordered)
    rendered = render_evidence_v3(context)
    context_tokens = count_text(rendered, reader_model)
    if context_tokens > token_budget:
        raise ValueError("Chronological rendering exceeded the budget after admission")
    return {"schema_version": 1, "packing_policy": POLICY, "evidence_schema": 3, "order": order,
            "context": context, "context_tokens": context_tokens,
            "admission_context_tokens": admission_tokens,
            "context_sha256": hashlib.sha256(context.encode("utf-8")).hexdigest(),
            "rendered_context_sha256": hashlib.sha256(rendered.encode("utf-8")).hexdigest(),
            "serialization": "compact_json_then_html_escape_quote_false",
            "context_token_budget": token_budget, "budget_scope": "rendered_evidence_only",
            "selected_ids": selected,
            "rendered_ids": [identity for group in ordered for identity in _record_ids(group)],
            "groups": _group_summary(ordered),
            "dropped_ids": dropped, "dropped_record_tokens": dropped_tokens,
            "empty": not selected, "tokenizer": tokenizer_identity(reader_model)}
