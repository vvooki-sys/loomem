//! The search request's `reference_time` reaches the planner with its
//! sub-second and leap-second state.
//!
//! The expected intervals are what the planner returned before it took
//! primitive values, when it received the parsed `DateTime<Utc>` itself:
//! `checked_sub_signed(Duration::days(n))`, then that UTC day (relative
//! windows) or the previous calendar month. A leap second carries into the
//! next second, as the pinned golden row `instant_minus_days
//! [59, 1000000000, 1] -> [-86340, 0]` records.

use super::*;
use crate::tests::make_test_app;
use loomem_core::search::QueryOperation;

fn prepared(query: &str, policy: OperationPolicy, reference: &str) -> PreparedOperation {
    let (_app, state) = make_test_app();
    let mut config = state.config.search.clone();
    config.operation.enabled = true;
    config.multi_query_enabled = false;
    config.rare_term_lane.enabled = false;
    config.rerank_enabled = false;
    let payload: SearchRequest = serde_json::from_value(serde_json::json!({
        "query": query, "operation_policy": policy, "reference_time": reference, "top_k": 10
    }))
    .unwrap();
    prepare(&config, &payload, 10, None).unwrap()
}

fn relative_window(query: &str, reference: &str) -> Option<(i64, i64)> {
    match prepared(query, OperationPolicy::E1C, reference)
        .plan
        .operation
    {
        QueryOperation::TemporalWindow { interval, .. } => Some(interval),
        _ => None,
    }
}

#[test]
fn relative_window_from_leap_second_reference_matches_previous_planner() {
    // One day before 2016-12-31T23:59:60Z is 2016-12-31, not 2016-12-30.
    for reference in ["2016-12-31T23:59:60Z", "2016-12-31T23:59:60.5Z"] {
        assert_eq!(
            relative_window("What happened 1 day ago?", reference),
            Some((1_483_142_400, 1_483_228_799)),
            "{reference}"
        );
        assert_eq!(
            relative_window("What happened 7 days ago?", reference),
            Some((1_482_624_000, 1_482_710_399)),
            "{reference}"
        );
    }
    // The second before the leap second still selects 2016-12-30.
    assert_eq!(
        relative_window("What happened 1 day ago?", "2016-12-31T23:59:59Z"),
        Some((1_483_056_000, 1_483_142_399))
    );
}

#[test]
fn relative_window_from_subsecond_and_ordinary_references() {
    for reference in ["2026-10-19T23:59:59.999999999Z", "2026-10-19T12:00:00Z"] {
        assert_eq!(
            relative_window("What happened 1 day ago?", reference),
            Some((1_792_281_600, 1_792_367_999)),
            "{reference}"
        );
    }
}

#[test]
fn last_month_window_from_leap_second_reference_matches_previous_planner() {
    for policy in [OperationPolicy::E2D, OperationPolicy::E2C] {
        let interval = prepared("what happened last month", policy, "2016-12-31T23:59:60Z")
            .plan
            .half_open_interval()
            .expect("calendar window");
        // 2016-11-01 .. 2016-12-01
        assert_eq!(
            (interval.start, interval.end),
            (1_477_958_400, 1_480_550_400)
        );
    }
}

// Caller-level pins for every read the request path makes of a client's
// `reference_time` and RFC 3339 date bounds. The expected values were
// produced by running these requests against the server while it still held
// the parsed `DateTime<Utc>` (chrono 0.4.45).

/// Client reference times: the leap second with and without a fraction, its
/// last nanosecond, a leap second written with an offset, the last nanosecond
/// of an ordinary day, an offset that moves the UTC day, an ordinary value,
/// and offsets that move the UTC year outside 1970..=9999.
const REFERENCES: &[&str] = &[
    "2016-12-31T23:59:60Z",
    "2016-12-31T23:59:60.5Z",
    "2016-12-31T23:59:60.999999999Z",
    "2017-01-01T01:59:60.25+02:00",
    "2026-10-19T23:59:59.999999999Z",
    "2026-10-19T00:30:00+02:00",
    "2026-10-19T12:00:00Z",
    "1970-01-01T00:00:00+00:01",
    "9999-12-31T23:30:00-00:30",
];

const ANCHORED_QUERIES: [&str; 8] = [
    "notes today",
    "notes yesterday",
    "notes last week",
    "notes last month",
    "notes past 3 days",
    "notes 2 weeks ago",
    "notatki 3 dni temu",
    "notes 5 marca",
];

/// `resolve_date` under E1-D for each reference (rows) and query (columns),
/// as returned by the filter that held the parsed `DateTime<Utc>`.
const ANCHORED_RANGES: &[[(i64, i64); 8]] = &[
    [
        (1483142400, 1483228799),
        (1483142400, 1483228799),
        (1482624000, 1483228799),
        (1480636800, 1483228799),
        (1482969600, 1483228799),
        (1482019200, 1482105599),
        (1482969600, 1483055999),
        (1457136000, 1457222399),
    ],
    [
        (1483142400, 1483228799),
        (1483142400, 1483228799),
        (1482624000, 1483228799),
        (1480636800, 1483228799),
        (1482969600, 1483228799),
        (1482019200, 1482105599),
        (1482969600, 1483055999),
        (1457136000, 1457222399),
    ],
    [
        (1483142400, 1483228799),
        (1483142400, 1483228799),
        (1482624000, 1483228799),
        (1480636800, 1483228799),
        (1482969600, 1483228799),
        (1482019200, 1482105599),
        (1482969600, 1483055999),
        (1457136000, 1457222399),
    ],
    [
        (1483142400, 1483228799),
        (1483142400, 1483228799),
        (1482624000, 1483228799),
        (1480636800, 1483228799),
        (1482969600, 1483228799),
        (1482019200, 1482105599),
        (1482969600, 1483055999),
        (1457136000, 1457222399),
    ],
    [
        (1792368000, 1792454399),
        (1792281600, 1792367999),
        (1791849599, 1792454399),
        (1789862399, 1792454399),
        (1792195199, 1792454399),
        (1791158400, 1791244799),
        (1792108800, 1792195199),
        (1772668800, 1772755199),
    ],
    [
        (1792281600, 1792367999),
        (1792195200, 1792281599),
        (1791757800, 1792362600),
        (1789770600, 1792362600),
        (1792103400, 1792362600),
        (1791072000, 1791158399),
        (1792022400, 1792108799),
        (1772668800, 1772755199),
    ],
    [
        (1792368000, 1792454399),
        (1792281600, 1792367999),
        (1791806400, 1792411200),
        (1789819200, 1792411200),
        (1792152000, 1792411200),
        (1791158400, 1791244799),
        (1792108800, 1792195199),
        (1772668800, 1772755199),
    ],
    [
        (-86400, -1),
        (-172800, -86401),
        (-604860, -60),
        (-2592060, -60),
        (-259260, -60),
        (-1296000, -1209601),
        (-345600, -259201),
        (-26092800, -26006401),
    ],
    [
        (253402300800, 253402387199),
        (253402214400, 253402300799),
        (253401696000, 253402300800),
        (253399708800, 253402300800),
        (253402041600, 253402300800),
        (253401091200, 253401177599),
        (253402041600, 253402127999),
        (253407830400, 253407916799),
    ],
];

/// Per reference: the E6 cache identity's `Debug` text, the E2-D cache
/// identity's serialised `anchor`, the E6 reference sent to the model, and
/// the evaluation evidence's microsecond form.
const REFERENCE_TEXTS: &[(&str, Option<&str>, &str, &str)] = &[
    (
        "Some(2016-12-31T23:59:60Z)",
        Some("2016-12-31T23:59:60Z"),
        "2016-12-31T23:59:60+00:00",
        "2016-12-31T23:59:60.000000Z",
    ),
    (
        "Some(2016-12-31T23:59:60.500Z)",
        Some("2016-12-31T23:59:60.500Z"),
        "2016-12-31T23:59:60.500+00:00",
        "2016-12-31T23:59:60.500000Z",
    ),
    (
        "Some(2016-12-31T23:59:60.999999999Z)",
        Some("2016-12-31T23:59:60.999999999Z"),
        "2016-12-31T23:59:60.999999999+00:00",
        "2016-12-31T23:59:60.999999Z",
    ),
    (
        "Some(2016-12-31T23:59:60.250Z)",
        Some("2016-12-31T23:59:60.250Z"),
        "2016-12-31T23:59:60.250+00:00",
        "2016-12-31T23:59:60.250000Z",
    ),
    (
        "Some(2026-10-19T23:59:59.999999999Z)",
        Some("2026-10-19T23:59:59.999999999Z"),
        "2026-10-19T23:59:59.999999999+00:00",
        "2026-10-19T23:59:59.999999Z",
    ),
    (
        "Some(2026-10-18T22:30:00Z)",
        Some("2026-10-18T22:30:00Z"),
        "2026-10-18T22:30:00+00:00",
        "2026-10-18T22:30:00.000000Z",
    ),
    (
        "Some(2026-10-19T12:00:00Z)",
        Some("2026-10-19T12:00:00Z"),
        "2026-10-19T12:00:00+00:00",
        "2026-10-19T12:00:00.000000Z",
    ),
    (
        "Some(1969-12-31T23:59:00Z)",
        None,
        "1969-12-31T23:59:00+00:00",
        "1969-12-31T23:59:00.000000Z",
    ),
    (
        "Some(+10000-01-01T00:00:00Z)",
        None,
        "+10000-01-01T00:00:00+00:00",
        "+10000-01-01T00:00:00.000000Z",
    ),
];

/// Per reference: the E2-D explicit range with it as `date_from` alone and
/// as `date_to` alone (`None` where the request is refused).
type Bounds = Option<(i64, i64)>;

const EXPLICIT_RANGES: &[(Bounds, Bounds)] = &[
    (Some((1483228799, 253402300799)), Some((0, 1483228799))),
    (Some((1483228799, 253402300799)), Some((0, 1483228799))),
    (Some((1483228799, 253402300799)), Some((0, 1483228799))),
    (Some((1483228799, 253402300799)), Some((0, 1483228799))),
    (Some((1792454399, 253402300799)), Some((0, 1792454399))),
    (Some((1792362600, 253402300799)), Some((0, 1792362600))),
    (Some((1792411200, 253402300799)), Some((0, 1792411200))),
    (None, None),
    (None, None),
];

fn operation_config() -> SearchConfig {
    let (_app, state) = make_test_app();
    let mut config = state.config.search.clone();
    config.operation.enabled = true;
    config.multi_query_enabled = false;
    config.rare_term_lane.enabled = false;
    config.rerank_enabled = false;
    config
}

fn request(fields: serde_json::Value) -> SearchRequest {
    serde_json::from_value(fields).unwrap()
}

/// The reference text the E6 lane sends to the model.
fn model_reference(prepared: &PreparedOperation) -> Option<String> {
    prepared.reference_time.map(|time| time.to_rfc3339())
}

/// The reference text the evaluation evidence records.
fn evidence_reference(prepared: &PreparedOperation) -> Option<String> {
    prepared
        .reference_time
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Micros, true))
}

#[test]
fn anchored_date_filters_match_previous_filter() {
    let config = operation_config();
    assert_eq!(REFERENCES.len(), ANCHORED_RANGES.len());
    for (reference, ranges) in REFERENCES.iter().zip(ANCHORED_RANGES) {
        for (query, &(start, end)) in ANCHORED_QUERIES.iter().zip(ranges) {
            let payload = request(serde_json::json!({
                "query": query, "operation_policy": OperationPolicy::E1D,
                "reference_time": reference, "top_k": 10
            }));
            let prepared = prepare(&config, &payload, 10, None).unwrap();
            let date = resolve_date(&payload, &prepared);
            assert_eq!(
                date.filter,
                Some(DateFilter::Range(start, end)),
                "{reference} {query}"
            );
            assert!(date.anchored, "{reference} {query}");
            assert_eq!(
                Some(date.query.as_str()),
                query.split(' ').next(),
                "{reference} {query}"
            );
        }
    }
}

#[test]
fn reference_texts_match_previous_formats() {
    let config = operation_config();
    assert_eq!(REFERENCES.len(), REFERENCE_TEXTS.len());
    for (reference, &(debug, anchor, model, evidence)) in REFERENCES.iter().zip(REFERENCE_TEXTS) {
        let prepare_with = |policy: OperationPolicy| {
            let payload = request(serde_json::json!({
                "query": "what happened last month", "operation_policy": policy,
                "reference_time": reference, "top_k": 10
            }));
            let prepared = prepare(&config, &payload, 10, None).unwrap();
            let date = resolve_date(&payload, &prepared);
            (prepared.cache_identity(&date), prepared)
        };
        let (e6_identity, e6) = prepare_with(OperationPolicy::E6);
        assert_eq!(
            e6_identity,
            Some(format!("e6-semantic-evidence-v2-temporal-veto-v1|{debug}")),
            "{reference}"
        );
        assert_eq!(model_reference(&e6).as_deref(), Some(model), "{reference}");
        assert_eq!(
            evidence_reference(&e6).as_deref(),
            Some(evidence),
            "{reference}"
        );
        let (e2_identity, _) = prepare_with(OperationPolicy::E2D);
        let identity: serde_json::Value = serde_json::from_str(&e2_identity.unwrap()).unwrap();
        assert_eq!(
            identity["anchor"],
            anchor.map_or(serde_json::Value::Null, serde_json::Value::from),
            "{reference}"
        );
    }
}

#[test]
fn explicit_rfc3339_bounds_match_previous_parse() {
    let config = operation_config();
    assert_eq!(REFERENCES.len(), EXPLICIT_RANGES.len());
    for (reference, &(as_from, as_to)) in REFERENCES.iter().zip(EXPLICIT_RANGES) {
        let range = |from: Option<&str>, to: Option<&str>| {
            let payload = request(serde_json::json!({
                "query": "notes", "operation_policy": OperationPolicy::E2D,
                "date_from": from, "date_to": to, "top_k": 10
            }));
            prepare(&config, &payload, 10, None).ok().map(|prepared| {
                match prepared.explicit_range {
                    Some(DateFilter::Range(start, end)) => (start, end),
                    other => panic!("{reference}: {other:?}"),
                }
            })
        };
        assert_eq!(range(Some(reference), None), as_from, "{reference}");
        assert_eq!(range(None, Some(reference)), as_to, "{reference}");
    }
}
