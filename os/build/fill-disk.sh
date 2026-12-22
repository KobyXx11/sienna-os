#!/bin/bash
# Makes a fresh disk image of a given size with Sienna on it, and checks it.
# "sienna-bridge send-disk" runs this for "Swap to Sienna" the first time, and
# then sends the result to Windows. (Connecting a disk to WSL instead goes wrong
# when it's done with administrator rights: WSL can't disconnect it again.)
#   fill-disk.sh FILE BYTES
set -euo pipefail
IMG=${IMG:-/var/lib/sienna/sienna.img}
NEW=${1:?file}; WANT=${2:?size in bytes}
DEV=
die() { echo "$*" >&2; exit 1; }
done_with() { umount /run/sienna-a /run/sienna-b 2>/dev/null || true; [ -z "$DEV" ] || losetup -d "$DEV" 2>/dev/null || true; }
trap done_with EXIT
[ -f "$IMG" ] || die "Sienna's own disk is missing"
[ $((WANT % 1048576)) = 0 ] || die "the new disk has an odd size"
# Nothing else may use Sienna's disk until the copy is finished and checked.
exec 9>/run/sienna-disk.lock
flock -w 3 9 || die "Sienna is still open in its window"
if pgrep -f "qemu-system-x86_64 .*file=$IMG," >/dev/null; then die "Sienna is still open in its window"; fi

rm -f "$NEW"; truncate -s "$WANT" "$NEW"
DEV=$(losetup -f --show "$NEW")
part() { sgdisk -i "$1" "$IMG" | awk -v k="$2" 'index($0, k) {print $3 * 512}'; }
S1=$(part 1 'First sector'); N1=$(part 1 'Partition size'); S2=$(part 2 'First sector'); N2=$(part 2 'Partition size')
sgdisk -og -n "1:2048:+$((N1 / 1048576))M" -t 1:ef00 -c 1:EFI -n 2:0:0 -t 2:8304 -c 2:Sienna "$DEV" >/dev/null
partx -u "$DEV" 2>/dev/null || partx -a "$DEV"
for _ in $(seq 50); do [ -b "${DEV}p2" ] && break; sleep 0.1; done
[ -b "${DEV}p1" ] && [ -b "${DEV}p2" ] || die "the new disk couldn't be divided up"

# The start-up part as it is, and the system file by file onto a fresh start.
dd if="$IMG" of="${DEV}p1" bs=1M iflag=skip_bytes,count_bytes skip="$S1" count="$N1" conv=fsync status=none
mkfs.ext4 -q -F -L sienna -m 1 -E lazy_itable_init=0,lazy_journal_init=0 "${DEV}p2"
mkdir -p /run/sienna-a /run/sienna-b
mount -o "ro,noload,loop,offset=$S2,sizelimit=$N2" "$IMG" /run/sienna-a; mount "${DEV}p2" /run/sienna-b
used() { df --output=used -B1M "$1" | tail -1 | tr -d ' '; }
[ "$(df --output=avail -B1M /run/sienna-b | tail -1)" -gt "$(( $(used /run/sienna-a) + 1024 ))" ] || die "Sienna doesn't fit on the new disk"
rm -rf /run/sienna-b/lost+found
cp -a /run/sienna-a/. /run/sienna-b/ & CP=$!
ALL=$(used /run/sienna-a); LAST=
while kill -0 $CP 2>/dev/null; do
  P=$(( $(used /run/sienna-b) * 10 / ALL * 10 )); [ $P -gt 90 ] && P=90
  [ "$P" = "$LAST" ] || echo "Getting your Sienna ready: $P%"; LAST=$P; sleep 1
done
wait $CP || die "copying the files didn't work"
umount /run/sienna-a /run/sienna-b; echo "Getting your Sienna ready: 100%"

# Check the result against the original.
echo "Checking it..."
sync; e2fsck -fn "${DEV}p2" >>/run/sienna-fsck.log 2>&1 || die "the copy didn't pass its check"
[ "$(e2label "${DEV}p2")" = sienna ] || die "the copy has the wrong name"
mkdir -p /run/sienna-a /run/sienna-b
mount -o "ro,noload,loop,offset=$S2,sizelimit=$N2" "$IMG" /run/sienna-a; mount -o ro,noload "${DEV}p2" /run/sienna-b
A=$(find /run/sienna-a -xdev | wc -l); B=$(find /run/sienna-b -xdev | wc -l)
[ "$A" = "$B" ] || die "the copy has $B files instead of $A"
# Every program, every library and the start-up files, byte for byte.
sums() { (cd "$1" && find usr/bin usr/lib/modules usr/lib/systemd boot etc -xdev -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum); }
[ "$(sums /run/sienna-a)" = "$(sums /run/sienna-b)" ] || die "the copy isn't the same as the original"
[ "$(dd if="$IMG" bs=1M iflag=skip_bytes,count_bytes skip="$S1" count="$N1" status=none | sha256sum)" = "$(sha256sum < "${DEV}p1")" ] || die "the start-up part of the copy isn't the same"
umount /run/sienna-a /run/sienna-b
sync; blockdev --flushbufs "$DEV"
echo "All $A files are there."
