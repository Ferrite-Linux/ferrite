# Ferrite: a Fedora-based OS with a Rust desktop.
# Built as a bootable container (bootc). Same file builds x86_64 and aarch64:
#   podman build --platform linux/amd64 ...   /   --platform linux/arm64 ...
ARG FEDORA_VERSION=45

# ---------- Stage 1: build Ferrite's Rust code ----------
FROM registry.fedoraproject.org/fedora:${FEDORA_VERSION} AS rust-build
RUN dnf -y install --setopt=install_weak_deps=False \
        cargo rust gcc pkgconf-pkg-config \
        libseat-devel libinput-devel systemd-devel libdrm-devel mesa-libgbm-devel \
        mesa-libEGL-devel libxkbcommon-devel wayland-devel fontconfig-devel freetype-devel \
        pam-devel \
    && dnf clean all
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
 && mkdir -p /out/bin \
 && cd target/release \
 && mkdir -p /out/libexec \
 && cp ferrite ferrite-comp ferrite-greeter ferrite-installer ferrite-settings \
       ferrite-files ferrite-text ferrite-calc ferrite-images ferrite-docs ferrite-media \
       ferrite-archives ferrite-tasks ferrite-disks ferrite-scan osmium ferrite-polkit /out/bin/ \
 && cp ferrite-admin ferrite-portal /out/libexec/

# ---------- Stage 2: the OS image ----------
FROM quay.io/fedora/fedora-bootc:${FEDORA_VERSION}
ARG FEDORA_VERSION

LABEL org.opencontainers.image.title="Ferrite" \
      org.opencontainers.image.description="Ferrite OS - Fedora base, Rust userland on top" \
      org.opencontainers.image.version="0.5.0-preview.1" \
      version="0.5.0-preview.1" \
      org.opencontainers.image.source="https://github.com/Ferrite-Linux/ferrite" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      containers.bootc=1

# Base CLI packages (keep this list small; Ferrite components come from Rust)
RUN dnf -y install --setopt=install_weak_deps=False \
        fastfetch \
        bash-completion \
        vim-minimal \
        htop \
        tmux \
        git-core \
        curl \
        NetworkManager-tui \
    && dnf clean all \
    && rm -rf /var/cache/libdnf5 /var/lib/dnf /var/log/dnf5.log /var/cache/ldconfig /run/dnf

# The Ferrite desktop: compositor runtime (KMS, GBM/EGL incl. llvmpipe, input),
# greetd for the login screen, fonts, and a Rust terminal (Alacritty). No GTK, no Qt.
# Xwayland runs X11 apps; libnotify gives scripts `notify-send`.
RUN dnf -y install --setopt=install_weak_deps=False \
        libseat libinput libxkbcommon xkeyboard-config libwayland-server libwayland-client \
        libdrm mesa-dri-drivers mesa-libgbm mesa-libEGL libglvnd-egl \
        fontconfig rsms-inter-fonts google-noto-sans-vf-fonts google-noto-sans-mono-vf-fonts \
        greetd alacritty dbus-tools xdg-utils \
        xorg-x11-server-Xwayland libnotify NetworkManager polkit \
    && dnf clean all \
    && rm -rf /var/cache/libdnf5 /var/lib/dnf /var/log/dnf5.log /var/cache/ldconfig /run/dnf

# Hardware and system services behind Settings, the panel and the apps:
# sound (PipeWire), Bluetooth, printing and scanning (CUPS, SANE with
# driverless network scanners), power (UPower, power profiles), drives
# (UDisks), accounts, Wi-Fi, VPNs, the captive-portal check, the screen
# reader's voice, Flathub (Osmium) and libmpv (Media).
RUN dnf -y install --setopt=install_weak_deps=False \
        pipewire pipewire-pulseaudio pipewire-alsa wireplumber \
        bluez pipewire-utils python3-gobject gvfs-smb gvfs-fuse avahi avahi-tools cryptsetup \
        cups cups-filters sane-backends sane-airscan \
        upower power-profiles-daemon \
        udisks2 accountsservice xdg-user-dirs \
        NetworkManager-wifi NetworkManager-openvpn NetworkManager-config-connectivity-fedora \
        speech-dispatcher speech-dispatcher-espeak-ng espeak-ng \
        flatpak appstream-data mpv-libs firefox ffmpeg-free \
        plymouth plymouth-theme-spinner \
        xdg-desktop-portal xdg-desktop-portal-gtk libglvnd-gles \
    && dnf clean all \
    && rm -rf /var/cache/libdnf5 /var/lib/dnf /var/log/dnf5.log /var/cache/ldconfig /run/dnf

# Real laptops: firmware the base image leaves out. Intel Wi-Fi (every
# generation) and Bluetooth, Intel laptop sound (SOF) with ALSA's device
# profiles (UCM, without which modern laptops show no speakers), Intel
# cameras, MediaTek and Marvell Wi-Fi; Qualcomm's for Snapdragon laptops.
RUN dnf -y install --setopt=install_weak_deps=False \
        iwlwifi-mvm-firmware iwlwifi-mld-firmware iwlwifi-dvm-firmware iwlegacy-firmware \
        iwlbluetooth-firmware alsa-sof-firmware alsa-ucm intel-vsc-firmware \
        mediatek-firmware libertas-firmware \
        $([ "$(uname -m)" = aarch64 ] && echo qcom-firmware) \
    && dnf clean all \
    && rm -rf /var/cache/libdnf5 /var/lib/dnf /var/log/dnf5.log /var/cache/ldconfig /run/dnf

# RPM Fusion, switched off: Osmium's Drivers page switches it on
# (ferrite-admin enable-rpmfusion) for NVIDIA's and Broadcom's drivers. Its
# release packages keep the repositories where only dnf5 looks; rpm-ostree
# reads /etc/yum.repos.d, and a file of the same name there wins for dnf5.
RUN dnf -y install \
        https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-${FEDORA_VERSION}.noarch.rpm \
        https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-${FEDORA_VERSION}.noarch.rpm \
    && for r in free free-updates nonfree nonfree-updates; do \
           sed 's/^enabled=.*/enabled=0/' /usr/share/dnf5/repos.d/rpmfusion-$r.repo \
               > /etc/yum.repos.d/rpmfusion-$r.repo; done \
    && dnf clean all \
    && rm -rf /var/cache/libdnf5 /var/lib/dnf /var/log/dnf5.log /var/cache/ldconfig /run/dnf

# Branding overlay (os-release, issue, fastfetch config + logo, greeting)
# Staged and normalised first: a checkout with a strict umask would otherwise
# give new directories mode 700 and hide their files from users.
COPY system_files/ /tmp/system_files/
RUN chmod -R u+rwX,go+rX-w /tmp/system_files \
 && tar -C /tmp/system_files -cf - . | tar -C / -xf - --no-overwrite-dir --no-same-owner \
 && rm -rf /tmp/system_files

# Signature checking for Ferrite's own images (signing/README.md): only in
# images CI signs (SIGNED=1). An unsigned image with it would refuse itself.
ARG SIGNED=0
COPY signing/etc/ /tmp/signing/
RUN if [ "$SIGNED" = 1 ]; then \
        chmod -R u+rwX,go+rX-w /tmp/signing \
        && tar -C /tmp/signing -cf - . | tar -C /etc -xf - --no-overwrite-dir --no-same-owner \
        && grep -q '"ghcr.io/ferrite-linux"' /etc/containers/policy.json; \
    fi \
 && rm -rf /tmp/signing
RUN sed -i "s/@FEDORA_VERSION@/${FEDORA_VERSION}/g" /usr/lib/os-release \
 && echo "ferrite" > /etc/hostname \
 && chmod 0644 /etc/profile.d/ferrite-greeting.sh \
 && systemctl enable ferrite-firstboot.service greetd.service ferrite-usage.timer ferrite-update.timer \
        fwupd-refresh.timer \
       bluetooth.service cups.socket avahi-daemon.service \
 && systemctl mask bootc-fetch-apply-updates.timer \
 && ln -sf ../usr/lib/system-release /etc/system-release \
 && systemctl set-default graphical.target

# Boot splash (the theme is in system_files): put it in the initramfs.
# Its password prompt (disk unlock) reuses the spinner theme's dialog images.
RUN for f in bullet capslock entry keyboard keymap-render lock; do \
        cp "/usr/share/plymouth/themes/spinner/$f.png" /usr/share/plymouth/themes/ferrite/; done \
 && printf 'add_dracutmodules+=" crypt "\n' > /usr/lib/dracut/dracut.conf.d/60-ferrite-crypt.conf \
 && plymouth-set-default-theme ferrite \
 && kver=$(cd /usr/lib/modules && echo *) \
 && dracut --no-hostonly --reproducible -f "/usr/lib/modules/$kver/initramfs.img" "$kver" \
 && lsinitrd "/usr/lib/modules/$kver/initramfs.img" > /tmp/initrd.txt \
 && grep -q 'plymouth/themes/ferrite/watermark.png' /tmp/initrd.txt \
 && grep -q 'plymouth/two-step.so' /tmp/initrd.txt \
 && rm /tmp/initrd.txt

# Ferrite Rust binaries. `dnf` becomes ferrite's package front end on a booted
# system (install/remove are layered with rpm-ostree, so they survive reboots
# and updates); in container builds it is plain dnf5.
COPY --from=rust-build /out/bin/ /usr/bin/
COPY --from=rust-build /out/libexec/ /usr/libexec/
RUN ln -sf ferrite /usr/bin/dnf

# Sanity checks: fail the build if branding didn't apply
RUN . /usr/lib/os-release && test "$ID" = ferrite && test "$VERSION_ID" = "${FEDORA_VERSION}" \
 && ferrite --version \
 && dnf --version >/dev/null \
 && ferrite-comp --help 2>&1 | grep -q usage \
 && ferrite-settings --help | grep -q pages \
 && test -x /usr/libexec/ferrite-admin && test -x /usr/bin/osmium && test -x /usr/bin/ferrite-scan \
 && test -x /usr/bin/ferrite-polkit && test -x /usr/libexec/ferrite-portal \
 && test -e /usr/lib/systemd/user/ferrite-session.target && ls /usr/lib*/libGLESv2.so.2 \
 && for d in /usr/share/applications/ferrite-*.desktop /usr/share/applications/osmium.desktop; do \
        test -x "/usr/bin/$(sed -n 's/^Exec=\([^ ]*\).*/\1/p' "$d")" || { echo "missing for $d"; exit 1; }; done \
 && test -x /usr/bin/Xwayland && ffmpeg -hide_banner -encoders | grep -q libvpx && test -e /usr/share/applications/org.mozilla.firefox.desktop \
 && ls /usr/lib/firmware/iwlwifi-*.ucode* /usr/lib/firmware/intel/sof* /usr/share/alsa/ucm2 >/dev/null \
 && test -e /etc/yum.repos.d/rpmfusion-nonfree.repo && ! grep -q '^enabled=1' /etc/yum.repos.d/rpmfusion-*.repo \
 && fc-list | grep -q "Inter Display" \
 && test "$(stat -c %a /etc/alacritty /etc/xdg/fastfetch /usr/share/ferrite | sort -u)" = 755 \
 && test -z "$(find / /usr /usr/lib /etc -maxdepth 0 ! -perm -o+rx)" \
 && test "$(systemctl is-enabled bootc-fetch-apply-updates.timer)" = masked \
 && systemctl is-enabled ferrite-update.timer \
 && bootc container lint
