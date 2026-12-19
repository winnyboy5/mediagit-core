# Release Process

This document describes the release process for Takewhale.

## Overview

Takewhale uses an automated release process powered by GitHub Actions. Releases are triggered by pushing git tags and automatically:

1. Build binaries for 5 platforms (Linux x86_64/ARM64, macOS x86_64/ARM64,
   Windows x86_64 — no Windows ARM64 target yet, see FUTURE_TODOS.md)
2. Generate installation scripts (shell, PowerShell)
3. Create GitHub Release with all artifacts
4. Build and publish Docker images to GitHub Container Registry

Publishing to crates.io is **not currently automated** — the `publish-crates`
job in `.github/workflows/release.yml` is present but commented out
("Crate publishing to crates.io is disabled for now"). Do a manual
`cargo publish` per crate (see [Manual Release](#manual-release-emergency))
if you need it published.

## Prerequisites

1. **Permissions**: Write access to the repository
2. **Secrets**: The following secrets must be configured in GitHub:
   - `CARGO_REGISTRY_TOKEN`: Token for publishing to crates.io
   - `GITHUB_TOKEN`: Automatically provided by GitHub Actions
   - `HOMEBREW_TAP_TOKEN`: Write access to `winnyboy5/homebrew-tap` (optional; see [Homebrew Tap](#homebrew-tap))

## Release Checklist

### 1. Prepare the Release

- [ ] Bump the version everywhere: `./scripts/bump-version.sh <new-version>`
      (updates `Cargo.toml` workspace version — all crates inherit it — plus every
      hardcoded version string in the docs and example configs)
- [ ] Update `CHANGELOG.md`: rename the `[Unreleased]` section to the new version
      with today's date, and add release notes
- [ ] Run tests: `cargo test --all-features`
- [ ] Run benchmarks: `cargo bench`
- [ ] Run security audit: `cargo audit`
- [ ] Update documentation if needed

### 2. Create Release Commit

> **Note**: Git hooks enforce [Conventional Commits](https://www.conventionalcommits.org/) format (max 72 chars) and run `cargo test --workspace` before push. Commit messages must match: `type(scope): description`

```bash
# Bump version everywhere (Cargo.toml + all doc/version strings + example configs)
./scripts/bump-version.sh 0.3.0-rc.5   # example

# Rename [Unreleased] -> the new version + add release notes
vim CHANGELOG.md

# Commit changes (conventional commit format required)
git add -A
git commit -m "chore: prepare release 0.3.0-rc.5"
git push origin main
```

### 3. Create and Push Release Tag

```bash
# Create annotated tag
git tag -a v0.3.0-rc.5 -m "Release version 0.3.0-rc.5"

# Push tag to trigger release workflow
git push origin v0.3.0-rc.5
```

### 4. Monitor Release Workflow

1. Go to [GitHub Actions](https://github.com/winnyboy5/takewhale-core/actions)
2. Watch the "Release" workflow run
3. Verify all jobs complete successfully:
   - plan
   - build (all 5 platforms)
   - installers
   - release
   - docker

   (`publish-crates` is defined but commented out — see Overview.)

### 5. Verify Release

After the workflow completes:

- [ ] Check GitHub Release page for all artifacts
- [ ] Verify checksums for all binaries
- [ ] Test installation scripts:
  ```bash
  # Unix/macOS
  curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh

  # Windows PowerShell
  iwr -UseBasicParsing https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.ps1 | iex
  ```
- [ ] Test Docker image:
  ```bash
  docker run --rm ghcr.io/winnyboy5/takewhale-core:0.8.0-rc.1 --version
  ```

### 6. Post-Release Tasks

- [ ] Announce release on social media/blog
- [ ] Update documentation website
- [ ] Monitor for issues
- [ ] Check the `homebrew` job updated `winnyboy5/homebrew-tap`, then
      `brew install winnyboy5/tap/takewhale && takewhale --version`

## Desktop App Releases

The desktop app has its own tag series, separate from `v*.*.*`. Pushing a tag
that matches `desktop-v*` runs `.github/workflows/desktop-release.yml`, which
builds the CLI and server, stages them as Tauri sidecars, builds the bundles
(deb + AppImage on Linux, dmg on macOS, NSIS `.exe` and MSI on Windows) and attaches them to a
GitHub release. Run the workflow manually (`workflow_dispatch`) to build the
bundles as artifacts without publishing.

```bash
git tag -a desktop-v0.8.0 -m "Takewhale Desktop 0.8.0"
git push origin desktop-v0.8.0
```

The bundles are not code-signed yet (no certificate); signing is deferred. Say
so in the release notes, because every OS warns on first run: Windows
SmartScreen shows "Windows protected your PC" (More info, then Run anyway),
macOS Gatekeeper refuses the dmg until the user opens it from the right-click
menu or allows it under System Settings, Privacy & Security, and the Linux
AppImage must be marked executable first. Each bundle contains the matching
`takewhale` and `takewhale-server` programs; none is downloaded or looked up on
`PATH` at run time.

## Versioning

Takewhale follows [Semantic Versioning](https://semver.org/):

- **MAJOR**: Incompatible API changes
- **MINOR**: New functionality (backwards compatible)
- **PATCH**: Bug fixes (backwards compatible)

### Pre-release Versions

For alpha/beta/rc releases:

```bash
# Alpha
git tag -a v0.3.0-alpha.1 -m "Release 0.3.0-alpha.1"

# Beta
git tag -a v0.3.0-beta.1 -m "Release 0.3.0-beta.1"

# Release Candidate
git tag -a v0.3.0-rc.5 -m "Release 0.3.0-rc.5"
```

Pre-release versions are automatically marked as "Pre-release" on GitHub.

## Hotfix Releases

For urgent bug fixes:

1. Create hotfix branch from the release tag:
   ```bash
   git checkout -b hotfix/0.8.0 v0.8.0-rc.1
   ```

2. Make and commit the fix
3. Update the version to the next patch/rc (`./scripts/bump-version.sh 0.8.0-rc.2`)
4. Create release tag
5. Cherry-pick fix back to main

## Troubleshooting

### Release Workflow Fails

1. Check the GitHub Actions logs for specific errors
2. Common issues:
   - **Build failure**: Check compilation errors in build logs
   - **Test failure**: Fix tests and re-tag
   - **Cargo publish error**: Check crates.io for duplicate version
   - **Docker build error**: Verify Dockerfile and binary paths

### Re-releasing

If you need to re-release (NOT RECOMMENDED):

1. Delete the GitHub Release
2. Delete the git tag locally and remotely:
   ```bash
   git tag -d v0.3.0-rc.5
   git push origin :refs/tags/v0.3.0-rc.5
   ```
3. If published to crates.io, you CANNOT unpublish. Must use a new version.
4. Fix issues and create a new tag

## Manual Release (Emergency)

If automated release fails completely:

1. Build locally for all platforms:
   ```bash
   cargo build --release --target x86_64-unknown-linux-gnu
   # ... repeat for other targets
   ```

2. Create archives manually
3. Create GitHub Release manually
4. Upload artifacts
5. Publish to crates.io manually:
   ```bash
   cargo publish -p takewhale-cli
   ```

## Homebrew Tap

Homebrew core only accepts OSI-licensed software, so Takewhale (BSL 1.1) ships
through its own tap, `winnyboy5/homebrew-tap`. Users install with:

```bash
brew install winnyboy5/tap/takewhale
```

`packaging/homebrew/takewhale.rb` is a template. On every `v*` tag the
`homebrew` job in `release.yml` fills in the version and the four macOS/Linux
checksums from the release's `.sha256` files and pushes `Formula/takewhale.rb`
to the tap. It needs the `HOMEBREW_TAP_TOKEN` secret (a token with write
access to the tap repository only). Without the secret the job logs a notice
and skips, and the release itself still succeeds.

## MSI Version Numbers

WiX only accepts numeric versions, so `desktop-release.yml` maps the Cargo
version to `major.minor.patch.build`: `0.8.0-rc.1` becomes `0.8.0.1`, and a
final `0.8.0` becomes `0.8.0.1000` so an rc installed with the MSI upgrades
cleanly to the final release. Only `-alpha.N`, `-beta.N` and `-rc.N`
pre-release forms are accepted; any other form fails the Windows build.

## Security

- All release assets include SHA-256 checksums
- Docker images are published to ghcr.io; image signing and attestations are not set up yet
- Binaries are built in isolated GitHub Actions runners
- No credentials are embedded in binaries

## Support

For questions about the release process:
- Open an issue: https://github.com/winnyboy5/takewhale-core/issues
- Email: hello@takewhale.com
