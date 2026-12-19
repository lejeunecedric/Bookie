# Bookie — Deployment & Operations Guide

This guide covers installing, running, backing up, and monitoring Bookie.
For a local trial, start with the [README quick start](../README.md#quick-start).

The [v0.1.0 release](https://github.com/lejeunecedric/Bookie/releases/tag/v0.1.0)
ships a dynamically linked Linux x86-64 binary. For the current dashboard,
build from `main` with `cargo build --locked --release`, or use the static
build recipe below. The release binary is not a musl build.

---

## ⚠️ Critical Warning: DB on Local Disk — WAL Breaks on NFS

> **DB on local disk — WAL breaks on NFS.**
>
> Bookie uses SQLite in **WAL (Write-Ahead Log) mode**. WAL requires
> shared-memory (`-shm`) and file-locking semantics that **do not work
> correctly on NFS mounts**. Running `bookie.db` on an NFS volume risks
> database corruption, silent data loss, and double-bookings.
>
> **Always place `bookie.db` on local disk** (ext4, XFS, btrfs — any
> POSIX-local filesystem). For containers, use a **local Docker volume**
> (not an NFS-backed mount). For Kubernetes, use `local-path` or
> hostPath storage, never NFS.

---

## 1. Building the Static Binary (DEPLOY-01)

### Prerequisites

- Rust 1.94+ (edition 2024) via [rustup](https://rustup.rs)
- `musl-tools` (provides `musl-gcc`) for the bundled SQLite C compilation:
  - Debian/Ubuntu: `apt install musl-tools`
  - Fedora: `dnf install musl-gcc`
  - Alpine: `apk add musl-dev`
- For aarch64 cross-builds on x86_64: `gcc-aarch64-linux-musl` (Debian/Ubuntu)
  or use `cargo zigbuild` as an alternative

### Build

```bash
# Both targets (x86_64 + aarch64)
./scripts/build-static.sh

# Single target
./scripts/build-static.sh x86_64
./scripts/build-static.sh aarch64
```

### Verify static linking

```bash
file target/x86_64-unknown-linux-musl/release/bookie
# Expected: "ELF 64-bit LSB executable, ... statically linked, ..."

ldd target/x86_64-unknown-linux-musl/release/bookie
# Expected: "not a dynamic executable"
```

### Phase 7 verification status

| Target | Target installed | Build attempted | Result |
|--------|-----------------|-----------------|--------|
| `x86_64-unknown-linux-musl` | ✅ `rustup target add` succeeded | ✅ Yes | ❌ Failed: `failed to find tool "x86_64-linux-musl-gcc"` — `musl-tools` not installed and no root access to install it in the Phase 7 environment |
| `aarch64-unknown-linux-musl` | ✅ `rustup target add` succeeded | ✅ Yes | ❌ Failed: `failed to find tool "aarch64-linux-musl-gcc"` (ring crate) — same missing cross-compiler |

**The musl build was NOT verified in the Phase 7 environment.** The build
script is provided; run it on a host with the required musl toolchain
installed to produce the static binaries.

### TLS trusted roots (webpki-roots wiring — D-67)

The static binary wires `webpki-roots` (compiled-in Mozilla root program)
into reqwest via `use_preconfigured_tls`, bypassing
`rustls-platform-verifier` (which requires a system trust store). This
allows HTTPS CalDAV with publicly trusted certificates without requiring a
system trust store. CalDAV connections using a private CA or self-signed
certificate are not trusted by this client; adding a CA to the operating
system alone does not change the embedded trust store.

---

## 2. Configuration

Bookie reads TOML config + environment overrides (`BOOKIE__SECTION__KEY`,
double underscore; env wins over file).

```bash
# Minimal config
cp config.example.toml /etc/bookie/config.toml
# Edit: host slug, timezone, event types, admin password hash

# Generate admin password hash
bookie hash-password
```

Paste the hash into `[admin]` → `password_hash`, then sign in at
`/admin/login` with the original password.

For an internet-facing instance, terminate HTTPS at a reverse proxy and set
`[server] base_url` to the browser-facing `https://` URL, even if the proxy
connects to Bookie over HTTP. Bookie uses that scheme to set the `Secure`
flag on admin cookies. Use plain HTTP only for local testing.

Key sections: `[server]` (bind_addr, base_url, db_path), `[host]` (slug, timezone),
`[[event_types]]`, `[[availability.weekly]]`, `[admin]` (password_hash),
`[[caldav]]` (calendar connections), `[smtp]` (email), `[cron]` (secret).

See [`config.example.toml`](../config.example.toml) for the fully
commented reference.

---

## 3. systemd Installation (DEPLOY-04)

```bash
# 1. Install the binary
sudo install -m 0755 target/x86_64-unknown-linux-musl/release/bookie /usr/local/bin/bookie

# 2. Create the service user and directories
sudo useradd --system --home /var/lib/bookie --shell /usr/sbin/nologin bookie
sudo mkdir -p /var/lib/bookie /etc/bookie
sudo chown bookie:bookie /var/lib/bookie
sudo chmod 700 /var/lib/bookie

# 3. Install config
sudo install -m 0640 -o root -g bookie config.toml /etc/bookie/config.toml

# 4. Install the systemd unit
sudo install -m 0644 deploy/bookie.service /etc/systemd/system/bookie.service
sudo systemctl daemon-reload
sudo systemctl enable --now bookie

# 5. Verify
systemctl status bookie
curl http://127.0.0.1:3000/healthz
```

The unit runs as `User=bookie` with `ProtectSystem=strict` and
`ReadWritePaths=/var/lib/bookie` — the DB directory is the only writable
path. Secrets can live in `/etc/bookie/bookie.env` (root:bookie 0640)
using the `BOOKIE__*` env pattern.

---

## 4. Docker (DEPLOY-02)

### Build

```bash
docker build -t bookie:latest .
```

### Run

```bash
docker volume create bookie-data

docker run -d \
  --name bookie \
  -p 127.0.0.1:3000:3000 \
  -v bookie-data:/data \
  -e BOOKIE__SERVER__BIND_ADDR=0.0.0.0:3000 \
  -e BOOKIE__SERVER__DB_PATH=/data/bookie.db \
  -e BOOKIE__SERVER__BASE_URL=http://localhost:3000 \
  -e BOOKIE__HOST__SLUG=your-name \
  -e BOOKIE__HOST__TIMEZONE=Europe/Paris \
  -e BOOKIE__ADMIN__PASSWORD_HASH='$argon2id$...' \
  bookie:latest
```

### Phase 7 verification status

**Docker was NOT available in the Phase 7 build environment**
(`command -v docker` → absent). The `Dockerfile` is statically reviewed
(multi-stage, `FROM scratch`, non-root UID 65534, bundled tzdata, volume
`/data`, `EXPOSE 3000`) but **`docker build` and `docker run` were NOT
executed**. Run the commands above on a docker-enabled host to verify.

### Docker notes

- The image is `FROM scratch` — no shell, no package manager. Use
  `docker exec` only for the bookie binary itself.
- The healthcheck is commented out in the Dockerfile (no shell in scratch
  for the probe). Use an external probe: `curl -f http://host:3000/healthz`.
- **Volume warning:** the `/data` volume MUST be local disk. Do not use
  NFS-backed storage (see the WAL/NFS warning at the top).

---

## 5. Backup & Restore

### Online backup (service running)

Use SQLite's backup API — safe while Bookie is running:

```bash
sqlite3 /var/lib/bookie/bookie.db ".backup '/backup/bookie-$(date +%Y%m%d-%H%M%S).db'"
```

Or via VACUUM INTO (produces a compacted, consistent copy):

```bash
sqlite3 /var/lib/bookie/bookie.db "VACUUM INTO '/backup/bookie-$(date +%Y%m%d).db';"
```

### Offline backup (service stopped)

```bash
sudo systemctl stop bookie
sudo cp /var/lib/bookie/bookie.db /backup/bookie-$(date +%Y%m%d).db
# Also copy the WAL and SHM files if present:
sudo cp /var/lib/bookie/bookie.db-{wal,shm} /backup/ 2>/dev/null || true
sudo systemctl start bookie
```

### Restore

```bash
sudo systemctl stop bookie
sudo cp /backup/bookie-YYYYMMDD.db /var/lib/bookie/bookie.db
sudo chown bookie:bookie /var/lib/bookie/bookie.db
sudo chmod 600 /var/lib/bookie/bookie.db
sudo systemctl start bookie
```

### Backup schedule (cron example)

```cron
# Daily online backup at 03:00, keep 30 days
0 3 * * * sqlite3 /var/lib/bookie/bookie.db ".backup '/backup/bookie-\$(date +\%Y\%m\%d).db'" && find /backup -name 'bookie-*.db' -mtime +30 -delete
```

---

## 6. Health Monitoring — /healthz (DEPLOY-03)

`GET /healthz` is **unauthenticated** and **not rate-limited** —
infrastructure probes carry no credentials and must never be throttled.

### JSON payload

```json
{
  "status": "ok | degraded | failing",
  "checks": {
    "process": "up",
    "db": "writable | unreachable",
    "calendar": "reachable | degraded | unreachable | not_configured"
  }
}
```

### Status codes

| Code | Meaning |
|------|---------|
| `200` | DB writable AND calendar reachable/degraded/not_configured |
| `503` | DB unreachable OR configured calendar unreachable |

### Check semantics

- **process**: always `"up"` when the endpoint responds.
- **db**: probed read-only via `BEGIN IMMEDIATE` / `ROLLBACK` — acquires
  and releases a write lock without mutating any row. Catches read-only
  filesystems, permission errors, and closed pools.
- **calendar**: calls the CalDAV provider over a 1-hour window with a 5 s
  timeout. `not_configured` when no `[[caldav]]` is set (acceptable).
  `degraded` when some calendars fail but cache keeps the page honest.

### Example probes

```bash
# Liveness (process up)
curl -sf http://127.0.0.1:3000/healthz > /dev/null

# Readiness (all checks pass)
curl -sf http://127.0.0.1:3000/healthz | jq -e '.status == "ok"'

# systemd watchdog / monitoring
*/1 * * * * curl -sf http://127.0.0.1:3000/healthz || echo "bookie unhealthy" | logger -t bookie-monitor
```

---

## 7. Verification Checklist

After installation, verify:

- [ ] `curl http://127.0.0.1:3000/healthz` returns 200 with `"status":"ok"`
- [ ] `curl http://127.0.0.1:3000/h/<host-slug>/<event-slug>` renders the booking page
- [ ] `/admin/login` opens the dashboard after sign-in at the actual public URL
- [ ] `bookie caldav-test --config /etc/bookie/config.toml` passes all discovery steps
- [ ] A test booking flows end-to-end (confirmation email + calendar write-back)
- [ ] `sqlite3 /var/lib/bookie/bookie.db ".backup '/tmp/test-backup.db'"` succeeds
- [ ] `systemctl status bookie` shows active (running)
- [ ] Static binary: `file $(which bookie)` says "statically linked" (musl builds)
- [ ] Docker: `docker run ... bookie:latest` serves requests (on docker-enabled host)
