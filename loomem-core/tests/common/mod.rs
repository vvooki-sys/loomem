//! Helpers shared by integration tests.

use loomem_core::config::{Config, LlmConfig};

/// An API-key variable that is never set.
pub const NO_MODEL_KEY_ENV: &str = "LOOMEM_TEST_NO_MODEL_KEY";

/// The default LLM settings of a test fixture: no key it could resolve.
pub fn llm_config() -> LlmConfig {
    LlmConfig {
        api_key: None,
        api_key_env: NO_MODEL_KEY_ENV.to_string(),
        ..LlmConfig::default()
    }
}

/// Returns `config` after checking that its LLM settings name no key
/// variable but [`NO_MODEL_KEY_ENV`] and resolve no key even when every other
/// variable holds one (injected lookup, no process env).
pub fn checked(config: Config) -> Config {
    let llm = &config.llm;
    assert_eq!(llm.api_key, None, "fixture sets an inline key");
    assert_eq!(llm.api_key_env, NO_MODEL_KEY_ENV);
    for entry in llm.providers.values() {
        assert!(entry
            .api_key_env
            .as_deref()
            .is_none_or(|v| v == NO_MODEL_KEY_ENV));
    }
    let all_but_sentinel = |name: &str| (name != NO_MODEL_KEY_ENV).then(|| "sk-dummy".to_string());
    assert!(!llm.completions_key_present_with(all_but_sentinel));
    config
}
