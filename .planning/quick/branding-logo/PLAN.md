# Branding : logo public et administration

## Objectif
Permettre à l'administrateur de configurer le nom du site, de charger ou supprimer un logo et de choisir son alignement à gauche ou à droite dans le bandeau de réservation public.

## Critères d'acceptation
- Sans logo ni nom, conserver le bandeau pour le sélecteur de langue sans afficher de logo ni de nom ; sinon afficher le nom et/ou le logo au côté choisi.
- Conserver logo, nom et position dans SQLite après redémarrage.
- Protéger les modifications par session et CSRF ; limiter la taille et refuser SVG.
- Accepter PNG, JPEG et WebP ; tester upload, suppression, position et erreurs.
- Compiler et tester sur un poste de dev, en copie isolée ; aucune modification de production.

## État
Implémentation en cours de vérification. La revue visuelle, la revue du code et l'intégration restent à faire ; voir SUMMARY.md pour les vérifications disponibles.
