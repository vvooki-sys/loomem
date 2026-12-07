//! Property tests for the day-number arithmetic, independent of the goldens.
//!
//! Every day in ±10 000 years around 1970 is checked exhaustively against a
//! reference calendar that only steps from one day to the next; the rest of
//! the supported range is sampled with a fixed stride. No clock, no RNG.

use super::*;

/// The Gregorian leap rule written out on its own: ÷4, except ÷100, except ÷400.
fn reference_leap(year: i32) -> bool {
    year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0)
}

const MONTH_LENGTHS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

fn reference_month_length(year: i32, month: u32) -> u32 {
    let index = usize::try_from(month - 1).unwrap();
    MONTH_LENGTHS[index] + u32::from(month == 2 && reference_leap(year))
}

fn reference_next_day((year, month, day): Ymd) -> Ymd {
    if day < reference_month_length(year, month) {
        (year, month, day + 1)
    } else if month < 12 {
        (year, month + 1, 1)
    } else {
        (year + 1, 1, 1)
    }
}

/// ISO week by its definition: a week belongs to the year of its Thursday,
/// and week 1 is the week holding that year's first Thursday.
fn reference_iso_week(days: i64) -> (i32, u32) {
    let thursday = days - i64::from(weekday_from_monday(days)) + 3;
    let year = ymd_from_days(thursday).unwrap().0;
    let week = (thursday - days_from_ymd((year, 1, 1))) / 7 + 1;
    (year, u32::try_from(week).unwrap())
}

#[test]
fn every_day_within_ten_thousand_years_round_trips_and_steps() {
    let first = (1970 - 10_000, 1, 1);
    let last = days_from_ymd((1970 + 10_000, 12, 31));
    let mut expected = first;
    let mut day = days_from_ymd(first);
    let mut weekday = weekday_from_monday(day);
    let mut ordinal = 1i64;
    while day <= last {
        let date = ymd_from_days(day).unwrap();
        assert_eq!(date, expected, "day {day}");
        assert_eq!(days_from_ymd(date), day);
        assert!(is_valid(date));
        assert_eq!(weekday_from_monday(day), weekday, "day {day}");
        if date.1 == 1 && date.2 == 1 {
            ordinal = 1;
        }
        assert_eq!(day - days_from_ymd((date.0, 1, 1)) + 1, ordinal);
        assert_eq!(iso_week(date), reference_iso_week(day), "{date:?}");
        expected = reference_next_day(expected);
        weekday = (weekday + 1) % 7;
        ordinal += 1;
        day += 1;
    }
}

#[test]
fn weekday_matches_known_anchors() {
    // 1970-01-01 was a Thursday, 2000-01-01 a Saturday, 2026-12-07 a Monday.
    assert_eq!(days_from_ymd((1970, 1, 1)), 0);
    assert_eq!(weekday_from_monday(0), 3);
    assert_eq!(weekday_from_monday(days_from_ymd((2000, 1, 1))), 5);
    assert_eq!(weekday_from_monday(days_from_ymd((2026, 12, 7))), 0);
}

#[test]
fn iso_week_matches_its_definition_on_every_day_of_sampled_years() {
    for year in [
        -262_142, -10_001, -1, 0, 1, 1900, 2000, 2020, 2026, 9999, 262_141,
    ] {
        let start = days_from_ymd((year, 1, 1));
        for day in start..days_from_ymd((year + 1, 1, 1)) {
            let date = ymd_from_days(day).unwrap();
            assert_eq!(iso_week(date), reference_iso_week(day), "{date:?}");
        }
    }
}

#[test]
fn supported_range_bounds_and_far_samples() {
    let min = days_from_ymd((MIN_YEAR, 1, 1));
    let max = days_from_ymd((MAX_YEAR, 12, 31));
    assert_eq!(min, -96_465_292);
    assert_eq!(max, 95_026_236);
    assert_eq!(ymd_from_days(min), Some((MIN_YEAR, 1, 1)));
    assert_eq!(ymd_from_days(max), Some((MAX_YEAR, 12, 31)));
    for outside in [min - 1, max + 1, i64::MIN, i64::MAX] {
        assert_eq!(ymd_from_days(outside), None, "{outside}");
    }
    for day in (min..=max).step_by(7_919).chain([min, max]) {
        let date = ymd_from_days(day).unwrap();
        assert!(is_valid(date));
        assert_eq!(days_from_ymd(date), day);
        if day < max {
            assert_eq!(ymd_from_days(day + 1), Some(reference_next_day(date)));
        }
    }
    assert!(!is_valid((MIN_YEAR - 1, 12, 31)));
    assert!(!is_valid((MAX_YEAR + 1, 1, 1)));
}

#[test]
fn leap_rule_and_month_lengths_agree_with_day_numbers() {
    for (year, leap) in [
        (1800, false),
        (1900, false),
        (2200, false),
        (2000, true),
        (2023, false),
        (2024, true),
        (2100, false),
        (0, true),
        (-1, false),
        (-4, true),
        (-100, false),
        (-400, true),
    ] {
        assert_eq!(is_leap(year), leap, "{year}");
    }
    let sampled = (-1_200..=2_800).chain((MIN_YEAR..MAX_YEAR).step_by(997));
    for year in sampled {
        assert_eq!(is_leap(year), reference_leap(year), "{year}");
        let length = days_from_ymd((year + 1, 1, 1)) - days_from_ymd((year, 1, 1));
        assert_eq!(length, 365 + i64::from(reference_leap(year)), "{year}");
        let mut total = 0i64;
        for month in 1..=12 {
            let next = if month == 12 {
                (year + 1, 1, 1)
            } else {
                (year, month + 1, 1)
            };
            let span = days_from_ymd(next) - days_from_ymd((year, month, 1));
            assert_eq!(
                span,
                i64::from(days_in_month(year, month)),
                "{year}-{month}"
            );
            assert_eq!(
                days_in_month(year, month),
                reference_month_length(year, month)
            );
            total += span;
        }
        assert_eq!(total, length);
    }
}

#[test]
fn four_hundred_years_are_one_era() {
    for year in (MIN_YEAR..MAX_YEAR - 400).step_by(1_009) {
        for (month, day) in [(1, 1), (2, 28), (3, 1), (12, 31)] {
            let span = days_from_ymd((year + 400, month, day)) - days_from_ymd((year, month, day));
            assert_eq!(span, 146_097, "{year}-{month}-{day}");
        }
    }
}
