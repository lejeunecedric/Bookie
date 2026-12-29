# Quick Task: Refresh résiduel au changement de jour + lien de retour 404

**Date du plan :** 2026-12-29
**État réel constaté :** revue lecture seule du 2026-12-29 (défauts confirmés dans le code)
**Branche de travail :** `feature/messages-langues` (worktree dédié)

## Contexte

Deux défauts applicatifs relevés par la revue du 2026-12-29 (non corrigés) :

1. **Lien mort sur les pages d'erreur.** `templates/error_404.html:7` et
   `templates/token_rejected.html:18` rendent `<a href="/">…</a>`, mais
   **aucune route `/` n'existe** (`build_router`, `src/http/mod.rs:60-105`) :
   tout chemin hors `/h/{host}/{event}`, `/admin/*`, `/static/*`, etc. tombe
   sur `fallback(public::not_found)`. Le lien « retour » mène à une seconde 404.
2. **Résidus d'UI après un changement de jour/fuseau en htmx.** La réponse du
   fragment `/slots` ne remplace que `#slots-panel` : la puce de jour
   sélectionnée (classe `is-selected` rendue côté serveur dans la bande de
   jours, `slot.html:71-72`) n'est pas mise à jour, et un formulaire de
   réservation déjà révélé dans `#booking-panel` reste affiché alors qu'il
   concerne l'ancien jour.

## Exigences (GSD)

- **REQ-B1 — Lien de retour des pages d'erreur fonctionnel.**
  - `token_rejected.html` propose un lien de retour pointant vers la page de
    réservation réelle `/h/{host_slug}/{event_slug}` (les deux sites de rendu
    de `TokenRejectedView`, `src/http/public.rs:1268` et `:1351`, connaissent
    l'hôte de la config et, pour le flux annulation, l'`event_slug`).
  - `error_404.html` ne propose plus de lien faux : sans contexte de
    réservation (404 générique), aucun lien de retour n'est rendu.
  - Copie i18n : la clé `back_to_booking` reste utilisée par token_rejected ;
    aucune nouvelle chaîne requise pour la 404 (le lien disparaît).
  - **Acceptation :** test qui suit le `href` réel du lien de la page
    token_rejected et obtient 200 ; test qui vérifie l'absence de
    `href="/"` dans la page 404 rendue.

- **REQ-B2 — Le fragment /slots rafraîchit l'état sélectionné et le formulaire.**
  - Approche serveur (robuste sans ambiguïté d'ordre d'événements htmx) :
    la réponse du fragment embarque un échange htmx *out-of-band* (OOB) :
    une `<nav class="day-strip">` OOB avec le nouveau jour marqué
    `is-selected`/`aria-pressed`, et un `#booking-panel` OOB vidé
    (`hx-swap-oob="innerHTML"` sans contenu).
  - La page complète (SSR) reste inchangée ; sans JS le comportement de
    rechargement complet est inchangé.
  - **Acceptation :** le fragment pour `?day=…` contient l'OOB de la bande de
    jours avec le nouveau jour sélectionné et l'OOB `#booking-panel` vidé ;
    le test de fragmen t-only existant (`day_chip_hx_get_returns_slots_fragment_not_full_page`)
    reste valide : les marqueurs OOB sont un contenu de fragment légitime,
    l'assertion « pas de page complète » est préservée.

## Tâches

- [x] **T1 (RED)** Tests d'abord : ajoutés dans `tests/ui_contract.rs`
      (`slots_fragment_oob_updates_day_strip_and_clears_booking_panel`) et
      `tests/i18n_public.rs` (`token_rejected_back_link_targets_real_event_page`,
      404 sans `href="/"`) ; **échec constaté sur le second poste de test** (2026-12-29) :
      `href="/"` vs attendu, pas d'OOB dans le fragment.
- [x] **T2** Implémentation minimale appliquée : `TokenRejectedView.back_url`
      (+ les deux sites d'appel, `event_slug` passé à
      `reschedule_rejected_response`), `error_404.html` sans lien,
      OOB `#day-strip` + `#booking-panel` vidé dans `slots_panel.html`
      (conditionné à `is_fragment`, champ ajouté aux deux vues ; la nav SSR
      porte désormais `id="day-strip"`).
- [x] **T3** Validation (2026-12-29) : `cargo fmt --check` OK, Clippy
      `-D warnings` OK sur le snapshot du poste de dev ;
      suites ciblées exécutées sur le second poste de test depuis binaires transférés
      (empreintes vérifiées) : `ui_contract` 13/13, `i18n_public` 18/18.
      **Suite complète `cargo test --locked` : exit 0, zéro échec** sur le
      snapshot (clé CalDAV synthétique provisionnée ; snapshot complété de
      README, docs/, config.example.toml qui manquaient aux tests de contrats).
      Fichiers reformatés par cargo rapatriés dans le worktree.
- [x] **T4** Traçabilité : ce plan sert d'entrée ; les correctifs font partie
      de la branche `feature/messages-langues` et suivront sa release.

## Limites

- Délégation Vibe par lots d'un seul fichier, compte tenu des arrêts répétés à
  `turn_limit` ; vérification indépendante de chaque modification.
- Compilation/tests uniquement sur le poste de dev (snapshot), exécution ciblée sur
  le second poste de test ; rien en production, aucun commit/push tant que non demandé.
