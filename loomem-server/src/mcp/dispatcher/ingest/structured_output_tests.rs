//! `memory_ingest` with `structured_output` on the active provider: the
//! extraction request carries the `json_schema` reply format; without the
//! flag it does not.
use super::fixtures::*;
use super::*;

use std::sync::Mutex;

/// A loopback chat provider that keeps every request body and answers one
/// fact.
async fn capturing_provider() -> (String, Arc<Mutex<Vec<Value>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(body);
                let content = serde_json::json!({"facts": [fact(None)]}).to_string();
                axum::Json(serde_json::json!({
                    "choices": [{"finish_reason": "stop", "message": {"content": content}}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, bodies)
}

/// Run one production `memory_ingest` against the capturing provider and
/// return the extraction request bodies it received.
async fn extraction_bodies(structured_output: bool) -> Vec<Value> {
    let (url, bodies) = capturing_provider().await;
    let (_, original) = crate::tests::make_test_app();
    let mut config = original.config.clone();
    config.knowledge_extraction.enabled = true;
    config.knowledge_extraction.max_transcript_tokens = 20000;
    config.knowledge_extraction.contradiction_check = false;
    config.llm.provider = "local".to_string();
    config.llm.providers.clear();
    let entry = serde_json::json!({"base_url": url, "structured_output": structured_output});
    config
        .llm
        .providers
        .insert("local".to_string(), serde_json::from_value(entry).unwrap());
    let (_, state) = crate::tests::make_test_app_cfg(config);
    let result = tool_ingest(
        &state,
        args("user: I prefer quiet accommodation."),
        "structured",
        None,
    )
    .await
    .unwrap();
    assert_ne!(result.is_error, Some(true), "{:?}", result.content);
    let bodies = bodies.lock().unwrap();
    bodies
        .iter()
        .filter(|body| {
            body["messages"][0]["content"]
                .as_str()
                .is_some_and(|prompt| prompt.contains("Extract factual knowledge"))
        })
        .cloned()
        .collect()
}

#[tokio::test]
async fn ingest_sends_the_schema_when_the_provider_sets_structured_output() {
    let bodies = extraction_bodies(true).await;
    assert_eq!(bodies.len(), 1);
    let format = &bodies[0]["response_format"];
    assert_eq!(format["type"], "json_schema");
    assert_eq!(format["json_schema"]["name"], "extracted_facts");
    assert_eq!(
        format["json_schema"]["schema"]["properties"]["facts"]["items"]["properties"]["fact_type"]
            ["enum"][0],
        "preference_or_decision"
    );
}

#[tokio::test]
async fn ingest_sends_no_schema_without_the_flag() {
    let bodies = extraction_bodies(false).await;
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("response_format").is_none());
}
