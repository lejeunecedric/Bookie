---
status: complete
---
# Summary — Secure cookie flag follows URL scheme

> SUMMARY rédigé a posteriori le 2026-12-29 (lot `261229-gsd-tracking-cleanup`) à partir du PLAN.md existant, de `STATE.md` et de l'historique git. La suite de tests n'a pas été ré-exécutée lors de cette rédaction.

- Correctif livré sur `main` dans le commit `d7edded` « fix(auth): Secure cookie flag follows base_url scheme » (avant le tag v0.1.0).
- Le helper `cookie_secure_flag(&RuntimeConfig)` n'émet `Secure; ` que si `server.base_url` commence par `https://` ; appliqué aux deux Set-Cookie (login/logout) dans `src/http/admin/auth.rs`. HttpOnly/SameSite/Path inchangés.
- Preuves consignées dans le PLAN (session du 2026-12-19, poste de dev) : test TDD `login_cookie_secure_flag_follows_base_url_scheme` (RED sur le `Secure` codé en dur, GREEN après correctif), gate complet 443/0/0, fmt + clippy clean, E2E live sur 0.0.0.0:3000 (login 303 sans Secure over http, `/admin` 200 avec cookie jar).
- `STATE.md` (version 2026-12-19) confirmait ce lot comme dernière activité avec gate 443/0/0.

## Fichiers

- `src/http/admin/auth.rs` — helper + 2 sites Set-Cookie
- `tests/admin_auth.rs` — nouveau test + helper `all_set_cookies`

## Prochaine action

Aucune. Lot clos.
