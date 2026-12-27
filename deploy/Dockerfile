# syntax=docker/dockerfile:1
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# OpnTerm server image: a static musl binary on distroless, running as uid 10001,
# and the browser client's files.
# Build from the repository root:
#   docker build -f deploy/Dockerfile -t opnterm-server .
# Multi-arch (amd64/arm64) with buildx: the builder stage runs on each target
# platform and builds that platform's native musl target, so no cross C
# toolchain is needed for the bundled SQLite.

ARG RUST_IMAGE=rust:1.100-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32
# build: the web client is built here; release: see web-release below.
ARG WEB_SOURCE=build
ARG RUNTIME_IMAGE=gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab

# The browser client (apps/opnterm-web): WebAssembly, the same on every
# platform, so it is built once on the build machine's own platform. Built
# this way it is reproducible: the release's signed SHA256SUMS lists the
# bundle, and `docker build --target web-files --output dist/web` with this
# file at the release's commit gives the same bytes (see docs/SERVER.md).
FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS web
# clang: C for wasm32 (ring); bash: build.sh; binaryen: wasm-opt (smaller).
RUN apk add --no-cache musl-dev clang bash binaryen
WORKDIR /src
COPY . .
# wasm-bindgen-cli must match the wasm-bindgen version in Cargo.lock.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    rustup target add wasm32-unknown-unknown \
 && cargo install --locked wasm-bindgen-cli --version \
      "$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/"/,"",$3); print $3; exit}' Cargo.lock)" \
 && apps/opnterm-web/build.sh /out/web

# Only the bundle, to take out with `--output`.
FROM scratch AS web-files
COPY --from=web /out/web /

# Where the image's web files come from: built here (the default), or, for
# a release image, the release's own signed bundle passed in with
# `--build-context web-bundle=<folder> --build-arg WEB_SOURCE=release`, so
# the image serves exactly the files SHA256SUMS lists.
FROM web AS web-build
FROM scratch AS web-release
COPY --from=web-bundle / /out/web/
FROM web-${WEB_SOURCE} AS web-chosen

FROM ${RUST_IMAGE} AS builder
# musl-dev: C headers and static libc for the bundled SQLite (rusqlite "bundled").
# libcap-setcap: gives the capture helper its one file capability (below).
RUN apk add --no-cache musl-dev libcap-setcap
WORKDIR /src
COPY . .
# The host triple on rust:alpine is <arch>-unknown-linux-musl, which links
# statically by default. Fail the build if the result is not static, since the
# runtime image has no libc.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p opnterm-server \
 && install -D -m 0755 target/release/opnterm-server /out/opnterm-server \
 && install -D -m 0755 target/release/opnterm-capture /out/opnterm-capture \
 && ! ldd /out/opnterm-server 2>/dev/null | grep -q '=>' \
 && ! ldd /out/opnterm-capture 2>/dev/null | grep -q '=>' \
 && setcap cap_net_raw+ep /out/opnterm-capture \
 && mkdir -p /out/data

FROM ${RUNTIME_IMAGE}
LABEL org.opencontainers.image.title="opnterm-server" \
      org.opencontainers.image.description="OpnTerm self-hosted sync server" \
      org.opencontainers.image.source="https://github.com/Stevy2191/OpnTerm" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"
COPY --from=builder /out/opnterm-server /usr/local/bin/opnterm-server
# Network discovery's passive ARP and DHCP capture (OPNTERM_DISCOVERY_CAPTURE).
# Its NET_RAW file capability (BuildKit's COPY keeps it) works only when the
# container may have NET_RAW and no-new-privileges is off, which install.sh
# sets up when asked to "listen for devices passively"; the server never runs
# with it. Otherwise the helper cannot open its socket and capture stays off.
COPY --from=builder /out/opnterm-capture /usr/local/bin/opnterm-capture
# Served at /app/ once an admin turns the web client on.
COPY --from=web-chosen /out/web /usr/share/opnterm-server/web
# An empty /data owned by the server user, so a fresh named volume is writable.
COPY --from=builder --chown=10001:10001 /out/data /data
USER 10001:10001
ENV OPNTERM_DATA=/data \
    OPNTERM_PORT=8740 \
    OPNTERM_WEB_DIR=/usr/share/opnterm-server/web
VOLUME /data
EXPOSE 8740
# The binary's own HTTP probe of http://127.0.0.1:$OPNTERM_PORT/healthz
# (the image has no shell, curl or wget).
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/opnterm-server", "--healthcheck"]
ENTRYPOINT ["/usr/local/bin/opnterm-server"]
