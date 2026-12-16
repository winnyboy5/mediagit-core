# Contributing to Takewhale-Core

Thank you for your interest in contributing to Takewhale-Core! This document provides guidelines and instructions for contributing.

## Table of Contents

- [Code of Conduct](#code-of-conduct)
- [Getting Started](#getting-started)
- [Development Setup](#development-setup)
- [Project Structure](#project-structure)
- [Building and Testing](#building-and-testing)
- [Making Changes](#making-changes)
- [Submitting Pull Requests](#submitting-pull-requests)
- [Code Style Guidelines](#code-style-guidelines)
- [Documentation](#documentation)
- [Release Process](#release-process)

## Licensing and the CLA

**Read this before you write code.** Takewhale is [source available under
BUSL-1.1](LICENSE) and is also offered under a
[commercial licence](LICENSE-COMMERCIAL.md).

Offering the same code under two sets of terms is only possible while one party
holds the rights to all of it. So **every outside pull request requires agreement
to the [Contributor License Agreement](CLA.md)** before it can be merged. A bot
will ask you on the pull request; it takes one comment.

It does **not** take your copyright away — you keep it, and you may reuse your own
contribution anywhere. What it grants is permission to distribute your
contribution under both licences.

If we merged a contribution without this, that code could never appear in a
commercially licensed build, permanently, and there would be no way to undo it
short of rewriting it from scratch.

Every `.rs` file must begin with:

```rust
// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
```

Both CI and the pre-commit hook enforce this, over `git ls-files '*.rs'`.

Questions about licensing: **licensing@takewhale.com**. See also
[NOTICE-PROVENANCE.md](NOTICE-PROVENANCE.md).

## Code of Conduct

This project adheres to a Code of Conduct that all contributors are expected to follow. Please read [CODE_OF_CONDUCT.md](./CODE_OF_CONDUCT.md) before contributing.

## Getting Started

### Prerequisites

- **Rust**: 1.97.1 or later
- **Cargo**: Comes with Rust
- **Git**: For version control
- **Docker**: For integration tests (optional)

### Fork and Clone

```bash
# Fork the repository on GitHub, then clone your fork
git clone https://github.com/YOUR_USERNAME/takewhale-core.git
cd takewhale-core

# Add upstream remote
git remote add upstream https://github.com/winnyboy5/takewhale-core.git
```

## Development Setup

### Install Dependencies

```bash
# Install Rust toolchain (if not already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Update to latest Rust version
rustup update

# Install development tools
cargo install cargo-tarpaulin  # Code coverage
cargo install cargo-audit      # Security audits
cargo install mdbook           # Documentation
cargo install mdbook-mermaid   # Diagrams in documentation
```

### Build the Project

```bash
# Build in debug mode
cargo build

# Build in release mode
cargo build --release

# Build specific crate
cargo build -p takewhale-cli
```

## Project Structure

```
takewhale-core/
├── crates/
│   ├── takewhale-cli/          # Command-line interface
│   ├── takewhale-server/        # Axum REST API server
│   ├── takewhale-storage/       # Storage abstraction and backends
│   ├── takewhale-versioning/    # Object database, commits, branches
│   ├── takewhale-protocol/      # Network push/pull/clone protocol
│   ├── takewhale-compression/   # Compression algorithms
│   ├── takewhale-media/         # Media-aware merging
│   ├── takewhale-config/        # Configuration management
│   ├── takewhale-observability/ # Logging and tracing
│   ├── takewhale-security/      # Encryption and security
│   ├── takewhale-metrics/       # Prometheus metrics
│   ├── takewhale-test-utils/    # Shared test utilities
│   └── takewhale-desktop/       # Desktop app shell (Tauri 2); frontend in ui/
├── crates/*/benches/            # Per-crate performance benchmarks
├── book/                       # User documentation (mdBook)
├── docs/                       # gitignored, local-only working notes (not in a fresh clone)
├── .github/                    # GitHub Actions CI/CD
├── Cargo.toml                  # Workspace configuration
└── README.md
```

## Building and Testing

### Run Tests

```bash
# Run all tests
cargo test --workspace

# Run tests for specific crate
cargo test -p takewhale-versioning

# Run integration tests only
cargo test --workspace --test '*'

# Run with output
cargo test --workspace -- --nocapture
```

### Run Benchmarks

```bash
# Run all benchmarks
cargo bench --workspace

# Run specific benchmark
cargo bench -p takewhale-versioning --bench odb_bench

# Compare with baseline
cargo bench --workspace -- --save-baseline main
```

### Check Code Quality

```bash
# Run clippy (linter)
cargo clippy --workspace --all-targets --all-features -- -D warnings

# Run rustfmt (formatter)
cargo fmt --all -- --check

# Check for security vulnerabilities
cargo audit

# Generate code coverage
cargo tarpaulin --workspace --out Html
```

## Making Changes

### Create a Feature Branch

```bash
# Update your fork
git checkout main
git fetch upstream
git merge upstream/main

# Create feature branch
git checkout -b feature/your-feature-name
```

### Make Your Changes

1. **Write tests first** (TDD approach recommended)
2. **Implement your changes**
3. **Ensure tests pass**
4. **Add documentation**
5. **Run quality checks**

### Commit Guidelines

Use conventional commit format:

```
<type>(<scope>): <description>

[optional body]

[optional footer]
```

**Types**:
- `feat`: New feature
- `fix`: Bug fix
- `docs`: Documentation changes
- `test`: Test additions or updates
- `refactor`: Code refactoring
- `perf`: Performance improvements
- `chore`: Maintenance tasks
- `ci`: CI/CD changes

**Examples**:

```bash
git commit -m "feat(storage): Add Azure Blob Storage backend"
git commit -m "fix(merge): Handle edge case in 3-way merge algorithm"
git commit -m "docs: Update quickstart guide with S3 configuration"
git commit -m "test(odb): Add property-based tests for deduplication"
```

## Submitting Pull Requests

### Before Submitting

- ✅ All tests pass (`cargo test --workspace`)
- ✅ No clippy warnings (`cargo clippy --workspace`)
- ✅ Code is formatted (`cargo fmt --all`)
- ✅ Documentation is updated
- ✅ Changelog is updated (for significant changes)
- ✅ Commit messages follow conventions

### Pull Request Process

1. **Push your branch**:
   ```bash
   git push origin feature/your-feature-name
   ```

2. **Create Pull Request** on GitHub with:
   - Clear title following conventional commit format
   - Description of changes and motivation
   - Link to related issues (if any)
   - Test plan and verification steps

3. **Address Review Comments**:
   - Respond to all feedback
   - Make requested changes
   - Push updates to the same branch

4. **Merge**:
   - Maintainers will merge when approved
   - Squash commits if requested

### Pull Request Template

```markdown
## Summary
Brief description of changes

## Motivation
Why are these changes needed?

## Changes
- Change 1
- Change 2
- Change 3

## Test Plan
How have you verified these changes work?

## Related Issues
Closes #123
Related to #456

## Checklist
- [ ] Tests pass locally
- [ ] Code follows project style guidelines
- [ ] Documentation updated
- [ ] Changelog updated (if applicable)
```

## Code Style Guidelines

### Rust Code Style

- **Follow Rust conventions**: Use `rustfmt` defaults
- **Idiomatic Rust**: Prefer Rust idioms and patterns
- **Error Handling**: Use `Result` and `anyhow` for errors
- **Comments**: Use `///` for doc comments, `//` for inline comments
- **Async**: Use `tokio` for async runtime, `async-trait` for traits

### Module Organization

```rust
// Module structure
mod submodule;

use std::...;
use external_crate::...;
use crate::...;

pub struct MyStruct { ... }

impl MyStruct { ... }

#[cfg(test)]
mod tests { ... }
```

### Documentation

- **Public APIs**: Always document with `///` comments
- **Examples**: Include examples in doc comments
- **Safety**: Document `unsafe` code thoroughly
- **Panics**: Document when functions can panic

```rust
/// Compresses data using Zstd algorithm
///
/// # Arguments
///
/// * `data` - The raw data to compress
///
/// # Returns
///
/// Compressed data as `Vec<u8>`
///
/// # Examples
///
/// ```
/// use takewhale_compression::ZstdCompressor;
///
/// let compressor = ZstdCompressor::new();
/// let compressed = compressor.compress(b"Hello, World!").unwrap();
/// ```
///
/// # Errors
///
/// Returns error if compression fails
pub fn compress(&self, data: &[u8]) -> Result<Vec<u8>> {
    // Implementation
}
```

## Documentation

### User Documentation

User documentation lives in `book/` and is built with mdBook:

```bash
# Install mdbook
cargo install mdbook mdbook-mermaid

# Serve documentation locally
cd book
mdbook serve
# Open http://localhost:3000
```

### API Documentation

Generate API documentation with:

```bash
# Generate and open API docs
cargo doc --workspace --no-deps --open

# Check for documentation warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

## Release Process

Releases are managed by maintainers. The process is:

1. **Version Bump**: Update version in `Cargo.toml`
2. **Changelog**: Update `CHANGELOG.md`
3. **Tag Release**: Create git tag (e.g., `v0.2.6-beta.1`)
4. **CI/CD**: GitHub Actions builds and publishes binaries
5. **Binaries**: cargo-dist publishes archives and installers (crates.io publishing is not enabled)
6. **Documentation**: the book deploys to GitHub Pages
7. **Announcement**: Announce release

## Getting Help

- **GitHub Discussions**: Ask questions in [Discussions](https://github.com/winnyboy5/takewhale-core/discussions)
- **Issue Tracker**: Report bugs in [Issues](https://github.com/winnyboy5/takewhale-core/issues)

## Recognition

Contributors are recognized in:
- Release notes
- Project README

Thank you for contributing to Takewhale-Core! 🎉
