//! HTTP transport; local metering is available only in evaluation builds.

use super::schema::{self, OrderedJson};
use super::{ChatHttpReply, ExtractionChat, KnowledgeExtractionConfig};
use crate::llm_provider::ResolvedProvider;
use anyhow::{Context, Result};
use reqwest::Client;
use std::time::Duration;

/// Production [`ExtractionChat`]: posts to the active provider's chat endpoint.
pub struct HttpExtractionChat<'a> {
    client: &'a Client,
    provider: ResolvedProvider,
    /// `Some` only when the provider sets `structured_output`.
    response_format: Option<OrderedJson>,
}

impl<'a> HttpExtractionChat<'a> {
    /// The reply schema comes from `extraction_config`'s fact types, so every
    /// caller sends the same format.
    pub fn new(
        client: &'a Client,
        provider: ResolvedProvider,
        extraction_config: &KnowledgeExtractionConfig,
    ) -> Self {
        let response_format = provider
            .chat
            .structured_output
            .then(|| schema::response_format(&schema::fact_type_keys(extraction_config)));
        Self {
            client,
            provider,
            response_format,
        }
    }

    /// The body to send: the provider options applied, plus `response_format`
    /// last, with its key order kept. Without it the body is today's
    /// request, byte for byte.
    fn request_body(&self, request_body: &serde_json::Value) -> OrderedJson {
        let body = self.provider.chat_body(request_body.clone());
        match (&self.response_format, body) {
            (Some(format), serde_json::Value::Object(map)) => {
                let mut entries: Vec<(String, OrderedJson)> = map
                    .into_iter()
                    .map(|(key, value)| (key, OrderedJson::Leaf(value)))
                    .collect();
                entries.push(("response_format".to_string(), format.clone()));
                OrderedJson::Object(entries)
            }
            (_, body) => OrderedJson::Leaf(body),
        }
    }
}

impl ExtractionChat for HttpExtractionChat<'_> {
    fn chat(
        &self,
        request_body: &serde_json::Value,
    ) -> impl std::future::Future<Output = Result<ChatHttpReply>> + Send {
        // Clone captures so the future owns them (Send, no borrow across await).
        let client = self.client.clone();
        let provider = self.provider.clone();
        let body = self.request_body(request_body);
        // `chat_body` leaves `model` as it is.
        let model = request_body["model"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        async move {
            let provider_url = provider.chat_completions_url();
            let endpoint = endpoint(&provider_url)?;
            let timeout = provider.background_timeout(request_timeout(&endpoint)?);
            let request = provider
                .authorize(client.post(&endpoint))
                .header("Content-Type", "application/json")
                .json(&body)
                .timeout(timeout);
            let response = provider
                .send_chat(request, "memory_extractor", &model)
                .await
                .context("Failed to send extraction request")?;
            let status = response.status().as_u16();
            let body = response
                .text()
                .await
                .context("Failed to read extraction response body")?;
            Ok(ChatHttpReply { status, body })
        }
    }
}

fn request_timeout(_endpoint: &str) -> Result<Duration> {
    #[cfg(feature = "evaluation")]
    return evaluation_timeout(
        _endpoint,
        std::env::var("LOOMEM_EVALUATION_EXTRACTION_TIMEOUT_SECS"),
    );
    #[cfg(not(feature = "evaluation"))]
    Ok(Duration::from_secs(30))
}

#[cfg(feature = "evaluation")]
fn evaluation_timeout(
    endpoint: &str,
    value: Result<String, std::env::VarError>,
) -> Result<Duration> {
    let value = match value {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(Duration::from_secs(30)),
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("Invalid evaluation extraction timeout encoding")
        }
    };
    // A timeout override must never affect a direct provider request.
    evaluation_endpoint(endpoint, Ok(endpoint.to_string()))?;
    anyhow::ensure!(
        !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
        "Evaluation extraction timeout must be an integer in 1..=600 seconds"
    );
    let seconds = value
        .parse::<u64>()
        .context("Invalid evaluation extraction timeout")?;
    anyhow::ensure!(
        (1..=600).contains(&seconds),
        "Evaluation extraction timeout must be in 1..=600 seconds"
    );
    Ok(Duration::from_secs(seconds))
}

/// The provider URL, or in evaluation builds the local metering override.
fn endpoint(provider_url: &str) -> Result<String> {
    #[cfg(feature = "evaluation")]
    return evaluation_endpoint(
        provider_url,
        std::env::var("LOOMEM_EVALUATION_EXTRACTION_URL"),
    );
    #[cfg(not(feature = "evaluation"))]
    Ok(provider_url.to_string())
}

#[cfg(feature = "evaluation")]
fn evaluation_endpoint(
    provider_url: &str,
    value: Result<String, std::env::VarError>,
) -> Result<String> {
    let value = match value {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(provider_url.to_string()),
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("Invalid evaluation extraction endpoint encoding")
        }
    };
    anyhow::ensure!(
        value.starts_with("http://127.0.0.1:"),
        "Evaluation extraction endpoint must use literal loopback"
    );
    let url = reqwest::Url::parse(&value).context("Invalid evaluation extraction endpoint")?;
    anyhow::ensure!(
        is_local_metering_url(&url),
        "Evaluation extraction endpoint must be local loopback"
    );
    Ok(url.to_string())
}

#[cfg(feature = "evaluation")]
fn is_local_metering_url(url: &reqwest::Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/v1/chat/completions"
        && url.query().is_none()
        && url.fragment().is_none()
}

#[cfg(test)]
mod tests {
    use super::super::{schema, KnowledgeExtractionConfig};
    use super::*;

    const PROVIDER_URL: &str = "https://api.openai.com/v1/chat/completions";

    fn provider(base_url: &str, structured_output: bool) -> ResolvedProvider {
        ResolvedProvider {
            name: "local".to_string(),
            base_url: base_url.to_string(),
            api_key: None,
            chat: crate::llm_provider::ChatCapabilities {
                structured_output,
                ..Default::default()
            },
        }
    }

    fn request() -> serde_json::Value {
        super::super::build_extraction_request("m", "sys", 0, "chunk", 2000)
    }

    /// Flag off: the body is what the provider options make of today's
    /// request, byte for byte; the built-in `openai` provider too.
    #[test]
    fn body_without_the_flag_is_unchanged() {
        let client = Client::new();
        let config = KnowledgeExtractionConfig::default();
        // The built-in `openai` provider as resolution returns it without a
        // `[llm.providers.openai]` entry: default (identity) options.
        let openai = ResolvedProvider {
            name: crate::llm_provider::BUILTIN_OPENAI.to_string(),
            base_url: crate::llm_provider::OPENAI_BASE_URL.to_string(),
            api_key: Some("k".to_string()),
            chat: Default::default(),
        };
        for provider in [provider("http://x/v1", false), openai] {
            let expected = provider.chat_body(request());
            let chat = HttpExtractionChat::new(&client, provider, &config);
            assert_eq!(
                serde_json::to_string(&chat.request_body(&request())).unwrap(),
                serde_json::to_string(&expected).unwrap()
            );
        }
    }

    /// Flag on: exactly one extra key, `response_format`, with the schema of
    /// the configured fact types.
    #[test]
    fn body_with_the_flag_adds_only_the_response_format() {
        let client = Client::new();
        let config = KnowledgeExtractionConfig::default();
        let chat = HttpExtractionChat::new(&client, provider("http://x/v1", true), &config);
        let mut body = serde_json::to_value(chat.request_body(&request())).unwrap();
        let format = body
            .as_object_mut()
            .unwrap()
            .remove("response_format")
            .expect("response_format");
        assert_eq!(
            format,
            serde_json::to_value(schema::response_format(&schema::fact_type_keys(&config)))
                .unwrap()
        );
        assert_eq!(body, request());
    }

    /// The bytes sent keep the schema's field order: `content` comes before
    /// `confidence`, as in the prompt.
    #[test]
    fn wire_body_keeps_the_schema_field_order() {
        let client = Client::new();
        let config = KnowledgeExtractionConfig::default();
        let chat = HttpExtractionChat::new(&client, provider("http://x/v1", true), &config);
        let wire = serde_json::to_string(&chat.request_body(&request())).unwrap();
        let content = wire.find("\"content\":{\"type\"").expect("content");
        let confidence = wire.find("\"confidence\":{\"type\"").expect("confidence");
        assert!(content < confidence, "{wire}");
    }

    #[cfg(not(feature = "evaluation"))]
    #[test]
    fn production_endpoint_is_unchanged() {
        assert_eq!(endpoint(PROVIDER_URL).unwrap(), PROVIDER_URL);
        let ollama = "http://localhost:11434/v1/chat/completions";
        assert_eq!(endpoint(ollama).unwrap(), ollama);
        assert_eq!(
            request_timeout(PROVIDER_URL).unwrap(),
            Duration::from_secs(30)
        );
    }

    #[cfg(feature = "evaluation")]
    #[test]
    fn missing_override_uses_provider() {
        assert_eq!(
            evaluation_endpoint(PROVIDER_URL, Err(std::env::VarError::NotPresent)).unwrap(),
            PROVIDER_URL
        );
        assert_eq!(
            evaluation_timeout(PROVIDER_URL, Err(std::env::VarError::NotPresent)).unwrap(),
            Duration::from_secs(30)
        );
    }

    #[cfg(feature = "evaluation")]
    #[test]
    fn timeout_override_is_bounded_and_only_for_local_metering() {
        let local = "http://127.0.0.1:49152/v1/chat/completions";
        for seconds in [1, 30, 180, 600] {
            assert_eq!(
                evaluation_timeout(local, Ok(seconds.to_string())).unwrap(),
                Duration::from_secs(seconds)
            );
        }
        assert!(evaluation_timeout(PROVIDER_URL, Ok("180".to_string())).is_err());
        assert!(evaluation_timeout(
            "http://localhost:49152/v1/chat/completions",
            Ok("180".to_string())
        )
        .is_err());
    }

    #[cfg(feature = "evaluation")]
    #[test]
    fn invalid_timeout_fails_closed() {
        let local = "http://127.0.0.1:49152/v1/chat/completions";
        for value in [
            "",
            "0",
            "601",
            "-1",
            "+1",
            "1.5",
            " 180",
            "180 ",
            "forever",
            "18446744073709551616",
        ] {
            assert!(evaluation_timeout(local, Ok(value.to_string())).is_err());
        }
        assert!(evaluation_timeout(
            local,
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "invalid"
            )))
        )
        .is_err());
    }

    #[cfg(feature = "evaluation")]
    #[test]
    fn literal_loopback_metering_is_accepted() {
        let local = "http://127.0.0.1:49152/v1/chat/completions";
        assert_eq!(
            evaluation_endpoint(PROVIDER_URL, Ok(local.to_string())).unwrap(),
            local
        );
    }

    #[cfg(feature = "evaluation")]
    #[test]
    fn invalid_override_fails_closed() {
        for value in [
            "https://example.test/v1/chat/completions",
            "http://localhost:49152/v1/chat/completions",
            "http://127.1:49152/v1/chat/completions",
            "http://2130706433:49152/v1/chat/completions",
            "http://127.0.0.1/v1/chat/completions",
            "https://127.0.0.1:49152/v1/chat/completions",
            "http://user:password@127.0.0.1:49152/v1/chat/completions",
            "http://127.0.0.1:49152/v1/chat/completions?forward=1",
            "http://127.0.0.1:49152/v1/chat/completions#fragment",
            "http://127.0.0.1:49152/other",
            "not a URL",
        ] {
            assert!(evaluation_endpoint(PROVIDER_URL, Ok(value.to_string())).is_err());
        }
        assert!(evaluation_endpoint(
            PROVIDER_URL,
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "invalid"
            )))
        )
        .is_err());
    }
}
