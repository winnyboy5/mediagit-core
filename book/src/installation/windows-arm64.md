# Windows ARM64 Installation

> **Status**: Windows ARM64 pre-built binaries are not currently included in official releases.
> The `cross-rs` tool used for cross-compilation does not support Windows targets.
> `install.ps1` installs the x86_64 build, which runs under Windows 11 emulation.
> For a native ARM64 binary, build from source.

## Build from Source

Building from source on a Windows ARM64 machine (Surface Pro X, Snapdragon-based Copilot+ PCs):

### Prerequisites

1. **Install Rust** — download from [rustup.rs](https://rustup.rs)
   ```powershell
   winget install Rustlang.Rustup
   ```

2. **Install Visual Studio Build Tools** (required for MSVC linker):
   ```powershell
   winget install Microsoft.VisualStudio.2022.BuildTools
   # Select "Desktop development with C++"
   ```

3. **Add the ARM64 Rust target**:
   ```powershell
   rustup target add aarch64-pc-windows-msvc
   ```

### Build

```powershell
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core

# Build for native ARM64
cargo build --release --target aarch64-pc-windows-msvc --bin takewhale --bin takewhale-server
```

### Install

```powershell
# Copy to a directory on your PATH
$dest = "$env:USERPROFILE\bin"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item "target\aarch64-pc-windows-msvc\release\takewhale.exe" -Destination $dest
Copy-Item "target\aarch64-pc-windows-msvc\release\takewhale-server.exe" -Destination $dest

# Add to PATH (if not already done)
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath -notlike "*$dest*") {
    [Environment]::SetEnvironmentVariable("Path", "$userPath;$dest", "User")
    Write-Host "Added $dest to PATH. Restart your terminal."
}
```

### Verify

```powershell
takewhale --version
```

## Alternative: x64 Binary on ARM64 Windows

Windows ARM64 supports running x64 binaries via emulation. You can download the standard
`takewhale-0.8.0-rc.1-x86_64-windows.zip` from the [Releases page](https://github.com/winnyboy5/takewhale-core/releases)
and run it directly. Performance will be lower than native, but it is fully functional.

## Tracking Issue

Follow [GitHub Issues](https://github.com/winnyboy5/takewhale-core/issues) for native Windows
ARM64 release support. Once a native ARM64 Windows GitHub Actions runner becomes available
(or an alternative cross-compilation strategy is adopted), pre-built binaries will be added
to official releases.
