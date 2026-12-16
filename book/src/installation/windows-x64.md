# Windows x64 Installation

Takewhale-Core provides native Windows binaries for x64 systems (Windows 10/11).

## Quick Install (Recommended)

Download and extract the release ZIP:

```powershell
Invoke-WebRequest -Uri "https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-windows.zip" -OutFile takewhale.zip
Expand-Archive takewhale.zip -DestinationPath "$env:LOCALAPPDATA\Takewhale\bin"
```

Then add `%LOCALAPPDATA%\Takewhale\bin` to your `PATH`.

## Chocolatey and winget

> **Not published.** Takewhale is not on Chocolatey or winget — there is no
> publishing step for either in `.github/workflows`. `choco install
> takewhale-core` and `winget install Takewhale.TakewhaleCore` will both fail.

## Alternative Installation Methods

### Direct Download

1. Download the latest ZIP from [GitHub Releases](https://github.com/winnyboy5/takewhale-core/releases): `takewhale-0.8.0-rc.1-x86_64-windows.zip`
2. Extract the archive
3. Move `takewhale.exe` and `takewhale-server.exe` to a directory on your PATH

### Manual Binary Installation

```powershell
# Download ZIP archive
Invoke-WebRequest -Uri "https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-windows.zip" -OutFile "takewhale.zip"

# Extract (contains takewhale.exe + takewhale-server.exe)
$dest = "$env:LOCALAPPDATA\Takewhale\bin"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Expand-Archive -Path takewhale.zip -DestinationPath $dest -Force

# Add to PATH
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath -notlike "*$dest*") {
    [Environment]::SetEnvironmentVariable("Path", "$userPath;$dest", "User")
}

# Restart terminal, then verify
takewhale --version
```

## Desktop App

The desktop app's NSIS installer and MSI add their install folder to the front of your user PATH, so `takewhale` works in a new terminal. Uninstalling removes only that entry. See [Desktop App](../guides/desktop-app.md#installing).

## Post-Installation Setup

### PowerShell Completions

```powershell
# Generate completions
takewhale completions powershell > $PROFILE\..\Completions\takewhale.ps1

# Enable completions in profile
Add-Content $PROFILE "`nImport-Module `"$PROFILE\..\Completions\takewhale.ps1`""
```

### Git Bash Completions (if using Git Bash on Windows)

```bash
takewhale completions bash > ~/.bash_completion.d/takewhale
```

### Environment Variables

Set via System Properties or PowerShell:

```powershell
# Optional: Enable debug logging
[Environment]::SetEnvironmentVariable("TAKEWHALE_LOG", "info", "User")
```

Backend and storage location are **per repository**, not global: they are
set in that repo's `.takewhale/config.toml` (written by `takewhale init`).
There is no environment variable for either.

## System Requirements

- **Windows Version**: Windows 10 (1809+) or Windows 11
- **CPU**: x64 processor (Intel, AMD)
- **RAM**: 1GB minimum, 4GB recommended
- **Disk**: 100MB for binaries
- **Dependencies**: Visual C++ Redistributable 2015-2022 (included in installer)

### Visual C++ Redistributable

The MSI installer includes required dependencies. For manual installation:

```powershell
# Download and install VC++ Redistributable
Invoke-WebRequest -Uri "https://aka.ms/vs/17/release/vc_redist.x64.exe" -OutFile "vc_redist.x64.exe"
.\vc_redist.x64.exe /install /quiet /norestart
```

## Verification

```powershell
# Check version
takewhale --version

# Verify a repository's integrity (run inside a repo)
takewhale fsck --full

# Create test repository
mkdir C:\test-takewhale
cd C:\test-takewhale
takewhale init
```

Expected output:
```
takewhale-core 0.3.0-rc.5
✓ All checks passed
✓ Initialized empty Takewhale repository in .takewhale/
```

## Windows-Specific Configuration

### Long Path Support (Required for Deep Repositories)

Enable long path support in Windows:

```powershell
# Run as Administrator
New-ItemProperty -Path "HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem" `
  -Name "LongPathsEnabled" -Value 1 -PropertyType DWORD -Force
```

### Windows Defender Exclusions

For better performance, exclude Takewhale directories:

```powershell
# Run as Administrator
Add-MpPreference -ExclusionPath "C:\Program Files\Takewhale"
Add-MpPreference -ExclusionPath "$env:USERPROFILE\.takewhale"
```

## Troubleshooting

### "takewhale is not recognized"

```powershell
# Check if in PATH
$env:Path -split ';' | Select-String takewhale

# If not found, add to PATH
$oldPath = [Environment]::GetEnvironmentVariable("Path", "User")
$newPath = "$oldPath;C:\Program Files\Takewhale"
[Environment]::SetEnvironmentVariable("Path", $newPath, "User")

# Restart PowerShell
```

### Permission Denied

```powershell
# Run PowerShell as Administrator
Start-Process powershell -Verb RunAs

# Or adjust execution policy
Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser
```

### Visual C++ Runtime Error

```powershell
# Install missing runtime
choco install vcredist140

# Or download directly
Invoke-WebRequest -Uri "https://aka.ms/vs/17/release/vc_redist.x64.exe" -OutFile "vc_redist.x64.exe"
.\vc_redist.x64.exe /install /quiet /norestart
```

### Slow Performance on Network Drives

Real-time antivirus scanning and the Windows search indexer are the usual
cause: every chunk Takewhale writes is a new file, so an object store is exactly
the shape that makes both work hardest.

**This is not something Takewhale config can switch off** — earlier revisions of
this page showed `[performance] disable_indexing` / `bypass_cache_manager`,
which are not settings and never were. Because unknown keys are silently
discarded, that block looked like it applied and did nothing at all.

Set the exclusions in Windows instead, for both the repository and its object
store (elevated PowerShell):

```powershell
Add-MpPreference -ExclusionPath "C:\path\to\my-media-project"
Add-MpPreference -ExclusionProcess "takewhale.exe"
```

Then exclude the same folder from the search indexer via
**Settings → Privacy & security → Searching Windows → Exclude folders**.

If the working tree itself lives on a network share, prefer keeping the repo on
a local disk and pointing the remote at the network location — Takewhale's object
store does many small writes, which is the worst case for SMB round trips.

### Chocolatey Not Found

```powershell
# Install Chocolatey first
Set-ExecutionPolicy Bypass -Scope Process -Force
[System.Net.ServicePointManager]::SecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol -bor 3072
iex ((New-Object System.Net.WebClient).DownloadString('https://community.chocolatey.org/install.ps1'))
```

## Integration with Windows Tools

### Windows Terminal

Add Takewhale-specific profile:

```json
// settings.json
{
  "profiles": {
    "list": [
      {
        "name": "Takewhale",
        "commandline": "powershell.exe -NoExit -Command \"cd $env:USERPROFILE\\repos\"",
        "icon": "C:\\Program Files\\Takewhale\\icon.ico"
      }
    ]
  }
}
```

### VS Code Integration

Install the Takewhale extension:

```powershell
code --install-extension takewhale.takewhale-vscode
```

### File Explorer Context Menu

Right-click integration (requires registry edit):

```powershell
# Run as Administrator
$regPath = "HKCU:\Software\Classes\Directory\shell\Takewhale"
New-Item -Path $regPath -Force
New-ItemProperty -Path $regPath -Name "(Default)" -Value "Open Takewhale Here" -Force
New-ItemProperty -Path $regPath -Name "Icon" -Value "C:\Program Files\Takewhale\takewhale.exe" -Force

$commandPath = "$regPath\command"
New-Item -Path $commandPath -Force
New-ItemProperty -Path $commandPath -Name "(Default)" -Value "wt.exe -d `"%V`" powershell.exe -NoExit -Command takewhale status" -Force
```

## Updating

### Manual Update

1. Download latest ZIP from [GitHub Releases](https://github.com/winnyboy5/takewhale-core/releases)
2. Extract and replace the binaries in your install directory

## Uninstalling

### Via Chocolatey

```powershell
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Takewhale"
```

### Via Windows Settings

1. Open Settings → Apps → Installed apps
2. Find "Takewhale-Core"
3. Click "Uninstall"

### Manual Uninstall

```powershell
# Remove program files
Remove-Item "C:\Program Files\Takewhale" -Recurse -Force

# Remove user data
Remove-Item "$env:USERPROFILE\.takewhale" -Recurse -Force

# Remove from PATH
$oldPath = [Environment]::GetEnvironmentVariable("Path", "User")
$newPath = ($oldPath -split ';' | Where-Object { $_ -notlike '*Takewhale*' }) -join ';'
[Environment]::SetEnvironmentVariable("Path", $newPath, "User")
```

## WSL2 Integration

Use Windows Takewhale from WSL2:

```bash
# Add Windows PATH to WSL
echo 'export PATH="$PATH:/mnt/c/Program Files/Takewhale"' >> ~/.bashrc
source ~/.bashrc

# Create alias
echo 'alias takewhale="/mnt/c/Program\ Files/Takewhale/takewhale.exe"' >> ~/.bashrc
```

## Next Steps

- [Quickstart Guide](../quickstart.md) - Get started in 5 minutes
- [Configuration](../configuration.md) - Customize Takewhale
- [CLI Reference](../cli/README.md) - Learn all commands
- [Windows-Specific Tips](../guides/troubleshooting.md#windows) - Platform-specific guidance
