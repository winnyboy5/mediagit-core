# Development Setup

A complete guide for setting up Takewhale for development and contribution.

## Prerequisites

| Tool | Version | Purpose |
|------|---------|---------|
| Rust | 1.97.1+ | Language toolchain (MSRV) |
| Docker | 20.10+ | Integration test emulators |
| Git | 2.x | Source code management |

### Install Rust

```bash
curl --proto '=https' --tlsv1.2 -sSf https://rustup.rs | sh
source ~/.cargo/env

# Install the exact MSRV toolchain
rustup toolchain install 1.97.1
rustup component add rustfmt clippy
```

## Clone and Build

```bash
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core

# Build (debug)
cargo build

# Build release binaries
cargo build --release --bin takewhale --bin takewhale-server

# Install locally
cargo install --path crates/takewhale-cli
```

## Project Structure

```
takewhale-core/
├── crates/
│   ├── takewhale-cli/          # CLI binary (clap commands)
│   ├── takewhale-versioning/   # ODB, refs, commits, trees, pack files, chunking
│   ├── takewhale-storage/      # LocalBackend + cloud StorageBackend trait
│   ├── takewhale-compression/  # zstd/brotli, smart compression, ObjectType
│   ├── takewhale-media/        # PSD/video/audio/3D format parsers
│   ├── takewhale-config/       # TOML config schema, branch protection
│   ├── takewhale-protocol/     # HTTP push/pull/clone protocol
│   ├── takewhale-server/       # takewhale-server binary
│   ├── takewhale-security/     # AES-GCM encryption, argon2 key derivation
│   ├── takewhale-observability/ # tracing, structured logging
│   ├── takewhale-metrics/      # Prometheus metrics
│   └── takewhale-test-utils/   # Shared test helpers (publish = false)
├── book/                      # mdBook documentation source
├── docker/                    # Dockerfiles
├── docker-compose.test.yml    # Storage emulators for integration tests
├── Cargo.lock                 # Committed lockfile (binary workspace)
└── Cargo.toml                 # Workspace root with [workspace.lints]
```

## Running Tests

### Unit Tests

```bash
# All workspace crates
cargo test --workspace --all-features

# Single crate
cargo test -p takewhale-versioning

# With output (for debugging)
cargo test --workspace -- --nocapture
```

### Integration Tests (requires Docker)

Integration tests are marked `#[ignore]` and need real storage emulators. The
emulator-backed tests set up their own credentials against the emulators'
well-known defaults (`minio_docker_tests.rs`, `azure_azurite_tests.rs`,
`gcs_emulator_tests.rs`) — no exports needed for those:

```bash
# Start emulators
docker compose -f docker-compose.test.yml up -d

# Run integration tests
cargo test --ignored -p takewhale-storage -p takewhale-server --verbose

# Cleanup
docker compose -f docker-compose.test.yml down -v
```

A separate handful of `#[ignore]` tests instead exercise real cloud accounts
and skip themselves unless their own env vars are set (see each test's doc
comment): `AZURE_STORAGE_ACCOUNT` / `AZURE_STORAGE_KEY` /
`MG_QA_AZURE_CONTAINER` for the real-Azure diagnostic in `reqsign_diag.rs`,
and `TAKEWHALE_GCS_BUCKET` / `TAKEWHALE_GCS_PROJECT` (or `GOOGLE_CLOUD_PROJECT`)
plus ADC for the real-GCS round-trip tests in `gcs_integration_tests.rs`.

### MSRV Check

```bash
cargo +1.97.1 check --workspace --all-features
```

## Git Hooks (husky-rs)

Git hooks are managed by **[husky-rs](https://github.com/pplmx/husky-rs)** and installed automatically when you `cargo build`:

| Hook | What it enforces |
|------|-----------------|
| `pre-commit` | `cargo fmt --check`, `cargo clippy --workspace`, BUSL-1.1 license headers, 5MB file size limit, conflict markers |
| `pre-push` | `cargo test --workspace` — all tests must pass |
| `commit-msg` | [Conventional Commits](https://www.conventionalcommits.org/) format, max 72 chars |

To bypass hooks for a WIP: `git commit --no-verify`
To skip in CI: set `NO_HUSKY_HOOKS=1` before building.

## Code Quality

### Formatting

```bash
cargo fmt --all
```

### Linting

```bash
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

Workspace lint policy is in `Cargo.toml` under `[workspace.lints]`. Three crates
(config, security, compression) already inherit these. When adding `[lints] workspace = true`
to other crates, fix any new clippy::all warnings first.

### Unused Dependencies

```bash
cargo install cargo-machete --locked
cargo machete
```

### License Headers

All `.rs` files must begin with a two-line SPDX header:

```rust
// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
```

Check with the same glob CI uses — `*.rs`, not `crates/**/*.rs`, so a file added
outside `crates/` cannot slip past:

```bash
while IFS= read -r file; do
  grep -q "SPDX-License-Identifier: BUSL-1.1" "$file" || echo "MISSING: $file"
done < <(git ls-files '*.rs')
```

### Security Audit

```bash
cargo install cargo-audit --locked
cargo audit
```

## Key Coding Patterns

### Repository Discovery

```rust
use takewhale_cli::repo::find_repo_root;
let root = find_repo_root().await?;
// Respects TAKEWHALE_REPO env var and -C flag
```

### ObjectDatabase Construction

```rust
// Always prefer with_smart_compression()
let odb = ObjectDatabase::with_smart_compression(root).await?;
```

### Config Loading

```rust
use takewhale_config::schema::Config;
let config = Config::load(&repo_root).await?;
// Author priority: --author CLI > TAKEWHALE_AUTHOR_NAME env > config.toml [author]
// (commit refuses rather than guess further; lock and some other commands
// fall back to $USER as a last resort)
```

### Cross-Platform Paths

```rust
use dunce::canonicalize;
// NOT: std::fs::canonicalize (adds \\?\ prefix on Windows)
let path = dunce::canonicalize(&path)?;
```

### Progress Bars

```rust
// Use ProgressTracker from src/progress.rs, not raw indicatif
use takewhale_cli::progress::ProgressTracker;
```

## Adding a New CLI Command

1. Create `crates/takewhale-cli/src/commands/mycommand.rs`
2. Derive `clap::Parser` on your args struct
3. Add `pub mod mycommand;` to `commands/mod.rs`
4. Add a variant to the `Commands` enum in `main.rs`
5. Wire up execution in `main.rs` match arm

## Adding a New Storage Backend

1. Implement the `Backend` trait in `takewhale-storage`
2. Add a variant to `StorageConfig` enum in `takewhale-config/src/schema.rs`
3. Wire up construction in the storage factory
4. Add integration tests with `#[ignore]` and an emulator
5. Document in `book/src/architecture/backend-*.md`

## Benchmarks

```bash
cargo bench --workspace
```

Benchmarks use [criterion](https://docs.rs/criterion). Results are stored in `target/criterion/`.

## Documentation

```bash
# Install mdbook
cargo install mdbook
# Install mdbook-mermaid (pre-built binary, much faster)
MERMAID_VERSION="0.14.0"
curl -fsSL "https://github.com/badboy/mdbook-mermaid/releases/download/v${MERMAID_VERSION}/mdbook-mermaid-v${MERMAID_VERSION}-x86_64-unknown-linux-gnu.tar.gz" \
  | tar xz -C ~/.cargo/bin/

# Serve docs locally with live reload
cd book
mdbook serve
# Open http://localhost:3000
```

## WSL2 Notes

When developing on Windows via WSL2 with the repository on an NTFS mount:
- Cargo's fingerprinting may not detect file changes reliably on NTFS mounts
- Prefer cloning to a WSL2-native path (e.g. `~/projects/takewhale-core`) for reliable incremental builds
- The Linux ELF binary at `target/release/takewhale` works from WSL2
- The Windows PE binary (`takewhale.exe`) requires building from Windows `cmd` or PowerShell

## Troubleshooting

### Git hooks not executing

`git commit` (or `git push`) fails with:

```
fatal: cannot exec '.husky/pre-commit': No such file or directory
```

This can happen on any platform — Windows, Linux, macOS, or CI — when either of two
conditions are present:

**Cause 1 — CRLF line endings**

`git config core.autocrlf true` (the Windows git default) converts `\n` → `\r\n` in
text files on checkout. The hook shebang becomes `#!/bin/sh\r`, and the kernel cannot
find an interpreter named `sh` followed by a carriage return.

Diagnose: `file .husky/pre-commit` — reports "with CRLF line terminators" if affected.

Fix:
```bash
sed -i 's/\r//' .husky/pre-commit .husky/pre-push .husky/commit-msg
```

**Cause 2 — Missing execute bit**

Filesystems that do not track Unix permissions (NTFS, FAT32, SMB shares, CI artifact
zip extracts) may drop the `+x` bit on checkout.

Diagnose: `ls -la .husky/` — hook files should be `-rwxr-xr-x`, not `-rw-r--r--`.

Fix:
```bash
chmod +x .husky/pre-commit .husky/pre-push .husky/commit-msg
git update-index --chmod=+x .husky/pre-commit .husky/pre-push .husky/commit-msg
```

`git update-index --chmod=+x` records mode `100755` in the git index so the bit is
preserved for future checkouts on the same machine.

**Combined fix** (safe to run on any platform after a fresh clone):

```bash
sed -i 's/\r//' .husky/pre-commit .husky/pre-push .husky/commit-msg
chmod +x        .husky/pre-commit .husky/pre-push .husky/commit-msg
git update-index --chmod=+x .husky/pre-commit .husky/pre-push .husky/commit-msg
```

The `.gitattributes` file at the repo root enforces `eol=lf` for `.husky/*`, which
prevents the CRLF issue from recurring on subsequent checkouts.

## Getting Help

- Check existing issues: [GitHub Issues](https://github.com/winnyboy5/takewhale-core/issues)
- Review [CONTRIBUTING.md](https://github.com/winnyboy5/takewhale-core/blob/main/CONTRIBUTING.md)
- Read the [Architecture Overview](../architecture/README.md)
