# Takewhale Chocolatey Uninstallation Script

$ErrorActionPreference = 'Stop'

$packageName = 'takewhale'

# Remove shim
Uninstall-BinFile -Name "takewhale"
