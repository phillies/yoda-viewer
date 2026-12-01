ARG BUILDPLATFORM
# Defaults to amd64 regardless of host arch; override with
# --build-arg DEPLOY_PLATFORM=linux/arm64 to target a different platform.
ARG DEPLOY_PLATFORM=linux/amd64

########### Compile Toolchain ############
FROM --platform=$BUILDPLATFORM rust:1-slim AS frontend-builder

WORKDIR /app

RUN apt-get update && apt-get install -y build-essential pkg-config libssl-dev

# Install Dioxus CLI for building frontend assets (same version as `dioxus`)
RUN CARGO_BUILD_JOBS=1 cargo install dioxus-cli --version 0.7.10 --locked --debug

# Copy workspace sources
COPY . .

# Build frontend assets (WASM + JS bundles)
# This produces the public/ directory with Dioxus client-side bundle
RUN cd crates/yoda-web && \
    dx build --release

# Normalize frontend bundle path so downstream stages can copy one known location.
RUN if [ -d /app/target/dx/yoda-web/release/web/public ]; then \
    cp -r /app/target/dx/yoda-web/release/web/public /app/web-public; \
    elif [ -d /app/dist/public ]; then \
    cp -r /app/dist/public /app/web-public; \
    else \
    echo "ERROR: could not find built Dioxus public assets" && \
    exit 1; \
    fi

############ Builder ############
# Runs on the native build platform (no QEMU) and cross-compiles for
# DEPLOY_PLATFORM instead of emulating the whole toolchain, which is what
# caused flaky `cc`/`cc1` segfaults under QEMU's x86_64-on-arm64 emulation.
FROM --platform=$BUILDPLATFORM rust:1-slim AS builder

ARG DEPLOY_PLATFORM
WORKDIR /app

# Install the cross toolchain for DEPLOY_PLATFORM (no-op extra on matching host).
RUN case "$DEPLOY_PLATFORM" in \
      linux/amd64) pkg=crossbuild-essential-amd64 ;; \
      linux/arm64) pkg=crossbuild-essential-arm64 ;; \
      *) echo "Unsupported DEPLOY_PLATFORM: $DEPLOY_PLATFORM" >&2; exit 1 ;; \
    esac && \
    apt-get update && apt-get install -y build-essential pkg-config libssl-dev "$pkg"

# Copy workspace sources
COPY . .

# Must run after COPY: rust-toolchain.toml pins the toolchain rustup resolves
# here, so the target needs to be added to that toolchain, not the image default.
# The server expects public/ to be adjacent to the binary at runtime.
RUN case "$DEPLOY_PLATFORM" in \
      linux/amd64) \
        target=x86_64-unknown-linux-gnu; \
        export CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc; \
        export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc ;; \
      linux/arm64) \
        target=aarch64-unknown-linux-gnu; \
        export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc; \
        export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc ;; \
      *) echo "Unsupported DEPLOY_PLATFORM: $DEPLOY_PLATFORM" >&2; exit 1 ;; \
    esac && \
    export PKG_CONFIG_ALLOW_CROSS=1 && \
    rustup target add "$target" && \
    cargo build --release --target "$target" -p yoda-web --features server && \
    mkdir -p /app/yoda-web-release && \
    cp "/app/target/$target/release/yoda-web" /app/yoda-web-release/

COPY --from=frontend-builder /app/web-public /app/yoda-web-release/public

FROM --platform=$DEPLOY_PLATFORM debian:trixie-slim AS runtime

WORKDIR /app

# Provide sensible defaults that can be overridden at `docker run` time.
ENV YODA_IMAGE_BASE_PATH=/data/images
ENV YODA_LABEL_BASE_PATH=/data/labels
ENV YODA_HOST=0.0.0.0
ENV YODA_PORT=8080

# Copy the compiled web server and public assets from the build stage
COPY --from=builder /app/yoda-web-release /usr/local/yoda-web

EXPOSE 8080

CMD ["/usr/local/yoda-web/yoda-web"]

# Variant that mounts the dataset from a remote host over sshfs.
# Build: docker build --target sshfs -t yoda-viewer-sshfs .
# Pass --build-arg INSTALL_AZ_CLI=1 when your ssh_config ProxyCommand uses `az`.
FROM runtime AS sshfs
ARG INSTALL_AZ_CLI=0
RUN apt-get update && apt-get install -y --no-install-recommends \
    openssh-client sshfs fuse3 ca-certificates curl && \
    if [ "$INSTALL_AZ_CLI" = "1" ]; then \
    curl -sL https://aka.ms/InstallAzureCLIDeb | bash; \
    fi && \
    echo "user_allow_other" >> /etc/fuse.conf && \
    rm -rf /var/lib/apt/lists/*
COPY docker/sshfs-entrypoint.sh /usr/local/bin/sshfs-entrypoint.sh
ENTRYPOINT ["/usr/local/bin/sshfs-entrypoint.sh"]
CMD []

# A build without --target produces the plain server image (the last stage).
FROM runtime
