# Phase 8 — Runbook de staging rejouable

Ce runbook permet à un agent local de reprendre le déploiement et les vérifications SMTP sans reconstruire le contexte à partir d’une conversation. Il utilise exclusivement des **placeholders**. Ne committez jamais les valeurs remplacées.

**Convention d’exécution :** les blocs contenant `ssh -i` sont lancés depuis la machine locale. Tous les autres blocs sont lancés **dans le shell distant** ouvert sur `SSH_USER@STAGING_HOST`, jamais sur la machine locale. Dans ce shell distant, initialiser explicitement `REMOTE_WORK` avec le chemin distant choisi et vérifier `pwd`/`hostname` avant toute commande. Ne pas présumer qu’une variable exportée localement existe dans un nouveau shell SSH.

## État au moment de la création de la branche

- Gate local : fmt/Clippy verts, **685 passed / 0 failed / 0 ignored**, revues indépendantes sans blocker.
- Déploiement staging autorisé et effectué : binaire musl statique, service public actif, `/admin/smtp` présent, clé SMTP observée `root:root 0600` avec credential `bookie-smtp-key`.
- Instance jetable séparée autorisée et utilisée pour ne pas toucher à la DB publique.
- Import legacy réel prouvé : `imported_unverified`, `delivery_verified=0`, marqueur présent, outbox vide.
- Test admin réel prouvé : e-mail auto-adressé reçu par l’utilisateur, `delivery_verified=1`, runtime `verified`.
- Scans du password legacy : absent de la DB, du WAL, du SHM, du journal et du HTML après import puis après test-save.
- Restent notamment : suppression du legacy en clair + restart de persistance, validations publiques complémentaires, effacements explicitement autorisés, quotas sur backlog réel et panic post-commit réel (`NOT RUN`).

Le verdict de phase reste **`human_needed`** tant que les preuves requises ne sont pas toutes closes.

## Règles de sécurité non négociables

1. Ne jamais écrire de mot de passe SMTP/admin, clé privée, hash admin, réponse SMTP brute ou config sensible dans Git, les artefacts, le HTML, les logs ou cette procédure.
2. Les secrets sont saisis manuellement par l’utilisateur dans le navigateur ou dans des fichiers root-only sur la cible. Ne pas les demander dans le chat.
3. Ne jamais copier une DB/outbox réelle dans un smoke test. Utiliser une DB neuve pour éviter tout envoi involontaire.
4. Ne pas réinitialiser une DB, supprimer un marqueur, écraser une config legacy ou une clé, exécuter `clear`/`clear-auth`, restaurer un backup ou supprimer une instance sans autorisation explicite et périmétrée.
5. Conserver le default-deny réseau. Autoriser seulement les IP/CIDR SMTP nécessaires, jamais `/0`.
6. Un restart prouve le rechargement de l’état commité, **pas** un panic réel post-commit/pre-swap.
7. Ne pas afficher les lignes `Environment=` d’une unité existante : elles peuvent contenir des secrets. Les préserver sans les lire lors des éditions.

## Paramètres à fournir hors artefacts

```text
STAGING_HOST=<hôte public du staging>
SSH_USER=<utilisateur SSH avec sudo>
SSH_KEY=<chemin local de la clé privée de l_operator>
SMTP_HOST=<host SMTP fourni par l’utilisateur>
SMTP_CIDR=<IP ou plage exacte fournie/résolue>
FROM=<adresse canonique local@domaine>
WORKTREE=<chemin du checkout Phase 8>
REMOTE_WORK=<répertoire temporaire distant>
```

Le FROM canonique est une addr-spec comme `user@example.com`, sans `Name <...>`, chevrons ou commentaires. Le test admin s’auto-adresse à cette adresse : l’utilisateur doit pouvoir consulter sa boîte.

## 1. Préparer l’accès et inspecter avant de modifier

Autoriser uniquement la **clé publique** de l’operator dans `~/.ssh/authorized_keys` de `SSH_USER`, avec répertoire `0700` et fichier `0600`. Ne jamais transférer la clé privée.

```bash
ssh -i "$SSH_KEY" -o IdentitiesOnly=yes "$SSH_USER@$STAGING_HOST" '
  id
  sudo -n true
  systemctl list-unit-files | grep -i bookie
  sudo ss -ltnp
  sudo docker ps --format "{{.Names}}\t{{.Image}}\t{{.Ports}}" 2>/dev/null || true
'
```

Identifier le vrai service, le port derrière nginx, le binaire actif, les répertoires de config/data et le mode de liaison. Ne pas supposer que le service s’appelle `bookie.service` ni que le binaire est dans `/usr/local/bin/bookie`.

Vérifier la compatibilité du binaire : une build glibc locale peut être incompatible avec une cible plus ancienne. Pour une cible statique existante, produire une build musl statique sur une machine compatible.

## 2. Compiler et vérifier le binaire

Exemple sur une cible Ubuntu avec Rust et musl installés après approbation :

```bash
# Dans le shell DISTANT, après avoir vérifié hostname et initialisé REMOTE_WORK :
export REMOTE_WORK=/var/tmp/bookie-phase8-replay  # adapter ce chemin distant
test -n "$REMOTE_WORK"
set -e
. "$HOME/.cargo/env"
cd "$REMOTE_WORK/src"
export CARGO_TERM_COLOR=never CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0
export CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
export CC_x86_64_unknown_linux_musl=musl-gcc
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc
export RUSTFLAGS="-Cllvm-args=-threads=1 -Clink-arg=-Wl,--no-keep-memory"
cargo build --locked --release --target x86_64-unknown-linux-musl
bin="$REMOTE_WORK/src/target/x86_64-unknown-linux-musl/release/bookie"
file "$bin"
ldd "$bin" 2>&1 || true
sha256sum "$bin"
```

Copier le source avec `rsync` en excluant au minimum `.git/`, `target/`, `.planning/`, `config.toml`, `.env`, `*.key`, les DB/WAL/SHM et les logs. Scanner le worktree avant copie.

Attendus : `statically linked` ou `static-pie linked`, `not a dynamic executable`, SHA-256 et taille consignés sans secret.

## 3. Smoke test isolé obligatoire

Utiliser `config.example.toml` dont les sections CalDAV/SMTP réelles sont commentées, une **DB vide**, un port local libre et une `base_url` locale. Ne jamais utiliser une copie de la DB active. Le garde ci-dessous refuse tout répertoire smoke préexistant, y compris une DB/WAL/SHM résiduelle ; ne le contournez pas sans approbation.

```bash
# Dans le shell DISTANT : set -e rend les gardes fail-closed même dans un nouveau shell.
set -e
test ! -e "$REMOTE_WORK/smoke"
install -d -m 700 "$REMOTE_WORK/smoke"
test ! -e "$REMOTE_WORK/smoke/smoke.db"
BOOKIE__SERVER__BIND_ADDR=127.0.0.1:13003 \
BOOKIE__SERVER__BASE_URL=http://127.0.0.1:13003 \
BOOKIE__SERVER__DB_PATH="$REMOTE_WORK/smoke/smoke.db" \
  "$REMOTE_WORK/src/target/x86_64-unknown-linux-musl/release/bookie" \
  serve --config "$REMOTE_WORK/src/config.example.toml"
```

Dans un second shell :

```bash
curl -fsS http://127.0.0.1:13003/healthz
curl -sS -o /dev/null -w '%{http_code}\n' http://127.0.0.1:13003/admin/smtp
```

Attendus : health `ok` et route SMTP présente (typiquement `303` vers login sans session). Arrêter le processus smoke et supprimer ses artefacts temporaires.

## 4. Sauvegarder puis déployer avec rollback

1. Installer le nouveau binaire sous un **nouveau nom**, en conservant l’ancien.
2. Prévoir une courte interruption approuvée.
3. Arrêter le service et créer un backup root `0700` contenant l’unité, l’ancien binaire, `/etc` de l’instance et les DB/WAL/SHM arrêtés.
4. Générer la clé SMTP directement sur la cible, sans afficher son contenu. **Ne jamais écraser une clé existante** : si le fichier existe, le réutiliser après validation ou suivre une procédure de rotation explicitement approuvée avec backup ; une nouvelle clé rendrait l’ancien ciphertext indéchiffrable.

```bash
# Dans le shell DISTANT : refuse toute clé préexistante.
sudo bash -c 'set -e; key=/etc/bookie-staging/smtp.key; if [ -e "$key" ]; then echo "refusing to overwrite existing SMTP key" >&2; exit 1; fi; umask 077; dd if=/dev/urandom of="$key" bs=32 count=1 status=none'
sudo chown root:root /etc/bookie-staging/smtp.key
sudo chmod 600 /etc/bookie-staging/smtp.key
stat -c '%s bytes %a %U:%G' /etc/bookie-staging/smtp.key
```

Attendu : 32 octets (ou 64 caractères hexadécimaux si ce format est choisi), `root:root 0600`.

5. Ajouter sans réécrire les autres lignes :

```ini
LoadCredential=bookie-smtp-key:/etc/bookie-staging/smtp.key
```

6. Remplacer seulement `ExecStart` par le nouveau binaire, puis :

```bash
sudo systemctl daemon-reload
sudo systemctl start <SERVICE_PUBLIC>
```

7. Vérifier service actif, executable `/proc/<pid>/exe`, health local/public et `/admin/smtp`.

En cas d’échec, restaurer l’unité et relancer l’ancien binaire si possible. **Ne pas restaurer automatiquement la DB** : toute restauration destructive demande une décision séparée. Conserver le backup root-only.

## 5. Autoriser seulement le réseau SMTP nécessaire

Résoudre toutes les adresses du host fourni par l’utilisateur :

```bash
getent ahosts "$SMTP_HOST"
```

Dans chaque unité concernée, conserver :

```ini
IPAddressDeny=any
IPAddressAllow=localhost
```

Ajouter une ligne par IP retournée : `/32` pour une IPv4 unique, `/128` pour une IPv6 unique, ou le CIDR exact approuvé par l’utilisateur. Ne pas utiliser `/0`. Ne pas consignier les IP dans les artefacts si l’utilisateur les considère sensibles.

```bash
sudo systemctl daemon-reload
sudo systemctl restart <SERVICE_PUBLIC>
```

Ne pas démarrer une instance d’import séparée avant que sa config legacy et ses règles réseau soient validées.

## 6. Compte admin : ne jamais improviser

Utiliser de préférence le compte existant fourni manuellement par l’utilisateur. Ne pas lire son fichier de mot de passe pour l’afficher.

Un remplacement du compte admin unique par un compte temporaire nécessite un **accord explicite séparé**. Dans ce cas :

- générer username/password sur la cible avec un RNG OS ;
- hasher avec `bookie hash-password` via stdin, jamais en argument de processus ;
- modifier seulement `[admin]` sans afficher le reste de la config ;
- conserver le password uniquement dans un fichier root `0600` que l’utilisateur lit lui-même ;
- sauvegarder l’ancienne config et prévoir un rollback ;
- ne jamais mettre ces identifiants dans Git ou le chat.

Vérifier le login via l’URL publique HTTPS. Un test en HTTP local peut échouer si `base_url` est HTTPS, car le cookie admin est alors `Secure`.

## 7. Instance d’import séparée, sans toucher à la DB publique

Créer une instance jetable avec :

- port local distinct, par exemple `127.0.0.1:13003` ;
- service et répertoires de config/data distincts ;
- DB neuve ;
- même binaire Phase 8 et credential SMTP ;
- notifications automatiques désactivées ;
- default-deny + localhost + CIDR SMTP ;
- service **inactif et désactivé** jusqu’à validation.

Ajouter la vraie section `[smtp]` manuellement **avant le premier boot**. Ne pas ajouter de legacy à l’instance publique si son marqueur d’import vide est déjà posé.

Démarrer une seule fois, puis vérifier sans afficher les valeurs :

- `smtp_import_status=imported_unverified` ;
- `smtp_runtime_status=unverified` ;
- `delivery_verified=0` ;
- marqueur `smtp_legacy_imported` présent ;
- ciphertext présent ;
- `email_outbox` vide ;
- password legacy absent de DB/WAL/SHM/journal/HTML.

## 8. Test admin réel manuel

Ouvrir un tunnel avec la clé de l’operator :

```bash
ssh -i "$SSH_KEY" -o IdentitiesOnly=yes -o ExitOnForwardFailure=yes \
  -N -L 13003:127.0.0.1:13003 "$SSH_USER@$STAGING_HOST"
```

Avec `-N`, une commande qui fonctionne est silencieuse et ne rend pas la main. Ouvrir ensuite `http://127.0.0.1:13003/admin/smtp` et se connecter avec le compte prévu.

1. Vérifier les champs legacy préremplis.
2. Laisser le password **vide** pour conserver le secret importé.
3. Cliquer une fois sur **Tester et enregistrer** et attendre jusqu’à 30 s.
4. Vérifier dans la boîte du FROM la réception du sujet `Bookie SMTP configuration test`.
5. Ne pas cliquer sur `clear` ou `clear-auth` sans autorisation.

Consigner seulement le résultat assaini et `réception=oui/non`. Vérifier ensuite `delivery_verified=1`, le runtime `verified`, le ciphertext et les scans DB/WAL/SHM/journal/HTML.

## 9. Supprimer le legacy et prouver la persistance

**Obtenir un accord explicite séparé avant d’écraser la config legacy ou de redémarrer.** La réception réussie seule ne suffit pas à autoriser cette modification destructive. Après cet accord et la réception réussie, remplacer la vraie section legacy par un fixture **non secret et volontairement malformé** :

```toml
[smtp]
host = "invalid"
port = "not-a-port"
username = ""
password = ""
from = "invalid"
allow_private = "invalid"
```

Redémarrer l’instance séparée. Le marqueur doit faire ignorer ce legacy invalide. Vérifier que :

- le service reste actif et health `ok` ;
- le runtime reste `verified` ;
- settings et ciphertext sont inchangés ;
- aucun réimport n’a lieu ;
- le password reste absent du HTML et des artefacts.

Les anciens backups peuvent encore contenir des secrets. Les conserver root-only et ne les supprimer qu’une fois la politique de rétention approuvée. Rotatez le secret fournisseur s’il a pu être exposé.

## 10. Vérifications restantes et nettoyage

Ne marquer comme exécuté que ce qui a réellement été observé :

- échec candidat sans remplacement de l’ancien compte ;
- test-save sur l’instance publique ;
- `clear-auth` puis `clear`, uniquement avec autorisation destructive explicite ;
- redémarrages et absence de réimport ;
- quotas 25/25 et reliquat sur un backlog jetable réel ;
- réservation dont l’e-mail part par l’outbox ;
- panic post-commit/pre-swap : **NOT RUN** sans hook explicitement approuvé.

Ne supprimer l’instance jetable, ses fichiers, ses clés SSH temporaires ou les backups qu’après accord. Restaurer le compte admin initial si cela a été convenu.

## Format minimal de preuve

```text
Étape :
Résultat : PASS / FAIL / NOT RUN
Preuve non sensible :
Limite :
Action restante :
```

Ne jamais transformer un skip, une redirection de login, un restart ou une réception supposée en preuve de livraison. La réception réelle doit être confirmée par l’utilisateur dans la boîte du FROM.
