# Branding : état de vérification

- Branche de travail isolée `feature-brand-logo` ; non intégrée et non déployée.
- Compilation et `cargo test --locked --quiet` exécutés avec succès sur une copie isolée (poste de dev). Les 23 tests d'intégration branding passent, y compris ceux du nom du site, ainsi que le reste de la suite.
- `cargo fmt --check` passe sur la copie testée.
- À terminer : revue visuelle dans un navigateur, revue de sécurité et de code, intégration et éventuelle fusion avec le correctif des dates, qui est dans un autre worktree.
- Les tests ne valident pas encore un téléversement effectué depuis un navigateur réel. Les types d'image sont détectés par signatures, pas par décodage complet.
