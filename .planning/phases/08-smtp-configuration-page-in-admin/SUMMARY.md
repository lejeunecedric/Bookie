---
phase: "08"
status: "in_progress"
updated: "2026-12-30T23:39:01Z"
---

# Summary

## Implemented

- **08-01 — crypto dédiée :** clé SMTP distincte (`BOOKIE_SMTP_KEY_FILE`, credential systemd `bookie-smtp-key`), AAD `bookie-smtp-password-v1`, chiffrement XChaCha20-Poly1305 avec nonce frais. Le format, les variables, l’AAD et les blobs CalDAV existants sont préservés. `rcgen` reste uniquement une dev-dependency pour les certificats éphémères de test.
- **08-02 — stockage :** migration singleton `0015_smtp_settings.sql`, FROM canonique sans display name, projections admin sans secret, chargements runtime déchiffrés et écritures settings+marqueur dans `BEGIN IMMEDIATE`.
- **08-03 — transport :** STARTTLS/rustls obligatoire, port 587 par défaut, IP validée puis épinglée, politique SMTP spécifique pour les LAN, normalisation IPv4-mapped IPv6, deadline globale DNS+connect+STARTTLS+AUTH+DATA+réponse, snapshots cohérents et erreurs assainies avec phase/`outcome_unknown`/code SMTP numérique.
- **08-04 — cut-over partagé :** import legacy unique et non vérifié dans le boot commun, marqueur anti-réimport, priorité à la ligne administrée, garde outbox avant claim, quotas 25/25 avec reliquat dynamique (maximum 50), manager hot-swappable et FROM issu du même snapshot pour SMTP et CalDAV.
- **08-05 — administration :** page `/admin/smtp`, routes `test-save`, `clear-auth` et `clear`, auth/CSRF/rate limit dédié, mutex commun, test auto-adressé avant remplacement, activation du même `Arc` testé, effacements sans ancienne clé et copies FR/EN/DE/ES.
- **08-06 — exploitation :** documentation de migration, provisioning de clé, rotation/reprise sur mauvaise clé, politiques réseau, quotas, effacements et crash recovery. Le test live utilise uniquement `BOOKIE_LIVE_SMTP_*` et reste fail-closed.
- **08-07 — corrections de revue :** les erreurs brutes du crate `config` ne restent plus dans `ConfigError::Load` (Display, Debug ou chaîne anyhow) ; les diagnostics SMTP détaillés parviennent à l’admin sans récursion ni fuite ; `ORGANIZER:mailto:` percent-encode séparément local-part et domaine ; le test d’import env-only exerce le vrai boot ; le wording README « Calendar connection » choisi par l’utilisateur est verrouillé par un contrat exact.

L’implémentation et le gate automatisé sont terminés. Le déploiement staging autorisé, l’import legacy réel sur instance séparée et le test admin avec **réception confirmée par l’utilisateur** sont également prouvés. Le verdict reste **`human_needed`** : cleanup/restart de persistance, validations publiques complémentaires et panic réel post-commit/pre-swap ne sont pas clos.

## Files changed

- Configuration et boot : `src/config.rs`, `src/lib.rs`, `src/main.rs`, `src/http/{mod,middleware,cron}.rs`, `config.example.toml`.
- Crypto et données : `src/crypto.rs`, `src/db/{mod,outbox,smtp}.rs`, `migrations/0015_smtp_settings.sql`.
- Email et calendrier : `src/email/{mod,drain,transport,manager,settings,ssrf}.rs`, `src/calendar/{saga,ssrf}.rs`, `src/ics.rs`.
- Admin et présentation : `src/http/admin/{mod,smtp}.rs`, `src/i18n/admin_copy.rs`, `static/css/admin.css`, `templates/admin/{dashboard,nav_links,smtp}.html`.
- Exploitation : `README.md`, `docs/DEPLOY.md`, `docs/MANUAL-TEST-CHECKLIST.md`, `../../../docs/STAGING-PHASE8-RUNBOOK.md`, `deploy/bookie.service`, `Cargo.toml`, `Cargo.lock`.
- Tests : suites SMTP dédiées (`tests/smtp_*.rs`, `tests/admin_smtp.rs`) et call sites/contrats existants migrés dans `tests/`.
- Pilotage GSD : `.planning/{REQUIREMENTS,ROADMAP,STATE}.md` et `.planning/phases/08-smtp-configuration-page-in-admin/{CONTEXT,PLAN,SWARM,SUMMARY,VERIFICATION}.md`.

Les fichiers préexistants non liés, notamment `LISEZ-MOI.md` et `.planning/quick/modularisation-compilation/`, sont préservés.

## Checks run

- Tests ciblés des tâches : 08-04 **160/160**, 08-05 **67/67**, 08-06 **23/23** contrats docs plus gate live conditionnel ; les preuves détaillées sont dans `SWARM.md`.
- Après les cinq corrections de revue : **79/79** tests ciblés (`admin_smtp` 16, `docs_contract` 24, `ics_writeback` 12, `smtp_migration` 13, `smtp_runtime` 8, `smtp_settings` 6).
- `cargo fmt --check` : **PASS**, code 0.
- `cargo clippy --all-targets -- -D warnings` : **PASS**, code 0, terminé en 3 min 29 s avec l’environnement bas mémoire consigné dans `VERIFICATION.md`.
- `cargo test --no-fail-fast` : **PASS**, code 0 ; **685 passed / 0 failed / 0 ignored** sur 57 résumés (56 cibles `Running` + doc-tests). Les tests unitaires `malformed_toml_load_error_never_leaks_synthetic_secret` et `non_unicode_smtp_password_never_leaks_synthetic_bytes` sont bien passés dans les 138 tests de `src/lib.rs`.
- `tests/smtp_live.rs` : le harnais compte 1 test passé par **auto-skip** parce que la gate est absente. Cela ne représente **aucun envoi réel** et aucun test ignoré n’est déclaré par le harnais.
- `git diff --check` : **PASS**. Inventaire Git principal : 49 fichiers suivis modifiés et les nouveaux fichiers Phase 8/untracked inventoriés ; aucun artefact DB/WAL/log trouvé dans le dépôt hors répertoires exclus `.git`/`target`.
- Scan final des additions suivies et de **22 fichiers untracked énumérés explicitement** (13 753 lignes) : aucune clé privée, aucun jeton fournisseur, JWT ou URL avec identifiants ; les 64 candidats restants sont des placeholders, identifiants ou valeurs explicitement synthétiques. Les scans DB+WAL/HTML sont aussi exercés par `smtp_at_rest`, `smtp_migration` et `admin_smtp`.
- Revues indépendantes finales `smtp-08-07-final-{core,admin,docs}-review` : **0 finding** dans chaque périmètre. Leur accès Git étant refusé, l’exhaustivité mécanique du diff est couverte par l’inventaire et les contrôles Git de l’intégrateur.
- Validateur GSD final : exit 1 attendu avec exactement les **2 erreurs** de répertoires décimaux et les **16 warnings** préexistants, sans nouvelle erreur ni nouveau warning ; les quatre artefacts Phase 08 sont reconnus. Détails dans `VERIFICATION.md`.
- Staging autorisé : build musl statique et smoke test sur DB vide **PASS** ; service public actif, health `ok`, `/admin/smtp` présent, clé réelle 32 octets `root:root 0600` et credential `bookie-smtp-key` observés.
- Instance séparée : import legacy réel **PASS** (`imported_unverified`, outbox vide), puis test admin réel **PASS** avec réception confirmée par l’utilisateur (`delivery_verified=1`, runtime `verified`). Scans du password legacy absents de DB/WAL/SHM/journal/HTML après import et test.
- Runbook sanitisé ajouté : `../../../docs/STAGING-PHASE8-RUNBOOK.md`. Nettoyage legacy + restart, validations publiques, effacements/quotas réels et panic post-commit restent **NOT RUN**.

## Deviations

- Conformément à l’arbitrage D11 approuvé, le builder haut niveau `lettre` est conservé : la phase reste `Unknown` avec `outcome_unknown=true` lorsque l’API ne permet pas de prouver MAIL/RCPT/DATA ou l’issue. Aucun retry cross-IP n’est ajouté.
- Aucun hook de panic de production n’a été introduit. La preuve disponible est l’injection d’état commité puis le rechargement DB au boot ; **le panic réel après commit et avant swap est NOT RUN**.
- Les premières tentatives de gate complet ont été tuées par pression mémoire pendant la compilation, sans échec fonctionnel. Le gate final a été exécuté séquentiellement avec jobs=1, debug désactivé, 256 codegen units, LLVM mono-thread et linker `--no-keep-memory`. Hermes gateway a été temporairement retenu arrêté avec l’approbation utilisateur, puis le moniteur a été stopped et hermes a redémarré normalement.
- Les réserves de couverture non bloquantes demeurent documentées dans `VERIFICATION.md` : pas de cas mailto non-ASCII, assertion anti-vacuité à renforcer, pas de test positif isolé du port legacy omis=587, pas de capture exhaustive des logs et pas de test HTTP dédié pour chaque statut GET `invalid`/`key_error`.

## Next action

Suivre `../../../docs/STAGING-PHASE8-RUNBOOK.md` : après **accord explicite** pour modifier la config et redémarrer, remplacer le legacy réel par le fixture malformé non secret, redémarrer l’instance séparée et vérifier settings/ciphertext inchangés sans réimport. Puis effectuer les validations publiques, l’échec sans remplacement, les effacements uniquement s’ils sont explicitement autorisés et les quotas/outbox sur backlog jetable. Ne jamais écrire les identifiants dans les artefacts.

Tant que ces preuves et la décision sur le panic post-commit réel restent ouvertes, ne pas marquer MAIL-06/Phase 8 `complete`. Le déploiement staging a été explicitement autorisé et effectué ; aucune PR, fusion ou release n’est créée par le runbook.
