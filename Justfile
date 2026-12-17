# Ferrite build recipes. Needs podman (rootful for disk/ISO builds) and `just`.
# On macOS: podman machine init --rootful && podman machine start

image   := env("FERRITE_IMAGE", "localhost/ferrite")
fedora  := env("FEDORA_VERSION", "45")
bib     := "quay.io/centos-bootc/bootc-image-builder:latest"

# amd64 or arm64 (default: this machine)
arch    := if arch() == "aarch64" { "arm64" } else { "amd64" }

default:
    @just --list

# Build the OS container image for one arch: just build arm64
build target=arch:
    sudo podman build --platform linux/{{target}} \
        --build-arg FEDORA_VERSION={{fedora}} \
        -t {{image}}:{{target}} .

# Build both arches (non-native one runs under qemu-user emulation: slow)
build-all: (build "amd64") (build "arm64")

# Quick look inside the image: fastfetch, os-release, ferrite info
smoke target=arch:
    sudo podman run --rm --platform linux/{{target}} {{image}}:{{target}} \
        sh -c 'fastfetch; cat /usr/lib/os-release; ferrite info'

# Live installer image: ferrite-comp + ferrite-installer GUI on tty1
live target=arch: (build target)
    sudo podman build --platform linux/{{target}} -f Containerfile.live \
        --build-arg BASE={{image}}:{{target}} -t {{image}}-live:{{target}} .

# Live installer ISO -> output/ferrite-live-<arch>.iso (UEFI, and legacy BIOS on x86_64). Boots into the graphical
# installer; the Ferrite image is on the disc as the install payload.
live-iso target=arch: (live target)
    mkdir -p output
    sudo podman run --rm --privileged --security-opt label=disable \
        --platform linux/{{target}} \
        -v /var/lib/containers/storage:/var/lib/containers/storage \
        -v ./iso:/iso:ro -v ./output:/output -v /var/tmp:/work \
        -v ferrite-iso-dnf:/var/cache/libdnf5 \
        registry.fedoraproject.org/fedora:{{fedora}} \
        bash /iso/build-live-iso.sh {{image}}-live:{{target}} {{image}}:{{target}} \
        /output/ferrite-live-{{target}}.iso

# Live installer as a VM disk -> output/qcow2/disk.qcow2 (for GUI testing)
live-qcow2 target=arch: (live target)
    just _bib qcow2 {{target}} config/disk.toml {{image}}-live:{{target}}

# VM disk -> output/qcow2/disk.qcow2
qcow2 target=arch: (build target)
    just _bib qcow2 {{target}} config/disk.toml

# Raw disk image (e.g. for ARM boards / dd to USB) -> output/image/disk.raw
raw target=arch: (build target)
    just _bib raw {{target}} config/disk.toml

_bib type target config src=(image + ":" + target) *extra="":
    mkdir -p output
    sudo podman run --rm -it --privileged --pull=newer \
        --security-opt label=type:unconfined_t \
        -v ./{{config}}:/config.toml:ro \
        -v ./output:/output \
        -v /var/lib/containers/storage:/var/lib/containers/storage \
        {{bib}} --type {{type}} --target-arch {{ if target == "arm64" { "aarch64" } else { "x86_64" } }} \
        --rootfs btrfs {{extra}} {{src}}

# Boot the qcow2 in QEMU (native arch). Serial console in this terminal; quit: Ctrl-a x
# Opened with snapshot=on, so nothing you do in the VM is written to the disk.
vm:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ "$(uname)" = Darwin ]; then
        accel=hvf; fw=$(brew --prefix)/share/qemu/edk2-{{ if arch == "arm64" { "aarch64" } else { "x86_64" } }}-code.fd
    else
        accel=kvm; fw={{ if arch == "arm64" { "/usr/share/edk2/aarch64/QEMU_EFI.fd" } else { "/usr/share/edk2/ovmf/OVMF_CODE.fd" } }}
    fi
    qemu-system-{{ if arch == "arm64" { "aarch64 -M virt" } else { "x86_64 -M q35" } }} \
        -accel $accel -cpu host -m 4096 -smp 4 -nographic \
        -drive if=pflash,format=raw,readonly=on,file=$fw \
        -drive file=output/qcow2/disk.qcow2,if=virtio,format=qcow2,snapshot=on \
        -nic user,model=virtio-net-pci,hostfwd=tcp::2222-:22

# Rust workspace
test:
    cargo test --workspace
lint:
    cargo fmt --check && cargo clippy --workspace -- -D warnings

clean:
    cargo clean
    sudo rm -rf output
