# Quick Task: Admin disponibilités — cases à cocher par jour + blocs « non disponible »

**Date du plan :** 2026-12-29
**Demande :** refonte du formulaire de disponibilités admin (page `/admin/availability`)
**Branche de travail :** `feature/messages-langues` (worktree `Bookie-langues`)
**Déployé en prod :** après validation, nouvelle release ≥ v0.2.0

## État actuel (constaté dans le code)

- `src/http/admin/availability.rs` : une ligne hebdo par POST
  (`POST /admin/availability/weekly`, `WeeklyForm` = scope + day + start + end),
  et un POST séparé pour les exceptions
  (`POST /admin/availability/overrides`, `OverrideForm` = scope + date + kind
  blocked|custom + heures optionnelles) vers la table `date_overrides`.
- `templates/admin/availability.html` : formulaire « Add or update a day »
  (sélecteur de jour unique + heures) et bloc « overrides » avec sélecteur
  `ov-kind` blocked/custom (ligne 91).

## Exigences (demande explicite)

- **REQ-A1 — Sélection des jours par cases à cocher.**
  Le formulaire hebdomadaire devient un ensemble de 7 cases à cocher
  (lundi → dimanche, samedi et dimanche inclus) avec une paire d'heures
  commune (début/fin). Cocher un jour crée/met à jour sa règle ; décocher
  supprime la règle de ce jour. Un seul POST sauvegarde l'ensemble.
- **REQ-A2 — Suppression des menus obsolètes.**
  Retirer de la page le formulaire « Add or update a day » (jour unique) et
  le bloc « date override » (sélecteur kind blocked/custom + date + heures
  custom). Les routes devenues sans écran (`/admin/availability/weekly` en
  POST jour-unique, `/admin/availability/overrides`) sont retirées du routeur
  en même temps que leurs formulaires.
- **REQ-A3 — Blocs « non disponible » par plage de dates.**
  Nouvelle section « Non disponible » : formulaire d'ajout d'un bloc avec
  jour de début et jour de fin (champs `date`, `YYYY-MM-DD`), liste des blocs
  existants (groupés par bloc), suppression individuelle. Stockage :
  **migration 0013** — `ALTER TABLE date_overrides ADD COLUMN block_id TEXT`
  (nullable, sans effet sur l'engine) ; une plage est enregistrée comme une
  ligne `date_overrides` (kind = `blocked`) **par jour couvert**, toutes
  partagées entre elles par un même `block_id` généré à la création ; la
  suppression d'un bloc supprime ses lignes par `block_id` (les blocs qui se
  chevauchent restent intacts). Une plage vide (fin < début) est refusée avec
  une erreur localisée. Le scope (évènement) est conservé comme aujourd'hui.

## Hors périmètre

- Les heures custom par date (kind = `custom`) : retirées de l'UI ; les lignes
  existantes en base restent lisibles par l'engine (aucune migration).
- Le modèle de règles hebdo par événement (scope) reste inchangé.

## Tâches

- [ ] **T1 (RED)** Tests d'abord : `tests/dashboard_crud.rs` (ou nouveau
      `tests/availability_admin.rs`) — un POST hebdo multi-jours crée/met à
      jour/supprime les règles cochées ; une plage « non disponible » crée
      N lignes blocked ; plage inversée → erreur ; les routes supprimées
      répondent 404.
- [ ] **T2** Implémentation : handler `save_weekly` multi-jours (checkboxes
      `days[]` + start/end uniques), handler bloc de dates avec expansion de
      plage, retrait des routes/formulaires obsolètes, template refondu.
- [ ] **T3** Validation : fmt/clippy/tests sur z2mini, suites ciblées sur le
      NUC, puis vérification manuelle de la page en admin sur la prod.
- [ ] **T4** Release et déploiement (même chaîne que v0.2.0).

## Limites

- Délégation Vibe par lots d'un fichier ; vérification indépendante de chaque
  lot (arrêts fréquents à turn_limit).
- Aucun accès aux secrets ; la prod n'est modifiée qu'après validation
  complète et accord de déploiement.
