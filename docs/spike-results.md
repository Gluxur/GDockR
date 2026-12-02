# Résultats des spikes — Tâche 1 (go/no-go)

Date : 2026-12-02 · Machine : Windows 11 Entreprise 10.0.26200, langue FR, DPI per-monitor v2.
Spikes : `examples/spike_movesize.rs`, `examples/spike_owner.rs` (aides communes : `examples/common/mod.rs`).

**Verdict : GO.** L'approche « piloter de l'extérieur » (WinEvents hors processus, owner inter-processus,
`DeferWindowPos`) marche sur 5 applis sur 6. La seule exception est la Calculatrice (appli Store / UWP),
dont la fenêtre `ApplicationFrameWindow` refuse le changement d'owner.

## Comment les mesures ont été faites

Les spikes sont **automatisés** : aucun humain ne glissait les fenêtres.

- Chaque spike lance lui-même les applis de la palette et repère la **nouvelle** fenêtre de premier niveau
  (instantané des HWND avant le lancement, puis classe attendue). Il ne touche qu'à ces fenêtres, puis les ferme
  par `WM_CLOSE`.
- **Glisser par la barre de titre** : un point est choisi par `WM_NCHITTEST` (envoyé à la fenêtre de premier niveau
  ou à l'enfant sous le point). Il doit répondre `HTCAPTION` et ne pas être couvert. Ensuite, `SendInput` presse
  le bouton, fait 12 déplacements (+120, +40 px) et relâche.
- **(a)** Le cadre est réduit puis restauré par `ShowWindow`. Au bout de 800 ms, on lit `IsWindowVisible`,
  `IsIconic` et `DWMWA_CLOAKED` sur l'appli.
- **(b)** Un vrai clic (`SendInput`) est fait au centre du cadre. On vérifie ensuite `GetForegroundWindow` et
  l'ordre en z (remontée `GW_HWNDPREV` depuis le cadre).
- **(c)** On applique la règle documentée : une fenêtre possédée sans `WS_EX_APPWINDOW` n'a ni bouton dans la barre
  des tâches ni entrée Alt-Tab. On lit le style, puis on vérifie la barre **pour de vrai** : un instantané
  UI Automation des boutons de `Shell_TrayWnd` est pris avant et après l'owner, pendant le masquage, et après la
  restauration.
- **(d)** Le cadre est déplacé de deux façons :
  - 40 pas programmatiques de 12 px, à environ 8 ms d'écart ;
  - un vrai glisser `SendInput` de la barre de titre du cadre (boucle modale de déplacement, 30 mouvements de 8 ms).

  L'appli est replacée par `BeginDeferWindowPos`/`DeferWindowPos`/`EndDeferWindowPos`, soit dans
  `WM_WINDOWPOSCHANGED`, soit dans `WM_WINDOWPOSCHANGING` (rect proposé). La compensation se fait par
  `DWMWA_EXTENDED_FRAME_BOUNDS`, des deux côtés. Juste après chaque replacement, on compare `GetWindowRect`
  de l'appli au rect attendu, ainsi qu'après chaque pas du cadre. Ce contrôle prouve seulement que l'appel
  a réussi : il ne mesure pas le décalage.
- **(d) mesure réelle du décalage** (`SPIKE_LAG=1`, ronde de correction 1) : pendant un vrai glisser
  `SendInput` du cadre, un **thread séparé** relève en boucle `GetWindowRect` du cadre **et** de l'appli,
  toutes les 0,25 ms environ. Un relevé est « divergent » quand le décalage de l'appli par rapport au cadre
  (`app.left - frame.right`, `app.top - frame.top`) s'écarte de plus de 1 px du décalage ancré. Un épisode de
  divergence va du premier relevé divergent au premier relevé de nouveau aligné. La mesure est faite 3 fois
  par mode (environ 650 ms par glisser), sur Notepad, Explorer et Chrome.
- **(e)** On fait `SW_HIDE`, puis `SW_SHOW`. On vérifie que l'appli est visible, non masquée par DWM (non
  « cloaked »), qu'elle répond (`SendMessageTimeout(WM_NULL)` < 2 s), que son rect n'a pas changé, qu'elle est
  toujours possédée, et que l'enfant `CoreWindow` existe (pour l'UWP).
- **(f)** On remet `SetWindowLongPtrW(GWLP_HWNDPARENT, owner d'origine)`, puis on vérifie `GW_OWNER`, le rect et
  la barre des tâches.
- **(g)** Point en plus (robustesse en cas de crash) : on détruit le cadre pendant qu'il possède encore l'appli.

## Palette

| Appli | Testée | Fenêtre (classe / processus) |
|---|---|---|
| Notepad | ✅ | `Notepad` / Notepad.exe (Win11, à onglets) |
| Explorer | ✅ | `CabinetWClass` / explorer.exe |
| Windows Terminal | ✅ | `CASCADIA_HOSTING_WINDOW_CLASS` / WindowsTerminal.exe (`wt -w new`) |
| Chrome | ✅ | `Chrome_WidgetWin_1` / chrome.exe (profil jetable `--user-data-dir`) |
| VS Code | ❌ **non testé** | Absent du poste. Seul VS Code **Insiders** est présent, et il était en cours de mise à jour : on n'y a pas touché. |
| Office | ✅ (Word) | `OpusApp` / WINWORD.EXE (`/q /w`, document vierge). Outlook est installé mais n'a pas été lancé, pour ne pas toucher au profil mail de l'utilisateur. |
| Calculatrice (Store) | ✅ | `ApplicationFrameWindow` / ApplicationFrameHost.exe |

## Étape 1 — `spike_movesize`

Hooks hors processus `EVENT_SYSTEM_MOVESIZESTART..END` et `EVENT_OBJECT_LOCATIONCHANGE`, avec
`WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS`. Résultat de la dernière exécution :

| Appli | START | END | LOCATIONCHANGE (OBJID_WINDOW) | Déplacement | Notes |
|---|---|---|---|---|---|
| Notepad | ✅ | ✅ | 12 | 160 px | START→END 320 ms |
| Explorer | ✅ | ✅ | 12 | 160 px | 321 ms |
| Windows Terminal | ✅ | ✅ | 12 | 160 px | 319 ms |
| Chrome | ✅ | ✅ | 11 | 147 px | 299 ms |
| Word | ✅ | ✅ | 12 | 160 px | 321 ms |
| Calculatrice | ✅ | ✅ | 12 | 160 px | 321 ms. L'événement porte le HWND `ApplicationFrameWindow`. |

Notes :

- Pour Notepad, Explorer, Terminal et Chrome, la barre de titre contient des **onglets**. Un point qui ne répond pas
  `HTCAPTION` (par exemple le haut-centre) est un onglet : le glisser **détache l'onglet** et crée une nouvelle
  fenêtre (observé avec Notepad lors d'un premier essai). Il faut donc toujours passer par le hit-test.
- Dans Notepad Win11, un seul processus gère toutes les fenêtres. Au lancement, il restaure la session (les onglets
  de l'utilisateur), et un nouveau lancement peut **fusionner** la nouvelle fenêtre en onglet d'une fenêtre
  existante. La nouvelle HWND disparaît alors en quelques centaines de ms. Le moteur devra le gérer
  (`EVENT_OBJECT_DESTROY` juste après la création).

## Étape 2 — `spike_owner`

### Tableau appli × point

| Appli | owner posé | (a) réduire/restaurer | (b) z-order au clic | (c) barre des tâches / Alt-Tab | (d) suivi | (e) SW_HIDE/SW_SHOW | (f) owner d'origine restauré | (g) cadre détruit |
|---|---|---|---|---|---|---|---|---|
| Notepad | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | appli vivante |
| Explorer | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | appli vivante |
| Windows Terminal | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | appli vivante |
| Chrome | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | appli vivante |
| Word | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | appli vivante |
| Calculatrice (UWP) | ❌ | ❌ | ❌ | ❌ | ✅ | ✅ | ✅ (owner jamais changé) | n/a |

### Notes par point

- **Owner (Calculatrice).** `SetWindowLongPtrW(ApplicationFrameWindow, GWLP_HWNDPARENT, cadre)` échoue avec
  `ERROR_INVALID_PARAMETER` (87), et `GW_OWNER` reste à 0. Les points (a), (b) et (c) échouent donc mécaniquement :
  - la Calculatrice reste visible quand le cadre est réduit ;
  - elle n'est pas au-dessus du cadre après le clic ;
  - son bouton reste dans la barre des tâches.
- **(a)** Sur les 5 autres applis, la réduction du cadre masque l'appli (`IsWindowVisible` passe à false, sans
  masquage DWM). La restauration la ré-affiche, non réduite.
- **(b)** Après le clic, le cadre est au premier plan et l'appli est la fenêtre **juste au-dessus** du cadre, pour
  les 5 applis possédées.
- **(c)** Quand on pose l'owner, le bouton de la barre des tâches disparaît **aussitôt** : « Bloc-notes - 1 fenêtre »,
  « Google Chrome - 1 fenêtre » et « Word - 1 fenêtre » disparaissent ; « Explorateur 2→1 » et « Terminal 2→1 »
  perdent une fenêtre. `WS_EX_APPWINDOW` est absent partout. Pour Alt-Tab, on ne s'appuie que sur la règle
  documentée (une fenêtre possédée sans `WS_EX_APPWINDOW` n'y apparaît pas) : **à confirmer par l'utilisateur
  (tâche 9)**.
- **(d)** Les deux points d'accroche gardent l'appli **en phase dans 100 % des cas**, sur les 6 applis :
  - en pas programmatiques : 40/40 juste après chaque `DeferWindowPos` et 40/40 après chaque pas du cadre ;
  - en vrai glisser : 30/30 à 63/63.

  `DeferWindowPos` inter-processus est synchrone et coûte en moyenne 0,6 à 1,5 ms par replacement (max 5,6 ms,
  Explorer). Ces mesures valent aussi pour la Calculatrice : le replacement ne dépend pas de l'owner.
  Ce « 100 % » vient d'un contrôle fait juste après l'appel synchrone. Il ne départage **pas** les deux points
  d'accroche. La vraie mesure du décalage est ci-dessous.
  **Le retard ou le scintillement visuel est à confirmer par l'utilisateur (tâche 9).**
- **(e)** Sur les 6 applis : `SW_HIDE` masque bien l'appli. Après `SW_SHOW`, elle est visible, non masquée par DWM,
  elle répond, son rect est inchangé et l'owner est conservé. Pour la Calculatrice, l'enfant `CoreWindow` est
  présent avant et après. Il reste une particularité : la Calculatrice masquée **garde** son bouton de barre des
  tâches. Le bon rendu du contenu après ré-affichage, surtout pour les applis GPU (Chrome, Terminal), est **à
  confirmer par l'utilisateur (tâche 9)**.
- **(f)** `GW_OWNER` revient à 0 et le rect d'origine est restauré. **Point important** : le bouton de la barre des
  tâches **ne revient pas** de lui-même après la restauration de l'owner. Il revient après un cycle
  `SW_HIDE` + `SW_SHOWNA`, vérifié sur les 5 applis. Le moteur doit donc faire ce cycle en libérant une fenêtre.
- **(g)** Si le cadre est détruit alors qu'il possède encore l'appli, les 5 applis **survivent** : elles restent
  visibles et `GW_OWNER` repasse à 0. Un crash du cadre ne détruit donc pas les fenêtres hébergées. Ronde de
  correction 1 : le spike remet maintenant l'owner d'origine, puis fait le même cycle `SW_HIDE` + `SW_SHOWNA`
  qu'en (f). Mesuré sur Notepad, Explorer et Chrome, le bouton de l'appli est **absent** de la barre des tâches
  juste après la restauration de l'owner, puis **revient** après le cycle. (Le seul écart restant dans le diff
  est le bouton du cadre de test détruit, `spike_owner.exe`.) La récupération après crash devra donc faire ce
  cycle.

### (d) Décalage mesuré pendant un vrai glisser (thread d'échantillonnage, environ 0,25 ms)

| Appli | Accroche | Replacements | Relevés | Relevés divergents | Épisodes | Médiane | p95 | Max |
|---|---|---|---|---|---|---|---|---|
| Notepad | CHANGED | 122 | 7752 | 2,53 % | 109 | 0,50 ms | 0,75 ms | 1,75 ms |
| Notepad | CHANGING | 92 | 7389 | 3,18 % | 86 | 0,50 ms | 1,25 ms | 1,75 ms |
| Explorer | CHANGED | 174 | 8027 | 3,54 % | 157 | 0,50 ms | 0,75 ms | 1,50 ms |
| Explorer | CHANGING | 117 | 7694 | 6,41 % | 107 | 1,02 ms | 1,75 ms | 2,50 ms |
| Chrome | CHANGED | 166 | 8311 | 3,71 % | 155 | 0,50 ms | 0,76 ms | 3,00 ms |
| Chrome | CHANGING | 193 | 7960 | 5,58 % | 184 | 0,50 ms | 1,00 ms | 1,50 ms |

Lecture des résultats :

- **Contrainte globale** (« aucune fenêtre ne traîne visiblement plus d'environ une frame, 16 ms à 60 Hz ») :
  **respectée** au niveau du gestionnaire de fenêtres. Le pire épisode mesuré dure 3,0 ms et le p95 reste
  ≤ 1,75 ms, soit 5 à 10 fois sous les 16 ms.
- **CHANGED fait mieux sur les 3 applis**, avec moins de relevés divergents (2,5–3,7 % contre 3,2–6,4 %) et un p95
  plus bas (0,75 ms contre 1,0–1,75 ms). Le max n'est pas plus bas partout : Chrome fait 3,0 ms en CHANGED contre
  1,5 ms en CHANGING. Comme prévu, en CHANGING l'appli part *avant* le cadre. La fenêtre de divergence n'en est
  pas plus courte : le replacement inter-processus prend environ 1 ms, et le cadre bouge ensuite.
- **Limite de la mesure** : `GetWindowRect` lit l'état du gestionnaire de fenêtres, pas les pixels composés par
  DWM. Un épisode de moins de 3 ms ne se voit que s'il chevauche le moment où DWM compose une image. Environ 3 %
  du temps est divergent, ce qui donne au pire de l'ordre de 3 % d'images composées avec l'appli décalée d'un pas
  pendant une image. **Le rendu visuel reste à confirmer par l'utilisateur (tâche 9).**

### Meilleur point d'accroche pour (d)

**`WM_WINDOWPOSCHANGED` est retenu.** La mesure réelle du décalage le place devant sur les 3 applis : moins de
relevés divergents, p95 plus bas, et tout reste bien sous les 16 ms. Il a aussi trois avantages de conception :

- il travaille sur le rect **définitif** du cadre, alors que le rect proposé dans `CHANGING` peut encore être
  corrigé (taille min/max, snap) ;
- il est un peu moins coûteux : moyenne plus basse sur 5 applis sur 6 en pas programmatiques ;
- il ne reçoit pas les replacements en double de `CHANGING` (Chrome : 63 contre 37 en vrai glisser).

`WM_WINDOWPOSCHANGING` garde un avantage théorique : l'appli est déplacée *avant* le cadre. Mais la mesure ne
montre aucun gain. Si l'utilisateur voit un décalage d'une image en tâche 9, on essaiera quand même `CHANGING`.

## Étape 4 — Constantes (`src/config.rs`)

| Constante | Valeur | Règle appliquée |
|---|---|---|
| `DRAG_DETECT` | `MoveSize` | Toutes les applis testées émettent START (6/6). |
| `OWNER_MODE` | `Native` | (a), (b) et (c) n'échouent que sur **1** appli (la Calculatrice), sous le seuil de 2. |
| `HIDE_MODE` | `ShowHide` | (e) n'échoue sur aucune appli (0/6). |

La règle « Stop si la majorité de la palette échoue » ne s'applique pas : 5 applis sur 6 passent tout.

## Points ouverts / à confirmer par l'utilisateur (tâche 9)

1. Le retard ou le scintillement visuel pendant le déplacement rapide du cadre, avec `WM_WINDOWPOSCHANGED`
   (et, si besoin, avec `CHANGING`). Au niveau du gestionnaire de fenêtres, le décalage mesuré est ≤ 3 ms
   (p95 ≤ 0,75 ms en CHANGED), mais les pixels composés par DWM n'ont pas été mesurés.
2. L'aspect d'Alt-Tab avec des fenêtres possédées : absence d'entrée séparée, et ce que montre la vignette du cadre.
3. Le rendu correct du contenu après `SW_HIDE`/`SW_SHOW` (Chrome, Terminal, Word).
4. VS Code n'a pas été testé (absent). C'est une appli Electron (`Chrome_WidgetWin_1`), on s'attend donc au même
   comportement que Chrome.
5. **Applis UWP (`ApplicationFrameWindow`)** : on ne peut pas leur donner d'owner. Avec `OWNER_MODE = Native`, le
   moteur doit soit refuser de les ancrer, soit leur appliquer un repli « manuel » fenêtre par fenêtre (z-order,
   réduction, barre des tâches gérés à la main). C'est une décision pour les tâches suivantes.
