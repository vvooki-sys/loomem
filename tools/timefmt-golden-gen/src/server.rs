//! The chrono expressions loomem-server evaluated before it dropped chrono,
//! recorded as reference implementations of the `timefmt` functions that
//! replace them. Same rule as `timefmt.rs`: each function is the exact chrono
//! call the server made, with no normalisation of its own.

use chrono::{DateTime, Datelike, NaiveDate, SecondsFormat, TimeDelta, Utc};
use serde_json::{json, Value};

use crate::timefmt::Ymd;

fn instant(secs: i64, nanos: u32) -> Option<DateTime<Utc>> {
    DateTime::<Utc>::from_timestamp(secs, nanos)
}

fn date(ymd: Ymd) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(ymd.0, ymd.1, ymd.2)
}

/// `DateTime::<Utc>::timestamp_millis` (`Utc::now().timestamp_millis()`).
#[must_use]
pub fn instant_millis(secs: i64, nanos: u32) -> Option<i64> {
    instant(secs, nanos).map(|dt| dt.timestamp_millis())
}

/// `format!("{:?}", DateTime<Utc>)` (the search cache identity).
#[must_use]
pub fn instant_debug(secs: i64, nanos: u32) -> Option<String> {
    instant(secs, nanos).map(|dt| format!("{dt:?}"))
}

/// A `DateTime<Utc>` serialised through chrono's `serde` feature.
#[must_use]
pub fn instant_serde(secs: i64, nanos: u32) -> Option<Value> {
    instant(secs, nanos).and_then(|dt| serde_json::to_value(dt).ok())
}

/// `(later - earlier).num_days()` on two calendar dates.
#[must_use]
pub fn date_days_between(later: Ymd, earlier: Ymd) -> Option<i64> {
    Some((date(later)? - date(earlier)?).num_days())
}

/// Days subtracted from a parsed reference time in the server's date filters.
const REFERENCE_SHIFTS: &[i64] = &[0, 1, 7, 30];

fn day(dt: DateTime<Utc>) -> Value {
    let date = dt.date_naive();
    json!([date.year(), date.month(), date.day()])
}

/// A client's RFC 3339 reference time as the server held it: parsed,
/// converted to UTC, then read, printed and shifted back by whole days.
#[must_use]
pub fn reference_chain(input: &str) -> Value {
    let Some(utc) = DateTime::parse_from_rfc3339(input)
        .ok()
        .map(|value| value.with_timezone(&Utc))
    else {
        return Value::Null;
    };
    let shifts: Vec<Value> = REFERENCE_SHIFTS
        .iter()
        .map(|&days| {
            let shifted = utc.checked_sub_signed(TimeDelta::days(days));
            let out = shifted.map_or(Value::Null, |dt| {
                json!([dt.timestamp(), dt.timestamp_subsec_nanos(), day(dt)])
            });
            json!([days, out])
        })
        .collect();
    json!({
        "secs": utc.timestamp(),
        "nanos": utc.timestamp_subsec_nanos(),
        "millis": utc.timestamp_millis(),
        "year": utc.year(),
        "date": day(utc),
        "auto": utc.to_rfc3339(),
        "micros_z": utc.to_rfc3339_opts(SecondsFormat::Micros, true),
        "debug": format!("{utc:?}"),
        "serde": serde_json::to_value(utc).ok(),
        "minus_days": shifts,
    })
}
