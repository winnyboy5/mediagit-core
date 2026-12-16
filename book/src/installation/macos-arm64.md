# macOS ARM64 (Apple Silicon) Installation

Takewhale-Core is optimized for Apple Silicon (M1, M2, M3, M4) processors with native ARM64 binaries.

## Quick Install (Recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

The script detects Apple Silicon and fetches the native ARM64 build.

## Homebrew

> **Not published.** There is no `takewhale/tap` and no Homebrew formula in any
> published feed — `packaging/homebrew/takewhale.rb` in the repo is a build
> recipe, not a hosted tap. `brew install takewhale-core` will fail.

## Alternative Installation Methods

### Direct Binary Download

```bash
# Download latest ARM64 binary
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-aarch64-macos.tar.gz \
  | sudo tar xz -C /usr/local/bin

# Verify native ARM64
file /usr/local/bin/takewhale
# Output should show: Mach-O 64-bit executable arm64
```

### Using Installation Script

```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

## macOS Gatekeeper Approval

First run requires security approval:

```bash
# Remove quarantine attribute
xattr -d com.apple.quarantine /usr/local/bin/takewhale

# Or approve via System Settings
# System Settings → Privacy & Security → Security → "Allow Anyway"
```

## Desktop App

The `.dmg` does not touch your PATH. Choose **Add takewhale to PATH** in the app's Settings (after moving the app to `/Applications`) to link `/usr/local/bin/takewhale` (macOS asks for an administrator password). See [Desktop App](../guides/desktop-app.md#installing).

## Post-Installation Setup

### Shell Completions

#### Zsh (default on macOS)

```bash
takewhale completions zsh > /opt/homebrew/share/zsh/site-functions/_takewhale

# For manual installation
mkdir -p ~/.zfunc
takewhale completions zsh > ~/.zfunc/_takewhale
echo 'fpath=(~/.zfunc $fpath)' >> ~/.zshrc
```

#### Bash (if using Homebrew bash)

```bash
brew install bash-completion@2
takewhale completions bash > $(brew --prefix)/etc/bash_completion.d/takewhale
```

### Environment Variables

Add to `~/.zshrc`:

```bash

# Optional: Optimize for Apple Silicon

# Optional: Enable debug logging
export TAKEWHALE_LOG=info
```

## Apple Silicon Optimizations

Takewhale-Core leverages Apple Silicon features:

- **Native ARM64**: Full performance, no Rosetta 2 emulation
- **Metal Acceleration**: GPU-accelerated image processing (future)
- **AMX Instructions**: Matrix operations for ML workloads
- **Efficiency Cores**: Balanced power/performance

### Performance Configuration

```toml
# .takewhale/config.toml
[performance]
upload_concurrency = 32
download_concurrency = 24
pack_workers = 8
```

```bash
export TAKEWHALE_ODB_CACHE_MB=2048             # 2 GiB, leveraging unified memory
export TAKEWHALE_CHUNK_CACHE_BYTES=536870912   # 512 MiB
```

Those three keys are the whole of `[performance]`. Cache sizing is an
environment knob: `[performance.cache]` and `buffer_size` were removed in
`config_version` 4 because nothing read them.

**Unrecognised keys are now rejected**, not silently discarded — `"2GB"` in
place of a byte count, or a mistyped key, fails the command and names it.

## System Requirements

- **macOS Version**: 11.0 Big Sur or later (12.0+ recommended)
- **CPU**: Apple M1 or later (M1, M1 Pro, M1 Max, M1 Ultra, M2, M3, M4)
- **RAM**: 8GB minimum, 16GB+ recommended
- **Disk**: 100MB for binaries, SSD recommended
- **Xcode**: Command Line Tools (optional)

### Build Environment

The `aarch64-apple-darwin` release binary is built (and its test suite run)
on GitHub's `macos-14` runner (`.github/workflows/release.yml`) — one
specific Apple Silicon chip, not a matrix. It should run on any M-series Mac
since they share the same architecture, but per-chip testing across
M1/M2/M3/M4 variants has not been verified; treat that as untested rather
than confirmed.

## Verification

```bash
# Check version and architecture
takewhale --version
file $(which takewhale)

# Verify a repository's integrity (run inside a repo)
takewhale fsck --full

# Create test repo
mkdir ~/test-takewhale
cd ~/test-takewhale
takewhale init
```

Expected output:
```
takewhale-core 0.3.0-rc.5
/opt/homebrew/bin/takewhale: Mach-O 64-bit executable arm64
✓ All checks passed
✓ Initialized empty Takewhale repository in .takewhale/
```

## Troubleshooting

### Running Under Rosetta 2 (Not Recommended)

If you accidentally installed the Intel version:

```bash
# Check if running under Rosetta
sysctl sysctl.proc_translated

# If output is 1, you have the Intel binary. Remove it and re-run the
# install script, which selects the native ARM64 build.
rm -f /usr/local/bin/takewhale /usr/local/bin/takewhale-server
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

### "takewhale" cannot be opened

```bash
# Remove quarantine attribute
xattr -d com.apple.quarantine /usr/local/bin/takewhale

# If that doesn't work, allow in System Settings
open "x-apple.systempreferences:com.apple.preference.security"
```

### Command Not Found

```bash
# Check Homebrew PATH for Apple Silicon
echo $PATH | grep /opt/homebrew

# If missing, add to ~/.zshrc
echo 'export PATH="/opt/homebrew/bin:$PATH"' >> ~/.zshrc
source ~/.zshrc
```

### Permission Issues

```bash
# The install script writes to /usr/local/bin; make sure it is writable.
sudo chown -R $(whoami) /usr/local/bin

# Retry
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

## Performance Benchmarks

Apple Silicon performance vs Intel:

| Operation | M1 | M1 Max | M2 | M3 | Intel i9 |
|-----------|------|---------|------|------|----------|
| Compression (1GB) | 2.3s | 1.8s | 2.1s | 1.6s | 4.2s |
| Branch Switch | 45ms | 38ms | 42ms | 35ms | 120ms |
| Object Scan (10k) | 0.8s | 0.6s | 0.7s | 0.5s | 1.9s |

## Updating

### Manual Update

```bash
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-aarch64-macos.tar.gz \
  | sudo tar xz -C /usr/local/bin
```

## Uninstalling

### Uninstall

```bash
sudo rm /usr/local/bin/takewhale
sudo rm /opt/homebrew/bin/takewhale
rm -rf ~/.takewhale
```

## Next Steps

- [Quickstart Guide](../quickstart.md) - Get started in 5 minutes
- [Performance Optimization](../guides/performance.md) - Tune for Apple Silicon
- [Configuration](../configuration.md) - Customize Takewhale
- [CLI Reference](../cli/README.md) - Learn all commands
