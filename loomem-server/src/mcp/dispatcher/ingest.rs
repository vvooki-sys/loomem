//! MCP transcript sources and derived facts share an explicit provenance contract.
use super::*;
use loomem_core::memory_extractor::{ExtractedFact, ExtractionChat, ExtractionOutcome};
use loomem_core::storage::{Chunk, ExtractionMeta, ProvenanceRole};

trait Clock {
    fn timestamp(&self) -> i64;
}

struct SystemClock;

impl Clock for SystemClock {
    fn timestamp(&self) -> i64 {
        crate::evaluation_clock::now().0
    }
}

#[cfg(test)]
struct FixedClock;

#[cfg(test)]
impl Clock for FixedClock {
    fn timestamp(&self) -> i64 {
        1_792_432_800
    }
}

/// Upper bound on sanitisation passes in `prepare`. The sanitizer's entity
/// decode chains `&amp;` → `&` and `&lt;` → `<` within one pass, so a pass
/// peels `&amp;lt;` straight to `<tag>`; each further `&amp;` layer costs one
/// more pass, then one pass strips the tag and one confirms the fixpoint
/// (`&amp;amp;lt;` → `&amp;lt;` → `<tag>` → stripped → stable). Four covers
/// triple-encoded input; quadruple and deeper is refused. Pinned by
/// `test_redact_for_sink_fixpoint_converges_on_encoded_html`.
const SANITIZE_MAX_PASSES: usize = 4;

#[derive(Deserialize)]
pub(super) struct IngestArgs {
    content: String,
    conversation_date: Option<String>,
}

struct IngestContext<'a> {
    state: &'a Arc<AppState>,
    source_id: String,
    content: String,
    conversation_date: Option<String>,
    stream: &'a str,
    user_id: Option<String>,
    timestamp: u64,
}

pub(super) trait IngestPersistence {
    async fn persist(
        &self,
        state: &Arc<AppState>,
        chunk: Chunk,
    ) -> Result<String, handlers::AppError>;

    /// Read a chunk back exactly as the sink stored it, so byte ranges can
    /// be cut from the persisted bytes rather than from what was handed in.
    async fn persisted(
        &self,
        state: &Arc<AppState>,
        id: &str,
    ) -> Result<Option<Chunk>, handlers::AppError> {
        state
            .store
            .get_chunk(id)
            .map_err(handlers::AppError::Internal)
    }
}

pub(super) struct RealPersistence;

impl IngestPersistence for RealPersistence {
    async fn persist(
        &self,
        state: &Arc<AppState>,
        chunk: Chunk,
    ) -> Result<String, handlers::AppError> {
        let content = chunk.content.clone();
        let stream = chunk.stream.clone();
        let level = chunk.level;
        let timestamp = i64::try_from(chunk.timestamp).map_err(|_| {
            handlers::AppError::Internal(anyhow::anyhow!("Ingest timestamp out of range"))
        })?;
        handlers::ingest::persist_chunk(
            state, chunk, &content, "default", "default", &stream, level, timestamp, None, None,
        )
        .await
    }
}

pub(super) async fn tool_ingest(
    state: &Arc<AppState>,
    args: Value,
    stream: &str,
    user_id: Option<String>,
) -> Result<ToolResult, JsonRpcError> {
    let context = prepare(state, args, stream, user_id, &SystemClock)?;
    let source = match store_source(&context, &RealPersistence).await {
        Ok(source) => source,
        Err(result) => return Ok(result),
    };
    let report = fragments::store(&context, &source, &RealPersistence).await;
    let result = extract_with_configured_chat(&context).await?;
    Ok(fragments::append_report(
        result,
        &source.id,
        report.as_ref(),
    ))
}

async fn extract_with_configured_chat(
    context: &IngestContext<'_>,
) -> Result<ToolResult, JsonRpcError> {
    let state = context.state;
    if !state.config.knowledge_extraction.enabled {
        let result = ToolResult::text(format!(
            "Stored source transcript (id: {}). Knowledge extraction disabled.",
            context.source_id
        ));
        return Ok(extraction_receipt::unavailable(
            result,
            &context.source_id,
            None,
        ));
    }
    let provider = match state.config.llm.active_provider() {
        Ok(provider) => provider,
        Err(error) => {
            tracing::warn!("memory_ingest extraction skipped: {error}");
            let result = ToolResult::error(with_source(
                context,
                "Extraction failed: LLM provider unavailable. No facts stored.",
            ));
            return Ok(extraction_receipt::unavailable(
                result,
                &context.source_id,
                Some(&loomem_core::memory_extractor::ExtractionError::Provider(
                    error,
                )),
            ));
        }
    };
    let chat = loomem_core::memory_extractor::HttpExtractionChat::new(
        &state.http_client,
        provider,
        &state.config.knowledge_extraction,
    );
    extract(&chat, &RealPersistence, context).await
}

#[cfg(test)]
pub(super) async fn tool_ingest_with(
    chat: &impl ExtractionChat,
    state: &Arc<AppState>,
    args: Value,
    stream: &str,
    user_id: Option<String>,
) -> Result<ToolResult, JsonRpcError> {
    tool_ingest_with_sink(chat, &RealPersistence, state, args, stream, user_id).await
}

#[cfg(test)]
pub(super) async fn tool_ingest_with_sink(
    chat: &impl ExtractionChat,
    sink: &impl IngestPersistence,
    state: &Arc<AppState>,
    args: Value,
    stream: &str,
    user_id: Option<String>,
) -> Result<ToolResult, JsonRpcError> {
    let context = prepare(state, args, stream, user_id, &FixedClock)?;
    let source = match store_source(&context, sink).await {
        Ok(source) => source,
        Err(result) => return Ok(result),
    };
    let report = fragments::store(&context, &source, sink).await;
    let result = extract(chat, sink, &context).await?;
    Ok(fragments::append_report(
        result,
        &source.id,
        report.as_ref(),
    ))
}

fn prepare<'a>(
    state: &'a Arc<AppState>,
    args: Value,
    stream: &'a str,
    user_id: Option<String>,
    clock: &impl Clock,
) -> Result<IngestContext<'a>, JsonRpcError> {
    let args: IngestArgs = serde_json::from_value(args)
        .map_err(|_| JsonRpcError::invalid_params("Invalid ingest arguments"))?;
    if let Some(date) = args.conversation_date.as_deref() {
        let parsed = loomem_core::timefmt::parse_ymd_dashed(date)
            .ok_or_else(|| JsonRpcError::invalid_params("conversation_date must be YYYY-MM-DD"))?;
        if loomem_core::timefmt::date_ymd(parsed).as_deref() != Some(date) {
            return Err(JsonRpcError::invalid_params(
                "conversation_date must be YYYY-MM-DD",
            ));
        }
    }
    let timestamp = u64::try_from(clock.timestamp())
        .map_err(|_| JsonRpcError::invalid_params("Ingest timestamp out of range"))?;
    // Sanitise to a fixpoint: the sink re-applies the same pipeline on every
    // write, and byte ranges (fragments) are only meaningful if that
    // re-application changes nothing. Drifting content is refused outright
    // rather than stored in a form the segmenter never saw.
    let content = state
        .pii_filter
        .redact_for_sink_fixpoint(&args.content, SANITIZE_MAX_PASSES)
        .ok_or_else(|| {
            JsonRpcError::invalid_params(
                "content did not stabilise under sanitisation (nested HTML encoding); nothing stored",
            )
        })?;
    Ok(IngestContext {
        state,
        source_id: uuid::Uuid::new_v4().to_string(),
        content,
        conversation_date: args.conversation_date,
        stream,
        user_id,
        timestamp,
    })
}

/// Persist the canonical source; on success returns the chunk exactly as it
/// was handed to the sink. Fragments are cut from the bytes the sink actually
/// stored (`fragments::store` reads them back and checks they match).
async fn store_source(
    context: &IngestContext<'_>,
    sink: &impl IngestPersistence,
) -> Result<Chunk, ToolResult> {
    let mut source = base_chunk(
        context,
        context.source_id.clone(),
        context.content.clone(),
        "source",
    );
    source.consolidated = true;
    source.provenance_role = ProvenanceRole::Evidence;
    source.source = Some(SourceTag::from_agent("mcp-ingest-source"));
    sink.persist(context.state, source.clone()).await.map(|_| source).map_err(|_| {
        ToolResult::error(format!(
            "Source persistence failed (id: {}). Source may exist; no extraction or fact writes started.",
            context.source_id))
    })
}

async fn extract(
    chat: &impl ExtractionChat,
    sink: &impl IngestPersistence,
    context: &IngestContext<'_>,
) -> Result<ToolResult, JsonRpcError> {
    let reference_date = context.conversation_date.as_deref().unwrap_or("unknown");
    let outcome = loomem_core::memory_extractor::extract_knowledge_with(
        chat,
        &context.state.config.knowledge_extraction,
        &context.content,
        reference_date,
    )
    .await;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            let (status, reason) = error.status_and_reason();
            let result = ToolResult::error(with_source(
                context,
                &format!("Extraction failed ({status}): {reason}. No facts stored."),
            ));
            return Ok(extraction_receipt::unavailable(
                result,
                &context.source_id,
                Some(&error),
            ));
        }
    };
    let writes = extraction_receipt::persist_facts(context, sink, &outcome).await;
    let result = ToolResult::text(with_source(
        context,
        &ingest_summary(&outcome, writes.stored, writes.failed),
    ));
    Ok(writes.attach(result, &context.source_id, &outcome))
}

fn with_source(context: &IngestContext<'_>, message: &str) -> String {
    format!("Source stored (id: {}). {message}", context.source_id)
}

fn marker(context: &IngestContext<'_>, kind: &str) -> Value {
    serde_json::json!({"_loomem_ingest": {"version":1,"kind":kind,
        "conversation_date":context.conversation_date}})
}

fn base_chunk(context: &IngestContext<'_>, id: String, content: String, kind: &str) -> Chunk {
    Chunk {
        id,
        content,
        stream: context.stream.to_string(),
        level: 0,
        score: 1.0,
        timestamp: context.timestamp,
        consolidated: false,
        dormant: false,
        in_progress: false,
        prompt_version: None,
        source_ids: None,
        last_decay: None,
        metadata: Some(marker(context, kind)),
        importance: Some(1.0),
        persistent: true,
        last_implicit_boost: None,
        access_count: 0,
        source: Some(SourceTag::from_agent("mcp-ingest")),
        created_by: Some("mcp".into()),
        updated_at: Some(context.timestamp),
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
        trust_level: Some("a2".into()),
        ingester_user_id: context.user_id.clone(),
        alpha: 1.0,
        beta: 1.0,
        harmful_count: 0,
        n_ratings: 0,
        last_rated_at: None,
        provenance_role: ProvenanceRole::Claim,
        fragment: None,
        extra: Default::default(),
    }
}

fn fact_chunk(context: &IngestContext<'_>, fact: &ExtractedFact) -> Chunk {
    let mut chunk = base_chunk(
        context,
        uuid::Uuid::new_v4().to_string(),
        context.state.pii_filter.redact_for_sink(&fact.content),
        "fact",
    );
    let meta = fact_meta(context, fact);
    chunk.level = 1;
    chunk.source_ids = Some(vec![context.source_id.clone()]);
    chunk.importance = Some(if fact.fact_type == "preference_or_decision" {
        2.0_f64.max(fact.confidence)
    } else {
        fact.confidence
    });
    chunk.valid_from = meta.event_date_unix();
    chunk.extraction_meta = Some(meta);
    chunk.memory_type = Some(
        match fact.fact_type.as_str() {
            "fact" | "preference_or_decision" | "experience" => "static",
            _ => "dynamic",
        }
        .to_string(),
    );
    chunk
}

fn fact_meta(context: &IngestContext<'_>, fact: &ExtractedFact) -> ExtractionMeta {
    let mut meta = fact.to_extraction_meta(
        Some(context.source_id.clone()),
        &context.state.config.knowledge_extraction.model,
    );
    for value in [
        &mut meta.subject,
        &mut meta.event_date,
        &mut meta.event_date_context,
        &mut meta.topic,
        &mut meta.attributed_to,
        &mut meta.extraction_model,
    ]
    .into_iter()
    .flatten()
    {
        *value = context.state.pii_filter.redact_for_sink(value);
    }
    meta.event_date = meta.event_date.filter(|date| {
        loomem_core::timefmt::parse_ymd_dashed(date)
            .and_then(loomem_core::timefmt::date_ymd)
            .is_some_and(|printed| printed == *date)
    });
    meta
}

fn ingest_summary(outcome: &ExtractionOutcome, stored: usize, skipped: usize) -> String {
    let mut message = format!(
        "Extracted {} facts from conversation, stored {}, skipped {}.",
        outcome.facts.len(),
        stored,
        skipped
    );
    if let Some(first) = outcome.failures.first() {
        message.push_str(&format!(" Warning: {} extraction chunk(s) failed; facts may be incomplete. First error ({}): {}",
            outcome.failures.len(), first.status_label(), first.reason));
    }
    if skipped > 0 {
        message
            .push_str(" Unconfirmed fact writes may exist after partial storage/index failures.");
    }
    // Evaluation/test-only: a default build must keep the summary text
    // identical to the pre-receipt wording.
    #[cfg(any(test, feature = "evaluation"))]
    if outcome.fact_limit_reached {
        message.push_str(&format!(
            " Fact limit reached: processed {}/{} input chunks; discarded {} generated facts.",
            outcome.input_chunks_processed, outcome.input_chunks_total, outcome.discarded_facts
        ));
        if outcome.discarded_facts > 0
            || outcome.input_chunks_processed < outcome.input_chunks_total
        {
            message.push_str(" Warning: extraction was capped; facts may be incomplete.");
        }
    }
    message
}

#[cfg(feature = "evaluation")]
pub(crate) use extraction_receipt::ExpectedFact;
mod extraction_receipt;
mod fragments;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod fragment_tests;
#[cfg(test)]
mod grounding_tests;
#[cfg(test)]
mod prompt_variant_tests;
#[cfg(test)]
mod stage1_acceptance_tests;
#[cfg(test)]
mod structured_output_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod completion_tests;

#[cfg(any(test, feature = "evaluation"))]
pub(crate) mod expected_bytes;
