# Lot quick 261225-7k2 : modèles de messages par défaut visibles et réutilisables dans /admin/templates

## Objectif

Sur la page admin existante `/admin/templates`, rendre les modèles de messages par défaut déjà embarqués réellement visibles, et facilement réutilisables/rétablis individuellement, sans écraser automatiquement les personnalisations existantes. Conserver le fallback et la priorité de rendu (fichier > override SQLite > template embarqué) ainsi que les protections auth/CSRF.

## Analyse (minimale)

- La page liste les 5 kinds (`confirmation`, `reminder_24h`, `reminder_1h`, `cancellation`, `reschedule`) mais n'affiche que le corps stocké dans `email_templates` ; sans override, le textarea est vide et le défaut embarqué est invisible.
- Les défauts embarqués sont des templates askama (`templates/email/*.html`) avec des blocs `{% if %}` : ils ne passent pas `validate_override` et ne sont donc pas réutilisables tels quels comme override.
- La restauration individuelle existe déjà (POST `/admin/templates/{kind}/delete` avec CSRF + `confirm=yes`) ; elle est conservée telle quelle.
- L'admin est sans JavaScript (contrat `tests/admin_shell.rs`) : la réutilisation doit donc être serveur-rendu.

## Décision

1. Ajouter `default_override_body(kind)` dans `src/email/render.rs` : le défaut de chaque kind exprimé dans le vocabulaire de placeholders de l'override (`{{token}}` uniquement), embarqué via `include_str!` depuis `src/email/defaults/*.html` (4 fichiers, les deux reminders partagent `reminder.html`). Ces corps miroirs sont des simplifications fidèles documentées : pas de conditionnels dans le vocabulaire d'override ; les kinds actionnables portent toujours les URLs et les reminders toujours le countdown quand un contexte existe ; la ligne `old_when` du reschedule est omise car `build_context` la laisse toujours à `None` aujourd'hui.
2. Page admin : par kind, un bloc `<details>` « Embedded default template » avec le source en textarea read-only + un lien « Load default into editor » vers la nouvelle route `GET /admin/templates/{kind}/use-default`.
3. `GET /admin/templates/{kind}/use-default` (derrière la même couche `authenticate`) réaffiche la page avec le textarea du kind pré-rempli avec le défaut et un avis « Nothing is saved until you click Save template ». Aucun écriture en base : la personnalisation stockée n'est jamais écrasée implicitement ; seule la sauvegarde POST existante (CSRF) écrit.
4. Priorité/fallback de rendu inchangés : `render_email`, `resolve_html`, `build_context` ne sont pas modifiés.

## Critères d'acceptation

- Chaque kind affiche son défaut embarqué et un lien de réutilisation individuel.
- Le pré-remplissage n'écrit rien en base ; une personnalisation existante reste intacte tant que l'admin ne clique pas sur Save.
- Le défaut affiché passe `validate_override` et peut être sauvegardé tel quel ; après sauvegarde il prend bien la priorité sur le template embarqué, et le delete existant restaure le fallback embarqué.
- Auth (redirection login) et CSRF (POST edit/delete) inchangés ; kind inconnu → 404.
- Tests d'intégration écrits AVANT l'implémentation (TDD) dans `tests/admin_templates_defaults.rs`.

## Contraintes

- Compilation interdite localement (directive du poste de dev) : aucun `cargo build`/`cargo test` exécuté ; ne pas prétendre le contraire.
- Périmètre limité à ce lot ; tous les changements préexistants non commités (branch `feature/messages-langues`, lot branding, etc.) sont préservés ; aucun fichier existant hors lot n'est modifié.
- Pas de commit, pas de push, pas de déploiement.

## Fichiers touchés

- Nouveaux : `tests/admin_templates_defaults.rs`, `src/email/defaults/{confirmation,reminder,cancellation,reschedule}.html`, `.planning/quick/261225-7k2-admin-templates-embedded-defaults/{PLAN,SUMMARY}.md`.
- Modifiés : `src/email/render.rs` (fonction `default_override_body` ajoutée), `src/http/admin/templates.rs` (route + prefill + champs de vue), `templates/admin/templates.html` (bloc défaut + lien + avis).
