//! At-rest encryption on the Hosted scope path: status reporting, the
//! fail-closed opt-in, and the maintenance jobs that migrate legacy plaintext.
//! Uses real temporary RocksDB/Tantivy and a synthetic 32-byte master key.
//! The master key travels through process environment, so the tests of this
//! binary serialize on one mutex and restore the environment afterwards.
#![cfg(feature = "hosted-engine")]

use loomem_core::graph::GraphStore;
use loomem_core::storage::RocksDbStore;
use loomem_core::Config;
use loomem_server::hosted::{serve, ServeLimits, SharedEngine};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const MASTER_KEY: &str = "LOOMEM_AT_REST_MASTER_KEY";
const EXPECT_ENABLED: &str = "LOOMEM_AT_REST_EXPECT_ENABLED";
/// 32 zero bytes, base64; a synthetic key for tests only.
const KEY_A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const MAGIC: [u64; 4] = [0xFF, 0x4C, 0x4F, 0x4F];

/// An API-key variable that is never set.
const NO_MODEL_KEY_ENV: &str = "LOOMEM_TEST_NO_MODEL_KEY";

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
}

impl EnvGuard {
    fn plaintext() -> Self {
        let guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::remove_var(MASTER_KEY);
        std::env::remove_var(EXPECT_ENABLED);
        Self { _lock: guard }
    }

    fn keyed() -> Self {
        let guard = Self::plaintext();
        std::env::set_var(MASTER_KEY, KEY_A);
        guard
    }

    fn expect_enabled_without_key() -> Self {
        let guard = Self::plaintext();
        std::env::set_var(EXPECT_ENABLED, "1");
        guard
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        std::env::remove_var(MASTER_KEY);
        std::env::remove_var(EXPECT_ENABLED);
    }
}

fn config(root: &Path) -> Config {
    let reference = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config.toml");
    let mut config = Config::load(&reference).expect("reference config");
    let entities = root.join("entities.toml");
    std::fs::write(&entities, "").unwrap();
    // The shipped config names `OPENAI_API_KEY`; keep the real key out of reach.
    config.llm.api_key = None;
    config.llm.api_key_env = NO_MODEL_KEY_ENV.into();
    for entry in config.llm.providers.values_mut() {
        entry.api_key_env = Some(NO_MODEL_KEY_ENV.into());
    }
    config.llm.embedding_provider = "openai".into();
    config.storage.vector_enabled = false;
    config.search.entities_file = entities.to_string_lossy().into_owned();
    config.search.synonyms_file = root.join("synonyms.toml").to_string_lossy().into_owned();
    config.search.rerank_enabled = false;
    config.scheduler.enabled = false;
    config.entity_extraction.enabled = false;
    config.knowledge_extraction.enabled = false;
    config.dream.enabled = false;
    config.pii.blocklist_file = root.join("blocklist.txt").to_string_lossy().into_owned();
    config
}

/// The fixture starts from the shipped config; no real key variable may
/// survive in it, so no test of this binary can reach a model.
#[test]
fn fixture_config_names_only_the_never_set_key_variable() {
    let root = tempfile::tempdir().unwrap();
    let llm = config(root.path()).llm;
    assert_eq!(llm.api_key, None);
    assert_eq!(llm.api_key_env, NO_MODEL_KEY_ENV);
    assert!(!llm.providers.is_empty());
    assert!(llm
        .providers
        .values()
        .all(|entry| entry.api_key_env.as_deref() == Some(NO_MODEL_KEY_ENV)));
    assert!(!llm.completions_key_present());
}

struct Client {
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<Value>,
    next: u64,
    task: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Client {
    fn start(root: &Path) -> Self {
        let engine = SharedEngine::new(&root.join("engine"), config(root)).expect("engine");
        let (tx, incoming) = mpsc::channel(16);
        let (outgoing, rx) = mpsc::channel(16);
        let task = tokio::spawn(serve(engine, incoming, outgoing, ServeLimits::default()));
        Self {
            tx,
            rx,
            next: 0,
            task: Some(task),
        }
    }

    async fn call(&mut self, mut request: Value) -> Value {
        self.next += 1;
        let id = self.next.to_string();
        request["request_id"] = json!(id);
        self.tx.send(request.to_string()).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(60), self.rx.recv())
            .await
            .expect("bounded reply")
            .expect("reply");
        assert_eq!(reply["request_id"], json!(id));
        reply
    }

    async fn ok(&mut self, request: Value) -> Value {
        let reply = self.call(request).await;
        assert_eq!(reply["ok"], json!(true), "{reply}");
        reply
    }

    async fn open(&mut self, context: &Value) -> Value {
        self.call(json!({"cmd":"open_scope","context":context,"generation":"live"}))
            .await
    }

    /// Submits a scoped job and returns the awaited reply (ok or error).
    async fn job(&mut self, cmd: &str, context: &Value, name: Option<&str>, args: Value) -> Value {
        let op = format!("op-{}", self.next + 1);
        let mut request = json!({"cmd": cmd, "context": context, "op_id": op, "args": args});
        if let Some(name) = name {
            request["name"] = json!(name);
        }
        self.ok(request).await;
        self.call(json!({"cmd":"await","context":context,"op_id":op}))
            .await
    }

    async fn quiesce(&mut self, context: &Value) {
        self.ok(json!({"cmd":"quiesce","context":context})).await;
    }

    async fn store(&mut self, context: &Value, content: &str) {
        let reply = self
            .job(
                "tool_async",
                context,
                Some("memory_store"),
                json!({"content": content, "subject": "test"}),
            )
            .await;
        assert_eq!(reply["ok"], json!(true), "{reply}");
        assert_ne!(reply["result"]["isError"], json!(true), "{reply}");
    }

    async fn shutdown(mut self) {
        let closed = self.call(json!({"cmd":"shutdown"})).await;
        assert_eq!(closed["ok"], json!(true));
        self.task.take().unwrap().await.unwrap().unwrap();
        assert!(self.rx.recv().await.is_none());
    }
}

fn context(scope: &str) -> Value {
    context_at(scope, 1)
}

fn context_at(scope: &str, epoch: i64) -> Value {
    json!({"actor": "alice", "scope": scope, "epoch": epoch})
}

fn scope_rocksdb(root: &Path, scope: &str) -> PathBuf {
    root.join("engine").join(scope).join("live").join("rocksdb")
}

/// Raw rows of one key prefix, read after the engine released the database.
fn raw_rows(root: &Path, scope: &str, prefix: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let store = RocksDbStore::open(scope_rocksdb(root, scope), &config(root).storage.rocksdb)
        .expect("reopen scope database");
    store
        .prefix_scan(prefix)
        .map(|(key, value)| (key.to_vec(), value.to_vec()))
        .collect()
}

fn hex_fingerprint(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.len() == 8 && text.chars().all(|c| c.is_ascii_hexdigit()))
}

#[tokio::test]
async fn keyed_scope_reports_encryption_and_stores_ciphertext() {
    let _env = EnvGuard::keyed();
    let root = tempfile::tempdir().unwrap();
    let mut client = Client::start(root.path());
    let a = context("a");
    assert_eq!(client.open(&a).await["ok"], json!(true));
    let status = client.ok(json!({"cmd":"status","context":a})).await;
    assert_eq!(status["encryption"]["enabled"], json!(true), "{status}");
    assert_eq!(status["encryption"]["provider"], json!("master_key_env"));
    assert!(hex_fingerprint(
        &status["encryption"]["master_key_fingerprint"]
    ));
    assert_eq!(status["undecodable_chunks"], json!(0), "{status}");
    client.store(&a, "the first encrypted memory").await;
    client.shutdown().await;

    let rows = raw_rows(root.path(), "a", b"chunk:L0:");
    assert_eq!(rows.len(), 1, "one L0 chunk row");
    let envelope: Value = serde_json::from_slice(&rows[0].1).expect("JSON envelope");
    assert_eq!(
        envelope["content"],
        json!(""),
        "plaintext content left the envelope"
    );
    let payload = envelope["encrypted_payload"]
        .as_array()
        .expect("payload bytes");
    assert!(payload.len() >= 33, "header plus tag");
    let head: Vec<u64> = payload.iter().take(4).filter_map(Value::as_u64).collect();
    assert_eq!(
        head, MAGIC,
        "encrypted payload starts with the ADR-013 magic"
    );
    let dek_rows = raw_rows(root.path(), "a", b"scope:");
    // Wrapped DEKs live in the `keys` column family, not the default one.
    assert!(dek_rows.is_empty());
}

#[tokio::test]
async fn expect_enabled_without_key_refuses_the_scope_but_not_the_process() {
    let _env = EnvGuard::expect_enabled_without_key();
    let root = tempfile::tempdir().unwrap();
    let mut client = Client::start(root.path());
    let refused = client.open(&context("a")).await;
    assert_eq!(refused["ok"], json!(false), "{refused}");
    client.shutdown().await;
}

#[tokio::test]
async fn backfill_under_noop_provider_is_refused() {
    let _env = EnvGuard::plaintext();
    let root = tempfile::tempdir().unwrap();
    let mut client = Client::start(root.path());
    let a = context("a");
    assert_eq!(client.open(&a).await["ok"], json!(true));
    let status = client.ok(json!({"cmd":"status","context":a})).await;
    assert_eq!(status["encryption"]["enabled"], json!(false));
    assert_eq!(status["encryption"]["provider"], json!("noop"));
    let live = client
        .call(json!({"cmd":"encrypt_backfill","context":a,"op_id":"live","args":{}}))
        .await;
    assert_eq!(
        live["ok"],
        json!(false),
        "maintenance needs a quiesced scope: {live}"
    );
    client.quiesce(&a).await;
    std::fs::create_dir_all(
        root.path()
            .join("engine/a/live/backups/checkpoint-synthetic"),
    )
    .unwrap();
    let refused = client.job("encrypt_backfill", &a, None, json!({})).await;
    assert_eq!(refused["ok"], json!(false), "{refused}");
    assert!(
        refused["error"]
            .as_str()
            .unwrap_or_default()
            .contains("disabled"),
        "the core refuses a plaintext rewrite: {refused}"
    );
    client.shutdown().await;
    // The failed run left a `failed` progress record, not a `running` one.
    let progress = raw_rows(root.path(), "a", b"meta:encrypt_backfill:progress");
    assert_eq!(progress.len(), 1);
    let record: Value = serde_json::from_slice(&progress[0].1).expect("progress record");
    assert_eq!(record["status"], json!("failed"), "{record}");
}

fn seed_plaintext_entity(root: &Path, scope: &str) {
    let store = RocksDbStore::open(scope_rocksdb(root, scope), &config(root).storage.rocksdb)
        .expect("reopen scope database");
    let graph = GraphStore::new(Arc::new(store));
    graph
        .get_or_create_entity("Carol White", "Person", &["CW".to_string()], scope)
        .expect("seed entity");
}

fn op_hex(op: &str) -> String {
    op.bytes().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn legacy_plaintext_is_backfilled_rekeyed_and_audited() {
    let root = tempfile::tempdir().unwrap();
    let a = context("a");
    {
        let _env = EnvGuard::plaintext();
        let mut client = Client::start(root.path());
        assert_eq!(client.open(&a).await["ok"], json!(true));
        client.store(&a, "legacy plaintext one").await;
        client.store(&a, "legacy plaintext two").await;
        client.shutdown().await;
        seed_plaintext_entity(root.path(), "a");
    }
    let plaintext_name = raw_rows(root.path(), "a", b"graph:s:a:name:");
    assert_eq!(plaintext_name.len(), 1, "one plaintext name index row");
    assert!(plaintext_name[0].0.ends_with(b"carol white"));

    let _env = EnvGuard::keyed();
    let mut client = Client::start(root.path());
    assert_eq!(client.open(&a).await["ok"], json!(true));
    let status = client.ok(json!({"cmd":"status","context":a})).await;
    assert_eq!(status["encryption"]["enabled"], json!(true));
    assert_eq!(status["undecodable_chunks"], json!(0), "legacy rows decode");
    client.quiesce(&a).await;

    // Without a checkpoint of the generation or an explicit snapshot token the
    // rewrite is refused at acceptance; the operator checkpoints first.
    let unbacked = client
        .call(json!({"cmd":"encrypt_backfill","context":a,"op_id":"unbacked","args":{}}))
        .await;
    assert_eq!(unbacked["ok"], json!(false), "{unbacked}");
    assert!(unbacked["error"]
        .as_str()
        .unwrap_or_default()
        .contains("checkpoint"));
    // A scheduler-style checkpoint older than the seven-day window is refused
    // too; a fresh one (dated today) is accepted and named in the trace.
    std::fs::create_dir_all(
        root.path()
            .join("engine/a/live/backups/checkpoint-2026-01-01-000000"),
    )
    .unwrap();
    let old = client
        .call(json!({"cmd":"encrypt_backfill","context":a,"op_id":"old","args":{}}))
        .await;
    assert_eq!(old["ok"], json!(false), "{old}");
    assert!(old["error"]
        .as_str()
        .unwrap_or_default()
        .contains("older than 7 days"));
    let checkpoint = format!("checkpoint-{}-120000", loomem_core::timefmt::today());
    std::fs::create_dir_all(root.path().join("engine/a/live/backups").join(&checkpoint)).unwrap();

    let first_op = format!("op-{}", client.next + 1);
    let first = client
        .job("encrypt_backfill", &a, None, json!({"batch_size": 1}))
        .await;
    assert_eq!(first["ok"], json!(true), "{first}");
    let progress = &first["result"];
    assert_eq!(progress["status"], json!("completed"), "{progress}");
    assert_eq!(progress["per_class"]["chunk_L0"]["encrypted"], json!(2));
    assert_eq!(progress["per_class"]["chunk_L0"]["orphans"], json!(0));

    let second = client.job("encrypt_backfill", &a, None, json!({})).await;
    assert_eq!(second["ok"], json!(true), "{second}");
    assert_eq!(
        second["result"]["per_class"]["chunk_L0"]["encrypted"],
        json!(0)
    );
    assert_eq!(
        second["result"]["per_class"]["chunk_L0"]["already_encrypted"],
        json!(2)
    );

    let rekey = client.job("rekey_name_index", &a, None, json!({})).await;
    assert_eq!(rekey["ok"], json!(true), "{rekey}");
    assert!(
        rekey["result"]["rows_migrated"].as_u64().unwrap_or(0) >= 1,
        "name and alias rows move to HMAC tokens: {rekey}"
    );
    let again = client.job("rekey_name_index", &a, None, json!({})).await;
    assert_eq!(again["result"]["rows_migrated"], json!(0), "{again}");

    let status = client.ok(json!({"cmd":"status","context":a})).await;
    assert_eq!(status["undecodable_chunks"], json!(0), "{status}");
    let unknown = client
        .call(json!({"cmd":"decode_audit","context":a,"op_id":"x","args":{}}))
        .await;
    assert_eq!(unknown["ok"], json!(false), "no third maintenance command");

    // Out-of-range parameters are refused at acceptance, before any job exists.
    let rejected = client
        .call(json!({"cmd":"encrypt_backfill","context":a,"op_id":"bad","args":{"batch_size":0}}))
        .await;
    assert_eq!(rejected["ok"], json!(false), "{rejected}");
    let too_large = client
        .call(json!({"cmd":"encrypt_backfill","context":a,"op_id":"large","args":{"inter_batch_sleep_ms":5000}}))
        .await;
    assert_eq!(too_large["ok"], json!(false), "{too_large}");
    let stale = client
        .call(json!({"cmd":"encrypt_backfill","context":a,"op_id":"stale",
            "args":{"snapshot_token":"snap-20200101-hosted-ab"}}))
        .await;
    assert_eq!(
        stale["ok"],
        json!(false),
        "a snapshot token older than 7 days: {stale}"
    );
    let with_args = client
        .call(json!({"cmd":"rekey_name_index","context":a,"op_id":"args","args":{"batch_size":1}}))
        .await;
    assert_eq!(
        with_args["ok"],
        json!(false),
        "rekey takes no arguments: {with_args}"
    );
    // The quiesced scope is released at a new epoch and reopens cleanly:
    // the maintenance jobs left no database handle behind.
    let revoked = client
        .call(json!({"cmd":"revoke","context":context_at("a", 2)}))
        .await;
    assert_eq!(revoked["ok"], json!(true), "{revoked}");
    let reopened = client.open(&context_at("a", 2)).await;
    assert_eq!(reopened["ok"], json!(true), "{reopened}");
    client.shutdown().await;

    for (_, value) in raw_rows(root.path(), "a", b"chunk:L0:") {
        let envelope: Value = serde_json::from_slice(&value).expect("JSON envelope");
        assert_eq!(envelope["content"], json!(""));
    }
    for prefix in [&b"graph:s:a:name:"[..], &b"graph:s:a:alias:"[..]] {
        for (key, _) in raw_rows(root.path(), "a", prefix) {
            let suffix = &key[prefix.len()..];
            assert_eq!(
                suffix.len(),
                64,
                "HMAC token suffix: {}",
                String::from_utf8_lossy(&key)
            );
            assert!(suffix.iter().all(u8::is_ascii_hexdigit));
        }
    }
    let trace_dir = root.path().join("engine/a/live").join("backfill-trace");
    let trace: String = std::fs::read_dir(&trace_dir)
        .expect("trace directory in the scope generation")
        .filter_map(Result::ok)
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default())
        .collect();
    assert!(
        trace.contains(&format!("{}{}", op_hex(&checkpoint), op_hex(&first_op))),
        "trace names the checkpoint and the first backfill's op_id: {trace}"
    );
}

/// `revoke` during a maintenance job waits for the blocking work: the
/// acknowledgement comes after the job, and the generation reopens without a
/// lingering database lock.
#[tokio::test]
async fn revoke_waits_for_a_running_maintenance_job() {
    let root = tempfile::tempdir().unwrap();
    let a = context("a");
    {
        let _env = EnvGuard::plaintext();
        let mut client = Client::start(root.path());
        assert_eq!(client.open(&a).await["ok"], json!(true));
        for n in 0..4 {
            client.store(&a, &format!("legacy row {n}")).await;
        }
        client.shutdown().await;
    }
    let _env = EnvGuard::keyed();
    let mut client = Client::start(root.path());
    assert_eq!(client.open(&a).await["ok"], json!(true));
    client.quiesce(&a).await;
    let token = format!("snap-{}-test-ab", loomem_core::timefmt::today_compact());
    client
        .ok(json!({"cmd":"encrypt_backfill","context":a,"op_id":"slow",
            "args":{"batch_size":1,"inter_batch_sleep_ms":400,"snapshot_token":token}}))
        .await;
    let started = Instant::now();
    let revoked = client
        .call(json!({"cmd":"revoke","context":context_at("a", 2)}))
        .await;
    assert_eq!(revoked["ok"], json!(true), "{revoked}");
    assert!(
        started.elapsed() >= Duration::from_millis(800),
        "revocation waited for the backfill: {:?}",
        started.elapsed()
    );
    let reopened = client.open(&context_at("a", 2)).await;
    assert_eq!(reopened["ok"], json!(true), "{reopened}");
    let status = client
        .ok(json!({"cmd":"status","context":context_at("a", 2)}))
        .await;
    assert_eq!(status["undecodable_chunks"], json!(0), "{status}");
    client.shutdown().await;
}

/// Opens a scope written under `KEY_A` again under another key, or no key.
async fn reopen_under(key: Option<&str>) -> Value {
    let root = tempfile::tempdir().unwrap();
    let a = context("a");
    {
        let _env = EnvGuard::keyed();
        let mut client = Client::start(root.path());
        assert_eq!(client.open(&a).await["ok"], json!(true));
        client.store(&a, "written under key A").await;
        client.shutdown().await;
    }
    let _env = EnvGuard::plaintext();
    if let Some(key) = key {
        std::env::set_var(MASTER_KEY, key);
    }
    let mut client = Client::start(root.path());
    let opened = client.open(&a).await;
    client.shutdown().await;
    opened
}

/// The strict lineage scan of `check_index_drift` decodes every chunk row
/// before a scope serves, so the wrong key is refused at `open_scope` rather
/// than surfacing as silently missing rows.
#[tokio::test]
async fn encrypted_scope_is_refused_under_the_wrong_key() {
    let other = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
    let opened = reopen_under(Some(other)).await;
    assert_eq!(opened["ok"], json!(false), "{opened}");
    let error = opened["error"].as_str().unwrap_or_default();
    assert!(error.contains("AEAD decryption failed"), "{opened}");
}

/// Without a key the provider is `NoopProvider`; the ciphertext then fails
/// envelope decoding and the scope is refused the same way.
#[tokio::test]
async fn encrypted_scope_is_refused_without_a_key() {
    let opened = reopen_under(None).await;
    assert_eq!(opened["ok"], json!(false), "{opened}");
    let error = opened["error"].as_str().unwrap_or_default();
    assert!(error.contains("deserialize chunk payload"), "{opened}");
}
