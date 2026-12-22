#!/bin/bash
# Starts Sienna's virtual machine. "Sienna OS.exe" runs this inside WSL.
#   --net-exe PATH   the launcher, which also carries the internet connection
#   --size WxH       window size (default 1440x900)
#   --memory MB      memory for Sienna (default: picked from what's free)
#   --disk BYTES     use the attached disk of this size, shared with the real PC
#   --more BYTES     the same for the disk with extra space
#   --updates PATH   folder where new versions of Sienna are left
#   --headless       no window, for tests
set -u
IMG=/var/lib/sienna/sienna.img; VARS=/var/lib/sienna/firmware.fd; RUN=/run/sienna
NET=; BYTES=; MORE=; UPDATES=; CACHE=writeback; W=1440; H=900; MEM=; SHOW=1
while [ $# -gt 0 ]; do case $1 in
  --net-exe) NET=$2; shift;; --size) W=${2%x*}; H=${2#*x}; shift;; --memory) MEM=$2; shift;; --disk) BYTES=$2; shift;; --more) MORE=$2; shift;; --updates) UPDATES=$2; shift;;
  --headless) SHOW=0;; *) echo "Unknown option $1" >&2; exit 2;; esac; shift; done
mkdir -p $RUN
# Only one thing at a time may use Sienna's disk: this, a copy or an update.
# The virtual machine itself holds on to this for as long as it runs. One that
# is still shutting down gets the time it needs.
exec 9>/run/sienna-disk.lock
flock -w 60 9 || { echo "Sienna's disk is being copied or updated right now. Try again in a few minutes." >&2; exit 1; }
# The launcher may be on a drive that Linux hasn't connected yet.
for P in "$NET" "$UPDATES"; do
  case $P in /mnt/?/*) D=${P:5:1}; if ! mountpoint -q "/mnt/$D"; then mkdir -p "/mnt/$D"; mount -t drvfs "$D:" "/mnt/$D" 2>/dev/null; fi;; esac
done
if [ -n "$BYTES" ]; then
  # The launcher has just connected it; it can take a moment to show up.
  IMG=
  for _ in $(seq 50); do
    for d in /sys/block/sd*; do
      if [ $(( $(cat "$d/size") * 512 )) = "$BYTES" ] && [ "$(lsblk -no PARTLABEL "/dev/${d##*/}2" 2>/dev/null)" = Sienna ]; then IMG=/dev/${d##*/}; fi
    done
    [ -n "$IMG" ] && break; sleep 0.1
  done
  [ -n "$IMG" ] || { echo "Sienna's drive couldn't be connected." >&2; exit 1; }
  CACHE=none
fi
[ -e "$IMG" ] || { echo "Sienna's disk is missing ($IMG)." >&2; exit 1; }
if [ -n "$MORE" ]; then
  WANT=$MORE; MORE=
  for _ in $(seq 50); do
    for d in /sys/block/sd*; do
      dev=/dev/${d##*/}
      [ $(( $(cat "$d/size") * 512 )) = "$WANT" ] && [ "$dev" != "$IMG" ] && ! grep -q "^$dev" /proc/mounts || continue
      # Either still empty, or with Sienna's own files on it.
      case $(blkid -p -s TYPE -s LABEL -o value "$dev" | tr '\n' ' ') in ""|"sienna-home ext4 "|"ext4 sienna-home ") MORE=$dev;; esac
    done
    [ -n "$MORE" ] && break; sleep 0.1
  done
  [ -n "$MORE" ] || { echo "The drive with your files (Sienna's extra space) couldn't be connected." >&2; exit 1; }
fi
rm -f $RUN/*.sock
[ -f $VARS ] || cp /usr/share/edk2/x64/OVMF_VARS.4m.fd $VARS
if [ -z "$MEM" ]; then
  # As much as this Linux box may use, less a little for itself. Memory that
  # Sienna isn't using goes back to Windows.
  ALL=$(awk '/MemTotal/{print int($2/1024)}' /proc/meminfo)
  MEM=$((ALL - 900)); [ $MEM -lt 2048 ] && MEM=2048
fi
CPUS=$(nproc); [ "$CPUS" -gt 3 ] && CPUS=$((CPUS - 1))
A=(-name Sienna,process=sienna-vm -machine q35,vmport=off -m "$MEM" -smp "$CPUS" -rtc base=localtime -nodefaults -no-user-config)
if [ -w /dev/kvm ]; then A+=(-accel kvm -cpu host); else A+=(-accel tcg,thread=multi -cpu max); echo "No hardware acceleration: Sienna will be slow." >&2; fi
A+=(-drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd -drive if=pflash,format=raw,file=$VARS)
A+=(-drive file="$IMG",if=none,id=disk,format=raw,cache=$CACHE,discard=unmap -device virtio-blk-pci,drive=disk,bootindex=1)
[ -z "$MORE" ] || A+=(-drive "file=$MORE,if=none,id=more,format=raw,cache=none,discard=unmap" -device virtio-blk-pci,drive=more,serial=sienna-more)
A+=(-device qemu-xhci -device usb-tablet -device usb-kbd -device virtio-rng-pci -device virtio-balloon-pci,free-page-reporting=on)
A+=(-device virtio-vga,xres=$W,yres=$H)
if [ $SHOW = 1 ]; then
  # The picture and sound go to the Windows viewer over a private bus.
  while pkill -f "address=unix:path=$RUN/bus" 2>/dev/null; do sleep 0.05; done
  rm -f $RUN/bus
  dbus-daemon --session "--address=unix:path=$RUN/bus" --nopidfile --fork 9>&- || exit 1
  A+=(-display "dbus,addr=unix:path=$RUN/bus,audiodev=snd" -audiodev dbus,id=snd,out.frequency=48000,out.mixing-engine=on)
else
  A+=(-display none -audiodev "${AUDIO_TEST:-none},id=snd")
fi
# Sienna can look into this one folder, and change nothing in it.
if [ -n "$UPDATES" ] && mkdir -p "$UPDATES" 2>/dev/null; then A+=(-virtfs "local,path=$UPDATES,mount_tag=updates,security_model=none,readonly=on"); fi
A+=(-device ich9-intel-hda -device hda-output,audiodev=snd)
A+=(-device virtio-serial-pci -chardev socket,id=host,path=$RUN/host.sock,server=on,wait=off -device virtserialport,chardev=host,name=org.sienna.host)
# Files that are dragged from Windows onto the window.
A+=(-chardev socket,id=files,path=$RUN/files.sock,server=on,wait=off -device virtserialport,chardev=files,name=org.sienna.files)
if [ -n "$NET" ] && [ -e "$NET" ]; then
  # The launcher program carries network packets to and from Windows.
  A+=(-netdev stream,id=net,server=on,addr.type=unix,addr.path=$RUN/net.sock)
  printf '#!/bin/bash\nexec %q --net\n' "$NET" > $RUN/net.sh; chmod +x $RUN/net.sh
  ( for i in $(seq 100); do [ -S $RUN/net.sock ] && break; sleep 0.05; done
    cd /mnt/c; exec socat -b 262144 "UNIX-CONNECT:$RUN/net.sock" "EXEC:$RUN/net.sh,pipes" ) >$RUN/net.log 2>&1 9>&- &
else
  A+=(-netdev user,id=net)
fi
A+=(-device virtio-net-pci,netdev=net,romfile= -qmp unix:$RUN/qmp.sock,server=on,wait=off -chardev socket,id=ser,path=$RUN/serial.sock,server=on,wait=off,logfile=$RUN/serial.log -serial chardev:ser -monitor none)
[ $SHOW = 1 ] || exec qemu-system-x86_64 "${A[@]}" 2> >(tee $RUN/qemu.log >&2)
qemu-system-x86_64 "${A[@]}" </dev/null >/dev/null 2> >(tee $RUN/qemu.log >&2) &
VM=$!
# If memory runs out in here, anything else has to go before Sienna does.
echo -900 > /proc/$VM/oom_score_adj 2>/dev/null
SIENNA_VM=$VM /opt/sienna/sienna-bridge 9>&-
wait $VM
sync; for d in "$IMG" $MORE; do [ ! -b "$d" ] || blockdev --flushbufs "$d"; done
exit 0
