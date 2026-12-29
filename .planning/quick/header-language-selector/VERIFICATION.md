# Vérification — sélecteur de langue

État : préparé pour la prochaine release, revue et intégration encore nécessaires. Pas de publication ni de déploiement de ce changement.

## Preuves
- Copie isolée testée sur `c@z2mini` : `/home/c/bookie-menu-verified-SFu2wExe`. Les empreintes des fichiers modifiés et non suivis comparés correspondaient au worktree lors du transfert ; les modifications ultérieures sont documentaires.
- `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked --quiet` : succès sur cette copie. Tests ciblés inclus : `header_language` (4), `branding` (27), `i18n_admin` (15), `i18n_public` (17).
- Navigateur sur serveur isolé construit depuis cette copie : à 320 px, logo à gauche puis à droite, menu à l'opposé sans débordement horizontal ; ouverture par espace, quatre choix disposés verticalement. Sélection FR : document en français, intitulé accessible français, date et fuseau conservés dans l'URL. Une vérification antérieure a également couvert l'affichage à 1366 px.
- Tests automatisés : bandeau sans logo, paramètres de date/fuseau et liens à jeton de confirmation et de changement de réservation sans JavaScript ; réservation fictive toujours confirmée. Des tests ciblés ont échoué avant les corrections du bandeau et de la conservation des paramètres.

## Limites et suivi
- Le bandeau est sur la page de réservation ; les autres pages publiques conservent leur sélecteur en pied de page.
- La localisation de certaines validations et diagnostics, ainsi que des modèles d'e-mails, reste à examiner : cette vérification n'établit pas une traduction intégrale de toute l'interface et de tous les messages.
- L'outil CLI GSD natif n'a pas été trouvé : indexation des tâches et commande native de vérification des artefacts non vérifiées. Le plan et la traçabilité sont documentés localement ; la phase n'est pas clôturée.
- Revue finale et intégration dans une release restent à faire ; aucun commit, push ni déploiement du sélecteur n'est attesté ici.
