//! Test fixtures must not be able to reach a real model.
//!
//! `LlmConfig::default()` reads its key from `OPENAI_API_KEY`. A fixture built
//! on it sends a paid request as soon as a test reaches an LLM or embedding
//! call while the developer has that variable exported. Default fixtures name
//! [`NO_MODEL_KEY_ENV`] instead, a variable nothing sets, and the guard tests
//! below fail when one does not.
//!
//! A test that needs a provider installs a local stub of its own on top of a
//! default fixture; the guard covers the defaults, not those stubs.

use crate::config::{Config, LlmConfig};

/// An API-key variable that is never set.
pub(crate) const NO_MODEL_KEY_ENV: &str = "LOOMEM_TEST_NO_MODEL_KEY";

/// Key variables of the common providers. The shipped `config.toml` only
/// names one of them; a fixture must not name any of them.
const KNOWN_PROVIDER_KEY_VARS: [&str; 5] = [
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "MISTRAL_API_KEY",
    "OPENROUTER_API_KEY",
];

/// The default LLM settings of a test fixture: [`LlmConfig::default`] without
/// a key it could resolve.
pub(crate) fn llm_config() -> LlmConfig {
    LlmConfig {
        api_key: None,
        api_key_env: NO_MODEL_KEY_ENV.to_string(),
        ..LlmConfig::default()
    }
}

/// The `[llm]` table of the shipped `config.toml`.
fn shipped_llm() -> LlmConfig {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../config.toml");
    let content = std::fs::read_to_string(path).expect("read config.toml");
    toml::from_str::<Config>(&content)
        .expect("parse config.toml")
        .llm
}

/// What lets `llm` resolve a provider key; empty when it cannot. A key
/// variable is allowed only when it is [`NO_MODEL_KEY_ENV`]: any other name,
/// known or not, is a violation. The embedding path reads the legacy
/// `api_key_env` (`get_api_key`), the completions path the active provider's
/// variable, so both are checked.
///
/// Independent of the environment of the machine: the resolution runs through
/// the production function with a lookup that holds a dummy key in every
/// variable but the sentinel, instead of reading the process environment.
pub(crate) fn violations(llm: &LlmConfig) -> Vec<String> {
    let mut found = Vec::new();
    if llm.api_key.as_deref().is_some_and(|key| !key.is_empty()) {
        found.push("llm.api_key is set".to_string());
    }
    let mut named = vec![("llm.api_key_env".to_string(), llm.api_key_env.as_str())];
    for (name, entry) in &llm.providers {
        if let Some(env) = entry.api_key_env.as_deref() {
            named.push((format!("llm.providers.{name}.api_key_env"), env));
        }
    }
    for (what, env) in named {
        if env != NO_MODEL_KEY_ENV {
            found.push(format!("{what} names {env}"));
        }
    }
    let every_variable_set =
        |name: &str| (name != NO_MODEL_KEY_ENV).then(|| "sk-dummy".to_string());
    if llm.completions_key_present_with(every_variable_set) {
        found.push("a completions key resolves when every variable is set".to_string());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm_provider::LlmProviderConfig;

    #[test]
    fn helper_output_is_clean_and_keeps_the_other_defaults() {
        let llm = llm_config();
        assert_eq!(violations(&llm), Vec::<String>::new());
        assert_eq!(llm.provider, LlmConfig::default().provider);
        assert_eq!(
            llm.embedding_provider,
            LlmConfig::default().embedding_provider
        );
    }

    #[test]
    fn default_search_fixture_cannot_see_a_model_key() {
        let llm = crate::hybrid_search::tests::test_config().llm;
        assert_eq!(llm.api_key_env, NO_MODEL_KEY_ENV);
        assert_eq!(violations(&llm), Vec::<String>::new());
    }

    /// Resolved against the real environment, which holds no
    /// `LOOMEM_TEST_NO_MODEL_KEY`, whatever else the machine exports.
    #[test]
    fn helper_output_resolves_no_key_from_the_environment() {
        let llm = llm_config();
        assert!(llm.get_api_key().is_none());
        assert!(!llm.completions_key_present());
        assert!(llm.active_provider().is_err());
    }

    /// The guard has teeth: the stock defaults, the shipped config and each
    /// way of reintroducing a real key are all reported.
    #[test]
    fn guard_reports_every_way_a_fixture_could_see_a_key() {
        assert!(!violations(&LlmConfig::default()).is_empty());
        assert!(!violations(&shipped_llm()).is_empty());

        let mut inline = llm_config();
        inline.api_key = Some("sk-inline".to_string());
        assert!(!violations(&inline).is_empty());

        for variable in KNOWN_PROVIDER_KEY_VARS {
            let mut legacy = llm_config();
            legacy.api_key_env = variable.to_string();
            assert!(!violations(&legacy).is_empty(), "legacy {variable}");

            let mut named = llm_config();
            named.provider = "router".to_string();
            named.providers.insert(
                "router".to_string(),
                LlmProviderConfig {
                    base_url: "http://127.0.0.1:9/v1".to_string(),
                    api_key_env: Some(variable.to_string()),
                    chat: Default::default(),
                },
            );
            assert!(!violations(&named).is_empty(), "entry {variable}");
        }
    }

    /// A variable no list knows is still a violation: only the sentinel passes.
    #[test]
    fn guard_reports_a_provider_entry_naming_an_unknown_variable() {
        let mut llm = llm_config();
        llm.provider = "groq".to_string();
        llm.providers.insert(
            "groq".to_string(),
            LlmProviderConfig {
                base_url: "http://127.0.0.1:9/v1".to_string(),
                api_key_env: Some("GROQ_API_KEY".to_string()),
                chat: Default::default(),
            },
        );
        let found = violations(&llm);
        assert!(
            found.iter().any(|v| v.contains("GROQ_API_KEY")),
            "{found:?}"
        );
    }
}
