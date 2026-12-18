# syntax=docker/dockerfile:1
# Bookie — FROM scratch static container (DEPLOY-02 / D-68).
#
# Multi-stage: a Rust builder produces the static musl binary; the final
# stage is FROM scratch with ONLY the binary and bundled tzdata. No shell,
# no libc, no package manager — the attack surface is the binary itself.
#
# Build:   docker build -t bookie:latest .
# Run:     docker run -d -p 3000:3000 -v bookie-data:/data \
#            -e BOOKIE__SERVER__DB_PATH=/data/bookie.db \
#            -e BOOKIE__SERVER__BIND_ADDR=0.0.0.0:3000 \
#            bookie:latest
#
# NOT VERIFIED IN CI: docker is unavailable in the Phase 7 build
# environment. This Dockerfile is statically reviewed but `docker build`
# and `docker run` were NOT executed. See docs/DEPLOY.md for the
# verification steps to run on a docker-enabled host.

# ── Stage 1: builder ────────────────────────────────────────────────────────
FROM rust:1-slim-bookworm AS builder

# musl target + musl-gcc for the bundled SQLite C compilation.
RUN apt-get update \
    && apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-unknown-linux-musl

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY migrations ./migrations
COPY src ./src
COPY templates ./templates
COPY static ./static

RUN cargo build --release --target x86_64-unknown-linux-musl \
    && cp target/x86_64-unknown-linux-musl/release/bookie /bookie \
    && strip /bookie

# ── Stage 2: FROM scratch ───────────────────────────────────────────────────
FROM scratch

# The static musl binary — zero runtime dependencies.
COPY --from=builder /bookie /bookie

# Bundled tzdata: chrono-tz compiles the IANA database into the binary, but
# some code paths (and operators expecting /usr/share/zoneinfo) benefit from
# having the zoneinfo files present. Copy them from the builder's Debian.
COPY --from=builder /usr/share/zoneinfo /usr/share/zoneinfo

# Non-root: numeric UID/GID 65534 (nobody/nogroup) — no /etc/passwd needed
# in FROM scratch.
USER 65534:65534

# The SQLite database lives on a volume. WAL mode requires the containing
# directory to be writable by the runtime UID.
# WARNING: DB on local disk — WAL breaks on NFS. Do not mount /data over NFS.
VOLUME /data
WORKDIR /data

EXPOSE 3000

# Default config via env (BOOKIE__SECTION__KEY pattern). Override at runtime:
#   -e BOOKIE__SERVER__BIND_ADDR=0.0.0.0:3000
#   -e BOOKIE__SERVER__DB_PATH=/data/bookie.db
#   -e BOOKIE__HOST__SLUG=your-name
#   -e BOOKIE__HOST__TIMEZONE=Europe/Paris
ENV BOOKIE__SERVER__BIND_ADDR=0.0.0.0:3000 \
    BOOKIE__SERVER__DB_PATH=/data/bookie.db

ENTRYPOINT ["/bookie"]
CMD ["serve"]

# Healthcheck: /healthz returns 200 when process+DB+calendar are healthy,
# 503 otherwise. Requires a shell for the probe — FROM scratch has none,
# so the healthcheck is commented out. Use an external probe instead:
#   curl -f http://localhost:3000/healthz || exit 1
# HEALTHCHECK --interval=30s --timeout=5s --retries=3 \
#   CMD ["/bookie", "healthcheck"]  # not implemented — use external probe
