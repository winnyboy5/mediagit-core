// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use futures::stream::StreamExt;
use std::path::Path as StdPath;
use std::sync::Arc;
use takewhale_compression::SmartCompressor;
// Test modules below reach `compress` through this, via `use super::*`.
#[cfg(test)]
use takewhale_compression::Compressor;
use takewhale_metrics::types::OperationType as MetricOp;
use takewhale_protocol::{
    RefInfo, RefUpdateRequest, RefUpdateResponse, RefUpdateResult, RefsResponse, WantRequest,
    WantResponse,
};
use takewhale_security::auth::{AuthUser, GrantLevel, GrantsStore};
use takewhale_storage::{
    AzureBackend, GcsBackend, GcsConfig, LocalBackend, MinIOBackend, StorageBackend,
};
use takewhale_versioning::{
    Commit, FileMode, LcaFinder, ObjectDatabase, ObjectType, Oid, Ref, RefDatabase, Reflog,
    ReflogEntry, StreamingPackWriter, Tag, Tree, TreeEntry, resolve_revision,
};
use tokio::io::duplex;
use tokio_util::io::ReaderStream;

use crate::state::{AppState, PackLoc};

pub(crate) mod admin;
pub(crate) mod browse;
pub(crate) mod chunks;
pub(crate) mod escrow;
pub(crate) mod locks;
pub(crate) mod packed_read;
pub(crate) mod repo;
pub(crate) mod repos_admin;
pub(crate) mod transfer;

pub use admin::*;
pub use browse::*;
pub use chunks::*;
pub use escrow::*;
pub use locks::*;
pub use repo::*;
pub use repos_admin::*;
pub use transfer::*;

/// Helper function to check if user has required permission.
///
/// Order of checks (H2):
/// 1. Auth disabled -> allow everything (unchanged pre-H2 behavior).
/// 2. No authenticated user -> reject.
/// 3. Admin role (flat `user:manage` permission, unique to `Role::Admin`)
///    always allowed, regardless of per-repo grants.
/// 4. `TAKEWHALE_GRANTS_ENFORCE=0`, or no grants recorded **for this repo**
///    ([`GrantsStore::repo_has_grants`]) -> fall back to the flat role check
///    exactly as before H2. AU-4: this was previously keyed on whether the
///    store held *any* grant, so configuring one repo silently switched every
///    other repo's authorization mode. Set `TAKEWHALE_GRANTS_ENFORCE=strict`
///    to enforce on every repo including ungranted ones.
/// 5. Otherwise, per-repo grant lookup: the user's grant level for `repo`
///    must be at or above the level implied by `required_permission`
///    (`read ⊂ write ⊂ admin`). A permission string that isn't
///    repo-scoped (e.g. `user:manage`) isn't covered by grants and falls
///    back to the flat check.
fn check_permission(
    auth_user: Option<&AuthUser>,
    required_permission: &str,
    auth_enabled: bool,
    grants: &GrantsStore,
    repo: &str,
) -> Result<(), StatusCode> {
    // If auth is disabled, allow all requests
    if !auth_enabled {
        return Ok(());
    }

    // If auth is enabled but no user found, reject
    let user = auth_user.ok_or(StatusCode::UNAUTHORIZED)?;

    // Admin role always allowed, regardless of per-repo grants.
    if user.permissions.contains(&"user:manage".to_string()) {
        return Ok(());
    }

    let flat_check = || {
        if user.permissions.contains(&required_permission.to_string()) {
            Ok(())
        } else {
            deny(&user.user_id, repo, required_permission);
            Err(StatusCode::FORBIDDEN)
        }
    };

    // AU-4: decide enforcement **per repo**, not globally.
    //
    // This asked `!grants.is_empty()` — whether the store held any grant at
    // all — so the first grant an operator recorded to onboard one tenant
    // flipped every *other* repository from flat-role to grant-based
    // authorization at the same instant, locking out every user who had no
    // explicit grant there. A routine onboarding step had server-wide blast
    // radius, and nothing in the API hinted at it.
    //
    // Scoped to the repo under access, the backward-compat intent still holds
    // — a repo with no grants recorded behaves exactly like the pre-H2 flat
    // check — but configuring one repo no longer reconfigures the rest.
    // `TAKEWHALE_GRANTS_ENFORCE`:
    //   "0"      — off everywhere; flat roles only (unchanged).
    //   "strict" — on for every repo, including those with no grants recorded,
    //              so an ungranted repo denies rather than falling back. This
    //              is the fail-closed posture the old global behaviour gave by
    //              accident; it is now something an operator opts into
    //              deliberately instead of triggering by recording a grant.
    //   otherwise — per-repo (default).
    let enforce = std::env::var("TAKEWHALE_GRANTS_ENFORCE");
    let grants_enforced = match enforce.as_deref() {
        Ok("0") => false,
        Ok("strict") => true,
        _ => grants.repo_has_grants(repo),
    };
    if !grants_enforced {
        return flat_check();
    }

    let required_level = match required_permission {
        "repo:read" => GrantLevel::Read,
        "repo:write" => GrantLevel::Write,
        "repo:admin" => GrantLevel::Admin,
        _ => return flat_check(),
    };

    match grants.get(&user.user_id, repo) {
        Some(level) if level >= required_level => Ok(()),
        _ => {
            // The grant-based denial is the other half of DC-8: both refusal
            // paths must emit the event, or the audit stream shows denials only
            // on ungranted repos and goes quiet on exactly the repos an
            // operator configured tenancy for.
            deny(&user.user_id, repo, required_permission);
            Err(StatusCode::FORBIDDEN)
        }
    }
}

/// DC-8: record an authorization denial as an audit *event*, not just a log line.
///
/// `takewhale-security`'s audit hooks for scanning (`log_invalid_request`,
/// `log_path_traversal_attempt`, `log_rate_limit_exceeded`) were wired through
/// `audit_middleware`, but the authn/authz ones appeared only in tests — so on a
/// multi-tenant server the single event a security team most needs, "who was
/// refused access to which repository", existed nowhere in the audit stream.
/// There was a `tracing::warn!` here, which is a developer breadcrumb, not a
/// structured record anyone can query.
///
/// The client IP is not threaded in: `check_permission` has ~40 call sites and
/// no request context, and plumbing `ConnectInfo` through all of them to
/// enrich one field is a change out of proportion to it (that extractor has
/// also already caused one 500 in this codebase). The middleware already
/// records the IP for the same request, so the two correlate on timestamp.
fn deny(user_id: &str, repo: &str, required_permission: &str) {
    tracing::warn!("User {} lacks permission: {}", user_id, required_permission);
    takewhale_security::audit::log_access_denied(
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        Some(user_id.to_string()),
        repo.to_string(),
        required_permission,
    );
}

/// Per-handler entry: returns the cached storage backend for this repo,
/// constructing it on first use. Constructing a backend (especially Azure/S3)
/// is expensive — TLS handshake plus a bucket/container existence RTT — so we
/// build it once per repo per server lifetime and reuse the `Arc` from then on.
pub async fn get_or_init_storage(
    state: &AppState,
    repo_path: &StdPath,
) -> Result<Arc<dyn StorageBackend>, StatusCode> {
    get_or_init_storage_explained(state, repo_path)
        .await
        .map_err(|(status, _)| status)
}

/// [`get_or_init_storage`], keeping the plain cause the backend gave when it
/// refused to open. The startup probe prints it; no extra cloud call is made.
pub async fn get_or_init_storage_explained(
    state: &AppState,
    repo_path: &StdPath,
) -> Result<Arc<dyn StorageBackend>, (StatusCode, Option<String>)> {
    let key = repo_path.to_path_buf();

    // Fast path: cached backend.
    if let Some(backend) = state.storage_backends.read().await.get(&key).cloned() {
        return Ok(backend);
    }

    // Slow path: take the write lock, double-check, build, insert.
    let mut map = state.storage_backends.write().await;
    if let Some(backend) = map.get(&key).cloned() {
        return Ok(backend);
    }
    let backend = build_storage_backend(repo_path).await.map_err(|f| {
        // 404 here would read as "repo not created yet" to clients (push
        // auto-create, clone "not found"); only the probe may use it.
        if f.status == StatusCode::NOT_FOUND {
            tracing::error!(
                "Storage bucket for {} does not exist; create it, then retry",
                repo_path.display()
            );
            (StatusCode::SERVICE_UNAVAILABLE, f.cause)
        } else {
            (f.status, f.cause)
        }
    })?;
    map.insert(key, Arc::clone(&backend));

    // AU-5: this is the first time in this process that we have resolved the
    // repo's durable identity, so it is the moment to discard grants that
    // belonged to a *previous* repo of the same name. Deleting a repo and
    // recreating one with the same name used to hand the newcomer every grant
    // the old one had; a recreated repo gets a fresh id, so those bindings no
    // longer match and are dropped here.
    //
    // Done on storage init rather than inside `check_permission` because the
    // repo's identity is not known at authorization time — `check_permission`
    // runs before the repo path is even resolved — and reading config.toml on
    // every authorization would put file I/O on the chunk-transfer hot path.
    if let Ok(config) = takewhale_config::Config::load(repo_path).await
        && let Ok(repo_id) = resolve_repo_id(repo_path, &config)
        && let Some(name) = repo_path.file_name().and_then(|n| n.to_str())
    {
        let pruned = state.grants.prune_stale_bindings(name, &repo_id).await;
        if pruned > 0 {
            tracing::warn!(
                repo = %name,
                repo_id = %repo_id,
                pruned,
                "discarded grant(s) bound to a previous repo of the same name"
            );
        }
    }

    Ok(backend)
}

/// Per-handler entry: returns a clone of the cached ObjectDatabase for this repo.
/// All clones share the same Arc<delta_written_pairs> DeltaGraph, which is required
/// for the TOCTOU circular-delta-chain prevention guard to function correctly.
/// Without sharing, each concurrent handler has its own graph and the guard
/// is ineffective against parallel writers within the same pack upload.
async fn get_or_init_odb(
    state: &AppState,
    repo_path: &StdPath,
) -> Result<ObjectDatabase, StatusCode> {
    let key = repo_path.to_path_buf();

    // Fast path: cached ODB template — clone shares all Arc fields.
    if let Some(odb) = state.odb_cache.read().await.get(&key).cloned() {
        // A cached database whose key state no longer matches the repository
        // is the one thing this cache cannot be allowed to serve: too early
        // and it writes plaintext into an encrypted repo, too late and it
        // cannot read what is already there. Rebuilding is not the answer —
        // that hands out a fresh `DeltaGraph` while in-flight handlers hold
        // the old one, which is how `A11-delta-chain-depth maxDepth=11` and
        // an unpushable repo happened once already. So: fail loudly.
        //
        // `has_escrowed_key` is one `exists()` and only runs on a server with
        // encryption configured at all, which is not the default.
        if state.encryption_master.is_some()
            && crate::encryption::has_escrowed_key(repo_path) != odb.is_at_rest_encrypted()
        {
            tracing::error!(
                repo = %repo_path.display(),
                cached_encrypted = odb.is_at_rest_encrypted(),
                "Cached ODB disagrees with the repository's escrowed key; refusing to serve it"
            );
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        return Ok(odb);
    }

    // Slow path: build storage + ODB, double-checked.
    let mut map = state.odb_cache.write().await;
    if let Some(odb) = map.get(&key).cloned() {
        return Ok(odb);
    }
    let at_rest = repo_at_rest_key(state, repo_path)?;
    let storage = get_or_init_storage(state, repo_path).await?;
    let odb = ObjectDatabase::with_smart_compression(storage, 1000).with_at_rest_key(at_rest);
    map.insert(key, odb.clone());
    Ok(odb)
}

/// This repository's at-rest key, or `None` when there is nothing to unwrap.
///
/// `None` on every server that has not switched encryption on, which is the
/// default — the whole call is one `Option::is_some` in that case.
///
/// The server cannot use the process-global key (`takewhale_compression::process_key`)
/// the CLI uses: it is a `OnceLock` bound to a single repo root, and this
/// process serves many repositories.
pub(crate) fn repo_at_rest_key(
    state: &AppState,
    repo_path: &StdPath,
) -> Result<Option<takewhale_compression::EncryptionKey>, StatusCode> {
    let Some(master) = state.encryption_master.as_ref() else {
        return Ok(None);
    };
    crate::encryption::load_repo_key(repo_path, master).map_err(|e| {
        tracing::error!(
            repo = %repo_path.display(),
            error = %e,
            "Failed to unwrap this repository's escrowed key"
        );
        StatusCode::INTERNAL_SERVER_ERROR
    })
}

/// A `SmartCompressor` that can read this repository's objects.
///
/// Every server-side verification path needs one of these rather than a bare
/// `SmartCompressor::new()`. A bare one on an encrypted repo does not error —
/// it fails to decrypt, reports `EntryVerification::Corrupt`, and quarantines
/// a perfectly good pack. That is the ODB-bypass bug class, which has now
/// recurred seven times here, and this is its most destructive shape.
pub(crate) fn repo_compressor(
    state: &AppState,
    repo_path: &StdPath,
) -> Result<SmartCompressor, StatusCode> {
    Ok(match repo_at_rest_key(state, repo_path)? {
        Some(key) => SmartCompressor::new().with_key(key),
        None => SmartCompressor::new(),
    })
}

/// Determine the effective repo namespace (layout v2) for a served repo:
/// env override wins, then the value persisted in the repo's config.toml,
/// then a sanitized basename of the repo path as a last-resort fallback for
/// repos whose config predates `repo_namespace`. Mirrors the CLI's
/// `resolve_repo_namespace` in `takewhale-cli/src/repo.rs`.
fn resolve_repo_namespace(repo_path: &StdPath, config: &takewhale_config::Config) -> String {
    if let Ok(ns) = std::env::var("TAKEWHALE_REPO_NAMESPACE")
        && !ns.trim().is_empty()
    {
        return takewhale_storage::sanitize_namespace(&ns);
    }
    if let Some(ns) = &config.repo_namespace
        && !ns.trim().is_empty()
    {
        return takewhale_storage::sanitize_namespace(ns);
    }
    let basename = repo_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_string());
    takewhale_storage::sanitize_namespace(&basename)
}

/// Resolve this served repository's identity (namespace-collision guard,
/// M2). Mirrors the CLI's `resolve_repo_id` in `takewhale-cli/src/repo.rs`:
/// returns `config.repo_id` if present, otherwise generates one and writes
/// it back to the repo's `config.toml` immediately so it's stable across
/// subsequent requests instead of being regenerated (and thus mismatching
/// the marker) on every call.
fn resolve_repo_id(
    repo_path: &StdPath,
    config: &takewhale_config::Config,
) -> Result<String, StatusCode> {
    if let Some(id) = &config.repo_id
        && !id.trim().is_empty()
    {
        return Ok(id.clone());
    }
    let id = takewhale_storage::generate_repo_id();
    let mut updated = config.clone();
    updated.repo_id = Some(id.clone());
    updated.save(repo_path).map_err(|e| {
        tracing::error!(
            "Failed to persist newly generated repo_id to config.toml: {}",
            e
        );
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(id)
}

/// A 400/409 answer that says why: `{"code": "...", "message": "..."}`.
/// `message` is plain text a person can read; `code` is stable for apps. A bare
/// `StatusCode` converts into one with no body, so handlers can mix both.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }
    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }
}

impl From<StatusCode> for ApiError {
    fn from(status: StatusCode) -> Self {
        Self::new(status, "", "")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.code.is_empty() {
            return self.status.into_response();
        }
        (
            self.status,
            Json(serde_json::json!({ "code": self.code, "message": self.message })),
        )
            .into_response()
    }
}

/// 503 for a TRANSIENT storage failure, with `Retry-After` so a client may retry
/// (`Retry::Safe`). A 503 without it is final; the missing-bucket 503 stays bare.
pub(crate) fn unavailable_retry_later(msg: impl Into<String>) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(axum::http::header::RETRY_AFTER, "5")],
        msg.into(),
    )
        .into_response()
}

/// Why a storage backend could not be built: the status a request gets, and a
/// plain sentence for the setup probe when the cause is known.
pub(crate) struct BuildFailure {
    pub status: StatusCode,
    pub cause: Option<String>,
}

impl From<StatusCode> for BuildFailure {
    fn from(status: StatusCode) -> Self {
        Self {
            status,
            cause: None,
        }
    }
}

/// A missing bucket or container is 404 (the probe turns it into plain words);
/// every other backend init failure stays a 500, with its cause named.
fn init_status(e: &anyhow::Error) -> BuildFailure {
    match e.downcast_ref::<takewhale_storage::StorageError>() {
        Some(takewhale_storage::StorageError::BucketNotFound(_)) => BuildFailure {
            status: StatusCode::NOT_FOUND,
            cause: Some(storage_cause(e)),
        },
        _ => BuildFailure {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            cause: Some(storage_cause(e)),
        },
    }
}

/// One plain sentence for why a storage call failed. Keeps DNS, refused,
/// timeout and refused-credentials apart; never includes keys or URLs.
pub(crate) fn storage_cause(e: &anyhow::Error) -> String {
    if let Some(who) =
        e.chain().find_map(
            |c| match c.downcast_ref::<takewhale_storage::StorageError>() {
                Some(takewhale_storage::StorageError::PermissionDenied(m)) => Some(m),
                _ => None,
            },
        )
    {
        // Name the setting that belongs to the backend that refused.
        return if who.starts_with("GCS") {
            "Google Cloud refused the service-account key file. Check that it is the right key for this project and test again."
        } else if who.starts_with("Azure") {
            "Azure refused the account key or connection string. Check it and test again."
        } else {
            "The storage server refused the access key or secret key. Check both and test again."
        }
        .into();
    }
    if let Some(plain) =
        e.chain().find_map(
            |c| match c.downcast_ref::<takewhale_storage::StorageError>() {
                Some(takewhale_storage::StorageError::UserFacing(s)) => Some(s),
                _ => None,
            },
        )
    {
        return plain.clone();
    }
    if let Some(b) =
        e.chain().find_map(
            |c| match c.downcast_ref::<takewhale_storage::StorageError>() {
                Some(takewhale_storage::StorageError::BucketNotFound(b)) => Some(b),
                _ => None,
            },
        )
    {
        return format!("The bucket '{b}' does not exist. Create it first, then test again.");
    }
    // Typed OS errors first, then the message text. Only the Display chain is
    // read: Debug output of an SDK error can hold response headers.
    let io_kind = e
        .chain()
        .find_map(|c| c.downcast_ref::<std::io::Error>())
        .map(|io| io.kind());
    let text = format!("{e:#}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if io_kind == Some(std::io::ErrorKind::TimedOut) || has(&["timed out", "timeout", "deadline"]) {
        "The storage server did not answer in time. Check the endpoint address and your network."
    } else if has(&[
        "dns error",
        "failed to lookup",
        "name or service not known",
        "no such host",
        "nodename nor servname",
        "no address associated",
        "temporary failure in name resolution",
    ]) {
        "The storage address could not be found. Check the endpoint for typos."
    } else if io_kind == Some(std::io::ErrorKind::ConnectionRefused)
        || has(&["connection refused", "actively refused", "connection reset"])
    {
        "Nothing is listening at the storage address. Check the endpoint and port, and that the storage server is running."
    } else if has(&[
        "invalidaccesskeyid",
        "signaturedoesnotmatch",
        "accessdenied",
        "status: 403",
        "statuscode(403)",
        "403 forbidden",
        "forbidden",
        "unauthorized",
    ]) {
        "The storage server refused the access key or secret key. Check both and test again."
    } else if has(&[
        "dispatch failure",
        "error sending request",
        "error trying to connect",
        "connect error",
        "tcp connect",
    ]) {
        "Cannot reach the storage server. Check the endpoint address and your network."
    } else {
        "The storage server gave an error. See the server log for details."
    }
    .to_owned()
}

/// How long the setup probe waits to resolve the endpoint name.
const PROBE_DNS_SECS: u64 = 5;
/// How long the setup probe waits to open a TCP connection to the endpoint.
const PROBE_CONNECT_SECS: u64 = 3;

/// `Uri::host` keeps the brackets of an IPv6 literal; resolvers want it bare.
fn unbracket(host: &str) -> &str {
    host.trim_start_matches('[').trim_end_matches(']')
}

/// Resolve, then open one TCP connection to the endpoint, so a typo, a dead
/// port and a firewalled host each get their own sentence in seconds instead of
/// after the SDK's retries. DNS and connect each have their own bound.
async fn preflight_endpoint(endpoint: &str) -> anyhow::Result<()> {
    const BAD: &str =
        "The storage endpoint is not a valid address. It should look like http://host:9000.";
    let Ok(uri) = endpoint.parse::<axum::http::Uri>() else {
        anyhow::bail!(BAD);
    };
    let port = uri.port_u16().or(match uri.scheme_str() {
        Some("https") => Some(443),
        Some("http") => Some(80),
        _ => None,
    });
    let (Some(host), Some(port)) = (uri.host(), port) else {
        anyhow::bail!(BAD);
    };
    let bare = unbracket(host);
    let at = format!("{host}:{port}");
    let cannot_find =
        || anyhow::anyhow!("Cannot find {at}. Check the endpoint for typos and your network.");
    let addrs: Vec<_> = match tokio::time::timeout(
        std::time::Duration::from_secs(PROBE_DNS_SECS),
        tokio::net::lookup_host((bare, port)),
    )
    .await
    {
        Ok(Ok(it)) => it.collect(),
        Ok(Err(_)) => return Err(cannot_find()),
        Err(_) => anyhow::bail!(
            "The name in {at} did not resolve within {PROBE_DNS_SECS} seconds. Check the endpoint and your network."
        ),
    };
    let Some(addr) = addrs.first() else {
        return Err(cannot_find());
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(PROBE_CONNECT_SECS),
        tokio::net::TcpStream::connect(addr),
    )
    .await
    {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => anyhow::bail!(
            "Nothing is listening at {at}. Check the port and that the storage server is running."
        ),
        Ok(Err(_)) => anyhow::bail!(
            "Cannot reach {at}. Check the endpoint for typos, your network and any firewall."
        ),
        Err(_) => anyhow::bail!(
            "{at} did not answer within {PROBE_CONNECT_SECS} seconds. Check the address and any firewall."
        ),
    }
}

/// Prove `storage` works: build the backend exactly as a served repo would, then
/// put, get and delete a tiny probe object. Backend init errors are logged by
/// `build_storage_backend`; this reports a short cause.
pub async fn probe_storage(storage: &takewhale_config::StorageConfig) -> anyhow::Result<()> {
    let nonce = uuid::Uuid::new_v4();
    let dir = std::env::temp_dir().join(format!("takewhale-probe-{nonce}"));
    // The config holds the secret. Make the folder owner-only before the file
    // exists (Unix), and delete it on every exit, including a dropped future.
    // Windows has no modes; the temp folder is already per-user there.
    struct RemoveOnDrop(std::path::PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = RemoveOnDrop(dir.clone());
    {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(false);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir)?;
    }
    async {
        let cfg = takewhale_config::Config {
            storage: storage.clone(),
            ..Default::default()
        };
        cfg.save(&dir)?;
        if let takewhale_config::StorageConfig::S3(s3) = storage
            && let Some(endpoint) = &s3.endpoint
        {
            preflight_endpoint(endpoint).await?;
        }
        // Stops before the layout marker: a test must not leave a `LAYOUT`
        // object in the user's bucket.
        let (backend, _) = build_namespaced(&dir, &|k| std::env::var(k).ok())
            .await
            .map_err(|f| {
                if f.status == StatusCode::UNPROCESSABLE_ENTITY {
                    anyhow::anyhow!(
                        "No S3 credentials. Set {S3_ACCESS_KEY_ENV} and {S3_SECRET_KEY_ENV} in the server's environment, or save them in the config."
                    )
                } else {
                    anyhow::anyhow!(f.cause.unwrap_or_else(|| format!(
                        "could not open the storage backend ({}); see the log",
                        f.status
                    )))
                }
            })?;
        let cause = |e: anyhow::Error| anyhow::anyhow!(storage_cause(&e));
        let (key, body) = (format!("takewhale-probe/{nonce}"), b"takewhale probe");
        backend.put(&key, body).await.map_err(cause)?;
        let got = backend.get(&key).await.map_err(cause)?;
        backend.delete(&key).await.map_err(cause)?;
        anyhow::ensure!(got == body, "probe object read back different bytes");
        Ok(())
    }
    .await
}

/// Marks the one plain sentence the server prints when it refuses to start. The
/// desktop app finds it in the server log and shows it as it is.
pub const START_FAILED_PREFIX: &str = "The server could not start";

/// The one plain sentence for a refused start: the backend and the cause the
/// storage layer already computed.
pub fn start_failure_sentence(
    storage: &takewhale_config::StorageConfig,
    cause: Option<&str>,
) -> String {
    let backend = match storage {
        takewhale_config::StorageConfig::S3(s) if s.endpoint.is_some() => "S3-compatible",
        takewhale_config::StorageConfig::S3(_) => "Amazon S3",
        takewhale_config::StorageConfig::Azure(_) => "Azure",
        takewhale_config::StorageConfig::GCS(_) => "Google Cloud",
        _ => "local",
    };
    let cause = cause.unwrap_or("The storage settings could not be opened. See the server log.");
    format!("{START_FAILED_PREFIX} ({backend}): {cause}")
}

/// Helper function to create storage backend based on repository configuration.
///
/// Layout v2: always wraps the backend in
/// [`takewhale_storage::NamespacedBackend`] — one of exactly two production
/// construction sites (the other is the CLI's `create_storage_backend`).
async fn build_storage_backend(
    repo_path: &StdPath,
) -> Result<Arc<dyn StorageBackend>, BuildFailure> {
    build_storage_backend_explained(repo_path, &|k| std::env::var(k).ok()).await
}

/// `build_storage_backend` with the environment injected (tests cannot set
/// process env: the workspace forbids `unsafe`).
async fn build_storage_backend_explained(
    repo_path: &StdPath,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Arc<dyn StorageBackend>, BuildFailure> {
    let (namespaced, repo_id) = build_namespaced(repo_path, env).await?;
    takewhale_storage::check_or_write_layout_marker(
        &namespaced,
        takewhale_config::CURRENT_LAYOUT_VERSION,
        &repo_id,
    )
    .await
    .map_err(|e| {
        tracing::error!("Layout version check failed: {}", e);
        BuildFailure {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            cause: Some(storage_cause(&e)),
        }
    })?;

    Ok(Arc::new(namespaced))
}

/// Everything up to the layout marker: the namespaced backend and the repo id.
/// The setup probe stops here, so a test leaves no `LAYOUT` object behind.
async fn build_namespaced(
    repo_path: &StdPath,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<(takewhale_storage::NamespacedBackend, String), BuildFailure> {
    // Load repository configuration
    let config = takewhale_config::Config::load(repo_path)
        .await
        .map_err(|e| {
            tracing::error!("Failed to load repository config: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let ns = resolve_repo_namespace(repo_path, &config);
    let repo_id = resolve_repo_id(repo_path, &config)?;

    // Create storage backend based on configuration
    let storage: Arc<dyn StorageBackend> = match &config.storage {
        takewhale_config::StorageConfig::FileSystem(fs_config) => {
            // Use configured base_path - it can be absolute or relative to repo
            let storage_path = if std::path::Path::new(&fs_config.base_path).is_absolute() {
                std::path::PathBuf::from(&fs_config.base_path)
            } else if fs_config.base_path == "./data" {
                // Default config value - use .takewhale instead
                repo_path.join(".takewhale")
            } else {
                repo_path.join(&fs_config.base_path)
            };
            tracing::debug!(
                "Using filesystem storage backend: {}",
                storage_path.display()
            );
            let storage = LocalBackend::new(&storage_path).await.map_err(|e| {
                tracing::error!("Failed to initialize filesystem backend: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
            Arc::new(storage)
        }
        takewhale_config::StorageConfig::S3(s3_config) => {
            if s3_config.endpoint.is_some() {
                build_minio_compatible_storage(s3_config, env).await?
            } else {
                build_aws_s3_storage(s3_config, env).await?
            }
        }
        takewhale_config::StorageConfig::Azure(azure_config) => {
            tracing::info!(
                "Using Azure storage backend: container={} prefix='{}'",
                azure_config.container,
                azure_config.prefix
            );

            // Use connection string if provided, otherwise use account key.
            // Both paths now thread the configured `prefix` through so that
            // multiple repos sharing one container don't collide on identical
            // OIDs. (Pre-fix, prefix was silently ignored on put/get/exists/
            // delete and only honoured on list_objects — see C-BUG-AZURE-PREFIX.)
            // Credential choice is the config enum's job now; this match is
            // total, so a new auth variant is a compile error here rather than
            // a runtime "requires either ..." 500.
            use takewhale_config::AzureAuth;
            let Some(auth) = &azure_config.auth else {
                tracing::error!(
                    "Azure backend config is missing its `auth` block (pre-v3 flat format?) - see CONFIGURATION.md for the replacement"
                );
                return Err(StatusCode::INTERNAL_SERVER_ERROR.into());
            };
            let storage = match auth {
                AzureAuth::ConnectionString { value } => {
                    AzureBackend::with_connection_string_and_prefix(
                        &azure_config.container,
                        value,
                        &azure_config.prefix,
                    )
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            "Failed to initialize Azure backend with connection string: {}",
                            e
                        );
                        init_status(&e)
                    })?
                }
                AzureAuth::AccountKey {
                    account_name,
                    account_key,
                } => AzureBackend::with_account_key_and_prefix(
                    account_name,
                    &azure_config.container,
                    account_key,
                    &azure_config.prefix,
                )
                .await
                .map_err(|e| {
                    tracing::error!("Failed to initialize Azure backend with account key: {}", e);
                    init_status(&e)
                })?,
                AzureAuth::Sas {
                    account_name,
                    token,
                } => AzureBackend::with_sas_token_and_prefix(
                    account_name,
                    &azure_config.container,
                    token,
                    &azure_config.prefix,
                )
                .await
                .map_err(|e| {
                    tracing::error!("Failed to initialize Azure backend with SAS token: {}", e);
                    init_status(&e)
                })?,
                AzureAuth::Emulator => AzureBackend::with_connection_string_and_prefix(
                    &azure_config.container,
                    takewhale_config::AZURITE_DEV_CONNECTION_STRING,
                    &azure_config.prefix,
                )
                .await
                .map_err(|e| {
                    tracing::error!("Failed to initialize Azure backend for emulator: {}", e);
                    init_status(&e)
                })?,
            };
            Arc::new(storage)
        }
        takewhale_config::StorageConfig::GCS(gcs_config) => {
            tracing::info!(
                "Using GCS storage backend: bucket={}, project={}, prefix='{}'",
                gcs_config.bucket,
                gcs_config.project_id,
                gcs_config.prefix
            );

            // Resolve credentials_path: absolute, ~-prefixed, or relative to repo dir.
            // None means fall back to ADC (GOOGLE_APPLICATION_CREDENTIALS or metadata server).
            let resolved_creds: Option<std::path::PathBuf> = gcs_config
                .credentials_path
                .as_deref()
                .map(|raw| expand_creds_path(raw, repo_path, home_from(|k| std::env::var_os(k))));

            // Thread the configured `prefix` through GcsConfig, same as the CLI
            // path (takewhale-cli/src/repo.rs) and the S3/Azure branches above —
            // pre-fix this was silently dropped and repo data landed at bucket
            // root (C-BUG-GCS-PREFIX).
            let gcs_backend_config = gcs_config_with_prefix(gcs_config);

            let storage = match resolved_creds {
                Some(path) => GcsBackend::with_config(gcs_backend_config, &path)
                    .await
                    .map_err(|e| {
                        tracing::error!("Failed to initialize GCS backend: {}", e);
                        init_status(&e)
                    })?,
                None => GcsBackend::with_default_credentials_and_config(gcs_backend_config)
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            "Failed to initialize GCS backend with default credentials: {}",
                            e
                        );
                        init_status(&e)
                    })?,
            };

            Arc::new(storage)
        }
        takewhale_config::StorageConfig::Multi(_) => {
            tracing::error!("Multi-backend storage is not yet implemented");
            return Err(StatusCode::INTERNAL_SERVER_ERROR.into());
        }
    };

    let namespaced = takewhale_storage::NamespacedBackend::new(storage, ns).map_err(|e| {
        tracing::error!("Failed to construct namespaced storage backend: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    Ok((namespaced, repo_id))
}

/// Build a `GcsConfig` with the repo's configured `prefix` applied.
///
/// Pulled out of `build_storage_backend`'s match arm so the prefix wiring is
/// unit-testable without a network round-trip (constructing a `GcsBackend`
/// requires real credentials/connectivity).
fn gcs_config_with_prefix(gcs_config: &takewhale_config::GCSStorage) -> GcsConfig {
    let mut config = GcsConfig::new(&gcs_config.project_id, &gcs_config.bucket);
    if !gcs_config.prefix.is_empty() {
        config.prefix = Some(gcs_config.prefix.clone());
    }
    config
}

/// Environment variables that supply S3 credentials; they win over the repo config.
pub const S3_ACCESS_KEY_ENV: &str = "TAKEWHALE_S3_ACCESS_KEY_ID";
pub const S3_SECRET_KEY_ENV: &str = "TAKEWHALE_S3_SECRET_ACCESS_KEY";

/// Resolved S3 credentials. `Debug` never shows the values.
pub struct S3Creds {
    pub access_key: String,
    pub secret_key: String,
    access_src: &'static str,
    secret_src: &'static str,
}

impl std::fmt::Debug for S3Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "S3Creds({})", self.log_line())
    }
}

impl S3Creds {
    /// Says where each credential came from, never what it is.
    pub fn log_line(&self) -> String {
        format!(
            "S3 access key id from {}, secret access key from {}",
            self.access_src, self.secret_src
        )
    }
}

/// The ONE place S3 credentials are resolved: environment first, then the
/// repo config. Every S3 backend (and the startup probe, which builds through
/// `build_storage_backend`) goes through here.
pub fn resolve_s3_credentials(
    s3: &takewhale_config::S3Storage,
    env: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<S3Creds> {
    let pick = |var: &str, file: &Option<String>| -> Option<(String, &'static str)> {
        env(var)
            .filter(|v| !v.is_empty())
            .map(|v| (v, "environment"))
            .or_else(|| {
                file.clone()
                    .filter(|v| !v.is_empty())
                    .map(|v| (v, "config file"))
            })
    };
    let id = pick(S3_ACCESS_KEY_ENV, &s3.access_key_id);
    let secret = pick(S3_SECRET_KEY_ENV, &s3.secret_access_key);
    match (id, secret) {
        (Some((access_key, access_src)), Some((secret_key, secret_src))) => Ok(S3Creds {
            access_key,
            secret_key,
            access_src,
            secret_src,
        }),
        (id, secret) => {
            let mut missing = Vec::new();
            if id.is_none() {
                missing.push(format!(
                    "access key id (set {S3_ACCESS_KEY_ENV} in the environment, or `access_key_id` in the repo config)"
                ));
            }
            if secret.is_none() {
                missing.push(format!(
                    "secret access key (set {S3_SECRET_KEY_ENV} in the environment, or `secret_access_key` in the repo config)"
                ));
            }
            anyhow::bail!("S3 credentials missing: {}", missing.join("; "))
        }
    }
}

/// Resolve from the process environment. Missing credentials are a 422 so the
/// probe can say so in plain words instead of "see the log".
fn s3_credentials_or_status(
    s3: &takewhale_config::S3Storage,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<S3Creds, StatusCode> {
    let creds = resolve_s3_credentials(s3, env).map_err(|e| {
        tracing::error!("{e}");
        StatusCode::UNPROCESSABLE_ENTITY
    })?;
    tracing::info!("{}", creds.log_line());
    Ok(creds)
}

/// MinIO / S3-compatible storage (MinIO, DigitalOcean Spaces, Cloudflare R2, etc.).
/// Used when the repo config has an explicit `endpoint` URL.
async fn build_minio_compatible_storage(
    s3_config: &takewhale_config::S3Storage,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Arc<dyn StorageBackend>, BuildFailure> {
    let endpoint = s3_config.endpoint.as_deref().unwrap_or_default();
    tracing::info!(
        "Using MinIO/S3-compatible backend: bucket={}, endpoint={}, prefix='{}'",
        s3_config.bucket,
        endpoint,
        s3_config.prefix
    );
    let creds = s3_credentials_or_status(s3_config, env)?;
    MinIOBackend::new_with_prefix(
        endpoint,
        &s3_config.bucket,
        &creds.access_key,
        &creds.secret_key,
        &s3_config.prefix,
    )
    .await
    .map(|b| Arc::new(b) as Arc<dyn StorageBackend>)
    .map_err(|e| {
        tracing::error!("Failed to initialize MinIO backend: {:#}", e);
        init_status(&e)
    })
}

/// Native AWS S3 storage.
/// Used when the repo config has no `endpoint` (i.e. real AWS, not an S3-compatible service).
/// Passes the correct region for SigV4 signing and uses virtual-hosted-style addressing.
async fn build_aws_s3_storage(
    s3_config: &takewhale_config::S3Storage,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Arc<dyn StorageBackend>, BuildFailure> {
    tracing::info!(
        "Using AWS S3 backend: bucket={}, region={}, prefix='{}'",
        s3_config.bucket,
        s3_config.region,
        s3_config.prefix
    );
    let creds = s3_credentials_or_status(s3_config, env)?;
    let aws_config = takewhale_storage::minio::MinIOConfig {
        endpoint: format!("https://s3.{}.amazonaws.com", s3_config.region),
        bucket: s3_config.bucket.clone(),
        access_key: creds.access_key,
        secret_key: creds.secret_key,
        prefix: s3_config.prefix.clone(),
        region: s3_config.region.clone(),
        path_style: false,
        ..takewhale_storage::minio::MinIOConfig::default()
    };
    MinIOBackend::with_config(aws_config)
        .await
        .map(|b| Arc::new(b) as Arc<dyn StorageBackend>)
        .map_err(|e| {
            tracing::error!("Failed to initialize AWS S3 backend: {:#}", e);
            init_status(&e)
        })
}

/// Iteratively collect an object and all reachable children (commits, trees,
/// blobs) using BFS. Objects already in `stop_at` are pruned — neither added
/// nor recursed into — which turns full-history packs into delta packs during
/// incremental fetch.
///
/// Uses `VecDeque`-based BFS instead of recursive `Box::pin` to avoid heap
/// allocations per traversal step in deep histories.
/// Why a want-side walk could not produce a complete closure.
///
/// Typed rather than `anyhow` so the handler can surface the actionable case
/// to the client without risking internal detail (paths, backend errors)
/// leaking into a response body.
#[derive(Debug)]
pub enum CollectError {
    /// A reachable object could not be read. The closure is incomplete, so no
    /// pack can honestly be produced.
    Unreadable(Oid),
    /// Anything else; surfaced to the client as a bare status.
    Other(anyhow::Error),
}

impl CollectError {
    /// Message safe to return to a client: names only the object id, which is
    /// a content hash of data the caller is already authorized to read.
    pub fn client_message(&self) -> String {
        match self {
            Self::Unreadable(oid) => format!(
                "repository is missing objects required to serve this request: {oid} \
                    is unreadable or absent. The server cannot produce a complete pack; \
                    run `takewhale fsck` on the server repository.",
            ),
            Self::Other(_) => "failed to collect objects".to_string(),
        }
    }
}

impl std::fmt::Display for CollectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(oid) => write!(f, "object {oid} unreadable during want-side walk"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

/// What the want-side walk found: every object to send, in walk order, plus
/// which of them are large blobs. The walk learns that from the probes it
/// makes anyway, so the pack handler does not probe each object again.
pub(crate) struct Collected {
    pub(crate) objects: Vec<Oid>,
    /// Blobs stored in chunks (a manifest): they travel separately, by the
    /// `X-Chunked-Objects` header.
    pub(crate) chunked: std::collections::HashSet<Oid>,
    /// Blobs stored as a `deltas/` difference whose meta records `:size:`
    /// (#154), found only when the walk skips large blobs (and never a want
    /// root, which is read whole); empty otherwise.
    pub(crate) sized_delta: std::collections::HashSet<Oid>,
}

async fn collect_objects_bfs(
    odb: &ObjectDatabase,
    roots: impl IntoIterator<Item = Oid>,
    stop_at: &std::collections::HashSet<Oid>,
    skip_large_except: Option<&std::collections::HashSet<Oid>>,
) -> Result<Collected, CollectError> {
    use futures::stream::StreamExt;

    let mut visited = std::collections::HashSet::new();
    let mut collected: Vec<Oid> = Vec::new();
    let mut chunked_set = std::collections::HashSet::new();
    let mut sized_delta_set = std::collections::HashSet::new();
    let mut frontier: Vec<Oid> = Vec::new();

    for oid in roots {
        if stop_at.contains(&oid) || !visited.insert(oid) {
            continue;
        }
        frontier.push(oid);
    }

    let parallelism: usize = std::env::var("TAKEWHALE_BFS_PARALLELISM")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(16);

    // Level-by-level parallel BFS: at each step we read every object in the
    // current frontier concurrently (capped by `parallelism`), then expand the
    // next frontier sequentially. The previous serial implementation made one
    // Azure GET per object — for a 3-object clone that was 18 s of real
    // round-trip stalls. With parallelism=16 a tree of 100 entries finishes
    // in ~7 batches instead of 100 sequential reads.
    while !frontier.is_empty() {
        let batch: Vec<Oid> = frontier.split_off(0);

        // Probe + read each oid concurrently. A chunked blob is caught by
        // the manifest probe and never read (it doesn't recurse).
        //
        // With `skip_large_except` (#154, the `large` filter) a large blob is
        // not read at all: `read_unless_large` answers `None` for a chunked
        // blob or a sized difference, and only then does `is_chunked` tell
        // the two apart, so an ordinary object costs no extra probe. The set
        // holds the client's want roots, which go in the pack whole anyway:
        // those are read whole here, as everything is without the filter, so
        // a damaged one is refused up front with its id rather than part-way
        // through the pack stream.
        let mut probe_stream = futures::stream::iter(batch.into_iter().map(|oid| async move {
            let skip_large = skip_large_except.is_some_and(|whole| !whole.contains(&oid));
            if skip_large {
                match odb.read_unless_large(&oid).await {
                    Ok(Some(data)) => (oid, Probed::Read(data)),
                    Ok(None) if odb.is_chunked(&oid).await.unwrap_or(false) => {
                        (oid, Probed::Chunked)
                    }
                    // A failed `is_chunked` lands here too. Harmless: only a
                    // non-root takes this path, and both labels leave it out.
                    Ok(None) => (oid, Probed::SizedDelta),
                    Err(_) => (oid, Probed::Unreadable),
                }
            } else if odb.is_chunked(&oid).await.unwrap_or(false) {
                (oid, Probed::Chunked)
            } else {
                match odb.read(&oid).await {
                    Ok(data) => (oid, Probed::Read(data)),
                    Err(_) => (oid, Probed::Unreadable),
                }
            }
        }))
        .buffer_unordered(parallelism);

        // Re-collect results so output order is deterministic-ish (stable
        // wrt the order they entered the frontier — for a clone we sort
        // before pack generation anyway, so out-of-order completion is fine).
        let mut batch_results: Vec<(Oid, Probed)> = Vec::new();
        while let Some(item) = probe_stream.next().await {
            batch_results.push(item);
        }

        for (oid, probed) in batch_results {
            let obj_data = match probed {
                Probed::Chunked => {
                    collected.push(oid);
                    chunked_set.insert(oid);
                    continue;
                }
                Probed::SizedDelta => {
                    collected.push(oid);
                    sized_delta_set.insert(oid);
                    continue;
                }
                Probed::Read(d) => d,
                Probed::Unreadable => {
                    // The client asked for this closure. Dropping an
                    // unreadable object here removed it from the pack *and*
                    // abandoned its entire subtree, then answered 200 — the
                    // client streams to the object count in the pack header,
                    // so a short pack is indistinguishable from a complete
                    // one. The damage surfaced much later as "Object <oid>
                    // not found: no loose object and no pack files", in a
                    // repository that had reported a successful clone.
                    //
                    // Leniency belongs on the *have* side (`walk_reachable`),
                    // where a client may legitimately name objects that do
                    // not exist. On the want side it manufactures corruption.
                    return Err(CollectError::Unreadable(oid));
                }
            };
            collected.push(oid);

            let obj_type = detect_object_type(&obj_data).unwrap_or(ObjectType::Blob);
            match obj_type {
                ObjectType::Commit => {
                    if let Ok(commit) = Commit::deserialize(&obj_data) {
                        if !stop_at.contains(&commit.tree) && visited.insert(commit.tree) {
                            frontier.push(commit.tree);
                        }
                        for parent in commit.parents {
                            if !stop_at.contains(&parent) && visited.insert(parent) {
                                frontier.push(parent);
                            }
                        }
                    }
                }
                ObjectType::Tree => {
                    if let Ok(tree) = Tree::deserialize(&obj_data) {
                        for entry in tree.iter() {
                            if !stop_at.contains(&entry.oid) && visited.insert(entry.oid) {
                                frontier.push(entry.oid);
                            }
                        }
                    }
                }
                ObjectType::Tag => {
                    if let Ok(tag) = Tag::deserialize(&obj_data)
                        && !stop_at.contains(&tag.target)
                        && visited.insert(tag.target)
                    {
                        frontier.push(tag.target);
                    }
                }
                ObjectType::Blob => { /* leaf */ }
            }
        }
    }

    Ok(Collected {
        objects: collected,
        chunked: chunked_set,
        sized_delta: sized_delta_set,
    })
}

/// One walk probe's answer (see `collect_objects_bfs`).
enum Probed {
    Chunked,
    SizedDelta,
    Read(Vec<u8>),
    Unreadable,
}

/// Helper function to detect object type from raw object data
/// Takewhale stores objects with postcard serialization, so we try to
/// deserialize as Commit, Tree, then Tag (in that order — see
/// `takewhale_versioning::reachability`'s module docs for why this ordering
/// is safe). If none work, it's a Blob.
fn detect_object_type(data: &[u8]) -> Option<ObjectType> {
    // Try to deserialize as Commit first using its own deserializer
    if Commit::deserialize(data).is_ok() {
        return Some(ObjectType::Commit);
    }

    // Try to deserialize as Tree using its own deserializer
    if Tree::deserialize(data).is_ok() {
        return Some(ObjectType::Tree);
    }

    // Try to deserialize as Tag using its own deserializer
    if Tag::deserialize(data).is_ok() {
        return Some(ObjectType::Tag);
    }

    // If none, it's a Blob (or at minimum treat it as one)
    Some(ObjectType::Blob)
}

/// Parse a `chunk-deltas/<id>.meta` body of the form `base:<hex>` into the
/// base OID hex. Returns `None` for malformed/empty meta.
fn parse_chunk_delta_meta(meta_bytes: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(meta_bytes).ok()?;
    let trimmed = s.trim();
    let hex = trimmed.strip_prefix("base:")?;
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex.to_string())
    } else {
        None
    }
}

/// Header carrying the base chunk OID (hex) for a chunk-delta upload.
pub const DELTA_BASE_HEADER: &str = "x-takewhale-delta-base";

/// True if `s` is a 64-char lowercase-hex BLAKE3 id — the only shape a
/// legitimate chunk_id/pack_id/oid ever takes.
///
/// J6 (path-traversal fix): validated at the HTTP boundary, before any
/// `format!("chunks/{}", id)`-style storage key is built from a caller
/// path/body param, so a `..`-bearing id fails fast with 400 instead of
/// reaching the storage layer (which independently rejects it too, but
/// that surfaces as a 500 and does the filesystem/key work first).
fn is_valid_hex_id(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Looser sibling of [`is_valid_hex_id`]: any non-empty all-hex string,
/// without the exact-64-char requirement.
///
/// Used on the presign/MPU endpoints, which never read or write chunk
/// *content* under the id (they only mint a signed URL or start/finish a
/// multipart upload) and whose existing test suite exercises them with
/// shortened placeholder ids (e.g. `"aabbcc"`) rather than full BLAKE3 hex.
/// Still closes the J6 hole: every character it accepts is a hex digit, so
/// `.`, `/`, and `\` (the traversal alphabet) can never appear.
fn is_hex_str(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// The largest pack entry the server accepts or reads, in bytes (#114): the
/// 5-byte entry header, the largest chunk the client ever makes
/// (`MAX_CHUNK_BYTES`), and 64 KiB for codec and encryption overhead.
pub(crate) const MAX_PACK_ENTRY_BYTES: u32 =
    (5 + takewhale_versioning::chunking::MAX_CHUNK_BYTES + 64 * 1024) as u32;

/// The one rule for "does this chunk match its claimed id": decompress
/// `compressed` and compare BLAKE3(decompressed) to `chunk_id_hex`.
///
/// Shared by `chunks::upload_chunk` (proxy upload path) and
/// `transfer::read_and_verify_chunk` (presigned-completion + strong-verify
/// paths) so this check exists in exactly one place — a second, divergent
/// copy is how this codebase got its recurring "ODB bypass" bug class.
pub(crate) async fn verify_chunk_content(
    compressor: &Arc<SmartCompressor>,
    chunk_id_hex: &str,
    compressed: Bytes,
) -> ChunkVerification {
    let compressor = Arc::clone(compressor);
    // #114: no chunk is larger than MAX_CHUNK_BYTES, so bytes that decode past
    // it cannot be the chunk they claim to be (and must not be decoded to the end).
    let joined = tokio::task::spawn_blocking(move || {
        compressor.decompress_bounded(&compressed, takewhale_versioning::chunking::MAX_CHUNK_BYTES)
    })
    .await;
    classify_chunk_verification(joined, chunk_id_hex)
}

/// Outcome of checking one chunk against its claimed id.
///
/// The [`Self::Corrupt`] / [`Self::Unverifiable`] split is a data-safety
/// boundary, not a nicety — the same one `EntryVerification` already draws for
/// pack entries in `handlers::repo`, whose doc states the rule outright:
/// *"'I could not verify this' must never be collapsed into 'this is corrupt'."*
///
/// This function used to collapse exactly that, returning a bare `false` for
/// both. A `JoinError` fires when the blocking task PANICS **or when the tokio
/// runtime is shutting down**, so an in-flight verification during a server
/// shutdown reported healthy data as corrupt. Callers then refused to serve it
/// (HTTP 500) or fed it to the pack-eviction path, and this repo has already
/// shipped a P0 false-quarantine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkVerification {
    /// Decompressed in full and hashed to its claimed id.
    Verified,
    /// Decompressed in full and hashed to something else. The ONLY state that
    /// justifies evicting or quarantining anything.
    Corrupt,
    /// The check could not be completed — the blocking task panicked, or the
    /// runtime is shutting down. Says NOTHING about the bytes.
    Unverifiable,
}

impl ChunkVerification {
    /// For the call sites that only need "may I serve/accept this?". Both
    /// `Corrupt` and `Unverifiable` answer no — refusing to serve on a
    /// transient failure is a failed request, which is recoverable, whereas
    /// serving unverified bytes is not.
    pub(crate) fn is_verified(self) -> bool {
        matches!(self, Self::Verified)
    }
}

/// Split out from [`verify_chunk_content`] so the three-way mapping is testable:
/// a real `JoinError` can be constructed from a panicking blocking task, but a
/// panic cannot be injected into `SmartCompressor::decompress` from a test.
pub(crate) fn classify_chunk_verification<E>(
    joined: Result<Result<Vec<u8>, E>, tokio::task::JoinError>,
    chunk_id_hex: &str,
) -> ChunkVerification {
    match joined {
        Ok(Ok(data)) => {
            if blake3::hash(&data).to_hex().to_string() == chunk_id_hex {
                ChunkVerification::Verified
            } else {
                ChunkVerification::Corrupt
            }
        }
        // Read in full, but would not decompress: the bytes really are bad.
        Ok(Err(_)) => ChunkVerification::Corrupt,
        // Panic or runtime shutdown — we learned nothing about the bytes.
        Err(_join_err) => ChunkVerification::Unverifiable,
    }
}

#[cfg(test)]
mod chunk_verification_tests {
    use super::{ChunkVerification, classify_chunk_verification};

    #[tokio::test]
    async fn a_join_error_is_unverifiable_not_corrupt() {
        // A REAL JoinError, not a hand-rolled stand-in: this is the exact value
        // `spawn_blocking` yields when its closure panics, which is also what a
        // runtime shutdown produces.
        let join_err = tokio::task::spawn_blocking(|| panic!("boom"))
            .await
            .expect_err("a panicking blocking task must yield a JoinError");
        let joined: Result<Result<Vec<u8>, ()>, _> = Err(join_err);

        assert_eq!(
            classify_chunk_verification(joined, "irrelevant"),
            ChunkVerification::Unverifiable,
            "a panicked or cancelled verification must never be reported as Corrupt: \
             callers evict pack entries on Corrupt, which destroys healthy data"
        );
    }

    #[test]
    fn a_hash_mismatch_is_corrupt() {
        let joined: Result<Result<Vec<u8>, ()>, tokio::task::JoinError> = Ok(Ok(b"hello".to_vec()));
        assert_eq!(
            classify_chunk_verification(joined, "0000deadbeef"),
            ChunkVerification::Corrupt
        );
    }

    #[test]
    fn a_decompression_failure_is_corrupt() {
        // Read in full and would not decompress — that is a real statement
        // about the bytes, unlike a JoinError.
        let joined: Result<Result<Vec<u8>, ()>, tokio::task::JoinError> = Ok(Err(()));
        assert_eq!(
            classify_chunk_verification(joined, "whatever"),
            ChunkVerification::Corrupt
        );
    }

    #[test]
    fn a_matching_hash_is_verified() {
        let data = b"some chunk bytes".to_vec();
        let id = blake3::hash(&data).to_hex().to_string();
        let joined: Result<Result<Vec<u8>, ()>, tokio::task::JoinError> = Ok(Ok(data));
        assert_eq!(
            classify_chunk_verification(joined, &id),
            ChunkVerification::Verified
        );
        assert!(ChunkVerification::Verified.is_verified());
        assert!(!ChunkVerification::Corrupt.is_verified());
        assert!(!ChunkVerification::Unverifiable.is_verified());
    }
}

fn default_ref_head() -> String {
    "HEAD".to_string()
}

/// Validate a file path component for security (no path traversal, no absolute paths)
fn validate_file_path(path: &str) -> Result<(), StatusCode> {
    if path.starts_with('/') {
        return Err(StatusCode::BAD_REQUEST);
    }
    for component in path.split('/') {
        if component == ".." || component == "." || component.contains('\0') {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(())
}

/// Normalize a `/`-joined path for flat-tree lookups: collapses empty
/// segments (leading/trailing/duplicate slashes) so `"a//b/"` and `"a/b"`
/// key the same tree entry.
fn normalize_flat_path(path: &str) -> String {
    path.split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Resolve a file path to its blob OID.
///
/// Commits build a single-level (flat) tree keyed by full relative path
/// (see `commit.rs`); no nested `Directory` entries are ever produced, so
/// this is a direct key lookup rather than a per-component subtree walk.
// ponytail: flat-tree lookup. Upgrade path: nested trees, if ever adopted.
async fn resolve_path_to_blob(
    odb: &ObjectDatabase,
    refdb: &RefDatabase,
    ref_str: &str,
    file_path: &str,
) -> Result<Oid, StatusCode> {
    let commit_oid = resolve_revision(ref_str, refdb, odb)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let commit_data = odb
        .read(&commit_oid)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let commit =
        Commit::deserialize(&commit_data).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let tree_data = odb
        .read(&commit.tree)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let tree = Tree::deserialize(&tree_data).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let key = normalize_flat_path(file_path);
    if key.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let entry = tree
        .entries
        .get(key.as_str())
        .ok_or(StatusCode::NOT_FOUND)?;
    if entry.is_tree() {
        // Path points to a directory, not a file
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(entry.oid)
}

/// Resolve a directory path to a synthesized Tree listing its immediate
/// children. Empty `dir_path` lists the root.
///
/// Commits build a single-level (flat) tree keyed by full relative path
/// (see `commit.rs`), so there is no real subtree object to walk to for a
/// "directory" — instead this scans the BTreeMap's sorted key range
/// starting at the path prefix and stops as soon as a key no longer starts
/// with it (cheap prefix scan, not a full-table scan), synthesizing one
/// entry per immediate child: a plain segment is a file entry (copied
/// as-is), a segment followed by `/` collapses to a deduplicated directory
/// entry.
// ponytail: flat-tree prefix scan. Upgrade path: nested trees, if ever
// adopted — this whole function goes away in favor of a plain tree read.
async fn resolve_path_to_tree(
    odb: &ObjectDatabase,
    refdb: &RefDatabase,
    ref_str: &str,
    dir_path: &str,
) -> Result<(Oid, Tree), StatusCode> {
    let commit_oid = resolve_revision(ref_str, refdb, odb)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let commit_data = odb
        .read(&commit_oid)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let commit =
        Commit::deserialize(&commit_data).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let root_data = odb
        .read(&commit.tree)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let root_tree = Tree::deserialize(&root_data).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let prefix = normalize_flat_path(dir_path);
    let scan_prefix = if prefix.is_empty() {
        String::new()
    } else {
        format!("{}/", prefix)
    };

    let mut listing = Tree::new();
    let mut seen_dirs = std::collections::HashSet::new();
    let mut any_match = prefix.is_empty();
    for (key, entry) in root_tree.entries.range(scan_prefix.clone()..) {
        let Some(rest) = key.strip_prefix(scan_prefix.as_str()) else {
            break;
        };
        any_match = true;
        match rest.split_once('/') {
            Some((dir, _)) => {
                if seen_dirs.insert(dir.to_string()) {
                    let dir_full_path = format!("{}{}", scan_prefix, dir);
                    listing.add_entry(TreeEntry::new(
                        dir.to_string(),
                        FileMode::Directory,
                        Oid::hash(dir_full_path.as_bytes()),
                    ));
                }
            }
            None => {
                listing.add_entry(TreeEntry::new(rest.to_string(), entry.mode, entry.oid));
            }
        }
    }
    if !any_match {
        return Err(StatusCode::NOT_FOUND);
    }

    Ok((commit_oid, listing))
}

/// Shared logic for tree listing (used by both `list_tree` and `list_tree_root`)
async fn list_tree_impl(
    repo: String,
    dir_path: String,
    state: Arc<AppState>,
    auth_user: Option<Extension<AuthUser>>,
    ref_name: String,
) -> Result<Json<TreeListResponse>, StatusCode> {
    crate::security::validate_repo_name(&repo).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !dir_path.is_empty() {
        validate_file_path(&dir_path)?;
    }
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    let odb = get_or_init_odb(&state, &repo_path).await?;
    let refdb = RefDatabase::new(repo_path.join(".takewhale"));

    let (commit_oid, tree) = resolve_path_to_tree(&odb, &refdb, &ref_name, &dir_path).await?;

    // A non-chunked object has no size without reading it, so look sizes up a few at a
    // time (`buffered` keeps the entries in tree order).
    let tree_entries: Vec<TreeEntry> = tree.iter().cloned().collect();
    let entries: Vec<TreeEntryResponse> = futures::stream::iter(tree_entries)
        .map(|entry| {
            let odb = odb.clone();
            async move {
                let size = if entry.is_tree() {
                    None
                } else {
                    odb.get_object_size(&entry.oid).await.ok().map(|s| s as u64)
                };
                TreeEntryResponse {
                    name: entry.name.clone(),
                    mode: entry.mode.to_string(),
                    oid: entry.oid.to_hex(),
                    entry_type: if entry.is_tree() {
                        "tree".to_string()
                    } else {
                        "blob".to_string()
                    },
                    size,
                }
            }
        })
        .buffered(8)
        .collect()
        .await;

    Ok(Json(TreeListResponse {
        ref_name,
        commit: commit_oid.to_hex(),
        path: dir_path,
        entries,
    }))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PackIndexLine {
    chunk_oid: String,
    pack_oid: String,
    offset: u64,
    length: u32,
    #[serde(default)]
    compressed_hash: Option<String>,
}

/// Scan local JSONL manifest files for a repo and merge them into pack_index.
///
/// Entries already in memory win over the scanned ones (#113): they were
/// written under the lock after the disk copy this scan read.
async fn load_jsonl_index(
    state: &AppState,
    repo: &str,
    repo_path: &std::path::Path,
) -> Result<(), StatusCode> {
    let packs_dir = repo_path.join(".takewhale").join("packs");
    if !packs_dir.exists() {
        let mut idx = state.pack_index.write().await;
        idx.entry(repo.to_string()).or_default();
        return Ok(());
    }

    let mut repo_entries: std::collections::HashMap<String, PackLoc> =
        std::collections::HashMap::new();

    let mut shard_dir = tokio::fs::read_dir(&packs_dir)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    while let Some(shard) = shard_dir
        .next_entry()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        let shard_path = shard.path();
        if !shard_path.is_dir() {
            continue;
        }
        let mut files = tokio::fs::read_dir(&shard_path)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        while let Some(file) = files
            .next_entry()
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        {
            let file_path = file.path();
            if file_path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let content = tokio::fs::read_to_string(&file_path)
                .await
                .unwrap_or_default();
            for line in content.lines() {
                if line.is_empty() {
                    continue;
                }
                if let Ok(entry) = serde_json::from_str::<PackIndexLine>(line)
                    && !entry.chunk_oid.is_empty()
                    && !entry.pack_oid.is_empty()
                    // #114: complete_pack refuses longer entries now; a manifest
                    // written before that check must not bring one back.
                    && entry.length <= MAX_PACK_ENTRY_BYTES
                {
                    repo_entries.insert(
                        entry.chunk_oid,
                        PackLoc {
                            pack_oid: entry.pack_oid,
                            offset: entry.offset,
                            length: entry.length,
                            compressed_hash: entry.compressed_hash,
                        },
                    );
                }
            }
        }
    }

    // Merge, never replace (#113). The scan above runs without the lock, so a
    // concurrent `complete_pack` may already have registered a pack for this
    // repo; swapping the scanned map in whole would drop that pack until the
    // next restart. An entry already in memory is at least as fresh as the
    // disk copy we read, so it wins.
    let mut idx = state.pack_index.write().await;
    let repo_idx = idx.entry(repo.to_string()).or_default();
    for (chunk_oid, loc) in repo_entries {
        repo_idx.entry(chunk_oid).or_insert(loc);
    }
    Ok(())
}

/// GCS `credentials_path`: `~`-prefixed, absolute, or relative to the repo.
/// `~` needs an absolute home (#157); without one the path is kept as written,
/// so the error names the user's own path instead of a made-up `/k.json`.
fn expand_creds_path(
    raw: &str,
    repo: &std::path::Path,
    home: Option<std::path::PathBuf>,
) -> std::path::PathBuf {
    if let (Some(rest), Some(home)) = (raw.strip_prefix('~'), home) {
        return home.join(rest.trim_start_matches(['/', '\\']));
    }
    let p = std::path::Path::new(raw);
    if p.is_absolute() || raw.starts_with('~') {
        p.to_path_buf()
    } else {
        repo.join(raw)
    }
}

/// First absolute `HOME` / `USERPROFILE` value (a relative or empty one never counts).
fn home_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(get)
        .map(std::path::PathBuf::from)
        .find(|p| p.is_absolute())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use takewhale_security::auth::middleware::AuthMethod;

    /// #157: `~` needs an absolute home; without one the path stays as the user wrote it.
    #[test]
    fn gcs_tilde_path_needs_an_absolute_home() {
        let repo = std::env::temp_dir().join("repo");
        let home = std::env::temp_dir().join("home");
        assert_eq!(
            expand_creds_path("~/k.json", &repo, Some(home.clone())),
            home.join("k.json")
        );
        assert_eq!(
            expand_creds_path("~/k.json", &repo, None),
            std::path::PathBuf::from("~/k.json")
        );
        assert_eq!(
            expand_creds_path("k.json", &repo, None),
            repo.join("k.json")
        );
        let abs = std::env::temp_dir().join("a.json");
        assert_eq!(expand_creds_path(abs.to_str().unwrap(), &repo, None), abs);
    }

    /// #157: a relative or empty home variable is skipped.
    #[test]
    fn home_lookup_skips_relative_and_empty_values() {
        use std::collections::HashMap;
        use std::ffi::OsString;
        let abs = std::env::temp_dir();
        let other = abs.join("other");
        let home = |pairs: &[(&str, &std::path::Path)], rel: &[(&str, &str)]| {
            let mut m: HashMap<String, OsString> = HashMap::new();
            for (k, v) in pairs {
                m.insert((*k).into(), (*v).into());
            }
            for (k, v) in rel {
                m.insert((*k).into(), (*v).into());
            }
            home_from(|k| m.get(k).cloned())
        };
        assert_eq!(
            home(&[("USERPROFILE", &abs)], &[("HOME", "rel")]),
            Some(abs.clone())
        );
        assert_eq!(
            home(&[("USERPROFILE", &abs)], &[("HOME", "")]),
            Some(abs.clone())
        );
        assert_eq!(home(&[], &[]), None);
        assert_eq!(
            home(&[("HOME", &abs), ("USERPROFILE", &other)], &[]),
            Some(abs)
        );
    }

    /// "connection string" contains "connect"; it must not read as a network failure.
    #[test]
    fn a_refusal_names_the_credential_of_its_backend() {
        use takewhale_storage::StorageError::PermissionDenied;
        let say = |m: &str| storage_cause(&anyhow::Error::new(PermissionDenied(m.into())));
        assert!(
            say("GCS refused the service-account credentials").contains("service-account key file")
        );
        assert!(say("Azure: put x: nope").contains("account key or connection string"));
        assert!(say("refused the keys for bucket 'b'").contains("access key or secret key"));
    }

    #[test]
    fn a_request_deadline_is_a_timeout() {
        let e = anyhow::anyhow!("the request exceeded the request deadline");
        assert!(storage_cause(&e).contains("did not answer in time"));
    }

    #[test]
    fn a_connection_string_error_is_not_a_network_error() {
        let e = anyhow::anyhow!("Invalid connection string: missing AccountName");
        assert!(!storage_cause(&e).contains("Cannot reach"));
        let net = anyhow::anyhow!("error trying to connect: tcp connect error");
        assert!(storage_cause(&net).contains("Cannot reach"));
    }

    // ---- Task 4.6: S3 credentials from the environment (fake values only) ----

    fn s3(id: Option<&str>, secret: Option<&str>) -> takewhale_config::S3Storage {
        takewhale_config::S3Storage {
            bucket: "fake-bucket".into(),
            region: "us-east-1".into(),
            access_key_id: id.map(Into::into),
            secret_access_key: secret.map(Into::into),
            endpoint: Some("http://127.0.0.1:1".into()),
            prefix: String::new(),
        }
    }

    fn env_of(
        id: Option<&'static str>,
        secret: Option<&'static str>,
    ) -> impl Fn(&str) -> Option<String> {
        move |k| match k {
            S3_ACCESS_KEY_ENV => id.map(Into::into),
            S3_SECRET_KEY_ENV => secret.map(Into::into),
            _ => None,
        }
    }

    #[test]
    fn s3_env_used_when_file_empty() {
        let c = resolve_s3_credentials(
            &s3(None, None),
            env_of(Some("fake-id-env"), Some("fake-sec-env")),
        )
        .unwrap();
        assert_eq!(
            (c.access_key.as_str(), c.secret_key.as_str()),
            ("fake-id-env", "fake-sec-env")
        );
    }

    #[test]
    fn s3_env_wins_over_file() {
        let c = resolve_s3_credentials(
            &s3(Some("fake-id-file"), Some("fake-sec-file")),
            env_of(Some("fake-id-env"), Some("fake-sec-env")),
        )
        .unwrap();
        assert_eq!(
            (c.access_key.as_str(), c.secret_key.as_str()),
            ("fake-id-env", "fake-sec-env")
        );
    }

    #[test]
    fn s3_file_used_when_env_unset() {
        let c = resolve_s3_credentials(
            &s3(Some("fake-id-file"), Some("fake-sec-file")),
            env_of(None, None),
        )
        .unwrap();
        assert_eq!(c.secret_key, "fake-sec-file");
        assert!(c.log_line().contains("config file"));
    }

    #[test]
    fn s3_neither_names_both_options() {
        let e = resolve_s3_credentials(&s3(None, None), env_of(None, None))
            .unwrap_err()
            .to_string();
        for want in [
            S3_ACCESS_KEY_ENV,
            S3_SECRET_KEY_ENV,
            "access_key_id",
            "secret_access_key",
        ] {
            assert!(e.contains(want), "error must name {want}");
        }
    }

    #[test]
    fn s3_log_names_source_never_value() {
        let c = resolve_s3_credentials(
            &s3(None, Some("fake-sec-file")),
            env_of(Some("fake-id-env"), None),
        )
        .unwrap();
        let shown = format!("{} | {:?}", c.log_line(), c);
        assert!(shown.contains("environment") && shown.contains("config file"));
        assert!(!shown.contains("fake-id-env") && !shown.contains("fake-sec-file"));
    }

    /// Dead-config guard: the real server build path (`build_storage_backend`,
    /// also used by the startup probe) must read the environment. Without it a
    /// credential-less repo is refused with 422; with it, the build gets past
    /// the credential step (and then fails to connect, which is not 422).
    #[tokio::test]
    async fn s3_env_reachable_from_build_storage_backend() {
        let dir = std::env::temp_dir().join(format!("tw-s3env-{}", uuid::Uuid::new_v4()));
        let cfg = takewhale_config::Config {
            storage: takewhale_config::StorageConfig::S3(s3(None, None)),
            ..Default::default()
        };
        cfg.save(&dir).unwrap();
        let before = build_storage_backend_explained(&dir, &env_of(None, None))
            .await
            .err()
            .map(|f| f.status);
        assert_eq!(before, Some(StatusCode::UNPROCESSABLE_ENTITY));
        let env = env_of(Some("fake-id-env"), Some("fake-sec-env"));
        let after = build_storage_backend_explained(&dir, &env)
            .await
            .err()
            .map(|f| f.status);
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(
            after,
            Some(StatusCode::UNPROCESSABLE_ENTITY),
            "env not read on the real build path"
        );
    }

    /// Same guard for the AWS path (`endpoint: None`): a credential-less repo
    /// must be refused with 422 before any network call. A builder that skips
    /// `resolve_s3_credentials` gets past this step and the assert fails. Only
    /// the refusal half runs here: the accepting half would call real AWS.
    #[tokio::test]
    async fn s3_aws_path_refuses_without_credentials() {
        let dir = std::env::temp_dir().join(format!("tw-s3aws-{}", uuid::Uuid::new_v4()));
        let mut aws = s3(None, None);
        aws.endpoint = None;
        let cfg = takewhale_config::Config {
            storage: takewhale_config::StorageConfig::S3(aws),
            ..Default::default()
        };
        cfg.save(&dir).unwrap();
        let got = build_storage_backend_explained(&dir, &env_of(None, None))
            .await
            .err()
            .map(|f| f.status);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, Some(StatusCode::UNPROCESSABLE_ENTITY));
    }

    /// `TAKEWHALE_GRANTS_ENFORCE` is a process-wide env var (like
    /// `TAKEWHALE_AUTH_PERSIST` in `persist.rs`). Only one test below
    /// mutates it; every other test relies on it being unset, so mutators
    /// take the write side and everyone else takes the read side to avoid
    /// observing a torn value under `cargo test`'s multi-threaded runner.
    static GRANTS_ENV_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());

    fn user(permissions: &[&str]) -> AuthUser {
        AuthUser {
            user_id: "user1".to_string(),
            permissions: permissions.iter().map(|p| p.to_string()).collect(),
            auth_method: AuthMethod::Jwt,
        }
    }

    #[test]
    fn auth_disabled_allows_everyone() {
        let _guard = GRANTS_ENV_LOCK.read().unwrap();
        let grants = GrantsStore::new();
        assert!(check_permission(None, "repo:read", false, &grants, "repoA").is_ok());
    }

    #[test]
    fn no_user_rejected_when_auth_enabled() {
        let _guard = GRANTS_ENV_LOCK.read().unwrap();
        let grants = GrantsStore::new();
        assert_eq!(
            check_permission(None, "repo:read", true, &grants, "repoA").unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn zero_grants_backward_compat_uses_flat_role() {
        let _guard = GRANTS_ENV_LOCK.read().unwrap();
        // Empty store -> pre-H2 behavior: flat role permissions decide,
        // regardless of which repo is being accessed.
        let grants = GrantsStore::new();
        let reader = user(&["repo:read"]);
        assert!(check_permission(Some(&reader), "repo:read", true, &grants, "repoA").is_ok());
        assert!(check_permission(Some(&reader), "repo:write", true, &grants, "repoA").is_err());
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see GRANTS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn admin_role_bypasses_grants_entirely() {
        let _guard = GRANTS_ENV_LOCK.read().unwrap();
        let grants = GrantsStore::new();
        grants
            .grant("other", "repoA", GrantLevel::Read)
            .await
            .unwrap();
        let admin = user(&["repo:read", "repo:write", "repo:admin", "user:manage"]);

        // Admin has no grant recorded at all for repoB, yet still passes.
        assert!(check_permission(Some(&admin), "repo:admin", true, &grants, "repoA").is_ok());
        assert!(check_permission(Some(&admin), "repo:write", true, &grants, "repoB").is_ok());
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see GRANTS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn per_repo_grant_allow_deny_matrix() {
        let _guard = GRANTS_ENV_LOCK.read().unwrap();
        let grants = GrantsStore::new();
        // Flat role says read-only, but the per-repo grant says write —
        // once grants are active (store non-empty) the grant wins.
        let requester = user(&["repo:read"]);
        grants
            .grant("user1", "repoA", GrantLevel::Write)
            .await
            .unwrap();

        assert!(check_permission(Some(&requester), "repo:read", true, &grants, "repoA").is_ok());
        assert!(check_permission(Some(&requester), "repo:write", true, &grants, "repoA").is_ok());
        assert!(check_permission(Some(&requester), "repo:admin", true, &grants, "repoA").is_err());

        // AU-4: repoB has no grants recorded, so it is governed by the flat
        // role — a grant on repoA no longer changes repoB's authorization
        // mode. This assertion previously expected denial, encoding the
        // footgun: recording one grant to onboard one tenant silently locked
        // every other user out of every other repo.
        assert!(check_permission(Some(&requester), "repo:read", true, &grants, "repoB").is_ok());
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see GRANTS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn grants_enforce_strict_denies_ungranted_repos() {
        // AU-4: operators who want the fail-closed posture the old global
        // behaviour gave by accident can now ask for it explicitly, rather
        // than triggering it by recording an unrelated grant.
        let _guard = GRANTS_ENV_LOCK.write().unwrap();
        takewhale_test_utils::set_var("TAKEWHALE_GRANTS_ENFORCE", "strict");

        let grants = GrantsStore::new();
        grants
            .grant("user1", "repoA", GrantLevel::Read)
            .await
            .unwrap();
        let requester = user(&["repo:read"]);

        let granted = check_permission(Some(&requester), "repo:read", true, &grants, "repoA");
        let ungranted = check_permission(Some(&requester), "repo:read", true, &grants, "repoB");

        takewhale_test_utils::remove_var("TAKEWHALE_GRANTS_ENFORCE");
        assert!(granted.is_ok(), "granted repo should be allowed");
        assert!(
            ungranted.is_err(),
            "strict mode must deny a repo with no grants instead of falling \
                back to the flat role"
        );
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see GRANTS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn grants_enforce_opt_out_falls_back_to_flat_role() {
        let _guard = GRANTS_ENV_LOCK.write().unwrap();
        takewhale_test_utils::set_var("TAKEWHALE_GRANTS_ENFORCE", "0");

        let grants = GrantsStore::new();
        grants
            .grant("user1", "repoA", GrantLevel::Read)
            .await
            .unwrap();
        let requester = user(&["repo:read", "repo:write"]);

        // Grant only covers Read, but TAKEWHALE_GRANTS_ENFORCE=0 disables
        // per-repo enforcement entirely, so the flat role (which has
        // "repo:write") is used instead.
        let result = check_permission(Some(&requester), "repo:write", true, &grants, "repoA");

        takewhale_test_utils::remove_var("TAKEWHALE_GRANTS_ENFORCE");
        assert!(result.is_ok());
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see GRANTS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn concurrent_grant_mutations_are_safe() {
        let _guard = GRANTS_ENV_LOCK.read().unwrap();
        let grants = Arc::new(GrantsStore::new());
        let mut tasks = Vec::new();
        for i in 0..20 {
            let grants = Arc::clone(&grants);
            tasks.push(tokio::spawn(async move {
                let user_id = format!("user{}", i % 5);
                grants
                    .grant(&user_id, "repoA", GrantLevel::Write)
                    .await
                    .unwrap();
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        for i in 0..5 {
            let user_id = format!("user{}", i);
            assert_eq!(grants.get(&user_id, "repoA"), Some(GrantLevel::Write));
        }
    }

    /// The real compat argument for the `.pending` marker sidecar (PAC design):
    /// `load_jsonl_index` filters strictly to `extension() == "jsonl"`, so a
    /// `.pending` sibling in the same shard dir must be silently invisible to
    /// it — not filtered by luck, but by the extension check every entry here
    /// already goes through.
    #[tokio::test]
    async fn load_jsonl_index_ignores_pending_sibling() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join("repo1");
        let shard_dir = repo_path.join(".takewhale").join("packs").join("aa");
        tokio::fs::create_dir_all(&shard_dir).await.unwrap();
        let pack_oid = "aabbcc1122";
        tokio::fs::write(
            shard_dir.join(format!("{pack_oid}.jsonl")),
            format!(
                "{{\"chunk_oid\":\"c1\",\"pack_oid\":\"{pack_oid}\",\"offset\":0,\"length\":10}}\n"
            ),
        )
        .await
        .unwrap();
        // The sibling this whole design depends on being invisible to the reader.
        tokio::fs::write(shard_dir.join(format!("{pack_oid}.pending")), b"")
            .await
            .unwrap();

        let state = AppState::new(tmp.path().to_path_buf());
        load_jsonl_index(&state, "repo1", &repo_path)
            .await
            .expect("load must succeed despite the .pending sibling");

        let idx = state.pack_index.read().await;
        let repo_idx = idx.get("repo1").expect("repo entry must exist");
        assert_eq!(
            repo_idx.len(),
            1,
            "only the .jsonl entry should be indexed; the .pending sibling must be silently ignored"
        );
        assert!(repo_idx.contains_key("c1"));
    }

    /// #114 review: a manifest on disk from before the size check must not put
    /// an entry over MAX_PACK_ENTRY_BYTES back in the index after a restart.
    #[tokio::test]
    async fn load_jsonl_index_skips_entries_over_the_size_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join("repo1");
        let shard_dir = repo_path.join(".takewhale").join("packs").join("aa");
        tokio::fs::create_dir_all(&shard_dir).await.unwrap();
        let big = MAX_PACK_ENTRY_BYTES + 1;
        tokio::fs::write(
            shard_dir.join("aabbcc1122.jsonl"),
            format!(
                "{{\"chunk_oid\":\"ok\",\"pack_oid\":\"aabbcc1122\",\"offset\":0,\"length\":10}}\n\
                 {{\"chunk_oid\":\"huge\",\"pack_oid\":\"aabbcc1122\",\"offset\":10,\"length\":{big}}}\n"
            ),
        )
        .await
        .unwrap();
        let state = AppState::new(tmp.path().to_path_buf());
        load_jsonl_index(&state, "repo1", &repo_path).await.unwrap();
        let idx = state.pack_index.read().await;
        let repo_idx = idx.get("repo1").expect("repo entry must exist");
        assert!(repo_idx.contains_key("ok"));
        assert!(
            !repo_idx.contains_key("huge"),
            "an oversized entry must not be indexed"
        );
    }

    /// #113: a pack that `complete_pack` registers while `load_jsonl_index` is
    /// scanning must survive the scan. The scan runs without the lock, so the
    /// in-memory map can gain entries (and even the repo key) before the scan
    /// finishes; the scan result has to be merged in, never swapped in whole.
    #[tokio::test]
    async fn load_jsonl_index_keeps_entries_registered_during_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join("repo1");
        let shard_dir = repo_path.join(".takewhale").join("packs").join("aa");
        tokio::fs::create_dir_all(&shard_dir).await.unwrap();
        tokio::fs::write(
            shard_dir.join("aabbcc1122.jsonl"),
            "{\"chunk_oid\":\"on_disk\",\"pack_oid\":\"aabbcc1122\",\"offset\":0,\"length\":10}\n",
        )
        .await
        .unwrap();

        let state = AppState::new(tmp.path().to_path_buf());
        // What a concurrent `complete_pack` leaves behind mid-scan: the repo
        // key plus its own pack's entries, already in memory.
        {
            let mut idx = state.pack_index.write().await;
            idx.entry("repo1".to_string()).or_default().insert(
                "fresh".to_string(),
                PackLoc {
                    pack_oid: "ffee001122".to_string(),
                    offset: 5,
                    length: 7,
                    compressed_hash: None,
                },
            );
        }

        load_jsonl_index(&state, "repo1", &repo_path).await.unwrap();

        let idx = state.pack_index.read().await;
        let repo_idx = idx.get("repo1").expect("repo entry must exist");
        assert!(
            repo_idx.contains_key("on_disk"),
            "scanned entry must be indexed"
        );
        let fresh = repo_idx
            .get("fresh")
            .expect("entry registered during the scan must survive it");
        assert_eq!(fresh.pack_oid, "ffee001122");
        assert_eq!((fresh.offset, fresh.length), (5, 7));
    }

    /// #113: when the same chunk is both in memory and in a manifest on disk,
    /// the in-memory location is the fresher one and must not be overwritten.
    #[tokio::test]
    async fn load_jsonl_index_keeps_in_memory_location_over_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join("repo1");
        let shard_dir = repo_path.join(".takewhale").join("packs").join("aa");
        tokio::fs::create_dir_all(&shard_dir).await.unwrap();
        tokio::fs::write(
            shard_dir.join("aabbcc1122.jsonl"),
            "{\"chunk_oid\":\"shared\",\"pack_oid\":\"aabbcc1122\",\"offset\":0,\"length\":10}\n",
        )
        .await
        .unwrap();

        let state = AppState::new(tmp.path().to_path_buf());
        {
            let mut idx = state.pack_index.write().await;
            idx.entry("repo1".to_string()).or_default().insert(
                "shared".to_string(),
                PackLoc {
                    pack_oid: "ffee001122".to_string(),
                    offset: 40,
                    length: 9,
                    compressed_hash: None,
                },
            );
        }

        load_jsonl_index(&state, "repo1", &repo_path).await.unwrap();

        let idx = state.pack_index.read().await;
        let loc = idx
            .get("repo1")
            .and_then(|m| m.get("shared"))
            .expect("shared chunk must stay indexed");
        assert_eq!(loc.pack_oid, "ffee001122", "in-memory location must win");
        assert_eq!((loc.offset, loc.length), (40, 9));
    }

    fn gcs_storage_config(prefix: &str) -> takewhale_config::GCSStorage {
        takewhale_config::GCSStorage {
            bucket: "bucket".to_string(),
            project_id: "project".to_string(),
            credentials_path: None,
            prefix: prefix.to_string(),
        }
    }

    #[test]
    fn gcs_backend_config_threads_configured_prefix() {
        let cfg = gcs_config_with_prefix(&gcs_storage_config("myrepo"));
        assert_eq!(cfg.prefix.as_deref(), Some("myrepo"));
        assert_eq!(cfg.project_id, "project");
        assert_eq!(cfg.bucket_name, "bucket");
    }

    #[test]
    fn gcs_backend_config_empty_prefix_stays_none() {
        let cfg = gcs_config_with_prefix(&gcs_storage_config(""));
        assert_eq!(cfg.prefix, None);
    }
}

#[cfg(test)]
mod at_rest_key_tests {
    use super::*;
    use takewhale_security::encryption::EncryptionKey;

    /// A repos dir with one repository in it, and a server master key.
    fn fixture(master: Option<u8>) -> (tempfile::TempDir, AppState, std::path::PathBuf) {
        let dir = tempfile::TempDir::new().unwrap();
        let repos = dir.path().join("repos");
        let repo = repos.join("demo");
        std::fs::create_dir_all(repo.join(".takewhale")).unwrap();
        let state = AppState::new(repos).with_encryption_master(
            master.map(|b| EncryptionKey::from_bytes(vec![b; 32]).unwrap()),
        );
        (dir, state, repo)
    }

    #[test]
    fn a_server_without_a_master_never_looks_for_a_key() {
        let (_d, state, repo) = fixture(None);
        // Even with a key file sitting right there — no master, no unwrap, and
        // no cost on the path every unencrypted deployment takes.
        std::fs::write(crate::encryption::key_file_path(&repo), "{}").unwrap();
        assert!(repo_at_rest_key(&state, &repo).unwrap().is_none());
        assert!(!repo_compressor(&state, &repo).unwrap().is_encrypted());
    }

    #[test]
    fn an_unencrypted_repository_gets_a_bare_compressor() {
        let (_d, state, repo) = fixture(Some(0x11));
        assert!(repo_at_rest_key(&state, &repo).unwrap().is_none());
        assert!(!repo_compressor(&state, &repo).unwrap().is_encrypted());
    }

    #[test]
    fn an_escrowed_key_reaches_the_compressor() {
        let (_d, state, repo) = fixture(Some(0x22));
        let master = state.encryption_master.clone().unwrap();
        crate::encryption::store_repo_key(&repo, &master, &[0x5c; 32]).unwrap();

        assert!(repo_at_rest_key(&state, &repo).unwrap().is_some());
        // This is the assertion the whole work item exists for: a bare
        // compressor here does not error, it fails to decrypt and quarantines
        // good packs.
        assert!(repo_compressor(&state, &repo).unwrap().is_encrypted());
    }

    #[test]
    fn an_unreadable_key_is_an_error_not_a_bare_compressor() {
        let (_d, state, repo) = fixture(Some(0x33));
        let wrong = EncryptionKey::from_bytes(vec![0x99; 32]).unwrap();
        crate::encryption::store_repo_key(&repo, &wrong, &[0x5c; 32]).unwrap();

        // Wrong master — as if the operator restored the wrong key file. The
        // repository is encrypted and this server cannot open it; handing back
        // a bare compressor would let it quarantine every pack it touched.
        assert!(repo_at_rest_key(&state, &repo).is_err());
        assert!(repo_compressor(&state, &repo).is_err());
    }
}

#[cfg(test)]
mod storage_cause_tests {
    use super::storage_cause;

    #[test]
    fn each_failure_has_its_own_sentence() {
        let table: [(anyhow::Error, &str); 7] = [
            (
                takewhale_storage::StorageError::PermissionDenied("x".into()).into(),
                "refused the access key",
            ),
            (
                anyhow::anyhow!("dispatch failure: dns error: failed to lookup address"),
                "could not be found",
            ),
            (
                anyhow::anyhow!(
                    "error trying to connect: tcp connect error: Connection refused (os error 111)"
                ),
                "Nothing is listening",
            ),
            (
                anyhow::anyhow!("request timed out"),
                "did not answer in time",
            ),
            (anyhow::anyhow!("dispatch failure"), "Cannot reach"),
            (anyhow::anyhow!("something else"), "gave an error"),
            // Typed OS error whose text names nothing.
            (
                anyhow::Error::new(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "x",
                ))
                .context("put failed"),
                "Nothing is listening",
            ),
        ];
        for (e, want) in table {
            let got = storage_cause(&e);
            assert!(got.contains(want), "{e:?} -> {got}");
            assert!(got.ends_with('.'), "{got}");
        }
    }

    #[test]
    fn ipv6_literal_loses_its_brackets() {
        assert_eq!(super::unbracket("[::1]"), "::1");
        assert_eq!(super::unbracket("host.example"), "host.example");
    }

    #[tokio::test]
    async fn bracketed_ipv6_endpoint_is_resolved_not_misread() {
        // Port 1 on loopback: refused, which proves the literal was parsed.
        let e = super::preflight_endpoint("http://[::1]:1")
            .await
            .unwrap_err();
        let t = e.to_string();
        assert!(
            t.contains("Nothing is listening") || t.contains("Cannot reach"),
            "{t}"
        );
        assert!(!t.contains("Cannot find"), "{t}");
    }
}
