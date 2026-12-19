# Quick Task: Secure cookie flag follows URL scheme

**Date:** 2026-12-19
**Status:** COMPLETE
**Type:** bugfix (TDD)

## Problem

Admin login silently fails on plain-HTTP deployments. Session and CSRF
cookies were issued with a hardcoded `Secure` flag (`src/http/admin/auth.rs`).
Browsers drop Secure cookies over http://, so the 303 redirect back to
`/admin` bounced to the login page with no error — the dashboard was
unreachable on any http:// bind (the documented default).

## Root cause

`login` and `logout` handlers hardcoded `Secure;` in both Set-Cookie headers.
Bookie ships plain-HTTP bindings by default (Tailscale/LAN VPS), making the
admin dashboard unusable out of the box.

## Fix

`cookie_secure_flag(&RuntimeConfig)` returns `"Secure; "` only when
`server.base_url` starts with `https://`, empty otherwise. Applied to both
Set-Cookie headers in `login` and `logout`. HttpOnly/SameSite/Path unchanged.

## TDD

- RED: `login_cookie_secure_flag_follows_base_url_scheme` (tests/admin_auth.rs)
  — failed on hardcoded Secure, passed after fix. Also asserts HTTPS keeps Secure.
- GREEN: full gate 443/0/0, fmt + clippy clean.
- E2E: live server on 0.0.0.0:3000 — login 303, Set-Cookie without Secure,
  `/admin` 200 with cookie jar.

## Files

- `src/http/admin/auth.rs` — helper + 2 cookie sites
- `tests/admin_auth.rs` — new test + `all_set_cookies` helper; `session_cookie`
  no longer asserts unconditional Secure (scheme-dependent now)