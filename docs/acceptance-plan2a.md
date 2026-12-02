# Recette manuelle — Plan 2a (pin / unpin, auto-hide 4 bords)

Build : `target\release\dockeverything.exe` (recompilé depuis `feat/autohide-panels`).
Cocher chaque point ; noter tout écart sous le point.

- [ ] 1. Dépunaiser un groupe sur chacun des 4 bords (gauche, haut, bas, droite) : il part dans la bande du bord le plus proche.
- [ ] 2. Ouvrir le panneau par survol (400 ms) et par clic ; travailler dedans : il reste ouvert tant qu'on ne clique pas ailleurs.
- [ ] 3. Clic ailleurs (cadre ou autre fenêtre dockée) → le panneau se referme.
- [ ] 4. Redimensionner le panneau par sa poignée ; refermer/rouvrir : l'épaisseur est gardée.
- [ ] 5. Re-punaiser (punaise de l'en-tête du panneau) : le groupe revient à sa place.
- [ ] 6. Groupe dépunaisé avec plusieurs fenêtres : basculer entre les onglets de l'en-tête du panneau.
- [ ] 7. Sortir une fenêtre d'une bande par drag : elle redevient libre (barre des tâches incluse).
- [ ] 8. Fermer le cadre avec des panneaux repliés : les applis se ferment (demande d'enregistrement normale).
- [ ] 9. `taskkill /F /IM dockeverything.exe` avec un panneau replié, puis relancer : les fenêtres reviennent visibles.
- [ ] 10. Ouvrir « Enregistrer sous » / « Rechercher » depuis l'appli d'un panneau ouvert : le panneau reste ouvert.
- [ ] 11. Écran à 125 % / 150 % : bandes, punaise et en-tête nets et bien placés.

Limite connue : un panneau ouvert au survol pendant qu'une autre appli a le focus ne se ferme pas si on clique dans cette même appli (pas d'événement de premier plan).
