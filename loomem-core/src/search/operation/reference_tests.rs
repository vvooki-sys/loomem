//! Reference times keep their sub-second and leap-second state.
//!
//! Every expected interval below is what the implementation before
//! `timefmt` returned for the same reference: `reference.checked_sub_signed(
//! Duration::days(n))`, then that UTC day from 00:00:00 to 23:59:59 (relative
//! windows), or the previous calendar month (last month), computed with the
//! date library of that implementation from the RFC 3339 strings in the
//! comments. The leap-second carry is also the pinned golden row
//! `instant_minus_days [59, 1000000000, 1] -> [-86340, 0]`.

use super::*;

/// 2016-12-31T23:59:60Z
const LEAP: UnixInstant = (1_483_228_799, 1_000_000_000);

fn window(query: &str, reference: UnixInstant, policy: OperationPolicy) -> Option<(i64, i64)> {
    match plan(query, Some(reference), policy).operation {
        QueryOperation::TemporalWindow { interval, .. } => Some(interval),
        _ => None,
    }
}

#[test]
fn relative_window_keeps_leap_and_subsecond_reference_state() {
    let cases = [
        // Leap second: one day back lands on 2016-12-31, not 2016-12-30.
        (
            "What happened 1 day ago?",
            LEAP,
            (1_483_142_400, 1_483_228_799),
        ),
        (
            "What happened 7 days ago?",
            LEAP,
            (1_482_624_000, 1_482_710_399),
        ),
        (
            "Co się stało 30 dni temu?",
            LEAP,
            (1_480_636_800, 1_480_723_199),
        ),
        // 2016-12-31T23:59:60.5Z
        (
            "What happened 1 day ago?",
            (1_483_228_799, 1_500_000_000),
            (1_483_142_400, 1_483_228_799),
        ),
        // 2016-12-31T23:59:59Z, the second before the leap second.
        (
            "What happened 1 day ago?",
            (1_483_228_799, 0),
            (1_483_056_000, 1_483_142_399),
        ),
        // 2026-10-19T23:59:59.999999999Z: the fraction does not move the day.
        (
            "What happened 1 day ago?",
            (1_792_454_399, 999_999_999),
            (1_792_281_600, 1_792_367_999),
        ),
        // 2026-10-19T12:00:00Z
        (
            "What happened 1 day ago?",
            (1_792_411_200, 0),
            (1_792_281_600, 1_792_367_999),
        ),
    ];
    // Relative windows are planned by the E1 policies with facets.
    for policy in [OperationPolicy::E1F, OperationPolicy::E1C] {
        for (query, reference, expected) in cases {
            assert_eq!(
                window(query, reference, policy),
                Some(expected),
                "{query} {reference:?} {policy:?}"
            );
        }
    }
}

#[test]
fn last_month_window_takes_the_day_a_leap_second_ends() {
    let cases = [
        // 2016-12-31T23:59:60Z -> 2016-11-01 .. 2016-12-01
        (LEAP, (1_477_958_400, 1_480_550_400)),
        // 2017-01-31T23:59:60Z -> 2016-12-01 .. 2017-01-01
        (
            (1_485_907_199, 1_000_000_000),
            (1_480_550_400, 1_483_228_800),
        ),
        // 2026-10-19T23:59:59.999999999Z -> 2026-09-01 .. 2026-10-01
        ((1_792_454_399, 999_999_999), (1_788_220_800, 1_790_812_800)),
    ];
    // The calendar window is planned by the E2 policies with dates.
    for policy in [OperationPolicy::E2D, OperationPolicy::E2C] {
        for (reference, (start, end)) in cases {
            let interval = plan("what happened last month", Some(reference), policy)
                .half_open_interval()
                .expect("calendar window");
            assert_eq!((interval.start, interval.end), (start, end), "{policy:?}");
        }
    }
}

#[test]
fn invalid_reference_instants_plan_no_window() {
    // A second that is not :59 cannot carry a leap second; nanos >= 2e9 are invalid.
    for reference in [
        (1_483_228_800, 1_000_000_000),
        (0, 2_000_000_000),
        (i64::MAX, 0),
    ] {
        assert_eq!(
            window("What happened 1 day ago?", reference, OperationPolicy::E1C),
            None
        );
        assert!(plan(
            "what happened last month",
            Some(reference),
            OperationPolicy::E2C
        )
        .half_open_interval()
        .is_none());
    }
}
