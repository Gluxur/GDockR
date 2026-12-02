# Recette Plan 1 — moteur de dock

Exe : `target\release\dockeverything.exe` (build de la branche `feat/dock-engine`).
Palette : celle de la tâche 1 (Notepad, Paint, Explorateur, Calculatrice, etc.).

Convention : `[x] auto ✅ <date>` = vérifié par le smoke automatisé (`cargo run --example smoke_app`).
Les autres cases sont à cocher à la main (notez le résultat / l'app concernée à côté).

> Smoke du 2026-12-02 : la session était verrouillée (`LockScreenBackstopFrame` couvre les
> barres de titre) : les parties A, B, C, D, F et G, qui ont besoin d'un glisser à la souris,
> ont été **sautées** (verdict INCONCLUSIVE, aucun échec). Seule la partie H (sans saisie) a tourné.
> À relancer session ouverte : `cargo build --release && cargo build && cargo run --example smoke_app`.

## Checklist de la tâche 9 (plan)

- [ ] 1. Glisser chaque appli → les guides apparaissent → la docker au centre, sur un côté, puis sur un bord du cadre.
- [ ] 2. Onglets : clic pour basculer ; l'onglet inactif est invisible.
- [ ] 3. Redimensionner via un séparateur : les deux fenêtres suivent et la taille minimale est respectée.
- [ ] 4. Déplacer le cadre vite : rien ne traîne au-delà du seuil de 16 ms.
- [ ] 5. Réduire et restaurer le cadre : tout suit. Barre des tâches et Alt-Tab : seul le cadre est visible.
- [ ] 6. Undock (> 20 px) : la fenêtre redevient libre et revient dans la barre des tâches.
- [ ] 7. Fermer une appli dockée : l'onglet devient grisé ; la croix le retire.
- [ ] 8. Fermer le cadre avec un Notepad modifié : le dialogue « enregistrer ? » s'affiche ; sans réponse, Notepad est libéré au bout de 10 s.
- [ ] 9. Tuer le processus (`taskkill /F`) pendant que des onglets sont cachés, puis relancer : les fenêtres réapparaissent avec leur owner d'origine.
- [ ] 10. Faire planter volontairement (build debug, menu caché `--panic-test`) : les fenêtres sont libérées.
- [ ] 11. Déplacer le cadre sur un écran au DPI différent : les guides et les onglets sont à la bonne échelle.
- [ ] 12. Repos : CPU ~0 % et RAM < 30 Mo dans le Gestionnaire des tâches.

## Ajouts (revue finale de branche)

### Cadre réduit (C1 : fenêtre jamais perdue)

- [ ] 13. Docker 2 applis (dont un Notepad modifié), **réduire le cadre**, puis « Fermer la fenêtre » depuis la barre des tâches (ou tray → Quitter) : le cadre se restaure, le dialogue « enregistrer ? » est visible ; sans réponse, au bout de 10 s Notepad est libéré **visible**, présent dans la barre des tâches et Alt-Tab.
- [ ] 14. Docker 2 applis, **réduire le cadre**, tray → « Libérer toutes les fenêtres » : le cadre se restaure ; les deux fenêtres sont libres, visibles, dans la barre des tâches.
- [ ] 15. Docker 2 applis, **réduire le cadre**, `taskkill /F /IM dockeverything.exe`, relancer : les deux fenêtres sont visibles, sans owner, dans la barre des tâches.
- [ ] 16. (build debug) Docker 2 applis, **réduire le cadre**, tray → Panic test : les fenêtres sont libérées visibles.
- [x] 17. Sauvetage au démarrage d'une fenêtre cachée par un propriétaire réduit + contrôle d'identité (HWND réutilisé non touché) — auto ✅ 2026-12-02 (smoke partie H ; la même partie échoue sur l'exe d'avant correctif : notepad reste invisible, la fenêtre d'identité différente est modifiée).

### Redimensionnement et min/max d'une fenêtre dockée

- [ ] 18. Redimensionner une fenêtre dockée par son **bord gauche** (> 20 px) : pas de guides pendant le redimensionnement, elle reste dockée et se recale dans son emplacement.
- [ ] 19. Redimensionner une fenêtre **non dockée** par un bord en relâchant au-dessus d'un guide du cadre : elle n'est pas dockée.
- [ ] 20. Glisser une fenêtre **maximisée** par sa barre de titre sur un guide : elle est dockée (la restauration pendant le glisser n'est pas prise pour un redimensionnement).
- [ ] 21. **Réduire** une fenêtre dockée via son propre bouton de barre de titre : elle revient aussitôt dans son emplacement (ou au clic sur son onglet).
- [ ] 22. **Agrandir** une fenêtre dockée via son propre bouton (ou double-clic sur sa barre) : elle revient dans son emplacement ; cliquer son onglet la restaure aussi.

### Appli figée (I5) et glisser perdu (M1)

- [ ] 23. Appli figée pendant la fermeture (si testable : docker un Notepad, puis le suspendre via Moniteur de ressources → onglet Processeur → clic droit → « Suspendre le processus » ; attendre 5 s ; Quitter le cadre) : le cadre reste réactif, la sortie se fait en ~10 s ; après « Reprendre le processus », Notepad traite le WM_CLOSE en attente (se ferme, ou demande « enregistrer ? » s'il est modifié) et, s'il reste ouvert, il est libre et visible. (Mesure des appels Win32 sur une fenêtre figée : `cargo run --example spike_hung`.)
- [ ] 24. Pendant le glisser d'une fenêtre, en démarrer un autre (cas d'un MOVESIZEEND perdu, difficile à provoquer à la main) : le nouveau glisser affiche les guides ; l'ancienne fenêtre dockée reste dockée et recalée.
