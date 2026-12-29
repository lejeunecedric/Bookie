---
phase: quick-header-language-selector
requirements: [REQ-HL-01, REQ-HL-02, REQ-HL-03, REQ-HL-04]
must_haves:
  artifacts:
    - path: templates/slot.html
      provides: Barre publique avec sélecteur opposé au logo
    - path: static/css/app.css
      provides: Menu vertical et disposition responsive
    - path: tests/header_language.rs
      provides: Vérification du bandeau et de la conservation des paramètres
---
# Quick GSD — sélecteur de langue en haut

## Cible
Prochaine release Bookie, version non encore déterminée. La release v0.1.0 est la dernière publiée ; ne pas créer de tag ni déployer automatiquement.

## Exigences
- [x] REQ-HL-01 : sur la page publique de réservation, placer le sélecteur dans la barre du haut, à droite si le logo est à gauche et à gauche si le logo est à droite.
- [x] REQ-HL-02 : utiliser un menu dépliable vertical accessible au clavier et lisible sur mobile ; FR, EN, DE et ES restent disponibles.
- [x] REQ-HL-03 : préserver le choix de langue, la date/le fuseau dans l'URL et les paramètres des liens à jeton ; aucun changement de réservation par sélection de langue.
- [ ] REQ-HL-04 : vérifier les deux positions, l'absence de logo, le changement de langue, un viewport mobile et les tests existants ; ne pas activer de mise en production avant revue.

<tasks>
  <task id="1">Écrire les tests de position, de conservation des paramètres et de navigation clavier, puis les exécuter contre l'état initial.</task>
  <task id="2">Adapter la barre et le menu avec un HTML sémantique et un style responsive, sans modifier la logique métier.</task>
  <task id="3">Compiler et tester sur un poste de dev, vérifier en navigateur isolé, documenter les limites et intégrer à la prochaine release après revue.</task>
</tasks>

## Traceabilité
| Exigence | Preuve attendue |
|---|---|
| REQ-HL-01 | Tests des positions gauche/droite et contrôles visuels |
| REQ-HL-02 | Tests DOM et navigation clavier, contrôle mobile |
| REQ-HL-03 | Tests de navigation avec paramètres et jeton fictif |
| REQ-HL-04 | Tests et rapport de vérification avant release |
