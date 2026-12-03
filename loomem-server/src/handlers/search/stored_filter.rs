//! Hard storage-date admission: a true AND-cut on each chunk's record timestamp.
//!
//! Stage 1 (2026-12-03). The MCP `memory_search` `time_filter` argument maps
//! here — "return only memories STORED (recorded) on/after this date" — and is
//! a genuine filter on the candidate pool, applied before top-k truncation (in
//! [`super::filter_candidates`]) and re-applied after the supplemental operation
//! lane (in [`super::evidence::finish`]). It is deliberately decoupled from the
//! event-date axis (`DateFilter` / `date_from` / `date_to` / dates parsed from
//! the query): those keep driving the versioned event-date lane unchanged, so a
//! chunk with an unknown or out-of-range *event* date still passes this filter
//! when its *storage* date is in range — which is the whole point of choosing
//! the record axis. For time-travel over when a fact was true/happened, use
//! `valid_at` or a date in the query text.
use loomem_core::{HybridSearchResult, SearchResult};

use super::{QueryContext, SearchRequest};
use crate::handlers::types::RejectionReason;
use crate::handlers::AppError;
use crate::AppState;

/// Inclusive unix-second bounds on a chunk's storage date (`Chunk::timestamp`).
/// Absent `stored_from`/`stored_to` widen the respective bound to the full
/// `i64` range, so a one-sided filter is a pure lower (or upper) bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StoredRange {
    start: i64,
    end: i64,
}

impl StoredRange {
    fn contains(&self, ts: i64) -> bool {
        (self.start..=self.end).contains(&ts)
    }
}

/// Parse `stored_from`/`stored_to` (`YYYY-MM-DD`) into an inclusive
/// storage-timestamp range. `None` when neither bound is set. A 400 is returned
/// only when a bound fails to parse, or when **both** bounds are given and
/// inverted (`from > to`) — a one-sided bound can never invert. Mirrors
/// `operation::strict_explicit_date_filter`'s guard, on the storage axis.
pub(super) fn resolve(payload: &SearchRequest) -> Result<Option<StoredRange>, AppError> {
    let from = payload.stored_from.as_deref();
    let to = payload.stored_to.as_deref();
    if from.is_none() && to.is_none() {
        return Ok(None);
    }
    let start = match from {
        Some(value) => start_of_day(value)?,
        None => i64::MIN,
    };
    let end = match to {
        Some(value) => end_of_day(value)?,
        None => i64::MAX,
    };
    if start > end {
        return Err(invalid_stored_date());
    }
    Ok(Some(StoredRange { start, end }))
}

/// Whether a result's chunk was stored inside the range. Fail-closed: a missing,
/// unreadable, or out-of-`i64` timestamp is DROPPED (as event-date admission
/// drops a chunk it cannot read). `None` range keeps everything.
fn allows_id(id: &str, range: Option<&StoredRange>, state: &AppState) -> bool {
    let Some(range) = range else {
        return true;
    };
    state
        .store
        .get_chunk(id)
        .ok()
        .flatten()
        .and_then(|chunk| i64::try_from(chunk.timestamp).ok())
        .is_some_and(|ts| range.contains(ts))
}

/// Whether a chunk already in hand was stored inside the range, for callers
/// that hold the `Chunk` and must not re-read the store (the E2 operation
/// lane's `eligible` gate). Fail-closed on an over-`i64` timestamp. `None`
/// range admits everything. Gating lane admission here keeps an out-of-range
/// candidate from ever displacing an in-range primary result; [`retain_final`]
/// stays as the terminal safeguard.
pub(super) fn admits_chunk(
    range: Option<&StoredRange>,
    chunk: &loomem_core::storage::Chunk,
) -> bool {
    let Some(range) = range else {
        return true;
    };
    i64::try_from(chunk.timestamp)
        .ok()
        .is_some_and(|ts| range.contains(ts))
}

/// Mirror of [`super::event_date::inputs`] on the storage axis: drop lexical
/// (BM25) hits stored outside the range before the fusion candidate cap, so an
/// out-of-range hit cannot push an in-range one past the cap. No store reads
/// (and no allocation) when the request carries no storage filter. The residual
/// retrieval-depth limit (a hit never fetched by the bounded index scan cannot
/// be recovered here) is shared with the event-date axis.
pub(super) fn inputs(
    bm25: Vec<SearchResult>,
    ctx: &QueryContext,
    state: &AppState,
) -> Vec<SearchResult> {
    if ctx.stored_filter.is_none() {
        return bm25;
    }
    bm25.into_iter()
        .filter(|hit| allows_id(&hit.id, ctx.stored_filter.as_ref(), state))
        .collect()
}

/// Mirror of [`super::event_date::embeddings`] on the storage axis: drop
/// embeddings whose chunk was stored outside the range before the vector
/// multi-query pool is scored. No-op when the request carries no storage filter.
pub(super) fn embeddings(
    embeddings: Vec<(String, Vec<f32>)>,
    ctx: &QueryContext,
    state: &AppState,
) -> Vec<(String, Vec<f32>)> {
    if ctx.stored_filter.is_none() {
        return embeddings;
    }
    embeddings
        .into_iter()
        .filter(|(id, _)| allows_id(id, ctx.stored_filter.as_ref(), state))
        .collect()
}

/// Apply the hard storage filter to the pre-truncation candidate pool, recording
/// each drop under `StoredDateOutOfRange` (trace only). No-op (no store reads)
/// when the request carries no storage filter.
pub(super) fn apply(
    results: &mut Vec<HybridSearchResult>,
    ctx: &QueryContext,
    state: &AppState,
    log: &mut super::rejections::RejectionLog,
    stage: &'static str,
) {
    if ctx.stored_filter.is_none() {
        return;
    }
    log.retain(
        results,
        stage,
        RejectionReason::StoredDateOutOfRange,
        |result| allows_id(&result.id, ctx.stored_filter.as_ref(), state),
    );
}

/// Re-apply the hard storage filter after the supplemental operation lane, so a
/// lane-introduced candidate cannot slip past the record-date cut (mirrors
/// `event_date::finish`). Returns the ids it drops so the evidence trace can
/// name the storage filter — not the event-date filter — as the reason. No-op
/// (empty) when the request carries no storage filter.
pub(super) fn retain_final(
    results: &mut Vec<HybridSearchResult>,
    ctx: &QueryContext,
    state: &AppState,
) -> Vec<String> {
    if ctx.stored_filter.is_none() {
        return Vec::new();
    }
    let mut dropped = Vec::new();
    results.retain(|result| {
        let keep = allows_id(&result.id, ctx.stored_filter.as_ref(), state);
        if !keep {
            dropped.push(result.id.clone());
        }
        keep
    });
    dropped
}

fn start_of_day(value: &str) -> Result<i64, AppError> {
    parse_day(value)?
        .and_hms_opt(0, 0, 0)
        .map(|value| value.and_utc().timestamp())
        .ok_or_else(invalid_stored_date)
}

fn end_of_day(value: &str) -> Result<i64, AppError> {
    parse_day(value)?
        .and_hms_opt(23, 59, 59)
        .map(|value| value.and_utc().timestamp())
        .ok_or_else(invalid_stored_date)
}

/// Strict `YYYY-MM-DD`: the round-trip check rejects out-of-calendar input that
/// `parse_from_str` would otherwise clamp or accept loosely.
fn parse_day(value: &str) -> Result<chrono::NaiveDate, AppError> {
    let date =
        chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| invalid_stored_date())?;
    if date.to_string() != value {
        return Err(invalid_stored_date());
    }
    Ok(date)
}

fn invalid_stored_date() -> AppError {
    AppError::BadRequest("invalid stored date range".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(from: Option<&str>, to: Option<&str>) -> SearchRequest {
        // Deserialize so the ~40 unrelated fields take their serde defaults; only
        // `query` is required and the two storage bounds are what `resolve` reads.
        serde_json::from_value(serde_json::json!({
            "query": "q",
            "stored_from": from,
            "stored_to": to,
        }))
        .expect("SearchRequest from json")
    }

    fn range(from: Option<&str>, to: Option<&str>) -> StoredRange {
        resolve(&req(from, to))
            .expect("valid range")
            .expect("some range")
    }

    #[test]
    fn no_bounds_is_none() {
        assert_eq!(resolve(&req(None, None)).unwrap(), None);
    }

    #[test]
    fn from_only_is_lower_bound_open_to_max() {
        let r = range(Some("2024-06-01"), None);
        assert_eq!(r.end, i64::MAX);
        // 2024-06-01T00:00:00Z
        assert_eq!(r.start, 1_717_200_000);
    }

    #[test]
    fn to_only_is_upper_bound_open_from_min() {
        let r = range(None, Some("2024-06-01"));
        assert_eq!(r.start, i64::MIN);
        // 2024-06-01T23:59:59Z
        assert_eq!(r.end, 1_717_286_399);
    }

    #[test]
    fn both_bounds_span_inclusive_days() {
        let r = range(Some("2024-01-01"), Some("2024-12-31"));
        assert!(r.contains(1_717_200_000)); // mid-year
        assert!(!r.contains(r.start - 1));
        assert!(!r.contains(r.end + 1));
    }

    #[test]
    fn explicit_inverted_range_is_bad_request() {
        let err = resolve(&req(Some("2024-12-31"), Some("2024-01-01"))).unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)), "got {err:?}");
    }

    #[test]
    fn one_sided_bound_never_inverts() {
        assert!(resolve(&req(Some("9999-01-01"), None)).is_ok());
        assert!(resolve(&req(None, Some("1970-01-01"))).is_ok());
    }

    #[test]
    fn future_from_parses_ok_and_excludes_past_timestamps() {
        // The future-date guard is not an error: it is an honest range whose
        // lower bound no real (past) storage timestamp can satisfy → empty.
        let r = range(Some("9999-12-31"), None);
        assert!(!r.contains(1_717_200_000));
    }

    #[test]
    fn malformed_and_out_of_calendar_dates_are_bad_request() {
        for bad in ["not-a-date", "2024-13-01", "2024-02-30", "2024/01/01"] {
            assert!(
                resolve(&req(Some(bad), None)).is_err(),
                "expected 400 for {bad:?}"
            );
        }
    }
}
