#!/usr/bin/env bash
# Lets the hybridslicecraft package take over from hybrid-slice-craft, its name up to 0.28.
#
#   take-over.sh <deb>   (changes the .deb in place)
#
# cargo-packager can name the package but can't write these fields, so the release workflow adds
# them after packaging. Breaks and Replaces let dpkg put hybridslicecraft's files
# (/usr/bin/hybridslicecraft…) in place of hybrid-slice-craft's, and the transitional
# hybrid-slice-craft package of the apt repository (packaging/apt/transitional.sh) moves apt
# users over with their next upgrade.
set -euo pipefail

deb=${1:?the .deb to change}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

dpkg-deb -R "$deb" "$work/pkg"
control="$work/pkg/DEBIAN/control"
[ "$(sed -n 's/^Package: //p' "$control")" = hybridslicecraft ] || { echo "$deb isn't the hybridslicecraft package" >&2; exit 1; }
grep -q '^Breaks:' "$control" || echo 'Breaks: hybrid-slice-craft (<< 0.29.0~)' >> "$control"
grep -q '^Replaces:' "$control" || echo 'Replaces: hybrid-slice-craft (<< 0.29.0~)' >> "$control"
# xz, which every dpkg reads (Ubuntu's own builds default to zstd, which older Debian can't).
dpkg-deb -Zxz --root-owner-group -b "$work/pkg" "$deb" >/dev/null
dpkg-deb -f "$deb" Package Version Breaks Replaces
