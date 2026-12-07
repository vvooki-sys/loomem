//! The chrono-backed `timefmt` of loomem-core as of the commit that recorded
//! the goldens, kept verbatim (only this paragraph and the test module hook
//! differ). Time formatting, date parsing and calendar arithmetic behind
//! primitive types.
//!
//! Every function takes and returns plain values (unix seconds `i64`,
//! sub-second nanoseconds `u32`, calendar dates as `(year, month, day)`,
//! `&str`/`String`) so that the date library behind them can be replaced
//! without touching callers or tests. Each function reproduces exactly the
//! library call the engine uses today for the same operation; it does not
//! normalise or "fix" anything (no trimming, no range checks of its own).
//! The byte-level goldens in `tests/fixtures/timefmt_golden.json` pin the
//! output for a corpus of ordinary and edge-case inputs.
//!
//! Nanoseconds `>= 1_000_000_000` encode a leap second, as in the current
//! library: they are accepted only on a second whose value modulo 60 is 59.

use chrono::{DateTime, Datelike, Days, NaiveDate, SecondsFormat, TimeDelta, Utc};

/// A calendar date as `(year, month, day)`.
pub type Ymd = (i32, u32, u32);

fn instant(secs: i64, nanos: u32) -> Option<DateTime<Utc>> {
    DateTime::<Utc>::from_timestamp(secs, nanos)
}

fn date(ymd: Ymd) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(ymd.0, ymd.1, ymd.2)
}

fn to_ymd(date: NaiveDate) -> Ymd {
    (date.year(), date.month(), date.day())
}

/// Normalised `(secs, nanos)` of a unix instant, or `None` when it is out of range.
#[must_use]
pub fn instant_from_unix(secs: i64, nanos: u32) -> Option<(i64, u32)> {
    instant(secs, nanos).map(|dt| (dt.timestamp(), dt.timestamp_subsec_nanos()))
}

/// RFC 3339 with `+00:00` and an automatic 0/3/6/9-digit fraction.
#[must_use]
pub fn rfc3339_auto(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.to_rfc3339())
}

/// RFC 3339 with whole seconds and a `Z` suffix.
#[must_use]
pub fn rfc3339_secs_z(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// RFC 3339 with milliseconds and a `Z` suffix.
#[must_use]
pub fn rfc3339_millis_z(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true))
}

/// RFC 3339 with microseconds and a `Z` suffix.
#[must_use]
pub fn rfc3339_micros_z(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.to_rfc3339_opts(SecondsFormat::Micros, true))
}

/// UTC day of an instant as `%Y-%m-%d`.
#[must_use]
pub fn instant_day(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.format("%Y-%m-%d").to_string())
}

/// UTC day of an instant as `%Y%m%d`.
#[must_use]
pub fn instant_day_compact(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.format("%Y%m%d").to_string())
}

/// UTC instant as `%Y-%m-%d-%H%M%S` (checkpoint directory stamp).
#[must_use]
pub fn instant_checkpoint_stamp(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| dt.format("%Y-%m-%d-%H%M%S").to_string())
}

/// UTC calendar date of an instant.
#[must_use]
pub fn instant_date(secs: i64, nanos: u32) -> Option<Ymd> {
    instant(secs, nanos).map(|dt| to_ymd(dt.date_naive()))
}

/// Instant minus whole days (checked; `None` where the unchecked operator would panic).
#[must_use]
pub fn instant_minus_days(secs: i64, nanos: u32, days: i64) -> Option<(i64, u32)> {
    let shifted = instant(secs, nanos)?.checked_sub_signed(TimeDelta::try_days(days)?)?;
    Some((shifted.timestamp(), shifted.timestamp_subsec_nanos()))
}

/// Whether `(year, month, day)` is a valid calendar date.
#[must_use]
pub fn date_is_valid(ymd: Ymd) -> bool {
    date(ymd).is_some()
}

/// Calendar date as `%Y-%m-%d`.
#[must_use]
pub fn date_ymd(ymd: Ymd) -> Option<String> {
    date(ymd).map(|d| d.format("%Y-%m-%d").to_string())
}

/// Calendar date through its `Display` implementation.
#[must_use]
pub fn date_display(ymd: Ymd) -> Option<String> {
    date(ymd).map(|d| d.to_string())
}

/// Unix seconds of a calendar date at `h:m:s` UTC.
#[must_use]
pub fn date_at_hms_unix(ymd: Ymd, hour: u32, minute: u32, second: u32) -> Option<i64> {
    date(ymd)?
        .and_hms_opt(hour, minute, second)
        .map(|dt| dt.and_utc().timestamp())
}

/// ISO 8601 `(week-based year, week)` of a calendar date.
#[must_use]
pub fn date_iso_week(ymd: Ymd) -> Option<(i32, u32)> {
    date(ymd).map(|d| {
        let week = d.iso_week();
        (week.year(), week.week())
    })
}

/// Day of the week counted from Monday = 0.
#[must_use]
pub fn date_weekday_from_monday(ymd: Ymd) -> Option<u32> {
    date(ymd).map(|d| d.weekday().num_days_from_monday())
}

/// The same month and year with the day replaced.
#[must_use]
pub fn date_with_day(ymd: Ymd, day: u32) -> Option<Ymd> {
    date(ymd)?.with_day(day).map(to_ymd)
}

/// The previous calendar day.
#[must_use]
pub fn date_pred(ymd: Ymd) -> Option<Ymd> {
    date(ymd)?.pred_opt().map(to_ymd)
}

/// Calendar date plus whole days (checked; `None` where the operator would panic).
#[must_use]
pub fn date_plus_days(ymd: Ymd, days: u64) -> Option<Ymd> {
    date(ymd)?.checked_add_days(Days::new(days)).map(to_ymd)
}

/// Calendar date minus whole days (checked; `None` where the operator would panic).
#[must_use]
pub fn date_minus_days(ymd: Ymd, days: u64) -> Option<Ymd> {
    date(ymd)?.checked_sub_days(Days::new(days)).map(to_ymd)
}

/// Parse with the `%Y-%m-%d` pattern; the input is not trimmed.
#[must_use]
pub fn parse_ymd_dashed(input: &str) -> Option<Ymd> {
    NaiveDate::parse_from_str(input, "%Y-%m-%d")
        .ok()
        .map(to_ymd)
}

/// Parse with the `%Y%m%d` pattern; the error is the parser's message text.
pub fn parse_ymd_compact(input: &str) -> Result<Ymd, String> {
    NaiveDate::parse_from_str(input, "%Y%m%d")
        .map(to_ymd)
        .map_err(|e| e.to_string())
}

/// Parse RFC 3339 into `(UTC unix secs, nanos, offset secs east of UTC)`.
#[must_use]
pub fn parse_rfc3339(input: &str) -> Option<(i64, u32, i32)> {
    let parsed = DateTime::parse_from_rfc3339(input).ok()?;
    let utc = parsed.with_timezone(&Utc);
    Some((
        utc.timestamp(),
        utc.timestamp_subsec_nanos(),
        parsed.offset().local_minus_utc(),
    ))
}

/// Parse RFC 3339 and print it again, keeping the input offset.
#[must_use]
pub fn rfc3339_reformat(input: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(input)
        .ok()
        .map(|value| value.to_rfc3339())
}

