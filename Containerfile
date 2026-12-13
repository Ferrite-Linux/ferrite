# Ferrite: a Fedora-based OS where everything we add is written in Rust.
# Built as a bootable container (bootc). Same file builds x86_64 and aarch64:
#   podman build --platform linux/amd64 ...   /   --platform linux/arm64 ...
ARG FEDORA_VERSION=45

# ---------- Stage 1: build the Ferrite CLI ----------
# (GUI crates are built in Containerfile.live, which needs extra -devel packages)
FROM registry.fedoraproject.org/fedora:${FEDORA_VERSION} AS rust-build
RUN dnf -y install --setopt=install_weak_deps=False cargo rust gcc && dnf clean all
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p ferrite-cli \
 && mkdir -p /out/bin \
 && cp target/release/ferrite /out/bin/

# ---------- Stage 2: the OS image ----------
FROM quay.io/fedora/fedora-bootc:${FEDORA_VERSION}
ARG FEDORA_VERSION

LABEL org.opencontainers.image.title="Ferrite" \
      org.opencontainers.image.description="Ferrite OS - Fedora base, Rust userland on top" \
      org.opencontainers.image.version="0.1.0" \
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

# Branding overlay (os-release, issue, fastfetch config + logo, greeting)
COPY system_files/ /
RUN sed -i "s/@FEDORA_VERSION@/${FEDORA_VERSION}/g" /usr/lib/os-release \
 && echo "ferrite" > /etc/hostname \
 && chmod 0644 /etc/profile.d/ferrite-greeting.sh \
 && systemctl enable ferrite-firstboot.service

# Ferrite Rust binaries
COPY --from=rust-build /out/bin/ /usr/bin/

# Sanity checks: fail the build if branding didn't apply
RUN . /usr/lib/os-release && test "$ID" = ferrite && test "$VERSION_ID" = "${FEDORA_VERSION}" \
 && ferrite --version \
 && bootc container lint
