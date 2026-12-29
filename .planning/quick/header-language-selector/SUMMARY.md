---
status: complete
---
# Summary — Sélecteur de langue dans la barre publique

> SUMMARY rédigé a posteriori le 2026-12-29 (lot `261229-gsd-tracking-cleanup`) à partir du PLAN.md, du VERIFICATION.md existant et de l'historique git de `main`. La suite de tests n'a pas été ré-exécutée lors de cette rédaction.

## Exigences

- **REQ-HL-01** (position opposée au logo) : FAIT — menu `<details class="lang-switch">` dans `templates/slot.html` ; dispositions logo à gauche/droite/absent couvertes par les vérifications navigateur documentées dans VERIFICATION.md.
- **REQ-HL-02** (menu dépliable vertical accessible clavier, lisible mobile, FR/EN/DE/ES) : FAIT — 4 liens `?lang=…` avec `hreflang`, ouverture par espace vérifiée à 320 px et 1366 px (VERIFICATION.md).
- **REQ-HL-03** (préservation langue/date/fuseau/paramètres de liens à jeton) : FAIT — liens no-JS portant `lang_prefix` (pairs de requête pré-encodées) ; tests de conservation documentés dans VERIFICATION.md.
- **REQ-HL-04** (vérifications croisées + pas de mise en production avant revue) : FAIT pour la partie vérification — `cargo fmt --check`, `clippy --locked --all-targets -- -D warnings`, `cargo test --locked` en succès sur copie isolée (poste de dev), tests ciblés `header_language` (4), `branding` (27), `i18n_admin` (15), `i18n_public` (17), contrôles navigateur 320/1366 px. L'intégration a ensuite eu lieu sur `main` (voir ci-dessous). Le statut de déploiement en production n'a pas été évalué dans ce lot.

## Intégration sur main (attestée par git)

- Sélecteur présent dans `templates/slot.html` + `templates/lang_switch.html` ; tests `tests/header_language.rs` (4 tests) présents sur `main`.
- Livré dans `1b41664` (tag v0.2.0), puis correctifs de centrage `582c8a4` et `1574d43` (footer liant vers le projet GitHub, sélecteur centré, grille 3 colonnes anti-chevauchement — lot `261229-mqx-footer-deploy`).
- Releases contenant le sélecteur : v0.2.0, v0.2.1.

## Limites (reprises de VERIFICATION.md, toujours valables)

- Le bandeau ne concerne que la page de réservation ; les autres pages publiques conservent leur sélecteur en pied de page.
- La localisation de certaines validations/diagnostics et des modèles d'e-mails reste à examiner — l'i18n n'est pas intégrale (voir V2-06 dans REQUIREMENTS.md).

## Prochaine action

Aucune pour ce lot. Suite i18n éventuelle : modèles d'e-mails et validations/diagnostics.
