---
phase: "08"
task: "08-07"
status: "completed"
updated: "2026-12-30T23:39:01Z"
---

# Essaim d’implémentation 08-04

Demande utilisateur du 2026-12-29 : déléguer un maximum à un essaim de sous-agents avec GSD. Ce document coordonne uniquement le travail ; `CONTEXT.md` et `PLAN.md` restent les seules autorités fonctionnelles. Aucun commit, push, déploiement ou changement de décision approuvée.

## Contrat d’API figé

- `boot_open(cfg, legacy_smtp)` retourne `(Store, RuntimeConfig, Arc<SmtpManager>)`.
- `FileConfig.smtp` est `LegacySmtpConfig`, cloné avant `resolve(fc)` ; `RuntimeConfig.smtp` et `SmtpSection` sont supprimés.
- `drain_once` et `DrainGate::try_drain` prennent `&ManagerSnapshot` en deuxième argument.
- `execute_calendar_row(..., now, organizer)` reçoit le FROM canonique du même snapshot.
- `AppState.mail` est remplacé par `smtp_manager: Arc<SmtpManager>`.
- `tests/common/mod.rs` expose `verified_snapshot`, `snapshot_with_sender` et `smtp_manager_for`.

Erreur connue à l’ouverture de l’essaim : `config::map` est privé dans `src/lib.rs` (`type LegacyMap`). Le worker boot doit corriger sans changer le contrat public ni affaiblir le parsing tolérant.

## Workers et propriété exclusive

1. **boot/import** — worker `swarm-08-04-boot` **terminé** : `config::Map` public, preflight transactionnel, 9 cas dans `tests/smtp_migration.rs` ; preuves Cargo à exécuter par l’intégrateur.
2. **outbox/drain** — worker `swarm-08-04-outbox` **terminé** : guard, quotas/reliquat, ORGANIZER snapshot et 8 cas dans `tests/smtp_outbox.rs` ; preuves Cargo à exécuter par l’intégrateur.
3. **http/manager** — worker `swarm-08-04-http` **terminé** : serve/cron/ticker/common câblés sur le manager et un snapshot par passe ; revue statique sans autre changement requis.
4. **appelants de tests** — agent `migrate-08-04-tests` **terminé** : 12 fichiers migrés, aucun appelant restant, rustfmt/diff-check/stale-search effectués sans Cargo.
5. **revue indépendante** — à lancer après intégration des workers 1–4, en lecture seule, sur le diff 08-04 et les preuves. Aucun build concurrent.
6. **nettoyage FROM** — worker `swarm-08-04-cleanup` **terminé** : commentaires `src/ics.rs` et `tests/ics_writeback.rs` alignés sur le snapshot, sans changement de comportement.
7. **revue de migration** — worker `swarm-08-04-test-review` **terminé, aucun finding** sur les 12 fichiers du worker 4.

## Règles d’exécution

- Les workers 1–4 modifient leurs fichiers en parallèle mais ne lancent **aucun cargo/build/test** sur l’hôte à mémoire limitée. Revue statique et `rustfmt` uniquement si elle ne touche pas aux fichiers d’un autre worker.
- Pas de credentials réels, pas de secrets dans les artefacts, pas de modification de `PLAN.md`/`CONTEXT.md` sans arbitrage utilisateur explicite.
- L’arbitrage 08-03 reste : builder haut niveau lettre, `Unknown` + `outcome_unknown=true` si la phase/issue n’est pas certaine, aucun retry cross-IP.
- Intégration par l’agent principal seulement après les retours : `cargo fmt --check`, `cargo check --lib`, compilation des tests, puis tests ciblés 08-04 dans l’ordre du PLAN. Les échecs sont routés au worker propriétaire ; pas de corrections concurrentes dans les mêmes fichiers.
- 08-04 n’est terminée qu’après les suites ciblées du PLAN, le grep sans `cfg.smtp`, Clippy et une revue sans blocker. Les tâches 08-05 à 08-07 restent séquentielles et pendantes.

## Intégration

**08-04 terminée le 2026-12-30.** Preuves finales après toutes les corrections : `smtp_migration` 12/12, `smtp_outbox` 11/11, `smtp_runtime` 8/8 et **160/160 tests** sur toute la liste ciblée du PLAN ; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `git diff --check` et le grep strict `cfg\.smtp` passent. La contre-revue indépendante `swarm-08-04-final-review` confirme : (1) `clear_auth` sur ligne absente retourne `false`, enregistre immédiatement `unconfigured` et préserve marqueur/historique ; (2) `SmtpManager::activate` conserve l’`Arc<AtomicU64>` de tour tout en installant exactement les nouveaux settings+transport ; (3) aucun nouveau finding et aucun blocker de correction ou de sécurité. Les tests dédiés prouvent aussi le rechargement sans réimport et la livraison via le transport de remplacement exact. 08-04 est close ; 08-05 à 08-07 restent séquentielles.

## Essaim 08-05 — admin SMTP

Ouvert le 2026-12-30 après clôture de 08-04. Mêmes règles : aucun Cargo chez les workers, aucun secret réel, propriété exclusive des fichiers, intégration et preuves Cargo par l’agent principal seulement.

1. `smtp-08-05-core` — **terminé, revue statique** : `SmtpTransportFactory` injectable, `test_candidate` sous deadline retournant le même `Arc` sans activation, `admin_status` allowlisté ; aucun Cargo.
2. `smtp-08-05-ui` — **terminé, revue statique** : template SMTP, navigation/dashboard, 77 copies dans chacune des quatre langues, tests shell/i18n ; CSS 18 613 octets ; aucun Cargo.
3. `smtp-08-05-test-design` — **terminé, lecture seule** : matrice auth/CSRF/rate limit/secrets/races/crash et pièges Axum/sqlx. Les hooks de faute production proposés ne sont pas retenus : la fenêtre post-commit est déjà un résidu documenté et sera testée par store/reload, sans hook de test dans le runtime.
4. `smtp-08-05-http` — **terminé, intégré** : routes, état/rate limit dédié, préparation du ciphertext avant envoi, mutex et activations ; littéraux `AppState` migrés. Le rate check a été déplacé avant le mutex par l’intégrateur : un 429 n’attend donc ni verrou, ni clé, ni DB/réseau. Compilation de tous les targets verte. Deux assertions de test i18n ont été corrigées (coquille allemande et échappement Askama numérique `&#60;`/`&#62;`), sans affaiblir le contrat.
5. `smtp-08-05-review` — **terminé, lecture seule** : première revue sans blocker production/sécurité ; contre-revue finale après tests confirmant la clôture technique, avec deux réserves LOW de couverture (CSRF `clear-auth`, dispatch de la race) et une limite INFO documentée (reload d’états commités + revue statique des logs, pas de panic post-commit injecté).
6. `smtp-08-05-tests` — **terminé** : 14 tests HTTP dédiée, cinq doubles `unwrap` puis réserves LOW et quatre findings Clippy corrigés par le worker. CSRF absent/faux couvre aussi `clear-auth` ; la race utilise dispatch observable, sondes du mutex et `PRAGMA data_version`, avec limite interne honnêtement documentée. Preuves finales : `admin_auth` 15/15, `admin_shell` 8/8, `admin_smtp` 14/14, `i18n_admin` 18/18, `smtp_migration` 12/12 = **67/67**, `cargo fmt --check` et `cargo clippy --all-targets -- -D warnings` verts. Dernière contre-revue : aucun finding bloquant. **08-05 close le 2026-12-30.** Limites consignées : logs assainis par revue statique, reload d’états commités sans hook de panic post-commit, dispatch de course observable sans visibilité absolue sur la file interne du mutex.

## Essaim 08-06 — documentation et preuve live conditionnelle

Ouvert le 2026-12-30 après clôture de 08-05. Aucun déploiement, identifiant réel ou réouverture de CAL-07. Les workers documentent depuis le code et CONTEXT/PLAN, sans Cargo ; l’intégrateur exécute `docs_contract` et `smtp_live` (skip honnête si gate absente) puis la revue indépendante. 08-07 reste pendante.

1. `smtp-08-06-readme` — **terminé** : `config.example.toml`, `README.md`, `deploy/bookie.service` ; Dockerfile inchangé. Username admin, chemin clé unique, profils 0600, parsing blank et suppression d’`ExecReload` corrigés après revue. Wording CAL-07 strictement préservé sur décision utilisateur antérieure.
2. `smtp-08-06-deploy` — **terminé** : `docs/DEPLOY.md` et `docs/MANUAL-TEST-CHECKLIST.md` ; politiques exactes, restart uniquement, gate FAIL/NOT RUN distingués et panic post-commit honnêtement `NOT RUN`.
3. `smtp-08-06-live` — **terminé** : `tests/smtp_live.rs` avec uniquement `BOOKIE_LIVE_SMTP_*` ; gate absente=skip, gate présente invalide/incomplète ou port invalide=panic assaini, 587 seulement si port absent.
4. `smtp-08-06-contract` — **terminé** : 11 contrats ajoutés aux 12 existants. Une première exécution rustc directe par le worker, contraire à la consigne no-build, n’a pas été retenue comme preuve ; seul le run Cargo séquentiel de l’intégrateur compte. Deux assertions brittle (commentaires TOML et existing/old secret) puis un finding Clippy ont été corrigés par l’intégrateur.
5. `smtp-08-06-review` — **terminé** : findings initiaux sur username, gate, permissions, chemin, blank, SIGHUP et preuve crash tous confirmés résolus ; aucun blocker final ni secret. Le finding demandant de restaurer l’ancien CAL-07 a été rejeté car contraire au choix utilisateur explicite de conserver le README actuel.

**08-06 close le 2026-12-30.** Preuves officielles : `docs_contract` **23/23**, `smtp_live` **1/1** avec skip honnête gate absente ; trois exécutions négatives attendues en status 101 (gate incomplète, gate invalide, port invalide) sans réseau et sans fuite du secret synthétique ; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` et le grep prescrit verts. Staging réel et panic post-commit/pre-swap restent `NOT RUN`.

## Essaim 08-07 — gate complet et artefacts

Ouvert le 2026-12-30. Revues lecture seule déléguées pendant le gate Cargo séquentiel de l’intégrateur : mapping MAIL-06/SEC-04/D1–D13 et revue complète du diff/secrets. `SUMMARY.md`/`VERIFICATION.md` ne seront écrits qu’avec les résultats réellement observés. Aucun staging sans approbation séparée et identifiants fourni à ce moment-là.

Premier gate : fmt et Clippy verts ; validateur limité aux 2 erreurs de répertoires et 16 warnings préexistants. `cargo test --no-fail-fast` s’est terminé en **SIGKILL pendant la compilation du test lib** (mémoire hôte, ~415 Mo disponibles), sans résultat fonctionnel : il devra être relancé après corrections avec `CARGO_PROFILE_TEST_CODEGEN_UNITS=256`. `smtp-08-07-evidence` a produit la matrice D1–D13 et confirmé staging/panic `NOT RUN`. `smtp-08-07-diff-review` a remonté cinq points routés ci-dessous ; sa limite outil (`git status/diff` refusés) est consignée et l’intégrateur fait sa propre revue du diff.

1. `smtp-08-07-config-fix` — **terminé** : suppression des sources brutes dans `ConfigError::Load` et tests TOML/non-Unicode.
2. `smtp-08-07-transport-fix` — **terminé** : circulation de `TransportFailure` jusqu’à l’admin, mapping des diagnostics ambigus et test après DATA.
3. `smtp-08-07-ics-fix` — **terminé** : percent-encodage mailto des local-parts/domain literals dans ORGANIZER, forme stockée inchangée.
4. `smtp-08-07-env-test` — **terminé** : import réel par les six `BOOKIE__SMTP__*`, marker/redaction/DB+WAL.
5. `smtp-08-07-contract-fix` — **terminé** : égalité exacte de la section README Calendar connection choisie par l’utilisateur, sans rouvrir CAL-07.
6. `smtp-08-07-fix-review` — **terminé, APPROUVÉ, zéro blocker** : aucune récursion `send_detailed`, même `Arc` testé/activé, erreurs config sans source brute, encodage UTF-8 mailto correct, import env réel et wording README préservé. Réserves LOW non bloquantes : couverture mailto perfectible (pas de cas non-ASCII et assertion anti-vacuité à renforcer) ; INFO : les deux tests unitaires ConfigError ne sont pas compris dans les suites d’intégration et doivent être couverts par le gate complet.

**Preuves ciblées post-corrections : 79/79** (`admin_smtp` 16, `docs_contract` 24, `ics_writeback` 12, `smtp_migration` 13, `smtp_runtime` 8, `smtp_settings` 6), avec une seule commande Cargo séquentielle et les variables live absentes. Gate final après corrections : `cargo fmt --check` **PASS**, `cargo clippy --all-targets -- -D warnings` **PASS** (3 min 29 s), `cargo test --no-fail-fast` **PASS** (3 min 27 s) avec **685 passed / 0 failed / 0 ignored** sur 57 résumés (56 cibles + doc-tests). Les deux tests unitaires ConfigError passent dans les 138 tests de `src/lib.rs`. `smtp_live` compte 1 test passé par auto-skip sans gate : aucun envoi réel.

7. `smtp-08-07-final-core-review` — **terminé, VERT, 0 finding** sur tout le périmètre core et ses tests, y compris les nouveaux fichiers.
8. `smtp-08-07-final-admin-review` — **terminé, VERT, 0 finding** sur routes, template, i18n, CSS et tests admin.
9. `smtp-08-07-final-docs-review` — **terminé, VERT, 0 finding** sur build, docs, planning et gates live ; wording README exact et aucun secret réel détecté.

Les trois revues finales n’ont pas pu utiliser Git dans leur sandbox ; l’intégrateur a fourni l’inventaire complet `git status`/`git diff`, le `git diff --check` et le scan des additions+untracked. Aucun artefact DB/WAL/log n’a été trouvé dans le worktree hors répertoires exclus. Le moniteur hermes temporaire a été stopped après le dernier Cargo et hermes gateway a redémarré normalement.

**08-07 technique clos le 2026-12-30 ; verdict de phase toujours `human_needed`.** `SUMMARY.md` et `VERIFICATION.md` contiennent les commandes/résultats réels et la matrice MAIL-06/SEC-04/D1–D13. Le validateur ne remonte que les 2 erreurs de répertoires décimaux + 16 warnings préexistants. Après approbations séparées, le **déploiement public** est actif ; l’**import legacy réel** et le **test admin avec réception utilisateur** sont prouvés **sur l’instance jetable séparée**, pas sur la DB publique. Clé `root:root 0600`/credential et scans DB/WAL/SHM/journal/HTML sont verts. Cleanup/restart anti-réimport, validations publiques, effacements/quotas réels et panic post-commit/pre-swap restent ouverts. Le runbook sanitisé `../../../docs/STAGING-PHASE8-RUNBOOK.md` et la branche `phase8-smtp-staging` préparent le handoff à un agent local, sans secrets.
