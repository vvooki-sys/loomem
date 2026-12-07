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

// ── Unknown fields inside the structs nested in a chunk row ──
// `ExtractionMeta`, `FragmentMeta` and `SourceTag` keep their own unknown
// fields the same way, so a newer release can extend them too.

const NESTED: [&str; 3] = ["extraction_meta", "fragment", "source"];

fn nested_unknown(owner: &str) -> Value {
    json!({ "zz_nested": { "owner": owner, "values": [1, "two", null] } })
}

/// Insert one unknown key into each nested object of a row that has it.
fn row_with_nested_unknown_fields(row: &[u8]) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(row).expect("row json");
    for owner in NESTED {
        if let Some(inner) = value.get_mut(owner).and_then(Value::as_object_mut) {
            inner.insert(
                "zz_nested".to_string(),
                nested_unknown(owner)["zz_nested"].clone(),
            );
        }
    }
    serde_json::to_vec(&value).expect("row bytes")
}

fn assert_nested_kept(row: &[u8], owners: &[&str]) {
    let value: Value = serde_json::from_slice(row).expect("row json");
    for owner in owners {
        assert_eq!(
            value[*owner]["zz_nested"],
            nested_unknown(owner)["zz_nested"],
            "unknown field inside `{owner}` must survive the rewrite"
        );
    }
}

fn assert_nested_extra(chunk: &Chunk) {
    let expected = nested_unknown("extraction_meta");
    let meta = chunk.extraction_meta.as_ref().expect("extraction_meta");
    assert_eq!(Value::Object(meta.extra.clone()), expected);
    let fragment = chunk.fragment.as_ref().expect("fragment");
    assert_eq!(
        Value::Object(fragment.extra.clone()),
        nested_unknown("fragment")
    );
    let source = chunk.source.as_ref().expect("source");
    assert_eq!(
        Value::Object(source.extra.clone()),
        nested_unknown("source")
    );
}

/// Store the golden's lineage parent (`extracted_from`) in the same stream,
/// then `chunk`.
fn store_with_ancestor(store: &RocksDbStore, chunk: &Chunk) {
    store
        .store_chunk(&plain_chunk("conversation"))
        .expect("store ancestor");
    store.store_chunk(chunk).expect("store");
}

/// A level-0 chunk carrying all three nested structs, taken from the golden.
fn nested_chunk(id: &str) -> Chunk {
    let full: Chunk = serde_json::from_str(FULL_GOLDEN).expect("decode full");
    let mut chunk = plain_chunk(id);
    chunk.extraction_meta = full.extraction_meta;
    chunk.fragment = full.fragment;
    chunk.source = full.source;
    chunk
}

#[test]
fn nested_unknown_fields_round_trip_through_serde() {
    let row = row_with_nested_unknown_fields(FULL_GOLDEN.as_bytes());
    let chunk: Chunk = serde_json::from_slice(&row).expect("decode");
    assert!(chunk.extra.is_empty(), "nested keys stay nested");
    assert_nested_extra(&chunk);
    let meta = chunk.extraction_meta.as_ref().expect("meta");
    assert_eq!(meta.topic.as_deref(), Some("habits"), "known fields decode");
    let encoded = serde_json::to_vec(&chunk).expect("encode");
    assert_nested_kept(&encoded, &NESTED);
}

#[test]
fn source_tag_legacy_null_and_equality_unchanged() {
    use crate::source_tag::SourceTag;
    let decode = |source: &str| -> Option<SourceTag> {
        let row = LEGACY_ROW.replace(r#""source":"mcp""#, &format!(r#""source":{source}"#));
        serde_json::from_str::<Chunk>(&row).expect("decode").source
    };
    assert_eq!(decode(r#""mcp""#), Some(SourceTag::from_agent("mcp")));
    assert_eq!(decode("null"), None);
    assert_eq!(decode(r#""""#), None);
    assert_eq!(
        decode(r#"{"agent":"mcp"}"#),
        Some(SourceTag::from_agent("mcp"))
    );
    let tagged = decode(r#"{"agent":"mcp","zz":1}"#).expect("tag");
    assert_eq!(tagged.extra.get("zz"), Some(&json!(1)));
    assert_ne!(tagged, SourceTag::from_agent("mcp"), "unknown fields count");
    let row = LEGACY_ROW.replace(r#""source":"mcp""#, r#""source":{"zz":1}"#);
    assert!(
        serde_json::from_str::<Chunk>(&row).is_err(),
        "an object without `agent` is still rejected"
    );
}

#[test]
fn nested_unknown_fields_survive_access_count_rewrite_plaintext() {
    let tmp = TempDir::new().expect("tempdir");
    let store = RocksDbStore::open(tmp.path(), &config()).expect("open");
    store_with_ancestor(&store, &nested_chunk("c-nested"));
    let key = b"chunk:L0:c-nested";
    let row = store.get(key).expect("get").expect("row");
    store
        .put(key, &row_with_nested_unknown_fields(&row))
        .expect("put foreign row");

    store
        .increment_access_count("c-nested")
        .expect("read-modify-write");

    assert_nested_kept(&store.get(key).expect("get").expect("row"), &NESTED);
    let read = store.get_chunk("c-nested").expect("read").expect("chunk");
    assert_eq!(read.access_count, 1, "the mutation landed");
    assert_nested_extra(&read);
}

#[test]
fn nested_unknown_fields_survive_access_count_rewrite_encrypted() {
    let tmp = TempDir::new().expect("tempdir");
    let store = RocksDbStore::open(tmp.path(), &config()).expect("open");
    let provider = Arc::new(MasterKeyEnvProvider::new([7u8; 32], store.db_arc()));
    let store = store.with_encryption_provider(provider);
    // `extraction_meta` lives inside the encrypted payload, so the foreign
    // field is written the way a newer writer would: through the payload.
    let mut chunk = nested_chunk("c-nested");
    let meta = chunk.extraction_meta.as_mut().expect("meta");
    meta.extra = match nested_unknown("extraction_meta") {
        Value::Object(map) => map,
        _ => unreachable!(),
    };
    store_with_ancestor(&store, &chunk);
    let key = b"chunk:L0:c-nested";
    let row = store.get(key).expect("get").expect("row");
    let envelope: Value = serde_json::from_slice(&row).expect("json");
    assert_eq!(
        envelope["extraction_meta"],
        Value::Null,
        "meta is encrypted"
    );
    // `fragment` and `source` stay in the plaintext envelope.
    store
        .put(key, &row_with_nested_unknown_fields(&row))
        .expect("put foreign row");

    store
        .increment_access_count("c-nested")
        .expect("read-modify-write");

    let rewritten = store.get(key).expect("get").expect("row");
    assert_nested_kept(&rewritten, &["fragment", "source"]);
    let envelope: Value = serde_json::from_slice(&rewritten).expect("json");
    assert_eq!(envelope["extraction_meta"], Value::Null, "still encrypted");
    assert!(envelope.get("encrypted_payload").is_some());
    let read = store.get_chunk("c-nested").expect("read").expect("chunk");
    assert_eq!(read.access_count, 1, "the mutation landed");
    assert_nested_extra(&read);
}

// ── Envelope decode without decryption (`decode_chunk_envelope`) ──

#[test]
fn envelope_decode_of_encrypted_row_matches_bare_decode_without_payload() {
    let tmp = TempDir::new().expect("tempdir");
    let store = RocksDbStore::open(tmp.path(), &config()).expect("open");
    let provider = Arc::new(MasterKeyEnvProvider::new([7u8; 32], store.db_arc()));
    let store = store.with_encryption_provider(provider);
    store_with_ancestor(&store, &nested_chunk("c-env"));
    let row = store.get(b"chunk:L0:c-env").expect("get").expect("row");

    let envelope = RocksDbStore::decode_chunk_envelope(&row).expect("envelope");
    assert!(envelope.extra.is_empty(), "the payload key is not unknown");
    assert_eq!(envelope.content, "", "content stays as stored");
    assert!(envelope.extraction_meta.is_none(), "not decrypted");

    let mut bare: Chunk = serde_json::from_slice(&row).expect("bare decode");
    assert!(bare.extra.remove("encrypted_payload").is_some());
    assert!(bare.extra.is_empty());
    assert_eq!(
        serde_json::to_value(&envelope).expect("value"),
        serde_json::to_value(&bare).expect("value"),
        "same known-field values as a bare decode"
    );
}

#[test]
fn envelope_decode_of_plaintext_row_keeps_unknown_fields() {
    let row = row_with_unknown_fields(FULL_GOLDEN.as_bytes());
    let envelope = RocksDbStore::decode_chunk_envelope(&row).expect("envelope");
    let bare: Chunk = serde_json::from_slice(&row).expect("bare decode");
    assert_eq!(envelope.extra.len(), 4);
    assert_eq!(
        serde_json::to_value(&envelope).expect("value"),
        serde_json::to_value(&bare).expect("value")
    );
}

// ── Encrypted store: byte identity, backfill, combined rows ──

/// `nested_chunk("c-t1")` stored on an encrypted store after its lineage
/// parent, with the trailing `encrypted_payload` key cut off. Captured byte
/// for byte from the previous revision (before any `extra` field existed);
/// the ciphertext has a random nonce and is not pinned.
const T1_ENVELOPE_GOLDEN: &str = r#"{"id":"c-t1","content":"","stream":"s","level":0,"score":1.0,"timestamp":1000,"consolidated":false,"dormant":false,"in_progress":false,"prompt_version":null,"source_ids":null,"last_decay":null,"metadata":null,"importance":null,"persistent":false,"last_implicit_boost":null,"access_count":0,"source":{"agent":"cli","session":"s1","channel":"mcp"},"created_by":null,"updated_at":null,"valid_from":null,"valid_until":null,"is_latest":true,"superseded_by":null,"supersedes_id":null,"root_memory_id":null,"version":1,"memory_type":null,"extraction_meta":null,"deleted_at":null,"trust_level":null,"ingester_user_id":null,"alpha":1.0,"beta":1.0,"harmful_count":0,"n_ratings":0,"last_rated_at":null,"provenance_role":"Claim","fragment":{"source_id":"src","byte_start":0,"byte_end":10,"turn_index":2,"role":"user","conversation_date":"2026-11-01"}}"#;
/// The decrypted payload of the same row, from the previous revision.
const T1_PAYLOAD_GOLDEN: &str = r#"["legacy row",null,{"fact_type":"preference_or_decision","subject":"user","event_date":"2026-11-20","event_date_context":"last week","supersedes":null,"superseded_by":null,"confidence":0.92,"extracted_from":"conversation","extraction_model":"m1","original_content":"orig","topic":"habits","attributed_to":"user"}]"#;

const PAYLOAD_KEY: &str = ",\"encrypted_payload\":[";

fn encrypted_store(path: &std::path::Path) -> RocksDbStore {
    let store = RocksDbStore::open(path, &config()).expect("open");
    let provider = Arc::new(MasterKeyEnvProvider::new([7u8; 32], store.db_arc()));
    store.with_encryption_provider(provider)
}

/// Split a stored encrypted row into the byte-exact envelope without its
/// trailing payload key, and the decrypted payload bytes.
fn split_encrypted_row(store: &RocksDbStore, row: &[u8]) -> (String, Vec<u8>) {
    let text = std::str::from_utf8(row).expect("utf8");
    let at = text.rfind(PAYLOAD_KEY).expect("payload key");
    assert!(text.ends_with("]}"), "the payload is the last key");
    let value: Value = serde_json::from_slice(row).expect("json");
    let blob: Vec<u8> = serde_json::from_value(value["encrypted_payload"].clone()).expect("blob");
    let stream = value["stream"].as_str().expect("stream");
    let payload = store
        .encryption_provider()
        .decrypt(stream, &blob)
        .expect("decrypt");
    (format!("{}}}", &text[..at]), payload)
}

fn payload_meta_unknown(payload: &[u8]) -> Value {
    let tuple: Value = serde_json::from_slice(payload).expect("payload json");
    tuple[2]["zz_nested"].clone()
}

#[test]
fn encrypted_row_without_unknown_fields_matches_previous_revision() {
    let tmp = TempDir::new().expect("tempdir");
    let store = encrypted_store(tmp.path());
    store_with_ancestor(&store, &nested_chunk("c-t1"));
    let row = store.get(b"chunk:L0:c-t1").expect("get").expect("row");
    let (envelope, payload) = split_encrypted_row(&store, &row);
    assert_eq!(envelope, T1_ENVELOPE_GOLDEN);
    assert_eq!(
        std::str::from_utf8(&payload).expect("utf8"),
        T1_PAYLOAD_GOLDEN
    );
}

#[tokio::test]
async fn encrypt_backfill_keeps_unknown_fields_where_they_were() {
    use crate::backfill_trace::TraceLog;
    use crate::encrypt_backfill::{run_encrypt_backfill, EncryptBackfillParams};
    use crate::graph::GraphStore;

    let tmp = TempDir::new().expect("tempdir");
    let db = tmp.path().join("db");
    let key = b"chunk:L0:c-backfill";
    {
        let plain = RocksDbStore::open(&db, &config()).expect("open plaintext");
        store_with_ancestor(&plain, &nested_chunk("c-backfill"));
        let row = plain.get(key).expect("get").expect("row");
        let foreign = row_with_unknown_fields(&row_with_nested_unknown_fields(&row));
        plain.put(key, &foreign).expect("put foreign row");
    }
    let store = Arc::new(encrypted_store(&db));
    let graph = Arc::new(GraphStore::new(store.clone()));
    let params = EncryptBackfillParams {
        snapshot_token: "snap-20260101-test-aabbccdd".to_string(),
        batch_size: 10,
        inter_batch_sleep_ms: 0,
    };
    let trace = TraceLog::new(tmp.path().to_str().expect("utf8 path"));
    run_encrypt_backfill(&store, &graph, &params, &trace)
        .await
        .expect("backfill");

    let row = store.get(key).expect("get").expect("row");
    // Outside the payload, in plaintext: top-level, `source`, `fragment`.
    assert_unknown_fields_kept(&row);
    assert_nested_kept(&row, &["fragment", "source"]);
    let (envelope, payload) = split_encrypted_row(&store, &row);
    assert!(
        envelope.contains("\"content\":\"\""),
        "content is encrypted"
    );
    assert!(envelope.contains("\"extraction_meta\":null"));
    // Inside the payload: the unknown `extraction_meta` field.
    assert_eq!(
        payload_meta_unknown(&payload),
        nested_unknown("extraction_meta")["zz_nested"]
    );
    let read = store.get_chunk("c-backfill").expect("read").expect("chunk");
    assert_eq!(read.content, "legacy row");
    assert_eq!(read.extra.len(), 4);
    assert_nested_extra(&read);
}

#[test]
fn reserved_envelope_key_is_refused_on_encrypted_store() {
    let tmp = TempDir::new().expect("tempdir");
    let store = encrypted_store(tmp.path());
    let mut chunk = plain_chunk("c-reserved");
    chunk
        .extra
        .insert("encrypted_payload".to_string(), json!([1, 2, 3]));
    assert!(store.store_chunk(&chunk).is_err());
    assert!(store.get(b"chunk:L0:c-reserved").expect("get").is_none());
}

#[test]
fn top_level_and_nested_unknown_fields_survive_encrypted_rewrite() {
    let tmp = TempDir::new().expect("tempdir");
    let store = encrypted_store(tmp.path());
    let mut chunk = nested_chunk("c-both");
    if let (Some(meta), Value::Object(map)) = (
        chunk.extraction_meta.as_mut(),
        nested_unknown("extraction_meta"),
    ) {
        meta.extra = map;
    }
    store_with_ancestor(&store, &chunk);
    let key = b"chunk:L0:c-both";
    let row = store.get(key).expect("get").expect("row");
    let foreign = row_with_unknown_fields(&row_with_nested_unknown_fields(&row));
    store.put(key, &foreign).expect("put foreign row");

    store
        .increment_access_count("c-both")
        .expect("read-modify-write");

    let rewritten = store.get(key).expect("get").expect("row");
    assert_unknown_fields_kept(&rewritten);
    assert_nested_kept(&rewritten, &["fragment", "source"]);
    let (_, payload) = split_encrypted_row(&store, &rewritten);
    assert_eq!(
        payload_meta_unknown(&payload),
        nested_unknown("extraction_meta")["zz_nested"]
    );
    let read = store.get_chunk("c-both").expect("read").expect("chunk");
    assert_eq!(read.access_count, 1, "the mutation landed");
    assert_eq!(read.extra.len(), 4);
    assert_nested_extra(&read);
}

#[test]
fn positional_array_form_is_no_longer_accepted() {
    use crate::fragments::FragmentMeta;
    use crate::source_tag::SourceTag;
    // The engine never wrote these structs as JSON arrays; with a flattened
    // map serde accepts only the object form.
    assert!(serde_json::from_str::<SourceTag>(r#"["mcp", null, null]"#).is_err());
    assert!(serde_json::from_str::<FragmentMeta>(r#"["src", 0, 10, 2, null, null]"#).is_err());
}
