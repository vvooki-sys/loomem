//! Generator of `loomem-core/tests/fixtures/timefmt_golden.json`.
//!
//! Runs the chrono 0.4.45 implementation in `timefmt.rs` over the corpora
//! below and prints the fixture. Its output reproduces the committed fixture
//! byte for byte. The engine's own `timefmt` no longer uses chrono; its test
//! compares against the committed fixture, which must never be regenerated
//! from the new implementation. The fixture header names the ignored test
//! this code lived in when it produced the file.
//!
//! Usage:
//!   cargo run --manifest-path tools/timefmt-golden-gen/Cargo.toml -- <out.json>

mod server;
mod timefmt;

use serde_json::{json, Value};
use timefmt::*;

const COMMENT: &str = "Golden outputs for loomem-core/src/timefmt.rs. Generated from \
the chrono 0.4.45 implementation by the ignored test \
timefmt::tests::regenerate_timefmt_golden. All inputs are synthetic. Once the \
implementation no longer uses chrono, do not regenerate: the file exists to prove \
the new implementation produces the same bytes.";
const LIBRARY: &str = "chrono 0.4.45";

/// Last second of the latest UTC instant the current library represents
/// (year 262142-12-31T23:59:59).
const LIB_MAX_SECS: i64 = 8_210_266_876_799;
/// First second of the earliest representable instant (year -262143-01-01).
const LIB_MIN_SECS: i64 = -8_334_601_228_800;

const INSTANTS: &[(i64, u32)] = &[
    (0, 0),
    (0, 1_000_000),
    (0, 999_000_000),
    (0, 1_000),
    (0, 1),
    (0, 999_999_999),
    (0, 500_000_000),
    (0, 120_000_000),
    (0, 100),
    (0, 10_000),
    (-1, 0),
    (-1, 500_000_000),
    (723_168_000, 0),
    (1_792_432_800, 0),
    (1_792_430_400, 0),
    (1_792_432_800, 123_456_789),
    (253_402_300_799, 0),
    (253_402_300_799, 999_999_999),
    (253_402_300_800, 0),
    (-62_167_219_200, 0),
    (-62_167_219_201, 0),
    (-62_135_596_800, 0),
    (-30_610_224_000, 0),
    (LIB_MAX_SECS, 0),
    (LIB_MAX_SECS, 999_999_999),
    (LIB_MAX_SECS + 1, 0),
    (LIB_MIN_SECS, 0),
    (LIB_MIN_SECS - 1, 0),
    (i64::MAX, 0),
    (i64::MIN, 0),
    // Leap-second encoding: nanos >= 1e9 on a second ending in :59.
    (59, 1_000_000_000),
    (59, 1_500_000_000),
    (59, 1_999_999_999),
    (59, 2_000_000_000),
    (60, 1_000_000_000),
    (1_483_228_799, 1_000_000_000),
    (0, u32::MAX),
];

const DATES: &[Ymd] = &[
    (2026, 1, 5),
    (2026, 12, 31),
    (2024, 2, 29),
    (2023, 2, 29),
    (1900, 2, 29),
    (2000, 2, 29),
    (2026, 0, 1),
    (2026, 13, 1),
    (2026, 1, 0),
    (2026, 1, 32),
    (2026, 4, 31),
    (2026, 4, 30),
    (1899, 12, 31),
    (1900, 1, 1),
    (2100, 12, 31),
    (2101, 1, 1),
    (1970, 1, 1),
    (1969, 12, 31),
    (1, 1, 1),
    (0, 1, 1),
    (0, 12, 31),
    (-1, 1, 1),
    (-1, 12, 31),
    (-10_000, 1, 1),
    (999, 1, 1),
    (99, 1, 1),
    (9999, 12, 31),
    (10_000, 1, 1),
    (99_999, 12, 31),
    (262_142, 12, 31),
    (262_143, 1, 1),
    (-262_143, 1, 1),
    (-262_144, 12, 31),
    (i32::MAX, 1, 1),
    (i32::MIN, 1, 1),
    (2026, u32::MAX, 1),
    (2026, 1, u32::MAX),
];

const EXTRA_WEEK_DATES: &[Ymd] = &[(2020, 12, 31), (2021, 1, 3), (2021, 1, 4), (2026, 12, 28)];

const HMS: &[(u32, u32, u32)] = &[
    (0, 0, 0),
    (12, 0, 0),
    (23, 59, 59),
    (24, 0, 0),
    (23, 60, 0),
    (23, 59, 60),
];

const DASHED: &[&str] = &[
    "2026-01-05",
    "2026-1-5",
    "2026-01-5",
    "2026-1-05",
    "2026-001-005",
    " 2026-01-05",
    "2026-01-05 ",
    "  2026-01-05  ",
    "\t2026-01-05",
    "2026-01-05\t",
    "\n2026-01-05",
    "2026-01-05\n",
    "2026 -01-05",
    "2026- 01-05",
    "2026-01- 05",
    "2026-01 -05",
    "2026-01-\t05",
    "2026-01-\n05",
    "2026 - 01 - 05",
    "+2026-01-05",
    "-2026-01-05",
    "-0001-01-01",
    "+0000-01-01",
    "-0000-01-01",
    "0000-01-01",
    "02026-01-05",
    "002026-01-05",
    "10000-01-01",
    "+10000-01-01",
    "999-01-01",
    "99-01-01",
    "0-01-01",
    "262142-12-31",
    "262143-01-01",
    "-262143-01-01",
    "-262144-12-31",
    "2024-02-29",
    "2023-02-29",
    "1900-02-29",
    "2000-02-29",
    "2026-00-05",
    "2026-13-05",
    "2026-01-00",
    "2026-01-32",
    "2026-04-31",
    "1899-12-31",
    "1900-01-01",
    "2100-12-31",
    "2101-01-01",
    "2026-01-05T00:00:00",
    "2026-01-05x",
    "2026-01-05-",
    "2026-01-05 12:00",
    "",
    " ",
    "2026",
    "2026-01",
    "2026-01-",
    "-01-05",
    "2026/01/05",
    "2026.01.05",
    "2026_01_05",
    "20260105",
    "2026--01-05",
    "2026-+01-05",
    "2026-01-+5",
    "2026-0x1-05",
    "\u{ff12}\u{ff10}\u{ff12}\u{ff16}-01-05",
    "\u{0662}\u{0660}\u{0662}\u{0666}-01-05",
    "2026-\u{0660}1-05",
    "2026\u{2010}01\u{2010}05",
    "2026\u{00a0}-01-05",
    "\u{00a0}2026-01-05",
    "99999999999999999999-01-05",
    "2026-99999999999999999999-05",
    "2026-01-99999999999999999999",
    "0000000000000000002026-01-05",
    "2026-0000000001-0000000005",
];

const COMPACT: &[&str] = &[
    "20260105",
    "2026015",
    "202601050",
    "2026O105",
    "abcdefgh",
    "00000000",
    "20260230",
    "20240229",
    "20230229",
    "20261301",
    "20260100",
    "",
    "2026",
    "202601",
    "2026-01-05",
    " 20260105",
    "20260105 ",
    "+20260105",
    "-20260105",
    "99991231",
    "100000101",
    "2026 0105",
    "2026\u{ff10}105",
];

const RFC3339: &[&str] = &[
    "2026-01-05T10:20:30Z",
    "2026-01-05T10:20:30z",
    "2026-01-05t10:20:30Z",
    "2026-01-05 10:20:30Z",
    "2026-01-05_10:20:30Z",
    "2026-01-05T10:20:30+00:00",
    "2026-01-05T10:20:30-00:00",
    "2026-01-05T10:20:30+02:00",
    "2026-01-05T10:20:30-05:30",
    "2026-01-05T10:20:30+23:59",
    "2026-01-05T10:20:30-23:59",
    "2026-01-05T10:20:30+24:00",
    "2026-01-05T10:20:30+02:60",
    "2026-01-05T10:20:30+0200",
    "2026-01-05T10:20:30+02",
    "2026-01-05T10:20:30.1Z",
    "2026-01-05T10:20:30.123Z",
    "2026-01-05T10:20:30.123456Z",
    "2026-01-05T10:20:30.123456789Z",
    "2026-01-05T10:20:30.123456789012Z",
    "2026-01-05T10:20:30.120Z",
    "2026-01-05T10:20:30.000Z",
    "2026-01-05T10:20:30.Z",
    "2026-01-05T10:20:30,5Z",
    "2026-01-05T10:20:30.5+02:00",
    "2026-01-05T23:59:60Z",
    "2016-12-31T23:59:60Z",
    "2016-12-31T23:59:60.5Z",
    "2026-01-05T10:20:60Z",
    "2026-01-05T10:20:61Z",
    "2026-01-05T24:00:00Z",
    "2026-01-05T10:20Z",
    "2026-01-05T10:20:30",
    "2026-01-05",
    "2026-1-5T10:20:30Z",
    "2026-01-05T1:2:3Z",
    "1969-12-31T23:59:59Z",
    "1970-01-01T00:00:00Z",
    "0000-01-01T00:00:00Z",
    "0001-01-01T00:00:00Z",
    "9999-12-31T23:59:59Z",
    "9999-12-31T23:59:59-01:00",
    "0000-01-01T00:00:00+01:00",
    "10000-01-01T00:00:00Z",
    "+2026-01-05T10:20:30Z",
    "-0001-01-01T00:00:00Z",
    "2026-02-29T10:20:30Z",
    "2024-02-29T10:20:30Z",
    "2026-01-05T10:20:30Zx",
    "2026-01-05T10:20:30Z ",
    " 2026-01-05T10:20:30Z",
    "2026-01-05T10:20:30+02:00 ",
    "",
];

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

const INSTANT_DAY_SHIFTS: &[(i64, u32, i64)] = &[
    (1_792_432_800, 0, 0),
    (1_792_432_800, 0, 1),
    (1_792_432_800, 0, 30),
    (1_792_432_800, 0, 366),
    (1_792_432_800, 0, -1),
    (1_792_432_800, 123_456_789, 6),
    (0, 0, 1),
    (0, 0, 719_528),
    (0, 0, 719_529),
    (0, 0, 96_465_292),
    (0, 0, 96_465_293),
    (0, 0, -95_026_236),
    (0, 0, -95_026_237),
    (LIB_MIN_SECS, 0, 1),
    (LIB_MAX_SECS, 0, -1),
    (0, 0, 106_751_991_167_300),
    (0, 0, 106_751_991_167_301),
    (0, 0, i64::MAX),
    (0, 0, i64::MIN),
    (59, 1_000_000_000, 1),
    (i64::MAX, 0, 0),
];

const WITH_DAY: &[(Ymd, u32)] = &[
    ((2026, 3, 15), 1),
    ((2026, 3, 15), 31),
    ((2026, 2, 15), 28),
    ((2026, 2, 15), 29),
    ((2024, 2, 15), 29),
    ((2026, 4, 15), 31),
    ((2026, 1, 15), 0),
    ((2026, 1, 15), 32),
    ((-262_143, 1, 15), 1),
    ((2026, 2, 30), 1),
];

const PRED: &[Ymd] = &[
    (2026, 1, 1),
    (2026, 3, 1),
    (2024, 3, 1),
    (2023, 3, 1),
    (1970, 1, 1),
    (1, 1, 1),
    (0, 1, 1),
    (-262_143, 1, 2),
    (-262_143, 1, 1),
    (2026, 2, 30),
];

const DAY_SHIFTS: &[(Ymd, u64)] = &[
    ((2026, 1, 5), 0),
    ((2026, 1, 5), 1),
    ((2026, 1, 5), 2),
    ((2026, 1, 5), 7),
    ((2026, 1, 5), 14),
    ((2026, 1, 5), 365),
    ((2026, 1, 5), 366),
    ((2024, 3, 1), 1),
    ((2024, 2, 28), 1),
    ((2026, 12, 31), 1),
    ((2026, 1, 5), 95_005_778),
    ((2026, 1, 5), 95_005_779),
    ((2026, 1, 5), 96_485_750),
    ((2026, 1, 5), 96_485_751),
    ((-262_143, 1, 1), 1),
    ((262_142, 12, 31), 1),
    ((2026, 1, 5), 2_147_483_647),
    ((2026, 1, 5), 2_147_483_648),
    ((2026, 1, 5), u64::MAX),
    ((2026, 2, 30), 1),
];

fn ymd_json(value: Option<Ymd>) -> Value {
    value.map_or(Value::Null, |(y, m, d)| json!([y, m, d]))
}

fn pair_json(value: Option<(i64, u32)>) -> Value {
    value.map_or(Value::Null, |(s, n)| json!([s, n]))
}

/// One golden table: `input` documents the shape of every row's `in`.
fn table(name: &str, input: &str, rows: Vec<Value>) -> Value {
    json!({"name": name, "input": input, "rows": rows})
}

fn row(input: Value, out: Value) -> Value {
    json!({"in": input, "out": out})
}

const INSTANT_IN: &str = "[unix_secs, nanos]";
const DATE_IN: &str = "[year, month, day]";
const TEXT_IN: &str = "input string";

fn instant_table(name: &str, f: impl Fn(i64, u32) -> Value) -> Value {
    let rows = INSTANTS
        .iter()
        .map(|&(s, n)| row(json!([s, n]), f(s, n)))
        .collect();
    table(name, INSTANT_IN, rows)
}

fn instant_tables() -> Vec<Value> {
    let shifts = INSTANT_DAY_SHIFTS
        .iter()
        .map(|&(s, n, days)| {
            row(
                json!([s, n, days]),
                pair_json(instant_minus_days(s, n, days)),
            )
        })
        .collect();
    vec![
        instant_table("instant_from_unix", |s, n| {
            pair_json(instant_from_unix(s, n))
        }),
        instant_table("rfc3339_auto", |s, n| json!(rfc3339_auto(s, n))),
        instant_table("rfc3339_secs_z", |s, n| json!(rfc3339_secs_z(s, n))),
        instant_table("rfc3339_millis_z", |s, n| json!(rfc3339_millis_z(s, n))),
        instant_table("rfc3339_micros_z", |s, n| json!(rfc3339_micros_z(s, n))),
        instant_table("instant_day", |s, n| json!(instant_day(s, n))),
        instant_table("instant_day_compact", |s, n| {
            json!(instant_day_compact(s, n))
        }),
        instant_table("instant_checkpoint_stamp", |s, n| {
            json!(instant_checkpoint_stamp(s, n))
        }),
        instant_table("instant_date", |s, n| ymd_json(instant_date(s, n))),
        table("instant_minus_days", "[unix_secs, nanos, days]", shifts),
    ]
}

fn week_dates() -> Vec<Ymd> {
    let mut dates: Vec<Ymd> = (2019..=2027)
        .flat_map(|y| [(y, 1, 1), (y, 12, 31)])
        .collect();
    dates.extend_from_slice(EXTRA_WEEK_DATES);
    dates.extend_from_slice(DATES);
    dates
}

fn date_table(name: &str, dates: &[Ymd], f: impl Fn(Ymd) -> Value) -> Value {
    let rows = dates
        .iter()
        .map(|&(y, m, d)| row(json!([y, m, d]), f((y, m, d))))
        .collect();
    table(name, DATE_IN, rows)
}

fn date_tables() -> Vec<Value> {
    let hms_rows = DATES
        .iter()
        .flat_map(|&ymd| HMS.iter().map(move |&hms| (ymd, hms)))
        .map(|((y, m, d), (h, mi, s))| {
            let out = date_at_hms_unix((y, m, d), h, mi, s);
            row(json!([[y, m, d], [h, mi, s]]), json!(out))
        })
        .collect();
    let weeks = week_dates();
    vec![
        date_table("date_is_valid", DATES, |d| json!(date_is_valid(d))),
        date_table("date_ymd", DATES, |d| json!(date_ymd(d))),
        date_table("date_display", DATES, |d| json!(date_display(d))),
        table(
            "date_at_hms_unix",
            "[[year, month, day], [hour, minute, second]]",
            hms_rows,
        ),
        date_table("date_iso_week", &weeks, |d| {
            date_iso_week(d).map_or(Value::Null, |(y, w)| json!([y, w]))
        }),
        date_table("date_weekday_from_monday", &weeks, |d| {
            json!(date_weekday_from_monday(d))
        }),
    ]
}

fn date_shift_tables() -> Vec<Value> {
    let with_day = WITH_DAY
        .iter()
        .map(|&((y, m, d), day)| {
            row(
                json!([[y, m, d], day]),
                ymd_json(date_with_day((y, m, d), day)),
            )
        })
        .collect();
    let shift = |f: fn(Ymd, u64) -> Option<Ymd>| -> Vec<Value> {
        DAY_SHIFTS
            .iter()
            .map(|&((y, m, d), days)| row(json!([[y, m, d], days]), ymd_json(f((y, m, d), days))))
            .collect()
    };
    vec![
        date_table("date_pred", PRED, |d| ymd_json(date_pred(d))),
        table("date_with_day", "[[year, month, day], day]", with_day),
        table(
            "date_plus_days",
            "[[year, month, day], days]",
            shift(date_plus_days),
        ),
        table(
            "date_minus_days",
            "[[year, month, day], days]",
            shift(date_minus_days),
        ),
    ]
}

fn text_table(name: &str, inputs: &[&str], f: impl Fn(&str) -> Value) -> Value {
    let rows = inputs.iter().map(|&s| row(json!(s), f(s))).collect();
    table(name, TEXT_IN, rows)
}

fn parse_tables() -> Vec<Value> {
    vec![
        text_table("parse_ymd_dashed", DASHED, |s| {
            ymd_json(parse_ymd_dashed(s))
        }),
        text_table("parse_ymd_compact", COMPACT, |s| {
            match parse_ymd_compact(s) {
                Ok((y, m, d)) => json!({"ok": [y, m, d]}),
                Err(message) => json!({"err": message}),
            }
        }),
        text_table("parse_rfc3339", RFC3339, |s| {
            parse_rfc3339(s).map_or(Value::Null, |(secs, n, off)| json!([secs, n, off]))
        }),
        text_table("rfc3339_reformat", RFC3339, |s| json!(rfc3339_reformat(s))),
    ]
}

/// Tables added when loomem-server dropped chrono: the expressions it
/// evaluated that the tables above do not cover, and a client reference
/// time carried through the parse into every read the server made of it.
fn server_tables() -> Vec<Value> {
    let pairs = DAY_PAIRS
        .iter()
        .map(|&((ly, lm, ld), (ey, em, ed))| {
            let out = server::date_days_between((ly, lm, ld), (ey, em, ed));
            row(json!([[ly, lm, ld], [ey, em, ed]]), json!(out))
        })
        .collect();
    let references: Vec<&str> = RFC3339.iter().chain(RFC3339_EXTRA).copied().collect();
    vec![
        instant_table("instant_millis", |s, n| json!(server::instant_millis(s, n))),
        instant_table("instant_debug", |s, n| json!(server::instant_debug(s, n))),
        instant_table("instant_serde", |s, n| json!(server::instant_serde(s, n))),
        table(
            "date_days_between",
            "[[year, month, day], [year, month, day]]",
            pairs,
        ),
        text_table("parse_rfc3339_extra", RFC3339_EXTRA, |s| {
            parse_rfc3339(s).map_or(Value::Null, |(secs, n, off)| json!([secs, n, off]))
        }),
        text_table("reference_chain", &references, server::reference_chain),
    ]
}

fn golden_tables() -> Vec<Value> {
    let mut tables = instant_tables();
    tables.extend(date_tables());
    tables.extend(date_shift_tables());
    tables.extend(parse_tables());
    tables.extend(server_tables());
    tables
}

/// Pretty top level, one compact line per row, so diffs stay readable.
fn render(tables: &[Value]) -> String {
    let mut out = format!("{{\n  \"_comment\": {},\n", json!(COMMENT));
    out.push_str(&format!(
        "  \"library\": {},\n  \"tables\": [\n",
        json!(LIBRARY)
    ));
    let blocks: Vec<String> = tables
        .iter()
        .map(|t| {
            let rows = t["rows"].as_array().expect("rows array");
            let lines: Vec<String> = rows.iter().map(|r| format!("        {r}")).collect();
            format!(
                "    {{\n      \"name\": {},\n      \"input\": {},\n      \"rows\": [\n{}\n      ]\n    }}",
                t["name"],
                t["input"],
                lines.join(",\n")
            )
        })
        .collect();
    out.push_str(&blocks.join(",\n"));
    out.push_str("\n  ]\n}\n");
    out
}

fn main() -> std::io::Result<()> {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: timefmt-golden-gen <out.json>");
        std::process::exit(2);
    };
    let tables = golden_tables();
    assert!(
        tables.iter().all(|t| !t["rows"].as_array().expect("rows").is_empty()),
        "every table has rows"
    );
    std::fs::write(path, render(&tables))
}
