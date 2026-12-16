# Takewhale-Core 🎬

> High-performance version control for large media files and binary assets

[![CI](https://github.com/winnyboy5/takewhale-core/workflows/CI/badge.svg)](https://github.com/winnyboy5/takewhale-core/actions)
[![License: BUSL-1.1](https://img.shields.io/badge/License-BUSL--1.1-blue.svg)](LICENSE)
[![Rust Version](https://img.shields.io/badge/rust-1.97+-orange.svg)](https://www.rust-lang.org)
[![Features](https://img.shields.io/badge/features-100%25%20complete-success.svg)](FUTURE_TODOS.md)

## 🎯 Status

**Version**: v0.8.0-rc.1 (December 1, 2026): the Takewhale desktop app (preview), plus CLI and server fixes, among them a push that could fail with "the server is missing the base chunk"; see [CHANGELOG](CHANGELOG.md). Previous release: v0.7.0-rc.1 (gc data-safety fixes for concurrent push and add, interrupted-pull recovery, a faster `status`, cherry-pick/revert/rebase empty-commit fixes, Windows fixes). Before it: v0.6.0-rc.1.
**Status**: 🚧 **RELEASE CANDIDATE**
**Features**: 100% complete (all P0–P3 items from the rc.3 feature-completeness sprint implemented — a closed batch, distinct from the forward-looking backlog in [FUTURE_TODOS.md](FUTURE_TODOS.md), which reuses the same P0–P3 labels as effort/impact tiers for planned work)
**Last Validated**: December 1, 2026 (v0.8.0-rc.1) — two consecutive SCALE QA campaigns on the same binaries, `20261201-ga-080rc1-12` and `20261201-ga-080rc1-13`, **330 gates each: 329 pass, 0 failures, 1 skip**, across MinIO, AWS S3, Azure Blob, GCS and local; then the live desktop campaign `qalive-080rc1-2` (the real app and CLI driven end to end), **85 cases: 85 pass, 0 failures, 0 skips**. The skip is `A8-disk-full`, which needs an elevated shell to attach a size-capped volume. Previous release v0.7.0-rc.1 was validated on November 3, 2026 by campaign `20261103-ga-070rc1-9` (292 gates, 0 failures, 1 skip). Before it, v0.6.0-rc.1 was validated on October 23, 2026 by campaigns `ga-060rc1-1` and `ga-060rc1-2` (279 gates, 0 failures, 1 skip).
**At-rest encryption (DC-7)**: now campaign-covered. Every campaign runs 15 encryption gates — push, clone and byte-for-byte roundtrip against MinIO, AWS S3, Azure Blob and GCS, each asserting every object is actually sealed, plus three key-mismatch drills. (This line previously said encryption had never been in a campaign; that stopped being true and the README did not follow.)
**🚨 WARNING 🚨**: This project is under active development. Be aware that large breaking changes may happen before 1.0 is reached.

✅ **614/614 deep-tests passing** across MinIO, AWS S3 (ap-south-1), Azure Blob (South India), Google Cloud Storage *(deep-test sweep, June 2026; the current per-campaign gate count is 292 — see Last Validated above)*
✅ **32 CLI commands validated end-to-end** — 0 crashes, 0 data corruption across all 4 cloud backends *(that sweep's command count; the CLI now exposes 36 — see [CLI Reference](#cli-reference))*
✅ **27+ file types tested** (58 GB dataset) across video, audio, 3D, image, design, ML
✅ **26.3–26.5% storage savings** measured on AWS, Azure and GCS (MinIO measured 8.4% on a cumulative multi-push fixture, so it is not comparable) (compression + dedup + delta, validated June 2026)
✅ **Files up to 19.25 GiB tested** (see BENCHMARKS.md)

| Metric | Result |
|--------|--------|
| **Staging (small files < 5 MB)** | 25–182 MB/s |
| **Staging (large video/PSD, no chunking)** | 80–240 MB/s |
| **Staging (chunked files 5–60 MB)** | 2.8–5.2 MB/s |
| **Network push (local server, pack negotiation)** | **134–267 MB/s** (227 MB video, loopback) |
| **Network push (cloud WAN, South Asia)** | ~1.0–2.1 MB/s (WAN-bound, ~260 MB corpus) |
| **Network clone (local server)** | 100 MB/s (150 MB local server) |
| **Network clone (cloud WAN, South Asia)** | 0.03–0.10 MB/s (WAN-bound) |
| **Commit latency** | 30–52 ms (constant regardless of file size) |
| **Storage savings (validated, June 2026)** | **26.3–26.5%** across AWS, Azure and GCS (MinIO measured 8.4% on a cumulative multi-push fixture, not comparable) |
| **Storage savings (average mixed media)** | ~30% (compression + dedup + delta) |
| **Exact dedup (CAS): exact duplicate** | 99.9% savings (CAS hit, 0.7 KB overhead) |
| **Exact dedup (CAS): 3× identical MP4** | 66% savings |
| **Exact dedup (CAS): small edit to large file** | 70–95% chunk reuse via CDC + CAS |
| **Similarity delta: STL/OBJ text mesh** | 40–70% savings |
| **Similarity delta: GLB/FBX binary** | 20–52% savings |
| **Similarity delta: PSD/WAV** | 35–65% savings |

---

## Overview

Takewhale is a Git-like version control system optimized for large media files. Built in Rust for maximum performance, security, and reliability.

```mermaid
flowchart LR
    CLI["takewhale (client)"] -->|"push / pull / clone / fetch"| SRV["takewhale-server (Axum)"]
    SRV --> LOCAL["Local filesystem"]
    SRV --> S3["AWS S3"]
    SRV --> AZURE["Azure Blob"]
    SRV --> GCS["Google Cloud Storage"]
    SRV --> MINIO["MinIO"]
    CLI -.->|"presigned PUT/GET<br/>(bypasses server)"| S3
    CLI -.->|"presigned PUT/GET"| AZURE
    CLI -.->|"presigned PUT/GET"| MINIO
```

### Why Takewhale?

Traditional Git struggles with large binary files. Takewhale solves this with:

- **Intelligent Chunking**: Split large files for efficient storage and transfer
- **Smart Compression**: Type-aware compression — lossless audio/RAW up to 55%, text/JSON up to 70%, pre-compressed video/JPEG stored as-is
- **Cloud-Native**: AWS S3, Azure Blob, Google Cloud Storage, MinIO
- **Media Intelligence**: PSD layer *analysis*, video timeline parsing, audio track handling
- **High Performance**: 80–240 MB/s staging throughput for large files (release build)

### Key Features

🚀 **Performance** (release build, March 2026)
- **Pre-compressed files** (MP4, MOV, JPEG, USDZ): 25–240 MB/s — store-mode, zero CPU overhead
- **Compressible files** (PSD, TIFF, WAV): 2–120 MB/s — Zstd compression + optional chunking
- **Chunked large files** (GLB, FLAC, AI): 1.9–5.2 MB/s — CDC chunking + delta encoding
- **Network**: 167 MB/s push · 100 MB/s clone (local server, 150 MB dataset)
- **Commit latency**: 30–52 ms constant regardless of file size
- **Compression**: ~30% average storage savings across mixed media projects
- **Exact dedup (CAS)**: 66–99.9% savings when identical content is re-stored; CDC ensures chunk-level granularity
- **Similarity delta**: 15–65% savings for similar-but-changed chunks; FNV-1a sampler + type-aware thresholds

🎨 **Media-Aware Intelligence**
- **PSD Files**: Layer metadata extraction and conflict detection. Layer merging computes a merged *structure*, not a merged file — the parser is read-only, so `merge` reports the conflict and checks out one side (`psd.rs:492`)
- **Video**: Stream and timeline inspection (`takewhale media info`); merging a video edited on both sides is a conflict
- **Audio**: Track and format metadata; merging an audio file edited on both sides is a conflict
- **3D Models**: OBJ, FBX, Blend, GLTF support

☁️ **Cloud Storage**
- **AWS S3**: Production-ready with encryption, lifecycle policies
- **Azure Blob**: Managed identity support, access tiers
- **Google Cloud Storage**: Service account auth, storage classes
- **MinIO**: S3-compatible local/private cloud (validated at 100+ MB/s)
- **Others**: Backblaze B2, DigitalOcean Spaces

📦 **Cloud Packs** (Phase-3 Track F)

Instead of uploading thousands of individual chunk objects, Takewhale bundles chunks into **pack objects** (≤ 64 MiB / ≤ 1,024 chunks each) with an embedded index. This collapses ~10,000 small objects into hundreds of packs per repo, cutting API request count and storage costs. Clone uses pack-locate + Range-GET so only needed slices are fetched. F8 integrity verifies every slice's compressed hash on pull.

- Deep tests: 463–467 chunked + 35 delta objects per backend — all fsck/F8 clean
- Release-build QA campaign (`reports/20260716-172951`): STANDARD suite green across MinIO, AWS, Azure, GCS, zero findings (July 16, 2026)

🔗 **Presigned-URL Transfer**

Uploads and downloads bypass the server entirely when the backend supports signing. The server mints presigned PUT/GET URLs; the client communicates directly with cloud storage. On unsigned backends (GCS with ADC) or 404, the client automatically falls back to server-proxy transfer. Large chunks use presigned multipart upload (MPU) on S3/MinIO.

🔒 **Security**
- At-rest encryption (XAES-256-GCM + Argon2id), opt-in per repository at creation time via `takewhale key init`. Push and clone work: the client escrows the repository key with the server, which holds it wrapped under a server master key and uses it to verify what it stores. Encrypting an *existing* repository is not supported yet
- JWT + API key authentication, persisted to disk (`users.jsonl`/`api_keys.jsonl`/`grants.jsonl`, atomic writes; `TAKEWHALE_AUTH_PERSIST`)
- Per-repo authorization grants (Read < Write < Admin; `TAKEWHALE_GRANTS_ENFORCE`) plus admin endpoints for user/key management
- OS-keychain credential storage for CLI remote credentials (Windows Credential Manager; env → config.toml → keychain)
- TLS 1.3 with certificate management (server TLS listener; mTLS not wired)
- Rate limiting and DoS protection

📁 **Supported File Formats (70+ extensions)**

| Category | MediaAware Chunking | Other Formats |
|----------|---------------------|---------------|
| **Video** | MP4, MOV, M4V, 3GP, AVI, MKV, WebM | FLV, WMV, MPG |
| **Audio** | M4A, MKA | WAV, MP3, FLAC, AAC, OGG |
| **3D Models** | GLB, glTF, OBJ, STL, PLY, FBX, Blend | DAE |
| **Images** | — | JPEG, PNG, PSD, TIFF, RAW, EXR |
| **Documents** | — | PDF, SVG, EPS, AI |
| **Archives** | — | ZIP, TAR, 7Z |

---

## Desktop App (preview)

Prefer a window to a terminal? The Takewhale desktop app (targets v0.8.0, release candidate) works on the same repositories as the CLI and runs the bundled `takewhale` program for every action. It has four main areas plus Settings:

- **Files**: browse the whole working folder, tick **Include** on the changes you want, and **Save version**.
- **History**: versions as a graph with thumbnails of the changed files, compare, and tags.
- **Branches**: branches, merge, sync with a remote, and stash.
- **Team**: file locks, remote files, and a **Server** panel that sets up and runs a Takewhale server on your own computer (local folder or S3/MinIO, Google Cloud or Azure storage, with a connection test).
- **Settings**: repository settings, storage, maintenance, encryption keys and advanced tools.

Release candidates are **not code-signed**, so Windows SmartScreen, macOS Gatekeeper and Linux file permissions will warn on first run. See the [Desktop App guide](book/src/guides/desktop-app.md) for installing and a tour of each area.

---

## Quick Start

### Installation

#### Pre-built Binaries (Recommended)

Download the latest release for your platform from [GitHub Releases](https://github.com/winnyboy5/takewhale-core/releases).

**Linux / macOS — one-liner install:**
```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

**Linux x86_64 — manual:**
```bash
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz \
  | tar xz -C /usr/local/bin
```

**macOS Apple Silicon — manual:**
```bash
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-aarch64-macos.tar.gz \
  | tar xz -C /usr/local/bin
```

**Windows x86_64 (PowerShell):**
```powershell
Invoke-WebRequest -Uri "https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-windows.zip" -OutFile takewhale.zip
Expand-Archive takewhale.zip -DestinationPath "$env:LOCALAPPDATA\Takewhale\bin"
# Add to PATH:
[Environment]::SetEnvironmentVariable("Path", "$env:Path;$env:LOCALAPPDATA\Takewhale\bin", "User")
```

#### Docker

```bash
docker pull ghcr.io/winnyboy5/takewhale-core:0.8.0-rc.1
docker run --rm ghcr.io/winnyboy5/takewhale-core:0.8.0-rc.1 takewhale --version
```

#### From Source

```bash
# Requires Rust 1.97+
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core
cargo build --release

# Binaries at:
# ./target/release/takewhale
# ./target/release/takewhale-server
```

#### All Available Archives

| Platform | Archive |
|----------|---------|
| Linux x86_64 | `takewhale-0.8.0-rc.1-x86_64-linux.tar.gz` |
| Linux ARM64 | `takewhale-0.8.0-rc.1-aarch64-linux.tar.gz` |
| macOS Intel | `takewhale-0.8.0-rc.1-x86_64-macos.tar.gz` |
| macOS Apple Silicon | `takewhale-0.8.0-rc.1-aarch64-macos.tar.gz` |
| Windows x86_64 | `takewhale-0.8.0-rc.1-x86_64-windows.zip` |

Each archive includes `takewhale` (CLI) and `takewhale-server` binaries, plus a `.sha256` checksum file.

### Choose your setup path

```mermaid
flowchart TD
    A["Start"] --> B{"Multi-user, CI,<br/>or public network?"}
    B -->|"No — solo / local"| C["takewhale-server init<br/>--non-interactive"]
    C --> D["init / add / commit / push"]
    B -->|"Yes — team / CI"| E["takewhale-server init<br/>--enable-auth"]
    E --> F["takewhale auth login"]
    F --> G["clone / push"]
    E --> H["takewhale auth key create<br/>--name ci (for CI)"]
```

### Auth-off (local, default)

No login needed — `enable_auth` defaults to off. Content must be pushed
before the first clone (cloning an empty repo isn't supported):

```bash
takewhale-server init --non-interactive --data-dir ./repos   # auth off, loopback
takewhale-server --config takewhale-server.toml               # serve

takewhale init myrepo && cd myrepo
echo hi > f.txt && takewhale add f.txt && takewhale commit -m first
takewhale remote add origin http://127.0.0.1:3000/myrepo && takewhale push origin
```

### Auth-on (multi-user)

```bash
takewhale-server init --enable-auth      # wizard: config + JWT secret + first admin
takewhale-server --config takewhale-server.toml

# user, anywhere:
takewhale auth login --server https://host        # stores credential by origin
takewhale clone https://host/myrepo               # credential found by origin
cd myrepo && takewhale push

# CI:
takewhale auth key create --name ci               # prints key once
TAKEWHALE_API_KEY=... takewhale push

# admin:
takewhale auth admin set-role bob admin
```

**See [SETUP.md](SETUP.md) for the full operator guide, or [DEVELOPMENT_GUIDE.md](DEVELOPMENT_GUIDE.md) for building from source.**

---

## CLI Reference

All 36 Takewhale commands, grouped by workflow:

### Repository Setup
| Command | Description |
|---------|-------------|
| `takewhale init` | Initialize a new Takewhale repository in the current directory |
| `takewhale clone <url>` | Clone a remote repository into a new directory |
| `takewhale config` | Get and set repository configuration (`.takewhale/config.toml`) |

### Staging & Committing
| Command | Description |
|---------|-------------|
| `takewhale add <path>...` | Stage files for the next commit (supports globs, `--all`) |
| `takewhale commit -m <msg>` | Record staged changes as a new commit |
| `takewhale status` | Show working tree status — staged, unstaged, untracked files |
| `takewhale ls-files` | List every file in the working folder with its status (what the desktop file explorer shows) |
| `takewhale diff [commit]` | Show changes between working tree and commits |

### History & Inspection
| Command | Description |
|---------|-------------|
| `takewhale log [-n <N>]` | Show commit history (supports git-style `-N` shorthand, e.g. `-5`) |
| `takewhale show <object>` | Show detailed info for a commit, blob, or tree |
| `takewhale reflog` | Show reference history (HEAD movement log) |

### Branching & Merging
| Command | Description |
|---------|-------------|
| `takewhale branch` | List, create, rename, or delete branches |
| `takewhale merge <branch>` | Merge a branch into the current branch |
| `takewhale rebase <upstream>` | Rebase current branch onto upstream |
| `takewhale cherry-pick <commit>` | Apply changes from an existing commit |
| `takewhale stash` | Stash uncommitted changes; restore with `stash pop` |
| `takewhale bisect` | Binary search through history to find a bug-introducing commit |

### Tags
| Command | Description |
|---------|-------------|
| `takewhale tag <name>` | Create, list, or delete tags |

### File Locking
| Command | Description |
|---------|-------------|
| `takewhale lock create <path>` | Acquire a server-enforced lock on a file (e.g. a non-mergeable binary asset) |
| `takewhale lock unlock <path>` | Release a lock (`--force` to release someone else's, requires `repo:admin`) |
| `takewhale lock list` | List active locks |

### Authentication & Encryption
| Command | Description |
|---------|-------------|
| `takewhale auth <login\|register\|status\|logout\|passwd\|whoami\|key\|admin>` | Authenticate against a Takewhale server; manage your own API keys and, as admin, users/roles/grants |
| `takewhale key <init\|status\|recover\|rotate-master>` | Manage at-rest encryption for this repository (opt-in at creation; see Security above) |

### Remote Operations
| Command | Description |
|---------|-------------|
| `takewhale remote` | Add, remove, rename, or list remote connections |
| `takewhale fetch [remote]` | Download remote changes without merging |
| `takewhale pull [remote]` | Fetch and integrate remote changes into current branch |
| `takewhale push [remote]` | Upload local commits to the remote repository |
| `takewhale download <path>` | Download a single file from a remote repository by path, without a full clone |

**Push Semantics**: By default, `takewhale push` uploads only the current branch, matching Git behavior. Use `--all` to push all local branches, `--tags` to push all tags, or `--follow-tags` to include tags reachable from pushed commits. On first push to a remote without a configured upstream, use `takewhale push -u [remote] [branch]` to set upstream tracking.

### Media & Sparse Checkout
| Command | Description |
|---------|-------------|
| `takewhale media info <path>` | Inspect media file metadata (image, video, audio, PSD, 3D formats) |
| `takewhale sparse-checkout <set\|list\|disable>` | Materialize only part of the working tree |

### Undoing Changes
| Command | Description |
|---------|-------------|
| `takewhale reset [--soft\|--mixed\|--hard] <ref>` | Move HEAD to a previous state |
| `takewhale revert <commit>` | Create a new commit that undoes a previous commit |

### Storage & Integrity
| Command | Description |
|---------|-------------|
| `takewhale stats` | Show repository storage statistics (compression, dedup, delta ratios) |
| `takewhale gc` | Garbage-collect loose objects and repack for efficiency |
| `takewhale fsck` | Check repository integrity — detect corruption or missing objects |
| `takewhale verify <commit>` | Verify commit signatures and data integrity |

> **Importing from git or git-lfs is not supported.** The migration commands
> (`filter`, `install`, `track`, `untrack`) were removed in v0.2.4, and the two
> crates that backed them were deleted in v0.3.0-rc.4 — neither was ever wired
> to the CLI, and the clean filter replaced file content with a pointer without
> storing the content anywhere. Takewhale is a standalone VCS for media, not a
> git front-end, so an importer must rebuild history through Takewhale's own
> object model. See ARCHITECTURE.md.

### Utility
| Command | Description |
|---------|-------------|
| `takewhale version` | Show Takewhale version and build info |
| `takewhale completions <shell>` | Generate shell completion script (bash, zsh, fish, powershell) |

### Global Flags

```bash
takewhale [--verbose] [--quiet] [--color always|auto|never] [-C <path>] <command>
```

| Flag | Description |
|------|-------------|
| `-v, --verbose` | Enable verbose output |
| `-q, --quiet` | Suppress non-essential output |
| `--color <when>` | Colored output: `always`, `auto` (default), or `never` |
| `-C <path>` | Run as if started in `<path>` (like `git -C`) |
| `--machine` | For programs and the desktop app: one JSON result on stdout and progress on stderr. Every command supports it except `completions` |
| `--secret-stdin` | With `--machine`: read passphrases and passwords from stdin, one line per prompt, never from arguments or the environment |

---

## Architecture

Takewhale is organized as a Cargo workspace with specialized crates:

```
takewhale-core/
├── crates/
│   ├── takewhale-cli/          # CLI client
│   ├── takewhale-server/       # HTTP server
│   ├── takewhale-storage/      # Storage backends (S3, Azure, GCS, MinIO, Local)
│   ├── takewhale-versioning/   # Object database & version control
│   ├── takewhale-compression/  # Smart compression (zstd, brotli)
│   ├── takewhale-media/        # Media-aware merge intelligence
│   ├── takewhale-desktop/      # Desktop app (Tauri 2) shell
│   ├── takewhale-config/       # Configuration management
│   ├── takewhale-security/     # Auth, encryption, TLS
│   └── ...
├── Dockerfile                 # Server image build
├── docker-compose.yml         # Local multi-backend dev services (MinIO/Azurite/fake-GCS)
├── docker-compose.minio.yml   # Pinned MinIO-only backend (A7 outage drill)
├── docker-compose.test.yml    # CI integration-test services
├── DEVELOPMENT_GUIDE.md       # Complete setup guide
└── Cargo.toml                 # Workspace configuration
```

### Storage Backends

| Backend | Status | Use Case | Performance |
|---------|--------|----------|-------------|
| **Local Filesystem** | ✅ Ready | Development, testing | Fast |
| **MinIO** | ✅ Validated | Local S3 testing, private cloud | 108 MB/s up, 263 MB/s down |
| **AWS S3** | ✅ Ready | Production, global scale | High |
| **Azure Blob** | ✅ Ready | Azure-centric deployments | High |
| **Google Cloud Storage** | ✅ Ready | GCP-centric deployments | High |
| **Backblaze B2** | ✅ Ready | Cost-effective storage | Good |
| **DigitalOcean Spaces** | ✅ Ready | Simple cloud storage | Good |

---

## Industry Use Cases

Takewhale is built for enterprise-scale media workflows — VFX shot libraries, game dev texture pipelines, virtual production HDRI sync, and ML/dataset versioning. See **[USE_CASES.md](USE_CASES.md)** for concrete command sequences and measured payoffs per industry.

---

## Performance

### Cross-Cloud Throughput (condensed)

| Backend | Push MB/s | Clone MB/s |
|---------|----------:|-----------:|
| MinIO (local) | 146.8 | 65.3 |
| AWS S3 | 11.8 | 7.3 |
| Azure Blob | 13.4 | 10.7 |
| GCS | 14.4 | 10.5 |

MinIO is the loopback software ceiling; AWS/Azure/GCS are real cloud over WAN
(bandwidth-bound). Full table, chart, and methodology: [BENCHMARKS.md](BENCHMARKS.md).

### Validated Staging Throughput (release build)

| Format | Size | Throughput | Strategy | Notes |
|--------|------|------------|----------|-------|
| JPEG | 506 KB | 25 MB/s | Store | Direct write, no chunking |
| PNG | 1.8 MB | 72 MB/s | Store | Direct write, no chunking |
| USDZ | 8.2 MB | 182 MB/s | Store | Direct write, no chunking |
| MP4 | 5.1 MB | 146 MB/s | Store | Direct write, no chunking |
| MP4 (large) | 264 MB | 174 MB/s | Store | Pre-compressed; store-mode |
| MOV (large) | 398 MB | 153 MB/s | Store | Pre-compressed; store-mode |
| PSD | 181 MB | 119 MB/s | Zstd Default | Layer data compresses well |
| PSD | 72 MB | 72–81 MB/s | Zstd Default | Layer data compresses well |
| GLB | 13.8 MB | 3.0–4.2 MB/s | Zstd Best | GLB parser + CDC chunking |
| GLB | 25.4 MB | 5.2 MB/s | Zstd Best | GLB parser + CDC chunking |
| FLAC | 38–39 MB | 2.2–4.1 MB/s | Zstd Default | FastCDC chunking |
| WAV | 55–57 MB | 2.1–3.6 MB/s | Zstd Best | FastCDC + PCM codec hint (CPU-bound) |
| AI (large) | 129 MB | 1.9 MB/s | Zstd Default | Deep delta + chunking |
| AI (very large) | 216 MB | 2.4 MB/s | Zstd Default | Deep delta + chunking |
| MinIO PSD | 72 MB | 72.8 MB/s | Cloud upload | S3-compatible backend |
| Push (150 MB) | — | 167 MB/s | Network | Local server |
| Clone (150 MB) | — | 100 MB/s | Network | Local server |

> WAV is CPU-bound: Zstd Best over uncompressed PCM is the cost, not the chunking. WAV has no RIFF structure parser — it takes the FastCDC path with a PCM codec hint (`chunker.rs:462`); the container parsers are for MP4/MOV, MKV/WebM, AVI and the 3D formats. Throughput scales with CPU core count.

### Compression Efficiency

Compression strategy is selected automatically per file type. Pre-compressed formats are stored as-is to avoid CPU waste and size expansion.

| Category | Extensions | Strategy | Size Reduction | Notes |
|----------|------------|----------|---------------|-------|
| Video (encoded) | MP4, MOV, AVI, MKV, WebM, FLV | Store | ~0% | H.264/H.265 codec; recompression expands |
| Audio (lossy) | MP3, AAC, OGG, Opus | Store | ~0% | Already compressed |
| Images (lossy/compressed) | JPEG, PNG, GIF, WebP, AVIF | Store | ~0% | Pre-compressed |
| GPU textures | DDS, KTX, KTX2, ASTC | Store | ~0% | Hardware-compressed formats |
| Archives | ZIP, GZ, 7Z, RAR, USDZ | Store | ~0% | Pre-compressed containers |
| Office documents | DOCX, XLSX, PPTX, ODT | Store | ~0% | ZIP containers with compressed XML |
| Illustrator | AI | Zstd Default | 0–35% | Stored raw when output is not smaller |
| InDesign | INDD | Store | ~0% | PDF-based; recompression expands |
| ML columnar data | Parquet, Arrow, Feather, ORC | Store | ~0% | Already columnar-compressed |
| Audio (uncompressed) | WAV, AIFF | Zstd Best | 20–55% | Uncompressed PCM; content-dependent |
| Audio (lossless-compressed) | FLAC, ALAC | Zstd Default | 0–15% | Already compressed; limited gain |
| Raw images | TIFF, BMP, EXR, HDR, RAW | Zstd Best | 30–60% | Uncompressed raster; compresses well |
| 3D models (mesh) | STL, OBJ, PLY | Zstd Best | 40–73% | Triangle soup; float data compresses well |
| 3D models (binary) | FBX, GLB, GLTF, DAE | Zstd Best | 20–83% | Mixed binary+metadata; DAE (XML) compresses very well |
| PSD / PSB | PSD, PSB | Zstd Default | 35–65% | Layer data + compressed internal streams |
| Documents | PDF, SVG, EPS | Zstd Default | 20–81% | Mixed binary/text; vector formats compress very well |
| DCC project files | AEP, PRPROJ, BLEND, MA, MB, C4D | Zstd Default | 10–35% | Binary project data |
| Audio projects | .als, .ptx, .logic, .flp | Zstd Default | 10–30% | DAW project files |
| Game projects | .unity, .uasset, .tscn | Zstd Default | 10–35% | Game engine formats |
| ML models | .safetensors, .pkl, .joblib | Zstd Fast | 5–25% | Large float arrays; limited compressibility |
| ML checkpoints | .ckpt, .pt, .pth | Zstd Fast | 5–20% | Training weights |
| Text / Code / Data | TXT, JSON, XML, YAML, TOML, CSV | Brotli Default | 50–75% | Best for structured text |

> **Average across a mixed media project: ~30–46% storage reduction.** Results vary by content — text-heavy and 3D-heavy projects save more, video-heavy projects less.

### Comparison with Competitors

> **See [comparison.md](comparison.md) for the full evidence-based comparison with storage measurements, throughput benchmarks, and pricing analysis.**

| Feature | **Takewhale** | **Git LFS** | **Perforce** | **HF Xet** | **Diversion** |
|---------|:----------:|:---------:|:----------:|:--------:|:-----------:|
| **Architecture** | Native VCS + chunking | Git extension + external store | Centralized VCS | Cloud CDC store | Cloud LFS+delta |
| **Install Complexity** | Single binary | Git + LFS + server | Server + client + license | Cloud only | Cloud only |
| **Content-Defined Chunking** | ✅ FastCDC | ❌ | ❌ | ✅ Gearhash | ❌ LFS-based |
| **Chunk-level Deduplication** | ✅ BLAKE3 CAS | ❌ | File-level only | ✅ BLAKE3 | Partial |
| **Binary Delta** | ✅ Per-chunk zstd dict | ❌ | RCS file-level | ✅ Implicit | ✅ Delta sync |
| **Built-in Compression** | ✅ Zstd+Brotli Smart | ❌ | ❌ | ❌ | ❌ |
| **Storage Savings (validated)** | **26.3–26.5%** (614 tests, AWS/Azure/GCS) | 0% extra | 0–5% RCS | Not published | Not published |
| **Self-Hosted** | ✅ Primary mode | ✅ LFS server | ✅ Primary | ❌ Cloud-only | ❌ Cloud-only |
| **Cloud Backends** | S3, Azure, GCS, MinIO, B2 | Any LFS server | None native | HF Hub only | Proprietary |
| **Offline Commits** | ✅ | ✅ (Git) | ❌ | ❌ | Not documented |
| **Branching Cost** | ✅ Instant ref-based | ✅ (Git) | ⚠️ Copy-based | N/A | N/A |
| **File Locking** | ✅ Server-enforced (`lock create/unlock/list`, push-time enforcement) | ✅ | ✅ | ❌ | Not documented |
| **Max File Size** | No limit (u64) | 5 GB (GitHub.com) | No limit | No limit | No limit |
| **Price** | **Free (BUSL-1.1)** | Free + server | Free ≤5; $39/user/mo | Free tier + Enterprise | Beta TBD |

**Storage comparison for 100 MB binary file × 2 versions:**

| Tool | Storage Used | How |
|------|------------|-----|
| **Takewhale** | ~75–80 MB | CDC + per-chunk delta; only changed chunks stored |
| Git LFS | 200 MB | 2 full copies, no dedup |
| Perforce | 110–120 MB | File-level RCS delta (binary limited) |
| HF Xet | Not published | CDC + BLAKE3 (cloud-only; no on-prem option) |

### Storage Reduction: Two Complementary Mechanisms

Takewhale achieves storage savings through two distinct layers that work together on every chunk:

```mermaid
flowchart TD
    A["New chunk"] --> B{"BLAKE3 CAS hit?"}
    B -->|"Yes"| C["Free dedup — 0 bytes stored"]
    B -->|"No"| D["SimilarityDetector"]
    D --> E{"Similar chunk found?<br/>(type-aware threshold)"}
    E -->|"Yes"| F["Delta encode<br/>(base + zstd-dict diff)"]
    E -->|"No"| G["Compress + store full"]
```

#### Layer 1 — Exact Deduplication (CAS)

BLAKE3 content-addressing means identical chunks are stored only once, no matter how many files, commits, or branches reference them. Before storing any chunk, the ODB checks `storage.exists(blake3_key)` — a hit skips the write entirely.

| Scenario | Validated Result | How |
|----------|-----------------|-----|
| Exact duplicate file (506 KB JPEG) | **99.9% savings** (0.7 KB stored vs 506 KB) | Full-object CAS hit |
| 3× identical 5 MB MP4 | **66% savings** | 1 copy stored, 2 zero-cost refs |
| 2× identical 72 MB PSD | **68% savings** | Chunk-level CAS across both files |
| Small edit to large file | **70–95% chunk reuse** | Unchanged CDC chunks → CAS hit; only edited chunks are new |
| Same asset across N team members | ~(N−1)/N savings | Single stored object, N refs |
| Completely different content | 0% dedup | No shared chunks; compression only |

> **CDC + CAS synergy**: Content-defined chunking (FastCDC) splits files at natural boundaries. When you version a large file, only the chunks that actually changed produce new BLAKE3 hashes — all unchanged chunks are free CAS hits.

#### Layer 2 — Similarity-Based Delta Compression

For chunks that are new (no CAS hit) but *similar* to a previously stored chunk, the `SimilarityDetector` samples 10 × 1 KB windows per object using FNV-1a hashing and scores candidates. If the similarity score meets the type-aware threshold, the chunk is stored as a **delta** (base OID + sliding-window diff instructions) rather than a full copy.

```
New chunk → CAS check → miss → SimilarityDetector.find_similar_with_size_ratio()
               ↓                        ↓                          ↓
          hit: free dedup       score ≥ threshold           score < threshold
                              DeltaEncoder.encode()       compress + store full
                              store delta (base + diff)
```

Every chunk is eligible; the thresholds below decide the outcome, not a
size or type gate. Both columns are read straight from
`get_similarity_threshold` and `get_size_ratio_threshold`
(`crates/takewhale-versioning/src/similarity.rs`) — an extension with no arm
of its own falls to the defaults, **0.30 / 0.80**.

| Format | Similarity Threshold | Size Ratio Threshold | Validated Savings |
|--------|---------------------|---------------------|-------------------|
| Code / Markdown / text | 0.85 | 0.80 | **50–75%** |
| JSON / YAML / TOML / XML | 0.95 | 0.80 | **50–75%** |
| JPEG / PNG | 0.70 | 0.80 | ~0% (pre-compressed) |
| WAV / AIFF / MP3 / FLAC | 0.65 | 0.80 | **20–40%** |
| OBJ / FBX / GLTF / GLB (3D) | 0.70 | 0.80 | **20–45%** |
| MP4 / MOV / AVI / MKV (video) | 0.50 | 0.70 | Variable |
| **PSD / PSB**, AI / INDD / EPS / PDF | **0.15** | 0.50 | ~0% (pre-compressed internals) |
| Office (DOCX / XLSX / PPTX / ODT) | 0.20 | 0.60 | Variable |
| Blender, Cinema4D, Unity / prefab | 0.40 | 0.70 | Variable |
| Maya (MA / MB) | 0.50 | 0.70 | Variable |
| DAW projects (PTX / ALS / FLP / Logic) | 0.55 | 0.80 | Variable |
| CAD (DWG / DXF) | 0.45 | 0.80 | Variable |
| Houdini, Unreal (UASSET / UMAP) | 0.35 | 0.70 | Variable |
| NLE projects (DRP / FCPBUNDLE / AVB) | 0.25 | 0.60 | Variable |
| ML weights (safetensors / GGUF / GGML) | 0.15 | 0.50 | Variable |
| SVG, STL, PLY, ZIP, anything else | 0.30 *(default)* | 0.80 | Varies by content |

> **PSD is not an image, for this purpose.** It sits at 0.15 with the PDF
> containers, not at 0.70 with JPEG/PNG — a layered container with embedded
> compressed streams is structurally closer to an `.ai` file than to a flat
> raster. An earlier revision of this table listed PSD at 0.70 and grouped
> `EPS` with `SVG` and `OBJ` with `STL`, none of which matches the code.
| JPEG / PNG / ZIP | ❌ Never | — | — | Not eligible |

**Delta chain cap**: depth 10 maximum. Prevents read-amplification — at depth 10 the next delta is taken against the chain's root (a full chunk), so the chain restarts at depth 1.

**Real-world storage observations:**
- 329 MB AI (2 versions) → 248 MB stored — **25% saved**, 27 delta + 62 full chunks
- 144 MB mixed dataset → 100 MB stored — **31% saved** (69% storage ratio)
- 3 versioned 506 KB JPEGs: v1 = 496 KB, v2 = +536 KB new, v3 (exact dup of v1) = **+0.7 KB only** (CAS hit)

### Scalability (TB+ Architecture)

Takewhale is **designed for terabyte-scale files**:

| Component | Limit | Evidence |
|-----------|-------|----------|
| **File Size** | 18 exabytes | u64 offset addressing |
| **Chunk Count** | ~2.25 billion | u32 chunk index |
| **Memory** | O(chunk_size) | Streaming I/O |
| **Storage** | Unlimited | S3/cloud backends |

**Tested**: up to 19.25 GiB single file
**Designed for**: TB+ with adaptive 8MB chunks for >100GB files

---

## Configuration

A repository is configured by one file: `.takewhale/config.toml`, written by
`takewhale init`. Storage backend and credentials both live there.

```toml
# .takewhale/config.toml
[storage]
backend = "s3"                     # filesystem | s3 | azure | gcs
bucket = "my-takewhale-bucket"
region = "us-east-1"
access_key_id = "AKIA..."
secret_access_key = "..."
# endpoint = "http://localhost:9000"   # for MinIO / S3-compatible services
```

**There is no environment-variable path for storage settings on the client**, and no
IAM-role or `aws configure` auto-detection — the keys above are read from this
file and passed straight to the backend, which rejects an empty key. Automation
holding credentials in the environment should render them into `config.toml`;
exporting them has no effect. Because secrets sit on disk, treat this file as a
secret (Takewhale warns on Unix if it is world-readable).
The one exception is the server: `takewhale-server` reads `TAKEWHALE_S3_ACCESS_KEY_ID` and `TAKEWHALE_S3_SECRET_ACCESS_KEY` for S3-compatible storage (they win over the file). The client still reads storage keys from `config.toml` only.

Compression needs no configuration: `SmartCompressor` picks algorithm and level
from the file type on its own.

**See [CONFIGURATION.md](./CONFIGURATION.md) for every key, per backend, and
[DEVELOPMENT_GUIDE.md](DEVELOPMENT_GUIDE.md) for end-to-end setup.**

---

## Documentation

### Guides
- **[SETUP.md](./SETUP.md)** - Setup guide for client + server
- **[CONFIGURATION.md](./CONFIGURATION.md)** - Complete client + server configuration reference
- **[DEVELOPMENT_GUIDE.md](DEVELOPMENT_GUIDE.md)** - Complete setup for local, MinIO, AWS, Azure, GCS
- **[ARCHITECTURE.md](ARCHITECTURE.md)** - Project Architecture
- **[comparison.md](comparison.md)** - Evidence-based comparison with Git LFS, Perforce, HF Xet, DVC, Diversion, and 6 other tools


### Examples
- Configuration examples: `crates/takewhale-config/examples/`
- Docker configs: `Dockerfile`, `docker-compose*.yml` (repo root)
- Integration tests: `crates/*/tests/`, QA suite: `dev-tests/qa-suite/`

---

## Development

### Prerequisites

- **Rust**: 1.97+ (MSRV — check with `rustc --version`)
- **OS**: Linux, macOS or Windows
- **Tools**: cargo, git

### Building

```bash
# Debug build (faster compilation)
cargo build

# Release build (optimized)
cargo build --release

# Build the server without TLS (TLS is on by default)
cargo build -p takewhale-server --no-default-features
```

### Testing

```bash
# Run all tests (uses memory-optimized settings via .cargo/config.toml)
cargo test --workspace

# Limit threads for memory-constrained systems
cargo test --workspace -- --test-threads=2

# Run tests with logging
RUST_LOG=debug cargo test -- --nocapture

# Run ignored tests (large file tests, memory-intensive)
cargo test --workspace -- --ignored
```

#### Test Organization

| Crate | Test File | Coverage |
|-------|-----------|----------|
| **takewhale-cli** | `tests/*.rs` | 20+ test files: init, add, commit, branch, merge, etc. |
| **takewhale-metrics** | `tests/metrics_test.rs` | Registry, dedup, compression, cache metrics |
| **takewhale-security** | `tests/security_test.rs` | Encryption, KDF, audit logging |
| **takewhale-compression** | `tests/proptest_compression.rs` | Property-based compression roundtrip |
| **takewhale-versioning** | `tests/proptest_odb.rs` | Property-based ODB operations |
| **takewhale-storage** | `tests/*.rs` | S3, Azure, GCS, MinIO backends |

#### E2E Tests

```bash
# Run comprehensive E2E suite
cargo test -p takewhale-cli --test comprehensive_e2e_tests

# Run large file tests (requires test files)
cargo test -p takewhale-cli --test large_file_test -- --ignored

# Run performance benchmarks
cargo test -p takewhale-cli --test performance_benchmark_test -- --ignored
```

#### Crate-Specific Tests

```bash
# Test individual crates
cargo test -p takewhale-metrics
cargo test -p takewhale-security
cargo test -p takewhale-compression
cargo test -p takewhale-versioning
cargo test -p takewhale-storage
```


### Code Quality

```bash
# Format code
cargo fmt

# Lint
cargo clippy

# Check compilation
cargo check
```

---

## Platform Support

| Platform | Architecture | Status | Notes |
|----------|--------------|--------|-------|
| **Linux** | x86_64 | ✅ Supported | Primary development platform |
| **Linux** | aarch64 | ✅ Supported | ARM64 support |
| **macOS** | x86_64 | ✅ Supported | Intel Macs |
| **macOS** | Apple Silicon | ✅ Supported | M1/M2/M3 |
| **Windows** | x86_64 | ✅ Supported | Native Windows binary; WSL2 also works |
| **Windows** | ARM64 | ⬜ Build from source | No release binary; `cross-rs` has no Windows target. See `book/src/installation/windows-arm64.md` |

---

## Production Deployment

### Server Deployment

```bash
# Build release binary
cargo build --release

# Copy binary to production
scp target/release/takewhale-server user@server:/opt/takewhale/

# Run as systemd service
sudo systemctl enable takewhale-server
sudo systemctl start takewhale-server
```

### Configuration Checklist

- [ ] Choose storage backend (S3, Azure, GCS, MinIO)
- [ ] Configure credentials (environment variables or config file)
- [ ] Enable HTTPS/TLS for production
- [ ] Set up authentication (JWT or API keys)
- [ ] Configure rate limiting
- [ ] Set up monitoring and logging
- [ ] Test backup and recovery procedures

**See [DEVELOPMENT_GUIDE.md § Production Deployment](DEVELOPMENT_GUIDE.md#production-deployment-checklist) for complete checklist.**

---

## Contributing

We welcome contributions! Please see [CONTRIBUTING.md](CONTRIBUTING.md) for details.

### Development Workflow

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/amazing-feature`)
3. Make your changes
4. Run tests (`cargo test`)
5. Commit changes (`git commit -m 'Add amazing feature'`)
6. Push to branch (`git push origin feature/amazing-feature`)
7. Open a Pull Request

### Code Standards

- Follow Rust best practices (rustfmt, clippy)
- Write tests for new features
- Update documentation
- Keep the compat fixture (`dev-tests/qa-suite` 02_compat) green; regenerate it in the same commit when a format change is intended
- Add entries to CHANGELOG.md

---

## Troubleshooting

### Common Issues

**"Binary not found"**
```bash
# Solution: Build the project
cargo build --release
ls -lh target/release/takewhale
```

**"MinIO connection failed"**
```bash
# Check MinIO status
docker ps | grep minio
curl http://localhost:9000/minio/health/live

# Restart if needed
docker restart takewhale-minio
```

**"AWS S3 access denied"**
```bash
# Verify credentials
aws sts get-caller-identity
aws s3 ls s3://my-bucket/

# Check IAM permissions
aws iam get-user-policy --user-name takewhale-user --policy-name TakewhaleS3Policy
```

**"Could not fetch latest version" during install**
```bash
# The /releases/latest API returns 404 when only pre-releases exist.
# Pass the version explicitly:
VERSION=0.8.0-rc.1 curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh

# Or on Windows PowerShell:
iwr -UseBasicParsing https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.ps1 | iex
```

**See [DEVELOPMENT_GUIDE.md § Troubleshooting](DEVELOPMENT_GUIDE.md#troubleshooting) for complete guide.**

---

## License

Takewhale is **source available** under the
**[Business Source License 1.1](LICENSE)**.

- ✅ **Free for production use by small organisations**: fewer than 10 people,
  under USD 250,000 annual revenue and under USD 1M of equity funding;
  educational institutions, non-profits and open-source projects always
  qualify (larger organisations need a Team or Enterprise licence, see
  [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md))
- ✅ Evaluation, pilots, testing and other non-production use are free for everyone
- ✅ Read, modify, fork and self-host freely
- ✅ Each release converts to **AGPL-3.0-or-later four years after publication**
- ⚠️ Offering Takewhale *to third parties* as a hosted, managed or
  software-as-a-service offering requires a
  [commercial licence](LICENSE-COMMERCIAL.md)

Not open source in the OSI sense — the competing-service restriction is a
field-of-use limit, which the Open Source Definition does not permit. See
[LICENSE](LICENSE) for the governing terms, [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md)
for what needs a commercial licence, and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)
for dependency attribution.

---

## Acknowledgments

Built with the modern Rust ecosystem:

- [Tokio](https://tokio.rs/) - Async runtime
- [Clap](https://docs.rs/clap/) - CLI framework
- [Serde](https://serde.rs/) - Serialization
- [Tracing](https://tokio.rs/tokio/topics/tracing) - Observability
- [AWS SDK](https://github.com/awslabs/aws-sdk-rust) - S3 integration
- [Azure SDK](https://github.com/azure/azure-sdk-for-rust) - Blob storage
- [zstd](https://github.com/facebook/zstd) - Fast compression

Special thanks to:
- Rust community for excellent tooling
- Contributors and testers
- Open-source maintainers

---

## Support

- **Documentation**: [DEVELOPMENT_GUIDE.md](DEVELOPMENT_GUIDE.md)
- **Issues**: [GitHub Issues](https://github.com/winnyboy5/takewhale-core/issues)
- **Discussions**: [GitHub Discussions](https://github.com/winnyboy5/takewhale-core/discussions)

---

## Statistics

- **Lines of Code**: 157,000+ lines of Rust (215 source files across 13 crates); 217,000+ across 389 files including tests and examples (git ls-files, 2026-11-19)
- **Features**: 100% complete (all P0–P3 items from the rc.3 feature-completeness sprint — see disambiguation note above)
- **Test Coverage**: **full workspace suite green at HEAD** (2026-11-19), Vitest 531/531; 262 QA-campaign gates per run across all five backends — 261 pass, 0 fail, 1 skip, and the skipped A8 passes when run elevated (2026-10-20); **614/614 deep-tests** across MinIO, AWS S3, Azure Blob, GCS (validated 2026-06-02)
- **Staging Throughput**: 25–240 MB/s for small files; 2.8–5.2 MB/s for chunked large files (WAV/PSD/GLB)
- **Network Throughput**: 134–267 MB/s push (local server, pack negotiation); WAN-bound on cloud backends
- **Storage Savings**: **26.3–26.5%** validated on AWS, Azure and GCS (June 2026); ~30% average across mixed media projects
- **Stability**: 0 crashes, 0 data corruption across all validated test runs
- **File Formats**: 70+ extensions (video, audio, image, 3D, DCC, ML, game engines, office)
- **Server Endpoints**: 54 routes — 35 repo/health + 19 auth and admin
- **Platforms**: Linux (x86_64 + ARM64), macOS (Intel + Apple Silicon), Windows (x86_64)

---

**Made with 🦀 and ❤️ by Aswin Krishnamoorthy**

**Status**: Release Candidate | **Version**: v0.8.0-rc.1 | **Updated**: December 1, 2026 | **Cloud-Validated**: QA campaigns `20261201-ga-080rc1-12` and `-13` 329 pass, 0 failures, 1 skip each; live desktop campaign `qalive-080rc1-2` 85 / 85 ✅
