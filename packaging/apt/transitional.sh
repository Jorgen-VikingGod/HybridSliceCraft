#!/usr/bin/env bash
# Builds the transitional packages for the package's older names: hybridslicecraft (0.29) and
# hybrid-slice-craft (up to 0.28). They hold nothing and depend on hybridslicer, so `apt upgrade`
# installs hybridslicer for everyone who has one of them, and hybridslicer then takes over their
# files (packaging/deb/take-over.sh). They can be removed afterwards.
#
#   transitional.sh <version> <out-dir>   → <out-dir>/<old name>_<version>_amd64.deb for each
set -euo pipefail

version=${1:?version, like 0.30.0}
out=${2:?folder for the .deb files}
mkdir -p "$out"

for name in hybridslicecraft hybrid-slice-craft; do
  work=$(mktemp -d)
  mkdir -p "$work/pkg/DEBIAN"
  cat > "$work/pkg/DEBIAN/control" <<CONTROL
Package: $name
Version: $version
Architecture: amd64
Maintainer: Jürgen Könnemann
Depends: hybridslicer (>= $version)
Section: oldlibs
Priority: optional
Homepage: https://github.com/Jorgen-VikingGod/HybridSlicer
Description: transitional package for hybridslicer
 HybridSliceCraft is now called HybridSlicer, and its package hybridslicer.
 This package moves an installation over to it, and can be removed
 afterwards.
CONTROL
  dpkg-deb -Zxz --root-owner-group -b "$work/pkg" "$out/${name}_${version}_amd64.deb" >/dev/null
  rm -rf "$work"
  echo "$out/${name}_${version}_amd64.deb"
done
