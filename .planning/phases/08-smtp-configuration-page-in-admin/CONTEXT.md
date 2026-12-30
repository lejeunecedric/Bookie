# Phase 8 — SMTP Configuration Page in Admin : CONTEXT

**Statut :** discussion terminée le 2026-12-29 ; décisions produit D1–D5 arbitrées par l’utilisateur ; socle technique D6–D13 révisé après revue indépendante. **Aucune implémentation autorisée à ce stade.**

## Goal

Permettre à l’hôte de configurer exclusivement dans le dashboard son compte SMTP d’envoi (host, port, sender email, username, password), avec password protégé et test réel avant sauvegarde. Migrer une fois la configuration TOML/env sans fallback runtime, préserver l’outbox et le saga CalDAV, et activer le nouveau transport sans redémarrage.

Exigences principales : **MAIL-06**, **SEC-04**, avec supersession de la partie compte SMTP de **MAIL-04** et exception strictement délimitée à **MAIL-05** pour le test admin.

## Decisions

### Arbitrages utilisateur — verrouillés

- **D1 — Import unique automatique, mais non vérifié.** Importer `[smtp]` TOML/env une seule fois dans SQLite avec `delivery_verified=false` et un marqueur `app_meta`, puis ignorer cette source comme configuration runtime. Ne jamais écraser une configuration déjà administrée et n’envoyer aucun e-mail pendant l’import. Tant que l’admin n’a pas réussi « Tester et enregistrer », les e-mails restent pending selon D9 ; l’import seul ne peut donc pas dead-letterer une file sur un serveur legacy injoignable. Documenter cette vérification manuelle requise, la suppression du plaintext et la rotation des secrets.
- **D2 — Exception admin synchrone à MAIL-05.** Dans le runtime applicatif, seul le bouton de test du dashboard peut envoyer directement un vrai e-mail, avec deadline globale et rate limit. Tous les e-mails de réservation restent dans l’outbox. Les tests automatisés env-gated hors production ne sont pas des envois runtime et ne changent pas MAIL-05.
- **D3 — Password seul secret/write-only.** Le password est chiffré et jamais réaffiché ni journalisé. Username, host, port et FROM restent visibles. Un password blanc conserve le secret existant ; les effacements sont définis en D13.
- **D4 — Clé SMTP dédiée.** Introduire `BOOKIE_SMTP_KEY_FILE` et le credential systemd `bookie-smtp-key`, avec AAD `bookie-smtp-password-v1`. Ne changer ni la clé, ni le format, ni l’AAD CalDAV. Une clé valide est requise uniquement pour créer/remplacer un ciphertext ; les effacements et écritures sans auth n’en exigent pas. Clé absente/mauvaise sur une ligne existante : erreur admin assainie, boot et calendrier poursuivis, e-mails pending, effacement ou remplacement avec nonblank password toujours disponible.
- **D5 — LAN sur opt-in avec politique SMTP spécifique.** `allow_private=false` applique le default-deny. À `true`, n’autoriser en plus que des ranges LAN explicitement listés : RFC1918, loopback, ULA IPv6 et CGNAT/Tailscale. **Toujours refuser**, même avec opt-in : unspecified, link-local et cloud metadata, IETF/protocol assignments, documentation, benchmarking, multicast, reserved/broadcast et toute adresse non validée. Toutes les adresses résolues doivent passer la politique après normalisation obligatoire des IPv4-mapped IPv6 (`::ffff:a.b.c.d`) avant chaque classification ; la connexion utilise ensuite une IP validée sans nouvelle résolution.

### Socle technique révisé pour le plan

- **D6 — STARTTLS et deadline globale.** STARTTLS + rustls uniquement, port 587 par défaut, `.port(...)`, `.timeout(...)` et `.tls(Tls::Required(...))` explicites. La production utilise les roots publics ; les tests utilisent `TlsParameters::builder(...).add_root_certificate(...)`. Une deadline `tokio::time::timeout` couvre DNS + connect + STARTTLS + authentification + DATA + réponse, pas seulement chaque commande lettre. Le DNS bloquant `ToSocketAddrs` s’exécute dans `spawn_blocking` à l’intérieur de cette deadline ; après expiration, aucun pin/connect/send n’est autorisé (le resolver detached peut terminer sans effet).
- **D7 — Test avant tout remplacement admin.** Uniquement pour l’action admin `test-save` : tester le candidat avant tout remplacement, avec un message auto-adressé à FROM. Échec : ancien compte actif et erreur assainie. Succès : transaction DB avec `delivery_verified=true`, puis activation du **même snapshot testé**. L’import D1 et les effacements D13 sont des exceptions explicites qui n’envoient rien ; l’import reste non vérifié jusqu’à cette action admin.
- **D8 — Snapshot et atomicité honnête.** Chaque passe scheduler/cron fige settings+transport une fois. `test-save`, `clear-auth` et `clear` partagent le même mutex admin. Après construction/chiffrement/réussite du test, écrire settings et marqueur dans **une transaction `BEGIN IMMEDIATE`**, puis effectuer un swap RAM infaillible : snapshot exact testé pour `test-save`, snapshot no-auth **non vérifié** pour `clear-auth`, snapshot non configuré pour `clear`. Ne pas prétendre à une transaction distribuée DB+RAM : documenter la fenêtre de crash et le rechargement DB au boot. Injecter les échecs avant transaction, pendant transaction et après commit avant swap, ainsi que les races clear/test-save.
- **D9 — Outbox borné sans famine.** Si SMTP est absent, non vérifié (`delivery_verified=false`) ou indécryptable, ne sélectionner que le calendrier avant tout claim ; les e-mails restent pending sans attempts ni changement de retry. Dans les deux états, réserver des quotas calendrier/e-mail (25/25 par défaut) avec remplissage dynamique du reliquat, total maximal 50 par passe, afin qu’aucun backlog n’affame l’autre catégorie. FROM absent conserve le comportement existant : VEVENT sans `ORGANIZER` et warning, pas de dead-letter pour cette seule cause.
- **D10 — Boot partagé et legacy tolérant.** L’import, l’installation du manager et la garde outbox sont dans la séquence de boot partagée par `serve` et les tests, pas seulement dans `main.rs`. `FileConfig.smtp` devient une structure brute tolérante (`config::Value` et Debug redacted), sans `u16` typé : les valeurs malformées ne désérialisent pas le boot en erreur. Le parsing validé n’a lieu que si le marqueur est absent. Configuration entièrement vide : no-op marqué. Configuration partielle non vide ou invalide : erreur assainie retryable, aucun plaintext, aucun marqueur de succès, boot poursuivi et statut visible dans GET admin. Après marqueur, les valeurs legacy sont ignorées, même malformées.
- **D11 — Diagnostics et issue ambiguë.** Conserver les erreurs publiques statiques et assainies. Ajouter en interne une phase d’échec, un flag `outcome_unknown` et un code SMTP uniquement numérique ; ne jamais exposer la réponse brute. Ne pas invalider/retryer cross-IP après DATA ou une issue ambiguë. Mapper les codes et tester la non-fuite ainsi qu’un serveur bloqué après DATA. **Arbitrage utilisateur du 2026-12-29 :** conserver le builder haut niveau lettre imposé par D6. Comme son API ne expose pas MAIL/RCPT/DATA, ne pas inventer une phase : utiliser `Unknown` et `outcome_unknown=true` lorsque l’issue n’est pas certaine ; les phases DNS/build/STARTTLS restent tracées lorsqu’elles sont certaines. Aucun retry cross-IP. La promesse d’une phase DATA précise est donc explicitement assouplie, pas la politique de non-retry.
- **D12 — FROM canonique.** Stocker uniquement une addr-spec canonical, sans display name. À la frontière admin/import, parser une `Mailbox`, refuser `Name <a@example.com>` et utiliser `Mailbox.email` comme valeur unique pour test SMTP, transport et `ORGANIZER:mailto:`. FROM vide est refusé pour configurer SMTP ; une absence de settings reste autorisée et suit D9.
- **D13 — Effacements explicites et activation.** `clear-auth` efface password **et username**, conserve host/port/FROM/allow_private et active un snapshot no-auth avec `delivery_verified=false` (e-mails en attente d’un nouveau test). `clear` supprime toute la ligne et active le snapshot non configuré. Les deux partagent le mutex de D8, préservent/posent le marqueur anti-réimport dans la même transaction, ne déclenchent aucun envoi et ne requièrent pas l’ancienne clé. GET `/admin/smtp` affiche les statuts d’import et de vérification assainis.

## Evidence

- `.planning/ROADMAP.md` phase 8 et `.planning/REQUIREMENTS.md` MAIL-04/05/06, SEC-04.
- `src/config.rs:208-215,733-736` : le `u16` typé actuel peut faire échouer la désérialisation avant l’import ; d’où le loader brut D10.
- `src/main.rs:96-139`, `src/lib.rs:34-41` et `src/http/mod.rs:45` : boot et `Arc` transport actuellement figés ; l’import doit rejoindre la séquence partagée.
- `src/email/transport.rs` : STARTTLS/rustls et erreurs assainies, mais pas encore de phase/outcome interne ni de deadline globale.
- `lettre 0.11.26` : `builder_dangerous` défaut `Tls::None`/port 25 ; il faut configurer explicitement port, timeout et `Tls::Required`. `TlsParameters::new` utilise les roots publics ; les certificats éphémères de test doivent être ajoutés avec le builder.
- `src/calendar/ssrf.rs:157-186` : `resolve_and_check(..., true)` retourne toutes les adresses avant filtrage, trop large pour D5 ; `resolve_and_check(..., false)` retourne toutefois le `Vec<IpAddr>` nécessaire au pinning.
- `src/db/outbox.rs:317-329` : une seule limite partagée peut affamer une catégorie ; D9 impose des quotas et des tests dans les deux états.
- `src/email/drain.rs` et `tests/notifications.rs:123-585` : claim avant envoi et neuf call sites `drain_once` à migrer, en plus des suites déjà identifiées.
- `src/calendar/saga.rs:166-170` et `src/ics.rs:324-360` : FROM devient `ORGANIZER:mailto:` brut ; une display name produirait un ICS invalide, d’où D12. FROM vide omet déjà ORGANIZER avec warning.
- `src/crypto.rs`, `migrations/0012_branding.sql`, `migrations/0014_app_meta.sql` : primitives crypto, singleton et marqueurs réutilisables sans changer CalDAV.
- `src/http/admin/calendars.rs` : auth, CSRF et password blanc = conservation.
- Revue indépendante, round 1 : loader legacy, largeur `allow_private`, atomicité, cut-over, TLS/deadline, famine outbox, issue ambiguë, effacement et FROM.
- Revue indépendante, round 2 : portée de D7, activation/concurrence des effacements, récupération de clé, IPv4-mapped IPv6 et DNS bloquant. Corrections intégrées : import non vérifié, snapshots d’effacement, clé requise seulement pour nouveau ciphertext, normalisation mapped et `spawn_blocking` dans la deadline.
- Baseline avant phase 8 : fmt, Clippy `-D warnings` et **598 tests réussis / 0 échec**.

## Open questions

Aucune question produit bloquante. Le plan doit encore préciser et tester :

1. Le parsing brut exact des `config::Value`, les statuts assainis et le no-op marqué d’une configuration vide.
2. Les ranges LAN explicites de D5, le cache des IP validées et son invalidation sans retry ambigu.
3. Les points d’injection de faute dans la transaction settings+marqueur et le swap RAM, y compris crash après commit.
4. Les quotas dynamiques 25/25 et le remplissage du reliquat dans les deux états SMTP.
5. Les identifiants et le serveur SMTP réels de staging, fournis uniquement au moment de la vérification et jamais écrits dans les artefacts.

## Limites résiduelles acceptées et à documenter

- Les imports legacy et `clear-auth` laissent les e-mails pending jusqu’à un test admin réussi ; le backlog peut grandir pendant cette pause.
- `delivery_verified=true` est une preuve ponctuelle, pas une garantie continue : les futurs échecs DNS, credentials ou serveur reprennent le retry/dead-letter normal.
- Après commit DB avant swap RAM, la récupération nécessite un restart/reload ; un drain déjà en cours peut terminer sur l’ancien snapshot.
- Une rotation/perte de clé peut exiger un remplacement avec nonblank password ; les snapshots déjà construits conservent leurs credentials jusqu’à remplacement ou restart.
- L’interdiction de retry cross-IP ne prouve pas la non-délivrance : un retry outbox ultérieur peut dupliquer un message accepté avant un timeout ou une coupure.
- Un resolver DNS detached peut consommer des ressources après la deadline, sans effet pin/connect/send.
- Le loader tolérant couvre les valeurs SMTP malformées, pas un TOML syntaxiquement invalide ni une configuration core invalide, qui peuvent toujours abort le boot.
- La production ne fait confiance qu’aux roots publiques ; les relais LAN avec CA privée/self-signed nécessitent une configuration de trust séparément approuvée.
- Les fichiers TOML/env, anciennes sauvegardes et anciens checkpoints restent hors de la garantie DB/WAL ; suppression et rotation restent nécessaires.

## Non-goals

- Pas de comptes SMTP multiples, TLS implicite :465, SMTP plaintext, display name FROM ou changement de templates.
- Aucun envoi inline pour les réservations ; exception D2 limitée au test admin.
- Aucun accès metadata/link-local/multicast/reserved même avec `allow_private=true`.
- Aucun changement du format crypto CalDAV, de ses variables ou de ses blobs.
- Pas de refactor build sans rapport, de commit, push, déploiement ou release avant approbation du plan.

## Prochaine étape

Le `PLAN.md` révisé intègre D1–D13 et les limites résiduelles ; trois revues indépendantes ont été effectuées, la dernière sans blocage. Soumettre ce plan à approbation explicite avant toute modification de code.
