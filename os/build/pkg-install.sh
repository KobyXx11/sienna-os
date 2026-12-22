#!/bin/bash
# Installs Arch packages, downloading them with Windows' curl.exe because the
# WSL network path can be very slow on some PCs. Signatures are still checked
# by pacman. usage: pkg-install.sh [--sync] [--download-only] pkg...
set -e
SYNC=0; DL=0
while [[ "$1" == --* ]]; do case "$1" in --sync) SYNC=1;; --download-only) DL=1;; esac; shift; done
M=https://fastly.mirror.pkgbuild.com
CURL=/mnt/c/Windows/System32/curl.exe
PAC=(pacman); [ -z "${PACMAN_CONF:-}" ] || PAC=(pacman --config "$PACMAN_CONF" --gpgdir /etc/pacman.d/gnupg)
STAGE=${SIENNA_STAGE:-/var/tmp/pkgs}; mkdir -p "$STAGE"; WSTAGE=$(wslpath -m "$STAGE")
get() { "$CURL" --parallel --parallel-max 12 --fail --location --silent --show-error --retry 4 --retry-delay 1 -K "$WSTAGE/list.txt"; }
if [ -z "${PACMAN_CONF:-}" ] && { [ $SYNC = 1 ] || [ ! -f /var/lib/pacman/sync/extra.db ]; }; then
  : > "$STAGE/list.txt"
  for r in core extra multilib; do printf 'url = "%s/%s/os/x86_64/%s.db"\noutput = "%s/%s.db"\n' $M $r $r "$WSTAGE" $r >> "$STAGE/list.txt"; done
  get; mkdir -p /var/lib/pacman/sync; cp "$STAGE"/{core,extra,multilib}.db /var/lib/pacman/sync/; rm -f "$STAGE"/*.db
fi
"${PAC[@]}" -Sup --needed --print-format '%l' "$@" | grep '^http' > /tmp/urls || true
if [ -s /tmp/urls ]; then
  : > "$STAGE/list.txt"
  while read -r u; do f=${u##*/}; for x in "" .sig; do printf 'url = "%s"\noutput = "%s/%s"\n' "$u$x" "$WSTAGE" "${f//:/@@}$x" >> "$STAGE/list.txt"; done; done < /tmp/urls
  echo "downloading $(wc -l < /tmp/urls) packages through Windows"; T=$SECONDS; get
  echo "downloaded $(du -sm "$STAGE" | cut -f1) MB in $((SECONDS-T))s"
  mkdir -p /var/cache/pacman/pkg; # Windows file names can't hold ":", which marks a package epoch.
  for f in "$STAGE"/*.pkg.tar.*; do b=${f##*/}; cp "$f" "/var/cache/pacman/pkg/${b//@@/:}"; done; rm -f "$STAGE"/*
fi
[ $DL = 1 ] || pacman -Su --noconfirm --needed --noprogressbar "$@"
