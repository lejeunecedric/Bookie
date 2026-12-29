# Quick Task: Admin disponibilités — cases à cocher par jour + blocs « non disponible »

**Date du plan :** 2026-12-29 (rebasé sur `main@95cc5e2` ; version initiale rédigée sur la branche `feature/messages-langues`, base `1b41664`)
**Demande :** refonte du formulaire de disponibilités admin (page `/admin/availability`)
**Branche de travail :** `main` local (config GSD `branching_strategy: none`)
**Contrainte de session :** pas de push, pas de déploiement — T4 (release) hors périmètre ici.
**Statut :** COMPLETE (T1–T3 ; T4 release hors périmètre de session)

## Exigences (inchangées par rapport au plan initial)

- **REQ-A1 — Sélection des jours par cases à cocher.** Le formulaire hebdomadaire devient un ensemble de 7 cases à cocher (lundi → dimanche) avec une paire d'heures commune (début/fin). Cocher un jour crée/met à jour sa règle ; décocher supprime la règle de ce jour. Un seul POST sauvegarde l'ensemble.
- **REQ-A2 — Suppression des menus obsolètes.** Retirer de la page le formulaire « Add or update a day » (jour unique) et le bloc « date override » (kind blocked/custom). Les routes devenues sans écran (`POST /admin/availability/weekly` en jour-unique, `POST /admin/availability/overrides`) sont retirées du routeur → 404.
- **REQ-A3 — Blocs « non disponible » par plage de dates.** Nouvelle section « Non disponible » : ajout d'un bloc (date de début + date de fin), liste des blocs existants groupés par bloc, suppression individuelle. Migration 0013 : `ALTER TABLE date_overrides ADD COLUMN block_id TEXT` (nullable) ; une plage = une ligne `date_overrides` (kind = `blocked`) par jour couvert, toutes partageant un même `block_id` généré à la création ; suppression par `block_id` (les blocs qui se chevauchent restent intacts) ; plage inversée (fin < début) refusée avec erreur localisée. Le scope (évènement) est conservé.

## Décisions d'implémentation (prises au rebasage)

1. **Routes nouvelles :** `POST /admin/availability/weekly/save` (semaine multi-jours), `POST /admin/availability/blocks` (création de plage), `POST /admin/availability/blocks/{block_id}/delete`. Les deux anciennes routes sont supprimées et répondent 404 (test dédié).
2. **Checkboxes `day_0..day_6`** (value `on`) au lieu de `days[]` : `axum::Form` (serde_urlencoded) ne désérialise pas les `Vec` sur clés répétées et le projet n'embarque pas `axum-extra` — aucune nouvelle dépendance ajoutée.
3. **Formulaire hebdo rendu PAR PORTÉE** (global + chaque type d'événement) avec cases pré-cochées et horaires pré-remplis : l'admin est sans JavaScript (contrat `tests/admin_shell.rs`), donc un formulaire unique à sélecteur de portée afficherait un état pré-coché faux dès que la portée change. **Déviation documentée** par rapport au plan initial (formulaire unique) ; la section blocs conserve le sélecteur de portée « comme aujourd'hui » (REQ-A3).
4. **Sémantique REQ-A1 :** le POST remplace la semaine de la portée concernée — jours cochés créés/mis à jour avec le couple d'heures commun, jours non cochés supprimés ; aucun jour coché = semaine vidée (validation horaire sautée dans ce cas).
5. **Blocs :** `block_id` = 32 caractères hex (128 bits, `rand::rng().fill_bytes` comme `src/booking/tokens.rs`) ; une ligne `date_overrides` kind=`blocked` par jour couvert ; suppression par `block_id` avec CSRF + `confirm=yes` exigés et 404 si bloc inconnu (pattern calqué sur `calendars.rs`).
6. **Migration `0013_date_override_blocks.sql`** : `ALTER TABLE date_overrides ADD COLUMN block_id TEXT` + index. L'engine lit des colonnes explicites (`models::date_overrides_for_event`) → inchangée ; les lignes legacy (`block_id` NULL) restent lisibles par l'engine mais ne sont plus gérées par l'UI (hors périmètre assumé du plan initial).
7. **i18n :** clés devenues obsolètes retirées des 4 catalogues + tests de catalogue (`availability_update`, `availability_add_heading`, `availability_override_heading`, `availability_date_label`, `availability_kind_*`, `availability_override_submit`, `availability_error_weekday`, `availability_error_custom_hours`, `availability_day_label`, `availability_existing_heading`, `availability_empty`) ; nouvelles clés (section blocs, hint hebdo, `availability_error_block_range`) traduites EN/FR/DE/ES. `availability_error_date_override` est réutilisé pour les dates de bloc malformées.
8. **Pas de plafond de taille de plage** (formulaire admin authentifié + CSRF, cohérent avec le reste de l'app) — risque accepté et documenté ici.

## Tâches

- [x] **T1 (RED)** — Réécrire les tests `tests/dashboard_crud.rs` sur les nouvelles routes + nouveaux tests (création multi-jours, remplacement de semaine, vidage, blocs N lignes / `block_id` partagé, plage inversée → 422, routes supprimées → 404, suppression de bloc ciblée, CSRF 403). Observer RED. → RED observé (13 échecs dont les 9 nouveaux tests), GREEN après T2.
- [x] **T2** — Implémentation : migration 0013, `src/http/admin/availability.rs` (handlers `save_weekly` multi-jours, `save_block`, `delete_block`, vues par portée), `templates/admin/availability.html` refondu, clés i18n.
- [x] **T3** — Réécrire les tests `tests/i18n_admin.rs` concernés (page + erreurs de validation par locale) puis gate complet : `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`. → fmt OK, clippy OK, 589/590 tests (unique échec `google_401_prints_bridge_hint` préexistant, reproduit sur arbre vierge).
- [ ] **T4** — Release et déploiement : **HORS PÉRIMÈTRE de cette session** (contrainte utilisateur : pas de push ni déploiement).

## Fichiers touchés

- Nouveaux : `migrations/0013_date_override_blocks.sql`, `.planning/quick/availability-day-checkboxes-and-date-blocks/{PLAN,SUMMARY}.md`
- Modifiés : `src/http/admin/availability.rs`, `templates/admin/availability.html`, `src/i18n/admin_copy.rs`, `tests/dashboard_crud.rs`, `tests/i18n_admin.rs`, `.planning/STATE.md`, `.planning/REQUIREMENTS.md`
