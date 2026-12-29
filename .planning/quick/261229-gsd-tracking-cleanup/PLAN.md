# Quick Task: Assainissement du suivi GSD (docs uniquement)

**Date :** 2026-12-29
**Statut :** COMPLETE
**Type :** docs `.planning` uniquement — aucun code, aucun commit, aucun push, aucun déploiement.

## Contexte (constaté sur clone frais de GitHub, main @ cb49dbe)

- `STATE.md` est arrêté au 2026-12-19 alors que `main` a avancé : tags v0.2.0 + v0.2.1, lots i18n/branding, fixes `calendar.ics`, footer, note e-mail (7 commits postérieurs).
- `STATE.md` porte `status: executing`, invalide pour le validateur GSD-Vibe (erreur `invalid_state_status`).
- 4 lots quick livrés sur `main` sans `SUMMARY.md` : `20261219-http-secure-cookie`, `261225-7k2-admin-templates-embedded-defaults`, `booking-refresh-and-404-link`, `header-language-selector`.
- `REQUIREMENTS.md` n'a aucune trace des exigences/lots post-v1.0 (REQ-HL-01..04, REQ-B1/B2, REQ-A1..A3) ; V2-06 « i18n » est listé deferred alors que l'i18n UI a livré en v0.2.0.
- La revue du milestone v1.0 n'a jamais été consignée.
- Incohérence de versionning : milestone nommé « v1.0 » alors que les releases taguées sont v0.1.0 → v0.2.1.

## Tâches

1. Rédiger les 4 `SUMMARY.md` manquants à partir des PLAN/VERIFICATION existants **et** de l'inspection directe du code de `main@cb49dbe`. Ne rien affirmer qui n'est pas vérifiable : la suite de tests n'est pas ré-exécutée lors de ce lot.
2. Réécrire `STATE.md` : statut valide, position réelle, décisions, todos pendants, continuité de session.
3. Mettre à jour `REQUIREMENTS.md` : section post-v1.0, annotation V2-06, date de mise à jour.
4. Consigner la revue du milestone v1.0 dans `.planning/v1.0-MILESTONE-REVIEW.md` (verdict honnête, réserves, incohérence de versionning ouverte).
5. Valider : `validate.cjs` avant/après, `git status`/`git diff` prouvant que seuls des fichiers `.planning` changent, puis rédiger le `SUMMARY.md` de ce lot.

## Hors périmètre

- Toute modification de code, de templates, de tests.
- Renommer la phase `999.1-*` ou restructurer les artefacts pour satisfaire les avertissements de format du validateur (faux positifs format GSD-Vibe vs format GSD original du dépôt — documentés dans le SUMMARY de ce lot).
- Commit, push, tag, release, déploiement.
- Exécution de la suite de tests Rust (lot docs-only).
