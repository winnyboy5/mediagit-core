// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

// ============================================================================
// Raw File Serving Endpoints — HTTP "Download Raw" equivalent
// ============================================================================

/// Query parameters shared by file and tree endpoints
#[derive(serde::Deserialize)]
pub struct RefQueryParams {
    #[serde(rename = "ref", default = "default_ref_head")]
    ref_name: String,
}

/// JSON shape for a single entry in a tree listing response
#[derive(serde::Serialize)]
pub struct TreeEntryResponse {
    pub(super) name: String,
    pub(super) mode: String,
    pub(super) oid: String,
    #[serde(rename = "type")]
    pub(super) entry_type: String,
    /// Blob size in bytes; `None` for directories or an unreadable blob.
    pub(super) size: Option<u64>,
}

/// JSON response body for `GET /{repo}/tree[/{path}]`
#[derive(serde::Serialize)]
pub struct TreeListResponse {
    #[serde(rename = "ref")]
    pub(super) ref_name: String,
    pub(super) commit: String,
    pub(super) path: String,
    pub(super) entries: Vec<TreeEntryResponse>,
}

/// GET /{repo}/files/{*path}?ref=HEAD
///
/// Download a file from committed state. Streams chunked blobs via O(64KB) duplex
/// channel — memory usage is independent of file size.
pub async fn download_file_by_path(
    Path((repo, file_path)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    axum::extract::Query(params): axum::extract::Query<RefQueryParams>,
) -> Result<axum::response::Response<axum::body::Body>, StatusCode> {
    tracing::info!("GET /{}/files/{} ref={}", repo, file_path, params.ref_name);

    crate::security::validate_repo_name(&repo).map_err(|_| StatusCode::BAD_REQUEST)?;
    validate_file_path(&file_path)?;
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

    let odb = Arc::new(get_or_init_odb(&state, &repo_path).await?);
    let refdb = RefDatabase::new(repo_path.join(".takewhale"));

    let blob_oid = resolve_path_to_blob(&odb, &refdb, &params.ref_name, &file_path).await?;
    let filename = file_path
        .split('/')
        .next_back()
        .unwrap_or("file")
        .to_string();

    let manifest_opt = odb
        .get_chunk_manifest(&blob_oid)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    use axum::http::header;
    use axum::response::Response;

    if let Some(manifest) = manifest_opt {
        // The whole-file check below runs on the last chunk, so a zero-chunk
        // manifest would skip it; it can only be the empty blob.
        if manifest.chunks.is_empty() && blob_oid != Oid::hash(b"") {
            tracing::error!(oid = %blob_oid, "Zero-chunk manifest for a non-empty blob");
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        // Chunked blob: stream via duplex channel — O(64KB) memory regardless of file size.
        let total_size = manifest.total_size;
        // #115: a default push leaves a large file's chunks only in cloud
        // packs, known through `pack_index`. The ODB asks this source only when
        // a chunk (or its delta chain's base) is neither loose nor in a local
        // pack, and checks its bytes like any other. Browse is read-only, so a
        // corrupt entry fails the download and nothing is evicted.
        {
            let idx = state.pack_index.read().await;
            if !idx.contains_key(&repo) {
                drop(idx);
                load_jsonl_index(&state, &repo, &repo_path).await?;
            }
        }
        let source = crate::handlers::packed_read::CloudPackChunkSource::new(
            Arc::clone(&state),
            repo.clone(),
            get_or_init_storage(&state, &repo_path).await?,
            Arc::new(crate::handlers::repo_compressor(&state, &repo_path)?),
        );
        let (writer, reader) = duplex(64 * 1024);
        let odb_clone = Arc::clone(&odb);

        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let mut w = writer;
            // Whole-file check: per-chunk hashes cannot see a reordered or
            // omitted manifest entry. The last chunk is withheld until the
            // hash matches, so a bad file ends short of Content-Length and the
            // client sees a failed download instead of a clean one.
            let mut hasher = takewhale_versioning::hash::Hasher::new();
            let last = manifest.chunks.len().saturating_sub(1);
            for (idx, chunk_ref) in manifest.chunks.iter().enumerate() {
                match odb_clone
                    .get_chunk_with_source(&chunk_ref.id, Some(&source))
                    .await
                {
                    Ok(data) => {
                        hasher.update(&data);
                        if idx == last
                            && Oid::from_bytes(std::mem::take(&mut hasher).finalize()) != blob_oid
                        {
                            tracing::error!(
                                oid = %blob_oid,
                                "Chunked file failed whole-object verification; aborting download"
                            );
                            return;
                        }
                        if w.write_all(&data).await.is_err() {
                            tracing::warn!("Client disconnected during chunked file download");
                            return;
                        }
                    }
                    Err(e) => {
                        tracing::error!(
                            error = %e,
                            chunk_id = %chunk_ref.id,
                            "Failed to read chunk during file download"
                        );
                        return;
                    }
                }
            }
            // Dropping writer closes the duplex channel, signalling EOF to reader.
        });

        let stream = ReaderStream::new(reader);
        let body = axum::body::Body::from_stream(stream);
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, total_size)
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", filename),
            )
            .header("X-Takewhale-OID", blob_oid.to_hex())
            .header("X-Takewhale-Chunked", "true")
            .body(body)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    } else {
        // Non-chunked blob: read fully (fits in memory by definition — not chunked).
        let data = odb
            .read(&blob_oid)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let size = data.len();
        let body = axum::body::Body::from(bytes::Bytes::from(data));
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_LENGTH, size)
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", filename),
            )
            .header("X-Takewhale-OID", blob_oid.to_hex())
            .header("X-Takewhale-Chunked", "false")
            .body(body)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
}

/// GET /{repo}/tree/{*path}?ref=HEAD — List directory contents at path
pub async fn list_tree(
    Path((repo, dir_path)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    axum::extract::Query(params): axum::extract::Query<RefQueryParams>,
) -> Result<Json<TreeListResponse>, StatusCode> {
    tracing::info!("GET /{}/tree/{} ref={}", repo, dir_path, params.ref_name);
    list_tree_impl(repo, dir_path, state, auth_user, params.ref_name).await
}

/// GET /{repo}/tree?ref=HEAD — List root tree contents
pub async fn list_tree_root(
    Path(repo): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    axum::extract::Query(params): axum::extract::Query<RefQueryParams>,
) -> Result<Json<TreeListResponse>, StatusCode> {
    tracing::info!("GET /{}/tree ref={}", repo, params.ref_name);
    list_tree_impl(repo, String::new(), state, auth_user, params.ref_name).await
}
