//! One source chunk through the reprocess loop: the clock check, extraction,
//! marking the source and each extracted fact (build, dedup-check and
//! persist), all stamped with one injected clock reading.

use std::sync::Arc;

/// What one extracted fact did in the reprocess loop.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FactOutcome {
    /// Near-duplicate of an existing chunk; nothing written.
    DedupSkipped,
    /// Persisted as a new chunk (`contradiction`: it supersedes one);
    /// `stored` is false when the write failed.
    Persisted { contradiction: bool, stored: bool },
    /// The clock read before 1970, which has no `u64` timestamp; nothing
    /// written.
    ClockRefused,
}

/// Build, dedup-check and persist one extracted fact stamped with `now`.
pub(super) async fn reprocess_fact(
    state: &Arc<crate::AppState>,
    chunk: &loomem_core::storage::Chunk,
    fact: &loomem_core::memory_extractor::ExtractedFact,
    now: loomem_core::timefmt::UnixInstant,
) -> FactOutcome {
    let model = &state.config.knowledge_extraction.model;
    let Some(new_chunk) = super::build_extracted_fact_chunk(chunk, fact, model, now) else {
        tracing::warn!(
            "Skipping a reprocessed fact of chunk {}: system clock reads before 1970",
            chunk.id
        );
        return FactOutcome::ClockRefused;
    };
    // The chunk's timestamp as `i64`: the same seconds, known to be >= 0.
    let ts_i64 = now.0;
    let stream = chunk.stream.clone();
    let content = fact.content.clone();
    let (nc, contradiction) =
        match super::decide_persist_action(state, chunk, fact, new_chunk).await {
            super::PersistAction::Skip => return FactOutcome::DedupSkipped,
            super::PersistAction::Store(nc) => (nc, false),
            super::PersistAction::Supersede(nc) => (nc, true),
        };
    let stored = match crate::handlers::ingest::persist_chunk(
        state, nc, &content, "default", "default", &stream, 1, ts_i64, None, None,
    )
    .await
    {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!("Failed to persist reprocessed fact: {:?}", e);
            false
        }
    };
    FactOutcome::Persisted {
        contradiction,
        stored,
    }
}

/// Counter deltas of one source chunk, summed by the reprocess loop.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ChunkTally {
    pub(super) processed: u64,
    pub(super) facts_created: u64,
    pub(super) dedup_skipped: u64,
    pub(super) contradictions: u64,
    pub(super) errors: u64,
}

impl ChunkTally {
    /// The tally of a chunk that failed before any fact: one error, processed.
    fn failed() -> Self {
        Self {
            processed: 1,
            errors: 1,
            ..Self::default()
        }
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.processed += other.processed;
        self.facts_created += other.facts_created;
        self.dedup_skipped += other.dedup_skipped;
        self.contradictions += other.contradictions;
        self.errors += other.errors;
    }

    fn count(&mut self, outcome: FactOutcome) {
        match outcome {
            FactOutcome::DedupSkipped => self.dedup_skipped += 1,
            FactOutcome::Persisted {
                contradiction,
                stored,
            } => {
                self.contradictions += u64::from(contradiction);
                self.facts_created += u64::from(stored);
                self.errors += u64::from(!stored);
            }
            FactOutcome::ClockRefused => self.errors += 1,
        }
    }
}

/// Reprocess one source chunk stamped with `now`. A clock before 1970 has no
/// `u64` timestamp: the chunk is skipped before extraction (no model call,
/// no change to the source chunk, so it can be retried) and counted as a
/// failed chunk. The per-fact check in [`reprocess_fact`] stays as a second
/// barrier.
pub(super) async fn reprocess_source_chunk(
    state: &Arc<crate::AppState>,
    chunk: &loomem_core::storage::Chunk,
    now: loomem_core::timefmt::UnixInstant,
) -> ChunkTally {
    if u64::try_from(now.0).is_err() {
        tracing::warn!(
            "Skipping reprocess of chunk {}: system clock reads before 1970",
            chunk.id
        );
        return ChunkTally::failed();
    }
    let facts = match loomem_core::memory_extractor::extract_memories(
        &state.http_client,
        &state.config.llm,
        &state.config.knowledge_extraction,
        &chunk.content,
    )
    .await
    {
        // /157 S1: partial chunk failures logged; extracted facts
        // still flow into the reprocess pipeline.
        Ok(outcome) => super::reprocess_outcome_facts(outcome, &chunk.id),
        Err(e) => {
            tracing::warn!("Failed to extract from chunk {}: {}", chunk.id, e);
            return ChunkTally::failed();
        }
    };

    let mut tally = ChunkTally::default();
    if !facts.is_empty() {
        if let Err(_e) = super::mark_source_chunk_reprocessed(state, chunk).await {
            tally.errors += 1;
            return tally;
        }
    }

    for fact in &facts {
        tally.count(reprocess_fact(state, chunk, fact, now).await);
    }

    tally.processed += 1;
    tally
}
