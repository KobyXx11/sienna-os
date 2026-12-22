# Sienna OS

A macOS-like desktop written in Rust, on an Arch Linux base (Linux kernel,
systemd, PipeWire), with Wine for Windows programs. Everything people see is in
plain, short UK English. If there's a `CLAUDE.local.md`, it says more about the
person this copy belongs to.

It runs two ways from **one disk**:

- **In a window on Windows**: `Sienna OS.exe` starts a QEMU virtual machine
  inside a WSL box called `SiennaOS`.
- **Directly on the PC**: `Swap to Sienna.bat` (Windows) restarts into it, and
  `Swap to Windows.bat` (Sienna's desktop) goes back. `/run/sienna-pc` exists
  only in this mode.

## Where things are

| Path | What |
|---|---|
| `crates/kit` | Drawing, text, icons, widgets, settings, app list, file moves |
| `crates/shell` | The desktop: windows, dock, menu bar, panels (Smithay) |
| `crates/apps` | Every built-in app in one program, `sienna-apps <name>` |
| `crates/helper` | Small root service: installs apps and updates, time zone, password, swap |
| `crates/boot` | Read-only checks of disks and start-up entries, plus `sienna-disk` |
| `crates/bridge` | Carries the VM's picture and sound to Windows (runs in WSL) |
| `crates/update` | Update files: making, signing, checking, installing, going back |
| `launcher` | `Sienna OS.exe`: window, internet connection, `--swap`, `--more` |
| `os/packages.txt` | Arch packages in the system. "Delete App" leaves these alone |
| `os/root` | Files copied over the system as they are |
| `os/build` | Scripts that build the disk, make updates and start the VM |

The desktop is built twice from the same source. `sienna-shell` draws with the
processor (`soft.rs`), for virtual machines. `sienna-shell-gpu` draws with the
graphics card (`gpu.rs`). `sienna-shell` picks at start (`pick_build` in
`main.rs`) and falls back to itself if the other one fails twice.

Apps are started with `SIENNA_APP=<id>` in their environment, which their helper
programs inherit. "Running Apps" uses that to tell what belongs to what.

## If something is broken

Look first: `journalctl -b -u sienna-desktop`, `journalctl -b -p warning`,
`systemctl --failed`.

- **Desktop won't start on the PC**: switch to a text screen with
  Ctrl+Alt+F3, log in as `sienna`. `SIENNA_SOFT=1` in
  `/etc/systemd/system/sienna-desktop.service.d/soft.conf`
  (`[Service]` / `Environment=SIENNA_SOFT=1`) avoids the graphics driver.
- **It broke after an update**: `sienna-apps update --back`, or, if even that
  doesn't run, `sudo /usr/lib/sienna/go-back --now`. After five starts that
  don't last, Sienna does this by itself.
- **People's files are missing**: they're on the drive with extra space, and
  that isn't connected. `/run/sienna/files-missing` says why. Don't save things
  in the empty home folder; what is saved there gets handed over later.
- **An app won't install**: `sudo pacman -Syu`, then try again. The App Store
  does the same as `sienna-apps get NAME`.
- **An app won't open**: run its `Exec=` line from
  `/usr/share/applications/*.desktop` in Terminal and read the error.
- **No Wi-Fi on the PC**: `iwctl device list`, `journalctl -b -u iwd`.
- **Can't get back to Windows**: hold the power button until the PC is off,
  then switch it on. Windows is always the normal choice.

## Building

In Sienna: `sienna-apps get rustup`, `rustup default stable`,
`sudo pacman -S --needed base-devel mold clang libinput seatd mesa`, then
`cargo build --release --workspace --bins` and
`cargo build --release -p sienna-shell --features gpu --bin sienna-shell-gpu`.
(Always the whole workspace: building one crate alone changes which features its
libraries have, and then everything is built again.)
Install with `sudo install -m755 target/release/sienna-{shell,shell-gpu,apps,helper,disk} /usr/bin/`,
keep a copy of the old ones first, and `sudo systemctl restart sienna-desktop`.
The launcher only builds on Windows (`cd launcher; cargo build --release`).

Tests: `cargo test --release --workspace`. `sienna-shell --offscreen 1440x900`
with `SIENNA_CONTROL=/tmp/s` runs the desktop without a screen;
`sienna-apps ctl windows "launch sienna-files" "shot /tmp/a.png"` drives it
(`move`, `down`, `up`, `click`, `key`, `hold`, `release`: see `control_socket.rs`).

From Windows, `os/build/make-image.sh --update` (as root in the WSL box, with
Sienna closed) puts new programs and packages on the disk and keeps the files
on it. It works on `IMG`, normally `/var/lib/sienna/sienna.img`. Once the Sienna drive
exists, Sienna lives in `sienna.vhd` there instead: connect it as a normal user
(`wsl --mount --vhd S:\sienna.vhd --bare`), run the update with `IMG=/dev/sdX`,
then `wsl --unmount S:\sienna.vhd`. The window, updates and the swap's copy take
turns with `/run/sienna-disk.lock`; the launcher also has two named claims, for
the window and for the disk.

Two WSL traps (3.0.5): with **administrator rights** it can connect a disk but not
disconnect it, and then stays stuck until `wsl --shutdown`. And it disconnects a
disk that's **in use** without a word. So the swap, which has those rights, never
connects anything: `sienna-bridge send-disk` makes the copy inside WSL and sends
it through a pipe. Files the swap makes need `give_access`, or the window can't
use them.

## Making an update for the button

1. Raise `version` in `Cargo.toml` (and in `launcher/Cargo.toml` if that changed),
   and build everything, both desktops.
2. In the WSL box: `os/build/make-update.sh KEYFILE FOLDER "What's new" ...`.
   KEYFILE is the secret key, which stays on the maintainer's own computer and
   never goes in the project. FOLDER is `Updates` on the Sienna drive.
3. It shows up in System Settings > Software Update within three hours, or right
   away with Check Again. A notice says so too.

The lines after the folder are read by people who don't program. Say what they
can do now, not what changed in the code. Once the project is public, put the
same `sienna.update` file with a GitHub release and write `OWNER/NAME` in
`/usr/share/sienna/updates-from`; then it's found there as well.

Every version brings its own source along (`/usr/share/sienna/source.tar.zst`).
The Claude icon in Sienna puts that in `~/Sienna`, and keeps a copy somebody
worked on next to it.

An update replaces the files in `os/root` and Sienna's programs, installs missing
packages from `packages.txt`, runs `/usr/lib/sienna/settle`, and builds the
start-up file again if something in that changed. What was there before goes to
`/var/lib/sienna/update/old`. Changes to the Windows side (the launcher,
`run-vm.sh`, the bridge) aren't part of it: copy those yourself.

## Rules for the swap (`launcher/src/swap.rs`, `crates/boot`, `os/root/etc/initcpio`)

A mistake here could stop someone's PC from starting, so:

1. **Windows stays first.** Only ever write `BootNext`, Sienna's own `Boot####`
   entry and the two files in `\EFI\Sienna`. Never change Windows' files or its
   BCD, and leave `BootOrder` alone. (One exception, `on_the_list`: if the PC
   ignored `BootNext`, Sienna may go at the very end, after a typed yes.) The
   PC's firmware starts the kernel directly: systemd's stub (fine inside the VM's
   own disk) writes to the start-up partition and the firmware on every start.
2. **Sienna's disk is one file** (`sienna.vhd`) on its own NTFS partition, and
   the extra space is another (`sienna-more.vhd`) on another. Linux maps exactly
   those files' pieces with device-mapper, on top of that partition only, after
   two independent readers agree on where they are. Never put such a file on C:.
3. **Never mount a Windows partition for writing, and never go by a partition's
   number.** Windows lists partitions in the order they are on the disk, so a new
   one can renumber the others, and its own tools keep using the old numbers until
   the next restart. Use the unique id and the exact place (`exactly`).
4. Check before and after every step, and stop at the first surprise with a
   message a person can act on.
   A run that stopped halfway has to be able to carry on when it's run again.
   Windows' own services can keep a big new file open for minutes, and a deleted
   file's space only comes back when they let go. So let others look at Sienna's
   disk file (`unchanging`), and use an unfinished one again instead of deleting it.
5. Never take a security setting (Secure Boot, BitLocker) off for someone.
   Explain it and let them do it.
6. Test with a pretend PC in QEMU before anyone runs it for real.

## Extra space (`launcher/src/more.rs`, `os/root/usr/lib/sienna/more-space`)

`Give Sienna 100 GB more.bat` makes C: smaller, makes a drive in the space that
came free, and a blank disk file on it. The rest happens in Sienna: `more-space`
runs before the desktop, formats the blank disk, copies `/home` there, compares
every file, and only then uses it and deletes the original. `/etc/sienna/more-space`
marks that people's files live there. It has to survive being stopped anywhere.
