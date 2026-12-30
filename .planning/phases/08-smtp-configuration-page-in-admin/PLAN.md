---
phase: "08"
status: "in_progress"
updated: "2026-12-30T23:39:01Z"
---

# Phase 8 — SMTP Configuration Page in Admin : PLAN

**Contexte obligatoire :** `CONTEXT.md` D1–D13, corrections et limites résiduelles. **Revue :** trois passes indépendantes, dernière sans blocage. **Statut : approved par l’utilisateur le 2026-12-29 ; implémentation/gate terminés le 2026-12-30. Import legacy réel et test admin avec réception utilisateur prouvés sur instance staging séparée ; vérification humaine `human_needed` toujours en cours pour cleanup/restart, validations publiques et panic post-commit.** **Arbitrage 08-03 approuvé le 2026-12-29 :** builder haut niveau lettre conservé ; phase `Unknown` + `outcome_unknown=true` lorsque l’API ne permet pas de connaître la phase/issue avec certitude, sans retry cross-IP (détail dans CONTEXT D11).

## Goal

Livrer la configuration SMTP exclusive au dashboard, l’import legacy tolérant et unique mais non vérifié tant que l’admin n’a pas testé, le password chiffré avec clé dédiée, le test réel avant remplacement, le transport épinglé hot-swappable et la préservation de l’outbox et du saga CalDAV, sans état intermédiaire dangereux.

## Tasks

<task id="08-01">
  <name>Crypto SMTP dédiée sans régression CalDAV</name>
  <files>src/crypto.rs, tests/smtp_crypto.rs (nouveau), tests/caldav_at_rest.rs, tests/caldav_seeding.rs</files>
  <action>Ajouter une clé SMTP et ses fonctions load/encrypt/decrypt avec `BOOKIE_SMTP_KEY_FILE`, le credential systemd `bookie-smtp-key` et l’AAD `bookie-smtp-password-v1`. Réutiliser XChaCha20-Poly1305 sans changer les fonctions, le format ou l’AAD CalDAV. Exiger une clé valide uniquement pour créer/remplacer un ciphertext, jamais pour un effacement ou une écriture sans auth, et ne jamais journaliser clé ou plaintext. Dans `tests/smtp_crypto.rs`, couvrir roundtrip, nonce frais, mauvaise clé, blob tronqué, clé absente, rotation, effacement sans clé et décryptage des anciens blobs CalDAV, indépendamment du schéma de la tâche suivante.</action>
  <verify>cargo test crypto:: ; cargo test --test smtp_crypto --test caldav_at_rest --test caldav_seeding</verify>
  <done>Les tests SMTP passent, les anciens blobs CalDAV restent décryptables et aucun secret n’apparaît dans les erreurs ou les logs.</done>
</task>

<task id="08-02">
  <name>Schéma singleton, FROM canonique et store transactionnel</name>
  <files>migrations/0015_smtp_settings.sql, src/db/smtp.rs (nouveau), src/db/mod.rs, src/db/models.rs, src/email/settings.rs (nouveau), src/email/mod.rs, tests/smtp_settings.rs, tests/smtp_at_rest.rs, tests/caldav_seeding.rs</files>
  <action>Créer `smtp_settings` avec `id INTEGER PRIMARY KEY CHECK (id = 1)`, host, port 1–65535, colonne `sender`, username visible, password_bytes nullable pour le mode sans auth, allow_private, `delivery_verified INTEGER NOT NULL DEFAULT 0` et updated_at. Absence de ligne = non configuré ; ligne non vérifiée ou indécryptable = e-mails en attente selon D9. Valider FROM avec `Mailbox`, refuser les display names et stocker uniquement `Mailbox.email` comme addr-spec canonique partagée par SMTP et CalDAV. Exiger username+password ensemble pour l’auth. Ajouter les vues admin sans secret, les chargements runtime decryptés et les helpers qui écrivent settings+marqueur dans une transaction `BEGIN IMMEDIATE`. Prévoir dès ici `clear-auth` (username+password, `delivery_verified=0`) et `clear` (ligne entière), sans exiger l’ancienne clé et sans activer le manager ; les snapshots correspondants seront activés en 08-05.</action>
  <verify>cargo test --test smtp_settings --test smtp_at_rest --test walking_skeleton --test caldav_seeding</verify>
  <done>Le singleton et les contraintes sont migrés 14→15, FROM canonique est partagé, les vues ne retournent aucun password, les helpers transactionnels sont testés et DB+WAL ne contient aucun plaintext.</done>
</task>

<task id="08-03">
  <name>Transport épinglé, manager et erreurs sans fuite</name>
  <files>src/email/transport.rs, src/email/manager.rs (nouveau), src/email/ssrf.rs (nouveau), src/email/mod.rs, src/calendar/ssrf.rs, Cargo.toml, Cargo.lock, tests/smtp_runtime.rs, tests/smtp_ssrf.rs, tests/smtp_live.rs</files>
  <action>Implémenter la politique SMTP D5 plutôt que réutiliser `allow_private=true` de CalDAV : ranges LAN explicites seulement, ranges sensibles toujours refusés et validation de toutes les IP résolues après réutilisation de la normalisation IPv4-mapped IPv6 de `calendar::ssrf` avant chaque classification. Construire avec `.port(...)`, `.timeout(...)` et `.tls(Tls::Required(...))` ; cibler `builder_dangerous(IP_validée)` avec `TlsParameters::new(host_original)` en production et `TlsParameters::builder(...).add_root_certificate(...)` pour les tests. Ajouter une deadline globale DNS+connect+STARTTLS+auth+DATA+réponse ; exécuter le DNS bloquant dans `spawn_blocking` à l’intérieur de cette deadline et interdire tout pin/connect/send après expiration, même si le resolver detached termine plus tard. Conserver en interne phase, `outcome_unknown` et code SMTP numérique, avec Display public statique et aucune réponse brute. Ne jamais retryer cross-IP après DATA ou issue ambiguë. Ajouter un `SmtpManager` à snapshot par passe, cache lazy invalidé par changement ou erreur pré-envoi, activation infaillible du snapshot exact testé et mutex admin. Tester avec un serveur STARTTLS local ; `rcgen` en dev-dependency uniquement si nécessaire pour le certificat éphémère.</action>
  <verify>cargo test --test smtp_runtime --test smtp_ssrf --test smtp_live ; cargo test email::transport::</verify>
  <done>Les tests prouvent IP validée = IP connectée, SNI/hostname correct, rejet wrong-host et certificat non approuvé, ranges LAN/sensibles, mapped loopback/RFC1918/CGNAT/metadata dans les deux états et réponses DNS mixtes, deadline totale avec zéro connexion après DNS expiré, issue après DATA sans retry ambigu, codes sans fuite et snapshot cohérent.</done>
</task>

<task id="08-04">
  <name>Cut-over atomique dans le boot partagé : legacy, manager, outbox et FROM</name>
  <files>src/lib.rs, src/main.rs, src/config.rs, src/http/mod.rs, src/http/cron.rs, src/email/drain.rs, src/email/manager.rs, src/db/outbox.rs, src/db/smtp.rs, src/calendar/saga.rs, src/ics.rs, tests/common/mod.rs, tests/smtp_migration.rs, tests/smtp_runtime.rs, tests/notifications.rs, tests/calendar_drain.rs, tests/calendar_writeback_e2e.rs, tests/ics_writeback.rs, tests/drain.rs, tests/outbox_store.rs, tests/cron_endpoint.rs, tests/walking_skeleton.rs, tests/healthz.rs, tests/admin_auth.rs, tests/availability_hardening.rs, tests/caldav_boot_security.rs, tests/caldav_seeding.rs</files>
  <action>Effectuer ce cut-over comme une seule frontière, sans état intermédiaire. (a) Remplacer `FileConfig.smtp` par une structure brute tolérante à base de `config::Value` avec Debug redacted, sans `u16` typé ; `resolve` l’ignore et `RuntimeConfig.smtp` est retiré après migration des call sites. (b) Passer ce legacy brut à `boot_open`, utilisé à l’identique par `serve` et les tests : vérifier le marqueur avant parsing, importer settings+marqueur avec `delivery_verified=false` dans `BEGIN IMMEDIATE`, sans envoyer de test, installer le manager et activer la garde outbox avant toute première passe. L’import construit le snapshot sans l’activer pour les e-mails ; seule la réussite admin de 08-05 passe `delivery_verified=true` et l’active. (c) Vide = no-op marqué ; partiel/invalide = erreur assainie retryable sans plaintext ni marqueur de succès ; après marqueur, valeurs mêmes malformées ignorées. Ne jamais écraser une ligne administrée. Clé absente/mauvaise sur une ligne existante : erreur admin assainie, boot et calendrier poursuivis, e-mails pending sans attempts, effacement ou remplacement nonblank toujours disponible ; tester rotation de clé. (d) Installer les quotas 25/25 avec reliquat dynamique, total 50 : SMTP absent, non vérifié ou indécryptable = calendrier seul avant claim ; SMTP vérifié = les deux catégories progressent sans famine. (e) Passer le FROM canonique du snapshot au saga ; FROM absent omet ORGANIZER avec warning. (f) Après commit, installer par swap infaillible le snapshot importé marqué non vérifié (visible admin/FROM mais bloqué pour e-mails) ; documenter et tester le crash après commit avant swap avec rechargement DB au boot. Migrer tous les AppState et call sites `drain_once`, y compris `tests/notifications.rs`, et les commentaires FROM.</action>
  <verify>cargo test --test smtp_migration --test smtp_runtime --test notifications --test calendar_drain --test calendar_writeback_e2e --test ics_writeback --test drain --test outbox_store --test cron_endpoint --test walking_skeleton --test healthz --test admin_auth --test availability_hardening --test caldav_boot_security --test caldav_seeding ; grep -RIn 'cfg\.smtp' src tests</verify>
  <done>Serve et tests partagent la même séquence ; aucun e-mail n’est claimé/dead-letteré pendant le cut-over ou avant vérification admin ; import vide/partiel/malformed, mauvaise clé/rotation et redémarrages sont prouvés ; les deux files progressent sans famine ; FROM/ORGANIZER suit le snapshot et aucun fallback `cfg.smtp` ne subsiste.</done>
</task>

<task id="08-05">
  <name>Admin SMTP, test avant sauvegarde et effacements</name>
  <files>src/http/admin/smtp.rs (nouveau), src/http/admin/mod.rs, src/http/mod.rs, src/http/middleware.rs, src/db/smtp.rs, src/email/manager.rs, templates/admin/smtp.html (nouveau), templates/admin/nav_links.html, templates/admin/dashboard.html, src/i18n/admin_copy.rs, static/css/admin.css si nécessaire, tests/admin_smtp.rs, tests/admin_shell.rs, tests/i18n_admin.rs</files>
  <action>Ajouter GET `/admin/smtp` avec statuts d’import/vérification/clé assainis, POST `/admin/smtp/test-save`, POST `/admin/smtp/clear-auth` et POST `/admin/smtp/clear`, tous derrière auth et CSRF constant-time et le **même mutex admin**. Formulaire host, port, FROM canonique, username, password et allow_private ; password jamais rendu, blanc = conservation. Valider puis tester le candidat en direct, auto-adressé à FROM, sous deadline globale et `RateState` dédié : échec = ancien compte actif ; succès = transaction settings+marqueur avec `delivery_verified=true` puis swap infaillible du même snapshot testé. Pour un password blanc, décrypter le secret existant uniquement côté serveur ; mauvaise clé = erreur assainie mais clear ou remplacement nonblank reste possible. `clear-auth` efface username+password, conserve le reste et active un snapshot no-auth avec `delivery_verified=false` ; `clear` supprime la ligne et active le snapshot non configuré. Les deux transactions préservent le marqueur et l’outbox, ne requièrent pas l’ancienne clé et ne réimportent jamais au restart. Tester les races clear/test-save et l’état immédiat avant restart. Ajouter les copies FR/EN/DE/ES.</action>
  <verify>cargo test --test admin_smtp --test admin_shell --test i18n_admin --test smtp_migration</verify>
  <done>Les tests prouvent auth/CSRF/rate limit, absence du password dans HTML/logs, échec sans remplacement, succès avec même snapshot activé, snapshots no-auth non vérifié et non configuré immédiat après clear, mutex sur les races clear/test-save, récupération avec mauvaise clé/rotation, transaction/crash recovery et absence de réimport après restart.</done>
</task>

<task id="08-06">
  <name>Documentation exploitation, migration et vérification réelle</name>
  <files>config.example.toml, README.md, docs/DEPLOY.md, docs/MANUAL-TEST-CHECKLIST.md, deploy/bookie.service, Dockerfile si nécessaire, tests/smtp_live.rs, tests/docs_contract.rs</files>
  <action>Documenter `[smtp]` comme source legacy tolérante d’import unique et non comme fallback, y compris vide/partiel/malformé ; l’import avec `delivery_verified=false` et la vérification admin manuelle requise avant tout envoi ; la clé SMTP dédiée, son provisioning 0600/systemd et la récupération après mauvaise clé/rotation ; STARTTLS:587, deadline globale et DNS detached sans connexion après expiration ; les ranges LAN exacts, la normalisation mapped et les ranges toujours interdits ; le test avant remplacement admin ; les quotas outbox ; les deux effacements et leurs snapshots ; la rotation/suppression du plaintext et le crash recovery. Adapter le test live pour utiliser uniquement `BOOKIE_LIVE_SMTP_*`, sans présenter `BOOKIE__SMTP__*` comme runtime. Ajouter une checklist staging avec serveur et identifiants fournis par l’utilisateur, jamais écrits dans les artefacts. Ne pas rouvrir CAL-07.</action>
  <verify>cargo test --test docs_contract --test smtp_live ; grep -RIn 'BOOKIE__SMTP__\|BOOKIE_SMTP_KEY_FILE\|allow_private' config.example.toml README.md docs deploy tests/smtp_live.rs</verify>
  <done>La documentation distingue import legacy et runtime dashboard, les politiques réseau/effacement sont explicites et aucun secret réel n’est requis dans les tests par défaut.</done>
</task>

<task id="08-07">
  <name>Gate complet, preuve staging et artefacts de phase</name>
  <files>tests (toutes les suites affectées), .planning/phases/08-smtp-configuration-page-in-admin/SUMMARY.md, .planning/phases/08-smtp-configuration-page-in-admin/VERIFICATION.md, .planning/REQUIREMENTS.md, .planning/ROADMAP.md, .planning/STATE.md</files>
  <action>Exécuter le gate complet et consigner les résultats réels. Mapper MAIL-06/SEC-04 et D1–D13 à des preuves dans VERIFICATION.md : loader malformé, import non vérifié, ranges réseau et mapped IPv6, DNS expiré sans connexion, DB+WAL, mauvaise clé/rotation, transactions et crash, hot swap et races, quotas outbox, effacements, FROM/ORGANIZER et absence de fallback. Faire la passe SMTP réelle sur staging uniquement avec identifiants fournis à ce moment-là et autorisation de déploiement séparée. Rédiger SUMMARY.md puis mettre REQUIREMENTS/ROADMAP/STATE au verdict réel ; ne jamais marquer complete si une preuve manque.</action>
  <verify>cargo fmt --check ; cargo clippy --all-targets -- -D warnings ; cargo test --no-fail-fast ; node /chemin/vers/get-shit-done-for-vibe/skills/gsd-vibe/scripts/validate.cjs /chemin/absolu/vers/Bookie</verify>
  <done>Tous les tests et Clippy passent, le validateur n’a pas de nouvelle erreur, chaque exigence a une preuve et les artefacts reflètent les vérifications réellement exécutées et les limites restantes.</done>
</task>

## Dependency order

Exécution séquentielle : **08-01 → 08-02 → 08-03 → 08-04 → 08-05 → 08-06 → 08-07**. Les tâches 08-01/02 sont additives. La tâche 08-04 est volontairement une seule frontière de cut-over : ne pas la scinder en états où le manager, l’import ou la garde outbox seraient absents. Chaque tâche laisse le build et ses tests ciblés verts avant la suivante.

## Final verification

1. Tests ciblés de chaque tâche, puis `cargo fmt --check`.
2. `cargo clippy --all-targets -- -D warnings`.
3. Deux clés synthétiques distinctes, mode 0600, pour `BOOKIE_CALDAV_KEY_FILE` et `BOOKIE_SMTP_KEY_FILE`, puis `cargo test --no-fail-fast`.
4. Validateur GSD-Vibe : résoudre toute nouvelle erreur ; documenter les faux positifs décimaux et avertissements de format déjà connus sans les corriger hors scope.
5. Revue du diff complet et scan des secrets dans code, HTML, logs, DB et WAL.
6. Test SMTP réel sur staging seulement après autorisation explicite de déploiement et avec identifiants fournis hors artefacts. Verdict `human_needed` si cette preuve reste à faire.
