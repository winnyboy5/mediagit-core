# Takewhale-Core Development Guide
**Version**: 0.3.0-rc.5
**Last Updated**: July 18, 2026

A guide for people building Takewhale itself: repo layout, local build/test loop,
debugging client-server flows, and where to look when something breaks in dev.

**Looking for install/deploy or the config reference instead?**
- Installing binaries, provisioning a server, backend setup (S3/Azure/GCS/MinIO), production deployment → **SETUP.md**
- Full client/server config file and env-var reference → **CONFIGURATION.md**

---

## 📋 Table of Contents

1. [Understanding Takewhale Architecture](#understanding-takewhale-architecture)
2. [Prerequisites](#prerequisites)
3. [Quick Start](#quick-start)
4. [Local Development Setup](#local-development-setup)
5. [Project Structure](#project-structure)
6. [Client-Server Workflows](#client-server-workflows)
7. [File Locking](#file-locking)
8. [Auth State](#auth-state)
9. [Testing](#testing)
10. [Desktop App Development](#desktop-app-development)
11. [Troubleshooting](#troubleshooting)
12. [Performance Tuning](#performance-tuning)
13. [Quick Reference](#quick-reference)
14. [Project Maintenance](#project-maintenance)

---

## Understanding Takewhale Architecture

### Two Usage Modes

Takewhale can be used in **two different modes** depending on your needs:

#### Mode 1: Standalone (Local-Only)
**Perfect for**: Single developer, local versioning, experimenting

```mermaid
flowchart TD
    CLI["takewhale CLI"]
    META[".takewhale/<br/>refs, HEAD, index, config"]
    OBJ[".takewhale/objects/(namespace)/<br/>chunks, manifests, packs"]
    CLI --> META
    CLI --> OBJ
```

**What you need**: `takewhale` binary only — no server, no network.

**What you can do**: `init`, `add`, `commit`, `status`, `log`, and all other
local-only commands.

#### Mode 2: Client-Server (Collaborative)
**Perfect for**: Teams, remote backups, collaboration

```mermaid
flowchart LR
    CLI["takewhale CLI"]
    SRV["takewhale-server<br/>refs, auth, presigning"]
    BUCKET[("Object store<br/>S3 · Azure · GCS · MinIO")]

    CLI -->|"control plane:<br/>refs, negotiation,<br/>ask for presigned URLs"| SRV
    SRV -.->|"repo metadata"| BUCKET
    CLI ==>|"data plane: chunk and pack<br/>bytes go DIRECT via presigned URL"| BUCKET
    CLI -->|"proxy fallback when the backend<br/>cannot presign, or a URL 404s"| SRV
```

The heavy arrow is the point: **media bytes do not flow through the server.**
The client asks the server for a presigned URL and then transfers straight to
the bucket, so the server stays a small control plane rather than a bandwidth
bottleneck. It only proxies the data when a backend cannot sign a URL.

**What you need**: `takewhale` (client) + a running `takewhale-server` + network.

**What you can do**: Everything from Mode 1, plus `push`, `pull`, `clone`, `fetch`.

### Storage Architecture

Takewhale uses **two separate storage locations**:

1. **Repository metadata** (`.takewhale/`) — commits, branches, refs, config.
   Always local to the machine running the CLI.
2. **Object storage backend** (configurable) — the actual chunked/compressed/
   deduplicated file content. Local filesystem by default; can be S3, Azure
   Blob, GCS, or MinIO on the server side. See **SETUP.md** for backend setup.

### Key Differences from Git

| Aspect | Git | Takewhale |
|--------|-----|----------|
| **Optimized for** | Text/code | Large media files |
| **Metadata** | `.git/` directory | `.takewhale/` directory |
| **Object storage** | Inside `.git/objects/` | Separate backend (configurable) |
| **Deduplication** | File-level | Chunk-level (CDC) |
| **Compression** | zlib | zstd/brotli/zlib (content-aware) |
| **Hashing** | SHA-1/SHA-256 | BLAKE3 |
| **Max file size** | ~100MB practical | Multi-GB supported |

---

## Prerequisites

### System Requirements
- **OS**: Linux, macOS, Windows (native or WSL2)
- **Rust**: 1.97+ (pinned in `Cargo.toml` `[workspace.package].rust-version` — check with `rustc --version`)
- **CPU**: 2+ cores
- **RAM**: 8GB minimum (use `RUST_TEST_THREADS=2`), 16GB+ recommended (default parallel tests)
- **Disk**: 10GB+ free space

### Required Tools

```bash
# Install Rust (if not already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source $HOME/.cargo/env

# Verify installation
rustc --version  # Must be 1.97 or higher
cargo --version

# Ubuntu/Debian build essentials
sudo apt-get update && sudo apt-get install -y build-essential pkg-config libssl-dev

# macOS
xcode-select --install

# Dev tools
cargo install cargo-watch    # Auto-rebuild on file changes
cargo install cargo-nextest  # Fast test runner (optional, better memory isolation)
```

Docker (for local MinIO), AWS/Azure/GCS CLIs are only needed if you're testing
against a specific cloud backend — see **SETUP.md**.

---

## Quick Start

**New to the codebase?** Get a working build and a local commit in a few minutes:

```bash
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core
cargo build   # debug build, 5-10 minutes on first build

# Verify both binaries exist
ls -lh target/debug/takewhale
ls -lh target/debug/takewhale-server

# Local-only workflow (no server needed)
cd /path/to/your/project
../takewhale-core/target/debug/takewhale init
../takewhale-core/target/debug/takewhale add your-file.psd
../takewhale-core/target/debug/takewhale commit -m "First commit"
```

For a client-server loop against a local server, see [Client-Server
Workflows](#client-server-workflows) below. For provisioning a real backend
(S3/Azure/GCS/MinIO) or a production deployment, see **SETUP.md**.

---

## Local Development Setup

### 1. Clone and Build

```bash
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core

# Development build (recommended for day-to-day work)
cargo build
# Creates target/debug/takewhale and target/debug/takewhale-server

# Release build (optimized, for perf work or production)
cargo build --release
```

**TLS feature flag**: TLS support is enabled by default via the
`takewhale-server` crate's `tls` feature (`default = ["tls"]` in
`crates/takewhale-server/Cargo.toml`, which pulls in `takewhale-security/tls`).
To build without it:

```bash
cargo build --no-default-features
```

### 2. Verify Build

```bash
./target/debug/takewhale --version
# Should output: takewhale 0.3.0-rc.5

./target/debug/takewhale-server --help
```

### 3. Run Tests

```bash
# Memory-constrained machines: limit threads (see Troubleshooting below)
RUST_TEST_THREADS=2 cargo test --workspace

# High-RAM machines (default: one thread per CPU)
cargo test --workspace

# One suite
cargo test --test cli_add_test

# With output
cargo test --workspace -- --nocapture

# nextest (if installed)
cargo nextest run
```

> **Memory note**: `cargo test` defaults to one thread per logical CPU. Each
> thread spawns a full takewhale process with its own Moka cache, parallel
> chunk workers, and file buffers — on 8-core machines this can peak at
> **8–16 GB RAM**. Use `RUST_TEST_THREADS=2` to stay under 4 GB. See
> [Troubleshooting → Tests consuming too much RAM](#tests-consuming-too-much-ram).

#### Low-Memory Build Tips (≤ 8 GB RAM)

```bash
export CARGO_BUILD_JOBS=1   # One linker at a time — safest
export RUST_TEST_THREADS=1  # Or =2 for a middle ground

# Build/test only the crate you're touching
cargo build -p takewhale-cli
cargo test  -p takewhale-config
```

On Windows, `.cargo/config.toml` already sets `/INCREMENTAL:NO`, which halves
peak link-step RAM.

### 4. Local Backend Services (Docker Compose)

Three compose files at the repo root cover different jobs — none of them run
in CI except the third:

- **`docker-compose.yml`** — full local dev stack (MinIO/Silo, Azurite, a
  fake-GCS server, optionally LocalStack). Driven by
  `scripts/start-test-services.sh` and `scripts/stop-test-services.sh`.
  Use this when you want all four cloud backends available locally at once,
  e.g. to run `cargo test test_s3_backend test_azure_backend
  test_gcs_backend` against real emulators instead of mocks.
  ```bash
  scripts/start-test-services.sh
  # ...run tests...
  scripts/stop-test-services.sh --clean   # also drops volumes
  ```
- **`docker-compose.minio.yml`** — a single pinned MinIO-compatible backend
  (see [SETUP.md → Local MinIO for backend testing](SETUP.md)). Exists
  specifically for the QA suite's A7 backend-outage drill
  (`dev-tests/qa-suite/scripts/07_abuse.ps1`), which needs a stable,
  version-pinned MinIO it can stop and restart by container name mid-run.
- **`docker-compose.test.yml`** — CI's integration-test services; started and
  torn down by `.github/workflows/ci.yml`. Not meant to be run manually for
  day-to-day dev work — use `docker-compose.yml` for that instead.

### 5. Local Dev Server Harness

`dev-tests/dev-server/` and `dev-tests/dev-client/` are gitignored
(`dev-tests/*` in `.gitignore`), so a fresh clone has neither. They are scratch
directories a maintainer accumulates locally; nothing about their layout is
guaranteed, and any port or filename this guide quoted for them would be one
machine's setup rather than a fact about the project. Build your own instead —
**SETUP.md → Run the dev harness** has the steps, and the checked-in
`crates/takewhale-server/takewhale-server.example.toml` plus the five per-backend
`[storage]` configs under `dev-tests/qa-suite/config/backends/` are the
references that do ship.

### 6. Pre-Commit Hooks

We use **[husky-rs](https://github.com/pplmx/husky-rs)** (pure Rust) for Git
hooks: `cargo fmt --check`, `cargo clippy`, license header check, a >5MB file
guard, conflict-marker check, and conventional-commit message validation.
Hooks auto-install on `cargo build`.

```bash
git commit --no-verify     # bypass hooks for a WIP commit
NO_HUSKY_HOOKS=1 cargo build  # skip hook installation (e.g. in CI)
```

If hooks fail to execute at all (`cannot exec '.husky/pre-commit'`), see
[Troubleshooting → Git hooks not executing](#git-hooks-not-executing).

---

## Project Structure

```
takewhale-core/
├── crates/                    # 13 workspace members (see below)
├── dev-tests/                 # Manual/integration test harnesses (qa-suite, dev-server, deep-tests, compat-fixture)
├── docs/                      # gitignored, local-only working notes (not in a fresh clone)
├── book/                      # mdBook documentation source
├── target/                    # Build artifacts
│   ├── debug/                 # takewhale, takewhale-server (dev builds)
│   └── release/               # Optimized binaries
└── Cargo.toml                 # Root workspace config
```

There is no top-level `tests/` directory of integration tests — integration
and manual test harnesses live under `dev-tests/`, and each crate has its own
`crates/<crate>/tests/` for `cargo test` integration tests.

### Workspace Crates

| Crate | Purpose |
|-------|---------|
| `takewhale-cli` | Version control CLI purpose-built for media files (the `takewhale` binary) |
| `takewhale-server` | Axum REST API server for Takewhale repositories (the `takewhale-server` binary) |
| `takewhale-versioning` | Core VCS engine: ODB, refs, commits, trees, and packs |
| `takewhale-storage` | Unified async storage backend trait and implementations (filesystem/S3/Azure/GCS) |
| `takewhale-protocol` | Network push/pull/clone protocol implementation |
| `takewhale-security` | Authentication, encryption, and audit trail |
| `takewhale-compression` | Content-aware compression engine for media objects |
| `takewhale-media` | Media metadata extraction and merge strategies |
| `takewhale-config` | Configuration management system for Takewhale Core |
| `takewhale-observability` | Structured logging and observability for Takewhale |
| `takewhale-metrics` | Prometheus metrics and performance monitoring for Takewhale |
| `takewhale-test-utils` | Shared test utilities for Takewhale crates |
| `takewhale-desktop` | Tauri 2 desktop app shell that runs the `takewhale` CLI with `--machine` (frontend in `ui/`) |

---

## Client-Server Workflows

Use this section for local debugging loops against a server. For provisioning
a real backend or a production server, see **SETUP.md**; for the full config
reference, see **CONFIGURATION.md**.

### Start a Local Server

```bash
# Terminal 1
cd takewhale-core
./target/debug/takewhale-server
# Wait for "Server listening on http://127.0.0.1:3000"

# Or against the dev-server harness (port 5000, pre-wired repos/auth dirs):
./target/debug/takewhale-server --config dev-tests/dev-server/takewhale-server.toml
```

### Basic Push/Pull/Clone Loop

```bash
# Terminal 2
cd /path/to/your/project
../takewhale-core/target/debug/takewhale init
../takewhale-core/target/debug/takewhale remote add origin http://localhost:3000/my-project
../takewhale-core/target/debug/takewhale add your-file.psd
../takewhale-core/target/debug/takewhale commit -m "First commit"
../takewhale-core/target/debug/takewhale push origin main

# Pull changes
../takewhale-core/target/debug/takewhale pull origin main

# Clone
../takewhale-core/target/debug/takewhale clone http://localhost:3000/my-project
```

### Debugging Transfers

Push and pull use a pipelined transfer engine with two advanced modes worth
knowing when debugging slow or failing transfers:

- **Presigned-URL transfer**: for S3/MinIO/Azure backends the server issues
  short-lived presigned URLs so chunk data travels direct client ↔ cloud
  without proxying through the server process. GCS falls back to
  server-proxy when SA-key signing is unavailable (see **SETUP.md** GCS
  section for why).
- **Cloud packs**: chunks are bundled into pack objects on push, cutting S3
  API call count drastically and speeding up clone on small-chunk repos.

To see which path is active, run the server with storage-level logs:

```bash
RUST_LOG=takewhale_server=info,takewhale_storage=info ./target/debug/takewhale-server
```

Design details live in `ARCHITECTURE.md`.

### Branch Lifecycle & Maintenance

```bash
# Create and push a feature branch
takewhale branch create feature/new-asset
takewhale push -u origin feature/new-asset

# Work, commit, push
takewhale add *.psd
takewhale commit -m "Add new assets"
takewhale push

# After merge, delete the remote branch
takewhale push origin --delete feature/new-asset
takewhale branch delete -r origin/feature/new-asset

# Reclaim storage from orphaned chunks/manifests
takewhale gc
takewhale gc --dry-run --verbose  # Preview
```

> `push --delete` cannot delete the branch currently checked out on the
> remote (HEAD protection) — deleting `main` while it's active is rejected.

---

## File Locking

Takewhale supports server-enforced exclusive file locking so two people can't
both edit the same binary asset unnoticed. Implementation:
`crates/takewhale-server/src/locks.rs` (lock records, path normalization,
push-side enforcement) and `crates/takewhale-cli/src/commands/lock.rs`
(`lock create` / `lock unlock` / `lock list` subcommands).

Enforcement compares the tree paths touched by a push against active locks
held by other users; a push touching a path locked by someone else is
rejected. Debugging tips:

- `TAKEWHALE_LOCKS_ENFORCE=0` disables enforcement entirely (fail-open) — set
  this if you need to reproduce pre-locking behavior or unblock a stuck test.
- Lock state is server-side; check `locks.rs` for how paths are normalized
  before comparison if a lock isn't matching the push you expect it to.

---

## Auth State

For debugging auth issues on a dev server, know where the state lives:

- **Location**: `ServerConfig::auth_store_dir` if explicitly set, otherwise a
  sibling `auth/` directory next to `repos_dir` (see
  `crates/takewhale-server/src/config.rs::resolved_auth_store_dir`).
- **Files**: `users.jsonl`, `api_keys.jsonl`, `grants.jsonl` — one JSON object
  per line, loaded on server start via `AuthService`, `ApiKeyAuth`, and
  `GrantsStore` respectively (`crates/takewhale-server/src/state.rs`).
- **Ephemeral test servers**: set `TAKEWHALE_AUTH_PERSIST=0` to skip writing
  these files to disk entirely — useful in `cargo test` and CI where you
  don't want auth state to leak between runs (see
  `crates/takewhale-security/src/auth/apikey.rs`).

### Client Credential Resolution

Client-side credential lookup for talking to a remote (used by `fetch`,
`pull`, `push`, `clone`, `download`, `lock`) follows this precedence, in
`crates/takewhale-cli/src/repo.rs::resolve_credentials_tiered` (repo.rs:311):

1. Env var `TAKEWHALE_TOKEN` (bearer token)
2. Env var `TAKEWHALE_API_KEY`
3. Per-remote config: `remotes.<name>.token` / `remotes.<name>.api_key` in
   `.takewhale/config.toml` (`token` wins if both are set)
4. OS keychain (skipped if `TAKEWHALE_NO_KEYRING` is set)

The config tier outranks the keychain (I11) — an explicitly configured
token is the operator's stated intent and must beat an opaque write-cache.

There is no `TAKEWHALE_AUTH_TOKEN` env var or top-level `auth_token` config
key — those don't exist in the codebase; use the precedence above instead.

---

## Testing

```bash
# Full workspace (limit threads to avoid OOM — see Troubleshooting)
RUST_TEST_THREADS=2 cargo test --workspace

# Specific backend tests
cargo test test_s3_backend
cargo test test_azure_backend
cargo test test_gcs_backend

# With logging
RUST_LOG=debug cargo test --workspace -- --nocapture

# Lint (must pass with zero warnings — CI runs this exact command)
cargo clippy --workspace --all-targets --all-features -- -D warnings

# Format check
cargo fmt --check
```

### QA Suite

For end-to-end scenario testing beyond `cargo test` (personas, economics,
branching, remote, abuse, perf), use the harness at `dev-tests/qa-suite/`:

```powershell
powershell -ExecutionPolicy Bypass -File dev-tests\qa-suite\scripts\run_all.ps1
```

It's organized as numbered phases (`01_preflight`, `02_matrix`,
`03_persona_*`, `04_economics`, `05_branching`, `06_remote`, `07_abuse`,
`08_perf`, `09_report`, plus the opt-in phases `10_scale` through `17_desktop_killsafety`; see the QA suite README and `run_all.ps1`) with env knobs in `campaign_env.ps1`.

### Benchmarks

```bash
cargo bench
cargo bench --bench cache_bench
cargo bench --bench odb_bench
```

---

## Desktop app development

The desktop app is `crates/takewhale-desktop` (Tauri 2 shell) plus `ui/` (Vue 3,
Vite, Pinia, Reka UI). Design and process model: [ARCHITECTURE.md](ARCHITECTURE.md#desktop-app).

### Prerequisites

- Node 22+ and pnpm (`ui/package.json` `engines.node` is `>=22`).
- WebView2 runtime (Windows; preinstalled on Windows 11).
- Rust as above. The bundle target is NSIS (`tauri.conf.json`).

```powershell
pnpm --dir ui install
```

### Run

The app finds the CLI as `takewhale(.exe)` next to its own executable, or at
`TAKEWHALE_DESKTOP_CLI` if set. A debug run needs a debug CLI built first:

```powershell
cargo build -p takewhale-cli
pnpm --dir ui dev                      # frontend alone at http://localhost:5173
pnpm --dir ui tauri dev                # full app; tauri.conf.json starts `pnpm dev` itself
```

`tauri dev` runs from `crates/takewhale-desktop`, where `tauri.conf.json` lives;
if the `tauri` script cannot find it, run `cargo tauri dev` there instead.

### Build a local installer

The NSIS installer bundles the CLI as a sidecar named for the target triple.
Build the debug CLI, stage it, then run Tauri from `crates/takewhale-desktop`:

```powershell
cargo build -p takewhale-cli
New-Item -ItemType Directory -Force crates/takewhale-desktop/binaries | Out-Null
Copy-Item target/debug/takewhale.exe crates/takewhale-desktop/binaries/takewhale-x86_64-pc-windows-msvc.exe
cd crates/takewhale-desktop
../../ui/node_modules/.bin/tauri build --debug --bundles nsis --config tauri.bundle.conf.json
```

`tauri.bundle.conf.json` is merged only here, which is why plain `cargo`
builds and tests need no staged binary. `binaries/` is gitignored. CI does the
same with a release CLI in `.github/workflows/desktop-release.yml`.

### Regenerate TypeScript types

The `--machine` report structs derive `ts-rs`; `ui/src/api/generated/` is
written by the CLI's tests. Commit the result with the Rust change:

```powershell
cargo test -p takewhale-cli
```

### Tests

```powershell
cargo test -p takewhale-desktop         # engine, argv validation, throttle, cancel registry
pnpm --dir ui test                     # vitest unit tests
pnpm --dir ui typecheck                # vue-tsc
pnpm --dir ui e2e                      # Playwright against the dev server with a mocked backend
pnpm --dir ui e2e:real                 # Playwright against the real app over WebView2 CDP
```

- `e2e` runs with 2 workers and 1 retry: more than two Chromium start-ups at
  once stall on Windows.
- `e2e:real` (1 worker, no retries) starts its own repo, server and app; build
  `takewhale-cli`, `takewhale-server` and `takewhale-desktop` in debug first.

### QA phases

Opt-in phases under `dev-tests/qa-suite/scripts/`:

| Phase | Covers |
|-------|--------|
| `17_desktop.ps1` | `--machine` contract, engine, UI gates, `desktop_spawn_overhead`, `desktop_status_latency` |
| `17_desktop_killsafety.ps1` | kills push, fetch, pull and clone mid-run, then checks the repository |

| Knob | Effect |
|------|--------|
| `TW_QA_DESKTOP_E2E_REAL=1` | also run the `desktop_ui_e2e_real` gate (otherwise SKIP) |
| `TW_QA_DESKTOP_LATENCY_ONLY=1` | only `desktop_exe_machine` and the two timing gates; no cargo, no UI builds |
| `TW_QA_DESKTOP_SPAWN_P95_MS` / `TW_QA_DESKTOP_STATUS_P95_MS` | timing ceilings (defaults 50 / 300) |
| `TW_QA_DESKTOP_RUNS` | timed runs (default 20) |
| `TW_QA_DESKTOP_KILL_OPS` | comma list of ops to kill-test (default `push,fetch,pull,clone`) |
| `TW_QA_DESKTOP_KILLS`, `_KILL_BACKEND`, `_KILL_MB`, `_KILL_SEED` | kills per op (20), backend (`local`), payload MB (24), RNG seed |

A missing pnpm or `node_modules` makes the UI gates SKIP with the reason.

---

## Troubleshooting

### "Binary not found" error

**Problem**: `./target/debug/takewhale: No such file or directory`

**Solution**: `cargo build` first, then `ls -lh target/debug/takewhale` to confirm.

### "Rust version too old" error

**Solution**: `rustup update` — Takewhale requires 1.97+ (see `rust-version`
in root `Cargo.toml`).

### Tests consuming too much RAM

**Problem**: `cargo test --workspace` triggers OOM or swap spikes.

**Root causes**:

| Cause | Impact |
|-------|--------|
| Default thread count = CPU count | Multiplies all other costs |
| Moka cache: 1000-object count limit (not byte-bounded) | Up to GB per ODB on large chunks |
| 3-layer nested parallelism (test × files × chunk workers) | Hundreds of concurrent async tasks |
| `write_chunked_parallel` reads entire file into RAM | 50–500 MB per concurrent test |

**Quick fix**:
```bash
RUST_TEST_THREADS=2 cargo test --workspace
# or
cargo nextest run --workspace --test-threads 2
```

**Memory budget by thread count** (approximate, 8-core machine):

| `--test-threads` | Peak RAM | Suitable for |
|-----------------|----------|--------------|
| 1 | ~1–2 GB | CI, 4 GB machines |
| 2 | ~2–4 GB | 8 GB machines (recommended) |
| 4 | ~4–8 GB | 16 GB machines |
| default (8+) | ~8–16 GB | 32 GB+ machines |

Large/ignored tests are excluded by default (`#[ignore]`); run explicitly
with `cargo test --workspace -- --ignored` (high memory).

### Git hooks not executing

**Problem**: `git commit` fails with `fatal: cannot exec '.husky/pre-commit': No such file or directory`.

Two independent causes, either or both can apply:

**Cause 1 — CRLF line endings.** `core.autocrlf` (Windows default) or
unzipping on Windows turns the shebang into `#!/bin/sh\r`, which the kernel
can't resolve.

```bash
file .husky/pre-commit   # "with CRLF line terminators" if affected
sed -i 's/\r//' .husky/pre-commit .husky/commit-msg
```

**Cause 2 — Missing execute bit.** NTFS/FAT32/some SMB shares/CI artifact
extracts don't preserve the `+x` bit.

```bash
ls -la .husky/   # should show -rwxr-xr-x
chmod +x .husky/pre-commit .husky/commit-msg
git update-index --chmod=+x .husky/pre-commit .husky/commit-msg
```

**Combined one-shot fix**:
```bash
sed -i 's/\r//' .husky/pre-commit .husky/commit-msg
chmod +x        .husky/pre-commit .husky/commit-msg
git update-index --chmod=+x .husky/pre-commit .husky/commit-msg
```

`.gitattributes` enforces `eol=lf` for `.husky/*` to prevent recurrence.

### "Server not responding" error

**Problem**: `takewhale push` fails with connection refused or timeout.

**Solution**: Start `takewhale-server` first — push/pull need a running
server; `init`/`add`/`commit`/`status` don't.

```bash
curl http://localhost:3000/health   # should return {"status":"ok", ...}
```

### Client credentials rejected / auth confusion

See [Auth State](#auth-state) above for where server-side auth state lives
and the client credential precedence — there is no `TAKEWHALE_AUTH_TOKEN` env
var or `auth_token` config key.

### Debug Logging

```bash
export RUST_LOG=debug
./target/debug/takewhale add large-file.mp4

export RUST_LOG=trace   # very verbose
./target/debug/takewhale commit -m "Debug commit"

export RUST_LOG=takewhale_storage=debug,takewhale_versioning=info   # per-module
```

### Getting Help

```bash
./target/debug/takewhale --help
./target/debug/takewhale add --help
./target/debug/takewhale-server --help
```

For cloud-backend-specific issues (MinIO connection, S3 access denied, Azure
auth, GCS permissions), see the Troubleshooting section in **SETUP.md**.

---

## Performance Tuning

For local dev, the defaults are fine. These are the knobs worth knowing when
profiling or debugging throughput locally; the full catalog (all env knobs,
every config key) lives in **env-knobs.md** and **CONFIGURATION.md**.

### Compression (dev iteration speed vs. ratio)

Not adjustable. `SmartCompressor` selects algorithm and level from the file type;
the `[compression]` config section was removed in v0.4.0 because nothing read it.

### Benchmark Instrumentation

```bash
TAKEWHALE_BENCH=1 takewhale push origin main   # emits [bench] throughput summary
```

### Frequently-Used Knobs

| Variable | Default | Tunes |
|----------|---------|-------|
| `TAKEWHALE_UPLOAD_CONCURRENCY` | `32` | Total upload semaphore slots per push |
| `TAKEWHALE_DOWNLOAD_CONCURRENCY` | `32` (24 for pack range reads) | Total chunk downloads during pull/clone |
| `TAKEWHALE_BENCH` | `0` | Set `1` to emit throughput summary after push/pull |
| `TAKEWHALE_HASH_PARALLEL` | `1` (ON) | BLAKE3 tree-parallel mmap hashing for files ≥ 5 MiB (~2.6× faster). Set `0` to force sequential. |
| `RUST_LOG` | — | Module-scoped log levels, see Debug Logging above |

See **env-knobs.md** for the complete list (30+ knobs covering upload/
download concurrency, MPU, range-parallel GET, GCS-specific tuning, etc.).

---

## Quick Reference

### Compression Ratios (observed)

| File Type | Expected Compression |
|-----------|---------------------|
| PNG | 0-5% (already compressed) |
| PSD | 35–65% (README, deep tests) |
| Text/CSV | 85-95% |
| Video (MP4) | 0% (already compressed) |

### Where to Look

| Question | Look here |
|----------|-----------|
| How do I install/deploy this? | **SETUP.md** |
| What does config key X do? | **CONFIGURATION.md** |
| What does env knob X do? | `env-knobs.md` |
| How does push/pull/clone work internally? | `ARCHITECTURE.md` |
| How does file locking work? | [File Locking](#file-locking) above, `crates/takewhale-server/src/locks.rs` |
| Where does server auth state live? | [Auth State](#auth-state) above |

---

## Project Maintenance

### Cleanup Commands

```bash
# Clean build artifacts
cargo clean

# Find temporary files
find . -name "*.tmp" -o -name "*.log" -o -name "*~"
```

---

**Version**: 0.3.0-rc.5
**Last Updated**: July 18, 2026
**Maintained by**: Takewhale Core Team
