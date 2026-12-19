# Linux ARM64 Installation

Takewhale-Core supports ARM64 Linux systems including Raspberry Pi, ARM servers, and cloud ARM instances.

## Quick Install

```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

The script auto-detects ARM64 architecture and downloads the correct binary from
[GitHub Releases](https://github.com/winnyboy5/takewhale-core/releases).

## Raspberry Pi Setup

### Raspberry Pi OS (64-bit)

```bash
# Update system
sudo apt update && sudo apt upgrade

# Install Takewhale
wget https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-aarch64-linux.tar.gz
tar -xzf takewhale-0.8.0-rc.1-aarch64-linux.tar.gz
sudo mv takewhale /usr/local/bin/
sudo chmod +x /usr/local/bin/takewhale

# Verify
takewhale --version
```

### Raspberry Pi 4/5 Optimization

```toml
# .takewhale/config.toml
[performance]
upload_concurrency = 4
download_concurrency = 4
```

## ARM Server Installation

### Ubuntu Server ARM64

> **Not published.** There is no APT repository at `apt.takewhale.com`. On ARM64,
> use the install script or the `aarch64-linux` tarball shown above.

### Amazon Linux 2 (Graviton)

```bash
# Download ARM64 build
wget https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-aarch64-linux.tar.gz

# Install
tar -xzf takewhale-0.8.0-rc.1-aarch64-linux.tar.gz
sudo mv takewhale /usr/local/bin/
sudo chmod +x /usr/local/bin/takewhale
```

## Cloud ARM Instances

### AWS Graviton (EC2 t4g, c7g)

Optimized for AWS Graviton processors:

```bash
# Install
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh

# Configure for Graviton. `config set` accepts only author.name, author.email,
# performance.upload_concurrency and performance.download_concurrency —
# everything else is edited in .takewhale/config.toml directly.
takewhale config set performance.upload_concurrency $(nproc)
```

### Oracle Cloud Ampere

```bash
# Install on Oracle Cloud ARM instances. There is no rpm.takewhale.com
# repository, so use the install script.
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

### Azure ARM VMs

```bash
# Ubuntu 22.04 ARM64
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

## Manual Binary Installation

```bash
# Download ARM64 binary
wget https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-aarch64-linux.tar.gz

# Extract and install
tar -xzf takewhale-0.8.0-rc.1-aarch64-linux.tar.gz
sudo mv takewhale /usr/local/bin/
sudo chmod +x /usr/local/bin/takewhale

# Verify
takewhale --version
```

## Performance Tuning for ARM

### Memory-Constrained Devices (1-2GB RAM)

```toml
# .takewhale/config.toml
[performance]
upload_concurrency = 4
download_concurrency = 4
```

```bash
export TAKEWHALE_ODB_CACHE_MB=256
export TAKEWHALE_CHUNK_CACHE_BYTES=134217728   # 128 MiB
```

### High-Performance ARM Servers (Graviton 3, Ampere Altra)

```toml
# .takewhale/config.toml
[performance]
upload_concurrency = 32
download_concurrency = 24
pack_workers = 8
```

```bash
export TAKEWHALE_ODB_CACHE_MB=4096             # 4 GiB
export TAKEWHALE_CHUNK_CACHE_BYTES=1073741824  # 1 GiB
```

Those three keys are the whole of `[performance]`. Cache sizing is an
environment knob: `[performance.cache]` and `buffer_size` were removed in
`config_version` 4 because nothing read them, and an older config carrying them
is migrated automatically on first load.

**Unrecognised keys are now rejected**, not silently discarded — a value
written in the wrong shape, or a mistyped key, fails the command and names the
offending key instead of looking like it worked.

## System Requirements

- **CPU**: ARMv8-A or later (AArch64)
- **RAM**: 512MB minimum, 2GB recommended
- **Disk**: 100MB for binaries
- **OS**: Linux kernel 4.4+

### Build Environment

The `aarch64-unknown-linux-gnu` release binary is cross-compiled in CI
(`.github/workflows/release.yml`), not built or run on real ARM hardware.
It should work on any AArch64 Linux meeting the requirements above, but none
of Raspberry Pi, AWS Graviton, Oracle Ampere, Azure ARM64 VMs, or Ampere
Altra specifically has been verified — treat those as untested rather than
confirmed.

## Troubleshooting

### Illegal Instruction Error

If you see "Illegal instruction":

```bash
# Check CPU features
cat /proc/cpuinfo | grep Features

# Ensure ARMv8-A or later
uname -m  # Should output: aarch64
```

### Out of Memory on Raspberry Pi

```toml
# Reduce memory usage — .takewhale/config.toml
[performance]
upload_concurrency = 2
download_concurrency = 2
```

```bash
export TAKEWHALE_ODB_CACHE_MB=128
export TAKEWHALE_CHUNK_CACHE_BYTES=67108864    # 64 MiB
```

### Slow Performance

```bash
# Check CPU frequency (may be throttled)
cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq

# Enable performance governor
sudo apt install cpufrequtils
sudo cpufreq-set -g performance
```

## Building from Source (ARM64)

If pre-built binaries don't work:

```bash
# Install Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Clone and build
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core
cargo build --release --target aarch64-unknown-linux-gnu

# Install
sudo mv target/aarch64-unknown-linux-gnu/release/takewhale /usr/local/bin/
```

## Cross-Compilation (Advanced)

Compile ARM64 binaries on x64 machines:

```bash
# Install cross-compilation tools
rustup target add aarch64-unknown-linux-gnu
sudo apt install gcc-aarch64-linux-gnu

# Build
cargo build --release --target aarch64-unknown-linux-gnu
```

## Next Steps

- [Quickstart Guide](../quickstart.md) - Get started in 5 minutes
- [Performance Optimization](../guides/performance.md) - Tune for your hardware
- [Configuration](../configuration.md) - Customize settings
