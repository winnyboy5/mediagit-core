#!/bin/bash
# Build Debian package for Takewhale

set -e

VERSION="${VERSION:-0.1.0}"
ARCH="${ARCH:-amd64}"  # amd64 or arm64
MAINTAINER="Takewhale Contributors <hello@takewhale.com>"

# Create package structure
PKG_DIR="takewhale_${VERSION}_${ARCH}"
mkdir -p "${PKG_DIR}/DEBIAN"
mkdir -p "${PKG_DIR}/usr/bin"
mkdir -p "${PKG_DIR}/usr/share/doc/takewhale"
mkdir -p "${PKG_DIR}/usr/share/man/man1"

# Create control file
cat > "${PKG_DIR}/DEBIAN/control" << EOF
Package: takewhale
Version: ${VERSION}
Section: vcs
Priority: optional
Architecture: ${ARCH}
Maintainer: ${MAINTAINER}
Description: Git-based version control for large media files
 Takewhale is a modern version control system optimized for managing
 large binary files such as images, videos, 3D models, and machine
 learning datasets.
 .
 Features include:
  * Fast branch switching (under 100ms)
  * Intelligent compression and deduplication
  * Media-aware merge capabilities
  * Support for multiple cloud storage backends
  * Git-compatible workflow
Homepage: https://takewhale.com
EOF

# Copy binary (should be downloaded from release)
if [ -f "takewhale" ]; then
    cp takewhale "${PKG_DIR}/usr/bin/"
    chmod 755 "${PKG_DIR}/usr/bin/takewhale"
else
    echo "Error: takewhale binary not found"
    exit 1
fi

# Copy documentation
cat > "${PKG_DIR}/usr/share/doc/takewhale/README" << 'EOF'
Takewhale - Git-based Version Control for Large Media Files

For full documentation, visit: https://winnyboy5.github.io/takewhale-core

Quick Start:
  takewhale init           Initialize a new repository
  takewhale add <file>     Add files to staging
  takewhale commit         Create a commit
  takewhale branch <name>  Create a new branch
  takewhale merge <branch> Merge branches

For more information:
  takewhale --help
EOF

# Create changelog
cat > "${PKG_DIR}/usr/share/doc/takewhale/changelog.Debian" << EOF
takewhale (${VERSION}) unstable; urgency=medium

  * Release version ${VERSION}

 -- ${MAINTAINER}  $(date -R)
EOF

gzip -9 "${PKG_DIR}/usr/share/doc/takewhale/changelog.Debian"

# Copy copyright
cat > "${PKG_DIR}/usr/share/doc/takewhale/copyright" << 'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: takewhale
Upstream-Contact: Aswin Krishnamoorthy <licensing@takewhale.com>
Source: https://github.com/winnyboy5/takewhale-core

Files: *
Copyright: 2025-2026 Aswin Krishnamoorthy
License: BUSL-1.1
 Business Source License 1.1. This is a source-available licence, NOT an
 OSI-approved open source licence, and this package is therefore non-free by
 Debian's definition.
 .
 Production use is permitted to Small Organisations (fewer than 250 people
 and less than USD 10,000,000 annual revenue, counted with affiliates),
 provided that use does not include offering the Licensed Work, or a service
 whose primary value derives from it, to third parties as a hosted, managed,
 or software-as-a-service offering. Larger organisations need a commercial
 licence for production use. Non-production use is permitted to everyone.
 .
 Four years after a given version is published, that version becomes available
 under the Change Licence, the GNU Affero General Public License version 3 or
 later.
 .
 The full licence text is installed alongside this file as LICENSE, and is
 available at https://github.com/winnyboy5/takewhale-core/blob/main/LICENSE
 .
 For commercial licensing, contact licensing@takewhale.com
EOF

# Build package
dpkg-deb --build --root-owner-group "${PKG_DIR}"

echo "Package built successfully: ${PKG_DIR}.deb"
