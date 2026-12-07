#!/usr/bin/env bash
# Builds a signed apt repository in a folder, ready to be served as a website.
#
#   publish.sh <repo-dir> <deb> [<deb> ...]
#
# The folder may already hold an earlier repository; the new packages are added
# and the newest KEEP versions are kept. The repository is signed with the GPG
# key named in APT_GPG_KEY_ID, which must already be in the keyring (the
# workflow imports it). Set APT_SKIP_SIGNING=1 to leave it unsigned for a local try.
#
# Needs: apt-utils (apt-ftparchive), gnupg, gzip.
set -euo pipefail

repo=${1:?repository folder}
shift
[ "$#" -gt 0 ] || { echo "no .deb files given" >&2; exit 1; }

KEEP=${KEEP:-5}
SUITE=${APT_SUITE:-stable}
ARCHES=${APT_ARCHES:-amd64}

mkdir -p "$repo/pool/main"
# Under the Debian name <package>_<version>_<arch>.deb, whatever the release calls the file
# (hybridslicer-<version>-linux-x86_64.deb), so the pruning below finds each package's versions.
for deb in "$@"; do
  field() { dpkg-deb --field "$deb" "$1"; }
  cp -f "$deb" "$repo/pool/main/$(field Package)_$(field Version)_$(field Architecture).deb"
done

# Keep only the newest few packages of each name.
for name in $(ls "$repo/pool/main" | sed 's/_.*//' | sort -u); do
  ls "$repo/pool/main/${name}"_*.deb | sort -V | head -n -"$KEEP" | xargs -r rm -f --
done

cd "$repo"
for arch in $ARCHES; do
  dir=dists/$SUITE/main/binary-$arch
  mkdir -p "$dir"
  apt-ftparchive --arch "$arch" packages pool > "$dir/Packages"
  gzip -9fk "$dir/Packages"
done

apt-ftparchive \
  -o "APT::FTPArchive::Release::Origin=HybridSlicer" \
  -o "APT::FTPArchive::Release::Label=HybridSlicer" \
  -o "APT::FTPArchive::Release::Suite=$SUITE" \
  -o "APT::FTPArchive::Release::Codename=$SUITE" \
  -o "APT::FTPArchive::Release::Architectures=$ARCHES" \
  -o "APT::FTPArchive::Release::Components=main" \
  release "dists/$SUITE" > "dists/$SUITE/Release"

if [ "${APT_SKIP_SIGNING:-0}" = 1 ]; then
  echo "Left unsigned (APT_SKIP_SIGNING=1)."
else
  : "${APT_GPG_KEY_ID:?set APT_GPG_KEY_ID to the signing key}"
  gpg_args=(--batch --yes --pinentry-mode loopback --local-user "$APT_GPG_KEY_ID")
  [ -n "${APT_GPG_PASSPHRASE:-}" ] && gpg_args+=(--passphrase "$APT_GPG_PASSPHRASE")
  gpg "${gpg_args[@]}" --clearsign -o "dists/$SUITE/InRelease" "dists/$SUITE/Release"
  gpg "${gpg_args[@]}" --armor --detach-sign -o "dists/$SUITE/Release.gpg" "dists/$SUITE/Release"
  # The public key people add to their system, in the binary form apt expects.
  gpg --batch --yes --export "$APT_GPG_KEY_ID" > hybridslicer.gpg
  # The same key under the name the instructions used while the project was HybridSliceCraft.
  cp hybridslicer.gpg hybridslicecraft.gpg
fi

# Tell visitors how to use it.
cat > index.html <<'HTML'
<!doctype html>
<meta charset="utf-8">
<title>HybridSlicer apt repository</title>
<body style="font:16px/1.5 system-ui;max-width:46rem;margin:2rem auto;padding:0 1rem">
<h1>HybridSlicer apt repository</h1>
<p>For Debian, Ubuntu and relatives on 64-bit PCs. Run:</p>
<pre>sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://jorgen-vikinggod.github.io/HybridSlicer/hybridslicer.gpg \
  | sudo tee /etc/apt/keyrings/hybridslicer.gpg &gt;/dev/null
echo "deb [signed-by=/etc/apt/keyrings/hybridslicer.gpg] https://jorgen-vikinggod.github.io/HybridSlicer stable main" \
  | sudo tee /etc/apt/sources.list.d/hybridslicer.list
sudo apt update
sudo apt install hybridslicer</pre>
<p>Updates then come with the rest of your system.</p>
<p>HybridSlicer was called HybridSliceCraft up to version 0.29, and its package
<code>hybridslicecraft</code> (up to 0.28 <code>hybrid-slice-craft</code>). If you have one of those, the
next <code>sudo apt upgrade</code> installs <code>hybridslicer</code> in its place, once your apt source
names this address (<code>sudo sed -i 's#github.io/HybridSliceCraft#github.io/HybridSlicer#'
/etc/apt/sources.list.d/*.list</code>); afterwards <code>sudo apt remove hybridslicecraft hybrid-slice-craft</code> clears
away the empty packages that did it.</p>
<p><a href="https://github.com/Jorgen-VikingGod/HybridSlicer">Project page</a></p>
HTML
touch .nojekyll
