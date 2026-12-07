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
