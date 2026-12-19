// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

impl ContentChunker {
    /// Create a new content chunker with the specified strategy.
    ///
    /// Resolves the CDC seed the same way `with_seed` does (env override,
    /// falling back to `0`), so `TAKEWHALE_CDC_SEED` reaches call sites (e.g.
    /// examples, benches) that don't have a repo config to read.
    pub fn new(strategy: ChunkStrategy) -> Self {
        Self::with_seed(strategy, 0)
    }

    /// Create a new content chunker with the specified strategy and CDC seed.
    ///
    /// `seed` is resolved via [`resolve_cdc_seed`] — the `TAKEWHALE_CDC_SEED`
    /// env var overrides whatever is passed in here. `seed = 0` (with no env
    /// override) is byte-identical to unseeded/legacy boundaries.
    pub fn with_seed(strategy: ChunkStrategy, seed: u64) -> Self {
        Self {
            strategy,
            seed: resolve_cdc_seed(seed),
            stream_cuts: super::stream_cuts::stream_cuts_enabled(),
        }
    }

    /// Override the E2 stream-cut setting (tests pin both paths without env vars).
    #[cfg(test)]
    pub(crate) fn with_stream_cuts(mut self, on: bool) -> Self {
        self.stream_cuts = on;
        self
    }

    /// Chunk data according to the configured strategy
    pub async fn chunk(&self, data: &[u8], filename: &str) -> Result<Vec<ContentChunk>> {
        let chunks = match self.strategy {
            ChunkStrategy::Fixed { size } => self.chunk_fixed(data, size).await,
            ChunkStrategy::Rolling {
                avg_size,
                min_size,
                max_size,
            } => self.chunk_fastcdc(data, avg_size, min_size, max_size).await,
            ChunkStrategy::MediaAware => self.chunk_media_aware(data, filename).await,
        }?;
        // #114: configured sizes and media-aware structures (one MP4 atom, a
        // fallback "keep whole") are not bounded, so cap them here.
        if chunks.iter().all(|c| c.data.len() <= MAX_CHUNK_BYTES) {
            return Ok(chunks);
        }
        Ok(chunks.into_iter().flat_map(split_oversized).collect())
    }

    /// Chunk a file with streaming callback pattern (constant memory)
    ///
    /// This method processes large files without loading them entirely into memory.
    /// Each chunk is passed to the callback immediately and can be processed/stored,
    /// then dropped to free memory.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to the file to chunk
    /// * `on_chunk` - Async callback called for each chunk. The chunk should be
    ///   processed (e.g., written to storage) within the callback.
    ///
    /// # Returns
    ///
    /// Vector of chunk OIDs (only the identifiers, not the chunk data)
    ///
    /// # Memory Usage
    ///
    /// Memory is bounded by the chunk size (~8MB max for TB+ files) regardless
    /// of total file size.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use takewhale_versioning::chunking::{ContentChunker, ChunkStrategy};
    /// # async fn example() -> anyhow::Result<()> {
    /// let chunker = ContentChunker::new(ChunkStrategy::MediaAware);
    /// let chunk_oids = chunker.chunk_file_streaming(
    ///     "large_video.mp4",
    ///     |chunk| async move {
    ///         // Process chunk (e.g., write to storage)
    ///         println!("Got chunk: {} bytes", chunk.size);
    ///         Ok(())
    ///     }
    /// ).await?;
    /// println!("Created {} chunks", chunk_oids.len());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn chunk_file_streaming<P, F, Fut>(
        &self,
        path: P,
        mut on_chunk: F,
    ) -> Result<Vec<Oid>>
    where
        P: AsRef<std::path::Path>,
        F: FnMut(ContentChunk) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let path = path.as_ref();
        let file_size = std::fs::metadata(path)
            .map_err(|e| anyhow::anyhow!("Failed to get file metadata: {}", e))?
            .len();

        let mut chunk_oids = Vec::new();

        // Tier 1: Small files (< 10MB): Load into memory for fastest processing
        if file_size < 10 * 1024 * 1024 {
            let data = tokio::fs::read(path)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to read file: {}", e))?;
            let filename = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");

            let chunks = self.chunk(&data, filename).await?;
            for chunk in chunks {
                let oid = chunk.id;
                on_chunk(chunk).await?; // Process immediately
                chunk_oids.push(oid); // Only store the OID
            }
            return Ok(chunk_oids);
        }

        // Tier 2: Medium files (10-100MB): Load into memory but process with streaming callback
        // Still loads file, but processes chunks immediately to reduce peak memory
        if file_size < 100 * 1024 * 1024 {
            debug!(
                size = file_size,
                "Medium file: loading then streaming chunks"
            );
            let data = tokio::fs::read(path)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to read file: {}", e))?;
            let filename = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("unknown");

            // Use MediaAware chunking for better boundaries
            let chunks = self.chunk(&data, filename).await?;
            for chunk in chunks {
                let oid = chunk.id;
                on_chunk(chunk).await?; // Process immediately (allows GC of chunk data)
                chunk_oids.push(oid);
            }
            return Ok(chunk_oids);
        }

        // Large files: Stream with FastCDC content-defined chunking
        // FastCDC's StreamCDC uses gear table for O(1) boundary detection - fast enough for streaming
        let (avg_size, min_size, max_size) = get_chunk_params(file_size);
        info!(
            "FastCDC streaming: file_size={}, avg_chunk={}KB",
            file_size,
            avg_size / 1024
        );

        // Read file into memory for FastCDC (required by current API)
        // Note: FastCDC StreamCDC requires Read trait, but for truly streaming
        // we need to buffer chunks. Memory usage is bounded by max_chunk_size.
        let file =
            std::fs::File::open(path).map_err(|e| anyhow::anyhow!("Failed to open file: {}", e))?;

        // A10/XET: fastcdc::v2020::StreamCDC implements gear-hash cut-point skip
        // (advances min_size-window-1 bytes before testing the mask), matching
        // the XET/HuggingFace CDC optimization. No hand-rolled skip needed.
        let chunker = fastcdc::v2020::StreamCDC::with_level_and_seed(
            file,
            min_size,
            avg_size,
            max_size,
            fastcdc::v2020::Normalization::Level1,
            self.seed,
        );

        for result in chunker {
            let entry = result.map_err(|e| anyhow::anyhow!("FastCDC stream error: {}", e))?;
            let id = Oid::hash(&entry.data);

            let chunk = ContentChunk {
                id,
                data: entry.data,
                offset: entry.offset,
                size: entry.length,
                chunk_type: ChunkType::Generic,
                perceptual_hash: None,
                codec_hint: CodecHint::Unknown,
            };

            on_chunk(chunk).await?;
            chunk_oids.push(id);
        }

        info!(
            "FastCDC streaming complete: {} chunks created",
            chunk_oids.len()
        );
        Ok(chunk_oids)
    }

    /// Collect chunks from a file synchronously, sending each through a `tokio::sync::mpsc` channel.
    ///
    /// Designed for use inside `tokio::task::spawn_blocking` to avoid blocking the tokio
    /// executor with synchronous FastCDC file I/O.  The caller should spawn a blocking task,
    /// then receive from the corresponding `tokio::sync::mpsc::Receiver` in async context.
    ///
    /// Uses `memmap2` to memory-map the file so the existing format-aware parsers
    /// (`chunk_mp4`, `chunk_matroska`, `chunk_avi`) can operate on files of any size,
    /// not just those below the 100 MB in-memory threshold.  Falls back to `StreamCDC`
    /// when mmap is unavailable (network filesystems, permission issues, 32-bit targets
    /// with very large files) or when format parsing returns an error.
    ///
    /// # Errors
    /// Returns an error if the file cannot be opened, read, or if the receiver has been dropped.
    pub fn collect_file_chunks_blocking<P: AsRef<std::path::Path>>(
        &self,
        path: P,
        sender: tokio::sync::mpsc::Sender<ContentChunk>,
    ) -> anyhow::Result<()> {
        self.collect_file_chunks_with(
            path,
            sender,
            super::safetensors_stream::tensor_delta_enabled(),
        )
    }

    /// [`Self::collect_file_chunks_blocking`] with the `.safetensors` walker
    /// switch passed in (the public entry reads `TAKEWHALE_TENSOR_DELTA`).
    #[allow(unsafe_code)] // audited: read-only mmap, file not modified while mapped
    pub(crate) fn collect_file_chunks_with<P: AsRef<std::path::Path>>(
        &self,
        path: P,
        sender: tokio::sync::mpsc::Sender<ContentChunk>,
        tensor_walker: bool,
    ) -> anyhow::Result<()> {
        let path = path.as_ref();
        let file_size = std::fs::metadata(path)
            .map_err(|e| {
                anyhow::anyhow!("Failed to read file metadata '{}': {}", path.display(), e)
            })?
            .len();

        if file_size == 0 {
            return Ok(());
        }

        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

        let ext = std::path::Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();

        // Only use mmap + format-aware chunking for extensions that have a dedicated
        // structure-aware parser (container formats where splitting at structural
        // boundaries genuinely improves deduplication).  All other files go straight
        // to StreamCDC so that chunk boundaries stay content-defined and
        // delta-compressible — matching the behaviour of v0.2.5-beta.1.
        let has_structure_parser = {
            matches!(
                ext.as_str(),
                // Video containers with dedicated parsers
                "avi" | "riff" | "mp4" | "mov" | "m4v" | "m4a" | "3gp"
                    | "mkv" | "webm" | "mka" | "mk3d"
                    // 3D model containers with dedicated parsers
                    | "glb" | "gltf" | "obj" | "stl" | "ply" | "fbx" | "blend"
            )
        };

        // Frame-aligned streaming walker for the MP4 family, at any size. A
        // parse or validation error (nothing emitted yet) falls through to the
        // paths below. A run-time error fails the add: no partial manifest is
        // written (orphan chunks remain until gc).
        let mut walker_declined = false;
        if matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "m4a" | "3gp")
            && super::mp4_stream::frame_chunker_enabled()
        {
            let mut file = std::fs::File::open(path)
                .map_err(|e| anyhow::anyhow!("Failed to open file '{}': {}", path.display(), e))?;
            match super::mp4_stream::Mp4Plan::build(&mut file) {
                Ok(plan) => {
                    return plan.run(&mut file, self.seed, &mut |chunk| {
                        send_capped(&sender, chunk)
                    });
                }
                Err(e) => {
                    walker_declined = true;
                    debug!(
                        path = %path.display(),
                        error = %e,
                        "frame-aligned MP4 walker declined, using existing path"
                    );
                }
            }
        }

        // Fixed-chunk safetensors walker (knob-gated). A parse error before the
        // first chunk is emitted falls through to the paths below.
        if ext == "safetensors" && tensor_walker {
            let mut file = std::fs::File::open(path)
                .map_err(|e| anyhow::anyhow!("Failed to open file '{}': {}", path.display(), e))?;
            let mut emitted = false;
            let r = super::safetensors_stream::chunk_file(&mut file, file_size, &mut |chunk| {
                emitted = true;
                send_capped(&sender, chunk)
            });
            match r {
                Ok(()) => return Ok(()),
                Err(e) if emitted => return Err(e),
                Err(e) => debug!(
                    path = %path.display(),
                    error = %e,
                    "safetensors walker declined, using existing path"
                ),
            }
        }

        // E2 stream-boundary cuts (knob-gated). Declines (falls through) on a
        // missing magic, an mmap failure, or a file above the container cap.
        if self.stream_cuts
            && super::stream_cuts::is_stream_cut_ext(&ext)
            && self.collect_stream_cuts(path, file_size, &ext, &sender)?
        {
            return Ok(());
        }

        let cap_bytes = container_chunk_cap_bytes();
        if has_structure_parser && file_size > cap_bytes {
            debug!(
                path = %path.display(),
                file_size,
                cap_bytes,
                "Container file exceeds chunk cap, using StreamCDC instead of format-aware walker"
            );
        }

        if has_structure_parser && file_size <= cap_bytes {
            let file = std::fs::File::open(path)
                .map_err(|e| anyhow::anyhow!("Failed to open file '{}': {}", path.display(), e))?;

            // Attempt memory-mapped I/O so the format-aware chunkers run on large files.
            // Safety: the file is opened read-only and the mapping is read-only.
            // On 32-bit targets, skip mmap for files whose size would overflow usize.
            #[cfg(target_pointer_width = "32")]
            let mmap_attempt: Option<memmap2::Mmap> = if file_size <= usize::MAX as u64 {
                unsafe { memmap2::Mmap::map(&file).ok() }
            } else {
                None
            };
            #[cfg(not(target_pointer_width = "32"))]
            let mmap_attempt: Option<memmap2::Mmap> = unsafe { memmap2::Mmap::map(&file).ok() };

            if let Some(mmap) = mmap_attempt {
                // Spin up a minimal current-thread tokio runtime.  We cannot reuse the
                // parent runtime because we're inside spawn_blocking.
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => match rt.block_on(async {
                        if walker_declined {
                            // Walker already parsed (and rejected) this file.
                            self.chunk_mp4_legacy(&mmap[..]).await
                        } else {
                            self.chunk(&mmap[..], filename).await
                        }
                    }) {
                        Ok(chunks) => {
                            debug!(
                                path = %path.display(),
                                chunks = chunks.len(),
                                "mmap format-aware chunking complete"
                            );
                            // send_capped: the legacy MP4 walker above does not go
                            // through `chunk()`, so it is split here (#114).
                            for chunk in chunks {
                                send_capped(&sender, chunk)?;
                            }
                            return Ok(());
                        }
                        Err(e) => {
                            warn!(
                                path = %path.display(),
                                error = %e,
                                "Format-aware chunking failed, falling back to StreamCDC"
                            );
                        }
                    },
                    Err(e) => {
                        warn!(
                            "Failed to build tokio runtime for mmap chunking ({}), \
                             falling back to StreamCDC",
                            e
                        );
                    }
                }
            } else {
                debug!(path = %path.display(), "mmap unavailable for container format, using StreamCDC");
            }
        }

        // StreamCDC: content-defined chunking (constant memory, all formats).
        // This is the primary path for non-container files and the fallback for
        // container files when mmap or format-aware parsing fails.
        // A10/XET: cut-point skip is built into fastcdc::v2020::StreamCDC — no mask
        // test runs until min_size bytes have been consumed per chunk.
        let (avg_size, min_size, max_size) = get_chunk_params(file_size);
        let file = std::fs::File::open(path)
            .map_err(|e| anyhow::anyhow!("Failed to open file '{}': {}", path.display(), e))?;
        let stream_cdc = fastcdc::v2020::StreamCDC::with_level_and_seed(
            file,
            min_size,
            avg_size,
            max_size,
            fastcdc::v2020::Normalization::Level1,
            self.seed,
        );

        // PERF-V10-PSD: this loop is the serial producer feeding N parallel
        // workers, and it does three quite different jobs. Splitting them is
        // what tells "boundary detection is the ceiling" (cdc) apart from
        // "hashing is the ceiling" (hash) apart from "the workers cannot keep
        // up and the producer is idle" (send_block) — three conclusions the
        // single `wall` number cannot distinguish, and which imply opposite
        // fixes. Timing is inert unless TAKEWHALE_BENCH=1.
        use crate::add_phases::{Phase, time};
        let mut stream_cdc = stream_cdc;
        while let Some(result) = time(Phase::Cdc, || stream_cdc.next()) {
            let entry = result.map_err(|e| anyhow::anyhow!("FastCDC streaming error: {}", e))?;
            let id = time(Phase::Hash, || Oid::hash(&entry.data));
            let chunk = ContentChunk {
                id,
                data: entry.data,
                offset: entry.offset,
                size: entry.length,
                chunk_type: ChunkType::Generic,
                perceptual_hash: None,
                codec_hint: CodecHint::Unknown,
            };
            time(Phase::SendBlock, || sender.blocking_send(chunk))
                .map_err(|_| anyhow::anyhow!("Chunk worker channel closed unexpectedly"))?;
        }

        Ok(())
    }

    /// E2 chunking of an in-memory buffer; `None` declines (see [`super::stream_cuts`]).
    pub(super) fn chunk_stream_cuts(&self, data: &[u8], ext: &str) -> Option<Vec<ContentChunk>> {
        let ranges = super::stream_cuts::chunk_ranges(
            data,
            ext,
            get_creative_chunk_params(data.len() as u64),
            self.seed,
        )?;
        Some(
            ranges
                .into_iter()
                .map(|(o, l)| stream_cuts_chunk(&data[o..o + l], o))
                .collect(),
        )
    }

    /// E2 chunking of `path` through a read-only mmap, sending chunks as they are
    /// cut (one chunk copy live at a time, no whole-file copy). Returns `Ok(false)`
    /// to decline: file above the container cap, mmap failure or no matching magic.
    #[allow(unsafe_code)] // audited: read-only mmap, file not modified while mapped
    pub(super) fn collect_stream_cuts(
        &self,
        path: &std::path::Path,
        file_size: u64,
        ext: &str,
        sender: &tokio::sync::mpsc::Sender<ContentChunk>,
    ) -> anyhow::Result<bool> {
        if file_size > container_chunk_cap_bytes() {
            return Ok(false);
        }
        let file = std::fs::File::open(path)
            .map_err(|e| anyhow::anyhow!("Failed to open file '{}': {}", path.display(), e))?;
        let Ok(mmap) = (unsafe { memmap2::Mmap::map(&file) }) else {
            return Ok(false);
        };
        let Some(ranges) = super::stream_cuts::chunk_ranges(
            &mmap[..],
            ext,
            get_creative_chunk_params(file_size),
            self.seed,
        ) else {
            return Ok(false);
        };
        for (o, l) in ranges {
            send_capped(sender, stream_cuts_chunk(&mmap[o..o + l], o))?;
        }
        Ok(true)
    }

    /// Fixed-size chunking
    pub(super) async fn chunk_fixed(
        &self,
        data: &[u8],
        chunk_size: usize,
    ) -> Result<Vec<ContentChunk>> {
        let mut chunks = Vec::new();
        let mut offset = 0u64;

        for chunk_data in data.chunks(chunk_size) {
            let id = Oid::hash(chunk_data);

            chunks.push(ContentChunk {
                id,
                data: chunk_data.to_vec(),
                offset,
                size: chunk_data.len(),
                chunk_type: ChunkType::Generic,
                perceptual_hash: None,
                codec_hint: CodecHint::Unknown,
            });

            offset += chunk_data.len() as u64;
        }

        debug!(
            chunks = chunks.len(),
            chunk_size = chunk_size,
            total_size = data.len(),
            "Fixed-size chunking complete"
        );

        Ok(chunks)
    }

    /// Content-defined chunking using FastCDC algorithm
    ///
    /// Uses gear table-based hashing for O(1) boundary detection per byte,
    /// approximately 10x faster than traditional rolling hash implementations.
    pub(super) async fn chunk_fastcdc(
        &self,
        data: &[u8],
        avg_size: usize,
        min_size: usize,
        max_size: usize,
    ) -> Result<Vec<ContentChunk>> {
        use fastcdc::v2020::FastCDC;

        let chunker = FastCDC::with_level_and_seed(
            data,
            min_size,
            avg_size,
            max_size,
            fastcdc::v2020::Normalization::Level1,
            self.seed,
        );
        let mut chunks = Vec::new();

        for entry in chunker {
            let chunk_data = &data[entry.offset..entry.offset + entry.length];
            let id = Oid::hash(chunk_data);

            chunks.push(ContentChunk {
                id,
                data: chunk_data.to_vec(),
                offset: entry.offset as u64,
                size: entry.length,
                chunk_type: ChunkType::Generic,
                perceptual_hash: None,
                codec_hint: CodecHint::Unknown,
            });
        }

        debug!(
            chunks = chunks.len(),
            avg_size = avg_size,
            total_size = data.len(),
            "FastCDC chunking complete"
        );

        Ok(chunks)
    }

    /// Media-aware chunking (parse file structure)
    pub(super) async fn chunk_media_aware(
        &self,
        data: &[u8],
        filename: &str,
    ) -> Result<Vec<ContentChunk>> {
        // Detect file type from extension
        // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- no fs access (extension only)
        let extension = std::path::Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");

        match extension.to_lowercase().as_str() {
            // Media - Structure-aware chunking
            "avi" | "riff" => self.chunk_avi(data).await,
            // WAV is RIFF-based audio but not interleaved A/V — use rolling CDC.
            // NOTE: measured (dedup_report corpus) does NOT route this through
            // the audio tier despite WAV being in its target format list — see
            // the "wav"/"flac" deviation note on the `flac` arm below.
            "wav" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                let chunks = self.chunk_fastcdc(data, avg, min, max).await?;
                Ok(apply_codec_hint(chunks, CodecHint::PCM))
            }
            "mp4" | "mov" | "m4v" | "m4a" | "3gp" => self.chunk_mp4(data).await,
            "mkv" | "webm" | "mka" | "mk3d" => self.chunk_matroska(data).await,
            "mpg" | "mpeg" | "vob" | "mts" | "m2ts" => {
                // MPEG Program/Transport Streams - use rolling CDC
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // 3D Models - Structure-aware chunking
            "glb" | "gltf" => self.chunk_glb(data).await,
            "obj" => self.chunk_3d_text(data).await,
            "stl" => self.chunk_stl(data).await,
            "ply" => self.chunk_ply(data).await,
            "fbx" => self.chunk_fbx(data).await,
            "usd" | "usda" | "usdc" | "usdz" => {
                // USD ecosystem - rolling CDC for scene graph dedup
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }
            "abc" => {
                // Alembic cache - rolling CDC for animation dedup
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }
            // Blender scene files - BHEAD block walker (falls back to CDC for
            // the zstd/gzip-compressed form Blender >= 3.0 default-saves).
            "blend" => self.chunk_blend(data).await,
            "max" | "ma" | "c4d" | "hip" | "zpr" | "ztl" => {
                // Application-specific 3D formats - rolling CDC. .ma is ASCII
                // Maya and already gets content-defined (text-safe) treatment here.
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // Text/Code - Rolling CDC for incremental dedup (Brotli compression)
            "csv" | "tsv" | "json" | "xml" | "html" | "txt" | "md" | "rst" | "rs" | "py" | "js"
            | "ts" | "go" | "java" | "c" | "cpp" | "h" | "yaml" | "yml" | "toml" | "ini"
            | "cfg" | "sql" | "graphql" | "proto" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // ML Data formats - Rolling CDC for dataset versioning
            "parquet" | "arrow" | "feather" | "orc" | "avro" | "hdf5" | "h5" | "nc" | "netcdf"
            | "npy" | "npz" | "tfrecords" | "petastorm" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // ML Models - Rolling CDC for fine-tuning dedup
            "safetensors" if super::safetensors_stream::tensor_delta_enabled() => {
                match super::safetensors_stream::chunk_slice(data) {
                    Ok(chunks) => Ok(chunks),
                    Err(_) => {
                        let (avg, min, max) = get_chunk_params(data.len() as u64);
                        self.chunk_fastcdc(data, avg, min, max).await
                    }
                }
            }
            "pt" | "pth" | "ckpt" | "pb" | "safetensors" | "bin" | "pkl" | "joblib" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // ML Deployment - Rolling CDC for model versioning
            "onnx" | "gguf" | "ggml" | "tflite" | "mlmodel" | "coreml" | "keras" | "pte"
            | "mleap" | "pmml" | "llamafile" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // Documents - Rolling CDC with creative-container params for
            // formats with embedded compressed streams + trailing xref
            // (AI/PDF/EPS). Smaller chunks improve boundary re-sync after
            // insertions, unlocking dedup across versions. SVG is plain
            // text XML, so it uses generic tier params.
            "svg" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }
            // Also design tools (Fig/Sketch/XD/INDD), AE (.aep, RIFX), Premiere
            // (.prproj, gzipped XML — never transformed; decompressing would
            // break byte-perfect reproduction) and Maya binary (.mb): same
            // small-chunk params for cross-version dedup / boundary re-sync.
            e if self.stream_cuts
                && super::stream_cuts::is_stream_cut_ext(e)
                && let Some(chunks) = self.chunk_stream_cuts(data, e) =>
            {
                Ok(chunks)
            }
            e if is_creative_container_ext(e) => {
                let (avg, min, max) = get_creative_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }

            // Lossless audio - Rolling CDC, whole-file codec hint from extension.
            // DEVIATION from the P3a spec (which lists WAV/AIFF/FLAC/OGG/MP3 as
            // audio-tier targets): measured on the dedup_report corpus, routing
            // WAV/FLAC through the smaller audio-tier params (256K avg) regressed
            // total add_ms by ~140% for <1pp dedup gain. Root cause: SmartCompressor
            // has a large fixed per-call cost (~195ms, measured), and shrinking
            // average chunk size on these two large-by-volume formats multiplies
            // the number of unique chunks needing compression ~4x. WAV/AIFF/FLAC
            // (large uncompressed/lossless masters in real usage) keep the
            // pre-P3a generic tier unconditionally; only MP3/OGG (below, typically
            // much smaller files, and where the win is fixed->CDC re-sync rather
            // than raw chunk-size reduction) use the audio tier.
            "flac" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                let chunks = self.chunk_fastcdc(data, avg, min, max).await?;
                Ok(apply_codec_hint(chunks, CodecHint::FLAC))
            }
            "aiff" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                let chunks = self.chunk_fastcdc(data, avg, min, max).await?;
                Ok(apply_codec_hint(chunks, CodecHint::PCM))
            }
            "alac" => {
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                let chunks = self.chunk_fastcdc(data, avg, min, max).await?;
                Ok(apply_codec_hint(chunks, CodecHint::ALAC))
            }

            // Lossy compressed audio. MP3/OGG move to the audio tier's rolling
            // CDC (re-syncs after edits, unlike fixed chunking); AAC is
            // unaffected and keeps fixed chunking. TAKEWHALE_AUDIO_TIER=0
            // restores the pre-P3a fixed-chunking behavior for MP3/OGG.
            "mp3" => {
                let chunks = if audio_tier_enabled() {
                    let (avg, min, max) = get_audio_chunk_params(data.len() as u64);
                    self.chunk_fastcdc(data, avg, min, max).await?
                } else {
                    self.chunk_fixed(data, 4 * 1024 * 1024).await?
                };
                Ok(apply_codec_hint(chunks, CodecHint::MP3))
            }
            "aac" => {
                let chunks = self.chunk_fixed(data, 4 * 1024 * 1024).await?;
                Ok(apply_codec_hint(chunks, CodecHint::AAC))
            }
            "ogg" => {
                let chunks = if audio_tier_enabled() {
                    let (avg, min, max) = get_audio_chunk_params(data.len() as u64);
                    self.chunk_fastcdc(data, avg, min, max).await?
                } else {
                    self.chunk_fixed(data, 4 * 1024 * 1024).await?
                };
                Ok(apply_codec_hint(chunks, CodecHint::Vorbis))
            }

            // Compressed formats - Fixed chunking (already compressed, replaced entirely)
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "heic" | "opus" | "zip" | "7z"
            | "rar" | "gz" | "xz" | "bz2" => self.chunk_fixed(data, 4 * 1024 * 1024).await,

            // Unknown - Rolling CDC as safe default for dedup
            _ => {
                debug!(
                    extension = extension,
                    "Unknown type, using rolling (CDC) chunking for dedup"
                );
                let (avg, min, max) = get_chunk_params(data.len() as u64);
                self.chunk_fastcdc(data, avg, min, max).await
            }
        }
    }
}

/// Send `chunk` to the workers, split first if it is over [`MAX_CHUNK_BYTES`]
/// (#114). The walkers that build chunks themselves (MP4 frames, safetensors,
/// stream cuts) send through here, so none of them can emit a larger one.
pub(super) fn send_capped(
    sender: &tokio::sync::mpsc::Sender<ContentChunk>,
    chunk: ContentChunk,
) -> anyhow::Result<()> {
    for piece in split_oversized(chunk) {
        sender
            .blocking_send(piece)
            .map_err(|_| anyhow::anyhow!("Chunk worker channel closed unexpectedly"))?;
    }
    Ok(())
}

fn stream_cuts_chunk(bytes: &[u8], offset: usize) -> ContentChunk {
    ContentChunk {
        id: Oid::hash(bytes),
        data: bytes.to_vec(),
        offset: offset as u64,
        size: bytes.len(),
        chunk_type: ChunkType::Generic,
        perceptual_hash: None,
        codec_hint: CodecHint::Unknown,
    }
}
