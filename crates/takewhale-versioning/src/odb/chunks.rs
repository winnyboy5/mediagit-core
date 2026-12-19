// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

tokio::task_local! {
    /// Set inside [`ObjectDatabase::one_pass`].
    static ONE_PASS: ();
}

/// Cap on how many chunks `seed_similarity_from_manifest` will sample from a
/// previous manifest. Without a bound, seeding is O(prior chunk count ×
/// delta-chain depth) — every chunk of the previous version's manifest gets
/// a full `get_chunk` reconstruction. Override via
/// `TAKEWHALE_SIMILARITY_SEED_MAX_CHUNKS`.
/// Is this `storage.get` failure the plain "object does not exist" answer?
/// Every backend words it the same way (local, mock, GCS: `object not found:
/// <key>`; MinIO/S3: `NoSuchKey: object not found`; Azure: typed
/// `StorageError::NotFound`, same Display). Anything else is some other
/// failure and gets a probe before being believed.
fn is_plain_not_found(e: &anyhow::Error) -> bool {
    format!("{e:#}").to_lowercase().contains("object not found")
}

fn similarity_seed_max_chunks() -> usize {
    match std::env::var("TAKEWHALE_SIMILARITY_SEED_MAX_CHUNKS") {
        Ok(v) => v.parse::<usize>().unwrap_or_else(|_| {
            warn!(
                "TAKEWHALE_SIMILARITY_SEED_MAX_CHUNKS='{}' is not a valid usize, using default 256",
                v
            );
            256
        }),
        Err(_) => 256,
    }
}

/// Process-wide cap on concurrent large-chunk compressions during `add`.
///
/// Every file gets its own pool of up to 16 workers, and each worker used to
/// compress on its own blocking thread with nothing shared across files. A
/// zstd level-19 context is tens of MB, so one `add` of five WAV versions ran
/// ~80 contexts at once and peaked at 5.4-7.1 GB (measured 2026-10-19) for
/// 214 MB of input. More compressions than cores buy no throughput, only
/// memory, so the cap is the core count. `TAKEWHALE_ADD_COMPRESS_CONCURRENCY`
/// overrides it.
fn compress_permits() -> &'static tokio::sync::Semaphore {
    static PERMITS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        let n = std::env::var("TAKEWHALE_ADD_COMPRESS_CONCURRENCY")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or_else(|| num_cpus::get().clamp(2, 16));
        tokio::sync::Semaphore::new(n)
    })
}

/// Decompress a stored chunk-delta payload and apply it to `base`.
///
/// `max_result` refuses a delta that declares a bigger result BEFORE any output
/// buffer is allocated. Pass a chunk-sized bound for a payload from a remote.
fn apply_stored_delta(
    smart: &Option<Arc<SmartCompressor>>,
    compressor: &Arc<dyn Compressor>,
    base: &[u8],
    payload: &[u8],
    max_result: usize,
) -> anyhow::Result<Vec<u8>> {
    let delta_bytes = if let Some(smart) = smart {
        smart.decompress_typed(payload)
    } else {
        compressor.decompress(payload)
    }
    .map_err(|e| anyhow::anyhow!("Failed to decompress chunk delta: {}", e))?;
    let delta = Delta::from_bytes(&delta_bytes)
        .map_err(|e| anyhow::anyhow!("Failed to parse chunk delta: {}", e))?;
    if delta.result_size > max_result {
        anyhow::bail!(
            "chunk delta declares a {} byte result, larger than a chunk ({} bytes)",
            delta.result_size,
            max_result
        );
    }
    DeltaDecoder::apply(base, &delta)
        .map_err(|e| anyhow::anyhow!("Failed to apply chunk delta: {}", e))
}

/// Delta-encode `target` against `base` on a blocking thread.
///
/// The CLI runs `add` on a current-thread runtime, so encoding inline (zstd
/// level 19 with the base as dictionary, ~0.6 s per 1.3 MB chunk) ran every
/// chunk's encode back to back on the one thread that also drives all I/O
/// (BUG-018: 165 s for a 269 MB safetensors). Output bytes are unchanged.
/// Returns the serialized delta and its size ratio; when an XP encode is
/// rejected by `threshold` it falls back to the dictionary codec.
pub(crate) async fn encode_delta_blocking(
    base: Arc<Vec<u8>>,
    target: Vec<u8>,
    xp: Option<(u8, u8)>,
    threshold: f64,
) -> anyhow::Result<(Vec<u8>, f64)> {
    let _permit = compress_permits()
        .acquire()
        .await
        .map_err(|e| anyhow::anyhow!("delta permit: {}", e))?;
    tokio::task::spawn_blocking(move || {
        let ratio = |b: &[u8]| b.len() as f64 / target.len() as f64;
        let mut bytes = match xp {
            Some((w, phase)) => DeltaEncoder::encode_xor_planes(&base, &target, w, phase),
            None => DeltaEncoder::encode(&base, &target),
        }
        .to_bytes();
        // XP rejected: try the dictionary codec against the same base.
        if xp.is_some() && ratio(&bytes) >= threshold {
            bytes = DeltaEncoder::encode(&base, &target).to_bytes();
        }
        let r = ratio(&bytes);
        (bytes, r)
    })
    .await
    .map_err(|e| anyhow::anyhow!("delta encode task: {}", e))
}

/// Whether `chunk` takes part in chunk-delta: it may be nominated a delta base
/// and, if later chunks pick it, must be reachable in `base_chunk_cache`.
/// Single source of truth for the producer's similarity step AND the cache
/// insert, so chunks that can never be a base (tiny, or lossy/unknown-codec
/// video that is stored as-is) do not occupy the byte-weighted cache.
fn is_delta_candidate(
    delta_enabled: bool,
    chunk: &crate::chunking::ContentChunk,
    comp_type: CompressionObjectType,
) -> bool {
    use crate::chunking::{ChunkType, CodecHint};
    // A remote refuses a chunk delta whose result is over PREALLOC_LIMIT
    // (SEC-5), and unsplit atoms/elements can be bigger: store those whole.
    if !delta_enabled || chunk.data.len() < 4096 || chunk.data.len() > crate::delta::PREALLOC_LIMIT
    {
        return false;
    }
    let is_store_video_chunk = if chunk.codec_hint == CodecHint::Unknown {
        chunk.chunk_type == ChunkType::VideoStream
            && matches!(
                comp_type,
                CompressionObjectType::Mp4
                    | CompressionObjectType::Mov
                    | CompressionObjectType::Avi
                    | CompressionObjectType::Mkv
                    | CompressionObjectType::Webm
                    | CompressionObjectType::Flv
                    | CompressionObjectType::Wmv
                    | CompressionObjectType::Mpg
                    | CompressionObjectType::Mxf
            )
    } else {
        matches!(
            chunk.codec_hint,
            CodecHint::H264
                | CodecHint::H265
                | CodecHint::VP9
                | CodecHint::AV1
                | CodecHint::AAC
                | CodecHint::Opus
                | CodecHint::Vorbis
                | CodecHint::MP3
        )
    };
    !is_store_video_chunk
}

/// Granularity of the in-flight byte budget (one semaphore permit).
const INFLIGHT_UNIT: usize = 64 * 1024;

/// Default per-file in-flight budget in MiB (`TAKEWHALE_ADD_INFLIGHT_MB`). The
/// delta-base cache default must cover it: a base still in flight can only be
/// reached through the cache. Guarded by `cache_default_covers_inflight_budget`.
pub(crate) const DEFAULT_INFLIGHT_MB: usize = 128;

/// Byte budget for chunk data in flight between the forwarder and the write
/// workers (`TAKEWHALE_ADD_INFLIGHT_MB`, default 128). The channels are bounded
/// by COUNT, which at 2-8 MiB per chunk is hundreds of MiB; this bounds bytes,
/// so a slow backend backpressures the producer instead of growing RSS.
#[derive(Clone)]
pub(super) struct InflightBudget {
    sem: Arc<tokio::sync::Semaphore>,
    total: usize,
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) peak: Arc<std::sync::atomic::AtomicUsize>,
}

/// Holds budget for one chunk; releases it (and the accounting) on drop.
pub(super) struct InflightPermit {
    _permit: tokio::sync::OwnedSemaphorePermit,
    bytes: usize,
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for InflightPermit {
    fn drop(&mut self) {
        self.in_flight
            .fetch_sub(self.bytes, std::sync::atomic::Ordering::SeqCst);
    }
}

impl InflightBudget {
    pub(super) fn new(budget_bytes: usize) -> Self {
        let total = (budget_bytes / INFLIGHT_UNIT).max(1);
        Self {
            sem: Arc::new(tokio::sync::Semaphore::new(total)),
            total,
            in_flight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            peak: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn from_env() -> Self {
        let mb = std::env::var("TAKEWHALE_ADD_INFLIGHT_MB")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(DEFAULT_INFLIGHT_MB);
        Self::new(mb * 1024 * 1024)
    }

    /// Wait for `len` bytes of budget. A chunk bigger than the whole budget is
    /// clamped to it (it then runs alone) so it can never wait forever.
    /// `closed` is polled while waiting: if every worker died holding queued
    /// permits, nothing would ever release them.
    pub(super) async fn acquire(
        &self,
        len: usize,
        closed: impl Fn() -> bool,
    ) -> anyhow::Result<InflightPermit> {
        use std::sync::atomic::Ordering;
        let units = len.div_ceil(INFLIGHT_UNIT).clamp(1, self.total);
        loop {
            let wait = tokio::time::timeout(
                std::time::Duration::from_millis(500),
                self.sem.clone().acquire_many_owned(units as u32),
            )
            .await;
            match wait {
                Ok(Ok(permit)) => {
                    let bytes = units * INFLIGHT_UNIT;
                    let now = self.in_flight.fetch_add(bytes, Ordering::SeqCst) + bytes;
                    self.peak.fetch_max(now, Ordering::SeqCst);
                    return Ok(InflightPermit {
                        _permit: permit,
                        bytes,
                        in_flight: self.in_flight.clone(),
                    });
                }
                Ok(Err(_)) => anyhow::bail!("in-flight budget closed"),
                Err(_) if closed() => anyhow::bail!("Worker channel closed unexpectedly"),
                Err(_) => {}
            }
        }
    }
}

/// Read-ahead budget IN BYTES per file while reconstructing one chunked file
/// (`read_to_file`). Override via `TAKEWHALE_CHECKOUT_READAHEAD_BYTES`.
///
/// BYTES, not a chunk count, and that distinction is the whole point. A count
/// looks bounded and is not: chunk size is tuned to FILE size
/// (`get_chunk_params`) — 1 MB avg for files under 100 MB, 2 MB to 10 GB,
/// 4 MB avg / 16 MB max from 10 GB, 8 MB avg / 32 MB max past 100 GB. So a
/// fixed count of 8 costs ~512 KiB on a small file and up to 128 MB on a large
/// one, and it is large files that this project exists for. The first version
/// of this knob was a count of 8 with a comment claiming "~64 KiB chunks,
/// ~512 KiB of read-ahead"; the measured corpus is 4,073 chunks over a 10.03 GB
/// ODB, i.e. ~2.5 MB each, so that comment was wrong by ~40x and the real cost
/// would have been ~32 MB per file.
///
/// It also MULTIPLIES with `TAKEWHALE_CHECKOUT_PARALLELISM` (checkout.rs), which
/// runs up to `min(cpus, 8)` files at once: a per-file count of 8 became ~256 MB
/// typical and ~1 GB worst case across the checkout — against a client peak RSS
/// this project drove from 1,075 MB down to 289 MB. A byte budget holds the
/// product to `parallelism × this`, whatever the chunk size turns out to be.
///
/// DELIBERATELY a different name from `TAKEWHALE_CHECKOUT_PARALLELISM`: they are
/// independent axes, and one env var silently driving two axes with different
/// defaults is exactly what `TAKEWHALE_PACK_VERIFY_CONCURRENCY` did before it was
/// split.
///
/// Default 16 MiB per file, so the worst case across 8 concurrent files is
/// ~128 MB — the same ceiling the pre-pipelining code had (8 files × one 16 MB
/// chunk each). The pipelining is therefore free in memory terms.
fn checkout_readahead_bytes() -> u64 {
    std::env::var("TAKEWHALE_CHECKOUT_READAHEAD_BYTES")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(16 * 1024 * 1024)
}

/// Turn the byte budget into a concurrent-read count for THIS file, using the
/// manifest's own average chunk size rather than a guess.
///
/// Clamped to at least 2 (below that there is no pipelining left, and the
/// caller would be back to the serial loop this replaced) and at most 32 (past
/// which more in-flight local reads buy nothing and only add syscall churn).
pub(crate) fn checkout_chunk_prefetch_for(total_bytes: u64, chunk_count: usize) -> usize {
    if chunk_count == 0 {
        return 1;
    }
    let avg = (total_bytes / chunk_count as u64).max(1);
    let n = (checkout_readahead_bytes() / avg) as usize;
    n.clamp(2, 32)
}

/// DC-7: a chunk manifest as it goes to **local** storage.
///
/// A manifest names the file and lists the plaintext hash of every one of its
/// chunks, so leaving it in the clear hands an attacker the filename and a
/// confirmation oracle for content they can guess — most of what at-rest
/// encryption was bought to prevent.
///
/// Sealing lives here, at the storage boundary, and deliberately **not** in
/// `ChunkManifest::to_bytes`: the exact same bytes travel over the wire
/// (`PUT /manifests/{oid}`) and that format must not move. Storage writers
/// seal, storage readers open, everything else is untouched.
///
/// Keyed from the database's own compressor rather than the process-global
/// key, because the server holds a key per repository and has no process key
/// at all -- with the global, a server writing a manifest for a keyed
/// repository wrote it in the clear.
/// `data` if it hashes to `base_id`, else `None`. `get_chunk` verifies only
/// the terminal base of a delta chain, not the rebuilt result, and a loose
/// chunk can decompress cleanly to the wrong bytes; encoding a delta against
/// either would chain new data onto a corrupt base.
async fn verified_base(base_id: Oid, data: Vec<u8>) -> Option<Vec<u8>> {
    let (data, actual) = run_cpu(data.len(), move || {
        let h = Oid::hash(&data);
        (data, h)
    })
    .await
    .ok()?;
    if actual == base_id {
        Some(data)
    } else {
        warn!(base = %base_id, actual = %actual, "Delta base failed integrity check; storing chunk full");
        None
    }
}

fn seal_manifest<'a>(
    compressor: Option<&SmartCompressor>,
    bytes: &'a [u8],
) -> anyhow::Result<std::borrow::Cow<'a, [u8]>> {
    match compressor {
        Some(c) => c
            .seal_bytes(bytes.to_vec())
            .map(std::borrow::Cow::Owned)
            .map_err(|e| anyhow::anyhow!("Failed to seal chunk manifest: {e}")),
        None => takewhale_compression::seal_at_rest(bytes)
            .map_err(|e| anyhow::anyhow!("Failed to seal chunk manifest: {e}")),
    }
}

/// Seal bytes that arrived from a **remote**, for storage in this database.
///
/// Two rules, both learned the hard way:
///
/// 1. **Never wrap twice.** Since DC-7/D4 the server holds the repository key
///    and hands back exactly what the client uploaded, so on an encrypted repo
///    these arrive already sealed. A second envelope unseals to a first one,
///    which the codec sniffer calls uncompressed and returns as content --
///    caught only by the chunk's hash check, and reported as corruption.
/// 2. **Key from the database, not the process.** `seal_at_rest` reads the
///    process-global key, which the server does not have; a per-repo-keyed
///    database would silently store plaintext through it.
fn seal_from_wire<'a>(
    compressor: Option<&SmartCompressor>,
    data: &'a [u8],
) -> anyhow::Result<std::borrow::Cow<'a, [u8]>> {
    if takewhale_compression::is_sealed(data) {
        return Ok(std::borrow::Cow::Borrowed(data));
    }
    match compressor {
        Some(c) => Ok(std::borrow::Cow::Owned(c.seal_bytes(data.to_vec())?)),
        None => Ok(takewhale_compression::seal_at_rest(data)?),
    }
}

/// Inverse of [`seal_manifest`]. Every local reader of `manifests/<oid>` must
/// come through here — a raw `storage.get` is the "ODB bypass" defect this
/// codebase has shipped six times, and on a keyed repo it now returns
/// ciphertext that `from_bytes` will misparse.
fn open_manifest<'a>(
    compressor: Option<&SmartCompressor>,
    bytes: &'a [u8],
) -> anyhow::Result<std::borrow::Cow<'a, [u8]>> {
    match compressor {
        Some(c) => c
            .open_bytes(bytes)
            .map_err(|e| anyhow::anyhow!("Failed to open chunk manifest: {e}")),
        None => takewhale_compression::open_at_rest(bytes)
            .map_err(|e| anyhow::anyhow!("Failed to open chunk manifest: {e}")),
    }
}

impl ObjectDatabase {
    /// Try to store a chunk as delta against a similar existing chunk.
    ///
    /// Returns `true` if the chunk was successfully stored as a delta,
    /// `false` if the caller should store the full chunk instead.
    ///
    /// This is shared between `write_chunked()` (in-memory) and
    /// `write_chunked_from_file()` (streaming) paths.
    async fn try_store_chunk_as_delta(
        &self,
        chunk: &crate::chunking::ContentChunk,
        _filename: Option<&str>,
        min_similarity: f64,
        size_ratio_threshold: f64,
    ) -> anyhow::Result<bool> {
        if !self.delta_enabled
            || chunk.data.len() < 4096
            || chunk.data.len() > crate::delta::PREALLOC_LIMIT
        {
            return Ok(false);
        }

        // Create metadata for this chunk
        let mut chunk_meta = crate::similarity::ObjectMetadata::new(
            chunk.id,
            chunk.data.len(),
            crate::ObjectType::Blob,
            None, // Chunks don't have individual filenames
        );
        chunk_meta.generate_samples(&chunk.data);

        // Check for similar chunk with type-aware thresholds
        let detector = self.similarity_detector.read().await;
        let similar = detector.find_similar_with_size_ratio(
            &chunk_meta,
            min_similarity,
            size_ratio_threshold,
        );
        drop(detector); // Release read lock

        if let Some((nominated_base, score)) = similar {
            // One walk answers both questions: would this close a cycle, and
            // how deep is the nominated base already? Deriving depth from a
            // second traversal would double the small-file I/O per chunk.
            //
            // Cycles: without this, parallel adds of similar chunks can produce
            // A→B and B→A on disk, which makes both unreadable.
            //
            // Depth: this path loads its base with `get_chunk`, which happily
            // reconstructs *through* an existing chain — so without a depth
            // guard each similar chunk adds a hop and the chain grows without
            // bound until `get_chunk` refuses it and the data is unreadable.
            let base_id = if nominated_base == chunk.id {
                debug!(
                    chunk_id = %chunk.id,
                    "Refusing chunk delta — self-loop, falling back to full chunk"
                );
                let mut detector = self.similarity_detector.write().await;
                detector.add_object(chunk_meta);
                return Ok(false);
            } else {
                let (resolved, observed) =
                    resolve_delta_base_observing(&*self.storage, nominated_base, chunk.id).await;
                // Memoize the chain this walk just read so the guard below can
                // re-check it without storage I/O inside the lock.
                self.delta_written_pairs
                    .lock()
                    .await
                    .merge_observed(observed);
                match resolved {
                    Some(id) => id,
                    None => {
                        debug!(
                            chunk_id = %chunk.id,
                            base_id = %nominated_base,
                            "Refusing chunk delta — cycle or unresolvable chain, falling back to full chunk"
                        );
                        let mut detector = self.similarity_detector.write().await;
                        detector.add_object(chunk_meta);
                        return Ok(false);
                    }
                }
            };

            // Try to load base chunk and create delta
            let base_data = match self.get_chunk(&base_id).await {
                Ok(data) => verified_base(base_id, data).await,
                Err(_) => None,
            };
            if let Some(base_data) = base_data {
                // Create delta
                let delta = DeltaEncoder::encode(&base_data, &chunk.data);
                let delta_bytes = delta.to_bytes();

                // Only use delta if beneficial (codec-aware threshold)
                let delta_ratio = delta_bytes.len() as f64 / chunk.data.len() as f64;
                let threshold = delta_ratio_threshold(chunk.codec_hint, chunk.chunk_type);
                if delta_ratio < threshold {
                    // Store chunk delta
                    let delta_key = format!("chunk-deltas/{}", chunk.id.to_hex());
                    let compressed_delta = if let Some(smart_comp) = &self.smart_compressor {
                        smart_comp
                            .compress_typed(&delta_bytes, CompressionObjectType::Unknown)
                            .map_err(|e| anyhow::anyhow!("Failed to compress chunk delta: {}", e))?
                    } else {
                        self.compressor
                            .compress(&delta_bytes)
                            .map_err(|e| anyhow::anyhow!("Failed to compress chunk delta: {}", e))?
                    };

                    // TOCTOU guard FIRST: check+register before any I/O.  If the
                    // reverse pair (base_id, chunk.id) is already committed, skip all
                    // writes — no orphaned binary on disk.
                    //
                    // The re-check is serialized with the *registration*, not with
                    // the meta write: the walk at the top of this fn races with
                    // concurrent writers (three parallel writes can form A→B→C→A
                    // with every pre-walk passing, because no meta is on disk yet).
                    // Registering under the lock, strictly before the meta reaches
                    // disk, means whichever write closes a loop sees the completed
                    // chain in memory and refuses — see `DeltaGraph`.
                    if !commit_delta_pair(
                        &*self.storage,
                        &self.delta_written_pairs,
                        chunk.id,
                        base_id,
                    )
                    .await
                    {
                        debug!(
                            chunk_id = %chunk.id,
                            base_id = %base_id,
                            "Refusing chunk delta at commit — concurrent writes would close a cycle or exceed max depth"
                        );
                        let mut detector = self.similarity_detector.write().await;
                        detector.add_object(chunk_meta);
                        return Ok(false);
                    }

                    // Payload FIRST, `.meta` LAST. Every existence probe (add dedup,
                    // `chunk_exists`, the server's `check_chunk_deltas_exist`) reads
                    // only `.meta`, so `.meta` must never land before its payload: a
                    // kill between the two writes would leave a chunk that reports
                    // present but cannot be read, and the next add would dedup
                    // against it. In this order a kill leaves only a payload with no
                    // `.meta`: nothing routes to it, and a later delta of the chunk
                    // overwrites it. `gc` collects a payload with no `.meta` once
                    // past the grace period, live chunk id or not.
                    if let Err(e) = self.storage.put(&delta_key, &compressed_delta).await {
                        // Drop the registration too, or the guard would refuse a
                        // legitimate delta for this chunk later in the same run.
                        rollback_delta_pair(&self.delta_written_pairs, chunk.id, base_id).await;
                        return Err(anyhow::anyhow!("Failed to store chunk delta binary: {}", e));
                    }
                    let meta_key = format!("chunk-deltas/{}.meta", chunk.id.to_hex());
                    let meta_data = format!("base:{}", base_id.to_hex());
                    if let Err(e) = self.storage.put(&meta_key, meta_data.as_bytes()).await
                        && !self.storage.exists(&meta_key).await.unwrap_or(false)
                    {
                        rollback_delta_pair(&self.delta_written_pairs, chunk.id, base_id).await;
                        return Err(e.context("Failed to store chunk delta meta"));
                    }
                    debug!(
                        chunk_id = %chunk.id,
                        base_id = %base_id,
                        original_size = chunk.data.len(),
                        delta_size = delta_bytes.len(),
                        ratio = delta_ratio,
                        similarity = score.score,
                        "Stored chunk as delta"
                    );
                    return Ok(true);
                }
            }
        }

        // Register this chunk for future similarity matching
        let mut detector = self.similarity_detector.write().await;
        detector.add_object(chunk_meta);

        Ok(false)
    }

    /// Write object with chunking support for large media files
    ///
    /// Splits the object into chunks, stores each chunk individually,
    /// and creates a manifest for reconstruction. Enables chunk-level
    /// deduplication across files.
    ///
    /// # Arguments
    ///
    /// * `obj_type` - Type of the object (Blob, Tree, or Commit)
    /// * `data` - Object content
    /// * `filename` - Filename for media-aware chunking
    ///
    /// # Returns
    ///
    /// The OID (BLAKE3 hash) of the original data
    pub async fn write_chunked(
        &self,
        obj_type: ObjectType,
        data: &[u8],
        filename: &str,
    ) -> anyhow::Result<Oid> {
        // If chunking not enabled, fall back to standard write
        if self.chunk_strategy.is_none() {
            return self.write_with_path(obj_type, data, filename).await;
        }

        // Skip chunking for small files (<1MB) to avoid overhead
        // Files 1-10MB benefit from chunking for delta encoding
        const MIN_CHUNK_SIZE: usize = 1024 * 1024; // 1MB
        if data.len() < MIN_CHUNK_SIZE {
            debug!(
                size = data.len(),
                threshold = MIN_CHUNK_SIZE,
                "File too small for chunking, using standard write"
            );
            return self.write_with_path(obj_type, data, filename).await;
        }

        // Skip chunking for small compressed formats that don't benefit from chunking
        // Note: Video formats (MP4, MOV, AVI, WebM) ARE chunked because:
        // - Chunking enables partial deduplication (shared intros/outros)
        // - Large videos benefit from chunk-level delta encoding
        // - Enables resumable transfers for large files
        if !filename.is_empty() {
            let compression_type = CompressionObjectType::from_path(filename);
            let should_skip_chunking = matches!(
                compression_type,
                // Compressed images: typically small, don't benefit from chunking
                CompressionObjectType::Jpeg
                    | CompressionObjectType::Png
                    | CompressionObjectType::Gif
                    | CompressionObjectType::Webp
                    | CompressionObjectType::Avif
                    | CompressionObjectType::Heic
                    // Compressed audio: typically small files
                    | CompressionObjectType::Mp3
                    | CompressionObjectType::Aac
                    | CompressionObjectType::Ogg // Note: Video formats (Mp4, Mov, Avi, Webm) are NOT skipped
                                                 // They benefit from chunking for partial dedup and large file handling
            );

            if should_skip_chunking {
                debug!(
                    file_type = ?compression_type,
                    size = data.len(),
                    "Small compressed format detected, skipping chunking"
                );
                return self.write_with_path(obj_type, data, filename).await;
            }
        }

        // Compute OID from original data (git compatibility)
        let oid = Oid::hash(data);

        debug!(
            oid = %oid,
            size = data.len(),
            filename = filename,
            "Writing chunked object"
        );

        // Check if object already exists
        let key = oid.to_hex();
        let exists = self.storage.exists(&key).await.map_err(|e| {
            anyhow::anyhow!("Failed to check if chunked object {} exists: {}", key, e)
        })?;
        if exists {
            debug!(oid = %oid, "Chunked object already exists (deduplicated)");
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, false);
            return Ok(oid);
        }

        // Create chunker with configured strategy
        let chunker = ContentChunker::with_seed(self.chunk_strategy.unwrap(), self.cdc_seed);

        // Chunk the data
        let chunks = chunker.chunk(data, filename).await.map_err(|e| {
            anyhow::anyhow!(
                "Failed to chunk data for {} (size: {} bytes): {}",
                filename,
                data.len(),
                e
            )
        })?;

        info!(
            oid = %oid,
            chunks = chunks.len(),
            total_size = data.len(),
            "Chunked object into {} chunks",
            chunks.len()
        );

        // Store each chunk with smart compression and optional delta encoding
        let min_similarity = crate::similarity::get_similarity_threshold(Some(filename));
        let size_ratio_threshold = crate::similarity::get_size_ratio_threshold(Some(filename));

        for chunk in &chunks {
            // Use to_hex() for consistent storage paths (LocalBackend handles sharding)
            let chunk_key = format!("chunks/{}", chunk.id.to_hex());

            // Check if chunk already exists (deduplication at chunk level)
            // Also check delta storage for chunks stored as deltas
            let chunk_exists = self.storage.exists(&chunk_key).await.map_err(|e| {
                anyhow::anyhow!("Failed to check chunk existence for {}: {}", chunk_key, e)
            })?;
            let delta_exists = self
                .storage
                .exists(&format!("chunk-deltas/{}.meta", chunk.id.to_hex()))
                .await
                .unwrap_or(false);

            if !chunk_exists && !delta_exists {
                // Try delta encoding first via shared helper
                let stored_as_delta = self
                    .try_store_chunk_as_delta(
                        chunk,
                        Some(filename),
                        min_similarity,
                        size_ratio_threshold,
                    )
                    .await?;

                // Store full chunk if delta wasn't beneficial
                if !stored_as_delta {
                    // For demuxed container chunks with a known codec, use per-chunk
                    // codec-aware compression (matching the streaming/parallel path).
                    let codec_hint = to_chunk_codec_hint(chunk.codec_hint, chunk.chunk_type);
                    let compressed = if let Some(smart_comp) = &self.smart_compressor {
                        // Try codec-aware compression first
                        match smart_comp.compress_by_codec(&chunk.data, codec_hint) {
                            Some(result) => result.map_err(|e| {
                                anyhow::anyhow!(
                                    "Failed to compress chunk {} (codec): {}",
                                    chunk_key,
                                    e
                                )
                            })?,
                            _ => {
                                // Unknown codec → fall back to file-level strategy
                                let chunk_comp_type = if !filename.is_empty() {
                                    CompressionObjectType::from_path(filename)
                                } else {
                                    CompressionObjectType::Unknown
                                };
                                smart_comp
                                    .compress_typed_with_size(&chunk.data, chunk_comp_type)
                                    .map_err(|e| {
                                        anyhow::anyhow!(
                                            "Failed to compress chunk {}: {}",
                                            chunk_key,
                                            e
                                        )
                                    })?
                            }
                        }
                    } else {
                        self.compressor.compress(&chunk.data).map_err(|e| {
                            anyhow::anyhow!("Failed to compress chunk {}: {}", chunk_key, e)
                        })?
                    };

                    self.storage
                        .put_new(&chunk_key, &compressed)
                        .await
                        .map_err(|e| {
                            anyhow::anyhow!(
                                "Failed to store chunk {} (size: {} bytes): {}",
                                chunk_key,
                                compressed.len(),
                                e
                            )
                        })?;

                    debug!(
                        chunk_id = %chunk.id,
                        original_size = chunk.data.len(),
                        compressed_size = compressed.len(),
                        chunk_type = ?chunk.chunk_type,
                        "Stored full chunk"
                    );
                }
            } else {
                debug!(chunk_id = %chunk.id, "Chunk already exists (deduplicated)");
            }
        }

        // Create chunk manifest
        let manifest =
            crate::chunking::ChunkManifest::from_chunks(chunks, Some(filename.to_string()));

        // Store manifest (use to_hex() for consistent storage paths)
        let manifest_key = format!("manifests/{}", oid.to_hex());
        let manifest_data = manifest.to_bytes().map_err(|e| {
            anyhow::anyhow!("Failed to serialize chunk manifest for {}: {}", oid, e)
        })?;
        let manifest_data = seal_manifest(self.smart_compressor.as_deref(), &manifest_data)?;
        self.storage
            .put(&manifest_key, &manifest_data)
            .await
            .map_err(|e| {
                anyhow::anyhow!(
                    "Failed to store chunk manifest {} (size: {} bytes): {}",
                    manifest_key,
                    manifest_data.len(),
                    e
                )
            })?;

        info!(
            oid = %oid,
            chunks = manifest.chunk_count(),
            "Stored chunk manifest"
        );

        // Update metrics
        let mut metrics = self.metrics.write().await;
        metrics.record_write(data.len() as u64, true);

        // NOTE: Don't cache full data for chunked objects - individual chunks are
        // already stored and the manifest provides reconstruction. Caching the full
        // data here would duplicate memory (e.g. 55MB WAV → 3.4GB RAM).

        Ok(oid)
    }

    /// Write chunked object with parallel chunk processing
    ///
    /// Uses a producer-consumer pipeline for high-throughput staging:
    /// - Producer: chunks the data (FastCDC/MediaAware)
    /// - Workers: dedup → similarity → delta/compress → store (in parallel)
    /// - Assembler: collects results, sorts by sequence, builds manifest
    ///
    /// Falls back to sequential `write_chunked()` for small files or when
    /// chunking is not enabled.
    pub async fn write_chunked_parallel(
        &self,
        obj_type: ObjectType,
        data: &[u8],
        filename: &str,
    ) -> anyhow::Result<Oid> {
        // Reuse same guards as write_chunked()
        if self.chunk_strategy.is_none() {
            return self.write_with_path(obj_type, data, filename).await;
        }

        const MIN_CHUNK_SIZE: usize = 1024 * 1024; // 1MB
        if data.len() < MIN_CHUNK_SIZE {
            return self.write_with_path(obj_type, data, filename).await;
        }

        // Skip chunking for small compressed formats
        if !filename.is_empty() {
            let compression_type = CompressionObjectType::from_path(filename);
            let should_skip = matches!(
                compression_type,
                CompressionObjectType::Jpeg
                    | CompressionObjectType::Png
                    | CompressionObjectType::Gif
                    | CompressionObjectType::Webp
                    | CompressionObjectType::Avif
                    | CompressionObjectType::Heic
                    | CompressionObjectType::Mp3
                    | CompressionObjectType::Aac
                    | CompressionObjectType::Ogg
            );
            if should_skip {
                return self.write_with_path(obj_type, data, filename).await;
            }
        }

        // Compute OID from original data
        let oid = Oid::hash(data);

        // Check if object already exists
        let key = oid.to_hex();
        if self
            .storage
            .exists(&key)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to check object existence: {}", e))?
        {
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, false);
            return Ok(oid);
        }

        // Check manifest existence too
        if self.dedup_to_manifest(&key).await {
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, false);
            return Ok(oid);
        }

        // Chunk the data
        let chunker = ContentChunker::with_seed(self.chunk_strategy.unwrap(), self.cdc_seed);
        let chunks = chunker
            .chunk(data, filename)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to chunk data: {}", e))?;

        let num_chunks = chunks.len();
        info!(oid = %oid, chunks = num_chunks, size = data.len(), "Parallel chunked write");

        // Compute type-aware thresholds once
        let min_similarity = crate::similarity::get_similarity_threshold(Some(filename));
        let size_ratio_threshold = crate::similarity::get_size_ratio_threshold(Some(filename));
        let comp_type = if !filename.is_empty() {
            CompressionObjectType::from_path(filename)
        } else {
            CompressionObjectType::Unknown
        };

        // For small chunk counts, sequential is faster (no channel overhead).
        // Threshold lowered to 2: even two chunks benefit from parallel I/O.
        if num_chunks <= 2 {
            return self.write_chunked(obj_type, data, filename).await;
        }

        // --- Parallel pipeline ---
        //
        // Determinism note: similarity query + detector registration happen in
        // the producer, in strict chunk-sequence order. This makes chunk-delta
        // base selection a deterministic function of (prior-commit state, chunk
        // bytes, chunk order) — independent of worker scheduling. Workers then
        // run the expensive encode/compress/store step in parallel against a
        // pre-selected `base_oid_opt`.
        let num_workers = std::env::var("TAKEWHALE_CHUNK_WRITE_CONCURRENCY")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or_else(num_cpus::get)
            .min(num_chunks)
            .max(2);
        let (tx, rx) =
            async_channel::bounded::<(usize, crate::chunking::ContentChunk, Option<Oid>)>(64);

        // Producer: sequential similarity phase, then hand off to workers.
        let producer_similarity_detector = self.similarity_detector.clone();
        let producer_delta_enabled = self.delta_enabled;
        let producer_base_chunk_cache = self.base_chunk_cache.clone();
        let producer = tokio::spawn(async move {
            for (seq_id, chunk) in chunks.into_iter().enumerate() {
                let delta_candidate = is_delta_candidate(producer_delta_enabled, &chunk, comp_type);
                let base_oid_opt: Option<Oid> = if delta_candidate {
                    let mut chunk_meta = crate::similarity::ObjectMetadata::new(
                        chunk.id,
                        chunk.data.len(),
                        crate::ObjectType::Blob,
                        None,
                    );
                    chunk_meta.generate_samples(&chunk.data);

                    let detector = producer_similarity_detector.read().await;
                    let similar = detector.find_similar_with_size_ratio(
                        &chunk_meta,
                        min_similarity,
                        size_ratio_threshold,
                    );
                    drop(detector);

                    let base_oid = similar.map(|(oid, _)| oid);
                    // Optimistic marking: we don't know yet if the worker will
                    // succeed at delta encoding (ratio gate may reject it).
                    // Marking `is_delta = true` pessimistically would shrink the
                    // base pool for later chunks.  Keep it `false` so every
                    // registered chunk remains available as a future base.
                    // Shallow depth-2 chains are bounded and were already
                    // possible in the old concurrent pipeline.
                    chunk_meta.is_delta = false;

                    let mut detector = producer_similarity_detector.write().await;
                    detector.add_object(chunk_meta);
                    drop(detector);

                    base_oid
                } else {
                    None
                };

                // Pre-cache the chunk's raw data so that workers looking for
                // this chunk as a delta base can find it even before it has been
                // compressed and stored to the backend.
                if delta_candidate {
                    producer_base_chunk_cache
                        .insert(chunk.id, Arc::new(chunk.data.clone()))
                        .await;
                }

                if tx.send((seq_id, chunk, base_oid_opt)).await.is_err() {
                    break; // receivers dropped
                }
            }
            // tx is dropped here, closing the channel
        });

        // Spawn worker tasks
        let mut worker_handles = Vec::with_capacity(num_workers);
        for _ in 0..num_workers {
            let rx = rx.clone();
            let storage = self.storage.clone();
            let compressor = self.compressor.clone();
            let smart_comp = self.smart_compressor.clone();
            let base_chunk_cache = self.base_chunk_cache.clone();
            let delta_pairs = self.delta_written_pairs.clone();

            let handle = tokio::spawn(async move {
                let mut results: Vec<(usize, ChunkRef)> = Vec::new();

                while let Ok((seq_id, chunk, base_oid_opt)) = rx.recv().await {
                    let chunk_ref = ChunkRef {
                        id: chunk.id,
                        offset: chunk.offset,
                        size: chunk.size,
                        chunk_type: chunk.chunk_type,
                        codec_hint: chunk.codec_hint,
                    };

                    // 1. Dedup check
                    let chunk_key = format!("chunks/{}", chunk.id.to_hex());
                    let delta_meta_key = format!("chunk-deltas/{}.meta", chunk.id.to_hex());

                    let chunk_exists = storage.exists(&chunk_key).await.unwrap_or(false);
                    let delta_exists = storage.exists(&delta_meta_key).await.unwrap_or(false);

                    if chunk_exists || delta_exists {
                        debug!(chunk_id = %chunk.id, "Parallel: chunk deduplicated");
                        results.push((seq_id, chunk_ref));
                        continue;
                    }

                    // 2. Delta encoding using the base pre-selected by the
                    //    producer (deterministic: same chunk order every run).
                    let mut stored_as_delta = false;
                    if let Some(nominated_base) = base_oid_opt {
                        // Cycle AND depth prevention in one chain walk.
                        //
                        // Cycles: two parallel encoders processing similar chunks
                        // can otherwise produce mutually-referencing deltas (A→B
                        // and B→A) that fail to reconstruct on read.
                        //
                        // Depth: the producer pre-caches every chunk's raw bytes
                        // (see the pre-cache below), so a base that was itself
                        // stored as a delta is still a cache HIT here. Without a
                        // depth guard each similar chunk adds a hop and the chain
                        // grows past what `get_chunk` will reconstruct.
                        let (resolved, observed) =
                            resolve_delta_base_observing(&*storage, nominated_base, chunk.id).await;
                        // Memoize the chain this walk just read so the guard
                        // below can re-check it without storage I/O under the lock.
                        delta_pairs.lock().await.merge_observed(observed);
                        match resolved {
                            None => {
                                debug!(
                                    chunk_id = %chunk.id,
                                    base_id = %nominated_base,
                                    "Parallel: refusing chunk delta (cycle or unresolvable chain)"
                                );
                            }
                            Some(base_id) => {
                                let base_key = format!("chunks/{}", base_id.to_hex());
                                // Fetching + decompressing the base was the
                                // only unmeasured region inside `delta_ms`.
                                // Once the delta lock was removed it became
                                // the dominant cost (~69% of delta_ms), and it
                                // was invisible except as a subtraction.
                                let _basefetch_timer = std::time::Instant::now();
                                // Check decompressed base chunk cache before hitting storage
                                let base_data_arc = if let Some(cached) =
                                    base_chunk_cache.get(&base_id).await
                                {
                                    Some(cached)
                                } else {
                                    match storage.get(&base_key).await {
                                        Ok(base_compressed) => {
                                            let decompressed = if let Some(ref smart) = smart_comp {
                                                decompress_typed_blocking(
                                                    smart.clone(),
                                                    base_compressed,
                                                )
                                                .await
                                                .ok()
                                            } else {
                                                decompress_blocking(
                                                    compressor.clone(),
                                                    base_compressed,
                                                )
                                                .await
                                                .ok()
                                            };
                                            let decompressed = match decompressed {
                                                Some(d) => verified_base(base_id, d).await,
                                                None => None,
                                            };
                                            if let Some(data) = decompressed {
                                                let arc = Arc::new(data);
                                                base_chunk_cache.insert(base_id, arc.clone()).await;
                                                Some(arc)
                                            } else {
                                                None
                                            }
                                        }
                                        _ => None,
                                    }
                                };
                                crate::add_phases::record(
                                    crate::add_phases::Phase::DeltaBaseFetch,
                                    _basefetch_timer.elapsed(),
                                );

                                if let Some(base_data) = base_data_arc {
                                    let delta = DeltaEncoder::encode(&base_data, &chunk.data);
                                    let delta_bytes = delta.to_bytes();
                                    let delta_ratio =
                                        delta_bytes.len() as f64 / chunk.data.len() as f64;

                                    let threshold =
                                        delta_ratio_threshold(chunk.codec_hint, chunk.chunk_type);
                                    if delta_ratio < threshold {
                                        let delta_key =
                                            format!("chunk-deltas/{}", chunk.id.to_hex());
                                        let compressed_delta = if let Some(ref smart) = smart_comp {
                                            smart
                                                .compress_typed(
                                                    &delta_bytes,
                                                    CompressionObjectType::Unknown,
                                                )
                                                .map_err(|e| {
                                                    anyhow::anyhow!("Compress delta: {}", e)
                                                })?
                                        } else {
                                            compressor.compress(&delta_bytes).map_err(|e| {
                                                anyhow::anyhow!("Compress delta: {}", e)
                                            })?
                                        };

                                        // TOCTOU guard FIRST: check+register before any I/O.
                                        // The registration is serialized with the re-check,
                                        // and lands strictly before the meta reaches disk:
                                        // the pre-walk above races with concurrent writers
                                        // (three parallel writes can form A→B→C→A with every
                                        // pre-walk passing, since no meta is on disk yet), so
                                        // whichever write closes a loop sees the completed
                                        // chain in memory and refuses. No storage I/O happens
                                        // under the lock at all.
                                        let should_write = commit_delta_pair(
                                            &*storage,
                                            &delta_pairs,
                                            chunk.id,
                                            base_id,
                                        )
                                        .await;

                                        // See the streaming path for why these
                                        // two puts are timed separately.
                                        let _dwrite_timer = std::time::Instant::now();
                                        if should_write {
                                            // Payload FIRST, `.meta` LAST (see the
                                            // sequential path above).
                                            // No "already exists" tolerance here: a payload
                                            // with no `.meta` is what a killed add leaves, and
                                            // it may be encoded against another base.
                                            if let Err(e) =
                                                storage.put(&delta_key, &compressed_delta).await
                                            {
                                                rollback_delta_pair(
                                                    &delta_pairs,
                                                    chunk.id,
                                                    base_id,
                                                )
                                                .await;
                                                return Err(anyhow::anyhow!("Store delta: {}", e));
                                            }
                                            let meta_key =
                                                format!("chunk-deltas/{}.meta", chunk.id.to_hex());
                                            let meta_data = format!("base:{}", base_id.to_hex());
                                            if let Err(e) =
                                                storage.put(&meta_key, meta_data.as_bytes()).await
                                                && !storage.exists(&meta_key).await.unwrap_or(false)
                                            {
                                                rollback_delta_pair(
                                                    &delta_pairs,
                                                    chunk.id,
                                                    base_id,
                                                )
                                                .await;
                                                return Err(anyhow::anyhow!(
                                                    "Store delta meta: {}",
                                                    e
                                                ));
                                            }

                                            debug!(
                                                chunk_id = %chunk.id,
                                                base_id = %base_id,
                                                delta_ratio,
                                                "Parallel: stored chunk as delta"
                                            );
                                            stored_as_delta = true;
                                            crate::add_phases::record(
                                                crate::add_phases::Phase::DeltaWrite,
                                                _dwrite_timer.elapsed(),
                                            );
                                        } else {
                                            debug!(
                                                chunk_id = %chunk.id,
                                                base_id = %base_id,
                                                "Parallel: refusing chunk delta at commit — concurrent writes would close a cycle or exceed max depth"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 3. Full compress + store if not delta
                    if !stored_as_delta {
                        let compressed = if let Some(ref smart) = smart_comp {
                            smart
                                .compress_typed_with_size(&chunk.data, comp_type)
                                .map_err(|e| anyhow::anyhow!("Compress chunk: {}", e))?
                        } else {
                            compressor
                                .compress(&chunk.data)
                                .map_err(|e| anyhow::anyhow!("Compress chunk: {}", e))?
                        };

                        // Tolerate concurrent writes: if put fails but chunk exists, treat as dedup
                        if let Err(e) = storage.put_new(&chunk_key, &compressed).await
                            && !storage.exists(&chunk_key).await.unwrap_or(false)
                        {
                            return Err(anyhow::anyhow!("Store chunk: {}", e));
                        }

                        debug!(
                            chunk_id = %chunk.id,
                            original = chunk.data.len(),
                            compressed = compressed.len(),
                            "Parallel: stored full chunk"
                        );
                    }

                    results.push((seq_id, chunk_ref));
                }

                Ok::<_, anyhow::Error>(results)
            });

            worker_handles.push(handle);
        }
        // Drop our copy of rx so workers can detect channel close
        drop(rx);

        // Wait for producer to finish sending
        producer
            .await
            .map_err(|e| anyhow::anyhow!("Producer task failed: {}", e))?;

        // Collect results from all workers
        let mut all_refs: Vec<(usize, ChunkRef)> = Vec::with_capacity(num_chunks);
        for handle in worker_handles {
            let worker_refs = handle
                .await
                .map_err(|e| anyhow::anyhow!("Worker task panicked: {}", e))??;
            all_refs.extend(worker_refs);
        }

        // Sort by sequence ID to restore original chunk order
        all_refs.sort_by_key(|(seq_id, _)| *seq_id);
        let chunk_refs: Vec<ChunkRef> = all_refs.into_iter().map(|(_, r)| r).collect();

        // Build and store manifest
        let manifest = ChunkManifest {
            chunks: chunk_refs,
            total_size: data.len() as u64,
            filename: Some(filename.to_string()),
        };

        let manifest_key = format!("manifests/{}", oid.to_hex());
        let manifest_data = manifest
            .to_bytes()
            .map_err(|e| anyhow::anyhow!("Failed to serialize manifest: {}", e))?;
        self.storage
            .put(
                &manifest_key,
                &seal_manifest(self.smart_compressor.as_deref(), &manifest_data)?,
            )
            .await
            .map_err(|e| anyhow::anyhow!("Failed to store manifest: {}", e))?;

        info!(oid = %oid, chunks = manifest.chunk_count(), "Parallel chunked write complete");

        // Update metrics
        let mut metrics = self.metrics.write().await;
        metrics.record_write(data.len() as u64, true);

        // NOTE: Don't cache full data for chunked objects - individual chunks are
        // already stored and the manifest provides reconstruction. Caching the full
        // data here would duplicate memory (e.g. 55MB WAV → 3.4GB RAM).

        Ok(oid)
    }

    /// Write a file with chunking using streaming reads (constant memory)
    ///
    /// This method processes files of any size without loading them entirely
    /// into memory. Chunks are generated and written incrementally.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to the file to chunk and store
    /// * `filename` - Filename for format detection
    ///
    /// # Returns
    ///
    /// The OID (BLAKE3 hash) of the file content
    ///
    /// # Memory Usage
    ///
    /// Memory usage is bounded by chunk size (~8MB max for TB+ files)
    /// regardless of total file size.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use takewhale_versioning::ObjectDatabase;
    /// # async fn example() -> anyhow::Result<()> {
    /// # let odb: ObjectDatabase = todo!();
    /// let oid = odb.write_chunked_from_file(
    ///     "/path/to/large_video.mp4",
    ///     "large_video.mp4",
    ///     None,
    ///     None,
    /// ).await?;
    /// println!("Stored file with OID: {}", oid);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn write_chunked_from_file<P: AsRef<std::path::Path>>(
        &self,
        path: P,
        filename: &str,
        on_progress: Option<Arc<dyn Fn(u64) + Send + Sync>>,
        precomputed_oid: Option<Oid>,
    ) -> anyhow::Result<Oid> {
        self.write_chunked_from_file_positional(path, filename, on_progress, precomputed_oid, None)
            .await
    }

    /// [`Self::write_chunked_from_file`] plus an optional positional delta base
    /// (previous version of the same `.safetensors` path). Only consulted when
    /// `TAKEWHALE_TENSOR_DELTA=1` and the file's tensor layout matches
    /// `positional.layout`; otherwise identical to the plain entry.
    pub async fn write_chunked_from_file_positional<P: AsRef<std::path::Path>>(
        &self,
        path: P,
        filename: &str,
        on_progress: Option<Arc<dyn Fn(u64) + Send + Sync>>,
        precomputed_oid: Option<Oid>,
        positional: Option<crate::chunking::PositionalBase>,
    ) -> anyhow::Result<Oid> {
        self.write_chunked_from_file_budgeted(
            path,
            filename,
            on_progress,
            precomputed_oid,
            InflightBudget::from_env(),
            positional,
            crate::chunking::safetensors_stream::tensor_delta_enabled(),
        )
        .await
    }

    /// Positional base for the next version of a `.safetensors` file, from the
    /// previous version's manifest (chunk 0 = header, data chunks after it).
    /// `None` when the manifest is not in walker shape or its header is unreadable.
    pub async fn positional_base_from_manifest(
        &self,
        old: &ChunkManifest,
    ) -> Option<crate::chunking::PositionalBase> {
        use crate::chunking::safetensors_stream::TensorLayout;
        let head = old.chunks.first()?;
        if head.offset != 0 || head.chunk_type != crate::chunking::ChunkType::Metadata {
            return None;
        }
        let prefix = self.get_chunk(&head.id).await.ok()?;
        let layout = TensorLayout::parse(&prefix).ok()?;
        if layout.data_start != head.size as u64 {
            return None;
        }
        let map = old.chunks[1..]
            .iter()
            .filter(|c| c.offset >= layout.data_start)
            .map(|c| (c.offset - layout.data_start, c.id))
            .collect();
        Some(crate::chunking::PositionalBase {
            map,
            layout: layout.fingerprint,
        })
    }

    /// [`Self::write_chunked_from_file`] with an explicit in-flight byte budget
    /// (the public entry reads `TAKEWHALE_ADD_INFLIGHT_MB`).
    #[allow(clippy::too_many_arguments)] // positional/knob are explicit so tests can drive them
    async fn write_chunked_from_file_budgeted<P: AsRef<std::path::Path>>(
        &self,
        path: P,
        filename: &str,
        on_progress: Option<Arc<dyn Fn(u64) + Send + Sync>>,
        precomputed_oid: Option<Oid>,
        inflight: InflightBudget,
        positional: Option<crate::chunking::PositionalBase>,
        tensor_delta: bool,
    ) -> anyhow::Result<Oid> {
        use std::sync::atomic::{AtomicU64, Ordering};

        let path = path.as_ref();
        let file_size = std::fs::metadata(path)?.len();

        info!(
            "Streaming parallel chunked write: file={}, size={}MB",
            filename,
            file_size / (1024 * 1024)
        );

        // Use caller-supplied OID when available to avoid a redundant full-file read.
        let file_oid = match precomputed_oid {
            Some(oid) => oid,
            None => Oid::from_file_async(path).await?,
        };

        // Check if we already have this file
        if self.dedup_to_manifest(&file_oid.to_hex()).await {
            debug!("File already exists in storage: {}", file_oid);
            // Report full file size so progress bar stays accurate
            if let Some(ref cb) = on_progress {
                cb(file_size);
            }
            return Ok(file_oid);
        }

        // Track progress
        let chunks_written = Arc::new(AtomicU64::new(0));
        let bytes_written = Arc::new(AtomicU64::new(0));

        // Compute type-aware thresholds once
        let min_similarity = crate::similarity::get_similarity_threshold(Some(filename));
        let size_ratio_threshold = crate::similarity::get_size_ratio_threshold(Some(filename));
        let comp_type = if !filename.is_empty() {
            CompressionObjectType::from_path(filename)
        } else {
            CompressionObjectType::Unknown
        };

        // TAKEWHALE_ADD_COMPRESS_BLOCKING: default ON. Set to "0" to disable.
        // Chunks >= threshold bytes have their compression moved to a spawn_blocking
        // thread so the async worker task stays free for I/O during compression.
        let compress_blocking =
            std::env::var("TAKEWHALE_ADD_COMPRESS_BLOCKING").as_deref() != Ok("0");
        let compress_blocking_threshold: usize =
            std::env::var("TAKEWHALE_ADD_COMPRESS_BLOCKING_THRESHOLD")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(262_144); // 256 KiB — below this, spawn overhead > compression cost

        // --- Parallel pipeline: spawn workers FIRST, then produce chunks ---
        //
        // TAKEWHALE_CHUNK_WRITE_CONCURRENCY was documented as the knob for this
        // and never reached here — the streaming path (the production path for
        // files >= 5 MB) hardcoded the worker count, so setting it did nothing.
        // A dead knob is worse than no knob: it makes a measurement look
        // controlled when it is not, which is how GCS_UPLOAD_CONCURRENCY wasted
        // a cycle on the presigned path. Same clamp as before, so the default
        // is byte-for-byte the old behaviour; only an explicit setting changes it.
        let num_workers = std::env::var("TAKEWHALE_CHUNK_WRITE_CONCURRENCY")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or_else(|| num_cpus::get().clamp(2, 16));
        // Tensor XOR-planes pairing is active only with the knob on, a
        // previous version, a parseable header and an unchanged tensor layout
        // (a changed layout shifts tensors, so same-offset pairing is noise).
        let tensor_pairing: Option<(
            crate::chunking::PositionalBase,
            crate::chunking::safetensors_stream::TensorLayout,
        )> = match positional {
            Some(pb) if tensor_delta && filename.to_lowercase().ends_with(".safetensors") => {
                let p = path.to_path_buf();
                tokio::task::spawn_blocking(move || {
                    let mut f = std::fs::File::open(&p).ok()?;
                    let size = f.metadata().ok()?.len();
                    crate::chunking::safetensors_stream::TensorLayout::read(&mut f, size)
                        .ok()
                        .map(|(l, _)| l)
                })
                .await
                .ok()
                .flatten()
                .filter(|l| l.fingerprint == pb.layout)
                .map(|l| (pb, l))
            }
            _ => None,
        };

        let (tx, rx) = async_channel::bounded::<(
            usize,
            crate::chunking::ContentChunk,
            Option<Oid>,
            Option<(u8, u8)>,
            InflightPermit,
        )>(64);

        // Spawn worker tasks BEFORE producing chunks to avoid deadlock.
        // The producer (collect_file_chunks_blocking) uses mmap + format-aware chunking
        // for large files. If workers aren't already consuming, the bounded channel
        // fills up and the producer blocks forever.
        let mut worker_handles = Vec::with_capacity(num_workers);
        for _ in 0..num_workers {
            let rx = rx.clone();
            let storage = self.storage.clone();
            let compressor = self.compressor.clone();
            let smart_comp = self.smart_compressor.clone();
            let base_chunk_cache = self.base_chunk_cache.clone();
            let delta_pairs = self.delta_written_pairs.clone();
            let odb = self.clone();
            let compression_enabled = self.compression_enabled;
            let chunks_w = chunks_written.clone();
            let bytes_w = bytes_written.clone();
            let on_progress = on_progress.clone();

            let handle = tokio::spawn(async move {
                let mut results: Vec<(usize, ChunkRef)> = Vec::new();

                while let Ok((seq_id, chunk, base_oid_opt, xp_params, _inflight_permit)) =
                    rx.recv().await
                {
                    let chunk_ref = ChunkRef {
                        id: chunk.id,
                        offset: chunk.offset,
                        size: chunk.size,
                        chunk_type: chunk.chunk_type,
                        codec_hint: chunk.codec_hint,
                    };

                    // 1. Dedup check
                    let chunk_key = format!("chunks/{}", chunk.id.to_hex());
                    let delta_meta_key = format!("chunk-deltas/{}.meta", chunk.id.to_hex());
                    // Two round trips to storage per chunk, before any work is
                    // done. Cheap on a local ODB, not cheap on a remote one, and
                    // invisible in the wall figure until now.
                    let _dedup_timer = std::time::Instant::now();
                    let chunk_exists = storage.exists(&chunk_key).await.unwrap_or(false);
                    let delta_exists = storage.exists(&delta_meta_key).await.unwrap_or(false);
                    crate::add_phases::record(
                        crate::add_phases::Phase::Dedup,
                        _dedup_timer.elapsed(),
                    );

                    if chunk_exists || delta_exists {
                        debug!(chunk_id = %chunk.id, "Streaming parallel: chunk deduplicated");
                        if let Some(ref cb) = on_progress {
                            cb(chunk.size as u64);
                        }
                        results.push((seq_id, chunk_ref));
                        continue;
                    }

                    // 2. Delta encoding using the base pre-selected by the
                    //    producer (deterministic: same chunk order every run).
                    let mut stored_as_delta = false;
                    // Whole delta attempt: base resolution, the chain walk, the
                    // base fetch/decompress, the encode and the .meta write. It
                    // is the largest single unknown in `add` and was entirely
                    // absent from the breakdown's first version, which left 74%
                    // of a 357 MB PSD add unaccounted for.
                    let _delta_timer = std::time::Instant::now();
                    if let Some(nominated_base) = base_oid_opt {
                        // Cycle AND depth prevention in one chain walk (see the
                        // parallel non-streaming variant above for the full
                        // rationale, including why the producer pre-cache means
                        // a delta-stored base is still a cache hit here).
                        let _resolve_timer = std::time::Instant::now();
                        let (resolved, observed) =
                            resolve_delta_base_observing(&*storage, nominated_base, chunk.id).await;
                        // Memoize the chain this walk just read so the guard
                        // below can re-check it without storage I/O under the
                        // lock — that re-walk was the serialised section.
                        delta_pairs.lock().await.merge_observed(observed);
                        crate::add_phases::record(
                            crate::add_phases::Phase::DeltaResolve,
                            _resolve_timer.elapsed(),
                        );
                        match resolved {
                            None => {
                                debug!(
                                    chunk_id = %chunk.id,
                                    base_id = %nominated_base,
                                    "Streaming parallel: refusing chunk delta (cycle or unresolvable chain)"
                                );
                            }
                            Some(base_id) => {
                                let base_key = format!("chunks/{}", base_id.to_hex());
                                // Fetching + decompressing the base was the
                                // only unmeasured region inside `delta_ms`.
                                // Once the delta lock was removed it became
                                // the dominant cost (~69% of delta_ms), and it
                                // was invisible except as a subtraction.
                                let _basefetch_timer = std::time::Instant::now();
                                // Check decompressed base chunk cache before hitting storage
                                let base_data_arc = if let Some(cached) =
                                    base_chunk_cache.get(&base_id).await
                                {
                                    Some(cached)
                                } else {
                                    match storage.get(&base_key).await {
                                        Ok(base_compressed) => {
                                            let decompressed = if let Some(ref smart) = smart_comp {
                                                decompress_typed_blocking(
                                                    smart.clone(),
                                                    base_compressed,
                                                )
                                                .await
                                                .ok()
                                            } else {
                                                decompress_blocking(
                                                    compressor.clone(),
                                                    base_compressed,
                                                )
                                                .await
                                                .ok()
                                            };
                                            let decompressed = match decompressed {
                                                Some(d) => verified_base(base_id, d).await,
                                                None => None,
                                            };
                                            if let Some(data) = decompressed {
                                                let arc = Arc::new(data);
                                                base_chunk_cache.insert(base_id, arc.clone()).await;
                                                Some(arc)
                                            } else {
                                                None
                                            }
                                        }
                                        _ => None,
                                    }
                                };
                                // A positional XP base is the previous version's
                                // chunk, which is usually itself stored as a delta
                                // (no loose `chunks/` object): rebuild it through
                                // the depth-checked chain reader.
                                let base_data_arc = match base_data_arc {
                                    None if xp_params.is_some() => {
                                        let rebuilt = match odb.get_chunk(&base_id).await {
                                            Ok(data) => verified_base(base_id, data).await,
                                            Err(_) => None,
                                        };
                                        match rebuilt {
                                            Some(data) => {
                                                let arc = Arc::new(data);
                                                base_chunk_cache.insert(base_id, arc.clone()).await;
                                                Some(arc)
                                            }
                                            None => None,
                                        }
                                    }
                                    other => other,
                                };
                                crate::add_phases::record(
                                    crate::add_phases::Phase::DeltaBaseFetch,
                                    _basefetch_timer.elapsed(),
                                );

                                if let Some(base_data) = base_data_arc {
                                    let _encode_timer = std::time::Instant::now();
                                    let threshold =
                                        delta_ratio_threshold(chunk.codec_hint, chunk.chunk_type);
                                    let (delta_bytes, delta_ratio) = encode_delta_blocking(
                                        base_data.clone(),
                                        chunk.data.clone(),
                                        xp_params,
                                        threshold,
                                    )
                                    .await?;
                                    crate::add_phases::record(
                                        crate::add_phases::Phase::DeltaEncode,
                                        _encode_timer.elapsed(),
                                    );

                                    if delta_ratio < threshold {
                                        let delta_key =
                                            format!("chunk-deltas/{}", chunk.id.to_hex());
                                        let _dcomp_timer = std::time::Instant::now();
                                        let compressed_delta = if let Some(ref smart) = smart_comp {
                                            smart
                                                .compress_typed(
                                                    &delta_bytes,
                                                    CompressionObjectType::Unknown,
                                                )
                                                .map_err(|e| {
                                                    anyhow::anyhow!("Compress delta: {}", e)
                                                })?
                                        } else {
                                            compressor.compress(&delta_bytes).map_err(|e| {
                                                anyhow::anyhow!("Compress delta: {}", e)
                                            })?
                                        };

                                        // TOCTOU guard FIRST: check+register before any I/O
                                        // — same cycle-closing race as the other two
                                        // chunk-delta write sites (see the sequential path).
                                        crate::add_phases::record(
                                            crate::add_phases::Phase::DeltaCompress,
                                            _dcomp_timer.elapsed(),
                                        );

                                        // Queueing on this mutex WAS the bottleneck: it is
                                        // global and used to be held across a full chain
                                        // re-walk and the meta put, so N workers serialised
                                        // here for a measured 269 ms/chunk. The critical
                                        // section is now memory-only; this still times the
                                        // whole guard so a regression is visible.
                                        let _lock_timer = std::time::Instant::now();
                                        let should_write = commit_delta_pair(
                                            &*storage,
                                            &delta_pairs,
                                            chunk.id,
                                            base_id,
                                        )
                                        .await;
                                        crate::add_phases::record(
                                            crate::add_phases::Phase::DeltaLock,
                                            _lock_timer.elapsed(),
                                        );

                                        // The two puts below were the last
                                        // unmeasured region inside `delta_ms`.
                                        // Splitting them out distinguishes
                                        // "the writes are slow" from "the task
                                        // waited for a runtime thread" — these
                                        // counters are per-task elapsed wall,
                                        // so scheduling delay lands in the gap
                                        // rather than in any named phase.
                                        let _dwrite_timer = std::time::Instant::now();
                                        if should_write {
                                            // Payload FIRST, `.meta` LAST (see the
                                            // sequential path).
                                            // No "already exists" tolerance here: a payload
                                            // with no `.meta` is what a killed add leaves, and
                                            // it may be encoded against another base.
                                            if let Err(e) =
                                                storage.put(&delta_key, &compressed_delta).await
                                            {
                                                rollback_delta_pair(
                                                    &delta_pairs,
                                                    chunk.id,
                                                    base_id,
                                                )
                                                .await;
                                                return Err(anyhow::anyhow!("Store delta: {}", e));
                                            }
                                            let meta_key =
                                                format!("chunk-deltas/{}.meta", chunk.id.to_hex());
                                            let meta_data = format!("base:{}", base_id.to_hex());
                                            if let Err(e) =
                                                storage.put(&meta_key, meta_data.as_bytes()).await
                                                && !storage.exists(&meta_key).await.unwrap_or(false)
                                            {
                                                rollback_delta_pair(
                                                    &delta_pairs,
                                                    chunk.id,
                                                    base_id,
                                                )
                                                .await;
                                                return Err(anyhow::anyhow!(
                                                    "Store delta meta: {}",
                                                    e
                                                ));
                                            }

                                            debug!(
                                                chunk_id = %chunk.id,
                                                base_id = %base_id,
                                                delta_ratio,
                                                "Streaming parallel: stored chunk as delta"
                                            );
                                            stored_as_delta = true;
                                            crate::add_phases::record(
                                                crate::add_phases::Phase::DeltaWrite,
                                                _dwrite_timer.elapsed(),
                                            );
                                        } else {
                                            debug!(
                                                chunk_id = %chunk.id,
                                                base_id = %base_id,
                                                "Streaming parallel: refusing chunk delta at commit — concurrent writes would close a cycle"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // 3. Full compress + store if not delta
                    //
                    // For demuxed video container chunks with a known codec, use
                    // per-chunk codec-aware compression (e.g., Zstd for PCM audio,
                    // Brotli for subtitles, Store for H.264).  Falls back to file-level
                    // strategy when codec is unknown.
                    crate::add_phases::record(
                        crate::add_phases::Phase::Delta,
                        _delta_timer.elapsed(),
                    );

                    if !stored_as_delta {
                        let codec_hint = to_chunk_codec_hint(chunk.codec_hint, chunk.chunk_type);
                        // PERF-V10-PSD: compress and write are the two consumer-side
                        // costs. Measured separately from the producer so a high
                        // `send_block_ms` upstream can be attributed to one of them
                        // rather than guessed at.
                        let _compress_timer = std::time::Instant::now();
                        let data_to_store = if compress_blocking
                            && chunk.data.len() >= compress_blocking_threshold
                        {
                            // Offload CPU-heavy compression to a blocking thread so the async
                            // worker task stays free for I/O while this chunk is compressed.
                            let chunk_data = chunk.data.clone();
                            let smart2 = smart_comp.clone();
                            let compressor2 = compressor.clone();
                            // Held across the blocking compress: bounds live
                            // compression contexts process-wide, not per file.
                            let _compress_permit = compress_permits()
                                .acquire()
                                .await
                                .map_err(|e| anyhow::anyhow!("compress permit: {}", e))?;
                            tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
                                if let Some(ref smart) = smart2 {
                                    match smart.compress_by_codec(&chunk_data, codec_hint) {
                                        Some(result) => result.map_err(|e| {
                                            anyhow::anyhow!("Compress chunk (codec): {}", e)
                                        }),
                                        _ => smart
                                            .compress_typed_with_size(&chunk_data, comp_type)
                                            .map_err(|e| anyhow::anyhow!("Compress chunk: {}", e)),
                                    }
                                } else if compression_enabled {
                                    compressor2
                                        .compress(&chunk_data)
                                        .map_err(|e| anyhow::anyhow!("Compress chunk: {}", e))
                                } else {
                                    Ok(chunk_data)
                                }
                            })
                            .await
                            .map_err(|e| anyhow::anyhow!("Compression task panicked: {}", e))??
                        } else if let Some(ref smart) = smart_comp {
                            // Try codec-aware compression first
                            match smart.compress_by_codec(&chunk.data, codec_hint) {
                                Some(result) => result.map_err(|e| {
                                    anyhow::anyhow!("Compress chunk (codec): {}", e)
                                })?,
                                _ => {
                                    // Unknown codec → fall back to file-level strategy
                                    smart
                                        .compress_typed_with_size(&chunk.data, comp_type)
                                        .map_err(|e| anyhow::anyhow!("Compress chunk: {}", e))?
                                }
                            }
                        } else if compression_enabled {
                            compressor
                                .compress(&chunk.data)
                                .map_err(|e| anyhow::anyhow!("Compress chunk: {}", e))?
                        } else {
                            chunk.data.clone()
                        };
                        crate::add_phases::record(
                            crate::add_phases::Phase::Compress,
                            _compress_timer.elapsed(),
                        );

                        // Tolerate concurrent writes
                        let _write_timer = std::time::Instant::now();
                        let put_result = storage.put_new(&chunk_key, &data_to_store).await;
                        crate::add_phases::record(
                            crate::add_phases::Phase::Write,
                            _write_timer.elapsed(),
                        );
                        if let Err(e) = put_result
                            && !storage.exists(&chunk_key).await.unwrap_or(false)
                        {
                            return Err(anyhow::anyhow!("Store chunk: {}", e));
                        }
                    }

                    chunks_w.fetch_add(1, Ordering::Relaxed);
                    bytes_w.fetch_add(chunk.size as u64, Ordering::Relaxed);
                    if let Some(ref cb) = on_progress {
                        cb(chunk.size as u64);
                    }

                    results.push((seq_id, chunk_ref));
                }

                Ok::<_, anyhow::Error>(results)
            });

            worker_handles.push(handle);
        }
        // Drop our copy of rx so workers detect channel close
        drop(rx);

        // Producer: run synchronous FastCDC file I/O in a blocking thread pool task to avoid
        // stalling the tokio executor.  FastCDC's StreamCDC iterator performs blocking reads;
        // running it on a tokio async thread would starve other tasks during large-file ingestion.
        //
        // Bridge the sync/async boundary with a bounded tokio::sync::mpsc channel:
        //   spawn_blocking → blocking_send → tokio_rx.recv() → async_channel tx → workers
        let seq_counter = Arc::new(AtomicU64::new(0));
        let (blocking_tx, mut blocking_rx) =
            // Small on purpose: this queue sits OUTSIDE the in-flight byte budget
            // (permits are taken after recv), so 8 x max chunk bounds what it can hold.
            tokio::sync::mpsc::channel::<crate::chunking::ContentChunk>(8);

        let path_owned = path.to_path_buf();
        let chunk_strategy = self.chunk_strategy.unwrap_or(ChunkStrategy::MediaAware);
        let cdc_seed = self.cdc_seed;
        let file_producer = tokio::task::spawn_blocking(move || {
            let chunker_inner = ContentChunker::with_seed(chunk_strategy, cdc_seed);
            chunker_inner.collect_file_chunks_with(&path_owned, blocking_tx, tensor_delta)
        });

        // Forward chunks from the blocking thread to the async worker channel.
        // Run similarity detection HERE (on the single-threaded producer path)
        // so base selection is deterministic — independent of worker scheduling.
        let producer_similarity_detector = self.similarity_detector.clone();
        let producer_delta_enabled = self.delta_enabled;
        let producer_base_chunk_cache = self.base_chunk_cache.clone();
        while let Some(chunk) = blocking_rx.recv().await {
            let seq_id = seq_counter.fetch_add(1, Ordering::SeqCst) as usize;

            // Producer-side similarity: replicate the delta-eligibility predicate,
            // then query the detector for the best base.
            let delta_candidate = is_delta_candidate(producer_delta_enabled, &chunk, comp_type);
            // Tensor pairing: previous version's chunk at the same data offset
            // overrides similarity and selects the XOR-planes codec.
            let positional_hit = match &tensor_pairing {
                Some((pb, layout))
                    if delta_candidate
                        && chunk.chunk_type == crate::chunking::ChunkType::Generic
                        && chunk.offset >= layout.data_start =>
                {
                    let rel = chunk.offset - layout.data_start;
                    pb.map
                        .get(&rel)
                        .map(|base| (*base, layout.plane_params(rel)))
                }
                _ => None,
            };
            let base_oid_opt = if delta_candidate {
                let mut chunk_meta = crate::similarity::ObjectMetadata::new(
                    chunk.id,
                    chunk.data.len(),
                    crate::ObjectType::Blob,
                    None,
                );
                chunk_meta.generate_samples(&chunk.data);

                let base_oid = if let Some((base, _)) = positional_hit {
                    Some(base)
                } else {
                    let detector = producer_similarity_detector.read().await;
                    let similar = detector.find_similar_with_size_ratio(
                        &chunk_meta,
                        min_similarity,
                        size_ratio_threshold,
                    );
                    drop(detector);
                    similar.map(|(oid, _)| oid)
                };
                // Optimistic marking: keep is_delta=false so this chunk
                // remains available as a future base candidate.
                chunk_meta.is_delta = false;

                let mut detector = producer_similarity_detector.write().await;
                detector.add_object(chunk_meta);
                drop(detector);

                base_oid
            } else {
                None
            };

            // Pre-cache the chunk's raw data so that workers looking for
            // this chunk as a delta base can find it even before it has been
            // compressed and stored to the backend.
            if delta_candidate {
                producer_base_chunk_cache
                    .insert(chunk.id, Arc::new(chunk.data.clone()))
                    .await;
            }

            // Byte budget: wait here (before the chunk enters the worker
            // channel) so slow storage backpressures the producer.
            let permit = inflight
                .acquire(chunk.data.len(), || tx.is_closed())
                .await?;
            tx.send((
                seq_id,
                chunk,
                base_oid_opt,
                positional_hit.map(|(_, p)| p),
                permit,
            ))
            .await
            .map_err(|_| anyhow::anyhow!("Worker channel closed unexpectedly"))?;
        }

        // Propagate any error from the blocking producer
        file_producer
            .await
            .map_err(|e| anyhow::anyhow!("File chunker task panicked: {}", e))??;

        // Close sender so workers know no more chunks are coming
        drop(tx);

        // Collect results from all workers
        let mut all_refs: Vec<(usize, ChunkRef)> = Vec::new();
        for handle in worker_handles {
            let worker_refs = handle
                .await
                .map_err(|e| anyhow::anyhow!("Worker task panicked: {}", e))??;
            all_refs.extend(worker_refs);
        }

        // Sort by sequence ID to restore original chunk order
        all_refs.sort_by_key(|(seq_id, _)| *seq_id);
        let chunk_refs_final: Vec<ChunkRef> = all_refs.into_iter().map(|(_, r)| r).collect();

        // Create and store manifest
        let manifest = ChunkManifest {
            chunks: chunk_refs_final,
            total_size: file_size,
            filename: Some(filename.to_string()),
        };

        let manifest_data = manifest.to_bytes()?;
        let manifest_key = format!("manifests/{}", file_oid.to_hex());
        self.storage
            .put(
                &manifest_key,
                &seal_manifest(self.smart_compressor.as_deref(), &manifest_data)?,
            )
            .await?;

        info!(
            "Streaming parallel write complete: {} chunks, {}MB written",
            chunks_written.load(Ordering::Relaxed),
            bytes_written.load(Ordering::Relaxed) / (1024 * 1024)
        );

        // Update metrics
        let mut metrics = self.metrics.write().await;
        metrics.record_write(file_size, true);

        Ok(file_oid)
    }

    /// List all pack files in the database
    ///
    /// Returns a list of pack file keys. Matches both legacy `gc --repack`
    /// packs (`packs/<id>.pack`) and Track F cloud packs (`packs/<pack_oid>`,
    /// no extension — the server-side pack registry's JSONL manifests live
    /// on local disk under `.takewhale/packs/`, never in this storage prefix,
    /// so any non-`.pack` key here is a cloud-pack object). Both share the
    /// same on-disk envelope (`PackReader` parses either), so a plain
    /// extension filter previously excluded cloud packs from this search,
    /// making `read_from_packs` unable to find chunk-delta base chunks that
    /// landed only inside a cloud pack.
    async fn list_pack_files(&self) -> anyhow::Result<Vec<String>> {
        let pack_keys = self.storage.list_objects("packs/").await?;

        let pack_files: Vec<String> = pack_keys
            .into_iter()
            .filter(|key| {
                key.ends_with(".pack") || !key.rsplit('/').next().unwrap_or("").contains('.')
            })
            .collect();

        debug!(count = pack_files.len(), "Found pack files");
        Ok(pack_files)
    }

    /// Read an object from pack files
    ///
    /// Looks the object up in the cached pack locator (built once from each
    /// pack's index via ranged reads) and fetches just that entry with a
    /// ranged read. Used as a fallback when the loose object is not found.
    ///
    /// The per-object hash check below is the integrity gate for these bytes;
    /// the whole-pack checksum is not re-verified per read (it is still checked
    /// by fsck and on pack import). If the same oid is packed more than once, a
    /// copy that fails its hash falls through to the next one.
    /// Does a pack hold an intact copy of `oid`? Loose copies are ignored, so
    /// this answers "would the object survive losing its loose file?".
    pub async fn packed_copy_is_intact(&self, oid: &Oid) -> bool {
        self.read_from_packs(oid)
            .await
            .is_ok_and(|d| Oid::hash(&d) == *oid)
    }

    /// Does the pack at `pack_key` itself hold an intact copy of `oid`?
    /// `packed_copy_is_intact` may be satisfied by another pack's copy; this
    /// reads only the named pack (and the bases of its delta entries, which
    /// live in the same pack).
    pub(super) async fn packed_copy_in_is_intact(&self, oid: &Oid, pack_key: &str) -> bool {
        if self.ensure_pack_membership_loaded().await.is_err() {
            return false;
        }
        let mut loc = self.pack_location_in(oid, pack_key).await;
        if loc.is_none() && self.refresh_pack_locator().await.is_ok() {
            loc = self.pack_location_in(oid, pack_key).await;
        }
        let Some(loc) = loc else { return false };
        let Ok((payload, plain)) = self.read_packed_payload(&loc, oid).await else {
            return false;
        };
        self.decode_packed(payload, plain, &loc, oid).await.is_ok()
    }

    pub(super) async fn read_from_packs(&self, oid: &Oid) -> anyhow::Result<Vec<u8>> {
        debug!(oid = %oid, "Searching for object in pack files");

        // Attempt 0 uses the cache; attempt 1 follows a locator reset after a
        // stale entry (pack deleted/rewritten by another process).
        let mut gone_pack: Option<String> = None;
        for attempt in 0..2 {
            self.ensure_pack_membership_loaded().await?;
            let mut locs = self.pack_locations(oid).await;
            if locs.is_empty() {
                // Packs may have been added by another process since the
                // locator was built: index any new ones, then look once more.
                self.refresh_pack_locator().await?;
                locs = self.pack_locations(oid).await;
            }
            if locs.is_empty() {
                if let Some(pack) = &gone_pack {
                    // Attempt 0 only saw it as stale; no replacement holds it.
                    warn!(pack = %pack, oid = %oid, "Packed entry read failed: pack is gone and no pack holds the object");
                }
                let pack_count = self
                    .pack_membership
                    .read()
                    .await
                    .as_ref()
                    .map_or(0, |l| l.pack_count());
                if pack_count == 0 {
                    anyhow::bail!(
                        "Object {} not found: no loose object and no pack files",
                        oid
                    );
                }
                anyhow::bail!(
                    "Object {} not found: no loose object and not found in {} pack files",
                    oid,
                    pack_count
                );
            }

            let mut last_err = None;
            let mut all_integrity = true;
            for loc in &locs {
                let (compressed_data, already_plain) = match self
                    .read_packed_payload(loc, oid)
                    .await
                {
                    Ok(d) => d,
                    Err(e) => {
                        // A pack that no longer exists was deleted by a
                        // rewrite in another instance: the locator is stale,
                        // not the data. Re-index below, without a warning;
                        // on the final attempt the pack is really lost.
                        if attempt == 1 || self.storage.exists(&loc.pack_key).await.unwrap_or(true)
                        {
                            warn!(pack = %loc.pack_key, error = %e, "Packed entry read failed");
                        } else {
                            debug!(pack = %loc.pack_key, "Pack gone since indexed; re-indexing");
                            gone_pack = Some(loc.pack_key.to_string());
                        }
                        all_integrity = false;
                        last_err = Some(e);
                        continue;
                    }
                };
                match self
                    .decode_packed(compressed_data, already_plain, loc, oid)
                    .await
                {
                    Ok(data) => return Ok(data),
                    Err(e) => last_err = Some(e),
                }
            }
            if all_integrity || attempt == 1 {
                return Err(last_err.expect("at least one location was tried"));
            }
            // A read (not hash) failure: the locator may be stale. Re-index once.
            *self.pack_membership.write().await = None;
        }
        unreachable!("loop returns on its second attempt")
    }

    /// `read_from_packs` for whole objects (commits, trees, small blobs), which
    /// are worth keeping in the object cache. Chunk reads must not use this.
    pub(super) async fn read_packed_object(&self, oid: &Oid) -> anyhow::Result<Vec<u8>> {
        let data = self.read_from_packs(oid).await?;
        self.cache_result(*oid, &data).await;
        Ok(data)
    }

    /// Decompress a packed entry's payload. On failure it returns the raw
    /// bytes, leaving the caller's BLAKE3 check to reject them.
    async fn decompress_packed_lossy(&self, compressed_data: Vec<u8>) -> anyhow::Result<Vec<u8>> {
        if let Some(smart_comp) = &self.smart_compressor {
            let (first, back) = decompress_typed_keep(smart_comp.clone(), compressed_data).await?;
            match first {
                Ok(d) => Ok(d),
                Err(_) => {
                    // Fallback to standard decompression
                    let (second, back) = decompress_keep(self.compressor.clone(), back).await?;
                    // Raw data as last resort
                    Ok(second.unwrap_or(back))
                }
            }
        } else if self.compression_enabled
            || (compressed_data.len() >= 2 && compressed_data[0] == 0x78)
        {
            let (first, back) = decompress_keep(self.compressor.clone(), compressed_data).await?;
            Ok(first.unwrap_or(back))
        } else {
            Ok(compressed_data)
        }
    }

    /// Decompress a packed payload and verify it hashes to `oid`.
    /// `already_plain`: a delta result, which is plaintext already.
    async fn decode_packed(
        &self,
        compressed_data: Vec<u8>,
        already_plain: bool,
        loc: &crate::odb::PackLocation,
        oid: &Oid,
    ) -> anyhow::Result<Vec<u8>> {
        let data = if already_plain {
            compressed_data
        } else {
            self.decompress_packed_lossy(compressed_data).await?
        };

        // Verify integrity
        let computed_oid = Oid::hash(&data);
        if computed_oid != *oid {
            warn!(
                expected = %oid,
                computed = %computed_oid,
                pack = %loc.pack_key,
                "Pack object integrity check failed"
            );
            anyhow::bail!(
                "Pack object integrity check failed for {} in {}: computed {}",
                oid,
                loc.pack_key,
                computed_oid
            );
        }

        // Deliberately NOT cached here: chunk reads (get_chunk base reads) come
        // through this path too, and a one-pass restore never re-reads a chunk,
        // so caching them just fills the object cache to capacity. Whole-object
        // callers cache via `read_packed_object`.
        info!(
            oid = %oid,
            pack = %loc.pack_key,
            size = data.len(),
            "Successfully read object from pack file"
        );

        Ok(data)
    }

    /// Fetch one packed entry's (still compressed) payload with ranged reads.
    ///
    /// A delta entry (`DELTA` + base oid + sealed delta) is resolved through the
    /// locator: its base is a ranged read of another entry in the SAME pack, so
    /// no pack is ever fetched whole. Chain depth is capped like `PackReader`.
    async fn read_packed_payload(
        &self,
        loc: &crate::odb::PackLocation,
        oid: &Oid,
    ) -> anyhow::Result<(Vec<u8>, bool)> {
        const ENTRY_HEADER: usize = 5; // 1 type byte + 4 size bytes
        const DELTA_HEADER: usize = 5 + 32; // "DELTA" + base oid
        const MAX_DELTA_CHAIN_DEPTH: usize = 10;

        // (oid this delta reconstructs, sealed delta bytes), newest first.
        let mut deltas: Vec<(Oid, Vec<u8>)> = Vec::new();
        let mut cur_oid = *oid;
        let mut cur = loc.clone();
        loop {
            let entry = self
                .storage
                .get_range(&cur.pack_key, cur.offset, cur.len as u64)
                .await?;
            if entry.len() >= 5 && &entry[..5] == b"DELTA" {
                if deltas.len() >= MAX_DELTA_CHAIN_DEPTH {
                    anyhow::bail!("Delta chain too deep for {} in {}", oid, loc.pack_key);
                }
                if entry.len() < DELTA_HEADER {
                    anyhow::bail!("Delta entry too small for {} in {}", oid, loc.pack_key);
                }
                let base_oid = Oid::from_bytes(entry[5..DELTA_HEADER].try_into()?);
                deltas.push((cur_oid, entry[DELTA_HEADER..].to_vec()));
                cur_oid = base_oid;
                cur = self
                    .pack_location_in(&base_oid, &loc.pack_key)
                    .await
                    .ok_or_else(|| {
                        anyhow::anyhow!("Delta base {} not found in {}", base_oid, loc.pack_key)
                    })?;
                continue;
            }
            if entry.len() < ENTRY_HEADER || ObjectType::from_u8(entry[0]).is_none() {
                anyhow::bail!("Invalid packed entry for {} in {}", oid, loc.pack_key);
            }
            // The entry buffer becomes the payload: no second copy of it.
            let mut data = entry;
            data.drain(..ENTRY_HEADER);
            if deltas.is_empty() {
                return Ok((data, false));
            }
            // Deltas are encoded against the PLAINTEXT base, so decode the
            // stored base first. Never fall back to raw bytes: a delta applied
            // to undecoded bytes is never a valid base.
            data = if let Some(smart_comp) = &self.smart_compressor {
                let (first, back) = decompress_typed_keep(smart_comp.clone(), data).await?;
                match first {
                    Ok(d) => d,
                    Err(_) => decompress_keep(self.compressor.clone(), back).await?.0?,
                }
            } else if self.compression_enabled {
                decompress_blocking(self.compressor.clone(), data).await?
            } else if data.len() >= 2 && data[0] == 0x78 {
                // Uncompressed repo: a 0x78 start is only a zlib guess, and
                // raw text is a legitimate base. Not a silent fallback: a wrong
                // base makes the final BLAKE3 check on the reassembled object fail.
                let (first, back) = decompress_keep(self.compressor.clone(), data).await?;
                first.unwrap_or(back)
            } else {
                data
            };
            // Apply deltas base-first. The delta bytes may be sealed at rest.
            // Each one is dropped as it is applied, so only the base and the
            // output are alive at a time.
            while let Some((target_oid, sealed)) = deltas.pop() {
                let raw = takewhale_compression::open_at_rest(&sealed)?;
                let delta = crate::delta::Delta::from_bytes(&raw)?;
                drop(sealed);
                data = crate::delta::DeltaDecoder::apply_for_oid(&data, &delta, &target_oid)?;
            }
            return Ok((data, true));
        }
    }

    async fn pack_locations(&self, oid: &Oid) -> Vec<crate::odb::PackLocation> {
        let guard = self.pack_membership.read().await;
        guard.as_ref().map(|l| l.locations(oid)).unwrap_or_default()
    }

    async fn pack_location_in(
        &self,
        oid: &Oid,
        pack_key: &str,
    ) -> Option<crate::odb::PackLocation> {
        let guard = self.pack_membership.read().await;
        guard.as_ref()?.location_in(oid, pack_key)
    }

    /// Read one pack's index without fetching the pack body: the trailer
    /// (`chunk_index_offset u64` + 32-byte checksum) gives the index range.
    pub(super) async fn read_pack_index(
        &self,
        pack_key: &str,
    ) -> anyhow::Result<Vec<(Oid, u64, u32)>> {
        use crate::pack::{PACK_HEADER_SIZE, PackIndex};
        const TRAILER: u64 = 8 + 32;
        let size = self
            .storage
            .head(pack_key)
            .await?
            .ok_or_else(|| anyhow::anyhow!("pack {} not found", pack_key))?;
        let not_a_pack =
            |why: String| anyhow::Error::new(NotAPack(format!("pack {pack_key}: {why}")));
        if size < PACK_HEADER_SIZE as u64 + 4 + TRAILER {
            return Err(not_a_pack("too short".into()));
        }
        let idx_end = size - TRAILER;
        let off_bytes = self.storage.get_range(pack_key, idx_end, 8).await?;
        let Some(off_bytes) = off_bytes.get(..8).and_then(|b| <[u8; 8]>::try_from(b).ok()) else {
            return Err(not_a_pack("short trailer read".into()));
        };
        let idx_off = u64::from_le_bytes(off_bytes);
        if idx_off < PACK_HEADER_SIZE as u64 || idx_off + 4 > idx_end {
            return Err(not_a_pack("invalid index offset".into()));
        }
        let raw = self
            .storage
            .get_range(pack_key, idx_off, idx_end - idx_off)
            .await?;
        let index = PackIndex::from_bytes(&raw).map_err(|e| not_a_pack(e.to_string()))?;
        Ok(index
            .iter()
            .filter(|(_, (off, len))| off + *len as u64 <= idx_off)
            .map(|(oid, (off, len))| (*oid, *off, *len))
            .collect())
    }

    /// Index every pack key `locator.packs` doesn't know yet.
    async fn index_new_packs(&self, locator: &mut crate::odb::PackLocator) -> anyhow::Result<()> {
        for pack_key in self.list_pack_files().await? {
            if locator.has_pack(&pack_key) {
                continue;
            }
            match self.read_pack_index(&pack_key).await {
                Ok(entries) => {
                    let pack = locator.add_pack(&pack_key);
                    for (oid, offset, len) in entries {
                        locator.insert(oid, pack, offset, len);
                    }
                }
                // #115: pack keys are write-once, so a key that is not a
                // readable pack (a cloud pack of raw entries, read through the
                // server's pack index instead) never becomes one. Record it with
                // no entries so later misses skip it. A storage error is not
                // recorded, so the key is tried again.
                Err(e) if e.downcast_ref::<NotAPack>().is_some() => {
                    debug!(pack = pack_key, error = %e, "Not a readable pack; skipped from now on");
                    locator.add_pack(&pack_key);
                }
                Err(e) => warn!(pack = pack_key, error = %e, "Failed to index pack file"),
            }
        }
        locator.finish();
        Ok(())
    }

    /// Pick up packs written since the locator was built (e.g. by another process).
    pub(super) async fn refresh_pack_locator(&self) -> anyhow::Result<()> {
        let mut guard = self.pack_membership.write().await;
        let mut locator = guard.take().unwrap_or_default();
        let result = self.index_new_packs(&mut locator).await;
        *guard = Some(locator);
        result
    }

    /// Reconstruct chunked object from manifest and chunks
    ///
    /// Private method to handle chunk-based object reconstruction.
    pub(super) async fn read_chunked(&self, oid: &Oid) -> anyhow::Result<Vec<u8>> {
        debug!(oid = %oid, "Reconstructing chunked object");

        // Load chunk manifest (use to_hex() for consistent storage paths)
        let manifest_key = format!("manifests/{}", oid.to_hex());
        let manifest_data = self.storage.get(&manifest_key).await?;
        let manifest: ChunkManifest = ChunkManifest::from_bytes(&open_manifest(
            self.smart_compressor.as_deref(),
            &manifest_data,
        )?)
        .map_err(|e| anyhow::anyhow!("Failed to deserialize chunk manifest: {}", e))?;

        debug!(
            oid = %oid,
            chunk_count = manifest.chunk_count(),
            total_size = manifest.total_size,
            "Loaded chunk manifest"
        );

        // Validate total_size before allocation to prevent OOM from corrupted manifests
        if manifest.total_size > MAX_OBJECT_SIZE {
            anyhow::bail!(
                "ChunkManifest total_size {} bytes exceeds maximum allowed size {} bytes for object {}. \
                This may indicate a corrupted manifest.",
                manifest.total_size,
                MAX_OBJECT_SIZE,
                oid
            );
        }

        // Reconstruct from chunks
        let mut reconstructed = Vec::with_capacity(manifest.total_size as usize);

        for (idx, chunk_ref) in manifest.chunks.iter().enumerate() {
            // Use get_chunk() which handles both full and delta-encoded chunks
            let decompressed = self.get_chunk(&chunk_ref.id).await.map_err(|e| {
                anyhow::anyhow!(
                    "Failed to read chunk {} (index {}): {}",
                    chunk_ref.id.to_hex(),
                    idx,
                    e
                )
            })?;

            // Verify chunk integrity (hash + size).
            //
            // B2: this looks like a redundant hash -- the object is hashed again
            // in full below -- and it is not. `get_chunk` verifies the chunk it
            // reads from storage against `base_id`, which equals `chunk_id` only
            // for a NON-delta chunk. For a delta chunk it checks the base, then
            // applies the chain and returns the result **unverified**
            // (`get_chunk_limited`). So for every delta-encoded chunk this is the
            // only thing standing between a mis-applied delta and an object that
            // reassembles to plausible, wrong bytes.
            //
            // It also names WHICH chunk failed, which the whole-object hash below
            // cannot, and it fails before the reconstruction buffer is grown.
            let computed_chunk_oid = Oid::hash(&decompressed);
            if computed_chunk_oid != chunk_ref.id {
                anyhow::bail!(
                    "Chunk integrity check failed for chunk {} (index {}): expected {}, computed {}",
                    chunk_ref.id.to_hex(),
                    idx,
                    chunk_ref.id,
                    computed_chunk_oid
                );
            }

            if decompressed.len() != chunk_ref.size {
                anyhow::bail!(
                    "Chunk size mismatch for chunk {}: expected {}, got {}",
                    chunk_ref.id.to_hex(),
                    chunk_ref.size,
                    decompressed.len()
                );
            }

            reconstructed.extend_from_slice(&decompressed);

            debug!(
                oid = %oid,
                chunk_idx = idx,
                chunk_id = %chunk_ref.id.to_hex(),
                chunk_size = chunk_ref.size,
                "Reconstructed chunk"
            );
        }

        // Verify total size
        if reconstructed.len() != manifest.total_size as usize {
            anyhow::bail!(
                "Reconstructed size mismatch: expected {}, got {}",
                manifest.total_size,
                reconstructed.len()
            );
        }

        // Verify integrity on reconstructed data.
        //
        // B2: NOT implied by the per-chunk checks above. Those prove every chunk
        // is the chunk it claims to be; they say nothing about whether the
        // manifest listed the right chunks, in the right order, exactly once.
        // Swap two entries and every per-chunk hash still matches, the total size
        // still matches, and the object is still wrong. This is the only check
        // that catches a manifest-level fault, so it stays despite hashing bytes
        // that were already hashed once as chunks.
        let computed_oid = Oid::hash(&reconstructed);
        if computed_oid != *oid {
            warn!(
                expected = %oid,
                computed = %computed_oid,
                "Chunk reconstruction integrity check failed"
            );
            anyhow::bail!(
                "Chunk reconstruction failed: expected OID {}, computed {}",
                oid,
                computed_oid
            );
        }

        debug!(
            oid = %oid,
            reconstructed_size = reconstructed.len(),
            chunk_count = manifest.chunk_count(),
            "Successfully reconstructed chunked object"
        );

        // Cache reconstructed data for future reads (skip large objects to
        // avoid pinning multi-GB media files in memory)
        self.cache_result(*oid, &reconstructed).await;

        Ok(reconstructed)
    }

    /// Read an object and stream directly to file (constant memory)
    ///
    /// This method writes chunked objects directly to disk without loading
    /// the entire file into memory. Suitable for files of any size.
    ///
    /// # Arguments
    ///
    /// * `oid` - The object identifier to read
    /// * `path` - Path where the file should be written
    ///
    /// # Returns
    ///
    /// The number of bytes written to the file
    ///
    /// # Memory Usage
    ///
    /// Memory is bounded by chunk size (~8MB max) regardless of total file size.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use takewhale_versioning::ObjectDatabase;
    /// # use takewhale_versioning::Oid;
    /// # async fn example() -> anyhow::Result<()> {
    /// # let odb: ObjectDatabase = todo!();
    /// # let oid: Oid = todo!();
    /// let bytes_written = odb.read_to_file(&oid, "/path/to/output.mp4").await?;
    /// println!("Wrote {} bytes", bytes_written);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn read_to_file<P: AsRef<std::path::Path>>(
        &self,
        oid: &Oid,
        path: P,
    ) -> anyhow::Result<u64> {
        use tokio::io::AsyncWriteExt;

        let path = path.as_ref();

        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Open a sibling tmp file for streaming write; only renamed into
        // place (via `finalize_atomic_write`) once every chunk has been
        // verified and written. A crash or error mid-stream leaves at
        // worst a stale `.mgtmp`, never a truncated file at `path`.
        let tmp_path = atomic_tmp_path(path)?;
        // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- destination validated by caller (checkout worktree_path, A1)
        let mut file = tokio::fs::File::create(&tmp_path).await?;

        let write_result: anyhow::Result<u64> = async {
            let n = self.stream_object_to(oid, &mut file).await?;
            file.flush().await?;
            Ok(n)
        }
        .await;

        drop(file);
        let bytes_written = match write_result {
            Ok(n) => n,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(e);
            }
        };

        finalize_atomic_write(&tmp_path, path).await?;
        Ok(bytes_written)
    }

    /// Stream an object's verified content into `writer` (constant memory for
    /// chunked objects).
    ///
    /// Chunked objects are read through an ordered read-ahead stream; every
    /// chunk's hash and size, the manifest total size, and the whole-object
    /// hash are verified. The whole-object hash is only known at the end, so
    /// on `Err` the writer may already hold partial bytes: callers writing to
    /// a destination must discard it (see `read_to_file`). Non-chunked objects
    /// are small by construction and go through `read()`.
    ///
    /// Does not flush `writer`.
    pub async fn stream_object_to<W>(&self, oid: &Oid, writer: &mut W) -> anyhow::Result<u64>
    where
        W: tokio::io::AsyncWrite + Unpin + Send,
    {
        self.stream_object_to_with_source(oid, writer, None).await
    }

    /// [`Self::stream_object_to`], with `source` lent to every chunk read (see
    /// [`Self::get_chunk_with_source`]). Every check is the same; the source
    /// only adds a place to find a full chunk that is not local (#112).
    pub async fn stream_object_to_with_source<W>(
        &self,
        oid: &Oid,
        writer: &mut W,
        source: Option<Arc<dyn crate::odb::ChunkSource>>,
    ) -> anyhow::Result<u64>
    where
        W: tokio::io::AsyncWrite + Unpin + Send,
    {
        use tokio::io::AsyncWriteExt;

        // Check for chunk manifest (use to_hex() for consistent storage paths)
        let manifest_key = format!("manifests/{}", oid.to_hex());

        // #154: fetch a promised object before deciding how to read it, or a
        // promised large file would be read whole into memory below.
        if self.has_fetcher() && !self.storage.exists(&manifest_key).await? {
            self.fetch_if_absent(oid).await?;
        }
        if !self.storage.exists(&manifest_key).await? {
            // NON-CHUNKED OBJECT: Read and write normally
            let data = self.read(oid).await?;
            writer.write_all(&data).await?;
            return Ok(data.len() as u64);
        }

        // CHUNKED OBJECT: Stream chunks directly to the writer
        info!(oid = %oid, "Streaming chunked object");

        let manifest_data = self.storage.get(&manifest_key).await?;
        let manifest: ChunkManifest = ChunkManifest::from_bytes(&open_manifest(
            self.smart_compressor.as_deref(),
            &manifest_data,
        )?)
        .map_err(|e| anyhow::anyhow!("Failed to deserialize chunk manifest: {}", e))?;

        let mut bytes_written = 0u64;
        let mut whole_hasher = crate::hash::Hasher::new();

        use futures::StreamExt;

        // ORDERED read-ahead. `buffered`, NEVER `buffer_unordered`: the
        // output is assembled by appending, so chunk N must be written
        // before N+1. `buffered` overlaps the reads while still
        // yielding results in manifest order.
        //
        // Why this exists: this loop used to await one chunk at a time,
        // so reconstructing a large file was
        // read -> decompress -> hash -> write, fully serialised, with
        // nothing overlapping. `TAKEWHALE_CHECKOUT_PARALLELISM` does not
        // help — it parallelises across FILES, and a corpus of a few
        // very large files (measured: a 10.18 GB parquet, ~160K chunks)
        // has no file-level parallelism to exploit. Clone pays this
        // stage in full after the download finishes; push has no
        // equivalent stage at all, which is part of why clone has never
        // matched push on any backend.
        // Owned (id, size) per chunk, not a borrow of `manifest`: a
        // future holding a reference into the manifest is not general
        // enough for `checkout.rs`'s JoinSet caller (higher-ranked
        // lifetime error at the spawn site).
        let wanted: Vec<(Oid, usize)> = manifest.chunks.iter().map(|c| (c.id, c.size)).collect();

        // Derived from THIS manifest's actual average chunk size, so
        // the read-ahead costs the same bytes whether the file was
        // chunked at 1 MB or 8 MB. See `checkout_readahead_bytes`.
        let total_bytes: u64 = wanted.iter().map(|(_, s)| *s as u64).sum();
        let prefetch = checkout_chunk_prefetch_for(total_bytes, wanted.len());

        let mut stream = futures::stream::iter(wanted.into_iter().map(|(id, size)| {
            let source = source.clone();
            async move {
                // get_chunk() handles both full and delta-encoded chunks
                let decompressed = self
                    .get_chunk_with_source(&id, source.as_deref())
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to read chunk {}: {}", id.to_hex(), e))?;
                // Per-chunk hash runs in the read-ahead future (blocking pool
                // for large chunks) so it overlaps; the check itself is in the
                // consumer loop, unchanged and still in manifest order.
                let (decompressed, computed_chunk_oid) = run_cpu(decompressed.len(), move || {
                    let h = Oid::hash(&decompressed);
                    (decompressed, h)
                })
                .await?;
                Ok::<_, anyhow::Error>((id, size, decompressed, computed_chunk_oid))
            }
        }))
        .buffered(prefetch);

        while let Some(next) = stream.next().await {
            let (chunk_id, chunk_size, decompressed, computed_chunk_oid) = next?;

            // Verify chunk integrity (hash + size).
            //
            // KEPT, not dropped as redundant. `put_compressed_chunk`
            // verifies the same hash at DOWNLOAD time, so on the
            // immediately-post-clone path this is a second check of
            // bytes just checked. But this also runs for an
            // ordinary `checkout` of another commit, where the bytes
            // have been sitting on local disk since some earlier pull
            // and nothing has re-read them. Removing this would trade a
            // real at-rest integrity check for a little CPU on one path.
            if computed_chunk_oid != chunk_id {
                anyhow::bail!(
                    "Chunk integrity check failed for {}: expected {}, computed {}",
                    chunk_id.to_hex(),
                    chunk_id,
                    computed_chunk_oid
                );
            }

            if decompressed.len() != chunk_size {
                anyhow::bail!(
                    "Chunk size mismatch for {}: expected {}, got {}",
                    chunk_id.to_hex(),
                    chunk_size,
                    decompressed.len()
                );
            }

            // Stream out (chunk is dropped after write)
            writer.write_all(&decompressed).await?;
            whole_hasher.update(&decompressed);
            bytes_written += decompressed.len() as u64;
        }

        if bytes_written != manifest.total_size {
            anyhow::bail!(
                "Reconstructed size mismatch: expected {}, got {}",
                manifest.total_size,
                bytes_written
            );
        }

        // Whole-object check, same rationale as `read_chunked` (B2):
        // per-chunk checks cannot see a reordered, duplicated or
        // omitted manifest entry.
        let computed_oid = Oid::from_bytes(whole_hasher.finalize());
        if computed_oid != *oid {
            anyhow::bail!(
                "Chunk reconstruction failed: expected OID {}, computed {}",
                oid,
                computed_oid
            );
        }

        info!(
            oid = %oid,
            bytes = bytes_written,
            chunks = manifest.chunks.len(),
            "Streaming write complete"
        );

        Ok(bytes_written)
    }

    /// Read an object from the database
    ///
    /// Checks the cache first, then reads from storage if not cached.
    /// Falls back to pack files if loose object not found.
    ///
    /// # Arguments
    ///
    /// * `oid` - Object identifier to read
    ///
    /// # Returns
    ///
    /// The object content as bytes
    ///
    /// # Errors
    ///
    /// Returns an error if the object doesn't exist
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use takewhale_versioning::{ObjectDatabase, ObjectType, Oid};
    /// # use takewhale_storage::LocalBackend;
    /// # use std::sync::Arc;
    /// # #[tokio::main]
    /// # async fn main() -> anyhow::Result<()> {
    /// # let storage: Arc<dyn takewhale_storage::StorageBackend> =
    /// #     Arc::new(LocalBackend::new("/tmp/odb").await?);
    /// # let odb = ObjectDatabase::new(storage, 100);
    /// # let oid = odb.write(ObjectType::Blob, b"data").await?;
    ///
    /// let data = odb.read(&oid).await?;
    /// println!("Read {} bytes", data.len());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn read(&self, oid: &Oid) -> anyhow::Result<Vec<u8>> {
        self.read_fetching(oid, false)
            .await?
            .ok_or_else(|| anyhow::anyhow!("object {oid} is large"))
    }

    /// `read_impl`, and in a partial clone (#154) one fetch and retry when the
    /// object is absent. Only the error path pays for the absence check.
    async fn read_fetching(
        &self,
        oid: &Oid,
        refuse_large: bool,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        match self.read_impl(oid, refuse_large).await {
            Err(e) if self.has_fetcher() && !self.exists(oid).await.unwrap_or(true) => {
                if let Err(f) = self.fetch_if_absent(oid).await {
                    tracing::debug!(oid = %oid, read_error = %e, "promised object fetch failed");
                    return Err(f);
                }
                self.read_impl(oid, refuse_large).await
            }
            other => other,
        }
    }

    /// Run `fut`, a pass that reads each object once (gc, fsck, the
    /// reachability walk). Reads inside it still use cache hits but add
    /// nothing, so the pass does not fill the cache with objects it never
    /// reads again.
    pub async fn one_pass<F: std::future::Future>(fut: F) -> F::Output {
        ONE_PASS.scope((), fut).await
    }

    /// Cache a just-read or just-written object, unless inside [`Self::one_pass`] or too large.
    pub(super) async fn cache_result(&self, oid: Oid, data: &[u8]) {
        if data.len() <= MAX_CACHEABLE_OBJECT_SIZE && ONE_PASS.try_with(|_| ()).is_err() {
            self.cache.insert(oid, Arc::new(data.to_vec())).await;
        }
    }

    /// `read`, except that a chunked blob or a sized `deltas/` difference (see
    /// [`Self::is_large_blob`]) is not reconstructed: `None`. It costs exactly
    /// the probes `read` makes, so a walk that needs both the answer and the
    /// bytes of ordinary objects pays for them once.
    pub async fn read_unless_large(&self, oid: &Oid) -> anyhow::Result<Option<Vec<u8>>> {
        match self.read_impl(oid, true).await {
            // #154: a partial clone leaves out only large files, so an absent
            // object there is a large leaf. Answer that without downloading it
            // (gc walks remote history with this).
            Err(_) if self.has_fetcher() && !self.exists(oid).await.unwrap_or(true) => Ok(None),
            other => other,
        }
    }

    async fn read_impl(&self, oid: &Oid, refuse_large: bool) -> anyhow::Result<Option<Vec<u8>>> {
        debug!(oid = %oid, "Reading object");

        // Check cache first
        if let Some(cached) = self.cache.get(oid).await {
            // #154: a whole copy of a large blob in the cache is still a
            // large blob, or `read_unless_large` would answer by what was read
            // earlier. Only a big cached copy is probed: chunked blobs, and the
            // sized differences made from them, are at least 1 MiB, so commits,
            // trees and small blobs keep their free cache hit.
            if refuse_large
                && cached.len() >= LARGE_BLOB_PROBE_ON_CACHE_HIT
                && self.is_large_blob(oid).await?
            {
                return Ok(None);
            }
            debug!(oid = %oid, "Cache hit");
            let mut metrics = self.metrics.write().await;
            metrics.record_cache_hit();
            return Ok(Some((*cached).clone()));
        }

        // Cache miss - read from storage
        debug!(oid = %oid, "Cache miss, reading from storage");
        let mut metrics = self.metrics.write().await;
        metrics.record_cache_miss();
        drop(metrics); // Release lock before I/O

        // Check if object has chunk manifest (chunked object)
        // Use to_hex() for consistent storage paths
        let manifest_key = format!("manifests/{}", oid.to_hex());
        if self.storage.exists(&manifest_key).await? {
            if refuse_large {
                return Ok(None);
            }
            debug!(oid = %oid, "Found chunk manifest, reconstructing from chunks");
            return self.read_chunked(oid).await.map(Some);
        }

        // Check if object is delta-encoded
        let delta_meta_key = format!("deltas/{}.meta", oid.to_hex());
        if self.storage.exists(&delta_meta_key).await? {
            if refuse_large && self.sized_delta_size(oid).await?.is_some() {
                return Ok(None);
            }
            debug!(oid = %oid, "Found delta metadata, reconstructing from delta");
            return self.read_delta(oid).await.map(Some);
        }
        self.read_stored(oid).await.map(Some)
    }

    /// The loose-object, then packed, read of `read`: no manifest, no delta.
    async fn read_stored(&self, oid: &Oid) -> anyhow::Result<Vec<u8>> {
        // Try standard loose object path first
        let key = oid.to_hex();
        let storage_data = match self.storage.get(&key).await {
            Ok(data) => data,
            Err(e) => {
                // A plain not-found (the normal case for a packed object) goes
                // straight to the packs: no extra probe. Any other failure
                // gets one existence probe: a key that is absent still falls
                // back to the packs; a key that is present but unreadable (I/O
                // error, lock, EMFILE) is an error, not "not found" -- though
                // an intact pack copy still serves the read.
                if !is_plain_not_found(&e) {
                    let present = self.storage.exists(&key).await.map_err(|x| {
                        anyhow::anyhow!("object {oid} could not be read ({e}) or probed ({x})")
                    })?;
                    if present {
                        return match self.read_packed_object(oid).await {
                            Ok(data) => Ok(data),
                            Err(_) => {
                                Err(e.context(format!("object {oid} is present but unreadable")))
                            }
                        };
                    }
                }
                debug!(oid = %oid, "Loose object not found, trying pack files");
                return self.read_packed_object(oid).await;
            }
        };

        // Decompress data with smart decompression if available
        let data = if let Some(smart_comp) = &self.smart_compressor {
            // Use smart compressor for auto-detection of compression type
            match decompress_typed_blocking(smart_comp.clone(), storage_data.clone()).await {
                Ok(decompressed) => {
                    debug!(
                        oid = %oid,
                        storage_size = storage_data.len(),
                        decompressed_size = decompressed.len(),
                        "Smart decompressed object"
                    );
                    decompressed
                }
                Err(e) => {
                    warn!(
                        oid = %oid,
                        error = %e,
                        "Smart decompression failed, trying fallback"
                    );
                    // Fallback to standard decompression
                    match decompress_blocking(self.compressor.clone(), storage_data.clone()).await {
                        Ok(d) => d,
                        Err(_) => storage_data, // Use raw data as last resort
                    }
                }
            }
        } else if self.compression_enabled || (storage_data.len() >= 2 && storage_data[0] == 0x78) {
            // Standard decompression path
            match decompress_blocking(self.compressor.clone(), storage_data.clone()).await {
                Ok(decompressed) => {
                    debug!(
                        oid = %oid,
                        storage_size = storage_data.len(),
                        decompressed_size = decompressed.len(),
                        "Decompressed object"
                    );
                    decompressed
                }
                Err(e) => {
                    if !self.compression_enabled {
                        warn!(
                            oid = %oid,
                            error = %e,
                            "Decompression failed, using raw data"
                        );
                        storage_data
                    } else {
                        return Err(anyhow::anyhow!("Decompression failed: {}", e));
                    }
                }
            }
        } else {
            storage_data
        };

        // Validate decompressed size to prevent OOM from corrupted data
        if data.len() as u64 > MAX_OBJECT_SIZE {
            anyhow::bail!(
                "Decompressed object size {} exceeds maximum {} bytes",
                data.len(),
                MAX_OBJECT_SIZE
            );
        }

        // Verify integrity on UNCOMPRESSED data
        let computed_oid = Oid::hash(&data);
        if computed_oid != *oid {
            warn!(
                expected = %oid,
                computed = %computed_oid,
                "Object integrity check failed"
            );
            anyhow::bail!(
                "Object integrity check failed: expected {}, got {}",
                oid,
                computed_oid
            );
        }

        // Cache UNCOMPRESSED data for future reads (skip large objects)
        self.cache_result(*oid, &data).await;

        Ok(data)
    }

    /// Get the size of an object without reading its full content
    ///
    /// This is optimized for differential checkout where we only need
    /// to compare file sizes before deciding whether to read the full object.
    ///
    /// # Performance
    ///
    /// - For cached objects: O(1) cache lookup
    /// - For uncached objects: Reads and decompresses (same as `read()`)
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use takewhale_versioning::{ObjectDatabase, ObjectType};
    /// # use takewhale_storage::LocalBackend;
    /// # use std::sync::Arc;
    /// # #[tokio::main]
    /// # async fn main() -> anyhow::Result<()> {
    /// # let storage: Arc<dyn takewhale_storage::StorageBackend> =
    /// #     Arc::new(LocalBackend::new("/tmp/odb").await?);
    /// # let odb = ObjectDatabase::new(storage, 100);
    /// # let oid = odb.write(ObjectType::Blob, b"test data").await?;
    /// let size = odb.get_object_size(&oid).await?;
    /// println!("Object size: {} bytes", size);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn get_object_size(&self, oid: &Oid) -> anyhow::Result<usize> {
        // Check cache first - if cached, we can get size without I/O
        if let Some(cached) = self.cache.get(oid).await {
            return Ok(cached.len());
        }
        // #154: a promised large file is fetched before it is measured, or the
        // whole-object read at the end would load it into memory.
        self.fetch_if_absent(oid).await?;

        // For chunked objects, read the manifest to get size without
        // reconstructing the entire file (avoids loading multi-GB files)
        let manifest_key = format!("manifests/{}", oid.to_hex());
        if self.storage.exists(&manifest_key).await? {
            let manifest_data = self.storage.get(&manifest_key).await?;
            let manifest: ChunkManifest = ChunkManifest::from_bytes(&open_manifest(
                self.smart_compressor.as_deref(),
                &manifest_data,
            )?)
            .map_err(|e| anyhow::anyhow!("Failed to deserialize chunk manifest: {}", e))?;
            return Ok(manifest.total_size as usize);
        }

        // A converted version records its size in the delta meta: no decode.
        if let Some(size) = self.sized_delta_size(oid).await? {
            return Ok(size as usize);
        }

        // Not cached and not chunked - read the object to get its size
        // This will populate the cache for subsequent operations
        let data = self.read(oid).await?;
        Ok(data.len())
    }

    /// Check if an object is stored as chunks (without reading the full object)
    ///
    /// This is used to determine how to handle large objects during push
    /// without loading them fully into memory.
    pub async fn is_chunked(&self, oid: &Oid) -> anyhow::Result<bool> {
        let manifest_key = format!("manifests/{}", oid.to_hex());
        if self.storage.exists(&manifest_key).await? {
            return Ok(true);
        }
        // #154: an absent object in a partial clone may be a promised large
        // file; fetch it so it is never taken for a small one.
        if !self.has_fetcher() {
            return Ok(false);
        }
        self.fetch_if_absent(oid).await?;
        self.storage.exists(&manifest_key).await
    }

    /// Is `oid` a blob that must never be read whole to answer a question
    /// about it: a chunked blob (manifest), or one stored as a `deltas/`
    /// difference whose meta records `:size:`? Metadata only.
    pub async fn is_large_blob(&self, oid: &Oid) -> anyhow::Result<bool> {
        Ok(self.is_chunked(oid).await? || self.sized_delta_size(oid).await?.is_some())
    }

    /// The `:size:` a `deltas/<oid>.meta` records, if any. Metadata only.
    async fn sized_delta_size(&self, oid: &Oid) -> anyhow::Result<Option<u64>> {
        let meta_key = format!("deltas/{}.meta", oid.to_hex());
        if !self.storage.exists(&meta_key).await? {
            return Ok(None);
        }
        let meta = self.storage.get(&meta_key).await?;
        Ok(std::str::from_utf8(&meta)
            .ok()
            .and_then(super::delta::meta_size))
    }

    /// A writer that finds `manifests/<oid>` already there writes nothing, so
    /// an old orphan manifest would keep its old mtime and fall outside gc's
    /// grace period before any ref names it. Write the stored bytes back
    /// unchanged (sealed or not) to refresh the mtime. `false`: the manifest
    /// is not there, or could not be refreshed, and the caller writes it.
    async fn dedup_to_manifest(&self, hex: &str) -> bool {
        let key = format!("manifests/{hex}");
        if !self.storage.exists(&key).await.unwrap_or(false) {
            return false;
        }
        match self.storage.get(&key).await {
            Ok(bytes) => self.storage.put(&key, &bytes).await.is_ok(),
            Err(_) => false,
        }
    }

    /// Get the chunk manifest for a chunked object
    ///
    /// Returns None if the object is not chunked.
    pub async fn get_chunk_manifest(
        &self,
        oid: &Oid,
    ) -> anyhow::Result<Option<crate::chunking::ChunkManifest>> {
        let manifest_key = format!("manifests/{}", oid.to_hex());

        if !self.storage.exists(&manifest_key).await? {
            // #154: callers take None to mean "small object" and read it
            // whole, so a promised large file is fetched before answering.
            if !self.has_fetcher() {
                return Ok(None);
            }
            self.fetch_if_absent(oid).await?;
            if !self.storage.exists(&manifest_key).await? {
                return Ok(None);
            }
        }

        let manifest_data = self.storage.get(&manifest_key).await?;
        let manifest: crate::chunking::ChunkManifest = crate::chunking::ChunkManifest::from_bytes(
            &open_manifest(self.smart_compressor.as_deref(), &manifest_data)?,
        )
        .map_err(|e| anyhow::anyhow!("Failed to deserialize chunk manifest: {}", e))?;

        Ok(Some(manifest))
    }

    /// Seed the similarity detector with chunks from a previous manifest.
    ///
    /// Call this before `write_chunked()` or `write_chunked_from_file()` when
    /// adding a new version of an existing file. Pre-loading old chunk metadata
    /// into the similarity detector enables delta matching even when CDC
    /// boundaries shift between versions.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The chunk manifest from the previous version of the file
    pub async fn seed_similarity_from_manifest(
        &self,
        manifest: &ChunkManifest,
    ) -> anyhow::Result<usize> {
        let total = manifest.chunks.len();
        let max_chunks = similarity_seed_max_chunks();
        // Spread the sample evenly across the manifest instead of just
        // taking the first `max_chunks` — a stride keeps coverage
        // representative of the whole file, not just its start.
        let stride = (total / max_chunks.max(1)).max(1);

        let mut seeded = 0;
        let mut skipped_deep = 0;
        for chunk_ref in manifest.chunks.iter().step_by(stride).take(max_chunks) {
            // Reconstructing a deep delta chain just to seed the detector
            // costs more than the delta it might later enable — skip it.
            // Depth 2 measured: costs ≤1.7pp savings on 5-deep wav chains,
            // buys flat seeding time on deep epoch chains (PERF-ML-1).
            if self.chunk_delta_depth(&chunk_ref.id).await > 2 {
                skipped_deep += 1;
                continue;
            }
            if let Ok(data) = self.get_chunk(&chunk_ref.id).await {
                let mut meta = crate::similarity::ObjectMetadata::new(
                    chunk_ref.id,
                    data.len(),
                    crate::ObjectType::Blob,
                    None,
                );
                meta.generate_samples(&data);
                self.similarity_detector.write().await.add_object(meta);
                seeded += 1;
            }
        }
        if seeded > 0 || skipped_deep > 0 {
            info!(
                seeded_chunks = seeded,
                skipped_deep_chunks = skipped_deep,
                total_chunks = total,
                sampled_chunks = total.div_ceil(stride).min(max_chunks),
                "Seeded similarity detector from previous manifest"
            );
        }
        Ok(seeded)
    }

    /// Depth of `chunk_id`'s delta chain (0 = full chunk, no `.meta`).
    /// Only reads the small `chunk-deltas/*.meta` sidecars — never chunk
    /// payloads — so it's cheap to call before deciding whether a full
    /// `get_chunk` reconstruction is worth it.
    async fn chunk_delta_depth(&self, chunk_id: &Oid) -> usize {
        let mut depth = 0usize;
        let mut cur = *chunk_id;
        let mut visited = std::collections::HashSet::new();
        loop {
            if depth > MAX_DELTA_DEPTH as usize || !visited.insert(cur) {
                return depth;
            }
            let meta_key = format!("chunk-deltas/{}.meta", cur.to_hex());
            match self.storage.exists(&meta_key).await {
                Ok(true) => {}
                _ => return depth,
            }
            let bytes = match self.storage.get(&meta_key).await {
                Ok(b) => b,
                Err(_) => return depth,
            };
            let s = String::from_utf8_lossy(&bytes);
            let hex = match s.trim().strip_prefix("base:") {
                Some(h) => h.trim(),
                None => return depth,
            };
            let next = match Oid::from_hex(hex) {
                Ok(o) => o,
                Err(_) => return depth,
            };
            cur = next;
            depth += 1;
        }
    }

    /// Seed the similarity detector from a full blob object (non-chunked files).
    ///
    /// Used to enable cross-invocation delta encoding for files that are too small
    /// to be chunked (< 5 MB). After calling this with the previous version's OID,
    /// the next `write_with_delta` call can find a similar base and produce a delta.
    pub async fn seed_similarity_from_blob(&self, oid: &Oid, filename: &str) -> anyhow::Result<()> {
        // Cheap guard: if this OID is actually a chunked manifest, skip. Otherwise
        // self.read() would reconstruct the entire file into memory (hundreds of
        // MB for large creative assets). Callers should try seed_similarity_from_manifest
        // first; this is defence-in-depth.
        let manifest_key = format!("manifests/{}", oid.to_hex());
        if self.storage.exists(&manifest_key).await.unwrap_or(false) {
            debug!(oid = %oid, "Skipping seed_similarity_from_blob: chunked object");
            return Ok(());
        }
        // #154: seeding is best-effort; never download an absent old version
        // of a file (it may be a promised large one) just to sample it.
        if self.has_fetcher() && !self.exists(oid).await.unwrap_or(false) {
            debug!(oid = %oid, "Skipping seed_similarity_from_blob: not stored locally");
            return Ok(());
        }
        let data = self.read(oid).await?;
        // Size cap: this path is intended for blobs < 5 MB. Bail on anything larger
        // to avoid burning memory + CPU sampling a huge blob whose size-ratio
        // would preclude a similarity match anyway.
        const MAX_SEED_BYTES: usize = 8 * 1024 * 1024; // 8 MiB
        if data.len() > MAX_SEED_BYTES {
            debug!(
                oid = %oid,
                size = data.len(),
                "Skipping seed_similarity_from_blob: oversized blob"
            );
            return Ok(());
        }
        let mut meta = crate::similarity::ObjectMetadata::new(
            *oid,
            data.len(),
            crate::ObjectType::Blob,
            if filename.is_empty() {
                None
            } else {
                Some(filename.to_string())
            },
        );
        meta.generate_samples(&data);
        self.similarity_detector.write().await.add_object(meta);
        debug!(
            oid = %oid,
            filename,
            "Seeded similarity detector from previous blob"
        );
        Ok(())
    }

    /// Get chunk data by chunk ID
    ///
    /// Reads and decompresses a single chunk, reconstructing from delta if needed.
    /// Supports ALL file types: AI/ML models, creative projects, 3D, text, etc.
    pub async fn get_chunk(&self, chunk_id: &Oid) -> anyhow::Result<Vec<u8>> {
        self.get_chunk_limited(chunk_id, Some(MAX_DELTA_DEPTH as usize), None)
            .await
    }

    /// [`Self::get_chunk`], plus one extra place to look for a full chunk.
    ///
    /// `source` is asked only when the chain's full base is neither loose nor
    /// in a local pack, and its bytes get the same integrity check as any other
    /// base before a delta is applied on top. With `None` this is exactly
    /// `get_chunk`. See [`crate::ChunkSource`] (#112).
    pub async fn get_chunk_with_source(
        &self,
        chunk_id: &Oid,
        source: Option<&dyn crate::odb::ChunkSource>,
    ) -> anyhow::Result<Vec<u8>> {
        self.get_chunk_limited(chunk_id, Some(MAX_DELTA_DEPTH as usize), source)
            .await
    }

    /// Reconstruct a chunk through a delta chain of **any** depth.
    ///
    /// Identical to [`ObjectDatabase::get_chunk`] except that the depth limit
    /// is not applied — still cycle-safe, still iterative. This exists solely
    /// for `fsck --repair`'s chain flattening: a repository written before the
    /// write-side depth guard can hold chains that `get_chunk` refuses, and
    /// refusing them is precisely why it needs repairing. Nothing on a read or
    /// transfer path may call this — they must keep enforcing the limit.
    pub async fn reconstruct_chunk_unbounded(&self, chunk_id: &Oid) -> anyhow::Result<Vec<u8>> {
        self.get_chunk_limited(chunk_id, None, None).await
    }

    /// Shared implementation of [`Self::get_chunk`] /
    /// [`Self::reconstruct_chunk_unbounded`].
    ///
    /// `max_chain` of `None` disables the depth ceiling; cycle detection is
    /// unconditional either way.
    async fn get_chunk_limited(
        &self,
        chunk_id: &Oid,
        max_chain: Option<usize>,
        source: Option<&dyn crate::odb::ChunkSource>,
    ) -> anyhow::Result<Vec<u8>> {
        // Walk the delta chain iteratively (no async recursion) to bound stack
        // usage regardless of chain length and to detect cycles. Each iteration
        // reads a tiny meta record; the heavy work (base read + delta apply)
        // happens after the full chain is known.
        let mut chain: Vec<Oid> = Vec::new(); // leaf-first order
        let mut visited: std::collections::HashSet<Oid> = std::collections::HashSet::new();
        let mut cur = *chunk_id;
        let base_id = loop {
            if !visited.insert(cur) {
                anyhow::bail!(
                    "Circular reference detected in chunk delta chain at {}",
                    cur
                );
            }
            if let Some(max) = max_chain
                && chain.len() > max
            {
                anyhow::bail!(
                    "Chunk delta chain too deep (> {}): chain starting at {}",
                    max,
                    chunk_id
                );
            }
            let meta_key = format!("chunk-deltas/{}.meta", cur.to_hex());
            match self.storage.get(&meta_key).await {
                Ok(meta_bytes) => {
                    let meta_str = String::from_utf8_lossy(&meta_bytes);
                    let base_hex = meta_str
                        .strip_prefix("base:")
                        .ok_or_else(|| anyhow::anyhow!("Invalid chunk delta meta: {}", meta_str))?
                        .trim();
                    let next = Oid::from_hex(base_hex).map_err(|e| {
                        anyhow::anyhow!("Invalid base OID in chunk delta meta: {}", e)
                    })?;
                    chain.push(cur);
                    cur = next;
                }
                Err(_) => {
                    // No meta => `cur` is the terminal (non-delta) base chunk
                    break cur;
                }
            }
        };

        // Read the base chunk (non-delta) once. Loose first; if `gc --repack`
        // has bundled it into a pack and removed the loose copy, fall back to
        // the same pack-routing `read_from_packs` uses for whole objects
        // (chunk IDs are content hashes too, so its integrity check applies
        // unchanged). `read_from_packs` returns already-decompressed data.
        let base_key = format!("chunks/{}", base_id.to_hex());
        let current = match self.storage.get(&base_key).await {
            Ok(compressed_base) => {
                if let Some(smart_comp) = &self.smart_compressor {
                    decompress_typed_blocking(smart_comp.clone(), compressed_base)
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to decompress base chunk: {}", e))?
                } else {
                    let algo = CompressionAlgorithm::detect(&compressed_base);
                    match algo {
                        CompressionAlgorithm::None => compressed_base,
                        _ => {
                            let fallback = compressed_base.clone();
                            decompress_blocking(self.compressor.clone(), compressed_base)
                                .await
                                .unwrap_or(fallback)
                        }
                    }
                }
            }
            Err(e) => {
                // Same rule as `read`: a present but unreadable base chunk is
                // an error, not a reason to look in the packs.
                if !is_plain_not_found(&e) && self.storage.exists(&base_key).await? {
                    return match self.read_from_packs(&base_id).await {
                        Ok(d) => Ok(d),
                        Err(_) => {
                            Err(e
                                .context(format!("base chunk {base_id} is present but unreadable")))
                        }
                    };
                }
                match self.read_from_packs(&base_id).await {
                    Ok(d) => d,
                    Err(e) => {
                        let not_found = || {
                            anyhow::anyhow!(
                                "Failed to read base chunk {}: not found loose or in packs: {}",
                                base_id,
                                e
                            )
                        };
                        // Last resort, and never trusted: the integrity check
                        // below runs on these bytes like on any other base.
                        match source {
                            Some(src) => match src.fetch_full_chunk(&base_id).await {
                                Ok(Some(d)) => d,
                                Ok(None) => return Err(not_found()),
                                Err(se) => {
                                    return Err(se.context(format!(
                                        "base chunk {base_id} is not local and the chunk \
                                         source could not read it"
                                    )));
                                }
                            },
                            None => return Err(not_found()),
                        }
                    }
                }
            }
        };

        // ST-1: verify the base chunk before building on it.
        //
        // Chunk IDs are content hashes, so `base_id` is exactly the expected
        // digest — the check costs one BLAKE3 pass and needs no extra state.
        // Nothing verified it before, and two consumers take the result on
        // trust: `takewhale-server`'s `download_file_by_path` streams it
        // straight to an HTTP client, and `get_compressed_chunk` re-compresses
        // it into a pack, where it is stored under the id it was *supposed*
        // to have. A corrupt base therefore propagated silently and could be
        // re-published as authoritative.
        //
        // The loose read above can also fall back to raw bytes when
        // decompression fails (a deliberate allowance for content whose first
        // bytes mimic a codec magic). That fallback is only safe *because*
        // something downstream checks the digest — which, until now, nothing
        // did.
        //
        // `read_from_packs` already performs this check, so the pack path
        // pays for it twice; a wrong-but-verified chunk is worth more than a
        // saved hash.
        let (mut current, actual) = run_cpu(current.len(), move || {
            let h = Oid::hash(&current);
            (current, h)
        })
        .await?;
        if actual != base_id {
            anyhow::bail!(
                "base chunk {} failed integrity check: computed {}. \
                 The stored bytes are corrupt or were written by an \
                 incompatible codec; reconstructing deltas on top of them \
                 would produce silently wrong data.",
                base_id.to_hex(),
                actual.to_hex()
            );
        }

        // Apply deltas from base->leaf (chain is leaf-first, so reverse)
        for delta_oid in chain.iter().rev() {
            let delta_key = format!("chunk-deltas/{}", delta_oid.to_hex());
            let compressed_delta = self
                .storage
                .get(&delta_key)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to load chunk delta: {}", e))?;
            // Store decompress + parse + apply are all CPU: one blocking
            // hop per chain link so prefetched chunks overlap.
            let smart_comp = self.smart_compressor.clone();
            let compressor = self.compressor.clone();
            current = run_cpu(current.len(), move || {
                apply_stored_delta(
                    &smart_comp,
                    &compressor,
                    &current,
                    &compressed_delta,
                    usize::MAX,
                )
            })
            .await??;
            if current.len() as u64 > MAX_OBJECT_SIZE {
                anyhow::bail!(
                    "Reconstructed chunk size {} exceeds maximum {} bytes",
                    current.len(),
                    MAX_OBJECT_SIZE
                );
            }
        }

        if !chain.is_empty() {
            tracing::debug!(
                chunk_id = %chunk_id,
                base_id = %base_id,
                chain_depth = chain.len(),
                reconstructed_size = current.len(),
                "Reconstructed chunk from delta chain (iterative)"
            );
            return Ok(current);
        }

        // Not a delta chunk - return what we already read as the raw chunk
        Ok(current)
    }

    /// Store `data` as a full (non-delta) chunk under `chunks/<chunk_id>`.
    ///
    /// Used by `fsck --repair` when flattening an over-deep delta chain. The
    /// caller is responsible for having verified that `Oid::hash(data) ==
    /// chunk_id` — this method does not re-hash, because its only caller has
    /// already done so and the check is what makes the repair safe.
    pub async fn write_full_chunk(&self, chunk_id: &Oid, data: &[u8]) -> anyhow::Result<()> {
        let compressed = if let Some(smart_comp) = &self.smart_compressor {
            smart_comp
                .compress_typed(data, CompressionObjectType::Unknown)
                .map_err(|e| anyhow::anyhow!("Failed to compress chunk {}: {}", chunk_id, e))?
        } else {
            self.compressor
                .compress(data)
                .map_err(|e| anyhow::anyhow!("Failed to compress chunk {}: {}", chunk_id, e))?
        };
        let chunk_key = format!("chunks/{}", chunk_id.to_hex());
        self.storage
            .put(&chunk_key, &compressed)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to store chunk {}: {}", chunk_id, e))?;
        Ok(())
    }

    /// Get raw compressed chunk data for network transfer
    ///
    /// Fast path: reads pre-compressed chunk data directly (no decompress/recompress).
    /// Fallback: if the chunk is stored as a delta, reconstructs it via `get_chunk()`
    /// and re-compresses for transfer. This handles the case where deduplication
    /// stored some chunks as deltas against a base chunk.
    pub async fn get_compressed_chunk(&self, chunk_id: &Oid) -> anyhow::Result<Vec<u8>> {
        let chunk_key = format!("chunks/{}", chunk_id.to_hex());

        // Fast path: raw chunk exists loose
        if let Ok(data) = self.storage.get(&chunk_key).await {
            return Ok(data);
        }

        // Fallback: chunk is delta-encoded, or was bundled into a pack by
        // `gc --repack` (and the loose copy removed) — reconstruct via
        // get_chunk() (delta-chain-aware and pack-aware) and re-compress for
        // transfer.
        tracing::debug!(
            chunk_id = %chunk_id,
            "Chunk not found loose, reconstructing via delta chain or pack"
        );

        let decompressed = self
            .get_chunk(chunk_id)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to reconstruct chunk {}: {}", chunk_id, e))?;

        // Re-compress for network transfer
        if let Some(smart_comp) = &self.smart_compressor {
            smart_comp
                .compress_typed(&decompressed, CompressionObjectType::Unknown)
                .map_err(|e| {
                    anyhow::anyhow!("Failed to compress reconstructed chunk {}: {}", chunk_id, e)
                })
        } else {
            self.compressor.compress(&decompressed).map_err(|e| {
                anyhow::anyhow!("Failed to compress reconstructed chunk {}: {}", chunk_id, e)
            })
        }
    }

    /// Byte length of the chunk exactly as `get_compressed_chunk` would return it,
    /// without reading the bytes — or `None` when it cannot be known cheaply.
    ///
    /// Mirrors the fast path of `get_compressed_chunk`: a loose chunk at
    /// `chunks/<hex>` has its length `head`-ed directly. A delta-encoded or
    /// gc-repacked chunk (no loose copy) returns `None` rather than guessing,
    /// since its transfer length depends on a reconstruct+recompress that
    /// hasn't happened yet.
    pub async fn compressed_chunk_len(&self, chunk_id: &Oid) -> Option<u64> {
        let chunk_key = format!("chunks/{}", chunk_id.to_hex());
        self.storage.head(&chunk_key).await.ok().flatten()
    }

    /// Decompress a stored chunk payload and return the id its bytes hash to.
    pub(super) async fn hash_compressed_chunk(
        &self,
        chunk_id: &Oid,
        data: &[u8],
    ) -> anyhow::Result<Oid> {
        Ok(if let Some(smart_comp) = &self.smart_compressor {
            decompress_typed_hash_blocking(smart_comp.clone(), data.to_vec())
                .await
                .map_err(|e| anyhow::anyhow!("Chunk {} failed to decompress: {}", chunk_id, e))?
        } else {
            let decompressed = match CompressionAlgorithm::detect(data) {
                CompressionAlgorithm::None => data.to_vec(),
                _ => decompress_blocking(self.compressor.clone(), data.to_vec())
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!("Chunk {} failed to decompress: {}", chunk_id, e)
                    })?,
            };
            Oid::hash(&decompressed)
        })
    }

    /// Does a stored chunk payload decompress to bytes that hash to `chunk_id`?
    pub(super) async fn chunk_hashes_to_id(&self, chunk_id: &Oid, data: &[u8]) -> bool {
        self.hash_compressed_chunk(chunk_id, data)
            .await
            .is_ok_and(|h| h == *chunk_id)
    }

    /// Store raw compressed chunk data (no compression)
    ///
    /// Used when receiving pre-compressed chunks from remote. Decompresses
    /// the payload and verifies it hashes to the declared `chunk_id` BEFORE
    /// persisting anything — a corrupted or tampered chunk from an
    /// untrusted transport must never be admitted into the store under a
    /// hash it doesn't match (QA-006b: corruption admitted here propagates
    /// silently through every later reader). On mismatch the chunk is not
    /// stored at all. The send fast path (`get_compressed_chunk` above) is
    /// unaffected — this only guards the receive/write boundary.
    pub async fn put_compressed_chunk(&self, chunk_id: &Oid, data: &[u8]) -> anyhow::Result<()> {
        // The decompressed bytes are needed ONLY to compute the id below — what
        // gets stored is `data`, the original compressed bytes (see
        // `seal_from_wire` further down). So the SmartCompressor path streams
        // through a hashing sink and never materialises the uncompressed chunk;
        // at 24-32 concurrent downloads that buffer was the dominant client
        // allocation during a clone.
        //
        // Only the SmartCompressor arm is streamed. The `else` arm uses the
        // plain `Compressor`, which has no streaming decoder, and its framing
        // (the Store 0x00 prefix) has been a source of silent corruption before
        // — routing it through a different decoder to save memory on a path
        // clone never takes would be a bad trade. `clone` builds its ODB with
        // `with_smart_compression` (`clone.rs:149,414` -> `core.rs:165`, which
        // sets `Some` unconditionally), so the streaming arm is the clone path.
        let computed = self.hash_compressed_chunk(chunk_id, data).await?;
        if computed != *chunk_id {
            anyhow::bail!(
                "Chunk integrity check failed for chunk {}: expected {}, computed {} — refusing to store",
                chunk_id,
                chunk_id,
                computed
            );
        }

        let chunk_key = format!("chunks/{}", chunk_id.to_hex());
        // DC-7: seal what came off the wire, or a `pull` into a keyed repo
        // leaves the ODB half encrypted -- `unseal` passes unsealed bytes
        // through, so nothing would report the split and reads would just keep
        // working over plaintext on disk.
        //
        // `_once`, not `seal_at_rest`: this used to assume the wire bytes were
        // unsealed "because the server holds no key". Since D4 the server holds
        // the key and hands back exactly what was uploaded, so on an encrypted
        // repo they arrive sealed and wrapping them again made every cloned
        // chunk fail its hash check. The decompress above has already opened
        // them under this repo's key, so passing them through is verified, not
        // assumed.
        let sealed = seal_from_wire(self.smart_compressor.as_deref(), data)?;
        self.storage
            .put(&chunk_key, &sealed)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to store chunk {}: {}", chunk_id, e))
    }

    /// Store a compressed chunk from a local temp file (B4 stream-to-disk).
    ///
    /// Delegates to `StorageBackend::put_file`. On `LocalBackend` this is a
    /// zero-copy atomic rename; cloud backends fall back to reading the file
    /// and uploading.
    ///
    /// DC-7: a keyed repo forfeits the rename. The temp file holds the
    /// remote's unsealed bytes, and there is no way to seal them without
    /// reading them, so the fast path stays available only to the (unkeyed)
    /// majority — where it behaves exactly as it always has.
    pub async fn put_compressed_chunk_from_file(
        &self,
        chunk_id: &Oid,
        path: &std::path::Path,
    ) -> anyhow::Result<()> {
        // Same integrity contract as `put_compressed_chunk`: bytes that arrived
        // from a remote are not stored under an id until they are shown to hash
        // to it.
        //
        // This used to be missing, and this is the DEFAULT path, not a corner:
        // `TAKEWHALE_STREAM_CHUNK_TO_DISK` defaults to 1 (`pull.rs`), so every
        // per-chunk clone fallback came through here, while the verified
        // in-memory sibling was the branch you had to opt into.
        //
        // The reachable failure is a proxied body that ends EARLY WITHOUT AN
        // ERROR. `Body::from_stream` terminates a chunked response normally
        // when its stream yields `None` — it only aborts on `Some(Err)` — so a
        // short upstream read arrives as a complete, short body. The client's
        // streaming helper then returns `Ok(written)` with no size check (its
        // own comment said "the hash check that would catch it happens later",
        // which was true of the in-memory sibling and not of this path), and a
        // truncated chunk was written under a valid id. It would surface much
        // later, as corruption, to someone who did nothing wrong. This repo has
        // already shipped two short-but-clean read bugs: GCS resumable
        // truncation, and the store-prefix P0 that corrupted ~1 in 8000 objects.
        //
        // Verified by STREAMING the staged file, never by reading it back.
        // B4 staged to disk precisely to stop holding chunks in RAM at 24-32
        // concurrent downloads; a verification that buffers would undo the
        // reason this function exists.
        let computed = if let Some(smart) = &self.smart_compressor {
            decompress_file_hash_blocking(smart.clone(), path.to_path_buf())
                .await
                .map_err(|e| anyhow::anyhow!("Chunk {} failed to decompress: {}", chunk_id, e))?
        } else {
            // No SmartCompressor: mirror `put_compressed_chunk`'s else-arm
            // exactly, including its use of the plain `Compressor`, which has
            // no streaming decoder. `clone` always builds its ODB with smart
            // compression (`clone.rs` -> `core.rs`), so this arm is not the
            // clone path and does not carry its memory constraint.
            // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- repo-internal staged chunk path, hash-verified
            let data = tokio::fs::read(path).await.map_err(|e| {
                anyhow::anyhow!("Failed to read staged chunk {}: {}", path.display(), e)
            })?;
            let decompressed = match CompressionAlgorithm::detect(&data) {
                CompressionAlgorithm::None => data,
                _ => decompress_blocking(self.compressor.clone(), data)
                    .await
                    .map_err(|e| {
                        anyhow::anyhow!("Chunk {} failed to decompress: {}", chunk_id, e)
                    })?,
            };
            Oid::hash(&decompressed)
        };
        if computed != *chunk_id {
            // The staged file is the evidence, but it is also corrupt: leaving
            // it behind in the temp dir would let a later run stage over a
            // half-written name. The caller removes it on the success path only.
            let _ = tokio::fs::remove_file(path).await;
            anyhow::bail!(
                "Chunk integrity check failed for staged chunk {}: expected {}, computed {} — refusing to store",
                chunk_id,
                chunk_id,
                computed
            );
        }

        let chunk_key = format!("chunks/{}", chunk_id.to_hex());
        if takewhale_compression::process_key().is_some() {
            // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- repo-internal staged chunk path, hash-verified
            let data = tokio::fs::read(path).await.map_err(|e| {
                anyhow::anyhow!("Failed to read staged chunk {}: {}", path.display(), e)
            })?;
            // See `put_compressed_chunk`: bytes staged from a remote may
            // already carry an envelope, and a second one is unreadable.
            let sealed = seal_from_wire(self.smart_compressor.as_deref(), &data)?;
            return self
                .storage
                .put(&chunk_key, &sealed)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to store chunk {}: {}", chunk_id, e));
        }
        self.storage
            .put_file(&chunk_key, path)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to store chunk {}: {}", chunk_id, e))
    }

    /// Store chunk manifest
    pub async fn put_manifest(
        &self,
        oid: &Oid,
        manifest: &crate::chunking::ChunkManifest,
    ) -> anyhow::Result<()> {
        let manifest_key = format!("manifests/{}", oid.to_hex());
        let manifest_data = manifest
            .to_bytes()
            .map_err(|e| anyhow::anyhow!("Failed to serialize manifest: {}", e))?;
        self.storage
            .put(
                &manifest_key,
                &seal_manifest(self.smart_compressor.as_deref(), &manifest_data)?,
            )
            .await
            .map_err(|e| anyhow::anyhow!("Failed to store manifest {}: {}", oid, e))
    }

    /// Register a chunk-delta edge that is about to be written to storage by
    /// something OTHER than this ODB's own delta path.
    ///
    /// The under-lock cycle/depth re-check reads the in-memory `DeltaGraph`
    /// rather than storage, and that is only sound while
    /// **in-memory edges ⊇ on-disk edges**. Every writer of a
    /// `chunk-deltas/<id>.meta` sidecar must therefore register here *before*
    /// the sidecar reaches disk, or the graph will report a node as terminal
    /// when disk says it is a delta — which **undercounts chain depth** and
    /// lets a chain slip past `MAX_DELTA_DEPTH`.
    ///
    /// That is not hypothetical: `upload_chunk_delta` (the push-receive
    /// handler) writes the sidecar directly, and a server process runs it
    /// alongside this ODB's own delta writes. Campaign 20260805-repro-a9
    /// caught the result — `A11-delta-chain-depth maxDepth=11 (limit=10)`,
    /// with `fsck`, push and clone all failing on the resulting repository.
    ///
    /// The instance lock guarantees one *process* per repo; it does not
    /// guarantee one *writer* inside it. Registering here restores that.
    pub async fn register_external_delta_edge(&self, chunk_id: Oid, base_id: Oid) {
        self.delta_written_pairs
            .lock()
            .await
            .register_edge(chunk_id, base_id);
    }

    /// Check if a chunk exists (including delta-encoded chunks and chunks
    /// that only live inside a pack file — see `ensure_pack_membership_loaded`).
    pub async fn chunk_exists(&self, chunk_id: &Oid) -> anyhow::Result<bool> {
        let chunk_key = format!("chunks/{}", chunk_id.to_hex());
        if self.storage.exists(&chunk_key).await? {
            return Ok(true);
        }
        // Also check for delta-encoded chunk
        let delta_key = format!("chunk-deltas/{}.meta", chunk_id.to_hex());
        if self.storage.exists(&delta_key).await? {
            return Ok(true);
        }
        // Packs are immutable once written and the loose copy is deleted on
        // `repack(remove_loose=true)`, so a miss above doesn't mean "new" —
        // it may already be packed.
        self.ensure_pack_membership_loaded().await?;
        let guard = self.pack_membership.read().await;
        Ok(guard.as_ref().is_some_and(|set| set.contains(chunk_id)))
    }

    /// Lazily build the in-memory `Oid -> pack location` map from every pack's
    /// index (ranged reads of the index region only). Built once under the
    /// write lock; reset to `None` by `repack()` and refreshed incrementally
    /// on a lookup miss.
    ///
    /// `pub(super)`: also used by `odb::core`'s `exists()` and
    /// `resolve_abbreviated_oid()` for pack-membership union semantics.
    pub(super) async fn ensure_pack_membership_loaded(&self) -> anyhow::Result<()> {
        {
            let guard = self.pack_membership.read().await;
            if guard.is_some() {
                return Ok(());
            }
        }
        let mut guard = self.pack_membership.write().await;
        if guard.is_some() {
            // Another task raced us and already loaded it.
            return Ok(());
        }
        let mut locator = crate::odb::PackLocator::default();
        self.index_new_packs(&mut locator).await?;
        *guard = Some(locator);
        Ok(())
    }

    /// Check whether a chunk-delta is present locally for the given chunk id.
    ///
    /// Used by the clone/fetch path to skip re-downloading delta payloads we
    /// already have. Looks at the `.meta` sidecar (presence of meta implies
    /// delta storage; the payload file is written first, so meta is the
    /// authoritative marker).
    pub async fn chunk_delta_exists(&self, chunk_id: &Oid) -> anyhow::Result<bool> {
        let meta_key = format!("chunk-deltas/{}.meta", chunk_id.to_hex());
        self.storage.exists(&meta_key).await
    }

    /// Persist a chunk-delta received from the wire.
    ///
    /// `compressed_delta_bytes` is the raw payload as the server sent it
    /// (already compressed by the server's storage path). `base_id` is the
    /// chunk this delta is encoded against. Caller is responsible for
    /// ensuring the base chunk is locally present before this delta is
    /// stored — otherwise reads will fail until the base arrives.
    ///
    /// Refuses self-loops and writes that would create a cycle in the local
    /// chunk-delta chain. Also refuses a delta whose base is not readable yet
    /// or that does not rebuild `chunk_id`; the caller may set the first kind
    /// aside and write it once the base is there.
    ///
    /// Stores the payload at `chunk-deltas/<chunk_id>` and the metadata
    /// (`base:<hex>`) at `chunk-deltas/<chunk_id>.meta`. Tolerates concurrent
    /// writers: if a put races and the key already exists, treats as dedup.
    pub async fn write_chunk_delta(
        &self,
        chunk_id: &Oid,
        base_id: &Oid,
        compressed_delta_bytes: &[u8],
    ) -> anyhow::Result<()> {
        // Unlike the add-side writers, this path takes its base entirely on
        // trust from a remote, so it must not re-target — a delta payload is
        // bound to the exact base it was encoded against. Refusing with an
        // error is correct here: pull.rs sets such a delta aside and retries it
        // once the base has arrived.
        //
        // SEC-5: the payload comes from a remote, so rebuild the chunk from it
        // and check the id BEFORE anything is stored. A bad delta that went
        // live made fsck red and blocked "restored" health checks, and was
        // served on to other clients. A base that is not readable yet cannot
        // be verified against; refuse (the caller may retry after the base lands).
        // `context`, not a formatted string: the caller tells a local I/O
        // failure from a missing base by the error type in the chain.
        let base = self.get_chunk(base_id).await.map_err(|e| {
            e.context(format!(
                "cannot verify chunk delta {chunk_id}: base {base_id} unreadable"
            ))
        })?;
        self.write_chunk_delta_over_base(chunk_id, base_id, compressed_delta_bytes, base)
            .await
    }

    /// [`Self::write_chunk_delta`] for a caller that already holds the base's
    /// bytes. The server needs this for a base stored in a cloud pack: the pack
    /// index lives in the server, not here, so `get_chunk` cannot find it.
    /// `base` must be the decompressed bytes of `base_id`.
    pub async fn write_chunk_delta_over_base(
        &self,
        chunk_id: &Oid,
        base_id: &Oid,
        compressed_delta_bytes: &[u8],
        base: Vec<u8>,
    ) -> anyhow::Result<()> {
        let smart = self.smart_compressor.clone();
        let compressor = self.compressor.clone();
        let payload = compressed_delta_bytes.to_vec();
        let rebuilt = run_cpu(base.len(), move || {
            apply_stored_delta(
                &smart,
                &compressor,
                &base,
                &payload,
                crate::delta::PREALLOC_LIMIT,
            )
            .map(|d| Oid::hash(&d))
        })
        .await??;
        if rebuilt != *chunk_id {
            anyhow::bail!(
                "refusing chunk delta: it rebuilds chunk {rebuilt}, not {chunk_id} (base {base_id})"
            );
        }
        // Through `commit_delta_pair`, like every other chunk-delta writer.
        //
        // This used to call `resolve_delta_base` against storage and then write,
        // which broke the graph's stated invariant -- in-memory edges must be a
        // SUPERSET of on-disk ones -- in two ways: the check was not atomic with
        // the write, and the resulting edge was never registered at all. A pull
        // running alongside anything else that writes deltas would leave the
        // in-memory guard believing a node was terminal when disk said it was a
        // delta, which undercounts depth. That is the same shape as the defect
        // fixed in `0fb6f6c`, where an undercounted chain reached 15 against a
        // cap of 10 and left the repository unpushable.
        //
        // `commit_delta_pair` keeps the semantics this path needs: it refuses
        // unless the base re-decides to exactly `base_id`, never re-targets --
        // which matters here because the delta bytes are already encoded
        // against `base_id` and a different base would be invalid.
        if chunk_id == base_id
            || !commit_delta_pair(
                &*self.storage,
                &self.delta_written_pairs,
                *chunk_id,
                *base_id,
            )
            .await
        {
            anyhow::bail!(
                "refusing chunk delta: chunk {} base {} would create a cycle or exceed max chain depth {}",
                chunk_id,
                base_id,
                MAX_DELTA_DEPTH
            );
        }

        // Payload FIRST, `.meta` LAST: every existence probe reads only
        // `.meta`, so it must never land before its payload (see the
        // add-side writers).
        let delta_key = format!("chunk-deltas/{}", chunk_id.to_hex());
        // No "already exists" tolerance: a payload with no `.meta` is what a
        // killed write leaves, and it may be encoded against another base.
        if let Err(e) = self.storage.put(&delta_key, compressed_delta_bytes).await {
            // Drop the registration, or the guard refuses a legitimate delta
            // for this chunk later in the same process.
            rollback_delta_pair(&self.delta_written_pairs, *chunk_id, *base_id).await;
            return Err(e.context("Failed to store chunk delta"));
        }
        let meta_key = format!("chunk-deltas/{}.meta", chunk_id.to_hex());
        let meta_data = format!("base:{}", base_id.to_hex());
        if let Err(e) = self.storage.put(&meta_key, meta_data.as_bytes()).await
            && !self.storage.exists(&meta_key).await.unwrap_or(false)
        {
            rollback_delta_pair(&self.delta_written_pairs, *chunk_id, *base_id).await;
            return Err(anyhow::anyhow!("Failed to store chunk delta meta: {}", e));
        }

        Ok(())
    }

    /// Read a locally stored chunk-delta as raw compressed bytes + its base OID,
    /// without rematerializing the full chunk.
    ///
    /// Used by the push path to ship deltas over the wire (via
    /// `PUT /chunk-deltas/:id`) instead of paying the rematerialize-and-upload
    /// cost through `get_compressed_chunk` → `/chunks/:id`, which was the
    /// regression that made cloned repos report near-zero compression savings.
    ///
    /// Returns `Ok(None)` when the chunk is not stored as a delta locally.
    /// Returns `Err` only when the `.meta` sidecar is present but malformed
    /// or the payload file cannot be read — both are corruption signals that
    /// the caller should surface rather than paper over.
    pub async fn get_local_chunk_delta_raw(
        &self,
        chunk_id: &Oid,
    ) -> anyhow::Result<Option<(Oid, Vec<u8>)>> {
        let meta_key = format!("chunk-deltas/{}.meta", chunk_id.to_hex());
        let meta_bytes = match self.storage.get(&meta_key).await {
            Ok(b) => b,
            Err(_) => return Ok(None),
        };
        let meta_str = std::str::from_utf8(&meta_bytes).map_err(|e| {
            anyhow::anyhow!("chunk-delta meta for {} is not valid utf8: {}", chunk_id, e)
        })?;
        let base_hex = meta_str.trim().strip_prefix("base:").ok_or_else(|| {
            anyhow::anyhow!("chunk-delta meta for {} missing 'base:' prefix", chunk_id)
        })?;
        let base_id = Oid::from_hex(base_hex).map_err(|e| {
            anyhow::anyhow!(
                "chunk-delta meta for {} has invalid base hex: {}",
                chunk_id,
                e
            )
        })?;

        let delta_key = format!("chunk-deltas/{}", chunk_id.to_hex());
        let delta_bytes = self.storage.get(&delta_key).await.map_err(|e| {
            anyhow::anyhow!(
                "chunk-delta meta present but payload missing for {}: {}",
                chunk_id,
                e
            )
        })?;
        Ok(Some((base_id, delta_bytes)))
    }
}

/// Compute the sibling `.mgtmp` temp path used by `read_to_file` for an
/// atomic write. Appends to the *full* file name rather than using
/// `Path::with_extension`, which replaces the extension and would collide
/// differently-named files sharing a stem (e.g. `a.psd` and `a.txt` would
/// both become `a.mgtmp`). Same directory as `path`, so the eventual
/// rename is a same-filesystem, atomic operation.
fn atomic_tmp_path(path: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    let file_name = path.file_name().ok_or_else(|| {
        anyhow::anyhow!("read_to_file: path has no file name: {}", path.display())
    })?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".mgtmp");
    Ok(path.with_file_name(tmp_name))
}

/// Rename `tmp_path` into place at `path`. Tolerates a transient
/// Windows rename failure (e.g. destination locked by an AV scan or a
/// concurrent reader) with one remove-destination-and-retry, mirroring the
/// spirit of `LocalBackend`'s CAS rename retry. On any final failure,
/// best-effort removes `tmp_path` before returning the error — a failed
/// `read_to_file` never leaves the tmp file behind.
async fn finalize_atomic_write(
    tmp_path: &std::path::Path,
    path: &std::path::Path,
) -> anyhow::Result<()> {
    if let Err(first_err) = tokio::fs::rename(tmp_path, path).await {
        let _ = tokio::fs::remove_file(path).await;
        if let Err(retry_err) = tokio::fs::rename(tmp_path, path).await {
            let _ = tokio::fs::remove_file(tmp_path).await;
            // Keep the OS error in the chain (not just its text), so the CLI
            // can say "in use" or "denied" in plain words (R-12).
            return Err(anyhow::Error::new(retry_err).context(format!(
                "Failed to rename {} to {} (first attempt: {first_err}; retried)",
                tmp_path.display(),
                path.display(),
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod read_to_file_atomicity_tests {
    use super::*;
    use crate::chunking::ChunkStrategy;
    use std::sync::Arc as StdArc;
    use takewhale_storage::mock::MockBackend;

    /// F1: a chunked `read_to_file` that fails partway (missing chunk) must
    /// leave no partial content at the final path and no stray `.mgtmp`
    /// sibling — the write goes to a tmp file first and is only renamed
    /// into place after every chunk is verified.
    #[tokio::test]
    async fn read_to_file_error_leaves_no_partial_final() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
            false,
            0,
        );

        // 2MB of varied content so it chunks into several pieces.
        let data: Vec<u8> = (0..2 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let oid = odb
            .write_chunked(ObjectType::Blob, &data, "big.bin")
            .await
            .expect("write_chunked should succeed");

        // Confirm this actually went through the chunked path.
        let manifest_key = format!("manifests/{}", oid.to_hex());
        assert!(
            storage.exists(&manifest_key).await.unwrap(),
            "test setup expected a chunked object"
        );

        // Delete one chunk so reconstruction fails partway through.
        let manifest_data = storage.get(&manifest_key).await.unwrap();
        let manifest: crate::chunking::ChunkManifest =
            crate::chunking::ChunkManifest::from_bytes(&manifest_data).unwrap();
        let victim_chunk = &manifest.chunks[manifest.chunks.len() / 2];
        storage
            .delete(&format!("chunks/{}", victim_chunk.id.to_hex()))
            .await
            .unwrap();

        let tmp_dir = tempfile::TempDir::new().unwrap();
        let dest = tmp_dir.path().join("existing.bin");
        std::fs::write(&dest, b"OLD CONTENT").unwrap();

        let result = odb.read_to_file(&oid, &dest).await;
        assert!(result.is_err(), "read_to_file must fail: chunk missing");

        // Pre-existing content at the final path must be untouched.
        let on_disk = std::fs::read(&dest).unwrap();
        assert_eq!(
            on_disk, b"OLD CONTENT",
            "final path must retain its old content after a failed read_to_file"
        );

        // No stray .mgtmp sibling.
        for entry in std::fs::read_dir(tmp_dir.path()).unwrap() {
            let path = entry.unwrap().path();
            assert!(
                !path.to_string_lossy().ends_with(".mgtmp"),
                "stray tmp file left behind: {}",
                path.display()
            );
        }
    }

    /// B2: a manifest whose entries are individually valid but swapped passes
    /// every per-chunk and total-size check; only the whole-object hash
    /// catches it. Also covers the unmodified happy path.
    #[tokio::test]
    async fn read_to_file_rejects_swapped_manifest_entries() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
            false,
            0,
        );

        let data: Vec<u8> = (0..2 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let oid = odb
            .write_chunked(ObjectType::Blob, &data, "big.bin")
            .await
            .expect("write_chunked should succeed");

        let tmp_dir = tempfile::TempDir::new().unwrap();
        let dest = tmp_dir.path().join("out.bin");

        // Happy path first.
        let n = odb.read_to_file(&oid, &dest).await.unwrap();
        assert_eq!(n, data.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        std::fs::remove_file(&dest).unwrap();

        // Swap two chunk entries with distinct ids (same size, so totals match).
        let manifest_key = format!("manifests/{}", oid.to_hex());
        let manifest_data = storage.get(&manifest_key).await.unwrap();
        let mut manifest = crate::chunking::ChunkManifest::from_bytes(&manifest_data).unwrap();
        let (i, j) = (0, 1);
        assert_ne!(manifest.chunks[i].id, manifest.chunks[j].id, "fixture");
        assert_eq!(manifest.chunks[i].size, manifest.chunks[j].size, "fixture");
        manifest.chunks.swap(i, j);
        storage
            .put(&manifest_key, &manifest.to_bytes().unwrap())
            .await
            .unwrap();

        let result = odb.read_to_file(&oid, &dest).await;
        let err = result.expect_err("swapped manifest must be rejected");
        assert!(
            err.to_string().contains("Chunk reconstruction failed"),
            "wrong failure reason: {err}"
        );
        assert!(!dest.exists(), "no final file may be created");
        for entry in std::fs::read_dir(tmp_dir.path()).unwrap() {
            let path = entry.unwrap().path();
            assert!(
                !path.to_string_lossy().ends_with(".mgtmp"),
                "stray tmp file left behind: {}",
                path.display()
            );
        }
    }

    /// F1: `read_to_file` for a non-chunked object must atomically replace
    /// an existing destination file's content (exercises Windows
    /// rename-replace via the tmp-file-then-rename path).
    #[tokio::test]
    async fn read_to_file_overwrites_existing_dest() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"brand new content".to_vec();
        let oid = odb.write(ObjectType::Blob, &data).await.unwrap();

        let tmp_dir = tempfile::TempDir::new().unwrap();
        let dest = tmp_dir.path().join("existing.txt");
        std::fs::write(&dest, b"stale content that is longer than the new content").unwrap();

        let bytes_written = odb.read_to_file(&oid, &dest).await.unwrap();
        assert_eq!(bytes_written, data.len() as u64);

        let on_disk = std::fs::read(&dest).unwrap();
        assert_eq!(on_disk, data);

        // No stray .mgtmp sibling after a successful write.
        for entry in std::fs::read_dir(tmp_dir.path()).unwrap() {
            let path = entry.unwrap().path();
            assert!(
                !path.to_string_lossy().ends_with(".mgtmp"),
                "stray tmp file left behind: {}",
                path.display()
            );
        }
    }
}

/// End-to-end guard for the unbounded chunk-delta chain defect.
///
/// The unit tests around `resolve_delta_base` prove the policy; these drive
/// the real `add` write paths, because the defect was not in the policy (there
/// wasn't one) but in every writer independently forgetting depth while
/// remembering cycles.
#[cfg(test)]
mod chunk_delta_depth_tests {
    use super::*;
    use crate::chunking::ChunkStrategy;
    use std::sync::Arc as StdArc;
    use takewhale_storage::mock::MockBackend;

    /// Deepest `chunk-deltas/` chain currently on disk, cycle-safe.
    async fn max_chain_depth(storage: &StdArc<MockBackend>) -> usize {
        let metas = storage.list_objects("chunk-deltas/").await.unwrap();
        let mut worst = 0usize;
        for key in metas.iter().filter(|k| k.ends_with(".meta")) {
            let hex = key
                .trim_start_matches("chunk-deltas/")
                .trim_end_matches(".meta");
            let Ok(start) = Oid::from_hex(hex) else {
                continue;
            };
            let walk = chunk_delta_chain_walk(&**storage, start, None).await;
            assert!(
                !walk.truncated,
                "chain from {start} is unresolvable (cycle or over-cap) — \
                 every chain an add writes must terminate at a full chunk"
            );
            worst = worst.max(walk.depth);
        }
        worst
    }

    /// A run of incrementally-edited similar payloads is exactly the shape
    /// that produced the 624 MiB `psds` repo that could not be pushed: each
    /// new chunk nominates the previous one, which is itself a delta.
    ///
    /// Before the depth guard this grew without bound until `get_chunk`
    /// refused to reconstruct — so with the guard reverted, this test fails.
    #[tokio::test]
    async fn add_of_many_similar_versions_never_exceeds_max_delta_depth() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            10_000_000,
            Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
            true,
            0,
        );

        // 30 versions, each a small edit of the last: >2 chunks apiece so this
        // takes the parallel writer, the path the reported failure came from.
        let mut content: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let mut oids = Vec::new();
        for v in 0..30usize {
            for k in 0..64usize {
                content[v * 997 + k] = ((v * 7 + k) | 0x80) as u8;
            }
            let oid = odb
                .write_chunked_parallel(ObjectType::Blob, &content, "asset.psd")
                .await
                .expect("chunked write must succeed");
            oids.push((oid, content.clone()));
        }

        let delta_count = storage
            .list_objects("chunk-deltas/")
            .await
            .unwrap()
            .iter()
            .filter(|k| k.ends_with(".meta"))
            .count();
        // Guard against a vacuous pass: if no deltas were written at all, the
        // payloads never took the delta path and the depth assertion below
        // would be trivially true. (The first draft of this test sat under
        // MIN_CHUNK_SIZE and silently measured nothing.)
        assert!(
            delta_count > 0,
            "no chunk deltas were written — this test is not exercising the \
             chain-depth path and proves nothing"
        );

        let depth = max_chain_depth(&storage).await;
        assert!(
            depth <= MAX_DELTA_DEPTH as usize,
            "on-disk chunk-delta chain reached depth {depth}, deeper than the \
             {} `get_chunk` will reconstruct — the repository would be \
             unpushable and unclonable (measured {depth} with the guard \
             disabled, so this assertion is load-bearing)",
            MAX_DELTA_DEPTH
        );

        // Depth alone is not enough: every version must still read back
        // byte-identically, or we bounded the chain by losing data.
        for (oid, expected) in &oids {
            let got = odb
                .read(oid)
                .await
                .unwrap_or_else(|e| panic!("version {oid} unreadable after add: {e}"));
            assert_eq!(&got, expected, "version {oid} round-tripped incorrectly");
        }
    }

    /// Same invariant on the sequential writer (`num_chunks <= 2` routes here).
    ///
    /// Unlike the parallel test above, this is a guard rather than a
    /// reproduction: measured with the depth check disabled, this path still
    /// stays shallow, because `try_store_chunk_as_delta` returns as soon as it
    /// stores a delta and so never registers that chunk in the similarity
    /// detector — a later chunk cannot nominate it. That is incidental, not
    /// designed (the detector is seeded from prior manifests elsewhere, at
    /// depth <= 2), so the assertion stays: it pins the invariant against a
    /// future change to registration order.
    #[tokio::test]
    async fn sequential_add_of_similar_small_files_never_exceeds_max_delta_depth() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            10_000_000,
            Some(ChunkStrategy::Fixed {
                size: 2 * 1024 * 1024,
            }),
            true,
            0,
        );

        let mut content: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let mut oids = Vec::new();
        for v in 0..30usize {
            for k in 0..32usize {
                content[v * 101 + k] = ((v * 5 + k) | 0x80) as u8;
            }
            let oid = odb
                .write_chunked(ObjectType::Blob, &content, "small.psd")
                .await
                .expect("chunked write must succeed");
            oids.push((oid, content.clone()));
        }

        let delta_count = storage
            .list_objects("chunk-deltas/")
            .await
            .unwrap()
            .iter()
            .filter(|k| k.ends_with(".meta"))
            .count();
        assert!(
            delta_count > 0,
            "no chunk deltas were written — this test is not exercising the \
                chain-depth path and proves nothing"
        );

        let depth = max_chain_depth(&storage).await;
        assert!(
            depth <= MAX_DELTA_DEPTH as usize,
            "sequential path reached chain depth {depth}, above {}",
            MAX_DELTA_DEPTH
        );
        for (oid, expected) in &oids {
            let got = odb.read(oid).await.expect("version must be readable");
            assert_eq!(&got, expected);
        }
    }

    /// ST-1: a corrupt base chunk must stop reconstruction, not be built on.
    ///
    /// `get_chunk_limited` decompressed the base and applied deltas without
    /// ever checking it against `base_id` — even though chunk ids *are*
    /// content hashes, so the expected digest was right there. Two consumers
    /// then trusted the result: the server streams it to HTTP clients, and
    /// `get_compressed_chunk` re-packs it under the id it was supposed to
    /// have, republishing corruption as authoritative.
    #[tokio::test]
    async fn corrupt_base_chunk_fails_instead_of_reconstructing_garbage() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            10_000_000,
            Some(ChunkStrategy::Fixed {
                size: 2 * 1024 * 1024,
            }),
            true,
            0,
        );

        // Two similar versions so the second is stored as a delta on the first.
        let mut content: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        odb.write_chunked(ObjectType::Blob, &content, "v1.bin")
            .await
            .expect("first write");
        for k in 0..64usize {
            content[1000 + k] = 0xAB;
        }
        let v2 = odb
            .write_chunked(ObjectType::Blob, &content, "v2.bin")
            .await
            .expect("second write");

        // Find a delta and the base it depends on.
        let metas = storage.list_objects("chunk-deltas/").await.unwrap();
        let meta_key = metas
            .iter()
            .find(|k| k.ends_with(".meta"))
            .expect("expected at least one chunk delta");
        let meta = storage.get(meta_key).await.unwrap();
        let meta_txt = String::from_utf8_lossy(&meta);
        let base_hex = meta_txt
            .lines()
            .find_map(|l| l.strip_prefix("base:"))
            .expect("meta should name its base")
            .trim()
            .to_string();

        // Corrupt the base chunk's stored bytes in place.
        let base_key = format!("chunks/{base_hex}");
        let good = storage.get(&base_key).await.expect("base chunk present");
        let mut bad = good.clone();
        let n = bad.len();
        bad[n / 2] ^= 0xFF;
        storage.put(&base_key, &bad).await.unwrap();

        // Read the *delta chunk itself* via `get_chunk`, which is the path
        // `browse.rs` and `get_compressed_chunk` use.
        //
        // Deliberately not `read_chunked`: that verifies every chunk against
        // its manifest id and would catch the corruption on its own, so a
        // test through it passes with or without this guard — it proves the
        // manifest check works, not this one. The exposure is exactly the
        // callers that skip that verification.
        let delta_hex = meta_key
            .trim_start_matches("chunk-deltas/")
            .trim_end_matches(".meta");
        let delta_id = Oid::from_hex(delta_hex).expect("delta id");

        let result = odb.get_chunk(&delta_id).await;
        assert!(
            result.is_err(),
            "get_chunk reconstructed on top of a corrupt base and returned \
                success — those bytes are silently wrong, and \
                get_compressed_chunk would re-pack them under a valid id"
        );

        let _ = v2;
    }
}

/// `compressed_chunk_len` backs the presigned chunk-upload PUT's
/// Content-Length. A wrong answer either 403s a valid upload (undersized) or
/// silently accepts more than intended (oversized) — see the presign_put
/// binding at takewhale-server's transfer.rs.
#[cfg(test)]
mod streamed_put_integrity_tests {
    use super::*;
    use std::sync::Arc as StdArc;
    use takewhale_storage::mock::MockBackend;

    /// Both ways of storing a chunk that arrived from a remote must refuse
    /// bytes that do not hash to the id they are filed under.
    ///
    /// `put_compressed_chunk` decompresses and compares against `chunk_id`
    /// before writing. `put_compressed_chunk_from_file` — the B4 streamed
    /// path, and the DEFAULT one, since `TAKEWHALE_STREAM_CHUNK_TO_DISK`
    /// defaults to 1 — did not, so it wrote whatever was staged.
    ///
    /// The reachable shape is a proxied chunk body that ends early WITHOUT an
    /// error: `Body::from_stream` terminates a chunked response normally when
    /// its stream yields `None`, so a short upstream read reaches the client
    /// as a complete, short body. Its streaming helper returns `Ok(written)`
    /// with no size or hash check — its own doc comment says "the hash check
    /// that would catch it happens later", which was true of the in-memory
    /// sibling and not of this path. A truncated chunk would be stored under
    /// a valid id and only surface later, as corruption, on a different
    /// machine, to someone who did nothing wrong.
    #[tokio::test]
    async fn both_puts_refuse_bytes_that_do_not_match_the_id() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        // An id for one payload, bytes for another. Incompressible-by-detect
        // raw bytes, so `CompressionAlgorithm::detect` reports None and the
        // stored form is the input form — the comparison under test is the
        // hash, not the codec.
        let real = vec![b'x'; 4096];
        let chunk_id = Oid::hash(&real);
        let wrong = vec![b'y'; 4096];
        assert_ne!(Oid::hash(&wrong), chunk_id, "fixture must actually differ");

        let in_memory = odb.put_compressed_chunk(&chunk_id, &wrong).await;
        assert!(
            in_memory.is_err(),
            "in-memory put must reject a chunk whose bytes do not hash to its id"
        );

        let tmp = std::env::temp_dir().join("tw-streamed-put-integrity-test.bin");
        tokio::fs::write(&tmp, &wrong)
            .await
            .expect("stage temp file");
        let streamed = odb.put_compressed_chunk_from_file(&chunk_id, &tmp).await;
        let _ = tokio::fs::remove_file(&tmp).await;
        assert!(
            streamed.is_err(),
            "streamed put must reject the same bytes the in-memory put rejected; \
             it is the default clone-fallback path, so an unverified write here \
             stores corruption under a valid id"
        );
    }
}

#[cfg(test)]
mod compressed_chunk_len_tests {
    use super::*;
    use crate::chunking::ChunkStrategy;
    use std::sync::Arc as StdArc;
    use takewhale_storage::mock::MockBackend;

    /// The compressed length must match what `get_compressed_chunk` actually
    /// returns — not the manifest's uncompressed size. Repeated bytes are
    /// used specifically so zlib compresses them well below the input size;
    /// this test would still pass if `compressed_chunk_len` wrongly returned
    /// the uncompressed length unless the two are asserted distinct first.
    #[tokio::test]
    async fn matches_get_compressed_chunk_for_compressible_data() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data: Vec<u8> = vec![b'a'; 64 * 1024];
        let chunk_id = Oid::hash(&data);
        odb.write_full_chunk(&chunk_id, &data)
            .await
            .expect("write_full_chunk should succeed");

        let actual = odb
            .get_compressed_chunk(&chunk_id)
            .await
            .expect("chunk was just written");

        assert_ne!(
            actual.len(),
            data.len(),
            "test setup invalid: compressible data must compress to a \
             different size, or this test can't distinguish compressed \
             from uncompressed length"
        );

        let len = odb
            .compressed_chunk_len(&chunk_id)
            .await
            .expect("loose chunk must report a length");
        assert_eq!(
            len,
            actual.len() as u64,
            "compressed_chunk_len must equal the actual bytes get_compressed_chunk sends"
        );
    }

    // RED-VERIFY (documented, not executed): if `compressed_chunk_len`
    // returned the manifest/uncompressed size instead of `head`-ing the
    // stored object, this test fails — `len` above would equal
    // `data.len()` (65536), not `actual.len()` (much smaller after zlib).

    /// A chunk with no loose copy at `chunks/<hex>` — because it is
    /// delta-encoded — must yield `None` rather than a guessed length.
    #[tokio::test]
    async fn returns_none_for_delta_encoded_chunk() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            10_000_000,
            Some(ChunkStrategy::Fixed {
                size: 2 * 1024 * 1024,
            }),
            true,
            0,
        );

        // Two similar versions so the second is stored as a delta on the first
        // (mirrors corrupt_base_chunk_fails_instead_of_reconstructing_garbage,
        // which is a proven-reliable delta-producing setup in this file).
        let mut content: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        odb.write_chunked(ObjectType::Blob, &content, "v1.bin")
            .await
            .expect("first write");
        for k in 0..64usize {
            content[1000 + k] = 0xAB;
        }
        odb.write_chunked(ObjectType::Blob, &content, "v2.bin")
            .await
            .expect("second write");

        let metas = storage.list_objects("chunk-deltas/").await.unwrap();
        let meta_key = metas
            .iter()
            .find(|k| k.ends_with(".meta"))
            .expect("expected at least one chunk delta");
        let delta_hex = meta_key
            .trim_start_matches("chunk-deltas/")
            .trim_end_matches(".meta");
        let delta_id = Oid::from_hex(delta_hex).expect("delta id");

        assert_eq!(
            odb.compressed_chunk_len(&delta_id).await,
            None,
            "a delta-encoded chunk has no loose object at chunks/<hex> and \
             must not report a guessed length"
        );
    }

    /// A chunk id that was never written at all is likewise `None`.
    #[tokio::test]
    async fn returns_none_for_absent_chunk() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let absent_id = Oid::hash(b"never written");
        assert_eq!(odb.compressed_chunk_len(&absent_id).await, None);
    }
}

#[cfg(test)]
mod add_memory_tests {
    use super::*;
    use crate::chunking::{ChunkStrategy, ContentChunker};
    use std::sync::Arc as StdArc;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use takewhale_storage::mock::MockBackend;

    /// Chunks that can never be a delta base (H.264 frames, tiny chunks) must not
    /// occupy `base_chunk_cache`; eligible chunks (audio runs here) still must.
    #[test]
    fn chunk_over_the_remote_delta_cap_is_not_a_delta_candidate() {
        let mk = |n: usize| crate::chunking::ContentChunk {
            id: Oid::hash(b"x"),
            data: vec![7u8; n],
            offset: 0,
            size: n,
            chunk_type: crate::chunking::ChunkType::Generic,
            perceptual_hash: None,
            codec_hint: crate::chunking::CodecHint::Unknown,
        };
        let cap = crate::delta::PREALLOC_LIMIT;
        assert!(is_delta_candidate(
            true,
            &mk(cap),
            CompressionObjectType::Mp4
        ));
        assert!(!is_delta_candidate(
            true,
            &mk(cap + 1),
            CompressionObjectType::Mp4
        ));
    }

    /// SEC-5 + #114: a remote refuses a chunk delta whose result is over
    /// `PREALLOC_LIMIT`. The chunker never emits a chunk over `MAX_CHUNK_BYTES`,
    /// so as long as that cap is no larger, every delta it can make is one a
    /// remote accepts.
    #[test]
    fn chunk_cap_never_exceeds_the_remote_delta_cap() {
        const _: () = assert!(crate::chunking::MAX_CHUNK_BYTES <= crate::delta::PREALLOC_LIMIT);
    }

    /// SEC-5 + #114: two near-identical 65 MiB single-chunk versions used to be
    /// one over-cap chunk each, which had to be stored whole. The chunker now
    /// splits it at the cap, so any delta covers a piece within the remote
    /// cap, and both versions still read back exactly.
    #[tokio::test]
    async fn in_memory_over_cap_content_is_split_and_reads_back() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            10_000_000,
            Some(ChunkStrategy::Fixed {
                size: 66 * 1024 * 1024,
            }),
            true,
            0,
        );
        let mut content: Vec<u8> = (0..65 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        assert!(content.len() > crate::delta::PREALLOC_LIMIT);
        let first = odb
            .write_chunked(ObjectType::Blob, &content, "big.bin")
            .await
            .unwrap();
        let first_content = content.clone();
        content[100] ^= 0xFF;
        let second = odb
            .write_chunked(ObjectType::Blob, &content, "big.bin")
            .await
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(odb.read(&first).await.unwrap(), first_content);
        assert_eq!(odb.read(&second).await.unwrap(), content);
    }

    #[tokio::test]
    async fn only_delta_candidates_enter_base_chunk_cache() {
        let (data, _) = crate::chunking::mp4_stream::tests::make_mp4(&[300_000; 3], 3000);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.mp4");
        std::fs::write(&path, &data).unwrap();
        let odb = ObjectDatabase::with_optimizations(
            StdArc::new(MockBackend::new()),
            10_000_000,
            Some(ChunkStrategy::MediaAware),
            true,
            0,
        );
        odb.write_chunked_from_file(&path, "x.mp4", None, None)
            .await
            .unwrap();

        let chunks = ContentChunker::with_seed(ChunkStrategy::MediaAware, 0)
            .chunk(&data, "x.mp4")
            .await
            .unwrap();
        let (mut cached, mut skipped) = (0, 0);
        for c in &chunks {
            let want = is_delta_candidate(true, c, CompressionObjectType::Mp4);
            let got = odb.base_chunk_cache.get(&c.id).await.is_some();
            assert_eq!(got, want, "chunk at {} ({:?})", c.offset, c.codec_hint);
            if want { cached += 1 } else { skipped += 1 }
        }
        assert!(cached > 0 && skipped >= 3, "fixture must have both kinds");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn inflight_budget_bounds_concurrent_bytes() {
        let budget = InflightBudget::new(1 << 20);
        let live = StdArc::new(AtomicUsize::new(0));
        let peak = StdArc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..32 {
            let (b, live, peak) = (budget.clone(), live.clone(), peak.clone());
            tasks.push(tokio::spawn(async move {
                let permit = b.acquire(300_000, || false).await.unwrap();
                let now = live.fetch_add(300_000, AtomicOrdering::SeqCst) + 300_000;
                peak.fetch_max(now, AtomicOrdering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                live.fetch_sub(300_000, AtomicOrdering::SeqCst);
                drop(permit);
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        let peak = peak.load(AtomicOrdering::SeqCst);
        assert!(peak <= 1 << 20, "peak {peak} exceeded the 1 MiB budget");
        assert!(peak >= 600_000, "tasks must actually overlap, peak {peak}");
    }

    #[tokio::test]
    async fn chunk_larger_than_budget_is_clamped_not_deadlocked() {
        let budget = InflightBudget::new(256 * 1024);
        let got = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            budget.acquire(10 << 20, || false),
        )
        .await;
        assert!(got.expect("must not wait forever").is_ok());
    }

    /// Wiring: the real pipeline takes budget for every chunk and never holds
    /// more than the budget (chunks here are ~1 MiB against a 512 KiB budget,
    /// so each one runs alone).
    #[tokio::test]
    async fn write_chunked_from_file_respects_inflight_budget() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let data: Vec<u8> = (0..6 * 1024 * 1024)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.bin");
        std::fs::write(&path, &data).unwrap();
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let budget = InflightBudget::new(512 * 1024);
        let oid = odb
            .write_chunked_from_file_budgeted(
                &path,
                "r.bin",
                None,
                None,
                budget.clone(),
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(oid, Oid::hash(&data));
        let peak = budget.peak.load(AtomicOrdering::SeqCst);
        assert!(peak > 0, "pipeline never took budget");
        assert!(peak <= 512 * 1024, "peak {peak} exceeded the budget");
        assert_eq!(
            budget.in_flight.load(AtomicOrdering::SeqCst),
            0,
            "permits leaked"
        );
    }
}

#[cfg(test)]
mod tensor_xp_tests {
    use super::*;
    use crate::chunking::safetensors_stream::tests::make_safetensors;
    use std::sync::Arc as StdArc;
    use takewhale_storage::mock::MockBackend;

    /// ~3 MiB of F32 "weights".
    fn base_weights() -> Vec<u8> {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut out = Vec::with_capacity(3 << 20);
        for _ in 0..(3usize << 20) / 4 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let f = ((x >> 40) as f32 / 16_777_216.0) - 0.5;
            out.extend_from_slice(&f.to_le_bytes());
        }
        out
    }

    /// Small training step: flip the low mantissa byte of ~2% of the floats.
    fn perturb(w: &mut [u8], step: usize) {
        for i in (step % 50..w.len() / 4).step_by(50) {
            w[i * 4] ^= 0x5a;
        }
    }

    async fn xp_delta_count(odb: &ObjectDatabase, storage: &StdArc<MockBackend>) -> usize {
        delta_magic_count(odb, storage, b"XP").await
    }

    async fn delta_magic_count(
        odb: &ObjectDatabase,
        storage: &StdArc<MockBackend>,
        magic: &[u8],
    ) -> usize {
        let mut n = 0;
        for key in storage.list_objects("chunk-deltas/").await.unwrap() {
            if key.ends_with(".meta") {
                continue;
            }
            let raw = storage.get(&key).await.unwrap();
            let bytes = match &odb.smart_compressor {
                Some(s) => decompress_typed_blocking(s.clone(), raw).await.unwrap(),
                None => decompress_blocking(odb.compressor.clone(), raw)
                    .await
                    .unwrap(),
            };
            if bytes.starts_with(magic) {
                n += 1;
            }
        }
        n
    }

    /// Writes `versions` successive perturbations; returns (oid, bytes) per
    /// version. `pair` = pass the previous manifest's positional base with the knob on.
    async fn write_versions(
        odb: &ObjectDatabase,
        versions: usize,
        pair: bool,
    ) -> Vec<(Oid, Vec<u8>)> {
        let mut w = base_weights();
        let ws: Vec<Vec<u8>> = (0..versions)
            .map(|v| {
                perturb(&mut w, v);
                w.clone()
            })
            .collect();
        write_weight_versions(odb, &ws, pair).await
    }

    /// Full-entropy bytes (a float-aligned length), so XP and ZD both fail on it.
    fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    /// One safetensors file per weight buffer, each paired with the previous one.
    async fn write_weight_versions(
        odb: &ObjectDatabase,
        ws: &[Vec<u8>],
        pair: bool,
    ) -> Vec<(Oid, Vec<u8>)> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.safetensors");
        let mut out: Vec<(Oid, Vec<u8>)> = Vec::new();
        for (v, w) in ws.iter().enumerate() {
            let file = make_safetensors(&[("w", "F32", w)], v % 3 * 40);
            std::fs::write(&path, &file).unwrap();
            let positional = match (pair, out.last()) {
                (true, Some((prev, _))) => {
                    let m = odb.get_chunk_manifest(prev).await.unwrap().unwrap();
                    odb.positional_base_from_manifest(&m).await
                }
                _ => None,
            };
            let oid = odb
                .write_chunked_from_file_budgeted(
                    &path,
                    "m.safetensors",
                    None,
                    None,
                    InflightBudget::from_env(),
                    positional,
                    pair,
                )
                .await
                .unwrap();
            out.push((oid, file));
        }
        out
    }

    fn new_odb() -> (ObjectDatabase, StdArc<MockBackend>) {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            100_000_000,
            Some(ChunkStrategy::MediaAware),
            true,
            0,
        );
        (odb, storage)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn xp_deltas_round_trip_and_respect_depth_cap() {
        let (odb, storage) = new_odb();
        let versions = write_versions(&odb, 12, true).await;

        assert!(
            xp_delta_count(&odb, &storage).await >= 3,
            "positional pairing wrote no XP deltas"
        );
        for key in storage.list_objects("chunk-deltas/").await.unwrap() {
            if let Some(hex) = key.strip_suffix(".meta") {
                let id = Oid::from_hex(hex.trim_start_matches("chunk-deltas/")).unwrap();
                let depth = odb.chunk_delta_depth(&id).await;
                assert!(depth <= MAX_DELTA_DEPTH as usize, "depth {depth} for {id}");
            }
        }
        let out_dir = tempfile::tempdir().unwrap();
        for (i, (oid, expected)) in versions.iter().enumerate() {
            let dest = out_dir.path().join(format!("v{i}.safetensors"));
            odb.read_to_file(oid, &dest).await.unwrap();
            assert_eq!(&std::fs::read(&dest).unwrap(), expected, "version {i}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn knob_off_writes_no_xp_deltas() {
        let (odb, storage) = new_odb();
        let versions = write_versions(&odb, 3, false).await;
        assert_eq!(xp_delta_count(&odb, &storage).await, 0);
        let dest = tempfile::tempdir().unwrap().keep().join("o.safetensors");
        odb.read_to_file(&versions[2].0, &dest).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), versions[2].1);
    }

    /// A base rebuilt from a corrupt chain (decodes fine, wrong bytes) must
    /// not become a delta base: the add stores the new chunk full instead.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn corrupt_chain_base_is_not_used_for_delta() {
        let (odb, storage) = new_odb();
        let versions = write_versions(&odb, 2, true).await;

        // Rewrite every v2 delta as a valid delta to the wrong bytes.
        let v2 = odb
            .get_chunk_manifest(&versions[1].0)
            .await
            .unwrap()
            .unwrap();
        let mut corrupted = std::collections::HashSet::new();
        for c in &v2.chunks {
            let Some((base, _)) = odb.get_local_chunk_delta_raw(&c.id).await.unwrap() else {
                continue;
            };
            let base_data = odb.get_chunk(&base).await.unwrap();
            let mut wrong = base_data.clone();
            let n = wrong.len();
            wrong[n / 2] ^= 0xff;
            let bytes = DeltaEncoder::encode(&base_data, &wrong).to_bytes();
            let payload = match &odb.smart_compressor {
                Some(s) => s
                    .compress_typed(&bytes, CompressionObjectType::Unknown)
                    .unwrap(),
                None => odb.compressor.compress(&bytes).unwrap(),
            };
            storage
                .put(&format!("chunk-deltas/{}", c.id.to_hex()), &payload)
                .await
                .unwrap();
            corrupted.insert(c.id);
        }
        assert!(!corrupted.is_empty(), "fixture: v2 stored no deltas");

        // Fresh ODB: an empty base cache forces the chain rebuild.
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            100_000_000,
            Some(ChunkStrategy::MediaAware),
            true,
            0,
        );
        let mut w = base_weights();
        for step in 0..3 {
            perturb(&mut w, step);
        }
        let v3 = write_weight_versions_from(&odb, versions[1].0, &w).await;
        let m = odb.get_chunk_manifest(&v3.0).await.unwrap().unwrap();
        for c in &m.chunks {
            if let Some((base, _)) = odb.get_local_chunk_delta_raw(&c.id).await.unwrap() {
                assert!(
                    !corrupted.contains(&base),
                    "delta against corrupt base {base}"
                );
            }
        }
        assert_byte_exact(&odb, &[v3]).await;
    }

    /// One more version of `m.safetensors`, positionally paired with `prev`.
    async fn write_weight_versions_from(
        odb: &ObjectDatabase,
        prev: Oid,
        w: &[u8],
    ) -> (Oid, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.safetensors");
        let file = make_safetensors(&[("w", "F32", w)], 2 * 40);
        std::fs::write(&path, &file).unwrap();
        let m = odb.get_chunk_manifest(&prev).await.unwrap().unwrap();
        let positional = odb.positional_base_from_manifest(&m).await;
        let oid = odb
            .write_chunked_from_file_budgeted(
                &path,
                "m.safetensors",
                None,
                None,
                InflightBudget::from_env(),
                positional,
                true,
            )
            .await
            .unwrap();
        (oid, file)
    }

    async fn assert_byte_exact(odb: &ObjectDatabase, versions: &[(Oid, Vec<u8>)]) {
        let out_dir = tempfile::tempdir().unwrap();
        for (i, (oid, expected)) in versions.iter().enumerate() {
            let dest = out_dir.path().join(format!("v{i}.safetensors"));
            odb.read_to_file(oid, &dest).await.unwrap();
            assert_eq!(&std::fs::read(&dest).unwrap(), expected, "version {i}");
        }
    }

    /// Both codecs useless (random data): store full chunks, no delta at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn xp_and_zd_both_fail_stores_full() {
        let (odb, storage) = new_odb();
        let ws = vec![random_bytes(3 << 20, 1), random_bytes(3 << 20, 2)];
        let versions = write_weight_versions(&odb, &ws, true).await;
        assert!(
            storage
                .list_objects("chunk-deltas/")
                .await
                .unwrap()
                .is_empty(),
            "random data must not be stored as a delta"
        );
        assert_byte_exact(&odb, &versions).await;
    }

    /// XP fails (target is the base rotated by one float) but ZD matches: the
    /// worker must fall back to a ZD delta against the same base.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn xp_fails_zd_succeeds_stores_zd() {
        let (odb, storage) = new_odb();
        let base = random_bytes(3 << 20, 7);
        let mut shifted = base[4..].to_vec();
        shifted.extend_from_slice(&base[..4]);
        let versions = write_weight_versions(&odb, &[base, shifted], true).await;
        assert_eq!(xp_delta_count(&odb, &storage).await, 0);
        assert!(
            delta_magic_count(&odb, &storage, b"ZD").await >= 1,
            "ZD fallback never fired"
        );
        assert_byte_exact(&odb, &versions).await;
    }

    /// A changed tensor layout must decline pairing even with the knob on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn layout_change_declines_positional_pairing() {
        let (odb, storage) = new_odb();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.safetensors");
        let w = base_weights();
        std::fs::write(&path, make_safetensors(&[("w", "F32", &w)], 0)).unwrap();
        let v1 = odb
            .write_chunked_from_file_budgeted(
                &path,
                "m.safetensors",
                None,
                None,
                InflightBudget::from_env(),
                None,
                true,
            )
            .await
            .unwrap();
        let m = odb.get_chunk_manifest(&v1).await.unwrap().unwrap();
        let pb = odb.positional_base_from_manifest(&m).await.unwrap();

        let mut w2 = w.clone();
        perturb(&mut w2, 1);
        std::fs::write(&path, make_safetensors(&[("renamed", "F32", &w2)], 0)).unwrap();
        odb.write_chunked_from_file_budgeted(
            &path,
            "m.safetensors",
            None,
            None,
            InflightBudget::from_env(),
            Some(pb),
            true,
        )
        .await
        .unwrap();
        assert_eq!(xp_delta_count(&odb, &storage).await, 0);
    }

    /// Delta reconstruction runs on the blocking pool for chunks at/above the
    /// decompress threshold. Chunks here are >= it, the chain is read through
    /// `read_to_file`, and the integrity gates must still fire from there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn blocking_delta_path_is_byte_exact_and_gates_fire() {
        let (odb, storage) = new_odb();
        let versions = write_versions(&odb, 4, true).await;
        assert!(xp_delta_count(&odb, &storage).await >= 1);
        let m = odb
            .get_chunk_manifest(&versions[3].0)
            .await
            .unwrap()
            .unwrap();
        assert!(
            m.chunks.iter().any(|c| cpu_blocking(c.size)),
            "no chunk reaches the blocking threshold"
        );
        assert_byte_exact(&odb, &versions).await;

        // Corrupt a delta payload: some version must now fail to read.
        let keys = storage.list_objects("chunk-deltas/").await.unwrap();
        let delta_key = keys.iter().find(|k| !k.ends_with(".meta")).unwrap();
        let good = storage.get(delta_key).await.unwrap();
        let mut bad = good.clone();
        let mid = bad.len() / 2;
        for b in &mut bad[mid..mid + 8] {
            *b ^= 0xff;
        }
        storage.put(delta_key, &bad).await.unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let mut failed = false;
        for (i, (oid, _)) in versions.iter().enumerate() {
            failed |= odb
                .read_to_file(oid, &out_dir.path().join(format!("c{i}")))
                .await
                .is_err();
        }
        assert!(failed, "corrupt delta payload was not detected");
        storage.put(delta_key, &good).await.unwrap();
        assert_byte_exact(&odb, &versions).await;

        // Corrupt a depth-1 base: swap in a different valid chunk's bytes.
        let meta_key = keys.iter().find(|k| k.ends_with(".meta")).unwrap();
        let meta = String::from_utf8(storage.get(meta_key).await.unwrap()).unwrap();
        let base_key = format!("chunks/{}", meta.strip_prefix("base:").unwrap().trim());
        let other_key = storage
            .list_objects("chunks/")
            .await
            .unwrap()
            .into_iter()
            .find(|k| *k != base_key)
            .unwrap();
        let good_base = storage.get(&base_key).await.unwrap();
        let other = storage.get(&other_key).await.unwrap();
        storage.put(&base_key, &other).await.unwrap();
        let mut errs = Vec::new();
        for (i, (oid, _)) in versions.iter().enumerate() {
            if let Err(e) = odb
                .read_to_file(oid, &out_dir.path().join(format!("b{i}")))
                .await
            {
                errs.push(format!("{e:#}"));
            }
        }
        assert!(
            errs.iter().any(|e| e.contains("integrity")),
            "corrupt base not caught by integrity check: {errs:?}"
        );
        storage.put(&base_key, &good_base).await.unwrap();
        assert_byte_exact(&odb, &versions).await;
    }

    /// Micro-bench: `read_to_file` of ~64 x 1 MiB depth-1 delta chunks.
    /// `cargo test -p takewhale-versioning --lib delta_read_bench -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore]
    async fn delta_read_bench() {
        let len = 64usize << 20;
        let base = random_bytes(len, 11);
        let mut xp = base.clone();
        for i in (0..len / 4).step_by(50) {
            xp[i * 4] ^= 0x5a;
        }
        let mut zd = base[4..].to_vec();
        zd.extend_from_slice(&base[..4]);
        for (name, target) in [("XP", xp), ("ZD", zd)] {
            let (odb, storage) = new_odb();
            let versions = write_weight_versions(&odb, &[base.clone(), target], true).await;
            let n_delta = storage
                .list_objects("chunk-deltas/")
                .await
                .unwrap()
                .iter()
                .filter(|k| !k.ends_with(".meta"))
                .count();
            let dir = tempfile::tempdir().unwrap();
            let dest = dir.path().join("o");
            let mut ms = Vec::new();
            for _ in 0..5 {
                let t = std::time::Instant::now();
                odb.read_to_file(&versions[1].0, &dest).await.unwrap();
                ms.push(t.elapsed().as_millis());
            }
            assert_eq!(std::fs::read(&dest).unwrap(), versions[1].1);
            ms.sort();
            println!(
                "BENCH {name}: deltas={n_delta} median_ms={} all={ms:?}",
                ms[2]
            );
        }
    }
}

#[cfg(test)]
mod encode_blocking_tests {
    use super::*;

    /// BUG-018: the encode must not run on the runtime thread. On a
    /// current-thread runtime (the CLI's) a ticker task keeps advancing while
    /// the encode runs only if the encode is off that thread.
    #[tokio::test(flavor = "current_thread")]
    async fn delta_encode_does_not_block_the_runtime_thread() {
        let mut x = 0x2545F491u32;
        let mut rnd = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    (x >> 8) as u8
                })
                .collect()
        };
        let base = Arc::new(rnd(1 << 22));
        let mut target = base.to_vec();
        target.extend(rnd(1 << 20));
        let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t = ticks.clone();
        let ticker = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                t.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let start = std::time::Instant::now();
        let (bytes, ratio) = encode_delta_blocking(base.clone(), target.clone(), None, 0.9)
            .await
            .unwrap();
        let elapsed = start.elapsed();
        ticker.abort();
        // Output is the plain encoder's, byte for byte.
        assert_eq!(bytes, DeltaEncoder::encode(&base, &target).to_bytes());
        assert!(ratio < 1.0);
        // Windows timers tick ~15 ms; demand one tick per 40 ms, at least 2.
        let min = ((elapsed.as_millis() / 40) as usize).max(2);
        let got = ticks.load(std::sync::atomic::Ordering::Relaxed);
        assert!(got >= min, "runtime starved: {got} ticks in {elapsed:?}");
    }
}

/// #138: content-addressed writes go through `put_new`; repair keeps `put`.
#[cfg(test)]
mod write_once_tests {
    use super::*;
    use crate::chunking::ChunkStrategy;
    use std::sync::Arc as StdArc;
    use takewhale_storage::mock::MockBackend;

    /// Records the keys that reach `put`. `put_new` goes to the inner backend,
    /// whose own `put` is not seen, so a key shows up here only when a caller
    /// used the overwriting `put`.
    #[derive(Debug, Default)]
    struct PutSpy {
        inner: MockBackend,
        puts: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for PutSpy {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.puts.lock().unwrap().push(key.to_string());
            self.inner.put(key, data).await
        }
        async fn put_new(
            &self,
            key: &str,
            data: &[u8],
        ) -> anyhow::Result<takewhale_storage::PutOutcome> {
            self.inner.put_new(key, data).await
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

    #[tokio::test]
    async fn chunk_and_loose_object_writes_use_put_new() {
        let spy = StdArc::new(PutSpy::default());
        let odb = ObjectDatabase::with_optimizations(
            spy.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
            false,
            0,
        );
        let data: Vec<u8> = (0..2 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        odb.write_chunked(ObjectType::Blob, &data, "big.bin")
            .await
            .unwrap();
        odb.write(ObjectType::Blob, b"a loose object")
            .await
            .unwrap();

        let keys = spy.inner.keys().await;
        assert!(keys.iter().any(|k| k.starts_with("chunks/")), "{keys:?}");
        let puts = spy.puts.lock().unwrap().clone();
        let overwritten: Vec<_> = puts
            .iter()
            .filter(|k| !k.starts_with("manifests/") && !k.starts_with("chunk-deltas/"))
            .collect();
        assert!(
            overwritten.is_empty(),
            "content-addressed keys written with put: {overwritten:?}"
        );
    }

    /// `ObjectDatabase::write` without a smart compressor (`new`,
    /// `without_compression`) has its own store call; the tests above only
    /// reach `write_with_path`, so this one pins the plain path.
    #[tokio::test]
    async fn plain_odb_write_uses_put_new() {
        for compressed in [true, false] {
            let spy = StdArc::new(PutSpy::default());
            let odb = if compressed {
                ObjectDatabase::new(spy.clone(), 100)
            } else {
                ObjectDatabase::without_compression(spy.clone(), 100)
            };
            let oid = odb
                .write(ObjectType::Blob, b"a loose object on the plain path")
                .await
                .unwrap();
            assert!(
                spy.inner.exists(&oid.to_hex()).await.unwrap(),
                "compressed={compressed}: the object was not stored"
            );
            let puts = spy.puts.lock().unwrap().clone();
            assert!(
                puts.is_empty(),
                "compressed={compressed}: content-addressed keys written with put: {puts:?}"
            );
        }
    }

    /// The other write sites: parallel chunking, the file-streaming pipeline
    /// and the smart-compression `write_with_path`.
    #[tokio::test]
    async fn parallel_file_and_path_writes_use_put_new() {
        let data: Vec<u8> = (0..2 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.bin");
        std::fs::write(&path, &data).unwrap();
        let strategy = Some(ChunkStrategy::Fixed { size: 256 * 1024 });

        let mut spies = Vec::new();
        for site in 0..3 {
            let spy = StdArc::new(PutSpy::default());
            let odb = ObjectDatabase::with_optimizations(spy.clone(), 100, strategy, site == 2, 0);
            match site {
                0 => {
                    odb.write_chunked_parallel(ObjectType::Blob, &data, "p.bin")
                        .await
                        .unwrap();
                }
                1 => {
                    odb.write_chunked_from_file_budgeted(
                        &path,
                        "f.bin",
                        None,
                        None,
                        InflightBudget::new(64 * 1024 * 1024),
                        None,
                        false,
                    )
                    .await
                    .unwrap();
                }
                _ => {
                    odb.write_with_path(ObjectType::Blob, &data, "w.bin")
                        .await
                        .unwrap();
                }
            }
            spies.push(spy);
        }
        for (site, spy) in spies.iter().enumerate() {
            let keys = spy.inner.keys().await;
            assert!(!keys.is_empty(), "site {site} stored nothing");
            let puts = spy.puts.lock().unwrap().clone();
            let overwritten: Vec<_> = puts
                .iter()
                .filter(|k| !k.starts_with("manifests/") && !k.starts_with("chunk-deltas/"))
                .collect();
            assert!(
                overwritten.is_empty(),
                "site {site}: content-addressed keys written with put: {overwritten:?}"
            );
        }
    }

    /// fsck repair must replace a corrupt object that is already stored.
    #[tokio::test]
    async fn repair_still_overwrites_existing_object() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage.clone(), 100);
        let data: Vec<u8> = vec![b'r'; 64 * 1024];
        let id = Oid::hash(&data);
        storage
            .put(&format!("chunks/{}", id.to_hex()), b"corrupt")
            .await
            .unwrap();

        odb.write_full_chunk(&id, &data).await.unwrap();

        assert_eq!(odb.get_chunk(&id).await.unwrap(), data);
    }
}

/// #112: the server keeps some chunks in cloud packs that only its own
/// `pack_index` knows about. `ChunkSource` lets it lend that knowledge to the
/// ODB for one read without the ODB learning anything about cloud packs.
#[cfg(test)]
mod chunk_source_tests {
    use super::*;
    use crate::chunking::{ChunkType, CodecHint};
    use crate::odb::ChunkSource;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use takewhale_storage::mock::MockBackend;

    /// A source that answers from a map and counts how often it was asked.
    #[derive(Default)]
    struct MapSource {
        chunks: HashMap<Oid, Vec<u8>>,
        asked: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ChunkSource for MapSource {
        async fn fetch_full_chunk(&self, id: &Oid) -> anyhow::Result<Option<Vec<u8>>> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(self.chunks.get(id).cloned())
        }
    }

    fn odb() -> (ObjectDatabase, Arc<MockBackend>) {
        let storage = Arc::new(MockBackend::new());
        (
            ObjectDatabase::with_smart_compression(storage.clone(), 100),
            storage,
        )
    }

    fn source_with(entries: &[(&Oid, &[u8])]) -> Arc<MapSource> {
        let mut s = MapSource::default();
        for (id, bytes) in entries {
            s.chunks.insert(**id, bytes.to_vec());
        }
        Arc::new(s)
    }

    #[tokio::test]
    async fn get_chunk_with_source_reads_a_chunk_only_the_source_has() {
        let (odb, _) = odb();
        let content = b"a chunk that only lives in a cloud pack".to_vec();
        let id = Oid::hash(&content);
        let src = source_with(&[(&id, &content)]);

        assert!(odb.get_chunk(&id).await.is_err(), "no source: still a miss");
        let got = odb
            .get_chunk_with_source(&id, Some(src.as_ref()))
            .await
            .expect("source has it");
        assert_eq!(got, content);
    }

    #[tokio::test]
    async fn get_chunk_with_source_rebuilds_a_delta_over_a_source_base() {
        let (odb, _) = odb();
        let base: Vec<u8> = (0..4096u32).flat_map(|i| i.to_le_bytes()).collect();
        let mut target = base.clone();
        target[100] ^= 0x5a;
        target[3000] ^= 0xa5;
        let (base_id, target_id) = (Oid::hash(&base), Oid::hash(&target));
        let delta = DeltaEncoder::encode(&base, &target).to_bytes();
        let payload = odb
            .smart_compressor
            .as_ref()
            .expect("smart odb")
            .compress_typed(&delta, CompressionObjectType::Unknown)
            .unwrap();
        odb.write_chunk_delta_over_base(&target_id, &base_id, &payload, base.clone())
            .await
            .expect("delta stored");

        assert!(
            odb.get_chunk(&target_id).await.is_err(),
            "base is not local, so without a source the delta can't be rebuilt"
        );
        let src = source_with(&[(&base_id, &base)]);
        let got = odb
            .get_chunk_with_source(&target_id, Some(src.as_ref()))
            .await
            .expect("rebuilt over the source's base");
        assert_eq!(got, target);
    }

    #[tokio::test]
    async fn get_chunk_with_source_rejects_wrong_bytes_from_the_source() {
        let (odb, _) = odb();
        let id = Oid::hash(b"what the id promises");
        let src = source_with(&[(&id, b"something else entirely")]);
        let err = odb
            .get_chunk_with_source(&id, Some(src.as_ref()))
            .await
            .expect_err("bytes that don't hash to the id must be refused");
        assert!(err.to_string().contains("integrity"), "{err}");
    }

    #[tokio::test]
    async fn get_chunk_prefers_local_copy_over_the_source() {
        let (odb, storage) = odb();
        let content = b"local chunk".to_vec();
        let id = Oid::hash(&content);
        let compressed = odb
            .smart_compressor
            .as_ref()
            .unwrap()
            .compress_typed(&content, CompressionObjectType::Unknown)
            .unwrap();
        storage
            .put(&format!("chunks/{}", id.to_hex()), &compressed)
            .await
            .unwrap();
        let src = source_with(&[(&id, b"never used")]);

        let got = odb
            .get_chunk_with_source(&id, Some(src.as_ref()))
            .await
            .unwrap();
        assert_eq!(got, content);
        assert_eq!(
            src.asked.load(Ordering::SeqCst),
            0,
            "local hit: source not asked"
        );
    }

    #[tokio::test]
    async fn stream_object_to_with_source_reassembles_and_verifies() {
        let (odb, _) = odb();
        let a = b"first half of a large file, ".to_vec();
        let b = b"second half of a large file.".to_vec();
        let whole: Vec<u8> = [a.clone(), b.clone()].concat();
        let oid = Oid::hash(&whole);
        let (ida, idb) = (Oid::hash(&a), Oid::hash(&b));
        let manifest = ChunkManifest {
            chunks: vec![
                ChunkRef {
                    id: ida,
                    offset: 0,
                    size: a.len(),
                    chunk_type: ChunkType::Generic,
                    codec_hint: CodecHint::default(),
                },
                ChunkRef {
                    id: idb,
                    offset: a.len() as u64,
                    size: b.len(),
                    chunk_type: ChunkType::Generic,
                    codec_hint: CodecHint::default(),
                },
            ],
            total_size: whole.len() as u64,
            filename: None,
        };
        odb.put_manifest(&oid, &manifest).await.unwrap();
        let src: Arc<dyn ChunkSource> = source_with(&[(&ida, &a), (&idb, &b)]);

        assert!(
            odb.stream_object_to(&oid, &mut tokio::io::sink())
                .await
                .is_err(),
            "without a source the chunks are missing"
        );
        let mut out = Vec::new();
        let n = odb
            .stream_object_to_with_source(&oid, &mut out, Some(src))
            .await
            .expect("streams through the source");
        assert_eq!(n, whole.len() as u64);
        assert_eq!(out, whole);
    }
}

/// A key under `packs/` whose bytes are not a pack this database can index
/// (as opposed to a storage error reading it). See `index_new_packs`.
#[derive(Debug)]
struct NotAPack(String);

impl std::fmt::Display for NotAPack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAPack {}

/// #115 review: a key under `packs/` that is not a readable pack (a cloud pack
/// of raw entries, known to the server only through its pack index) is
/// examined once, not on every miss. Pack keys are write-once, so a format
/// failure is permanent; each miss used to re-read every such key under the
/// pack-membership write lock.
#[cfg(test)]
mod unreadable_pack_tests {
    use crate::{ObjectDatabase, Oid};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use takewhale_storage::StorageBackend;
    use takewhale_storage::mock::MockBackend;

    #[derive(Debug)]
    struct HeadCounting {
        inner: MockBackend,
        pack_heads: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for HeadCounting {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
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
            if key.starts_with("packs/") {
                self.pack_heads.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.head(key).await
        }
    }

    #[tokio::test]
    async fn an_unreadable_pack_key_is_examined_once() {
        let pack_heads = Arc::new(AtomicUsize::new(0));
        let inner = MockBackend::new();
        for i in 0..4u8 {
            let key = format!("packs/{}", format!("{i:02x}").repeat(32));
            inner.put(&key, &[i; 200]).await.unwrap();
        }
        let storage: Arc<dyn StorageBackend> = Arc::new(HeadCounting {
            inner,
            pack_heads: Arc::clone(&pack_heads),
        });
        let odb = ObjectDatabase::new(storage, 100);
        for i in 0..3u8 {
            assert!(odb.get_chunk(&Oid::hash(&[i])).await.is_err());
        }
        assert_eq!(
            pack_heads.load(Ordering::SeqCst),
            4,
            "each unreadable pack key must be examined once, not on every miss"
        );
    }
}
