// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

// ============================================================================
// Presigned Upload Endpoints — Direct client→backend chunk transfer
// ============================================================================

#[derive(serde::Deserialize)]
pub struct PresignChunkUploadsRequest {
    chunk_ids: Vec<String>,
    #[serde(default)]
    sizes: std::collections::HashMap<String, u64>,
}

#[derive(serde::Deserialize)]
pub struct PresignPackUploadsRequest {
    pack_ids: Vec<String>,
    /// Byte sizes parallel to `pack_ids`; index i is the size for `pack_ids[i]`.
    #[serde(default)]
    sizes: Vec<u64>,
}

#[derive(serde::Serialize)]
pub struct PresignedPutJson {
    url: String,
    method: String,
    /// Each entry is [header-name, header-value].
    required_headers: Vec<[String; 2]>,
}

/// POST /:repo/packs/upload-urls — Mint presigned PUT URLs for a batch of pack objects.
///
/// Request: `{ pack_ids: [hex, ...], sizes: [u64, ...] }`
/// Response: `{ hex: { url, method, required_headers } | null, ... }`
///
/// A `null` entry means the backend does not support presigning; the client must
/// fall back to the server-proxied upload route for that pack.
pub async fn presign_pack_uploads(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<PresignPackUploadsRequest>,
) -> Result<Json<std::collections::HashMap<String, Option<PresignedPutJson>>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !req.pack_ids.iter().all(|id| is_hex_str(id)) {
        tracing::warn!(repo = %repo, "Rejecting presign_pack_uploads: a pack_id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let ttl = std::time::Duration::from_secs(state.presigned_url_ttl_secs);

    let presign_concurrency: usize = std::env::var("TAKEWHALE_PRESIGN_CONCURRENCY")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(64);

    let count = req.pack_ids.len();
    let pairs: Vec<(String, u64)> = req
        .pack_ids
        .into_iter()
        .enumerate()
        .map(|(i, id)| {
            let size = req.sizes.get(i).copied().unwrap_or(0);
            (id, size)
        })
        .collect();

    let entries: Vec<(String, Option<PresignedPutJson>)> =
        futures::stream::iter(pairs.into_iter().map(|(pack_id, content_length)| {
            let storage = Arc::clone(&storage);
            let repo = repo.clone();
            async move {
                let key = format!("packs/{}", pack_id);
                let entry = match storage.presign_put(&key, content_length, ttl).await {
                    Ok(Some(p)) => Some(PresignedPutJson {
                        url: p.url,
                        method: p.method,
                        required_headers: p
                            .required_headers
                            .into_iter()
                            .map(|(k, v)| [k, v])
                            .collect(),
                    }),
                    Ok(None) => None,
                    Err(e) => {
                        tracing::warn!(
                            repo = %repo,
                            pack = %pack_id,
                            err = %e,
                            "presign_put failed; client will fall back to proxy upload"
                        );
                        None
                    }
                };
                (pack_id, entry)
            }
        }))
        .buffer_unordered(presign_concurrency)
        .collect()
        .await;

    let urls: std::collections::HashMap<String, Option<PresignedPutJson>> =
        entries.into_iter().collect();

    // The pack ids, not just how many. `count` alone cannot answer "how many
    // DISTINCT packs were offered a URL", and that is the question the QA
    // fast-path gate actually asks.
    //
    // 20260901-ga39 shows why: azure logged 32 presign requests, 16 "Pack
    // manifest registered" lines, 16 distinct pack ids, zero per-chunk proxy
    // PUTs, and push exit 0. Every pack simply had its URL minted twice (a
    // re-sign after a slow-link attempt), so summing `count` reported 32
    // offered against 16 completed and the gate declared "16 of 32 packs never
    // registered; the push fell back to the per-chunk path" -- both halves
    // false. The same shape produced aws's 32-vs-31 in the same run.
    //
    // Ids make the count de-duplicable by the reader. Volume is fine: these
    // requests carry count=1 in practice, and the whole line is one INFO per
    // presign request.
    let mut pack_ids: Vec<&str> = urls.keys().map(String::as_str).collect();
    pack_ids.sort_unstable();
    tracing::info!(
        repo = %repo,
        count = count,
        packs = %pack_ids.join(","),
        "Presigned pack upload URLs generated"
    );
    Ok(Json(urls))
}

/// POST /:repo/chunks/upload-urls — Mint presigned PUT URLs for a batch of chunk objects.
///
/// Request: `{ chunk_ids: [hex, ...], sizes: {hex: u64, ...} }`
/// Response: `{ hex: { url, method, required_headers } | null, ... }`
pub async fn presign_chunk_uploads(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<PresignChunkUploadsRequest>,
) -> Result<Json<std::collections::HashMap<String, Option<PresignedPutJson>>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !req.chunk_ids.iter().all(|id| is_hex_str(id)) {
        tracing::warn!(repo = %repo, "Rejecting presign_chunk_uploads: a chunk_id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let ttl = std::time::Duration::from_secs(state.presigned_url_ttl_secs);
    let presign_concurrency: usize = std::env::var("TAKEWHALE_PRESIGN_CONCURRENCY")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(64);

    let count = req.chunk_ids.len();
    let pairs: Vec<(String, u64)> = req
        .chunk_ids
        .into_iter()
        .map(|id| {
            let size = req.sizes.get(&id).copied().unwrap_or(0);
            (id, size)
        })
        .collect();
    // How many URLs will be signed WITHOUT a content-length. `0` means the
    // client could not learn the compressed length cheaply — a delta-encoded or
    // gc-repacked chunk, which has no loose copy to `head`. Worth reporting for
    // two reasons: it is a useful operational signal (it tracks how much of a
    // push is reconstructed rather than sent from loose storage), and it is the
    // only way to tell from outside that the *unbound* signing path was taken at
    // all. Without it, a test claiming to exercise that path cannot prove it did.
    let unbound = pairs.iter().filter(|(_, len)| *len == 0).count();

    let entries: Vec<(String, Option<PresignedPutJson>)> =
        futures::stream::iter(pairs.into_iter().map(|(chunk_id, content_length)| {
            let storage = Arc::clone(&storage);
            let repo = repo.clone();
            async move {
                let key = format!("chunks/{}", chunk_id);
                // content_length is the compressed length the client will actually
                // PUT (Odb::compressed_chunk_len), not the manifest's uncompressed
                // size. 0 means it couldn't be known cheaply (delta-encoded or
                // gc-repacked chunk) — the URL is intentionally left unbound.
                let entry = match storage.presign_put(&key, content_length, ttl).await {
                    Ok(Some(p)) => Some(PresignedPutJson {
                        url: p.url,
                        method: p.method,
                        required_headers: p
                            .required_headers
                            .into_iter()
                            .map(|(k, v)| [k, v])
                            .collect(),
                    }),
                    Ok(None) => None,
                    Err(e) => {
                        tracing::warn!(
                            repo = %repo,
                            chunk = %chunk_id,
                            err = %e,
                            "presign_put failed; client will fall back to proxy upload"
                        );
                        None
                    }
                };
                (chunk_id, entry)
            }
        }))
        .buffer_unordered(presign_concurrency)
        .collect()
        .await;

    let urls: std::collections::HashMap<String, Option<PresignedPutJson>> =
        entries.into_iter().collect();

    tracing::info!(
        repo = %repo,
        count = count,
        unbound = unbound,
        "Presigned chunk upload URLs generated"
    );
    Ok(Json(urls))
}

#[derive(serde::Deserialize)]
pub struct PresignDownloadUrlsRequest {
    pub chunks: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct PresignedGetJson {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub method: String,
    pub expires_in_secs: u64,
}

/// POST /:repo/chunks/download-urls — Mint presigned GET URLs for a batch of chunks.
///
/// Request: `{ chunks: [hex, ...] }`
/// Response: `{ hex: { url, headers, method, expires_in_secs } | null, ... }`
///
/// A `null` entry means either the backend does not support presigning or the
/// chunk does not exist yet; the client must fall back to `GET /chunks/:id`.
pub async fn presign_chunk_downloads(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<PresignDownloadUrlsRequest>,
) -> Result<Json<std::collections::HashMap<String, Option<PresignedGetJson>>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !req.chunks.iter().all(|id| is_hex_str(id)) {
        tracing::warn!(repo = %repo, "Rejecting presign_chunk_downloads: a chunk id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let ttl = std::time::Duration::from_secs(state.presigned_url_ttl_secs);

    // Presigning is a local crypto operation — no network calls needed.
    // Skip the per-chunk exists() check (would cost one S3 HEAD per chunk = O(n) latency).
    // Manifest invariant: chunks listed in a manifest were written before the push completed.
    // If a presigned URL 404s the client falls back to proxy GET automatically.
    //
    // Run all presign_get calls concurrently — even "local" AWS SDK signing routes through the
    // async identity resolver and can cost 20–50 ms each; sequential over 3000+ chunks = minutes.
    let presign_concurrency: usize = std::env::var("TAKEWHALE_PRESIGN_CONCURRENCY")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(64);

    let count = req.chunks.len();
    let entries: Vec<(String, Option<PresignedGetJson>)> =
        futures::stream::iter(req.chunks.into_iter().map(|chunk_id| {
            let storage = Arc::clone(&storage);
            let repo = repo.clone();
            async move {
                let key = format!("chunks/{}", chunk_id);
                let entry = match storage.presign_get(&key, ttl).await {
                    Ok(Some(p)) => Some(PresignedGetJson {
                        url: p.url,
                        headers: p.headers,
                        method: "GET".to_string(),
                        expires_in_secs: p.expires_in_secs,
                    }),
                    Ok(None) => None,
                    Err(e) => {
                        tracing::warn!(
                            repo = %repo,
                            chunk = %chunk_id,
                            err = %e,
                            "presign_get failed; client will fall back to proxy download"
                        );
                        None
                    }
                };
                (chunk_id, entry)
            }
        }))
        .buffer_unordered(presign_concurrency)
        .collect()
        .await;

    let result: std::collections::HashMap<String, Option<PresignedGetJson>> =
        entries.into_iter().collect();

    tracing::debug!(
        repo = %repo,
        count = count,
        "Presigned chunk download URLs generated"
    );
    Ok(Json(result))
}

#[derive(serde::Deserialize)]
pub struct CompleteUploadRequest {
    chunk_ids: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct CompleteUploadResponse {
    missing: Vec<String>,
}

/// Read one chunk's bytes from storage — a loose object first, falling back
/// to a cloud pack slice on a loose miss — and verify BLAKE3(decompressed)
/// matches `chunk_id_hex` via [`verify_chunk_content`].
///
/// Shared by `complete_chunk_uploads` (server-enforced check after a
/// presigned upload) and `verify_chunk_integrity` (client-triggered strong
/// verify): same read-then-verify rule, one implementation.
///
/// Returns `Ok(bytes_read)` when the chunk is present and valid. Returns
/// `Err(pack_loc)` when the chunk is missing everywhere or its content does
/// not match its id — `pack_loc` is `Some` only when the chunk was found (but
/// invalid) inside a pack, which callers need to evict the right manifest.
async fn read_and_verify_chunk(
    storage: &Arc<dyn StorageBackend>,
    state: &Arc<AppState>,
    repo: &str,
    compressor: &Arc<SmartCompressor>,
    chunk_id_hex: &str,
) -> Result<u64, Option<PackLoc>> {
    let key = format!("chunks/{}", chunk_id_hex);
    let (bytes, pack_loc) = match storage.get(&key).await {
        Ok(data) => (Some(data), None),
        Err(_) => {
            // Loose miss — the chunk may live only inside a cloud pack.
            let loc = {
                let idx = state.pack_index.read().await;
                idx.get(repo).and_then(|m| m.get(chunk_id_hex)).cloned()
            };
            match &loc {
                Some(l) if l.length >= 5 => {
                    let pack_key = format!("packs/{}", l.pack_oid);
                    // Skip 5-byte pack entry header [type:1][size:4].
                    let data_offset = l.offset + 5;
                    let data_len = (l.length as u64) - 5;
                    match storage.get_range(&pack_key, data_offset, data_len).await {
                        Ok(data) => (Some(data), loc),
                        Err(_) => (None, loc),
                    }
                }
                _ => (None, loc),
            }
        }
    };

    let Some(compressed) = bytes else {
        return Err(pack_loc);
    };
    let len = compressed.len() as u64;
    match verify_chunk_content(compressor, chunk_id_hex, Bytes::from(compressed)).await {
        crate::handlers::ChunkVerification::Verified => Ok(len),
        crate::handlers::ChunkVerification::Corrupt => Err(pack_loc),
        // Could not verify: the blocking task panicked, or the runtime is
        // shutting down. Still reported as failing - the caller must not treat
        // it as good - but the pack location is DROPPED so it can never reach
        // `evict_pack_entries`. Eviction rewrites a pack manifest with an
        // atomic write+fsync, so evicting on a transient failure destroys
        // healthy data permanently, and the only caller that enables eviction
        // is `push --repair`, which then reports the chunk "unrepairable" with
        // no way to tell it apart from genuine corruption.
        crate::handlers::ChunkVerification::Unverifiable => {
            tracing::warn!(
                chunk = %chunk_id_hex,
                "chunk verification could not be completed (task panicked or runtime \
                 shutting down); reporting as unverified WITHOUT evicting - this says \
                 nothing about the bytes"
            );
            Err(None)
        }
    }
}

/// POST /:repo/chunks/complete — Verify a batch of presigned chunk uploads landed in storage.
///
/// Request: `{ chunk_ids: [hex, ...] }`
/// Response: `{ missing: [hex, ...] }` — chunks the client must retry via `PUT /chunks/:id`.
pub async fn complete_chunk_uploads(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<CompleteUploadRequest>,
) -> Result<Json<CompleteUploadResponse>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !req.chunk_ids.iter().all(|id| is_valid_hex_id(id)) {
        tracing::warn!(repo = %repo, "Rejecting complete_chunk_uploads: a chunk_id is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;

    // Lazy-load pack index from JSONL if not yet warm (mirrors locate_chunks).
    {
        let idx = state.pack_index.read().await;
        if !idx.contains_key(&repo) {
            drop(idx);
            load_jsonl_index(&state, &repo, &repo_path).await?;
        }
    }

    let in_pack_set: std::collections::HashSet<String> = {
        let idx = state.pack_index.read().await;
        idx.get(&repo)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    };

    // Server-enforced content verification (default ON — see
    // `ServerConfig::verify_content_on_complete`). Presigned uploads go
    // client→bucket directly, so a mere `head()` existence check (the `else`
    // branch below) accepts any bytes under a claimed id. This is the only
    // point the server can catch that: read every completed chunk back,
    // decompress, and compare BLAKE3 to its claimed id via the same
    // `read_and_verify_chunk` helper `verify_chunk_integrity` uses.
    let verify_enabled = state.verify_chunks_on_complete;
    let compressor = Arc::new(crate::handlers::repo_compressor(&state, &repo_path)?);
    let verify_start = std::time::Instant::now();
    let chunk_count = req.chunk_ids.len();
    let verified_bytes = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));

    let missing: Vec<String> = futures::stream::iter(req.chunk_ids)
        .map(|chunk_id_hex| {
            let storage = Arc::clone(&storage);
            let in_pack = in_pack_set.contains(&chunk_id_hex);
            let compressor = Arc::clone(&compressor);
            let state = Arc::clone(&state);
            let repo = repo.clone();
            let verified_bytes = Arc::clone(&verified_bytes);
            async move {
                if in_pack {
                    return None;
                }
                if !verify_enabled {
                    let key = format!("chunks/{}", chunk_id_hex);
                    return match storage.head(&key).await {
                        Ok(Some(n)) if n > 0 => None,
                        _ => Some(chunk_id_hex),
                    };
                }
                match read_and_verify_chunk(&storage, &state, &repo, &compressor, &chunk_id_hex)
                    .await
                {
                    Ok(len) => {
                        verified_bytes.fetch_add(len, std::sync::atomic::Ordering::Relaxed);
                        None
                    }
                    Err(_) => Some(chunk_id_hex),
                }
            }
        })
        .buffer_unordered(50)
        .filter_map(|x| async { x })
        .collect()
        .await;

    if verify_enabled {
        tracing::info!(
            repo = %repo,
            chunk_count = chunk_count,
            verified_bytes = verified_bytes.load(std::sync::atomic::Ordering::Relaxed),
            missing_count = missing.len(),
            elapsed_ms = verify_start.elapsed().as_millis() as u64,
            "Chunk content verification on complete finished"
        );
    } else {
        tracing::debug!(
            repo = %repo,
            missing_count = missing.len(),
            "Chunk upload completion verified (existence-only; content verification disabled)"
        );
    }
    Ok(Json(CompleteUploadResponse { missing }))
}

/// POST /:repo/chunks/verify-integrity — strong per-chunk BLAKE3 verification (opt-in).
///
/// Reads each chunk from storage, decompresses it, and asserts BLAKE3(uncompressed) == chunk_id.
/// Only called by clients that set `TAKEWHALE_STRONG_VERIFY=1`.
/// Returns `{ invalid: [hex, ...] }` for any chunk whose content does not match its claimed id.
#[derive(serde::Deserialize)]
pub struct VerifyIntegrityRequest {
    chunk_ids: Vec<String>,
    /// Evict invalid entries found in a cloud pack from the pack index so
    /// subsequent locate/get calls fall through to a loose re-upload instead
    /// of repeatedly serving corrupt bytes from the pack (QA-013 A1).
    #[serde(default)]
    evict_invalid: bool,
}

#[derive(serde::Serialize)]
pub struct VerifyIntegrityResponse {
    invalid: Vec<String>,
    /// Chunk ids that were invalid, found in a pack, and evicted from the
    /// pack index (only populated when `evict_invalid` was set).
    #[serde(default)]
    evicted: Vec<String>,
}

pub async fn verify_chunk_integrity(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<VerifyIntegrityRequest>,
) -> Result<Json<VerifyIntegrityResponse>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !req.chunk_ids.iter().all(|id| is_valid_hex_id(id)) {
        tracing::warn!(repo = %repo, "Rejecting verify_chunk_integrity: a chunk_id is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let compressor = std::sync::Arc::new(crate::handlers::repo_compressor(&state, &repo_path)?);

    // Lazy-load pack index from JSONL if not yet warm (mirrors locate_chunks).
    // Without this, a verify on a freshly restarted server sees an empty index,
    // misses packed chunks, and never evicts poisoned entries (CHK20).
    {
        let idx = state.pack_index.read().await;
        if !idx.contains_key(&repo) {
            drop(idx);
            crate::handlers::load_jsonl_index(&state, &repo, &repo_path).await?;
        }
    }

    // Each result is (chunk_id, pack_loc) where pack_loc is Some(..) when the
    // chunk was (attempted to be) served from a cloud pack rather than a loose
    // object — needed below to evict the entry from the right pack manifest.
    let results: Vec<(String, Option<PackLoc>)> = futures::stream::iter(req.chunk_ids)
        .map(|chunk_id_hex| {
            let storage = Arc::clone(&storage);
            let compressor = std::sync::Arc::clone(&compressor);
            let state = Arc::clone(&state);
            let repo = repo.clone();
            async move {
                match read_and_verify_chunk(&storage, &state, &repo, &compressor, &chunk_id_hex)
                    .await
                {
                    Ok(_len) => None,
                    Err(pack_loc) => Some((chunk_id_hex, pack_loc)),
                }
            }
        })
        .buffer_unordered(20)
        .filter_map(|x| async { x })
        .collect()
        .await;

    let invalid: Vec<String> = results.iter().map(|(id, _)| id.clone()).collect();

    let evict_enabled = req.evict_invalid
        && std::env::var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES")
            .as_deref()
            .unwrap_or("1")
            != "0";

    let mut evicted: Vec<String> = Vec::new();
    if evict_enabled {
        // Group by pack_oid so each pack's manifest is rewritten at most once.
        let mut by_pack: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for (id, loc) in results {
            if let Some(loc) = loc {
                by_pack.entry(loc.pack_oid).or_default().push(id);
            }
        }
        for (pack_oid, ids) in by_pack {
            match evict_pack_entries(&state, &repo_path, &repo, &pack_oid, &ids).await {
                Ok(()) => evicted.extend(ids),
                Err(status) => tracing::warn!(
                    repo = %repo,
                    pack = %pack_oid,
                    ?status,
                    "Failed to evict invalid pack entries"
                ),
            }
        }
    }

    tracing::debug!(
        repo = %repo,
        invalid_count = invalid.len(),
        evicted_count = evicted.len(),
        "Chunk integrity verified"
    );
    Ok(Json(VerifyIntegrityResponse { invalid, evicted }))
}

// ============================================================================
// MPU Endpoints — Presigned multipart upload orchestration (S3 / MinIO)
// ============================================================================

#[derive(serde::Deserialize)]
pub struct MpuStartRequest {
    chunk_id: String,
    chunk_size: u64,
}

#[derive(serde::Serialize)]
pub struct MpuStartResponse {
    upload_id: String,
    parts: Vec<MpuPartUrl>,
    part_size: u64,
    /// Checksum algorithm the client must attest each part with, when this
    /// backend attests. Omitted entirely when unattested, so an older client
    /// sees byte-identical JSON to what it saw before.
    #[serde(skip_serializing_if = "Option::is_none")]
    checksum: Option<String>,
}

#[derive(serde::Serialize)]
pub struct MpuPartUrl {
    part_number: i32,
    url: String,
}

#[derive(serde::Deserialize)]
pub struct MpuCompleteRequest {
    chunk_id: String,
    upload_id: String,
    parts: Vec<MpuCompletedPartJson>,
}

#[derive(serde::Deserialize)]
pub struct MpuCompletedPartJson {
    part_number: i32,
    etag: String,
    /// Base64 part checksum. `serde(default)` so a client predating
    /// attestation still completes — the upload is simply unattested, which
    /// leaves the pack read-back in place rather than failing the push.
    #[serde(default)]
    checksum: Option<String>,
    /// Byte length of the part. Needed to FOLD the per-part CRCs into the
    /// assembled object's CRC — combining is defined in terms of the length of
    /// the trailing run, so a digest without its length cannot be combined.
    #[serde(default)]
    length: Option<u64>,
}

#[derive(serde::Deserialize)]
pub struct MpuAbortRequest {
    chunk_id: String,
    upload_id: String,
}

/// POST /:repo/chunks/mpu/start — Initiate a presigned multipart upload for one chunk.
///
/// Request: `{ chunk_id: hex, chunk_size: u64 }`
/// Response: `{ upload_id, parts: [{ part_number, url }], part_size }` — or 501 when the backend
/// does not support MPU (client should fall back to single-PUT presigned URL).
async fn mpu_start_for(
    prefix: &str,
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<MpuStartRequest>,
) -> Result<Response, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_hex_str(&req.chunk_id) {
        tracing::warn!(repo = %repo, chunk_id = %req.chunk_id, "Rejecting mpu_start: chunk_id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let ttl = std::time::Duration::from_secs(state.presigned_url_ttl_secs);
    let key = format!("{}/{}", prefix, req.chunk_id);

    match storage
        .create_presigned_mpu(&key, req.chunk_size, ttl)
        .await
    {
        Ok(Some(mpu)) => {
            tracing::info!(
                repo = %repo,
                chunk = %req.chunk_id,
                parts = mpu.parts.len(),
                "MPU initiated"
            );
            Ok(Json(MpuStartResponse {
                upload_id: mpu.upload_id,
                parts: mpu
                    .parts
                    .into_iter()
                    .map(|p| MpuPartUrl {
                        part_number: p.part_number,
                        url: p.url,
                    })
                    .collect(),
                part_size: mpu.part_size,
                checksum: mpu.checksum.map(|c| c.as_wire_str().to_string()),
            })
            .into_response())
        }
        Ok(None) => {
            tracing::debug!(
                repo = %repo,
                chunk = %req.chunk_id,
                "Backend does not support MPU"
            );
            Err(StatusCode::NOT_IMPLEMENTED)
        }
        Err(e) => {
            let msg = e.to_string().to_lowercase();
            let unreachable = msg.contains("dispatch failure")
                || msg.contains("connection refused")
                || msg.contains("timeout");
            tracing::warn!(repo = %repo, chunk = %req.chunk_id, err = %e, unreachable, "mpu_start failed");
            if unreachable {
                // Storage backend unreachable; client should fall back to single-PUT presigned URL.
                Ok(unavailable_retry_later("storage unreachable"))
            } else {
                Err(StatusCode::INTERNAL_SERVER_ERROR)
            }
        }
    }
}

/// POST /:repo/chunks/mpu/complete — Finalize a presigned multipart upload.
///
/// Request: `{ chunk_id: hex, upload_id, parts: [{ part_number, etag }] }`
/// Response: 204 No Content on success.
async fn mpu_complete_for(
    prefix: &str,
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<MpuCompleteRequest>,
) -> Result<impl IntoResponse, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_hex_str(&req.chunk_id) {
        tracing::warn!(repo = %repo, chunk_id = %req.chunk_id, "Rejecting mpu_complete: chunk_id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let key = format!("{}/{}", prefix, req.chunk_id);

    let parts = req
        .parts
        .into_iter()
        .map(|p| takewhale_storage::MpuCompletedPart {
            part_number: p.part_number,
            etag: p.etag,
            checksum: p.checksum,
            length: p.length,
        })
        .collect();

    storage
        .complete_presigned_mpu(&key, &req.upload_id, parts)
        .await
        .map_err(|e| {
            tracing::warn!(repo = %repo, chunk = %req.chunk_id, err = %e, "mpu_complete failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    tracing::debug!(repo = %repo, chunk = %req.chunk_id, "MPU completed");
    Ok(StatusCode::NO_CONTENT)
}

/// POST /:repo/chunks/mpu/abort — Abort a presigned multipart upload, freeing uncommitted parts.
///
/// Request: `{ chunk_id: hex, upload_id }`
/// Response: 204 No Content (idempotent).
async fn mpu_abort_for(
    prefix: &str,
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<MpuAbortRequest>,
) -> Result<impl IntoResponse, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_hex_str(&req.chunk_id) {
        tracing::warn!(repo = %repo, chunk_id = %req.chunk_id, "Rejecting mpu_abort: chunk_id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let key = format!("{}/{}", prefix, req.chunk_id);

    let _ = storage.abort_presigned_mpu(&key, &req.upload_id).await;

    tracing::debug!(repo = %repo, chunk = %req.chunk_id, "MPU aborted");
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// MPU route pairs: identical logic, different object-store prefix.
//
// SEPARATE ROUTES, NOT A `kind` FIELD ON THE REQUEST. Adding a field would be
// wire-compatible in the loose sense -- serde ignores unknown fields by default
// -- and that is exactly the hazard: an OLD server receiving `kind: "pack"`
// would silently ignore it and initiate the upload against `chunks/<pack_oid>`.
// The pack bytes would land under the wrong prefix, and `complete_pack`'s
// `head("packs/<oid>")` would then fail on an upload that "succeeded".
//
// A new route degrades honestly instead: an old server 404s, the client sees a
// non-success status and falls back to the single-PUT path it already has.
// ---------------------------------------------------------------------------

/// POST /:repo/chunks/mpu/start
pub async fn mpu_start(
    path: Path<String>,
    state: State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Json<MpuStartRequest>,
) -> Result<Response, StatusCode> {
    mpu_start_for("chunks", path, state, auth_user, body).await
}

/// POST /:repo/packs/mpu/start — same, for a cloud pack object.
pub async fn pack_mpu_start(
    path: Path<String>,
    state: State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Json<MpuStartRequest>,
) -> Result<Response, StatusCode> {
    mpu_start_for("packs", path, state, auth_user, body).await
}

/// POST /:repo/chunks/mpu/complete
pub async fn mpu_complete(
    path: Path<String>,
    state: State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Json<MpuCompleteRequest>,
) -> Result<impl IntoResponse, StatusCode> {
    mpu_complete_for("chunks", path, state, auth_user, body).await
}

/// POST /:repo/packs/mpu/complete
pub async fn pack_mpu_complete(
    path: Path<String>,
    state: State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Json<MpuCompleteRequest>,
) -> Result<impl IntoResponse, StatusCode> {
    mpu_complete_for("packs", path, state, auth_user, body).await
}

/// POST /:repo/chunks/mpu/abort
pub async fn mpu_abort(
    path: Path<String>,
    state: State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Json<MpuAbortRequest>,
) -> Result<impl IntoResponse, StatusCode> {
    mpu_abort_for("chunks", path, state, auth_user, body).await
}

/// POST /:repo/packs/mpu/abort
pub async fn pack_mpu_abort(
    path: Path<String>,
    state: State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Json<MpuAbortRequest>,
) -> Result<impl IntoResponse, StatusCode> {
    mpu_abort_for("packs", path, state, auth_user, body).await
}

#[derive(serde::Deserialize)]
pub struct PresignPackDownloadRequest {
    pub pack_ids: Vec<String>,
}

/// Verify a pack that is still pending content verification
/// (`state.unverified_packs` — see `complete_pack`'s async PAC verification),
/// reusing `verify_pack_in_background` (repo.rs), the exact same
/// verify-and-quarantine logic the background worker uses, not a second
/// implementation.
///
/// This used to gate presigned-URL minting (D3, "never-speculative reads").
/// It no longer does — see the block comment on `presign_pack_downloads` for
/// the measurement that changed it. Callers now use it to *drive and
/// deduplicate* verification, not to decide whether bytes may be served.
/// Its return value still matters to callers that serve bytes themselves.
///
/// Concurrent callers for the same (repo, pack_oid) — multiple pullers, or a
/// presign racing the background worker spawned by `complete_pack` — must
/// not each pull the whole pack over the WAN. `state.pack_verify_inflight`
/// holds one `OnceCell` per pending pack so only the first caller verifies;
/// everyone else awaits and reuses that result.
///
/// Returns `true` when it's safe to mint: already verified (fast path, zero
/// added cost — the steady state), or just verified/resolved by this call.
/// Returns `false` when verification could not run (unreadable manifest) or
/// the pack had corrupted entries (already quarantined at that point by
/// `verify_pack_in_background`) — callers must not mint in that case.
async fn ensure_pack_verified_for_presign(
    state: &Arc<AppState>,
    repo_path: &std::path::Path,
    repo: &str,
    storage: &Arc<dyn StorageBackend>,
    pack_oid: &str,
) -> bool {
    {
        let unverified = state.unverified_packs.read().await;
        if !unverified.get(repo).is_some_and(|s| s.contains(pack_oid)) {
            return true;
        }
    }

    let key = (repo.to_string(), pack_oid.to_string());
    let cell = get_or_create_pack_verify_cell(state, &key).await;

    let clean = *cell
        .get_or_init(|| async {
            let Some(manifest) = read_pack_manifest(repo_path, pack_oid).await else {
                tracing::warn!(
                    repo,
                    pack_oid,
                    "presign_pack_downloads: could not read manifest for an unverified pack; refusing to mint"
                );
                return false;
            };
            verify_pack_in_background(
                Arc::clone(state),
                repo_path.to_path_buf(),
                repo.to_string(),
                pack_oid.to_string(),
                Arc::clone(storage),
                manifest,
            )
            .await
        })
        .await;

    if clean {
        // Verified: the fast path above now covers every future caller, because
        // `unverified_packs` no longer holds this pack. Dropping the cell is
        // pure memory bounding.
        state.pack_verify_inflight.lock().await.remove(&key);
    } else {
        // NOT verified — and here the old unconditional remove was a bug.
        //
        // On `false` (budget exhausted, or entries still unreadable after three
        // attempts) the pack STAYS in `unverified_packs`, so the fast path does
        // not cover the next caller. Removing the cell immediately meant the
        // very next presign request started a whole fresh read-and-hash pass of
        // the same pack. A clone sends one presign request per batch — ga47's
        // aws clone sent 25 — so a pack that keeps failing to verify on a sick
        // link gets re-read once per request, on the link that is already the
        // reason it is failing.
        //
        // Hold the resolved `false` briefly so that burst coalesces onto one
        // answer, then drop it so the pack is not pinned unverified forever.
        // No env knob: there is no evidence anyone needs to tune this, and this
        // path has already produced three "fixed timer" cliffs.
        const RETRY_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(60);
        let state2 = Arc::clone(state);
        tokio::spawn(async move {
            tokio::time::sleep(RETRY_COOLDOWN).await;
            state2.pack_verify_inflight.lock().await.remove(&key);
        });
    }

    clean
}

/// POST /{repo}/packs/presign-download-urls — Mint presigned GET URLs for pack objects.
///
/// Returns one URL per pack_id. Client uses these for Range-GET reconstruction.
pub async fn presign_pack_downloads(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<PresignPackDownloadRequest>,
) -> Result<Json<std::collections::HashMap<String, Option<PresignedGetJson>>>, StatusCode> {
    // A clone asking for pack URLs is about to saturate the link, and once the
    // URLs are out the server sees NOTHING until it is done — that is the point
    // of presigning. So this declares the transfer's expected size rather than
    // merely stamping "something happened"; see
    // handlers::repo::note_data_plane_activity_for for the measurement showing
    // why a timestamp alone was useless here.
    crate::handlers::repo::note_data_plane_activity_for(&state, req.pack_ids.len());
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    crate::security::validate_repo_name(&repo).map_err(|_| StatusCode::BAD_REQUEST)?;

    if !req.pack_ids.iter().all(|id| is_hex_str(id)) {
        tracing::warn!(repo = %repo, "Rejecting presign_pack_downloads: a pack_id is not hex");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let ttl = std::time::Duration::from_secs(state.presigned_url_ttl_secs);

    let presign_concurrency: usize = std::env::var("TAKEWHALE_PRESIGN_CONCURRENCY")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(64);

    // THIS HANDLER NEVER WAITS FOR VERIFICATION, AND NO LONGER WITHHOLDS A URL
    // BECAUSE OF IT.
    //
    // D3 used to require that no URL was minted for a pack whose contents had
    // not been verified, because a presigned URL takes the server out of the
    // data path permanently — there is no revocation. Answering `None` was
    // believed near-free: the client simply fetches that pack through the
    // per-chunk proxy, which "moves the check onto the read the client was
    // going to perform regardless".
    //
    // MEASURED 2026-09-15 — aws, 15.53 GB corpus, 10.03 GB ODB, 4,073 chunks,
    // 155 packs. That equivalence is false. Direct is ONE range-GET per pack;
    // the proxy is one request per CHUNK — 4,073 against 155, a 26x request
    // amplification, each a WAN round trip through the server — while the
    // background verifier re-reads the same 10 GB over the same uplink one pack
    // at a time. 88 of 155 packs answered `None`. Clone throughput collapsed
    // 6.3 -> 0.2 MB/s, proxy chunk latency p90 164 s / max 302 s, and the first
    // clone of that repo was tracking ~12 HOURS against a 19.9 min push. At
    // 2 GB (32 packs) verification drains before it matters, which is why every
    // earlier run looked healthy.
    //
    // WHY MINTING ANYWAY IS SAFE. The check D3 protected is not the one that
    // guards the client's disk, and it never was. On the pack path the client
    // applies two independent checks of its own:
    //   1. `slice_verifies` (protocol/src/client/packs.rs) fails CLOSED — a
    //      slice is accepted only when the manifest carries a `compressed_hash`
    //      AND the bytes match; otherwise it is refused and falls through to
    //      the per-chunk path.
    //   2. `put_compressed_chunk` (odb/chunks.rs) decompresses and refuses to
    //      store unless BLAKE3(plaintext) == the chunk_id THE CLIENT ITSELF
    //      asked for (QA-006b), called for every pack-mode chunk.
    // So corrupt or substituted bytes cannot reach disk whether or not the
    // server pre-read the pack. Server-side read-back is a proactive integrity
    // SCAN that had been wired into the serving gate; that coupling, not the
    // scan, is what cost the 12 hours.
    //
    // `unverified_packs` means "not yet RESOLVED", never "known bad": a pack
    // that fails verification has its bad entries removed by
    // `evict_pack_entries` and is THEN dropped from the set (repo.rs). So this
    // cannot hand out a URL for a pack already known to be corrupt.
    //
    // Residual cost, bounded and rare: if a pack does turn out corrupt, a
    // client that already fetched it fails its own checks and falls back to
    // per-chunk — today's behaviour, but only in the corrupt case instead of on
    // every fresh push.
    //
    // What has NOT changed: this handler still never blocks on verification.
    //
    // Why it must not block: verification re-reads the whole pack out of the
    // bucket, so its cost is payload / bandwidth, while the client's patience
    // is a fixed TAKEWHALE_CONTROL_READ_TIMEOUT_SECS (300). Every pack of a
    // freshly pushed repo is unverified, and packs verify one at a time — the
    // semaphore is deliberately 1 permit (more measured 4.5x slower) and its
    // own comment notes the queue for it is unbounded. In 20260908-ga46 the
    // server logged `on_request` for this endpoint and never logged a response;
    // the client gave up 300.005s later and the clone failed. The same drill
    // passed at 453s and 506s in ga44/ga45 on a link ~33% faster. A fixed timer
    // against bandwidth-dependent work is a cliff, not a guard — the same shape
    // as the pack-upload read timeout fixed in 53f7a00 and the A7 kill trigger.
    //
    // Why `None` is safe rather than merely convenient: it is this endpoint's
    // existing "no URL, fetch it through the proxy" contract, and the proxy path
    // ALREADY verifies every chunk it serves out of an unverified pack, inline,
    // before serving it (`handlers/chunks.rs`, `verify_chunk_content` guarded by
    // `is_unverified`). So the bytes the client actually receives are checked
    // either way. Declining to mint moves the check onto the read the client was
    // going to perform regardless, instead of paying for a second full read of
    // the payload first.
    //
    // Verification is still kicked off here, just not awaited, so a pack becomes
    // mintable shortly after the first clone touches it and later clones get the
    // fast direct-to-bucket path. `get_or_create_pack_verify_cell` dedupes, so
    // concurrent requests and a racing push completion still verify exactly once.
    let entries: Vec<(String, Option<PresignedGetJson>)> =
        futures::stream::iter(req.pack_ids.into_iter().map(|pack_id| {
            let storage = Arc::clone(&storage);
            let repo = repo.clone();
            let repo_path = repo_path.clone();
            let state = Arc::clone(&state);
            async move {
                // An unverified pack still gets a URL. See the block comment on
                // this handler for the measurement that changed this.
                //
                // Read-only check, no waiting. This is the same predicate
                // `ensure_pack_verified_for_presign` uses for its fast path.
                let already_verified = {
                    let unverified = state.unverified_packs.read().await;
                    !unverified.get(&repo).is_some_and(|s| s.contains(&pack_id))
                };

                if !already_verified {
                    // Kick verification off and DO NOT await it — that wait is
                    // what failed ga46, and withholding the URL while it ran is
                    // what cost 12 hours on the 16 GB corpus. Verification still
                    // runs, still quarantines via `evict_pack_entries`; it just
                    // no longer decides whether this client gets a URL.
                    //
                    // Detached rather than inline: the request must not own work
                    // whose duration is set by the bucket. The verify cell
                    // dedupes, so a burst of 32 pack_ids and a racing push
                    // completion still produce one verification per pack.
                    tokio::spawn({
                        let state = Arc::clone(&state);
                        let repo = repo.clone();
                        let repo_path = repo_path.clone();
                        let storage = Arc::clone(&storage);
                        let pack_id = pack_id.clone();
                        async move {
                            let _ = ensure_pack_verified_for_presign(
                                &state, &repo_path, &repo, &storage, &pack_id,
                            )
                            .await;
                        }
                    });
                    tracing::debug!(
                        repo = %repo,
                        pack = %pack_id,
                        "presign_pack_downloads: pack not yet verified; minting anyway and \
                         verifying in the background (the client BLAKE3-verifies every chunk \
                         it stores, on this path and the proxy path alike)"
                    );
                    // fall through and mint
                }
                let key = format!("packs/{}", pack_id);
                let entry = match storage.presign_get(&key, ttl).await {
                    Ok(Some(p)) => Some(PresignedGetJson {
                        url: p.url,
                        headers: p.headers,
                        method: "GET".to_string(),
                        expires_in_secs: p.expires_in_secs,
                    }),
                    Ok(None) => None,
                    Err(e) => {
                        tracing::warn!(
                            repo = %repo,
                            pack = %pack_id,
                            err = %e,
                            "presign_get failed for pack download"
                        );
                        None
                    }
                };
                (pack_id, entry)
            }
        }))
        .buffer_unordered(presign_concurrency)
        .collect()
        .await;

    Ok(Json(entries.into_iter().collect()))
}

#[derive(serde::Deserialize)]
pub struct VerifyObjectsRequest {
    oids: Vec<String>,
    /// Delete invalid loose objects so a follow-up re-push isn't skipped by
    /// `odb.write`'s exists()-dedup (QA-013 object repair).
    #[serde(default)]
    evict_invalid: bool,
}

#[derive(serde::Serialize)]
pub struct VerifyObjectsResponse {
    invalid: Vec<String>,
    evicted: Vec<String>,
}

/// POST /:repo/objects/verify-integrity — read + BLAKE3 re-hash whole objects
/// (commits/trees/blobs) through the server's ODB. Complements the chunk-level
/// verify above: `push --repair` needs this for blobs stored un-chunked, which
/// the chunk-manifest walk never sees (CHK20's poisoned object was one).
///
/// Chunked blobs whose chunks live only in cloud packs are read through
/// `handlers::packed_read::CloudPackChunkSource` (#112). With
/// eviction on, such a blob is never deleted; only the pack entries proven
/// corrupt are evicted. The stream stops at a blob's first bad chunk, so one
/// run may find only some of its corrupt entries; the chunk-level verify that
/// repair runs next checks every chunk.
pub async fn verify_object_integrity(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<VerifyObjectsRequest>,
) -> Result<Json<VerifyObjectsResponse>, StatusCode> {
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
    let odb = std::sync::Arc::new(get_or_init_odb(&state, &repo_path).await?);
    // #112: a default push leaves a large file's chunks only inside cloud
    // packs, which the ODB cannot see. The pack index is lazy, so load it once
    // before any blob asks for a packed chunk.
    if !state.pack_index.read().await.contains_key(&repo) {
        crate::handlers::load_jsonl_index(&state, &repo, &repo_path).await?;
    }
    let storage = get_or_init_storage(&state, &repo_path).await?;
    let compressor = std::sync::Arc::new(crate::handlers::repo_compressor(&state, &repo_path)?);

    struct Checked {
        oid_hex: String,
        ok: bool,
        chunked: bool,
        /// Pack entries found corrupt while reading this blob (#112).
        corrupt: Vec<(String, PackLoc)>,
    }

    let checked: Vec<Checked> = futures::stream::iter(req.oids)
        .map(|oid_hex| {
            let odb = std::sync::Arc::clone(&odb);
            let state = Arc::clone(&state);
            let repo = repo.clone();
            let storage = Arc::clone(&storage);
            let compressor = Arc::clone(&compressor);
            async move {
                let Ok(oid) = takewhale_versioning::Oid::from_hex(&oid_hex) else {
                    return Checked {
                        oid_hex,
                        ok: false,
                        chunked: false,
                        corrupt: Vec::new(),
                    };
                };
                // Chunked blobs can be far larger than RAM: stream them into a
                // sink; `stream_object_to_with_source` checks every chunk and
                // the whole-object hash against the oid. Chunks that live only
                // in a cloud pack come from the source, one per blob so its
                // corrupt entries belong to this blob alone.
                if matches!(odb.is_chunked(&oid).await, Ok(true)) {
                    let source = Arc::new(crate::handlers::packed_read::CloudPackChunkSource::new(
                        state, repo, storage, compressor,
                    ));
                    let as_source: Arc<dyn takewhale_versioning::ChunkSource> = source.clone();
                    let ok = odb
                        .stream_object_to_with_source(&oid, &mut tokio::io::sink(), Some(as_source))
                        .await
                        .is_ok();
                    let corrupt = if ok {
                        Vec::new()
                    } else {
                        source.corrupt_entries()
                    };
                    return Checked {
                        oid_hex,
                        ok,
                        chunked: true,
                        corrupt,
                    };
                }
                let ok = matches!(
                    odb.read(&oid).await,
                    Ok(data) if blake3::hash(&data).to_hex().to_string() == oid_hex
                );
                Checked {
                    oid_hex,
                    ok,
                    chunked: false,
                    corrupt: Vec::new(),
                }
            }
        })
        .buffer_unordered(20)
        .collect()
        .await;

    let evict_enabled = req.evict_invalid
        && std::env::var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES")
            .as_deref()
            .unwrap_or("1")
            != "0";

    let invalid: Vec<String> = checked
        .iter()
        .filter(|c| !c.ok)
        .map(|c| c.oid_hex.clone())
        .collect();

    let mut evicted = Vec::new();
    if evict_enabled {
        // Whole objects stored un-chunked: drop the loose copy so the
        // re-push isn't skipped by `odb.write`'s exists()-dedup (QA-013).
        for c in checked.iter().filter(|c| !c.ok && !c.chunked) {
            if let Ok(oid) = takewhale_versioning::Oid::from_hex(&c.oid_hex) {
                match odb.delete_object(&oid).await {
                    Ok(()) => evicted.push(c.oid_hex.clone()),
                    Err(e) => {
                        tracing::warn!(oid = %c.oid_hex, error = %e, "Failed to evict invalid object")
                    }
                }
            }
        }

        // Chunked blobs (#112): deleting the blob's oid removes nothing, so
        // evict only the pack entries proven corrupt. An entry that could not
        // be read or checked was never recorded, so it is never evicted.
        let mut by_pack: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
            Default::default();
        for c in checked.iter().filter(|c| !c.ok && c.chunked) {
            for (chunk, loc) in &c.corrupt {
                by_pack
                    .entry(loc.pack_oid.clone())
                    .or_default()
                    .insert(chunk.clone());
            }
        }
        let mut evicted_chunks = std::collections::HashSet::new();
        for (pack_oid, chunks) in by_pack {
            let chunks: Vec<String> = chunks.into_iter().collect();
            match crate::handlers::evict_pack_entries(&state, &repo_path, &repo, &pack_oid, &chunks)
                .await
            {
                Ok(()) => evicted_chunks.extend(chunks),
                Err(e) => tracing::warn!(
                    pack = %pack_oid,
                    error = ?e,
                    "Failed to evict corrupt pack entries"
                ),
            }
        }
        for c in checked.iter().filter(|c| !c.ok && c.chunked) {
            if c.corrupt
                .iter()
                .any(|(chunk, _)| evicted_chunks.contains(chunk))
            {
                evicted.push(c.oid_hex.clone());
            }
        }
    }

    tracing::debug!(
        repo = %repo,
        invalid_count = invalid.len(),
        evicted_count = evicted.len(),
        "Object integrity verified"
    );
    Ok(Json(VerifyObjectsResponse { invalid, evicted }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes access to `TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES` across the
    /// tests below — env vars are process-global and tests run concurrently
    /// under `#[tokio::test]` in the same binary.
    static EVICT_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Writes one packed chunk whose compressed bytes are corrupted — it will
    /// not decompress back to content matching its claimed chunk id — and
    /// registers it in both the in-memory pack_index and the persisted JSONL
    /// manifest, mirroring what `complete_pack` writes for a real pack.
    /// Returns the chunk's claimed (now-invalid) id.
    async fn write_corrupt_pack_entry(
        state: &AppState,
        storage: &LocalBackend,
        repo: &str,
        repo_path: &std::path::Path,
        pack_oid: &str,
    ) -> String {
        let content = b"the quick brown fox jumps over the lazy dog".to_vec();
        let chunk_id = blake3::hash(&content).to_hex().to_string();
        let compressor = SmartCompressor::new();
        let mut compressed = compressor.compress(&content).expect("compress");
        // Corrupt the compressed payload so decompress() no longer round-trips
        // to content whose BLAKE3 matches chunk_id (or fails to decompress).
        let last = compressed.len() - 1;
        compressed[last] ^= 0xFF;

        // [type:1][size:4] pack entry header — server only skips these bytes,
        // content is irrelevant here.
        let mut pack_bytes = vec![0u8; 5];
        pack_bytes.extend_from_slice(&compressed);

        let pack_key = format!("packs/{}", pack_oid);
        storage.put(&pack_key, &pack_bytes).await.expect("put pack");

        let loc = PackLoc {
            pack_oid: pack_oid.to_string(),
            offset: 0,
            length: pack_bytes.len() as u32,
            compressed_hash: None,
        };
        {
            let mut idx = state.pack_index.write().await;
            idx.entry(repo.to_string())
                .or_default()
                .insert(chunk_id.clone(), loc);
        }

        let shard = &pack_oid[..2];
        let manifest_dir = repo_path.join(".takewhale").join("packs").join(shard);
        tokio::fs::create_dir_all(&manifest_dir).await.unwrap();
        let line = PackIndexLine {
            chunk_oid: chunk_id.clone(),
            pack_oid: pack_oid.to_string(),
            offset: 0,
            length: pack_bytes.len() as u32,
            compressed_hash: None,
        };
        let jsonl = format!("{}\n", serde_json::to_string(&line).unwrap());
        tokio::fs::write(manifest_dir.join(format!("{}.jsonl", pack_oid)), jsonl)
            .await
            .unwrap();

        chunk_id
    }

    #[tokio::test]
    async fn verify_detects_invalid_packed_chunk_and_evicts() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES"); // default: enabled

        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let storage = LocalBackend::new(repo_path.join(".takewhale"))
            .await
            .expect("local backend");
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let chunk_id =
            write_corrupt_pack_entry(&state, &storage, &repo, &repo_path, "deadbeef00").await;

        let req = VerifyIntegrityRequest {
            chunk_ids: vec![chunk_id.clone()],
            evict_invalid: true,
        };
        let resp = verify_chunk_integrity(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(req),
        )
        .await
        .expect("handler ok")
        .0;

        assert_eq!(resp.invalid, vec![chunk_id.clone()]);
        assert_eq!(resp.evicted, vec![chunk_id.clone()]);

        // Evicted from the in-memory index.
        {
            let idx = state.pack_index.read().await;
            assert!(idx.get(&repo).unwrap().get(&chunk_id).is_none());
        }

        // Evicted from the persisted JSONL manifest too.
        let manifest_path = repo_path
            .join(".takewhale")
            .join("packs")
            .join("de")
            .join("deadbeef00.jsonl");
        let content = tokio::fs::read_to_string(&manifest_path).await.unwrap();
        assert!(!content.contains(&chunk_id));
    }

    #[tokio::test]
    async fn verify_reports_only_when_eviction_disabled_by_knob() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::set_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES", "0");

        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let storage = LocalBackend::new(repo_path.join(".takewhale"))
            .await
            .expect("local backend");
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let chunk_id =
            write_corrupt_pack_entry(&state, &storage, &repo, &repo_path, "cafebabe00").await;

        let req = VerifyIntegrityRequest {
            chunk_ids: vec![chunk_id.clone()],
            evict_invalid: true,
        };
        let resp = verify_chunk_integrity(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(req),
        )
        .await
        .expect("handler ok")
        .0;

        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");

        // Still reported invalid, but report-only: nothing evicted.
        assert_eq!(resp.invalid, vec![chunk_id.clone()]);
        assert!(resp.evicted.is_empty());

        let idx = state.pack_index.read().await;
        assert!(idx.get(&repo).unwrap().get(&chunk_id).is_some());
    }

    /// #112 fixture: a chunked blob whose chunks live ONLY in one cloud pack,
    /// the default push layout. The chunks are registered in `pack_index` and
    /// the pack's JSONL manifest exactly as `complete_pack` would, and the
    /// blob's chunk manifest is stored in the server ODB. Chunk `corrupt`, if
    /// any, has its last compressed byte flipped inside the pack.
    async fn write_cloud_packed_blob(
        state: &AppState,
        storage: &dyn StorageBackend,
        repo: &str,
        repo_path: &std::path::Path,
        pack_oid: &str,
        corrupt: Option<usize>,
    ) -> (String, Vec<String>) {
        use takewhale_versioning::chunking::{ChunkManifest, ChunkRef, ChunkType, CodecHint};
        let parts: [&[u8]; 2] = [
            b"first chunk of a large media file, packed in the cloud",
            b"second chunk of the same file, in the same cloud pack",
        ];
        let compressor = SmartCompressor::new();
        let mut pack_bytes = Vec::new();
        let mut locs = Vec::new();
        let mut refs = Vec::new();
        let mut offset_in_file = 0u64;
        for (i, part) in parts.iter().enumerate() {
            let id = takewhale_versioning::Oid::hash(part);
            let mut compressed = compressor.compress(part).expect("compress");
            if corrupt == Some(i) {
                let last = compressed.len() - 1;
                compressed[last] ^= 0xFF;
            }
            let offset = pack_bytes.len() as u64;
            pack_bytes.extend_from_slice(&[0u8; 5]);
            pack_bytes.extend_from_slice(&compressed);
            locs.push((
                id.to_hex(),
                PackLoc {
                    pack_oid: pack_oid.to_string(),
                    offset,
                    length: (5 + compressed.len()) as u32,
                    compressed_hash: None,
                },
            ));
            refs.push(ChunkRef {
                id,
                offset: offset_in_file,
                size: part.len(),
                chunk_type: ChunkType::Generic,
                codec_hint: CodecHint::default(),
            });
            offset_in_file += part.len() as u64;
        }
        storage
            .put(&format!("packs/{pack_oid}"), &pack_bytes)
            .await
            .expect("put pack");

        let mut jsonl = String::new();
        {
            let mut idx = state.pack_index.write().await;
            let repo_idx = idx.entry(repo.to_string()).or_default();
            for (id, loc) in &locs {
                repo_idx.insert(id.clone(), loc.clone());
                let line = PackIndexLine {
                    chunk_oid: id.clone(),
                    pack_oid: loc.pack_oid.clone(),
                    offset: loc.offset,
                    length: loc.length,
                    compressed_hash: None,
                };
                jsonl.push_str(&serde_json::to_string(&line).unwrap());
                jsonl.push('\n');
            }
        }
        let manifest_dir = repo_path
            .join(".takewhale")
            .join("packs")
            .join(&pack_oid[..2]);
        tokio::fs::create_dir_all(&manifest_dir).await.unwrap();
        tokio::fs::write(manifest_dir.join(format!("{pack_oid}.jsonl")), jsonl)
            .await
            .unwrap();

        let whole: Vec<u8> = parts.concat();
        let oid = takewhale_versioning::Oid::hash(&whole);
        let manifest = ChunkManifest {
            chunks: refs,
            total_size: whole.len() as u64,
            filename: None,
        };
        let odb = get_or_init_odb(state, repo_path).await.unwrap();
        odb.put_manifest(&oid, &manifest).await.unwrap();
        (oid.to_hex(), locs.into_iter().map(|(id, _)| id).collect())
    }

    /// A served repo whose storage is the one the handlers use, so pack
    /// objects land under the repo's namespace exactly as a push puts them.
    async fn cloud_pack_repo() -> (
        tempfile::TempDir,
        String,
        std::path::PathBuf,
        Arc<dyn StorageBackend>,
        Arc<AppState>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("repo storage");
        (tmp, repo, repo_path, storage, state)
    }

    async fn verify_objects(
        state: &Arc<AppState>,
        repo: &str,
        oids: Vec<String>,
        evict_invalid: bool,
    ) -> VerifyObjectsResponse {
        verify_object_integrity(
            Path(repo.to_string()),
            State(Arc::clone(state)),
            None,
            Json(VerifyObjectsRequest {
                oids,
                evict_invalid,
            }),
        )
        .await
        .expect("handler ok")
        .0
    }

    /// #112 acceptance 1: chunks that live only in a cloud pack are healthy.
    #[tokio::test]
    async fn verify_objects_passes_blob_whose_chunks_are_only_in_a_cloud_pack() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (blob, _) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            None,
        )
        .await;

        let resp = verify_objects(&state, &repo, vec![blob], true).await;
        assert!(
            resp.invalid.is_empty(),
            "healthy packed blob reported invalid: {:?}",
            resp.invalid
        );
        assert!(resp.evicted.is_empty());
    }

    /// #112: after a restart the pack index is empty and only loaded lazily.
    /// `push --repair` may be the first request to touch the repo, so verify
    /// must load the JSONL manifests itself before it reads any packed chunk;
    /// otherwise every cloud-packed blob looks broken again.
    #[tokio::test]
    async fn verify_objects_loads_a_cold_pack_index_before_reading() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (blob, chunks) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            None,
        )
        .await;
        // Simulate a restart: the manifests stay on disk, memory is empty.
        state.pack_index.write().await.remove(&repo);

        let resp = verify_objects(&state, &repo, vec![blob], true).await;
        assert!(
            resp.invalid.is_empty(),
            "healthy packed blob reported invalid on a cold index: {:?}",
            resp.invalid
        );
        assert!(resp.evicted.is_empty());
        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo).expect("verify must load the index");
        assert!(chunks.iter().all(|c| repo_idx.contains_key(c)));
    }

    /// #112 acceptance 2: a corrupt packed chunk is reported, and with eviction
    /// on, exactly that pack entry goes. Its healthy neighbour stays.
    #[tokio::test]
    async fn verify_objects_evicts_only_the_corrupt_packed_chunk() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (blob, chunks) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            Some(1),
        )
        .await;
        let (good, bad) = (&chunks[0], &chunks[1]);

        let resp = verify_objects(&state, &repo, vec![blob.clone()], true).await;
        assert_eq!(resp.invalid, vec![blob.clone()]);
        assert_eq!(resp.evicted, vec![blob]);

        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo).unwrap();
        assert!(
            repo_idx.get(bad).is_none(),
            "corrupt chunk must leave the index"
        );
        assert!(repo_idx.get(good).is_some(), "healthy chunk must stay");
        drop(idx);
        let manifest =
            tokio::fs::read_to_string(repo_path.join(".takewhale/packs/ab/ab12cd34ef.jsonl"))
                .await
                .unwrap();
        assert!(!manifest.contains(bad.as_str()));
        assert!(manifest.contains(good.as_str()));
    }

    /// #112: a pack that can't be read says nothing about its bytes. Report the
    /// blob, but evict nothing.
    #[tokio::test]
    async fn verify_objects_never_evicts_when_the_pack_is_unreadable() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (blob, chunks) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            None,
        )
        .await;
        storage.delete("packs/ab12cd34ef").await.unwrap();

        let resp = verify_objects(&state, &repo, vec![blob.clone()], true).await;
        assert_eq!(resp.invalid, vec![blob]);
        assert!(
            resp.evicted.is_empty(),
            "unreadable is not corrupt: {:?}",
            resp.evicted
        );
        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo).unwrap();
        assert!(chunks.iter().all(|c| repo_idx.contains_key(c)));
    }

    /// A backend whose ranged reads come back one byte short with no error,
    /// as some cloud SDKs allow.
    #[derive(Debug)]
    struct ShortRanges(Arc<dyn StorageBackend>);

    #[async_trait::async_trait]
    impl StorageBackend for ShortRanges {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.0.get(key).await
        }
        async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
            let mut bytes = self.0.get_range(key, offset, len).await?;
            bytes.pop();
            Ok(bytes)
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.0.put(key, data).await
        }
        async fn exists(&self, key: &str) -> anyhow::Result<bool> {
            self.0.exists(key).await
        }
        async fn delete(&self, key: &str) -> anyhow::Result<()> {
            self.0.delete(key).await
        }
        async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
            self.0.list_objects(prefix).await
        }
        async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
            self.0.head(key).await
        }
    }

    /// #112 review: a short read says nothing about the bytes in the pack, so
    /// it must never evict the entry.
    #[tokio::test]
    async fn verify_objects_never_evicts_on_a_short_read() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (blob, chunks) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            None,
        )
        .await;
        state
            .storage_backends
            .write()
            .await
            .insert(repo_path.clone(), Arc::new(ShortRanges(storage)));

        let resp = verify_objects(&state, &repo, vec![blob.clone()], true).await;
        assert_eq!(resp.invalid, vec![blob]);
        assert!(
            resp.evicted.is_empty(),
            "a short read is not corruption: {:?}",
            resp.evicted
        );
        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo).unwrap();
        assert!(chunks.iter().all(|c| repo_idx.contains_key(c)));
    }

    /// #112 review: eviction names the pack it found corrupt. If the chunk has
    /// since been registered in another pack, that newer entry must stay.
    #[tokio::test]
    async fn evict_pack_entries_keeps_an_entry_that_moved_to_another_pack() {
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (_blob, chunks) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            None,
        )
        .await;
        let moved = &chunks[0];
        state
            .pack_index
            .write()
            .await
            .get_mut(&repo)
            .unwrap()
            .get_mut(moved)
            .unwrap()
            .pack_oid = "cd56ef7890".to_string();

        crate::handlers::evict_pack_entries(&state, &repo_path, &repo, "ab12cd34ef", &chunks)
            .await
            .unwrap();

        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo).unwrap();
        assert_eq!(
            repo_idx.get(moved).map(|l| l.pack_oid.as_str()),
            Some("cd56ef7890"),
            "the entry in the newer pack must survive"
        );
        assert!(
            repo_idx.get(&chunks[1]).is_none(),
            "the old pack's entry still goes"
        );
    }

    /// #112 review, the branch with no manifest on disk: eviction still drops
    /// only the entries that point into the evicted pack.
    #[tokio::test]
    async fn evict_pack_entries_without_a_manifest_keeps_an_entry_that_moved() {
        let (_tmp, repo, repo_path, storage, state) = cloud_pack_repo().await;
        let (_blob, chunks) = write_cloud_packed_blob(
            &state,
            storage.as_ref(),
            &repo,
            &repo_path,
            "ab12cd34ef",
            None,
        )
        .await;
        tokio::fs::remove_file(repo_path.join(".takewhale/packs/ab/ab12cd34ef.jsonl"))
            .await
            .unwrap();
        let moved = &chunks[0];
        state
            .pack_index
            .write()
            .await
            .get_mut(&repo)
            .unwrap()
            .get_mut(moved)
            .unwrap()
            .pack_oid = "cd56ef7890".to_string();

        crate::handlers::evict_pack_entries(&state, &repo_path, &repo, "ab12cd34ef", &chunks)
            .await
            .unwrap();

        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo).unwrap();
        assert_eq!(
            repo_idx.get(moved).map(|l| l.pack_oid.as_str()),
            Some("cd56ef7890"),
            "the entry in the newer pack must survive"
        );
        assert!(
            repo_idx.get(&chunks[1]).is_none(),
            "the old pack's entry still goes"
        );
    }

    /// #138 pinned `ObjectDatabase::write` to write-once (`put_new`). Whole-object
    /// repair still works because verify-with-evict deletes the corrupt loose
    /// object first, so the re-uploaded pack entry lands on an absent key.
    #[tokio::test]
    async fn evict_then_write_replaces_corrupt_whole_object() {
        let _guard = EVICT_ENV_LOCK.lock().await;
        takewhale_test_utils::remove_var("TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES");

        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let storage = LocalBackend::new(repo_path.join(".takewhale"))
            .await
            .expect("local backend");
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        let good = b"whole object that repair must restore".to_vec();
        let oid = takewhale_versioning::Oid::hash(&good);
        let hex = oid.to_hex();
        storage
            .put(&hex, b"corrupt bytes at the object key")
            .await
            .unwrap();

        let resp = verify_object_integrity(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(VerifyObjectsRequest {
                oids: vec![hex.clone()],
                evict_invalid: true,
            }),
        )
        .await
        .expect("handler ok")
        .0;
        assert_eq!(resp.invalid, vec![hex.clone()]);
        assert_eq!(resp.evicted, vec![hex.clone()]);

        // What `POST /objects/pack` does for each pack entry.
        let odb = get_or_init_odb(&state, &repo_path).await.unwrap();
        odb.write(takewhale_versioning::ObjectType::Blob, &good)
            .await
            .unwrap();
        odb.clear_cache().await;
        assert_eq!(odb.read(&oid).await.unwrap(), good);
    }
}

#[cfg(test)]
mod complete_chunk_uploads_content_verification_tests {
    use super::*;

    /// Store a loose chunk at `chunks/<claimed_id>` whose content does NOT
    /// hash to `claimed_id` — simulates the presigned-upload hole this
    /// layer closes: bytes landed directly in the bucket (or were corrupted
    /// out-of-band) without ever passing through server-side content checks.
    async fn write_corrupt_loose_chunk(storage: &dyn StorageBackend, claimed_id: &str) {
        let content = b"real content that does not match claimed_id".to_vec();
        let compressor = SmartCompressor::new();
        let compressed = compressor.compress(&content).expect("compress");
        let key = format!("chunks/{}", claimed_id);
        storage
            .put(&key, &compressed)
            .await
            .expect("put corrupt loose chunk");
    }

    #[tokio::test]
    async fn complete_reports_corrupted_chunk_as_missing_when_verification_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        // Opt in explicitly. Content verification defaults to OFF (see
        // `ServerConfig::verify_content_on_complete` for the measured reason), so a
        // test that wants it must ask for it — exactly as an operator must. This
        // assertion used to read "AppState::new must default content verification ON",
        // which was the test depending on an implicit default rather than stating its
        // own precondition.
        let state =
            Arc::new(AppState::new(tmp.path().to_path_buf()).with_verify_chunks_on_complete(true));
        assert!(
            state.verify_chunks_on_complete,
            "this test requires content verification enabled"
        );

        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let claimed_id = blake3::hash(b"a completely different payload")
            .to_hex()
            .to_string();
        write_corrupt_loose_chunk(storage.as_ref(), &claimed_id).await;

        let req = CompleteUploadRequest {
            chunk_ids: vec![claimed_id.clone()],
        };
        let resp = complete_chunk_uploads(Path(repo), State(Arc::clone(&state)), None, Json(req))
            .await
            .expect("handler ok")
            .0;

        assert_eq!(
            resp.missing,
            vec![claimed_id],
            "corrupted chunk must be reported missing so the client re-uploads it"
        );
    }

    #[tokio::test]
    async fn complete_does_not_report_corrupted_chunk_when_verification_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let mut state = AppState::new(tmp.path().to_path_buf());
        state.verify_chunks_on_complete = false;
        let state = Arc::new(state);

        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let claimed_id = blake3::hash(b"a completely different payload")
            .to_hex()
            .to_string();
        write_corrupt_loose_chunk(storage.as_ref(), &claimed_id).await;

        let req = CompleteUploadRequest {
            chunk_ids: vec![claimed_id.clone()],
        };
        let resp = complete_chunk_uploads(Path(repo), State(Arc::clone(&state)), None, Json(req))
            .await
            .expect("handler ok")
            .0;

        assert!(
            resp.missing.is_empty(),
            "with verification disabled the completion check must fall back to \
             existence-only (head), proving the knob actually does something"
        );
    }
}

/// `ensure_pack_verified_for_presign` runs full-pack content verification for
/// a pack still pending it, and deduplicates concurrent verifications of the
/// same pack. Since 2026-09-15 its result no longer gates whether a presigned
/// URL is minted (see the block comment on `presign_pack_downloads`); it is the
/// shared entry point for verifying-and-quarantining a pack, and the dedupe is
/// what stops a burst of pack_ids from each pulling the whole pack over the WAN.
#[cfg(test)]
mod presign_pack_downloads_verification_tests {
    use super::*;

    /// Wraps a real backend and counts calls to `get_streaming_range` — the
    /// only storage method `pack_entries_failing_content_verification`
    /// (repo.rs) calls, once per manifest entry per verification pass. Lets
    /// the concurrency test below prove exactly ONE verification ran instead
    /// of one per concurrent caller.
    #[derive(Debug)]
    struct CountingBackend {
        inner: Arc<dyn StorageBackend>,
        verify_reads: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for CountingBackend {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        /// Mints a fake URL. The local backend returns `None` here, which made an
        /// earlier handler-level test vacuous: the pack mapped to `None` whether or
        /// not the gate fired, so bypassing the gate still passed. A test double
        /// that CAN presign is what makes "did not mint" a real assertion.
        async fn presign_get(
            &self,
            key: &str,
            ttl: std::time::Duration,
        ) -> anyhow::Result<Option<takewhale_storage::PresignedDownload>> {
            Ok(Some(takewhale_storage::PresignedDownload {
                url: format!("https://test.invalid/{key}"),
                headers: Vec::new(),
                expires_in_secs: ttl.as_secs(),
            }))
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.inner.put(key, data).await
        }
        async fn exists(&self, key: &str) -> anyhow::Result<bool> {
            self.inner.exists(key).await
        }
        async fn delete(&self, key: &str) -> anyhow::Result<()> {
            self.inner.delete(key).await
        }
        async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
            self.inner.list_objects(prefix).await
        }
        async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
            self.inner.head(key).await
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
            self.verify_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.get_streaming_range(key, range).await
        }
    }

    struct PackFixture {
        pack_bytes: Vec<u8>,
        manifest: Vec<ManifestEntry>,
    }

    /// Builds a well-formed two-chunk pack — same shape as
    /// `complete_pack_content_verification_tests::build_valid_pack` in
    /// repo.rs (kept separate: that one is private to repo.rs's test mod).
    fn build_valid_pack() -> PackFixture {
        let compressor = SmartCompressor::new();
        let contents: [&[u8]; 2] = [
            b"the quick brown fox jumps over the lazy dog",
            b"a second, different chunk of content in the same pack",
        ];
        let mut pack_bytes = Vec::new();
        let mut manifest = Vec::new();
        for content in contents {
            let chunk_id = blake3::hash(content).to_hex().to_string();
            let compressed = compressor.compress(content).expect("compress");
            let offset = pack_bytes.len() as u64;
            pack_bytes.extend_from_slice(&[0u8; 5]);
            pack_bytes.extend_from_slice(&compressed);
            let length = (5 + compressed.len()) as u32;
            manifest.push(ManifestEntry {
                chunk_oid: chunk_id,
                offset,
                length,
                compressed_hash: None,
            });
            // One padding byte after every entry. Adjacent entries share a single
            // ranged read per verification pass, which would make one pass and
            // the old "two passes" both small numbers; a gap keeps one pass at
            // one read PER ENTRY so a duplicated pass is unmistakable.
            pack_bytes.push(0);
        }
        PackFixture {
            pack_bytes,
            manifest,
        }
    }

    /// Ranged reads ONE verification pass issues for this layout: one per group
    /// of exactly-adjacent entries (the span rule in
    /// `pack_entries_failing_content_verification`, small packs being far under
    /// the span cap). Computed from the layout rather than hard-coded, so these
    /// dedup tests assert "exactly one PASS", not "exactly N reads".
    fn ranged_reads_per_pass(manifest: &[ManifestEntry]) -> usize {
        let mut sorted: Vec<&ManifestEntry> = manifest.iter().collect();
        sorted.sort_by_key(|e| e.offset);
        let mut spans = 0;
        let mut prev_end = None;
        for e in sorted {
            if prev_end != Some(e.offset) {
                spans += 1;
            }
            prev_end = Some(e.offset + e.length as u64);
        }
        spans
    }

    /// Same pack, but the second entry's compressed bytes are corrupted.
    fn build_pack_with_corrupted_entry() -> PackFixture {
        let mut fixture = build_valid_pack();
        let bad = &fixture.manifest[1];
        let data_end = (bad.offset + bad.length as u64) as usize;
        let last = data_end - 1;
        fixture.pack_bytes[last] ^= 0xFF;
        fixture
    }

    async fn setup(repo: &str) -> (tempfile::TempDir, Arc<AppState>, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join(repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        (tmp, state, repo_path)
    }

    /// Writes a pack's raw bytes into storage and its manifest to
    /// `.takewhale/packs/<shard>/<pack_oid>.jsonl` — the on-disk layout
    /// `complete_pack` produces and `read_pack_manifest` reads back.
    async fn write_pack_and_manifest(
        storage: &Arc<dyn StorageBackend>,
        repo_path: &std::path::Path,
        pack_oid: &str,
        fixture: &PackFixture,
    ) {
        storage
            .put(&format!("packs/{pack_oid}"), &fixture.pack_bytes)
            .await
            .expect("put pack");
        let shard = &pack_oid[..2];
        let manifest_dir = repo_path.join(".takewhale").join("packs").join(shard);
        tokio::fs::create_dir_all(&manifest_dir).await.unwrap();
        let mut jsonl = String::new();
        for e in &fixture.manifest {
            jsonl.push_str(&format!(
                "{{\"chunk_oid\":\"{}\",\"pack_oid\":\"{pack_oid}\",\"offset\":{},\"length\":{}}}\n",
                e.chunk_oid, e.offset, e.length
            ));
        }
        tokio::fs::write(manifest_dir.join(format!("{pack_oid}.jsonl")), jsonl)
            .await
            .unwrap();
    }

    async fn mark_unverified(state: &AppState, repo: &str, pack_oid: &str) {
        state
            .unverified_packs
            .write()
            .await
            .entry(repo.to_string())
            .or_default()
            .insert(pack_oid.to_string());
    }

    #[tokio::test]
    async fn verified_pack_mints_immediately_without_touching_disk() {
        let repo = "test-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        // No manifest on disk at all, and NOT marked unverified — the fast
        // path must return `true` without ever trying to read one.
        let pack_oid = "a".repeat(64);

        let ok =
            ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid).await;
        assert!(
            ok,
            "a pack absent from unverified_packs must be treated as already verified"
        );
    }

    #[tokio::test]
    async fn unverified_valid_pack_verifies_then_reports_mintable() {
        let repo = "test-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_valid_pack();
        let pack_oid = "b".repeat(64);
        write_pack_and_manifest(&storage, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let ok =
            ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid).await;
        assert!(
            ok,
            "a valid unverified pack must verify clean and be reported mintable"
        );
        assert!(
            !state
                .unverified_packs
                .read()
                .await
                .get(&repo)
                .is_some_and(|s| s.contains(&pack_oid)),
            "verification must clear the unverified marker"
        );
    }

    #[tokio::test]
    async fn unverified_corrupted_pack_does_not_mint() {
        let repo = "test-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_pack_with_corrupted_entry();
        let pack_oid = "c".repeat(64);
        write_pack_and_manifest(&storage, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let ok =
            ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid).await;
        assert!(
            !ok,
            "a pack with a corrupted entry must never be reported mintable, got true"
        );
    }

    /// G1. The unconditional `remove` that used to sit at the end of
    /// `ensure_pack_verified_for_presign` was a bug on the FAILURE path.
    ///
    /// When verification resolves `false` the pack stays in `unverified_packs`,
    /// so the function's fast path does not cover the next caller. Dropping the
    /// cell immediately meant the very next presign request started a whole
    /// fresh read-and-hash pass. A clone sends one presign request per batch —
    /// ga47's aws clone sent 25 — so a pack failing to verify on a sick link
    /// was re-read once per request, over the link that was already the reason
    /// it was failing.
    ///
    /// Retaining the resolved `false` briefly makes that burst coalesce.
    #[tokio::test]
    async fn a_failed_verification_is_retained_so_the_next_request_coalesces() {
        let repo = "retain-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");

        // No manifest on disk -> `read_pack_manifest` returns None and the
        // function resolves `false` without doing any I/O. The fast, boring
        // route to the failure path this test is about.
        let pack_oid = "1".repeat(64);
        mark_unverified(&state, &repo, &pack_oid).await;

        let ok =
            ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid).await;
        assert!(
            !ok,
            "a pack whose manifest cannot be read must not be mintable"
        );

        let key = (repo.clone(), pack_oid.clone());
        assert!(
            state.pack_verify_inflight.lock().await.contains_key(&key),
            "after resolving false the cell must be RETAINED, so the next presign              request coalesces onto it instead of starting another full pack read"
        );
    }

    /// The other half — and the half that stops "always retain" from being a
    /// passing implementation.
    ///
    /// Retention has to be CONDITIONAL. If a successful verification also kept
    /// its cell, the cached `true`/`false` would outlive the state it describes
    /// and the map would grow without bound. On success the fast path already
    /// covers every future caller, because the pack has left
    /// `unverified_packs`, so the cell must go immediately.
    #[tokio::test]
    async fn a_successful_verification_drops_its_cell_immediately() {
        let repo = "drop-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_valid_pack();
        let pack_oid = "2".repeat(64);
        write_pack_and_manifest(&storage, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let ok =
            ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid).await;
        assert!(ok, "a well-formed pack must verify clean");

        let key = (repo.clone(), pack_oid.clone());
        assert!(
            !state.pack_verify_inflight.lock().await.contains_key(&key),
            "a verified pack must release its cell at once; retaining it unconditionally              would grow the map without bound and cache a verdict past its usefulness"
        );
    }

    /// P1. `resume_pack_verification` used to spawn `verify_pack_in_background`
    /// directly, bypassing the in-flight cell that every other call site uses.
    /// A presign arriving while the startup sweep was still working could
    /// therefore start a SECOND full read-and-hash pass of the same pack —
    /// every entry pulled over the WAN twice. The 1-permit semaphore serialised
    /// the two passes but did not stop either doing the work.
    ///
    /// Whichever of the two registers the cell first, the other must join it.
    #[tokio::test]
    async fn startup_sweep_and_presign_verify_the_same_pack_exactly_once() {
        let repo = "sweep-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let base_storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let verify_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let storage: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
            inner: base_storage,
            verify_reads: Arc::clone(&verify_reads),
        });
        let fixture = build_valid_pack();
        let reads_per_pass = ranged_reads_per_pass(&fixture.manifest);
        let pack_oid = "3".repeat(64);
        write_pack_and_manifest(&storage, &repo_path, &pack_oid, &fixture).await;
        install_backend(&state, &repo_path, Arc::clone(&storage)).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        // The startup sweep, then a presign racing it — the ga-time shape.
        crate::handlers::repo::resume_pack_verification(&state, &repo_path, &repo, &pack_oid).await;
        let _ =
            ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid).await;

        // Let the sweep's spawned task settle, whichever way the race went.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let still_unverified = {
                let unverified = state.unverified_packs.read().await;
                unverified.get(&repo).is_some_and(|s| s.contains(&pack_oid))
            };
            if !still_unverified {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "verification never resolved"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let reads = verify_reads.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            reads, reads_per_pass,
            "the pack was read {reads} times for {reads_per_pass} entries — the sweep              and the presign each ran their own full pass instead of sharing one"
        );
    }

    #[tokio::test]
    async fn concurrent_presign_requests_verify_the_same_pack_exactly_once() {
        let repo = "test-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let base_storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let verify_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let storage: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
            inner: base_storage,
            verify_reads: Arc::clone(&verify_reads),
        });
        let fixture = build_valid_pack();
        let pack_oid = "d".repeat(64);
        write_pack_and_manifest(&storage, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let reads_per_pass = ranged_reads_per_pass(&fixture.manifest);
        let mut handles = Vec::new();
        for _ in 0..8 {
            let state = Arc::clone(&state);
            let repo_path = repo_path.clone();
            let repo = repo.clone();
            let storage = Arc::clone(&storage);
            let pack_oid = pack_oid.clone();
            handles.push(tokio::spawn(async move {
                ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid)
                    .await
            }));
        }
        for h in handles {
            assert!(
                h.await.unwrap(),
                "every concurrent caller must see the pack as mintable"
            );
        }

        assert_eq!(
            verify_reads.load(std::sync::atomic::Ordering::SeqCst),
            reads_per_pass,
            "8 concurrent presign requests for the same pack must trigger exactly ONE \
             verification pass ({reads_per_pass} reads), not one per caller"
        );
    }

    /// `complete_pack` and `ensure_pack_verified_for_presign` are two SEPARATE
    /// call sites into `verify_pack_in_background` (a push completing, and a
    /// clone racing that same push). Before both routed through
    /// `get_or_create_pack_verify_cell`, they each started their own
    /// independent verification pass for the same pack — a clone landing
    /// within seconds of the push it reads back (the common "push then pull"
    /// shape) paid for the WAN read-and-hash pass twice. This proves the two
    /// entry points now share one in-flight cell, the same way 8 concurrent
    /// presign callers already do above.
    #[tokio::test]
    async fn a_racing_push_completion_and_presign_verify_the_same_pack_exactly_once() {
        let repo = "test-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let base_storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let verify_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let storage: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
            inner: base_storage,
            verify_reads: Arc::clone(&verify_reads),
        });
        let fixture = build_valid_pack();
        let pack_oid = "e".repeat(64);
        write_pack_and_manifest(&storage, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let reads_per_pass = ranged_reads_per_pass(&fixture.manifest);

        // Simulates complete_pack's spawn: get-or-create the shared cell,
        // resolve it via verify_pack_in_background, then release the slot.
        let push_side = {
            let state = Arc::clone(&state);
            let repo_path = repo_path.clone();
            let repo = repo.clone();
            let storage = Arc::clone(&storage);
            let pack_oid = pack_oid.clone();
            let manifest = fixture.manifest.clone();
            tokio::spawn(async move {
                let key = (repo.clone(), pack_oid.clone());
                let cell = get_or_create_pack_verify_cell(&state, &key).await;
                let clean = *cell
                    .get_or_init(|| {
                        verify_pack_in_background(
                            Arc::clone(&state),
                            repo_path,
                            repo,
                            pack_oid,
                            storage,
                            manifest,
                        )
                    })
                    .await;
                state.pack_verify_inflight.lock().await.remove(&key);
                clean
            })
        };

        // The real presign entry point, racing the same pack.
        let presign_side = {
            let state = Arc::clone(&state);
            let repo_path = repo_path.clone();
            let repo = repo.clone();
            let storage = Arc::clone(&storage);
            let pack_oid = pack_oid.clone();
            tokio::spawn(async move {
                ensure_pack_verified_for_presign(&state, &repo_path, &repo, &storage, &pack_oid)
                    .await
            })
        };

        assert!(
            push_side.await.unwrap(),
            "push-side verification must find the pack clean"
        );
        assert!(
            presign_side.await.unwrap(),
            "the racing presign call must see the pack as mintable"
        );

        assert_eq!(
            verify_reads.load(std::sync::atomic::Ordering::SeqCst),
            reads_per_pass,
            "a push's own verification and a racing presign's verification of the SAME \
             pack must share one in-flight pass ({reads_per_pass} reads), not run it twice"
        );
    }

    /// The four tests above call `ensure_pack_verified_for_presign` DIRECTLY.
    /// They prove the helper is correct; they prove nothing about whether the
    /// handler actually calls it. Found by red-verification: sabotaging the
    /// call site in `presign_pack_downloads` to `if false && ...` left all four
    /// green while the gate did nothing in production — a unit-tested guard
    /// that is never invoked is not a guard.
    ///
    /// This test goes through the HANDLER, and asserts BOTH halves of the
    /// contract that replaced D3 on 2026-09-15:
    ///
    ///   1. an unverified pack IS minted a URL. Withholding it sent the client
    ///      down the per-chunk proxy — 4,073 requests against 155 packs on the
    ///      16 GB corpus — collapsing a clone to 0.2 MB/s and ~12 h.
    ///   2. verification still RUNS for that pack. This is the half a naive
    ///      edit drops, by deleting the detached spawn along with the early
    ///      return. Without it a pack stays unverified forever and its corrupt
    ///      entries are never quarantined — a silent, much worse regression
    ///      than the one being fixed, and invisible to (1) alone.
    ///
    /// Uses a VALID pack, deliberately. An earlier version of this test used a
    /// corrupted one and flaked ~50% of runs, which is worth recording because
    /// the cause was an invalid assertion, not a slow machine:
    ///
    ///   * a pack whose entries come back UNREADABLE is deliberately LEFT in
    ///     `unverified_packs` — "resolving it either way would be wrong"
    ///     (repo.rs, the `unreadable > 0` branch). So "left the set" is simply
    ///     not a signal that verification ran, for that class of pack.
    ///   * the unreadable-entry retry backs off `2^attempt` seconds — 2s then
    ///     4s — and the poll budget here was exactly 2s, landing on the
    ///     boundary.
    ///
    /// A valid pack resolves in one pass with no backoff, so both halves are
    /// deterministic. Minting for a CORRUPTED unverified pack — the scarier
    /// case — is asserted separately below.
    #[tokio::test]
    async fn handler_mints_for_unverified_pack_and_still_verifies() {
        let repo = "test-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let inner = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_valid_pack();
        let pack_oid = "d".repeat(64);
        write_pack_and_manifest(&inner, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        // Install a backend that CAN presign, so "did not mint" is a real
        // assertion rather than an artefact of the local backend never minting.
        let counting: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
            inner: Arc::clone(&inner),
            verify_reads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        {
            let mut backends = state.storage_backends.write().await;
            let canon = repo_path
                .canonicalize()
                .unwrap_or_else(|_| repo_path.clone());
            backends.insert(canon, Arc::clone(&counting));
            backends.insert(repo_path.clone(), counting);
        }

        let resp = presign_pack_downloads(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(PresignPackDownloadRequest {
                pack_ids: vec![pack_oid.clone()],
            }),
        )
        .await
        .expect("handler itself must succeed; any refusal is per-pack, not a 5xx");

        // Neutralise the presign LEASE. presign_pack_downloads now declares an
        // expected transfer (bytes implied by the pack count) so background
        // verification yields the link to it; for one pack that is ~32s, which
        // this test would otherwise sit through. The lease is covered by
        // handlers::repo::data_plane_quiet_tests — here it is noise.
        state
            .data_plane_activity
            .store(0, std::sync::atomic::Ordering::Relaxed);

        // (1) a URL was minted despite the pack being unverified.
        assert!(
            resp.0.get(&pack_oid).is_some_and(Option::is_some),
            "handler withheld a presigned URL for an unverified pack — that is the \
             behaviour that collapsed a 16 GB clone to 0.2 MB/s by diverting it onto \
             the per-chunk proxy path"
        );

        // (2) verification still ran for it. Bounded poll, so "the spawn was
        // dropped" fails the test instead of hanging. A VALID pack resolves in
        // one pass and leaves `unverified_packs`, so leaving the set is a sound
        // signal here (see the note above for why it is not, for a corrupted
        // one). Budget is 10s — far above the ~ms this needs, because the only
        // thing it must distinguish is "ran" from "never spawned".
        let mut verified = false;
        for _ in 0..1000 {
            {
                let unverified = state.unverified_packs.read().await;
                if !unverified.get(&repo).is_some_and(|s| s.contains(&pack_oid)) {
                    verified = true;
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            verified,
            "pack never left unverified_packs — presign_pack_downloads minted a URL but \
             stopped kicking off background verification, so corrupt entries would never \
             be quarantined"
        );
    }

    /// The scary case, and the one the pre-2026-09-15 gate existed for: a pack
    /// that is BOTH unverified AND corrupt still gets a URL.
    ///
    /// That is safe, and deliberately so. The server never sees pack bytes on
    /// the presigned path, so its read-back was never what protected the
    /// client's disk — the client's own checks are: `slice_verifies` refuses
    /// any slice it cannot match against the manifest's `compressed_hash`
    /// (fail-closed), and `put_compressed_chunk` refuses to store anything
    /// whose BLAKE3 is not the chunk_id the client itself asked for. A corrupt
    /// pack therefore costs one wasted download and falls back to per-chunk,
    /// which is precisely what the old gate forced on EVERY pack of every fresh
    /// push — 88 of 155 on the 16 GB corpus.
    ///
    /// Deliberately asserts ONLY the mint. Whether verification resolves is not
    /// assertable here: a pack with unreadable entries is intentionally left in
    /// `unverified_packs` rather than quarantined. Resolution is covered by the
    /// valid-pack test above.
    #[tokio::test]
    async fn handler_mints_even_for_a_corrupted_unverified_pack() {
        let repo = "corrupt-mint-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let inner = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_pack_with_corrupted_entry();
        let pack_oid = "d".repeat(64);
        write_pack_and_manifest(&inner, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        // A backend that CAN presign, so "minted" is a real assertion and not
        // an artefact of the local backend never minting anything.
        install_backend(
            &state,
            &repo_path,
            Arc::new(CountingBackend {
                inner: Arc::clone(&inner),
                verify_reads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            }),
        )
        .await;

        let resp = presign_pack_downloads(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(PresignPackDownloadRequest {
                pack_ids: vec![pack_oid.clone()],
            }),
        )
        .await
        .expect("handler itself must succeed; any refusal is per-pack, not a 5xx");

        assert!(
            resp.0.get(&pack_oid).is_some_and(Option::is_some),
            "handler withheld a URL for a corrupted unverified pack. Withholding is what \
             collapsed the 16 GB clone; the client's own slice_verifies + \
             put_compressed_chunk checks are what keep a corrupt pack from reaching disk"
        );
    }

    /// A backend whose verification reads stall, so the request-wide deadline
    /// is what decides the outcome rather than the work finishing.
    #[derive(Debug)]
    struct StallingBackend {
        inner: Arc<dyn StorageBackend>,
        delay: std::time::Duration,
    }

    #[async_trait::async_trait]
    impl StorageBackend for StallingBackend {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn presign_get(
            &self,
            key: &str,
            ttl: std::time::Duration,
        ) -> anyhow::Result<Option<takewhale_storage::PresignedDownload>> {
            Ok(Some(takewhale_storage::PresignedDownload {
                url: format!("https://test.invalid/{key}"),
                headers: Vec::new(),
                expires_in_secs: ttl.as_secs(),
            }))
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.inner.put(key, data).await
        }
        async fn exists(&self, key: &str) -> anyhow::Result<bool> {
            self.inner.exists(key).await
        }
        async fn delete(&self, key: &str) -> anyhow::Result<()> {
            self.inner.delete(key).await
        }
        async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
            self.inner.list_objects(prefix).await
        }
        async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
            self.inner.head(key).await
        }
        /// The one method verification calls per manifest entry. Stalling here
        /// is what a slow bucket looks like from this handler's point of view.
        async fn get_streaming_range(
            &self,
            key: &str,
            range: std::ops::Range<u64>,
        ) -> anyhow::Result<
            std::pin::Pin<
                Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
            >,
        > {
            tokio::time::sleep(self.delay).await;
            self.inner.get_streaming_range(key, range).await
        }
    }

    async fn install_backend(
        state: &Arc<AppState>,
        repo_path: &std::path::Path,
        backend: Arc<dyn StorageBackend>,
    ) {
        let mut backends = state.storage_backends.write().await;
        let canon = repo_path
            .canonicalize()
            .unwrap_or_else(|_| repo_path.to_path_buf());
        backends.insert(canon, Arc::clone(&backend));
        backends.insert(repo_path.to_path_buf(), backend);
    }

    /// ga46 (azure S5): the server logged `on_request` for this endpoint and
    /// never logged a response. The client gave up 300.005s later on its
    /// control-plane read timeout and the clone failed with
    /// `parity=False exit=1`, because inline D3 verification re-reads the whole
    /// pack out of the bucket while the client waits on a fixed 300s timer.
    ///
    /// The handler must ANSWER, whatever verification is doing. Stalling the
    /// backend for 30s must not stall the response.
    #[tokio::test]
    async fn handler_never_waits_for_verification() {
        let repo = "deadline-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let inner = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_valid_pack();
        let pack_oid = "e".repeat(64);
        write_pack_and_manifest(&inner, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        install_backend(
            &state,
            &repo_path,
            Arc::new(StallingBackend {
                inner: Arc::clone(&inner),
                delay: std::time::Duration::from_secs(30),
            }),
        )
        .await;

        let started = std::time::Instant::now();
        let resp = presign_pack_downloads(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(PresignPackDownloadRequest {
                pack_ids: vec![pack_oid.clone()],
            }),
        )
        .await
        .expect("handler must answer, not hang");
        let elapsed = started.elapsed();

        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "handler took {elapsed:?} against a backend stalling 30s; it must not wait              on verification at all (ga46 waited past the client's 300s)"
        );
        // Since 2026-09-15 the handler mints for an unverified pack rather than
        // withholding. Asserted against a backend whose verification reads stall
        // for 30s, which makes this the strongest available statement of the new
        // contract: minting is fully decoupled from verification, not merely
        // faster than it. (`StallingBackend::presign_get` returns immediately;
        // only its reads stall — so a slow mint here would be a real failure,
        // not an artefact of the double.)
        assert!(
            resp.0.get(&pack_oid).is_some_and(Option::is_some),
            "handler withheld a URL for an unverified pack while verification was \
             stalled — that is exactly the combination that diverted a 16 GB clone \
             onto the per-chunk proxy path and cost ~12 h"
        );
    }

    /// REWRITTEN 2026-09-15. This was "declining must be TEMPORARY" — the half
    /// that stopped "never mint anything" from being a passing implementation.
    /// The handler no longer declines, so that framing has no subject.
    ///
    /// What this test still uniquely covers, and
    /// what nothing else does, is the SEQUENCE through the handler: a request
    /// arriving while the pack is unverified mints; background verification
    /// resolves the pack out of `unverified_packs`; a later request still
    /// mints. The middle step is the one that catches an edit which drops the
    /// detached spawn — then the pack would stay unverified forever and its
    /// corrupt entries would never be quarantined.
    #[tokio::test]
    async fn first_and_later_requests_both_mint_and_verification_resolves_between() {
        let repo = "heals-repo".to_string();
        let (_tmp, state, repo_path) = setup(&repo).await;
        let inner = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let fixture = build_valid_pack();
        let pack_oid = "f".repeat(64);
        write_pack_and_manifest(&inner, &repo_path, &pack_oid, &fixture).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        install_backend(
            &state,
            &repo_path,
            Arc::new(CountingBackend {
                inner: Arc::clone(&inner),
                verify_reads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            }),
        )
        .await;

        let first = presign_pack_downloads(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(PresignPackDownloadRequest {
                pack_ids: vec![pack_oid.clone()],
            }),
        )
        .await
        .expect("handler must succeed");

        // Neutralise the presign LEASE. presign_pack_downloads now declares an
        // expected transfer (bytes implied by the pack count) so background
        // verification yields the link to it; for one pack that is ~32s, which
        // this test would otherwise sit through. The lease is covered by
        // handlers::repo::data_plane_quiet_tests — here it is noise.
        state
            .data_plane_activity
            .store(0, std::sync::atomic::Ordering::Relaxed);

        assert!(
            first.0.get(&pack_oid).is_some_and(Option::is_some),
            "first request must mint even though the pack is not verified yet — \
             withholding here is what sent 88 of 155 packs down the per-chunk proxy"
        );

        // Wait for the spawned verification to resolve, rather than sleeping a
        // fixed amount and hoping.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let still_unverified = {
                let unverified = state.unverified_packs.read().await;
                unverified.get(&repo).is_some_and(|s| s.contains(&pack_oid))
            };
            if !still_unverified {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "background verification never resolved — the handler mints but no longer \
                 drives verification, so corrupt entries would never be quarantined"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let second = presign_pack_downloads(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(PresignPackDownloadRequest {
                pack_ids: vec![pack_oid.clone()],
            }),
        )
        .await
        .expect("handler must succeed");
        assert!(
            second.0.get(&pack_oid).and_then(|e| e.as_ref()).is_some(),
            "once verified, the pack must mint — otherwise every clone stays on the              proxy path and the direct-to-bucket fast path is dead"
        );
    }
}

/// #131: a transient storage failure answers 503 WITH `Retry-After`, so the
/// client's `Retry::Safe` loop can tell "try again" from "this is broken".
#[cfg(test)]
mod retry_after_tests {
    use super::*;

    /// A backend whose storage endpoint is down.
    #[derive(Debug)]
    struct Unreachable(Arc<dyn StorageBackend>);

    #[async_trait::async_trait]
    impl StorageBackend for Unreachable {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.0.get(key).await
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.0.put(key, data).await
        }
        async fn exists(&self, key: &str) -> anyhow::Result<bool> {
            self.0.exists(key).await
        }
        async fn delete(&self, key: &str) -> anyhow::Result<()> {
            self.0.delete(key).await
        }
        async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
            self.0.list_objects(prefix).await
        }
        async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
            self.0.head(key).await
        }
        async fn create_presigned_mpu(
            &self,
            _key: &str,
            _size: u64,
            _ttl: std::time::Duration,
        ) -> anyhow::Result<Option<takewhale_storage::PresignedMpu>> {
            Err(anyhow::anyhow!("tcp connect error: connection refused"))
        }
    }

    #[tokio::test]
    async fn storage_unreachable_503_carries_retry_after() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "r".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let base = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        state
            .storage_backends
            .write()
            .await
            .insert(repo_path, Arc::new(Unreachable(base)));

        let resp = mpu_start(
            Path(repo),
            State(state),
            None,
            Json(MpuStartRequest {
                chunk_id: "a".repeat(64),
                chunk_size: 1024,
            }),
        )
        .await
        .into_response();

        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            resp.headers().get("retry-after").map(|v| v.as_bytes()),
            Some(&b"5"[..]),
            "a transient storage 503 must say when to come back"
        );
    }
}
