//! Structured-output schema of the extraction reply (`response_format:
//! json_schema`), sent only when the active provider sets
//! `structured_output = true`.
//!
//! The schema is hand-written and pinned to [`super::ExtractedFact`] by a
//! test: a new field there fails the test until the schema has it. It is
//! strict in the OpenAI sense (closed objects, every property required,
//! optional fields nullable). The strict serde parse of the reply stays the
//! real check: a server may ignore the format.

use super::KnowledgeExtractionConfig;
use serde_json::{json, Value};

/// The `fact_type` keys of the built-in prompt, in prompt order.
const BUILTIN_FACT_TYPES: [&str; 5] = [
    "preference_or_decision",
    "project_state",
    "fact",
    "event",
    "experience",
];

/// The `fact_type` keys the prompt offers: each topic's `fact_type` (else its
/// `name`) when `topics` is set and not empty, otherwise the built-in types.
pub(super) fn fact_type_keys(config: &KnowledgeExtractionConfig) -> Vec<String> {
    match config.topics.as_ref() {
        Some(topics) if !topics.is_empty() => topics
            .iter()
            .map(|t| {
                t.fact_type
                    .as_deref()
                    .unwrap_or(t.name.as_str())
                    .to_string()
            })
            .collect(),
        _ => BUILTIN_FACT_TYPES
            .iter()
            .map(|k| (*k).to_string())
            .collect(),
    }
}

/// `response_format` for the extraction request. No `maxItems`: the fact cap
/// stays in `max_facts_per_chunk`, after the confidence filter.
pub(super) fn response_format(fact_types: &[String]) -> Value {
    let nullable = json!({"type": ["string", "null"]});
    json!({
        "type": "json_schema",
        "json_schema": {
            "name": "extracted_facts",
            "strict": true,
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["facts"],
                "properties": {"facts": {"type": "array", "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["content", "fact_type", "subject", "event_date",
                        "event_date_context", "confidence", "attributed_to"],
                    "properties": {
                        "content": {"type": "string"},
                        "fact_type": {"type": "string", "enum": fact_types},
                        "subject": nullable,
                        "event_date": nullable,
                        "event_date_context": nullable,
                        "confidence": {"type": "number"},
                        "attributed_to": {"type": ["string", "null"],
                            "enum": ["user", "assistant", null]}
                    }
                }}}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_extractor::{
        build_extraction_prompt, ExtractedFact, ExtractionTopic, KnowledgeExtractionConfig,
        EXTRACTION_PROMPT,
    };
    use std::collections::BTreeSet;

    fn keys(config: &KnowledgeExtractionConfig) -> Vec<String> {
        fact_type_keys(config)
    }

    fn item(format: &Value) -> &Value {
        &format["json_schema"]["schema"]["properties"]["facts"]["items"]
    }

    fn string_set(values: &Value) -> BTreeSet<String> {
        values
            .as_array()
            .expect("array")
            .iter()
            .map(|v| v.as_str().expect("string").to_string())
            .collect()
    }

    /// The prompt's `fact_type` enum text for a key list: `"a"|"b"|…`.
    fn prompt_enum(keys: &[String]) -> String {
        keys.iter()
            .map(|k| format!("\"{k}\""))
            .collect::<Vec<_>>()
            .join("|")
    }

    fn topics_config() -> KnowledgeExtractionConfig {
        KnowledgeExtractionConfig {
            topics: Some(vec![
                ExtractionTopic {
                    name: "risk".to_string(),
                    description: "A project risk.".to_string(),
                    fact_type: Some("risk_item".to_string()),
                },
                ExtractionTopic {
                    name: "contact".to_string(),
                    description: "A person to reach.".to_string(),
                    fact_type: None,
                },
            ]),
            ..KnowledgeExtractionConfig::default()
        }
    }

    /// A new field on `ExtractedFact` fails here until the schema has it.
    #[test]
    fn schema_fields_equal_the_extracted_fact_fields() {
        let sample = ExtractedFact {
            content: "c".to_string(),
            fact_type: "fact".to_string(),
            subject: None,
            event_date: None,
            event_date_context: None,
            confidence: 0.9,
            attributed_to: None,
        };
        let fields: BTreeSet<String> = serde_json::to_value(sample)
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let format = response_format(&keys(&KnowledgeExtractionConfig::default()));
        let item = item(&format);
        let properties: BTreeSet<String> = item["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(properties, fields);
        assert_eq!(string_set(&item["required"]), fields);
    }

    /// OpenAI `strict: true` needs a closed object at every level, every
    /// property in `required`, and nullable types for the optional fields.
    #[test]
    fn schema_has_the_strict_shape() {
        let format = response_format(&keys(&KnowledgeExtractionConfig::default()));
        assert_eq!(format["type"], "json_schema");
        assert_eq!(format["json_schema"]["name"], "extracted_facts");
        assert_eq!(format["json_schema"]["strict"], true);
        let root = &format["json_schema"]["schema"];
        assert_eq!(root["type"], "object");
        assert_eq!(root["additionalProperties"], false);
        assert_eq!(root["required"], serde_json::json!(["facts"]));
        assert_eq!(root["properties"]["facts"]["type"], "array");
        assert!(root["properties"]["facts"].get("maxItems").is_none());
        let item = item(&format);
        assert_eq!(item["type"], "object");
        assert_eq!(item["additionalProperties"], false);
        let props = &item["properties"];
        assert_eq!(props["content"]["type"], "string");
        assert_eq!(props["confidence"]["type"], "number");
        assert_eq!(props["fact_type"]["type"], "string");
        for nullable in [
            "subject",
            "event_date",
            "event_date_context",
            "attributed_to",
        ] {
            assert_eq!(
                props[nullable]["type"],
                serde_json::json!(["string", "null"]),
                "{nullable}"
            );
        }
        assert_eq!(
            props["attributed_to"]["enum"],
            serde_json::json!(["user", "assistant", null])
        );
        let text = format.to_string();
        assert!(!text.contains("\"format\"") && !text.contains("\"pattern\""));
    }

    /// The built-in keys are the enum of the fixed default prompt.
    #[test]
    fn builtin_keys_equal_the_default_prompt_enum() {
        let keys = keys(&KnowledgeExtractionConfig::default());
        assert_eq!(
            keys,
            [
                "preference_or_decision",
                "project_state",
                "fact",
                "event",
                "experience"
            ]
        );
        let needle = format!("\"fact_type\": {},", prompt_enum(&keys));
        assert!(EXTRACTION_PROMPT.contains(&needle), "{needle}");
        let format = response_format(&keys);
        assert_eq!(
            string_set(&item(&format)["properties"]["fact_type"]["enum"]),
            keys.iter().cloned().collect()
        );
    }

    /// With topics, the keys (`fact_type`, else `name`) are the enum of the
    /// topics prompt and of the schema; empty topics use the built-in keys.
    #[test]
    fn topic_keys_equal_the_topics_prompt_enum() {
        let config = topics_config();
        let keys = keys(&config);
        assert_eq!(keys, ["risk_item", "contact"]);
        let prompt = build_extraction_prompt(&config, "2026-12-16");
        let needle = format!("\"fact_type\": {},", prompt_enum(&keys));
        assert!(prompt.contains(&needle), "{needle}");
        let format = response_format(&keys);
        assert_eq!(
            item(&format)["properties"]["fact_type"]["enum"],
            serde_json::json!(["risk_item", "contact"])
        );
        let empty = KnowledgeExtractionConfig {
            topics: Some(Vec::new()),
            ..KnowledgeExtractionConfig::default()
        };
        assert_eq!(
            fact_type_keys(&empty),
            fact_type_keys(&KnowledgeExtractionConfig::default())
        );
    }
}
