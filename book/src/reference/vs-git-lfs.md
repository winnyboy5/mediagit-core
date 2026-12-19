# Takewhale vs Git-LFS

Detailed comparison of Takewhale and Git Large File Storage (Git-LFS).

## Overview

**Git-LFS** is a Git extension developed by GitHub that replaces large files in a Git repository with text pointers. The actual file content is stored on an LFS server. It requires Git to be installed and a Git host with LFS support (GitHub, GitLab, Bitbucket).

**Takewhale** is an independent version control system designed specifically for large media files. It does not depend on Git and uses its own object database, chunking engine, delta encoder, and wire protocol.

---

## Feature Comparison

| Feature | Takewhale | Git-LFS |
|---------|----------|---------|
| **Git dependency** | None — standalone | Required |
| **Server requirement** | Takewhale server or cloud backend | Git host with LFS support |
| **Content-aware chunking** | Yes (FastCDC, StreamCDC, per-format) | No |
| **Cross-file deduplication** | Yes — shared chunk pool | No |
| **Delta encoding** | Yes — chunk-level deltas | No |
| **Parallel ingestion** | Yes — multi-core (`--jobs`) | No |
| **Cloud backends** | S3, Azure, GCS, MinIO, B2, DO Spaces | LFS server (varies by host) |
| **File locking** | Yes — server-enforced (`takewhale lock create/unlock/list`) | Yes — server-enforced (`git lfs lock/unlock`) |
| **No file size limit** | Practical limit: disk/network | Host-specific (e.g., 2 GB on GitHub free) |
| **Format-aware compression** | Yes — JPEG/MP4 stored as-is | No — always uploads raw bytes |
| **Offline history** | Full history locally | Pointer only; content fetched on demand |
| **Git compatibility** | Not compatible | Full Git compatibility |
| **Windows ARM64** | Build from source | Part of Git for Windows |

---

## Storage Efficiency

### Deduplication

Git-LFS stores each version of a file as a complete copy on the LFS server. If you have 100 versions of a 500 MB video, Git-LFS stores 50 GB.

Takewhale splits files into content-addressable chunks. Chunks shared across versions or files are stored only once. For a video with 80% unchanged content between versions, Takewhale stores approximately:

```
500 MB base + (19 × 100 MB deltas) = 2.4 GB  vs  Git-LFS: 50 GB
```

### Delta Encoding

Git-LFS has no delta encoding. Takewhale stores only the diff between similar chunk versions, which is especially effective for:

- PSD files with layer changes (5–20% of file size per edit)
- 3D model files with incremental geometry changes
- Audio stems with minor edits

---

## Performance

### Ingestion

Takewhale's measured release-build staging throughput (no Git-LFS baseline
available for a direct comparison):

| File type | Throughput |
|-----------|-----------|
| Pre-compressed (MP4, MOV, JPEG, USDZ) | 25–240 MB/s — store-mode, zero CPU overhead |
| Compressible (PSD, TIFF, WAV) | 2–120 MB/s — Zstd compression + optional chunking |
| Chunked large files (GLB, FLAC, AI) | 1.9–5.2 MB/s — CDC chunking + delta encoding |

Takewhale's parallel chunking pipeline (`--jobs N`) saturates multi-core machines; Git-LFS uploads are single-threaded per file.

### Transfer

Git-LFS uploads each file as a single HTTP request. Interrupted transfers must restart from the beginning. Takewhale transfers individual chunks, so an interrupted upload can resume from the last successful chunk.

---

## Workflow Comparison

### Git-LFS

```bash
# Setup (once per repo)
git lfs install
git lfs track "*.psd" "*.mp4"
git add .gitattributes

# Normal workflow
git add scene.psd
git commit -m "Update scene"
git push origin main
```

### Takewhale

```bash
# Setup (once per repo)
takewhale init
takewhale remote add origin http://server/my-project

# Normal workflow
takewhale add scene.psd
takewhale commit -m "Update scene"
takewhale push origin main
```

---

## Advantages of Takewhale

1. **No Git required** — deploy Takewhale independently of your code repository
2. **Content-aware chunking** — MP4/MOV, MKV/WebM, AVI and GLB/glTF have dedicated container parsers that cut at structural boundaries (`chunk_mp4`, `chunk_matroska`, `chunk_avi`, `chunk_glb`), so an edit shifts only nearby chunks. Everything else uses content-defined chunking with per-format tuning rather than structural parsing — PSD and the other creative containers get smaller average chunks for cross-version dedup, and WAV gets a PCM codec hint; neither parses layers or RIFF segments
3. **Cross-file deduplication** — identical *chunks* are stored once, no matter which files, commits or branches reference them. This is byte-level (BLAKE3 over content-defined chunks), not frame-level: two different encodes of the same footage share no bytes and therefore do not dedup — the QA campaign measures video variants at 0%. It pays off on re-committed or copied assets, and on formats that are not already compressed
4. **Delta encoding** — only differences are stored for similar versions
5. **Parallel ingestion** — staging runs across multiple worker threads (`add --jobs/-j`), and chunk hashing is parallel by default (`TAKEWHALE_HASH_PARALLEL`, on unless set to `0`). Measured staging throughput is in [BENCHMARKS.md](../../../BENCHMARKS.md); no speedup multiplier over a sequential build is published, so none is claimed here
6. **Format-aware compression** — pre-compressed formats (JPEG, MP4) are not re-compressed, saving CPU cycles
7. **No host file size limits** — no GitHub-imposed 2 GB limit
8. **Self-hosted options** — MinIO, local filesystem, or any S3-compatible service

## Advantages of Git-LFS

1. **Git compatible** — works with GitHub, GitLab, Bitbucket, and any Git host
2. **Familiar workflow** — same `git add / commit / push` commands
3. **Mature ecosystem** — LFS support is built into all major Git hosting platforms
4. **Selective fetching** — pull only specific files with `git lfs pull --include`

---

## Trade-offs

Takewhale is optimized for media-heavy workflows where storage efficiency and ingestion speed matter more than Git compatibility. If your team is already using GitHub and needs code and assets in one repository, Git-LFS integrates with less friction.

| Situation | Recommendation |
|-----------|---------------|
| Code + small assets (<100 MB total) | Git-LFS or plain Git |
| Media-first pipeline (game art, VFX, video) | Takewhale |
| Existing GitHub workflow, want LFS | Git-LFS |
| Self-hosted, storage cost matters | Takewhale |
| 1TB+ media repositories | Takewhale |
| Need Git compatibility | Git-LFS |

---

## Migration Guide

### From Git-LFS to Takewhale

```bash
# 1. Pull all LFS content locally
git lfs pull

# 2. Initialize a Takewhale repository
takewhale init

# 3. Add all LFS files to Takewhale
takewhale add --jobs $(nproc) --all

# 4. Create initial commit
takewhale commit -m "Migrate from Git-LFS"

# 5. Configure remote and push
takewhale remote add origin http://media-server.example.com/my-project
takewhale push origin main
```

### Running Both Side-by-Side

Many teams use Git for source code and Takewhale for assets:

```
project/
├── .git/          # Git repo for code
├── .takewhale/     # Takewhale repo for assets
├── src/           # Tracked by Git
└── assets/        # Tracked by Takewhale
```

```bash
# Code workflow
git add src/feature.py && git commit -m "Add feature"

# Asset workflow
takewhale add assets/scene.psd && takewhale commit -m "Update scene"
```

---

## See Also

- [FAQ](./faq.md)
- [Performance Guide](../guides/performance.md)
- [Delta Compression Guide](../guides/delta-compression.md)
- [Storage Backend Configuration](../guides/storage-config.md)
