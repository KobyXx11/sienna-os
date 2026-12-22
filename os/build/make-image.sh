#!/bin/bash
# Builds the Sienna disk image. Run as root inside the SiennaOS WSL box.
#   make-image.sh           build the disk image (packages already in place are kept)
#   make-image.sh --fresh   the same, but from nothing
#   make-image.sh --update  bring the disk you use up to date, keeping everything on it
set -euo pipefail
. "$(dirname "$0")/system.sh"
ROOT=${ROOT:-/build/root}
IMG=${IMG:-/var/lib/sienna/sienna.img}
SIZE_GB=${SIZE_GB:-32}
CACHE=/var/cache/pacman/pkg
step() { printf '== %-46s %4ss\n' "$*" "$SECONDS"; }

mounts() {
  mkdir -p "$ROOT"/{proc,sys,dev,run,tmp}
  mountpoint -q "$ROOT/proc" || mount -t proc proc "$ROOT/proc"
  mountpoint -q "$ROOT/sys" || mount -t sysfs -o ro sys "$ROOT/sys"
  mountpoint -q "$ROOT/dev" || mount --bind /dev "$ROOT/dev"
  mountpoint -q "$ROOT/run" || mount -t tmpfs run "$ROOT/run"
  mountpoint -q "$ROOT/tmp" || mount -t tmpfs tmp "$ROOT/tmp"
}
unmounts() { for m in tmp run dev sys proc; do ! mountpoint -q "$ROOT/$m" || umount -l "$ROOT/$m"; done; }
trap unmounts EXIT

box_scripts() {
  for f in run-vm fill-disk; do tr -d '\r' < "$OS/build/$f.sh" > "/opt/sienna/$f.sh"; chmod 755 "/opt/sienna/$f.sh"; done
}

# Installs whatever is missing from packages.txt into $ROOT.
packages() {
  PKGS=$(grep -v '^#' "$OS/packages.txt" | tr -d '\r' | sort -u | tr '\n' ' ')
  STAMP="$ROOT/var/lib/sienna-packages"
  [ "$(cat "$STAMP" 2>/dev/null)" != "$PKGS" ] || return 0
  mkdir -p "$ROOT"/{var/lib/pacman/sync,etc}
  cat > /tmp/pacman-image.conf <<X
[options]
RootDir = $ROOT
DBPath = $ROOT/var/lib/pacman
CacheDir = $CACHE
HookDir = $ROOT/etc/pacman.d/hooks
Architecture = auto
SigLevel = Required DatabaseOptional
NoExtract = usr/share/doc/* usr/share/gtk-doc/* usr/share/info/* usr/share/help/* usr/share/man/*
[core]
Include = /etc/pacman.d/mirrorlist
[extra]
Include = /etc/pacman.d/mirrorlist
[multilib]
Include = /etc/pacman.d/mirrorlist
X
  cp -p /var/lib/pacman/sync/{core,extra,multilib}.db "$ROOT/var/lib/pacman/sync/"
  step "downloading packages"
  PACMAN_CONF=/tmp/pacman-image.conf bash "$OS/build/pkg-install.sh" --download-only $PKGS
  mounts; overlay "$ROOT"
  step "installing packages"
  pacman --config /tmp/pacman-image.conf --gpgdir /etc/pacman.d/gnupg -Su --needed --noconfirm --ask 4 --noprogressbar --overwrite '*' $PKGS > /build/log/pacstrap.log 2>&1 || { grep -v 'up to date' /build/log/pacstrap.log | tail -12; exit 1; }
  echo "$PKGS" > "$STAMP"
}

# Services, and Edge if its file is given. Safe to repeat.
settle() {
  C="chroot $ROOT"
  $C /usr/lib/sienna/settle
  cp "$ROOT/etc/os-release.sienna" "$ROOT/etc/os-release"
  if [ -n "${EDGE_DEB:-}" ] && ! $C pacman -Q microsoft-edge-stable >/dev/null 2>&1; then
    step "adding Microsoft Edge"; mkdir -p "$ROOT/var/tmp"; cp "$EDGE_DEB" "$ROOT/var/tmp/edge.deb"
    # Inside a folder pacman can't work out how much room there is.
    sed '/^CheckSpace/d' "$ROOT/etc/pacman.conf" > "$ROOT/var/tmp/pacman.conf"
    $C env PACMAN_ARGS="--config /var/tmp/pacman.conf" /usr/lib/sienna/get-edge /var/tmp/edge.deb > /build/log/edge.log 2>&1 || { tail -5 /build/log/edge.log; exit 1; }
    rm -f "$ROOT/var/tmp/edge.deb" "$ROOT/var/tmp/pacman.conf"
  fi
}

boot_file() {
  step "building the boot file"
  chroot "$ROOT" mkinitcpio -p linux > /build/log/mkinitcpio.log 2>&1 || { tail -20 /build/log/mkinitcpio.log; exit 1; }
  rm -f "$ROOT"/boot/initramfs*
}

if [ "${1:-}" = --update ]; then
  # Brings the disk you use up to date and keeps everything on it.
  exec 9>/run/sienna-disk.lock
  flock -n 9 || { echo "Shut Sienna down first."; exit 1; }
  pgrep -f 'qemu-system-x86_64 -name Sienna' >/dev/null && { echo "Shut Sienna down first."; exit 1; }
  ROOT=/run/sienna-disk; mkdir -p $ROOT
  at() { sgdisk -i "$1" "$IMG" | awk -v k="$2" 'index($0, k) {print $3 * 512}'; }
  mount -o "loop,offset=$(at 2 'First sector'),sizelimit=$(at 2 'Partition size')" "$IMG" $ROOT
  trap 'umount $ROOT/efi 2>/dev/null; unmounts; umount $ROOT' EXIT
  mkdir -p $ROOT/efi; mount -o "loop,offset=$(at 1 'First sector'),sizelimit=$(at 1 'Partition size')" "$IMG" $ROOT/efi
  skel() { (cd "$ROOT/etc/skel" && find . -type f | LC_ALL=C sort); }
  BEFORE=$(skel)
  packages; mounts; step "adding Sienna"; programs "$ROOT"; overlay "$ROOT"; settle; boot_file
  # Files that every home folder gets and that are new since last time. Older
  # ones may have been deleted on purpose. With extra space, home is elsewhere.
  if [ ! -e "$ROOT/etc/sienna/more-space" ]; then
    comm -13 <(echo "$BEFORE") <(skel) | while IFS= read -r f; do
      [ -e "$ROOT/home/sienna/$f" ] || install -D -o 1000 -g 1000 -m 644 "$ROOT/etc/skel/$f" "$ROOT/home/sienna/$f"
    done
  fi
  install -Dm755 "$BIN/sienna-bridge" /opt/sienna/sienna-bridge; box_scripts
  sync; step "updated"; exit 0
fi
if [ "${1:-}" = --fresh ] || [ ! -f "$ROOT/.configured" ]; then unmounts; rm -rf "$ROOT"; fi
packages
mounts
step "adding Sienna"
programs "$ROOT"; overlay "$ROOT"; mkdir -p "$ROOT/efi/EFI/BOOT"
C="chroot $ROOT"
install -Dm755 "$BIN/sienna-bridge" /opt/sienna/sienna-bridge; box_scripts
if [ ! -f "$ROOT/.configured" ]; then
  step "setting up the system"
  sed -i 's/^#\(en_US.UTF-8\|en_GB.UTF-8\)/\1/' "$ROOT/etc/locale.gen"; $C locale-gen >/dev/null
  echo 'LANG=en_US.UTF-8' > "$ROOT/etc/locale.conf"; echo sienna > "$ROOT/etc/hostname"; echo 'KEYMAP=us' > "$ROOT/etc/vconsole.conf"
  printf '127.0.0.1 localhost sienna\n::1 localhost\n' > "$ROOT/etc/hosts"
  ln -sf "$(readlink /etc/localtime || echo /usr/share/zoneinfo/UTC)" "$ROOT/etc/localtime"
  printf 'LABEL=sienna / ext4 rw,noatime 0 1\nLABEL=SIENNA_EFI /efi vfat umask=0077,noauto,x-systemd.automount 0 2\n' > "$ROOT/etc/fstab"
  cat > "$ROOT/etc/pacman.conf" <<'X'
[options]
HoldPkg = pacman glibc
Architecture = auto
CheckSpace
ParallelDownloads = 6
DownloadUser = alpm
SigLevel = Required DatabaseOptional
LocalFileSigLevel = Optional
# Sienna's own versions of these stay in place when Arch updates them.
NoExtract = etc/skel/.bashrc etc/skel/.bash_profile
[core]
Include = /etc/pacman.d/mirrorlist
[extra]
Include = /etc/pacman.d/mirrorlist
[multilib]
Include = /etc/pacman.d/mirrorlist
X
  printf 'Server = https://fastly.mirror.pkgbuild.com/$repo/os/$arch\nServer = https://geo.mirror.pkgbuild.com/$repo/os/$arch\n' > "$ROOT/etc/pacman.d/mirrorlist"
  $C pacman-key --init >/dev/null 2>&1; $C pacman-key --populate archlinux >/dev/null 2>&1; $C gpgconf --homedir /etc/pacman.d/gnupg --kill all 2>/dev/null || true
  rm -f "$ROOT/etc/os-release"; cp "$ROOT/etc/os-release.sienna" "$ROOT/etc/os-release"
  $C useradd -m -G wheel,video,input,audio -s /bin/bash -c 'Sienna User' sienna; $C passwd -d sienna >/dev/null; $C passwd -l root >/dev/null
  echo '%wheel ALL=(ALL:ALL) ALL' > "$ROOT/etc/sudoers.d/wheel"; chmod 440 "$ROOT/etc/sudoers.d/wheel"
  $C systemctl set-default graphical.target >/dev/null 2>&1
  $C systemctl --global enable pipewire.socket pipewire-pulse.socket wireplumber.service >/dev/null 2>&1
  step "preparing Windows support"
  $C runuser -u sienna -- env HOME=/home/sienna WINEDEBUG=-all WINEDLLOVERRIDES='mscoree=;mshtml=' sh -c 'cd; timeout 240 wineboot --init; timeout 60 wineserver -w' > /build/log/wineboot.log 2>&1 || echo "   (Windows support will be set up on first use instead)"
  touch "$ROOT/.configured"
fi
# Start with the keyboard and clock style this PC uses.
if [ ! -f "$ROOT/home/sienna/.config/sienna/settings.json" ]; then
  mkdir -p "$ROOT/home/sienna/.config/sienna"
  echo "{\"key_layout\": \"${KEYS:-us}\", \"clock_24h\": ${CLOCK_24H:-false}}" > "$ROOT/home/sienna/.config/sienna/settings.json"
fi
settle
ln -sf ../run/systemd/resolve/stub-resolv.conf "$ROOT/etc/resolv.conf"
# Refresh the user's copies of files that are part of the look.
cp -r "$ROOT/etc/skel/." "$ROOT/home/sienna/"; $C chown -R sienna:sienna /home/sienna
if [ -n "${NEW_BOOT:-}" ] || [ ! -f "$ROOT/efi/EFI/BOOT/BOOTX64.EFI" ]; then
  boot_file
fi
unmounts

step "writing the disk image"
mkdir -p "$(dirname "$IMG")"; T="$IMG.new"; rm -f "$T"; truncate -s "${SIZE_GB}G" "$T"
sgdisk -og -n 1:2048:+512M -t 1:ef00 -c 1:EFI -n 2:0:0 -t 2:8304 -c 2:Sienna "$T" >/dev/null
P1=$((2048 * 512)); P2=$(sgdisk -i 2 "$T" | awk '/First sector/{print $3 * 512}'); N2=$(sgdisk -i 2 "$T" | awk '/Partition size/{print $3 * 512}')
E=/tmp/efi.img; rm -f $E; truncate -s 512M $E; mkfs.fat -F32 -n SIENNA_EFI $E >/dev/null; mcopy -s -i $E "$ROOT/efi/EFI" ::
dd if=$E of="$T" bs=1M seek=$((P1 / 1048576)) conv=notrunc,sparse status=none; rm -f $E
mke2fs -q -t ext4 -L sienna -m 1 -E "offset=$P2,lazy_itable_init=1,lazy_journal_init=1" -d "$ROOT" "$T" "$((N2 / 1024))k" 2>&1 | grep -v '^$' || true
mv "$T" "$IMG"
step "done: $(du -h "$IMG" | cut -f1) used of ${SIZE_GB} GB"
