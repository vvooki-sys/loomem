//! Unknown chunk fields survive a read-modify-write (`Chunk::extra`).
//!
//! Golden bytes below were produced by `serde_json::to_vec(&chunk)` on the
//! revision before `extra` existed: a chunk without unknown fields must still
//! serialize byte-identically, and a legacy row must still decode.

use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;

use super::{Chunk, RocksDbConfig, RocksDbStore};
use crate::MasterKeyEnvProvider;

/// Every field set, written by the previous revision (input == output).
const FULL_GOLDEN: &str = r#"{"id":"c-full","content":"Prefers short weekly reviews","stream":"__user_default__","level":1,"score":0.75,"timestamp":1764000000,"consolidated":true,"dormant":false,"in_progress":false,"prompt_version":3,"source_ids":["a","b"],"last_decay":1764000100,"metadata":{"k":[1,2.5,"x"],"nested":{"z":null}},"importance":0.6,"persistent":true,"last_implicit_boost":1764000200,"access_count":12,"source":{"agent":"cli","session":"s1","channel":"mcp"},"created_by":"user","updated_at":1764000300,"valid_from":1763900000,"valid_until":1765000000,"is_latest":false,"superseded_by":"c-new","supersedes_id":"c-old","root_memory_id":"c-root","version":4,"memory_type":"preference","extraction_meta":{"fact_type":"preference_or_decision","subject":"user","event_date":"2026-11-20","event_date_context":"last week","supersedes":null,"superseded_by":null,"confidence":0.92,"extracted_from":"conversation","extraction_model":"m1","original_content":"orig","topic":"habits","attributed_to":"user"},"deleted_at":1766000000,"trust_level":"a2","ingester_user_id":"u1","alpha":3.0,"beta":1.5,"harmful_count":1,"n_ratings":2,"last_rated_at":1764000900000,"provenance_role":"Evidence","fragment":{"source_id":"src","byte_start":0,"byte_end":10,"turn_index":2,"role":"user","conversation_date":"2026-11-01"}}"#;
/// A row from before most optional fields existed, with a legacy string source.
const LEGACY_ROW: &str = r#"{"id":"c-legacy","content":"legacy row","stream":"s","level":0,"score":1.0,"timestamp":1000,"consolidated":false,"dormant":false,"in_progress":false,"prompt_version":null,"source_ids":null,"last_decay":null,"metadata":null,"source":"mcp"}"#;
/// `LEGACY_ROW` decoded and re-encoded by the previous revision.
const LEGACY_REENCODED_GOLDEN: &str = r#"{"id":"c-legacy","content":"legacy row","stream":"s","level":0,"score":1.0,"timestamp":1000,"consolidated":false,"dormant":false,"in_progress":false,"prompt_version":null,"source_ids":null,"last_decay":null,"metadata":null,"importance":null,"persistent":false,"last_implicit_boost":null,"access_count":0,"source":{"agent":"mcp"},"created_by":null,"updated_at":null,"valid_from":null,"valid_until":null,"is_latest":true,"superseded_by":null,"supersedes_id":null,"root_memory_id":null,"version":1,"memory_type":null,"extraction_meta":null,"deleted_at":null,"trust_level":null,"ingester_user_id":null,"alpha":1.0,"beta":1.0,"harmful_count":0,"n_ratings":0,"last_rated_at":null,"provenance_role":"Claim","fragment":null}"#;

fn config() -> RocksDbConfig {
    RocksDbConfig {
        max_open_files: 100,
        compression: "none".to_string(),
        write_buffer_size: 4 * 1024 * 1024,
        max_write_buffer_number: 2,
    }
}

fn unknown_fields() -> Value {
    json!({
        "zz_scalar": 42,
        "zz_text": "kept",
        "zz_array": [1, "two", {"three": 3.5}],
        "zz_object": {"nested": {"deep": [true, null]}}
    })
}

/// A row as a newer or forked writer would leave it: a plain chunk plus
/// top-level keys this binary does not know.
fn row_with_unknown_fields(row: &[u8]) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(row).expect("row json");
    let map = value.as_object_mut().expect("row object");
    for (key, field) in unknown_fields().as_object().expect("object") {
        map.insert(key.clone(), field.clone());
    }
    serde_json::to_vec(&value).expect("row bytes")
}

fn assert_unknown_fields_kept(row: &[u8]) {
    let value: Value = serde_json::from_slice(row).expect("row json");
    for (key, field) in unknown_fields().as_object().expect("object") {
        assert_eq!(
            value.get(key),
            Some(field),
            "{key} must survive the rewrite"
        );
    }
}

fn plain_chunk(id: &str) -> Chunk {
    let mut chunk: Chunk = serde_json::from_str(LEGACY_ROW).expect("legacy row");
    chunk.id = id.to_string();
    chunk
}

#[test]
fn chunk_without_unknown_fields_serializes_byte_identically() {
    let chunk: Chunk = serde_json::from_str(FULL_GOLDEN).expect("decode full");
    assert!(chunk.extra.is_empty());
    assert_eq!(serde_json::to_string(&chunk).expect("encode"), FULL_GOLDEN);
}

#[test]
fn legacy_row_decodes_and_reencodes_as_before() {
    let chunk: Chunk = serde_json::from_str(LEGACY_ROW).expect("decode legacy");
    assert!(chunk.extra.is_empty());
    assert_eq!(chunk.source.as_ref().map(|s| s.agent.as_str()), Some("mcp"));
    assert_eq!(
        serde_json::to_string(&chunk).expect("encode"),
        LEGACY_REENCODED_GOLDEN
    );
}

#[test]
fn unknown_fields_round_trip_through_serde() {
    let row = row_with_unknown_fields(FULL_GOLDEN.as_bytes());
    let mut chunk: Chunk = serde_json::from_slice(&row).expect("decode");
    assert_eq!(chunk.extra.len(), 4);
    assert_eq!(chunk.access_count, 12, "known fields still decode");
    chunk.access_count += 1;
    assert_unknown_fields_kept(&serde_json::to_vec(&chunk).expect("encode"));
}

fn rewrite_keeps_unknown_fields(store: &RocksDbStore) {
    let chunk = plain_chunk("c-unknown");
    store.store_chunk(&chunk).expect("store");
    let key = b"chunk:L0:c-unknown";
    let row = store.get(key).expect("get").expect("row");
    store
        .put(key, &row_with_unknown_fields(&row))
        .expect("put foreign row");

    store
        .increment_access_count("c-unknown")
        .expect("read-modify-write");

    let rewritten = store.get(key).expect("get").expect("row");
    assert_unknown_fields_kept(&rewritten);
    let read = store.get_chunk("c-unknown").expect("read").expect("chunk");
    assert_eq!(read.access_count, 1, "the mutation landed");
    assert_eq!(read.content, "legacy row", "content decodes");
    assert_eq!(read.extra.len(), 4);
}

#[test]
fn unknown_fields_survive_access_count_rewrite_plaintext() {
    let tmp = TempDir::new().expect("tempdir");
    let store = RocksDbStore::open(tmp.path(), &config()).expect("open");
    rewrite_keeps_unknown_fields(&store);
}

#[test]
fn unknown_fields_survive_access_count_rewrite_encrypted() {
    let tmp = TempDir::new().expect("tempdir");
    let store = RocksDbStore::open(tmp.path(), &config()).expect("open");
    let provider = Arc::new(MasterKeyEnvProvider::new([7u8; 32], store.db_arc()));
    let store = store.with_encryption_provider(provider);
    rewrite_keeps_unknown_fields(&store);
    let row: Value =
        serde_json::from_slice(&store.get(b"chunk:L0:c-unknown").expect("get").expect("row"))
            .expect("json");
    assert_eq!(row["content"], json!(""), "content stays encrypted");
    assert!(row.get("encrypted_payload").is_some());
}

#[test]
fn reserved_envelope_key_in_unknown_fields_is_refused() {
    let tmp = TempDir::new().expect("tempdir");
    let store = RocksDbStore::open(tmp.path(), &config()).expect("open");
    let mut chunk = plain_chunk("c-reserved");
    chunk
        .extra
        .insert("encrypted_payload".to_string(), json!([1, 2, 3]));
    assert!(store.store_chunk(&chunk).is_err());
    assert!(store.get(b"chunk:L0:c-reserved").expect("get").is_none());
}
