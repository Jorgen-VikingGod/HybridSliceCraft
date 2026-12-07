#!/usr/bin/env bash
# Lets the hybridslicer package take over from its older names: hybridslicecraft (0.29) and
# hybrid-slice-craft (up to 0.28).
#
#   take-over.sh <deb>   (changes the .deb in place)
#
# cargo-packager can name the package but can't write these fields, so the release workflow adds
# them after packaging. Breaks and Replaces let dpkg put hybridslicer's files in place of the old
# packages', and the transitional packages of the apt repository (packaging/apt/transitional.sh)
# move apt users over with their next upgrade.
#
# The apt repository moved with the project, from jorgen-vikinggod.github.io/HybridSliceCraft to
# jorgen-vikinggod.github.io/HybridSlicer. A post-install step points apt sources that name the old
# address at the new one, so updates keep coming; the signing key is the same.
set -euo pipefail

deb=${1:?the .deb to change}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

dpkg-deb -R "$deb" "$work/pkg"
control="$work/pkg/DEBIAN/control"
[ "$(sed -n 's/^Package: //p' "$control")" = hybridslicer ] || { echo "$deb isn't the hybridslicer package" >&2; exit 1; }
old='hybridslicecraft (<< 0.30.0~), hybrid-slice-craft (<< 0.30.0~)'
grep -q '^Breaks:' "$control" || echo "Breaks: $old" >> "$control"
grep -q '^Replaces:' "$control" || echo "Replaces: $old" >> "$control"

postinst="$work/pkg/DEBIAN/postinst"
[ -e "$postinst" ] || printf '#!/bin/sh\nset -e\n' > "$postinst"
cat >> "$postinst" <<'SCRIPT'
# HybridSlicer's apt repository moved with the project (was HybridSliceCraft).
if [ "$1" = configure ]; then
  for f in /etc/apt/sources.list /etc/apt/sources.list.d/*.list /etc/apt/sources.list.d/*.sources; do
    [ -f "$f" ] || continue
    if grep -q 'jorgen-vikinggod\.github\.io/HybridSliceCraft' "$f"; then
      sed -i 's#jorgen-vikinggod\.github\.io/HybridSliceCraft#jorgen-vikinggod.github.io/HybridSlicer#g' "$f"
    fi
  done
fi
SCRIPT
chmod 755 "$postinst"

# xz, which every dpkg reads (Ubuntu's own builds default to zstd, which older Debian can't).
dpkg-deb -Zxz --root-owner-group -b "$work/pkg" "$deb" >/dev/null
dpkg-deb -f "$deb" Package Version Breaks Replaces
