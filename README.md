# Ferrite

A Linux distribution built on Fedora. Fedora supplies the base (kernel, systemd,
dnf, drivers), and **everything Ferrite adds on top is written in Rust**.

Right now Ferrite is Fedora's CLI system with its own name and a custom fastfetch
logo, for **x86_64** and **aarch64**. A desktop environment and more come later.

## How it's built

Ferrite is a **bootable container image** ([bootc](https://bootc-dev.github.io/)) built
from `quay.io/fedora/fedora-bootc`. That means:

- the OS is defined in one `Containerfile`, built like any container image,
- the same file builds both architectures,
- installed systems update atomically from the registry (`ferrite update`) and can roll back,
- [bootc-image-builder](https://github.com/osbuild/bootc-image-builder) turns the image
  into a qcow2 or raw disk; `iso/build-live-iso.sh` makes the installer ISO.

```
Containerfile              the OS: Fedora bootc base + packages + branding + Rust binaries
Containerfile.live         live installer: Ferrite + ferrite-comp + ferrite-installer on tty1
live_files/                files copied onto / in the live installer only
iso/build-live-iso.sh      assembles the bootable live ISO (squashfs + payload + UEFI boot)
system_files/              files copied as-is onto /
  usr/lib/os-release         NAME=Ferrite, ID=ferrite, ID_LIKE=fedora
  usr/share/ferrite/logo.txt fastfetch logo
  etc/xdg/fastfetch/         system-wide fastfetch config
  etc/profile.d/             fastfetch greeting on login
  etc/issue                  tty login banner
crates/                    Ferrite's Rust code (one Cargo workspace)
  ferrite-cli/               `ferrite` command: info / status / update / rollback / firstboot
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
and builds live installer ISOs for tags or a manual run with "Also build live installer ISOs".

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
- BIOS (legacy) boot of the ISO isn't set up: UEFI only, on both architectures.

## Installer ISO

`just live-iso arm64` builds `output/ferrite-live-arm64.iso` (UEFI; write it to a USB stick
or boot it in a VM). It starts Ferrite's own graphical installer on Ferrite's own
compositor: no Anaconda, no Lorax, no bootc-image-builder.

`iso/build-live-iso.sh` assembles it from two images:

- the live image (`Containerfile.live`) becomes `LiveOS/squashfs.img`, booted by dracut's
  standard `dmsquash-live` (`root=live:CDLABEL=FERRITE-LIVE`, RAM overlay);
- the Ferrite image is stored on the disc as an OCI layout in `payload/`. The installer
  finds it at `/run/initramfs/live/payload` and runs
  `bootc install to-disk --source-imgref oci:...`, so nothing is copied into RAM.

Boot uses Fedora's signed shim and GRUB (CD build), so Secure Boot works as for Fedora.
SELinux labels are computed from the image's own `file_contexts` and written into the
squashfs, so the live system runs enforcing. The live media has a root shell on tty2 and
on the serial console for troubleshooting (like Fedora install media); installed systems
don't.

After install, the system updates from `TARGET_IMAGE` in
`live_files/usr/lib/ferrite/installer.conf` (CI sets it to `ghcr.io/<owner>/ferrite:latest`).

The Ferrite image skips `systemd-remount-fs` on bootc boots (see
`system_files/usr/lib/systemd/system/systemd-remount-fs.service.d/`); this is harmless and
kept for systems installed with the earlier Anaconda-based ISO.

## GUI: compositor, toolkit, installer

All Rust, no GTK, no Qt, no Anaconda:

| Crate | What it is |
|---|---|
| `crates/ferrite-ui` | Ferrite's own widget toolkit. Immediate-mode widgets drawn with tiny-skia, text with cosmic-text, shown through Wayland shm (smithay-client-toolkit). `render_png` draws any app to a PNG without a display. |
| `crates/ferrite-comp` | Wayland compositor on Smithay. DRM/KMS + GBM/EGL (GLES, works on llvmpipe too), libinput, libseat. xdg-shell, wlr-layer-shell, fullscreen, own cursor. `ferrite-comp -- CMD` runs CMD as the session. Ctrl+Alt+Backspace quits, Ctrl+Alt+F<n> switches VT. |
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
crate. The `*_URL` lines in os-release point to `github.com/ferrite-os/ferrite`; change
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
- [ ] Ferrite package/update tool in Rust (wrapping bootc + dnf for layered packages)
- [ ] Image signing (cosign / sigstore) and `bootc` signature enforcement
- [ ] Plymouth boot splash + GRUB theme
- [x] Wayland compositor on [smithay](https://github.com/Smithay/smithay) (`ferrite-comp`; single output for now)
- [x] Own GUI toolkit (`ferrite-ui`) and graphical installer (`ferrite-installer`)
- [x] Live installer ISO that boots straight into `ferrite-comp` + `ferrite-installer`
- [ ] Compositor: hotplug + multi-monitor, keyboard layouts, window moving/tiling
- [ ] Ferrite DE: panel, launcher, settings, notifications (all on `ferrite-ui`)
- [ ] `ferrite-desktop` image variant built `FROM` the CLI image
