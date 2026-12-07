// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

impl ObjectDatabase {
    /// Write an object with delta compression if similar object found
    ///
    /// Attempts to find a similar object in recent history and stores only the
    /// delta (difference) if similarity exceeds threshold.
    ///
    /// # Arguments
    ///
    /// * `obj_type` - The type of object being written
    /// * `data` - The object content
    /// * `filename` - Optional filename for metadata
    ///
    /// # Returns
    ///
    /// The OID of the stored object
    ///
    /// # Delta Compression Logic
    ///
    /// 1. Generate samples from the new object
    /// 2. Search recent objects for similarity (> 30%)
    /// 3. If similar object found, create delta
    /// 4. Use delta only if smaller than 80% of original
    /// 5. Fall back to standard write otherwise
    pub async fn write_with_delta(
        &self,
        obj_type: ObjectType,
        data: &[u8],
        filename: &str,
    ) -> anyhow::Result<Oid> {
        if !self.delta_enabled {
            // Delta not enabled, fall back to standard write
            return self.write_with_path(obj_type, data, filename).await;
        }

        let oid = Oid::hash(data);

        debug!(
            oid = %oid,
            size = data.len(),
            filename,
            "Attempting delta compression"
        );

        // Create metadata and generate samples for similarity detection
        let mut metadata = crate::similarity::ObjectMetadata::new(
            oid,
            data.len(),
            obj_type,
            if filename.is_empty() {
                None
            } else {
                Some(filename.to_string())
            },
        );
        metadata.generate_samples(data);

        // Find similar object for delta base
        let detector = self.similarity_detector.read().await;
        let threshold = crate::similarity::get_similarity_threshold(if filename.is_empty() {
            None
        } else {
            Some(filename)
        });
        let size_ratio = crate::similarity::get_size_ratio_threshold(if filename.is_empty() {
            None
        } else {
            Some(filename)
        });
        let similar = detector.find_similar_with_size_ratio(&metadata, threshold, size_ratio);
        drop(detector);

        if let Some((base_oid, score)) = similar {
            // CRITICAL: Prevent self-referencing delta (OID == base OID)
            if oid == base_oid {
                warn!(
                    oid = %oid,
                    "Attempted to create self-referencing delta, storing as full object"
                );
            } else {
                info!(
                    oid = %oid,
                    base_oid = %base_oid,
                    similarity = score.score,
                    "Found similar object, attempting delta compression"
                );

                // Read base object
                match self.read(&base_oid).await {
                    Ok(base_data) => {
                        // Check delta chain depth - prevent unbounded chains
                        let base_depth = self.get_delta_depth(&base_oid).await.unwrap_or(0);

                        // Also check if base's chain already contains this OID (would create cycle)
                        let would_create_cycle = self
                            .delta_chain_contains(&base_oid, &oid)
                            .await
                            .unwrap_or(false);

                        if would_create_cycle {
                            warn!(
                                oid = %oid,
                                base_oid = %base_oid,
                                "Base's delta chain already contains this OID, storing as full object to prevent cycle"
                            );
                            // Fall through to standard write
                        } else if base_depth >= MAX_DELTA_DEPTH {
                            info!(
                                oid = %oid,
                                base_oid = %base_oid,
                                depth = base_depth,
                                max_depth = MAX_DELTA_DEPTH,
                                "Delta chain limit reached, storing as full object"
                            );
                            // Fall through to standard write
                        } else {
                            // Create delta
                            let delta = DeltaEncoder::encode(&base_data, data);
                            let delta_data = delta.to_bytes();

                            // Only use delta if it's smaller than 80% of original
                            let delta_ratio = delta_data.len() as f64 / data.len() as f64;

                            if delta_ratio < 0.80 {
                                info!(
                                    oid = %oid,
                                    original_size = data.len(),
                                    delta_size = delta_data.len(),
                                    ratio = delta_ratio,
                                    "Delta compression beneficial, storing delta"
                                );

                                // Store delta
                                let delta_key = format!("deltas/{}", oid.to_hex());
                                let compressed_delta =
                                    if let Some(smart_comp) = &self.smart_compressor {
                                        smart_comp.compress_typed(
                                            &delta_data,
                                            CompressionObjectType::Unknown,
                                        )?
                                    } else {
                                        self.compressor.compress(&delta_data)?
                                    };

                                self.storage.put(&delta_key, &compressed_delta).await?;

                                // Store delta metadata (base OID reference + chain depth)
                                let new_depth = base_depth + 1;
                                let delta_meta =
                                    format!("base:{}:depth:{}", base_oid.to_hex(), new_depth);
                                let meta_key = format!("deltas/{}.meta", oid.to_hex());
                                self.storage.put(&meta_key, delta_meta.as_bytes()).await?;

                                debug!(
                                    oid = %oid,
                                    base_oid = %base_oid,
                                    depth = new_depth,
                                    "Stored delta with chain depth"
                                );

                                // Update metrics
                                let mut metrics = self.metrics.write().await;
                                metrics.record_write(data.len() as u64, true);

                                // Cache original data (skip large objects)
                                if data.len() <= MAX_CACHEABLE_OBJECT_SIZE {
                                    self.cache.insert(oid, Arc::new(data.to_vec())).await;
                                }

                                // Add to similarity detector for future matching
                                let mut detector = self.similarity_detector.write().await;
                                detector.add_object(metadata);

                                return Ok(oid);
                            } else {
                                debug!(
                                    oid = %oid,
                                    delta_ratio,
                                    "Delta not beneficial, using standard storage"
                                );
                            }
                        } // Close depth check else branch
                    }
                    Err(e) => {
                        warn!(
                            oid = %oid,
                            base_oid = %base_oid,
                            error = %e,
                            "Failed to read base object, using standard storage"
                        );
                    }
                }
            } // Close else block for oid != base_oid check
        }

        // No similar object found or delta not beneficial
        // Add metadata to detector for future comparisons
        let mut detector = self.similarity_detector.write().await;
        detector.add_object(metadata);
        drop(detector);

        // Fall back to standard write
        self.write_with_path(obj_type, data, filename).await
    }

    /// Attempt delta compression against a caller-nominated base object,
    /// bypassing `SimilarityDetector`'s byte-sampling search entirely.
    ///
    /// This exists for the P4a pHash-guided image delta-base nomination:
    /// pHash can identify perceptually-similar images that byte-sampling
    /// misses (e.g. re-compressed/re-graded exports), but pHash is
    /// advisory-only — it just picks *which* object to try. This method
    /// still enforces every existing safety gate (self-reference, delta
    /// cycle, `MAX_DELTA_DEPTH`, and the 80%-of-original size gate), so a
    /// bad nomination costs one failed delta attempt and never produces a
    /// wrong result.
    ///
    /// Returns `Ok(Some(oid))` if a delta was created and stored.
    /// Returns `Ok(None)` (never an error) if the base was unreadable, would
    /// create a cycle/exceeds chain depth, or the delta failed the 80% gate
    /// — callers should fall back to their normal write path in that case.
    pub async fn write_delta_against_base(
        &self,
        obj_type: ObjectType,
        data: &[u8],
        filename: &str,
        forced_base_oid: Oid,
    ) -> anyhow::Result<Option<Oid>> {
        if !self.delta_enabled {
            return Ok(None);
        }

        let oid = Oid::hash(data);

        // CRITICAL: Prevent self-referencing delta (OID == base OID)
        if oid == forced_base_oid {
            return Ok(None);
        }

        // Read base object; a bad/missing nomination just means "no delta"
        let base_data = match self.read(&forced_base_oid).await {
            Ok(d) => d,
            Err(e) => {
                debug!(
                    oid = %oid,
                    base_oid = %forced_base_oid,
                    error = %e,
                    "phash-nominated base unreadable, skipping delta attempt"
                );
                return Ok(None);
            }
        };

        // Same chain-depth and cycle guards as write_with_delta
        let base_depth = self.get_delta_depth(&forced_base_oid).await.unwrap_or(0);
        let would_create_cycle = self
            .delta_chain_contains(&forced_base_oid, &oid)
            .await
            .unwrap_or(false);

        if would_create_cycle || base_depth >= MAX_DELTA_DEPTH {
            return Ok(None);
        }

        let delta = DeltaEncoder::encode(&base_data, data);
        let delta_data = delta.to_bytes();

        // Only use delta if it's smaller than 80% of original — this is the
        // gate that actually decides, not the pHash nomination.
        let delta_ratio = delta_data.len() as f64 / data.len() as f64;
        if delta_ratio >= 0.80 {
            debug!(
                oid = %oid,
                base_oid = %forced_base_oid,
                delta_ratio,
                "phash-nominated delta not beneficial, skipping"
            );
            return Ok(None);
        }

        info!(
            oid = %oid,
            base_oid = %forced_base_oid,
            original_size = data.len(),
            delta_size = delta_data.len(),
            ratio = delta_ratio,
            "phash-nominated delta beneficial, storing delta"
        );

        let delta_key = format!("deltas/{}", oid.to_hex());
        let compressed_delta = if let Some(smart_comp) = &self.smart_compressor {
            smart_comp.compress_typed(&delta_data, CompressionObjectType::Unknown)?
        } else {
            self.compressor.compress(&delta_data)?
        };

        self.storage.put(&delta_key, &compressed_delta).await?;

        let new_depth = base_depth + 1;
        let delta_meta = format!("base:{}:depth:{}", forced_base_oid.to_hex(), new_depth);
        let meta_key = format!("deltas/{}.meta", oid.to_hex());
        self.storage.put(&meta_key, delta_meta.as_bytes()).await?;

        let mut metrics = self.metrics.write().await;
        metrics.record_write(data.len() as u64, true);
        drop(metrics);

        if data.len() <= MAX_CACHEABLE_OBJECT_SIZE {
            self.cache.insert(oid, Arc::new(data.to_vec())).await;
        }

        // Add to similarity detector so future byte-sampling deltas can also
        // consider this object as a candidate base.
        let mut metadata = crate::similarity::ObjectMetadata::new(
            oid,
            data.len(),
            obj_type,
            if filename.is_empty() {
                None
            } else {
                Some(filename.to_string())
            },
        );
        metadata.generate_samples(data);
        let mut detector = self.similarity_detector.write().await;
        detector.add_object(metadata);
        drop(detector);

        Ok(Some(oid))
    }

    /// Store the chunked blob `oid` as a ZP prefix difference against `base`
    /// and drop its manifest (Hook 2). `depth` is the depth the stored
    /// version gets: it must be `base`'s depth + 1 and at most
    /// `CHUNKED_ZP_MAX_DEPTH`. Returns the bytes written (delta + meta), or
    /// `None` when nothing was changed: not chunked, over the cap or the
    /// size limit, no gain (`delta + meta >= max_bytes`), or `base` leads back
    /// to `oid`.
    ///
    /// Write order: payload, then `.meta` (the commit marker), then a BLAKE3
    /// read-back of the whole chain, and only then the manifest delete. Until
    /// that last step every reader takes the manifest, so any stop leaves
    /// every version readable; fsck treats a half-written pair beside a
    /// manifest as a leftover, not damage. A failed read-back deletes the pair
    /// and returns an error. A leftover pair from an earlier stop is deleted
    /// first and the delta re-encoded: it is never trusted.
    ///
    /// **The caller must hold a lock that keeps every other converter of the
    /// same repository out** (gc takes `.mediagit/gc.lock`): the leftover
    /// delete above would otherwise remove a pair another converter has just
    /// committed. The manifest re-check narrows that window; it does not close it.
    pub async fn store_chunked_as_prefix_delta(
        &self,
        oid: &Oid,
        base: &Oid,
        depth: u8,
        max_bytes: u64,
    ) -> anyhow::Result<Option<u64>> {
        use crate::delta::PREALLOC_LIMIT;
        if oid == base || depth > CHUNKED_ZP_MAX_DEPTH {
            return Ok(None);
        }
        let Some(manifest) = self.get_chunk_manifest(oid).await? else {
            return Ok(None);
        };
        if manifest.total_size as usize > PREALLOC_LIMIT {
            return Ok(None);
        }
        if let Some(m) = self.get_chunk_manifest(base).await?
            && m.total_size as usize > PREALLOC_LIMIT
        {
            return Ok(None);
        }
        // A base with a manifest is read from it, whatever a leftover says.
        let base_depth = if self.is_chunked(base).await? {
            0
        } else {
            self.get_delta_depth(base).await?
        };
        if base_depth + 1 != depth || self.delta_chain_contains(base, oid).await? {
            return Ok(None);
        }

        let hex = oid.to_hex();
        let (delta_key, meta_key) = (format!("deltas/{hex}"), format!("deltas/{hex}.meta"));
        let packed = {
            let base_data = self.read(base).await?;
            let target = self.read(oid).await?;
            let Some(delta) = DeltaEncoder::encode_prefix(&base_data, &target) else {
                return Ok(None);
            };
            drop(base_data);
            let bytes = delta.to_bytes();
            let size = target.len();
            drop(target);
            drop(delta);
            let packed = if let Some(sc) = &self.smart_compressor {
                sc.compress_typed(&bytes, CompressionObjectType::Unknown)?
            } else {
                self.compressor.compress(&bytes)?
            };
            (packed, size)
        };
        let (packed, size) = packed;
        let meta = format!("base:{}:depth:{}:size:{}", base.to_hex(), depth, size);
        let written = (packed.len() + meta.len()) as u64;
        if written >= max_bytes {
            return Ok(None);
        }

        // Another converter may have finished while this one encoded. Its pair
        // is valid and its manifest is gone: do not touch it. (The caller's
        // lock is what closes the window between this check and the delete.)
        if !self.is_chunked(oid).await? {
            return Ok(None);
        }
        // Never trust a leftover pair of an interrupted convert.
        for key in [&meta_key, &delta_key] {
            if self.storage.exists(key).await? {
                self.storage.delete(key).await?;
            }
        }
        self.storage.put(&delta_key, &packed).await?;
        drop(packed);
        let verified = match self.storage.put(&meta_key, meta.as_bytes()).await {
            Ok(()) => self.verify_blob_delta(oid).await,
            Err(e) => Err(e),
        };
        if let Err(e) = verified {
            let _ = self.storage.delete(&meta_key).await;
            let _ = self.storage.delete(&delta_key).await;
            return Err(e.context(format!("ZP read-back of {oid} failed; kept as it was")));
        }
        self.storage
            .delete(&format!("manifests/{hex}"))
            .await
            .map_err(|e| e.context(format!("deleting the manifest of {oid}")))?;
        self.cache.invalidate(oid).await;
        Ok(Some(written))
    }

    /// Reconstruct a `deltas/<oid>` blob and check its BLAKE3 (every hop is
    /// checked on the way). The cache is not consulted for `oid` itself;
    /// a failure empties it so no later check passes on a stale base.
    pub async fn verify_blob_delta(&self, oid: &Oid) -> anyhow::Result<()> {
        let res = self.read_delta(oid).await.map(|_| ());
        if res.is_err() {
            // A failed chain may have cached a base it never verified.
            self.cache.invalidate_all();
        }
        res
    }

    /// Get the delta chain depth for an object
    ///
    /// Returns 0 if object is not a delta (full object), else the number of
    /// hops to a full object, counted by **walking the `.meta` bases**. The
    /// `depth:` number a meta carries is never read: it is the depth at write
    /// time, and a later convert of the base lengthens every chain below it
    /// without touching their metas. A hop whose base has a manifest ends the
    /// walk (that base is read from the manifest, whatever a leftover says).
    async fn get_delta_depth(&self, oid: &Oid) -> anyhow::Result<u8> {
        let mut cur = *oid;
        let mut depth = 0u8;
        while depth < 64 {
            let meta_key = format!("deltas/{}.meta", cur.to_hex());
            if !self.storage.exists(&meta_key).await? {
                break;
            }
            let meta = String::from_utf8(self.storage.get(&meta_key).await?).map_err(|e| {
                anyhow::anyhow!("Invalid delta metadata encoding in get_delta_depth: {}", e)
            })?;
            let base = meta
                .trim()
                .strip_prefix("base:")
                .and_then(|r| r.split(':').next())
                .ok_or_else(|| anyhow::anyhow!("Invalid delta metadata format: {meta}"))?;
            cur = Oid::from_hex(base)?;
            depth += 1;
            if self.is_chunked(&cur).await? {
                break;
            }
        }
        Ok(depth)
    }

    /// Check if a target OID exists in the delta chain starting from a given OID
    ///
    /// This is used to prevent creating circular delta references.
    /// Walks the delta chain from `start_oid` and returns true if `target_oid` is found.
    ///
    /// # Arguments
    ///
    /// * `start_oid` - Starting point of the delta chain to check
    /// * `target_oid` - OID to search for in the chain
    ///
    /// # Returns
    ///
    /// True if target_oid is found in the chain, false otherwise
    async fn delta_chain_contains(
        &self,
        start_oid: &Oid,
        target_oid: &Oid,
    ) -> anyhow::Result<bool> {
        let mut current_oid = *start_oid;
        let mut visited = std::collections::HashSet::new();

        // Walk the chain with depth limit to prevent infinite loops
        for _ in 0..=MAX_DELTA_DEPTH {
            // Check if current matches target
            if current_oid == *target_oid {
                return Ok(true);
            }

            // Check for cycles in our walk
            if !visited.insert(current_oid) {
                // Already visited this OID, we're in a cycle (shouldn't happen but be safe)
                return Ok(false);
            }

            // Try to get the base OID of current
            let meta_key = format!("deltas/{}.meta", current_oid.to_hex());
            if !self.storage.exists(&meta_key).await? {
                // Not a delta, end of chain
                return Ok(false);
            }

            // Parse base OID from metadata
            let meta_data = self.storage.get(&meta_key).await?;
            let meta_str = String::from_utf8(meta_data)?;
            let after_prefix = meta_str
                .strip_prefix("base:")
                .ok_or_else(|| anyhow::anyhow!("Invalid delta metadata format"))?
                .trim();

            // Handle both formats: "base:{oid}:depth:{n}" and legacy "base:{oid}"
            let base_oid_hex = if let Some(idx) = after_prefix.find(":depth:") {
                &after_prefix[..idx]
            } else {
                after_prefix
            };

            current_oid = Oid::from_hex(base_oid_hex)?;
        }

        // Exceeded depth limit without finding target
        Ok(false)
    }

    /// Check whether `target` appears in the on-disk chunk-delta chain starting
    /// at `start`. Used to prevent writing a chunk-delta whose base chain
    /// already leads back to the new chunk (which would produce the 2-cycle
    /// observed in parallel add workflows).
    ///
    /// Bounded by `MAX_DELTA_DEPTH`; treats malformed meta / missing base as
    /// "not in chain" (terminal) — we are only interested in *our* OID
    /// appearing on the path.
    pub async fn chunk_delta_chain_contains(
        &self,
        start: &Oid,
        target: &Oid,
    ) -> anyhow::Result<bool> {
        Ok(chunk_delta_chain_contains_impl(&*self.storage, *start, *target).await)
    }

    /// Reconstruct a delta-encoded object
    ///
    /// Reads the delta metadata to find the base object, then applies
    /// the delta to reconstruct the original object.
    ///
    /// # Arguments
    ///
    /// * `oid` - Object identifier of the delta-encoded object
    ///
    /// # Returns
    ///
    /// The reconstructed object content
    pub(super) async fn read_delta(&self, oid: &Oid) -> anyhow::Result<Vec<u8>> {
        debug!(oid = %oid, "Reconstructing delta-encoded object");

        // Read delta metadata to get base OID
        let meta_key = format!("deltas/{}.meta", oid.to_hex());
        let meta_data = self
            .storage
            .get(&meta_key)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read delta metadata for {}: {}", oid, e))?;

        // Parse base OID from metadata (format: "base:{hex_oid}:depth:{n}" or legacy "base:{hex_oid}")
        let meta_str = String::from_utf8(meta_data)
            .map_err(|e| anyhow::anyhow!("Invalid delta metadata encoding: {}", e))?;

        let after_prefix = meta_str
            .strip_prefix("base:")
            .ok_or_else(|| anyhow::anyhow!("Invalid delta metadata format: {}", meta_str))?
            .trim();

        // Handle both formats: "base:{oid}:depth:{n}" and legacy "base:{oid}"
        let base_oid_hex = if let Some(idx) = after_prefix.find(":depth:") {
            &after_prefix[..idx]
        } else {
            after_prefix
        };

        let base_oid = Oid::from_hex(base_oid_hex)
            .map_err(|e| anyhow::anyhow!("Invalid base OID in delta metadata: {}", e))?;

        debug!(
            oid = %oid,
            base_oid = %base_oid,
            "Found delta base object"
        );

        // Read delta data
        let delta_key = format!("deltas/{}", oid.to_hex());
        let compressed_delta = self
            .storage
            .get(&delta_key)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read delta data for {}: {}", oid, e))?;

        // Decompress delta
        let delta_bytes = if let Some(smart_comp) = &self.smart_compressor {
            decompress_typed_blocking(smart_comp.clone(), compressed_delta)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to decompress delta: {}", e))?
        } else {
            decompress_blocking(self.compressor.clone(), compressed_delta)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to decompress delta: {}", e))?
        };

        // Parse and apply delta
        let delta = Delta::from_bytes(&delta_bytes)
            .map_err(|e| anyhow::anyhow!("Failed to parse delta: {}", e))?;
        let delta_size = delta_bytes.len();
        drop(delta_bytes);

        // Large results share one byte budget: base + result are both alive
        // while the delta applies. Taken after the delta is read, before the
        // base is. Inner hops of a chain are not charged again (a nested
        // acquire could deadlock); each is about the size of this one.
        let _permit = if delta.result_size > LARGE_DECODE_BYTES {
            Some(
                self.decode_budget
                    .acquire(delta.base_size.saturating_add(delta.result_size), || false)
                    .await?,
            )
        } else {
            None
        };

        // Read base object (this may recursively read another delta, with depth limit)
        // To prevent infinite recursion, we track depth via a simple counter
        let base_data = self.read_delta_with_depth(&base_oid, 1).await?;

        let reconstructed = DeltaDecoder::apply_for_oid(&base_data, &delta, oid)
            .map_err(|e| anyhow::anyhow!("Failed to apply delta: {}", e))?;

        // Verify integrity
        let computed_oid = Oid::hash(&reconstructed);
        if computed_oid != *oid {
            anyhow::bail!(
                "Delta reconstruction failed: expected OID {}, computed {}",
                oid,
                computed_oid
            );
        }

        let base_size = base_data.len();
        drop(base_data);
        drop(delta);
        info!(
            oid = %oid,
            base_oid = %base_oid,
            base_size,
            delta_size,
            result_size = reconstructed.len(),
            "Successfully reconstructed delta-encoded object"
        );

        // Cache reconstructed data (skip large objects)
        if reconstructed.len() <= MAX_CACHEABLE_OBJECT_SIZE {
            self.cache
                .insert(*oid, Arc::new(reconstructed.clone()))
                .await;
        }

        Ok(reconstructed)
    }

    /// Read delta with depth tracking and circular reference detection
    ///
    /// Maximum delta chain depth is 10 levels (consistent with MAX_DELTA_DEPTH).
    /// Uses Box::pin to handle async recursion.
    /// Tracks visited OIDs to detect actual circular references.
    fn read_delta_with_depth(
        &self,
        oid: &Oid,
        depth: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<Vec<u8>>> + Send + '_>>
    {
        let oid = *oid;
        // Create a new visited set for the initial call
        let visited = std::collections::HashSet::new();
        self.read_delta_with_depth_internal(oid, depth, visited)
    }

    /// Internal delta reading with visited set for circular reference detection
    fn read_delta_with_depth_internal(
        &self,
        oid: Oid,
        depth: usize,
        mut visited: std::collections::HashSet<Oid>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<Vec<u8>>> + Send + '_>>
    {
        Box::pin(async move {
            // Use the same limit as the write side (MAX_DELTA_DEPTH = 10)
            const MAX_DELTA_CHAIN_DEPTH: usize = MAX_DELTA_DEPTH as usize;

            // Check for circular reference FIRST (before depth check)
            if !visited.insert(oid) {
                anyhow::bail!("Circular reference detected in delta chain at OID {}", oid);
            }

            if depth > MAX_DELTA_CHAIN_DEPTH {
                anyhow::bail!(
                    "Delta chain too deep (> {}): chain starting at {}",
                    MAX_DELTA_CHAIN_DEPTH,
                    oid
                );
            }

            // Check cache first
            if let Some(cached) = self.cache.get(&oid).await {
                return Ok((*cached).clone());
            }

            // Manifest first: a stale `deltas/<oid>` next to a manifest (an
            // aborted conversion) must never shadow the intact chunked copy.
            let manifest_key = format!("manifests/{}", oid.to_hex());
            if self.storage.exists(&manifest_key).await? {
                return self.read_chunked(&oid).await;
            }

            // Check if this is also a delta
            let meta_key = format!("deltas/{}.meta", oid.to_hex());
            if self.storage.exists(&meta_key).await? {
                // Read delta metadata (format: "base:{oid}:depth:{n}" or legacy "base:{oid}")
                let meta_data = self.storage.get(&meta_key).await?;
                let meta_str = String::from_utf8(meta_data)?;
                let after_prefix = meta_str
                    .strip_prefix("base:")
                    .ok_or_else(|| anyhow::anyhow!("Invalid delta metadata format"))?
                    .trim();
                // Handle both formats
                let base_oid_hex = if let Some(idx) = after_prefix.find(":depth:") {
                    &after_prefix[..idx]
                } else {
                    after_prefix
                };
                let base_oid = Oid::from_hex(base_oid_hex)?;

                // Recursively read base with incremented depth, passing the visited set
                let base_data = self
                    .read_delta_with_depth_internal(base_oid, depth + 1, visited)
                    .await?;

                // Read and apply delta
                let delta_key = format!("deltas/{}", oid.to_hex());
                let compressed_delta = self.storage.get(&delta_key).await?;
                let delta_bytes = if let Some(smart_comp) = &self.smart_compressor {
                    decompress_typed_blocking(smart_comp.clone(), compressed_delta).await?
                } else {
                    decompress_blocking(self.compressor.clone(), compressed_delta).await?
                };

                let delta = Delta::from_bytes(&delta_bytes)?;
                drop(delta_bytes);
                let reconstructed = DeltaDecoder::apply_for_oid(&base_data, &delta, &oid)?;
                drop(base_data);
                drop(delta);

                // Cache (small objects only) and return
                if reconstructed.len() <= MAX_CACHEABLE_OBJECT_SIZE {
                    self.cache
                        .insert(oid, Arc::new(reconstructed.clone()))
                        .await;
                }
                return Ok(reconstructed);
            }

            // Not a delta - try other storage methods

            // Try loose object
            let key = oid.to_hex();
            if let Ok(storage_data) = self.storage.get(&key).await {
                let data = if let Some(smart_comp) = &self.smart_compressor {
                    decompress_typed_blocking(smart_comp.clone(), storage_data.clone())
                        .await
                        .unwrap_or(storage_data)
                } else {
                    let fallback = storage_data.clone();
                    decompress_blocking(self.compressor.clone(), storage_data)
                        .await
                        .unwrap_or(fallback)
                };

                if data.len() <= MAX_CACHEABLE_OBJECT_SIZE {
                    self.cache.insert(oid, Arc::new(data.clone())).await;
                }
                return Ok(data);
            }

            // Try pack files
            self.read_packed_object(&oid).await
        })
    }
}

/// The `:size:<n>` field of a delta meta, if present.
pub(crate) fn meta_size(meta: &str) -> Option<u64> {
    meta.split(":size:").nth(1)?.trim().parse().ok()
}

#[cfg(test)]
mod phash_delta_tests {
    use super::*;
    use mediagit_storage::mock::MockBackend;
    use std::sync::Arc as StdArc;

    #[tokio::test]
    async fn test_write_delta_against_base_success() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        // Base and target share a long common prefix/suffix so the delta is
        // well under 80% of the target size.
        let mut base = vec![b'a'; 10_000];
        base.extend_from_slice(b"UNIQUE_TAIL_BASE");
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();

        let mut target = vec![b'a'; 10_000];
        target.extend_from_slice(b"UNIQUE_TAIL_TARG");

        let result = odb
            .write_delta_against_base(ObjectType::Blob, &target, "img.jpg", base_oid)
            .await
            .unwrap();

        assert!(result.is_some(), "expected delta to be accepted");
        let oid = result.unwrap();
        assert_eq!(oid, Oid::hash(&target));

        // Delta metadata must reference the forced base.
        let meta_key = format!("deltas/{}.meta", oid.to_hex());
        assert!(odb.storage.exists(&meta_key).await.unwrap());

        // Reading back must reconstruct the original target bytes.
        let read_back = odb.read(&oid).await.unwrap();
        assert_eq!(read_back, target);
    }

    #[tokio::test]
    async fn test_write_delta_against_base_unreadable_base_returns_none() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let target = b"some target content".to_vec();
        let nonexistent_base = Oid::hash(b"never written");

        let result = odb
            .write_delta_against_base(ObjectType::Blob, &target, "img.jpg", nonexistent_base)
            .await
            .unwrap();

        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_write_delta_against_base_self_reference_returns_none() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        let data = b"identical data".to_vec();
        let oid = Oid::hash(&data);

        let result = odb
            .write_delta_against_base(ObjectType::Blob, &data, "img.jpg", oid)
            .await
            .unwrap();

        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_write_delta_against_base_rejects_when_gate_fails() {
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::new(storage, 100);

        // Completely unrelated content, generated so neither the base nor
        // the target contains long repeated/matching runs: the delta will
        // not be smaller than 80% of the target, so the gate must reject it
        // and no delta metadata should be written.
        fn pseudo_random_bytes(seed: u64, len: usize) -> Vec<u8> {
            let mut state = seed;
            (0..len)
                .map(|_| {
                    // xorshift64
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state & 0xff) as u8
                })
                .collect()
        }

        let base = pseudo_random_bytes(0x1234_5678_9abc_def0, 5000);
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();

        let target = pseudo_random_bytes(0x0fed_cba9_8765_4321, 5000);

        let result = odb
            .write_delta_against_base(ObjectType::Blob, &target, "img.jpg", base_oid)
            .await
            .unwrap();

        assert!(result.is_none(), "gate should have rejected a poor delta");

        let target_oid = Oid::hash(&target);
        let meta_key = format!("deltas/{}.meta", target_oid.to_hex());
        assert!(!odb.storage.exists(&meta_key).await.unwrap());
    }

    // ---- ZP (prefix) blob deltas in `deltas/` ----

    fn varied(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| ((i * 31 + (i >> 7) * 17) as u8).wrapping_add(seed))
            .collect()
    }

    /// Store `target` as a ZP delta of `base` under `deltas/`, with `meta`.
    async fn put_zp(odb: &ObjectDatabase, base: &[u8], target: &[u8], meta: &str) -> Oid {
        let oid = Oid::hash(target);
        let bytes = DeltaEncoder::encode_prefix(base, target)
            .expect("encode")
            .to_bytes();
        let packed = if let Some(sc) = &odb.smart_compressor {
            sc.compress_typed(&bytes, CompressionObjectType::Unknown)
                .unwrap()
        } else {
            odb.compressor.compress(&bytes).unwrap()
        };
        odb.storage
            .put(&format!("deltas/{}", oid.to_hex()), &packed)
            .await
            .unwrap();
        odb.storage
            .put(&format!("deltas/{}.meta", oid.to_hex()), meta.as_bytes())
            .await
            .unwrap();
        oid
    }

    #[tokio::test]
    async fn zp_blob_delta_reads_back() {
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let base = varied(50_000, 1);
        let mut target = base.clone();
        target[20_000..20_100].fill(7);
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let oid = put_zp(
            &odb,
            &base,
            &target,
            &format!("base:{}:depth:1", base_oid.to_hex()),
        )
        .await;
        odb.invalidate_cache(&oid).await;
        let got = odb.read(&oid).await.unwrap();
        assert_eq!(Oid::hash(&got), oid);
        assert_eq!(got, target);
        assert_eq!(odb.read(&base_oid).await.unwrap(), base);
    }

    #[tokio::test]
    async fn zp_blob_delta_chain_of_four() {
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let mut cur = varied(50_000, 2);
        let mut prev = odb.write(ObjectType::Blob, &cur).await.unwrap();
        let mut chain = vec![prev];
        for depth in 1..=4u8 {
            let mut next = cur.clone();
            next[depth as usize * 5_000..][..64].fill(depth);
            prev = put_zp(
                &odb,
                &cur,
                &next,
                &format!("base:{}:depth:{}", prev.to_hex(), depth),
            )
            .await;
            cur = next;
            chain.push(prev);
        }
        // Every version in the chain restores byte-exact: BLAKE3 == its oid.
        for oid in &chain {
            let fresh = ObjectDatabase::new(odb.storage.clone(), 100);
            assert_eq!(Oid::hash(&fresh.read(oid).await.unwrap()), *oid);
        }
        let fresh = ObjectDatabase::new(odb.storage.clone(), 100);
        assert_eq!(fresh.read(&prev).await.unwrap(), cur);
    }

    #[tokio::test]
    async fn zp_blob_delta_wrong_base_is_hash_error() {
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let base = varied(50_000, 3);
        let other = varied(50_000, 4); // same length, other bytes
        let mut target = base.clone();
        target[100..200].fill(9);
        let other_oid = odb.write(ObjectType::Blob, &other).await.unwrap();
        let oid = put_zp(
            &odb,
            &base,
            &target,
            &format!("base:{}:depth:1", other_oid.to_hex()),
        )
        .await;
        let fresh = ObjectDatabase::new(odb.storage.clone(), 100);
        let err = fresh.read(&oid).await.unwrap_err().to_string();
        assert!(!err.contains("apply_verified"), "got: {err}");
        assert!(
            err.contains("mismatch") || err.contains("zstd"),
            "got: {err}"
        );
    }

    #[tokio::test]
    async fn deep_read_prefers_manifest() {
        use crate::chunking::ChunkStrategy;
        let storage = StdArc::new(MockBackend::new());
        let mk = || {
            ObjectDatabase::with_optimizations(
                storage.clone(),
                100,
                Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
                false,
                0,
            )
        };
        let base = varied(2 * 1024 * 1024, 5);
        let base_oid = mk()
            .write_chunked(ObjectType::Blob, &base, "big.bin")
            .await
            .unwrap();
        // A stale, corrupt aborted-convert leftover next to the manifest.
        storage
            .put(&format!("deltas/{}", base_oid.to_hex()), b"garbage")
            .await
            .unwrap();
        storage
            .put(
                &format!("deltas/{}.meta", base_oid.to_hex()),
                format!("base:{}:depth:1", Oid::hash(b"nowhere").to_hex()).as_bytes(),
            )
            .await
            .unwrap();
        let mut top = base.clone();
        top[1000..1100].fill(1);
        let odb = mk();
        let top_oid = put_zp(
            &odb,
            &base,
            &top,
            &format!("base:{}:depth:2", base_oid.to_hex()),
        )
        .await;
        assert_eq!(mk().read(&top_oid).await.unwrap(), top);
    }

    #[tokio::test]
    async fn deep_delta_read_skips_cache_for_large() {
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let size = 12 * 1024 * 1024;
        let v0 = varied(size, 6);
        let mut v1 = v0.clone();
        v1[10..20].fill(1);
        let mut v2 = v1.clone();
        v2[30..40].fill(2);
        let o0 = odb.write(ObjectType::Blob, &v0).await.unwrap();
        let o1 = put_zp(&odb, &v0, &v1, &format!("base:{}:depth:1", o0.to_hex())).await;
        let o2 = put_zp(&odb, &v1, &v2, &format!("base:{}:depth:2", o1.to_hex())).await;
        let fresh = ObjectDatabase::new(odb.storage.clone(), 100);
        assert_eq!(fresh.read(&o2).await.unwrap().len(), size);
        assert!(fresh.cache.get(&o1).await.is_none(), "hop cached");
        assert!(fresh.cache.get(&o2).await.is_none());
    }

    #[tokio::test]
    async fn meta_size_parsed_and_depth_still_parsed() {
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let oid = Oid::hash(b"x");
        let meta = format!("base:{}:depth:3:size:9000000", Oid::hash(b"y").to_hex());
        odb.storage
            .put(&format!("deltas/{}.meta", oid.to_hex()), meta.as_bytes())
            .await
            .unwrap();
        // The stored `depth:3` is ignored: the base has no meta, so one hop.
        assert_eq!(odb.get_delta_depth(&oid).await.unwrap(), 1);
        assert_eq!(meta_size(&meta), Some(9_000_000));
        assert_eq!(meta_size("base:ab:depth:3"), None);
    }

    #[tokio::test]
    async fn failed_verify_leaves_no_cached_base() {
        let storage = StdArc::new(MockBackend::new());
        let writer = ObjectDatabase::new(storage.clone(), 100);
        let v0 = varied(50_000, 9);
        let mut v1 = v0.clone();
        v1[10..20].fill(1);
        let mut v2 = v1.clone();
        v2[30..40].fill(2);
        let o0 = writer.write(ObjectType::Blob, &v0).await.unwrap();
        let o1 = put_zp(&writer, &v0, &v1, &format!("base:{}:depth:1", o0.to_hex())).await;
        let o2 = put_zp(&writer, &v1, &v2, &format!("base:{}:depth:2", o1.to_hex())).await;
        let key = format!("deltas/{}", o2.to_hex());
        let mut bytes = storage.get(&key).await.unwrap();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xFF;
        storage.put(&key, &bytes).await.unwrap();
        let fresh = ObjectDatabase::new(storage, 100);
        assert!(fresh.verify_blob_delta(&o2).await.is_err());
        assert!(fresh.cache.get(&o1).await.is_none(), "base left cached");
    }

    #[tokio::test]
    async fn verify_blob_delta_catches_corruption() {
        let odb = ObjectDatabase::new(StdArc::new(MockBackend::new()), 100);
        let base = varied(50_000, 8);
        let mut target = base.clone();
        target[500..600].fill(3);
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let oid = put_zp(
            &odb,
            &base,
            &target,
            &format!("base:{}:depth:1", base_oid.to_hex()),
        )
        .await;
        odb.verify_blob_delta(&oid).await.unwrap();
        let key = format!("deltas/{}", oid.to_hex());
        let mut bytes = odb.storage.get(&key).await.unwrap();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xFF;
        odb.storage.put(&key, &bytes).await.unwrap();
        assert!(odb.verify_blob_delta(&oid).await.is_err());
    }

    // ---- T1: size without decode, decode budget ----

    fn sized_meta(base: &Oid, depth: u8, size: usize) -> String {
        format!("base:{}:depth:{}:size:{}", base.to_hex(), depth, size)
    }

    #[tokio::test]
    async fn is_large_blob_manifest_or_sized_meta() {
        use crate::chunking::ChunkStrategy;
        let storage = StdArc::new(MockBackend::new());
        let odb = ObjectDatabase::with_optimizations(
            storage.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
            false,
            0,
        );
        let base = varied(50_000, 10);
        let mut target = base.clone();
        target[100..200].fill(5);
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let sized = put_zp(
            &odb,
            &base,
            &target,
            &sized_meta(&base_oid, 1, target.len()),
        )
        .await;
        assert!(odb.is_large_blob(&sized).await.unwrap(), "sized meta");

        let big = varied(2 * 1024 * 1024, 11);
        let manifest = odb
            .write_chunked(ObjectType::Blob, &big, "big.bin")
            .await
            .unwrap();
        assert!(odb.is_large_blob(&manifest).await.unwrap(), "manifest");

        // An add-time delta (no `:size:`) and a whole object are not large.
        let mut t2 = base.clone();
        t2[300..400].fill(6);
        let zd = put_zp(
            &odb,
            &base,
            &t2,
            &format!("base:{}:depth:1", base_oid.to_hex()),
        )
        .await;
        assert!(!odb.is_large_blob(&zd).await.unwrap(), "add-time delta");
        assert!(!odb.is_large_blob(&base_oid).await.unwrap(), "whole object");
        assert!(!odb.is_large_blob(&Oid::hash(b"absent")).await.unwrap());
    }

    #[tokio::test]
    async fn get_object_size_never_decodes_sized_delta() {
        use mediagit_storage::mock::GetCountingBackend;
        let counting = StdArc::new(GetCountingBackend::new(StdArc::new(MockBackend::new())));
        let writer = ObjectDatabase::new(counting.clone(), 100);
        let base = varied(50_000, 12);
        let mut target = base.clone();
        target[100..200].fill(5);
        let base_oid = writer.write(ObjectType::Blob, &base).await.unwrap();
        let sized = put_zp(
            &writer,
            &base,
            &target,
            &sized_meta(&base_oid, 1, target.len()),
        )
        .await;
        let plain = put_zp(
            &writer,
            &base,
            &{
                let mut t = base.clone();
                t[7..9].fill(1);
                t
            },
            &format!("base:{}:depth:1", base_oid.to_hex()),
        )
        .await;

        let fresh = ObjectDatabase::new(counting.clone(), 100);
        counting.reset();
        assert_eq!(fresh.get_object_size(&sized).await.unwrap(), target.len());
        assert_eq!(counting.gets_of(&format!("deltas/{}", sized.to_hex())), 0);
        // Control: without `:size:` the size is only known by decoding.
        assert_eq!(fresh.get_object_size(&plain).await.unwrap(), base.len());
        assert_eq!(counting.gets_of(&format!("deltas/{}", plain.to_hex())), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn parallel_zp_reads_respect_budget() {
        const MIB: usize = 1024 * 1024;
        let storage = StdArc::new(MockBackend::new());
        let mut odb = ObjectDatabase::new(storage, 100);
        let base = varied(20 * MIB, 13);
        let base_oid = odb.write(ObjectType::Blob, &base).await.unwrap();
        let mut versions = Vec::new();
        for i in 0..8usize {
            let mut t = base.clone();
            t[i * 1000..i * 1000 + 64].fill(i as u8 + 1);
            let oid = put_zp(&odb, &base, &t, &sized_meta(&base_oid, 1, t.len())).await;
            versions.push((oid, Oid::hash(&t)));
        }
        let budget = 64 * MIB;
        odb.decode_budget = chunks::InflightBudget::new(budget);
        let odb = StdArc::new(odb);
        let mut tasks = Vec::new();
        for (oid, _) in versions.clone() {
            let odb = odb.clone();
            tasks.push(tokio::spawn(async move { odb.read(&oid).await.unwrap() }));
        }
        for (task, (oid, hash)) in tasks.into_iter().zip(versions) {
            let data = task.await.unwrap();
            assert_eq!(Oid::hash(&data), oid, "byte-exact");
            assert_eq!(hash, oid);
        }
        let peak = odb
            .decode_budget
            .peak
            .load(std::sync::atomic::Ordering::SeqCst);
        assert!(peak > 0, "the budget was never used");
        assert!(peak <= budget, "peak {peak} over budget {budget}");
    }
}
