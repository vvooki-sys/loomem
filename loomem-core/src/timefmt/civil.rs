//! Proleptic Gregorian calendar arithmetic on day numbers.
//!
//! Day numbers count days since 1970-01-01. The supported range is years
//! `-262143..=262142`, the range every date and instant in the engine has
//! always been limited to; the goldens pin its edges.
//!
//! `days_from_ymd` and `ymd_from_days` are Howard Hinnant's `days_from_civil`
//! and `civil_from_days` (<https://howardhinnant.github.io/date_algorithms.html>):
//! years are shifted to start on 1 March so the leap day is the last day of
//! the year, and are grouped into 400-year eras of 146 097 days.

use super::Ymd;

pub(super) const MIN_YEAR: i32 = -262_143;
pub(super) const MAX_YEAR: i32 = 262_142;

const DAYS_PER_ERA: i64 = 146_097;
/// Day number of 0000-03-01, the start of the era-based computation.
const EPOCH_SHIFT: i64 = 719_468;

pub(super) fn is_leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub(super) fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Whether `(year, month, day)` is a date inside the supported range.
pub(super) fn is_valid(ymd: Ymd) -> bool {
    let (year, month, day) = ymd;
    (MIN_YEAR..=MAX_YEAR).contains(&year)
        && (1..=12).contains(&month)
        && day >= 1
        && day <= days_in_month(year, month)
}

/// Day number of a calendar date; any `i32` year, month `1..=12`, day `1..=31`.
pub(super) fn days_from_ymd(ymd: Ymd) -> i64 {
    let (year, month, day) = ymd;
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month = i64::from(month);
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * DAYS_PER_ERA + day_of_era - EPOCH_SHIFT
}

fn min_day() -> i64 {
    days_from_ymd((MIN_YEAR, 1, 1))
}

fn max_day() -> i64 {
    days_from_ymd((MAX_YEAR, 12, 31))
}

/// Calendar date of a day number, or `None` outside the supported range.
pub(super) fn ymd_from_days(days: i64) -> Option<Ymd> {
    if days < min_day() || days > max_day() {
        return None;
    }
    let shifted = days + EPOCH_SHIFT;
    let era = shifted.div_euclid(DAYS_PER_ERA);
    let day_of_era = shifted.rem_euclid(DAYS_PER_ERA);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Some((
        i32::try_from(year).ok()?,
        u32::try_from(month).ok()?,
        u32::try_from(day).ok()?,
    ))
}

/// Day of the week of a day number, Monday = 0 (1970-01-01 was a Thursday).
pub(super) fn weekday_from_monday(days: i64) -> u32 {
    u32::try_from((days + 3).rem_euclid(7)).unwrap_or(0)
}

/// Number of ISO weeks in a year: 53 when it starts on a Thursday, or on a
/// Wednesday in a leap year.
fn iso_weeks_in_year(year: i32) -> u32 {
    let jan1 = weekday_from_monday(days_from_ymd((year, 1, 1)));
    if jan1 == 3 || (jan1 == 2 && is_leap(year)) {
        53
    } else {
        52
    }
}

/// ISO 8601 `(week-based year, week)` of a valid date.
pub(super) fn iso_week(ymd: Ymd) -> (i32, u32) {
    let days = days_from_ymd(ymd);
    let ordinal = days - days_from_ymd((ymd.0, 1, 1)) + 1;
    let weekday = i64::from(weekday_from_monday(days)) + 1;
    let week = (ordinal - weekday + 10).div_euclid(7);
    match u32::try_from(week) {
        Ok(0) | Err(_) => (ymd.0 - 1, iso_weeks_in_year(ymd.0 - 1)),
        Ok(week) if week > iso_weeks_in_year(ymd.0) => (ymd.0 + 1, 1),
        Ok(week) => (ymd.0, week),
    }
}

#[cfg(test)]
mod tests;
