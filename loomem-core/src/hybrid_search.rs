use anyhow::Result;
#[cfg(test)]
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::debug;

use crate::config::Config;
use crate::decay::DecayConfig;
use crate::graph::GraphSearchConfig;
use crate::tantivy_index::SearchResult;
mod candidate_budget;
mod channels;
mod clock;
pub mod latest_state;
pub mod state_followup;
mod vector_fill;
pub use candidate_budget::{SearchCandidateBudget, VectorSearchOptions};
pub use state_followup::StateFollowupConfig;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OperationSearchConfig {
    /// Master gate for the request-level E1 policies. Off preserves E0.
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchConfig {
    pub hybrid_weights: HybridWeightsConfig,
    pub decay: DecayConfig,
    pub surprise_boost: f64,
    pub top_k: usize,
    /// HTTP request ceiling; default preserves old config-file readability.
    #[serde(default = "candidate_budget::default_max_request_top_k")]
    pub max_request_top_k: usize,
    pub synonyms_file: String,
    pub stem_polish: bool,
    pub entities_file: String,
    #[serde(default)]
    pub rerank_enabled: bool,
    #[serde(default = "default_rerank_candidates")]
    pub rerank_candidates: usize,
    #[serde(default)]
    pub rerank_model_dir: Option<String>,
    #[serde(default)]
    pub multi_query_enabled: bool,
    /// Extend multi_query decomposition to vector search (not just BM25)
    #[serde(default)]
    pub vector_multi_query: bool,
    /// For counting/aggregation queries, prefer L0 raw chunks over L1 summaries
    #[serde(default)]
    pub counting_l0_preference: bool,
    #[serde(default)]
    pub importance: ImportanceConfig,
    #[serde(default)]
    pub cache: crate::query_cache::QueryCacheConfig,
    #[serde(default)]
    pub graph: GraphSearchConfig,
    #[serde(default)]
    pub complexity: ComplexityConfig,
    /// Cycle/118: log-frequency multiplier weight for access_count in
    /// final score. Default 0.0 (disabled, byte-identical to pre-cycle).
    /// Enable by setting to 0.3-0.5 in config.toml [search] section.
    #[serde(default = "default_implicit_access_boost_weight")]
    pub implicit_access_boost_weight: f64,
    /// Retrieval boost for user-authored state facts (`attributed_to == "user"`
    /// with a state-bearing `fact_type`: `PreferenceOrDecision` / `ProjectState`).
    /// 1.0 == disabled, byte-identical to pre-cycle. Raise to ~1.3-1.5 to lift the
    /// most recent user statement above agent-authored facts that flood `top_k`
    /// (knowledge-update relies on retrieving the latest user-state). See
    /// `attribution_multiplier`.
    #[serde(default = "default_attribution_neutral")]
    pub user_state_boost: f64,
    /// Retrieval damp for agent-authored facts (`attributed_to == "assistant"`).
    /// 1.0 == neutral (default; no penalty — agent-authored facts must still
    /// reach `top_k`, that is what they were extracted for). Set <1.0 only with
    /// A/B evidence that the user-state boost alone does not resolve
    /// knowledge-update flooding, and only after confirming no regression on the
    /// assistant/preference categories.
    #[serde(default = "default_attribution_neutral")]
    pub agent_fact_damp: f64,
    /// Latest-state promotion for current-state queries ("now", "currently",
    /// "so far", …): positive candidate scores are multiplied by a factor
    /// from x1.0 (oldest distinct statement time in the pool, by rank) to
    /// x`latest_state_boost` (newest), so a later update can outrank the
    /// earlier state it changes. It lifts every later statement whatever its
    /// topic (A/B before enabling); undated chunks (`memory_store`, dream /
    /// consolidation output) fall back to their write timestamp and usually
    /// rank as newest. It acts only inside the fused pool (3 x top_k), is
    /// skipped under an explicit date filter, is largely inert for
    /// Temporal-class queries (final order by timestamp; `classify_query`'s
    /// substrings such as "do ", "od ", "po ", "rok", "ago" make that class
    /// broader than it looks), lets the cross-encoder reranker reorder only
    /// the head slice the promotion filled, and does not reach graph-only or
    /// multi-query candidates added afterwards. 1.0 == disabled,
    /// byte-identical (no store read, no re-sort). See `latest_state`.
    #[serde(default = "default_latest_state_neutral")]
    pub latest_state_boost: f64,
    /// Cycle/012: rare-term guarantee lane. Chunks containing a rare query
    /// token are force-kept in the candidate pool that feeds the reranker.
    /// Default fully disabled — execution path identical to pre-cycle.
    #[serde(default)]
    pub rare_term_lane: crate::search::rare_term::RareTermLaneConfig,
    /// WS-1(a) (Spectron gap brief 2026-07-09): absolute raw-cosine floor for
    /// the vector channel. Per-channel max-normalization hands the top vector
    /// hit the full `hybrid_weights.vector` even when its raw cosine is noise
    /// (cycle/012 buried-needle diagnosis); candidates below the floor are
    /// dropped from the vector channel before normalization. 0.0 == disabled,
    /// byte-identical to pre-cycle. multilingual-e5-small cosines sit in a
    /// high band (~0.70–0.95) — tune on the cycle/012 probe before enabling
    /// (0.75–0.80 starting range).
    #[serde(default)]
    pub vector_similarity_floor: f64,
    /// Score fused candidates that came in through a non-vector lane (BM25,
    /// rare-term lane) but sit outside the vector lane's top hits with their
    /// real cosine to the query, instead of 0.0. The cosine is taken against
    /// the same query embedding and embedding list the vector lane ranked,
    /// passes `vector_similarity_floor`, and is normalized by the lane's own
    /// max (clamped to [0, 1]). It cannot add candidates: a fact in no lane
    /// stays out. false == disabled, byte-identical (no extra work). See
    /// `vector_fill`.
    #[serde(default)]
    pub vector_fill_missing: bool,
    /// Six flat `state_followup_*` keys: after fusion, embed up to N state
    /// facts from the requested top-k and add their vector neighbours to
    /// the fused pool (no LLM). `state_followup_enabled = false` (default)
    /// runs nothing, byte-identical. See `state_followup`.
    #[serde(flatten, default)]
    pub state_followup: StateFollowupConfig,
    /// WS-1(b) (Spectron gap brief 2026-07-09): match-quality decay relief.
    /// A strong lexical/vector match weakens the age penalty so an old needle
    /// that is the best match cannot be killed by time decay alone (45-day-old
    /// chunk at l1_lambda=0.03 → ×0.26). 0.0 == disabled (byte-identical);
    /// 1.0 == a perfect match fully cancels decay. See [`relieve_decay`].
    #[serde(default)]
    pub decay_match_relief: f64,
    /// WS-1(c) (Spectron gap brief 2026-07-09): Tier-1 direct entity→attribute
    /// lookup (cheapest rung of the retrieval cost ladder — consumed by the
    /// server-side search handler). Default fully disabled.
    #[serde(default)]
    pub tier1: crate::search::tier1::Tier1Config,
    /// Phase 7 E1 operation-aware search. Disabled unless both config and
    /// request opt in.
    #[serde(default)]
    pub operation: OperationSearchConfig,
    /// Attach the additive `evidence` object (author, conversation date,
    /// event date + provenance, source id, byte range) to every `/v1/search`
    /// hit and `GET /api/memories/:id` item, and the matching bracketed
    /// suffix to `memory_search` lines. Default off: responses stay
    /// byte-identical to pre-flag output.
    #[serde(default)]
    pub evidence_fields: bool,
    /// Prefix each reranker document with its date (`[event:YYYY-MM-DD]` /
    /// `observed:` / `recorded:`, the same source as `memory_search` lines).
    /// Default off: the reranker sees the raw content, byte-identical.
    #[serde(default)]
    pub rerank_date_prefix: bool,
    /// Per-document character cap sent to the LLM fallback reranker (the
    /// ONNX cross-encoder ignores it). 200 == the previous hardcoded value.
    #[serde(default = "default_rerank_llm_max_chars")]
    pub rerank_llm_max_chars: usize,
    /// Tokenizer truncation for the ONNX cross-encoder (query + document
    /// pair). 0 == none (byte-identical; pairs over the model limit fail the
    /// async rerank as today).
    #[serde(default)]
    pub rerank_onnx_max_tokens: usize,
    /// Rerank on the request path and return the reranked order in the
    /// fresh response. Default off: async-to-cache only, byte-identical.
    #[serde(default)]
    pub rerank_sync: bool,
    /// Budget for a synchronous rerank; on timeout/error the fresh response
    /// keeps the fused order. Inert unless `rerank_sync` is on.
    #[serde(default = "default_rerank_sync_timeout_ms")]
    pub rerank_sync_timeout_ms: u64,
    /// Score multiplier weight for `event_date` inside/near the query date
    /// range. 0.0 == disabled (byte-identical).
    #[serde(default)]
    pub event_date_proximity_boost: f64,
    /// Result dedup rule in `filter_candidates`. Default `prefix` (the
    /// previous 150-char prefix rule, byte-identical); `exact` collapses
    /// only byte-identical plain chunks.
    #[serde(default)]
    pub content_dedup: crate::search::ContentDedup,
}

fn default_rerank_candidates() -> usize {
    10
}

fn default_rerank_llm_max_chars() -> usize {
    200
}

fn default_rerank_sync_timeout_ms() -> u64 {
    2000
}

fn default_implicit_access_boost_weight() -> f64 {
    0.0
}

fn default_attribution_neutral() -> f64 {
    1.0
}

fn default_latest_state_neutral() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridWeightsConfig {
    pub vector: f64,
    pub bm25: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportanceConfig {
    pub high_weight: f64,
    pub medium_weight: f64,
    pub low_weight: f64,
    pub high_threshold: f64,
    pub low_threshold: f64,
}

impl Default for ImportanceConfig {
    fn default() -> Self {
        Self {
            high_weight: 1.5,
            medium_weight: 1.0,
            low_weight: 0.7,
            high_threshold: 0.5,
            low_threshold: 0.2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComplexityConfig {
    pub enabled: bool,
    pub simple_top_k: usize,
    pub medium_top_k: usize,
    pub complex_top_k: usize,
}

impl Default for ComplexityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            simple_top_k: 3,
            medium_top_k: 10,
            complex_top_k: 20,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridSearchResult {
    pub id: String,
    pub content: String,
    pub user_id: String,
    pub app_id: String,
    pub level: i32,
    pub timestamp: i64,
    pub score: f64,
    pub bm25_score: f32,
    pub vector_score: f32,
    pub time_decay_factor: f64,
}

/// Output of [`HybridSearchEngine::finish_score`].
struct Scored {
    score: f64,
    /// The relieved decay that lands in `time_decay_factor`.
    time_decay: f64,
}

pub struct HybridSearchEngine {
    config: Config,
    clock: clock::SearchClock,
}

impl HybridSearchEngine {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            clock: clock::SearchClock::default(),
        }
    }

    /// Fuse BM25 and vector scores using vector_search results.
    ///
    /// Contract note (Cycle /001): when `store` is `Some`, every fused id is
    /// fetched once via `get_chunk` to read its trust tier + provenance role
    /// for the retrieval multiplier. For stream-filtered searches this means a
    /// known double-read of stream-filtered vector hits — `search_with_vector`
    /// already fetched those chunks for namespace isolation. The pool is small
    /// (`top_k * 3`) and reads are block-cache-backed, so this is accepted;
    /// threading the stream-filter chunks in as a prefetched map would remove it.
    pub fn fuse_with_vector(
        &self,
        bm25_results: Vec<SearchResult>,
        vector_scores: Vec<(String, f32)>,
        store: Option<&crate::storage::RocksDbStore>,
    ) -> Result<Vec<HybridSearchResult>> {
        self.fuse_with_vector_guaranteed(bm25_results, vector_scores, store, None)
    }

    /// Cycle/012 rare-term lane: same as [`Self::fuse_with_vector`], but ids
    /// in `guaranteed` are exempt from the pool-size truncation — they stay
    /// in the candidate pool handed to downstream boosting/reranking even
    /// when their fused score falls below the `top_k * 3` cut. Their score
    /// is computed by the exact same formula as every other candidate; the
    /// exemption changes *membership*, never ordering. `budget` controls the
    /// candidate pool independently of the final response count. The legacy
    /// wrapper retains the configured budget and existing ranking formula.
    pub fn fuse_with_vector_budget(
        &self,
        bm25_results: Vec<SearchResult>,
        vector_scores: Vec<(String, f32)>,
        store: Option<&crate::storage::RocksDbStore>,
        guaranteed: Option<&std::collections::HashSet<String>>,
        budget: SearchCandidateBudget,
    ) -> Result<Vec<HybridSearchResult>> {
        let lanes = channels::Lanes {
            bm25: bm25_results,
            vector: vector_scores,
            fill: None,
        };
        self.fuse_lanes(lanes, store, guaranteed, budget)
    }

    /// Body of [`Self::fuse_with_vector_budget`]; `lanes.fill` carries the
    /// optional `vector_fill_missing` cosines (`None` == the unfilled path).
    fn fuse_lanes(
        &self,
        lanes: channels::Lanes,
        store: Option<&crate::storage::RocksDbStore>,
        guaranteed: Option<&std::collections::HashSet<String>>,
        budget: SearchCandidateBudget,
    ) -> Result<Vec<HybridSearchResult>> {
        let (bm25_map, vector_map) =
            channels::normalized_maps(lanes, self.config.search.vector_similarity_floor);

        // Collect all unique IDs
        let mut all_ids: Vec<String> = bm25_map.keys().chain(vector_map.keys()).cloned().collect();
        all_ids.sort();
        all_ids.dedup();

        // Fuse scores
        let mut fused_results = Vec::new();
        for id in all_ids {
            let (bm25_score, doc) = match bm25_map.get(&id) {
                Some((score, doc)) => (*score, Some(doc)),
                None => (0.0, None),
            };
            let vector_score = *vector_map.get(&id).unwrap_or(&0.0);

            // Weighted fusion
            let fusion_score = self.config.search.hybrid_weights.bm25 * f64::from(bm25_score)
                + self.config.search.hybrid_weights.vector * f64::from(vector_score);

            // Cycle /001 (MemIR): fetch the chunk once for trust/provenance
            // weighting; it also supplies metadata for vector-only hits.
            let chunk_opt = store.and_then(|s| s.get_chunk(&id).ok().flatten());

            // Get document details from BM25 results or the fetched chunk for vector-only hits
            let doc_data: Option<(String, String, String, i32, i64)> = if let Some(doc) = doc {
                Some((
                    doc.content.clone(),
                    doc.user_id.clone(),
                    doc.app_id.clone(),
                    doc.level,
                    doc.timestamp,
                ))
            } else {
                // Vector-only hit — use the chunk fetched above
                chunk_opt.as_ref().map(|chunk| {
                    (
                        chunk.content.clone(),
                        "default".to_string(),
                        "default".to_string(),
                        chunk.level,
                        chunk.timestamp as i64,
                    )
                })
            };

            if let Some((content, user_id, app_id, level, timestamp)) = doc_data {
                let scored = self.finish_score(
                    fusion_score,
                    bm25_score.max(vector_score),
                    level,
                    timestamp,
                    chunk_opt.as_ref(),
                );

                fused_results.push(HybridSearchResult {
                    id: id.clone(),
                    content,
                    user_id,
                    app_id,
                    level,
                    timestamp,
                    score: scored.score,
                    bm25_score,
                    vector_score,
                    time_decay_factor: scored.time_decay,
                });
            }
        }

        // Sort by final score descending
        fused_results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Keep a larger pool for downstream boosting/reranking (3x top_k).
        // Cycle/012: guaranteed ids survive the cut (rare-term lane).
        let pool_size = budget.pool_size();
        retain_pool_with_guaranteed(&mut fused_results, pool_size, guaranteed);

        debug!(
            "Fused {} results (BM25 + vector, pool={})",
            fused_results.len(),
            pool_size
        );

        Ok(fused_results)
    }

    /// Final score of one candidate from its fusion term (moved unchanged
    /// out of `fuse_lanes`; the state follow-up lane scores through it too):
    /// `fusion_score x relieved time decay x trust/provenance x attribution`.
    /// `strength` is the candidate's best normalized channel score.
    fn finish_score(
        &self,
        fusion_score: f64,
        strength: f32,
        level: i32,
        timestamp: i64,
        chunk: Option<&crate::storage::Chunk>,
    ) -> Scored {
        // WS-1(b) (Spectron gap brief 2026-07-09): a strong match in
        // either channel relieves the age penalty. Neutral (identity)
        // with the default `decay_match_relief == 0.0`.
        let time_decay = relieve_decay(
            self.compute_time_decay(timestamp, level, &self.config.search.decay),
            f64::from(strength),
            self.config.search.decay_match_relief,
        );
        // Cycle /001 (MemIR): weight equally-relevant chunks by authority
        // (trust tier + provenance role) before the final sort. Hits with
        // no chunk loaded (e.g. store=None) get a neutral 1.0 multiplier.
        let trust_prov = chunk.map(trust_provenance_multiplier).unwrap_or(1.0);
        // Boost user-authored state facts (and optionally damp
        // agent-authored ones) so the latest user statement is not
        // pushed out of top_k by agent-authored facts on the same
        // topic. Neutral (1.0) when no chunk/extraction_meta is loaded
        // or with the default config.
        let attrib = chunk
            .and_then(|c| c.extraction_meta.as_ref())
            .map(|m| {
                attribution_multiplier(
                    m.attributed_to.as_deref(),
                    Some(&m.fact_type),
                    &self.config.search,
                )
            })
            .unwrap_or(1.0);
        Scored {
            score: fusion_score * time_decay * trust_prov * attrib,
            time_decay,
        }
    }

    /// Original fuse_scores for compatibility (converts SearchResult vector results)
    pub fn fuse_scores(
        &self,
        bm25_results: Vec<SearchResult>,
        vector_results: Vec<SearchResult>,
    ) -> Result<Vec<HybridSearchResult>> {
        // Convert SearchResult to (id, score) format
        let vector_scores: Vec<(String, f32)> = vector_results
            .into_iter()
            .map(|r| (r.id, r.score))
            .collect();

        self.fuse_with_vector(bm25_results, vector_scores, None)
    }

    /// Perform vector search and fuse with BM25
    /// stream_filter: if Some, post-filter vector results to only include chunks
    /// whose stream field matches one of the given streams (namespace isolation)
    pub fn search_with_vector(
        &self,
        bm25_results: Vec<SearchResult>,
        all_embeddings: &[(String, Vec<f32>)],
        query_embedding: &[f32],
        store: Option<&crate::storage::RocksDbStore>,
        stream_filter: Option<&[String]>,
    ) -> Result<Vec<HybridSearchResult>> {
        self.search_with_vector_guaranteed(
            bm25_results,
            all_embeddings,
            query_embedding,
            store,
            stream_filter,
            None,
        )
    }

    /// Fuse BM25 and vector scores (legacy version for compatibility)
    #[allow(dead_code)]
    fn fuse_scores_legacy(
        &self,
        bm25_results: Vec<SearchResult>,
        vector_results: Vec<SearchResult>,
    ) -> Result<Vec<HybridSearchResult>> {
        let weights = &self.config.search.hybrid_weights;
        let decay_config = &self.config.search.decay;

        // Normalize BM25 scores
        let max_bm25 = bm25_results
            .iter()
            .map(|r| r.score)
            .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or(1.0);

        // Normalize vector scores (cosine similarity is typically 0-1)
        let max_vector = vector_results
            .iter()
            .map(|r| r.score)
            .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or(1.0);

        // Build maps for efficient lookup
        let mut bm25_map: HashMap<String, f32> = HashMap::new();
        for result in &bm25_results {
            bm25_map.insert(result.id.clone(), result.score / max_bm25);
        }

        let mut vector_map: HashMap<String, f32> = HashMap::new();
        for result in &vector_results {
            vector_map.insert(result.id.clone(), result.score / max_vector);
        }

        // Collect all unique IDs
        let mut all_ids: Vec<String> = bm25_results
            .iter()
            .map(|r| r.id.clone())
            .chain(vector_results.iter().map(|r| r.id.clone()))
            .collect();
        all_ids.sort();
        all_ids.dedup();

        // Build a map of full documents
        let mut doc_map: HashMap<String, SearchResult> = HashMap::new();
        for result in bm25_results.iter().chain(vector_results.iter()) {
            doc_map.insert(result.id.clone(), result.clone());
        }

        // Fuse scores
        let mut fused_results = Vec::new();
        for id in all_ids {
            let bm25_score = *bm25_map.get(&id).unwrap_or(&0.0);
            let vector_score = *vector_map.get(&id).unwrap_or(&0.0);

            // Weighted fusion
            let fusion_score =
                weights.bm25 * bm25_score as f64 + weights.vector * vector_score as f64;

            // Get document details
            if let Some(doc) = doc_map.get(&id) {
                // Apply time decay
                let time_decay = self.compute_time_decay(doc.timestamp, doc.level, decay_config);
                let final_score = fusion_score * time_decay;

                fused_results.push(HybridSearchResult {
                    id: doc.id.clone(),
                    content: doc.content.clone(),
                    user_id: doc.user_id.clone(),
                    app_id: doc.app_id.clone(),
                    level: doc.level,
                    timestamp: doc.timestamp,
                    score: final_score,
                    bm25_score,
                    vector_score,
                    time_decay_factor: time_decay,
                });
            }
        }

        // Sort by final score descending
        fused_results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Keep larger pool for downstream boosting/reranking
        let pool_size = self.config.search.top_k * 3;
        fused_results.truncate(pool_size);

        debug!("Fused {} results (pool={})", fused_results.len(), pool_size);

        Ok(fused_results)
    }

    /// Simple BM25-only search (for Phase 2, before vector embeddings are ready)
    pub fn bm25_only(&self, bm25_results: Vec<SearchResult>) -> Result<Vec<HybridSearchResult>> {
        self.bm25_only_guaranteed(bm25_results, None)
    }
}

/// Cycle/012: pool truncation with rare-term-lane membership guarantee.
/// Keeps the score-descending head of `results` (`pool_size` entries) plus
/// every entry beyond the cut whose id is in `guaranteed`. Relative order is
/// preserved on both sides of the cut, so the vector stays sorted by score.
/// `guaranteed = None` (or a set that matches nothing) degrades to a plain
/// `truncate` — the pre-cycle behaviour.
fn retain_pool_with_guaranteed(
    results: &mut Vec<HybridSearchResult>,
    pool_size: usize,
    guaranteed: Option<&std::collections::HashSet<String>>,
) {
    if results.len() <= pool_size {
        return;
    }
    match guaranteed {
        None => results.truncate(pool_size),
        Some(ids) if ids.is_empty() => results.truncate(pool_size),
        Some(ids) => {
            let tail = results.split_off(pool_size);
            results.extend(tail.into_iter().filter(|r| ids.contains(&r.id)));
        }
    }
}

/// WS-1(b) (Spectron gap brief 2026-07-09): match-quality decay relief.
///
/// `effective = decay + (1 - decay) * relief * strength`, where `strength`
/// is the candidate's best normalized channel score (BM25 or vector) clamped
/// to `[0, 1]` and `relief` is `search.decay_match_relief` clamped to
/// `[0, 1]`. With `relief == 0.0` (shipped default) the function returns
/// `decay` unchanged — byte-identical to the pre-cycle path. With
/// `relief == 1.0` a perfect match (`strength == 1.0`) fully cancels the age
/// penalty; weaker matches are relieved proportionally. The relieved value
/// is what lands in `HybridSearchResult::time_decay_factor`, so downstream
/// tier overrides (`core` / `pinned` in `apply_chunk_score_adjustments`)
/// stay consistent with the score they undo.
#[must_use]
pub fn relieve_decay(decay: f64, strength: f64, relief: f64) -> f64 {
    if relief <= 0.0 {
        return decay;
    }
    let relief = relief.min(1.0);
    let strength = strength.clamp(0.0, 1.0);
    decay + (1.0 - decay) * relief * strength
}

/// Cycle /001 (MemIR): retrieval-weight multiplier combining a chunk's trust
/// tier (`trust_level`) and provenance role (`provenance_role`). Multiplied
/// into the fused score before the final sort so equally relevant chunks are
/// ordered by authority — the fix for the a1/a2 collapse where `trust_level`
/// was ignored at retrieval. Returns a factor in (0, 1]; 1.0 == full trust +
/// `Claim`, leaving the most authoritative chunks unchanged.
pub fn trust_provenance_multiplier(chunk: &crate::storage::Chunk) -> f64 {
    let role_factor = match chunk.provenance_role {
        crate::storage::ProvenanceRole::Claim => 1.00,
        crate::storage::ProvenanceRole::Cue => 0.80,
        crate::storage::ProvenanceRole::Evidence => 0.50,
    };
    // None == "a1" for backward compat (see `Chunk::trust_level` docs).
    let trust_factor = match chunk.trust_level.as_deref() {
        Some("a1") | None => 1.00,
        Some("a2") => 0.92,
        _ => 0.80, // "b" or unknown == least trusted
    };
    role_factor * trust_factor
}

/// True for the `fact_type` variants that carry mutable *user state* — the
/// preferences, decisions and project status that knowledge-update questions
/// query and that get superseded over time. Encyclopedic `Fact`/`Event`/
/// `Experience` are excluded: those are the typical agent-authored material
/// whose flooding of `top_k` this boost counteracts.
fn is_user_state_fact_type(fact_type: Option<&crate::storage::FactType>) -> bool {
    matches!(
        fact_type,
        Some(crate::storage::FactType::PreferenceOrDecision)
            | Some(crate::storage::FactType::ProjectState)
    )
}

/// Retrieval-weight multiplier from a chunk's *attribution* — who authored the
/// source statement (`attributed_to`) and what kind of fact it is (`fact_type`).
/// Multiplied into the fused score alongside [`trust_provenance_multiplier`]
/// before the final sort, so a freshly stated user preference/state is not
/// pushed out of `top_k` by agent-authored facts on the same topic.
///
/// - `attributed_to == Some("user")` with a state-bearing `fact_type` →
///   `cfg.user_state_boost`.
/// - `attributed_to == Some("assistant")` with a state-bearing `fact_type` →
///   `cfg.agent_fact_damp`.
/// - everything else — including `None` (legacy chunks, unlabeled transcripts)
///   and non-state-bearing facts from either side — → `1.0`, hard-neutral.
///
/// With the default config (`user_state_boost == agent_fact_damp == 1.0`) every
/// branch returns `1.0`, so the fused score is byte-identical to pre-cycle.
pub fn attribution_multiplier(
    attributed_to: Option<&str>,
    fact_type: Option<&crate::storage::FactType>,
    cfg: &SearchConfig,
) -> f64 {
    match attributed_to {
        Some("user") if is_user_state_fact_type(fact_type) => cfg.user_state_boost,
        // Damp is gated on the same state-bearing fact types as the user-side
        // boost: only assistant-authored state facts compete with user state, so
        // only those are damped. Encyclopedic assistant Fact/Event/Experience stay
        // neutral (1.0) — damping them would regress knowledge-update retrieval
        // (Greptile #25 P2).
        Some("assistant") if is_user_state_fact_type(fact_type) => cfg.agent_fact_damp,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn test_config() -> Config {
        Config {
            storage: crate::config::StorageConfig {
                data_dir: "./data".into(),
                rocksdb: crate::config::RocksDbConfig {
                    max_open_files: 100,
                    compression: "none".into(),
                    write_buffer_size: 4 * 1024 * 1024,
                    max_write_buffer_number: 2,
                },
                tantivy: crate::config::TantivyConfig {
                    enabled: true,
                    heap_size_mb: 128,
                    drift_warn_pct: 5.0,
                    auto_rebuild_on_drift: false,
                },
                vector_enabled: true,
                intent_log: crate::config::IntentLogConfig::default(),
            },
            search: crate::config::SearchConfig {
                top_k: 10,
                max_request_top_k: 1000,
                surprise_boost: 1.5,
                hybrid_weights: crate::config::HybridWeightsConfig {
                    vector: 0.6,
                    bm25: 0.4,
                },
                decay: crate::config::DecayConfig {
                    l0_lambda: 0.10,
                    l1_lambda: 0.03,
                },
                synonyms_file: "synonyms.toml".to_string(),
                entities_file: "entities.toml".to_string(),
                stem_polish: true,
                rerank_enabled: false,
                rerank_candidates: 10,
                rerank_model_dir: None,
                multi_query_enabled: false,
                vector_multi_query: false,
                counting_l0_preference: false,
                importance: crate::config::ImportanceConfig::default(),
                cache: crate::query_cache::QueryCacheConfig::default(),
                graph: crate::config::GraphSearchConfig::default(),
                complexity: crate::config::ComplexityConfig::default(),
                implicit_access_boost_weight: 0.0,
                user_state_boost: 1.0,
                agent_fact_damp: 1.0,
                latest_state_boost: 1.0,
                rare_term_lane: crate::search::rare_term::RareTermLaneConfig::default(),
                vector_similarity_floor: 0.0,
                vector_fill_missing: false,
                state_followup: StateFollowupConfig::default(),
                decay_match_relief: 0.0,
                tier1: crate::search::tier1::Tier1Config::default(),
                operation: OperationSearchConfig::default(),
                evidence_fields: false,
                rerank_date_prefix: false,
                rerank_llm_max_chars: 200,
                rerank_onnx_max_tokens: 0,
                rerank_sync: false,
                rerank_sync_timeout_ms: 2000,
                event_date_proximity_boost: 0.0,
                content_dedup: Default::default(),
            },
            advisor: crate::config::AdvisorConfig::default(),
            worker: crate::config::WorkerConfig::default(),
            scheduler: crate::config::SchedulerConfig { enabled: false },
            llm: crate::config::LlmConfig::default(),
            server: crate::config::ServerConfig {
                host: "127.0.0.1".into(),
                port: 3030,
                auth_token_env: String::new(),
                honor_caller_trust_source: false,
            },
            resource_guards: crate::config::ResourceGuardsConfig::default(),
            streams: crate::config::StreamsConfig::default(),
            namespaces: std::collections::HashMap::new(),
            pii: crate::config::PiiConfig::default(),
            cost: crate::config::CostConfig::default(),
            memory_generator: crate::config::MemoryGeneratorConfig::default(),
            entity_extraction: crate::config::EntityExtractionConfig::default(),
            contradiction: crate::config::ContradictionConfig::default(),
            knowledge_extraction: crate::config::KnowledgeExtractionConfig::default(),
            profile: crate::config::ProfileConfig::default(),
            manifest: crate::config::ManifestConfig::default(),
            dream: crate::config::DreamConfig::default(),

            retention: crate::config::RetentionConfig::default(),
            event_log: crate::config::EventLogConfig::default(),
            associator: crate::config::AssociatorConfig::default(),
            feedback: crate::config::FeedbackConfig::default(),
            content_type: crate::config::ContentTypeConfig::default(),
            access_audit: crate::config::AccessAuditConfig::default(),
            rate_limit: crate::config::RateLimitConfig::default(),
            mcp: crate::config::McpConfig::default(),
            fragments: crate::config::FragmentsConfig::default(),
        }
    }

    #[test]
    fn test_time_decay() {
        let config = test_config();
        let engine = HybridSearchEngine::new(config.clone());

        let now = Utc::now().timestamp();

        // Recent document (1 day old) at L0 - fast decay
        let decay_l0_1d = engine.compute_time_decay(now - 86400, 0, &config.search.decay);
        assert!(decay_l0_1d < 1.0);
        assert!(decay_l0_1d > 0.9); // L0 lambda=0.10, so e^(-0.1) ≈ 0.905
    }

    /// Minimal BM25 `SearchResult` for fusion tests — neutral fields, `now`
    /// timestamp unless overridden so time decay is ~1.0.
    fn bm25_hit(id: &str, score: f32, timestamp: i64) -> SearchResult {
        SearchResult {
            id: id.to_string(),
            content: format!("content of {id}"),
            user_id: "u".to_string(),
            app_id: "a".to_string(),
            level: 1,
            timestamp,
            stream: "s".to_string(),
            score,
        }
    }

    // ── WS-1(a): absolute-similarity floor ─────────────────────────────────

    #[test]
    fn test_vector_floor_default_off_is_pre_cycle_normalization() {
        // floor == 0.0 (default): a low raw cosine still max-normalizes to
        // 1.0 and collects the full vector weight — the pre-cycle behaviour
        // the floor exists to fix, asserted here as the compatibility base.
        let config = test_config();
        assert_eq!(config.search.vector_similarity_floor, 0.0);
        let engine = HybridSearchEngine::new(config);
        let now = Utc::now().timestamp();

        let results = engine
            .fuse_with_vector(
                vec![bm25_hit("needle", 10.0, now)],
                vec![("needle".to_string(), 0.2)], // noise cosine, sole vector hit
                None,
            )
            .expect("fusion succeeds");
        assert_eq!(results.len(), 1);
        // Max-normalized to 1.0 despite the raw 0.2 cosine.
        assert!((f64::from(results[0].vector_score) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_vector_floor_drops_noise_candidates_from_vector_channel() {
        let mut config = test_config();
        config.search.vector_similarity_floor = 0.8;
        let engine = HybridSearchEngine::new(config);
        let now = Utc::now().timestamp();

        // "noise" sits below the floor: its vector contribution must vanish
        // (bm25-only scoring), while "strong" keeps the vector channel.
        let results = engine
            .fuse_with_vector(
                vec![bm25_hit("noise", 10.0, now), bm25_hit("strong", 5.0, now)],
                vec![("noise".to_string(), 0.5), ("strong".to_string(), 0.9)],
                None,
            )
            .expect("fusion succeeds");

        let noise = results
            .iter()
            .find(|r| r.id == "noise")
            .expect("noise kept via BM25");
        let strong = results
            .iter()
            .find(|r| r.id == "strong")
            .expect("strong present");
        assert_eq!(noise.vector_score, 0.0, "below-floor cosine must not score");
        assert!(strong.vector_score > 0.0, "above-floor cosine must survive");
    }

    #[test]
    fn test_vector_floor_excludes_vector_only_noise_entirely() {
        // A vector-only candidate below the floor must not enter the pool at
        // all (before the floor it would be max-normalized to full weight).
        let mut config = test_config();
        config.search.vector_similarity_floor = 0.8;
        let engine = HybridSearchEngine::new(config);
        let now = Utc::now().timestamp();

        let results = engine
            .fuse_with_vector(
                vec![bm25_hit("lexical", 10.0, now)],
                vec![("ghost".to_string(), 0.3)],
                None,
            )
            .expect("fusion succeeds");
        assert!(
            results.iter().all(|r| r.id != "ghost"),
            "below-floor vector-only candidate must be dropped"
        );
    }

    // ── WS-1(b): match-quality decay relief ────────────────────────────────

    #[test]
    fn test_relieve_decay_identity_when_disabled() {
        // relief == 0.0 (shipped default) → exact identity for any inputs.
        for decay in [0.05, 0.26, 1.0] {
            for strength in [0.0, 0.5, 1.0] {
                assert_eq!(relieve_decay(decay, strength, 0.0), decay);
            }
        }
    }

    #[test]
    fn test_relieve_decay_formula_and_clamps() {
        // Perfect match + full relief cancels decay entirely.
        assert!((relieve_decay(0.26, 1.0, 1.0) - 1.0).abs() < 1e-9);
        // Half relief on a perfect match: 0.26 + 0.74*0.5 = 0.63.
        assert!((relieve_decay(0.26, 1.0, 0.5) - 0.63).abs() < 1e-9);
        // Zero-strength match gets no relief.
        assert!((relieve_decay(0.26, 0.0, 1.0) - 0.26).abs() < 1e-9);
        // Out-of-range inputs clamp instead of over-relieving.
        assert!((relieve_decay(0.26, 2.0, 5.0) - 1.0).abs() < 1e-9);
        assert!((relieve_decay(0.26, -1.0, 1.0) - 0.26).abs() < 1e-9);
    }

    #[test]
    fn test_relief_lets_old_needle_outrank_fresh_weak_match() {
        // Cycle/012 buried-needle shape: the only strong lexical match is 60
        // days old (l1_lambda=0.03 → decay ≈ 0.165) and loses to a fresh,
        // loosely-matching chunk. With relief enabled the needle wins.
        let now = Utc::now().timestamp();
        let old_ts = now - 60 * 86400;
        let bm25 = || {
            vec![
                bm25_hit("needle", 10.0, old_ts),
                bm25_hit("fresh_weak", 3.0, now),
            ]
        };
        let needle_decay = |results: &[HybridSearchResult]| {
            results
                .iter()
                .find(|r| r.id == "needle")
                .expect("needle present")
                .time_decay_factor
        };

        let baseline_engine = HybridSearchEngine::new(test_config());
        let baseline = baseline_engine
            .fuse_with_vector(bm25(), vec![], None)
            .expect("fusion succeeds");
        assert_eq!(
            baseline[0].id, "fresh_weak",
            "without relief the fresh weak match must outrank the decayed needle"
        );

        let mut relieved_config = test_config();
        relieved_config.search.decay_match_relief = 0.8;
        let relieved_engine = HybridSearchEngine::new(relieved_config);
        let relieved = relieved_engine
            .fuse_with_vector(bm25(), vec![], None)
            .expect("fusion succeeds");
        assert_eq!(
            relieved[0].id, "needle",
            "with relief the strongest match must survive its age"
        );
        // The relieved decay is what lands in time_decay_factor.
        assert!(needle_decay(&relieved) > needle_decay(&baseline));
    }

    /// Minimal `Chunk` with neutral fields; tests clone + mutate the one field
    /// under test so they isolate the multiplier from every other input.
    pub(super) fn base_chunk() -> crate::storage::Chunk {
        crate::storage::Chunk {
            id: "c1".to_string(),
            content: "identical content".to_string(),
            stream: "s".to_string(),
            level: 0,
            score: 1.0,
            timestamp: 0,
            consolidated: false,
            dormant: false,
            in_progress: false,
            prompt_version: None,
            source_ids: None,
            last_decay: None,
            metadata: None,
            importance: None,
            persistent: false,
            last_implicit_boost: None,
            access_count: 0,
            source: None,
            created_by: None,
            updated_at: None,
            valid_from: None,
            valid_until: None,
            is_latest: true,
            superseded_by: None,
            supersedes_id: None,
            root_memory_id: None,
            version: 1,
            memory_type: None,
            extraction_meta: None,
            deleted_at: None,
            trust_level: None,
            ingester_user_id: None,
            alpha: 1.0,
            beta: 1.0,
            harmful_count: 0,
            n_ratings: 0,
            last_rated_at: None,
            provenance_role: crate::storage::ProvenanceRole::Claim,
            fragment: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn test_trust_provenance_multiplier_a1_outranks_a2() {
        // AC: a1 (full trust) must rank above a2 (derived) for identical content.
        let mut a1 = base_chunk();
        a1.trust_level = Some("a1".to_string());
        let mut a2 = base_chunk();
        a2.trust_level = Some("a2".to_string());

        let m_a1 = trust_provenance_multiplier(&a1);
        let m_a2 = trust_provenance_multiplier(&a2);

        assert!(m_a1 > m_a2, "a1 ({m_a1}) should outrank a2 ({m_a2})");
        assert!((m_a1 - 1.00).abs() < 1e-9);
        assert!((m_a2 - 0.92).abs() < 1e-9);
    }

    #[test]
    fn test_trust_provenance_multiplier_none_equals_a1() {
        // None trust_level is backward-compat for "a1" — identical multiplier.
        let none = base_chunk();
        let mut a1 = base_chunk();
        a1.trust_level = Some("a1".to_string());
        assert!(
            (trust_provenance_multiplier(&none) - trust_provenance_multiplier(&a1)).abs() < 1e-9
        );
    }

    #[test]
    fn test_trust_provenance_multiplier_claim_outranks_cue_and_evidence() {
        // AC: Claim > Cue for an identical pre-sort score; Evidence lowest.
        let claim = base_chunk(); // provenance_role defaults to Claim
        let mut cue = base_chunk();
        cue.provenance_role = crate::storage::ProvenanceRole::Cue;
        let mut evidence = base_chunk();
        evidence.provenance_role = crate::storage::ProvenanceRole::Evidence;

        let m_claim = trust_provenance_multiplier(&claim);
        let m_cue = trust_provenance_multiplier(&cue);
        let m_evidence = trust_provenance_multiplier(&evidence);

        assert!(
            m_claim > m_cue,
            "Claim ({m_claim}) should outrank Cue ({m_cue})"
        );
        assert!(
            m_cue > m_evidence,
            "Cue ({m_cue}) should outrank Evidence ({m_evidence})"
        );
    }

    use crate::storage::FactType;

    /// SearchConfig with the attribution knobs enabled — mirrors the
    /// eval/production calibration the brief recommends (boost 1.4).
    fn boosted_search_config() -> SearchConfig {
        let mut cfg = test_config().search;
        cfg.user_state_boost = 1.4;
        cfg.agent_fact_damp = 1.0; // conservative start: no damp on assistant
        cfg
    }

    #[test]
    fn test_attribution_multiplier_none_is_neutral() {
        // Legacy chunks / unlabeled transcripts (attributed_to == None) must
        // never be penalised or boosted — hard 1.0 regardless of fact_type.
        let cfg = boosted_search_config();
        assert!((attribution_multiplier(None, None, &cfg) - 1.0).abs() < 1e-9);
        assert!(
            (attribution_multiplier(None, Some(&FactType::PreferenceOrDecision), &cfg) - 1.0).abs()
                < 1e-9
        );
    }

    #[test]
    fn test_attribution_multiplier_user_state_is_boosted() {
        // attributed_to == "user" with a state-bearing fact_type gets the boost.
        let cfg = boosted_search_config();
        let pref =
            attribution_multiplier(Some("user"), Some(&FactType::PreferenceOrDecision), &cfg);
        let state = attribution_multiplier(Some("user"), Some(&FactType::ProjectState), &cfg);
        assert!(
            pref > 1.0,
            "user PreferenceOrDecision ({pref}) should be > 1.0"
        );
        assert!(state > 1.0, "user ProjectState ({state}) should be > 1.0");
        assert!((pref - 1.4).abs() < 1e-9);
        assert!((state - 1.4).abs() < 1e-9);
    }

    #[test]
    fn test_attribution_multiplier_user_non_state_is_neutral() {
        // A user-authored *encyclopedic* fact is not state — stays neutral so we
        // boost mutable state, not every user utterance.
        let cfg = boosted_search_config();
        let m = attribution_multiplier(Some("user"), Some(&FactType::Fact), &cfg);
        assert!(
            (m - 1.0).abs() < 1e-9,
            "user Fact should be neutral, got {m}"
        );
    }

    #[test]
    fn test_attribution_multiplier_assistant_is_neutral_by_default() {
        // attributed_to == "assistant" is NOT penalised by default (agent_fact_damp
        // == 1.0): agent-authored facts must still reach top_k.
        let cfg = boosted_search_config();
        let m = attribution_multiplier(Some("assistant"), Some(&FactType::Fact), &cfg);
        assert!(
            (m - 1.0).abs() < 1e-9,
            "assistant should be neutral, got {m}"
        );
    }

    #[test]
    fn test_attribution_multiplier_assistant_damp_when_configured() {
        // When the operator opts into damping, assistant-authored *state* facts
        // (those that compete with user state) are scaled down.
        let mut cfg = boosted_search_config();
        cfg.agent_fact_damp = 0.85;
        let state = attribution_multiplier(
            Some("assistant"),
            Some(&FactType::PreferenceOrDecision),
            &cfg,
        );
        assert!(
            (state - 0.85).abs() < 1e-9,
            "assistant state-fact damp expected 0.85, got {state}"
        );
        // Encyclopedic assistant facts (Fact/Event/Experience) stay neutral —
        // damping them would regress knowledge-update retrieval (Greptile #25 P2).
        let encyclopedic = attribution_multiplier(Some("assistant"), Some(&FactType::Fact), &cfg);
        assert!(
            (encyclopedic - 1.0).abs() < 1e-9,
            "assistant encyclopedic Fact must stay neutral, got {encyclopedic}"
        );
    }

    #[test]
    fn test_attribution_multiplier_default_config_byte_identical() {
        // With the shipped default config every branch returns 1.0 — the fused
        // score is unchanged for existing databases.
        let cfg = test_config().search;
        for attr in [None, Some("user"), Some("assistant"), Some("other")] {
            for ft in [
                None,
                Some(&FactType::PreferenceOrDecision),
                Some(&FactType::ProjectState),
                Some(&FactType::Fact),
            ] {
                let m = attribution_multiplier(attr, ft, &cfg);
                assert!(
                    (m - 1.0).abs() < 1e-9,
                    "default config must be neutral for attr={attr:?} ft={ft:?}, got {m}"
                );
            }
        }
    }

    /// Integration-style simulation of the fusion ranking: 1 updated user-state
    /// fact competing against 15 agent-authored facts that are lexically closer
    /// to the query (higher raw fusion_score) plus 4 other user facts. Mirrors
    /// the knowledge-update flooding case (eggs / National Geographic) where the
    /// latest user statement is pushed out of top_k.
    ///
    /// Reproduces `fuse_with_vector`'s scoring shape (final = fusion * attrib,
    /// sort desc) without RocksDB so it runs under `--lib`.
    fn rank_ids(
        items: &[(&str, f64, Option<&str>, Option<FactType>)],
        cfg: &SearchConfig,
    ) -> Vec<String> {
        let mut scored: Vec<(String, f64)> = items
            .iter()
            .map(|(id, fusion, attr, ft)| {
                let attrib = attribution_multiplier(*attr, ft.as_ref(), cfg);
                ((*id).to_string(), *fusion * attrib)
            })
            .collect();
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn test_paired_retrieval_user_state_reaches_top5() {
        // 15 agent-authored facts, each lexically closer to the query than the
        // updated user-state fact (higher raw fusion).
        let mut items: Vec<(&str, f64, Option<&str>, Option<FactType>)> = Vec::new();
        let agent_ids: Vec<String> = (0..15).map(|i| format!("agent_{i}")).collect();
        for (i, id) in agent_ids.iter().enumerate() {
            // 0.500..0.514 — all above the user-state fusion of 0.45.
            items.push((
                id.as_str(),
                0.500 + i as f64 * 0.001,
                Some("assistant"),
                Some(FactType::Fact),
            ));
        }
        // 4 unrelated user facts (low fusion) + the critical updated user-state fact.
        items.push((
            "user_other_0",
            0.20,
            Some("user"),
            Some(FactType::PreferenceOrDecision),
        ));
        items.push((
            "user_other_1",
            0.21,
            Some("user"),
            Some(FactType::PreferenceOrDecision),
        ));
        items.push((
            "user_other_2",
            0.22,
            Some("user"),
            Some(FactType::ProjectState),
        ));
        items.push((
            "user_other_3",
            0.23,
            Some("user"),
            Some(FactType::ProjectState),
        ));
        items.push((
            "user_state_latest",
            0.45,
            Some("user"),
            Some(FactType::PreferenceOrDecision),
        ));

        // Default config: flooding pushes the user-state fact below top_k.
        let neutral = test_config().search;
        let ranked_neutral = rank_ids(&items, &neutral);
        let pos_neutral = ranked_neutral
            .iter()
            .position(|id| id == "user_state_latest")
            .expect("present");
        assert!(
            pos_neutral >= 5,
            "without boost the user-state fact should be flooded out of top-5, got pos {pos_neutral}"
        );

        // Boosted config: 0.45 * 1.4 = 0.63 > all agent fusion (<=0.514) → top-1.
        let boosted = boosted_search_config();
        let ranked_boosted = rank_ids(&items, &boosted);
        let pos_boosted = ranked_boosted
            .iter()
            .position(|id| id == "user_state_latest")
            .expect("present");
        assert!(
            pos_boosted < 5,
            "with boost the user-state fact must reach top-5, got pos {pos_boosted}"
        );
    }
}
