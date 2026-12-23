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
use serde::ser::{SerializeMap, Serializer};
use serde::Serialize;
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

/// The fact fields in the order of the prompt's reply example. A strict
/// decoder writes the reply keys in schema order, so `content` comes first.
const FACT_FIELDS: [&str; 7] = [
    "content",
    "fact_type",
    "subject",
    "event_date",
    "event_date_context",
    "attributed_to",
    "confidence",
];

/// A JSON value whose object keys serialize in the given order. A
/// `serde_json::Value` object sorts its keys (no `preserve_order` feature).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum OrderedJson {
    Leaf(Value),
    Object(Vec<(String, OrderedJson)>),
}

impl Serialize for OrderedJson {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Leaf(value) => value.serialize(serializer),
            Self::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

fn leaf(value: Value) -> OrderedJson {
    OrderedJson::Leaf(value)
}

fn object(entries: Vec<(&str, OrderedJson)>) -> OrderedJson {
    OrderedJson::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

/// The keys once each, in first-seen order: two topics may share a key.
fn unique(keys: &[String]) -> Vec<&str> {
    let mut seen: Vec<&str> = Vec::with_capacity(keys.len());
    for key in keys {
        if !seen.contains(&key.as_str()) {
            seen.push(key);
        }
    }
    seen
}

/// `response_format` for the extraction request. No `maxItems`: the fact cap
/// stays in `max_facts_per_chunk`, after the confidence filter.
pub(super) fn response_format(fact_types: &[String]) -> OrderedJson {
    let nullable = || leaf(json!({"type": ["string", "null"]}));
    let item = object(vec![
        ("type", leaf(json!("object"))),
        ("additionalProperties", leaf(json!(false))),
        ("required", leaf(json!(FACT_FIELDS))),
        (
            "properties",
            object(vec![
                ("content", leaf(json!({"type": "string"}))),
                (
                    "fact_type",
                    leaf(json!({"type": "string", "enum": unique(fact_types)})),
                ),
                ("subject", nullable()),
                ("event_date", nullable()),
                ("event_date_context", nullable()),
                (
                    "attributed_to",
                    leaf(json!({"type": ["string", "null"],
                        "enum": ["user", "assistant", null]})),
                ),
                ("confidence", leaf(json!({"type": "number"}))),
            ]),
        ),
    ]);
    let facts = object(vec![("type", leaf(json!("array"))), ("items", item)]);
    let schema = object(vec![
        ("type", leaf(json!("object"))),
        ("additionalProperties", leaf(json!(false))),
        ("required", leaf(json!(["facts"]))),
        ("properties", object(vec![("facts", facts)])),
    ]);
    object(vec![
        ("type", leaf(json!("json_schema"))),
        (
            "json_schema",
            object(vec![
                ("name", leaf(json!("extracted_facts"))),
                ("strict", leaf(json!(true))),
                ("schema", schema),
            ]),
        ),
    ])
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

    fn format_value(keys: &[String]) -> Value {
        serde_json::to_value(response_format(keys)).unwrap()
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
        let format = format_value(&keys(&KnowledgeExtractionConfig::default()));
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
        let builtin = keys(&KnowledgeExtractionConfig::default());
        let nullable = serde_json::json!({"type": ["string", "null"]});
        let expected = serde_json::json!({
            "type": "json_schema",
            "json_schema": {"name": "extracted_facts", "strict": true, "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["facts"],
                "properties": {"facts": {"type": "array", "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["content", "fact_type", "subject", "event_date",
                        "event_date_context", "attributed_to", "confidence"],
                    "properties": {
                        "content": {"type": "string"},
                        "fact_type": {"type": "string", "enum": builtin},
                        "subject": nullable,
                        "event_date": nullable,
                        "event_date_context": nullable,
                        "attributed_to": {"type": ["string", "null"],
                            "enum": ["user", "assistant", null]},
                        "confidence": {"type": "number"}
                    }
                }}}
            }}
        });
        assert_eq!(format_value(&builtin), expected);
    }

    /// Field names in the order of their first `"name":` in `text`.
    fn field_order(text: &str, fields: &[&str]) -> Vec<String> {
        let mut found: Vec<(usize, String)> = fields
            .iter()
            .map(|f| {
                let at = text.find(&format!("\"{f}\":")).expect(f);
                (at, (*f).to_string())
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, f)| f).collect()
    }

    /// A strict decoder writes the keys in schema order, so the wire schema
    /// lists the fact fields in the prompt's example order: `content` first.
    #[test]
    fn wire_schema_keeps_the_prompt_field_order() {
        let fields = [
            "content",
            "fact_type",
            "subject",
            "event_date",
            "event_date_context",
            "attributed_to",
            "confidence",
        ];
        let example = EXTRACTION_PROMPT
            .lines()
            .find(|l| l.starts_with("{\"facts\""))
            .expect("example line");
        let prompt_order = field_order(example, &fields);
        let wire = serde_json::to_string(&response_format(&keys(
            &KnowledgeExtractionConfig::default(),
        )))
        .unwrap();
        let properties = &wire[wire.find("\"properties\":{\"content\"").unwrap_or(0)..];
        assert_eq!(field_order(properties, &fields), prompt_order, "{wire}");
    }

    /// Two topics with one key give that key once in the schema enum.
    #[test]
    fn duplicate_topic_keys_give_one_enum_value() {
        let keys = ["fact", "risk", "fact"].map(String::from);
        let format = format_value(&keys);
        assert_eq!(
            item(&format)["properties"]["fact_type"]["enum"],
            serde_json::json!(["fact", "risk"])
        );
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
        let format = format_value(&keys);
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
        let format = format_value(&keys);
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
