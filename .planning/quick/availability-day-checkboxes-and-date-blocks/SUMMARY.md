---
status: complete
---
# Summary — Admin disponibilités : cases à cocher par jour + blocs « non disponible » (REQ-A1..A3)

Lot exécuté en mode autonome (« go yolo ») le 2026-12-29 sur `main` local (base `95cc5e2`), puis poussé sur la branche `vibe/admin-availability-46de14` (PR#1 draft) pour revue. **Aucun déploiement effectué par l'agent** — la validation staging a été faite par l'utilisateur.

## REQ-A1 — Sélection des jours par cases à cocher : FAIT

- Nouvelle route `POST /admin/availability/weekly/save` : 7 cases `day_0..day_6` + un couple d'heures commun. Le POST **remplace la semaine de la portée** : jours cochés créés/mis à jour, jours non cochés supprimés ; sélection vide = semaine vidée (validation horaire sautée dans ce cas).
- **Déviation documentée du plan initial** : le formulaire est rendu **par portée** (global + chaque type d'événement) avec cases pré-cochées et horaires pré-remplis, au lieu d'un formulaire unique à sélecteur de portée — l'admin est sans JavaScript (contrat `tests/admin_shell.rs`), un sélecteur afficherait un état pré-coché faux dès qu'on change de portée.
- Cases en champs distincts `day_0..day_6` plutôt que `days[]` : `axum::Form` (serde_urlencoded) ne désérialise pas les `Vec` sur clés répétées et le projet n'embarque pas `axum-extra` — **aucune dépendance ajoutée**.

## REQ-A2 — Suppression des formulaires et routes obsolètes : FAIT

- `POST /admin/availability/weekly` (jour unique) et `POST /admin/availability/overrides` retirés du routeur → **404** (test dédié `removed_single_day_and_override_routes_answer_404`).
- `templates/admin/availability.html` refondu : plus de formulaire « Add or update a day » ni de bloc kind blocked/custom.

## REQ-A3 — Blocs « non disponible » par plage de dates : FAIT

- Migration `0013_date_override_blocks.sql` : `ALTER TABLE date_overrides ADD COLUMN block_id TEXT` (nullable) + index. L'engine lit des colonnes explicites → inchangée.
- `POST /admin/availability/blocks` : une ligne `kind='blocked'` **par jour couvert**, toutes partageant un `block_id` 128 bits généré (même construction que `src/booking/tokens.rs`) ; plage inversée (fin < début) → 422 avec erreur localisée ; dates malformées → 422 (`availability_error_date_override` réutilisé).
- `POST /admin/availability/blocks/{block_id}/delete` : CSRF + `confirm=yes` exigés (pattern `calendars.rs`), 404 si bloc inconnu ; **les blocs qui se chevauchent restent intacts** (test dédié `block_delete_removes_only_its_own_days`).
- Page : liste des blocs groupés (scope + date min → max) avec suppression individuelle ; état vide localisé. Les lignes legacy (`block_id` NULL) restent lisibles par l'engine mais ne sont plus gérées par l'UI (hors périmètre assumé du plan).

## i18n

- 13 clés obsolètes retirées des 4 catalogues, 11 clés ajoutées (section blocs, hint hebdo, `availability_error_block_range`) traduites EN/FR/DE/ES ; tests de catalogue mis à jour (tableau de champs 223 → 221, assertions EN, test de différence inter-locales).

## Vérification (gate réel exécuté dans ce sandbox)

- **TDD** : les 9 nouveaux tests `tests/dashboard_crud.rs` observés **RED** (404 routes absentes) avant implémentation, puis GREEN.
- `cargo fmt --check` : **OK** (après `cargo fmt`).
- `cargo clippy --all-targets -- -D warnings` : **OK**.
- `cargo test --no-fail-fast` : **589 passés / 1 échec**. L'unique échec `google_401_prints_bridge_hint` (`tests/caldav_discovery.rs`) est **préexistant** : reproduit à l'identique sur l'arbre vierge (stash) — lié à l'environnement du sandbox, hors périmètre de ce lot.
- Environnement de ce sandbox : `BOOKIE_CALDAV_KEY_FILE` pointant vers une clé synthétique est **requis** pour les tests calendriers (sans elle, 4 tests échouent aussi sur l'arbre vierge) ; `CARGO_HTTP_CAINFO` requis pour le proxy ; rustfmt/clippy installés via rustup.
- Test de comptage des migrations mis à jour : 12 → 13 (`tests/caldav_seeding.rs`).

## Fichiers

- Nouveaux : `migrations/0013_date_override_blocks.sql`, `.planning/quick/availability-day-checkboxes-and-date-blocks/{PLAN,SUMMARY}.md`
- Modifiés : `src/http/admin/availability.rs` (réécrit), `templates/admin/availability.html` (refondu), `src/i18n/admin_copy.rs`, `tests/dashboard_crud.rs` (5 tests réécrits + 4 nouveaux), `tests/i18n_admin.rs` (2 tests réécrits), `tests/caldav_seeding.rs` (comptage), `.planning/STATE.md`, `.planning/REQUIREMENTS.md`

## Limites / risques acceptés

- Pas de plafond de taille de plage de dates (formulaire admin authentifié + CSRF, cohérent avec l'existant).
- Overrides legacy sans `block_id` invisibles dans l'UI (base uniquement).
- **Revue navigateur** : **validée par l'utilisateur sur son environnement de staging le 2026-12-29** (retour utilisateur, hôte non consigné dans le dépôt) ; les tests HTTP du sandbox restent la preuve automatisée.
- T4 (release/déploiement) non exécuté — contrainte de session.

## Prochaine action

Validation staging effectuée le 2026-12-29 ; prochaine étape : décision de merge de la PR#1 puis release (numéro de tag à décider — question de versionning ouverte). Branche poussée : `vibe/admin-availability-46de14`.
