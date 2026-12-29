---
status: complete
---
# Summary — Assainissement du suivi GSD (docs uniquement)

**Date :** 2026-12-29
**Périmètre :** fichiers `.planning/` uniquement. Aucun code, template ou test modifié. Aucun commit, push, tag ou déploiement. Suite de tests Rust non ré-exécutée (lot docs-only).

## Fichiers créés

- `.planning/quick/261229-gsd-tracking-cleanup/PLAN.md` + présent `SUMMARY.md`
- `.planning/quick/20261219-http-secure-cookie/SUMMARY.md` (lot livré dans `d7edded`)
- `.planning/quick/261225-7k2-admin-templates-embedded-defaults/SUMMARY.md` (lot livré dans `1b41664` — preuves : `src/email/defaults/`, `render.rs:558`, `templates.rs:64`, `tests/admin_templates_defaults.rs`)
- `.planning/quick/booking-refresh-and-404-link/SUMMARY.md` (REQ-B1/B2 vérifiés dans le code de `main@cb49dbe` : `error_404.html` sans lien, `back_url` public.rs:1268, bloc OOB « REQ-B2 » dans `slots_panel.html`, test ui_contract.rs:317)
- `.planning/quick/header-language-selector/SUMMARY.md` (REQ-HL-01..04 ; intégration attestée par git : v0.2.0 + 582c8a4/1574d43)
- `.planning/v1.0-MILESTONE-REVIEW.md` (verdict : complete avec réserves ; incohérence de versionning v1.0 vs v0.2.x ouverte)

## Fichiers modifiés

- `.planning/STATE.md` — réécrit : `status: complete` (valide pour le validateur), position réelle post-v1.0, todos pendants (REQ-A1..A3, musl/docker, revue sécurité caldav-secret-protection, i18n restante, versionning), continuité de session.
- `.planning/REQUIREMENTS.md` — section « Post-v1.0 quick tasks » ajoutée, V2-06 i18n annoté (partiellement livré en v0.2.0), ligne « Last updated » au 2026-12-29.

## Vérifications effectuées

- Inspection directe du code de `main@cb49dbe` pour chaque affirmation des SUMMARY (greps cited dans chaque SUMMARY).
- Validateur GSD-Vibe (`skills/gsd-vibe/scripts/validate.cjs`) exécuté AVANT le lot : 2 erreurs, dont `invalid_state_status` (« executing ») — **corrigée** par la réécriture de STATE.md.
- `git status` / `git diff --stat` en fin de lot : seuls des fichiers `.planning/` changent (voir section Deviations).

## Deviations et avertissements assumés

- Le validateur GSD-Vibe continue de signaler des avertissements de **format** qui sont des faux positifs pour ce dépôt, documentés ici plutôt que « corrigés » (les corriger imposerait de restructurer tout l'historique `.planning`) :
  - `invalid_phase_dir` sur `999.1-kmeet-...` : le validateur n'accepte pas les phases décimales ; la numérotation 999.1 est référencée dans ROADMAP/STATE et l'historique — renommage hors périmètre.
  - `no_requirements` / `no_roadmap_phases` / `missing_context` / `missing_plan` : le validateur attend des identifiants `REQ-NNN`, des titres `## Phase NN` et des fichiers `CONTEXT.md`/`PLAN.md` non préfixés ; Bookie suit le format GSD original (IDs `AUTH-01`…, titres `### Phase N:`, artefacts préfixés `NN-...`).
- Constats corrigés par rapport à l'état des lieux initial : le lot 261225-7k2 et les correctifs REQ-B1/B2 sont bien **livrés sur main** (1b41664) — l'hypothèse initiale « travail resté local sur le poste de dev » était fausse pour ces lots ; du travail local non publié peut néanmoins exister sur le poste de dev (worktree dédié), non visible depuis un clone GitHub.

## Prochaine action

Au choix utilisateur (consigné dans STATE.md § Session Continuity) : (1) chantier REQ-A1..A3 disponibilités admin — rebaser le plan de `feature/messages-langues` sur `main` puis T1–T4 en TDD ; (2) vérifications musl/docker sur hôte équipé ; (3) clôture formelle du milestone après décision de versionning. Tout reste local tant que l'utilisateur n'a pas demandé commit/push.
