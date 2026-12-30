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
# Edit: host slug, timezone, event types, admin username + password hash

# Generate admin password hash
bookie hash-password
```

Set both `[admin]` values (the environment alternative is
`BOOKIE__ADMIN__USERNAME`):

```toml
[admin]
username = "<ADMIN_USERNAME>"
password_hash = "<ARGON2ID_HASH>"
```

```bash
export BOOKIE__ADMIN__USERNAME='<ADMIN_USERNAME>'
```

The username is **required to enable admin login**; an absent/blank username
disables login fail-closed. Sign in at `/admin/login` with both the configured
username and the original password.

For an internet-facing instance, terminate HTTPS at a reverse proxy and set
`[server] base_url` to the browser-facing `https://` URL, even if the proxy
connects to Bookie over HTTP. Bookie uses that scheme to set the `Secure`
flag on admin cookies. Use plain HTTP only for local testing.

Key sections: `[server]` (bind_addr, base_url, db_path), `[host]` (slug, timezone),
`[[event_types]]`, `[[availability.weekly]]`, `[admin]` (username, password_hash),
`[[caldav]]` (calendar connections), `[cron]` (secret). `[smtp]` is only a
tolerant, one-time legacy import source, never a runtime fallback; see §8.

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

# 3. Install config after setting [admin] username + password_hash.
#    Env alternative in /etc/bookie/bookie.env:
#    BOOKIE__ADMIN__USERNAME=<ADMIN_USERNAME>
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
path. For sections that retain env configuration, secrets can live in
`/etc/bookie/bookie.env` (root:bookie 0640) using the `BOOKIE__*` env pattern.
SMTP is the Phase 8 exception: its runtime account is dashboard-owned after
the legacy import described in §8. Before enabling the service, confirm the
required admin username is set in TOML or as `BOOKIE__ADMIN__USERNAME`; login
requires that username and the password. The `0640` mode above is for
config/env files only, never for the SMTP key (see §8.2).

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
  -e BOOKIE__ADMIN__USERNAME='<ADMIN_USERNAME>' \
  -e BOOKIE__ADMIN__PASSWORD_HASH='$argon2id$...' \
  bookie:latest
```

Sign in at `/admin/login` with `<ADMIN_USERNAME>` and the original password;
both are required. An absent/blank username disables admin login.

### Phase 7 verification status

**Docker was NOT available in the Phase 7 build environment**
(`command -v docker` → absent). The `Dockerfile` is statically reviewed
(multi-stage, `FROM scratch`, non-root UID 65534, bundled tzdata, volume
`/data`, `EXPOSE 3000`) but **`docker build` and `docker run` were NOT
executed**. Run the commands above on a docker-enabled host to verify.

### Docker notes

- The image is `FROM scratch` — no shell, no package manager. Use
  `docker exec` only for the bookie binary itself. For a direct SMTP key file,
  provision `/etc/bookie/bookie-smtp-key` on the host/volume as
  `65534:65534` with mode `0600`, readable only by that runtime UID/GID; do not
  use the systemd-credential ownership instructions inside scratch.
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
  with the configured admin username + password
- [ ] `bookie caldav-test --config /etc/bookie/config.toml` passes all discovery steps
- [ ] A test booking flows end-to-end (confirmation email + calendar write-back)
- [ ] `sqlite3 /var/lib/bookie/bookie.db ".backup '/tmp/test-backup.db'"` succeeds
- [ ] `systemctl status bookie` shows active (running)
- [ ] Static binary: `file $(which bookie)` says "statically linked" (musl builds)
- [ ] Docker: `docker run ... bookie:latest` serves requests (on docker-enabled host)

---

## 8. SMTP Operation and Migration (Phase 8)

### 8.1 Runtime ownership and the one-time legacy import

The runtime SMTP account is the SQLite singleton `smtp_settings` (`id = 1`),
owned through the admin dashboard. `[smtp]` in TOML/env is **only a tolerant
legacy import source**. It is not read as a runtime fallback after boot and
must never overwrite an admin-owned row.

`serve` and the acceptance tests share `boot_open`: marker preflight, legacy
import, manager installation and the outbox guard happen before any scheduler
or cron pass. The anti-reimport marker is `app_meta:smtp_legacy_imported`.
Legacy import history (`smtp_import_status`) and current runtime health
(`smtp_runtime_status`) are separate, sanitized status values.

| Legacy/boot state | Required behavior |
|---|---|
| Marker already present | Ignore legacy values without parsing them, even when malformed. Never reimport after `clear-auth`, `clear` or a restart. |
| Admin row present but marker absent | Preserve the row, mark it `existing`, and do not parse legacy values or load a legacy key. |
| No marker/row; absent, empty table, or a table whose values are all null/blank strings | Marked no-op with import status `empty`; create no settings row and send nothing. |
| Valid, nonempty legacy settings | Import once in `BEGIN IMMEDIATE`, encrypt a password when present, set `delivery_verified=false`, and write settings + marker + `imported_unverified` status. Send no test or reservation email during import. |
| Partial, invalid or malformed nonempty settings | Record only sanitized `invalid` or `key_error` status, write no plaintext and no success marker, keep boot/calendar running, leave email pending, and retry on a later boot. |
| Concurrent admin activation/import | Recheck marker and row under the DB write lock; never overwrite the admin row. |

The tolerant loader accepts only `host`, `port`, `username`, `password`,
`from` and `allow_private`. An omitted/null port defaults to `587`; an
omitted/null `allow_private` defaults to `false`. Other present ports must be
in `1..=65535`. A nonempty configuration requires host and FROM. FROM is one
canonical `Mailbox.email` addr-spec: display names, angle-addr and comments
are rejected. Username and password must be supplied together. Unknown keys,
wrong value types and invalid values are retryable import errors, not runtime
configuration.

The all-null/blank-string table case above is marked `empty` before field
parsing. Once a configuration is partial and nonempty, blank `username` or
`password` values count as absent; blank host/FROM values are missing required
values; and blank `port` or `allow_private` values are invalid. In particular,
a blank string is not the omitted/null port or `allow_private` default case.

The raw `config::Value` loader prevents a malformed SMTP value such as a
non-numeric port from failing deserialization before import. This tolerance
does **not** extend to syntactically invalid TOML or invalid core configuration,
which can still abort boot.

**Import is not delivery verification.** Until an administrator successfully
uses **Tester et enregistrer**, imported settings remain
`delivery_verified=false`: reservation emails stay `pending`, without attempts
or retry-time changes, while calendar work continues. The imported snapshot
can supply the canonical FROM/ORGANIZER value, but its email transport is
guarded off. A later `delivery_verified=true` is only a point-in-time proof;
subsequent DNS, credential or server failures follow normal outbox
retry/dead-letter handling.

### 8.2 Dedicated SMTP key provisioning and recovery

SMTP password ciphertext uses a key dedicated to SMTP, XChaCha20-Poly1305 and
AAD `bookie-smtp-password-v1`. Do not reuse or change the CalDAV key, format or
AAD. The key is external to SQLite and configuration.

Provision the source at exactly `/etc/bookie/bookie-smtp-key`, containing
either **32 raw bytes** or **64 hexadecimal characters** (surrounding
whitespace is tolerated). This creates a new key without putting key material
in this document or a ticket:

```bash
sudo sh -c 'umask 077; openssl rand -hex 32 > /etc/bookie/bookie-smtp-key'
sudo chmod 0600 /etc/bookie/bookie-smtp-key
```

Then choose **one** provisioning source and apply its ownership rules.

**Systemd credential — `root:root`, mode `0600`:**

```bash
sudo chown root:root /etc/bookie/bookie-smtp-key
sudo chmod 0600 /etc/bookie/bookie-smtp-key
```

```ini
# Uncomment only after the root-only source exists; a missing source can
# prevent service startup. systemd reads it before dropping privileges:
# LoadCredential=bookie-smtp-key:/etc/bookie/bookie-smtp-key
```

**Direct file — owned by the runtime identity, mode `0600`:** for the supplied
systemd unit, use `bookie:bookie`:

```bash
sudo chown bookie:bookie /etc/bookie/bookie-smtp-key
sudo chmod 0600 /etc/bookie/bookie-smtp-key
```

```ini
Environment=BOOKIE_SMTP_KEY_FILE=/etc/bookie/bookie-smtp-key
```

For the scratch image, use `65534:65534` instead of `bookie:bookie`, still with
mode `0600`. In either direct-file case, only the runtime identity may read the
key; do not use root ownership, group/other read bits or a broader mode.

`0600` is an operating requirement; the loader validates readability and key
format, but does not check or repair file permissions. Never copy the generated
key into documentation, screenshots, command output, logs or a DB backup.

Priority is nonblank `BOOKIE_SMTP_KEY_FILE` first, then the credential exposed
by systemd as `$CREDENTIALS_DIRECTORY/bookie-smtp-key`, then “not provisioned”.
The operator source in both procedures above is the single standardized
`/etc/bookie/bookie-smtp-key`; the credentials-directory name is only systemd's
runtime exposure. A blank file variable falls through to the credential. A
present, nonblank file source that is unreadable or malformed is an error; it
does not silently fall back to the other source.

A valid key is required to create/replace a ciphertext and to decrypt an
existing password. No-auth writes, `clear-auth` and `clear` do not require a
key. If a boot/load attempts to read an existing ciphertext with a missing or
wrong key, the admin records/shows only a sanitized key error (GET itself does
not decrypt); boot and calendar continue and email remains pending.
Recovery options are:

1. restore the former correct key and run `systemctl restart bookie`, or
2. keep the new key and submit a **nonblank** replacement password through a
   successful `test-save` (this path does not decrypt the old secret), or
3. use `clear-auth` or `clear`, which remain available without the old key.

A blank admin password with a nonblank username tries to preserve/decrypt the
existing secret and therefore cannot recover from a wrong key. Rotation does
not automatically re-encrypt old blobs. Already-built in-memory snapshots
retain their decrypted credentials until replacement or restart.

### 8.3 Dashboard verification, test-save and password handling

`GET /admin/smtp` exposes host, port, canonical FROM, username, `has_password`,
`allow_private`, verification state and allowlisted import/runtime statuses.
It never renders the password or ciphertext. The password is write-only and
must not appear in HTML, URLs, logs or shared verification evidence.

- An **empty** password field with a **nonblank, trimmed username** preserves
  the existing secret by decrypting it server-side. If no old secret exists,
  that username + blank-password combination is rejected.
- An empty password with a **blank username** is refused when an old secret
  exists, because username + password would be incomplete. Use the explicit
  `clear-auth` operation to remove both; blank/blank with no old secret remains
  a no-auth candidate.
- A **nonblank** password replaces the secret and requires a nonblank username;
  its exact nonblank bytes, including spaces, are preserved.
- `clear-auth`, not a blank form field, is the explicit operation that removes
  username + password.
- All four admin routes require authentication; the three POST mutations
  require constant-time CSRF validation. `test-save`, `clear-auth` and `clear`
  share the same admin mutex (the GET path takes it too).
- The dedicated test limiter allows **5 tests per 60-second window per hashed
  client IP**, after authentication/CSRF. Excess tests receive `429` and
  `Retry-After` before key, DB or network work.

For `POST /admin/smtp/test-save`, Bookie prepares/encrypts the candidate before
network I/O, then sends one real message **from and to the same canonical
FROM**. This admin test is the only direct synchronous runtime send outside
the durable outbox; reservation emails are never sent inline and still use
scheduler/cron outbox passes.

On test failure, the previous account and active snapshot remain unchanged and
the error is sanitized. On success, Bookie writes settings + marker + runtime
status with `delivery_verified=true` in one `BEGIN IMMEDIATE` transaction, then
performs an infallible RAM swap of the **same settings and exact transport
snapshot that passed the test**. A DB failure after a successful test leaves
the old snapshot active, although the test message may already have been
accepted by the server.

### 8.4 STARTTLS, global deadline, pinning and ambiguous outcomes

Production SMTP requires **STARTTLS with rustls**, with port **587 by default**.
Implicit TLS on port 465 and plaintext SMTP are not supported. The transport
sets `.port(...)`, `.timeout(...)` and `.tls(Tls::Required(...))` explicitly.
Production uses `TlsParameters::new(original_host)` and public roots; private
CA/self-signed relays are not trusted without a separately approved trust
configuration. `add_root_certificate` is a test-only trust extension.

One outer **30-second global deadline** covers cache wait, DNS, connect,
STARTTLS, authentication, DATA and the final response; it is not merely a
per-command timeout. Blocking `ToSocketAddrs` resolution runs in
`spawn_blocking` inside that deadline. If the deadline expires while DNS is
blocked, the detached resolver may finish later and consume resources, but it
can perform no subsequent pin, connect or send. An expiration after sending
has started is an ambiguous outcome, not proof of non-delivery.

Every resolved address is normalized and validated before one normalized,
validated IP is pinned. The connection targets that IP without a second
resolution, while TLS SNI/certificate verification retains the **original
host**. There is no cross-IP retry. Only failures proven to occur before
message submission invalidate a cached pin; unknown/post-send-start outcomes
retain the same IP.

Public errors are static sanitized classes. Alongside that class, Bookie
retains internally only a phase, `outcome_unknown` and an optional numeric
SMTP code, never the raw server response. The high-level lettre builder does
not expose MAIL/RCPT/DATA callbacks: an uncertain phase is conservatively
`Unknown`, and an uncertain outcome is flagged `outcome_unknown=true`
(including the outer timeout); Bookie does not invent a DATA phase. In
particular, a server may accept a message before a timeout or connection
loss. Avoiding cross-IP retry does not prove non-delivery: a later outbox
retry can therefore **duplicate** that message.

### 8.5 Exact SMTP network policy

`allow_private=false` is the default: **default-deny for private/LAN and
special destinations**. Setting it to `true` adds **only** the following
ranges; it does not relax any always-blocked range or the IPv6
global-unicast restriction.

Additional ranges allowed only when `allow_private=true`:

| Family | Exact ranges |
|---|---|
| IPv4 | `10.0.0.0/8`, `127.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10` |
| IPv6 | `::1/128`, `fc00::/7` |

The following ranges are **always blocked**, including with
`allow_private=true`:

| Family | Exact ranges |
|---|---|
| IPv4 | `0.0.0.0/8`, `169.254.0.0/16`, `100.100.100.200/32`, `192.0.0.0/24`, `192.0.2.0/24`, `192.88.99.0/24`, `192.31.196.0/24`, `192.52.193.0/24`, `192.175.48.0/24`, `198.18.0.0/15`, `198.51.100.0/24`, `203.0.113.0/24`, `224.0.0.0/4`, `240.0.0.0/4`, `255.255.255.255/32` |
| IPv6 | `::/128`, `fd00:ec2::254/128`, `100::/64`, `2001::/23`, `2001:db8::/32`, `2002::/16`, `3fff::/20`, `fe80::/10`, `fec0::/10`, `ff00::/8` |

Deprecated IPv4-compatible IPv6 addresses in `::/96` are rejected by the final
IPv6 compatibility check, after the explicit `::/128` and `::1/128` cases above.
IPv4-mapped IPv6 (`::ffff:a.b.c.d`) is first normalized to IPv4 and then
classified as IPv4; it is not a way to bypass the tables. Apart from the
explicit exceptions, IPv6 is allowed only in `2000::/3`; every other IPv6
address is blocked. Ordinary IPv4 outside the LAN and always-blocked tables is
allowed.

**Every address in a DNS answer must be valid.** An empty answer or any single
offender rejects the whole answer; Bookie never falls back to a
“safer-looking” IP. Always-blocked classification runs **before** LAN opt-in:
`100.100.100.200/32` remains denied despite being inside `100.64.0.0/10`, and
`fd00:ec2::254/128` remains denied despite being inside `fc00::/7`. This is why
cloud metadata is denied before LAN allowance. `169.254.0.0/16` is likewise
always denied. Never use a real metadata service as a staging test target.

### 8.6 Outbox quotas and calendar behavior

Each scheduler/cron pass freezes one settings + transport snapshot and selects
rows **before any claim**. A pass is capped at **50 rows**. When email delivery
is enabled, the production limit reserves **25 calendar / 25 email** slots;
unused quota is dynamically filled from the other category before final
oldest-due ordering, so one backlog cannot starve the other. Below 50, the
extra slot alternates between calendar (even pass turn) and email (odd pass
turn).

If SMTP is absent, `delivery_verified=false`, or its password is
undecryptable, the guard selects **calendar rows only before claim**. Email
rows are not selected or claimed: they remain `pending`, with attempts and
retry timestamps unchanged, rather than being dead-lettered because legacy
SMTP is unreachable. Claim-before-send semantics still apply to every selected
row.

Calendar write-back continues while email is guarded off. With no configured
snapshot/FROM, VEVENT creation omits `ORGANIZER` and emits a warning; that
absence alone does not dead-letter the row. `clear-auth` retains FROM for this
path, whereas `clear` returns to the unconfigured/FROM-absent behavior.

### 8.7 Explicit clears, crash window and restart recovery

Both clear operations require authentication, CSRF and `confirm=yes`, share
the admin mutex, send no email, require no old key, and preserve the outbox.
Each writes its DB changes and anti-reimport marker/status in
`BEGIN IMMEDIATE`, then activates its already-prepared snapshot with an
infallible swap.

| Operation | DB and immediate runtime result |
|---|---|
| `clear-auth` | Set username and password ciphertext to NULL and `delivery_verified=0`; preserve host, port, FROM and `allow_private`. Activate a no-auth, **unverified** snapshot, so email waits for a new successful test. If no row exists, runtime remains unconfigured. |
| `clear` | Delete the singleton row and activate `unconfigured`. Host/port/FROM/auth are gone and email remains guarded off. |

Both preserve/pose `smtp_legacy_imported`; import history and outbox rows are
not deleted. At restart, Bookie loads DB state and the marker prevents legacy
reimport, including when malformed legacy values are still present.

There is deliberately **no distributed DB + RAM transaction**. A crash after
DB commit but before the RAM swap can leave the process on the old snapshot
until restart; `systemctl restart bookie` (or an ordinary process/container
restart) loads the committed DB state. Also, a drain that already cloned a
snapshot can finish on the old account after `test-save`, `clear-auth` or
`clear`. The admin mutex serializes admin mutations, not an already-running
drain. There is no application reload operation: use restart and inspect
in-flight outbox rows as part of cut-over recovery; do not claim instantaneous
global cut-over. A restart proves committed-state recovery, not a real panic in
the post-commit/pre-swap window; without an approved fault-injection hook, that
panic scenario remains unrun.

### 8.8 Plaintext scope and the env-gated live test

New SMTP password writes are encrypted, and admin projections do not select
password bytes. This does **not** retroactively sanitize legacy TOML/env
plaintext, old SQLite pages/WAL, backups or old checkpoints. Those artifacts
are outside the new DB/WAL ciphertext guarantee. After a successful admin
verification, remove legacy plaintext according to the host’s secure-deletion
policy, protect/delete old backups and checkpoints accordingly, and rotate any
secret that may have been exposed. Restoring an old checkpoint can reintroduce
old plaintext and old marker state.

The automated live SMTP test is not runtime configuration and is not an
additional production send path. Run it only on approved staging, after a
separate deployment approval, with SMTP server and credentials supplied by the
user at verification time. Its complete interface is:

- `BOOKIE_LIVE_SMTP=1` (required gate);
- `BOOKIE_LIVE_SMTP_HOST`;
- `BOOKIE_LIVE_SMTP_PORT` (default `587` **only when absent**);
- `BOOKIE_LIVE_SMTP_FROM` (also the self-addressed recipient);
- `BOOKIE_LIVE_SMTP_USERNAME`;
- `BOOKIE_LIVE_SMTP_PASSWORD`.

The gate and evidence contract is explicit:

| Situation | Required result and verification record |
|---|---|
| `BOOKIE_LIVE_SMTP` is absent | Honest skip with no live send. Record a voluntary `NOT RUN`, not a live PASS. No real server or credentials are needed. |
| Gate is `1`, but HOST, FROM, USERNAME or PASSWORD is absent, empty or blank | Sanitized test failure. Record `FAIL`, never PASS and not a voluntary `NOT RUN`. |
| Gate is `1` and PORT is present but empty, invalid, outside `1..=65535`, or `0` | Sanitized test failure; record `FAIL`. Only an absent PORT selects the default `587`. |
| Gate and all values are complete and valid | Attempt one real self-addressed send and record the observed result. |

Failure output may name the affected variable but must never display its
submitted value, including an invalid port or any credential.

Use placeholders in every copied artifact/command; replace them only in the
secure verification shell and never save the rendered SMTP values or output:

```bash
export BOOKIE_LIVE_SMTP=1
export BOOKIE_LIVE_SMTP_HOST='<SMTP_HOST_FOURNI_A_LA_VERIFICATION>'
# Optional; leave absent to use the default 587. A present invalid/0 value fails:
# export BOOKIE_LIVE_SMTP_PORT='<PORT_FOURNI_A_LA_VERIFICATION>'
export BOOKIE_LIVE_SMTP_FROM='<FROM_CANONIQUE_FOURNI_A_LA_VERIFICATION>'
export BOOKIE_LIVE_SMTP_USERNAME='<USERNAME_FOURNI_A_LA_VERIFICATION>'
export BOOKIE_LIVE_SMTP_PASSWORD='<PASSWORD_FOURNI_A_LA_VERIFICATION>'
cargo test --test smtp_live -- --nocapture
```

Unset all six variables afterwards. The artifact restriction concerns the
**SMTP server host/identifiers and credentials**. The intentionally documented
staging URL `https://staging.cedric-lejeune.fr` may appear in verification
evidence; do not confuse it with the SMTP server that must remain undisclosed.
