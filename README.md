# Sienna OS

A desktop operating system that looks and feels like a Mac, written in Rust.
It runs in a window on Windows, and it can also start directly on the same PC,
next to Windows, from the very same disk.

![The desktop with a few apps open](docs/desktop.jpg)

> Early and experimental. It has been used on one PC so far. The part that
> starts a real PC changes how that PC boots: read
> [what it changes](#running-on-the-pc-itself) before you try it.

## What's in it

- **A desktop of its own**: windows, Dock, menu bar, Launchpad, Mission Control,
  search, notifications and Control Center, on the Wayland protocol with
  [Smithay](https://github.com/Smithay/smithay). It draws with the processor in
  a virtual machine and with the graphics card on a real PC.
- **Its own apps**: Files, Notes, Text Editor, Photos, Music, Videos, Paint,
  Calendar, Clock, Calculator, Terminal, Activity Monitor, App Store and System
  Settings, on a small toolkit that is part of the project.
- **Everybody else's apps**: the App Store installs from Arch Linux's collection.
  Windows programs run with Wine, and games with Proton.
- **Drag and drop** between folders, the desktop, the Bin, the Dock and other
  apps. **Deleting apps**, with everything they came with. **A list of what's
  running**, also in the background. **Updates** with one button, which go back
  by themselves if the new version doesn't start.

Underneath are the Linux kernel, systemd, PipeWire and the Arch Linux packages.

## How it fits together

| Folder | What |
|---|---|
| `crates/kit` | Drawing, text, icons, widgets, settings, the list of apps |
| `crates/shell` | The desktop: compositor, window manager, Dock, menu bar, panels |
| `crates/apps` | Every built-in app, in one program |
| `crates/helper` | A small root service: installs apps and updates, sets the clock |
| `crates/boot` | Read-only checks of disks and start-up entries, and `sienna-disk` |
| `crates/bridge` | Carries the virtual machine's picture and sound to Windows |
| `crates/update` | The format of update files: making, signing, checking, installing |
| `launcher` | `Sienna OS.exe`: the window, the internet connection, the swap |
| `os` | Packages, system files, and the scripts that build the disk |

## Building it

You need Windows 11 with WSL 2, and Rust.

1. `os/build/setup-box.sh` makes a WSL box called `SiennaOS` with Arch Linux and
   everything needed to build.
2. In that box, from this folder:
   `cargo build --release --workspace --bins`, then
   `cargo build --release -p sienna-shell --features gpu --bin sienna-shell-gpu`.
3. `os/build/make-image.sh` builds the disk.
4. On Windows: `cd launcher`, `cargo build --release`, and copy
   `target/release/sienna-os.exe` to `Sienna OS.exe` in this folder.

`cargo test --release --workspace` runs the tests. [CLAUDE.md](CLAUDE.md) has
more detail, including how to drive the desktop without a screen.

## Running on the PC itself

`Swap to Sienna.bat` restarts the PC into Sienna, and `Swap to Windows.bat` on
Sienna's desktop goes back. It explains every step first and needs a typed yes.
All it changes: one new drive in unused space, two files in their own folder on
the start-up partition, and one entry in the PC's start-up list that's used only
when asked. Windows stays the normal choice and its own files aren't touched.
Secure Boot has to be off, because Sienna isn't signed by Microsoft.

`Give Sienna 100 GB more.bat` makes `C:` smaller and gives the space to Sienna.

Both have been written carefully and tested on pretend PCs, but a mistake in
this kind of tool can cost data. Have a backup.

## Updates

`os/build/make-update.sh` packs what was built into one signed file. A Sienna
only installs updates signed with the key that belongs to
`crates/update/public-key.txt`. If you make your own version, make your own key:
`sienna-update key FILE` creates one and prints the public half.

## Who makes it

Sienna OS is made by [KobyXx11](https://github.com/KobyXx11).

## Licence

[MIT](LICENSE). Programs and packages that Sienna uses or installs have their
own licences; [THIRD-PARTY.md](THIRD-PARTY.md) lists the Rust libraries built
into it. macOS, Windows, Edge, Steam and other names belong to their owners.
Sienna OS isn't connected to any of them.
