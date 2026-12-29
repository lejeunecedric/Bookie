# Vérification — protection du secret CalDAV

Document borné : il résume uniquement les vérifications réellement exécutées, sans extension de portée.

## Vérifications effectuées

Sur une copie isolée sur un poste de dev (répertoire temporaire dédié), dont les SHA des fichiers modifiés correspondaient à ceux du worktree :

- `cargo fmt --check` — succès.
- `cargo clippy --locked --all-targets -- -D warnings` — succès.
- `cargo test --locked --no-fail-fast --quiet` — succès, avec `BOOKIE_CALDAV_KEY_FILE` pointant vers une clé synthétique aléatoire.
- `env -u BOOKIE_CALDAV_KEY_FILE -u CREDENTIALS_DIRECTORY cargo test --locked --test caldav_boot_security --quiet` — succès 1/1.

Sur la copie précédente :

- `caldav_at_rest` a vérifié l'absence du mot de passe fictif en clair dans la base de données et dans le WAL.

## Périmètre explicitement non validé

Ce document ne prétend pas valider :

- les sauvegardes historiques ;
- la migration des données existantes ;
- SMTP réel ;
- agenda réel ;
- le déploiement.

## Points encore ouverts

- Revue de sécurité : ouverte.
- Intégration CI/CD : ouverte.
- Aucune release publiée.
