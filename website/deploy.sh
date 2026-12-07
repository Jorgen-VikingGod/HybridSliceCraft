#!/usr/bin/env bash
# Builds the website and copies it to the web space at Hostinger over SSH, so hybridslicer.de
# shows exactly what website/dist/ holds: new and changed files are sent, files the build no
# longer makes are deleted there.
#
#   website/deploy.sh                 build for Cargo.toml's version and upload
#   website/deploy.sh --dry-run       show what would change, change nothing
#   SITE_VERSION=0.30.0 website/deploy.sh   link that release (see build.py)
#
# Where to: set these, for example in your shell's profile (hPanel › Erweitert › SSH-Zugang shows
# the values):
#   HOSTINGER_SSH_HOST   the server's address, like 217.65.156.43
#   HOSTINGER_SSH_PORT   its SSH port (Hostinger uses 65002)
#   HOSTINGER_SSH_USER   the user, like u123456789
#   HOSTINGER_PATH       the site's folder, by default domains/hybridslicer.de/public_html
# Your SSH key must be added in hPanel first. The release workflow does the same with secrets
# (.github/workflows/website.yml); SSH_OPTS can carry extra ssh options, as it does there.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
host=${HOSTINGER_SSH_HOST:?set HOSTINGER_SSH_HOST (see the top of this script)}
user=${HOSTINGER_SSH_USER:?set HOSTINGER_SSH_USER (see the top of this script)}
port=${HOSTINGER_SSH_PORT:-65002}
path=${HOSTINGER_PATH:-domains/hybridslicer.de/public_html}

# SKIP_BUILD=1 sends dist/ as it is (the workflow has just built it).
[ -n "${SKIP_BUILD:-}" ] || python3 "$here/build.py"
[ -f "$here/dist/index.html" ] || { echo "website/dist/ is empty: build it first" >&2; exit 1; }

# --delete keeps the server in step with dist/; .well-known is Hostinger's (certificates) and
# stays. Folders 755 and files 644, whatever the local umask is.
rsync --recursive --links --times --compress --delete --itemize-changes \
  --exclude /.well-known/ --chmod=D755,F644 \
  -e "ssh -p $port ${SSH_OPTS:-}" \
  "$@" "$here/dist/" "$user@$host:$path/"
echo "Uploaded to $user@$host:$path"
