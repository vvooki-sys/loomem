//! Deterministic no-panic tests: every parser and formatter is fed arbitrary
//! and hostile input, and every arithmetic function extreme values. Results
//! must be `None`/`Err` or self-consistent, never a panic or a wrapped value.
//! The generator is a fixed-seed xorshift, so every run checks the same cases.

use super::*;

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }
}

/// ASCII the parsers react to, plus multi-byte, invisible and lookalike characters.
const PIECES: &[&str] = &[
    "0", "1", "2", "5", "9", "-", "+", ":", ".", ",", "T", "t", "Z", "z", " ", "\t", "\n", "\0",
    "x", "é", "€", "𝟘", "\u{a0}", "\u{2212}", "\u{2010}", "\u{ff12}", "\u{0662}", "\u{200b}",
];

const TEMPLATES: &[&str] = &[
    "2026-01-05",
    "20260105",
    "2026-01-05T10:20:30.123456789+02:00",
    "2016-12-31T23:59:60.5Z",
    "2026-01-05T10:20:30\u{2212}05:30",
    "1800-02-29",
    "22000229",
];

const ERRORS: &[&str] = &[
    "input is out of range",
    "input contains invalid characters",
    "premature end of input",
    "trailing input",
];

/// Calls every parser on `input` and checks what each one accepted.
fn check_parsers(input: &str) {
    if let Some(date) = parse_ymd_dashed(input) {
        assert!(date_is_valid(date), "{input:?}");
    }
    match parse_ymd_compact(input) {
        Ok(date) => assert!(date_is_valid(date), "{input:?}"),
        Err(message) => assert!(ERRORS.contains(&message.as_str()), "{input:?}: {message}"),
    }
    let parsed = parse_rfc3339(input);
    let reformatted = rfc3339_reformat(input);
    assert_eq!(parsed.is_some(), reformatted.is_some(), "{input:?}");
    if let (Some(value), Some(text)) = (parsed, reformatted) {
        assert!(instant_from_unix(value.0, value.1).is_some(), "{input:?}");
        assert_eq!(parse_rfc3339(&text), Some(value), "{input:?} -> {text}");
    }
}

#[test]
fn parsers_survive_random_strings() {
    let mut rng = XorShift(0x9e37_79b9_7f4a_7c15);
    for _ in 0..30_000 {
        let len = rng.below(40);
        let input: String = (0..len).map(|_| PIECES[rng.below(PIECES.len())]).collect();
        check_parsers(&input);
    }
}

#[test]
fn parsers_survive_any_piece_at_every_position_of_valid_input() {
    for template in TEMPLATES {
        check_parsers(template);
        let boundaries = template
            .char_indices()
            .map(|(at, _)| at)
            .chain([template.len()]);
        for at in boundaries {
            for piece in PIECES {
                let inserted = format!("{}{piece}{}", &template[..at], &template[at..]);
                check_parsers(&inserted);
                if at < template.len() {
                    let next = template[at..].chars().next().unwrap().len_utf8();
                    let replaced = format!("{}{piece}{}", &template[..at], &template[at + next..]);
                    check_parsers(&replaced);
                }
            }
        }
    }
}

#[test]
fn parsers_survive_long_and_extreme_numbers() {
    let huge = [
        "9223372036854775807",
        "9223372036854775808",
        "18446744073709551615",
        "18446744073709551616",
        "170141183460469231731687303715884105727",
        "340282366920938463463374607431768211456",
    ];
    let long_digits = "9".repeat(10_000);
    let long_mixed = "2026-01-05T".repeat(1_000);
    let mut inputs = vec![
        String::new(),
        long_digits.clone(),
        format!("-{long_digits}"),
        format!("+{long_digits}-01-01"),
        long_mixed,
        "\0".repeat(64),
        "2026-01-05\0".into(),
        "2026\0-01-05".into(),
        "-".repeat(100),
        "+".repeat(100),
    ];
    for number in huge {
        for sign in ["", "+", "-"] {
            inputs.push(format!("{sign}{number}-01-05"));
            inputs.push(format!("{sign}{number}0105"));
            inputs.push(format!("2026-{sign}{number}-05"));
            inputs.push(format!("2026-01-{sign}{number}"));
            inputs.push(format!("2026-01-05T10:20:30.{number}Z"));
            inputs.push(format!("2026-01-05T10:20:30{sign}{number}"));
        }
    }
    for input in &inputs {
        check_parsers(input);
    }
}

const SECONDS: &[i64] = &[
    i64::MIN,
    i64::MIN + 1,
    -8_334_601_228_801,
    -8_334_601_228_800,
    -1,
    0,
    59,
    8_210_266_876_799,
    8_210_266_876_800,
    i64::MAX - 1,
    i64::MAX,
];

const NANOS: &[u32] = &[
    0,
    1,
    999_999_999,
    1_000_000_000,
    1_999_999_999,
    2_000_000_000,
    u32::MAX,
];

const DAY_COUNTS: &[i64] = &[
    i64::MIN,
    i64::MIN + 1,
    -106_751_991_167_301,
    -1,
    0,
    1,
    106_751_991_167_301,
    i64::MAX,
];

#[test]
fn instant_functions_are_checked_at_the_extremes() {
    for &secs in SECONDS {
        for &nanos in NANOS {
            let valid = instant_from_unix(secs, nanos).is_some();
            for text in [
                rfc3339_auto(secs, nanos),
                rfc3339_secs_z(secs, nanos),
                rfc3339_millis_z(secs, nanos),
                rfc3339_micros_z(secs, nanos),
                instant_day(secs, nanos),
                instant_day_compact(secs, nanos),
                instant_checkpoint_stamp(secs, nanos),
            ] {
                assert_eq!(text.is_some(), valid, "{secs} {nanos}");
            }
            assert_eq!(instant_date(secs, nanos).is_some(), valid);
            for &days in DAY_COUNTS {
                check_instant_shift(secs, nanos, days);
            }
        }
    }
}

/// A shifted instant is either `None` or exactly `secs - days * 86400`
/// (computed without overflow), give or take the leap-second carry.
fn check_instant_shift(secs: i64, nanos: u32, days: i64) {
    let Some((shifted, shifted_nanos)) = instant_minus_days(secs, nanos, days) else {
        return;
    };
    assert!(instant_from_unix(secs, nanos).is_some());
    assert!(instant_from_unix(shifted, shifted_nanos).is_some());
    let exact = i128::from(secs) - i128::from(days) * 86_400;
    let carry = i128::from(nanos >= 1_000_000_000 && days > 0);
    assert_eq!(i128::from(shifted), exact + carry, "{secs} {nanos} {days}");
}

const YEARS: &[i32] = &[
    1800,
    2200,
    i32::MIN,
    -262_144,
    -262_143,
    -1,
    0,
    1,
    2026,
    262_142,
    262_143,
    i32::MAX,
];
const MONTHS: &[u32] = &[0, 1, 2, 12, 13, u32::MAX];
const DAYS: &[u32] = &[0, 1, 28, 29, 31, 32, u32::MAX];
const SHIFTS: &[u64] = &[0, 1, 1 << 31, 1 << 62, (1 << 63) - 1, 1 << 63, u64::MAX];

#[test]
fn date_functions_are_checked_at_the_extremes() {
    for &year in YEARS {
        for &month in MONTHS {
            for &day in DAYS {
                check_date((year, month, day));
            }
        }
    }
}

fn check_date(date: Ymd) {
    let valid = date_is_valid(date);
    assert_eq!(date_ymd(date).is_some(), valid);
    assert_eq!(date_display(date).is_some(), valid);
    assert_eq!(date_iso_week(date).is_some(), valid);
    assert_eq!(date_weekday_from_monday(date).is_some(), valid);
    for (h, m, s) in [
        (0, 0, 0),
        (23, 59, 59),
        (24, 0, 0),
        (0, 60, 0),
        (0, 0, 60),
        (u32::MAX, u32::MAX, u32::MAX),
    ] {
        let at = date_at_hms_unix(date, h, m, s);
        assert_eq!(
            at.is_some(),
            valid && h < 24 && m < 60 && s < 60,
            "{date:?} {h}:{m}:{s}"
        );
    }
    for day in [0, 1, 31, u32::MAX] {
        if let Some(changed) = date_with_day(date, day) {
            assert!(valid && date_is_valid(changed));
        }
    }
    let Some(start) = date_at_hms_unix(date, 0, 0, 0) else {
        return;
    };
    let pred = date_pred(date);
    for &shift in SHIFTS {
        for (shifted, sign) in [
            (date_plus_days(date, shift), 1),
            (date_minus_days(date, shift), -1),
        ] {
            if let Some(result) = shifted {
                let end = i128::from(date_at_hms_unix(result, 0, 0, 0).unwrap());
                let exact = i128::from(start) + sign * i128::from(shift) * 86_400;
                assert_eq!(end, exact, "{date:?} {sign} {shift}");
            }
        }
    }
    if let Some(previous) = pred {
        assert_eq!(date_at_hms_unix(previous, 0, 0, 0), Some(start - 86_400));
    }
}

#[test]
fn minus_sign_offset_and_non_leap_centuries() {
    // U+2212 MINUS SIGN is accepted in an offset and prints as `-`.
    let input = "2026-01-05T10:20:30\u{2212}05:30";
    assert_eq!(
        parse_rfc3339(input).map(|(_, _, offset)| offset),
        Some(-19_800)
    );
    assert_eq!(
        rfc3339_reformat(input).as_deref(),
        Some("2026-01-05T10:20:30-05:30")
    );
    // A century year not divisible by 400 has no 29 February.
    for (year, text, compact) in [
        (1800, "1800-02-29", "18000229"),
        (2200, "2200-02-29", "22000229"),
    ] {
        assert!(!date_is_valid((year, 2, 29)));
        assert_eq!(parse_ymd_dashed(text), None);
        assert_eq!(
            parse_ymd_compact(compact),
            Err("input is out of range".into())
        );
        assert_eq!(parse_rfc3339(&format!("{text}T00:00:00Z")), None);
    }
}
