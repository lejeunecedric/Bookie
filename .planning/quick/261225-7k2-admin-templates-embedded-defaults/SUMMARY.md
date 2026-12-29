---
status: complete
---
# Summary — Modèles de messages par défaut visibles et réutilisables dans /admin/templates

> SUMMARY rédigé a posteriori le 2026-12-29 (lot `261229-gsd-tracking-cleanup`). Le PLAN imposait « compilation interdite localement, pas de commit, pas de push » sur le worktree du poste de dev ; le lot a finalement été intégré à `main` via le commit `1b41664`. Preuves ci-dessous vérifiées par inspection directe du code de `main@cb49dbe` le 2026-12-29 ; la suite de tests n'a pas été ré-exécutée.

- Défauts embarqués miroirs présents : `src/email/defaults/{confirmation,reminder,cancellation,reschedule}.html` (les deux reminders partagent `reminder.html`).
- `default_override_body(kind)` présent dans `src/email/render.rs:558` — exprime chaque défaut dans le vocabulaire de placeholders de l'override (`{{token}}` uniquement), donc passe `validate_override`.
- Route `GET /admin/templates/{kind}/use-default` présente dans `src/http/admin/templates.rs:64` (derrière la même couche `authenticate`) : pré-remplit le textarea sans écrire en base ; seule la sauvegarde POST existante (CSRF) écrit.
- Page admin : bloc `<details>` « Embedded default template » + lien de réutilisation dans `templates/admin/templates.html`.
- Tests d'intégration présents : `tests/admin_templates_defaults.rs` (commité dans `1b41664`).
- Priorité/fallback de rendu inchangés : `render_email`, `resolve_html`, `build_context` non modifiés par ce lot.

## Fichiers

- Nouveaux : `src/email/defaults/*.html`, `tests/admin_templates_defaults.rs`
- Modifiés : `src/email/render.rs`, `src/http/admin/templates.rs`, `templates/admin/templates.html`

## Prochaine action

Aucune. Lot clos. Limite connue (héritée du PLAN) : les corps miroirs sont des simplifications fidèles documentées — pas de conditionnels dans le vocabulaire d'override ; la ligne `old_when` du reschedule est omise car `build_context` la laisse à `None`.
