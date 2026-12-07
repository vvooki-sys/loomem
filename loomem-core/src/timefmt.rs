//! Time formatting, date parsing and calendar arithmetic behind primitive types.
//!
//! Every function takes and returns plain values (unix seconds `i64`,
//! sub-second nanoseconds `u32`, calendar dates as `(year, month, day)`,
//! `&str`/`String`), so no date library type crosses this boundary. The
//! module is self-contained: proleptic Gregorian arithmetic over years
//! `-262143..=262142`, the formats the engine persists and exposes, and the
//! exact acceptance rules of its parsers. It does not normalise or "fix"
//! its input (no trimming, no range checks beyond the calendar range).
//! The byte-level goldens in `tests/fixtures/timefmt_golden.json` pin the
//! output for a corpus of ordinary and edge-case inputs.
//!
//! Nanoseconds `>= 1_000_000_000` encode a leap second: they are accepted
//! only on a second whose value modulo 60 is 59 and print as second `60`.

mod civil;
mod parse;

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

/// A calendar date as `(year, month, day)`.
pub type Ymd = (i32, u32, u32);

/// An instant as `(unix secs, nanos)`; nanos `>= 1_000_000_000` mark a leap second.
/// Day arithmetic on it goes through [`instant_minus_days`], which carries a
/// leap second into the next second as the previous implementation did.
pub type UnixInstant = (i64, u32);

/// The earliest supported calendar date.
pub const DATE_MIN: Ymd = (civil::MIN_YEAR, 1, 1);

const NANOS_PER_SEC: u32 = 1_000_000_000;
const SECS_PER_DAY: i64 = 86_400;

/// A valid instant split into its UTC date and time of day.
struct Instant {
    date: Ymd,
    seconds_of_day: u32,
    /// Includes `1_000_000_000` for a leap second.
    nanos: u32,
}

impl Instant {
    fn new(secs: i64, nanos: u32) -> Option<Self> {
        let seconds_of_day = u32::try_from(secs.rem_euclid(SECS_PER_DAY)).ok()?;
        let leap_ok = nanos < NANOS_PER_SEC || seconds_of_day % 60 == 59;
        if nanos >= 2 * NANOS_PER_SEC || !leap_ok {
            return None;
        }
        Some(Self {
            date: civil::ymd_from_days(secs.div_euclid(SECS_PER_DAY))?,
            seconds_of_day,
            nanos,
        })
    }

    fn clock(&self) -> Clock {
        Clock::new(self.seconds_of_day, self.nanos)
    }
}

/// Printable `hh:mm:ss` plus the fraction, with a leap second shown as `:60`.
struct Clock {
    hour: u32,
    minute: u32,
    second: u32,
    fraction: u32,
}

impl Clock {
    fn new(seconds_of_day: u32, nanos: u32) -> Self {
        let leap = u32::from(nanos >= NANOS_PER_SEC);
        Self {
            hour: seconds_of_day / 3600,
            minute: seconds_of_day / 60 % 60,
            second: seconds_of_day % 60 + leap,
            fraction: nanos % NANOS_PER_SEC,
        }
    }
}

/// Digits of the fraction printed after the seconds.
#[derive(Clone, Copy)]
enum Fraction {
    /// None for zero, otherwise the shortest of 3, 6 or 9 digits.
    Auto,
    /// Exactly 0, 3, 6 or 9 digits, truncated.
    Fixed(usize),
}

fn push_year(out: &mut String, year: i32) {
    if (0..=9999).contains(&year) {
        let _ = write!(out, "{year:04}");
    } else {
        let _ = write!(out, "{year:+05}");
    }
}

fn format_date(ymd: Ymd, separator: &str) -> String {
    let mut out = String::with_capacity(12);
    push_year(&mut out, ymd.0);
    let _ = write!(out, "{separator}{:02}{separator}{:02}", ymd.1, ymd.2);
    out
}

fn push_fraction(out: &mut String, nanos: u32, fraction: Fraction) {
    let digits = match fraction {
        Fraction::Auto if nanos == 0 => 0,
        Fraction::Auto if nanos.is_multiple_of(1_000_000) => 3,
        Fraction::Auto if nanos.is_multiple_of(1_000) => 6,
        Fraction::Auto => 9,
        Fraction::Fixed(digits) => digits,
    };
    let _ = match digits {
        0 => Ok(()),
        3 => write!(out, ".{:03}", nanos / 1_000_000),
        6 => write!(out, ".{:06}", nanos / 1_000),
        _ => write!(out, ".{nanos:09}"),
    };
}

fn push_offset(out: &mut String, offset_secs: i32) {
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let _ = write!(out, "{sign}{:02}:{:02}", abs / 3600, abs / 60 % 60);
}

/// `date T hh:mm:ss[.fraction]` followed by `Z` (no offset) or the numeric offset.
fn format_rfc3339(date: Ymd, clock: &Clock, fraction: Fraction, offset: Option<i32>) -> String {
    let mut out = format_date(date, "-");
    let _ = write!(
        out,
        "T{:02}:{:02}:{:02}",
        clock.hour, clock.minute, clock.second
    );
    push_fraction(&mut out, clock.fraction, fraction);
    match offset {
        Some(offset_secs) => push_offset(&mut out, offset_secs),
        None => out.push('Z'),
    }
    out
}

fn format_instant(
    secs: i64,
    nanos: u32,
    fraction: Fraction,
    offset: Option<i32>,
) -> Option<String> {
    let instant = Instant::new(secs, nanos)?;
    Some(format_rfc3339(
        instant.date,
        &instant.clock(),
        fraction,
        offset,
    ))
}

/// The current instant as `(unix secs, nanos)`, read from the system clock.
#[must_use]
pub fn now() -> (i64, u32) {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => (
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX),
            elapsed.subsec_nanos(),
        ),
        Err(before) => {
            let before = before.duration();
            let secs = i64::try_from(before.as_secs()).unwrap_or(i64::MAX);
            match before.subsec_nanos() {
                0 => (-secs, 0),
                nanos => (-secs - 1, NANOS_PER_SEC - nanos),
            }
        }
    }
}

/// Whole unix seconds now as `u64`.
///
/// For a clock at or after 1970 this is the same value as the
/// `Utc::now().timestamp() as u64` it replaces. The replaced call panicked
/// for a clock before 1970; here the negative seconds wrap (two's
/// complement) instead of reading `0`, because callers such as the
/// implicit-boost cooldown compute `now - last` unchecked and a `0` would
/// underflow there. Callers that want `0` for such a clock use
/// `u64::try_from(now().0).unwrap_or(0)`.
#[must_use]
pub fn now_secs() -> u64 {
    now().0.cast_unsigned()
}

/// Today's UTC date as `%Y-%m-%d`.
#[must_use]
pub fn today() -> String {
    let (secs, nanos) = now();
    instant_day(secs, nanos).unwrap_or_default()
}

/// Unix milliseconds now, as [`instant_millis`] (the value
/// `Utc::now().timestamp_millis()` read). A clock outside the calendar
/// range has no instant; it gets the same formula with saturating
/// arithmetic.
#[must_use]
pub fn now_millis() -> i64 {
    let (secs, nanos) = now();
    instant_millis(secs, nanos).unwrap_or_else(|| {
        secs.saturating_mul(1000)
            .saturating_add(i64::from(nanos / 1_000_000))
    })
}

/// Today's UTC date as `%Y%m%d`.
#[must_use]
pub fn today_compact() -> String {
    let (secs, nanos) = now();
    instant_day_compact(secs, nanos).unwrap_or_default()
}

/// The current instant as [`rfc3339_auto`].
#[must_use]
pub fn now_rfc3339() -> String {
    let (secs, nanos) = now();
    rfc3339_auto(secs, nanos).unwrap_or_default()
}

/// The current instant as [`rfc3339_millis_z`].
#[must_use]
pub fn now_rfc3339_millis_z() -> String {
    let (secs, nanos) = now();
    rfc3339_millis_z(secs, nanos).unwrap_or_default()
}

/// The current instant as [`instant_checkpoint_stamp`].
#[must_use]
pub fn now_checkpoint_stamp() -> String {
    let (secs, nanos) = now();
    instant_checkpoint_stamp(secs, nanos).unwrap_or_default()
}

/// Normalised `(secs, nanos)` of a unix instant, or `None` when it is out of range.
#[must_use]
pub fn instant_from_unix(secs: i64, nanos: u32) -> Option<(i64, u32)> {
    Instant::new(secs, nanos).map(|_| (secs, nanos))
}

/// RFC 3339 with `+00:00` and an automatic 0/3/6/9-digit fraction.
#[must_use]
pub fn rfc3339_auto(secs: i64, nanos: u32) -> Option<String> {
    format_instant(secs, nanos, Fraction::Auto, Some(0))
}

/// RFC 3339 with a `Z` suffix and an automatic 0/3/6/9-digit fraction: the
/// text the previous date type printed through `Debug` and serialised
/// through serde.
#[must_use]
pub fn rfc3339_auto_z(secs: i64, nanos: u32) -> Option<String> {
    format_instant(secs, nanos, Fraction::Auto, None)
}

/// Unix milliseconds of an instant. A leap second counts its fraction from
/// the end of second `:59`, so `:60.5` reads 1500 ms after `:59`.
#[must_use]
pub fn instant_millis(secs: i64, nanos: u32) -> Option<i64> {
    Instant::new(secs, nanos)?;
    secs.checked_mul(1000)?
        .checked_add(i64::from(nanos / 1_000_000))
}

/// RFC 3339 with whole seconds and a `Z` suffix.
#[must_use]
pub fn rfc3339_secs_z(secs: i64, nanos: u32) -> Option<String> {
    format_instant(secs, nanos, Fraction::Fixed(0), None)
}

/// RFC 3339 with milliseconds and a `Z` suffix.
#[must_use]
pub fn rfc3339_millis_z(secs: i64, nanos: u32) -> Option<String> {
    format_instant(secs, nanos, Fraction::Fixed(3), None)
}

/// RFC 3339 with microseconds and a `Z` suffix.
#[must_use]
pub fn rfc3339_micros_z(secs: i64, nanos: u32) -> Option<String> {
    format_instant(secs, nanos, Fraction::Fixed(6), None)
}

/// UTC day of an instant as `%Y-%m-%d`.
#[must_use]
pub fn instant_day(secs: i64, nanos: u32) -> Option<String> {
    Instant::new(secs, nanos).map(|instant| format_date(instant.date, "-"))
}

/// UTC day of an instant as `%Y%m%d`.
#[must_use]
pub fn instant_day_compact(secs: i64, nanos: u32) -> Option<String> {
    Instant::new(secs, nanos).map(|instant| format_date(instant.date, ""))
}

/// UTC instant as `%Y-%m-%d-%H%M%S` (checkpoint directory stamp).
#[must_use]
pub fn instant_checkpoint_stamp(secs: i64, nanos: u32) -> Option<String> {
    let instant = Instant::new(secs, nanos)?;
    let clock = instant.clock();
    let mut out = format_date(instant.date, "-");
    let _ = write!(
        out,
        "-{:02}{:02}{:02}",
        clock.hour, clock.minute, clock.second
    );
    Some(out)
}

/// UTC calendar date of an instant.
#[must_use]
pub fn instant_date(secs: i64, nanos: u32) -> Option<Ymd> {
    Instant::new(secs, nanos).map(|instant| instant.date)
}

/// Instant minus whole days (checked; `None` where the unchecked operator would panic).
///
/// A non-zero shift leaves a leap second: going back it continues from the
/// start of the next second, going forward from the start of the same one.
#[must_use]
pub fn instant_minus_days(secs: i64, nanos: u32, days: i64) -> Option<(i64, u32)> {
    Instant::new(secs, nanos)?;
    let shift = days.checked_mul(SECS_PER_DAY)?;
    let (mut secs, mut nanos) = (secs, nanos);
    if nanos >= NANOS_PER_SEC && days != 0 {
        nanos -= NANOS_PER_SEC;
        if days > 0 {
            secs = secs.checked_add(1)?;
        }
    }
    instant_from_unix(secs.checked_sub(shift)?, nanos)
}

/// Whether `(year, month, day)` is a valid calendar date.
#[must_use]
pub fn date_is_valid(ymd: Ymd) -> bool {
    civil::is_valid(ymd)
}

fn valid(ymd: Ymd) -> Option<Ymd> {
    civil::is_valid(ymd).then_some(ymd)
}

/// Signed number of days from `earlier` to `later`.
#[must_use]
pub fn date_days_between(later: Ymd, earlier: Ymd) -> Option<i64> {
    Some(civil::days_from_ymd(valid(later)?) - civil::days_from_ymd(valid(earlier)?))
}

/// Calendar date as `%Y-%m-%d`.
#[must_use]
pub fn date_ymd(ymd: Ymd) -> Option<String> {
    valid(ymd).map(|date| format_date(date, "-"))
}

/// Calendar date as display text; the same characters as [`date_ymd`].
#[must_use]
pub fn date_display(ymd: Ymd) -> Option<String> {
    date_ymd(ymd)
}

/// Unix seconds of a calendar date at `h:m:s` UTC (no leap second).
#[must_use]
pub fn date_at_hms_unix(ymd: Ymd, hour: u32, minute: u32, second: u32) -> Option<i64> {
    let date = valid(ymd)?;
    if hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let time = i64::from(hour * 3600 + minute * 60 + second);
    Some(civil::days_from_ymd(date) * SECS_PER_DAY + time)
}

/// ISO 8601 `(week-based year, week)` of a calendar date.
#[must_use]
pub fn date_iso_week(ymd: Ymd) -> Option<(i32, u32)> {
    valid(ymd).map(civil::iso_week)
}

/// Day of the week counted from Monday = 0.
#[must_use]
pub fn date_weekday_from_monday(ymd: Ymd) -> Option<u32> {
    valid(ymd).map(|date| civil::weekday_from_monday(civil::days_from_ymd(date)))
}

/// The same month and year with the day replaced.
#[must_use]
pub fn date_with_day(ymd: Ymd, day: u32) -> Option<Ymd> {
    let (year, month, _) = valid(ymd)?;
    valid((year, month, day))
}

fn shift_days(ymd: Ymd, days: i64) -> Option<Ymd> {
    let start = civil::days_from_ymd(valid(ymd)?);
    civil::ymd_from_days(start.checked_add(days)?)
}

/// The previous calendar day.
#[must_use]
pub fn date_pred(ymd: Ymd) -> Option<Ymd> {
    shift_days(ymd, -1)
}

/// Calendar date plus whole days (checked; `None` where the operator would panic).
#[must_use]
pub fn date_plus_days(ymd: Ymd, days: u64) -> Option<Ymd> {
    shift_days(ymd, i64::try_from(days).ok()?)
}

/// Calendar date minus whole days (checked; `None` where the operator would panic).
#[must_use]
pub fn date_minus_days(ymd: Ymd, days: u64) -> Option<Ymd> {
    shift_days(ymd, i64::try_from(days).ok()?.checked_neg()?)
}

/// Parse `YYYY-MM-DD` leniently (rules in the `parse` module); the input is not trimmed.
#[must_use]
pub fn parse_ymd_dashed(input: &str) -> Option<Ymd> {
    parse::ymd(input, Some('-')).ok()
}

/// Parse `YYYYMMDD` leniently; the error is the message text clients see.
pub fn parse_ymd_compact(input: &str) -> Result<Ymd, String> {
    parse::ymd(input, None).map_err(|e| e.to_string())
}

/// Parse RFC 3339 into `(UTC unix secs, nanos, offset secs east of UTC)`.
#[must_use]
pub fn parse_rfc3339(input: &str) -> Option<(i64, u32, i32)> {
    let parsed = parse::rfc3339(input)?;
    Some((parsed.utc_secs(), parsed.nanos, parsed.offset_secs))
}

/// Parse RFC 3339 and print it again with an automatic fraction, keeping
/// the input offset (`Z` and `-00:00` print as `+00:00`).
#[must_use]
pub fn rfc3339_reformat(input: &str) -> Option<String> {
    let parsed = parse::rfc3339(input)?;
    let clock = Clock::new(parsed.seconds_of_day, parsed.nanos);
    Some(format_rfc3339(
        parsed.date,
        &clock,
        Fraction::Auto,
        Some(parsed.offset_secs),
    ))
}

#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod tests;
