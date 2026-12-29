# Quick Task: Screenshots et logo dans le README

**Date :** 2026-12-29
**Statut :** COMPLETE
**Type :** docs (README + assets visuels) — aucun code.

## Objectif

- Ajouter des captures d'écran au README : page publique de réservation (`docs/screenshots/booking-page.png`) et dashboard admin (`docs/screenshots/admin-dashboard.png`), fournies par l'utilisateur.
- Ajouter le logo Bookie de l'interface admin en tête du README : `docs/logo.svg`, extrait **à l'identique** du SVG inline `admin-brand-mark` de `templates/admin/base.html` (icône calendrier, accent par défaut `#2563eb` ; les instances peuvent configurer un autre accent, D-06).
- Mettre à jour la puce « Set the rules for each meeting type » pour refléter l'UI livrée (cases par jour + blocs « unavailable » par plage de dates).

## Vérifications

- Release : le tag `v0.2.1` n'a **pas** de release GitHub (seule v0.2.0 publie le binaire `bookie-0.2.0-x86_64`) — la référence release du README reste donc exacte, inchangée.
- Chemins des images relatifs au README (`docs/screenshots/…`, `docs/logo.svg`) valides dans le dépôt.
- Docs uniquement : pas de gate Rust nécessaire ; `git status` limité aux fichiers du lot.
- Note : `STATE.md` n'est pas modifié sur cette branche pour éviter un conflit avec la PR#3 (intégration issue #2) qui le modifie aussi ; la mise à jour d'état suivra au prochain lot.
