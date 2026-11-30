# syntax=docker/dockerfile:1
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# OpnTerm server image: a static musl binary on distroless, running as uid 10001.
# Build from the repository root:
#   docker build -f deploy/Dockerfile -t opnterm-server .
# Multi-arch (amd64/arm64) with buildx: the builder stage runs on each target
# platform and builds that platform's native musl target, so no cross C
# toolchain is needed for the bundled SQLite.

ARG RUST_IMAGE=rust:1.97-alpine@sha256:3c38f3f82c2f3d73da3b38e18d279393a04cb43ddded0e35088a8c3324d40900
ARG RUNTIME_IMAGE=gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab

FROM ${RUST_IMAGE} AS builder
# musl-dev: C headers and static libc for the bundled SQLite (rusqlite "bundled").
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
# The host triple on rust:alpine is <arch>-unknown-linux-musl, which links
# statically by default. Fail the build if the result is not static, since the
# runtime image has no libc.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p opnterm-server \
 && install -D -m 0755 target/release/opnterm-server /out/opnterm-server \
 && ! ldd /out/opnterm-server 2>/dev/null | grep -q '=>' \
 && mkdir -p /out/data

FROM ${RUNTIME_IMAGE}
LABEL org.opencontainers.image.title="opnterm-server" \
      org.opencontainers.image.description="OpnTerm self-hosted sync server" \
      org.opencontainers.image.source="https://github.com/Stevy2191/OpnTerm" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"
COPY --from=builder /out/opnterm-server /usr/local/bin/opnterm-server
# An empty /data owned by the server user, so a fresh named volume is writable.
COPY --from=builder --chown=10001:10001 /out/data /data
USER 10001:10001
ENV OPNTERM_DATA=/data \
    OPNTERM_PORT=8740
VOLUME /data
EXPOSE 8740
# The binary's own HTTP probe of http://127.0.0.1:$OPNTERM_PORT/healthz
# (the image has no shell, curl or wget).
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/opnterm-server", "--healthcheck"]
ENTRYPOINT ["/usr/local/bin/opnterm-server"]
