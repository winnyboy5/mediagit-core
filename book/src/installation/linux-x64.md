# Linux x64 Installation

Takewhale-Core provides pre-built binaries and package manager support for Linux x64 systems.

## Quick Install (Recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

This script automatically detects your architecture and downloads the correct binary from
[GitHub Releases](https://github.com/winnyboy5/takewhale-core/releases).

The script installs only the `takewhale` client. For `takewhale-server`, download the archive and copy `takewhale-server` out of it.

### Direct Download (x86_64)

```bash
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz \
  | sudo tar xz -C /usr/local/bin
takewhale --version
```

The archive contains both `takewhale` and `takewhale-server` binaries.

## Distribution-Specific Installation

### Ubuntu / Debian

#### Using APT Repository

> **Not published.** There is no APT repository at `apt.takewhale.com`, and no
> step in `.github/workflows` that would populate one. Use the install script
> or the tarball below.

#### Using a .deb Package

> **Not published.** There is no `.deb` in the releases. The release workflow
> builds five artifacts and none of them is a distro package — see
> [Manual Installation](#manual-installation) below for the tarball, which is
> the supported route on Debian and Ubuntu.

### Fedora / RHEL / CentOS

#### Using DNF/YUM

> **Not published.** There is no YUM/DNF repository at `rpm.takewhale.com`. Use
> the install script or the tarball below.

#### Using an .rpm Package

> **Not published.** There is no `.rpm` in the releases, and no repository at
> `rpm.takewhale.com`. Use the tarball in
> [Manual Installation](#manual-installation) instead.

### Arch Linux

> **Not published.** There is no AUR package — `aur.archlinux.org/takewhale-core`
> does not exist, so `yay -S`, `paru -S` and a manual `makepkg` all fail.

### openSUSE

> **Not published.** There is no openSUSE build-service repository. Use the
> install script or the tarball below.

## Manual Binary Installation

If package managers aren't available, install manually:

```bash
# Download archive
wget https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz

# Verify checksum
wget https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz.sha256
sha256sum -c takewhale-0.8.0-rc.1-x86_64-linux.tar.gz.sha256

# Extract (contains takewhale + takewhale-server)
tar -xzf takewhale-0.8.0-rc.1-x86_64-linux.tar.gz

# Move to bin directory
sudo mv takewhale takewhale-server /usr/local/bin/

# Verify installation
takewhale --version
```

## Desktop App

The desktop `.deb` installs `/usr/bin/takewhale`. The AppImage does not touch your PATH: choose **Add takewhale to PATH** in the app's Settings, which copies the CLI to `~/.local/share/takewhale/bin` and links `~/.local/bin/takewhale`. See [Desktop App](../guides/desktop-app.md#installing).

## Post-Installation Setup

### Shell Completions

#### Bash

```bash
takewhale completions bash > ~/.local/share/bash-completion/completions/takewhale
```

#### Zsh

```bash
takewhale completions zsh > ~/.zfunc/_takewhale
echo 'fpath=(~/.zfunc $fpath)' >> ~/.zshrc
```

#### Fish

```bash
takewhale completions fish > ~/.config/fish/completions/takewhale.fish
```

### Environment Variables

Add to `~/.bashrc` or `~/.zshrc`:

```bash


# Optional: Enable debug logging
export TAKEWHALE_LOG=debug
```

Backend and storage location are **per repository**, not global: they are
set in that repo's `.takewhale/config.toml` (written by `takewhale init`).
There is no environment variable for either.

## Verify Installation

```bash
# Check version
takewhale --version

# Verify a repository's integrity (run inside a repo)
takewhale fsck --full

# Create test repository
mkdir test-repo
cd test-repo
takewhale init
```

Expected output:
```
takewhale-core 0.3.0-rc.5
✓ Initialized empty Takewhale repository in .takewhale/
```

## System Requirements

- **CPU**: x86_64 processor (Intel, AMD)
- **RAM**: 512MB minimum, 2GB recommended
- **Disk**: 100MB for binaries
- **OS**: Linux kernel 4.4+ (glibc 2.17+)
- **Dependencies**: None (statically linked)

### Build and CI Environment

The release binary is a statically-linked (no runtime distro dependencies)
x86_64 build produced on `ubuntu-22.04` in CI (`.github/workflows/release.yml`),
and CI itself only runs `ubuntu-latest`/`windows-latest` — there is no
per-distribution test matrix. It should run on any glibc 2.17+ Linux, but
"tested on Debian/Fedora/RHEL/CentOS/Arch/openSUSE" specifically has not been
verified; treat those as untested rather than confirmed.

## Troubleshooting

### Permission Denied

```bash
# If standard install fails, try user-local install
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | INSTALL_DIR=$HOME/.local/bin sh

# Add to PATH
export PATH="$HOME/.local/bin:$PATH"
```

### GLIBC Version Too Old

If you see: `version 'GLIBC_2.17' not found`:

```bash
# Check your glibc version
ldd --version

# Solution 1: Upgrade your system
sudo apt update && sudo apt upgrade

# Solution 2: Build from source
# See: Building from Source guide
```

### Command Not Found

```bash
# Check if binary exists
which takewhale

# If not found, add to PATH
export PATH="/usr/local/bin:$PATH"
echo 'export PATH="/usr/local/bin:$PATH"' >> ~/.bashrc
```

### SSL Certificate Errors

```bash
# Update CA certificates
sudo apt update
sudo apt install ca-certificates

# Or for Fedora/RHEL
sudo dnf install ca-certificates
```

## Updating

### Manual Update

```bash
# Re-run install script (downloads latest)
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh

# Or download specific version manually
wget https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz
tar -xzf takewhale-0.8.0-rc.1-x86_64-linux.tar.gz
sudo mv takewhale takewhale-server /usr/local/bin/
```

## Uninstalling

There is no package-manager install path (see [Distribution-Specific Installation](#distribution-specific-installation) above), so uninstalling is manual:

```bash
sudo rm /usr/local/bin/takewhale /usr/local/bin/takewhale-server
rm -rf ~/.takewhale
```

## Next Steps

- [Quickstart Guide](../quickstart.md) - Get started in 5 minutes
- [Configuration](../configuration.md) - Customize Takewhale
- [CLI Reference](../cli/README.md) - Learn all commands
