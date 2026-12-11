FROM ubuntu:24.04

# A failing command on the left of a pipe must fail the build step, not be hidden by the
# command on the right: `curl ... | bash` would otherwise succeed with a failed download.
SHELL ["/bin/bash", "-o", "pipefail", "-c"]

# Toolchain-only image — no git, gh, claude, sudo, docker, vim, jq, or any
# orchestration wrapper. Just the compiler and runtime dependencies needed to
# build and test the Yinz compiler (Rust + LLVM 18 + Node 22 for the VSCode
# extension build path).
# hadolint ignore=DL3008
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    llvm-18-dev \
    clang-18 \
    libclang-18-dev \
    curl \
    ca-certificates \
    unzip \
    && apt-get clean && rm -rf /var/lib/apt/lists/*

# Node.js 22 — nodesource setup script requires root to register the apt source.
# Run as root here, then switch to the ubuntu user below.
# hadolint ignore=DL3008
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
    && apt-get install -y --no-install-recommends nodejs \
    && apt-get clean && rm -rf /var/lib/apt/lists/*

# Switch to the stock ubuntu user (uid 1000) so that files written into the
# bind-mounted project directory are owned by host uid 1000 (patrick), not root.
# Root-owned build artifacts in the bind mount require sudo to remove on the host.
USER ubuntu
WORKDIR /home/ubuntu

# Rust stable toolchain. rustup installs into ~/.cargo for the ubuntu user.
# The cargo-registry named volume (declared in docker-compose.yml) is mounted at
# ~/.cargo/registry so downloaded crates persist across container rebuilds without
# being baked into the image layer.
RUN curl https://sh.rustup.rs -sSf | sh -s -- -y --default-toolchain stable
ENV PATH="/home/ubuntu/.cargo/bin:${PATH}"

# Nightly toolchain + Miri + rust-src — Miri (UB/leak detector) and the ASan/TSan
# sanitizers (RUSTFLAGS="-Zsanitizer=...") both require nightly plus rust-src (so
# cargo can build libstd from source with the sanitizer instrumented in). This is
# a dev-time/CI-time verification toolchain only — it never ships in a Yinz-compiled
# binary, so it does not affect the language's own runtime-dependency story (M6
# Phase 6b: `ynz-runtime`'s Miri + TSan/ASan sanitizer lane).
RUN rustup toolchain install nightly \
    && rustup component add --toolchain nightly miri rust-src

# cargo-nextest — prebuilt binary install (no compiling nextest itself from source,
# which would cost several extra minutes on image build). Runs the workspace test
# suite in parallel processes instead of cargo test's single-process runner; the
# shared global gate-resolver (lib-gate-resolver.sh) prefers it automatically over
# `cargo test` whenever `cargo-nextest` is on PATH in whichever environment resolves
# the gate — for this project that's inside this container, never the bare host.
RUN curl -LsSf https://get.nexte.st/latest/linux | tar zxf - -C /home/ubuntu/.cargo/bin

# Pre-create the registry cache directory so the named volume mount (declared in
# docker-compose.yml) inherits ubuntu ownership from the image layer rather than
# being initialized as root. Docker copies image-directory contents into a newly
# created named volume on first mount, preserving owner/permissions.
RUN mkdir -p /home/ubuntu/.cargo/registry/cache \
           /home/ubuntu/.cargo/registry/src \
           /home/ubuntu/.cargo/registry/index

WORKDIR /work
