#!/usr/bin/env bash
# Builds the transitional hybrid-slice-craft package: the package's name up to 0.28. It holds
# nothing and depends on hybridslicecraft, so `apt upgrade` installs hybridslicecraft for everyone
# who has hybrid-slice-craft, and hybridslicecraft then takes over its files
# (packaging/deb/take-over.sh). It can be removed afterwards.
#
#   transitional.sh <version> <out-dir>   → <out-dir>/hybrid-slice-craft_<version>_amd64.deb
set -euo pipefail

version=${1:?version, like 0.29.0}
out=${2:?folder for the .deb}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/pkg/DEBIAN" "$out"
cat > "$work/pkg/DEBIAN/control" <<CONTROL
Package: hybrid-slice-craft
Version: $version
Architecture: amd64
Maintainer: Jürgen Könnemann
Depends: hybridslicecraft (>= $version)
Section: oldlibs
Priority: optional
Homepage: https://github.com/Jorgen-VikingGod/HybridSliceCraft
Description: transitional package for hybridslicecraft
 HybridSliceCraft's package is now called hybridslicecraft. This package
 moves an installation over to it, and can be removed afterwards.
CONTROL
dpkg-deb -Zxz --root-owner-group -b "$work/pkg" "$out/hybrid-slice-craft_${version}_amd64.deb" >/dev/null
echo "$out/hybrid-slice-craft_${version}_amd64.deb"
