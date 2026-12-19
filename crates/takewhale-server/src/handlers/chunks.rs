// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

// ============================================================================
// Chunk Transfer Endpoints - For efficient large file push
// ============================================================================

/// POST /:repo/chunks/check - Check which chunks exist on remote
///
/// Request body: JSON array of chunk IDs (hex strings)
/// Response: JSON array of MISSING chunk IDs
pub async fn check_chunks_exist(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(chunk_ids): Json<Vec<String>>,
) -> Result<Json<Vec<String>>, StatusCode> {
    // Check write permission
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    tracing::debug!(repo = %repo, chunk_count = chunk_ids.len(), "Checking chunk existence");

    // Resolve repository path
    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        tracing::warn!(repo = %repo, "Repository not found");
        return Err(StatusCode::NOT_FOUND);
    }

    // Create storage backend
    let storage = get_or_init_storage(&state, &repo_path).await?;

    // Lazy-load pack index from JSONL if not yet warm (mirrors locate_chunks).
    {
        let idx = state.pack_index.read().await;
        if !idx.contains_key(&repo) {
            drop(idx);
            load_jsonl_index(&state, &repo, &repo_path).await?;
        }
    }

    // Build set of chunks stored in packs for this repo (pack-index-aware).
    let in_pack_set: std::collections::HashSet<String> = {
        let idx = state.pack_index.read().await;
        idx.get(&repo)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    };

    // Check chunks concurrently — up to 50 in-flight existence checks.
    // storage is Arc<dyn StorageBackend> (Send+Sync), cheap to clone.
    //
    // A chunk counts as "present" if any of:
    //   - `chunks/<id>` exists in storage (full chunk)
    //   - `chunk-deltas/<id>.meta` exists (delta sidecar)
    //   - chunk is recorded in the in-memory pack_index (pack-stored)
    let missing: Vec<String> = futures::stream::iter(chunk_ids)
        .map(|chunk_id_hex| {
            let storage = Arc::clone(&storage);
            let in_pack = in_pack_set.contains(&chunk_id_hex);
            async move {
                if in_pack {
                    return None;
                }
                let chunk_key = format!("chunks/{}", chunk_id_hex);
                let delta_meta_key = format!("chunk-deltas/{}.meta", chunk_id_hex);
                let (full, delta) = futures::future::join(
                    storage.exists(&chunk_key),
                    storage.exists(&delta_meta_key),
                )
                .await;
                let exists = matches!(full, Ok(true)) || matches!(delta, Ok(true));
                if exists {
                    None
                } else {
                    // `{:#}` not `{}`: the storage layer attaches the real cause with
                    // `.context()`, and plain Display prints only the outermost context —
                    // "Failed after 5 retries; last error follows" with nothing following.
                    if let Err(ref e) = full {
                        tracing::warn!(chunk = %chunk_id_hex, error = %format!("{e:#}"), "Error checking chunk (full)");
                    }
                    if let Err(ref e) = delta {
                        tracing::warn!(chunk = %chunk_id_hex, error = %format!("{e:#}"), "Error checking chunk (delta)");
                    }
                    Some(chunk_id_hex)
                }
            }
        })
        .buffer_unordered(50)
        .filter_map(|x| async { x })
        .collect()
        .await;

    tracing::debug!(
        repo = %repo,
        missing_count = missing.len(),
        "Chunk existence check complete"
    );

    Ok(Json(missing))
}

/// PUT /:repo/chunks/:chunk_id - Upload a single chunk
///
/// Request body: Raw compressed chunk data
pub async fn upload_chunk(
    Path((repo, chunk_id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Bytes,
) -> Result<StatusCode, StatusCode> {
    // Check write permission
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_valid_hex_id(&chunk_id) {
        tracing::warn!(repo = %repo, chunk_id = %chunk_id, "Rejecting upload_chunk: chunk_id is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    let upload_start = std::time::Instant::now();
    tracing::info!(
        repo = %repo,
        chunk_id = %chunk_id,
        size = body.len(),
        "PUT chunk"
    );

    // Resolve repository path
    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        tracing::warn!(repo = %repo, "Repository not found");
        return Err(StatusCode::NOT_FOUND);
    }

    // Create storage backend
    let storage = get_or_init_storage(&state, &repo_path).await?;

    // Verify the body actually hashes to the claimed chunk_id before storing
    // anything — a client holding a valid repo:write grant must not be able
    // to poison the store with bytes under an id they don't match. This is
    // an in-memory check only (the body is already fully buffered above), so
    // it costs no extra I/O. Note this rejects BAD BYTES, never REWRITES: a
    // correct body under an already-existing id must still succeed, since
    // `repair_remote` fixes poisoned chunks by re-uploading them
    // unconditionally via this same endpoint.
    //
    // Bounded: this is a decompress (and, on an encrypted repository, a
    // decrypt) of a whole chunk body, and it was the one verification path in
    // the server with no cap at all -- limited only by how many HTTP
    // connections a client cared to open. Every sibling path has one.
    let compressor = Arc::new(crate::handlers::repo_compressor(&state, &repo_path)?);
    let verify_permit = upload_verify_semaphore()
        .acquire()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let content_ok = verify_chunk_content(&compressor, &chunk_id, body.clone())
        .await
        .is_verified();
    drop(verify_permit);
    if !content_ok {
        tracing::warn!(
            repo = %repo,
            chunk_id = %chunk_id,
            body_len = body.len(),
            "Rejecting upload_chunk: body does not decompress+hash to the claimed chunk_id"
        );
        return Err(StatusCode::BAD_REQUEST);
    }

    // Store chunk directly (already compressed)
    let chunk_key = format!("chunks/{}", chunk_id);
    let stored = storage.put_new(&chunk_key, &body).await.map_err(|e| {
        tracing::error!(chunk = %chunk_id, error = %format!("{e:#}"), "Failed to store chunk");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    // Write-once, except that a chunk already stored but corrupt (what
    // `repair_remote` re-uploads over) is replaced by this verified body.
    if stored == takewhale_storage::PutOutcome::AlreadyThere {
        let existing_ok = match storage.get(&chunk_key).await {
            Ok(existing) => {
                let _permit = upload_verify_semaphore()
                    .acquire()
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                verify_chunk_content(&compressor, &chunk_id, Bytes::from(existing))
                    .await
                    .is_verified()
            }
            Err(_) => false,
        };
        if !existing_ok {
            storage.put(&chunk_key, &body).await.map_err(|e| {
                tracing::error!(chunk = %chunk_id, error = %format!("{e:#}"), "Failed to replace corrupt chunk");
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
        }
    }

    tracing::info!(
        chunk = %chunk_id,
        size = body.len(),
        elapsed_ms = upload_start.elapsed().as_millis() as u64,
        "Chunk stored"
    );
    Ok(StatusCode::OK)
}

/// PUT /:repo/packs/:pack_id — Proxy-upload a pack object when presigning is unavailable.
///
/// Stores raw pack bytes at `packs/<pack_id>` so that `/packs/complete` can verify via head().
pub async fn upload_pack_proxy(
    Path((repo, pack_id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Bytes,
) -> Result<StatusCode, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_valid_hex_id(&pack_id) {
        tracing::warn!(repo = %repo, pack_id = %pack_id, "Rejecting upload_pack_proxy: pack_id is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    let storage = get_or_init_storage(&state, &repo_path).await?;
    let pack_key = format!("packs/{}", pack_id);
    storage.put_new(&pack_key, &body).await.map_err(|e| {
        tracing::error!(pack = %pack_id, error = %e, "Failed to store pack via proxy");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    tracing::debug!(pack = %pack_id, bytes = body.len(), "Pack stored via proxy upload");
    Ok(StatusCode::OK)
}

/// PUT /:repo/manifests/:oid - Upload a chunk manifest
///
/// Request body: Serialized ChunkManifest
pub async fn upload_manifest(
    Path((repo, oid)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    body: Bytes,
) -> Result<StatusCode, StatusCode> {
    // Check write permission
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_valid_hex_id(&oid) {
        tracing::warn!(repo = %repo, oid = %oid, "Rejecting upload_manifest: oid is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    tracing::debug!(
        repo = %repo,
        oid = %oid,
        size = body.len(),
        "Uploading manifest"
    );

    // Resolve repository path
    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        tracing::warn!(repo = %repo, "Repository not found");
        return Err(StatusCode::NOT_FOUND);
    }

    // Create storage backend
    let storage = get_or_init_storage(&state, &repo_path).await?;

    // Store manifest, sealed if this repository is encrypted.
    //
    // The wire format does not move -- the client sends and receives plaintext
    // manifest bytes either way. Sealing happens at the storage boundary,
    // matching what `ObjectDatabase` does locally, because a manifest names a
    // file and lists the plaintext hash of every one of its chunks: leaving it
    // in the clear on the server hands an attacker with the bucket the
    // filename and a confirmation oracle for content they can guess.
    let manifest_key = format!("manifests/{}", oid);
    let compressor = crate::handlers::repo_compressor(&state, &repo_path)?;
    let to_store = compressor.seal_bytes(body.to_vec()).map_err(|e| {
        tracing::error!(oid = %oid, error = %e, "Failed to seal manifest");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    storage.put(&manifest_key, &to_store).await.map_err(|e| {
        tracing::error!(oid = %oid, error = %e, "Failed to store manifest");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    tracing::debug!(oid = %oid, "Manifest stored successfully");
    Ok(StatusCode::OK)
}

// ============================================================================
// Chunk Download Endpoints - For efficient large file pull/clone
// ============================================================================

#[cfg(test)]
mod chunk_open_tests {
    use super::{ChunkOpen, looks_like_missing, open_chunk_stream};
    use async_trait::async_trait;
    use bytes::Bytes;
    use futures::StreamExt as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use takewhale_storage::StorageBackend;

    /// One scripted outcome of a `get_streaming` call.
    #[derive(Clone)]
    enum Act {
        /// The stream yields these byte groups in order, then ends.
        Body(Vec<&'static [u8]>),
        /// `get_streaming` resolves fine; the FIRST poll errors. This is the
        /// shape every one of v040-ga1's 145 aborts had.
        FirstReadErr(&'static str),
        /// `get_streaming` itself errors.
        OpenErr(&'static str),
    }

    /// A backend that hands out a scripted outcome per call, so a retry can be
    /// observed rather than assumed. The last act repeats once the script runs
    /// out, which is what "the backend is still down" looks like.
    #[derive(Debug)]
    struct ScriptedBackend {
        acts: Vec<Act>,
        calls: AtomicUsize,
    }

    impl std::fmt::Debug for Act {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Act")
        }
    }

    impl ScriptedBackend {
        fn scripted(acts: Vec<Act>) -> Arc<dyn StorageBackend> {
            Arc::new(Self {
                acts,
                calls: AtomicUsize::new(0),
            })
        }
    }

    #[async_trait]
    impl StorageBackend for ScriptedBackend {
        async fn get_streaming(
            &self,
            _key: &str,
        ) -> anyhow::Result<
            std::pin::Pin<Box<dyn futures::Stream<Item = anyhow::Result<Bytes>> + Send + 'static>>,
        > {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let act = self.acts[n.min(self.acts.len() - 1)].clone();
            match act {
                Act::OpenErr(msg) => anyhow::bail!("{msg}"),
                Act::FirstReadErr(msg) => Ok(Box::pin(futures::stream::once(async move {
                    Err(anyhow::anyhow!("{msg}"))
                }))),
                Act::Body(parts) => Ok(Box::pin(futures::stream::iter(
                    parts.into_iter().map(|p| Ok(Bytes::from_static(p))),
                ))),
            }
        }

        async fn get(&self, _key: &str) -> anyhow::Result<Vec<u8>> {
            anyhow::bail!("unused")
        }
        async fn put(&self, _key: &str, _data: &[u8]) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }
        async fn exists(&self, _key: &str) -> anyhow::Result<bool> {
            anyhow::bail!("unused")
        }
        async fn delete(&self, _key: &str) -> anyhow::Result<()> {
            anyhow::bail!("unused")
        }
        async fn list_objects(&self, _prefix: &str) -> anyhow::Result<Vec<String>> {
            anyhow::bail!("unused")
        }
        async fn head(&self, _key: &str) -> anyhow::Result<Option<u64>> {
            anyhow::bail!("unused")
        }
    }

    async fn drain(stream: super::ChunkByteStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut s = stream;
        while let Some(item) = s.next().await {
            out.extend_from_slice(&item.expect("body item"));
        }
        out
    }

    /// The bytes must come back whole and IN ORDER. The first item is pulled
    /// off to prove the read works and then pushed back on the front, so an
    /// off-by-one here would silently drop or duplicate the head of every
    /// chunk the fallback path serves.
    #[tokio::test]
    async fn ready_stream_returns_every_byte_in_order() {
        let b = ScriptedBackend::scripted(vec![Act::Body(vec![b"head-", b"middle-", b"tail"])]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Ready(s) => assert_eq!(drain(s).await, b"head-middle-tail"),
            _ => panic!("expected Ready"),
        }
    }

    /// An empty object is a legitimate 200, not a failure. It is the one case
    /// where no first byte exists and nothing is wrong.
    #[tokio::test]
    async fn empty_object_is_ready_not_an_error() {
        let b = ScriptedBackend::scripted(vec![Act::Body(vec![])]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Ready(s) => assert!(drain(s).await.is_empty()),
            _ => panic!("empty object must be Ready with an empty body"),
        }
    }

    /// THE ga1 SHAPE: open succeeds, first read dies. Before this existed the
    /// handler had already answered 200 and the client got a truncated body it
    /// had to diagnose from broken chunked framing.
    #[tokio::test]
    async fn transient_first_read_is_retried_and_then_succeeds() {
        let b = ScriptedBackend::scripted(vec![
            Act::FirstReadErr("connection reset by peer"),
            Act::Body(vec![b"recovered"]),
        ]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Ready(s) => assert_eq!(drain(s).await, b"recovered"),
            _ => panic!("a transient first read must be retried, not surfaced"),
        }
    }

    /// When it does not recover it must be 503 material — never a 200, and
    /// never routed into the pack/delta fallback, which would report a present
    /// chunk as missing.
    #[tokio::test]
    async fn persistent_transient_failure_becomes_transient_not_absent() {
        let b = ScriptedBackend::scripted(vec![Act::FirstReadErr("connection reset by peer")]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Transient(_) => {}
            ChunkOpen::Absent(_) => panic!("a backend failure must not read as a missing chunk"),
            ChunkOpen::Ready(_) => panic!("must not answer 200"),
        }
    }

    /// A backend is free to defer its not-found to the first poll. That must
    /// still reach the pack-index and chunk-delta fallbacks, because a chunk
    /// living inside a pack is legitimately absent from its loose key.
    #[tokio::test]
    async fn not_found_on_first_read_is_absent_not_transient() {
        let b =
            ScriptedBackend::scripted(vec![Act::FirstReadErr("NoSuchKey: the key does not exist")]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Absent(_) => {}
            _ => panic!("deferred not-found must route to the fallback chain"),
        }
    }

    /// The pre-existing behaviour: not-found at open time still routes to the
    /// fallback chain, unchanged by any of the above.
    #[tokio::test]
    async fn not_found_on_open_is_absent() {
        let b = ScriptedBackend::scripted(vec![Act::OpenErr("NoSuchKey")]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Absent(_) => {}
            _ => panic!("open-time not-found must route to the fallback chain"),
        }
    }

    /// `service error` is an aws-sdk-s3 wrapper string that also covers
    /// throttling, so it is NOT evidence of absence on a read that has already
    /// opened successfully. Treating it as absence would answer 404 for a chunk
    /// that exists and is merely being throttled — a terminal answer to a
    /// transient condition, and a clone failure with the wrong cause attached.
    ///
    /// The open path keeps the broader reading; only the first read is strict.
    #[tokio::test]
    async fn service_error_on_first_read_is_transient_not_absent() {
        let b = ScriptedBackend::scripted(vec![Act::FirstReadErr(
            "service error: SlowDown, please reduce your request rate",
        )]);
        match open_chunk_stream(&b, "chunks/x", "x").await {
            ChunkOpen::Transient(_) => {}
            ChunkOpen::Absent(_) => {
                panic!("a throttled read must not be reported as a missing chunk")
            }
            ChunkOpen::Ready(_) => panic!("must not answer 200"),
        }
    }

    #[test]
    fn open_path_keeps_the_broader_reading() {
        // Pre-existing behaviour, pinned so narrowing it stays a deliberate act.
        assert!(super::looks_like_missing(&anyhow::anyhow!("service error")));
        assert!(!super::unambiguously_missing(&anyhow::anyhow!(
            "service error"
        )));
    }

    #[test]
    fn missing_predicate_separates_absence_from_illness() {
        assert!(looks_like_missing(&anyhow::anyhow!("NoSuchKey")));
        assert!(looks_like_missing(&anyhow::anyhow!("404 Not Found")));
        assert!(!looks_like_missing(&anyhow::anyhow!(
            "connection reset by peer"
        )));
        assert!(!looks_like_missing(&anyhow::anyhow!("dispatch failure")));
    }
}

/// Does this error name the object as absent, unambiguously?
///
/// Only markers that mean absence and nothing else. There is no typed error
/// across five SDKs to match on, so this matches their wording — but only the
/// wording that cannot mean anything but "not there".
fn unambiguously_missing(e: &anyhow::Error) -> bool {
    let chain = format!("{e:#}").to_lowercase();
    chain.contains("nosuchkey")
        || chain.contains("no such key")
        || chain.contains("404")
        || chain.contains("not found")
}

/// The OPEN path's reading of "not there", which is broader.
///
/// `service error` is an `aws-sdk-s3` wrapper string that also covers
/// throttling and other transient conditions, so it is weaker evidence than the
/// markers above. It stays here because this is pre-existing behaviour on the
/// open path and narrowing it is a separate change with its own risk.
///
/// It deliberately does NOT apply to a first-read failure. Every backend issues
/// its GET inside `get_streaming` — minio.rs awaits `get_object().send()`, azure.rs
/// awaits `read_stream` — so not-found surfaces at the open and an error on the
/// first read is a body failure. Accepting `service error` there would convert a
/// throttled read into a terminal 404 for a chunk that exists.
fn looks_like_missing(e: &anyhow::Error) -> bool {
    unambiguously_missing(e) || format!("{e:#}").to_lowercase().contains("service error")
}

type ChunkByteStream =
    std::pin::Pin<Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>>;

/// What opening a chunk for streaming produced.
enum ChunkOpen {
    /// Open succeeded AND the first byte is in hand. Safe to answer 200.
    Ready(ChunkByteStream),
    /// The object is not at this key. The caller runs the pack-index and
    /// chunk-delta fallbacks; this is a routine miss, not a failure.
    Absent(anyhow::Error),
    /// The backend is unwell. Never a 200, never the fallback chain.
    Transient(anyhow::Error),
}

/// How many times to re-open a chunk whose read fails transiently.
///
/// Small on purpose. This runs per request on the degraded path, so a generous
/// loop here ties up connections precisely when the server has fewest to spare;
/// the client has its own larger budget on top of this one.
fn chunk_open_retries() -> u32 {
    std::env::var("TAKEWHALE_CHUNK_OPEN_RETRIES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2)
}

/// Open a chunk for streaming and **prove a byte can be read** before the
/// caller commits to a status code.
///
/// WHY THIS IS NOT JUST `get_streaming`. That future resolves as soon as the
/// backend hands back a stream handle — no byte has been read. Answer 200 on
/// the strength of it and an upstream read that dies at offset 0 becomes a
/// *truncated 200*: the client sees broken chunked framing and has to infer a
/// transport failure, and the server's own log records a healthy
/// `status=200 latency=1 ms`. Campaign v040-ga1 lost a 2 GB Azure clone exactly
/// that way — 145 mid-body aborts, every single one at `bytes_before_failure: 0`,
/// which is this shape and only this shape.
///
/// A status code that can turn into a truncated body is not a status code. So
/// the first item is pulled here, and then prepended back so the caller streams
/// the whole object unchanged.
///
/// The retry exists because the client already assumes it. `get_chunk_with_retry`
/// deliberately keeps a SMALL 503 budget, and says why: *"503 means the server
/// already exhausted its own storage retries, so trying many more times is just
/// delaying a real error."* No backend's `get_streaming` had any retry at all,
/// so that assumption was false and the client was being careful on behalf of
/// work nobody did. Now it is true.
///
/// Not-found is not retried and never becomes 503: it is routed to the caller's
/// pack-index and chunk-delta fallbacks, which is where a chunk that lives
/// inside a pack is legitimately found. The classification is checked on the
/// first READ as well as on the open, because a backend is free to defer its
/// not-found to the first poll, and turning that into a 503 would break the
/// fallback chain for any backend that does.
async fn open_chunk_stream(
    storage: &std::sync::Arc<dyn takewhale_storage::StorageBackend>,
    chunk_key: &str,
    chunk_id: &str,
) -> ChunkOpen {
    use futures::StreamExt as _;

    let max = chunk_open_retries();
    let mut attempt = 0u32;
    loop {
        let opened = storage.get_streaming(chunk_key).await;
        // Which stage failed decides how much evidence "absent" needs — see
        // `looks_like_missing`. An open failure keeps the historical, broader
        // reading; a first-read failure demands an unambiguous marker, because
        // every backend issues its GET at open time and a body that dies is a
        // body that dies.
        let (err, missing) = match opened {
            Ok(stream) => {
                let mut stream = stream;
                match stream.next().await {
                    // A byte is in hand. Put it back on the front; from here
                    // the response body is exactly what it always was.
                    Some(Ok(first)) => {
                        let rest = futures::stream::once(async move { Ok(first) }).chain(stream);
                        return ChunkOpen::Ready(Box::pin(rest));
                    }
                    // Empty object. Legitimate, and a correct empty 200 —
                    // distinguishing it from a failure is the reason this
                    // matches three ways instead of using `?`.
                    None => {
                        return ChunkOpen::Ready(Box::pin(futures::stream::empty()));
                    }
                    Some(Err(e)) => {
                        let m = unambiguously_missing(&e);
                        (e, m)
                    }
                }
            }
            Err(e) => {
                let m = looks_like_missing(&e);
                (e, m)
            }
        };

        if missing {
            return ChunkOpen::Absent(err);
        }
        if attempt >= max {
            tracing::warn!(
                chunk = %chunk_id,
                attempts = attempt + 1,
                err = %format!("{err:#}"),
                "chunk open/first-read failed after retries; answering 503 rather than a truncated 200"
            );
            return ChunkOpen::Transient(err);
        }
        // Short and bounded: 250ms, 500ms. The client's own backoff supplies
        // the patience; this only covers a backend blipping between the open
        // and the first byte.
        let backoff_ms = 250u64 << attempt;
        tracing::warn!(
            chunk = %chunk_id,
            attempt = attempt + 1,
            backoff_ms,
            err = %format!("{err:#}"),
            "chunk open/first-read failed; retrying before answering"
        );
        tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
        attempt += 1;
    }
}

/// Serve one chunk straight out of its pack (the proxy path for a packed chunk):
/// one Range-GET of the entry, verified inline when the pack has not yet passed
/// background verification. Returns the HTTP status to answer with on failure.
async fn serve_chunk_from_pack(
    state: &Arc<AppState>,
    repo: &str,
    repo_path: &std::path::Path,
    storage: &Arc<dyn StorageBackend>,
    chunk_id: &str,
    loc: &PackLoc,
) -> Result<Response, StatusCode> {
    if loc.length < 5 {
        tracing::error!(
            chunk = %chunk_id,
            pack = %loc.pack_oid,
            length = loc.length,
            "Pack index entry has length < 5 — corrupt index"
        );
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let pack_key = format!("packs/{}", loc.pack_oid);
    // Skip 5-byte pack entry header [type:1][size:4] to get raw chunk data.
    let data_offset = loc.offset + 5;
    let data_len = (loc.length as u64) - 5;
    match storage.get_range(&pack_key, data_offset, data_len).await {
        Ok(data) => {
            // D1 (never-speculative reads): `complete_pack` registers
            // a pack before its background content verification has
            // run (see `state.unverified_packs`). Verify THIS slice
            // inline before serving it — the compressed bytes are
            // already in hand, so this is a decompress + BLAKE3, not
            // an extra round trip. Packs NOT in the unverified set
            // (the steady state) skip this entirely — same cost as
            // before this change.
            let is_unverified = {
                let unverified = state.unverified_packs.read().await;
                unverified
                    .get(repo)
                    .is_some_and(|s| s.contains(&loc.pack_oid))
            };
            let body = Bytes::from(data);
            if is_unverified {
                let compressor = Arc::new(crate::handlers::repo_compressor(state, repo_path)?);
                if !verify_chunk_content(&compressor, chunk_id, body.clone())
                    .await
                    .is_verified()
                {
                    tracing::error!(
                        chunk = %chunk_id,
                        pack = %loc.pack_oid,
                        "download_chunk: refusing to serve — inline verification failed for unverified pack"
                    );
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                }
            }
            tracing::debug!(
                chunk = %chunk_id,
                pack = %loc.pack_oid,
                "Served chunk from pack via proxy"
            );
            Ok((
                StatusCode::OK,
                [("Content-Type", "application/octet-stream")],
                body,
            )
                .into_response())
        }
        Err(e) => {
            // warn, not error: download_chunk falls back to the loose copy, so
            // this alone may still end in a 200 (e.g. a stale index after gc).
            // The caller logs at error when the loose copy is missing too.
            tracing::warn!(
                chunk = %chunk_id,
                pack = %loc.pack_oid,
                err = %e,
                "Failed to Range-GET chunk from pack; trying the loose copy"
            );
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// GET /:repo/chunks/:chunk_id - Download a single chunk
///
/// Returns raw compressed chunk data, or 409 JSON `{"kind":"delta","base_id":"<hex>"}` if
/// the chunk is stored as a delta. Clients receiving 409 should re-request via
/// `GET /:repo/chunk-deltas/:chunk_id` and store via `write_chunk_delta`.
pub async fn download_chunk(
    Path((repo, chunk_id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<Response, StatusCode> {
    // Data-plane traffic: hold background pack verification off the link
    // while a transfer is using it (see handlers::repo::wait_for_data_plane_quiet).
    crate::handlers::repo::note_data_plane_activity(&state);
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_valid_hex_id(&chunk_id) {
        tracing::warn!(repo = %repo, chunk_id = %chunk_id, "Rejecting download_chunk: chunk_id is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    tracing::debug!(repo = %repo, chunk_id = %chunk_id, "Downloading chunk");

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        tracing::warn!(repo = %repo, "Repository not found");
        return Err(StatusCode::NOT_FOUND);
    }

    let storage = get_or_init_storage(&state, &repo_path).await?;

    let chunk_key = format!("chunks/{}", chunk_id);
    // Streamed, not buffered: this used to be `storage.get(&chunk_key)`, which
    // pulled an ENTIRE chunk into server RAM before writing a byte to the
    // socket. Chunks are media-sized and this is the per-chunk fallback path —
    // i.e. it runs precisely when the server is already degraded and least able
    // to afford the allocation.
    //
    // `get_streaming` has existed and been overridden by minio.rs,
    // b2_spaces_driver.rs (was s3.rs) and
    // azure.rs since B7, but NO request-serving code ever called it, so
    // `TAKEWHALE_STORAGE_STREAMING` gated a path nothing reached — a dead knob.
    // This call site is what makes that knob mean something.
    //
    // Backends WITHOUT a real override (local.rs, gcs.rs — the latter
    // implements only `get_streaming_range`) take the trait default, which is
    // `self.get(key).await?` in a one-shot stream. That is correct but buys no
    // memory, so a local-backend server is the wrong place to test this.
    //
    // Deliberate behaviour change: a streamed body is chunked
    // transfer-encoding, so the response no longer carries Content-Length. Our
    // own client reads this endpoint with `resp.bytes()`, which handles that;
    // the alternative (a HEAD/size probe per chunk) would add a round trip to
    // every download to restore a header nothing reads.
    //
    // `open_chunk_stream` proves a byte is readable before this answers 200 —
    // see its doc comment for the truncated-200 failure that motivated it.
    // Lookup order: pack index -> loose copy -> chunk-delta (reached by `Absent`).
    //
    // Pack index first — in-memory, free. A packed chunk has no loose copy, so
    // trying `chunks/<id>` first (as this used to) cost a guaranteed-404 storage
    // round trip on every proxied packed chunk (D1 moved the index ahead of the
    // chunk-deltas GET; this moves it ahead of the loose GET too). If the pack
    // attempt fails, fall through to the loose copy exactly as before, and
    // report the pack's status only if there is no loose copy either.
    let pack_loc = {
        let idx = state.pack_index.read().await;
        idx.get(&repo).and_then(|m| m.get(&chunk_id)).cloned()
    };
    let mut pack_failure: Option<StatusCode> = None;
    if let Some(loc) = &pack_loc {
        match serve_chunk_from_pack(&state, &repo, &repo_path, &storage, &chunk_id, loc).await {
            Ok(resp) => return Ok(resp),
            Err(status) => pack_failure = Some(status),
        }
    }

    match open_chunk_stream(&storage, &chunk_key, &chunk_id).await {
        ChunkOpen::Ready(stream) => {
            tracing::debug!(chunk = %chunk_id, "Chunk download started (streaming)");
            // A failure PAST the first byte is still possible and still ends as
            // a truncated body — headers are committed by then and no status
            // can be revised. Nothing downstream logs it: `Body::from_stream`
            // just stops producing items, so the request record would read
            // `status=200` with no error anywhere. Diagnosing v040-ga1's clone
            // took two logs, a link-probe TSV and a timezone conversion to
            // reach what this one line says outright.
            use futures::TryStreamExt as _;
            let chunk_for_log = chunk_id.clone();
            let logged = stream.inspect_err(move |e| {
                tracing::warn!(
                    chunk = %chunk_for_log,
                    err = %format!("{:#}", e),
                    "chunk stream failed mid-body; the client will see a truncated response"
                );
            });
            Ok((
                StatusCode::OK,
                [("Content-Type", "application/octet-stream")],
                axum::body::Body::from_stream(logged),
            )
                .into_response())
        }
        ChunkOpen::Transient(e) => {
            // 503, not a truncated 200. The client retries this status and its
            // comment explains the budget it uses; `open_chunk_stream` has
            // already spent the server-side retries that comment assumes.
            tracing::warn!(
                repo = %repo,
                chunk = %chunk_id,
                err = %format!("{e:#}"),
                "Chunk unreadable from storage; answering 503"
            );
            Ok(unavailable_retry_later("chunk unreadable from storage"))
        }
        ChunkOpen::Absent(e) => {
            {
                // A pack failure was already reported by the pack-first attempt
                // above (and there was no loose copy to fall back to).
                if let Some(status) = pack_failure {
                    tracing::error!(
                        chunk = %chunk_id,
                        "Chunk unreadable from its pack and no loose copy exists"
                    );
                    return Err(status);
                }
                // Not in pack index — check whether this chunk is stored as a delta.
                // This catches the case where the client's POST /chunk-deltas/check probe
                // failed silently (timeout / transport error) and the client is requesting
                // a delta-only chunk via the wrong /chunks/ route.
                let meta_key = format!("chunk-deltas/{}.meta", chunk_id);
                if let Ok(meta_bytes) = storage.get(&meta_key).await {
                    let meta_str = String::from_utf8_lossy(&meta_bytes);
                    let base_hex = meta_str
                        .strip_prefix("base:")
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    tracing::warn!(
                        chunk = %chunk_id,
                        base = %base_hex,
                        "Chunk requested as full but stored as delta; returning 409 for client re-route"
                    );
                    return Ok((
                        StatusCode::CONFLICT,
                        [("Content-Type", "application/json")],
                        format!(r#"{{"kind":"delta","base_id":"{}"}}"#, base_hex).into_bytes(),
                    )
                        .into_response());
                }
                // The cause is kept: `looks_like_missing` matches on wording
                // across five SDKs, so the line that produced the verdict is
                // worth having when one of them changes its phrasing.
                tracing::warn!(
                    chunk = %chunk_id,
                    key = %chunk_key,
                    cause = %format!("{e:#}"),
                    "Chunk not found in storage"
                );
                Err(StatusCode::NOT_FOUND)
            }
        }
    }
}

/// POST /:repo/chunk-deltas/check - Check which chunks exist as chunk-deltas
///
/// Body: JSON array of chunk IDs (hex strings).
/// Response: JSON map { chunk_id_hex -> base_oid_hex } for chunks that have a
/// `chunk-deltas/<id>.meta` sidecar. Chunks not in the response are either
/// stored as full chunks (use `GET /chunks/<id>`) or absent.
///
/// This sidecar pattern lets clients receive deltas during clone/pull instead
/// of inflated full chunks, without changing the manifest schema (which is
/// postcard-encoded and not field-addition-tolerant).
pub async fn check_chunk_deltas_exist(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(chunk_ids): Json<Vec<String>>,
) -> Result<Json<std::collections::HashMap<String, String>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    tracing::debug!(repo = %repo, chunk_count = chunk_ids.len(), "Checking chunk-delta availability");

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    let storage = get_or_init_storage(&state, &repo_path).await?;
    let mut deltas = std::collections::HashMap::new();

    // Fast-path: one LIST call to check whether ANY delta metadata exists.
    // For repos with no deltas (synthetic/random data, most test repos), this returns
    // empty immediately (~50ms), skipping potentially thousands of individual GETs.
    let any_delta_keys = storage
        .list_objects("chunk-deltas/")
        .await
        .unwrap_or_default();
    if any_delta_keys.is_empty() {
        tracing::debug!(repo = %repo, "No chunk-deltas in storage; skipping per-chunk check");
        return Ok(Json(deltas));
    }

    // Check chunk-deltas concurrently — up to 200 in-flight meta reads.
    let delta_results: Vec<_> = futures::stream::iter(chunk_ids)
        .map(|chunk_id_hex| {
            let storage = Arc::clone(&storage);
            async move {
                let meta_key = format!("chunk-deltas/{}.meta", chunk_id_hex);
                if let Ok(meta_bytes) = storage.get(&meta_key).await
                    && let Some(base_hex) = parse_chunk_delta_meta(&meta_bytes)
                {
                    return Some((chunk_id_hex, base_hex));
                }
                None
            }
        })
        .buffer_unordered(200)
        .filter_map(|x| async { x })
        .collect()
        .await;
    for (chunk_id_hex, base_hex) in delta_results {
        deltas.insert(chunk_id_hex, base_hex);
    }

    tracing::debug!(repo = %repo, delta_count = deltas.len(), "Chunk-delta check complete");
    Ok(Json(deltas))
}

/// GET /:repo/chunk-deltas/:chunk_id - Download a single chunk-delta payload.
///
/// Returns the raw compressed delta bytes from `chunk-deltas/<chunk_id>`.
/// The base reference is obtained separately via the check endpoint above
/// (which is invoked once per manifest, not once per chunk).
pub async fn download_chunk_delta(
    Path((repo, chunk_id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<impl IntoResponse, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    tracing::debug!(repo = %repo, chunk_id = %chunk_id, "Downloading chunk-delta");

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    let storage = get_or_init_storage(&state, &repo_path).await?;
    let delta_key = format!("chunk-deltas/{}", chunk_id);
    let delta_data = storage.get(&delta_key).await.map_err(|e| {
        tracing::warn!(chunk = %chunk_id, error = %e, "Chunk-delta not found");
        StatusCode::NOT_FOUND
    })?;

    Ok((
        StatusCode::OK,
        [("Content-Type", "application/octet-stream")],
        delta_data,
    ))
}

/// PUT /:repo/chunk-deltas/:chunk_id - Upload a single chunk-delta payload.
///
/// The delta payload is the request body (raw compressed bytes, same format
/// as the server-side storage). The base chunk OID is carried in the
/// `X-Takewhale-Delta-Base` header.
///
/// This exists so the push path can ship deltas verbatim instead of paying
/// the rematerialize-and-re-upload cost through `/chunks/:id`, which was the
/// regression that caused cloned repos to report near-zero compression
/// savings (the server only ever saw full chunks and had no deltas to serve).
///
/// Writes both `chunk-deltas/<chunk_id>` (payload) and `chunk-deltas/<chunk_id>.meta`
/// (body `base:<hex>`) — same on-disk layout as locally-encoded deltas, so
/// downstream reads go through the existing `get_chunk` delta-reconstruction
/// path without any schema change.
pub async fn upload_chunk_delta(
    Path((repo, chunk_id)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "repo:write",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    let base_hex = headers
        .get(DELTA_BASE_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .ok_or(StatusCode::BAD_REQUEST)?;

    if base_hex.len() != 64 || !base_hex.chars().all(|c| c.is_ascii_hexdigit()) {
        tracing::warn!(
            repo = %repo,
            chunk_id = %chunk_id,
            base = %base_hex,
            "Rejecting chunk-delta upload: base header is not a 64-char hex oid"
        );
        return Err(StatusCode::BAD_REQUEST);
    }

    if chunk_id.len() != 64 || !chunk_id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(StatusCode::BAD_REQUEST);
    }

    if chunk_id == base_hex {
        tracing::warn!(
            repo = %repo,
            chunk_id = %chunk_id,
            "Rejecting chunk-delta self-loop"
        );
        return Err(StatusCode::BAD_REQUEST);
    }

    if body.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }

    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    // SEC-5: rebuild the chunk from the delta and check its id BEFORE anything
    // is stored, through the same `write_chunk_delta` every other writer uses
    // (it also registers the edge in the depth/cycle graph and writes `.meta`
    // last). A bad delta that went live failed fsck and every later clone.
    let (Ok(chunk_oid), Ok(base_oid)) = (Oid::from_hex(&chunk_id), Oid::from_hex(&base_hex)) else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let odb = get_or_init_odb(&state, &repo_path).await?;
    // The client sends a chain's deltas in no fixed order. A base that is not
    // stored yet cannot be verified against: answer "failed dependency" and
    // store nothing, and the client retries after the base has landed.
    //
    // "Stored" includes a cloud pack. `/packs/complete` records packed chunks
    // in `state.pack_index` only, so `odb.chunk_exists` never sees them -- and
    // cloud packs are the default push path, so every delta over a freshly
    // packed base got 424 forever (GA 20261201-ga-080rc1-6).
    let packed_base = if odb.chunk_exists(&base_oid).await.unwrap_or(false) {
        None
    } else {
        {
            let idx = state.pack_index.read().await;
            if !idx.contains_key(&repo) {
                drop(idx);
                load_jsonl_index(&state, &repo, &repo_path).await?;
            }
        }
        let loc = {
            let idx = state.pack_index.read().await;
            // Index keys are lowercase; the header passed validation in any case.
            idx.get(&repo)
                .and_then(|m| m.get(&base_oid.to_hex()))
                .cloned()
        };
        let Some(loc) = loc.filter(|l| l.length >= 5) else {
            tracing::debug!(
                repo = %repo,
                chunk_id = %chunk_id,
                base = %base_hex,
                "Chunk-delta upload deferred: base chunk not stored yet"
            );
            return Err(StatusCode::FAILED_DEPENDENCY);
        };
        let storage = get_or_init_storage(&state, &repo_path).await?;
        // Skip the 5-byte pack entry header [type:1][size:4], as the proxy read does.
        let compressed = storage
            .get_range(
                &format!("packs/{}", loc.pack_oid),
                loc.offset + 5,
                (loc.length as u64) - 5,
            )
            .await
            .map_err(|e| {
                tracing::error!(repo = %repo, base = %base_hex, error = %e, "Cannot read packed delta base");
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
        let compressor = Arc::new(crate::handlers::repo_compressor(&state, &repo_path)?);
        // #114: a base that decodes past the chunk cap cannot be a real chunk.
        let bytes = tokio::task::spawn_blocking(move || {
            compressor.decompress_bounded(
                &compressed,
                takewhale_versioning::chunking::MAX_CHUNK_BYTES,
            )
        })
            .await
            .map_err(|e| {
                tracing::error!(repo = %repo, base = %base_hex, error = %e, "Packed delta base decompress task failed");
                StatusCode::INTERNAL_SERVER_ERROR
            })?
            .map_err(|e| {
                tracing::error!(repo = %repo, base = %base_hex, error = %e, "Cannot decompress packed delta base");
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
        // Only the rebuilt target is hashed later, and a delta can be built to
        // rebuild the right target from wrong base bytes. Its stored meta would
        // then name a base it does not apply to, breaking every later read. So
        // the base must be what its id says, whether or not its pack has been
        // verified yet. A mismatch is a corrupt pack entry: evict it so the
        // next push re-uploads the base, and answer 500 (not 424, which the
        // client would retry against the same bytes).
        if Oid::hash(&bytes) != base_oid {
            tracing::error!(
                repo = %repo,
                base = %base_hex,
                pack = %loc.pack_oid,
                "Packed delta base does not match its id; evicting the pack entry"
            );
            if let Err(status) = crate::handlers::repo::evict_pack_entries(
                &state,
                &repo_path,
                &repo,
                &loc.pack_oid,
                &[base_oid.to_hex()],
            )
            .await
            {
                tracing::warn!(repo = %repo, pack = %loc.pack_oid, ?status, "Failed to evict corrupt pack entry");
            }
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        Some(bytes)
    };
    let written = match packed_base {
        Some(base) => {
            odb.write_chunk_delta_over_base(&chunk_oid, &base_oid, &body, base)
                .await
        }
        None => odb.write_chunk_delta(&chunk_oid, &base_oid, &body).await,
    };
    if let Err(e) = written {
        tracing::warn!(
            repo = %repo,
            chunk_id = %chunk_id,
            base = %base_hex,
            error = %e,
            "Refusing chunk-delta upload"
        );
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }

    tracing::debug!(
        repo = %repo,
        chunk_id = %chunk_id,
        base = %base_hex,
        bytes = body.len(),
        "Chunk-delta uploaded"
    );

    Ok(StatusCode::CREATED)
}

/// GET /:repo/manifests/:oid - Download a chunk manifest
///
/// Returns serialized ChunkManifest
pub async fn download_manifest(
    Path((repo, oid)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<impl IntoResponse, StatusCode> {
    // Check read permission
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    tracing::debug!(repo = %repo, oid = %oid, "Downloading manifest");

    // Resolve repository path
    let repo_path = state.repos_dir.join(&repo);
    if !repo_path.exists() {
        tracing::warn!(repo = %repo, "Repository not found");
        return Err(StatusCode::NOT_FOUND);
    }

    // Create storage backend
    let storage = get_or_init_storage(&state, &repo_path).await?;

    // Read manifest, unsealing it if this repository is encrypted -- the
    // inverse of `upload_manifest`. The client is handed plaintext, which is
    // what it sent and what every version of this endpoint has returned.
    let manifest_key = format!("manifests/{}", oid);
    let stored = storage.get(&manifest_key).await.map_err(|e| {
        tracing::warn!(oid = %oid, error = %e, "Manifest not found");
        StatusCode::NOT_FOUND
    })?;
    let compressor = crate::handlers::repo_compressor(&state, &repo_path)?;
    let manifest_data = compressor
        .open_bytes(&stored)
        .map_err(|e| {
            tracing::error!(oid = %oid, error = %e, "Failed to open manifest");
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .into_owned();

    tracing::debug!(oid = %oid, size = manifest_data.len(), "Manifest downloaded");
    Ok((
        StatusCode::OK,
        [("Content-Type", "application/octet-stream")],
        manifest_data,
    ))
}

// ============================================================================
// D2: Batch pack-chunk proxy — for backends with no presigned GET (GCS+ADC)
// ============================================================================

/// One requested slice in a `POST /:repo/packs/batch-get` request.
///
/// `offset`/`length` are advisory only — the server never trusts them for the
/// actual fetch. They exist so the client's request body is self-describing
/// for debugging; the authoritative offset/length always come from the
/// server's own `pack_index`.
#[derive(serde::Deserialize)]
pub struct BatchGetEntry {
    pub chunk_oid: String,
    #[allow(dead_code)]
    pub offset: u64,
    #[allow(dead_code)]
    pub length: u32,
}

#[derive(serde::Deserialize)]
pub struct BatchGetRequest {
    pub pack_oid: String,
    pub entries: Vec<BatchGetEntry>,
}

/// Process-wide cap on concurrent in-flight `batch-get` requests. Each one
/// streams up to a whole pack object, so unbounded concurrency risks the
/// same TCP/memory exhaustion the GCS upload path hit (see
/// project_gcs_concurrent_upload_fix). Default 4, override via
/// `TAKEWHALE_BATCH_GET_CONCURRENCY`.
fn upload_verify_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| {
        let n: usize = std::env::var("TAKEWHALE_UPLOAD_VERIFY_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|&n: &usize| n > 0)
            .unwrap_or(32);
        tokio::sync::Semaphore::new(n)
    })
}

fn batch_get_semaphore() -> Arc<tokio::sync::Semaphore> {
    static SEM: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    Arc::clone(SEM.get_or_init(|| {
        let n: usize = std::env::var("TAKEWHALE_BATCH_GET_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|&n| n > 0)
            .unwrap_or(4);
        Arc::new(tokio::sync::Semaphore::new(n))
    }))
}

/// Coalesce adjacent/near (chunk_oid, offset, length) entries — sorted by
/// offset — into byte ranges, same merge rule as the client's
/// `coalesce_chunk_ranges` (takewhale-protocol client/mod.rs): merge when the
/// gap since the current range end is within `max_gap` AND the merged range
/// stays within `max_bytes`.
fn coalesce_ranges(
    entries: &[(String, u64, u32)],
    max_gap: u64,
    max_bytes: u64,
) -> Vec<(u64, u64)> {
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    if entries.is_empty() {
        return ranges;
    }
    let mut cur_start = entries[0].1;
    let mut cur_end = cur_start + entries[0].2 as u64;
    for (_, off, len) in &entries[1..] {
        let entry_end = off + *len as u64;
        let gap = off.saturating_sub(cur_end);
        let merged = entry_end - cur_start;
        if gap <= max_gap && merged <= max_bytes {
            cur_end = cur_end.max(entry_end);
        } else {
            ranges.push((cur_start, cur_end));
            cur_start = *off;
            cur_end = entry_end;
        }
    }
    ranges.push((cur_start, cur_end));
    ranges
}

/// Write one batch-get frame: `[chunk_oid: 32 raw bytes][len: u32 LE][data: len bytes]`.
/// `payload` is the compressed chunk data with the 5-byte pack entry header
/// already stripped — identical to what the presigned Range-GET client path
/// verifies (takewhale-protocol client/packs.rs `pull_chunks_via_packs`).
/// An empty `payload` is a valid "miss" frame (invalid/unindexed entry).
async fn write_batch_frame<W: tokio::io::AsyncWrite + Unpin>(
    w: &mut W,
    chunk_oid_hex: &str,
    payload: &[u8],
) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    let oid = Oid::from_hex(chunk_oid_hex)?;
    w.write_all(oid.as_bytes()).await?;
    w.write_all(&(payload.len() as u32).to_le_bytes()).await?;
    if !payload.is_empty() {
        w.write_all(payload).await?;
    }
    Ok(())
}

/// Read the whole pack only when almost all of it is wanted. At the old 50%
/// cut-off a request for half a pack made the server read the other half out of
/// the bucket for nothing (up to 2x the bytes), billed as egress on cloud
/// backends; the coalesced-range path reads only what was asked for.
const WHOLE_PACK_WANTED_PERCENT: u64 = 90;

fn use_whole_pack(total_wanted: u64, pack_size: u64) -> bool {
    pack_size > 0
        && total_wanted.saturating_mul(100) >= pack_size.saturating_mul(WHOLE_PACK_WANTED_PERCENT)
}

/// POST /:repo/packs/batch-get — batch-fetch multiple chunk slices out of one
/// pack object in a single request/response.
///
/// Exists for storage backends with no presigned-GET support (GCS + ADC):
/// without this, every packed chunk pull falls back to one server-proxy RTT
/// per chunk via `GET /chunks/:id`. This collapses a whole pack's worth of
/// chunk pulls into one request.
///
/// Streams `[chunk_oid:32][len:u32 LE][data:len]` frames, one per requested
/// entry, in request order. Entries not found in the server's `pack_index`
/// for the given `pack_oid` come back as zero-length frames — the client
/// treats those as a miss and falls back to the per-chunk path.
pub async fn batch_get_pack_chunks(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<BatchGetRequest>,
) -> Result<Response, StatusCode> {
    // Data-plane traffic: hold background pack verification off the link
    // while a transfer is using it (see handlers::repo::wait_for_data_plane_quiet).
    crate::handlers::repo::note_data_plane_activity(&state);
    check_permission(
        auth_user.as_deref(),
        "repo:read",
        state.is_auth_enabled(),
        &state.grants,
        &repo,
    )?;

    if !is_valid_hex_id(&req.pack_oid) {
        tracing::warn!(repo = %repo, pack_oid = %req.pack_oid, "Rejecting batch_get_pack_chunks: pack_oid is not a 64-char hex id");
        return Err(StatusCode::BAD_REQUEST);
    }

    // Drill/compat knob: simulate a pre-batch-get server so the client's
    // 404 → per-chunk fallback path can be exercised end-to-end (QA A10).
    if std::env::var("TAKEWHALE_DISABLE_BATCH_GET").as_deref() == Ok("1") {
        return Err(StatusCode::NOT_FOUND);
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

    // Validate every requested entry against the server's own pack_index —
    // never trust client-supplied offset/length for the actual fetch. Entries
    // that don't resolve (unknown chunk, or resolve to a different pack) are
    // served as zero-length "miss" frames instead of erroring the request.
    let mut valid: Vec<(String, u64, u32)> = Vec::new();
    let mut invalid: Vec<String> = Vec::new();
    {
        let idx = state.pack_index.read().await;
        let repo_idx = idx.get(&repo);
        for e in &req.entries {
            match repo_idx.and_then(|m| m.get(&e.chunk_oid)) {
                Some(loc) if loc.pack_oid == req.pack_oid && loc.length >= 5 => {
                    valid.push((e.chunk_oid.clone(), loc.offset, loc.length));
                }
                _ => invalid.push(e.chunk_oid.clone()),
            }
        }
    }

    let pack_key = format!("packs/{}", req.pack_oid);
    let pack_size = storage.head(&pack_key).await.map_err(|e| {
        tracing::error!(pack = %req.pack_oid, err = %e, "batch-get: head() failed");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let Some(pack_size) = pack_size else {
        return Err(StatusCode::NOT_FOUND);
    };

    // ponytail: whole-pack read ceiling is the pack size (Track F caps packs
    // at 64 MiB), not a strict 32 MiB bound. Only taken when nearly all of the
    // pack is wanted (see `use_whole_pack`); below that the coalesced-range path
    // reads just what was asked for and buffers at most `MAX_RANGE_BYTES`
    // (8 MiB) at a time.
    let total_wanted: u64 = valid.iter().map(|(_, _, len)| *len as u64).sum();
    let whole_pack = use_whole_pack(total_wanted, pack_size);

    // D2 (never-speculative reads): mirrors D1's inline check in
    // `download_chunk` — a pack registered by `complete_pack` may still be
    // pending background content verification (`state.unverified_packs`).
    // Packs NOT in that set (the steady state) pay zero added cost below.
    let is_unverified = {
        let unverified = state.unverified_packs.read().await;
        unverified
            .get(&repo)
            .is_some_and(|s| s.contains(&req.pack_oid))
    };

    let semaphore = batch_get_semaphore();
    let permit = semaphore
        .acquire_owned()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    const MAX_GAP_BYTES: u64 = 1_048_576;
    const MAX_RANGE_BYTES: u64 = 8_388_608;

    // Built only when the pack is unverified — `None` on the (steady state)
    // fast path costs nothing below. Built out here rather than inside the
    // task because it needs the repository's at-rest key, and `state` does
    // not survive the move.
    let compressor = match is_unverified {
        true => Some(Arc::new(crate::handlers::repo_compressor(
            &state, &repo_path,
        )?)),
        false => None,
    };

    let (reader, writer) = tokio::io::duplex(256 * 1024);

    tokio::spawn(async move {
        let _permit = permit;
        let mut w = writer;
        let result: anyhow::Result<()> = async {
            for chunk_oid in &invalid {
                write_batch_frame(&mut w, chunk_oid, &[]).await?;
            }
            if valid.is_empty() {
                return Ok(());
            }

            if whole_pack {
                let data = storage.get_with_size_hint(&pack_key, Some(pack_size)).await?;
                for (chunk_oid, offset, length) in &valid {
                    let start = *offset as usize + 5; // skip [type:1][size:4]
                    let end = *offset as usize + *length as usize;
                    match data.get(start..end) {
                        Some(payload) => {
                            if let Some(c) = &compressor
                                && !verify_chunk_content(c, chunk_oid, Bytes::copy_from_slice(payload))
                                    .await
                                    .is_verified()
                            {
                                tracing::error!(chunk = %chunk_oid, pack = %req.pack_oid, "batch-get: refusing to serve — inline verification failed for unverified pack");
                                write_batch_frame(&mut w, chunk_oid, &[]).await?;
                                continue;
                            }
                            write_batch_frame(&mut w, chunk_oid, payload).await?
                        }
                        None => {
                            tracing::warn!(chunk = %chunk_oid, pack = %req.pack_oid, "batch-get: pack_index entry out of bounds");
                            write_batch_frame(&mut w, chunk_oid, &[]).await?;
                        }
                    }
                }
            } else {
                let mut sorted = valid.clone();
                sorted.sort_unstable_by_key(|(_, off, _)| *off);
                let ranges = coalesce_ranges(&sorted, MAX_GAP_BYTES, MAX_RANGE_BYTES);
                for (range_start, range_end) in ranges {
                    let buf = storage
                        .get_range(&pack_key, range_start, range_end - range_start)
                        .await?;
                    for (chunk_oid, offset, length) in &sorted {
                        if *offset < range_start || *offset + *length as u64 > range_end {
                            continue;
                        }
                        let rel = (*offset - range_start) as usize + 5; // skip header
                        let rel_end = (*offset - range_start) as usize + *length as usize;
                        match buf.get(rel..rel_end) {
                            Some(payload) => {
                                if let Some(c) = &compressor
                                    && !verify_chunk_content(c, chunk_oid, Bytes::copy_from_slice(payload))
                                    .await
                                    .is_verified()
                                {
                                    tracing::error!(chunk = %chunk_oid, pack = %req.pack_oid, "batch-get: refusing to serve — inline verification failed for unverified pack");
                                    write_batch_frame(&mut w, chunk_oid, &[]).await?;
                                    continue;
                                }
                                write_batch_frame(&mut w, chunk_oid, payload).await?
                            }
                            None => {
                                tracing::warn!(chunk = %chunk_oid, pack = %req.pack_oid, "batch-get: range slice out of bounds");
                                write_batch_frame(&mut w, chunk_oid, &[]).await?;
                            }
                        }
                    }
                }
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(pack = %req.pack_oid, err = %e, "batch-get: stream write failed");
        }
    });

    let stream = ReaderStream::new(reader);
    let body = axum::body::Body::from_stream(stream);
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "application/octet-stream")
        .body(body)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
mod batch_get_tests {
    use super::*;
    use takewhale_compression::{Compressor, SmartCompressor};
    /// Writes one packed chunk (valid, decompressible) and registers it in the
    /// in-memory pack_index. Mirrors `write_corrupt_pack_entry` in
    /// handlers/transfer.rs but keeps the payload intact for round-trip tests.
    ///
    /// `storage` must be the same `Arc<dyn StorageBackend>` the handler under
    /// test will resolve via `get_or_init_storage` (i.e. namespace-prefixed
    /// per layout v2) — writing through a bare `LocalBackend` instead lands
    /// keys outside the namespace prefix the handler reads from.
    async fn write_pack_entry(
        state: &AppState,
        storage: &Arc<dyn StorageBackend>,
        repo: &str,
        pack_oid: &str,
        offset: u64,
        content: &[u8],
    ) -> (String, u32) {
        let chunk_id = Oid::hash(content).to_hex();
        let compressor = SmartCompressor::new();
        let compressed = compressor.compress(content).expect("compress");

        let mut entry_bytes = vec![0u8; 5]; // [type:1][size:4] header, unused by reader
        entry_bytes.extend_from_slice(&compressed);
        let length = entry_bytes.len() as u32;

        let pack_key = format!("packs/{}", pack_oid);
        let mut pack_bytes = storage.get(&pack_key).await.unwrap_or_default();
        // Pad to offset if needed (single-entry tests use offset == current len).
        if (pack_bytes.len() as u64) < offset {
            pack_bytes.resize(offset as usize, 0);
        }
        pack_bytes.truncate(offset as usize);
        pack_bytes.extend_from_slice(&entry_bytes);
        storage.put(&pack_key, &pack_bytes).await.expect("put pack");

        let loc = PackLoc {
            pack_oid: pack_oid.to_string(),
            offset,
            length,
            compressed_hash: Some(Oid::hash(&compressed).to_hex()),
        };
        {
            let mut idx = state.pack_index.write().await;
            idx.entry(repo.to_string())
                .or_default()
                .insert(chunk_id.clone(), loc);
        }
        (chunk_id, length)
    }

    async fn read_all_frames(reader: impl tokio::io::AsyncRead + Unpin) -> Vec<(String, Vec<u8>)> {
        use tokio::io::AsyncReadExt;
        let mut r = reader;
        let mut buf = Vec::new();
        r.read_to_end(&mut buf).await.unwrap();
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos + 36 <= buf.len() {
            let oid_bytes: [u8; 32] = buf[pos..pos + 32].try_into().unwrap();
            let oid = Oid::from_bytes(oid_bytes);
            pos += 32;
            let len = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            let data = buf[pos..pos + len].to_vec();
            pos += len;
            out.push((oid.to_hex(), data));
        }
        out
    }

    // ---- egress: pack-first proxy download, 90% whole-pack threshold ----

    /// Counts storage calls by key class so tests can see wasted round trips.
    #[derive(Debug)]
    struct KeyCountingBackend {
        inner: Arc<dyn StorageBackend>,
        /// Any call touching a `chunks/` key (the loose-copy lookups).
        loose_calls: Arc<std::sync::atomic::AtomicUsize>,
        /// Whole-object `get`s of `packs/` keys.
        pack_whole_gets: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl KeyCountingBackend {
        fn note(&self, key: &str) {
            if key.starts_with("chunks/") {
                self.loose_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    #[async_trait::async_trait]
    impl StorageBackend for KeyCountingBackend {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.note(key);
            if key.starts_with("packs/") {
                self.pack_whole_gets
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.inner.get(key).await
        }
        async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
            self.note(key);
            self.inner.get_range(key, offset, len).await
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.inner.put(key, data).await
        }
        async fn exists(&self, key: &str) -> anyhow::Result<bool> {
            self.note(key);
            self.inner.exists(key).await
        }
        async fn delete(&self, key: &str) -> anyhow::Result<()> {
            self.inner.delete(key).await
        }
        async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
            self.inner.list_objects(prefix).await
        }
        async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
            self.note(key);
            self.inner.head(key).await
        }
        async fn get_streaming(
            &self,
            key: &str,
        ) -> anyhow::Result<
            std::pin::Pin<
                Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
            >,
        > {
            self.note(key);
            self.inner.get_streaming(key).await
        }
    }

    struct CountingRepo {
        state: Arc<AppState>,
        storage: Arc<dyn StorageBackend>,
        repo: String,
        loose_calls: Arc<std::sync::atomic::AtomicUsize>,
        pack_whole_gets: Arc<std::sync::atomic::AtomicUsize>,
        _tmp: tempfile::TempDir,
    }

    async fn counting_repo() -> CountingRepo {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let inner = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let loose_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let pack_whole_gets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let storage: Arc<dyn StorageBackend> = Arc::new(KeyCountingBackend {
            inner,
            loose_calls: Arc::clone(&loose_calls),
            pack_whole_gets: Arc::clone(&pack_whole_gets),
        });
        state
            .storage_backends
            .write()
            .await
            .insert(repo_path, Arc::clone(&storage));
        CountingRepo {
            state,
            storage,
            repo,
            loose_calls,
            pack_whole_gets,
            _tmp: tmp,
        }
    }

    async fn body_bytes(resp: Response) -> Vec<u8> {
        use futures::TryStreamExt;
        let chunks: Vec<bytes::Bytes> = resp
            .into_body()
            .into_data_stream()
            .try_collect()
            .await
            .unwrap();
        chunks.concat()
    }

    /// A packed chunk has no loose copy: serving it must not first probe
    /// `chunks/<id>` (a guaranteed miss and a billed request).
    #[tokio::test]
    async fn packed_chunk_download_makes_no_loose_lookup() {
        let c = counting_repo().await;
        let pack_oid = "b".repeat(64);
        let (id, _) =
            write_pack_entry(&c.state, &c.storage, &c.repo, &pack_oid, 0, b"hello packed").await;
        c.loose_calls.store(0, std::sync::atomic::Ordering::SeqCst);

        let resp = download_chunk(
            Path((c.repo.clone(), id.clone())),
            State(Arc::clone(&c.state)),
            None,
        )
        .await
        .expect("packed chunk must be served");
        let data = body_bytes(resp).await;
        assert_eq!(
            SmartCompressor::new().decompress(&data).unwrap(),
            b"hello packed"
        );
        assert_eq!(
            c.loose_calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no lookup of the loose chunk key may precede the pack read"
        );
    }

    /// Behaviour preserved: a pack-index entry whose pack read fails still falls
    /// back to the loose copy, and only when there is none is the pack error
    /// reported.
    #[tokio::test]
    async fn pack_failure_falls_back_to_loose_copy_then_reports_the_pack_error() {
        let c = counting_repo().await;
        let pack_oid = "c".repeat(64);
        let content = b"loose and indexed";
        let compressed = SmartCompressor::new().compress(content).unwrap();
        let id = Oid::hash(content).to_hex();
        // Index points at a pack object that does not exist.
        {
            let mut idx = c.state.pack_index.write().await;
            idx.entry(c.repo.clone()).or_default().insert(
                id.clone(),
                PackLoc {
                    pack_oid: pack_oid.clone(),
                    offset: 0,
                    length: 5 + compressed.len() as u32,
                    compressed_hash: None,
                },
            );
        }

        // No loose copy: the pack's own failure is what is reported.
        let err = download_chunk(
            Path((c.repo.clone(), id.clone())),
            State(Arc::clone(&c.state)),
            None,
        )
        .await
        .expect_err("missing pack and no loose copy must fail");
        assert_eq!(err, StatusCode::INTERNAL_SERVER_ERROR);

        // With a loose copy, it is served exactly as before.
        c.storage
            .put(&format!("chunks/{id}"), &compressed)
            .await
            .unwrap();
        let resp = download_chunk(
            Path((c.repo.clone(), id)),
            State(Arc::clone(&c.state)),
            None,
        )
        .await
        .expect("loose copy must still be served");
        assert_eq!(body_bytes(resp).await, compressed);
    }

    #[test]
    fn whole_pack_threshold_is_ninety_percent() {
        assert!(!use_whole_pack(0, 0));
        assert!(
            !use_whole_pack(50, 100),
            "half used to trigger a whole read"
        );
        assert!(!use_whole_pack(89, 100));
        assert!(use_whole_pack(90, 100));
        assert!(use_whole_pack(100, 100));
    }

    /// Ten packed chunks; asking for six of them (a majority, but nowhere near
    /// all) must read just those ranges, not the whole pack.
    #[tokio::test]
    async fn partial_batch_get_reads_ranges_not_the_whole_pack() {
        let c = counting_repo().await;
        let pack_oid = "d".repeat(64);
        let mut entries = Vec::new();
        let mut offset = 0u64;
        for i in 0..10 {
            let body = format!("batch chunk {i} {}", "y".repeat(300)).into_bytes();
            let (id, len) =
                write_pack_entry(&c.state, &c.storage, &c.repo, &pack_oid, offset, &body).await;
            entries.push((id, offset, len));
            offset += len as u64;
        }
        let run = |specs: Vec<(String, u64, u32)>| {
            let state = Arc::clone(&c.state);
            let repo = c.repo.clone();
            let pack_oid = pack_oid.clone();
            let entries: Vec<BatchGetEntry> = specs
                .into_iter()
                .map(|(chunk_oid, offset, length)| BatchGetEntry {
                    chunk_oid,
                    offset,
                    length,
                })
                .collect();
            async move {
                let resp = batch_get_pack_chunks(
                    Path(repo),
                    State(state),
                    None,
                    Json(BatchGetRequest { pack_oid, entries }),
                )
                .await
                .expect("handler ok");
                body_bytes(resp).await
            }
        };

        c.pack_whole_gets
            .store(0, std::sync::atomic::Ordering::SeqCst);
        let partial = run(entries[..6].to_vec()).await;
        assert!(!partial.is_empty());
        assert_eq!(
            c.pack_whole_gets.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "60% of a pack must not trigger a whole-pack read"
        );

        let all = run(entries.clone()).await;
        assert!(all.len() > partial.len());
        assert_eq!(
            c.pack_whole_gets.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a request for the whole pack still reads it in one go"
        );
    }

    #[tokio::test]
    async fn batch_get_returns_correct_frames_for_two_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");

        // pack_oid must be a 64-char hex id (J6: batch_get_pack_chunks now
        // rejects non-hex pack_oid at the HTTP boundary).
        let pack_oid = "a".repeat(64);
        let (id_a, len_a) =
            write_pack_entry(&state, &storage, &repo, &pack_oid, 0, b"hello world").await;
        let (id_b, _) = write_pack_entry(
            &state,
            &storage,
            &repo,
            &pack_oid,
            len_a as u64,
            b"goodbye world",
        )
        .await;

        let req = BatchGetRequest {
            pack_oid: pack_oid.clone(),
            entries: vec![
                BatchGetEntry {
                    chunk_oid: id_a.clone(),
                    offset: 0,
                    length: len_a,
                },
                BatchGetEntry {
                    chunk_oid: id_b.clone(),
                    offset: 0,
                    length: 0,
                },
            ],
        };

        let resp = batch_get_pack_chunks(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(req),
        )
        .await
        .expect("handler ok");
        let body = resp.into_body();
        let reader = tokio_util::io::StreamReader::new(
            body.into_data_stream()
                .map(|r| r.map_err(std::io::Error::other)),
        );
        let frames = read_all_frames(reader).await;

        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].0, id_a);
        assert!(!frames[0].1.is_empty());
        assert_eq!(frames[1].0, id_b);
        assert!(!frames[1].1.is_empty());

        // Decompress and verify content round-trips.
        let compressor = SmartCompressor::new();
        let decompressed_a = compressor.decompress(&frames[0].1).expect("decompress a");
        assert_eq!(decompressed_a, b"hello world");
    }

    #[tokio::test]
    async fn batch_get_bogus_entry_returns_zero_length_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");

        let pack_oid = "a".repeat(64);
        let (id_a, len_a) =
            write_pack_entry(&state, &storage, &repo, &pack_oid, 0, b"real chunk").await;

        // Bogus entry: not present in pack_index at all.
        let bogus_id = Oid::hash(b"never registered").to_hex();

        let req = BatchGetRequest {
            pack_oid: pack_oid.clone(),
            entries: vec![
                BatchGetEntry {
                    chunk_oid: id_a.clone(),
                    offset: 0,
                    length: len_a,
                },
                BatchGetEntry {
                    chunk_oid: bogus_id.clone(),
                    offset: 9999, // client lies about offset; server must ignore this
                    length: 100,
                },
            ],
        };

        let resp = batch_get_pack_chunks(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(req),
        )
        .await
        .expect("handler ok");
        let body = resp.into_body();
        let reader = tokio_util::io::StreamReader::new(
            body.into_data_stream()
                .map(|r| r.map_err(std::io::Error::other)),
        );
        let frames = read_all_frames(reader).await;

        assert_eq!(frames.len(), 2);
        // Invalid entries are written first, ahead of valid ones.
        assert_eq!(frames[0].0, bogus_id);
        assert!(frames[0].1.is_empty(), "bogus entry must be zero-length");
        assert_eq!(frames[1].0, id_a);
        assert!(!frames[1].1.is_empty());
    }

    /// D2 (never-speculative reads): a pack still pending background content
    /// verification (`state.unverified_packs`) must have its corrupted
    /// entries refused, not streamed as if valid. Same poisoning technique
    /// as `write_pack_entry` above, with the last compressed byte flipped.
    async fn write_corrupt_pack_entry(
        state: &AppState,
        storage: &Arc<dyn StorageBackend>,
        repo: &str,
        pack_oid: &str,
        content: &[u8],
    ) -> String {
        let chunk_id = Oid::hash(content).to_hex();
        let compressor = SmartCompressor::new();
        let mut compressed = compressor.compress(content).expect("compress");
        let last = compressed.len() - 1;
        compressed[last] ^= 0xFF;

        let mut entry_bytes = vec![0u8; 5]; // [type:1][size:4] header, unused by reader
        entry_bytes.extend_from_slice(&compressed);
        let length = entry_bytes.len() as u32;

        let pack_key = format!("packs/{}", pack_oid);
        storage
            .put(&pack_key, &entry_bytes)
            .await
            .expect("put pack");

        let loc = PackLoc {
            pack_oid: pack_oid.to_string(),
            offset: 0,
            length,
            compressed_hash: None,
        };
        {
            let mut idx = state.pack_index.write().await;
            idx.entry(repo.to_string())
                .or_default()
                .insert(chunk_id.clone(), loc);
        }
        chunk_id
    }

    #[tokio::test]
    async fn batch_get_refuses_corrupted_entry_from_unverified_pack() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");

        let pack_oid = "a".repeat(64);
        let content = b"content that gets corrupted inside the pack";
        let chunk_id = write_corrupt_pack_entry(&state, &storage, &repo, &pack_oid, content).await;
        let length = {
            let idx = state.pack_index.read().await;
            idx.get(&repo).unwrap().get(&chunk_id).unwrap().length
        };
        state
            .unverified_packs
            .write()
            .await
            .entry(repo.clone())
            .or_default()
            .insert(pack_oid.clone());

        let req = BatchGetRequest {
            pack_oid: pack_oid.clone(),
            entries: vec![BatchGetEntry {
                chunk_oid: chunk_id.clone(),
                offset: 0,
                length,
            }],
        };

        let resp = batch_get_pack_chunks(
            Path(repo.clone()),
            State(Arc::clone(&state)),
            None,
            Json(req),
        )
        .await
        .expect("handler ok");
        let body = resp.into_body();
        let reader = tokio_util::io::StreamReader::new(
            body.into_data_stream()
                .map(|r| r.map_err(std::io::Error::other)),
        );
        let frames = read_all_frames(reader).await;

        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0, chunk_id);
        assert!(
            frames[0].1.is_empty(),
            "corrupted entry from an unverified pack must come back as a miss frame, not the bad bytes"
        );
    }
}

#[cfg(test)]
mod j6_path_traversal_tests {
    use super::*;

    /// J6: a `..`-bearing chunk_id must be rejected with 400 at the HTTP
    /// boundary, and must never reach storage.put — i.e. nothing is written
    /// outside the repo's own storage root.
    #[tokio::test]
    async fn upload_chunk_rejects_traversal_id_and_writes_nothing_outside_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        let evil_id = "../../../../evil".to_string();
        let outside_marker = tmp.path().parent().unwrap().join("evil");
        let _ = tokio::fs::remove_file(&outside_marker).await;

        let result = upload_chunk(
            Path((repo, evil_id)),
            State(Arc::clone(&state)),
            None,
            Bytes::from_static(b"pwned"),
        )
        .await;

        assert_eq!(result, Err(StatusCode::BAD_REQUEST));
        assert!(
            !outside_marker.exists(),
            "traversal upload must not escape the repo storage root"
        );
    }

    /// Same guard on the download path: a traversal chunk_id must 400, not
    /// leak an out-of-repo file's bytes back to the client.
    #[tokio::test]
    async fn download_chunk_rejects_traversal_id() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        let evil_id = "../secrets".to_string();
        let result = download_chunk(Path((repo, evil_id)), State(state), None).await;

        assert!(matches!(result, Err(StatusCode::BAD_REQUEST)));
    }

    /// Non-hex (but non-traversal) ids must also 400 — the guard is a hex
    /// shape check, not just a `..` denylist.
    #[tokio::test]
    async fn upload_chunk_rejects_non_hex_id() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        let result = upload_chunk(
            Path((repo, "not-a-valid-hex-id".to_string())),
            State(Arc::clone(&state)),
            None,
            Bytes::from_static(b"data"),
        )
        .await;

        assert_eq!(result, Err(StatusCode::BAD_REQUEST));
    }
}

#[cfg(test)]
mod chunk_content_verification_tests {
    use super::*;

    /// A client with a valid `repo:write` grant must not be able to store
    /// bytes that don't hash to their claimed chunk_id — the server has the
    /// full body in memory already, so it must verify before `storage.put`.
    #[tokio::test]
    async fn upload_chunk_rejects_body_not_matching_claimed_id_and_stores_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        // Compress real content but claim a chunk_id that doesn't match it.
        let content = b"the actual bytes being uploaded".to_vec();
        let compressor = SmartCompressor::new();
        let compressed = compressor.compress(&content).expect("compress");
        let wrong_id = blake3::hash(b"a completely different payload")
            .to_hex()
            .to_string();

        let result = upload_chunk(
            Path((repo.clone(), wrong_id.clone())),
            State(Arc::clone(&state)),
            None,
            Bytes::from(compressed),
        )
        .await;

        assert_eq!(result, Err(StatusCode::BAD_REQUEST));

        // Nothing must have been stored under the claimed (mismatched) id.
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let key = format!("chunks/{}", wrong_id);
        assert!(
            !storage.exists(&key).await.unwrap(),
            "poisoned chunk must not be persisted"
        );
    }

    /// `repair_remote` fixes a poisoned chunk by re-uploading correct bytes
    /// unconditionally via this same endpoint, under an id that already
    /// exists in storage. The content check must reject bad bytes, never
    /// refuse an overwrite — a correct body under an existing id must still
    /// succeed, or the only repair tool for this class of bug breaks.
    #[tokio::test]
    async fn upload_chunk_allows_correct_body_to_overwrite_existing_id() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        let content = b"content that repair_remote re-uploads".to_vec();
        let chunk_id = blake3::hash(&content).to_hex().to_string();
        let compressor = SmartCompressor::new();
        let compressed = compressor.compress(&content).expect("compress");

        // First upload establishes the chunk.
        let first = upload_chunk(
            Path((repo.clone(), chunk_id.clone())),
            State(Arc::clone(&state)),
            None,
            Bytes::from(compressed.clone()),
        )
        .await;
        assert_eq!(first, Ok(StatusCode::OK));

        // Second upload of the SAME correct bytes under the SAME (now
        // pre-existing) id — the repair path — must also succeed.
        let second = upload_chunk(
            Path((repo, chunk_id)),
            State(Arc::clone(&state)),
            None,
            Bytes::from(compressed),
        )
        .await;
        assert_eq!(second, Ok(StatusCode::OK));
    }
}

/// D1 (never-speculative reads): `download_chunk`'s pack-proxy branch must
/// inline-verify a slice from a pack still pending background content
/// verification (`state.unverified_packs`), and must NOT re-verify a slice
/// from a pack already marked verified — see `chunks.rs`'s `download_chunk`.
#[cfg(test)]
mod download_chunk_unverified_pack_tests {
    use super::*;

    /// Writes one packed chunk into storage and `pack_index` for `repo`.
    /// When `corrupt` is set, the last compressed byte is flipped so
    /// BLAKE3(decompressed) no longer matches the returned chunk id — same
    /// poisoning technique as `write_corrupt_pack_entry` in transfer.rs.
    async fn write_pack_entry(
        state: &AppState,
        storage: &Arc<dyn StorageBackend>,
        repo: &str,
        pack_oid: &str,
        content: &[u8],
        corrupt: bool,
    ) -> String {
        let chunk_id = Oid::hash(content).to_hex();
        let compressor = SmartCompressor::new();
        let mut compressed = compressor.compress(content).expect("compress");
        if corrupt {
            let last = compressed.len() - 1;
            compressed[last] ^= 0xFF;
        }

        let mut entry_bytes = vec![0u8; 5]; // [type:1][size:4] header, unused by reader
        entry_bytes.extend_from_slice(&compressed);
        let length = entry_bytes.len() as u32;

        let pack_key = format!("packs/{}", pack_oid);
        storage
            .put(&pack_key, &entry_bytes)
            .await
            .expect("put pack");

        let loc = PackLoc {
            pack_oid: pack_oid.to_string(),
            offset: 0,
            length,
            compressed_hash: None,
        };
        {
            let mut idx = state.pack_index.write().await;
            idx.entry(repo.to_string())
                .or_default()
                .insert(chunk_id.clone(), loc);
        }
        chunk_id
    }

    async fn setup(
        repo: &str,
    ) -> (
        tempfile::TempDir,
        Arc<AppState>,
        std::path::PathBuf,
        Arc<dyn StorageBackend>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join(repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        (tmp, state, repo_path, storage)
    }

    /// Marks a pack unverified exactly as `complete_pack` (or the startup
    /// sweep) would, via `state.unverified_packs` — the in-memory cache of
    /// the durable `.pending` marker.
    async fn mark_unverified(state: &AppState, repo: &str, pack_oid: &str) {
        state
            .unverified_packs
            .write()
            .await
            .entry(repo.to_string())
            .or_default()
            .insert(pack_oid.to_string());
    }

    /// #114: inline verification of an unverified pack refuses an entry that
    /// decodes past the chunk cap, even though it hashes to its id.
    #[tokio::test]
    async fn refuses_an_unverified_entry_that_decodes_past_the_cap() {
        let repo = "test-repo".to_string();
        let (_tmp, state, _repo_path, storage) = setup(&repo).await;
        let pack_oid = "b".repeat(64);
        let content = vec![0u8; takewhale_versioning::chunking::MAX_CHUNK_BYTES + 1];
        let chunk_id = write_pack_entry(&state, &storage, &repo, &pack_oid, &content, false).await;
        drop(content);
        mark_unverified(&state, &repo, &pack_oid).await;
        let resp = download_chunk(
            Path((repo.clone(), chunk_id)),
            State(Arc::clone(&state)),
            None,
        )
        .await;
        assert!(resp.is_err(), "a chunk past the cap must not be served");
    }

    #[tokio::test]
    async fn serves_good_bytes_from_an_unverified_pack_after_inline_verification() {
        let repo = "test-repo".to_string();
        let (_tmp, state, _repo_path, storage) = setup(&repo).await;
        let pack_oid = "a".repeat(64);
        let content = b"hello from an unverified pack";
        let chunk_id = write_pack_entry(&state, &storage, &repo, &pack_oid, content, false).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let resp = download_chunk(
            Path((repo.clone(), chunk_id.clone())),
            State(Arc::clone(&state)),
            None,
        )
        .await
        .expect("good bytes in an unverified pack must still be served");

        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let compressor = SmartCompressor::new();
        let decompressed = compressor.decompress(&body).expect("decompress");
        assert_eq!(decompressed, content);
    }

    #[tokio::test]
    async fn refuses_corrupted_bytes_from_an_unverified_pack() {
        let repo = "test-repo".to_string();
        let (_tmp, state, _repo_path, storage) = setup(&repo).await;
        let pack_oid = "b".repeat(64);
        let content = b"content that gets corrupted inside the pack";
        let chunk_id = write_pack_entry(&state, &storage, &repo, &pack_oid, content, true).await;
        mark_unverified(&state, &repo, &pack_oid).await;

        let result = download_chunk(
            Path((repo.clone(), chunk_id.clone())),
            State(Arc::clone(&state)),
            None,
        )
        .await;

        assert!(
            result.is_err(),
            "corrupted bytes in an unverified pack must never be served, got Ok"
        );
    }

    #[tokio::test]
    async fn skips_verification_for_a_pack_not_marked_unverified() {
        let repo = "test-repo".to_string();
        let (_tmp, state, _repo_path, storage) = setup(&repo).await;
        let pack_oid = "c".repeat(64);
        let content = b"this pack is treated as verified even though its bytes are corrupt";
        // Corrupted, but deliberately NOT registered in `unverified_packs` —
        // proves the fast path genuinely skips the check rather than
        // silently still verifying (which would make this assertion moot).
        let chunk_id = write_pack_entry(&state, &storage, &repo, &pack_oid, content, true).await;

        let resp = download_chunk(
            Path((repo.clone(), chunk_id.clone())),
            State(Arc::clone(&state)),
            None,
        )
        .await
        .expect("a pack absent from unverified_packs must be served without re-checking");

        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(!body.is_empty(), "corrupted-but-trusted bytes still served");
    }
}

/// C2 (streaming path proof): `download_chunk`'s loose-chunk success path
/// must call `get_streaming`, not the buffering `get()` — that's the whole
/// point of the change documented above `download_chunk`. Per that comment's
/// own history, `TAKEWHALE_STORAGE_STREAMING` gated code that no
/// request-serving caller ever reached; a test that can't tell `get` and
/// `get_streaming` apart would be equally worthless.
#[cfg(test)]
mod download_chunk_streaming_tests {
    use super::*;

    /// Wraps a real backend and counts calls to `get` and `get_streaming`
    /// separately. Mirrors `CountingBackend` in `transfer.rs`'s
    /// `presign_pack_downloads_verification_tests`.
    #[derive(Debug)]
    struct CountingBackend {
        inner: Arc<dyn StorageBackend>,
        get_calls: Arc<std::sync::atomic::AtomicUsize>,
        streaming_calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for CountingBackend {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.get_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.get(key).await
        }
        async fn get_streaming(
            &self,
            key: &str,
        ) -> anyhow::Result<
            std::pin::Pin<
                Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
            >,
        > {
            self.streaming_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.get_streaming(key).await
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
    }

    /// Every read of the chunk fails with a transient (not not-found) error.
    #[derive(Debug)]
    struct ResetBackend(Arc<dyn StorageBackend>);

    #[async_trait::async_trait]
    impl StorageBackend for ResetBackend {
        async fn get(&self, _key: &str) -> anyhow::Result<Vec<u8>> {
            anyhow::bail!("connection reset by peer")
        }
        async fn get_streaming(
            &self,
            _key: &str,
        ) -> anyhow::Result<
            std::pin::Pin<
                Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
            >,
        > {
            anyhow::bail!("connection reset by peer")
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

    /// Review (#131): the chunk-download 503 for a storage read that keeps
    /// failing carries `Retry-After`, so the client's `Retry::Safe` loop retries
    /// it instead of treating it as final.
    #[tokio::test]
    async fn download_chunk_storage_failure_503_carries_retry_after() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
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
            .insert(repo_path, Arc::new(ResetBackend(base)));

        let resp = download_chunk(Path((repo, "a".repeat(64))), State(state), None)
            .await
            .expect("a transient failure is a response, not an Err status");
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            resp.headers().get("retry-after").map(|v| v.as_bytes()),
            Some(&b"5"[..]),
            "a transient chunk-read 503 must say when to come back"
        );
    }

    #[tokio::test]
    async fn download_chunk_uses_get_streaming_not_get() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));

        // Build the real backend first, then wrap it and swap the wrapped
        // Arc into the cache `get_or_init_storage` reads from, so
        // `download_chunk`'s own internal lookup resolves to the counting
        // wrapper instead of the raw backend.
        let base_storage = get_or_init_storage(&state, &repo_path)
            .await
            .expect("storage");
        let get_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let streaming_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counting: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
            inner: base_storage,
            get_calls: Arc::clone(&get_calls),
            streaming_calls: Arc::clone(&streaming_calls),
        });
        state
            .storage_backends
            .write()
            .await
            .insert(repo_path.clone(), Arc::clone(&counting));

        let chunk_id = "a".repeat(64);
        let content = b"streamed chunk bytes, byte for byte".to_vec();
        counting
            .put(&format!("chunks/{}", chunk_id), &content)
            .await
            .expect("put chunk");

        let resp = download_chunk(Path((repo, chunk_id)), State(Arc::clone(&state)), None)
            .await
            .expect("download must succeed");

        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();

        assert_eq!(
            streaming_calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "download_chunk must call get_streaming exactly once"
        );
        assert_eq!(
            get_calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "download_chunk must not fall back to the buffering get()"
        );
        assert_eq!(
            body.as_ref(),
            content.as_slice(),
            "streamed body must be byte-identical to the stored chunk"
        );
    }
}

/// A chunk-delta whose base chunk lives in a cloud pack (registered through
/// `/packs/complete`, so only in `state.pack_index`, never loose) must be
/// accepted. Cloud packs are the DEFAULT push path, so a base that lands there
/// is the common case, not an edge: answering 424 forever made a fresh push
/// fail with "the server is missing the base chunk" (GA 20261201-ga-080rc1-6).
#[cfg(test)]
mod upload_chunk_delta_packed_base_tests {
    use super::*;

    struct Case {
        _tmp: tempfile::TempDir,
        state: Arc<AppState>,
        repo: String,
        repo_path: std::path::PathBuf,
        base_id: Oid,
        target_id: Oid,
        status: Result<StatusCode, StatusCode>,
    }

    /// The pack entry is filed under the real base's id. It holds the base
    /// itself, or (`packed_is_base == false`) other bytes; the delta is built
    /// against whatever the entry holds.
    async fn upload_over_packed(packed_is_base: bool) -> Case {
        let repo = "test-repo".to_string();
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path).await.unwrap();

        let base = b"base chunk bytes, long enough to delta against. ".repeat(64);
        let wrong = b"other bytes that are NOT the base the id names!! ".repeat(64);
        let target = [base.as_slice(), b" version two tail".as_slice()].concat();
        let (base_id, target_id) = (Oid::hash(&base), Oid::hash(&target));
        // A corrupt or forged entry: bytes X under the base's id, with a delta
        // that rebuilds the right target from X. Only a base-hash check stops it.
        let packed: &[u8] = if packed_is_base { &base } else { &wrong };

        // Base only in a pack + pack_index, exactly as `complete_pack` leaves it.
        let mut entry = vec![0u8; 5]; // [type:1][size:4] header
        entry.extend_from_slice(&SmartCompressor::new().compress(packed).unwrap());
        let pack_oid = "d".repeat(64);
        storage
            .put(&format!("packs/{pack_oid}"), &entry)
            .await
            .unwrap();
        state
            .pack_index
            .write()
            .await
            .entry(repo.clone())
            .or_default()
            .insert(
                base_id.to_hex(),
                PackLoc {
                    pack_oid,
                    offset: 0,
                    length: entry.len() as u32,
                    compressed_hash: None,
                },
            );

        let delta = takewhale_compression::Compressor::compress(
            &takewhale_compression::ZlibCompressor::default_level(),
            &takewhale_versioning::DeltaEncoder::encode(packed, &target).to_bytes(),
        )
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(DELTA_BASE_HEADER, base_id.to_hex().parse().unwrap());

        let status = upload_chunk_delta(
            Path((repo.clone(), target_id.to_hex())),
            State(Arc::clone(&state)),
            None,
            headers,
            Bytes::from(delta),
        )
        .await;
        Case {
            _tmp: tmp,
            state,
            repo,
            repo_path,
            base_id,
            target_id,
            status,
        }
    }

    /// #114: a packed base that decodes past the chunk cap is refused before
    /// the delta is looked at (500, not the 422 a bad delta would get).
    #[tokio::test]
    async fn a_packed_base_that_decodes_past_the_cap_is_refused() {
        let repo = "test-repo".to_string();
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let storage = get_or_init_storage(&state, &repo_path).await.unwrap();
        let base = vec![0u8; takewhale_versioning::chunking::MAX_CHUNK_BYTES + 1];
        let base_id = Oid::hash(&base);
        let mut entry = vec![0u8; 5];
        entry.extend_from_slice(&SmartCompressor::new().compress(&base).unwrap());
        drop(base);
        let pack_oid = "e".repeat(64);
        storage
            .put(&format!("packs/{pack_oid}"), &entry)
            .await
            .unwrap();
        state
            .pack_index
            .write()
            .await
            .entry(repo.clone())
            .or_default()
            .insert(
                base_id.to_hex(),
                PackLoc {
                    pack_oid,
                    offset: 0,
                    length: entry.len() as u32,
                    compressed_hash: None,
                },
            );
        let mut headers = HeaderMap::new();
        headers.insert(DELTA_BASE_HEADER, base_id.to_hex().parse().unwrap());
        let status = upload_chunk_delta(
            Path((repo.clone(), Oid::hash(b"target").to_hex())),
            State(Arc::clone(&state)),
            None,
            headers,
            Bytes::from_static(b"not a delta"),
        )
        .await;
        assert_eq!(status, Err(StatusCode::INTERNAL_SERVER_ERROR));
    }

    #[tokio::test]
    async fn a_delta_whose_base_is_in_a_cloud_pack_is_stored() {
        let c = upload_over_packed(true).await;
        assert_eq!(
            c.status,
            Ok(StatusCode::CREATED),
            "a base stored in a cloud pack is stored; 424 here is permanent"
        );
        let odb = get_or_init_odb(&c.state, &c.repo_path).await.unwrap();
        assert!(
            odb.chunk_exists(&c.target_id).await.unwrap(),
            "201 must mean the delta was stored"
        );
    }

    #[tokio::test]
    async fn a_packed_base_that_does_not_match_its_id_is_refused_and_evicted() {
        let c = upload_over_packed(false).await;
        assert_eq!(
            c.status,
            Err(StatusCode::INTERNAL_SERVER_ERROR),
            "wrong base bytes must not be accepted (not 424: retrying cannot help)"
        );
        let odb = get_or_init_odb(&c.state, &c.repo_path).await.unwrap();
        assert!(
            !odb.chunk_exists(&c.target_id).await.unwrap(),
            "nothing may be stored over a base that is not what its id says"
        );
        let still_indexed = c
            .state
            .pack_index
            .read()
            .await
            .get(&c.repo)
            .is_some_and(|m| m.contains_key(&c.base_id.to_hex()));
        assert!(!still_indexed, "the corrupt pack entry is evicted");
    }
}

/// #138: chunk and pack uploads are write-once, but a corrupt copy is replaced.
#[cfg(test)]
mod write_once_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use takewhale_compression::{Compressor, SmartCompressor};

    /// Counts writes that change storage: `put` calls and `put_new` calls that stored.
    #[derive(Debug)]
    struct WriteCounter {
        inner: Arc<dyn StorageBackend>,
        writes: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for WriteCounter {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            self.inner.put(key, data).await
        }
        async fn put_new(
            &self,
            key: &str,
            data: &[u8],
        ) -> anyhow::Result<takewhale_storage::PutOutcome> {
            let outcome = self.inner.put_new(key, data).await?;
            if outcome == takewhale_storage::PutOutcome::Stored {
                self.writes.fetch_add(1, Ordering::SeqCst);
            }
            Ok(outcome)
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
    }

    struct Repo {
        state: Arc<AppState>,
        repo: String,
        raw: Arc<dyn StorageBackend>,
        writes: Arc<AtomicUsize>,
        _tmp: tempfile::TempDir,
    }

    async fn counting_repo() -> Repo {
        let tmp = tempfile::tempdir().unwrap();
        let repo = "test-repo".to_string();
        let repo_path = tmp.path().join(&repo);
        tokio::fs::create_dir_all(&repo_path).await.unwrap();
        let state = Arc::new(AppState::new(tmp.path().to_path_buf()));
        let raw = get_or_init_storage(&state, &repo_path).await.unwrap();
        let writes = Arc::new(AtomicUsize::new(0));
        let counted: Arc<dyn StorageBackend> = Arc::new(WriteCounter {
            inner: Arc::clone(&raw),
            writes: Arc::clone(&writes),
        });
        state
            .storage_backends
            .write()
            .await
            .insert(repo_path, counted);
        Repo {
            state,
            repo,
            raw,
            writes,
            _tmp: tmp,
        }
    }

    fn chunk() -> (String, Vec<u8>) {
        let content = b"write-once chunk content".to_vec();
        let id = blake3::hash(&content).to_hex().to_string();
        (id, SmartCompressor::new().compress(&content).unwrap())
    }

    async fn upload(r: &Repo, id: &str, body: &[u8]) -> Result<StatusCode, StatusCode> {
        upload_chunk(
            Path((r.repo.clone(), id.to_string())),
            State(Arc::clone(&r.state)),
            None,
            Bytes::from(body.to_vec()),
        )
        .await
    }

    #[tokio::test]
    async fn chunk_upload_twice_does_not_rewrite() {
        let r = counting_repo().await;
        let (id, body) = chunk();
        assert_eq!(upload(&r, &id, &body).await, Ok(StatusCode::OK));
        assert_eq!(upload(&r, &id, &body).await, Ok(StatusCode::OK));
        assert_eq!(r.writes.load(Ordering::SeqCst), 1);
    }

    /// `repair_remote` re-uploads a good body over a corrupt stored chunk.
    #[tokio::test]
    async fn chunk_upload_replaces_a_corrupt_existing_chunk() {
        let r = counting_repo().await;
        let (id, body) = chunk();
        r.raw
            .put(&format!("chunks/{id}"), b"not a valid chunk")
            .await
            .unwrap();
        assert_eq!(upload(&r, &id, &body).await, Ok(StatusCode::OK));
        assert_eq!(r.raw.get(&format!("chunks/{id}")).await.unwrap(), body);
    }

    #[tokio::test]
    async fn pack_proxy_upload_twice_does_not_rewrite() {
        let r = counting_repo().await;
        let pack_id = "e".repeat(64);
        for _ in 0..2 {
            let resp = upload_pack_proxy(
                Path((r.repo.clone(), pack_id.clone())),
                State(Arc::clone(&r.state)),
                None,
                Bytes::from_static(b"pack bytes"),
            )
            .await;
            assert_eq!(resp, Ok(StatusCode::OK));
        }
        assert_eq!(r.writes.load(Ordering::SeqCst), 1);
    }
}
