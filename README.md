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
and has an ISO job, currently switched off (see Status).

After installing from an ISO, point the system at the registry so updates arrive:

```bash
sudo bootc switch ghcr.io/<owner>/ferrite:latest
```

## Status (2026-12-13)

Tested on Apple Silicon, in a Fedora 44 Lima VM with rootful podman:

- `just build arm64`: image builds, `bootc container lint` passes with no warnings.
- `just qcow2 arm64` + `just vm`: boots in about 6 s to the Ferrite login banner. Login shows
  the fastfetch greeting, `systemctl is-system-running` says `running`, `ferrite status` works.
- `just iso`: **broken upstream**. The current `bootc-image-builder:latest` can't build a
  Fedora 45 installer ISO, even for stock `quay.io/fedora/fedora-bootc:45`: it installs
  Fedora 45 packages with its own CentOS 9 `rpm`, which fails. Until that's fixed, use the
  qcow2 or `just raw` disk image, or build an installer container for the `bootc-installer`
  type (it needs shim/GRUB and an installer inside the image).
- x86_64: not built locally yet (CI builds it on a native runner).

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
- [ ] Wayland compositor (e.g. built on [smithay](https://github.com/Smithay/smithay))
- [ ] Ferrite DE: panel, launcher, settings, notifications (Rust; iced / GTK4-rs / slint)
- [ ] `ferrite-desktop` image variant built `FROM` the CLI image
