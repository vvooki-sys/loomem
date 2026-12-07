# Security overview

*Last updated: 2026-12-07*

This document describes Loomem's security model: authentication, encryption at rest, data in transit, PII handling, and logging. Where Loomem does not have a control in place, the gap is named explicitly under [Known limitations](#known-limitations).

---

## Threat model summary

**With at-rest encryption enabled (see below), Loomem blocks:**

- **Storage volume snapshot or full-disk dump leaking memory content.** Chunk content and entity-graph entries are encrypted at the row level in RocksDB before the storage layer sees the bytes.
- **RocksDB backup file leaks** (e.g., a checkpoint copied off the host). The chunk and entity-graph rows inside the checkpoint are ciphertext.
- **Decommissioned or reassigned storage hardware.** Application-layer ciphertext provides protection independent of any host-level disk encryption.

**Loomem does NOT block:**

- **Runtime compromise.** If an attacker obtains the running `loomem-server` process memory (environment access, core dumps), the master key is readable in process memory and all stream-level DEKs decrypt.
- **Operator access.** Whoever controls the host environment holds the master key and can decrypt all stored content. Loomem is not zero-knowledge, operator-blind, or end-to-end encrypted: plaintext crosses the trust boundary at the server process, which decrypts to serve responses.
- **LLM provider reads.** Memory content is sent in plaintext to the configured LLM provider (e.g., OpenAI) for embedding generation, consolidation, and contradiction detection. Review your provider's data-retention policy.
- **Full-text index and embedding exposure.** The Tantivy index requires plaintext tokens for BM25 search, and embedding vectors are stored unencrypted (they are required for cosine search and are partially invertible per published research). See [Known limitations](#known-limitations).

---

## Authentication

Loomem uses a single API key:

- Set the environment variable named by `server.auth_token_env` in `config.toml` (default: `LOOMEM_AUTH_TOKEN`).
- All requests except `GET /health` must carry `Authorization: Bearer <key>`.
- If no key is configured, the server runs in **local passthrough mode**: every request is accepted with admin privileges. Only use this for local development on a trusted machine — never expose an unauthenticated instance to a network.
- **Startup fail-safe:** when `server.host` is not a loopback address and no key is configured, the server **refuses to start** instead of exposing an unauthenticated admin API (this covers the Docker image, which binds `0.0.0.0`). Set `LOOMEM_ALLOW_UNAUTH=1` to opt out deliberately, e.g. behind an authenticating reverse proxy.

MCP clients that cannot send custom headers can use the built-in OAuth 2.0 flow (`/oauth/register`, `/oauth/authorize`, `/oauth/token`): the user enters the API key once during authorization, and the resulting access token is equivalent to the key.

Recommendations:

- Generate a long random key (64+ hex characters).
- Store it only in environment variables — never in `config.toml` or version control.
- Rotate it if you suspect exposure; rotation is just changing the env var and restarting.

Abuse controls: optional per-stream rate limiting covers the hot paths (`[rate_limit]` in `config.toml`, off by default; the official Docker image enables it). Over-limit requests receive HTTP `429` with a `Retry-After` header on `/v1`, and a tool-level error over MCP.

---

## Data at rest

### Without encryption enabled (default)

| Surface | Plaintext? | Notes |
|---|---|---|
| RocksDB chunks (`chunk:L*:{id}`) | yes | Compressed (LZ4/Snappy) but not encrypted at the application layer. |
| RocksDB entity / relation / graph records | yes | Same. |
| Tantivy full-text index | yes | Plaintext is a functional requirement for BM25 search. |
| Embedding vectors (`embeddings` column family) | yes | Required for cosine search. |
| WAL / intent log | n/a | Contains operation type + chunk id only — no content. |

If your hosting provider encrypts the storage volume at the host layer, you get the at-rest protection typical of a managed platform — but a leaked database checkpoint is readable.

### With encryption enabled

Set `LOOMEM_AT_REST_MASTER_KEY` (32-byte, base64-encoded) to enable application-layer envelope encryption:

- **Algorithm:** AES-256-GCM.
- **Key hierarchy:**

  ```
  master_key (env var LOOMEM_AT_REST_MASTER_KEY)
     └─ wraps → per-stream data-encryption key (DEK)
          └─ encrypts → chunk content, entity names, relation data
  ```

  Per-stream DEKs are generated lazily on first encrypted write and persisted as wrapped blobs in a dedicated RocksDB column family. Master-key rotation (re-wrapping the DEKs under a new master key) is **planned but not yet implemented** — changing `LOOMEM_AT_REST_MASTER_KEY` today does *not* re-wrap anything, and data written under the old key becomes undecryptable.

- **Encrypted:** chunk content and metadata, entity/relation value blobs, graph entity names and aliases, and per-memory graph contribution rows (`graph:labels:` and `graph:edge_labels:`) when at-rest encryption is enabled.
- **Not encrypted (by design):** embedding vectors and the Tantivy index (functional requirements for search), and routing metadata (chunk id, level, stream id, timestamps, supersede chain) needed for filtering, retention, and decay.
- **Legacy data:** plaintext chunk and entity/relation value rows written before encryption was enabled are recognized by the absence of a magic prefix and remain readable. Graph contribution rows use a stricter rule: with encryption enabled, plaintext contribution rows fail closed and remain unavailable until encryption backfill completes. `POST /v1/admin/backfill/encrypt-at-rest` walks existing records and encrypts them idempotently; check progress at `GET /v1/admin/backfill/encrypt-at-rest/status`. This backfill also covers graph contribution rows. When upgrading a plaintext database to encrypted operation, run the separate `POST /v1/admin/rekey-name-index` workflow after backfill; encrypting values does not rekey name/alias lookup indexes.
- **Status endpoint:** `GET /v1/encryption/status` reports whether encryption is active and the master-key fingerprint (a one-way digest, safe to record alongside backups).
- **Hosted shared engine (`hosted_shared_engine`):** every scope opens its own database through the same provider, so the master key and `LOOMEM_AT_REST_EXPECT_ENABLED` apply per scope (the Hosted path accepts exactly `1`, not `true`). `status` reports `encryption` (the same non-secret snapshot as `GET /v1/encryption/status`) and `undecodable_chunks`; the scoped jobs `encrypt_backfill` and `rekey_name_index` run the two migrations above for one scope without the HTTP admin API; they are accepted only for a quiesced scope (no other writer), run one at a time per process on a lane of their own (scope opens keep theirs) and are not cancelled by `revoke` or shutdown, which wait for them. `encrypt_backfill` keeps the admin endpoint's operator control: pass a valid `snapshot_token`, or the scope generation must already hold a RocksDB checkpoint no older than seven days (the token is then derived from its name); a failed run leaves a `failed` progress record. A scope whose rows the current key cannot decode is refused at `open_scope`: the strict lineage scan before serving fails on the first undecodable chunk, so a wrong or missing key never serves partial data.
- **Fail-closed expectation:** set `LOOMEM_AT_REST_EXPECT_ENABLED=1` to make the server refuse to start without a master key — protects against accidentally booting an encrypted dataset in plaintext mode. The official Docker image sets this by default (`LOOMEM_AT_REST_EXPECT_ENABLED=0` to opt out); outside Docker, running without a key logs a prominent plaintext warning at startup.

Graph contributions are bound to their entity/edge owner, memory ID, stream and content generation. Lookup and display require live supporting memories. Older aliases without explicit per-memory evidence remain hidden until re-extraction. Startup removes obsolete raw JSON extraction-completion hints without deleting canonical memories or calling a model. Physical purge removes associated graph contribution rows; logical deletion still follows the existing recovery/purge policy and is not immediate physical erasure.

**Back up the master key separately from the data.** An encrypted checkpoint without the matching master key is unrecoverable. See [Backup and Restore](backup-and-restore.md).

### Source fragments and the envelope

The opt-in source-fragment feature ([`[fragments]`](configuration.md#fragments), `enabled = false` by default) stores each fragment's provenance — source chunk id, byte range within the source, turn index, author role, and the conversation date — as a top-level chunk field, **outside** the encrypted payload. The envelope covers only `(content, metadata, extraction_meta)`; the fragment provenance is persisted next to the plaintext routing fields. Consequence: with at-rest encryption enabled and fragments enabled, the day of each conversation, its turn structure, and the author role of every fragment are readable from the raw database, even though the same conversation date inside the chunk's encrypted metadata is not. Fragment text itself is encrypted like any other chunk content.

Fields a newer release added to a chunk row, which an older binary does not know and keeps when it rewrites the row, follow the same split: unknown fields of `extraction_meta` are inside the encrypted payload, while unknown top-level fields and unknown fields of `source` and `fragment` stay outside it in plaintext, also after the encrypt backfill.

**Operating rule:** do not enable `[fragments]` on an instance that uses at-rest encryption until the fragment provenance is moved inside the envelope (planned as a separate, migrating change). On self-host instances without at-rest encryption this makes no difference — every chunk field is plaintext there anyway.

---

## Data in transit

- Loomem itself serves plain HTTP; run it behind a TLS-terminating reverse proxy or a platform that provides HTTPS.
- Outbound HTTPS to the LLM provider uses `reqwest` with `rustls`.
- The MCP transport is JSON-RPC over HTTPS on `/mcp`, Bearer-authenticated. No custom encryption layer beyond TLS.

---

## PII filtering

When `[pii]` is enabled in `config.toml`, phone numbers, email addresses, national ID numbers, and blocklisted terms are redacted **before every LLM API call** (consolidation, extraction, dream). Redaction replaces matches with `[PHONE]`, `[EMAIL]`, `[ID]`, `[REDACTED]` tokens. See [Configuration](configuration.md#pii).

Note that ingest-time sanitization (HTML stripping, instruction-injection detection) logs suspicious input but does not block it — see [Architecture](architecture.md).

---

## Secrets management

Environment variables that may contain secrets:

| Env var | Purpose |
|---|---|
| `OPENAI_API_KEY` (or the var named by `llm.api_key_env`) | LLM API (embeddings + extraction) |
| `LOOMEM_AUTH_TOKEN` (or the var named by `server.auth_token_env`) | API Bearer key |
| `LOOMEM_AT_REST_MASTER_KEY` | Envelope-encryption master key |
| `TELEGRAM_BOT_TOKEN`, `LOOMEM_TELEGRAM_CHAT_ID` | Optional cost-alert webhook |

Keep all of these in your platform's secret store or environment configuration — never in `config.toml`, the repository, or build artifacts.

---

## Logging

Loomem logs to **stdout** (12-factor); it does not ship, store, or alert on logs itself.

- Set `LOOMEM_LOG_FORMAT=json` for structured JSON output in production. The default is a compact human-readable format for local development.
- Security-relevant events (auth failures, deletes, admin actions) are tagged with `target: "audit"` — a log shipper can filter on this target to isolate the security stream.
- If you run Loomem in production, wire stdout to a log sink with a retention policy, and consider alerting on spikes of `target=audit` errors and repeated auth failures.

---

## Known limitations

1. **Runtime compromise reveals the master key.** Process-memory access decrypts everything. Mitigation would require a TEE-style deployment, which Loomem does not currently support.
2. **Tantivy index content is plaintext.** Functional requirement for BM25 full-text search.
3. **Embedding vectors are plaintext.** Functional requirement for vector search; embeddings are partially invertible.
4. **LLM provider sees plaintext** at ingest and consolidation time.
5. **Backup encryption is inherited, not added.** RocksDB checkpoints rely on the at-rest row encryption above (when enabled) plus whatever volume encryption your host provides; Loomem does not add a separate backup encryption layer.
6. **No master-key rotation tooling yet.** Re-wrapping DEKs under a new master key is planned; today a master-key change makes previously encrypted data undecryptable.

Loomem ships no compliance attestations (SOC 2, HIPAA, ISO 27001). If you need them, they are properties of your deployment and organization, not of this software.

---

## Reporting security issues

If you discover a security issue in Loomem, please report it privately to the project maintainers (for example via your code host's private vulnerability reporting feature) rather than filing a public issue with reproduction steps.
