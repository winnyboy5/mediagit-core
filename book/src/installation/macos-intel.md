# macOS Intel Installation

Takewhale-Core provides native binaries optimized for Intel-based Macs.

## Quick Install

```bash
# Not published: there is no takewhale/tap. Use the install script instead:
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

## Alternative Installation Methods

### Direct Binary Download

```bash
# Download latest Intel binary
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-macos.tar.gz \
  | sudo tar xz -C /usr/local/bin

# Verify
takewhale --version
```

### Using Installation Script

```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

## macOS Gatekeeper Approval

First run may require security approval:

```bash
# If you see "cannot be opened because the developer cannot be verified"
xattr -d com.apple.quarantine /usr/local/bin/takewhale

# Or approve via System Preferences
# System Preferences → Security & Privacy → General → "Allow Anyway"
```

## Desktop App

The `.dmg` does not touch your PATH. Choose **Add takewhale to PATH** in the app's Settings (after moving the app to `/Applications`) to link `/usr/local/bin/takewhale` (macOS asks for an administrator password). See [Desktop App](../guides/desktop-app.md#installing).

## Post-Installation Setup

### Shell Completions

#### Zsh (default on macOS 10.15+)

```bash
takewhale completions zsh > /usr/local/share/zsh/site-functions/_takewhale
```

#### Bash

```bash
brew install bash-completion
takewhale completions bash > /usr/local/etc/bash_completion.d/takewhale
```

### Environment Variables

Add to `~/.zshrc`:

```bash

# Optional: Enable debug logging
export TAKEWHALE_LOG=info
```

## System Requirements

- **macOS Version**: 10.15 Catalina or later
- **CPU**: Intel Core 2 Duo or later
- **RAM**: 512MB minimum, 2GB recommended
- **Disk**: 100MB for binaries
- **Xcode**: Command Line Tools (optional, for some features)

### Install Xcode Command Line Tools

```bash
xcode-select --install
```

## Verification

```bash
# Check version
takewhale --version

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
✓ All checks passed
✓ Initialized empty Takewhale repository in .takewhale/
```

## Troubleshooting

### "takewhale" cannot be opened

```bash
# Remove quarantine attribute
xattr -d com.apple.quarantine /usr/local/bin/takewhale

# If that doesn't work, explicitly allow in System Preferences
open "x-apple.systempreferences:com.apple.preference.security"
```

### Command Not Found

```bash
# Check if binary exists
which takewhale

# If not found, check PATH
echo $PATH

# Add /usr/local/bin to PATH
export PATH="/usr/local/bin:$PATH"
echo 'export PATH="/usr/local/bin:$PATH"' >> ~/.zshrc
```

### Homebrew Not Found

```bash
# Install Homebrew first
/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
```

### Permission Issues

```bash
# If brew install fails with permissions
sudo chown -R $(whoami) /usr/local/bin /usr/local/lib /usr/local/share

# Retry installation
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

## Updating

### Manual Update

```bash
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-macos.tar.gz \
  | sudo tar xz -C /usr/local/bin
```

## Uninstalling

There is no Homebrew tap (see above), so uninstalling is manual:

### Manual Uninstall

```bash
sudo rm /usr/local/bin/takewhale
rm -rf ~/.takewhale
```

## Next Steps

- [Quickstart Guide](../quickstart.md) - Get started in 5 minutes
- [Configuration](../configuration.md) - Customize Takewhale
- [CLI Reference](../cli/README.md) - Learn all commands
