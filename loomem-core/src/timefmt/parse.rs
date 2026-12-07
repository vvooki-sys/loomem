//! Hand-written parsers whose acceptance rules and error texts are pinned
//! by the goldens.
//!
//! `YYYY-MM-DD` / `YYYYMMDD`: whitespace before every numeric field is
//! skipped, an unsigned year takes one to four digits while a signed year
//! takes any number, month and day take one or two digits, and nothing may
//! follow the day. RFC 3339: a four-digit year, two-digit fields, `T`, `t`
//! or a space between date and time, second `60` as a leap second on any
//! minute, a fraction truncated to nanoseconds, and `Z`, `z` or a
//! `±HH:MM` offset below one day.

use super::civil;
use super::Ymd;

const NANOS_PER_SEC: u32 = 1_000_000_000;
const SECS_PER_DAY: i64 = 86_400;

/// Why a `%Y%m%d`-style parse failed; `Display` is the text clients see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DateParseError {
    OutOfRange,
    Invalid,
    TooShort,
    TooLong,
}

impl std::fmt::Display for DateParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfRange => "input is out of range",
            Self::Invalid => "input contains invalid characters",
            Self::TooShort => "premature end of input",
            Self::TooLong => "trailing input",
        })
    }
}

type Scan<'a, T> = Result<(&'a str, T), DateParseError>;

/// An unsigned number of `1..=max` ASCII digits; longer runs stop at `max`.
fn number(input: &str, max: usize) -> Scan<'_, i64> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Err(DateParseError::TooShort);
    }
    let mut value = 0i64;
    for (index, &byte) in bytes.iter().take(max).enumerate() {
        if !byte.is_ascii_digit() {
            return match index {
                0 => Err(DateParseError::Invalid),
                _ => Ok((&input[index..], value)),
            };
        }
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(i64::from(byte - b'0')))
            .ok_or(DateParseError::OutOfRange)?;
    }
    Ok((&input[max.min(bytes.len())..], value))
}

/// A year after optional whitespace: an explicit sign lifts the width limit.
fn year(input: &str) -> Scan<'_, i32> {
    let input = input.trim_start();
    let (rest, value) = if let Some(digits) = input.strip_prefix('-') {
        let (rest, value) = number(digits, usize::MAX)?;
        (
            rest,
            0i64.checked_sub(value).ok_or(DateParseError::OutOfRange)?,
        )
    } else if let Some(digits) = input.strip_prefix('+') {
        number(digits, usize::MAX)?
    } else {
        number(input, 4)?
    };
    let value = i32::try_from(value).map_err(|_| DateParseError::OutOfRange)?;
    Ok((rest, value))
}

/// A one- or two-digit field after optional whitespace, checked against `range`.
fn field(input: &str, range: std::ops::RangeInclusive<i64>) -> Scan<'_, u32> {
    let (rest, value) = number(input.trim_start(), 2)?;
    if !range.contains(&value) {
        return Err(DateParseError::OutOfRange);
    }
    let value = u32::try_from(value).map_err(|_| DateParseError::OutOfRange)?;
    Ok((rest, value))
}

fn separator(input: &str, separator: Option<char>) -> Result<&str, DateParseError> {
    let Some(separator) = separator else {
        return Ok(input);
    };
    if input.is_empty() {
        return Err(DateParseError::TooShort);
    }
    input.strip_prefix(separator).ok_or(DateParseError::Invalid)
}

/// Year, month and day, optionally separated by `separator`, with nothing after.
pub(super) fn ymd(input: &str, sep: Option<char>) -> Result<Ymd, DateParseError> {
    let (rest, year) = year(input)?;
    let (rest, month) = field(separator(rest, sep)?, 1..=12)?;
    let (rest, day) = field(separator(rest, sep)?, 1..=31)?;
    if !rest.is_empty() {
        return Err(DateParseError::TooLong);
    }
    let date = (year, month, day);
    civil::is_valid(date)
        .then_some(date)
        .ok_or(DateParseError::OutOfRange)
}

/// A parsed RFC 3339 value: the local fields as written plus the offset.
pub(super) struct Rfc3339 {
    pub(super) date: Ymd,
    /// Seconds since local midnight; a leap second keeps `:59` here.
    pub(super) seconds_of_day: u32,
    /// Includes `1_000_000_000` for a leap second.
    pub(super) nanos: u32,
    pub(super) offset_secs: i32,
}

impl Rfc3339 {
    /// UTC unix seconds of the value.
    pub(super) fn utc_secs(&self) -> i64 {
        civil::days_from_ymd(self.date) * SECS_PER_DAY + i64::from(self.seconds_of_day)
            - i64::from(self.offset_secs)
    }
}

fn two_digits(bytes: &[u8], at: usize) -> Option<u32> {
    let tens = bytes.get(at).filter(|b| b.is_ascii_digit())?;
    let ones = bytes.get(at + 1).filter(|b| b.is_ascii_digit())?;
    Some(u32::from(tens - b'0') * 10 + u32::from(ones - b'0'))
}

fn expect_byte(bytes: &[u8], at: usize, allowed: &[u8]) -> Option<()> {
    bytes.get(at).filter(|b| allowed.contains(b)).map(|_| ())
}

fn rfc3339_date(bytes: &[u8]) -> Option<Ymd> {
    let year = two_digits(bytes, 0)? * 100 + two_digits(bytes, 2)?;
    expect_byte(bytes, 4, b"-")?;
    let month = two_digits(bytes, 5)?;
    expect_byte(bytes, 7, b"-")?;
    let day = two_digits(bytes, 8)?;
    let date = (i32::try_from(year).ok()?, month, day);
    civil::is_valid(date).then_some(date)
}

/// `HH:MM:SS` at byte 11, as `(seconds of day, leap-second nanos)`.
fn rfc3339_time(bytes: &[u8]) -> Option<(u32, u32)> {
    let hour = two_digits(bytes, 11)?;
    expect_byte(bytes, 13, b":")?;
    let minute = two_digits(bytes, 14)?;
    expect_byte(bytes, 16, b":")?;
    let (second, leap) = match two_digits(bytes, 17)? {
        60 => (59, NANOS_PER_SEC),
        second => (second, 0),
    };
    (hour < 24 && minute < 60 && second < 60).then_some((hour * 3600 + minute * 60 + second, leap))
}

/// A `.` and at least one digit; digits past the ninth are skipped.
fn fraction(input: &str) -> Option<(&str, u32)> {
    let Some(digits) = input.strip_prefix('.') else {
        return Some((input, 0));
    };
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    if count == 0 {
        return None;
    }
    let mut nanos = 0u32;
    for position in 0..9 {
        let digit = digits.as_bytes().get(position).filter(|_| position < count);
        nanos = nanos * 10 + digit.map_or(0, |d| u32::from(d - b'0'));
    }
    Some((&digits[count..], nanos))
}

/// `Z`, `z`, or `±HH:MM` (`-` may also be U+2212) below one day, with nothing after.
fn offset(input: &str) -> Option<i32> {
    if input == "Z" || input == "z" {
        return Some(0);
    }
    let (negative, rest) = match input.strip_prefix('+') {
        Some(rest) => (false, rest),
        None => (
            true,
            input
                .strip_prefix('-')
                .or_else(|| input.strip_prefix('\u{2212}'))?,
        ),
    };
    let bytes = rest.as_bytes();
    if bytes.len() != 5 {
        return None;
    }
    expect_byte(bytes, 2, b":")?;
    let hours = two_digits(bytes, 0)?;
    let minutes = two_digits(bytes, 3)?;
    let seconds = i32::try_from(hours * 3600 + minutes * 60).ok()?;
    (minutes < 60 && seconds < 86_400).then_some(if negative { -seconds } else { seconds })
}

/// Parse an RFC 3339 date-time.
pub(super) fn rfc3339(input: &str) -> Option<Rfc3339> {
    let bytes = input.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let date = rfc3339_date(bytes)?;
    expect_byte(bytes, 10, b"Tt ")?;
    let (seconds_of_day, leap) = rfc3339_time(bytes)?;
    let (rest, fraction) = fraction(input.get(19..)?)?;
    let offset_secs = offset(rest)?;
    Some(Rfc3339 {
        date,
        seconds_of_day,
        nanos: leap + fraction,
        offset_secs,
    })
}
