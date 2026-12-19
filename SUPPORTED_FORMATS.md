# Supported Formats

> Complete reference for every file format Takewhale recognizes,
> including the compression, chunking, delta, and merge pipelines applied to each.

---

## Quick Reference

| Icon | Meaning |
|------|---------|
| 💾 Store | No compression (already compressed) |
| 🗜️ Zstd | Zstandard compression |
| 📦 Brotli | Brotli compression |
| 📋 Zlib | Zlib compression (Git compat) |
| 🔀 Delta | Delta compression eligible |
| ✂️ FastCDC | Content-defined chunking (FastCDC v2020 gear hash) |
| 🎬 Media | Structure-aware media chunking |
| 📐 Fixed | Fixed 4 MB blocks |
| 🧩 Merge | Media analysis (inspection; merge reports a conflict) |

---

## Compression Pipeline

```mermaid
graph TD
    A["File Input"] --> B["ObjectType::from_path()"]
    B --> C{"Already compressed?"}
    C -->|"JPEG/PNG/GIF/WebP/AVIF/HEIC<br/>MP4/MOV/AVI/MKV/WebM/FLV/WMV/MXF<br/>MP3/AAC/OGG/Opus<br/>ZIP/GZ/7Z/RAR<br/>InDesign<br/>DOCX/XLSX/PPTX<br/>Parquet/Arrow/ORC/Avro"| D["💾 Store"]
    C -->|No| E{"File category?"}
    E -->|"TIFF/BMP/RAW/EXR/HDR/DPX<br/>WAV/AIFF<br/>3D (STL/OBJ/PLY/GLB/FBX/DAE)"| F["🗜️ Zstd Best (level 19)"]
    E -->|"Text/Code ≤500MB"| G["📦 Brotli Default (level 9)"]
    E -->|"Text/Code >500MB"| H["🗜️ Zstd Default (10x faster)"]
    E -->|"ML Data/Weights/Checkpoints"| I["🗜️ Zstd Fast (level 1)"]
    E -->|"ML Inference/Creative project<br/>PDF/EPS/SVG/Database/TAR<br/>FLAC/ALAC"| J["🗜️ Zstd Default (level 3)"]
    E -->|"Git Objects"| K["📋 Zlib Default (level 6)"]

    D --> L{"Compressed > Original?"}
    F --> L
    G --> L
    H --> L
    I --> L
    J --> L
    K --> L
    L -->|Yes| M["Fallback → 💾 Store<br/>(0x00 prefix byte)"]
    L -->|No| N["✅ Use compressed output"]

    style D fill:#95a5a6,color:#fff
    style F fill:#3498db,color:#fff
    style G fill:#9b59b6,color:#fff
    style M fill:#e74c3c,color:#fff
    style N fill:#27AE60,color:#fff
```

---

## Chunking Pipeline

```mermaid
graph TD
    A["File qualified for chunking"] --> B{"Select strategy<br/>by extension"}
    B -->|"MP4/MOV/M4V/M4A/3GP"| C["🎬 Frame-aligned MP4 Chunking<br/>(any file size)"]
    B -->|"AVI/RIFF"| D["🎬 RIFF Parsing<br/>(LIST/hdrl/movi)"]
    B -->|"MKV/WebM/MKA"| E["🎬 EBML Parsing<br/>(Segment/Cluster)"]
    B -->|"GLB/glTF"| F["🎬 GLB Parsing<br/>(header/JSON/bin)"]
    B -->|"FBX (binary)"| G["🎬 FBX Node Parsing"]
    B -->|"OBJ/STL/PLY"| H["🎬 Text 3D Parsing<br/>(vertices/faces)"]
    B -->|"Text/ML/Docs/Design<br/>3D Apps/Audio/WAV/MPEG<br/>USD/Alembic/Unknown"| I["✂️ FastCDC v2020<br/>Gear table O(1)/byte"]
    B -->|"JPEG/PNG/MP3/ZIP<br/>(pre-compressed)"| J["📐 Fixed 4MB blocks"]

    I --> K["get_chunk_params(file_size)"]
    K --> L["FastCDC::new(data, min, avg, max)<br/>or StreamCDC::new(file, min, avg, max)"]
    L --> M["Iterator yields chunks"]
    M --> N["BLAKE3 hash → Oid"]
    N --> O["Deduplicate + Compress + Store"]

    C --> O
    D --> O
    E --> O
    F --> O
    G --> O
    H --> O
    J --> O

    style I fill:#E8A838,color:#fff
    style L fill:#E8A838,color:#fff
    style C fill:#2ECC71,color:#fff
    style D fill:#2ECC71,color:#fff
    style E fill:#2ECC71,color:#fff
    style F fill:#2ECC71,color:#fff
```

---

## FastCDC Details

Takewhale uses the **`fastcdc` crate v4.0** (`fastcdc::v2020`) for all content-defined chunking.

> [!NOTE]
> FastCDC uses a **gear table-based hash** that achieves **O(1) boundary detection per byte**,
> approximately **10× faster** than traditional Buzhash or Rabin fingerprint rolling hashes.

### Two operating modes

| Mode | Rust API | Method | When Used |
|------|----------|--------|-----------|
| **In-memory** | `fastcdc::v2020::FastCDC::new(data, min, avg, max)` | `chunk_fastcdc()` | Default: data already in memory |
| **Streaming** | `fastcdc::v2020::StreamCDC::new(file, min, avg, max)` | `chunk_file_streaming()` | Large files via ODB streaming path |

### Adaptive chunk parameters

| File Size | Avg Chunk | Min Chunk | Max Chunk |
|-----------|-----------|-----------|-----------|
| < 100 MB | 1 MB | 512 KB | 4 MB |
| 100 MB–10 GB | 2 MB | 1 MB | 8 MB |
| 10–100 GB | 4 MB | 1 MB | 16 MB |
| > 100 GB | 8 MB | 1 MB | 32 MB |

### Formats that use FastCDC

FastCDC is dispatched by `chunk_media_aware()` for formats that don't have a dedicated media parser.

**Creative-container formats** (AI, PSD, PSB, PDF, EPS, Fig, Sketch, XD, InDesign) use
**capped tier-1 params** (1 MB avg / 512 KB min / 4 MB max) regardless of file size.
These formats embed zlib-compressed streams with a trailing xref/directory table; smaller
chunks let FastCDC re-sync quickly after mid-file insertions, recovering dedup on
unchanged portions.

> **Known delta limitations for creative formats:**
> - **Adobe Illustrator (`.ai`)**: delta ceiling is format-limited to ~27% savings due to
>   Illustrator's proprietary DEFLATE encoder; the theoretical floor is ~40% and cannot be
>   reached without a custom per-stream delta codec (see FUTURE_TODOS.md §5b).
> - **PDF container-aware delta**: attempted 2026-04-07, reverted. Standard pipeline (delta
>   on whole file) is the current behavior; `delta = ❌` in the Documents table reflects
>   this. See FUTURE_TODOS.md §5b for the post-mortem.

| Format Group | Extensions | Chunk Params |
|--------------|-----------|--------------|
| Text/Code | csv, tsv, json, xml, html, txt, md, rs, py, js, ts, go, java, c, cpp, yaml, toml, sql, proto, ... | Adaptive |
| ML Data | parquet, arrow, feather, orc, avro, hdf5, npy, npz, tfrecords, petastorm | Adaptive |
| ML Models | pt, pth, ckpt, pb, safetensors, bin, pkl, joblib | Adaptive |
| ML Deployment | onnx, gguf, ggml, tflite, mlmodel, coreml, keras, pte, llamafile | Adaptive |
| Documents/Creative | pdf, eps, ai, psd, psb | Creative (1 MB avg) |
| Design Tools | fig, sketch, xd, indd, indt | Creative (1 MB avg) |
| SVG | svg | Adaptive |
| Lossless Audio | flac, aiff, alac | Adaptive |
| MPEG Streams | mpg, mpeg, vob, mts, m2ts | Adaptive |
| USD/Alembic | usd, usda, usdc, usdz, abc | Adaptive |
| 3D Apps | blend, max, ma, mb, c4d, hip, zpr, ztl | Adaptive |
| Unknown | All unrecognized extensions | Adaptive |

---

## Images

### Compressed (Lossy)

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| JPEG | `.jpg`, `.jpeg` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |
| PNG | `.png` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |
| GIF | `.gif` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |
| WebP | `.webp` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |
| AVIF | `.avif` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |
| HEIC/HEIF | `.heic`, `.heif` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |

### Uncompressed / Lossless

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| TIFF | `.tif`, `.tiff` | 🗜️ Zstd Best | ✂️ FastCDC (≥5MB) | ✅ Always | 🧩 Image |
| BMP | `.bmp`, `.dib` | 🗜️ Zstd Best | ✂️ FastCDC (≥5MB) | ✅ Always | 🧩 Image |
| RAW | `.raw`, `.cr2`, `.cr3`, `.nef`, `.arw`, `.dng`, `.orf`, `.rw2` | 🗜️ Zstd Best | ✂️ FastCDC (≥5MB) | ❌ | 🧩 Image |
| OpenEXR | `.exr` | 🗜️ Zstd Best | ✂️ FastCDC (≥5MB) | ❌ | 🧩 Image |
| HDR | `.hdr`, `.pic` | 🗜️ Zstd Best | ✂️ FastCDC (≥5MB) | ❌ | 🧩 Image |

### GPU Textures

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| GPU Textures | `.dds`, `.ktx`, `.ktx2`, `.astc`, `.pvr`, `.basis` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Image |

### Layered / PSD

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| Photoshop | `.psd`, `.psb` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ✅ Always | 🧩 PSD (layer-based) |

> **PSD merge**: Takewhale can tell whether layer edits overlap, but cannot write a merged PSD. A merge of a file changed on both sides is a conflict; one side is checked out.

---

## Video

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| MP4 | `.mp4`, `.m4v` | 💾 Store | 🎬 Frame-aligned (any size) | 🔀 Per chunk | 🧩 Video |
| QuickTime | `.mov`, `.qt` | 💾 Store | 🎬 Frame-aligned (any size) | 🔀 Per chunk | 🧩 Video |
| AVI | `.avi` | 💾 Store | 🎬 RIFF parsing (≥5MB) | ✅ Always | 🧩 Video |
| Matroska | `.mkv` | 💾 Store | 🎬 EBML parsing (≥5MB) | 🔀 >100MB | 🧩 Video |
| WebM | `.webm` | 💾 Store | 🎬 EBML parsing (≥5MB) | ❌ | 🧩 Video |
| FLV | `.flv`, `.f4v` | 💾 Store | ✂️ FastCDC (≥5MB) | 🔀 >100MB | 🧩 Video |
| WMV | `.wmv`, `.asf` | 💾 Store | ✂️ FastCDC (≥5MB) | 🔀 >100MB | 🧩 Video |
| MPEG | `.mpg`, `.mpeg`, `.m2v` | 💾 Store | ✂️ FastCDC (≥5MB) | ❌ | 🧩 Video |

> **MP4/MOV delta policy**: delta is decided per chunk. Chunks of lossy codecs (H.264, H.265, VP9, AV1, AAC, Opus, Vorbis, MP3) skip delta, as do video-stream chunks whose codec is unknown. Intra-only video (ProRes, DNxHR, JPEG 2000) is stored raw (no compression) but can still be delta-encoded, with a tighter acceptance threshold of 0.60. Colour-graded or fully re-encoded renders share no bytes with the previous revision, so they store as new data.

### Professional Video

| Format | Extensions | ObjectType | Merge |
|--------|-----------|------------|-------|
| MXF | `.mxf` | Video (via MediaType) | 🧩 Video |
| RED | `.r3d` | Video (via MediaType) | 🧩 Video |
| Blackmagic | `.braw` | Video (via MediaType) | 🧩 Video |
| ARRI | `.ari` | Video (via MediaType) | 🧩 Video |

> **Video merge**: Takewhale can tell whether timeline segment edits overlap, but cannot write a merged video. A merge of a file changed on both sides is a conflict; one side is checked out.

---

## Audio

### Compressed

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| MP3 | `.mp3` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Audio |
| AAC | `.aac`, `.m4a` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Audio |
| OGG/Vorbis | `.ogg`, `.oga` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Audio |
| Opus | `.opus` | 💾 Store | 📐 Fixed 4MB | ❌ | 🧩 Audio |

### Uncompressed / Lossless

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| WAV | `.wav` | 🗜️ Zstd Best | ✂️ FastCDC (≥10MB) | ✅ Always | 🧩 Audio |
| AIFF | `.aiff`, `.aif`, `.aifc` | 🗜️ Zstd Best | ✂️ FastCDC (≥10MB) | ✅ Always | 🧩 Audio |
| FLAC | `.flac` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | ❌ | 🧩 Audio |
| ALAC | `.alac` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | ❌ | 🧩 Audio |

### Additional Audio (via MediaType)

| Format | Extensions | Merge |
|--------|-----------|-------|
| DSD | `.dsd`, `.dsf`, `.dff` | 🧩 Audio |
| APE | `.ape` | 🧩 Audio |
| MIDI | `.mid`, `.midi` | 🧩 Audio |

> **Audio merge**: Takewhale can tell whether track edits overlap, but cannot write a merged audio file. A merge of a file changed on both sides is a conflict; one side is checked out.

---

## 3D Models

### Interchange Formats

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| glTF/GLB | `.gltf`, `.glb` | 🗜️ Zstd Best | 🎬 GLB parsing (≥10MB) | ✅ | 🧩 3D |
| OBJ | `.obj` | 🗜️ Zstd Best | 🎬 Text 3D parsing (≥10MB) | ✅ | 🧩 3D |
| FBX | `.fbx` | 🗜️ Zstd Best | 🎬 FBX parsing (≥10MB) | ✅ | 🧩 3D |
| STL | `.stl` | 🗜️ Zstd Best | 🎬 Text 3D parsing (≥10MB) | ❌ | 🧩 3D |
| PLY | `.ply` | 🗜️ Zstd Best | 🎬 Text 3D parsing (≥10MB) | ❌ | 🧩 3D |
| COLLADA | `.dae` | 🗜️ Zstd Best | ✂️ FastCDC (≥10MB) | ❌ | 🧩 3D |
| 3DS | `.3ds` | 🗜️ Zstd Best | ✂️ FastCDC (≥10MB) | ❌ | 🧩 3D |

### USD Ecosystem

| Format | Extensions | Compression | Chunking | Merge |
|--------|-----------|-------------|----------|-------|
| USD | `.usd`, `.usda`, `.usdc`, `.usdz` | 🗜️ Zstd Best | ✂️ FastCDC (≥10MB) | 🧩 3D |

### Alembic

| Format | Extensions | Compression | Chunking | Merge |
|--------|-----------|-------------|----------|-------|
| Alembic | `.abc` | 🗜️ Zstd Best | ✂️ FastCDC (≥10MB) | 🧩 3D |

> **3D merge**: Structural analysis of vertices, faces, bones, materials.
> Always flags for manual review in 3D software.

---

## Creative Project Files

### Adobe Creative Cloud

| Application | Extensions | Compression | Chunking | Merge |
|-------------|-----------|-------------|----------|-------|
| Photoshop | `.psd`, `.psb` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | 🧩 PSD |
| Illustrator | `.ai`, `.ait` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB), stream-boundary cuts | 🧩 VFX |
| InDesign | `.indd`, `.idml`, `.indt` | 💾 Store | ✂️ FastCDC (≥5MB) | 🧩 VFX |
| After Effects | `.aep`, `.aet` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 VFX |
| Premiere Pro | `.prproj`, `.psq` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 VFX |

> **Why InDesign uses Store**: InDesign files hold internally compressed streams, so
> compression mostly wastes CPU. Illustrator moved to Zstd Default in 0.6.0-rc.1: small
> `.ai` files shrink 13–35% and large ones ~0.3% (incompressible data is still stored raw
> by the expansion guard). EPS and PDF receive Zstd Default.
>
> **Stream-boundary cuts** (`TAKEWHALE_STREAM_CUTS`, default on): PDF/Illustrator files are
> cut at embedded-stream boundaries and Figma/Sketch/XD/IDML at ZIP entries before
> FastCDC runs inside each segment, so an edited stream no longer shifts its neighbours'
> chunks. Real repo: Figma chain −19%, 30 MB PDF −4%. Files under 5 MiB are stored whole
> and are not affected.

> **AI delta ceiling**: Adobe Illustrator's proprietary DEFLATE encoder limits delta
> efficiency to ~27% savings (theoretical floor ~40%). Whole-file normalization was
> attempted and reverted (2026-04-07) — see FUTURE_TODOS.md §5b for details.

### Video Editing

| Application | Extensions | Compression | Chunking | Merge |
|-------------|-----------|-------------|----------|-------|
| DaVinci Resolve | `.drp`, `.drp_proxies` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 VFX |
| Final Cut Pro | `.fcpbundle`, `.fcpxml`, `.fcpxmld` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 VFX |
| Avid Media Composer | `.avb`, `.avp`, `.avs` | 🗜️ Zstd Default | ✂️ FastCDC | 🧩 VFX |

### 3D / DCC

| Application | Extensions | Compression | Chunking | Merge |
|-------------|-----------|-------------|----------|-------|
| Blender | `.blend`, `.blend1` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 3D |
| Maya | `.ma`, `.mb` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 3D |
| 3ds Max | `.max` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 3D |
| Cinema 4D | `.c4d` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 3D |
| Houdini | `.hip`, `.hipnc`, `.hiplc` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 3D |
| ZBrush | `.zpr`, `.ztl` | 🗜️ Zstd Default | ✂️ FastCDC (≥10MB) | 🧩 3D |

### Audio DAWs

| Application | Extensions | Compression | Chunking | Merge |
|-------------|-----------|-------------|----------|-------|
| Pro Tools | `.ptx`, `.ptf` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| Ableton Live | `.als` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| FL Studio | `.flp` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| Logic Pro | `.logic`, `.logicx` | 🗜️ Zstd Default | ✂️ FastCDC | — |

### CAD

| Application | Extensions | Compression | Chunking | Merge |
|-------------|-----------|-------------|----------|-------|
| AutoCAD | `.dwg`, `.dxf` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| SketchUp | `.skp` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| Revit | `.rvt`, `.rfa`, `.rte` | 🗜️ Zstd Default | ✂️ FastCDC | — |

### Game Engines

| Engine | Extensions | Compression | Chunking | Merge |
|--------|-----------|-------------|----------|-------|
| Unity | `.unity`, `.prefab`, `.asset`, `.unity3d` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| Unreal Engine | `.uasset`, `.umap`, `.upk` | 🗜️ Zstd Default | ✂️ FastCDC | — |
| Godot | `.tscn`, `.tres`, `.godot` | 🗜️ Zstd Default | ✂️ FastCDC | — |

### Design Tools (via MediaType::Vfx)

| Tool | Extensions | Merge |
|------|-----------|-------|
| Figma | `.fig` | 🧩 VFX |
| Sketch | `.sketch` | 🧩 VFX |
| Adobe XD | `.xd` | 🧩 VFX |
| Nuke | `.nk`, `.nknc` | 🧩 VFX |

---

## Documents

| Format | Extensions | Compression | Chunking | Delta | Merge |
|--------|-----------|-------------|----------|-------|-------|
| PDF | `.pdf` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ | 🧩 VFX |
| SVG | `.svg`, `.svgz` | 🗜️ Zstd Default | — | ❌ | — |
| EPS | `.eps` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ | — |

---

## Office Documents

| Format | Extensions | Compression | Chunking | Merge |
|--------|-----------|-------------|----------|-------|
| Word | `.docx`, `.doc`, `.docm`, `.dot`, `.dotx` | 💾 Store | ✂️ FastCDC (≥5MB) | — |
| Excel | `.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.xlt`, `.xltx` | 💾 Store | ✂️ FastCDC (≥5MB) | — |
| PowerPoint | `.pptx`, `.ppt`, `.pptm`, `.pot`, `.potx` | 💾 Store | ✂️ FastCDC (≥5MB) | — |
| OpenDocument | `.odt`, `.ods`, `.odp`, `.odg`, `.odf` | 💾 Store | ✂️ FastCDC (≥5MB) | — |

> **Why Store**: Modern Office documents are ZIP containers with internally compressed XML.

---

## Text & Code

| Category | Extensions | Compression | Chunking | Delta |
|----------|-----------|-------------|----------|-------|
| Documentation | `.txt`, `.md`, `.markdown`, `.rst`, `.adoc` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| Rust | `.rs` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| JavaScript/TS | `.js`, `.ts`, `.jsx`, `.tsx` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| Python | `.py` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| Go | `.go` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| C/C++ | `.c`, `.cpp`, `.cc`, `.cxx`, `.h`, `.hpp`, `.hh`, `.hxx` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| Java/Kotlin | `.java`, `.kt` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| Other | `.swift`, `.rb`, `.php`, `.sh`, `.bash`, `.zsh`, `.fish`, `.vim`, `.lua`, `.pl`, `.r`, `.m` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |

### Structured Data

| Category | Extensions | Compression | Chunking | Delta |
|----------|-----------|-------------|----------|-------|
| JSON | `.json`, `.json5`, `.jsonc` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| XML/HTML | `.xml`, `.html`, `.xhtml`, `.htm`, `.xsl`, `.xslt` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| YAML | `.yml`, `.yaml` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| TOML | `.toml` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |
| CSV | `.csv`, `.tsv`, `.psv` | 📦 Brotli Default | ✂️ FastCDC (≥5MB) | ✅ |

> **Size threshold**: Text files over **500 MB** automatically switch from Brotli to
> Zstd Default for 10× faster compression with ~20% ratio loss.

---

## ML / Data Science

### Data Formats

| Format | Extensions | Compression | Chunking | Delta |
|--------|-----------|-------------|----------|-------|
| Parquet | `.parquet` | 💾 Store | ✂️ FastCDC (≥5MB) | ❌ |
| Arrow/Feather | `.arrow`, `.feather` | 💾 Store | ✂️ FastCDC (≥5MB) | ❌ |
| ORC | `.orc` | 💾 Store | ✂️ FastCDC (≥5MB) | ❌ |
| Avro | `.avro` | 💾 Store | ✂️ FastCDC (≥5MB) | ❌ |
| HDF5 | `.hdf5`, `.h5` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| NetCDF | `.nc`, `.netcdf` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| NumPy | `.npy`, `.npz` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| TFRecords | `.tfrecords` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| Petastorm | `.petastorm` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |

### Model Weights

| Format | Extensions | Compression | Chunking | Delta |
|--------|-----------|-------------|----------|-------|
| SafeTensors | `.safetensors` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB); header + fixed 1 MiB with `TAKEWHALE_TENSOR_DELTA=1` | ✅ XOR byte-plane, opt-in |
| ProtoBuf | `.pb` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| Pickle | `.pkl` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| Joblib | `.joblib` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |

### Training Checkpoints

| Format | Extensions | Compression | Chunking | Delta |
|--------|-----------|-------------|----------|-------|
| PyTorch | `.pt`, `.pth` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| Checkpoint | `.ckpt` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |
| Binary weights | `.bin` | 🗜️ Zstd Fast | ✂️ FastCDC (≥5MB) | ❌ |

### Inference / Deployment

| Format | Extensions | Compression | Chunking | Delta |
|--------|-----------|-------------|----------|-------|
| ONNX | `.onnx` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| GGUF/GGML | `.gguf`, `.ggml` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| TFLite | `.tflite` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| Core ML | `.mlmodel`, `.coreml` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| Keras | `.keras` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| LlamaFile | `.llamafile` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| Others | `.pte`, `.mleap`, `.pmml` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |

---

## Archives

| Format | Extensions | Compression | Chunking | Delta |
|--------|-----------|-------------|----------|-------|
| ZIP | `.zip`, `.zipx` | 💾 Store | ❌ | ❌ |
| TAR | `.tar` | 🗜️ Zstd Default | ✂️ FastCDC (≥5MB) | ❌ |
| GZIP | `.gz`, `.gzip` | 💾 Store | ❌ | ❌ |
| 7-Zip | `.7z` | 💾 Store | ❌ | ❌ |
| RAR | `.rar` | 💾 Store | ❌ | ❌ |

---

## Database

| Format | Extensions | Compression | Chunking | Delta |
|--------|-----------|-------------|----------|-------|
| SQLite | `.sqlite`, `.sqlite3`, `.db`, `.db3`, `.s3db` | 🗜️ Zstd Default | ✂️ FastCDC | ❌ |

---

## Media-Aware Chunking Detail

For files that qualify for **MediaAware** chunking, the system parses internal file structure instead of using FastCDC:

```mermaid
graph LR
    subgraph MP4["MP4/MOV Parser"]
        A1["Stream ISO BMFF<br/>sample tables"] --> B1["Video sample 256 KiB+<br/>→ own chunk (split at 4 MiB)"]
        B1 --> C1["Audio, small frames,<br/>headers → CDC between frames"]
    end

    subgraph RIFF["AVI/RIFF Parser"]
        A2["Parse RIFF<br/>container"] --> B2["LIST hdrl → chunk"]
        B2 --> C2["LIST movi → chunk"]
        C2 --> D2["idx1 → chunk"]
    end

    subgraph EBML["MKV/WebM Parser"]
        A3["Parse EBML<br/>element tree"] --> B3["Segment header → chunk"]
        B3 --> C3["Tracks → chunk"]
        C3 --> D3["Each Cluster → chunk"]
    end

    subgraph GLB["GLB Parser"]
        A4["Read 12-byte<br/>header"] --> B4["JSON chunk"]
        B4 --> C4["Binary chunk<br/>(split if large)"]
    end

    subgraph FBX["FBX Parser"]
        A5["Parse binary<br/>node tree"] --> B5["Header + Version"]
        B5 --> C5["Each top-level<br/>node → chunk"]
    end

    subgraph Text3D["OBJ/STL/PLY Parser"]
        A6["Scan structural<br/>keywords"] --> B6["Split on v/vt/vn/<br/>f boundaries"]
    end

    style MP4 fill:#2ECC71,color:#fff
    style RIFF fill:#2ECC71,color:#fff
    style EBML fill:#2ECC71,color:#fff
    style GLB fill:#2ECC71,color:#fff
```

| Parser | Formats | How It Works |
|--------|---------|--------------|
| **MP4/MOV** | `.mp4`, `.mov`, `.m4v`, `.m4a`, `.3gp` | Streaming, frame-aligned at any file size: video samples of 256 KiB or more become their own chunk (split at 4 MiB); audio, small frames and headers are content-defined chunked (256 KiB / 1 MiB / 4 MiB) between frames. Malformed or fragmented (`moof`) files fall back to the previous path; `TAKEWHALE_VIDEO_CHUNKER=cdc` restores the old behaviour |
| **AVI/RIFF** | `.avi`, `.riff` | Parses RIFF container chunks (`LIST`, `hdrl`, `movi`, `idx1`) |
| **MKV/WebM** | `.mkv`, `.webm`, `.mka`, `.mk3d` | Parses EBML element tree (Segment, Cluster, Tracks) |
| **GLB** | `.glb`, `.gltf` | Header + JSON chunk + BIN chunk; BIN >4MB CDC-subdivided (1MB avg) |
| **FBX** | `.fbx` | Binary: node tree parsing. ASCII: falls back to FastCDC |
| **OBJ/STL/PLY** | `.obj`, `.stl`, `.ply` | Text-based: splits on structural keywords (vertices, faces, normals) |

All other formats use **FastCDC** (`fastcdc::v2020`) or **Fixed 4 MB** blocks.

---

## Magic Bytes Detection

When file extension is unavailable, the ODB uses magic byte signatures:

| Signature | Format |
|-----------|--------|
| `FF D8 FF` | JPEG |
| `89 50 4E 47` | PNG |
| `47 49 46 38` (GIF8) | GIF |
| `RIFF....WEBP` | WebP |
| `49 49 2A 00` / `4D 4D 00 2A` | TIFF |
| `42 4D` | BMP |
| `25 50 44 46` (%PDF) | PDF |
| `....ftyp` (offset 4) | MP4 |
| `50 4B 03 04` / `50 4B 05 06` | ZIP |
| `1F 8B` | GZIP |

---

## Performance Benchmarks (deep-test run, 2026-06-02)

> Measured via deep test suite, all `fsck` + F8 compressed-hash integrity verified. Last run: 2026-06-02 (MinIO/AWS/Azure/GCS backends, 614/614 tests passing). Mixed-fixture aggregate savings 26.3–26.5% on the three cloud backends (MinIO measured 8.4% on a cumulative multi-push fixture, so it is not comparable); compressible formats individually 50–81%. Already-compressed media (JPEG, PNG, MP4, OGG, ZIP) contributes ~0% by design — the aggregate is fixture-mix-weighted.

### Storage Savings

> Mixed-fixture aggregate: **26.3–26.5%** on AWS S3, Azure Blob and GCS (614/614 tests, 2026-06-02).
> Already-compressed media (JPEG, PNG, MP4, OGG, ZIP) contributes ~0% by design.
> Compressible formats individually achieve 50–81%.

| Category | Format | Original | Stored | Savings | Ratio |
|----------|--------|----------|--------|---------|-------|
| 3D Text | FBX-ascii (16MB) | 16.41 MB | 3.12 MB | 81.0% | 5.27x |
| 3D Text | DAE (8.6MB) | 8.62 MB | 1.61 MB | 81.4% | 5.37x |
| Vector | SVG | 496 KB | 95 KB | 80.8% | 5.20x |
| Creative | PSD-xl (213MB) | 213.24 MB | 62.04 MB | 70.9% | 3.44x |
| 3D Mesh | PLY (2.3MB) | 2.27 MB | 631 KB | 72.9% | 3.69x |
| 3D Mesh | STL (542KB) | 542 KB | 162 KB | 70.2% | 3.36x |
| Creative | EPS | 4.35 MB | 1.50 MB | 65.5% | 2.90x |
| Audio | WAV (54MB) | 54.38 MB | 24.95 MB | 54.1% | 2.18x |
| 3D Binary | GLB (13MB) | 13.15 MB | 6.49 MB | 50.6% | 2.03x |
| 3D Binary | FBX-bin (6MB) | 6.05 MB | 3.26 MB | 46.2% | 1.86x |
| Audio (compressed) | FLAC/OGG | — | — | ~0% | 1.00x |
| Video (compressed) | MP4/MKV/MOV | — | — | ~0% | 1.00x |
| Archive (compressed) | ZIP (656MB) | 656 MB | 657 MB | ~0% | 1.00x |

> **Note**: FLAC receives `Zstd Default` compression (it is lossless audio, not lossy-encoded);
> the ~0% row above reflects the SmartCompressor fallback-to-Store when compressed output
> exceeds original — i.e. FLAC's internal prediction coding already approaches theoretical
> entropy. OGG/MP3/AAC/Opus are codec-encoded → always Store.

### Delta Encoding Top Performers

| Format | Delta Efficiency | Overhead |
|--------|-----------------|----------|
| GLB (13–24MB) | 100% | 3–4 KB |
| AI-lg (123MB) | 100% | 4.5 KB |
| PSD-xl (213MB) | 99.8% | 424 KB |
| WAV (54MB) | 99.8% | 139 KB |
| FLAC (37MB) | 98.5% | 593 KB |
