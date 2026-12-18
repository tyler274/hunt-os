# Cached HuntOS CI & local `nektos/act` runner image.
#
# Pre-installs:
#   - Ubuntu 24.04 + clang/lld fast linker + poppler-utils + Python 3 + Tauri GTK/WebKit libs
#   - Node.js 22 (for scripts/check-ui-static.mjs)
#   - Determinate Nix (root-only `--init none`, flakes enabled, sandbox disabled for containers)
#   - Pinned Rust 1.99.1 (`rustfmt`, `clippy`, `wasm32-unknown-unknown`) + `cargo-deny`
#
# Published to `ghcr.io/<owner>/hunt-os-ci:latest` and `:<hash>` by `.github/workflows/ci-image.yml`,
# and usable directly as the local `act` container image via `.actrc` + `scripts/run-act-ci.sh`.
FROM ubuntu:24.04

ARG DEBIAN_FRONTEND=noninteractive
ARG RUST_TOOLCHAIN=1.99.1
ARG CARGO_DENY_VERSION=0.18.2

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      bash \
      build-essential \
      ca-certificates \
      clang \
      curl \
      git \
      jq \
      libayatana-appindicator3-dev \
      libgtk-3-dev \
      librsvg2-dev \
      libssl-dev \
      libwebkit2gtk-4.1-dev \
      lld \
      pkg-config \
      poppler-utils \
      python3 \
      sudo \
      xz-utils \
 && curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
 && apt-get install -y --no-install-recommends nodejs \
 && rm -rf /var/lib/apt/lists/*

# Allow passwordless sudo for actions/scripts expecting GitHub runner parity.
RUN echo 'root ALL=(ALL) NOPASSWD:ALL' >> /etc/sudoers

# Determinate Nix (single-user container mode, no systemd daemon required).
RUN curl --proto '=https' --tlsv1.2 -sSf -L https://install.determinate.systems/nix \
 | sh -s -- install linux \
     --init none \
     --no-confirm \
     --extra-conf "sandbox = false" \
     --extra-conf "experimental-features = nix-command flakes"

ENV RUSTUP_HOME=/usr/local/rustup
ENV CARGO_HOME=/usr/local/cargo
ENV PATH=/usr/local/cargo/bin:/nix/var/nix/profiles/default/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=clang
ENV RUSTFLAGS="-C link-arg=-fuse-ld=lld"

# Trust bind-mounted workspaces under GitHub Actions and local nektos/act containers.
RUN git config --system --add safe.directory '*'

# Pinned Rust toolchain (matching rust-toolchain.toml) + wasm32 target + cargo-deny.
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
 | sh -s -- -y \
     --default-toolchain "${RUST_TOOLCHAIN}" \
     --profile default \
     --component rustfmt \
     --component clippy \
     --target wasm32-unknown-unknown \
 && cargo install --locked cargo-deny --version "${CARGO_DENY_VERSION}" \
 && rm -rf /usr/local/cargo/registry/cache /usr/local/cargo/registry/src /tmp/*
