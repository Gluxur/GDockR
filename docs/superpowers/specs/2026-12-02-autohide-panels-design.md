# DockEveryThing — Pin / unpin des panneaux (auto-hide 4 bords) — Design

Date : 2026-12-02
Statut : validé par l'utilisateur (comportement « façon VS », bord le plus proche ; à faire avant sauvegarde/restauration)
Remplace le §2.3 et le `SidePanel` du §7.2 de `2026-12-02-dockeverything-design.md` (panneaux gauche/droite seulement) par un auto-hide sur les **4 bords**.

## Intention

Comme dans Visual Studio : n'importe quel groupe d'onglets peut être « dépunaisé ». Il se replie alors dans une bande sur un bord du cadre et rend sa place au layout. On le ressort au survol ou au clic, puis on le repunaise pour le remettre en place.

## Comportement

- **Punaise 📌** dans la bande d'onglets de chaque groupe, à droite, à côté des onglets.
- **Unpin** : le groupe quitte le layout. Ses fenêtres vont dans la **bande auto-hide du bord du cadre le plus proche** : on prend le bord dont le centre du groupe est le plus près, en distance au bord du client du cadre. Le reste du layout se réorganise.
- **Bandes** : une par bord (gauche, haut, bas, droite). Elles n'apparaissent que si elles contiennent au moins une fenêtre. Épaisseur de 24 DIP. Elles prennent de la place sur le bord du client ; le layout est calculé dans le rectangle restant. Chaque fenêtre repliée y a un onglet (texte vertical sur les bandes gauche et droite).
- **Ouverture** : un survol de 400 ms ou un clic sur un onglet de bande fait glisser le panneau par-dessus le contenu, depuis ce bord. Il garde l'épaisseur mémorisée du groupe au moment de l'unpin (largeur pour gauche/droite, hauteur pour haut/bas), bornée entre `min_pane` et 80 % du client. Les autres fenêtres repliées restent cachées.
- **Fermeture** : un clic hors du panneau ouvert (sur le cadre ou dans une autre fenêtre dockée), ou l'ouverture d'un autre panneau, le replie. Pas de repli au simple départ de la souris, pour qu'on puisse travailler dedans.
- **Pin** : la punaise du panneau ouvert le remet dans le layout. On réinsère à la position d'origine si son ancre existe encore (le groupe voisin mémorisé et le côté) ; sinon on utilise `FrameEdge(bord)`.
- **Redimensionnement** : le bord intérieur du panneau ouvert est draggable et met à jour l'épaisseur mémorisée.
- **Drag & dock** : glisser une fenêtre repliée hors de sa bande l'undocke, comme un onglet. Il n'y a pas de guide pour docker directement dans une bande en v1 : on docke, puis on dépunaise.
- **Sécurité** : une fenêtre repliée est cachée, avec un journal mis à jour avant le masquage, comme pour un onglet inactif. La fermeture, le panic et le sauvetage la traitent comme n'importe quelle fenêtre dockée.

```
┌─ DockEveryThing ──────────────────────────┐
│ ▕ [Explorer ▾ 📌]──────────┬────────────▏ │
│ T▕                         │ [Outlook]  ▏ │
│ e▕   ← panneau Terminal    │            ▏ │
│ r▕     sorti au survol     │            ▏ │
│ m▕                         │            ▏ │
│ ▕──────────────────────────┴────────────▏ │
│   [Logs] [Sortie]   ← bande du bas        │
└───────────────────────────────────────────┘
```

## Approches

| # | Approche | Décision |
|---|----------|----------|
| 1 | Bord le plus proche, automatique (comme VS) | **Retenue** (choix utilisateur) |
| 2 | L'utilisateur choisit le bord (menu sur la punaise) | Écartée : un clic de plus, et ce n'est pas le modèle VS |
| 3 | Panneaux fixes gauche/droite seulement (design initial) | Remplacée : l'utilisateur veut les 4 bords |

## Modèle (indicatif)

- `Layout` gagne `autohide: [Vec<AutoHideGroup>; 4]`, indexé par `Side`. Chaque `AutoHideGroup { slots: Vec<SlotId>, active: usize, extent: i32 (DIP), anchor: Option<(GroupId voisin, Side)> }`.
- `unpin(group) -> Side`, `pin(slot)`, `compute` réserve les bandes et rend en plus leurs onglets. `open_panel: Option<(Side, index)>` vit dans le contrôleur, avec son rectangle de glissement.
- Tests purs : choix du bord le plus proche (les 4 cas plus les égalités), réinsertion avec et sans ancre, réservation des bandes dans `compute`, bornes de l'épaisseur.

## Non-objectifs

Animation de glissement soignée (un placement direct suffit en v1), dock direct dans une bande, épinglage d'un onglet seul plutôt que du groupe.

## Laissé au builder

Délais exacts et éventuelle animation, rendu du texte vertical, icône de la punaise, ordre des onglets dans une bande.
