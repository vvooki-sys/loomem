//! Deterministic date resolution: converts human-relative temporal references
//! (e.g. "yesterday", "last Friday", "3 dni temu") into absolute dates.
//!
//! Used by the consolidation pipeline to anchor events in time.
//! Pure Rust, zero LLM cost. Supports Polish and English.

use crate::timefmt::{self, Ymd};
use regex::Regex;
use std::sync::LazyLock;

// ── Absolute date patterns ──────────────────────────────────────────

static RE_ISO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").unwrap());

static RE_DOTTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{1,2})\.(\d{1,2})\.(\d{4})$").unwrap());

// LongMemEval format: "2023/12/15" or "2023/12/15 (Fri) 14:30"
static RE_SLASHED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{4})/(\d{1,2})/(\d{1,2})\b").unwrap());

static RE_POLISH_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{1,2})\s+(stycznia|lutego|marca|kwietnia|maja|czerwca|lipca|sierpnia|wrze[śs]nia|pa[źz]dziernika|listopada|grudnia)(?:\s+(\d{4}))?$").unwrap()
});

static RE_ENGLISH_DATE_ALT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(january|february|march|april|may|june|july|august|september|october|november|december)\s+(\d{1,2})(?:\s*,?\s*(\d{4}))?$").unwrap()
});

// ── Relative date patterns ──────────────────────────────────────────

static RE_N_DAYS_AGO_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)\s+days?\s+ago$").unwrap());

static RE_N_WEEKS_AGO_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)\s+weeks?\s+ago$").unwrap());

static RE_N_MONTHS_AGO_EN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)\s+months?\s+ago$").unwrap());

static RE_N_DNI_TEMU: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)\s+(?:dzień|dnia|dni)\s+temu$").unwrap());

static RE_N_TYGODNI_TEMU: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d+)\s+(?:tygodnie|tygodnia|tygodni|tydzień)\s+temu$").unwrap()
});

// Polish `ą` (miesiąc = 1, miesiące = 2-4), `ę` (miesięcy = 5+), `e` (colloquial miesiec).
static RE_N_MIESIECY_TEMU: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)\s+miesi[ąęe]c(?:y|e|a|)\s+temu$").unwrap());

static RE_LAST_WEEKDAY_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^last\s+(monday|tuesday|wednesday|thursday|friday|saturday|sunday)$").unwrap()
});

static RE_LAST_WEEKDAY_PL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^w\s+zesz[łl][yą]\s+(poniedzia[łl]ek|wtorek|[śs]rod[ęe]|czwartek|pi[ąa]tek|sobot[ęe]|niedziel[ęe])$").unwrap()
});

// ── Month name lookups ──────────────────────────────────────────────

fn parse_polish_month(name: &str) -> Option<u32> {
    match name {
        "stycznia" => Some(1),
        "lutego" => Some(2),
        "marca" => Some(3),
        "kwietnia" => Some(4),
        "maja" => Some(5),
        "czerwca" => Some(6),
        "lipca" => Some(7),
        "sierpnia" => Some(8),
        "września" | "wrzesnia" => Some(9),
        "października" | "pazdziernika" => Some(10),
        "listopada" => Some(11),
        "grudnia" => Some(12),
        _ => None,
    }
}

fn parse_english_month(name: &str) -> Option<u32> {
    match name {
        "january" => Some(1),
        "february" => Some(2),
        "march" => Some(3),
        "april" => Some(4),
        "may" => Some(5),
        "june" => Some(6),
        "july" => Some(7),
        "august" => Some(8),
        "september" => Some(9),
        "october" => Some(10),
        "november" => Some(11),
        "december" => Some(12),
        _ => None,
    }
}

/// Day of the week counted from Monday = 0.
fn parse_weekday_en(name: &str) -> Option<u32> {
    match name {
        "monday" => Some(0),
        "tuesday" => Some(1),
        "wednesday" => Some(2),
        "thursday" => Some(3),
        "friday" => Some(4),
        "saturday" => Some(5),
        "sunday" => Some(6),
        _ => None,
    }
}

fn parse_weekday_pl(name: &str) -> Option<u32> {
    let normalized = name
        .replace('ł', "l")
        .replace('ś', "s")
        .replace('ą', "a")
        .replace('ę', "e");
    match normalized.as_str() {
        "poniedzialek" => Some(0),
        "wtorek" => Some(1),
        "srode" | "sroda" => Some(2),
        "czwartek" => Some(3),
        "piatek" => Some(4),
        "sobote" | "sobota" => Some(5),
        "niedziele" | "niedziela" => Some(6),
        _ => None,
    }
}

/// Find the most recent past occurrence of a weekday (Monday = 0), strictly
/// before anchor. If anchor IS that weekday, returns 7 days ago (previous week).
fn last_weekday(anchor: Ymd, target_wd: u32) -> Option<Ymd> {
    let anchor_wd = timefmt::date_weekday_from_monday(anchor)?;
    let days_back = if anchor_wd >= target_wd {
        let diff = anchor_wd - target_wd;
        if diff == 0 {
            7
        } else {
            diff
        }
    } else {
        7 - (target_wd - anchor_wd)
    };
    timefmt::date_minus_days(anchor, u64::from(days_back))
}

/// Resolve nearest past named month+day relative to anchor.
/// "March 15" on March 10 → previous year's March 15.
fn resolve_month_day(month: u32, day: u32, anchor: Ymd) -> Option<Ymd> {
    // Try current year first
    if let Some(date) = valid_date(anchor.0, month, day) {
        if date <= anchor {
            return Some(date);
        }
    }
    // Try previous year
    valid_date(anchor.0 - 1, month, day)
}

fn valid_date(year: i32, month: u32, day: u32) -> Option<Ymd> {
    let date = (year, month, day);
    timefmt::date_is_valid(date).then_some(date)
}

// ── Public API ──────────────────────────────────────────────────────

/// Resolve a human-relative temporal reference to an absolute date.
///
/// Returns `None` for unrecognizable or fuzzy expressions ("recently", "soon").
///
/// # Arguments
/// - `raw`: verbatim temporal reference from text (e.g. "yesterday", "2026-03-15", "w zeszły piątek")
/// - `anchor`: reference date (typically the session/conversation date);
///   an invalid calendar date resolves nothing
pub fn resolve_date(raw: &str, anchor: Ymd) -> Option<Ymd> {
    resolve_from_valid_anchor(raw, valid_date(anchor.0, anchor.1, anchor.2)?)
}

fn resolve_from_valid_anchor(raw: &str, anchor: Ymd) -> Option<Ymd> {
    let normalized = raw.trim().to_lowercase();
    let s = normalized.as_str();

    // ── Absolute dates ──

    // ISO: 2026-03-15
    if let Some(caps) = RE_ISO.captures(s) {
        let y: i32 = caps[1].parse().ok()?;
        let m: u32 = caps[2].parse().ok()?;
        let d: u32 = caps[3].parse().ok()?;
        return valid_date(y, m, d);
    }

    // Dotted: 15.03.2026
    if let Some(caps) = RE_DOTTED.captures(s) {
        let d: u32 = caps[1].parse().ok()?;
        let m: u32 = caps[2].parse().ok()?;
        let y: i32 = caps[3].parse().ok()?;
        return valid_date(y, m, d);
    }

    // Slashed (LongMemEval): "2023/12/15" or "2023/12/15 (Fri) 14:30"
    if let Some(caps) = RE_SLASHED.captures(s) {
        let y: i32 = caps[1].parse().ok()?;
        let m: u32 = caps[2].parse().ok()?;
        let d: u32 = caps[3].parse().ok()?;
        return valid_date(y, m, d);
    }

    // Polish named: "15 marca 2026" or "15 marca"
    if let Some(caps) = RE_POLISH_DATE.captures(s) {
        let d: u32 = caps[1].parse().ok()?;
        let m = parse_polish_month(&caps[2])?;
        if let Some(year_str) = caps.get(3) {
            let y: i32 = year_str.as_str().parse().ok()?;
            return valid_date(y, m, d);
        }
        return resolve_month_day(m, d, anchor);
    }

    // English: "March 15, 2026" or "March 15"
    if let Some(caps) = RE_ENGLISH_DATE_ALT.captures(s) {
        let m = parse_english_month(&caps[1])?;
        let d: u32 = caps[2].parse().ok()?;
        if let Some(year_str) = caps.get(3) {
            let y: i32 = year_str.as_str().parse().ok()?;
            return valid_date(y, m, d);
        }
        return resolve_month_day(m, d, anchor);
    }

    // ── Simple relative ──

    match s {
        "today" | "dziś" | "dzisiaj" | "dzis" => return Some(anchor),
        "yesterday" | "wczoraj" => return timefmt::date_minus_days(anchor, 1),
        "day before yesterday" | "przedwczoraj" => return timefmt::date_minus_days(anchor, 2),
        "tomorrow" | "jutro" => return timefmt::date_plus_days(anchor, 1),
        _ => {}
    }

    // "last week" / "w zeszłym tygodniu" → Monday of previous week
    if s == "last week" || s == "w zeszłym tygodniu" || s == "w zeszlym tygodniu" {
        return timefmt::date_weekday_from_monday(anchor)
            .and_then(|weekday| timefmt::date_minus_days(anchor, u64::from(weekday) + 7));
    }

    // "last month" / "w zeszłym miesiącu"
    if s == "last month" || s == "w zeszłym miesiącu" || s == "w zeszlym miesiacu" {
        let prev = if anchor.1 == 1 {
            valid_date(anchor.0 - 1, 12, 1)
        } else {
            valid_date(anchor.0, anchor.1 - 1, 1)
        };
        return prev;
    }

    // ── N units ago ──

    // English: "3 days ago"
    if let Some(caps) = RE_N_DAYS_AGO_EN.captures(s) {
        let n: u64 = caps[1].parse().ok()?;
        return timefmt::date_minus_days(anchor, n);
    }

    // English: "2 weeks ago"
    if let Some(caps) = RE_N_WEEKS_AGO_EN.captures(s) {
        let n: u64 = caps[1].parse().ok()?;
        return weeks_ago(anchor, n);
    }

    // English: "3 months ago"
    if let Some(caps) = RE_N_MONTHS_AGO_EN.captures(s) {
        let n: u32 = caps[1].parse().ok()?;
        return subtract_months(anchor, n);
    }

    // Polish: "3 dni temu"
    if let Some(caps) = RE_N_DNI_TEMU.captures(s) {
        let n: u64 = caps[1].parse().ok()?;
        return timefmt::date_minus_days(anchor, n);
    }

    // Polish: "2 tygodnie temu"
    if let Some(caps) = RE_N_TYGODNI_TEMU.captures(s) {
        let n: u64 = caps[1].parse().ok()?;
        return weeks_ago(anchor, n);
    }

    // Polish: "3 miesiące temu"
    if let Some(caps) = RE_N_MIESIECY_TEMU.captures(s) {
        let n: u32 = caps[1].parse().ok()?;
        return subtract_months(anchor, n);
    }

    // ── Last [weekday] ──

    // English: "last Friday"
    if let Some(caps) = RE_LAST_WEEKDAY_EN.captures(s) {
        let wd = parse_weekday_en(&caps[1])?;
        return last_weekday(anchor, wd);
    }

    // Polish: "w zeszły piątek"
    if let Some(caps) = RE_LAST_WEEKDAY_PL.captures(s) {
        let wd = parse_weekday_pl(&caps[1])?;
        return last_weekday(anchor, wd);
    }

    // ── Unresolvable ──
    None
}

/// `weeks` weeks before `anchor`; `None` when the day count overflows or the
/// result leaves the supported calendar.
fn weeks_ago(anchor: Ymd, weeks: u64) -> Option<Ymd> {
    timefmt::date_minus_days(anchor, weeks.checked_mul(7)?)
}

/// The same day `months` months earlier, clamped to that month's length;
/// `None` when the result leaves the supported calendar.
fn subtract_months(date: Ymd, months: u32) -> Option<Ymd> {
    let total_months = i64::from(date.0) * 12 + i64::from(date.1) - 1 - i64::from(months);
    let y = i32::try_from(total_months.div_euclid(12)).ok()?;
    let m = u32::try_from(total_months.rem_euclid(12)).ok()? + 1;
    let d = date.2.min(days_in_month(y, m)?);
    valid_date(y, m, d)
}

fn days_in_month(year: i32, month: u32) -> Option<u32> {
    let next = valid_date(year, month + 1, 1).or_else(|| valid_date(year.checked_add(1)?, 1, 1))?;
    timefmt::date_pred(next).map(|(_, _, day)| day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, d: u32) -> Ymd {
        assert!(timefmt::date_is_valid((y, m, d)));
        (y, m, d)
    }

    // Anchor for most tests: 2026-04-05 (Sunday)
    #[allow(dead_code)] // used by future parameterized test helpers; kept as documented anchor
    const fn anchor() -> (i32, u32, u32) {
        (2026, 4, 5)
    }
    fn a() -> Ymd {
        d(2026, 4, 5)
    }

    // ── Absolute dates ──

    #[test]
    fn iso_date() {
        assert_eq!(resolve_date("2026-03-15", a()), Some(d(2026, 3, 15)));
    }

    #[test]
    fn iso_date_invalid() {
        assert_eq!(resolve_date("2026-02-31", a()), None);
    }

    #[test]
    fn dotted_date() {
        assert_eq!(resolve_date("15.03.2026", a()), Some(d(2026, 3, 15)));
    }

    #[test]
    fn slashed_date_lme() {
        // LongMemEval format
        assert_eq!(resolve_date("2023/12/15", a()), Some(d(2023, 12, 15)));
        assert_eq!(resolve_date("2024/3/5", a()), Some(d(2024, 3, 5)));
    }

    #[test]
    fn slashed_date_with_weekday_time() {
        // LongMemEval timestamps include weekday + time
        assert_eq!(
            resolve_date("2023/12/15 (Fri) 14:30", a()),
            Some(d(2023, 12, 15))
        );
    }

    #[test]
    fn polish_date_with_year() {
        assert_eq!(resolve_date("15 marca 2026", a()), Some(d(2026, 3, 15)));
    }

    #[test]
    fn polish_date_without_year_past() {
        // March 15 is before April 5 → this year
        assert_eq!(resolve_date("15 marca", a()), Some(d(2026, 3, 15)));
    }

    #[test]
    fn polish_date_without_year_future() {
        // May 15 is after April 5 → previous year
        assert_eq!(resolve_date("15 maja", a()), Some(d(2025, 5, 15)));
    }

    #[test]
    fn english_date_with_year() {
        assert_eq!(resolve_date("March 15, 2026", a()), Some(d(2026, 3, 15)));
    }

    #[test]
    fn english_date_without_year() {
        assert_eq!(resolve_date("March 15", a()), Some(d(2026, 3, 15)));
    }

    #[test]
    fn english_date_future_month() {
        assert_eq!(resolve_date("June 10", a()), Some(d(2025, 6, 10)));
    }

    // ── Simple relative ──

    #[test]
    fn today_en() {
        assert_eq!(resolve_date("today", a()), Some(a()));
    }

    #[test]
    fn today_pl() {
        assert_eq!(resolve_date("dzisiaj", a()), Some(a()));
        assert_eq!(resolve_date("dziś", a()), Some(a()));
    }

    #[test]
    fn yesterday_en() {
        assert_eq!(resolve_date("yesterday", a()), Some(d(2026, 4, 4)));
    }

    #[test]
    fn yesterday_pl() {
        assert_eq!(resolve_date("wczoraj", a()), Some(d(2026, 4, 4)));
    }

    #[test]
    fn day_before_yesterday() {
        assert_eq!(resolve_date("przedwczoraj", a()), Some(d(2026, 4, 3)));
        assert_eq!(
            resolve_date("day before yesterday", a()),
            Some(d(2026, 4, 3))
        );
    }

    #[test]
    fn tomorrow() {
        assert_eq!(resolve_date("tomorrow", a()), Some(d(2026, 4, 6)));
        assert_eq!(resolve_date("jutro", a()), Some(d(2026, 4, 6)));
    }

    // ── N units ago ──

    #[test]
    fn n_days_ago_en() {
        assert_eq!(resolve_date("3 days ago", a()), Some(d(2026, 4, 2)));
        assert_eq!(resolve_date("1 day ago", a()), Some(d(2026, 4, 4)));
    }

    #[test]
    fn n_days_ago_pl() {
        // nom.sg. (1 dzień) — previously missed by `dn(?:i|ia|)` root.
        assert_eq!(resolve_date("1 dzień temu", a()), Some(d(2026, 4, 4)));
        // nom.pl. 2+ (3 dni).
        assert_eq!(resolve_date("3 dni temu", a()), Some(d(2026, 4, 2)));
        // gen.sg. (1 dnia) — preserved from previous regex.
        assert_eq!(resolve_date("1 dnia temu", a()), Some(d(2026, 4, 4)));
    }

    #[test]
    fn n_weeks_ago_en() {
        assert_eq!(resolve_date("2 weeks ago", a()), Some(d(2026, 3, 22)));
    }

    #[test]
    fn n_weeks_ago_pl() {
        // nom.sg. (1 tydzień) — previously missed by `tygodn...` root.
        assert_eq!(resolve_date("1 tydzień temu", a()), Some(d(2026, 3, 29)));
        // nom.pl. 2-4 (2 tygodnie).
        assert_eq!(resolve_date("2 tygodnie temu", a()), Some(d(2026, 3, 22)));
        // gen.pl. 5+ (5 tygodni) — longest-first alternation avoids prefix match.
        assert_eq!(resolve_date("5 tygodni temu", a()), Some(d(2026, 3, 1)));
    }

    #[test]
    fn n_months_ago_en() {
        assert_eq!(resolve_date("3 months ago", a()), Some(d(2026, 1, 5)));
    }

    #[test]
    fn n_months_ago_pl() {
        // ą forms (miesiąc = 1, miesiące = 2-4) — previously missed by `miesi[ęe]c`.
        assert_eq!(resolve_date("1 miesiąc temu", a()), Some(d(2026, 3, 5)));
        assert_eq!(resolve_date("3 miesiące temu", a()), Some(d(2026, 1, 5)));
        // ę form (miesięcy = 5+).
        assert_eq!(resolve_date("5 miesięcy temu", a()), Some(d(2025, 11, 5)));
        // Colloquial ascii fallback (miesiec / miesiecy).
        assert_eq!(resolve_date("2 miesiec temu", a()), Some(d(2026, 2, 5)));
    }

    // ── Last [weekday] ──

    #[test]
    fn last_friday_en() {
        // April 5, 2026 is Sunday. Last Friday = April 3
        assert_eq!(resolve_date("last Friday", a()), Some(d(2026, 4, 3)));
    }

    #[test]
    fn last_sunday_on_sunday() {
        // Anchor IS Sunday. "Last Sunday" = 7 days ago, not today
        assert_eq!(resolve_date("last Sunday", a()), Some(d(2026, 3, 29)));
    }

    #[test]
    fn last_monday_en() {
        // April 5 is Sunday. Last Monday = March 31
        assert_eq!(resolve_date("last Monday", a()), Some(d(2026, 3, 30)));
    }

    #[test]
    fn last_friday_pl() {
        assert_eq!(resolve_date("w zeszły piątek", a()), Some(d(2026, 4, 3)));
    }

    #[test]
    fn last_monday_pl() {
        assert_eq!(
            resolve_date("w zeszły poniedziałek", a()),
            Some(d(2026, 3, 30))
        );
    }

    // ── Last week / month ──

    #[test]
    fn last_week_en() {
        assert_eq!(resolve_date("last week", a()), Some(d(2026, 3, 23)));
    }

    #[test]
    fn last_week_all_weekdays_and_languages() {
        for day in 5..=11 {
            for expression in ["last week", "w zeszłym tygodniu", "w zeszlym tygodniu"] {
                assert_eq!(
                    resolve_date(expression, d(2026, 10, day)),
                    Some(d(2026, 9, 28)),
                    "expression={expression}, anchor day={day}"
                );
            }
        }
    }

    #[test]
    fn last_week_crosses_year_boundary() {
        assert_eq!(
            resolve_date("last week", d(2026, 1, 1)),
            Some(d(2025, 12, 22))
        );
    }

    #[test]
    fn last_week_outside_calendar_returns_none() {
        assert_eq!(resolve_date("last week", timefmt::DATE_MIN), None);
    }

    #[test]
    fn day_shifts_outside_calendar_return_none() {
        // Each of these used to panic in the date subtraction.
        assert_eq!(resolve_date("99999999999 days ago", a()), None);
        assert_eq!(resolve_date("99999999999 dni temu", a()), None);
        assert_eq!(resolve_date("yesterday", timefmt::DATE_MIN), None);
        assert_eq!(resolve_date("2 weeks ago", timefmt::DATE_MIN), None);
        assert_eq!(resolve_date("last Friday", timefmt::DATE_MIN), None);
        // 7 * n overflows u64 (and used to wrap to 5 days in release builds).
        assert_eq!(resolve_date("2635249153387078803 weeks ago", a()), None);
        assert_eq!(resolve_date("2635249153387078803 tygodni temu", a()), None);
    }

    #[test]
    fn month_shifts_are_checked() {
        // Used to overflow i32 (debug panic) or hit an unwrap; far outside the calendar.
        assert_eq!(resolve_date("2147483648 months ago", a()), None);
        assert_eq!(resolve_date("3000000000 months ago", a()), None);
        assert_eq!(resolve_date("4294967295 miesięcy temu", a()), None);
        // Crossing into year -1 used to panic in debug builds; it is a valid date.
        assert_eq!(resolve_date("24316 months ago", a()), Some(d(-1, 12, 5)));
        assert_eq!(resolve_date("24315 months ago", a()), Some(d(0, 1, 5)));
        // Ordinary shifts on both sides of a year boundary.
        assert_eq!(resolve_date("4 months ago", a()), Some(d(2025, 12, 5)));
        assert_eq!(resolve_date("3 months ago", a()), Some(d(2026, 1, 5)));
        assert_eq!(
            resolve_date("1 month ago", d(2026, 1, 31)),
            Some(d(2025, 12, 31))
        );
        assert_eq!(
            resolve_date("1 month ago", d(2026, 3, 31)),
            Some(d(2026, 2, 28))
        );
        assert_eq!(resolve_date("1 month ago", timefmt::DATE_MIN), None);
    }

    #[test]
    fn invalid_anchor_resolves_nothing() {
        assert_eq!(resolve_date("today", (2026, 2, 30)), None);
        assert_eq!(resolve_date("2026-03-15", (2026, 13, 1)), None);
    }

    #[test]
    fn last_month_en() {
        assert_eq!(resolve_date("last month", a()), Some(d(2026, 3, 1)));
    }

    #[test]
    fn last_month_january() {
        // Edge: last month from January → December of previous year
        let jan = d(2026, 1, 15);
        assert_eq!(resolve_date("last month", jan), Some(d(2025, 12, 1)));
    }

    // ── Unresolvable ──

    #[test]
    fn unresolvable() {
        assert_eq!(resolve_date("recently", a()), None);
        assert_eq!(resolve_date("niedawno", a()), None);
        assert_eq!(resolve_date("soon", a()), None);
        assert_eq!(resolve_date("wkrótce", a()), None);
        assert_eq!(resolve_date("a while ago", a()), None);
        assert_eq!(resolve_date("some random text", a()), None);
        assert_eq!(resolve_date("", a()), None);
    }

    // ── Whitespace / case ──

    #[test]
    fn case_insensitive() {
        assert_eq!(resolve_date("YESTERDAY", a()), Some(d(2026, 4, 4)));
        assert_eq!(resolve_date("Last Friday", a()), Some(d(2026, 4, 3)));
    }

    #[test]
    fn whitespace_trimming() {
        assert_eq!(resolve_date("  yesterday  ", a()), Some(d(2026, 4, 4)));
    }
}
