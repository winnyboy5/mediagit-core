# Large File Optimization

Strategies for handling very large files — video masters, high-resolution image sequences, 3D scene files, and game assets.

## How Takewhale Handles Large Files

Takewhale automatically adapts its behavior based on file size and type. For
formats without a dedicated parser, content-defined chunking (FastCDC) scales
its average chunk size with the file size:

| File size | Average chunk (range) |
|-----------|------------------------|
| < 100 MB | 1 MB (512 KB – 4 MB) |
| 100 MB – 10 GB | 2 MB (1 – 8 MB) |
| 10 GB – 100 GB | 4 MB (1 – 16 MB) |
| > 100 GB | 8 MB (1 – 32 MB) |

Formats with a dedicated structure-aware parser split at container
boundaries instead of the generic size tiers above:

| Format | Chunker |
|--------|---------|
| MP4 / MOV / M4V / M4A / 3GP | Streaming, frame-aligned at any file size (video samples of 256 KiB or more become their own chunk) |
| MKV / WebM | Matroska EBML-aware |
| AVI | RIFF-aware |
| GLB / glTF / OBJ / STL / PLY / FBX | 3D-model structure-aware |
| Blender (`.blend`) | BHEAD block walker |
| PSD / AI / PDF / EPS / INDD | Generic FastCDC, but with small creative-container params (1 MB avg / 512 KB–4 MB) so re-sync after an embedded-stream shift stays quick |
| PDF / AI / Figma (`.fig`) / Sketch / XD / IDML | Stream-boundary cuts: forced cuts at embedded-stream boundaries (PDF `stream`/`endstream`, ZIP local headers), FastCDC inside each segment. On by default; `TAKEWHALE_STREAM_CUTS=0` disables it (v0.6.0-rc.1) |

The MP4/MOV family is not subject to the size cap; malformed or fragmented
(`moof`) files fall back to the previous path, and
`TAKEWHALE_VIDEO_CHUNKER=cdc` restores plain content-defined chunking. The other
structure-aware parsers fall back to plain FastCDC above
`TAKEWHALE_CONTAINER_CHUNK_CAP_MB` (default 100 MB) or if parsing fails.
Stream-boundary cuts follow the same cap, and files under 5 MiB (stored whole) are not cut.

No configuration is required. Takewhale detects file size and type automatically.

---

## Parallel Ingestion

The single most effective optimization for large files is parallelism. Takewhale uses all CPU cores by default:

```bash
# Default: uses all cores
takewhale add assets/

# Explicit job count (match to your I/O bandwidth, not just CPU count)
takewhale add --jobs 8 assets/

# Disable for debugging or resource-constrained systems
takewhale add --no-parallel assets/
```

**Expected throughput (release build, measured staging throughput):**

| File type | Throughput |
|-----------|-----------|
| Pre-compressed (MP4, MOV, JPEG, USDZ) | 25–240 MB/s — store-mode, zero CPU overhead |
| Compressible (PSD, TIFF, WAV) | 2–120 MB/s — Zstd compression + optional chunking |
| Chunked large files (GLB, FLAC, AI) | 1.9–5.2 MB/s — CDC chunking + delta encoding |

For very large files (10–100 GB), I/O tends to be the bottleneck rather than CPU. Use SSDs and tune `--jobs` to match your disk's sequential read throughput divided by average chunk size.

---

## Adding a 1 TB Media Collection

A 1 TB media collection with 16 CPU cores and an SSD:

```bash
# Time depends on the content mix: store-mode media stages at up to about 240 MB/s, chunked media at 2–5 MB/s (BENCHMARKS.md, README Performance)
takewhale add --jobs 16 /media/collection/
```

Progress is shown per-file and per-chunk. The parallel pipeline:

1. File-level: multiple files processed concurrently (bounded semaphore)
2. Chunk-level: each file's chunks compressed and stored in parallel (async-channel producer-consumer)

---

## Memory Usage for Large Files

Each worker holds one uncompressed chunk in memory. Chunk sizes are approximately:

- FastCDC medium: 4–32 MB per chunk
- StreamCDC (>100 MB files): 1–8 MB per chunk (adaptive by file size)

With `--jobs 16` and 32 MB average chunk size, expect ~512 MB peak memory during add.

Tune the object cache separately from worker memory. It is an **environment
knob, not a config key** — `[performance.cache]` was removed in
`config_version` 4 because nothing ever read it:

```bash
export TAKEWHALE_ODB_CACHE_MB=1024        # 1 GiB — repositories with many reads
export TAKEWHALE_CHUNK_CACHE_BYTES=536870912   # 512 MiB delta-base cache (used by add)
```

Reduce if your system has less than 8 GB RAM:

```bash
export TAKEWHALE_ODB_CACHE_MB=256
```

Defaults are 512 MiB (`TAKEWHALE_ODB_CACHE_MB`) and 128 MiB
(`TAKEWHALE_CHUNK_CACHE_BYTES`). See [Environment Variables](../reference/environment.md).

---

## Cloud Backend Tips for Large Files

### S3 / MinIO

Increase connection pool and concurrency for large parallel uploads:

```bash
TAKEWHALE_UPLOAD_CONCURRENCY=32    # parallel chunk uploads (default 32)
TAKEWHALE_DOWNLOAD_CONCURRENCY=32  # parallel chunk downloads (default 32; pack range reads 24)
TAKEWHALE_HTTP_POOL_MAX=64         # idle connections kept per host (default 64)
```

Equivalent `config.toml` keys exist for the first two
(`[performance] upload_concurrency` / `download_concurrency`). There is no
`max_concurrency` key and no `[performance.connection_pool]` section — both were
removed in v0.4.0 because nothing read them.

Use a bucket in the same region as your workstation or CI runner.

### Azure Blob

The Azure backend uses block upload for large objects. Increase timeout if uploads fail:

```bash
TAKEWHALE_DATA_READ_TIMEOUT_SECS=1800
```

### Local Filesystem

For local storage of very large repos, `sync = true` ensures data safety on crash at the cost of ~30% write throughput:

```toml
[storage]
backend = "filesystem"
base_path = "./data"
sync = false   # set true for critical data
```

---

## Delta Encoding for Large Files

Takewhale applies delta encoding when a new version of a file has chunks similar to the stored version. For large files, delta encoding can reduce storage from GB to MB per revision:

```
v1.psd: 500 MB (base)
v2.psd:  15 MB (delta — only changed layers stored)
v3.psd:   8 MB (delta — minor touch-up)
Total:  523 MB (vs 1,500 MB without delta)
```

Delta chains are capped at depth 10 to prevent slow reads. After 10 revisions, the next version is stored as a new base.

Chain depth is limited when data is written; `takewhale gc` only reclaims unreachable objects.

---

## Garbage Collection

After deleting branches or files containing large objects, run GC to reclaim storage:

```bash
takewhale gc
```

To also pack loose objects into pack files:

```bash
takewhale gc --repack
```

---

## Integrity Verification

After adding very large files, verify chunk integrity:

```bash
# Quick checksum check
takewhale fsck

# Full chunk-level verification (slower)
takewhale verify --checksums
```

---

## File Format Recommendations

| File type | Notes |
|-----------|-------|
| **MP4 / MOV / MKV** | Already compressed; stored as-is. Deduplication works at GOP level. |
| **JPEG / PNG / WebP** | Already compressed; stored as-is. No re-compression overhead. |
| **PSD / PSB** | FastCDC with small creative-container chunk params + Zstd Default. Excellent delta savings per revision. |
| **TIFF (uncompressed)** | Zstd compresses well. Large but effective delta encoding. |
| **EXR** | Uncompressed or lightly compressed raster; Zstd Best (stored raw if output is not smaller). |
| **WAV / AIFF** | FastCDC; Zstd Best (about 40–60% on uncompressed audio). |
| **PDF / AI / InDesign** | PDF containers with internal compression; PDF and AI get zstd (Default; raw if output is larger), InDesign is stored as-is. |
| **ZIP / DOCX / XLSX** | ZIP containers; stored as-is. |
| **3D (OBJ, FBX, GLB, STL)** | Binary 3D data; Zstd Best compression applied. |

---

## See Also

- [Performance Optimization](../guides/performance.md)
- [Delta Compression Guide](../guides/delta-compression.md)
- [Storage Backend Configuration](../guides/storage-config.md)
- [takewhale add](../cli/add.md)
- [takewhale gc](../cli/gc.md)
