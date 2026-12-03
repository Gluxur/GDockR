# GDockR — Design

> Projet initialement nommé *DockEveryThing* (renommé GDockR avant publication ; le nom de ce fichier est conservé pour l'historique).

Date : 2026-12-02
Statut : brouillon, en attente de validation

## 1. Intention

Pouvoir organiser **n'importe quelle fenêtre Windows** (applis tierces : terminal, éditeur, explorateur, navigateur…) dans un **cadre unique façon Visual Studio / VS Code** : guides de dock quand on déplace une fenêtre, splits, onglets, panneaux latéraux repliables.

Le besoin réel derrière : **un clic = mon espace de travail revient**. Le programme relance les applis de la dernière sauvegarde et remet chacune à sa place dans le dock.

Le cadre se comporte comme un bloc : le réduire réduit toutes les applis dedans, le déplacer les déplace toutes.

## 2. Objectifs

1. **Guides de dock VS sur n'importe quelle fenêtre** : quand l'utilisateur commence à déplacer une fenêtre top-level quelconque, les guides VS apparaissent sur le cadre (croix centrale gauche/droite/haut/bas/centre, plus les flèches de bord du cadre). Lâcher sur un guide docke la fenêtre à cet endroit.
2. **Layout en arbre** : splits horizontaux/verticaux redimensionnables (barres de séparation draggables), groupes d'onglets (plusieurs fenêtres au même endroit, une seule visible).
3. **Panneaux latéraux gauche et droit** : chaque panneau contient des fenêtres. Il peut être épinglé (prend de la place dans le layout) ou en auto-hide (réduit à une bande d'onglets verticale sur le bord du cadre ; un survol ou un clic le fait glisser par-dessus le contenu, et il se referme quand le focus sort).
4. **Cadre = bloc** : réduire, restaurer, déplacer, redimensionner ou maximiser le cadre applique l'opération à toutes les fenêtres dockées.
5. **Undock** : sortir une fenêtre du cadre en la glissant (par sa barre de titre ou par son onglet) ; elle redevient une fenêtre libre normale.
6. **Sauvegarde / restauration** : sauvegarder le layout (arbre, tailles, panneaux, et pour chaque emplacement de quoi relancer et reconnaître l'appli). Un bouton, ou le simple lancement de l'exe, restaure la dernière sauvegarde : relance les applis manquantes, réutilise celles déjà ouvertes, docke chaque fenêtre à sa place.
7. **Léger** : un seul exe natif, pas de runtime (.NET, Electron, webview). Cibles : exe < 5 Mo, RAM < 30 Mo, CPU ~0 % au repos.

## 3. Non-objectifs (v1)

- Plusieurs cadres simultanés (un seul cadre en v1 ; le modèle de données ne doit pas l'interdire).
- Fenêtres flottantes "gérées" hors cadre (une fenêtre non dockée est simplement libre, non suivie).
- Bureaux virtuels Windows.
- Fenêtres d'applis lancées en administrateur quand GDockR ne l'est pas (UIPI bloque leur pilotage ; on les ignore proprement, sans guide de dock).
- Restaurer l'**état interne** des applis (onglets ouverts dans Chrome, fichiers dans l'éditeur) : on relance l'appli avec sa ligne de commande, c'est tout.
- Thèmes, personnalisation poussée, raccourcis configurables.
- Linux / macOS.

## 4. Anti-objectifs (échec même si ça "marche")

- **Perdre une fenêtre** : après un crash, un kill ou une sortie de GDockR, une appli reste cachée, hors écran ou "possédée" par un owner mort. Toute modification d'une fenêtre tierce doit être réversible et annulée à la sortie, y compris via un handler de panic et, au démarrage suivant, une passe de "sauvetage" à partir d'un fichier d'état journalisé.
- **Casser une appli** : rien d'intrusif. Pas de `SetParent`, pas d'injection de DLL, pas de hook dans les processus tiers, pas de modification permanente de style de fenêtre.
- **Scintillement ou lag pénible** : les fenêtres qui "traînent" derrière le cadre quand on le déplace, ou qui clignotent pendant un resize de split.
- **Lourdeur** : une appli qui consomme du CPU au repos ou met plus d'une seconde à démarrer (hors temps de lancement des applis restaurées).

## 5. Contraintes

- Windows 10 21H2+ et Windows 11.
- **Rust** + crate `windows` (windows-rs). Pas de framework UI : Win32 brut pour les fenêtres, Direct2D + DirectWrite pour dessiner le chrome (barres d'onglets, séparateurs, guides).
- Écrit **from scratch** (pas de reprise de code existant ; AvalonDock et VS ne servent que de référence d'UX).
- **`SetParent` exclu** : déjà essayé par l'utilisateur, pas la bonne solution.
- DPI : *Per-Monitor V2* (manifest), multi-écrans à DPI différents.

## 6. Approches considérées

| # | Approche | Pour | Contre | Décision |
|---|----------|------|--------|----------|
| 1 | **Pilotage façon gestionnaire de fenêtres** : les fenêtres restent top-level ; GDockR les positionne de l'extérieur sur la zone de leur emplacement (`SetWinEventHook` + `DeferWindowPos` + owner window) | Marche avec toutes les applis, non intrusif, léger. Prouvé par komorebi et GlazeWM (tiling WM en Rust). | Léger décalage possible quand on déplace le cadre vite ; z-order délicat | **Retenue** |
| 2 | Miroir DWM (`DwmRegisterThumbnail`) : vraie fenêtre cachée, image live dans le cadre | Rendu parfaitement intégré | Il faut renvoyer clavier et souris à l'appli : ingérable | Écartée (option future pour les aperçus d'onglets au survol) |
| 3 | Injection / hooks dans les processus tiers | Contrôle total | Fragile, antivirus, anti-triche, viole l'anti-objectif "casser une appli" | Écartée |
| — | `SetParent` (reparentage) | Clipping natif | Déjà essayé et rejeté ; casse Chromium, Electron, UWP | Exclue |

Approche 1 choisie par l'utilisateur ("on essaye le 1").

## 7. Architecture (approche 1)

### 7.1 Vue d'ensemble

Un seul processus, un thread UI avec la boucle de messages Win32. Les callbacks WinEvent (`WINEVENT_OUTOFCONTEXT`) arrivent sur ce thread ; aucun hook n'est injecté dans un autre processus.

Modules :

- **frame** : la fenêtre cadre (top-level, notre propre chrome). Elle dessine les barres d'onglets, les séparateurs, les bandes auto-hide et la barre d'outils (bouton Sauvegarder, bouton Restaurer).
- **layout** : le modèle pur (arbre + panneaux). Il calcule un rectangle pour chaque emplacement à partir du rectangle client du cadre. Sans Win32, donc testable unitairement.
- **tracker** : les hooks WinEvent. Il détecte le début et la fin des déplacements, la destruction, la minimisation et le changement de titre des fenêtres.
- **overlay** : la fenêtre des guides de dock (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, dessinée via `UpdateLayeredWindow`). Elle fait le hit-test du curseur sur les guides et affiche l'aperçu bleu de la zone cible.
- **placer** : il applique les rectangles aux fenêtres tierces (un seul `BeginDeferWindowPos`/`EndDeferWindowPos` par passe), gère le show/hide des onglets inactifs et l'owner.
- **session** : sauvegarde, restauration, relance des applis, reconnaissance des fenêtres.
- **safety** : le journal des fenêtres modifiées et leur état d'origine. Il restaure tout à la sortie, sur panic et au démarrage suivant.

### 7.2 Modèle de layout

```
Layout {
  root: Node,                       // zone centrale
  left:  SidePanel,                 // panneau gauche
  right: SidePanel,                 // panneau droit
}
Node = Split { orientation: H|V, children: Vec<Node>, ratios: Vec<f32> }
     | TabGroup { slots: Vec<SlotId>, active: usize }
SidePanel { group: TabGroup-like, pinned: bool, width: f32 (DIP) }
Slot { id, app: AppSpec, hwnd: Option<HWND>, title_cache }
```

- Docker dans le centre d'un groupe ajoute un onglet ; docker sur un bord du groupe découpe le groupe (crée ou étend un Split).
- Retirer le dernier slot d'un groupe supprime le groupe et simplifie le Split parent (un Split à un seul enfant est remplacé par cet enfant).
- Les ratios sont normalisés. Les tailles des panneaux latéraux sont en DIP, pour être stables entre écrans de DPI différents.

### 7.3 Détection du drag et guides

1. `EVENT_SYSTEM_MOVESIZESTART` sur une fenêtre candidate : top-level, visible, non-tool, non-cloaked, pas une fenêtre à nous, pas une fenêtre élevée inaccessible. On affiche l'overlay sur le cadre.
2. Pendant le drag, `EVENT_OBJECT_LOCATIONCHANGE` sur cette fenêtre (plus un timer de 16 ms en secours) : on lit `GetCursorPos` et on fait le hit-test des guides. Sous le curseur, on met en surbrillance le guide et l'aperçu de la zone cible.
3. `EVENT_SYSTEM_MOVESIZEEND` : si le curseur est sur un guide, on docke la fenêtre (`layout` mis à jour, puis le `placer` repositionne tout). Sinon, rien. Dans tous les cas, on cache l'overlay.
4. Une fenêtre **déjà dockée** que l'on commence à déplacer par sa barre de titre passe en mode "en cours de sortie". Si elle est lâchée sur un guide, elle est redockée là. Si elle est lâchée ailleurs à plus d'un seuil (ex. 20 px) de son emplacement, elle est undockée et redevient libre. Sinon, elle est recalée à sa place.
5. Le drag d'un **onglet** de notre barre (notre propre fenêtre) suit la même logique : pendant ce drag, on déplace la vraie fenêtre sous le curseur.

Note : certaines applis (Chromium, Electron) gèrent leur barre de titre elles-mêmes, mais passent par la boucle de déplacement modale de Windows et émettent donc `MOVESIZESTART`. Le prototype devra le vérifier très tôt (voir §10).

### 7.4 Placement des fenêtres dockées

- Rectangle cible = rectangle de l'emplacement, **compensé des bordures invisibles** de la fenêtre. On calcule l'écart entre `GetWindowRect` et `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` et on l'applique, pour que le bord visible tombe pile.
- Toutes les fenêtres d'une passe sont placées avec un seul `DeferWindowPos` (`SWP_NOACTIVATE | SWP_NOOWNERZORDER` selon le cas).
- **v1 : on garde la barre de titre native** des applis (pas de retouche de style). Notre barre d'onglets se dessine au-dessus de chaque groupe.
- Fenêtre maximisée ou minimisée au moment du dock : `ShowWindow(SW_RESTORE)` d'abord.
- Onglets inactifs : la fenêtre est cachée avec `ShowWindow(SW_HIDE)` et journalisée dans **safety**. Si ça pose problème avec certaines applis, l'alternative est le "cloak" ou le déplacement hors écran ; à valider pendant le prototype.

### 7.5 Le cadre comme bloc

- **Owner** : à chaque dock, on fixe le cadre comme owner de la fenêtre (`SetWindowLongPtr(GWLP_HWNDPARENT, frame)`), après avoir journalisé l'owner d'origine. Effets natifs : les fenêtres restent au-dessus du cadre en z-order, se cachent quand il est réduit, reviennent quand il est restauré, et sortent de la barre des tâches. Cette technique n'est pas documentée pour l'inter-processus mais elle est largement utilisée. **Repli** si elle s'avère instable : synchronisation manuelle du z-order (insertion juste au-dessus du cadre) et réduction ou restauration explicites des fenêtres.
- **Barre des tâches et Alt-Tab (exigence utilisateur)** : une fois dockées, les applis **n'apparaissent plus** dans la barre des tâches ni dans Alt-Tab ; seul le cadre y figure. On y accède par leurs onglets. L'owner le fait nativement. En mode repli, on combine `ITaskbarList::DeleteTab` avec l'ajout **temporaire** de `WS_EX_TOOLWINDOW` (et le retrait de `WS_EX_APPWINDOW`). Ce changement de style est toléré parce qu'il est journalisé dans **safety** et annulé à l'undock et à la sortie : l'anti-objectif vise les modifications *permanentes*.
- **Déplacement / resize du cadre** : sur `WM_WINDOWPOSCHANGED` (et `WM_MOVING`/`WM_SIZING` pendant le drag), le `placer` replace synchronement toutes les fenêtres en une passe `DeferWindowPos`.
- À l'undock et à la sortie : owner d'origine restauré, fenêtre réaffichée si elle était cachée.

### 7.6 Disparition d'une fenêtre

- `EVENT_OBJECT_DESTROY` sur une fenêtre dockée : on garde le slot vide avec son `AppSpec`, et l'onglet apparaît grisé avec "relancer" au clic. Cela permet de conserver le layout même si l'utilisateur ferme une appli.
- L'utilisateur peut fermer un slot vide (croix sur l'onglet) pour le retirer du layout.

### 7.7 Sauvegarde et restauration

**Format** : JSON (serde) dans `%APPDATA%\GDockR\layouts\<nom>.json`, plus `last.json`.

**AppSpec** (par slot), capturé au moment du dock :
- `exe` : chemin de l'image du processus (`QueryFullProcessImageNameW`)
- `args` et `cwd` : lus quand c'est possible. La ligne de commande d'un autre processus passe par la lecture du PEB, peu fiable ; on la propose donc comme **éditable** par l'utilisateur (clic droit sur l'onglet → "Propriétés du slot").
- `match` : règles pour reconnaître la fenêtre (nom du process, classe de fenêtre, regex de titre optionnelle)
- `aumid` pour les applis Store/UWP : on les relance via le shell `shell:AppsFolder\<AUMID>`

**Sauvegarde** (décision utilisateur : « un clic » = dernier état auto) :
- `last.json` est écrit **automatiquement** à la fermeture du cadre (avant de fermer les applis), et périodiquement après chaque changement de layout (debounce de 2 s), pour survivre à un crash.
- Le bouton Sauvegarder permet en plus d'enregistrer un **layout nommé** ; le menu « Layout » de la barre d'outils permet d'en charger un.
- L'exe au lancement et le bouton Restaurer chargent `last.json`.

**Fermeture du cadre** (décision utilisateur : fermer les applis, comme VS) :
1. Sauvegarde de `last.json`.
2. `WM_CLOSE` envoyé à chaque fenêtre dockée, cachées comprises : on les réaffiche d'abord pour qu'un éventuel dialogue « enregistrer ? » soit visible.
3. Une appli qui refuse ou qui attend une réponse de l'utilisateur ne bloque pas la sortie. Au bout de 10 s (choix du builder ajustable), les fenêtres encore vivantes sont **libérées** (owner restauré, visibles) puis le cadre se termine. On ne fait jamais de kill.
4. Le ✕ du cadre et « Quitter » du tray font la même chose. Le cadre ne se réduit pas dans le tray.

**Restaurer alors que le cadre contient déjà des fenêtres** (mon choix) : on **remplace**. Les fenêtres dockées qui figurent dans la sauvegarde sont réattribuées à leur slot ; les autres sont libérées (undock), sans être fermées.

**Restauration** (bouton, ou démarrage de l'exe) :
1. Charger le layout ; tous les slots sont vides.
2. Pour chaque slot, chercher d'abord une fenêtre **déjà ouverte** qui matche, selon les règles d'attribution ci-dessous. Sinon, lancer l'appli (`CreateProcess` ou `ShellExecuteEx`).

**Règles d'attribution** (mon choix) :
- Une fenêtre déjà dockée ou déjà attribuée n'est jamais prise.
- Une fenêtre libre déjà ouverte n'est réutilisée que si elle matche ; en cas d'égalité entre plusieurs candidates, on prend la plus récente en z-order. L'utilisateur fermant tout à la sortie du cadre, ce cas reste rare (lancement après un crash, par exemple).
- Plusieurs slots aux règles identiques (deux terminaux, deux Explorer) : on les remplit dans l'ordre du layout, de la gauche vers la droite et du haut vers le bas. On ne cherche pas à reconnaître « quel terminal était où » au-delà du titre.
- La regex de titre est **vide par défaut** et ne se remplit que via « Propriétés du slot ». Seule exception : Explorer, où le chemin du dossier est capturé et passé en argument au relancement.
3. Tracker les nouvelles fenêtres (`EVENT_OBJECT_SHOW` / `EVENT_OBJECT_CREATE` filtrés aux top-level) et attribuer la première qui matche à son slot. Le PID ne suffit pas : beaucoup d'applis passent par un lanceur, ou réutilisent un processus existant comme Chrome ou VS Code. Le match se fait donc sur les règles, pas sur le PID.
4. Délai par slot (ex. 20 s) : au-delà, le slot reste vide, grisé, avec "relancer".
5. Ignorer les fenêtres de type splash : n'attribuer que les fenêtres qui ont une barre de titre et une taille minimale, ou attendre une courte stabilisation.

### 7.8 Sécurité des fenêtres (anti-perte)

- **Journal** `%LOCALAPPDATA%\GDockR\state.json`, réécrit à chaque modification : pour chaque HWND touché, son owner d'origine, s'il est caché par nous, et son rectangle d'origine.
- **Sortie normale** : tout restaurer (owner, visibilité ; position laissée telle quelle).
- **Panic** : `std::panic::set_hook`, puis la même restauration.
- **Démarrage** : si un `state.json` non vide est présent, on fait une passe de sauvetage sur les HWND encore vivants avant toute chose.
- **Menu de la zone de notification** : "Libérer toutes les fenêtres" pour une issue manuelle.

### 7.9 UI du cadre

Look sobre façon VS Code sombre, entièrement dessiné en Direct2D :
- barre d'outils fine en haut : Sauvegarder, Restaurer, choix du layout
- par groupe : barre d'onglets (icône de l'appli via `WM_GETICON` ou `GCLP_HICON`, plus le titre tronqué), onglet actif en surbrillance, croix
- séparateurs de 4–6 px avec le curseur de resize
- bandes auto-hide verticales sur les bords gauche et droit
- icône dans la zone de notification avec Restaurer, Sauvegarder, Libérer toutes les fenêtres et Quitter

```
┌─ GDockR ─────────────────── [💾][⟳] ─ □ ✕ ┐
│▐│ [Terminal][Notepad++] │ [Explorer]    │▐│
│▐│                       │               │▐│
│▐│                       ├───────────────│▐│
│▐│                       │ [Outlook]     │▐│
└──────────────────────────────────────────┘
 ▲ bandes auto-hide gauche/droite
```

## 8. Décidé par l'utilisateur

- Le vrai conteneur façon VS (guides au déplacement de n'importe quelle fenêtre, panneaux gauche/droite, le cadre qui réduit tout), pas un simple placement de fenêtres sur le bureau.
- Un clic pour restaurer la dernière sauvegarde (applis plus emplacements).
- Écrit from scratch, léger, Rust OK, sans `SetParent`.
- Approche 1 (pilotage façon gestionnaire de fenêtres).
- Design complet avant tout code (pas de prototype jetable avant le design ; les spikes de validation font partie du plan de build, cf. §10).
- Fermer le cadre ferme les applis dockées (comme VS).
- « Un clic » restaure le dernier état, sauvegardé automatiquement.
- Applis dockées absentes de la barre des tâches et d'Alt-Tab ; une seule entrée, le cadre.

## 9. Mes choix (corrigeables)

- Rust plus windows-rs, Win32 plus Direct2D, sans framework UI : c'est la voie la plus légère.
- Un seul cadre en v1.
- Barre de titre native conservée en v1.
- Slot conservé (grisé) quand une appli se ferme.
- JSON dans `%APPDATA%` ; l'exe restaure `last.json` au lancement.
- Applis admin ignorées si GDockR n'est pas admin.

## 10. Risques à lever en premier (ordre de build conseillé)

1. Pour une palette d'applis réelles (Notepad, Explorer, Windows Terminal, Chrome, VS Code, Outlook, une appli Store) : est-ce que `MOVESIZESTART`/`END` arrivent bien, et est-ce que `DeferWindowPos` avec la compensation de bordure tombe juste ?
2. Owner inter-processus via `GWLP_HWNDPARENT` : est-ce que réduire, restaurer et gérer le z-order marchent sur toute la palette ? Sinon, basculer sur le repli manuel.
3. Fluidité du déplacement du cadre : est-ce que les fenêtres suivent sans traîner ?
4. Masquage des onglets inactifs (`SW_HIDE`) : est-ce qu'une appli le supporte mal ?

**Le plan commence par des spikes courts sur ces 4 points**, avant le build propre. Pour chaque point, il y a un go/no-go, et le builder tranche lui-même :
- **Points 2 et 4** : en cas d'échec sur la palette d'applis, on bascule sur le repli décrit (z-order manuel, cloak ou hors écran) sans revenir vers l'utilisateur.
- **Point 3** : critère de seuil. Pendant un déplacement rapide du cadre, aucune fenêtre ne doit traîner de plus d'environ une frame (16 ms) de façon visible à l'œil sur un écran 60 Hz. Si ce n'est pas atteint, on essaie de placer pendant `WM_WINDOWPOSCHANGING` plutôt qu'après ; en dernier recours, les fenêtres sont cachées pendant le drag du cadre et réaffichées au relâchement.
- **Point 1** : si une famille d'applis n'émet pas `MOVESIZESTART` (Chromium, Electron), on surveille le bouton gauche de la souris : `EVENT_OBJECT_LOCATIONCHANGE` sur une fenêtre top-level pendant que `GetAsyncKeyState(VK_LBUTTON)` indique un appui = drag. Si même ça échoue, ces applis restent dockables par le menu du tray (« Docker la fenêtre active »).
- **Seul cas où l'on revient vers l'utilisateur** : si l'approche 1 elle-même est invalidée, c'est-à-dire si la majorité de la palette échoue malgré les replis.

## 11. Laissé au builder

- Découpage en crates ou modules, gestion d'erreurs, logs.
- Détails visuels (couleurs, tailles exactes, animations auto-hide).
- Stratégie exacte de stabilisation des fenêtres de démarrage (splash).
- Tests : `layout` en tests unitaires ; le reste par une checklist manuelle sur la palette d'applis du §10.
