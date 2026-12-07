//! Golden tables added when `loomem-server` moved onto `timefmt`: the
//! expressions it evaluated that the tables in `tests.rs` do not cover, and
//! a client reference time carried through the RFC 3339 parse into every
//! read the server makes of it (seconds, nanoseconds and leap second).

use super::*;

/// More RFC 3339 inputs a client can send as a reference time or a date
/// bound: every fraction width, leap seconds with offsets, offsets that move
/// the UTC day or year, and the rarer offset spellings.
const RFC3339_EXTRA: &[&str] = &[
    "2026-10-19T12:00:00Z",
    "2026-10-19T12:00:00.12Z",
    "2026-10-19T12:00:00.1234Z",
    "2026-10-19T12:00:00.12345Z",
    "2026-10-19T12:00:00.1234567Z",
    "2026-10-19T12:00:00.12345678Z",
    "2026-10-19T12:00:00.1234567891Z",
    "2026-10-19T12:00:00.000000000Z",
    "2026-10-19T12:00:00.000001Z",
    "2026-10-19T12:00:00.001Z",
    "2026-10-19T23:59:59.999999999Z",
    "2016-12-31T23:59:60.123456Z",
    "2016-12-31T23:59:60.999999999Z",
    "2017-01-01T01:59:60+02:00",
    "2017-01-01T01:59:60.5+02:00",
    "2016-12-31T18:29:60-05:30",
    "2026-01-05T10:20:60+00:30",
    "1969-12-31T23:59:60Z",
    "2026-10-19T14:00:00+02:00",
    "2026-10-19T00:30:00+02:00",
    "2026-10-19T23:30:00-02:00",
    "2023-05-30T17:40:00+02:00",
    "2026-10-19T12:00:00+14:00",
    "2026-10-19T12:00:00-12:00",
    "2026-10-19T12:00:00\u{2212}02:00",
    "1970-01-01T00:00:00+00:01",
    "1970-01-01T00:59:59+01:00",
    "9999-12-31T23:59:59.999999999Z",
    "9999-12-31T23:30:00-00:30",
    "0000-01-01T00:00:00Z",
    "2026-10-19T12:00:00+02:00:00",
    "2026-10-19T12:00:00.5",
    "2026-10-19T12:00:00Z\n",
    "2026-10-19 12:00:00+02:00",
];
/// `(later, earlier)` calendar dates whose distance in days the server reads.
const DAY_PAIRS: &[(Ymd, Ymd)] = &[
    ((2026, 6, 10), (2026, 6, 10)),
    ((2026, 6, 10), (2026, 6, 9)),
    ((2026, 6, 10), (2026, 6, 3)),
    ((2026, 6, 10), (2026, 6, 2)),
    ((2026, 6, 10), (2026, 6, 15)),
    ((2024, 3, 1), (2024, 2, 28)),
    ((2023, 3, 1), (2023, 2, 28)),
    ((2026, 1, 1), (2025, 12, 25)),
    ((2000, 3, 1), (1900, 3, 1)),
    ((1970, 1, 1), (0, 1, 1)),
    ((1970, 1, 1), (-1, 12, 31)),
    ((262_142, 12, 31), (-262_143, 1, 1)),
    ((-262_143, 1, 1), (262_142, 12, 31)),
    ((2026, 2, 30), (2026, 1, 1)),
    ((2026, 1, 1), (2026, 2, 30)),
    ((262_143, 1, 1), (2026, 1, 1)),
];

/// Days subtracted from a parsed reference time in the server's date filters.
const REFERENCE_SHIFTS: &[i64] = &[0, 1, 7, 30];

fn day(secs: i64, nanos: u32) -> Value {
    ymd_json(instant_date(secs, nanos))
}

/// What the server reads from a client's RFC 3339 reference time.
fn reference_chain(input: &str) -> Value {
    let Some((secs, nanos, _offset)) = parse_rfc3339(input) else {
        return Value::Null;
    };
    let shifts: Vec<Value> = REFERENCE_SHIFTS
        .iter()
        .map(|&days| {
            let out = instant_minus_days(secs, nanos, days)
                .map_or(Value::Null, |(s, n)| json!([s, n, day(s, n)]));
            json!([days, out])
        })
        .collect();
    json!({
        "secs": secs,
        "nanos": nanos,
        "millis": instant_millis(secs, nanos),
        "year": instant_date(secs, nanos).map(|date| date.0),
        "date": day(secs, nanos),
        "auto": rfc3339_auto(secs, nanos),
        "micros_z": rfc3339_micros_z(secs, nanos),
        "debug": rfc3339_auto_z(secs, nanos),
        "serde": rfc3339_auto_z(secs, nanos),
        "minus_days": shifts,
    })
}

pub(super) fn server_tables() -> Vec<Value> {
    let pairs = DAY_PAIRS
        .iter()
        .map(|&((ly, lm, ld), (ey, em, ed))| {
            let out = date_days_between((ly, lm, ld), (ey, em, ed));
            row(json!([[ly, lm, ld], [ey, em, ed]]), json!(out))
        })
        .collect();
    let references: Vec<&str> = RFC3339.iter().chain(RFC3339_EXTRA).copied().collect();
    vec![
        instant_table("instant_millis", |s, n| json!(instant_millis(s, n))),
        instant_table("instant_debug", |s, n| json!(rfc3339_auto_z(s, n))),
        instant_table("instant_serde", |s, n| json!(rfc3339_auto_z(s, n))),
        table(
            "date_days_between",
            "[[year, month, day], [year, month, day]]",
            pairs,
        ),
        text_table("parse_rfc3339_extra", RFC3339_EXTRA, |s| {
            parse_rfc3339(s).map_or(Value::Null, |(secs, n, off)| json!([secs, n, off]))
        }),
        text_table("reference_chain", &references, reference_chain),
    ]
}
