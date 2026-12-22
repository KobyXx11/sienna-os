#!/bin/bash
# Makes an update of Sienna from what was built last, for the button in System
# Settings > Software Update. Run inside the SiennaOS WSL box as root.
#   make-update.sh KEYFILE FOLDER "What's new, in one line" "Something else"...
# The version is the one in Cargo.toml: raise it before building. FOLDER is
# "Updates" on Sienna's drive; the file in there is called sienna.update.
# KEYFILE is the secret key. It belongs to nobody else and never in the project.
set -euo pipefail
. "$(dirname "$0")/system.sh"
KEY=$1; TO=$2; shift 2
[ $# -gt 0 ] || { echo "Say what's new, in at least one line." >&2; exit 1; }
# Everything has to be built from the same version.
for p in sienna-apps sienna-shell sienna-shell-gpu; do grep -qaF "$VERSION" "$BIN/$p" || { echo "$p isn't version $VERSION. Build everything first." >&2; exit 1; }; done
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
programs "$T/new"; overlay "$T/new"
"$BIN/sienna-update" make "$KEY" "$T/new" "$T/sienna.update" "$VERSION" "$(date +%F)" "$OS/packages.txt" "$@"
"$BIN/sienna-update" show "$T/sienna.update"
mkdir -p "$TO"; cp "$T/sienna.update" "$TO/sienna.update.part"; mv "$TO/sienna.update.part" "$TO/sienna.update"
echo "It's in $TO"
