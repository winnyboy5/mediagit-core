# Delta Compression Guide

Complete guide to understanding and optimizing delta compression in Takewhale.

## What is Delta Compression?

Delta compression stores only the differences between file versions instead of complete copies:

```
Traditional Storage:
  v1.psd: 500 MB
  v2.psd: 500 MB (full copy)
  v3.psd: 500 MB (full copy)
  Total: 1,500 MB

Delta Compression:
  v1.psd: 500 MB (base)
  v2.psd: 15 MB (delta from v1)
  v3.psd: 8 MB (delta from v2)
  Total: 523 MB (65% savings!)
```

## How Takewhale Applies Delta Compression

### Automatic Detection

Delta is automatic. There is no flag that turns it on, and the decision runs
in three stages — a candidate has to clear all three:

1. **Is this file type worth trying?** (`should_use_delta`) For files under
   5 MiB, decided by extension, not by a global size floor. Files of 5 MiB or
   more skip this table: they are chunked from disk, and delta is decided per
   chunk by codec (chunks of lossy codecs such as H.264, H.265, VP9, AV1, AAC,
   Opus, Vorbis and MP3 skip delta). Uncompressed raster and audio
   (`psd`, `tif`, `bmp`, `wav`, `aiff`), text and code, and text-based 3D
   formats (`obj`, `gltf`, `stl`, `step`) are always attempted. Already-
   compressed formats — `jpg`, `png`, `webp`, `gif`, `zip`, `gz`, `7z` — are
   always skipped, because there is nothing left to find. A few types are
   size-conditional: compressed video (`mp4`, `mkv`, `flv`, `wmv`) only above
   100 MB, and PDF containers (`ai`, `indd`, `idml`, `pdf`) only above 50 MB,
   where even partial similarity in unchanged embedded images is worth the CPU.
2. **Is a similar enough base available?** Content similarity must clear the
   per-type threshold in the table below, *and* the candidate base's overall
   size must be within a per-type ratio of the target's size
   (`get_size_ratio_threshold` in `similarity.rs` — a tighter allowance for
   video/3D-scene/game-engine formats at 0.70, creative-container and ML
   formats at 0.50, everything else at the same 0.80 default).
3. **Did it actually help?** The encoded delta must come out below a
   codec-aware threshold of the full object (`delta_ratio_threshold` in
   `crates/takewhale-versioning/src/odb/mod.rs`): 0.60 for ProRes/DNxHR/JPEG2000/raw
   video, 0.90 for subtitle/metadata chunks, **0.80 for everything else**.
   At or above the threshold the delta is discarded and the object is stored
   whole — a delta that barely saves anything is not worth the
   reconstruction cost.

### Similarity Thresholds by File Type

| File Type | Threshold | Behavior |
|-----------|-----------|----------|
| **AI/PDF/InDesign** | 0.15 | Very aggressive (compressed streams, structural similarity) |
| **DOCX/XLSX/PPTX** (Office) | 0.20 | Aggressive (ZIP containers, shared structure) |
| **MP4/MOV** (Video) | 0.50 | Moderate (metadata/timeline changes) |
| **WAV/AIF** (Audio) | 0.65 | Medium (clip edits) |
| **JPG/PNG** (Compressed images) | 0.70 | Moderate — but see the note below |
| **OBJ/FBX/GLTF/GLB** (3D interchange) | 0.70 | Moderate (geometry changes) |
| **MA/MB** (Maya) | 0.50 | Moderate |
| **BLEND/C4D** (3D scenes) | 0.40 | Aggressive (heavy per-edit diffs) |
| **HIP** (Houdini) | 0.35 | Aggressive |
| **DRP/FCPBUNDLE/AVB** (NLE projects) | 0.25 | Very aggressive |
| **PTX/ALS/FLP** (DAW projects) | 0.55 | Medium |
| **DWG/DXF** (CAD) | 0.45 | Moderate |
| **RVT/RFA** (Revit) | 0.30 | Aggressive |
| **TXT/Code** | 0.85 | Conservative (small changes matter) |
| **JSON/YAML/TOML/XML** (Config) | 0.95 | Very conservative (exact matches preferred) |
| **Default** | 0.30 | Global minimum (`MIN_SIMILARITY_THRESHOLD`) |

**Lower threshold** = more files use delta compression
**Higher threshold** = only very similar files use delta

Note **PSD sits with the AI/PDF group at 0.15, not with the images at 0.70**:
it is a layered container of embedded compressed streams, structurally much
closer to InDesign than to a flat JPEG. And the 0.70 on JPG/PNG never applies
in practice — stage 1 skips those types outright.

These thresholds are compile-time constants in
`crates/takewhale-versioning/src/similarity.rs`. **They are not configurable**,
by config file or by environment variable; making them so is a tracked backlog
item, not a current feature.

## Checking Delta Status

Takewhale has no per-object delta inspector — no `show --similarity`, no
`stats --delta-report`, no `verify --check-deltas`. What exists is aggregate
and repository-wide:

```bash
# Compression metrics across the repository
$ takewhale stats --compression

# Everything stats knows, as JSON
$ takewhale stats --all --json
```

To watch the decision for a single file, turn on the log for the add path:

```bash
$ TAKEWHALE_LOG=warn,takewhale=debug takewhale add large-file.psd
```

Keep the leading `warn,` — a bare target directive silences every other
target, which has produced more than one confusing debugging session in this
repository.

### Overriding for a single file

One override exists, and it only goes one way:

```bash
# Skip delta for this file
$ takewhale add --no-delta huge-video.mp4
```

There is no force-on counterpart. If the type gate, the similarity threshold,
or the benefit gate rejects a file, nothing on the command line overrides
that — the object is stored whole.

## Delta Chains

Delta chains form when multiple versions are stored:

```
Base (v1) -> d2 -> d3 -> d4 -> d5
```

Reconstruction applies the deltas in sequence, so a deep chain costs more to
read than a shallow one. Takewhale bounds this for you: `MAX_DELTA_DEPTH` is
**10**, enforced on both the write and the read side
(`crates/takewhale-versioning/src/odb/mod.rs`). A chain that would exceed it
gets a fresh base instead, and `get_chunk` refuses to reconstruct past it.

Two consequences:

- **You cannot end up with a depth-50 chain.** Guidance elsewhere about
  "optimizing chains over 20 deep" describes a situation this cap makes
  unreachable.
- **There is no chain-optimization command**, because there is no unbounded
  chain to optimize.
- **`takewhale gc --repack` stores older versions as differences from the next
  newer version** (a second kind of difference, called ZP). It runs only when
  you ask for it, never on `add` or auto-gc. The newest version stays whole,
  chains are at most 10 deep, a difference is kept only if it is smaller, and
  every read is checked against the BLAKE3 hash. `push` and `clone` send
  whole objects.
- **A large file that `add` stored as chunks is handled by the same command.**
  `gc --repack` stores an old chunked version as one difference from the next
  newer version, in a chain at most **4** deep. It keeps the difference only
  when it is smaller than the chunks only that version uses. With remotes
  configured, only a version that every remote already has is converted. `push`
  sends such a version as chunks again, so a remote never stores differences.
  The freed chunks are deleted by a later `gc`, after
  `TAKEWHALE_GC_GRACE_SECS` (default 3600). See
  [`takewhale gc`](../cli/gc.md#large-files-stored-as-differences).

To check that chains are actually intact, use the integrity checker:

```bash
# Full check, including delta chain reconstruction
$ takewhale fsck --full
```

## Performance Tuning

Delta has exactly three knobs, all environment variables. There is no
`[compression.delta]` table — earlier revisions of this guide showed
`[compression.delta.thresholds]`, `[compression.delta.performance]` and
`[compression.delta.memory]`, and none of them have ever existed in the config
schema.

| Variable | Default | Effect |
|---|---|---|
| `TAKEWHALE_DELTA_LEVEL` | `19` | zstd dictionary compression level for delta encoding. Valid `1`-`22`; outside that range is rejected with a warning and the default used. |
| `TAKEWHALE_DELTA_ENABLED` | — | Legacy toggle; set to `0`/`false` to force delta off for the whole repo, overriding repo config. Candidacy is otherwise decided per file. |
| `TAKEWHALE_TENSOR_DELTA` | off | `1` stores `.safetensors` chunks as an XOR of their float byte-planes against the previous version's chunk at the same offset (falling back to the dictionary delta, then a full chunk). Measured: checkpoint chains 12–49% smaller, `add` 4–10x faster, peak `add` memory ~35% lower; checkout of the newest version up to ~1 s slower on deep chains. Binaries older than 0.6.0-rc.1 cannot read these deltas. |

Parallelism is not delta-specific — it is `add`'s file-level parallelism, and
the only control is `takewhale add --no-parallel` to turn it off.

## Troubleshooting

### Delta wasn't applied

Work the three stages in order — the first one that rejects is the answer.

**Is the type eligible at all?** `jpg`, `png`, `webp`, `gif`, `zip`, `gz`,
`7z` and `rar` are skipped unconditionally. This is correct behavior, not a
failure: those bytes are already compressed, and a delta of compressed data
finds nothing.

**Is it under a size gate?** (Extension table, files under 5 MiB only.) `mp4`/`mkv`/`flv`/`wmv` are only attempted above
100 MB; `ai`/`indd`/`idml`/`pdf` only above 50 MB.

**Did it clear similarity and benefit?** Run the add with logging on:

```bash
$ TAKEWHALE_LOG=warn,takewhale=debug takewhale add large-file.psd
```

A file that was genuinely rewritten between versions has low similarity, and a
delta that fails its stream's benefit threshold is discarded by design — 0.80
of full size for most content, but 0.60 for intra-only video and 0.90 for
subtitle/metadata streams (`delta_ratio_threshold` in `odb/mod.rs`).

### Reconstruction feels slow

Chain depth is capped at 10, so it is very unlikely to be the cause. Confirm
the repository is actually healthy first:

```bash
$ takewhale fsck --full
```

If fsck is clean, look at storage-layout and transfer concurrency rather than
at delta — see [Performance Optimization](./performance.md).

### High memory during add

There is no delta-specific memory knob. Reduce concurrency instead:

```bash
$ takewhale add --no-parallel large-file.psd
```

## Best Practices

1. **Let it decide.** The type gate, similarity thresholds and the benefit
   gate are all tuned per format. The one useful manual override is `--no-delta`
   for a file you know was fully rewritten.
2. **Run `takewhale gc` periodically** to reclaim unreachable objects, and
   `gc --repack` to consolidate loose objects into packs and store older
   versions as differences from newer ones.
3. **Run `takewhale fsck --full` after bulk imports**, which is the check that
   actually reconstructs delta chains.
4. **Measure with `takewhale stats --compression`** rather than reasoning about
   what the thresholds should produce.

## Related Documentation

- [Delta Encoding Architecture](../architecture/delta-encoding.md)
- [Compression Strategy](../architecture/compression.md)
- [Garbage Collection](../cli/gc.md)
- [Performance Optimization](./performance.md)
