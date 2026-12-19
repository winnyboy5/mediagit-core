// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Azure Blob Storage backend, built on Apache OpenDAL.
//!
//! # Why OpenDAL and not Microsoft's SDK
//!
//! The community `azure_storage_blobs` 0.21 line this backend used to sit on
//! is EOL (moved to `/tree/legacy`), and carried five RUSTSEC advisories plus
//! a duplicate `reqwest 0.12` into the tree. Microsoft's GA line
//! (`azure_storage_blob` 1.x) cannot replace it: `BlobClient::new` accepts
//! only `Option<Arc<dyn TokenCredential>>` — Entra ID — while Takewhale
//! authenticates with a shared account key. Upstream
//! `Azure/azure-sdk-for-rust#2975` tracks that gap and is still open.
//!
//! OpenDAL supports shared key, SAS, connection strings, and the Azurite
//! emulator, and mints Service SAS presigned URLs from the account key —
//! the same model this backend has always used.
//!
//! # Known limitation: presign against Azurite
//!
//! OpenDAL hardcodes `sv=2020-12-06` in its Service SAS with no override
//! (`reqsign-azure-storage`'s `service_sas.rs`; `AzblobBuilder` exposes no
//! `sas_version()`). Azurite rejects that service version, so presigned URLs
//! cannot be exercised against the emulator — verified 2026-07-23, and
//! verified to be an *emulator* gap: real Azure accepts the same SAS
//! (`201 Created`), and a `sv=2022-11-02` SAS succeeds against the same
//! Azurite. Presign coverage therefore lives in the live-Azure leg of
//! `06_remote`, not in the Azurite suite.
//!
//! # Container
//!
//! The container is never created (BUG-043): a missing one is
//! `StorageError::BucketNotFound`. Create it first.
use crate::StorageBackend;
use crate::error::StorageError;
use async_trait::async_trait;
use futures::StreamExt;
use opendal::Operator;
use opendal::layers::{RetryLayer, TimeoutLayer};
use opendal::services::Azblob;
use std::fmt;
use std::time::Duration;

/// Chunk size for multipart uploads (4 MB)
/// This provides a good balance between memory usage and upload efficiency
const CHUNK_SIZE: usize = 4 * 1024 * 1024; // 4 MB

/// Block size for Azure block blob operations
const AZURE_BLOCK_SIZE: usize = 4 * 1024 * 1024; // 4 MB, Azure maximum is 4GB

/// Blocks in flight for one staged upload (`TAKEWHALE_AZURE_PUT_BLOCK_CONCURRENCY`, default 8).
fn put_block_concurrency() -> usize {
    std::env::var("TAKEWHALE_AZURE_PUT_BLOCK_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(8)
}

/// Azure Blob Storage backend
///
/// Thread-safe implementation of `StorageBackend`. Supports SAS token,
/// account key, and connection-string authentication.
///
/// # Thread Safety
///
/// `Operator` is `Send + Sync` and internally reference-counted, so this type
/// is cheap to clone and safe to share across tasks.
#[derive(Clone)]
pub struct AzureBackend {
    account_name: String,
    container_name: String,
    /// Logical-key prefix applied to every blob name on the wire. Empty means
    /// keys land at container root (legacy behaviour). Non-empty values let
    /// multiple repos share one container without colliding on identical OIDs.
    /// The prefix is hidden from callers — `put("k")` writes "<prefix>k" to
    /// Azure but `get("k")` resolves it transparently, and `list_objects`
    /// strips it before returning.
    prefix: String,
    /// OpenDAL operator scoped to the container.
    op: Operator,
}

impl fmt::Debug for AzureBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AzureBackend")
            .field("account_name", &self.account_name)
            .field("container_name", &self.container_name)
            .field("prefix", &self.prefix)
            .finish()
    }
}

/// Normalize a prefix so it ends with `/` (or is empty). Idempotent.
fn normalize_prefix(p: &str) -> String {
    if p.is_empty() || p.ends_with('/') {
        p.to_string()
    } else {
        format!("{}/", p)
    }
}

/// Map a logical key to its on-the-wire blob name under `prefix`.
///
/// Free function, not a method, so it is testable without constructing an
/// `Operator`. (Building one outside a tokio runtime panics OpenDAL's
/// executor `LazyLock` — and the previous implementation had the same shape
/// of problem, needing a throwaway `ClientBuilder` just to test string logic.)
fn full_key_with(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{prefix}{key}")
    }
}

/// Inverse of [`full_key_with`]; returns `full` unchanged if unprefixed.
fn strip_prefix_with<'a>(prefix: &str, full: &'a str) -> &'a str {
    if prefix.is_empty() {
        full
    } else {
        full.strip_prefix(prefix).unwrap_or(full)
    }
}

/// Wrap an OpenDAL operator with the layers every code path expects.
///
/// `TimeoutLayer`'s `io_timeout` defaults to **10 s**, and it is a *per-IO*
/// deadline, not a whole-operation one. That is reasonable on a LAN and wrong
/// on a WAN: campaign 20260804-azgcs failed an Azure push outright with
/// `Unexpected (temporary) at write, context: { timeout: 10 } => io operation
/// timeout reached`, pushing 2 GB of chunks at ~1.8 MB/s. Under
/// `TAKEWHALE_AZURE_PUT_BLOCK_CONCURRENCY` (default 8) concurrent block writes,
/// each write gets a fraction of an already-slow link and a single one
/// comfortably exceeds 10 s. The server turned that into a 500, the client's
/// retry hit the same wall, and the whole push exited 1.
///
/// Only the IO deadline is raised. The non-IO timeout (stat/delete/list) keeps
/// OpenDAL's default, because those are small round-trips where a long hang is
/// a real fault worth surfacing quickly, not a slow transfer.
///
/// Layer order is OpenDAL's own documented production order — retry inner,
/// timeout outer. Do NOT reorder it to match the Go binding's guidance
/// ("timeout before retry"); the Rust docs specify this order, and the two
/// bindings differ.
fn with_layers(op: Operator) -> Operator {
    op.layer(RetryLayer::new())
        .layer(TimeoutLayer::new().with_io_timeout(Duration::from_secs(azure_io_timeout_secs())))
}

/// Per-IO deadline for Azure transfers, in seconds.
///
/// Generous by default because the failure mode it prevents is a failed push
/// of an entire repository, while the cost of being too generous is a slow
/// operation taking longer to report a genuine hang.
fn azure_io_timeout_secs() -> u64 {
    parse_io_timeout_secs(std::env::var("TAKEWHALE_AZURE_IO_TIMEOUT_SECS").ok())
}

/// Split from the env lookup so it is assertable: `#![forbid(unsafe_code)]` plus
/// edition 2024 make `set_var` an `unsafe` call, so a test that drove the real
/// variable could not be written without punching a hole in that. Same reason
/// `clamp_cap` in takewhale-versioning takes an `Option<String>`.
fn parse_io_timeout_secs(raw: Option<String>) -> u64 {
    const DEFAULT_IO_TIMEOUT_SECS: u64 = 120;
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        // 0 means "deadline already passed" to OpenDAL, not "no timeout".
        // Accepting it would fail every transfer instantly, so it falls back.
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_IO_TIMEOUT_SECS)
}

/// Install ring as the process-level rustls provider, once.
///
/// OpenDAL reaches Azure through the workspace `reqwest`, which is built with
/// `rustls-no-provider` (the workspace standardises on ring; reqwest 0.13's
/// plain `rustls` feature hard-wires aws-lc-rs). Without an installed
/// provider, building the HTTP client **panics** — and because OpenDAL holds
/// its executor behind a `LazyLock`, that first panic poisons the lock and
/// every later operation in the process fails with a misleading
/// "previously poisoned" message.
///
/// Doing this at backend construction rather than in each binary's `main()`
/// means test binaries and library consumers cannot forget it. Idempotent.
fn ensure_crypto_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// A connection string without its account parts. Never echoes the string.
fn bad_connection_string() -> anyhow::Error {
    StorageError::UserFacing(
        "The connection string is not valid. Copy the whole string from the Azure portal (it has AccountName= and AccountKey= parts).".into(),
    )
    .into()
}

/// Map an OpenDAL error onto the crate's typed [`StorageError`].
///
/// This replaces substring-matching on `"404"` / `"BlobNotFound"` / `"403"`,
/// which meant an SDK message change could silently break not-found
/// classification — and not-found is load-bearing here: `exists()` and the
/// dedup paths branch on it.
fn map_error(err: &opendal::Error, context: &str) -> StorageError {
    use opendal::ErrorKind;
    let msg = format!("{context}: {err}");
    match err.kind() {
        ErrorKind::NotFound => StorageError::NotFound(msg),
        ErrorKind::PermissionDenied => StorageError::PermissionDenied(format!("Azure: {msg}")),
        ErrorKind::AlreadyExists => StorageError::Backend(msg),
        ErrorKind::RateLimited => StorageError::Backend(msg),
        _ => StorageError::Backend(msg),
    }
}

/// Extract a `key=value` field from an Azure connection string.
fn conn_field(conn: &str, field: &str) -> Option<String> {
    let needle = format!("{field}=");
    conn.split(';')
        .find(|s| s.starts_with(&needle))
        .and_then(|s| s.strip_prefix(&needle))
        .map(str::to_owned)
}

impl AzureBackend {
    /// Back-compat shim: equivalent to `with_sas_token_and_prefix(..., "")`.
    pub async fn with_sas_token(
        account_name: impl Into<String>,
        container_name: impl Into<String>,
        sas_token: impl Into<String>,
    ) -> anyhow::Result<Self> {
        Self::with_sas_token_and_prefix(account_name, container_name, sas_token, "").await
    }

    /// Create a backend authenticated with a Shared Access Signature.
    ///
    /// Container auto-creation is unavailable on this path — signing that
    /// request needs the account key.
    pub async fn with_sas_token_and_prefix(
        account_name: impl Into<String>,
        container_name: impl Into<String>,
        sas_token: impl Into<String>,
        prefix: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let account_name = account_name.into();
        let container_name = container_name.into();
        let sas_token = sas_token.into();
        let prefix = normalize_prefix(&prefix.into());

        if account_name.is_empty() {
            return Err(anyhow::anyhow!("account_name cannot be empty"));
        }
        if container_name.is_empty() {
            return Err(anyhow::anyhow!("container_name cannot be empty"));
        }
        if sas_token.is_empty() {
            return Err(anyhow::anyhow!("sas_token cannot be empty"));
        }

        ensure_crypto_provider();
        let endpoint = format!("https://{account_name}.blob.core.windows.net");
        let builder = Azblob::default()
            .account_name(&account_name)
            .container(&container_name)
            .endpoint(&endpoint)
            .sas_token(&sas_token);
        let op = with_layers(
            Operator::new(builder)
                .map_err(|e| anyhow::anyhow!("Failed to build Azure operator: {e}"))?
                .finish(),
        );

        Ok(Self {
            account_name,
            container_name,
            prefix,
            op,
        })
    }

    /// Back-compat shim: equivalent to `with_account_key_and_prefix(..., "")`.
    pub async fn with_account_key(
        account_name: impl Into<String>,
        container_name: impl Into<String>,
        account_key: impl Into<String>,
    ) -> anyhow::Result<Self> {
        Self::with_account_key_and_prefix(account_name, container_name, account_key, "").await
    }

    /// Create a backend authenticated with a shared account key.
    pub async fn with_account_key_and_prefix(
        account_name: impl Into<String>,
        container_name: impl Into<String>,
        account_key: impl Into<String>,
        prefix: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let account_name = account_name.into();
        let container_name = container_name.into();
        let account_key = account_key.into();
        let prefix = normalize_prefix(&prefix.into());

        if account_name.is_empty() {
            return Err(anyhow::anyhow!("account_name cannot be empty"));
        }
        if container_name.is_empty() {
            return Err(anyhow::anyhow!("container_name cannot be empty"));
        }
        if account_key.is_empty() {
            return Err(anyhow::anyhow!("account_key cannot be empty"));
        }

        let endpoint = format!("https://{account_name}.blob.core.windows.net");
        Self::build(
            account_name,
            container_name,
            prefix,
            endpoint,
            Some(account_key),
            None,
        )
        .await
    }

    /// Back-compat shim: equivalent to `with_connection_string_and_prefix(..., "")`.
    pub async fn with_connection_string(
        container_name: impl Into<String>,
        connection_string: impl Into<String>,
    ) -> anyhow::Result<Self> {
        Self::with_connection_string_and_prefix(container_name, connection_string, "").await
    }

    /// Create a backend from a full Azure connection string.
    ///
    /// `BlobEndpoint=` is honoured, which is how Azurite and sovereign-cloud
    /// endpoints are reached.
    pub async fn with_connection_string_and_prefix(
        container_name: impl Into<String>,
        connection_string: impl Into<String>,
        prefix: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let container_name = container_name.into();
        let connection_string = connection_string.into();
        let prefix = normalize_prefix(&prefix.into());

        if container_name.is_empty() {
            return Err(anyhow::anyhow!("container_name cannot be empty"));
        }
        if connection_string.is_empty() {
            return Err(anyhow::anyhow!("connection_string cannot be empty"));
        }

        let account_name =
            conn_field(&connection_string, "AccountName").ok_or_else(bad_connection_string)?;
        let account_key =
            conn_field(&connection_string, "AccountKey").ok_or_else(bad_connection_string)?;

        // BlobEndpoint already includes the account segment for Azurite
        // (http://host:port/devstoreaccount1); the cloud form does not.
        let endpoint = conn_field(&connection_string, "BlobEndpoint")
            .unwrap_or_else(|| format!("https://{account_name}.blob.core.windows.net"));

        Self::build(
            account_name,
            container_name,
            prefix,
            endpoint,
            Some(account_key),
            None,
        )
        .await
    }

    /// Shared constructor for the account-key-bearing paths.
    async fn build(
        account_name: String,
        container_name: String,
        prefix: String,
        endpoint: String,
        account_key: Option<String>,
        sas_token: Option<String>,
    ) -> anyhow::Result<Self> {
        ensure_crypto_provider();
        let mut builder = Azblob::default()
            .account_name(&account_name)
            .container(&container_name)
            .endpoint(&endpoint);
        if let Some(key) = &account_key {
            builder = builder.account_key(key);
        }
        if let Some(sas) = &sas_token {
            builder = builder.sas_token(sas);
        }
        let op = with_layers(
            Operator::new(builder)
                .map_err(|e| anyhow::anyhow!("Failed to build Azure operator: {e}"))?
                .finish(),
        );

        let backend = Self {
            account_name,
            container_name,
            prefix,
            op,
        };

        // Bounded: the SDK default can hang for tens of seconds. The backend
        // is cached in AppState server-side, so this runs once per repo per
        // process. 30 s leaves room for cold DNS + TLS to high-latency regions.
        tokio::time::timeout(Duration::from_secs(30), backend.ensure_container_exists())
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "Azure container check timed out after 30s for {}/{}",
                    backend.account_name,
                    backend.container_name
                )
            })??;

        Ok(backend)
    }

    /// Validate a logical key.
    fn validate_key(key: &str) -> anyhow::Result<()> {
        if key.is_empty() {
            return Err(anyhow::anyhow!("key cannot be empty"));
        }
        Ok(())
    }

    /// Map a logical key to the on-the-wire blob name.
    fn full_key(&self, key: &str) -> String {
        full_key_with(&self.prefix, key)
    }

    /// Inverse of [`Self::full_key`]; returns `full` unchanged if unprefixed.
    fn strip_prefix<'a>(&self, full: &'a str) -> &'a str {
        strip_prefix_with(&self.prefix, full)
    }

    /// Check the container exists. Never creates it (BUG-043): a missing one
    /// is `StorageError::BucketNotFound`, any other failure passes through.
    async fn ensure_container_exists(&self) -> anyhow::Result<()> {
        match self.op.list_with("").limit(1).await {
            Ok(_) => {
                tracing::debug!(container = %self.container_name, "Azure container reachable");
                Ok(())
            }
            Err(e) if e.kind() == opendal::ErrorKind::NotFound => {
                Err(crate::StorageError::BucketNotFound(self.container_name.clone()).into())
            }
            // A refused key stays typed, so callers can word it per backend.
            Err(e) if e.kind() == opendal::ErrorKind::PermissionDenied => Err(map_error(
                &e,
                &format!("container '{}' is not usable", self.container_name),
            )
            .into()),
            Err(e) => Err(anyhow::anyhow!(
                "Azure container '{}' is not usable: {} (OpenDAL kind {:?}).",
                self.container_name,
                e,
                e.kind()
            )),
        }
    }

    /// Single-shot upload for payloads below the block threshold.
    async fn put_direct(
        &self,
        key: &str,
        data: &[u8],
        write_once: bool,
    ) -> anyhow::Result<crate::PutOutcome> {
        let full = self.full_key(key);
        match self
            .op
            .write_with(&full, data.to_vec())
            .if_not_exists(write_once)
            .await
        {
            Ok(_) => Ok(crate::PutOutcome::Stored),
            Err(e) if lost_write_once(&e, write_once) => Ok(crate::PutOutcome::AlreadyThere),
            Err(e) => Err(map_error(&e, &format!("put {key}")).into()),
        }
    }

    /// Staged block upload of a file, read and sent one block at a time
    /// (#122), so about one block is in memory whatever the file size.
    async fn put_file_chunked(&self, key: &str, src: &std::path::Path) -> anyhow::Result<()> {
        use tokio::io::AsyncReadExt;
        let full = self.full_key(key);
        let mut file = tokio::fs::File::open(src)
            .await
            .map_err(|e| anyhow::anyhow!("open {} for upload: {e}", src.display()))?;
        let mut writer = self
            .op
            .writer_with(&full)
            .chunk(AZURE_BLOCK_SIZE)
            // One block at a time, on purpose. With `concurrent > 1` OpenDAL
            // 0.57's block writer keeps every finished block's bytes until
            // `close` (its task queue lets up to 8192 finished tasks wait
            // there), so memory would grow with the file again.
            .concurrent(1)
            .await
            .map_err(|e| map_error(&e, &format!("open chunked writer for {key}")))?;
        // On failure `abort` is called for tidiness; it removes nothing yet,
        // since OpenDAL only records block ids at close. Staged blocks that are
        // never committed are dropped by Azure after 7 days.
        loop {
            let mut block = Vec::with_capacity(AZURE_BLOCK_SIZE);
            let read = (&mut file)
                .take(AZURE_BLOCK_SIZE as u64)
                .read_to_end(&mut block)
                .await;
            let n = match read {
                Ok(n) => n,
                Err(e) => {
                    let _ = writer.abort().await;
                    return Err(anyhow::anyhow!("read {}: {e}", src.display()));
                }
            };
            if n == 0 {
                break;
            }
            if let Err(e) = writer.write(block).await {
                let _ = writer.abort().await;
                return Err(map_error(&e, &format!("chunked write {key}")).into());
            }
        }
        writer
            .close()
            .await
            .map_err(|e| map_error(&e, &format!("chunked close {key}")))?;
        Ok(())
    }

    /// Staged block upload for large payloads.
    ///
    /// Maps to Azure Put Block / Put Block List. `concurrent` is honoured via
    /// `TAKEWHALE_AZURE_PUT_BLOCK_CONCURRENCY` (default 8), unchanged from the
    /// previous implementation.
    async fn put_chunked(
        &self,
        key: &str,
        data: &[u8],
        write_once: bool,
    ) -> anyhow::Result<crate::PutOutcome> {
        let full = self.full_key(key);
        let concurrency = put_block_concurrency();

        let mut writer = self
            .op
            .writer_with(&full)
            .chunk(AZURE_BLOCK_SIZE)
            .concurrent(concurrency)
            .if_not_exists(write_once)
            .await
            .map_err(|e| map_error(&e, &format!("open chunked writer for {key}")))?;
        // The condition is evaluated when the blob is committed, so it can
        // surface at write or close depending on the block layout.
        if let Err(e) = writer.write(data.to_vec()).await {
            return if lost_write_once(&e, write_once) {
                Ok(crate::PutOutcome::AlreadyThere)
            } else {
                Err(map_error(&e, &format!("chunked write {key}")).into())
            };
        }
        match writer.close().await {
            Ok(_) => Ok(crate::PutOutcome::Stored),
            Err(e) if lost_write_once(&e, write_once) => Ok(crate::PutOutcome::AlreadyThere),
            Err(e) => Err(map_error(&e, &format!("chunked close {key}")).into()),
        }
    }

    /// Open an incremental byte stream over `full` for `range`, via OpenDAL's
    /// `Reader::into_bytes_stream`. Shared by `get_streaming` (`..`) and
    /// `get_streaming_range` (a bounded range) so neither materializes the
    /// full range into memory before streaming — unlike the old
    /// `read_with(...).await` + `stream::once` shim this replaces.
    async fn read_stream(
        &self,
        full: &str,
        range: impl std::ops::RangeBounds<u64> + Send + 'static,
        context: String,
    ) -> anyhow::Result<
        std::pin::Pin<
            Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
        >,
    > {
        let reader = self
            .op
            .reader(full)
            .await
            .map_err(|e| map_error(&e, &context))?;
        let stream = reader
            .into_bytes_stream(range)
            .await
            .map_err(|e| map_error(&e, &context))?
            .map(move |r| r.map_err(|e| anyhow::anyhow!("{context} stream error: {e}")));
        Ok(Box::pin(stream))
    }
}

/// A write-once upload that found the blob already there (HTTP 412
/// `ConditionNotMet`, or 409 `BlobAlreadyExists`, both of which OpenDAL reports
/// as `ConditionNotMatch`). Fails closed: OpenDAL maps every 409 (and any 412)
/// to that kind, so only the Azure error code in the message counts.
fn lost_write_once(e: &opendal::Error, write_once: bool) -> bool {
    write_once
        && e.kind() == opendal::ErrorKind::ConditionNotMatch
        && (e.message().contains("BlobAlreadyExists") || e.message().contains("ConditionNotMet"))
}

/// Block size for an Azure block-blob upload.
///
/// Azure's limits differ from S3's: up to 50,000 blocks per blob and 4000 MiB
/// per block, so the binding constraint is far looser. The 16 MiB floor is kept
/// anyway for the same reason as the other backends -- media-sized objects
/// should not become thousands of small round trips -- and so a pack behaves
/// the same shape everywhere.
fn block_size_azure(total_size: u64) -> u64 {
    const MAX_BLOCKS: u64 = 50_000;
    const MAX_BLOCK: u64 = 4000 * 1024 * 1024;
    const TARGET_PARTS: u64 = 96;
    const FLOOR: u64 = 16 * 1024 * 1024;

    if let Some(v) = std::env::var("TAKEWHALE_MPU_PART_SIZE")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0 && n <= MAX_BLOCK)
    {
        return v;
    }
    let by_count = total_size.div_ceil(MAX_BLOCKS).max(1);
    let by_target = total_size.div_ceil(TARGET_PARTS).max(1);
    FLOOR.max(by_count).max(by_target).min(MAX_BLOCK)
}

/// Block id for a part.
///
/// Azure requires every block id in one blob to be the same length and
/// base64-encoded. Deriving it from the part number rather than storing it
/// means `complete_presigned_mpu` can rebuild the list without the client
/// having to send ids back -- which matters because the shared
/// `MpuCompletedPart` carries an ETag, and Azure's commit wants ids.
///
/// Deterministic ids are also what makes a retried upload safe: re-uploading
/// part N overwrites the same uncommitted block rather than adding a second
/// one. Pack keys are content-addressed, so two uploads of one key are the
/// same bytes.
fn block_id_for_part(part_number: i32) -> String {
    // 16 zero-padded digits. Azure requires a base64 string of consistent
    // length; it does not care what that decodes to. Digits are all in the
    // base64 alphabet and 16 is a multiple of 4, so this IS valid base64 --
    // and, unlike a real base64 encoding, it contains no `+`, `/` or `=`, so
    // it needs no URL-encoding when it goes into the query string.
    //
    // That is worth the two lines of explanation: it removes a base64 and a
    // urlencoding dependency from this crate for a value nothing ever decodes.
    // Verified against live Azure -- staged, committed, and read back correct.
    format!("{part_number:016}")
}

/// Append a query parameter to an already-signed URL.
///
/// Safe on Azure specifically, and NOT a pattern to copy to the other backends:
/// a service SAS signs a fixed set of FIELDS, so extra query parameters leave
/// the signature intact. AWS SigV4 and GCS V4 sign the whole canonical query
/// string, where the same move would invalidate it. Verified against live Azure
/// before this was written: a write-SAS with `comp=block&blockid=...` appended
/// returns 201 and the committed blob reads back byte-correct.
fn append_query(url: &str, extra: &str) -> String {
    if url.contains('?') {
        format!("{url}&{extra}")
    } else {
        format!("{url}?{extra}")
    }
}

#[async_trait]
impl StorageBackend for AzureBackend {
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        let buf = self
            .op
            .read(&full)
            .await
            .map_err(|e| map_error(&e, &format!("get {key}")))?;
        Ok(buf.to_vec())
    }

    /// Efficient ranged read via OpenDAL's HTTP Range-GET, overriding the
    /// trait default (whole-object `get` + slice).
    async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        let buf = self
            .op
            .read_with(&full)
            .range(offset..offset + len)
            .await
            .map_err(|e| map_error(&e, &format!("get_range {key}")))?;
        Ok(buf.to_vec())
    }

    async fn get_streaming(
        &self,
        key: &str,
    ) -> anyhow::Result<
        std::pin::Pin<
            Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
        >,
    > {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        self.read_stream(&full, .., format!("get_streaming {key}"))
            .await
    }

    async fn get_streaming_range(
        &self,
        key: &str,
        range: std::ops::Range<u64>,
    ) -> anyhow::Result<
        std::pin::Pin<
            Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
        >,
    > {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        self.read_stream(&full, range, format!("get_streaming_range {key}"))
            .await
    }

    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        Self::validate_key(key)?;
        if data.len() > CHUNK_SIZE {
            self.put_chunked(key, data, false).await?;
        } else {
            self.put_direct(key, data, false).await?;
        }
        Ok(())
    }

    async fn put_new(&self, key: &str, data: &[u8]) -> anyhow::Result<crate::PutOutcome> {
        Self::validate_key(key)?;
        if data.len() > CHUNK_SIZE {
            self.put_chunked(key, data, true).await
        } else {
            self.put_direct(key, data, true).await
        }
    }

    /// Store a file without reading it into memory (#122): staged blocks
    /// read from the file one at a time.
    async fn put_file(&self, key: &str, src: &std::path::Path) -> anyhow::Result<()> {
        Self::validate_key(key)?;
        self.put_file_chunked(key, src).await
    }

    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        match self.op.stat(&full).await {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == opendal::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(map_error(&e, &format!("exists {key}")).into()),
        }
    }

    async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        match self.op.stat(&full).await {
            Ok(meta) => Ok(Some(meta.content_length())),
            Err(e) if e.kind() == opendal::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(map_error(&e, &format!("head {key}")).into()),
        }
    }

    /// Blob `Last-Modified`, for gc's prune grace period.
    async fn modified_at(&self, key: &str) -> anyhow::Result<Option<std::time::SystemTime>> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        match self.op.stat(&full).await {
            Ok(meta) => Ok(meta.last_modified().map(std::time::SystemTime::from)),
            Err(e) if e.kind() == opendal::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(map_error(&e, &format!("mtime {key}")).into()),
        }
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        // Idempotent by contract: deleting an absent key is success.
        match self.op.delete(&full).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == opendal::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(map_error(&e, &format!("delete {key}")).into()),
        }
    }

    async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        let full_prefix = self.full_key(prefix);
        let entries = self
            .op
            .list_with(&full_prefix)
            .recursive(true)
            .await
            .map_err(|e| map_error(&e, &format!("list {prefix}")))?;

        let mut keys: Vec<String> = entries
            .into_iter()
            // Directory markers are an artefact of the listing model, not
            // objects callers stored.
            .filter(|e| e.metadata().is_file())
            .map(|e| self.strip_prefix(e.path()).to_string())
            .collect();
        // Contract: callers rely on sorted output.
        keys.sort();
        Ok(keys)
    }

    /// Presigned multipart upload for Azure, over **Put Block / Put Block List**.
    ///
    /// Azure has no S3-style multipart and no upload id: blocks are staged
    /// against the blob with client-chosen ids and then committed in one call.
    /// That maps onto this trait with two consequences worth stating, because
    /// neither is obvious from the S3 shape:
    ///
    /// * `upload_id` is a SENTINEL, not a server handle. Azure never issues
    ///   one. Block ids are derived from the part number instead, so `complete`
    ///   can rebuild the list without it.
    /// * The client's reported ETags are unused here. Azure's commit takes
    ///   block ids; the part NUMBERS are what carry the information.
    ///
    /// Without this, every Azure pack upload was one all-or-nothing PUT with
    /// the whole 64 MiB pack held in memory to make retry possible -- measured
    /// at 1,075.2 MB peak client working set on a 10.03 GB push, against
    /// 365.2 MB on S3. See FUTURE_TODOS items 29 and 33.
    async fn create_presigned_mpu(
        &self,
        key: &str,
        total_size: u64,
        ttl: Duration,
    ) -> anyhow::Result<Option<crate::PresignedMpu>> {
        if std::env::var_os("TAKEWHALE_AZURE_DISABLE_MPU").is_some() {
            return Ok(None);
        }
        Self::validate_key(key)?;
        let full = self.full_key(key);

        let part_size = block_size_azure(total_size);
        let num_parts = total_size.div_ceil(part_size).max(1) as i32;

        let mut parts = Vec::with_capacity(num_parts as usize);
        for part_number in 1..=num_parts {
            // Presign failure is never fatal: Ok(None) sends the caller to the
            // single PUT, which still works. Failing here would abandon a push
            // that had a usable path.
            let req = match self.op.presign_write(&full, ttl).await {
                Ok(r) => r,
                Err(e) => {
                    tracing::debug!(err = %e, "Azure presign_write unavailable; declining MPU");
                    return Ok(None);
                }
            };
            let block_id = block_id_for_part(part_number);
            let url = append_query(
                &req.uri().to_string(),
                &format!("comp=block&blockid={block_id}"),
            );
            parts.push(crate::PresignedMpuPart { part_number, url });
        }

        tracing::debug!(
            key = %full, parts = num_parts, part_size,
            "Azure block-blob staged upload created"
        );
        Ok(Some(crate::PresignedMpu {
            // Not a server handle -- see the doc comment. Named so it is
            // recognisable in a log rather than looking like a lost id.
            upload_id: "azure-blocklist".to_string(),
            parts,
            part_size,
            // UNATTESTED, AND THIS IS A DEAD END — investigated 2026-09-17,
            // recorded so nobody re-attempts it.
            //
            // Attestation needs a digest the SERVICE computed over the stored
            // object, so the server can compare it against what the client says
            // it sent. S3 validates a full-object CRC at CompleteMultipartUpload;
            // GCS computes a crc32c for every object which we compare at
            // complete. Azure offers neither for a block blob assembled by
            // `Put Block List`:
            //   - `x-ms-blob-content-md5` is CLIENT-SET metadata, stored and
            //     returned verbatim, never validated against the bytes.
            //   - per-block `x-ms-content-crc64` IS validated, but only per
            //     block at upload time, and the client cannot attach it here —
            //     blocks go up through PRESIGNED urls, which sign a fixed header
            //     set (measured on S3: `AccessDenied` / `HeadersNotSigned`).
            //   - there is no service-computed whole-blob hash to read back.
            //
            // A client-asserted CRC stored as metadata would NOT be equivalent:
            // it proves nothing a faulty or hostile client could not fake, and
            // checking it means reading the bytes — which is the read-back this
            // was meant to remove.
            //
            // So Azure keeps the pack read-back. That is current behaviour, not
            // a regression, and it is the correct answer until Azure exposes a
            // server-side whole-blob digest.
            checksum: None,
        }))
    }

    async fn complete_presigned_mpu(
        &self,
        key: &str,
        _upload_id: &str,
        parts: Vec<crate::MpuCompletedPart>,
    ) -> anyhow::Result<()> {
        Self::validate_key(key)?;
        let full = self.full_key(key);

        // Commit order is the blob's byte order, so the list is sorted by part
        // number rather than trusting the order the client reported completions
        // in -- those arrive from concurrent uploads.
        let mut numbers: Vec<i32> = parts.iter().map(|p| p.part_number).collect();
        numbers.sort_unstable();
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>");
        for n in numbers {
            xml.push_str(&format!("<Latest>{}</Latest>", block_id_for_part(n)));
        }
        xml.push_str("</BlockList>");

        let req = self
            .op
            .presign_write(&full, Duration::from_secs(3600))
            .await
            .map_err(|e| anyhow::anyhow!("Azure presign blocklist: {e}"))?;
        let url = append_query(&req.uri().to_string(), "comp=blocklist");

        let resp = reqwest::Client::new()
            .put(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/xml")
            .header(reqwest::header::IF_NONE_MATCH, "*")
            .body(xml)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("Azure put block list: {e}"))?;
        let status = resp.status();
        // Already committed (a retry after a lost response): same bytes.
        let blob_exists = status == reqwest::StatusCode::CONFLICT
            && resp
                .headers()
                .get("x-ms-error-code")
                .is_some_and(|v| v.as_bytes() == b"BlobAlreadyExists");
        if status == reqwest::StatusCode::PRECONDITION_FAILED || blob_exists {
            return Ok(());
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!("Azure put block list returned {status}: {}", body.trim());
        }
        Ok(())
    }

    async fn abort_presigned_mpu(&self, _key: &str, _upload_id: &str) -> anyhow::Result<()> {
        // Azure has no abort, and needs none: blocks that are staged but never
        // committed are invisible to readers and the service garbage-collects
        // them after a week. There is deliberately no DELETE here -- deleting
        // the blob would destroy a PREVIOUS committed version of the same key,
        // which on a content-addressed store is the same object other repos are
        // already reading.
        Ok(())
    }

    async fn presign_put(
        &self,
        key: &str,
        _content_length: u64,
        ttl: Duration,
    ) -> anyhow::Result<Option<crate::PresignedPut>> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        // Contract: presign failure is not fatal — callers fall back to the
        // server-proxy PUT, so degrade rather than abort the upload.
        let req = match self.op.presign_write(&full, ttl).await {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(err = %e, "Azure presign_write unavailable; using proxy PUT");
                return Ok(None);
            }
        };
        // OpenDAL supplies x-ms-blob-type itself; forward whatever it sets
        // rather than hardcoding, so a future change stays correct.
        let mut required_headers: Vec<(String, String)> = req
            .header()
            .iter()
            .filter_map(|(n, v)| {
                v.to_str()
                    .ok()
                    .map(|v| (n.as_str().to_string(), v.to_string()))
            })
            .collect();
        // Write-once: a SAS does not sign request headers, so this is a plain
        // condition the client must send; a second PUT of the key is a 412.
        required_headers.push(("if-none-match".to_string(), "*".to_string()));
        Ok(Some(crate::PresignedPut {
            url: req.uri().to_string(),
            method: req.method().as_str().to_string(),
            required_headers,
            expires_at: std::time::SystemTime::now() + ttl,
        }))
    }

    async fn presign_get(
        &self,
        key: &str,
        ttl: Duration,
    ) -> anyhow::Result<Option<crate::PresignedDownload>> {
        Self::validate_key(key)?;
        let full = self.full_key(key);
        let req = match self.op.presign_read(&full, ttl).await {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(err = %e, "Azure presign_read unavailable; using proxy GET");
                return Ok(None);
            }
        };
        let headers = req
            .header()
            .iter()
            .filter_map(|(n, v)| {
                v.to_str()
                    .ok()
                    .map(|v| (n.as_str().to_string(), v.to_string()))
            })
            .collect();
        Ok(Some(crate::PresignedDownload {
            url: req.uri().to_string(),
            headers,
            expires_in_secs: ttl.as_secs(),
        }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    // ---- container-check diagnosability (stub Azure endpoint) ----

    /// Azurite's PUBLISHED development key (not a secret); the stub never checks it.
    const STUB_CONN: &str = "DefaultEndpointsProtocol=http;AccountName=devstoreaccount1;\
        AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;";

    /// Minimal HTTP stub: answers every request via `respond(method, nth_put)`
    /// with `(status line, body)` and records the request lines it saw.
    async fn stub_azure(
        respond: impl Fn(&str, usize) -> (&'static str, String) + Send + Sync + 'static,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            let puts = std::sync::atomic::AtomicUsize::new(0);
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = head.lines().next().unwrap_or("").to_string();
                let method = line.split(' ').next().unwrap_or("").to_string();
                let nth = if method == "PUT" {
                    puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                } else {
                    0
                };
                seen2.lock().unwrap().push(line);
                let (status, body) = respond(&method, nth);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        (
            format!("{STUB_CONN}BlobEndpoint=http://127.0.0.1:{port}/devstoreaccount1;"),
            seen,
        )
    }

    fn azure_error_xml(code: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>stub {code}</Message></Error>"
        )
    }

    /// A disabled account must be reported as such, and must not trigger a
    /// container create (which then failed with an unrelated 411).
    #[tokio::test]
    async fn disabled_account_is_reported_not_masked_by_a_create_attempt() {
        let (conn, seen) = stub_azure(|method, _| match method {
            "PUT" => (
                "411 Length Required",
                azure_error_xml("MissingContentLengthHeader"),
            ),
            _ => ("403 Forbidden", azure_error_xml("AccountIsDisabled")),
        })
        .await;
        let err = match AzureBackend::with_connection_string("c", conn).await {
            Ok(_) => panic!("a disabled account must fail"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("AccountIsDisabled") && err.contains("403"),
            "cause missing from: {err}"
        );
        assert!(
            !seen.lock().unwrap().iter().any(|l| l.starts_with("PUT")),
            "must not attempt to create the container: {:?}",
            seen.lock().unwrap()
        );
    }

    /// A wrong account key (403 on the first call) stays a typed `PermissionDenied`
    /// naming Azure, so the server words it for Azure and not for S3.
    #[tokio::test]
    async fn a_wrong_account_key_is_a_typed_azure_refusal() {
        let (conn, _) =
            stub_azure(|_, _| ("403 Forbidden", azure_error_xml("AuthenticationFailed"))).await;
        let err = match AzureBackend::with_connection_string("c", conn).await {
            Ok(_) => panic!("a refused key must fail"),
            Err(e) => e,
        };
        let typed = err.chain().find_map(|c| c.downcast_ref::<StorageError>());
        assert!(
            matches!(typed, Some(StorageError::PermissionDenied(m)) if m.starts_with("Azure:")),
            "{err:#}"
        );
    }

    /// BUG-043: a genuinely missing container is reported as missing and is
    /// never created.
    #[tokio::test]
    async fn missing_container_is_reported_not_created() {
        let (conn, seen) =
            stub_azure(|_, _| ("404 Not Found", azure_error_xml("ContainerNotFound"))).await;
        let err = match AzureBackend::with_connection_string("c", conn).await {
            Ok(_) => panic!("a missing container must fail"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("does not exist"), "{err}");
        assert!(
            !seen.lock().unwrap().iter().any(|l| l.starts_with("PUT")),
            "must not attempt to create the container: {:?}",
            seen.lock().unwrap()
        );
    }

    /// A write-once PUT to an existing blob: 412, or 409 BlobAlreadyExists, is
    /// "already there"; any other 409 (ContainerBeingDeleted) is a real error.
    #[tokio::test]
    async fn write_once_already_exists_is_only_412_or_blob_already_exists() {
        for (status, code, already_there) in [
            ("412 Precondition Failed", "ConditionNotMet", true),
            ("409 Conflict", "BlobAlreadyExists", true),
            ("409 Conflict", "ContainerBeingDeleted", false),
            ("412 Precondition Failed", "SomethingElse", false),
        ] {
            let (conn, _) = stub_azure(move |method, nth| match (method, nth) {
                ("PUT", _) => (status, azure_error_xml(code)),
                _ => (
                    "200 OK",
                    "<?xml version=\"1.0\"?><EnumerationResults ContainerName=\"c\"><Prefix/><Marker/><MaxResults>1</MaxResults><Delimiter>/</Delimiter><Blobs/><NextMarker/></EnumerationResults>"
                        .to_string(),
                ),
            })
            .await;
            let backend = AzureBackend::with_connection_string("c", conn)
                .await
                .unwrap_or_else(|e| panic!("{status} {code}: {e:#}"));
            let got = crate::StorageBackend::put_new(&backend, "chunks/ab/cd", b"x").await;
            match (got, already_there) {
                (Ok(crate::PutOutcome::AlreadyThere), true) | (Err(_), false) => {}
                (got, _) => panic!("{status} {code}: unexpected {got:?}"),
            }
        }
    }

    /// #138: like `stub_azure`, but records each whole request head (lower
    /// case) so a test can check the write-once header was sent. PUTs answer
    /// `put_status`; everything else answers an empty listing.
    async fn stub_azure_heads(
        put_status: &'static str,
        put_body: String,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let heads2 = heads.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let is_put = head.starts_with("put ");
                heads2.lock().unwrap().push(head);
                let (status, body) = if is_put {
                    (put_status, put_body.clone())
                } else {
                    (
                        "200 OK",
                        "<?xml version=\"1.0\"?><EnumerationResults ContainerName=\"c\"><Prefix/><Marker/><MaxResults>1</MaxResults><Delimiter>/</Delimiter><Blobs/><NextMarker/></EnumerationResults>"
                            .to_string(),
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        (
            format!("{STUB_CONN}BlobEndpoint=http://127.0.0.1:{port}/devstoreaccount1;"),
            heads,
        )
    }

    /// #138: `put_new` must send the write-once condition on Put Blob; the
    /// stub answering 409 BlobAlreadyExists alone does not prove it was asked.
    #[tokio::test]
    async fn put_new_sends_if_none_match_on_put_blob() {
        let (conn, heads) = stub_azure_heads("201 Created", String::new()).await;
        let backend = AzureBackend::with_connection_string("c", conn)
            .await
            .unwrap();
        let got = crate::StorageBackend::put_new(&backend, "chunks/ab/cd", b"x").await;
        assert_eq!(got.unwrap(), crate::PutOutcome::Stored);
        let heads = heads.lock().unwrap();
        assert!(
            heads
                .iter()
                .any(|h| h.starts_with("put ") && h.contains("\r\nif-none-match: *\r\n")),
            "Put Blob must carry if-none-match: *. Heads: {heads:?}"
        );
    }

    /// #138: a plain `put` (mutable keys) must not be conditional.
    #[tokio::test]
    async fn plain_put_sends_no_if_none_match() {
        let (conn, heads) = stub_azure_heads("201 Created", String::new()).await;
        let backend = AzureBackend::with_connection_string("c", conn)
            .await
            .unwrap();
        crate::StorageBackend::put(&backend, "refs/heads/main", b"x")
            .await
            .unwrap();
        let heads = heads.lock().unwrap();
        assert!(heads.iter().any(|h| h.starts_with("put ")), "{heads:?}");
        assert!(
            heads.iter().all(|h| !h.contains("if-none-match")),
            "a mutable put must not be conditional. Heads: {heads:?}"
        );
    }

    /// #138: a SAS signs no request headers, so the presigned PUT is
    /// write-once only if `required_headers` hands the client the condition.
    #[tokio::test]
    async fn presign_put_hands_back_if_none_match() {
        let (conn, _) = stub_azure_heads("201 Created", String::new()).await;
        let backend = AzureBackend::with_connection_string("c", conn)
            .await
            .unwrap();
        let put = crate::StorageBackend::presign_put(
            &backend,
            "chunks/ab/cd",
            1,
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .expect("Azure presigns with an account key");
        assert!(
            put.required_headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "*"),
            "{:?}",
            put.required_headers
        );
    }

    #[test]
    fn test_validate_key_empty() {
        assert!(AzureBackend::validate_key("").is_err());
    }

    #[test]
    fn test_validate_key_valid() {
        assert!(AzureBackend::validate_key("objects/abc123").is_ok());
    }

    #[test]
    fn test_validate_key_with_special_chars() {
        assert!(AzureBackend::validate_key("objects/ab-c_1.2").is_ok());
    }

    #[test]
    fn test_normalize_prefix_empty() {
        assert_eq!(normalize_prefix(""), "");
    }

    #[test]
    fn test_normalize_prefix_no_slash() {
        assert_eq!(normalize_prefix("repo"), "repo/");
    }

    #[test]
    fn test_normalize_prefix_already_slashed() {
        assert_eq!(normalize_prefix("repo/"), "repo/");
    }

    #[test]
    fn test_normalize_prefix_idempotent() {
        let once = normalize_prefix("repo");
        assert_eq!(normalize_prefix(&once), once);
    }

    // The prefix helpers are exercised through the free functions: building an
    // `Operator` here would panic OpenDAL's executor LazyLock (no tokio runtime
    // in a plain #[test]) and poison it for every other test in the binary —
    // which is exactly what happened on the first run of this rewrite.

    #[test]
    fn test_full_key_empty_prefix_is_passthrough() {
        assert_eq!(full_key_with("", "chunks/abc"), "chunks/abc");
    }

    #[test]
    fn test_full_key_with_prefix_prepends() {
        assert_eq!(
            full_key_with(&normalize_prefix("repo"), "chunks/abc"),
            "repo/chunks/abc"
        );
    }

    #[test]
    fn test_full_key_handles_already_slashed_prefix() {
        assert_eq!(
            full_key_with(&normalize_prefix("repo/"), "chunks/abc"),
            "repo/chunks/abc"
        );
    }

    #[test]
    fn test_strip_prefix_returns_logical_key() {
        assert_eq!(
            strip_prefix_with(&normalize_prefix("repo"), "repo/chunks/abc"),
            "chunks/abc"
        );
    }

    #[test]
    fn test_strip_prefix_no_match_returns_input() {
        assert_eq!(
            strip_prefix_with(&normalize_prefix("repo"), "other/chunks/abc"),
            "other/chunks/abc"
        );
    }

    #[test]
    fn test_strip_prefix_empty_prefix_is_passthrough() {
        assert_eq!(strip_prefix_with("", "chunks/abc"), "chunks/abc");
    }

    #[test]
    fn test_full_key_strip_prefix_roundtrip() {
        let prefix = normalize_prefix("repo");
        let logical = "chunks/deadbeef";
        assert_eq!(
            strip_prefix_with(&prefix, &full_key_with(&prefix, logical)),
            logical
        );
    }

    #[tokio::test]
    async fn test_empty_account_name_fails() {
        assert!(AzureBackend::with_account_key("", "c", "k").await.is_err());
    }

    #[tokio::test]
    async fn test_empty_container_name_fails() {
        assert!(AzureBackend::with_account_key("a", "", "k").await.is_err());
    }

    #[tokio::test]
    async fn test_empty_sas_token_fails() {
        assert!(AzureBackend::with_sas_token("a", "c", "").await.is_err());
    }

    #[tokio::test]
    async fn test_empty_account_key_fails() {
        assert!(AzureBackend::with_account_key("a", "c", "").await.is_err());
    }

    #[tokio::test]
    async fn test_empty_connection_string_fails() {
        assert!(AzureBackend::with_connection_string("c", "").await.is_err());
    }

    #[test]
    fn test_chunk_size_constant() {
        assert_eq!(CHUNK_SIZE, 4 * 1024 * 1024);
    }

    #[test]
    fn test_azure_block_size_constant() {
        assert_eq!(AZURE_BLOCK_SIZE, 4 * 1024 * 1024);
    }

    #[test]
    fn test_chunk_size_alignment() {
        assert_eq!(CHUNK_SIZE % AZURE_BLOCK_SIZE, 0);
    }

    #[test]
    fn conn_field_extracts_named_fields() {
        let conn = "DefaultEndpointsProtocol=http;AccountName=acct;AccountKey=KEY==;\
                    BlobEndpoint=http://127.0.0.1:10000/acct;";
        assert_eq!(conn_field(conn, "AccountName").as_deref(), Some("acct"));
        assert_eq!(conn_field(conn, "AccountKey").as_deref(), Some("KEY=="));
        assert_eq!(
            conn_field(conn, "BlobEndpoint").as_deref(),
            Some("http://127.0.0.1:10000/acct")
        );
        assert_eq!(conn_field(conn, "Missing"), None);
    }

    /// Not-found classification is load-bearing: `exists()` and the dedup
    /// paths branch on it, and it used to come from substring-matching the
    /// SDK's message.
    #[test]
    fn map_error_classifies_not_found_and_permission_denied() {
        let nf = opendal::Error::new(opendal::ErrorKind::NotFound, "blob missing");
        assert!(matches!(map_error(&nf, "get k"), StorageError::NotFound(_)));

        let pd = opendal::Error::new(opendal::ErrorKind::PermissionDenied, "nope");
        assert!(matches!(
            map_error(&pd, "get k"),
            StorageError::PermissionDenied(_)
        ));

        let other = opendal::Error::new(opendal::ErrorKind::Unexpected, "boom");
        assert!(matches!(
            map_error(&other, "get k"),
            StorageError::Backend(_)
        ));
    }

    /// The 10s OpenDAL default failed a 2 GB Azure push on a WAN link
    /// (campaign 20260804-azgcs). Absent/garbage input must land on the
    /// generous default, not on something that reintroduces that failure.
    #[test]
    fn io_timeout_defaults_are_generous_enough_for_a_wan() {
        assert_eq!(super::parse_io_timeout_secs(None), 120);
        assert_eq!(
            super::parse_io_timeout_secs(Some("not-a-number".into())),
            120
        );
        assert!(
            super::parse_io_timeout_secs(None) > 10,
            "default must exceed the OpenDAL default that caused the failure"
        );
    }

    /// 0 means "deadline already passed" to OpenDAL, so honouring it would
    /// fail every transfer instantly. It must fall back, not be obeyed.
    #[test]
    fn io_timeout_rejects_zero_and_honours_valid_overrides() {
        assert_eq!(super::parse_io_timeout_secs(Some("0".into())), 120);
        assert_eq!(super::parse_io_timeout_secs(Some("45".into())), 45);
        assert_eq!(super::parse_io_timeout_secs(Some("  300  ".into())), 300);
    }
}

#[cfg(test)]
mod azure_block_mpu_tests {
    use super::{append_query, block_id_for_part, block_size_azure};

    /// Azure's contract: every block id in one blob must be the same length and
    /// a valid base64 string. These ids are digits only, which satisfies both
    /// and additionally needs no URL-encoding -- the property that let this
    /// crate avoid a base64 and a urlencoding dependency.
    #[test]
    fn block_ids_are_equal_length_valid_base64_and_url_safe() {
        let ids: Vec<String> = [1, 2, 99, 12_345, 50_000]
            .iter()
            .map(|n| block_id_for_part(*n))
            .collect();
        let len = ids[0].len();
        for id in &ids {
            assert_eq!(id.len(), len, "Azure rejects mixed-length block ids: {id}");
            assert_eq!(id.len() % 4, 0, "base64 length must be a multiple of 4");
            assert!(
                id.chars().all(|c| c.is_ascii_digit()),
                "id must stay URL-safe: {id}"
            );
        }
    }

    /// Ids must be distinct per part and ordered, because the commit list is
    /// built from part numbers and defines the blob's byte order.
    #[test]
    fn block_ids_are_distinct_and_ordered() {
        let a = block_id_for_part(1);
        let b = block_id_for_part(2);
        let c = block_id_for_part(10);
        assert_ne!(a, b);
        assert!(a < b && b < c, "lexical order must match numeric order");
    }

    /// Retry safety: the id depends only on the part number, so re-uploading a
    /// part overwrites the same staged block instead of adding a duplicate that
    /// would appear twice in the committed blob.
    #[test]
    fn a_part_always_gets_the_same_id() {
        assert_eq!(block_id_for_part(7), block_id_for_part(7));
    }

    /// A SAS carries its own query string, so the separator has to adapt. Doing
    /// this wrong produces a URL with two `?` that Azure rejects with a signature
    /// error -- which reads like a credentials problem, not a string-building one.
    #[test]
    fn query_is_appended_with_the_right_separator() {
        assert_eq!(
            append_query("https://x/blob?sv=2021&sig=abc", "comp=block"),
            "https://x/blob?sv=2021&sig=abc&comp=block"
        );
        assert_eq!(
            append_query("https://x/blob", "comp=block"),
            "https://x/blob?comp=block"
        );
    }

    /// Azure's ceiling is 50,000 blocks; a payload must never need more.
    #[test]
    fn block_size_keeps_the_count_under_azures_limit() {
        for total in [
            1u64,
            64 * 1024 * 1024,
            10 * 1024 * 1024 * 1024,
            4 * 1024u64.pow(4),
        ] {
            let bs = block_size_azure(total);
            assert!(bs > 0);
            assert!(
                bs <= 4000 * 1024 * 1024,
                "block {bs} over Azure's 4000 MiB maximum"
            );
            assert!(
                total.div_ceil(bs) <= 50_000,
                "total {total} needs more than 50,000 blocks at {bs}"
            );
        }
    }

    /// A 64 MiB pack is the payload this exists for: four 16 MiB blocks, the
    /// same shape the other backends use, so behaviour is comparable across them.
    #[test]
    fn a_64mib_pack_uses_four_16mib_blocks() {
        assert_eq!(block_size_azure(64 * 1024 * 1024), 16 * 1024 * 1024);
    }
}
