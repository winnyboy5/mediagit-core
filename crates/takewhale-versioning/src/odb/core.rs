// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;
use std::collections::{HashMap, HashSet};

/// `TAKEWHALE_REPACK_CHUNKS` — gate for consolidating loose chunks into
/// Track-F-style cloud packs during `gc --repack` (GA I9). Default enabled;
/// `0` reproduces the pre-I9 behavior exactly (loose chunks folded into the
/// same monolithic `PackWriter` pack as loose objects, no JSONL manifest).
fn repack_chunks_cloud_enabled() -> bool {
    std::env::var("TAKEWHALE_REPACK_CHUNKS")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
        .map(|v| v != 0)
        .unwrap_or(true)
}

// ST-4: the caps used by chunk repacking are the same ones `PackBuilder`
// (takewhale-protocol, F1-F11 push path) uses, so a repacked repo's packs look
// like ones produced by a normal push. Both now read the single clamped
// definition in `crate::pack` rather than parsing the env var separately.
use crate::pack::{
    pack_bytes_cap as repack_pack_bytes_cap, pack_chunks_cap as repack_pack_chunks_cap,
};
use takewhale_compression::EncryptionKey;

/// Whether this process holds an at-rest encryption key (DC-7).
fn process_key_is_set() -> bool {
    takewhale_compression::process_key().is_some()
}

/// A `SmartCompressor` whenever the process is keyed, otherwise `None`.
///
/// At-rest encryption is applied by `SmartCompressor`, and only on the
/// compression path. An `ObjectDatabase` built *without* one therefore writes
/// **plaintext** — silently, into a repository whose owner ran
/// `takewhale key init`. The process-global key (DC-7 D3) makes every
/// `SmartCompressor::new()` site pick the key up automatically, but it can do
/// nothing about a database that has no smart compressor at all.
///
/// No production call site builds one today — every one uses
/// `with_smart_compression` or `with_optimizations` — so this closes a latent
/// trap rather than a live bug. It is guarded here instead of left to
/// convention because the "ODB bypass" class (a path that skips the shared
/// entry point) has recurred six-plus times in this codebase, and this
/// instance would fail in the worst possible direction: quietly, and only for
/// the users who explicitly asked for encryption.
///
/// With no key set — the norm — this returns `None` and every constructor
/// behaves exactly as before, so unencrypted output stays byte-identical.
fn sealing_compressor_if_keyed() -> Option<Arc<SmartCompressor>> {
    process_key_is_set().then(|| Arc::new(SmartCompressor::new()))
}

impl ObjectDatabase {
    pub fn new(storage: Arc<dyn StorageBackend>, cache_capacity: u64) -> Self {
        info!(
            capacity = cache_capacity,
            compression = "zlib (Git-compatible)",
            delta = true,
            "Creating ObjectDatabase with LRU cache and delta encoding"
        );

        Self {
            storage,
            cache: Cache::builder()
                .max_capacity(super::cache_max_bytes())
                .weigher(|_key: &Oid, value: &Arc<Vec<u8>>| -> u32 {
                    value.len().try_into().unwrap_or(u32::MAX)
                })
                .build(),
            metrics: Arc::new(RwLock::new(OdbMetrics::new())),
            compressor: Arc::new(ZlibCompressor::default_level()),
            compression_enabled: true,
            smart_compressor: sealing_compressor_if_keyed(),
            chunk_strategy: None,
            cdc_seed: 0,
            delta_enabled: true, // ✅ CRITICAL FIX: Enable delta compression by default for storage savings
            similarity_detector: Arc::new(RwLock::new(crate::similarity::SimilarityDetector::new(
                crate::similarity::MAX_SIMILARITY_CANDIDATES,
            ))),
            base_chunk_cache: build_base_chunk_cache(),
            delta_written_pairs: Arc::new(Mutex::new(crate::odb::DeltaGraph::default())),
            pack_membership: Arc::new(RwLock::new(None)),
            decode_budget: chunks::InflightBudget::new(DECODE_BUDGET_BYTES),
            fetcher: super::promised::process_fetcher(),
        }
    }

    /// Create a new ObjectDatabase with custom compression settings
    ///
    /// # Arguments
    ///
    /// * `storage` - Storage backend implementation
    /// * `cache_capacity` - Maximum number of objects to cache in memory
    /// * `compressor` - Custom compression implementation
    /// * `compression_enabled` - Enable/disable compression
    pub fn with_compression(
        storage: Arc<dyn StorageBackend>,
        cache_capacity: u64,
        compressor: Arc<dyn Compressor>,
        compression_enabled: bool,
    ) -> Self {
        info!(
            capacity = cache_capacity,
            compression_enabled = compression_enabled,
            "Creating ObjectDatabase with custom compression"
        );

        Self {
            storage,
            cache: Cache::builder()
                .max_capacity(super::cache_max_bytes())
                .weigher(|_key: &Oid, value: &Arc<Vec<u8>>| -> u32 {
                    value.len().try_into().unwrap_or(u32::MAX)
                })
                .build(),
            metrics: Arc::new(RwLock::new(OdbMetrics::new())),
            compressor,
            // A caller-supplied `false` cannot be honoured while a process key
            // is set: see `sealing_compressor_if_keyed`, sealing only happens
            // through the compression path.
            compression_enabled: compression_enabled || process_key_is_set(),
            smart_compressor: sealing_compressor_if_keyed(),
            chunk_strategy: None,
            cdc_seed: 0,
            delta_enabled: true, // ✅ Enable delta compression for storage savings
            similarity_detector: Arc::new(RwLock::new(crate::similarity::SimilarityDetector::new(
                crate::similarity::MAX_SIMILARITY_CANDIDATES,
            ))),
            base_chunk_cache: build_base_chunk_cache(),
            delta_written_pairs: Arc::new(Mutex::new(crate::odb::DeltaGraph::default())),
            pack_membership: Arc::new(RwLock::new(None)),
            decode_budget: chunks::InflightBudget::new(DECODE_BUDGET_BYTES),
            fetcher: super::promised::process_fetcher(),
        }
    }

    /// Create ObjectDatabase with smart compression (type-aware)
    pub fn with_smart_compression(storage: Arc<dyn StorageBackend>, cache_capacity: u64) -> Self {
        info!(
            capacity = cache_capacity,
            compression = "smart (type-aware)",
            delta = true,
            "Creating ObjectDatabase with smart compression and delta encoding"
        );

        Self {
            storage,
            cache: Cache::builder()
                .max_capacity(super::cache_max_bytes())
                .weigher(|_key: &Oid, value: &Arc<Vec<u8>>| -> u32 {
                    value.len().try_into().unwrap_or(u32::MAX)
                })
                .build(),
            metrics: Arc::new(RwLock::new(OdbMetrics::new())),
            compressor: Arc::new(ZlibCompressor::default_level()),
            compression_enabled: true,
            smart_compressor: Some(Arc::new(SmartCompressor::new())),
            chunk_strategy: None,
            cdc_seed: 0,
            delta_enabled: true, // ✅ CRITICAL FIX: Enable delta compression for 70-90% storage savings
            similarity_detector: Arc::new(RwLock::new(crate::similarity::SimilarityDetector::new(
                crate::similarity::MAX_SIMILARITY_CANDIDATES,
            ))),
            base_chunk_cache: build_base_chunk_cache(),
            delta_written_pairs: Arc::new(Mutex::new(crate::odb::DeltaGraph::default())),
            pack_membership: Arc::new(RwLock::new(None)),
            decode_budget: chunks::InflightBudget::new(DECODE_BUDGET_BYTES),
            fetcher: super::promised::process_fetcher(),
        }
    }

    /// Seal every object this database writes under `key`, and open what it
    /// reads back with it.
    ///
    /// This is the server's only way in. The process-global key
    /// (`crate::process_key`) is bound to a single repo root and is therefore
    /// structurally unusable in a process serving many repositories, so the
    /// server carries the key per repo and hands it here instead.
    ///
    /// `None` is a no-op, which is what keeps the unencrypted path byte-for-byte
    /// what it was: an unkeyed compressor writes exactly what it wrote before
    /// DC-7 existed.
    pub fn with_at_rest_key(mut self, key: Option<EncryptionKey>) -> Self {
        if let Some(key) = key {
            self.smart_compressor = Some(Arc::new(SmartCompressor::new().with_key(key)));
            self.compression_enabled = true;
        }
        self
    }

    /// Does this database seal what it writes?
    ///
    /// Used by the server to catch a cached database whose key state no longer
    /// matches the repository on disk — a mismatch there means either plaintext
    /// written to an encrypted repo or unreadable objects, so it is an error
    /// rather than something to silently correct.
    pub fn is_at_rest_encrypted(&self) -> bool {
        self.smart_compressor
            .as_ref()
            .is_some_and(|c| c.is_encrypted())
    }

    /// Create ObjectDatabase with full optimization features
    pub fn with_optimizations(
        storage: Arc<dyn StorageBackend>,
        cache_capacity: u64,
        chunk_strategy: Option<ChunkStrategy>,
        delta_enabled: bool,
        cdc_seed: u64,
    ) -> Self {
        info!(
            capacity = cache_capacity,
            chunking = chunk_strategy.is_some(),
            delta = delta_enabled,
            "Creating ObjectDatabase with full optimizations"
        );

        Self {
            storage,
            cache: Cache::builder()
                .max_capacity(super::cache_max_bytes())
                .weigher(|_key: &Oid, value: &Arc<Vec<u8>>| -> u32 {
                    value.len().try_into().unwrap_or(u32::MAX)
                })
                .build(),
            metrics: Arc::new(RwLock::new(OdbMetrics::new())),
            compressor: Arc::new(ZlibCompressor::default_level()),
            compression_enabled: true,
            smart_compressor: Some(Arc::new(SmartCompressor::new())),
            chunk_strategy,
            cdc_seed,
            delta_enabled,
            similarity_detector: Arc::new(RwLock::new(crate::similarity::SimilarityDetector::new(
                crate::similarity::MAX_SIMILARITY_CANDIDATES,
            ))),
            base_chunk_cache: build_base_chunk_cache(),
            delta_written_pairs: Arc::new(Mutex::new(crate::odb::DeltaGraph::default())),
            pack_membership: Arc::new(RwLock::new(None)),
            decode_budget: chunks::InflightBudget::new(DECODE_BUDGET_BYTES),
            fetcher: super::promised::process_fetcher(),
        }
    }

    /// Create a new ObjectDatabase without compression
    ///
    /// Useful for testing or when compression is handled externally.
    pub fn without_compression(storage: Arc<dyn StorageBackend>, cache_capacity: u64) -> Self {
        info!(
            capacity = cache_capacity,
            "Creating ObjectDatabase without compression"
        );

        Self {
            storage,
            cache: Cache::builder()
                .max_capacity(super::cache_max_bytes())
                .weigher(|_key: &Oid, value: &Arc<Vec<u8>>| -> u32 {
                    value.len().try_into().unwrap_or(u32::MAX)
                })
                .build(),
            metrics: Arc::new(RwLock::new(OdbMetrics::new())),
            compressor: Arc::new(ZlibCompressor::default_level()),
            // `without_compression` stores raw bytes, which for a keyed
            // process would mean storing PLAINTEXT. Encryption outranks the
            // caller's compression preference.
            compression_enabled: process_key_is_set(),
            smart_compressor: sealing_compressor_if_keyed(),
            chunk_strategy: None,
            cdc_seed: 0,
            delta_enabled: false,
            similarity_detector: Arc::new(RwLock::new(crate::similarity::SimilarityDetector::new(
                crate::similarity::MAX_SIMILARITY_CANDIDATES,
            ))),
            base_chunk_cache: build_base_chunk_cache(),
            delta_written_pairs: Arc::new(Mutex::new(crate::odb::DeltaGraph::default())),
            pack_membership: Arc::new(RwLock::new(None)),
            decode_budget: chunks::InflightBudget::new(DECODE_BUDGET_BYTES),
            fetcher: super::promised::process_fetcher(),
        }
    }

    /// Read a reachability bitmap (`bitmaps/<oid>.bitmap`) by its storage key.
    ///
    /// Raw passthrough: bitmaps live outside the content-addressed object
    /// model (keyed by commit OID, not by a hash of their own bytes), so
    /// they don't go through `exists()`/pack-membership like objects do.
    pub async fn get_bitmap(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        let raw = self.storage.get(key).await?;
        match &self.smart_compressor {
            Some(c) => Ok(c.open_bytes(&raw)?.into_owned()),
            None => Ok(raw),
        }
    }

    /// Store a reachability bitmap at the given storage key.
    /// Sealed in an encrypted repository. A bitmap is a map of the object
    /// graph; leaving it in the clear says who points at what, which is most
    /// of what the objects were hiding.
    pub async fn put_bitmap(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        match &self.smart_compressor {
            Some(c) => self.storage.put(key, &c.seal_bytes(data.to_vec())?).await,
            None => self.storage.put(key, data).await,
        }
    }

    /// Delete a reachability bitmap at the given storage key.
    pub async fn delete_bitmap(&self, key: &str) -> anyhow::Result<()> {
        self.storage.delete(key).await
    }

    /// Write an object to the database
    ///
    /// Computes the BLAKE3 hash of the content and stores it if not already present.
    /// Automatic deduplication: identical content returns the same OID without re-storing.
    ///
    /// # Arguments
    ///
    /// * `obj_type` - Type of the object (Blob, Tree, or Commit)
    /// * `data` - Object content
    ///
    /// # Returns
    ///
    /// The OID (BLAKE3 hash) of the object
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
    ///
    /// let data = b"file content";
    /// let oid = odb.write(ObjectType::Blob, data).await?;
    /// println!("Stored object: {}", oid);
    /// # Ok(())
    /// # }
    /// ```
    /// `exists()` for the write-path dedup check, degrading to "absent" when the
    /// backend cannot answer.
    ///
    /// WHY. This check is an OPTIMISATION - it skips re-uploading bytes that are
    /// already there - not a correctness gate. Propagating its error made one
    /// transient metadata hiccup fail an entire push: in 20260901-ga39 a single
    /// GCS `get_object` returned `Cancelled` ("connection closed") after its 3
    /// retry attempts, and `POST /objects/pack` answered 500 and killed a
    /// multi-thousand-object push that was otherwise fine.
    ///
    /// Assuming ABSENT is the safe direction. Keys here are content-addressed
    /// (`oid.to_hex()`), so the worst case is re-writing identical bytes to the
    /// same key - idempotent, costing one redundant upload.
    ///
    /// This cannot mask a genuinely broken backend: the write that follows goes
    /// to the same storage, so a real outage still fails loudly one line later.
    /// What it stops is a *metadata* blip taking down a *data* transfer.
    ///
    /// NOT used by `delete_object`: there a failed `exists()` means we cannot
    /// tell whether a delete is needed, and assuming absent would silently skip
    /// it. That call keeps propagating its error.
    async fn exists_for_dedup(&self, key: &str) -> bool {
        match self.storage.exists(key).await {
            Ok(present) => present,
            Err(e) => {
                tracing::warn!(
                    key = %key,
                    err = ?e,
                    "dedup existence check failed; assuming the object is absent and \
                     writing it. This costs one redundant upload, not the push."
                );
                false
            }
        }
    }

    pub async fn write(&self, obj_type: ObjectType, data: &[u8]) -> anyhow::Result<Oid> {
        // Delegate to smart-compression path when available.
        // write_with_path with an empty filename falls back to magic-byte type detection,
        // giving every object the correct per-format strategy instead of Zstd Default.
        if self.smart_compressor.is_some() {
            return Box::pin(self.write_with_path(obj_type, data, "")).await;
        }

        // Compute OID from UNCOMPRESSED content (Git compatibility)
        let oid = Oid::hash(data);

        debug!(
            oid = %oid,
            obj_type = %obj_type,
            size = data.len(),
            compressed = self.compression_enabled,
            "Writing object"
        );

        // Build storage key (LocalBackend will handle sharding)
        let key = oid.to_hex();

        // Check if object already exists (deduplication).
        // Degrades to "absent" on a transient backend error - see exists_for_dedup.
        let exists = self.exists_for_dedup(&key).await;

        if exists {
            debug!(oid = %oid, "Object already exists (deduplicated)");
            // Update metrics for duplicate write
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, false);
        } else {
            // Compress data if enabled
            let storage_data = if self.compression_enabled {
                let compressed = self
                    .compressor
                    .compress(data)
                    .map_err(|e| anyhow::anyhow!("Compression failed: {}", e))?;

                debug!(
                    oid = %oid,
                    original_size = data.len(),
                    compressed_size = compressed.len(),
                    ratio = compressed.len() as f64 / data.len() as f64,
                    "Compressed object"
                );

                compressed
            } else {
                data.to_vec()
            };

            // Store object (compressed or raw)
            self.storage.put_new(&key, &storage_data).await?;

            info!(
                oid = %oid,
                original_size = data.len(),
                storage_size = storage_data.len(),
                compressed = self.compression_enabled,
                "Stored new object"
            );

            // Update metrics for new write
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, true);
        }

        // Cache the UNCOMPRESSED object for future reads (skip large objects)
        self.cache_result(oid, data).await;

        Ok(oid)
    }

    /// Write an object with smart compression based on filename
    ///
    /// Automatically detects file type and applies optimal compression strategy.
    /// Falls back to standard write if smart compression is not enabled.
    ///
    /// # Arguments
    ///
    /// * `obj_type` - Type of the object (Blob, Tree, or Commit)
    /// * `data` - Object content
    /// * `filename` - Filename for type detection (can be empty)
    ///
    /// # Returns
    ///
    /// The OID (BLAKE3 hash) of the object
    pub async fn write_with_path(
        &self,
        obj_type: ObjectType,
        data: &[u8],
        filename: &str,
    ) -> anyhow::Result<Oid> {
        // If smart compression is not enabled, fall back to standard write
        if self.smart_compressor.is_none() {
            return self.write(obj_type, data).await;
        }

        // Compute OID from UNCOMPRESSED content (Git compatibility)
        let oid = Oid::hash(data);

        // Detect file type for smart compression
        let compression_type = if !filename.is_empty() {
            CompressionObjectType::from_path(filename)
        } else {
            CompressionObjectType::from_magic_bytes(data)
        };

        debug!(
            oid = %oid,
            obj_type = %obj_type,
            filename = filename,
            detected_type = ?compression_type,
            size = data.len(),
            "Writing object with smart compression"
        );

        // Build storage key
        let key = oid.to_hex();

        // Check if object already exists (deduplication).
        // Degrades to "absent" on a transient backend error - see exists_for_dedup.
        let exists = self.exists_for_dedup(&key).await;

        if exists {
            debug!(oid = %oid, "Object already exists (deduplicated)");
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, false);
        } else {
            // Use smart compressor with size-aware strategy
            let storage_data = if let Some(smart_comp) = &self.smart_compressor {
                let compressed = smart_comp
                    .compress_typed_with_size(data, compression_type)
                    .map_err(|e| anyhow::anyhow!("Smart compression failed: {}", e))?;

                debug!(
                    oid = %oid,
                    original_size = data.len(),
                    compressed_size = compressed.len(),
                    ratio = compressed.len() as f64 / data.len() as f64,
                    file_type = ?compression_type,
                    "Smart compressed object"
                );

                compressed
            } else {
                // Fallback to standard compression
                self.compressor
                    .compress(data)
                    .map_err(|e| anyhow::anyhow!("Compression failed: {}", e))?
            };

            // Store object
            self.storage.put_new(&key, &storage_data).await?;

            info!(
                oid = %oid,
                original_size = data.len(),
                storage_size = storage_data.len(),
                file_type = ?compression_type,
                "Stored new object with smart compression"
            );

            // Update metrics
            let mut metrics = self.metrics.write().await;
            metrics.record_write(data.len() as u64, true);
        }

        // Cache the UNCOMPRESSED object (skip large objects)
        self.cache_result(oid, data).await;

        Ok(oid)
    }

    /// Check if an object exists in the database
    ///
    /// Checks cache first for efficiency, then queries storage.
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
    /// # let oid = odb.write(ObjectType::Blob, b"data").await?;
    ///
    /// if odb.exists(&oid).await? {
    ///     println!("Object exists");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn exists(&self, oid: &Oid) -> anyhow::Result<bool> {
        // Check cache first
        if self.cache.get(oid).await.is_some() {
            return Ok(true);
        }

        // Check for regular loose object
        // CRITICAL FIX: Use oid.to_hex() for consistency with read() and write()
        // LocalBackend::object_path() automatically adds "objects/" prefix and sharding
        // This ensures compatibility with both pre-GC and post-GC reorganized object paths
        let key = oid.to_hex();
        if self.storage.exists(&key).await? {
            return Ok(true);
        }

        // Also check for chunked object (stored as manifest + chunks)
        let manifest_key = format!("manifests/{}", oid.to_hex());
        if self.storage.exists(&manifest_key).await? {
            return Ok(true);
        }

        // Delta-stored object (`deltas/<oid>` + `.meta`): `read` reconstructs
        // it, so it exists. One metadata probe; no reconstruction.
        let delta_meta_key = format!("deltas/{}.meta", oid.to_hex());
        if self.storage.exists(&delta_meta_key).await? {
            return Ok(true);
        }

        // Also check pack membership: `gc --repack` bundles loose objects
        // into a pack and (with remove_loose) deletes the loose copy, so a
        // miss above doesn't mean "we don't have it" — it may live only in
        // a pack now. Mirrors `chunk_exists()`'s union semantics.
        self.ensure_pack_membership_loaded().await?;
        let guard = self.pack_membership.read().await;
        Ok(guard.as_ref().is_some_and(|set| set.contains(oid)))
    }

    /// Verify object integrity
    ///
    /// Reads the object and recomputes its hash to ensure it matches the OID.
    ///
    /// # Arguments
    ///
    /// * `oid` - Object identifier to verify
    ///
    /// # Returns
    ///
    /// `true` if the object exists and its hash matches, `false` otherwise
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
    /// # let oid = odb.write(ObjectType::Blob, b"data").await?;
    ///
    /// if odb.verify(&oid).await? {
    ///     println!("Object integrity verified");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn verify(&self, oid: &Oid) -> anyhow::Result<bool> {
        match self.read(oid).await {
            Ok(data) => {
                let computed = Oid::hash(&data);
                Ok(computed == *oid)
            }
            Err(_) => Ok(false),
        }
    }

    /// Get current metrics
    ///
    /// Returns a snapshot of current performance and deduplication metrics.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use takewhale_versioning::ObjectDatabase;
    /// # use takewhale_storage::LocalBackend;
    /// # use std::sync::Arc;
    /// # #[tokio::main]
    /// # async fn main() -> anyhow::Result<()> {
    /// # let storage: Arc<dyn takewhale_storage::StorageBackend> =
    /// #     Arc::new(LocalBackend::new("/tmp/odb").await?);
    /// # let odb = ObjectDatabase::new(storage, 100);
    ///
    /// let metrics = odb.metrics().await;
    /// println!("Cache hit rate: {:.1}%", metrics.hit_rate() * 100.0);
    /// println!("Dedup ratio: {:.1}%", metrics.dedup_ratio() * 100.0);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn metrics(&self) -> OdbMetrics {
        self.metrics.read().await.clone()
    }

    /// Invalidate cache entry
    ///
    /// Removes an object from the cache. Useful for testing or
    /// when you want to force a fresh read from storage.
    pub async fn invalidate_cache(&self, oid: &Oid) {
        self.cache.invalidate(oid).await;
    }

    /// Delete a loose object's storage entry and drop it from the cache.
    ///
    /// Repair-path primitive (QA-013): `write()` dedups on `exists()`, so a
    /// corrupt-but-present object can only be replaced by deleting it first.
    /// Only removes the loose `<hex>` key — pack-resident objects are not
    /// touched (pack repair is `gc --repack` territory).
    pub async fn delete_object(&self, oid: &Oid) -> anyhow::Result<()> {
        self.cache.invalidate(oid).await;
        let key = oid.to_hex();
        if self.storage.exists(&key).await? {
            self.storage.delete(&key).await?;
        }
        Ok(())
    }

    /// Clear all cached objects
    ///
    /// Removes all entries from the cache.
    pub async fn clear_cache(&self) {
        self.cache.invalidate_all();
        // Run pending maintenance tasks
        self.cache.run_pending_tasks().await;
    }

    /// Get cache entry count
    ///
    /// Returns the number of objects currently in the cache.
    pub async fn cache_entry_count(&self) -> u64 {
        self.cache.run_pending_tasks().await;
        self.cache.entry_count()
    }

    /// Repack loose objects into pack files
    ///
    /// Collects loose objects and creates optimized pack files with delta compression.
    /// This can significantly reduce storage space by:
    /// - Batch delta compression for similar objects
    /// - Eliminating per-file overhead
    /// - Optimizing delta chains
    ///
    /// # Arguments
    ///
    /// * `max_objects` - Maximum number of objects to include in each pack (0 = unlimited)
    /// * `remove_loose` - Whether to remove loose objects after packing
    ///
    /// # Returns
    ///
    /// Statistics about the repack operation
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use takewhale_versioning::ObjectDatabase;
    /// # use takewhale_storage::LocalBackend;
    /// # use std::sync::Arc;
    /// # #[tokio::main]
    /// # async fn main() -> anyhow::Result<()> {
    /// # let storage: Arc<dyn takewhale_storage::StorageBackend> =
    /// #     Arc::new(LocalBackend::new("/tmp/odb").await?);
    /// # let odb = ObjectDatabase::new(storage, 1000);
    /// // Repack up to 1000 objects, keep loose objects
    /// let stats = odb.repack(1000, false).await?;
    /// println!("Packed {} objects, saved {} bytes",
    ///          stats.objects_packed, stats.bytes_saved);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn repack(
        &self,
        max_objects: usize,
        remove_loose: bool,
    ) -> anyhow::Result<RepackStats> {
        self.repack_with_bases(max_objects, remove_loose, &HashMap::new(), &HashSet::new())
            .await
    }

    /// `repack`, storing each object listed in `next_newer` as a ZP prefix
    /// delta against its mapped newer version when that is smaller.
    ///
    /// The base must be packed in the same pack, its chain must stay within
    /// `MAX_DELTA_DEPTH`, and the map must not lead the object back to
    /// itself; otherwise the object is stored whole. Only `gc --repack`
    /// passes a non-empty map.
    ///
    /// `keep_loose_chunks` are chunks no live manifest names. They are left
    /// loose, so the grace-protected sweep can still delete them: a chunk
    /// packed once is never freed.
    pub async fn repack_with_bases(
        &self,
        max_objects: usize,
        remove_loose: bool,
        next_newer: &HashMap<Oid, Oid>,
        keep_loose_chunks: &HashSet<Oid>,
    ) -> anyhow::Result<RepackStats> {
        use crate::pack::PackKind;
        use crate::streaming_pack::StreamingPackWriter;

        info!(max_objects, remove_loose, "Starting repack operation");

        let mut stats = RepackStats::default();

        // List all loose objects (commits/trees/tags/small blobs, bare-hex
        // keys) and loose chunks (content-addressed pieces of chunked/large
        // files under "chunks/"). Most repo bytes in a media-VCS live in
        // chunks, not bare-hex objects — see list_loose_chunks() docs.
        let loose_objects = self.list_loose_objects().await?;
        let mut loose_chunks = self.list_loose_chunks().await?;
        loose_chunks.retain(|c| !keep_loose_chunks.contains(c));
        stats.loose_objects_found = loose_objects.len() + loose_chunks.len();

        if loose_objects.is_empty() && loose_chunks.is_empty() {
            info!("No loose objects to repack");
            // A crashed run's leftovers are still swept when there is
            // nothing new to pack.
            if let Some(dir) = self.storage.staging_dir() {
                sweep_stale_staging(&dir, STALE_STAGING_AGE).await;
            }
            return Ok(stats);
        }

        // max_objects caps the combined total; whole objects are prioritized,
        // chunks fill the remainder.
        let (objects_to_pack, chunks_to_pack): (&[Oid], &[Oid]) = if max_objects == 0 {
            (&loose_objects[..], &loose_chunks[..])
        } else if loose_objects.len() >= max_objects {
            (&loose_objects[..max_objects], &[])
        } else {
            let remaining = max_objects - loose_objects.len();
            (
                &loose_objects[..],
                &loose_chunks[..remaining.min(loose_chunks.len())],
            )
        };

        info!(
            total_loose_objects = loose_objects.len(),
            total_loose_chunks = loose_chunks.len(),
            packing_objects = objects_to_pack.len(),
            packing_chunks = chunks_to_pack.len(),
            "Found loose objects"
        );

        // I9: when enabled (default), loose chunks are consolidated into
        // Track-F-style cloud packs (see `repack_chunks_into_cloud_packs`)
        // instead of the monolithic `PackWriter` pack below. `legacy_chunks_to_pack`
        // is empty in that case so the loop just below packs nothing for chunks,
        // leaving `TAKEWHALE_REPACK_CHUNKS=0` as an exact reproduction of the
        // pre-I9 combined-pack behavior.
        let chunks_cloud_mode = repack_chunks_cloud_enabled();
        let legacy_chunks_to_pack: &[Oid] = if chunks_cloud_mode {
            &[]
        } else {
            chunks_to_pack
        };

        // The pack streams to a temp file, so memory stays flat in pack size.
        // Dropped unfinished (any `?` below), the temp file is deleted.
        // Staged on the store's own volume when it has one, so storing the
        // pack is a rename, not a second full write.
        let temp_dir = self.prepare_staging_dir().await?;
        let mut pack_writer =
            StreamingPackWriter::new_open_ended_prefixed(PackKind::Local, &temp_dir, "tw-repack-")
                .await?;
        let mut packed_oids = Vec::new();

        // Track sizes for statistics
        let mut total_original_size = 0u64;
        let mut entry_depth: HashMap<Oid, u8> = HashMap::new();
        let mut entry_base: HashMap<Oid, Oid> = HashMap::new();

        // Rewrite: gc --repack (a non-empty map, and loose objects removed)
        // also replaces the old whole-object packs that can gain from it, so
        // versions packed by an earlier run are re-encoded against newer ones.
        // A pack with nothing to gain is not read at all. Every entry of a
        // rewritten pack is carried, reachable or not: dropping any here would
        // be a silent prune.
        let plan = if remove_loose && !next_newer.is_empty() {
            self.plan_rewrite(objects_to_pack, next_newer, max_objects, MAX_REWRITE_BYTES)
                .await?
        } else {
            RewritePlan::default()
        };
        if plan.skipped > 0 {
            stats.warnings.push(format!(
                "Pack rewrite stopped at the size limit; {} old {} left as {}",
                plan.skipped,
                if plan.skipped == 1 { "pack" } else { "packs" },
                if plan.skipped == 1 {
                    "it is"
                } else {
                    "they are"
                },
            ));
        }
        // Each entry of the old packs is read once, and what is stored stays:
        // a full entry stays full, and a delta whose base is carried (chain
        // within the cap) is copied byte for byte, whatever the current map
        // says (a revert, a deleted branch or a rebase must not change it).
        // Only new loose objects, the old tip that a loose version now
        // follows, and entries that cannot be copied are decided again, so a
        // run re-encodes at most what is new.
        let loose_set: std::collections::HashSet<Oid> = objects_to_pack.iter().copied().collect();
        let old_oids: std::collections::HashSet<Oid> = plan.all_oids.iter().copied().collect();
        let mut stage: HashMap<Oid, Stored> = HashMap::new();
        let mut old_len: HashMap<Oid, u32> = HashMap::new();
        let mut children: HashMap<Oid, Vec<Oid>> = HashMap::new();
        for (oid, key, offset, len) in &plan.entries {
            old_len.insert(*oid, *len);
            let tip_of_new = self.delta_enabled
                && next_newer
                    .get(oid)
                    .is_some_and(|b| b != oid && loose_set.contains(b) && !old_oids.contains(b));
            let stored = match self.storage.get_range(key, *offset, u64::from(*len)).await {
                Ok(e) if e.len() > 37 && &e[..5] == b"DELTA" => {
                    let base = Oid::from(<[u8; 32]>::try_from(&e[5..37]).expect("32 bytes"));
                    children.entry(base).or_default().push(*oid);
                    Stored::Delta(base, e)
                }
                Ok(e) if !tip_of_new && e.len() >= 5 && &e[..5] != b"DELTA" => {
                    match ObjectType::from_u8(e[0]) {
                        Some(t) => Stored::Full(t, e),
                        None => Stored::Redo,
                    }
                }
                _ => Stored::Redo,
            };
            stage.insert(*oid, stored);
        }
        let all_objects: Vec<Oid> = objects_to_pack
            .iter()
            .copied()
            .chain(stage.keys().copied())
            .collect();
        let in_pack: std::collections::HashSet<Oid> = all_objects.iter().copied().collect();

        // Objects nearest the head of their version chain go first, so a
        // delta's base is already in the pack (and its depth known) when the
        // delta is considered.
        let mut work = order_by_chain_distance(&all_objects, next_newer, &in_pack);
        work.reverse();
        let mut waiting: std::collections::HashSet<Oid> = std::collections::HashSet::new();
        let mut looped = 0usize;
        // Add objects to the pack. One object (plus its base while encoding)
        // is held at a time besides the staged old entries, which move into
        // the writer one by one.
        while let Some(oid) = work.pop() {
            if entry_depth.contains_key(&oid) {
                continue;
            }
            // A stored delta is placed after its base, once.
            if let Some(Stored::Delta(base, _)) = stage.get(&oid)
                && in_pack.contains(base)
                && !entry_depth.contains_key(base)
                && waiting.insert(oid)
            {
                work.push(oid);
                work.push(*base);
                continue;
            }
            match stage.remove(&oid) {
                Some(Stored::Full(t, e)) => {
                    total_original_size += (e.len() - 5) as u64;
                    pack_writer.write_object(oid, t, &e[5..]).await?;
                    entry_depth.insert(oid, 0);
                    packed_oids.push(oid);
                    continue;
                }
                Some(Stored::Delta(base, e))
                    if entry_depth
                        .get(&base)
                        .is_some_and(|d| *d < super::MAX_DELTA_DEPTH) =>
                {
                    total_original_size += e.len() as u64;
                    pack_writer.write_delta_object(oid, base, &e[37..]).await?;
                    stats.delta_objects += 1;
                    entry_depth.insert(oid, entry_depth[&base] + 1);
                    entry_base.insert(oid, base);
                    packed_oids.push(oid);
                    continue;
                }
                _ => {}
            }
            match self.read(&oid).await {
                Ok(data) => {
                    if let Some(len) = old_len.get(&oid) {
                        stats.reencoded += 1;
                        // Its old size, not the plaintext: the pack it came from
                        // was already compressed.
                        total_original_size += u64::from(*len);
                    } else {
                        total_original_size += data.len() as u64;
                    }
                    let zp = if self.delta_enabled {
                        // Versions stored as deltas on this one get deeper by
                        // as much as this one does.
                        let below = delta_below(&oid, &children, super::MAX_DELTA_DEPTH);
                        self.encode_zp(&oid, &data, next_newer, &entry_depth, &entry_base, below)
                            .await
                    } else {
                        None
                    };
                    if zp.is_none() && self.delta_enabled && chain_loops(&oid, next_newer) {
                        looped += 1;
                    }
                    // Size gate: ZP must beat what is stored today. The loose
                    // object's stored length is exactly that (sealed alike when
                    // the repo is keyed), so a winning ZP never recompresses
                    // the full object. With no loose length to compare (a
                    // backend that cannot `head`), fall back to compressing.
                    let stored_len = if zp.is_some() {
                        self.storage.head(&oid.to_hex()).await.ok().flatten()
                    } else {
                        None
                    };
                    let zp_wins = match (&zp, stored_len) {
                        (Some((_, sealed, _)), Some(n)) => (sealed.len() as u64) < n,
                        _ => false,
                    };
                    if zp_wins {
                        let (base_oid, sealed, depth) = zp.expect("zp_wins implies Some");
                        drop(data);
                        pack_writer
                            .write_delta_object(oid, base_oid, &sealed)
                            .await?;
                        stats.delta_objects += 1;
                        entry_depth.insert(oid, depth);
                        entry_base.insert(oid, base_oid);
                    } else {
                        let object_data = if self.compression_enabled {
                            let compressed = if let Some(smart_comp) = &self.smart_compressor {
                                smart_comp.compress_typed(&data, CompressionObjectType::Unknown)?
                            } else {
                                self.compressor.compress(&data)?
                            };
                            // The plaintext is not needed past this point.
                            drop(data);
                            compressed
                        } else {
                            data
                        };
                        match zp {
                            // No loose length to compare: gate on the fresh form.
                            Some((base_oid, sealed, depth))
                                if stored_len.is_none() && sealed.len() < object_data.len() =>
                            {
                                pack_writer
                                    .write_delta_object(oid, base_oid, &sealed)
                                    .await?;
                                stats.delta_objects += 1;
                                entry_depth.insert(oid, depth);
                                entry_base.insert(oid, base_oid);
                            }
                            _ => {
                                pack_writer
                                    .write_object(oid, ObjectType::Blob, &object_data)
                                    .await?;
                                entry_depth.insert(oid, 0);
                            }
                        }
                    }
                    packed_oids.push(oid);
                }
                Err(e) => {
                    warn!(oid = %oid, error = %e, "Failed to read object for packing");
                }
            }
        }
        if looped > 0 {
            stats.warnings.push(format!(
                "{looped} versions kept whole: their history links loop"
            ));
        }
        // Add loose chunks to the pack (legacy path only — empty when
        // `chunks_cloud_mode` is active; see prelude above). Chunks are
        // already compressed on disk and already delta-deduplicated against
        // sibling chunks (see chunk-deltas/), so unlike whole objects we
        // store the existing compressed bytes as-is instead of re-running
        // whole-object delta detection against them.
        let mut legacy_packed_chunk_oids = Vec::new();
        for chunk_id in legacy_chunks_to_pack {
            match self.get_compressed_chunk(chunk_id).await {
                Ok(compressed) if !self.chunk_hashes_to_id(chunk_id, &compressed).await => {
                    warn!(chunk_id = %chunk_id, "Loose chunk does not hash to its id; not packing");
                }
                Ok(compressed) => {
                    total_original_size += compressed.len() as u64;
                    pack_writer
                        .write_object(*chunk_id, ObjectType::Blob, &compressed)
                        .await?;
                    legacy_packed_chunk_oids.push(*chunk_id);
                }
                Err(e) => {
                    warn!(chunk_id = %chunk_id, error = %e, "Failed to read chunk for packing");
                }
            }
        }

        let legacy_total_packed = packed_oids.len() + legacy_packed_chunk_oids.len();

        if legacy_total_packed > 0 {
            // Finalize pack
            // Scoped so the pack bytes are freed before the read-back loops.
            let (pack_key, pack_id, pack_len) = {
                let done = pack_writer.finalize_cloud().await?;
                stats.pack_size += done.byte_len;
                stats.bytes_saved += total_original_size.saturating_sub(done.byte_len);
                // The temp file goes on every path; a local store renames it away.
                let stored = self.store_pack_file(&done.temp_path).await;
                let _ = tokio::fs::remove_file(&done.temp_path).await;
                let (pack_key, pack_id) = stored?;
                (pack_key, pack_id, done.byte_len)
            };

            // Drop the pack locator so the next chunk_exists()/packed read
            // re-indexes all packs including this new one.
            *self.pack_membership.write().await = None;

            info!(
                pack_id,
                size = pack_len,
                objects = legacy_total_packed,
                deltas = stats.delta_objects,
                "Pack file created"
            );

            // The old packs go only after every entry they held reads back
            // from the NEW pack (a read through the generic path could be
            // satisfied by the old copy). The key check keeps a rewrite that
            // reproduced an old pack byte for byte from deleting itself.
            if !plan.packs.is_empty() {
                let packed: std::collections::HashSet<Oid> = packed_oids.iter().copied().collect();
                stats.carried_objects = plan
                    .entries
                    .iter()
                    .filter(|e| packed.contains(&e.0))
                    .count();
                let mut intact = true;
                for oid in &plan.all_oids {
                    if !packed.contains(oid) || !self.packed_copy_in_is_intact(oid, &pack_key).await
                    {
                        warn!(oid = %oid, "Rewrite incomplete; keeping old packs");
                        intact = false;
                        break;
                    }
                }
                if intact {
                    for key in plan.packs.iter().filter(|k| **k != pack_key) {
                        match self.storage.delete(key).await {
                            Ok(()) => stats.packs_rewritten += 1,
                            Err(e) => {
                                warn!(pack = %key, error = %e, "Failed to remove rewritten pack")
                            }
                        }
                    }
                    *self.pack_membership.write().await = None;
                } else {
                    stats
                        .warnings
                        .push("Old pack kept: read-back check failed".to_string());
                }
            }

            // Remove loose objects if requested
            if remove_loose {
                let mut removed = 0;
                for oid in &packed_oids {
                    // Read back before deleting: only a pack copy that
                    // verifies may replace the loose one.
                    if !self.packed_copy_is_intact(oid).await {
                        warn!(oid = %oid, "Packed copy failed read-back; keeping loose object");
                        continue;
                    }
                    // Use oid.to_hex() for consistency - LocalBackend handles path sharding
                    let object_key = oid.to_hex();
                    match self.storage.delete(&object_key).await {
                        Err(e) => {
                            warn!(oid = %oid, error = %e, "Failed to remove loose object");
                        }
                        _ => {
                            removed += 1;
                        }
                    }
                }
                for chunk_id in &legacy_packed_chunk_oids {
                    if !self.packed_copy_is_intact(chunk_id).await {
                        warn!(chunk_id = %chunk_id, "Packed chunk failed read-back; keeping loose chunk");
                        continue;
                    }
                    let chunk_key = format!("chunks/{}", chunk_id.to_hex());
                    match self.storage.delete(&chunk_key).await {
                        Err(e) => {
                            warn!(chunk_id = %chunk_id, error = %e, "Failed to remove loose chunk");
                        }
                        _ => {
                            removed += 1;
                        }
                    }
                }
                stats.loose_objects_removed += removed;
                info!(removed, "Removed loose objects");
            }
        }

        // I9: consolidate the remainder of `chunks_to_pack` into cloud packs
        // (no-op when `chunks_cloud_mode` is false — `chunks_to_pack` was
        // already fully drained into `legacy_packed_chunk_oids` above).
        let cloud_packed_chunk_oids = if chunks_cloud_mode && !chunks_to_pack.is_empty() {
            self.repack_chunks_into_cloud_packs(chunks_to_pack, remove_loose, &mut stats)
                .await?
        } else {
            Vec::new()
        };

        stats.objects_packed =
            packed_oids.len() + legacy_packed_chunk_oids.len() + cloud_packed_chunk_oids.len();

        if stats.objects_packed == 0 {
            info!("No objects were successfully packed");
            return Ok(stats);
        }

        info!(
            packed = stats.objects_packed,
            pack_size = stats.pack_size,
            saved = stats.bytes_saved,
            "Repack complete"
        );

        Ok(stats)
    }

    /// The directory repack stages its temp packs in: the store's own
    /// volume when it has one, else the system temp dir. Leftovers of a
    /// crashed run (older than an hour: a run still in progress is younger)
    /// are removed first.
    async fn prepare_staging_dir(&self) -> anyhow::Result<std::path::PathBuf> {
        let dir = self
            .storage
            .staging_dir()
            .unwrap_or_else(std::env::temp_dir);
        tokio::fs::create_dir_all(&dir).await?;
        sweep_stale_staging(&dir, STALE_STAGING_AGE).await;
        Ok(dir)
    }

    /// Store a finished pack file under its content-hash key and return
    /// `(pack_key, pack_id)`.
    ///
    /// Named by content hash, not by time: a unix-second timestamp let two
    /// repacks in the same second write the same key, and the loose copies
    /// of the overwritten pack's objects are deleted afterwards. Identical
    /// bytes reuse the key harmlessly. The file is hashed and synced in
    /// place, never read whole into memory.
    async fn store_pack_file(&self, path: &std::path::Path) -> anyhow::Result<(String, String)> {
        let pack_id = format!("pack-{}", Oid::from_file_async(path).await?.to_hex());
        // Same durability as `LocalBackend::put` (write access: `sync_all`
        // needs it on Windows).
        tokio::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .await?
            .sync_all()
            .await?;
        let pack_key = format!("packs/{}.pack", pack_id);
        self.storage.put_file(&pack_key, path).await?;
        Ok((pack_key, pack_id))
    }

    /// Consolidate loose chunks into Track-F-style cloud packs during
    /// `gc --repack` (GA I9, gated by `TAKEWHALE_REPACK_CHUNKS`).
    ///
    /// Uses the same envelope/caps as the push-time `PackBuilder`
    /// (takewhale-protocol): `StreamingPackWriter` with `PackKind::CloudObject`,
    /// capped at `TAKEWHALE_PACK_BYTES` (default 64 MiB) / `TAKEWHALE_PACK_CHUNKS`
    /// (default 1024) per pack, plus a JSONL chunk-index manifest at
    /// `packs/<shard>/<pack_oid>.jsonl` — the exact schema and path
    /// `complete_pack`/`load_jsonl_index` (takewhale-server) expect, so a
    /// repacked repo's chunks are servable the same way freshly-pushed ones
    /// are.
    ///
    /// Abort-safety per pack (see `seal_chunk_cloud_pack`): store pack bytes
    /// -> persist JSONL index -> reset in-memory `pack_membership` -> delete
    /// loose chunks, in that order. A crash before the JSONL write leaves the
    /// loose chunks untouched; a crash after leaves the pack fully readable
    /// via `read_from_packs`/`get_chunk` regardless of whether the loose
    /// copies were removed yet.
    ///
    /// Memory bound: one pack in flight, streamed to a temp file on disk
    /// (never buffered whole in RAM — `finalize_cloud` re-reads it in 64 KiB
    /// chunks to checksum) plus one loose chunk being read/decompressed at a
    /// time.
    async fn repack_chunks_into_cloud_packs(
        &self,
        chunk_ids: &[Oid],
        remove_loose: bool,
        stats: &mut RepackStats,
    ) -> anyhow::Result<Vec<Oid>> {
        use crate::pack::PackKind;
        use crate::streaming_pack::StreamingPackWriter;

        let bytes_cap = repack_pack_bytes_cap();
        let chunks_cap = repack_pack_chunks_cap();
        let temp_dir = self.prepare_staging_dir().await?;

        let mut packed_chunk_oids: Vec<Oid> = Vec::new();
        let mut writer: Option<StreamingPackWriter<tokio::fs::File>> = None;
        // (chunk_id, compressed_hash_hex, compressed_len) for the pack currently open.
        let mut pending: Vec<(Oid, String, u64)> = Vec::new();
        let mut cur_bytes: u64 = 0;

        for chunk_id in chunk_ids {
            let compressed = match self.get_compressed_chunk(chunk_id).await {
                Ok(c) => c,
                Err(e) => {
                    warn!(chunk_id = %chunk_id, error = %e, "Failed to read chunk for cloud-pack repack");
                    continue;
                }
            };
            if !self.chunk_hashes_to_id(chunk_id, &compressed).await {
                warn!(chunk_id = %chunk_id, "Loose chunk does not hash to its id; not packing");
                continue;
            }

            if writer.is_none() {
                writer = Some(
                    StreamingPackWriter::new_open_ended_prefixed(
                        PackKind::CloudObject,
                        &temp_dir,
                        "tw-repack-",
                    )
                    .await?,
                );
            }
            let w = writer.as_mut().expect("writer just initialized above");
            w.write_object(*chunk_id, ObjectType::Blob, &compressed)
                .await?;

            let compressed_hash = Oid::hash(&compressed).to_hex();
            cur_bytes += compressed.len() as u64 + 5; // +5 header bytes, matches PackBuilder's accounting
            pending.push((*chunk_id, compressed_hash, compressed.len() as u64));

            if cur_bytes >= bytes_cap || pending.len() as u32 >= chunks_cap {
                let sealed_writer = writer.take().expect("writer present when cap hit");
                self.seal_chunk_cloud_pack(
                    sealed_writer,
                    &mut pending,
                    remove_loose,
                    stats,
                    &mut packed_chunk_oids,
                )
                .await?;
                cur_bytes = 0;
            }
        }

        if let Some(w) = writer.take()
            && !pending.is_empty()
        {
            self.seal_chunk_cloud_pack(
                w,
                &mut pending,
                remove_loose,
                stats,
                &mut packed_chunk_oids,
            )
            .await?;
        }

        Ok(packed_chunk_oids)
    }

    /// Finalize one cloud pack of loose chunks and durably register it.
    /// See `repack_chunks_into_cloud_packs` for the abort-safety ordering.
    async fn seal_chunk_cloud_pack(
        &self,
        writer: crate::streaming_pack::StreamingPackWriter<tokio::fs::File>,
        pending: &mut Vec<(Oid, String, u64)>,
        remove_loose: bool,
        stats: &mut RepackStats,
        packed_chunk_oids: &mut Vec<Oid>,
    ) -> anyhow::Result<()> {
        let result = writer.finalize_cloud().await?;
        let pack_oid_hex = hex::encode(&result.pack_oid);

        // 1. Store the pack bytes first — a crash here leaves at worst an
        //    orphaned temp pack object, never a lost loose chunk (nothing
        //    below this point has run yet).
        let pack_key = format!("packs/{}", pack_oid_hex);
        let stored = self.storage.put_file(&pack_key, &result.temp_path).await;
        // Removed before the `?`, so a failed store leaks no temp file.
        let _ = tokio::fs::remove_file(&result.temp_path).await;
        stored?;

        // 2. Persist the JSONL chunk index — durable via `StorageBackend::put`
        //    (tmp+rename on `LocalBackend`; a single atomic PUT on cloud
        //    backends). Field names match `complete_pack`'s `PackIndexLine`
        //    exactly so `load_jsonl_index` (takewhale-server) can pick this up.
        //
        //    Key deliberately has NO manual shard component: `LocalBackend::
        //    object_path()` special-cases a key whose immediate parent is
        //    literally "packs" (`dir_components.last() == Some("packs")`) into
        //    a single shard level derived from the basename itself — the same
        //    rule that shards the pack object's own key just above. Adding a
        //    shard component here defeats that special case (parent becomes
        //    "<shard>" instead of "packs") and falls through to the generic
        //    two-level object shard instead, double-nesting the manifest.
        let pending_meta: std::collections::HashMap<Oid, String> = pending
            .iter()
            .map(|(id, hash, _)| (*id, hash.clone()))
            .collect();

        let mut jsonl = String::new();
        for loc in &result.index {
            let compressed_hash = pending_meta.get(&loc.chunk_oid).map(|h| h.as_str());
            let line = serde_json::json!({
                "chunk_oid": loc.chunk_oid.to_hex(),
                "pack_oid": pack_oid_hex,
                "offset": loc.offset,
                "length": loc.length,
                "compressed_hash": compressed_hash,
            });
            jsonl.push_str(&line.to_string());
            jsonl.push('\n');
        }
        let manifest_key = format!("packs/{}.jsonl", pack_oid_hex);
        self.storage.put(&manifest_key, jsonl.as_bytes()).await?;

        // 3. Update in-memory pack membership before touching loose copies,
        //    so a reader racing this repack never sees a chunk as "gone"
        //    (loose deleted) without it also being visible in the pack index.
        {
            *self.pack_membership.write().await = None;
        }

        let original_bytes: u64 = pending.iter().map(|(_, _, len)| len).sum();
        stats.pack_size += result.byte_len;
        stats.bytes_saved += original_bytes.saturating_sub(result.byte_len);

        // 4. Only now remove the loose copies — everything needed to read
        //    these chunks back out of the pack is already durable.
        let mut removed = 0usize;
        if remove_loose {
            for (chunk_id, _, _) in pending.iter() {
                let chunk_key = format!("chunks/{}", chunk_id.to_hex());
                match self.storage.delete(&chunk_key).await {
                    Err(e) => {
                        warn!(chunk_id = %chunk_id, error = %e, "Failed to remove loose chunk after cloud-pack repack");
                    }
                    _ => {
                        removed += 1;
                    }
                }
            }
            stats.loose_objects_removed += removed;
        }

        info!(
            pack_oid = pack_oid_hex,
            chunks = pending.len(),
            pack_size = result.byte_len,
            loose_removed = removed,
            "Cloud pack created from loose chunks (repack)"
        );

        packed_chunk_oids.extend(pending.iter().map(|(id, _, _)| *id));
        pending.clear();

        Ok(())
    }

    /// Resolve an abbreviated OID prefix to a full OID.
    ///
    /// Scans loose objects and pack-embedded objects for keys matching the
    /// given hex prefix. Returns an error if zero or more than one object
    /// matches.
    pub async fn resolve_abbreviated_oid(&self, abbrev: &str) -> anyhow::Result<Oid> {
        if abbrev.len() < 4 {
            anyhow::bail!(
                "Abbreviated OID must be at least 4 characters, got {}",
                abbrev.len()
            );
        }
        if abbrev.len() == 64 {
            return Oid::from_hex(abbrev).map_err(|e| anyhow::anyhow!("Invalid OID: {}", e));
        }

        // Validate it looks like a hex prefix
        if !abbrev.chars().all(|c| c.is_ascii_hexdigit()) {
            anyhow::bail!("Not a valid OID prefix: {}", abbrev);
        }

        // Prefix-scan the storage for matching keys
        let keys = self.storage.list_objects(abbrev).await?;

        let mut matches: Vec<Oid> = Vec::new();
        for key in keys {
            // Skip non-object namespaces
            if key.starts_with("packs/")
                || key.starts_with("deltas/")
                || key.starts_with("chunk-deltas/")
                || key.starts_with("manifests/")
            {
                continue;
            }
            if key.starts_with(abbrev)
                && let Ok(oid_bytes) = hex::decode(&key)
                && oid_bytes.len() == 32
            {
                let mut bytes = [0u8; 32];
                bytes.copy_from_slice(&oid_bytes);
                matches.push(Oid::from(bytes));
            }
        }

        // Also match against pack-embedded objects (post-`gc --repack`, the
        // loose copy may be gone, so the storage prefix-scan above misses
        // them — see `exists()`'s pack-membership union for the same gap).
        self.ensure_pack_membership_loaded().await?;
        {
            let guard = self.pack_membership.read().await;
            if let Some(set) = guard.as_ref() {
                for oid in set.iter() {
                    if oid.to_hex().starts_with(abbrev) && !matches.contains(oid) {
                        matches.push(*oid);
                    }
                }
            }
        }

        match matches.len() {
            0 => anyhow::bail!("No object matches abbreviated OID: {}", abbrev),
            1 => Ok(matches.remove(0)),
            n => anyhow::bail!(
                "Ambiguous abbreviated OID '{}' — {} objects match",
                abbrev,
                n
            ),
        }
    }

    /// List all loose objects in the object database
    ///
    /// Scans the objects/ directory and returns OIDs of all loose objects.
    async fn list_loose_objects(&self) -> anyhow::Result<Vec<Oid>> {
        let mut oids = Vec::new();

        // List all keys (empty prefix = all loose objects)
        // LocalBackend stores objects with plain hex keys (e.g., "abc123...")
        // not "objects/abc123..." - the "objects/" part is handled internally
        let keys = self.storage.list_objects("").await?;

        for key in keys {
            // Skip non-object keys (like "packs/...")
            if key.starts_with("packs/") {
                continue;
            }

            // Key is already the hex string - parse directly to OID
            if let Ok(oid_bytes) = hex::decode(&key)
                && oid_bytes.len() == 32
            {
                let mut bytes = [0u8; 32];
                bytes.copy_from_slice(&oid_bytes);
                oids.push(Oid::from(bytes));
            }
        }

        debug!(count = oids.len(), "Listed loose objects");
        Ok(oids)
    }

    /// Choose the old whole-object packs a rewrite replaces.
    ///
    /// Only `packs/pack-<64 hex>.pack` qualifies; cloud and server packs
    /// (`packs/<64 hex>`) are never read here, and a pack whose index cannot
    /// be read is left alone. A pack is rewritten only when it holds an
    /// object that can gain: one whose next newer version is available and
    /// that is not already stored as a delta on it, or that next newer
    /// version itself (the base a new delta needs in the same pack). Packs
    /// are taken in key order while `max_objects` (0 = no limit) allows.
    pub(super) async fn plan_rewrite(
        &self,
        loose: &[Oid],
        next_newer: &HashMap<Oid, Oid>,
        max_objects: usize,
        max_bytes: u64,
    ) -> anyhow::Result<RewritePlan> {
        use std::collections::HashSet;
        let is_whole_object_pack = |key: &str| {
            key.strip_prefix("packs/pack-")
                .and_then(|k| k.strip_suffix(".pack"))
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        let mut packs = Vec::new();
        for key in self.storage.list_objects("packs/").await? {
            if !is_whole_object_pack(&key) {
                continue;
            }
            match self.read_pack_index(&key).await {
                Ok(entries) => packs.push((key, entries)),
                Err(e) => {
                    warn!(pack = %key, error = %e, "Old pack index unreadable; not rewriting")
                }
            }
        }
        if packs.is_empty() {
            return Ok(RewritePlan::default());
        }
        packs.sort_by(|a, b| a.0.cmp(&b.0));

        let loose_set: HashSet<Oid> = loose.iter().copied().collect();
        let packed: HashSet<Oid> = packs
            .iter()
            .flat_map(|(_, e)| e.iter().map(|x| x.0))
            .collect();
        let known: HashSet<Oid> = loose_set.iter().chain(packed.iter()).copied().collect();
        let has_base = |oid: &Oid| {
            next_newer
                .get(oid)
                .is_some_and(|b| b != oid && known.contains(b))
        };
        // Objects that will be re-encoded against their next newer version: new
        // loose ones, and the old tip (its next newer version is loose now).
        // Everything else in an old pack is already in its final form, so no
        // entry is read to decide.
        let mut needers: HashSet<Oid> = HashSet::new();
        for oid in loose {
            if has_base(oid) {
                needers.insert(*oid);
            }
        }
        for (_, entries) in &packs {
            for (oid, _, _) in entries {
                if !loose_set.contains(oid)
                    && has_base(oid)
                    && loose_set.contains(&next_newer[oid])
                    && !packed.contains(&next_newer[oid])
                {
                    needers.insert(*oid);
                }
            }
        }
        let needed_bases: HashSet<Oid> = needers
            .iter()
            .filter_map(|o| next_newer.get(o).copied())
            .collect();

        let mut plan = RewritePlan::default();
        let mut count = loose.len();
        let mut bytes = 0u64;
        // A loose copy of an oid an old pack holds is dropped: what is stored
        // is what the rewrite keeps.
        let mut seen: HashSet<Oid> = HashSet::new();
        for (key, entries) in packs {
            if !entries
                .iter()
                .any(|(o, _, _)| needers.contains(o) || needed_bases.contains(o))
            {
                continue;
            }
            if max_objects > 0 && count + entries.len() > max_objects {
                warn!(pack = %key, "Old pack not rewritten: over the object limit");
                plan.skipped += 1;
                continue;
            }
            let pack_bytes: u64 = entries.iter().map(|e| u64::from(e.2)).sum();
            if bytes + pack_bytes > max_bytes {
                warn!(pack = %key, "Old pack not rewritten: over the memory limit");
                plan.skipped += 1;
                continue;
            }
            count += entries.len();
            bytes += pack_bytes;
            plan.packs.push(key.clone());
            for (oid, offset, len) in entries {
                plan.all_oids.push(oid);
                if seen.insert(oid) {
                    plan.entries.push((oid, key.clone(), offset, len));
                }
            }
        }
        Ok(plan)
    }

    /// List all loose chunks in the object database
    ///
    /// Scans the `chunks/` namespace and returns OIDs of all loose chunk
    /// objects — the content-addressed pieces that large/chunked files are
    /// split into. These live under `chunks/<hex>` (not a bare-hex key like
    /// commits/trees/tags/small blobs), so `list_loose_objects()` never sees
    /// them: its `hex::decode()` on a `"chunks/<hex>"` key fails because of
    /// the slash, and the entry is silently dropped. Without this, `repack`
    /// only ever bundled the small metadata objects and reported "0 objects
    /// packed" on repos where nearly all bytes live in chunks.
    async fn list_loose_chunks(&self) -> anyhow::Result<Vec<Oid>> {
        let mut oids = Vec::new();

        let keys = self.storage.list_objects("chunks/").await?;
        for key in keys {
            if let Some(hex) = key.strip_prefix("chunks/")
                && let Ok(oid) = Oid::from_hex(hex)
            {
                oids.push(oid);
            }
        }

        debug!(count = oids.len(), "Listed loose chunks");
        Ok(oids)
    }
}

/// How many deltas are stored below `oid` (on it, and on those): the depth its
/// versions gain when `oid` itself becomes a delta. Capped at `left`.
fn delta_below(oid: &Oid, children: &HashMap<Oid, Vec<Oid>>, left: u8) -> u8 {
    if left == 0 {
        return 0;
    }
    children.get(oid).map_or(0, |c| {
        c.iter()
            .map(|k| 1 + delta_below(k, children, left - 1))
            .max()
            .unwrap_or(0)
    })
}

/// An entry of an old pack as it is stored: `Full` and `Delta` hold the whole
/// entry bytes, `Redo` has to be decoded and decided again.
enum Stored {
    Full(ObjectType, Vec<u8>),
    Delta(Oid, Vec<u8>),
    Redo,
}

/// The base `oid` may be stored as a delta on, and its depth: its next newer
/// version, already in the new pack, with a chain (as it will be packed) that
/// stays within the depth cap and never reaches `oid`. `below` is the depth of
/// the deltas already stored on `oid`: they must stay within the cap too.
fn zp_base(
    oid: &Oid,
    next_newer: &HashMap<Oid, Oid>,
    entry_depth: &HashMap<Oid, u8>,
    entry_base: &HashMap<Oid, Oid>,
    below: u8,
) -> Option<(Oid, u8)> {
    let base = *next_newer.get(oid)?;
    let base_depth = *entry_depth.get(&base)?;
    if base_depth.saturating_add(below) >= super::MAX_DELTA_DEPTH || chain_loops(oid, next_newer) {
        return None;
    }
    let (mut cur, mut hops) = (base, 0u8);
    while let Some(next) = entry_base.get(&cur) {
        hops += 1;
        if next == oid || hops >= super::MAX_DELTA_DEPTH {
            return None;
        }
        cur = *next;
    }
    Some((base, base_depth))
}

/// Memory bound for one rewrite: the new pack is built in memory, so old packs
/// are taken only while their entries fit this many bytes. A pack that does
/// not fit is left as it is.
const MAX_REWRITE_BYTES: u64 = 256 * 1024 * 1024;

/// The old whole-object packs one repack replaces.
#[derive(Default)]
pub(super) struct RewritePlan {
    /// Keys of the packs to replace.
    pub(super) packs: Vec<String>,
    /// Every oid those packs hold: each must read back from the new pack.
    pub(super) all_oids: Vec<Oid>,
    /// Entries to carry, once each:
    /// (oid, pack key, entry offset, entry length).
    pub(super) entries: Vec<(Oid, String, u64, u32)>,
    /// Packs that could gain but were left as they are: over a size limit.
    pub(super) skipped: usize,
}

/// Steps from `oid` to the head of its chain through `next_newer`, counting
/// only links whose target is in this pack. A loop counts as 0.
fn order_by_chain_distance(
    oids: &[Oid],
    next_newer: &HashMap<Oid, Oid>,
    in_pack: &std::collections::HashSet<Oid>,
) -> Vec<Oid> {
    let distance = |oid: Oid| {
        let mut cur = oid;
        let mut seen = std::collections::HashSet::from([oid]);
        let mut steps = 0usize;
        while let Some(&next) = next_newer.get(&cur) {
            if !in_pack.contains(&next) {
                break;
            }
            if !seen.insert(next) {
                return 0;
            }
            steps += 1;
            cur = next;
        }
        steps
    };
    let mut keyed: Vec<(usize, Oid)> = oids.iter().map(|o| (distance(*o), *o)).collect();
    keyed.sort_by_key(|(d, _)| *d);
    keyed.into_iter().map(|(_, o)| o).collect()
}

/// Does following `next_newer` from `oid` ever come back to it (or enter a
/// loop it cannot leave)?
fn chain_loops(oid: &Oid, next_newer: &HashMap<Oid, Oid>) -> bool {
    let mut cur = *oid;
    for _ in 0..=next_newer.len() {
        match next_newer.get(&cur) {
            Some(next) if next == oid => return true,
            Some(next) => cur = *next,
            None => return false,
        }
    }
    true
}

impl ObjectDatabase {
    /// ZP-encode `data` against its `next_newer` base, if that base is already
    /// in the pack being built and the chain is safe. Returns
    /// `(base, sealed delta, depth)`. The base is read, used and dropped here.
    async fn encode_zp(
        &self,
        oid: &Oid,
        data: &[u8],
        next_newer: &HashMap<Oid, Oid>,
        entry_depth: &HashMap<Oid, u8>,
        entry_base: &HashMap<Oid, Oid>,
        below: u8,
    ) -> Option<(Oid, Vec<u8>, u8)> {
        let (base, base_depth) = zp_base(oid, next_newer, entry_depth, entry_base, below)?;
        let base_data = self.read(&base).await.ok()?;
        let delta = DeltaEncoder::encode_prefix(&base_data, data)?;
        drop(base_data);
        let sealed = takewhale_compression::seal_at_rest(&delta.to_bytes())
            .ok()?
            .into_owned();
        Some((base, sealed, base_depth + 1))
    }
}

/// Repack temp files older than this are a crashed run's leftovers.
pub(super) const STALE_STAGING_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Best-effort removal of repack temp files (`tw-repack-*`, `pack_index_*`)
/// older than `max_age`. Never fails the caller.
pub(super) async fn sweep_stale_staging(dir: &std::path::Path, max_age: std::time::Duration) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("tw-repack-") || name.starts_with("pack_index_")) {
            continue;
        }
        let old = entry
            .metadata()
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if old && tokio::fs::remove_file(entry.path()).await.is_ok() {
            debug!(file = %name, "Removed stale repack temp file");
        }
    }
}
