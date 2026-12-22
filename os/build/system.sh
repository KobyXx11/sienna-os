# The parts of the system that Sienna brings itself. Used by make-image.sh and
# make-update.sh, so an update holds exactly what a new disk would.
OS=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
BIN=${BIN:-/build/target/release}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$OS/../Cargo.toml" | head -1)

# programs DIR
programs() {
  for p in sienna-shell sienna-shell-gpu sienna-apps sienna-helper sienna-disk; do
    install -Dm755 "$BIN/$p" "$1/usr/bin/$p"; strip --strip-debug "$1/usr/bin/$p"
  done
}

# overlay DIR
overlay() {
  # Files come from a Windows folder, so set owners and permissions here.
  cp -r --no-preserve=all "$OS/root/." "$1/"
  chmod 755 "$1" "$1"/usr/bin/sienna-{login,session} "$1/usr/local/bin/xdg-open" "$1"/usr/lib/sienna/*
  mkdir -p "$1/etc/kernel" "$1/usr/share/sienna"
  echo 'root=LABEL=sienna rw quiet loglevel=3 systemd.show_status=false rd.systemd.show_status=false rd.udev.log_level=3 vt.global_cursor_default=0 panic=20' > "$1/etc/kernel/cmdline"
  "$BIN/sienna-apps" make-splash "$1/usr/share/sienna/splash.bmp"
  # What "Delete App" has to leave alone.
  grep -v '^#' "$OS/packages.txt" | tr -d '\r' | grep . | sort -u > "$1/usr/share/sienna/keep.txt"
  sed "s/VERSION_HERE/$VERSION/" "$OS/root/etc/os-release.sienna" > "$1/etc/os-release.sienna"
  # Sienna's own source, for Claude in Sienna: see usr/lib/sienna/claude.
  (cd "$OS/.." && tar --zstd --owner=0 --group=0 --mode='u+rw,go+r,go-w,a-x,a+X' --sort=name --exclude=target --exclude=.git --exclude='*.exe' --exclude='*.local.md' --exclude='.claude' \
    -cf "$1/usr/share/sienna/source.tar.zst" .gitattributes .gitignore Cargo.toml Cargo.lock *.md LICENSE *.bat crates docs launcher os protocol)
  printf '{"version": "%s", "date": "%s"}\n' "$VERSION" "$(date +%F)" > "$1/usr/share/sienna/version.json"
}
