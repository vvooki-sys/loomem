//! `compress` against a one-shot mock provider: the regex fallback covers
//! every failed call, and without `fallback_to_regex` the error reaches the
//! caller. Kept out of `llm.rs`, which is over the file size limit.

use super::*;

const TEXT: &str = "One fact. Two facts. Three facts. Four facts. Five facts.";

fn mock_config(base_url: String, fallback_to_regex: bool) -> LlmConfig {
    let mut cfg = LlmConfig {
        provider: "mock".to_string(),
        fallback_to_regex,
        ..LlmConfig::default()
    };
    cfg.providers.insert(
        "mock".to_string(),
        LlmProviderConfig {
            base_url,
            api_key_env: None,
            chat: Default::default(),
        },
    );
    cfg
}

/// Run `compress` once against a server that answers `status` and `body`.
async fn compress_against(
    status: &str,
    body: &str,
    fallback_to_regex: bool,
) -> Result<(String, Usage)> {
    let (base_url, server) = crate::test_http::serve_once(status, body, None).await;
    let cfg = mock_config(base_url, fallback_to_regex);
    let result = tokio::time::timeout(
        crate::test_http::DEADLINE,
        compress(&Client::new(), &cfg, &[TEXT.to_string()], None),
    )
    .await
    .expect("compress did not finish in time");
    crate::test_http::finish(server).await;
    result
}

/// A 404 (for example a model the provider does not know) is not retried.
/// Before step 4 it failed on attempt 1 without the regex fallback.
#[tokio::test]
async fn compress_falls_back_to_regex_on_a_client_error() {
    let (summary, usage) = compress_against("404 Not Found", "no such model", true)
        .await
        .expect("a 404 falls back to regex");
    assert_eq!(summary, regex_compress(TEXT));
    assert_eq!((usage.prompt_tokens, usage.completion_tokens), (0, 0));
}

#[tokio::test]
async fn compress_without_fallback_returns_the_client_error() {
    let err = compress_against("404 Not Found", "no such model", false)
        .await
        .expect_err("no fallback: the 404 is an error");
    let shown = format!("{err:#}");
    assert!(shown.contains("404"), "{shown}");
    assert!(shown.contains("no such model"), "{shown}");
}

/// A 2xx reply cut at the output cap is a failed call too.
#[tokio::test]
async fn compress_falls_back_to_regex_on_a_truncated_reply() {
    let reply = r#"{"choices":[{"finish_reason":"length","message":{"content":"One fact. Two"}}]}"#;
    let (summary, _) = compress_against("200 OK", reply, true)
        .await
        .expect("a truncated reply falls back to regex");
    assert_eq!(summary, regex_compress(TEXT));
}

#[tokio::test]
async fn compress_uses_a_stopped_reply() {
    let reply = r#"{"choices":[{"finish_reason":"stop","message":{"content":"Five facts."}}],"usage":{"prompt_tokens":7,"completion_tokens":3}}"#;
    let (summary, usage) = compress_against("200 OK", reply, true)
        .await
        .expect("a stopped reply is used");
    assert_eq!(summary, "Five facts.");
    assert_eq!((usage.prompt_tokens, usage.completion_tokens), (7, 3));
}
