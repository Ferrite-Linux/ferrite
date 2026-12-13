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
  into an installer ISO, qcow2 or raw disk.

```
Containerfile              the OS: Fedora bootc base + packages + branding + Rust binaries
Containerfile.installer    installer environment for the ISO (Anaconda on top of Ferrite)
system_files/              files copied as-is onto /
  usr/lib/os-release         NAME=Ferrite, ID=ferrite, ID_LIKE=fedora
  usr/share/ferrite/logo.txt fastfetch logo
  etc/xdg/fastfetch/         system-wide fastfetch config
  etc/profile.d/             fastfetch greeting on login
  etc/issue                  tty login banner
crates/                    Ferrite's Rust code (one Cargo workspace)
  ferrite-cli/               `ferrite` command: info / status / update / rollback
config/                    bootc-image-builder configs (iso.toml, disk.toml)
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
just iso              # installer ISO      -> output/bootiso/install.iso
just qcow2            # VM disk           -> output/qcow2/disk.qcow2
just raw arm64        # raw disk for ARM  -> output/image/disk.raw
```

CI (`.github/workflows/build.yml`) builds amd64 on `ubuntu-24.04` and arm64 on
`ubuntu-24.04-arm`, pushes `ghcr.io/<owner>/ferrite:latest` as a multi-arch image,
and builds installer ISOs for tags or a manual run with "Also build installer ISOs".

## Status (2026-12-13)

Tested on Apple Silicon, in a Fedora 44 Lima VM with rootful podman:

- `just build arm64`: image builds, `bootc container lint` passes with no warnings.
- `just qcow2 arm64` + `just vm`: boots in about 6 s to the Ferrite login banner. Login shows
  the fastfetch greeting, `systemctl is-system-running` says `running`, `ferrite status` works.
- `just iso arm64 config/iso-test.toml`: builds a 2.3 GB installer ISO. Booted in QEMU, it
  installs Ferrite unattended to a blank disk in under two minutes; the installed system
  boots to `running` with no failed units, user in `wheel`, btrfs root, `ferrite status` OK.
- Interactive install (`config/iso.toml`): built the same way, not walked through by hand yet.
- x86_64: not built locally yet (CI builds it on a native runner).
- `just live-qcow2 arm64`: boots straight into `ferrite-comp` + `ferrite-installer` on tty1
  (virtio-gpu, llvmpipe). Clicked and typed through every page in QEMU and installed to a
  blank disk for real (under 2 min). The installed disk boots to `running`; first boot
  created the account from the installer, and its password and sudo work.
- The live system needs the payload image in its container storage (`localhost/ferrite:latest`).
  No bootable live ISO for the GUI installer yet: next step.

## Installer ISO

`bootc-image-builder`'s classic `anaconda-iso` type can't build Fedora 45 ISOs right now
(it installs Fedora 45 packages with its own CentOS 9 `rpm`, which fails, even for stock
`fedora-bootc:45`). So Ferrite uses the `bootc-installer` type instead:

1. `Containerfile.installer` builds `ferrite-installer`: Ferrite + Anaconda (text mode),
   its dracut modules, Lorax templates, and shim/GRUB copied to `/boot/efi`.
2. bootc-image-builder boots that image as the live installer and embeds the real
   `ferrite` image as the install payload (`--installer-payload-ref`).
3. After install, the system tracks the payload ref for updates. CI passes
   `ghcr.io/<owner>/ferrite:latest`; a local build tracks `localhost/ferrite:<arch>`, so run
   `sudo bootc switch ghcr.io/<owner>/ferrite:latest` once on those.

Two bootc quirks the installer works around (details in the files):
`Containerfile.installer` turns `/mnt` back into a real directory for Anaconda, and the
Ferrite image skips `systemd-remount-fs` on bootc boots, because Anaconda writes a `/` line
to `/etc/fstab` that can't be applied to the read-only composefs root.

`config/iso.toml` is the interactive installer; `config/iso-test.toml` installs unattended
(wipes the first disk, user `ferrite`/`ferrite`): `just iso arm64 config/iso-test.toml`.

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
- [ ] Live installer ISO that boots straight into `ferrite-comp` + `ferrite-installer`
- [ ] Compositor: hotplug + multi-monitor, keyboard layouts, window moving/tiling
- [ ] Ferrite DE: panel, launcher, settings, notifications (all on `ferrite-ui`)
- [ ] `ferrite-desktop` image variant built `FROM` the CLI image
