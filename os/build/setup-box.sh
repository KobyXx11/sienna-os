#!/bin/bash
# Prepares the SiennaOS WSL box: compilers, QEMU, fonts, image tools.
export SIENNA_STAGE=${SIENNA_STAGE:-/var/tmp/pkgs}
set -e
sed -i 's/^#\?ParallelDownloads.*/ParallelDownloads = 12/; s/^#Color/Color/' /etc/pacman.conf
if [ ! -s /etc/pacman.d/gnupg/pubring.gpg ]; then pacman-key --init; pacman-key --populate archlinux; fi
bash "$(dirname "$0")/pkg-install.sh" --sync ethtool \
  gcc make pkgconf mold rust \
  libinput seatd mesa libxkbcommon systemd-libs libdrm libdisplay-info pixman wayland xkeyboard-config \
  qemu-system-x86 qemu-img qemu-ui-sdl qemu-ui-gtk qemu-ui-opengl qemu-audio-pa \
  qemu-hw-display-virtio-vga qemu-hw-display-virtio-vga-gl qemu-hw-display-virtio-gpu qemu-hw-display-virtio-gpu-gl \
  edk2-ovmf arch-install-scripts dosfstools mtools e2fsprogs gptfdisk \
  inter-font ttf-jetbrains-mono noto-fonts-emoji socat python jq
echo; rustc --version; cargo --version; qemu-system-x86_64 --version | head -1
