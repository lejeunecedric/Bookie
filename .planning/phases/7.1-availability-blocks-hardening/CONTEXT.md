# Phase 7.1 (INSERTED) — Availability Blocks Hardening : CONTEXT

**Source :** GitHub issue #2 — https://github.com/lejeunecedric/Bookie/issues/2 (label `bug`, ouverte le 2026-12-29)
**Statut :** D1, D2 et D3 **tranchées** (2026-12-29) ; plan-phase à rédiger.
**Blocage :** cette phase **bloque toute release** tant que les cas ne sont pas traités et vérifiés (exigence explicite de l'issue).

## Contexte

Revue de code du lot REQ-A1..A3 (gestion des jours disponibles et des plages de dates bloquées, branche `vibe/admin-availability-46de14`, mergée dans `main` via PR#1 le 2026-12-29). L'issue relève plusieurs cas susceptibles de **rouvrir des créneaux** ou de rendre des exceptions **impossibles à gérer**, et demande de ne pas considérer ce code prêt pour la production tant qu'ils ne sont pas traités et vérifiés.

## Cas à couvrir (repris de l'issue #2)

1. **Persistance des blocages globaux** : au démarrage, `seed_date_overrides` supprime les exceptions globales avant de charger celles du fichier de configuration ; les blocages globaux créés dans l'administration peuvent donc disparaître au redémarrage.
2. **Priorité des blocages** : une exception personnalisée propre à un événement est actuellement prioritaire sur une exception globale pour la même date. Un blocage global peut ainsi laisser des créneaux ouverts pour cet événement.
3. **Semaine vide et héritage** : supprimer toutes les règles d'un événement est interprété par les parcours de réservation comme un héritage des horaires globaux, ce qui peut rouvrir des créneaux au lieu de rendre l'événement indisponible.
4. **Préservation des horaires existants** : le formulaire choisit un seul couple d'horaires et le réapplique à tous les jours cochés ; un enregistrement peut modifier silencieusement des horaires différents selon le jour ou supprimer des plages multiples.
5. **Exceptions existantes** : les anciennes exceptions sans `block_id` sont exclues de la nouvelle liste. Elles peuvent continuer à agir sur les disponibilités sans être visibles ou supprimables dans cette interface ; les exceptions personnalisées doivent également rester gérables.
6. **Persistance des horaires hebdomadaires** : les seeders peuvent remplacer au redémarrage les règles globales et celles des événements définis dans la configuration, y compris après une modification dans l'administration.

Correspondance avec les exigences : cas 1+6 → **AVAIL-06**, cas 2 → **AVAIL-07**, cas 3 → **AVAIL-08**, cas 4 → **AVAIL-09**, cas 5 → **AVAIL-10**.

## Décisions

- **D1 — Propriété des données : TRANCHÉE (2026-12-29, utilisateur).** L'administration prime sur le fichier de configuration : les règles et blocages modifiés dans l'admin ne doivent pas être écrasés par les seeders au redémarrage. Constats code à traiter en plan-phase : `seed_availability` (models.rs:615) supprime puis ré-insère toutes les règles hebdo globales depuis la config à chaque boot ; `seed_event_types` (models.rs:525) écrase les lignes d'événements définis dans la config (champs, `active = 1` forcé) et leurs règles hebdo ; `seed_date_overrides` (models.rs:633) supprime puis ré-insère toutes les exceptions globales (y compris les blocs admin avec `block_id`). Stratégie d'implémentation (seed au premier boot uniquement / marqueur d'origine config vs admin / config en bootstrap read-only) et migration des lignes d'origine inconnue : à choisir en plan-phase.
- **D2 — Héritage vs indisponibilité : TRANCHÉE (2026-12-29, utilisateur).** L'héritage est conservé : un événement sans aucune règle hebdo propre hérite des horaires globaux (comportement actuel : public.rs:1775-1778 et service.rs:127-129 — règles de l'événement si elles existent, sinon règles globales ; pas de fusion jour par jour). Conséquence à traiter en plan-phase : « semaine vide » ne peut pas exprimer une indisponibilité explicite ; pistes à examiner : désactivation du type d'événement (colonne `active` — attention, `seed_event_types` force `active = 1` au boot pour les événements définis dans la config, interaction avec D1) ou blocage de toutes les dates.
- **D3 — Règles de priorité : TRANCHÉE (2026-12-29, utilisateur).** **(1) `blocked` prime sur `custom` (tout scope) ; (2) à kind égal, l'exception d'événement prime sur la globale.** Voir section « Analyse D3 » pour le détail et les résultats par combinaison.

## Analyse D3 (2026-12-29, code relu)

- **Point de fusion unique** : `models::date_overrides_for_event` (models.rs:386) — utilisé à la fois par l'affichage (public.rs:1780) et la soumission de réservation (service.rs:132). Règle actuelle : la ligne d'événement écrase toujours la ligne globale pour une même date (fusion par ordre d'insertion) ; doublons de même scope : première ligne gagnante (arbitraire).
- **Engine** : `windows_for_day` (engine.rs:47) applique l'override fusionné — `Blocked` ferme le jour, `Custom` remplace les horaires.
- **Comportement actuel constaté dans le code** : global `blocked` + événement `custom` → le custom de l'événement gagne → **créneaux ouverts malgré le blocage global** (cas 2 de l'issue, confirmé dans le code) ; global `custom` + événement `blocked` → jour fermé ; custom/custom → l'événement gagne ; blocked/blocked → jour fermé.
- **Règle déterministe validée (D3, 2026-12-29)** : **(1) `blocked` prime sur `custom` ; (2) à kind égal, l'exception d'événement prime sur la globale.** Résultats : tout blocage (global ou événement) ferme le jour pour tous ; custom/custom → horaires de l'événement ; blocked/blocked → jour fermé. Doublons intra-scope : `blocked` prime sur `custom` de façon déterministe ; custom/custom de même scope (legacy uniquement, l'UI n'en crée plus depuis REQ-A2) : règle à fixer en plan-phase (p. ex. ligne la plus récente).
- **Surface d'implémentation** : la fonction de fusion unique + le troubleshooter admin (troubleshoot.rs lit les overrides séparément — à aligner, à vérifier en plan-phase) ; tests des 4 combinaisons à l'affichage ET à la soumission.

## Critères d'acceptation (repris de l'issue #2)

- [ ] Les règles et blocages créés ou modifiés dans l'administration restent conformes à la politique retenue après redémarrage, sans suppression silencieuse de données existantes.
- [ ] Un blocage global empêche l'affichage **et** la réservation de créneaux, y compris en présence d'une exception personnalisée par événement, selon les règles de priorité validées.
- [ ] Héritage et indisponibilité explicite sont distincts et vérifiés à l'affichage comme à la soumission d'une réservation.
- [ ] Enregistrer une semaine existante ne modifie pas silencieusement des horaires hétérogènes ni ne supprime des plages multiples.
- [ ] Les exceptions antérieures à la migration restent visibles et gérables, sans perte de données ; les horaires personnalisés restent pris en charge.
- [ ] Tests de non-régression couvrant redémarrage, migration de données existantes, horaires mixtes et multiples, blocages chevauchants et parcours complet de réservation. Vérifier les résultats sur l'exact commit destiné au déploiement.

## Preuves et précautions

- Les cas proviennent d'une **revue statique** : les reproduire sur des données de test et préciser les cas effectivement observés avant de corriger (TDD : test RED reproductible par cas).
- Un **correctif local partiel** pour la priorité des blocages globaux a été testé par l'utilisateur mais n'est **ni intégré ni déployé, ni présent sur GitHub** — ne pas supposer son contenu ; le récupérer et le revoir avec l'utilisateur avant de réimplémenter quoi que ce soit.
- Le lot REQ-A1..A3 a été validé en navigateur sur l'environnement de staging de l'utilisateur le 2026-12-29 ; cette validation ne couvrait pas les cas de l'issue #2.

## Hors périmètre

- Pas de refonte de l'engine de disponibilités au-delà de ce que les décisions D1–D3 exigent ; le contrat `CalendarProvider` / engine reste inchangé sauf décision contraire documentée.
- Pas de release ni de déploiement pendant cette phase (contrainte de session : accord explicite requis).

## Prochaine étape

1. Récupérer le correctif local partiel mentionné dans l'issue (non présent sur GitHub — à partager par l'utilisateur) et le revoir.
2. Rédiger le plan de la phase 7.1 (plan-phase) : stratégie de seeding D1, traitement des exceptions legacy (AVAIL-10), sauvegarde de semaine (AVAIL-09), priorité D3 validée, tests TDD par cas, puis exécution et vérification sur le commit exact destiné au déploiement.
3. Fermer l'issue #2 via la PR de la phase avec `Closes #2`.
