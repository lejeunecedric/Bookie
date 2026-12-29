---
status: complete
---
# Summary — Refresh résiduel au changement de jour + lien de retour 404

> SUMMARY rédigé a posteriori le 2026-12-29 (lot `261229-gsd-tracking-cleanup`). Le PLAN constatait les deux défauts « non corrigés » lors de sa revue lecture seule (worktree `Bookie-langues`) ; les correctifs sont présents sur `main@cb49dbe`, livrés via le commit `1b41664` « feat: i18n FR/EN/DE/ES, branding, username auth, date fix, secure error links and slot-panel OOB refresh ». Preuves vérifiées par inspection directe du code le 2026-12-29 ; la suite de tests n'a pas été ré-exécutée.

## REQ-B1 — Lien de retour des pages d'erreur fonctionnel : FAIT

- `templates/error_404.html` ne rend plus aucun lien (le faux `href="/"` a disparu ; aucune route `/` n'existe dans `build_router`).
- `templates/token_rejected.html:18` rend `<a href="{{ back_url }}">` ; `back_url` est construit côté serveur, p. ex. `src/http/public.rs:1268` → `/h/{host_slug}/{event_slug}`.

## REQ-B2 — Le fragment /slots rafraîchit l'état sélectionné et le formulaire : FAIT

- `templates/slots_panel.html` se termine par un bloc explicitement commenté « OOB exchange (REQ-B2) » : en rendu fragment (`is_fragment`), il réémet `<nav id="day-strip" ... hx-swap-oob="true">` (byte-identique à la bande de `slot.html`, avec la nouvelle puce `is-selected`) et un `<div id="booking-panel" ... hx-swap-oob="true"></div>` vide qui efface tout formulaire de réservation ouvert.
- Test présent : `slots_fragment_oob_updates_day_strip_and_clears_booking_panel` dans `tests/ui_contract.rs:317` (assertion de la nav OOB `day-strip` et du panel OOB vidés).
- Le handler `slots_fragment` (`src/http/public.rs:593`) rend `SlotsPanelView` avec `days` et `is_fragment: true` ; un échange OOB existe aussi sur le chemin 409 (`src/http/public.rs:1014`).

## Fichiers

- `templates/error_404.html`, `templates/token_rejected.html`, `templates/slots_panel.html`
- `src/http/public.rs` (back_url, fragment, OOB 409)
- `tests/ui_contract.rs` (test OOB)

## Prochaine action

Aucune. Lot clos. Note de suivi : le PLAN initial décrivait les défauts comme « non corrigés » — c'était l'état du worktree à l'instant de la revue ; `main` les a corrigés depuis. Se référer à ce SUMMARY pour l'état actuel.
