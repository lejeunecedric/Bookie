---
status: complete
---
# Summary — Screenshots et logo dans le README

**Date :** 2026-12-29 — docs uniquement, aucun code.

- `README.md` : nouvelle section **Screenshots** (page publique de réservation + dashboard admin, avec textes alternatifs) ; **logo Bookie centré tout en haut** (`docs/logo.svg`, largeur 96) ; refonte de la présentation : section **Why Bookie** (tableau de synthèse : self-hosted, CalDAV-native, honest availability, private by design) et section **Features** (tableau à 10 lignes avec icônes, à jour de toutes les fonctionnalités livrées : booking, self-service, race-proof, disponibilités réelles avec cases par jour + blocs, write-back, email/outbox, dashboard admin, i18n/branding, vidéo, opérations). L'ancienne liste « What you can do » est remplacée par ces deux sections.
- `docs/screenshots/booking-page.png` (662×790) et `docs/screenshots/admin-dashboard.png` (1204×932) : captures fournies par l'utilisateur.
- `docs/logo.svg` : brand mark admin extrait à l'identique de `templates/admin/base.html` (`admin-brand-mark`), stroke `#2563eb` (accent par défaut, configurable D-06).
- Release : vérifié via `gh release view` — le tag `v0.2.1` n'a pas de release GitHub ; seule v0.2.0 publie le binaire. La référence release du README est donc conservée telle quelle.
- `.planning/quick/261229-readme-screenshots/{PLAN,SUMMARY}.md` : présent lot.

## Vérification

Docs uniquement : chemins d'images validés dans le dépôt, `git status` limité aux fichiers du lot. Rendu à contrôler visuellement sur GitHub après merge (largeur du logo, dimension de la capture portrait limitée à 420 px via HTML).

## Prochaine action

Revue de la PR puis merge ; mise à jour de `STATE.md` au prochain lot (éviter le conflit avec la PR#3 qui modifie aussi STATE.md).
