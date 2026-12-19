# Performance Optimization

Practical tips for maximizing Takewhale throughput and minimizing storage costs.

## Parallel Add

The single biggest performance lever. By default, Takewhale uses all available CPU cores.

```bash
# Let Takewhale choose (default: all CPUs)
takewhale add assets/

# Explicit job count
takewhale add --jobs 16 assets/

# Disable parallelism (for debugging or resource-constrained systems)
takewhale add --no-parallel assets/
```

Throughput depends on file type: pre-compressed media is written in store mode with no chunking, while parsers plus chunking (GLB, WAV) are CPU-bound. See [BENCHMARKS.md](https://github.com/winnyboy5/takewhale-core/blob/main/BENCHMARKS.md) for measured figures.

## Compression Strategy

Takewhale automatically selects the best compression strategy per file type.
This is not tunable — there is no `[compression]` config section (one was
accepted until v0.4.0 but never read, and was removed in that release).

### Format-Specific Behavior

Takewhale never wastes CPU re-compressing already-compressed formats:

| Format | Strategy | Reason |
|--------|----------|--------|
| JPEG, PNG, WebP | Store | Already compressed |
| MP4, MOV, AVI | Store | Already compressed |
| ZIP, DOCX, XLSX | Store | ZIP container |
| InDesign | Store | Contains compressed streams; re-zstd would expand it |
| AI | Zstd Default | Small files shrink 13–35%, large ones ~0.3%; incompressible output falls back to Store |
| PDF, SVG, PSD | Zstd Default | PDF/SVG are documents; PSD is a creative-container format handled at Default, not Best |
| TIFF, RAW, EXR (uncompressed images) | Zstd Best | Raw pixel data compresses well |
| OBJ, FBX, GLB, STL (3D interchange) | Zstd Best | Binary/text mesh data |
| WAV, AIFF | Zstd Best | Uncompressed PCM audio |
| FLAC, ALAC | Zstd Default | Already entropy-coded; Best over Default measured ~0.1% gain |
| Text, JSON, TOML | Brotli Default | Best ratio on structured text; falls back to Zstd above 500 MB |

### Delta Encoding

For versioned files that change incrementally (e.g., evolving PSD files), Takewhale uses delta encoding to store only the differences between versions:

```toml
# Similarity thresholds — NOT yet configurable via TOML.
# Set in crates/takewhale-versioning/src/similarity.rs (by file extension):
#   AI/PDF/PSD: 0.15   Office docs: 0.20   Images: 0.70   Text: 0.85   Config: 0.95
# and crates/takewhale-versioning/src/odb/mod.rs (by codec):
#   ProRes/DNxHR/J2K: 0.60   Subtitles/metadata: 0.90   Default: 0.80
```

Delta chains are capped at depth 10 to prevent slow reads on deeply-chained objects.

## Chunking

Large files are split into chunks for efficient deduplication and parallel transfer. Takewhale uses different chunkers per file type:

For formats without a dedicated parser, FastCDC's average chunk size scales
with file size:

| File size | Average chunk (range) |
|-----------|------------------------|
| < 100 MB | 1 MB (512 KB – 4 MB) |
| 100 MB – 10 GB | 2 MB (1 – 8 MB) |
| 10 GB – 100 GB | 4 MB (1 – 16 MB) |
| > 100 GB | 8 MB (1 – 32 MB) |

Formats with a dedicated structure-aware parser split at container
boundaries instead: MP4/MOV/M4V/M4A/3GP (frame-aligned), MKV/WebM (Matroska
EBML-aware), AVI (RIFF-aware), GLB/glTF/OBJ/STL/PLY/FBX (3D-model
structure-aware), and Blender (`.blend`, BHEAD block walker). PSD does not
have a dedicated chunker — it uses generic FastCDC with small
creative-container params (1 MB avg / 512 KB–4 MB) for faster re-sync after
an embedded-stream shift. PDF, AI, Figma, Sketch, XD and IDML files also get
forced cuts at embedded-stream boundaries (on by default since v0.6.0-rc.1;
`TAKEWHALE_STREAM_CUTS=0` disables it).

**Deduplication**: Identical chunks across files or versions are stored only once. For a 6 GB CSV dataset, this yielded 83% storage savings in testing.

## Storage Backend Performance

Cloud backend speed depends on your network and region, not Takewhale. See [BENCHMARKS.md](https://github.com/winnyboy5/takewhale-core/blob/main/BENCHMARKS.md) for measured WAN-bound results.

### S3 Transfer Optimization

```bash
TAKEWHALE_UPLOAD_CONCURRENCY=32    # parallel chunk uploads (default 32)
TAKEWHALE_DOWNLOAD_CONCURRENCY=32  # parallel chunk downloads (default 32; 24 on the pack range-GET path)
TAKEWHALE_HTTP_POOL_MAX=64         # idle connections kept per host (default 64)
```

Equivalent `config.toml` keys exist for the first two
(`[performance] upload_concurrency` / `download_concurrency`). There is no
`max_concurrency` key and no `[performance.connection_pool]` section — both were
removed in v0.4.0 because nothing read them.

## Memory Usage

Cache size is controlled by **environment variables, not config keys**. The
`[performance.cache]` table was removed in `config_version` 4 — it was parsed
and validated, and no cache ever read it:

```bash
export TAKEWHALE_ODB_CACHE_MB=1024             # 1 GiB, for large repos
export TAKEWHALE_CHUNK_CACHE_BYTES=536870912   # 512 MiB delta-base cache (used by add)
```

For workstations with < 8 GB RAM:

```bash
export TAKEWHALE_ODB_CACHE_MB=256
```

Defaults: 512 MiB and 128 MiB respectively. There is no TTL setting — neither
cache expires by time; both evict by size.

## Clone Behaviour

Clone downloads repository data and then materializes your working tree. Two
things about that are worth knowing.

### The working tree is written while media is still downloading

Small files are complete as soon as the initial transfer finishes, so Takewhale
writes them immediately instead of waiting for large media to finish arriving.
Only files backed by chunked media wait for their own chunks.

This is on by default. To turn it off — to compare timings, or to rule it out
while diagnosing something:

```bash
TAKEWHALE_CLONE_OVERLAP=0 takewhale clone http://server:3000/my-project
```

Both settings produce an identical working tree; only the order of writes
differs.

### An interrupted clone resumes

If a clone fails partway through, or you interrupt it with Ctrl-C, the partial
directory is **kept**. Re-run the same `clone` command against the same URL and
branch, and it skips everything already downloaded:

```bash
takewhale clone http://server:3000/my-project    # interrupted at 90%
takewhale clone http://server:3000/my-project    # resumes; re-downloads only what is missing
```

Details worth knowing:

- Resume works at chunk granularity. A chunk interrupted mid-download is
  re-fetched whole, not from a byte offset.
- A clone that fails during *setup* — bad URL, bad credentials, no such
  repository — still cleans up after itself. There is nothing to resume, and
  leaving a stub directory behind would just make the next attempt fail.
- Takewhale will only resume into a directory it can prove it created, and only
  for the same URL and branch. Any other existing directory is refused, as
  before. To start over, delete the directory.

## Repository Maintenance

### Checkout

Since v0.6.0-rc.1, delta apply and chunk hash checks during checkout run in parallel on the blocking thread pool. On a mixed creative repo checkout was 23-31% faster, with about 11 MB more peak RSS.

### Garbage Collection

Run after many branch deletions or partial operations:

```bash
takewhale gc
```

GC removes unreferenced objects and repacks data. Safe to run any time.

### Verify Integrity

```bash
# Quick check (metadata only)
takewhale fsck

# Full cryptographic verification
takewhale verify
```

### Statistics

```bash
takewhale stats
```

Shows compression ratio, deduplication rate, object count, and chunk distribution by file category.

## Profiling

For investigating performance bottlenecks in development:

```bash
# Enable trace-level logging
RUST_LOG=takewhale_versioning=trace takewhale add large-file.psd

# Benchmark specific operations
cargo bench --workspace -p takewhale-compression
```

## CI/CD Performance Tips

- **Cache the binary**: Download once, cache with `actions/cache`, skip re-download on subsequent runs
- **Parallel jobs**: Match `--jobs` to the CI runner's CPU count (`nproc` on Linux)
- **Avoid re-verifying in CI**: `takewhale fsck` is fast; `takewhale verify` does full BLAKE3 re-reads and is slower
- **Use regional buckets**: Place S3 buckets in the same region as your CI runners

## See Also

- [Delta Compression Guide](./delta-compression.md)
- [Storage Backend Configuration](./storage-config.md)
- [Large File Optimization](../advanced/large-files.md)
