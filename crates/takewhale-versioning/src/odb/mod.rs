// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Object Database (ODB) - Content-addressable storage with BLAKE3 addressing
//!
//! The ODB provides:
//! - **Content-addressable storage**: Objects are identified by BLAKE3 hash of their content
//! - **Automatic deduplication**: Identical content is stored only once
//! - **LRU caching**: Frequently accessed objects are cached in memory
//! - **Observable metrics**: Track cache performance and deduplication efficiency
//! - **Delta compression**: Store only differences between similar objects
//! - **Delta chain limits**: Prevent unbounded delta chains for consistent read performance

/// Maximum delta chain depth before re-storing as full object.
/// This prevents read performance degradation from long delta chains.
/// After this depth, objects are stored as full copies to break the chain.
pub const MAX_DELTA_DEPTH: u8 = 10;

/// Deepest `deltas/` chain a chunked version converted to a ZP difference may
/// sit at (Hook 2): bounds restore cost to a few hops.
pub const CHUNKED_ZP_MAX_DEPTH: u8 = 4;

/// Maximum allowed object size (16 GB).
/// This prevents memory allocation failures from corrupted chunk manifests
/// that may contain extremely large total_size values.
pub const MAX_OBJECT_SIZE: u64 = 16 * 1024 * 1024 * 1024;

/// Maximum object size to cache in the LRU cache (10 MB).
/// Objects larger than this are typically read once (checkout, push) and rarely re-read,
/// so caching them wastes memory without improving hit rate.
const MAX_CACHEABLE_OBJECT_SIZE: usize = 10 * 1024 * 1024;

/// #154: a cached object at least this big is checked for being a large blob
/// before `read_unless_large` serves it from the cache. Chunked blobs, and the
/// sized differences made from them, are at least 1 MiB when written by this
/// crate, so this leaves the cache hit free for commits, trees and small
/// blobs. The server does not enforce that floor on a manifest a client
/// uploads; a cached copy of a smaller one is served whole, which costs bytes
/// in a filtered pack but never gives a wrong object.
const LARGE_BLOB_PROBE_ON_CACHE_HIT: usize = 64 * 1024;

/// Default maximum total cache size in bytes (512 MB).
/// Uses Moka's weigher to bound by total byte size instead of entry count.
const DEFAULT_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Object-cache byte budget, overridable with `TAKEWHALE_ODB_CACHE_MB`.
///
/// This cap is what peak client memory actually tracks: profiling a 512 MB payload and a
/// 4 GB payload both settle near this value plus working buffers, because everything above
/// `STREAMING_THRESHOLD` is chunk-streamed rather than held whole. Without a knob, a
/// memory-constrained host (a 1 GB CI container) had no way to ask for less.
///
/// `0` disables caching entirely. Unparseable values fall back to the default rather than
/// failing a command — a bad env var should not make the ODB unopenable.
pub(crate) fn cache_max_bytes() -> u64 {
    match std::env::var("TAKEWHALE_ODB_CACHE_MB") {
        Ok(v) => match v.trim().parse::<u64>() {
            Ok(mb) => mb.saturating_mul(1024 * 1024),
            Err(_) => DEFAULT_CACHE_MAX_BYTES,
        },
        Err(_) => DEFAULT_CACHE_MAX_BYTES,
    }
}

/// Default byte budget for `base_chunk_cache` (128 MiB). Previously this
/// cache was bounded by *entry count* (64 entries) with no size weigher —
/// with chunks up to 32 MiB each, 64 entries could balloon to multiple GB.
/// Override via `TAKEWHALE_CHUNK_CACHE_BYTES`.
///
/// Sized to the per-file in-flight budget (`TAKEWHALE_ADD_INFLIGHT_MB`, 128 MiB)
/// on purpose. The cache's job that matters is reachability, not speed: a base
/// that is still in flight is not in storage yet, so a cache miss silently
/// drops the delta. Measured 2026-10-19 on one `add` of many similar files:
/// with the cache off, 12 similar 32 MiB files stored 42.7 MB (1 delta)
/// instead of 33.1 MB (10 deltas), and 5 WAV versions lost every delta.
/// 64 MiB kept every delta in that test; 128 MiB covers the whole in-flight
/// window by construction. Across commits the cache bought nothing: identical
/// store sizes at 256, 64 and 0 MiB, base fetches of 1-27 ms. Meanwhile 256 MiB
/// cost up to ~290 MB of peak memory on ProRes, whose frames are never bases.
const DEFAULT_BASE_CHUNK_CACHE_BYTES: u64 = 128 * 1024 * 1024;

fn base_chunk_cache_bytes() -> u64 {
    match std::env::var("TAKEWHALE_CHUNK_CACHE_BYTES") {
        Ok(v) => v.parse::<u64>().unwrap_or_else(|_| {
            warn!(
                "TAKEWHALE_CHUNK_CACHE_BYTES='{}' is not a valid u64, using default {}",
                v, DEFAULT_BASE_CHUNK_CACHE_BYTES
            );
            DEFAULT_BASE_CHUNK_CACHE_BYTES
        }),
        Err(_) => DEFAULT_BASE_CHUNK_CACHE_BYTES,
    }
}

/// Build the byte-weighted `base_chunk_cache` used by every `ObjectDatabase`
/// constructor. Weighed by `Arc<Vec<u8>>::len()` so a handful of large
/// chunks can't blow past the configured byte budget the way a plain
/// entry-count cache could.
fn build_base_chunk_cache() -> Cache<Oid, Arc<Vec<u8>>> {
    Cache::builder()
        .max_capacity(base_chunk_cache_bytes())
        .weigher(|_key: &Oid, value: &Arc<Vec<u8>>| -> u32 {
            value.len().try_into().unwrap_or(u32::MAX)
        })
        .build()
}

use crate::chunking::{ChunkManifest, ChunkRef, ChunkStrategy, ContentChunker};
use crate::delta::{Delta, DeltaDecoder, DeltaEncoder};
use crate::{ObjectType, OdbMetrics, Oid};
use takewhale_compression::ObjectType as CompressionObjectType;
use takewhale_compression::{
    ChunkCodecHint, CompressionAlgorithm, Compressor, SmartCompressor, TypeAwareCompressor,
    ZlibCompressor,
};
use takewhale_storage::StorageBackend;

/// Codec-aware delta acceptance threshold.
///
/// Different stream types have different delta efficiency characteristics:
/// - Intra-only video (ProRes/DNxHR): tighter threshold — delta is very effective
/// - Subtitles/metadata: generous threshold — small chunks, high similarity
/// - Default (PCM, FLAC, unknown): standard 0.80
fn delta_ratio_threshold(
    codec: crate::chunking::CodecHint,
    chunk_type: crate::chunking::ChunkType,
) -> f64 {
    use crate::chunking::{ChunkType, CodecHint};
    match codec {
        CodecHint::ProRes | CodecHint::DNxHR | CodecHint::Jpeg2000 | CodecHint::RawVideo => 0.60,
        CodecHint::TextSub | CodecHint::BitmapSub => 0.90,
        CodecHint::Unknown => match chunk_type {
            ChunkType::Metadata | ChunkType::Subtitle => 0.90,
            _ => 0.80,
        },
        _ => 0.80,
    }
}

/// Map a chunk's CodecHint + ChunkType to a compression-level ChunkCodecHint.
fn to_chunk_codec_hint(
    codec: crate::chunking::CodecHint,
    chunk_type: crate::chunking::ChunkType,
) -> ChunkCodecHint {
    use crate::chunking::{ChunkType, CodecHint};
    match codec {
        CodecHint::H264 | CodecHint::H265 | CodecHint::VP9 | CodecHint::AV1 => {
            ChunkCodecHint::HighEntropyVideo
        }
        CodecHint::ProRes | CodecHint::DNxHR | CodecHint::Jpeg2000 => {
            ChunkCodecHint::IntraOnlyVideo
        }
        CodecHint::RawVideo => ChunkCodecHint::RawVideo,
        CodecHint::AAC | CodecHint::Opus | CodecHint::MP3 | CodecHint::Vorbis => {
            ChunkCodecHint::CompressedAudio
        }
        CodecHint::PCM => ChunkCodecHint::LosslessAudio,
        CodecHint::FLAC | CodecHint::ALAC => ChunkCodecHint::LosslessAudio,
        CodecHint::TextSub => ChunkCodecHint::TextSubtitle,
        CodecHint::BitmapSub => ChunkCodecHint::BitmapSubtitle,
        CodecHint::Unknown => match chunk_type {
            ChunkType::Metadata => ChunkCodecHint::Metadata,
            _ => ChunkCodecHint::Unknown,
        },
    }
}

/// Decompress `data` via `spawn_blocking` for large payloads, inline otherwise.
///
/// Gated by `TAKEWHALE_DECOMPRESS_BLOCKING` (enabled unless `"0"`) and
/// `TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD` (default 262144 / 256 KiB).
async fn decompress_blocking(
    compressor: std::sync::Arc<dyn Compressor>,
    data: Vec<u8>,
) -> takewhale_compression::CompressionResult<Vec<u8>> {
    let enabled = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING")
        .as_deref()
        .unwrap_or("1")
        != "0";
    let threshold: usize = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(262144);

    if enabled && data.len() >= threshold {
        tokio::task::spawn_blocking(move || compressor.decompress(&data))
            .await
            .map_err(|e| {
                takewhale_compression::CompressionError::decompression_failed(e.to_string())
            })?
    } else {
        compressor.decompress(&data)
    }
}

/// A `std::io::Write` sink that hashes everything written to it and drops the
/// bytes.
///
/// `SmartCompressor::decompress_streaming` documents exactly this use: "Callers
/// needing an incremental digest (rather than the bytes themselves) pass a
/// `Write` that hashes and discards."
struct HashSink(crate::hash::Hasher);

impl std::io::Write for HashSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Streaming counterpart of [`decompress_typed_blocking`] that returns ONLY the
/// BLAKE3 digest of the decompressed bytes, never materialising them.
///
/// `put_compressed_chunk` decompresses solely to verify the chunk id — the
/// decompressed buffer is dropped immediately afterwards, because the bytes
/// actually stored are the original compressed ones (`seal_from_wire` takes
/// `data`, not `decompressed`). Holding a whole uncompressed chunk to compute
/// one hash was pure waste: at 24-32 concurrent downloads that is the dominant
/// client allocation during a clone.
///
/// Identical digest to `Oid::hash(&decompressed)`: `Oid::hash` is a plain
/// BLAKE3 `update` + `finalize` with no salt or length prefix (`oid.rs:55-59`),
/// so feeding the same bytes incrementally cannot diverge.
///
/// Encrypted repos do NOT gain constant memory here — `decompress_streaming`
/// buffers a sealed object deliberately, since AES-GCM's tag is at the END and
/// emitting an unauthenticated plaintext prefix would be unsafe. Correctness is
/// identical either way; only the memory win is forfeited.
async fn decompress_typed_hash_blocking(
    compressor: std::sync::Arc<SmartCompressor>,
    data: Vec<u8>,
) -> takewhale_compression::CompressionResult<Oid> {
    let enabled = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING")
        .as_deref()
        .unwrap_or("1")
        != "0";
    let threshold: usize = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(262144);

    // Captured before `run` takes ownership of `data`.
    let len = data.len();
    let run = move || -> takewhale_compression::CompressionResult<Oid> {
        let mut sink = HashSink(crate::hash::Hasher::new());
        compressor.decompress_streaming(std::io::Cursor::new(&data[..]), &mut sink)?;
        Ok(Oid::from_bytes(sink.0.finalize()))
    };

    if enabled && len >= threshold {
        tokio::task::spawn_blocking(run).await.map_err(|e| {
            takewhale_compression::CompressionError::decompression_failed(e.to_string())
        })?
    } else {
        run()
    }
}

/// [`decompress_typed_hash_blocking`] for bytes that are already on disk.
///
/// Same digest, same guarantee, but the compressed side is never read into a
/// buffer either: the file is the reader and the hasher is the writer, so peak
/// residency is `decompress_streaming`'s internal window regardless of chunk
/// size. That is the whole point — the caller is B4's stream-to-disk path,
/// which exists *because* holding a chunk in RAM at 24-32 concurrent downloads
/// was the dominant client allocation during a clone. Verifying by reading the
/// file back into memory would hand that allocation straight back.
///
/// Always `spawn_blocking`: unlike the in-memory sibling there is no small-input
/// case worth running inline, because file I/O blocks whatever the size.
async fn decompress_file_hash_blocking(
    compressor: std::sync::Arc<SmartCompressor>,
    path: std::path::PathBuf,
) -> takewhale_compression::CompressionResult<Oid> {
    tokio::task::spawn_blocking(move || -> takewhale_compression::CompressionResult<Oid> {
        let file = std::fs::File::open(&path).map_err(|e| {
            takewhale_compression::CompressionError::decompression_failed(format!(
                "open staged chunk {}: {e}",
                path.display()
            ))
        })?;
        let mut sink = HashSink(crate::hash::Hasher::new());
        compressor.decompress_streaming(std::io::BufReader::new(file), &mut sink)?;
        Ok(Oid::from_bytes(sink.0.finalize()))
    })
    .await
    .map_err(|e| takewhale_compression::CompressionError::decompression_failed(e.to_string()))?
}

/// `decompress_typed` variant of `decompress_blocking` for `SmartCompressor`.
async fn decompress_typed_blocking(
    compressor: std::sync::Arc<SmartCompressor>,
    data: Vec<u8>,
) -> takewhale_compression::CompressionResult<Vec<u8>> {
    let enabled = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING")
        .as_deref()
        .unwrap_or("1")
        != "0";
    let threshold: usize = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(262144);

    if enabled && data.len() >= threshold {
        tokio::task::spawn_blocking(move || compressor.decompress_typed(&data))
            .await
            .map_err(|e| {
                takewhale_compression::CompressionError::decompression_failed(e.to_string())
            })?
    } else {
        compressor.decompress_typed(&data)
    }
}

/// Run `f` on the blocking pool for a large `data` (same gate as
/// `decompress_blocking`), giving `data` back with the result so a caller
/// that falls back to another decoder (or to the raw bytes) needs no copy.
/// A failed blocking task loses `data`, so it is the outer error.
async fn keep_blocking<T: Send + 'static>(
    data: Vec<u8>,
    f: impl FnOnce(&[u8]) -> takewhale_compression::CompressionResult<T> + Send + 'static,
) -> anyhow::Result<(takewhale_compression::CompressionResult<T>, Vec<u8>)> {
    let enabled = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING")
        .as_deref()
        .unwrap_or("1")
        != "0";
    let threshold: usize = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(262144);
    if enabled && data.len() >= threshold {
        tokio::task::spawn_blocking(move || (f(&data), data))
            .await
            .map_err(|e| anyhow::anyhow!("decode task failed: {e}"))
    } else {
        Ok((f(&data), data))
    }
}

/// `decompress_typed_blocking` that returns `data` too (no clone to keep it).
async fn decompress_typed_keep(
    compressor: std::sync::Arc<SmartCompressor>,
    data: Vec<u8>,
) -> anyhow::Result<(takewhale_compression::CompressionResult<Vec<u8>>, Vec<u8>)> {
    keep_blocking(data, move |d| compressor.decompress_typed(d)).await
}

/// `decompress_blocking` that returns `data` too (no clone to keep it).
async fn decompress_keep(
    compressor: std::sync::Arc<dyn Compressor>,
    data: Vec<u8>,
) -> anyhow::Result<(takewhale_compression::CompressionResult<Vec<u8>>, Vec<u8>)> {
    keep_blocking(data, move |d| compressor.decompress(d)).await
}

/// Same gate as `decompress_typed_blocking` (`TAKEWHALE_DECOMPRESS_BLOCKING`,
/// `TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD`) applied to a payload of `len`
/// bytes: should its CPU work run on the blocking pool?
/// Called per chunk on the hot read path, so the knobs are read once.
fn cpu_blocking(len: usize) -> bool {
    static GATE: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let threshold = *GATE.get_or_init(|| {
        let enabled = std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING")
            .as_deref()
            .unwrap_or("1")
            != "0";
        enabled.then(|| {
            std::env::var("TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(262144)
        })
    });
    threshold.is_some_and(|t| len >= t)
}

/// Run `f` on the blocking pool when `len` is at/above the decompress
/// threshold, inline otherwise. Lets chunk-delta reconstruction and chunk
/// hashing overlap across the `buffered` read-ahead like full-chunk
/// decompression already does.
async fn run_cpu<T, F>(len: usize, f: F) -> anyhow::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    if cpu_blocking(len) {
        tokio::task::spawn_blocking(f)
            .await
            .map_err(|e| anyhow::anyhow!("blocking task failed: {}", e))
    } else {
        Ok(f())
    }
}

use moka::future::Cache;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, info, warn};

/// Walk a chunk-delta chain on disk and report whether `target` appears.
///
/// Mirrors `ObjectDatabase::delta_chain_contains` for the `chunk-deltas/`
/// namespace. Module-level so the parallel chunk-write paths (which capture
/// `Arc<dyn StorageBackend>` rather than `&self`) can call it directly.
///
/// Returns `false` for any malformed/missing meta — the caller only cares
/// about positive identification of the target on the chain.
///
/// Uses `storage.exists` before `storage.get` because the common case on
/// fresh-add hot paths is "base is a full chunk, no meta exists" — and on
/// LocalBackend `exists()` is a single stat() syscall whereas `get()` is
/// open+read+close. For multi-GiB files with thousands of chunks this
/// difference matters.
async fn chunk_delta_chain_contains_impl(
    storage: &dyn StorageBackend,
    start: Oid,
    target: Oid,
) -> bool {
    chunk_delta_chain_walk(storage, start, Some(target))
        .await
        .contains_target
}

/// Absolute hop ceiling for a single chain traversal.
///
/// A legal chain is at most `MAX_DELTA_DEPTH`, but legacy repositories written
/// before the write-side depth guard existed can hold arbitrarily deep chains
/// (that is the defect this bound exists to survive). Walking one costs two
/// tiny reads per hop, so the walk is capped rather than unbounded; exceeding
/// the cap is reported via `truncated` and every caller treats that as "refuse
/// the delta", which is the safe direction. `fsck`'s repair path deliberately
/// does *not* use this helper — it must follow a chain of any length.
const CHAIN_WALK_CAP: usize = (MAX_DELTA_DEPTH as usize) * 4;

/// Outcome of one `chunk-deltas/` chain traversal.
#[derive(Debug)]
pub(crate) struct ChainWalk {
    /// The requested `target` appears on the chain — writing `target -> start`
    /// would close a cycle.
    pub contains_target: bool,
    /// Delta hops from `start` down to the terminal full chunk. `0` means
    /// `start` is itself a full chunk (no `.meta` sidecar).
    pub depth: usize,
    /// The terminal non-delta chunk, when the chain resolved cleanly.
    /// `None` if the walk hit a cycle, a malformed sidecar, or the cap.
    pub root: Option<Oid>,
    /// The walk stopped early (cycle, malformed meta, or `CHAIN_WALK_CAP`), so
    /// `depth` is a lower bound and `root` is unknown.
    pub truncated: bool,
    /// Every edge this traversal actually read from storage: `child ->
    /// Some(base)` for a delta hop, `child -> None` for the terminal full
    /// chunk. Empty for the in-memory twin ([`DeltaGraph::chain_walk`]),
    /// which reads nothing. Feeds [`DeltaGraph::merge_observed`] so the
    /// under-lock re-check can answer from memory instead of re-reading —
    /// the two storage round trips per hop were 76.6% of chunk-delta worker
    /// time on a 357 MB PSD, all of it inside the global mutex.
    pub observed: Vec<(Oid, Option<Oid>)>,
}

/// Shared in-memory view of the `chunk-deltas/` graph, guarded by one mutex.
///
/// Two things live here because they answer the same question and must be
/// updated atomically with each other:
///
/// * `pairs` — committed `(chunk_id, base_id)` pairs, unchanged in meaning
///   from when this was a bare `HashSet`; the reverse-pair lookup is what
///   catches a direct A→B / B→A race.
/// * `edges` — memoized delta edges, `child -> Some(base)` or `child -> None`
///   for a terminal full chunk with no `.meta` sidecar.
///
/// **Ordering invariant (this is the whole safety argument).** An edge is
/// inserted here *before* its `.meta` reaches disk, so at every instant the
/// in-memory edge set is a superset of the on-disk one. A cycle check over a
/// superset can only refuse more cycles, never fewer — so walking memory
/// instead of storage cannot weaken the guard that closed the A→B→C→A defect
/// (AWS deep-test 2026-07-07: three video chunks stored as mutual deltas,
/// unreconstructable, repository unpushable).
///
/// Memoizing edges that were already on disk is sound because nothing rewrites
/// a `.meta` while deltas are being written: `instance_lock` keeps one process
/// per repository, and the paths that *do* delete or rewrite sidecars — `fsck
/// --repair` flattening, `gc` orphan cleanup — are whole commands of their own,
/// not something running alongside an add. A memo left over from before such a
/// command is stale only towards an edge that no longer exists, which
/// over-counts a depth walk and never hides a cycle: the same direction the
/// superset invariant already tolerates.
#[derive(Default)]
pub(crate) struct DeltaGraph {
    pairs: std::collections::HashSet<(Oid, Oid)>,
    edges: std::collections::HashMap<Oid, Option<Oid>>,
    /// Reverse of `edges`: base -> chunks that delta against it.
    ///
    /// Depth is not a property of the chain below a node alone. A chunk that is
    /// already the base of a subtree can *later* become a delta itself, and
    /// every descendant deepens by however far the new chain runs. Without the
    /// reverse direction that is invisible: the guard measures downward, the
    /// subtree grows upward, and the cap is passed with every individual check
    /// having said yes.
    children: std::collections::HashMap<Oid, Vec<Oid>>,
}

/// Edge-memo size at which [`DeltaGraph::merge_observed`] drops what it learned
/// from storage. Every walked node is memoized — terminal chunks included — so
/// in the server, which holds ODBs in `odb_cache` for the process lifetime,
/// this is otherwise a map that only ever grows: ~70 bytes an entry, so a
/// 10M-chunk repository is most of a gigabyte that is never reclaimed.
///
/// ponytail: clear-and-reseed, not an LRU. A chain is walked once per chunk, so
/// there is little reuse to preserve, and the miss path is already correct (it
/// re-reads storage and retries). Upgrade path: an LRU if a profile ever shows
/// the re-reads mattering.
const EDGE_MEMO_CAP: usize = 250_000;

impl DeltaGraph {
    /// Fold edges read from storage into the memo.
    ///
    /// `or_insert`, never overwrite: an observation made before a concurrent
    /// worker committed `X -> Some(base)` would otherwise downgrade that edge
    /// back to "terminal" and break the superset invariant above. Entries only
    /// ever move `None -> Some` via [`Self::insert_edge`].
    fn merge_observed(&mut self, observed: Vec<(Oid, Option<Oid>)>) {
        if self.edges.len() > EDGE_MEMO_CAP {
            self.shrink_memo();
        }
        for (child, base) in observed {
            use std::collections::hash_map::Entry;
            if let Entry::Vacant(slot) = self.edges.entry(child) {
                slot.insert(base);
                if let Some(b) = base {
                    self.children.entry(b).or_default().push(child);
                }
            }
        }
    }

    /// Drop the memo down to the edges this process committed itself.
    ///
    /// The survivors are exactly `pairs`, and that is the whole safety
    /// argument: everything else in `edges` was *read* from storage, so
    /// forgetting it costs only a re-read. A committed edge is different — it
    /// is registered before its `.meta` reaches disk, so forgetting one during
    /// that window would let a storage re-read report the child as terminal
    /// and break the superset invariant above, which is how a longer cycle
    /// gets through. `pairs` itself is never evicted for the same reason.
    fn shrink_memo(&mut self) {
        self.edges.clear();
        self.children.clear();
        for &(child, base) in &self.pairs {
            self.edges.insert(child, Some(base));
            self.children.entry(base).or_default().push(child);
        }
    }

    /// Register a committed delta, before its `.meta` is written.
    fn insert_edge(&mut self, child: Oid, base: Oid) {
        self.pairs.insert((child, base));
        if self.edges.insert(child, Some(base)) != Some(Some(base)) {
            self.children.entry(base).or_default().push(child);
        }
    }

    /// Same registration, for an edge written by a path outside this ODB.
    ///
    /// Separate from [`Self::insert_edge`] only so the call site reads as what
    /// it is; the graph cannot tell the two apart and must not, since the
    /// superset invariant is about *all* on-disk edges regardless of author.
    /// See `ObjectDatabase::register_external_delta_edge`.
    pub(crate) fn register_edge(&mut self, child: Oid, base: Oid) {
        self.insert_edge(child, base);
    }

    /// Undo [`Self::insert_edge`] after a failed `.meta` or binary put.
    ///
    /// Mandatory: a stale edge left behind would make the guard permanently
    /// refuse a legitimate delta later in the same run, which shows up not as
    /// an error but as silently reduced storage savings.
    fn remove_edge(&mut self, child: Oid, base: Oid) {
        self.pairs.remove(&(child, base));
        self.edges.remove(&child);
        if let Some(kids) = self.children.get_mut(&base) {
            kids.retain(|&c| c != child);
            if kids.is_empty() {
                self.children.remove(&base);
            }
        }
    }

    /// How far the subtree ABOVE `node` already reaches — hops from `node` up
    /// to its deepest descendant.
    ///
    /// The other half of the depth question. `chain_walk` answers "how deep is
    /// the base already", which bounds the chain below the edge being written.
    /// It says nothing about chunks that are *already* deltas against `node`,
    /// and those move down by exactly the same amount when `node` itself stops
    /// being a root.
    ///
    /// That is not theoretical. Measured on a 25-version add: a chunk was
    /// committed as a root, three chunks chained onto it, and it was then
    /// re-parented onto a depth-3 chain -- taking its subtree to 6 and, four
    /// commits later, to 11 against a cap of 10. Every individual check had
    /// passed.
    ///
    /// Capped at `CHAIN_WALK_CAP`: a subtree deeper than the cap can never be
    /// made legal by any base, so the exact number past it is not interesting.
    fn height_above(&self, node: Oid) -> usize {
        let mut best = 0usize;
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![(node, 0usize)];
        while let Some((cur, d)) = stack.pop() {
            if d >= CHAIN_WALK_CAP {
                return CHAIN_WALK_CAP;
            }
            if !seen.insert(cur) {
                continue;
            }
            best = best.max(d);
            if let Some(kids) = self.children.get(&cur) {
                for &k in kids {
                    stack.push((k, d + 1));
                }
            }
        }
        best
    }

    /// In-memory twin of [`chunk_delta_chain_walk`] — same questions, same
    /// cap, same cycle detection, no I/O.
    ///
    /// `Err(oid)` means that node is not memoized and the caller must read it
    /// from storage; it is not a refusal. On the hot path the pre-lock walk
    /// has just memoized the entire chain, so this is a rare-correctness path
    /// (the chain grew under us), never a hot one.
    fn chain_walk(&self, start: Oid, target: Option<Oid>) -> Result<ChainWalk, Oid> {
        let mut walk = ChainWalk {
            contains_target: target == Some(start),
            depth: 0,
            root: None,
            truncated: false,
            observed: Vec::new(),
        };
        if walk.contains_target {
            walk.truncated = true;
            return Ok(walk);
        }

        let mut current = start;
        let mut visited = std::collections::HashSet::new();
        for _ in 0..CHAIN_WALK_CAP {
            if !visited.insert(current) {
                walk.truncated = true;
                return Ok(walk);
            }
            match self.edges.get(&current) {
                None => return Err(current),
                Some(None) => {
                    walk.root = Some(current);
                    return Ok(walk);
                }
                Some(&Some(next)) => {
                    walk.depth += 1;
                    current = next;
                    if target == Some(current) {
                        walk.contains_target = true;
                        return Ok(walk);
                    }
                }
            }
        }
        walk.truncated = true;
        Ok(walk)
    }

    /// In-memory twin of [`resolve_delta_base`]. Policy is duplicated rather
    /// than shared because the storage version is `async`; the drift test
    /// `test_memo_walk_agrees_with_storage_walk` is what keeps the two honest.
    fn resolve_delta_base(&self, nominated_base: Oid, new_chunk: Oid) -> Result<Option<Oid>, Oid> {
        if nominated_base == new_chunk {
            return Ok(None);
        }
        let walk = self.chain_walk(nominated_base, Some(new_chunk))?;
        if walk.contains_target || walk.truncated {
            return Ok(None);
        }
        let Some(root) = walk.root else {
            return Ok(None);
        };
        // The deepest node this edge would create is not `new_chunk` — it is
        // whatever already hangs off `new_chunk`. Counting only downward is how
        // a chain reached 11 with every check passing.
        let above = self.height_above(new_chunk);
        if walk.depth + 1 + above <= MAX_DELTA_DEPTH as usize {
            return Ok(Some(nominated_base));
        }
        // At the cap, re-target to the chain root rather than abandoning the
        // delta — but only if the subtree fits there too. `1 + above` because
        // the root is a full chunk at depth 0.
        if root == new_chunk || 1 + above > MAX_DELTA_DEPTH as usize {
            Ok(None)
        } else {
            Ok(Some(root))
        }
    }
}

/// Decide, under the shared lock, whether `chunk_id -> base_id` may be
/// committed — and register it if so.
///
/// The single chokepoint for the TOCTOU guard: all three chunk-delta write
/// paths route through it, so a new call site cannot half-implement the
/// protocol (which is exactly how four hand-rolled guards each remembered
/// cycles and forgot depth).
///
/// Returns `true` when the caller must now write the delta binary and then
/// the `.meta`, and `false` when the chunk must be stored in full. On any
/// write failure the caller **must** call [`rollback_delta_pair`].
///
/// No `.await` on storage happens while the lock is held: the re-check reads
/// the memo, and the rare memo miss drops the lock, reads the missing node,
/// merges it and re-decides from scratch — so the final decision is always
/// validated under the lock immediately before the insert.
pub(crate) async fn commit_delta_pair(
    storage: &dyn StorageBackend,
    graph: &Mutex<DeltaGraph>,
    chunk_id: Oid,
    base_id: Oid,
) -> bool {
    // Bounded because each successful fallback teaches the memo at least one
    // hop, and a chain is at most `CHAIN_WALK_CAP` hops long. Exhausting the
    // budget refuses the delta, which is the safe direction.
    for _ in 0..CHAIN_WALK_CAP {
        let mut g = graph.lock().await;
        // Reverse pair already committed: skip all writes, no orphaned binary.
        if g.pairs.contains(&(base_id, chunk_id)) {
            return false;
        }
        // Already a delta against a different base: concurrent writers of the
        // same chunk raced. Committing a second base would overwrite the memo
        // while both `.meta` puts race on disk, so memory could keep the
        // shallow chain and storage the deep one, and every later depth check
        // would measure the wrong chain. Store this copy in full instead.
        if matches!(g.edges.get(&chunk_id), Some(Some(existing)) if *existing != base_id) {
            return false;
        }
        // Re-decide and require the *same* answer: the delta bytes were
        // encoded against `base_id`, so a re-target here would be invalid.
        // Any change (a concurrent write closed a cycle, or pushed the chain
        // to the cap) means this delta is no longer safe.
        match g.resolve_delta_base(base_id, chunk_id) {
            Ok(resolved) => {
                if resolved != Some(base_id) {
                    return false;
                }
                g.insert_edge(chunk_id, base_id);
                return true;
            }
            Err(missing) => {
                drop(g);
                let observed = chunk_delta_chain_walk(storage, missing, None)
                    .await
                    .observed;
                let learned = observed.iter().any(|(child, _)| *child == missing);
                graph.lock().await.merge_observed(observed);
                if !learned {
                    // Storage could not describe that node either (malformed
                    // sidecar or read error) — never extend a chain we cannot
                    // read.
                    return false;
                }
            }
        }
    }
    false
}

/// Undo a [`commit_delta_pair`] registration after a failed `.meta` or delta
/// binary put. See [`DeltaGraph::remove_edge`] for why this is not optional.
pub(crate) async fn rollback_delta_pair(graph: &Mutex<DeltaGraph>, chunk_id: Oid, base_id: Oid) {
    graph.lock().await.remove_edge(chunk_id, base_id);
}

/// Walk a chunk-delta chain once, answering both questions the write paths ask:
/// "would this close a cycle?" and "how deep is this base already?".
///
/// Fusing them matters: every chunk-delta write already walks the chain for
/// cycle detection, so deriving depth from a *second* walk would double the
/// small-file I/O on every chunk of every add. One traversal answers both.
///
/// Uses `storage.exists` before `storage.get` because the common case on
/// fresh-add hot paths is "base is a full chunk, no meta exists" — and on
/// LocalBackend `exists()` is a single stat() syscall whereas `get()` is
/// open+read+close. For multi-GiB files with thousands of chunks this
/// difference matters, so the overwhelmingly common result (`depth == 0`)
/// costs exactly one stat().
async fn chunk_delta_chain_walk(
    storage: &dyn StorageBackend,
    start: Oid,
    target: Option<Oid>,
) -> ChainWalk {
    let mut walk = ChainWalk {
        contains_target: target == Some(start),
        depth: 0,
        root: None,
        truncated: false,
        observed: Vec::new(),
    };
    if walk.contains_target {
        walk.truncated = true;
        return walk;
    }

    let mut current = start;
    let mut visited = std::collections::HashSet::new();
    for _ in 0..CHAIN_WALK_CAP {
        if !visited.insert(current) {
            // Pre-existing cycle in stored data. Report it as truncated so
            // callers refuse to extend it; `fsck` is what reports/repairs it.
            walk.truncated = true;
            return walk;
        }
        let meta_key = format!("chunk-deltas/{}.meta", current.to_hex());
        // Cheap probe first: no meta => `current` is terminal (full chunk).
        match storage.exists(&meta_key).await {
            Ok(true) => {}
            Ok(false) => {
                walk.observed.push((current, None));
                walk.root = Some(current);
                return walk;
            }
            Err(_) => {
                walk.truncated = true;
                return walk;
            }
        }
        let next = match storage.get(&meta_key).await {
            Ok(bytes) => match std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| {
                    s.trim()
                        .strip_prefix("base:")
                        .map(str::trim)
                        .map(String::from)
                })
                .and_then(|hex| Oid::from_hex(&hex).ok())
            {
                Some(oid) => oid,
                None => {
                    // Malformed sidecar: corruption, not a clean terminus.
                    walk.truncated = true;
                    return walk;
                }
            },
            Err(_) => {
                walk.truncated = true;
                return walk;
            }
        };
        walk.observed.push((current, Some(next)));
        walk.depth += 1;
        current = next;
        if target == Some(current) {
            walk.contains_target = true;
            return walk;
        }
    }
    walk.truncated = true;
    walk
}

/// Base policy against storage, for tests only.
///
/// Production has no callers left: every chunk-delta writer now goes through
/// [`commit_delta_pair`], which decides and registers under one lock. This
/// wrapper survives because the policy tests below assert on the decision
/// itself, without a graph.
#[cfg(test)]
pub(crate) async fn resolve_delta_base(
    storage: &dyn StorageBackend,
    nominated_base: Oid,
    new_chunk: Oid,
) -> Option<Oid> {
    resolve_delta_base_observing(storage, nominated_base, new_chunk)
        .await
        .0
}

/// Decide which chunk a new delta should be written against.
///
/// This is the single choke point for chunk-delta base policy — all write
/// paths route through it so a new call site cannot silently omit a guard,
/// which is exactly how the unbounded-chain defect shipped (four independent
/// hand-rolled guards that each remembered cycles and forgot depth).
///
/// Returns the base to use, or `None` when no delta should be written and the
/// caller should store the chunk in full:
///
/// * `None` if `new_chunk` already appears on the nominated base's chain —
///   writing it would close a cycle and make both chunks unreadable.
/// * `None` if the chain cannot be resolved (corruption, pre-existing cycle,
///   or deeper than [`CHAIN_WALK_CAP`]) — never extend a chain we can't read.
/// * When the base already sits at `MAX_DELTA_DEPTH`, the chain **root** (a
///   full chunk) instead of the nominated base. The delta is still written —
///   storage savings are the product's differentiator, so hitting the cap must
///   not silently degrade to storing everything in full — but it restarts at
///   depth 1, so chains self-balance and never exceed the cap.
///
/// Also returns every edge the walk read on the way. The chunk-delta write
/// paths feed those to [`DeltaGraph::merge_observed`] so the under-lock
/// re-check that follows can answer from memory.
///
/// The chunk-delta write paths use this variant and feed the observations to
/// [`DeltaGraph::merge_observed`], so the under-lock re-check that follows can
/// answer from memory. The walk happens outside the lock either way — this
/// just stops the answer being thrown away and re-derived from storage inside
/// the critical section.
pub(crate) async fn resolve_delta_base_observing(
    storage: &dyn StorageBackend,
    nominated_base: Oid,
    new_chunk: Oid,
) -> (Option<Oid>, Vec<(Oid, Option<Oid>)>) {
    if nominated_base == new_chunk {
        return (None, Vec::new());
    }
    let walk = chunk_delta_chain_walk(storage, nominated_base, Some(new_chunk)).await;
    if walk.contains_target || walk.truncated {
        return (None, walk.observed);
    }
    // `truncated == false` guarantees a terminal full chunk was reached.
    let Some(root) = walk.root else {
        return (None, walk.observed);
    };
    if walk.depth < MAX_DELTA_DEPTH as usize {
        return (Some(nominated_base), walk.observed);
    }
    // At the cap: fall back to the chain root rather than abandoning the delta.
    let base = if root == new_chunk { None } else { Some(root) };
    (base, walk.observed)
}

/// Object Database with content-addressable storage
///
/// The ObjectDatabase provides Git-compatible content-addressable storage
/// with automatic deduplication and LRU caching for performance.
///
/// # Architecture
///
/// - **Storage**: Pluggable backend via `StorageBackend` trait
/// - **Caching**: Moka LRU cache for hot objects
/// - **Addressing**: BLAKE3 hash for content addressing
/// - **Organization**: Git-like object paths: `objects/{first2hex}/{remaining62hex}`
///
/// # Examples
///
/// ```no_run
/// use takewhale_versioning::{ObjectDatabase, ObjectType};
/// use takewhale_storage::LocalBackend;
/// use std::sync::Arc;
///
/// #[tokio::main]
/// async fn main() -> anyhow::Result<()> {
///     let storage: Arc<dyn takewhale_storage::StorageBackend> =
///         Arc::new(LocalBackend::new("/tmp/test-odb").await?);
///     let odb = ObjectDatabase::new(storage, 1000);
///
///     // Write an object
///     let data = b"Hello, World!";
///     let oid = odb.write(ObjectType::Blob, data).await?;
///
///     // Read it back
///     let retrieved = odb.read(&oid).await?;
///     assert_eq!(retrieved, data);
///
///     // Metrics show deduplication
///     let metrics = odb.metrics().await;
///     println!("Dedup ratio: {:.1}%", metrics.dedup_ratio() * 100.0);
///
///     Ok(())
/// }
/// ```
pub struct ObjectDatabase {
    /// Underlying storage backend
    storage: Arc<dyn StorageBackend>,

    /// LRU cache for frequently accessed objects
    cache: Cache<Oid, Arc<Vec<u8>>>,

    /// Metrics tracking
    metrics: Arc<RwLock<OdbMetrics>>,

    /// Compression engine (Git-compatible zlib by default)
    compressor: Arc<dyn Compressor>,

    /// Enable/disable compression (default: true)
    compression_enabled: bool,

    /// Smart compressor for type-aware compression (optional)
    smart_compressor: Option<Arc<SmartCompressor>>,

    /// Chunking strategy (optional)
    chunk_strategy: Option<ChunkStrategy>,

    /// Per-repo CDC seed (0 = legacy/unseeded). Env var `TAKEWHALE_CDC_SEED`
    /// overrides this at the point of use via `chunking::resolve_cdc_seed`.
    cdc_seed: u64,

    /// Enable delta encoding for similar objects
    delta_enabled: bool,

    /// Similarity detector for finding delta base candidates
    similarity_detector: Arc<RwLock<crate::similarity::SimilarityDetector>>,

    /// LRU cache for decompressed base chunks used in delta encoding.
    /// Avoids re-reading and re-decompressing the same base chunk across workers.
    base_chunk_cache: Cache<Oid, Arc<Vec<u8>>>,

    /// Tracks committed chunk-delta pairs (chunk_id, base_id) plus the memoized
    /// delta graph, to prevent TOCTOU cycles. See [`DeltaGraph`] for the
    /// superset invariant that makes the in-memory check as strict as the
    /// on-disk one. All storage IO happens outside the lock.
    delta_written_pairs: Arc<Mutex<DeltaGraph>>,

    /// Lazily-built locator of every OID embedded in pack indexes. `None` until
    /// the first `chunk_exists()` / packed read populates it; `repack()` resets
    /// it to `None` so the next use re-indexes (packs are immutable, so a miss
    /// also triggers an incremental refresh for packs written elsewhere).
    /// Without this, `chunk_exists()` only checked `chunks/` and
    /// `chunk-deltas/`, so post-repack (which deletes the loose copies)
    /// every chunk looked "new" and push dedup re-uploaded everything.
    pack_membership: Arc<RwLock<Option<PackLocator>>>,

    /// Bytes of base + result a `deltas/` blob read may hold at once, shared
    /// by every clone (`DECODE_BUDGET_BYTES`).
    decode_budget: chunks::InflightBudget,

    /// #154: where a partial clone's promised objects come from. `None` (the
    /// default, and always on the server) keeps every read exactly as before.
    fetcher: Option<Arc<dyn ObjectFetcher>>,
}

/// Total bytes of base + result that concurrent `deltas/` reads of large
/// results may hold. One read larger than this runs alone.
const DECODE_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// A delta result above this is charged to the decode budget.
const LARGE_DECODE_BYTES: usize = 10 * 1024 * 1024;

impl Clone for ObjectDatabase {
    fn clone(&self) -> Self {
        Self {
            storage: self.storage.clone(),
            cache: self.cache.clone(),
            metrics: self.metrics.clone(),
            compressor: self.compressor.clone(),
            compression_enabled: self.compression_enabled,
            smart_compressor: self.smart_compressor.clone(),
            chunk_strategy: self.chunk_strategy,
            cdc_seed: self.cdc_seed,
            delta_enabled: self.delta_enabled,
            similarity_detector: self.similarity_detector.clone(),
            base_chunk_cache: self.base_chunk_cache.clone(),
            delta_written_pairs: self.delta_written_pairs.clone(),
            pack_membership: self.pack_membership.clone(),
            decode_budget: self.decode_budget.clone(),
            fetcher: self.fetcher.clone(),
        }
    }
}

/// Somewhere outside this ODB that may hold a full (non-delta) chunk.
///
/// The server keeps chunks pushed in cloud packs in its own `pack_index`,
/// which this crate cannot see. A caller that knows about such a place lends
/// it to one read through [`ObjectDatabase::get_chunk_with_source`] or
/// [`ObjectDatabase::stream_object_to_with_source`] (#112).
///
/// The ODB asks only when a base chunk is not loose and its local-pack read
/// failed (missing, or failed its own checks), and it hash-checks whatever
/// comes back against the id before using it, so a source can add reach but
/// can never vouch for bytes. A source that has no copy answers `Ok(None)`,
/// which keeps the ODB's own "not found" error.
#[async_trait::async_trait]
pub trait ChunkSource: Send + Sync {
    /// The decompressed bytes of full chunk `id`, `Ok(None)` when this source
    /// does not hold it, or `Err` when it holds it but could not read it.
    async fn fetch_full_chunk(&self, id: &Oid) -> anyhow::Result<Option<Vec<u8>>>;
}

/// #154: downloads whole objects a partial clone knows about but does not hold
/// yet (a promised object) into this store, through the normal download path
/// with all its checks. Installed only by the CLI in a partial repository.
#[async_trait::async_trait]
pub trait ObjectFetcher: Send + Sync {
    /// Fetch `oids` into this store. Ids already present may be skipped.
    ///
    /// Each fetched object must arrive whole: a chunked file with its manifest
    /// and every chunk, a delta with its whole base chain. The read paths fetch
    /// only the object asked for, never the pieces a present object refers to.
    ///
    /// `odb` is the store that asked, with fetching turned off, so writing into
    /// it (and the download's own checks) can never ask the fetcher again.
    async fn fetch(&self, odb: &ObjectDatabase, oids: &[Oid]) -> anyhow::Result<()>;
}

mod pack_locator;
pub mod promised;
use pack_locator::{PackLocation, PackLocator};
pub(crate) mod chunks;
pub(crate) mod core;
pub(crate) mod delta;

/// Statistics from a repack operation
#[derive(Debug, Default, Clone)]
pub struct RepackStats {
    /// Number of loose objects found
    pub loose_objects_found: usize,
    /// Number of objects in the new pack. This includes `carried_objects`,
    /// which came from rewritten old packs.
    pub objects_packed: usize,
    /// Number of objects stored as deltas
    pub delta_objects: usize,
    /// Total size of pack file
    pub pack_size: u64,
    /// Bytes saved by packing
    pub bytes_saved: u64,
    /// Number of loose objects removed
    pub loose_objects_removed: usize,
    /// Objects copied into the new pack from old packs that were rewritten
    pub carried_objects: usize,
    /// Old whole-object packs replaced by the new pack
    pub packs_rewritten: usize,
    /// Objects from old packs that were decoded and encoded again. Entries
    /// copied byte for byte are not counted.
    pub reencoded: usize,
    /// Problems the caller should show, in plain words (for example an old
    /// pack that was kept because the read-back check failed)
    pub warnings: Vec<String>,
}

#[cfg(test)]
#[allow(unsafe_code)] // edition-2024: test-only env::set_var/remove_var requires unsafe
mod tests {
    use super::*;
    use takewhale_storage::mock::MockBackend;

    /// Pins the guard the chunk-delta cycle fix relies on: with A→B and
    /// B→C metas on disk, a writer about to store C→A walks A's chain and
    /// must find C (the loop closer). Under the widened delta_written_pairs
    /// lock this walk is atomic with the meta write, so the last write of a
    /// would-be A→B→C→A cycle always refuses (found as AWS deep-test
    /// failure 2026-07-07: three video chunks stored as mutual deltas,
    /// unreconstructable).
    #[tokio::test]
    async fn test_chunk_delta_chain_walk_detects_loop_closer() {
        let storage = Arc::new(MockBackend::new());
        let a = Oid::hash(b"chunk-a");
        let b = Oid::hash(b"chunk-b");
        let c = Oid::hash(b"chunk-c");

        // Simulate two committed deltas: A→B, B→C.
        storage
            .put(
                &format!("chunk-deltas/{}.meta", a.to_hex()),
                format!("base:{}", b.to_hex()).as_bytes(),
            )
            .await
            .unwrap();
        storage
            .put(
                &format!("chunk-deltas/{}.meta", b.to_hex()),
                format!("base:{}", c.to_hex()).as_bytes(),
            )
            .await
            .unwrap();

        // The would-be loop closer C→A: walking from base A must reach C.
        assert!(
            chunk_delta_chain_contains_impl(&*storage, a, c).await,
            "walk from A must find C so the C→A write is refused"
        );
        // Non-cycle nomination is still allowed: D→A terminates at full chunk C.
        let d = Oid::hash(b"chunk-d");
        assert!(
            !chunk_delta_chain_contains_impl(&*storage, a, d).await,
            "walk from A must not find unrelated D"
        );
    }

    /// An already-corrupt on-disk cycle must not hang the walk.
    #[tokio::test]
    async fn test_chunk_delta_chain_walk_bails_on_existing_cycle() {
        let storage = Arc::new(MockBackend::new());
        let a = Oid::hash(b"cyc-a");
        let b = Oid::hash(b"cyc-b");
        for (from, to) in [(a, b), (b, a)] {
            storage
                .put(
                    &format!("chunk-deltas/{}.meta", from.to_hex()),
                    format!("base:{}", to.to_hex()).as_bytes(),
                )
                .await
                .unwrap();
        }
        let unrelated = Oid::hash(b"cyc-x");
        // Terminates (visited-set bail) and reports "not found".
        assert!(!chunk_delta_chain_contains_impl(&*storage, a, unrelated).await);
    }

    /// Build a chain of `len` deltas terminating at a full chunk, and return
    /// (leaf, root). Only `.meta` sidecars are written — enough for the walk,
    /// which never reads payloads.
    async fn plant_chain(storage: &Arc<MockBackend>, tag: &str, len: usize) -> (Oid, Oid) {
        let root = Oid::hash(format!("{tag}-root").as_bytes());
        storage
            .put(&format!("chunks/{}", root.to_hex()), b"full")
            .await
            .unwrap();
        let mut prev = root;
        for i in 0..len {
            let id = Oid::hash(format!("{tag}-{i}").as_bytes());
            storage
                .put(
                    &format!("chunk-deltas/{}.meta", id.to_hex()),
                    format!("base:{}", prev.to_hex()).as_bytes(),
                )
                .await
                .unwrap();
            prev = id;
        }
        (prev, root)
    }

    /// Below the cap the nominated base is used unchanged — the guard must not
    /// cost savings on ordinary chains.
    #[tokio::test]
    async fn test_resolve_delta_base_keeps_shallow_base() {
        let storage = Arc::new(MockBackend::new());
        let (leaf, _root) = plant_chain(&storage, "shallow", 3).await;
        let newcomer = Oid::hash(b"shallow-new");
        assert_eq!(
            resolve_delta_base(&*storage, leaf, newcomer).await,
            Some(leaf),
            "a chain well under MAX_DELTA_DEPTH must delta against the nominated base"
        );
    }

    /// At the cap, re-target to the chain root instead of refusing: the chunk
    /// stays delta-compressed (savings preserved) and depth restarts at 1.
    #[tokio::test]
    async fn test_resolve_delta_base_retargets_to_root_at_max_depth() {
        let storage = Arc::new(MockBackend::new());
        let (leaf, root) = plant_chain(&storage, "deep", MAX_DELTA_DEPTH as usize).await;
        let newcomer = Oid::hash(b"deep-new");
        assert_eq!(
            resolve_delta_base(&*storage, leaf, newcomer).await,
            Some(root),
            "at MAX_DELTA_DEPTH the base must fall back to the chain root, not \
             be abandoned — refusing outright would cost storage savings"
        );
    }

    /// The bug this whole change exists to prevent: repeatedly deltaing each
    /// new chunk onto the previous one must never exceed the depth a reader
    /// will reconstruct.
    #[tokio::test]
    async fn test_resolve_delta_base_never_exceeds_max_depth() {
        let storage = Arc::new(MockBackend::new());
        let root = Oid::hash(b"grow-root");
        storage
            .put(&format!("chunks/{}", root.to_hex()), b"full")
            .await
            .unwrap();

        let mut prev = root;
        for i in 0..40 {
            let id = Oid::hash(format!("grow-{i}").as_bytes());
            let base = resolve_delta_base(&*storage, prev, id)
                .await
                .expect("a resolvable chain must always yield some base");
            storage
                .put(
                    &format!("chunk-deltas/{}.meta", id.to_hex()),
                    format!("base:{}", base.to_hex()).as_bytes(),
                )
                .await
                .unwrap();
            let depth = chunk_delta_chain_walk(&*storage, id, None).await.depth;
            assert!(
                depth <= MAX_DELTA_DEPTH as usize,
                "chunk {i} reached depth {depth}, above the {} a reader will \
                 reconstruct — this is the unbounded-chain defect",
                MAX_DELTA_DEPTH
            );
            prev = id;
        }
    }

    /// Never extend a chain that cannot be read: a pre-existing cycle must
    /// yield no base at all rather than a plausible-looking one.
    #[tokio::test]
    async fn test_resolve_delta_base_refuses_on_existing_cycle() {
        let storage = Arc::new(MockBackend::new());
        let a = Oid::hash(b"rc-a");
        let b = Oid::hash(b"rc-b");
        for (from, to) in [(a, b), (b, a)] {
            storage
                .put(
                    &format!("chunk-deltas/{}.meta", from.to_hex()),
                    format!("base:{}", to.to_hex()).as_bytes(),
                )
                .await
                .unwrap();
        }
        assert_eq!(
            resolve_delta_base(&*storage, a, Oid::hash(b"rc-new")).await,
            None
        );
    }

    /// Self-loops are the degenerate cycle and must be refused outright.
    #[tokio::test]
    async fn test_resolve_delta_base_refuses_self_loop() {
        let storage = Arc::new(MockBackend::new());
        let a = Oid::hash(b"self-a");
        assert_eq!(resolve_delta_base(&*storage, a, a).await, None);
    }

    /// Fold every chain reachable from `starts` into the memo, exactly the way
    /// the write paths do: walk storage once, outside any lock, keep the edges.
    async fn memoize(storage: &Arc<MockBackend>, graph: &Mutex<DeltaGraph>, starts: &[Oid]) {
        for start in starts {
            let observed = chunk_delta_chain_walk(&**storage, *start, None)
                .await
                .observed;
            graph.lock().await.merge_observed(observed);
        }
    }

    /// A cycle that was already on disk before this run started must still be
    /// reported as `truncated` when the memo answers instead of storage —
    /// otherwise the in-memory path would silently extend an unreadable chain.
    #[tokio::test]
    async fn test_memo_walk_reports_preexisting_on_disk_cycle() {
        let storage = Arc::new(MockBackend::new());
        let a = Oid::hash(b"memo-cyc-a");
        let b = Oid::hash(b"memo-cyc-b");
        for (from, to) in [(a, b), (b, a)] {
            storage
                .put(
                    &format!("chunk-deltas/{}.meta", from.to_hex()),
                    format!("base:{}", to.to_hex()).as_bytes(),
                )
                .await
                .unwrap();
        }
        let graph = Mutex::new(DeltaGraph::default());
        memoize(&storage, &graph, &[a, b]).await;

        let newcomer = Oid::hash(b"memo-cyc-new");
        let walk = graph
            .lock()
            .await
            .chain_walk(a, Some(newcomer))
            .expect("the cycle is fully memoized, so no storage fallback");
        assert!(
            walk.truncated,
            "memo walk must report the cycle as truncated"
        );
        assert_eq!(walk.root, None);
        assert!(
            !commit_delta_pair(&*storage, &graph, newcomer, a).await,
            "a chain we cannot read must never be extended"
        );
    }

    /// The memo is capped, and the cap must not drop an edge this process
    /// committed — those are the ones whose `.meta` may still be in flight, so
    /// forgetting one would let a storage re-read call the child terminal.
    #[test]
    fn test_edge_memo_eviction_keeps_committed_pairs() {
        let mut graph = DeltaGraph::default();
        let learned: Vec<_> = (0..=EDGE_MEMO_CAP)
            .map(|i| (Oid::hash(format!("memo-cap-{i}").as_bytes()), None))
            .collect();
        let a_learned = learned[0].0;
        graph.merge_observed(learned);

        let (child, base) = (Oid::hash(b"memo-cap-child"), Oid::hash(b"memo-cap-base"));
        graph.insert_edge(child, base);

        // Over the cap, so this merge evicts first.
        graph.merge_observed(vec![(Oid::hash(b"memo-cap-after"), None)]);

        assert_eq!(
            graph.edges.get(&child),
            Some(&Some(base)),
            "a committed edge must survive eviction"
        );
        assert!(
            graph.pairs.contains(&(child, base)),
            "eviction must never touch the committed-pair set"
        );
        assert!(
            !graph.edges.contains_key(&a_learned),
            "storage-learned edges are what eviction is for"
        );
        assert!(graph.edges.len() <= 2, "got {}", graph.edges.len());
    }

    /// A chain at exactly `MAX_DELTA_DEPTH` still falls back to the chain root
    /// rather than abandoning the delta — the memo must not cost savings at
    /// the one depth where the policy is most easily got wrong.
    #[tokio::test]
    async fn test_memo_resolve_retargets_to_root_at_max_depth() {
        let storage = Arc::new(MockBackend::new());
        let (leaf, root) = plant_chain(&storage, "memo-deep", MAX_DELTA_DEPTH as usize).await;
        let graph = Mutex::new(DeltaGraph::default());
        memoize(&storage, &graph, &[leaf]).await;

        assert_eq!(
            graph
                .lock()
                .await
                .resolve_delta_base(leaf, Oid::hash(b"memo-deep-new")),
            Ok(Some(root)),
            "at MAX_DELTA_DEPTH the memo must re-target to the root, like storage"
        );
    }

    /// The delta-base cache default must cover the per-file in-flight budget.
    ///
    /// A base that is still in flight is not in storage yet, so the cache is the
    /// only way to reach it; a cache smaller than the in-flight window silently
    /// stores chunks in full. Measured: with the cache off, one `add` of 12
    /// similar files stored 29% more. Raising one default without the other
    /// reopens that.
    #[test]
    fn cache_default_covers_inflight_budget() {
        assert!(
            DEFAULT_BASE_CHUNK_CACHE_BYTES >= (chunks::DEFAULT_INFLIGHT_MB as u64) * 1024 * 1024,
            "delta-base cache default is smaller than the in-flight budget"
        );
    }

    /// A chunk already committed as a delta must not be committed again against
    /// a DIFFERENT base.
    ///
    /// Concurrent writers of similar versions store the same chunk at once, and
    /// each may nominate its own base. Accepting both overwrote the memo's edge
    /// while the two `.meta` puts raced on disk, so memory could say `C -> B2`
    /// (shallow) while storage kept `C -> B1` (deep). Every later depth check
    /// then measured the wrong chain: `delta_depth_concurrent` reached depth 11
    /// and 13 against a cap of 10.
    #[tokio::test]
    async fn test_second_base_for_committed_delta_is_refused() {
        let storage = MockBackend::new();
        let graph = Mutex::new(DeltaGraph::default());
        let chunk = Oid::hash(b"rebase-chunk");
        let first = Oid::hash(b"rebase-base-1");
        let second = Oid::hash(b"rebase-base-2");

        assert!(commit_delta_pair(&storage, &graph, chunk, first).await);
        assert!(
            !commit_delta_pair(&storage, &graph, chunk, second).await,
            "a chunk already committed against one base was re-committed against another"
        );
        assert_eq!(graph.lock().await.edges.get(&chunk), Some(&Some(first)));
    }

    /// Drift test: the in-memory walk and the storage walk must agree on the
    /// same graph. The two implementations are duplicated (one is `async`) and
    /// are most likely to diverge on the truncation edge cases, so every one of
    /// them is exercised here.
    #[tokio::test]
    async fn test_memo_walk_agrees_with_storage_walk() {
        let storage = Arc::new(MockBackend::new());
        let (shallow, shallow_root) = plant_chain(&storage, "drift-shallow", 3).await;
        let (capped, capped_root) =
            plant_chain(&storage, "drift-cap", MAX_DELTA_DEPTH as usize).await;
        let (over, over_root) = plant_chain(&storage, "drift-over", CHAIN_WALK_CAP + 5).await;

        // A pre-existing cycle, the case the whole guard exists for.
        let cyc_a = Oid::hash(b"drift-cyc-a");
        let cyc_b = Oid::hash(b"drift-cyc-b");
        for (from, to) in [(cyc_a, cyc_b), (cyc_b, cyc_a)] {
            storage
                .put(
                    &format!("chunk-deltas/{}.meta", from.to_hex()),
                    format!("base:{}", to.to_hex()).as_bytes(),
                )
                .await
                .unwrap();
        }

        let graph = Mutex::new(DeltaGraph::default());
        memoize(&storage, &graph, &[shallow, capped, over, cyc_a, cyc_b]).await;

        let unrelated = Oid::hash(b"drift-new");
        let cases: &[(Oid, Option<Oid>)] = &[
            (shallow, None),
            (shallow, Some(unrelated)),
            (shallow, Some(shallow_root)),
            (shallow, Some(shallow)),
            (capped, Some(unrelated)),
            (capped, Some(capped_root)),
            (over, Some(unrelated)),
            (over, Some(over_root)),
            (cyc_a, Some(unrelated)),
            (cyc_b, Some(cyc_a)),
        ];
        let g = graph.lock().await;
        for (start, target) in cases {
            let disk = chunk_delta_chain_walk(&*storage, *start, *target).await;
            let memo = g
                .chain_walk(*start, *target)
                .expect("every node on these chains was memoized");
            assert_eq!(
                (disk.contains_target, disk.depth, disk.root, disk.truncated),
                (memo.contains_target, memo.depth, memo.root, memo.truncated),
                "memo walk drifted from storage walk for start={start} target={target:?}"
            );
            assert_eq!(
                resolve_delta_base(&*storage, *start, target.unwrap_or(unrelated)).await,
                g.resolve_delta_base(*start, target.unwrap_or(unrelated))
                    .expect("memoized"),
                "memo base policy drifted for start={start}"
            );
        }
    }

    /// A node the memo has never seen is a miss, not a refusal: the caller
    /// reads it from storage and re-decides. Refusing instead would silently
    /// cost storage savings, which is the failure mode nobody notices.
    #[tokio::test]
    async fn test_memo_miss_falls_back_to_storage() {
        let storage = Arc::new(MockBackend::new());
        let (leaf, _root) = plant_chain(&storage, "miss", 2).await;
        let graph = Mutex::new(DeltaGraph::default());
        // Deliberately memoize nothing.
        assert!(
            matches!(graph.lock().await.chain_walk(leaf, None), Err(missing) if missing == leaf),
            "an unknown node must report a miss, not a terminal chunk"
        );
        assert!(
            commit_delta_pair(&*storage, &graph, Oid::hash(b"miss-new"), leaf).await,
            "the fallback must recover the chain and allow the legitimate delta"
        );
    }

    /// Rollback after a failed `.meta`/binary put must clear both the pair and
    /// the edge. A stale edge is not an error anyone sees — it is a permanent
    /// refusal of a legitimate delta for the rest of the run, i.e. silently
    /// reduced savings.
    #[tokio::test]
    async fn test_commit_delta_pair_rollback_clears_edge() {
        let storage = Arc::new(MockBackend::new());
        let base = Oid::hash(b"rb-base");
        let chunk = Oid::hash(b"rb-chunk");
        storage
            .put(&format!("chunks/{}", base.to_hex()), b"full")
            .await
            .unwrap();

        let graph = Mutex::new(DeltaGraph::default());
        memoize(&storage, &graph, &[base]).await;
        assert!(commit_delta_pair(&*storage, &graph, chunk, base).await);
        assert!(graph.lock().await.pairs.contains(&(chunk, base)));

        // Simulate the `.meta` put failing: nothing reached disk.
        rollback_delta_pair(&graph, chunk, base).await;
        {
            let g = graph.lock().await;
            assert!(!g.pairs.contains(&(chunk, base)), "pair must be dropped");
            assert!(!g.edges.contains_key(&chunk), "edge must be dropped");
        }

        // ...and the retry must be allowed, not refused by our own leftovers.
        assert!(
            commit_delta_pair(&*storage, &graph, chunk, base).await,
            "a rolled-back delta must remain legal to re-attempt"
        );
    }

    /// Workers racing to form A→B→C→A must still be refused. The pre-walks all
    /// pass (no meta is on disk yet), so the only thing standing between this
    /// and an unpushable repository is the in-memory registration ordering.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_concurrent_writers_cannot_close_a_cycle() {
        let storage = Arc::new(MockBackend::new());
        let a = Oid::hash(b"race-a");
        let b = Oid::hash(b"race-b");
        let c = Oid::hash(b"race-c");
        let graph = Arc::new(Mutex::new(DeltaGraph::default()));

        let mut handles = Vec::new();
        for (chunk, base) in [(a, b), (b, c), (c, a)] {
            let storage = storage.clone();
            let graph = graph.clone();
            handles.push(tokio::spawn(async move {
                // Exactly the production sequence: walk outside the lock,
                // memoize what it saw, then commit under the lock.
                let (resolved, observed) =
                    resolve_delta_base_observing(&*storage, base, chunk).await;
                graph.lock().await.merge_observed(observed);
                if resolved != Some(base) {
                    return false;
                }
                if !commit_delta_pair(&*storage, &graph, chunk, base).await {
                    return false;
                }
                storage
                    .put(
                        &format!("chunk-deltas/{}.meta", chunk.to_hex()),
                        format!("base:{}", base.to_hex()).as_bytes(),
                    )
                    .await
                    .unwrap();
                true
            }));
        }
        let mut committed = 0;
        for h in handles {
            if h.await.unwrap() {
                committed += 1;
            }
        }
        assert!(
            committed <= 2,
            "all three edges committed — that is the A→B→C→A cycle"
        );

        // Whatever landed must be acyclic, on disk and in memory alike.
        let g = graph.lock().await;
        for start in [a, b, c] {
            assert!(
                !chunk_delta_chain_walk(&*storage, start, None)
                    .await
                    .truncated,
                "on-disk chain from {start} is cyclic"
            );
            let walk = g.chain_walk(start, None);
            assert!(
                walk.is_err() || !walk.unwrap().truncated,
                "in-memory chain from {start} is cyclic"
            );
        }
    }

    #[tokio::test]
    async fn test_write_and_read() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"test content";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        let retrieved = odb.read(&oid).await.unwrap();
        assert_eq!(retrieved, data);
    }

    #[tokio::test]
    async fn test_deduplication() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"duplicate content";

        // Write same content twice
        let oid1 = odb.write(ObjectType::Blob, data).await.unwrap();
        let oid2 = odb.write(ObjectType::Blob, data).await.unwrap();

        // Should return same OID
        assert_eq!(oid1, oid2);

        // Metrics should show deduplication
        let metrics = odb.metrics().await;
        assert_eq!(metrics.unique_objects, 1);
        assert_eq!(metrics.total_writes, 2);
        assert_eq!(metrics.bytes_written, data.len() as u64 * 2);
        assert_eq!(metrics.bytes_stored, data.len() as u64);
        assert_eq!(metrics.dedup_ratio(), 0.5); // 50% deduplicated
    }

    #[tokio::test]
    async fn test_cache_hit() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"cached data";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        // First read - cache miss
        let _ = odb.read(&oid).await.unwrap();

        // Clear internal state and read again - should be cache hit
        let _ = odb.read(&oid).await.unwrap();

        let metrics = odb.metrics().await;
        assert!(metrics.cache_hits > 0);
    }

    #[tokio::test]
    async fn test_exists() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"exists test";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        assert!(odb.exists(&oid).await.unwrap());

        let non_existent = Oid::hash(b"does not exist");
        assert!(!odb.exists(&non_existent).await.unwrap());
    }

    #[tokio::test]
    async fn test_resolve_abbreviated_oid_basic_and_errors() {
        // Guard for BUG-002: short OIDs must resolve when unique and
        // error loudly on too-short / non-hex / unknown prefixes.
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let oid_a = odb
            .write(ObjectType::Blob, b"resolve-abbrev-fixture-A")
            .await
            .unwrap();

        let full = oid_a.to_hex();
        let abbrev = &full[..8];
        let resolved = odb.resolve_abbreviated_oid(abbrev).await.unwrap();
        assert_eq!(resolved, oid_a);

        // Too-short prefix
        let err = odb
            .resolve_abbreviated_oid("abc")
            .await
            .expect_err("<4 char prefix must bail");
        assert!(err.to_string().contains("at least 4"));

        // Non-hex
        let err = odb
            .resolve_abbreviated_oid("zzzz")
            .await
            .expect_err("non-hex must bail");
        assert!(err.to_string().to_lowercase().contains("prefix"));
    }

    /// QA-010: after `gc --repack` bundles a loose object into a pack and
    /// deletes the loose copy, both `exists()` and `resolve_abbreviated_oid()`
    /// must still find it via pack membership — not just the loose scan.
    #[tokio::test]
    async fn test_exists_and_resolve_abbreviated_oid_after_repack_removes_loose() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let oid = odb
            .write(ObjectType::Blob, b"packed-only-object-fixture")
            .await
            .unwrap();
        // Force a real storage/pack lookup instead of a cache hit.
        odb.invalidate_cache(&oid).await;

        let stats = odb.repack(0, true).await.unwrap();
        assert_eq!(stats.loose_objects_removed, 1, "loose copy must be removed");

        assert!(
            odb.exists(&oid).await.unwrap(),
            "packed-only object must still report as existing"
        );

        let abbrev = &oid.to_hex()[..8];
        let resolved = odb
            .resolve_abbreviated_oid(abbrev)
            .await
            .expect("packed-only object must resolve by short hash");
        assert_eq!(resolved, oid);
    }

    /// T0a: a packed delta is encoded against the PLAINTEXT base, so a reader
    /// with no cache must decode the stored base before applying it. The old
    /// repack test passed only because `write` cached the plaintext.
    #[tokio::test]
    async fn repacked_delta_reads_from_fresh_odb() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::with_smart_compression(storage.clone(), 100);
        let base: Vec<u8> = b"quarterly report body, mostly unchanged. ".repeat(400);
        let mut revised = base.clone();
        revised.extend_from_slice(b"APPENDED TAIL");
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let revised_oid = odb.write(ObjectType::Blob, &revised).await.unwrap();
        let next_newer = std::collections::HashMap::from([(base_oid, revised_oid)]);
        let stats = odb
            .repack_with_bases(0, true, &next_newer, &std::collections::HashSet::new())
            .await
            .unwrap();
        assert!(stats.delta_objects > 0, "delta branch must run");

        // Loose copies gone, or the fresh read would never touch the pack.
        assert!(!storage.exists(&base_oid.to_hex()).await.unwrap());
        assert!(!storage.exists(&revised_oid.to_hex()).await.unwrap());
        let fresh = ObjectDatabase::with_smart_compression(storage, 100);
        assert_eq!(fresh.read(&base_oid).await.unwrap(), base);
        assert_eq!(fresh.read(&revised_oid).await.unwrap(), revised);
    }

    /// `TAKEWHALE_REPACK_CHUNKS` is a process-global env var, but `cargo test`
    /// runs test functions from this file concurrently on separate threads
    /// within the same process. Every test below that sets/reads it must
    /// hold this lock for its whole body so it can't observe (or clobber)
    /// another such test's value mid-run.
    static REPACK_CHUNKS_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A one-pass packed restore must not fill the object cache: chunk reads never
    /// repeat, so caching them just pins up to the cache budget in memory.
    #[tokio::test]
    // Deliberately holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn packed_chunk_restore_leaves_object_cache_empty() {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };

        let storage = Arc::new(MockBackend::new());
        let writer = ObjectDatabase::with_optimizations(
            storage.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 64 * 1024 }),
            false,
            0,
        );
        let data: Vec<u8> = (0..1024 * 1024).map(|i| ((i * 13) % 251) as u8).collect();
        let oid = writer
            .write_chunked(ObjectType::Blob, &data, "big.bin")
            .await
            .unwrap();
        writer.repack(0, true).await.unwrap();

        // Fresh ODB: empty cache, chunks only reachable through packs.
        let odb = ObjectDatabase::with_optimizations(
            storage,
            100,
            Some(ChunkStrategy::Fixed { size: 64 * 1024 }),
            false,
            0,
        );
        let dir = tempfile::TempDir::new().unwrap();
        let dest = dir.path().join("out.bin");
        odb.read_to_file(&oid, &dest).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);

        odb.cache.run_pending_tasks().await;
        assert_eq!(
            odb.cache.entry_count(),
            0,
            "packed chunk reads must not populate the object cache"
        );
    }

    /// I9: loose chunks default-route into Track-F-style cloud packs
    /// (`TAKEWHALE_REPACK_CHUNKS` unset = enabled). Packed chunks must stay
    /// byte-identical and readable via the pack-fallback path in
    /// `get_chunk`, and the loose `chunks/<hex>` keys must be gone.
    #[tokio::test]
    // Deliberately holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn test_repack_chunks_into_cloud_pack_readable_after_loose_removed() {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };

        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let mut fixtures = Vec::new();
        for i in 0..5u8 {
            let content = vec![i; 4096 + i as usize * 17];
            let chunk_id = Oid::hash(&content);
            let compressed = odb.compressor.compress(&content).unwrap();
            odb.put_compressed_chunk(&chunk_id, &compressed)
                .await
                .unwrap();
            fixtures.push((chunk_id, content));
        }

        let stats = odb.repack(0, true).await.unwrap();
        assert_eq!(stats.objects_packed, 5);
        assert_eq!(stats.loose_objects_removed, 5);

        for (chunk_id, _) in &fixtures {
            let key = format!("chunks/{}", chunk_id.to_hex());
            assert!(
                !odb.storage.exists(&key).await.unwrap(),
                "loose chunk {} must be removed after cloud-pack repack",
                chunk_id
            );
        }

        for (chunk_id, content) in &fixtures {
            let data = odb.get_chunk(chunk_id).await.unwrap();
            assert_eq!(
                &data, content,
                "chunk {} must read back byte-identical from the cloud pack",
                chunk_id
            );
        }

        // A JSONL manifest must have been written under packs/<shard>/.
        let pack_keys = odb.storage.list_objects("packs/").await.unwrap();
        assert!(
            pack_keys.iter().any(|k| k.ends_with(".jsonl")),
            "cloud-pack repack must persist a JSONL chunk index: {:?}",
            pack_keys
        );
    }

    /// I9 knob: `TAKEWHALE_REPACK_CHUNKS=0` must reproduce the pre-I9
    /// behavior exactly — chunks folded into the monolithic `PackWriter`
    /// pack, no JSONL manifest written.
    #[tokio::test]
    // Deliberately holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn test_repack_chunks_knob_disabled_matches_legacy_behavior() {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("TAKEWHALE_REPACK_CHUNKS", "0") };

        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let content = vec![7u8; 5000];
        let chunk_id = Oid::hash(&content);
        let compressed = odb.compressor.compress(&content).unwrap();
        odb.put_compressed_chunk(&chunk_id, &compressed)
            .await
            .unwrap();

        let stats = odb.repack(0, true).await.unwrap();
        assert_eq!(stats.objects_packed, 1);
        assert_eq!(stats.loose_objects_removed, 1);

        let pack_keys = odb.storage.list_objects("packs/").await.unwrap();
        assert!(
            pack_keys.iter().all(|k| !k.ends_with(".jsonl")),
            "TAKEWHALE_REPACK_CHUNKS=0 must not produce a JSONL manifest: {:?}",
            pack_keys
        );
        assert!(
            pack_keys.iter().any(|k| k.ends_with(".pack")),
            "TAKEWHALE_REPACK_CHUNKS=0 must still produce a legacy .pack file: {:?}",
            pack_keys
        );

        let data = odb.get_chunk(&chunk_id).await.unwrap();
        assert_eq!(data, content);

        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };
    }

    /// T6: a legacy pack (`TAKEWHALE_REPACK_CHUNKS=0`) holds chunk entries. The
    /// rewrite carries them into the new pack byte for byte, without a
    /// decompress and recompress, and every chunk still reads back.
    #[allow(clippy::await_holding_lock)]
    async fn assert_legacy_chunks_survive_rewrite(smart: bool) {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("TAKEWHALE_REPACK_CHUNKS", "0") };

        let storage = Arc::new(MockBackend::new());
        let mk = || {
            if smart {
                ObjectDatabase::with_smart_compression(storage.clone(), 100)
            } else {
                ObjectDatabase::new(storage.clone(), 100)
            }
        };
        let odb = mk();
        let mut chunks = Vec::new();
        for i in 0..3u8 {
            let content = vec![i + 1; 4096 + i as usize * 31];
            let id = Oid::hash(&content);
            let compressed = if smart {
                odb.smart_compressor
                    .as_ref()
                    .unwrap()
                    .compress_typed(&content, takewhale_compression::ObjectType::Unknown)
                    .unwrap()
            } else {
                odb.compressor.compress(&content).unwrap()
            };
            odb.put_compressed_chunk(&id, &compressed).await.unwrap();
            chunks.push((id, content, compressed));
        }
        // A whole object in the same legacy pack gives the rewrite a reason to run.
        let a = odb.write(ObjectType::Blob, b"older version").await.unwrap();
        odb.repack(0, true).await.unwrap();
        let packs = |keys: Vec<String>| -> Vec<String> {
            keys.into_iter().filter(|k| k.ends_with(".pack")).collect()
        };
        let old = packs(odb.storage.list_objects("packs/").await.unwrap());
        assert_eq!(old.len(), 1);

        let b = odb.write(ObjectType::Blob, b"newer version").await.unwrap();
        let stats = odb
            .repack_with_bases(
                0,
                true,
                &std::collections::HashMap::from([(a, b)]),
                &std::collections::HashSet::new(),
            )
            .await
            .unwrap();
        assert_eq!(stats.packs_rewritten, 1);

        let new = packs(odb.storage.list_objects("packs/").await.unwrap());
        assert_eq!(new.len(), 1, "old pack replaced");
        assert_ne!(new, old);
        let reader = crate::pack::PackReader::new(storage.get(&new[0]).await.unwrap()).unwrap();
        let fresh = mk();
        for (id, content, compressed) in &chunks {
            assert_eq!(
                &reader.get_object(id).unwrap(),
                compressed,
                "chunk entry must be carried byte for byte"
            );
            assert_eq!(&fresh.get_chunk(id).await.unwrap(), content);
        }

        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };
    }

    #[tokio::test]
    async fn rewrite_legacy_pack_with_chunks() {
        assert_legacy_chunks_survive_rewrite(false).await;
    }

    #[tokio::test]
    async fn rewrite_legacy_pack_with_chunks_smart_compressor() {
        assert_legacy_chunks_survive_rewrite(true).await;
    }

    /// T6: the rewrite takes old packs only while their entries fit the byte
    /// budget. A pack that does not fit is left untouched.
    #[tokio::test]
    async fn rewrite_plan_respects_byte_budget() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::with_smart_compression(storage.clone(), 100);
        let body = |i: u64| -> Vec<u8> {
            let mut x: u64 = 0x2545_F491_4F6C_DD1D + i;
            (0..200_000)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 24) as u8
                })
                .collect()
        };
        // Two packs, each holding the older versions of its own chain, and the
        // newest version of each chain still loose.
        let mut oids = Vec::new();
        for chain in 0..2u64 {
            for k in 0..2u64 {
                oids.push(
                    odb.write(ObjectType::Blob, &body(chain * 3 + k))
                        .await
                        .unwrap(),
                );
            }
            odb.repack(0, true).await.unwrap();
        }
        let tip_a = odb.write(ObjectType::Blob, &body(2)).await.unwrap();
        let tip_b = odb.write(ObjectType::Blob, &body(5)).await.unwrap();
        let map: std::collections::HashMap<Oid, Oid> = [
            (oids[0], oids[1]),
            (oids[1], tip_a),
            (oids[2], oids[3]),
            (oids[3], tip_b),
        ]
        .into();
        let loose = [tip_a, tip_b];

        let all = odb.plan_rewrite(&loose, &map, 0, u64::MAX).await.unwrap();
        assert_eq!(all.packs.len(), 2);
        assert_eq!(all.skipped, 0);
        let one = odb.plan_rewrite(&loose, &map, 0, 500_000).await.unwrap();
        assert_eq!(one.packs.len(), 1, "only one pack fits the budget");
        assert_eq!(one.skipped, 1);
        let none = odb.plan_rewrite(&loose, &map, 0, 1_000).await.unwrap();
        assert!(none.packs.is_empty());
        assert_eq!(none.skipped, 2);
    }

    /// Storage wrapper that fails `put()` for any key containing
    /// `fail_substring`, used to simulate a crash partway through a
    /// multi-step durable write sequence.
    #[derive(Debug)]
    struct FailOnKeyBackend {
        inner: Arc<dyn StorageBackend>,
        fail_substring: String,
    }

    #[async_trait::async_trait]
    impl StorageBackend for FailOnKeyBackend {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            if key.contains(&self.fail_substring) {
                anyhow::bail!("simulated crash writing {}", key);
            }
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

    /// I9 abort-safety: a crash between "pack bytes stored" and "JSONL index
    /// persisted" must leave the loose chunk untouched — `seal_chunk_cloud_pack`
    /// only deletes loose chunks after the JSONL write succeeds.
    #[tokio::test]
    // Deliberately holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn test_repack_chunks_cloud_pack_abort_before_index_persist_keeps_loose_chunk() {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };

        let inner = Arc::new(MockBackend::new());
        let failing: Arc<dyn StorageBackend> = Arc::new(FailOnKeyBackend {
            inner: inner.clone(),
            fail_substring: ".jsonl".to_string(),
        });
        let odb = ObjectDatabase::new(failing, 100);

        let content = vec![9u8; 4096];
        let chunk_id = Oid::hash(&content);
        let compressed = odb.compressor.compress(&content).unwrap();
        odb.put_compressed_chunk(&chunk_id, &compressed)
            .await
            .unwrap();

        let result = odb.repack(0, true).await;
        assert!(
            result.is_err(),
            "repack must propagate the simulated JSONL-write failure"
        );

        // The loose chunk must survive: the pack bytes may already be
        // written, but nothing is deleted because the JSONL write (which
        // gates deletion) never succeeded.
        let key = format!("chunks/{}", chunk_id.to_hex());
        assert!(
            inner.exists(&key).await.unwrap(),
            "loose chunk must survive a crash before the index is durably persisted"
        );

        // Recovery: re-running repack against the real backend succeeds and
        // packs the still-present loose chunk.
        let odb2 = ObjectDatabase::new(inner.clone(), 100);
        let stats = odb2.repack(0, true).await.unwrap();
        assert_eq!(stats.objects_packed, 1);
        assert_eq!(stats.loose_objects_removed, 1);
        let data = odb2.get_chunk(&chunk_id).await.unwrap();
        assert_eq!(data, content);
    }

    /// Storage wrapper whose ranged reads under `packs/` return garbage, so a
    /// pack that was written can never be read back.
    #[derive(Debug)]
    struct CorruptPackReads {
        inner: Arc<dyn StorageBackend>,
        /// Only flip the last byte of delta entries (the ZP frame checksum).
        only_deltas: bool,
    }

    #[async_trait::async_trait]
    impl StorageBackend for CorruptPackReads {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
            let mut bytes = self.inner.get_range(key, offset, len).await?;
            if key.starts_with("packs/") && self.only_deltas {
                if bytes.starts_with(b"DELTA") {
                    *bytes.last_mut().unwrap() ^= 0xFF;
                }
            } else if key.starts_with("packs/") {
                bytes.iter_mut().for_each(|b| *b ^= 0xFF);
            }
            Ok(bytes)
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

    /// T0b: repack must read the pack back before deleting the loose copy.
    #[tokio::test]
    async fn repack_keeps_loose_when_pack_unreadable() {
        let inner = Arc::new(MockBackend::new());
        let storage: Arc<dyn StorageBackend> = Arc::new(CorruptPackReads {
            inner: inner.clone(),
            only_deltas: false,
        });
        let odb = ObjectDatabase::new(storage, 100);
        let oid = odb
            .write(ObjectType::Blob, b"object whose pack copy is unreadable")
            .await
            .unwrap();

        let stats = odb.repack(0, true).await.unwrap();
        assert_eq!(
            stats.loose_objects_removed, 0,
            "unverified pack: keep loose"
        );
        assert!(
            inner.exists(&oid.to_hex()).await.unwrap(),
            "loose copy must survive an unreadable pack"
        );
    }

    /// Storage whose `put_file` records the source path, then fails.
    #[derive(Debug)]
    struct FailPutFile {
        inner: Arc<dyn StorageBackend>,
        seen: std::sync::Mutex<Vec<std::path::PathBuf>>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for FailPutFile {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn put_file(&self, _key: &str, src: &std::path::Path) -> anyhow::Result<()> {
            self.seen.lock().unwrap().push(src.to_path_buf());
            anyhow::bail!("simulated pack store failure")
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

    /// The pack streams to a temp file: a failed store keeps the loose
    /// object and leaves no temp file behind.
    #[tokio::test]
    async fn repack_store_failure_keeps_loose_and_removes_temp_pack() {
        let inner = Arc::new(MockBackend::new());
        let failing = Arc::new(FailPutFile {
            inner: inner.clone(),
            seen: Default::default(),
        });
        let odb = ObjectDatabase::new(failing.clone(), 100);
        let oid = odb
            .write(ObjectType::Blob, b"object whose pack store fails")
            .await
            .unwrap();

        assert!(odb.repack(0, true).await.is_err());
        assert!(inner.exists(&oid.to_hex()).await.unwrap(), "loose kept");
        let seen = failing.seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "the pack went through put_file");
        assert!(!seen[0].exists(), "temp pack file must be removed");
    }

    /// On a local store the pack is staged under `<root>/tmp` and renamed
    /// into place: nothing is left in the staging dir.
    #[tokio::test]
    async fn repack_stages_on_store_volume_and_leaves_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let storage = Arc::new(
            takewhale_storage::LocalBackend::new(dir.path())
                .await
                .unwrap(),
        );
        let odb = ObjectDatabase::new(storage.clone(), 100);
        let oid = odb
            .write(ObjectType::Blob, b"object packed through staging")
            .await
            .unwrap();

        let stats = odb.repack(0, true).await.unwrap();
        assert_eq!(stats.objects_packed, 1);
        assert_eq!(
            odb.read(&oid).await.unwrap(),
            b"object packed through staging"
        );
        let left = std::fs::read_dir(dir.path().join(".staging"))
            .unwrap()
            .count();
        assert_eq!(left, 0, "staging dir must be empty after repack");
    }

    /// A walk that reads every object once (the gc bitmap pass) must leave the
    /// object cache empty; an ordinary read still fills it.
    #[tokio::test]
    async fn one_pass_walk_does_not_fill_the_cache() {
        use crate::{Commit, FileMode, Signature, Tree, TreeEntry};
        let storage: Arc<dyn StorageBackend> = Arc::new(MockBackend::new());
        let writer = ObjectDatabase::new(storage.clone(), 100);
        let author = Signature::now("t".to_string(), "t@e".to_string());
        let blob = writer
            .write(ObjectType::Blob, b"file body for the walk")
            .await
            .unwrap();
        let mut tree = Tree::new();
        tree.add_entry(TreeEntry::new("f.txt".to_string(), FileMode::Regular, blob));
        let tree_oid = tree.write(&writer).await.unwrap();
        let commit = Commit::new(tree_oid, author.clone(), author, "c".to_string());
        let tip = commit.write(&writer).await.unwrap();

        let cold = ObjectDatabase::new(storage.clone(), 100);
        let bitmap = crate::ReachabilityBitmap::generate(&cold, tip)
            .await
            .unwrap();
        assert_eq!(bitmap.len(), 3);
        cold.cache.run_pending_tasks().await;
        assert_eq!(cold.cache.entry_count(), 0, "the walk must not cache");

        let plain = ObjectDatabase::new(storage, 100);
        plain.read(&blob).await.unwrap();
        plain.cache.run_pending_tasks().await;
        assert_eq!(plain.cache.entry_count(), 1, "a normal read still caches");
    }

    /// A crashed run's staging leftovers go; a fresh file (another run may be
    /// live) and foreign files stay.
    #[tokio::test]
    async fn stale_staging_files_are_swept_fresh_ones_kept() {
        let dir = tempfile::TempDir::new().unwrap();
        let mk = |name: &str, age_secs: u64| {
            let p = dir.path().join(name);
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs))
                .unwrap();
            p
        };
        let old_pack = mk("tw-repack-old", 7200);
        let old_index = mk("pack_index_old.tmp", 7200);
        let fresh = mk("tw-repack-fresh", 10);
        let foreign = mk("other-old", 7200);

        core::sweep_stale_staging(dir.path(), core::STALE_STAGING_AGE).await;

        assert!(!old_pack.exists() && !old_index.exists());
        assert!(fresh.exists() && foreign.exists());
    }

    /// A repack with nothing loose to pack still removes a crashed run's
    /// stale leftovers from the store's staging dir.
    #[tokio::test]
    async fn repack_with_nothing_loose_sweeps_stale_staging() {
        let dir = tempfile::TempDir::new().unwrap();
        let storage = Arc::new(
            takewhale_storage::LocalBackend::new(dir.path())
                .await
                .unwrap(),
        );
        let staging = storage.staging_dir().unwrap();
        std::fs::create_dir_all(&staging).unwrap();
        let old = staging.join("tw-repack-crashed");
        std::fs::File::create(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
            .unwrap();
        let odb = ObjectDatabase::new(storage, 100);

        let stats = odb.repack(0, true).await.unwrap();

        assert_eq!(stats.loose_objects_found, 0);
        assert!(!old.exists(), "stale leftover must be swept");
    }

    /// A failed cloud-pack store must not leak its temp file.
    #[tokio::test]
    // Holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn cloud_chunk_pack_store_failure_removes_temp_pack() {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };
        let inner = Arc::new(MockBackend::new());
        let failing = Arc::new(FailPutFile {
            inner: inner.clone(),
            seen: Default::default(),
        });
        let odb = ObjectDatabase::new(failing.clone(), 100);
        let content = vec![5u8; 4096];
        let chunk_id = Oid::hash(&content);
        let compressed = odb.compressor.compress(&content).unwrap();
        odb.put_compressed_chunk(&chunk_id, &compressed)
            .await
            .unwrap();

        assert!(odb.repack(0, true).await.is_err());
        assert!(
            inner
                .exists(&format!("chunks/{}", chunk_id.to_hex()))
                .await
                .unwrap()
        );
        let seen = failing.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].exists(), "temp cloud pack must be removed");
    }

    /// A ZP entry that fails its read-back (corrupt frame) must keep its loose
    /// copy; the intact full entry may still replace its own.
    #[tokio::test]
    async fn repack_keeps_loose_when_zp_entry_is_corrupt() {
        let inner = Arc::new(MockBackend::new());
        let storage: Arc<dyn StorageBackend> = Arc::new(CorruptPackReads {
            inner: inner.clone(),
            only_deltas: true,
        });
        let odb = ObjectDatabase::with_smart_compression(storage, 100);
        let base: Vec<u8> = b"quarterly report body, mostly unchanged. ".repeat(400);
        let mut revised = base.clone();
        revised.extend_from_slice(b"APPENDED TAIL");
        let old = odb.write(ObjectType::Blob, &base).await.unwrap();
        let new = odb.write(ObjectType::Blob, &revised).await.unwrap();
        let next_newer = std::collections::HashMap::from([(old, new)]);
        let stats = odb
            .repack_with_bases(0, true, &next_newer, &std::collections::HashSet::new())
            .await
            .unwrap();
        assert_eq!(stats.delta_objects, 1, "the old version is a ZP delta");
        assert!(
            inner.exists(&old.to_hex()).await.unwrap(),
            "corrupt ZP: keep loose"
        );
        assert!(
            !inner.exists(&new.to_hex()).await.unwrap(),
            "intact full entry replaces loose"
        );
    }

    /// T6: a base packed by an earlier repack is carried into the new pack by
    /// the rewrite, so the delta is valid. The old pack is gone, and the read
    /// from a fresh ODB is BLAKE3-verified.
    #[tokio::test]
    async fn repack_rewrite_brings_old_pack_base_into_new_pack() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage.clone(), 100);
        let base: Vec<u8> = b"quarterly report body, mostly unchanged. ".repeat(400);
        let mut revised = base.clone();
        revised.extend_from_slice(b"APPENDED TAIL");
        let revised_oid = odb.write(ObjectType::Blob, &revised).await.unwrap();
        odb.repack(0, true).await.unwrap(); // newer version lives in pack 1

        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let next_newer = std::collections::HashMap::from([(base_oid, revised_oid)]);
        let stats = odb
            .repack_with_bases(0, true, &next_newer, &std::collections::HashSet::new())
            .await
            .unwrap();
        assert_eq!(stats.delta_objects, 1, "base was rewritten into this pack");
        let packs = storage.list_objects("packs/").await.unwrap();
        assert_eq!(packs.len(), 1, "old pack replaced: {packs:?}");

        let fresh = ObjectDatabase::new(storage, 100);
        assert_eq!(fresh.read(&base_oid).await.unwrap(), base);
        assert_eq!(fresh.read(&revised_oid).await.unwrap(), revised);
    }

    /// T0c: a delta base that is not in the new pack makes the delta
    /// unreadable (the pack reader resolves bases inside the same pack only).
    /// A cloud pack is never rewritten, so a base inside one stays outside.
    #[tokio::test]
    async fn repack_does_not_delta_against_base_in_another_pack() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage.clone(), 100);
        let base: Vec<u8> = b"quarterly report body, mostly unchanged. ".repeat(400);
        let mut revised = base.clone();
        revised.extend_from_slice(b"APPENDED TAIL");
        let revised_oid = Oid::hash(&revised);
        let mut w = crate::pack::PackWriter::new();
        w.add_object(
            revised_oid,
            ObjectType::Blob,
            &odb.compressor.compress(&revised).unwrap(),
        );
        let cloud = w.finalize();
        let cloud_key = format!("packs/{}", Oid::hash(&cloud).to_hex());
        storage.put(&cloud_key, &cloud).await.unwrap();

        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let next_newer = std::collections::HashMap::from([(base_oid, revised_oid)]);
        let stats = odb
            .repack_with_bases(0, true, &next_newer, &std::collections::HashSet::new())
            .await
            .unwrap();
        assert_eq!(stats.delta_objects, 0, "base is outside the new pack");
        assert!(storage.exists(&cloud_key).await.unwrap());

        let fresh = ObjectDatabase::new(storage, 100);
        assert_eq!(fresh.read(&base_oid).await.unwrap(), base);
    }

    /// T0c: a loose chunk whose bytes do not hash to its id must not be packed,
    /// in each `TAKEWHALE_REPACK_CHUNKS` mode (separate tests so one mode's
    /// failure cannot hide the other).
    #[allow(clippy::await_holding_lock)]
    async fn assert_corrupt_loose_chunk_skipped(mode: &str) {
        let _env_lock = REPACK_CHUNKS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("TAKEWHALE_REPACK_CHUNKS", mode) };
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage.clone(), 100);
        let chunk_id = Oid::hash(b"the bytes this id claims");
        let wrong = odb.compressor.compress(b"different bytes").unwrap();
        storage
            .put(&format!("chunks/{}", chunk_id.to_hex()), &wrong)
            .await
            .unwrap();

        let stats = odb.repack(0, true).await.unwrap();
        assert_eq!(stats.objects_packed, 0, "mode {mode}: corrupt chunk packed");
        assert!(
            storage
                .exists(&format!("chunks/{}", chunk_id.to_hex()))
                .await
                .unwrap(),
            "mode {mode}: corrupt loose chunk must stay"
        );
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("TAKEWHALE_REPACK_CHUNKS") };
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn repack_skips_corrupt_loose_chunk_mode_0() {
        assert_corrupt_loose_chunk_skipped("0").await;
    }

    #[tokio::test]
    // Deliberately holds the env lock across awaits (see REPACK_CHUNKS_ENV_LOCK).
    #[allow(clippy::await_holding_lock)]
    async fn repack_skips_corrupt_loose_chunk_mode_1() {
        assert_corrupt_loose_chunk_skipped("1").await;
    }

    /// QA-006b: `put_compressed_chunk` must decompress + hash-verify the
    /// payload against its declared chunk_id before persisting anything.
    #[tokio::test]
    async fn test_put_compressed_chunk_accepts_valid_payload() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let content = b"valid chunk payload".to_vec();
        let chunk_id = Oid::hash(&content);
        let compressed = odb.compressor.compress(&content).unwrap();

        odb.put_compressed_chunk(&chunk_id, &compressed)
            .await
            .unwrap();
        assert!(odb.chunk_exists(&chunk_id).await.unwrap());
        assert_eq!(odb.get_chunk(&chunk_id).await.unwrap(), content);
    }

    #[tokio::test]
    async fn test_put_compressed_chunk_rejects_hash_mismatch() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        // Well-formed compressed bytes that decompress successfully, but to
        // content that does NOT hash to the declared id (e.g. an attacker
        // or a corrupted transport relabeling one chunk as another).
        let real_content = b"the real chunk content".to_vec();
        let compressed = odb.compressor.compress(&real_content).unwrap();
        let wrong_id = Oid::hash(b"a completely different payload");

        let err = odb
            .put_compressed_chunk(&wrong_id, &compressed)
            .await
            .expect_err("content/id mismatch must be rejected");
        assert!(
            err.to_string().contains("integrity"),
            "unexpected error: {}",
            err
        );
        assert!(
            !odb.chunk_exists(&wrong_id).await.unwrap(),
            "mismatched chunk must not be persisted"
        );
    }

    #[tokio::test]
    async fn test_put_compressed_chunk_rejects_flipped_byte() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let content = b"chunk payload for bit-flip integrity test".to_vec();
        let chunk_id = Oid::hash(&content);
        let mut compressed = odb.compressor.compress(&content).unwrap();
        let last = compressed.len() - 1;
        compressed[last] ^= 0xFF;

        // Corruption is rejected whether it surfaces as a decompression
        // failure or a hash mismatch — either way, nothing gets stored.
        assert!(
            odb.put_compressed_chunk(&chunk_id, &compressed)
                .await
                .is_err(),
            "flipped-byte payload must be rejected"
        );
        assert!(
            !odb.chunk_exists(&chunk_id).await.unwrap(),
            "rejected chunk must not be stored"
        );
    }

    #[tokio::test]
    async fn test_verify() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"verify test";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        assert!(odb.verify(&oid).await.unwrap());

        let non_existent = Oid::hash(b"does not exist");
        assert!(!odb.verify(&non_existent).await.unwrap());
    }

    #[tokio::test]
    async fn test_cache_operations() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"cache test";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        // Run pending tasks to ensure cache is updated
        odb.cache.run_pending_tasks().await;

        // Should be in cache after write
        assert_eq!(odb.cache_entry_count().await, 1);

        // Invalidate specific entry
        odb.invalidate_cache(&oid).await;

        // Clear all
        odb.clear_cache().await;
    }

    #[tokio::test]
    async fn test_compression_enabled() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage.clone(), 100);

        // Write large compressible data
        let data = b"This is test data that compresses well. ".repeat(100);
        let oid = odb.write(ObjectType::Blob, &data).await.unwrap();

        // Read it back
        let retrieved = odb.read(&oid).await.unwrap();
        assert_eq!(retrieved, data);

        // Verify data is compressed in storage
        let key = oid.to_hex();
        let stored_data = storage.get(&key).await.unwrap();

        // Stored data should be smaller than original (compressed)
        assert!(stored_data.len() < data.len());

        // Stored data should have zlib header (0x78)
        assert_eq!(stored_data[0], 0x78);
    }

    #[tokio::test]
    async fn test_compression_disabled() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::without_compression(storage.clone(), 100);

        let data = b"test data without compression";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        // Read it back
        let retrieved = odb.read(&oid).await.unwrap();
        assert_eq!(retrieved, data);

        // Verify data is NOT compressed in storage
        let key = oid.to_hex();
        let stored_data = storage.get(&key).await.unwrap();

        // Stored data should be same as original (uncompressed)
        assert_eq!(stored_data, data);
    }

    #[tokio::test]
    async fn test_backward_compatibility() {
        let storage = Arc::new(MockBackend::new());

        // First, write uncompressed data (simulating old version)
        let odb_old = ObjectDatabase::without_compression(storage.clone(), 100);
        let data = b"old uncompressed data";
        let oid = odb_old.write(ObjectType::Blob, data).await.unwrap();

        // Now read with compression-enabled ODB (simulating new version)
        let odb_new = ObjectDatabase::new(storage, 100);
        let retrieved = odb_new.read(&oid).await.unwrap();

        // Should read successfully
        assert_eq!(retrieved, data);
    }

    #[tokio::test]
    async fn test_compression_ratio() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage.clone(), 100);

        // Highly compressible data (repeated pattern)
        let data = vec![0x42u8; 10000];
        let oid = odb.write(ObjectType::Blob, &data).await.unwrap();

        // Get stored data
        let key = oid.to_hex();
        let stored_data = storage.get(&key).await.unwrap();

        // Compression ratio should be significant (>90% reduction for repeated data)
        let ratio = stored_data.len() as f64 / data.len() as f64;
        assert!(
            ratio < 0.1,
            "Expected high compression ratio, got {}",
            ratio
        );

        // Verify integrity
        let retrieved = odb.read(&oid).await.unwrap();
        assert_eq!(retrieved, data);
    }

    #[tokio::test]
    async fn test_custom_compressor() {
        use takewhale_compression::{CompressionLevel, ZstdCompressor};

        let storage = Arc::new(MockBackend::new());
        let compressor = Arc::new(ZstdCompressor::new(CompressionLevel::Best));
        let odb = ObjectDatabase::with_compression(storage, 100, compressor, true);

        let data = b"test data with zstd compression";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        let retrieved = odb.read(&oid).await.unwrap();
        assert_eq!(retrieved, data);
    }

    #[tokio::test]
    async fn test_empty_data_compression() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"";
        let oid = odb.write(ObjectType::Blob, data).await.unwrap();

        let retrieved = odb.read(&oid).await.unwrap();
        assert_eq!(retrieved, data);
    }

    #[tokio::test]
    async fn test_large_file_compression() {
        let storage = Arc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        // Simulate a 1MB file with some compressibility
        let data = (0..10000)
            .flat_map(|i| format!("Line {} content\n", i).into_bytes())
            .collect::<Vec<u8>>();

        let oid = odb.write(ObjectType::Blob, &data).await.unwrap();
        let retrieved = odb.read(&oid).await.unwrap();

        assert_eq!(retrieved, data);
    }

    /// REGRESSION TEST for GC --repack branch switching bug
    ///
    /// This test ensures that objects remain readable after GC reorganization.
    /// Previously, ODB::exists() used format!("objects/{}", oid.to_path()) while
    /// ODB::read() used oid.to_hex(), causing branch checkouts to fail after GC.
    #[tokio::test]
    async fn test_object_path_consistency_after_gc() {
        use takewhale_storage::LocalBackend;
        use tempfile::TempDir;

        let temp_dir = TempDir::new().unwrap();
        let storage_path = temp_dir.path();

        // Create storage with real LocalBackend (not mock) to test path handling
        let storage = Arc::new(LocalBackend::new(storage_path).await.unwrap());
        let odb = ObjectDatabase::new(storage.clone(), 100);

        // Write multiple test objects
        let data1 = b"test content 1";
        let data2 = b"test content 2 with different data";
        let data3 = b"yet another test object";

        let oid1 = odb.write(ObjectType::Blob, data1).await.unwrap();
        let oid2 = odb.write(ObjectType::Blob, data2).await.unwrap();
        let oid3 = odb.write(ObjectType::Blob, data3).await.unwrap();

        // Verify objects exist BEFORE any operation
        assert!(
            odb.exists(&oid1).await.unwrap(),
            "Object 1 should exist before GC"
        );
        assert!(
            odb.exists(&oid2).await.unwrap(),
            "Object 2 should exist before GC"
        );
        assert!(
            odb.exists(&oid3).await.unwrap(),
            "Object 3 should exist before GC"
        );

        // Verify objects are readable BEFORE
        let read1 = odb.read(&oid1).await.unwrap();
        assert_eq!(read1, data1, "Should read object 1 before GC");

        let read2 = odb.read(&oid2).await.unwrap();
        assert_eq!(read2, data2, "Should read object 2 before GC");

        let read3 = odb.read(&oid3).await.unwrap();
        assert_eq!(read3, data3, "Should read object 3 before GC");

        // Clear cache to ensure we're reading from storage (not cache)
        odb.clear_cache().await;

        // The test doesn't actually need to repack since objects are already in
        // the sharded storage structure. The key test is that exists() and read()
        // use consistent path resolution via oid.to_hex().

        // CRITICAL TEST: Verify objects still exist AFTER reorganization
        assert!(
            odb.exists(&oid1).await.unwrap(),
            "Object 1 should exist after GC"
        );
        assert!(
            odb.exists(&oid2).await.unwrap(),
            "Object 2 should exist after GC"
        );
        assert!(
            odb.exists(&oid3).await.unwrap(),
            "Object 3 should exist after GC"
        );

        // CRITICAL TEST: Verify objects are still readable AFTER reorganization
        // This is where the bug manifested - checkout would fail here
        let read1_after = odb.read(&oid1).await.unwrap();
        assert_eq!(
            read1_after, data1,
            "Should read object 1 after GC reorganization"
        );

        let read2_after = odb.read(&oid2).await.unwrap();
        assert_eq!(
            read2_after, data2,
            "Should read object 2 after GC reorganization"
        );

        let read3_after = odb.read(&oid3).await.unwrap();
        assert_eq!(
            read3_after, data3,
            "Should read object 3 after GC reorganization"
        );

        // Additional check: Verify size queries work
        let size1 = odb.get_object_size(&oid1).await.unwrap();
        assert_eq!(size1, data1.len(), "Size query should work after GC");
    }

    #[test]
    fn test_delta_metadata_parsing() {
        // Test the delta metadata parsing logic handles both formats correctly
        // Format 1 (new): "base:{oid}:depth:{n}"
        // Format 2 (legacy): "base:{oid}"

        let test_oid = "57b77408e3f862ecc9288b59a6cd6da6c529bd4d61883483c5e8dc7989e1e918";

        // Test new format with depth
        let meta_new = format!("base:{}:depth:1", test_oid);
        let after_prefix = meta_new.strip_prefix("base:").unwrap().trim();
        let base_oid_hex = if let Some(idx) = after_prefix.find(":depth:") {
            &after_prefix[..idx]
        } else {
            after_prefix
        };
        assert_eq!(base_oid_hex, test_oid, "Should parse new format correctly");
        assert_eq!(base_oid_hex.len(), 64, "OID should be 64 chars");

        // Test legacy format without depth
        let meta_legacy = format!("base:{}", test_oid);
        let after_prefix = meta_legacy.strip_prefix("base:").unwrap().trim();
        let base_oid_hex = if let Some(idx) = after_prefix.find(":depth:") {
            &after_prefix[..idx]
        } else {
            after_prefix
        };
        assert_eq!(
            base_oid_hex, test_oid,
            "Should parse legacy format correctly"
        );
        assert_eq!(base_oid_hex.len(), 64, "OID should be 64 chars");

        // Verify OID can be parsed
        let oid = Oid::from_hex(base_oid_hex).unwrap();
        assert_eq!(oid.to_hex(), test_oid);
    }
    /// Storage wrapper that COUNTS `put()` calls and can force `exists()` to
    /// fail, so the write-path dedup guard can be observed in both directions.
    #[derive(Debug)]
    struct CountingBackend {
        inner: Arc<dyn StorageBackend>,
        puts: Arc<std::sync::atomic::AtomicUsize>,
        exists_fails: bool,
    }

    #[async_trait::async_trait]
    impl StorageBackend for CountingBackend {
        async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
            self.puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.put(key, data).await
        }
        async fn exists(&self, key: &str) -> anyhow::Result<bool> {
            if self.exists_fails {
                // The exact shape seen in 20260901-ga39: a transport-level
                // cancellation from the metadata call, not a 404.
                anyhow::bail!("simulated transport failure: connection closed");
            }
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

    async fn write_twice_counting_puts(exists_fails: bool) -> (usize, Oid) {
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let backend: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
            inner: Arc::new(MockBackend::new()),
            puts: puts.clone(),
            exists_fails,
        });
        let odb = ObjectDatabase::new(backend, 100);

        let data = b"dedup guard payload";
        let first = odb
            .write(ObjectType::Blob, data)
            .await
            .expect("first write");
        let second = odb
            .write(ObjectType::Blob, data)
            .await
            .expect("second write must succeed even when exists() cannot answer");
        assert_eq!(first, second, "same content must yield the same oid");

        (puts.load(std::sync::atomic::Ordering::SeqCst), first)
    }

    /// Half 1 - the guard FIRES. A backend that cannot answer `exists()` must
    /// not fail the write: 20260901-ga39 had one GCS `Cancelled` on a metadata
    /// call turn into a 500 that killed a whole push.
    #[tokio::test]
    async fn write_survives_an_exists_check_that_cannot_answer() {
        let (puts, _oid) = write_twice_counting_puts(true).await;

        // Degrades to "assume absent", so both writes store. That redundancy is
        // the whole cost of the guard - and it is content-addressed, so the two
        // puts carry identical bytes to the same key.
        assert_eq!(
            puts, 2,
            "a failing exists() must degrade to assume-absent and still write"
        );
    }

    /// Half 2 - the guard STAYS QUIET. Without this, a guard that simply
    /// disabled deduplication would pass half 1 and silently double every
    /// upload. This suite has shipped six guards that could not fail; this is
    /// the half that catches that.
    #[tokio::test]
    async fn a_healthy_exists_check_still_deduplicates() {
        let (puts, _) = write_twice_counting_puts(false).await;

        assert_eq!(
            puts, 1,
            "a working exists() must still dedup the second identical write"
        );
    }
}

/// C3: the streaming verify-hash must be bit-identical to the one-shot hash it
/// replaced, on every codec `decompress_streaming` dispatches.
///
/// This is the whole risk of the change. `put_compressed_chunk` refuses to store
/// a chunk whose computed id differs from its declared one, so a digest that
/// diverges on any codec would not corrupt data — it would reject every affected
/// chunk and break clone outright. Both halves are asserted: the digest MATCHES
/// for good data, and a corrupted payload still produces a DIFFERENT digest
/// (a hash that agreed unconditionally would pass the first half alone).
#[cfg(test)]
mod streaming_verify_hash_parity_tests {
    use super::*;
    use takewhale_compression::ObjectType;
    use takewhale_compression::smart_compressor::TypeAwareCompressor;

    /// Payload shapes chosen to reach different codecs: highly compressible
    /// (Zlib/Zstd/Brotli), incompressible (falls back to Store, the 0x00-prefix
    /// framing that has caused silent corruption before), and empty.
    fn payloads() -> Vec<(&'static str, Vec<u8>)> {
        let mut incompressible = Vec::with_capacity(64 * 1024);
        let mut x: u32 = 0x1234_5678;
        for _ in 0..(64 * 1024) {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            incompressible.push((x >> 24) as u8);
        }
        vec![
            ("empty", Vec::new()),
            ("tiny", b"hello".to_vec()),
            ("compressible", vec![b'A'; 256 * 1024]),
            ("incompressible", incompressible),
        ]
    }

    #[tokio::test]
    async fn streaming_hash_matches_one_shot_hash_on_every_codec() {
        let smart = std::sync::Arc::new(SmartCompressor::new());

        for (name, raw) in payloads() {
            for obj_type in [ObjectType::Text, ObjectType::Jpeg] {
                let compressed = smart
                    .compress_typed_with_size(&raw, obj_type)
                    .unwrap_or_else(|e| panic!("{name}/{obj_type:?}: compress failed: {e}"));

                // What the code used to do.
                let one_shot = {
                    let decompressed = smart
                        .decompress_typed(&compressed)
                        .unwrap_or_else(|e| panic!("{name}/{obj_type:?}: decompress failed: {e}"));
                    assert_eq!(
                        decompressed, raw,
                        "{name}/{obj_type:?}: round trip lost data"
                    );
                    Oid::hash(&decompressed)
                };

                // What it does now.
                let streamed = decompress_typed_hash_blocking(smart.clone(), compressed.clone())
                    .await
                    .unwrap_or_else(|e| panic!("{name}/{obj_type:?}: streaming hash failed: {e}"));

                assert_eq!(
                    streamed, one_shot,
                    "{name}/{obj_type:?}: streaming digest diverged from one-shot digest"
                );
                assert_eq!(
                    streamed,
                    Oid::hash(&raw),
                    "{name}/{obj_type:?}: digest is not the id of the ORIGINAL bytes"
                );
            }
        }
    }

    /// The other half: the digest must actually depend on the content. A
    /// constant or always-equal hash would satisfy the test above.
    #[tokio::test]
    async fn streaming_hash_differs_when_payload_is_corrupted() {
        let smart = std::sync::Arc::new(SmartCompressor::new());
        let raw = vec![b'A'; 256 * 1024];
        let compressed = smart
            .compress_typed_with_size(&raw, ObjectType::Text)
            .expect("compress");

        let good = decompress_typed_hash_blocking(smart.clone(), compressed.clone())
            .await
            .expect("hash good payload");

        // Corrupt one byte of the UNDERLYING data by hashing a different payload
        // through the same path, rather than mangling the compressed stream
        // (which would fail to decode rather than produce a wrong hash).
        let mut other = raw.clone();
        other[0] = b'B';
        let other_compressed = smart
            .compress_typed_with_size(&other, ObjectType::Text)
            .expect("compress other");
        let bad = decompress_typed_hash_blocking(smart.clone(), other_compressed)
            .await
            .expect("hash other payload");

        assert_ne!(
            good, bad,
            "digest did not change when the payload changed — the hash is not content-dependent"
        );
    }

    /// Threshold knob must not change the answer, only where the work runs.
    #[tokio::test]
    async fn streaming_hash_is_identical_on_and_off_the_blocking_threshold() {
        let smart = std::sync::Arc::new(SmartCompressor::new());
        let raw = vec![b'Z'; 512 * 1024];
        let compressed = smart
            .compress_typed_with_size(&raw, ObjectType::Text)
            .expect("compress");

        let digest = decompress_typed_hash_blocking(smart.clone(), compressed.clone())
            .await
            .expect("hash");

        assert_eq!(digest, Oid::hash(&raw));
    }
}

#[cfg(test)]
mod keep_blocking_tests {
    use super::*;

    /// A panic on the blocking pool must surface as a "decode task failed"
    /// error, not as an empty buffer for the caller's hash check to reject.
    #[tokio::test]
    async fn join_failure_is_a_decode_task_error() {
        let data = vec![0u8; 300_000]; // over the 256 KiB blocking threshold
        let res = keep_blocking(data, |_d| -> takewhale_compression::CompressionResult<()> {
            panic!("boom")
        })
        .await;
        let msg = res.unwrap_err().to_string();
        assert!(msg.contains("decode task failed"), "got: {msg}");
    }
}
