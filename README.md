# Ferrite

A Linux distribution built on Fedora. Fedora supplies the base (kernel, systemd,
dnf, drivers). Ferrite adds a Rust desktop and small integration helpers.

[Ferrite 0.5 Home](docs/home.md) is a full desktop for **x86_64** and **aarch64**: its own Wayland
compositor and shell, login screen, installer, Settings, software centre and
everyday apps, with a dark and a light style, colourful wallpapers and icons,
and the Fe hexagon from the boot splash to the desktop.

## Updating to 0.6.0

Open **Osmium → Updates**, check for updates, download the changed layers and restart. Existing installations on the stable channel keep their current desktop layout. See the [Home guide](docs/home.md) for new shortcuts, settings and limitations.

## How it's built

Ferrite is a **bootable container image** ([bootc](https://bootc-dev.github.io/)) built
from `quay.io/fedora/fedora-bootc`. That means:

- the OS is defined in one `Containerfile`, built like any container image,
- the same file builds both architectures,
- installed systems update atomically from the registry and can roll back: every few hours
  `ferrite-update.timer` downloads a new image in the background, and it is installed when
  you restart or shut down from the desktop (`ferrite restart`); it never restarts on its own,
  and `ferrite update` downloads by hand,
- [bootc-image-builder](https://github.com/osbuild/bootc-image-builder) turns the image
  into a qcow2 or raw disk; `iso/build-live-iso.sh` makes the installer ISO.

```
Containerfile              the OS: Fedora bootc base + desktop + branding + Rust binaries
Containerfile.live         live installer: the Ferrite image booting into ferrite-installer
live_files/                files copied onto / in the live installer only
iso/build-live-iso.sh      assembles the bootable live ISO (squashfs + payload + UEFI and BIOS boot)
iso/test-install.sh       installs from the ISO in a VM and starts the result (CI)
system_files/              files copied as-is onto /
  usr/lib/os-release         NAME=Ferrite, ID=ferrite, ID_LIKE=fedora
  usr/share/ferrite/logo.txt fastfetch logo
  etc/xdg/fastfetch/         system-wide fastfetch config
  etc/profile.d/             fastfetch greeting on login
  etc/issue                  tty login banner
crates/                    Ferrite's Rust code (one Cargo workspace)
  ferrite-cli/               `ferrite` command (also `dnf` on a booted system): info, status,
                             update, rollback, install/remove/packages/reset, firstboot
  ferrite-greeter/           login screen
  ferrite-settings/          Settings app
  ferrite-config/            desktop settings file shared by the compositor and Settings
  ferrite-sys/               sound, power, network, Bluetooth, accounts, printers, drives
                             (shared by the compositor and Settings), and ferrite-admin
  ferrite-desktop/           .desktop files, default apps, Trash, printing (for the apps)
  ferrite-files/ -text/ -calc/ -images/ -docs/ -media/ -archives/ -tasks/ -disks/ -scan/
                             the everyday apps; osmium/ is the software centre
  ferrite-ui/                Ferrite's own GUI toolkit
  ferrite-comp/              Wayland compositor (Smithay)
  ferrite-installer/         graphical installer
config/                    bootc-image-builder config for disk images (disk.toml)
Justfile                   local build recipes
.github/workflows/         CI: both arches on native runners, multi-arch image on GHCR
```

## Build

You need `podman` and [`just`](https://github.com/casey/just). Disk and ISO builds need
rootful podman. On macOS: `podman machine init --rootful --cpus 6 --memory 8192 && podman machine start`.

```bash
just build            # OS image for this machine's arch
just build amd64      # or a specific arch (non-native is emulated, slow)
just smoke            # run fastfetch + ferrite info inside the image
just live-iso         # installer ISO     -> output/ferrite-live-<arch>.iso
just qcow2            # VM disk           -> output/qcow2/disk.qcow2
just raw arm64        # raw disk for ARM  -> output/image/disk.raw
```

CI (`.github/workflows/build.yml`) builds amd64 on `ubuntu-24.04` and arm64 on
`ubuntu-24.04-arm`, pushes `ghcr.io/<owner>/ferrite:latest` as a multi-arch image,
and signs the update before any installer work begins. See [Incremental updates](docs/updates.md)
for update-only builds, cache behaviour and recovery of layered apps.

## Status (2026-12-13)

Tested on Apple Silicon, in a Fedora 44 Lima VM with rootful podman:

- `just build arm64`: image builds, `bootc container lint` passes with no warnings.
- `just qcow2 arm64` + `just vm`: boots in about 6 s to the Ferrite login banner. Login shows
  the fastfetch greeting, `systemctl is-system-running` says `running`, `ferrite status` works.
- x86_64: not built locally yet (CI builds it on a native runner).
- `just live-qcow2 arm64`: boots straight into `ferrite-comp` + `ferrite-installer` on tty1
  (virtio-gpu, llvmpipe). Clicked and typed through every page in QEMU and installed to a
  blank disk for real (under 2 min). The installed disk boots to `running`; first boot
  created the account from the installer, and its password and sudo work.
- `just live-iso arm64`: 2.3 GB ISO. Booted in QEMU (UEFI, SELinux enforcing) straight into
  the graphical installer; installed from the disc's payload to a blank disk in about two
  minutes. The installed disk boots to `running`, and the account, password, hostname
  and sudo from the installer all work.
- Every release with ISOs is installed from the x86_64 ISO in CI first, four ways: legacy BIOS,
  legacy BIOS beside another Linux, UEFI, and UEFI with Secure Boot beside Windows partitions.
- Desktop (`just qcow2 arm64`, QEMU virtio-gpu): boots to the login screen; signing in
  starts the desktop. Tested: Super+Enter terminal, launcher (search, keyboard and
  mouse), titlebar drag / double-click maximize / minimize / close, Super+Up, task
  buttons, power menu, log out and back in.
- `sudo dnf install w3m` on the installed system: layered and usable right away,
  still there after a reboot.

## Installer ISO

`just live-iso arm64` builds `output/ferrite-live-arm64.iso` (write it to a USB stick
or boot it in a VM). It starts Ferrite's own graphical installer on Ferrite's own
compositor: no Anaconda, no Lorax, no bootc-image-builder.

`iso/build-live-iso.sh` assembles it from two images:

- the live image (`Containerfile.live`) becomes `LiveOS/squashfs.img`, booted by dracut's
  standard `dmsquash-live` (`root=live:CDLABEL=FERRITE-LIVE`, RAM overlay);
- the Ferrite image is stored on the disc as an OCI layout in `payload/`. The installer
  finds it at `/run/initramfs/live/payload` and runs
  `bootc install to-filesystem --source-imgref oci:...`, so nothing is copied into RAM.
  With an internet connection it offers the newest image from the registry instead, checked
  against our signature, and goes back to the one on the disc if that fails.

The installer makes the partitions itself (`crates/ferrite-installer/src/target.rs`): its own
EFI partition, `/boot`, and a btrfs root, encrypted with LUKS2 unless that's turned off.
Beside another system it uses free space, or makes an NTFS, ext4 or btrfs partition smaller
after a test run; it never writes to the other system's EFI partition. Other systems get an
entry in GRUB's menu. With an old BIOS, disks up to 2 TB get a classic partition table,
which old computers start from most reliably. Not possible: keeping a system that starts a
different way than the installer did (UEFI or BIOS), and adding to a classic table that
already has four partitions or an extended one.

Boot uses Fedora's signed shim and GRUB (CD build), so Secure Boot works as for Fedora. On
x86_64 the ISO also starts with a legacy BIOS, from a DVD and from a USB stick.

GRUB's theme is in `system_files/usr/share/ferrite/grub`, drawn by
`cargo run -p ferrite-ui --example grub_theme`. `ferrite-boot-menu.service` keeps the copy in
`/boot` up to date; your own menu entries go into `/boot/grub2/user-menu.cfg`.
SELinux labels are computed from the image's own `file_contexts` and written into the
squashfs, so the live system runs enforcing. The live media has a root shell on tty2 and
on the serial console for troubleshooting (like Fedora install media); installed systems
don't.

After install, the system updates from `TARGET_IMAGE` in
`live_files/usr/lib/ferrite/installer.conf` (CI sets it to `ghcr.io/<owner>/ferrite:latest`).

The Ferrite image skips `systemd-remount-fs` on bootc boots (see
`system_files/usr/lib/systemd/system/systemd-remount-fs.service.d/`); this is harmless and
kept for systems installed with the earlier Anaconda-based ISO.

## Desktop

Installed Ferrite boots to a login screen and the Ferrite desktop. All of it is
Ferrite's own Rust code on `ferrite-ui`; no GTK, no Qt:

- **Login screen**: `ferrite-greeter`, a [greetd](https://sr.ht/~kennylevinsen/greetd/)
  greeter running in a kiosk `ferrite-comp`. Lists the accounts on the machine,
  plus Restart and Shut down.
- **Desktop**: `ferrite-comp --desktop`. The compositor draws the shell itself:
  wallpaper, a bottom panel (launcher, workspace dots, all-windows button, one
  button per window, tray icons, the status area, clock, power menu with Suspend /
  Log out / Restart / Shut down), an app launcher with search, favourites and
  recent files (it lists every installed `.desktop` app, Flatpaks included) and
  titlebars for windows (drag to move, double-click or the button to maximize,
  minimize, close, drag the edges to resize).
- **Workspaces and windows**: 4 workspaces by default (Super+Page Up/Down, Super+1…9;
  add Shift to take the window along). Drag a window to the left or right edge to
  fill that half, to the top to maximize. Super+Tab shows every window of the
  workspace, scaled down, to pick one. Windows fade in when they open (off with
  Reduce motion).
- **Status area and quick settings**: the panel shows Wi-Fi, Bluetooth, volume and
  battery; click for quick settings (volume and brightness sliders; Wi-Fi,
  Bluetooth, do not disturb, night light, power mode and airplane mode tiles; the
  battery; Settings and Lock). The clock opens a calendar with notification history
  and do not disturb. Apps' tray icons (StatusNotifierItem) sit beside it, with
  their menus.
- **Keys**: volume, mute, microphone, brightness and media keys work everywhere (also
  on the lock screen) and show an on-screen level. Every desktop shortcut can be
  changed in Settings → Shortcuts.
- **Hardware**: sound through PipeWire; Bluetooth pairing (with code confirmation);
  printers (CUPS, most network printers need no driver) and scanners (SANE,
  driverless network scanners); USB drives mount when plugged in, with a
  notification to open or eject them; low-battery warnings; closing the lid
  suspends; night light (warmer colours, on a schedule); per-display scale (100–200%)
  and rotation; the captive-portal sign-in page opens by itself on hotel Wi-Fi.
- **Settings**: `ferrite-settings`. Appearance (accent colour, wallpaper, workspaces,
  edge snapping, animations), Displays (on/off, resolution, primary, arrangement,
  scale, rotation, night light), Sound (output and input devices, volume, mute),
  Power (battery, brightness, power mode), Network (Wi-Fi, VPNs from WireGuard or
  OpenVPN files, hotspot, proxy), Bluetooth, Printers & scanners, Keyboard & mouse,
  Shortcuts, Notifications & lock, Accessibility (high contrast, large text, pointer
  size, zoom, screen reader, sticky keys, reduce motion), Users (add, change and
  delete accounts; parental controls: daily screen time, allowed apps, installing
  software), Date & time, About. Changes are saved to
  `~/.config/ferrite/desktop.toml`; the compositor notices and applies them at once.
- **Apps**: Files, Text Editor, Calculator, Images, Documents (PDF), Media (libmpv),
  Archives, Task Manager, Disks, Scanner, and Osmium, the software centre (Fedora
  packages and Flathub). Images, Documents and Text can print (Ctrl+P).
- **Multiple monitors**: every connected display is used, side by side; plug and
  unplug while running. The panel sits on the primary display.
- **X11 apps**: run through Xwayland (started with the desktop), with titlebars,
  taskbar buttons and window management like Wayland apps.
- **Notifications**: the compositor is the session's
  `org.freedesktop.Notifications` service; notifications appear top right (click
  to open, × to dismiss, action buttons) and expire after a few seconds. Try
  `notify-send Hello World`.
- **Lock screen**: Super+L, the power menu, `loginctl lock-session`, before
  sleep, and after the idle time set in Settings (10 minutes by default). The
  password is checked through PAM (`/etc/pam.d/ferrite-lock`).
- **Icons**: apps show their own icon (from the hicolor icon theme or
  `/usr/share/pixmaps`, SVG or PNG; `ferrite_ui::icons`) in the launcher, on panel
  buttons and in titlebars; apps without one get a coloured letter tile.
- **Terminal**: Alacritty (also Rust), themed in `/etc/alacritty/alacritty.toml`.
- **Look**: one design system for all of it (Inter type, one line-icon set,
  spacing and colour tokens, soft shadows); see [docs/design.md](docs/design.md).

| Shortcut | Does |
|---|---|
| Super | Open/close the launcher (type to search, Enter to start) |
| Super+Enter | Terminal |
| Super+E / Super+I | Files / Settings |
| Super+Tab | Show all windows |
| Super+Q, Alt+F4 | Close the window |
| Super+Up / Super+H | Maximize / minimize |
| Super+Left / Super+Right | Fill the left / right half |
| Super+Page Up / Page Down | Previous / next workspace (Shift: take the window) |
| Super+1 … 9 | Go to workspace |
| Super+L | Lock the screen |
| Alt+Tab | Next window |
| Print / Shift+Print | Screenshot / of an area |
| Super+Alt+= / Super+Alt+- | Zoom in / out |
| Super+Alt+S | Screen reader on/off |
| Super+drag | Move a window from anywhere |
| Ctrl+Alt+Backspace | Log out |

Most of these can be changed in Settings → Shortcuts.

Logs: `journalctl -t ferrite-desktop` (your session) and `-t ferrite-greeter`.

Admin actions (installing software, accounts, drives, printers) are allowed without
a password for administrators (group `wheel`) at the computer:
`/usr/share/polkit-1/rules.d/50-ferrite.rules`. Anything else that needs a password
(`pkexec`, apps asking for admin rights) gets a dialog from `ferrite-polkit`, the
desktop's polkit agent.

Copy and paste works between Wayland and X11 apps. Windows tile into halves
(Super+Left/Right, or drag to a side) and quarters (Super+Up/Down on a half, or drag
into a corner).

**Look**: Settings → Appearance has a dark and a light style (each with its own
wallpapers) and the accent colour. Besides the accent, the desktop uses a small
palette of mineral hues (`Hue` in `ferrite-ui`) for app icons, folders, quick
settings and Settings' sidebar, so the accent stays the one strong colour without
being the only one. GNOME (GTK4/libadwaita) and Flatpak apps follow the style and
accent too, and switch live when you change it: `ferrite-portal` answers their
`org.freedesktop.appearance` settings through xdg-desktop-portal.

Not there yet: turning the screen by itself on tablets. The screen reader is a
simple one built into the desktop (speech-dispatcher): it reads notifications and the
focused field in Ferrite's own apps, not other apps (Orca can be installed for that).
Parental controls are a soft limit: they stop the launcher from starting other apps
and end sessions past the daily time, but a determined child with a terminal can
still start programs directly.

## Installing software

Ferrite's system (`/usr`) is a read-only image, so a plain `dnf install` can't
write to it. On Ferrite, `dnf` is a link to `ferrite`, which turns
`dnf install` / `dnf remove` into layered packages (rpm-ostree): they are added
on top of the image, kept across reboots and system updates, and applied to the
running system right away (`rpm-ostree install --apply-live`): no restart needed.
Only system updates need one. That is why updates are only *downloaded* in the
background and installed at the restart: once a new image is deployed, rpm-ostree
can't change the running system until you boot it. Firefox comes with Ferrite.

```sh
sudo dnf install w3m        # same as: ferrite install w3m
ferrite packages            # what you added
sudo dnf remove w3m
ferrite reset               # drop every change: back to the plain image
ferrite update              # download the system update; layered packages come along
ferrite restart             # install a downloaded update and restart (--shutdown)
dnf search / info / ...     # passed straight to dnf5
dnf install --transient X   # dnf5's own temporary overlay, gone after reboot
```

Desktop apps that ship as Flatpaks also work: Osmium installs them from Flathub
(per user), or use `flatpak` yourself. For a change everyone should get, add the package to
the `Containerfile` instead.

## GUI: compositor, toolkit, installer

All Rust, no GTK, no Qt, no Anaconda:

| Crate | What it is |
|---|---|
| `crates/ferrite-ui` | Ferrite's own widget toolkit. Immediate-mode widgets drawn with tiny-skia, text with cosmic-text, shown through Wayland shm (smithay-client-toolkit). `render_png` draws any app to a PNG without a display. |
| `crates/ferrite-comp` | Wayland compositor on Smithay. DRM/KMS + GBM/EGL (GLES, works on llvmpipe too), libinput, libseat. xdg-shell, xdg-decoration, wlr-layer-shell, fullscreen, own cursor. `--desktop` adds the shell and window management (see Desktop); `ferrite-comp -- CMD` is kiosk mode for one fullscreen app. Ctrl+Alt+F<n> switches VT. |
| `crates/ferrite-greeter` | The login screen (greetd IPC). |
| `crates/ferrite-settings` | The Settings app. `--screenshot DIR` renders every page. |
| `crates/ferrite-config` | `~/.config/ferrite/desktop.toml`: the desktop settings, shared by the compositor and Settings. |
| `crates/ferrite-installer` | Graphical installer: Welcome, Disk, Account, Review, Install. Writes the image with `bootc install to-disk`, then stages the account in `/etc/ferrite/firstboot.json` (SHA-512 crypt hash); `ferrite-firstboot.service` runs `ferrite firstboot` to create the user on first boot. |

```sh
just live arm64                                   # live installer image (Containerfile.live)
just live-qcow2 arm64                             # same, as a VM disk for testing
ferrite-installer --screenshot output/screens     # render every page to PNG
ferrite-installer --dry-run --windowed            # click through without touching disks
just live-iso arm64                               # bootable installer ISO -> output/
```

## Rename / rebrand checklist

The name appears in: `system_files/usr/lib/os-release`, `system_files/etc/issue`,
`system_files/usr/share/ferrite/logo.txt`, the `Containerfile` labels and the `ferrite`
crate. The `*_URL` lines in os-release point to `github.com/Ferrite-Linux/ferrite`; change
them to your repository.

os-release must not contain `#` comment lines: bootc-image-builder refuses to parse them.

`VERSION_ID` deliberately stays equal to the Fedora release (dnf, bootc-image-builder
and other tools rely on it). Ferrite's own version is `FERRITE_VERSION` and `PRETTY_NAME`.

## Rules for Ferrite code

1. Everything Ferrite writes is Rust, in this workspace under `crates/`.
2. Fedora packages are dependencies, not things we patch. Replace a Fedora piece by
   writing a Rust crate and swapping it in the `Containerfile`.
3. Each crate builds in the `rust-build` stage and is copied into `/usr/bin`. Once
   there are many, move to RPMs (via `cargo-generate-rpm`) or a COPR repo.

## Roadmap

- [x] 0.1: Fedora CLI base, Ferrite branding, fastfetch logo, `ferrite` CLI, x86_64 + aarch64
- [x] Ferrite package/update tool in Rust (`ferrite install/remove/update`, `dnf` shim)
- [x] Image signing (cosign): CI signs every image; installed systems move to
  the signed origin (`ostree-image-signed:`) at their next update and from then
  on install only images signed with `/etc/pki/containers/ferrite.pub`
- [x] Plymouth boot splash (the Fe hexagon), branded initramfs
- [x] Wayland compositor on [smithay](https://github.com/Smithay/smithay) (`ferrite-comp`)
- [x] Own GUI toolkit (`ferrite-ui`) and graphical installer (`ferrite-installer`)
- [x] Live installer ISO that boots straight into `ferrite-comp` + `ferrite-installer`
- [x] Ferrite DE: login screen, panel, launcher, titlebars, move/resize/maximize/minimize
- [x] Compositor: hotplug + multi-monitor, keyboard layouts, XWayland
- [x] Settings app, notifications, screen lock (all on `ferrite-ui`)
- [x] HiDPI and fractional scaling, file manager and everyday apps, software centre
- [x] Workspaces, edge snapping, overview, quick settings, tray, calendar
- [x] Sound, power, Bluetooth, printing, scanning, accounts, accessibility
- [x] 0.3: light style, palette, wallpapers, icons, animations; polkit agent;
  X11/Wayland clipboard; quarter tiling; package changes without a restart
- [x] 0.3.1: graphical boot splash on every machine; GNOME/Flatpak apps follow
  Ferrite's light/dark style and accent (`ferrite-portal`)
- [x] 0.3.2: Firefox included; app installs in one step with real progress;
  updates download in the background and install at restart
- [x] 0.4.0: Drivers page in Osmium (NVIDIA, Broadcom Wi-Fi, firmware and
  firmware updates); screen recording (Super+Shift+R); trackpad gestures;
  signed images; Intel Wi-Fi and laptop sound firmware; Ctrl+A in text fields
- [x] 0.4.1: compact portrait music player with the album art on top
- [x] 0.4.2: Files opens smaller and empty folders safely, windows have a clean
  top edge, and Media reads embedded MP3 artwork directly with FFmpeg
- [x] 0.5.4: touchscreens (tap, drag, flick, hold, pinch) and pens with pressure;
  windows fit again when a screen is turned
- [x] 0.6.0: on-screen keyboard; movement everywhere; installer with Wi-Fi, newest
  version, alongside other systems and encryption by default; legacy BIOS; GRUB theme;
  Flathub apps without questions

## Repositories

- [Ferrite-Linux/ferrite](https://github.com/Ferrite-Linux/ferrite): this repository, the whole OS
  (every crate, the image, the installer ISO). Changes are made here.
- [Ferrite-Linux/ferrite-comp](https://github.com/Ferrite-Linux/ferrite-comp): the compositor
  (`crates/ferrite-comp`, with its history), mirrored from here.
- [Ferrite-Linux/ferrite-ui](https://github.com/Ferrite-Linux/ferrite-ui): the toolkit
  (`crates/ferrite-ui`, with its history), mirrored from here.

Installer ISOs are attached to the [releases](https://github.com/Ferrite-Linux/ferrite/releases).

## License

Ferrite's own code is licensed under either of [Apache License, Version 2.0](LICENSE-APACHE)
or [MIT license](LICENSE-MIT), at your option.

