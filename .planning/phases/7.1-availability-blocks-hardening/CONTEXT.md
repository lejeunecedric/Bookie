# Phase 7.1 (INSERTED) — Availability Blocks Hardening : CONTEXT

**Source :** GitHub issue #2 — https://github.com/lejeunecedric/Bookie/issues/2 (label `bug`, ouverte le 2026-12-29)
**Statut :** en discussion — 3 décisions ouvertes à trancher avec l'utilisateur avant plan-phase.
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

## Décisions à prendre (ouvertes — à trancher avec l'utilisateur)

- **D1 — Propriété des données :** définir la priorité entre les modifications faites dans l'administration et les changements ultérieurs du fichier de configuration ; préciser la propriété des données et la migration des lignes existantes dont l'origine n'est pas connue.
- **D2 — Héritage vs indisponibilité :** distinguer explicitement « hériter des horaires globaux » et « aucun créneau disponible ». Pour les événements existants sans règle propre, conserver l'héritage est une **proposition à valider**, pas une décision déjà prise.
- **D3 — Règles de priorité :** définir les règles de priorité pour toutes les combinaisons d'exceptions globales et par événement, y compris les blocages et horaires personnalisés.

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

1. Discuter les décisions **D1, D2, D3** avec l'utilisateur (discuss-phase) et récupérer le correctif local partiel mentionné dans l'issue.
2. Rédiger le plan de la phase 7.1 (plan-phase) avec tests TDD par cas, puis exécution et vérification sur le commit exact destiné au déploiement.
3. Fermer l'issue #2 via la PR de la phase avec `Closes #2`.
