# DockEveryThing — Plan 1 : moteur de dock

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Un exe Rust natif qui affiche un cadre façon VS. Quand on glisse n'importe quelle fenêtre Windows, des guides de dock apparaissent ; la fenêtre lâchée sur un guide est dockée (split ou onglet). Le cadre se comporte en bloc : le déplacer, le redimensionner ou le réduire agit sur toutes les fenêtres dockées. La fermeture ferme les applis, et aucune fenêtre n'est jamais perdue.

**Architecture:** Approche « gestionnaire de fenêtres » : les fenêtres tierces restent top-level et sont pilotées de l'extérieur (`SetWinEventHook` hors-processus, `DeferWindowPos`, owner `GWLP_HWNDPARENT`). Le cœur, c'est-à-dire le layout, la géométrie des guides, le contrôleur et le journal de sécurité, est en Rust pur et testé unitairement derrière un trait `WindowOps`. La couche Win32 (hooks, cadre Direct2D, overlay layered, tray) est fine et vérifiée à la main.

**Tech Stack:** Rust stable (MSVC), crate `windows` (dernière version au moment de la tâche 0), `serde` + `serde_json`, `embed-manifest` (build.rs).

**Spec:** `docs/superpowers/specs/2026-12-02-dockeverything-design.md`

**Hors de ce plan (→ Plan 2) :** sauvegarde et restauration (`last.json`, layouts nommés, `AppSpec`, attribution, relance des slots vides), panneaux latéraux gauche et droit avec auto-hide, barre d'outils Sauvegarder/Restaurer. Le plan 1 laisse un point d'accroche `Controller::on_before_close` vide pour la sauvegarde.

## Global Constraints

- Windows 10 21H2+ et Windows 11 ; DPI Per-Monitor V2 déclaré dans le manifest.
- Un seul exe natif, sans runtime. Cibles : exe < 5 Mo (release), RAM < 30 Mo, CPU ~0 % au repos (pas de timer actif hors drag ou fermeture).
- **Interdits** : `SetParent`, injection de DLL, hooks in-process dans les processus tiers (`WINEVENT_OUTOFCONTEXT` uniquement), modification **permanente** de style d'une fenêtre tierce.
- Toute modification d'une fenêtre tierce (owner, visibilité, style temporaire) est journalisée **avant** d'être appliquée, et annulée à l'undock, à la sortie, sur panic et au démarrage suivant.
- Un seul cadre.
- Les applis lancées en admin sont ignorées si DockEveryThing ne l'est pas.
- Seuil d'undock : la fenêtre est lâchée à plus de 20 px (DIP) de son emplacement.
- Fermeture : `WM_CLOSE` envoyé à toutes les fenêtres dockées, attente de 10 s au maximum, puis libération des survivantes. Jamais de kill.
- Fluidité : pendant un déplacement rapide du cadre, aucune fenêtre ne traîne visiblement plus d'environ une frame (16 ms à 60 Hz).
- Les applis dockées sont absentes de la barre des tâches et d'Alt-Tab.
- Commandes shell : préfixer par `rtk` (préférence de l'utilisateur).

## Review Focus

1. **Fenêtre détruite pendant un drag** (entre `MOVESIZESTART` et `END`) → l'overlay se cache, l'état revient à `Idle`, pas de panic. Test : tâche 7, `destroyed_during_drag_resets_state`.
2. **Dock d'une fenêtre minimisée ou maximisée** → restaurée puis placée. Test : tâche 7, `docking_restores_minmax_first`.
3. **Cadre trop petit pour les tailles minimales** → aucun rectangle de largeur ou de hauteur négative. Test : tâche 2, `tiny_client_never_yields_negative_sizes`.
4. **Fenêtre déjà dockée lâchée sur un autre guide** → déplacée, jamais dupliquée. Test : tâche 7, `redock_moves_without_duplicating`.
5. **`set_owner` qui échoue** (fenêtre élevée, morte entre-temps) → pas de slot créé, journal inchangé, fenêtre intacte. Test : tâche 7, `owner_failure_leaves_window_untouched`.

---

## Arborescence

```
Cargo.toml
build.rs                     manifest PerMonitorV2 (embed-manifest)
src/main.rs                  point d'entrée : rescue au démarrage, panic hook, boucle de messages
src/geom.rs                  Rect, Point (pur)
src/layout.rs                arbre Split/TabGroup, dock/remove/compute/drag_splitter (pur)
src/guides.rs                géométrie des guides, hit-test, rectangle d'aperçu (pur)
src/framehit.rs              hit-test barre d'onglets / séparateurs du cadre (pur)
src/ops.rs                   trait WindowOps + compensate() (pur) + FakeOps (cfg(test))
src/safety.rs                Journal (serde) + release_all (pur via WindowOps)
src/candidate.rs             WinAttrs + is_dock_candidate (pur)
src/controller.rs            état de l'appli, machine de drag, fermeture (pur via WindowOps)
src/config.rs                OwnerMode, HideMode, DragDetect (constantes fixées par les spikes)
src/win/mod.rs
src/win/ops_win32.rs         impl WindowOps pour Win32
src/win/attrs.rs             lecture de WinAttrs d'un HWND
src/win/tracker.rs           SetWinEventHook → file d'événements → WM_APP vers le cadre
src/win/frame.rs             fenêtre cadre + rendu Direct2D/DirectWrite
src/win/overlay.rs           fenêtre layered des guides
src/win/tray.rs              icône de notification + menu
examples/spike_movesize.rs   spikes jetables (tâche 1)
examples/spike_owner.rs
docs/spike-results.md
```

---

### Task 0 : Outillage et squelette

**Files:**
- Create: `Cargo.toml`, `build.rs`, `src/main.rs`, `.gitignore`

**Interfaces:**
- Produces : un crate binaire `dockeverything` qui compile, un dépôt git.

- [ ] **Step 1 : Installer Rust** : `winget install Rustlang.Rustup`, puis `rustup default stable-x86_64-pc-windows-msvc`. Si `link.exe` manque, installer les « Visual Studio Build Tools » avec la charge « C++ build tools ».
  Vérifier : `rtk proxy rustc --version` affiche `rustc 1.x`.
- [ ] **Step 2 : `git init` dans `D:\DockEveryThing`** ; `.gitignore` contient `/target`.
- [ ] **Step 3 : `cargo init --name dockeverything`**, puis `cargo add windows serde serde_json` (serde avec la feature `derive`) et `cargo add --build embed-manifest`. Features de `windows` à activer : `Win32_Foundation`, `Win32_UI_WindowsAndMessaging`, `Win32_UI_Accessibility`, `Win32_Graphics_Dwm`, `Win32_Graphics_Direct2D`, `Win32_Graphics_Direct2D_Common`, `Win32_Graphics_DirectWrite`, `Win32_Graphics_Gdi`, `Win32_UI_Shell`, `Win32_UI_HiDpi`, `Win32_System_Threading`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_System_Com`.
- [ ] **Step 4 : `build.rs`** : `embed_manifest(new_manifest("DockEveryThing").dpi_awareness(DpiAwareness::PerMonitorV2))` si `CARGO_CFG_WINDOWS` est défini. `main.rs` porte `#![windows_subsystem = "windows"]` en release seulement (`cfg_attr(not(debug_assertions), ...)`).
- [ ] **Step 5 : Vérifier** : `rtk cargo build` passe et `rtk cargo test` passe (0 test).
- [ ] **Step 6 : Commit** de la spec, du plan et du squelette : `chore: scaffold rust crate`.

---

### Task 1 : Spikes — go/no-go (jetables)

**Files:**
- Create: `examples/spike_movesize.rs`, `examples/spike_owner.rs`, `docs/spike-results.md`, `src/config.rs`

**Interfaces:**
- Produces, dans `src/config.rs` :
  ```rust
  pub enum OwnerMode { Native, Manual }
  pub enum HideMode { ShowHide, OffScreen }
  pub enum DragDetect { MoveSize, MoveSizeOrMouse }
  pub const OWNER_MODE: OwnerMode; pub const HIDE_MODE: HideMode; pub const DRAG_DETECT: DragDetect;
  ```

Palette de test : Notepad, Explorer, Windows Terminal, Chrome, VS Code, Outlook (ou une autre appli Office), Calculatrice (Store).

- [ ] **Step 1 : `spike_movesize`.** Hook `EVENT_SYSTEM_MOVESIZESTART..EVENT_SYSTEM_MOVESIZEEND` plus `EVENT_OBJECT_LOCATIONCHANGE`, hors-processus. Le spike logue HWND, classe et processus. Pour chaque appli de la palette, glisser la fenêtre par sa barre de titre et noter si START et END arrivent.
- [ ] **Step 2 : `spike_owner`.** Une fenêtre « cadre » vide, plus un argument HWND. On applique `SetWindowLongPtrW(h, GWLP_HWNDPARENT, frame)` et `DeferWindowPos` à côté du cadre, avec compensation via `DWMWA_EXTENDED_FRAME_BOUNDS`. On note, par appli : (a) réduire/restaurer le cadre, (b) le z-order au clic sur le cadre, (c) l'absence de la barre des tâches et d'Alt-Tab, (d) les fenêtres qui suivent quand on déplace le cadre vite (en replaçant dans `WM_WINDOWPOSCHANGED`, puis dans `WM_WINDOWPOSCHANGING`), (e) `SW_HIDE` puis `SW_SHOW` : l'appli se comporte-t-elle bien ? (f) la restauration de l'owner d'origine.
- [ ] **Step 3 : Consigner** dans `docs/spike-results.md` un tableau appli × point avec ✅ ou ❌ et des notes.
- [ ] **Step 4 : Fixer les constantes** de `config.rs` selon les règles suivantes :
  - `DRAG_DETECT = MoveSizeOrMouse` si une appli de la palette n'émet pas START ; sinon `MoveSize`.
  - `OWNER_MODE = Manual` si (a), (b) ou (c) échoue sur 2 applis ou plus ; sinon `Native`.
  - `HIDE_MODE = OffScreen` si (e) échoue sur une appli ou plus ; sinon `ShowHide`.
  - Noter dans le résultat du spike le meilleur des deux points d'accroche de (d).
  - **Stop** et retour vers l'utilisateur seulement si la majorité de la palette échoue malgré ces replis.
- [ ] **Step 5 : Commit** : `spike: validate WM approach, record results`.

---

### Task 2 : Géométrie et layout (pur)

**Files:**
- Create: `src/geom.rs`, `src/layout.rs` (tests dans `#[cfg(test)] mod tests`)

**Interfaces:**
- Produces :
  ```rust
  // geom.rs
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)] pub struct Point { pub x: i32, pub y: i32 }
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)] pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
  impl Rect { pub const fn new(x,y,w,h) -> Self; pub fn contains(&self, p: Point) -> bool /* bords droit/bas exclus */;
              pub fn center(&self) -> Point; pub fn distance_to(&self, other: &Rect) -> i32 /* max(|dx|,|dy|) des origines */ }
  // layout.rs
  pub type SlotId = u32; pub type GroupId = u32;
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Orientation { Horizontal /* gauche→droite */, Vertical /* haut→bas */ }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Side { Left, Right, Top, Bottom }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum DropTarget { Root, Group { group: GroupId, side: Option<Side> /* None = centre/onglet */ }, FrameEdge(Side) }
  pub struct Metrics { pub tab_strip_h: i32, pub splitter: i32, pub min_pane: i32 }
  #[derive(Clone, Debug, PartialEq, Eq)] pub struct SplitterId { pub path: Vec<usize>, pub index: usize }
  pub struct GroupGeom { pub id: GroupId, pub strip: Rect, pub content: Rect, pub slots: Vec<SlotId>, pub active: usize }
  pub struct SplitterGeom { pub id: SplitterId, pub rect: Rect, pub orientation: Orientation }
  pub struct Computed { pub groups: Vec<GroupGeom>, pub splitters: Vec<SplitterGeom> }
  impl Layout {
    pub fn new() -> Self; pub fn is_empty(&self) -> bool;
    pub fn dock(&mut self, slot: SlotId, target: DropTarget);
    pub fn remove(&mut self, slot: SlotId) -> bool;
    pub fn activate(&mut self, slot: SlotId);
    pub fn group_of(&self, slot: SlotId) -> Option<GroupId>;
    pub fn slots(&self) -> Vec<SlotId>;
    pub fn compute(&self, client: Rect, m: &Metrics) -> Computed;
    pub fn drag_splitter(&mut self, id: &SplitterId, pos_px: i32, client: Rect, m: &Metrics);
  }
  ```

Règles :
- **`Group{side: Some(s)}`** : si le parent est un Split de même orientation (Left/Right → Horizontal, Top/Bottom → Vertical), on insère le nouveau groupe à côté, en coupant le ratio du groupe cible en deux. Sinon, on remplace le groupe par un Split `[nouveau, cible]` ou `[cible, nouveau]` à 0.5/0.5.
- **`FrameEdge(s)`** : nouveau groupe sur le bord de la racine avec un ratio de 0.25. Si la racine est déjà un Split de cette orientation, on l'insère en tête ou en queue et les autres ratios sont multipliés par 0.75.
- **`Root`** : uniquement quand le layout est vide. Ailleurs, il équivaut à `Group{group: <premier groupe>, side: None}`.
- **Docker un slot déjà présent** : le retirer d'abord (`remove`), puis docker.
- **`remove`** : si le groupe devient vide, on le supprime et on répartit son ratio proportionnellement entre ses frères. Un Split à un seul enfant est remplacé par cet enfant. `active` est borné à `len-1`.
- **`compute`** : espace disponible = taille − `splitter × (n−1)` ; chaque enfant reçoit `floor(dispo × ratio)` et le dernier prend le reste. Puis chaque enfant est porté à `min_pane` au minimum, en prenant sur le plus grand voisin, mais sans jamais rendre de taille négative : si c'est impossible, les tailles sont écrasées à `max(0, …)`. Bande d'onglets = `tab_strip_h` du haut du groupe, contenu = le reste (borné à ≥ 0).
- **`drag_splitter`** : `pos_px` est la coordonnée gauche ou haute voulue du séparateur. On recalcule les deux ratios voisins en bornant chaque côté à `min_pane`.

`const M: Metrics = Metrics { tab_strip_h: 30, splitter: 6, min_pane: 80 };`

- [ ] **Step 1 : Écrire les tests qui échouent :**
  ```rust
  #[test] fn dock_into_empty_layout_creates_single_group() {
      let mut l = Layout::new(); l.dock(1, DropTarget::Root);
      let c = l.compute(Rect::new(0, 0, 1000, 800), &M);
      assert_eq!(c.groups.len(), 1);
      assert_eq!(c.groups[0].strip, Rect::new(0, 0, 1000, 30));
      assert_eq!(c.groups[0].content, Rect::new(0, 30, 1000, 770));
      assert_eq!((c.groups[0].slots.clone(), c.groups[0].active), (vec![1], 0));
  }
  #[test] fn dock_group_right_splits_in_half() {
      // dock 1 Root ; dock 2 Group{g1, Some(Right)} ; client 1006×800
      // groups[0].content == Rect::new(0,30,500,770) ; groups[1].content == Rect::new(506,30,500,770)
      // splitters.len()==1 && splitters[0].rect == Rect::new(500,0,6,800)
  }
  #[test] fn dock_center_adds_tab_and_activates() { /* slots == [1,2], active == 1, 1 seul groupe */ }
  #[test] fn frame_edge_left_takes_quarter() {
      // dock 1 Root ; dock 2 FrameEdge(Left) ; client 1006×800
      // groupe de 2 : content.x==0 && content.w==250 ; groupe de 1 : content.x==256 && content.w==750
  }
  #[test] fn same_orientation_insert_stays_flat() {
      // dock 1 Root ; 2 à droite de g1 ; 3 à droite de g(2) ; client 1012×800 (dispo 1000)
      // 3 groupes au même niveau, largeurs [500, 250, 250], splitters.len()==2
  }
  #[test] fn removing_last_slot_of_group_collapses_split() { /* 1 Root, 2 Right, remove(2) → 1 groupe pleine largeur, 0 splitter */ }
  #[test] fn remove_last_slot_empties_layout() { /* is_empty() && compute(..).groups.is_empty() */ }
  #[test] fn redocking_existing_slot_moves_it() { /* 1 Root, 2 Center, dock(2, Group{g1, Some(Bottom)}) → slots() trié == [1,2], 2 groupes */ }
  #[test] fn splitter_drag_respects_min_pane() { /* split 1006 ; drag_splitter(pos 10) → groups[0].content.w == 80 */ }
  #[test] fn tiny_client_never_yields_negative_sizes() {
      // 3 groupes ; compute(Rect::new(0,0,50,20)) → pour tout groupe et splitter : w >= 0 && h >= 0
  }
  ```
- [ ] **Step 2 : Vérifier l'échec** : `rtk cargo test layout` doit échouer avec des erreurs de compilation (types absents).
- [ ] **Step 3 : Implémenter** `geom.rs` et `layout.rs` selon les interfaces et les règles. Les nœuds stockent `ratios: Vec<f32>` normalisés (somme = 1). Ids attribués par un compteur `next_group`.
- [ ] **Step 4 : Vérifier le succès** : `rtk cargo test layout` → tout passe.
- [ ] **Step 5 : Commit** : `feat(layout): tree model with dock/remove/compute`.

---

### Task 3 : Géométrie des guides (pur)

**Files:**
- Create: `src/guides.rs`

**Interfaces:**
- Consumes : `Rect`, `Point`, `Computed`, `DropTarget`, `Side`, `GroupId`.
- Produces :
  ```rust
  pub struct Guide { pub rect: Rect, pub target: DropTarget }
  pub fn guides(client_screen: Rect, computed: &Computed, cursor: Point, scale: f32) -> Vec<Guide>;
  pub fn hit(guides: &[Guide], cursor: Point) -> Option<DropTarget>;
  pub fn preview_rect(target: DropTarget, computed: &Computed, client_screen: Rect) -> Rect;
  ```

Règles (taille d'un guide `g = round(32 × scale)`, écart `gap = round(4 × scale)`) :
- **Layout vide** : un seul guide `Root`, centré sur le client.
- **Sinon, 4 guides de bord `FrameEdge`**, centrés sur chaque bord du client, à `round(8 × scale)` à l'intérieur.
- **Plus, si le curseur est dans le `content` d'un groupe**, une croix de 5 guides centrée sur ce contenu : centre (`side: None`), puis gauche, droite, haut et bas, chacun à `g + gap` du centre.
- **`preview_rect`** : `Root` → client ; groupe centre → `content` du groupe ; groupe côté → la moitié correspondante de `content` ; `FrameEdge` → le quart correspondant du client.
- `computed` est exprimé en coordonnées client ; ajouter `client_screen.x/y` pour passer à l'écran.

- [ ] **Step 1 : Tests :**
  ```rust
  #[test] fn empty_layout_has_single_root_guide() { /* guides().len()==1 && target==Root && rect centré sur le client */ }
  #[test] fn cursor_outside_groups_gives_only_edges() { /* 4 guides, tous FrameEdge */ }
  #[test] fn cursor_in_group_adds_cross() { /* 9 guides ; hit(centre du contenu) == Some(Group{g, side: None}) */ }
  #[test] fn guides_scale_with_dpi() { /* scale 1.5 → guide.rect.w == 48 */ }
  #[test] fn preview_left_half_of_group() { /* content (0,30,1000,770) client à (100,100) → Rect::new(100,130,500,770) */ }
  #[test] fn preview_frame_edge_right_quarter() { /* client (0,0,1000,800) → Rect::new(750,0,250,800) */ }
  ```
- [ ] **Step 2 : Vérifier l'échec** : `rtk cargo test guides` → FAIL.
- [ ] **Step 3 : Implémenter** `guides.rs`.
- [ ] **Step 4 : Vérifier le succès** : `rtk cargo test guides` → PASS.
- [ ] **Step 5 : Commit** : `feat(guides): dock guide geometry and hit-test`.

---

### Task 4 : WindowOps, compensation et journal de sécurité (pur)

**Files:**
- Create: `src/ops.rs`, `src/safety.rs`

**Interfaces:**
- Produces :
  ```rust
  // ops.rs
  pub type Hwnd = isize;
  #[derive(Debug)] pub struct OpError;
  pub trait WindowOps {
      fn is_alive(&self, h: Hwnd) -> bool;
      fn owner(&self, h: Hwnd) -> Option<Hwnd>;
      fn set_owner(&mut self, h: Hwnd, owner: Option<Hwnd>) -> Result<(), OpError>;
      fn set_visible(&mut self, h: Hwnd, visible: bool);
      fn restore_if_minmax(&mut self, h: Hwnd);
      fn place(&mut self, batch: &[(Hwnd, Rect)]);       // rectangles VISIBLES, écran ; l'impl compense
      fn post_close(&mut self, h: Hwnd);
      fn set_tool_window(&mut self, h: Hwnd, on: bool);  // OwnerMode::Manual uniquement
  }
  pub fn compensate(visual: Rect, window_rect: Rect, frame_bounds: Rect) -> Rect;
  #[cfg(test)] pub struct FakeOps { /* état par hwnd + log des appels */ }
  // safety.rs
  #[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)] pub struct Entry { pub original_owner: Option<i64>, pub hidden_by_us: bool, pub tool_window_added: bool }
  #[derive(Serialize, Deserialize, Default)] pub struct Journal { pub entries: BTreeMap<i64, Entry> }
  impl Journal {
      pub fn load(path: &Path) -> Journal;              // absent ou corrompu → vide
      pub fn save(&self, path: &Path) -> io::Result<()>; // écriture .tmp puis rename
      pub fn record(&mut self, h: Hwnd, original_owner: Option<Hwnd>); // ne réécrase pas une entrée existante
      pub fn set_hidden(&mut self, h: Hwnd, hidden: bool);
      pub fn set_tool_window(&mut self, h: Hwnd, on: bool);
      pub fn release(&mut self, h: Hwnd, ops: &mut dyn WindowOps); // restaure puis oublie
      pub fn release_all(&mut self, ops: &mut dyn WindowOps);
  }
  pub fn journal_path() -> PathBuf; // %LOCALAPPDATA%\DockEveryThing\state.json
  ```

- [ ] **Step 1 : Tests :**
  ```rust
  #[test] fn compensate_expands_by_invisible_borders() {
      // window_rect (100,100,800,600), frame_bounds (107,100,786,593), visual (0,0,400,300)
      assert_eq!(compensate(v, w, f), Rect::new(-7, 0, 414, 307));
  }
  #[test] fn release_restores_owner_visibility_and_style() {
      // FakeOps : h=10, owner d'origine None ; record(10, None) ; set_owner(10, Some(99)) ; set_hidden(10, true) ; set_tool_window(10, true)
      // release(10) → fake.owner(10)==None && visible(10) && !tool_window(10) && journal vide
  }
  #[test] fn release_all_skips_dead_windows() { /* hwnd mort : aucun appel ops ; journal vide quand même */ }
  #[test] fn record_keeps_first_original_owner() { /* record(10, Some(5)) puis record(10, Some(99)) → original_owner == Some(5) */ }
  #[test] fn journal_roundtrip_and_corrupt_file() { /* save puis load == ; fichier "garbage" → load vide */ }
  ```
- [ ] **Step 2 : Vérifier l'échec** : `rtk cargo test ops safety` → FAIL.
- [ ] **Step 3 : Implémenter.** `FakeOps` garde un `HashMap<Hwnd, FakeWin{alive, owner, visible, tool, minmax, rect, closed}>`, et `set_owner` renvoie `Err` si `fail_owner` contient le hwnd.
- [ ] **Step 4 : Vérifier le succès** : PASS.
- [ ] **Step 5 : Commit** : `feat(safety): window ops trait and rescue journal`.

---

### Task 5 : Filtre des candidats et hit-test du cadre (pur)

**Files:**
- Create: `src/candidate.rs`, `src/framehit.rs`

**Interfaces:**
- Produces :
  ```rust
  // candidate.rs
  pub struct WinAttrs { pub visible: bool, pub cloaked: bool, pub has_caption: bool, pub tool_window: bool,
                        pub has_owner: bool, pub is_ours: bool, pub inaccessible: bool, pub class: String, pub w: i32, pub h: i32 }
  pub fn is_dock_candidate(a: &WinAttrs) -> bool;
  // framehit.rs
  pub enum FrameHit { Tab(SlotId), TabClose(SlotId), Splitter(SplitterId), None }
  pub fn tab_rects(g: &GroupGeom, scale: f32) -> Vec<(SlotId, Rect /*onglet*/, Rect /*croix*/)>;
  pub fn frame_hit(c: &Computed, p: Point, scale: f32) -> FrameHit;
  ```

Règles :
- **Candidat** si `visible && !cloaked && has_caption && !tool_window && !has_owner && !is_ours && !inaccessible && w >= 100 && h >= 100` et si `class` n'est pas dans `["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW"]`.
- **Onglet** : largeur `min(round(200 × scale), strip.w / n)`. Croix : carré de `round(16 × scale)`, centré verticalement, à `round(4 × scale)` du bord droit de l'onglet.

- [ ] **Step 1 : Tests :** `normal_app_is_candidate`, `taskbar_is_not_candidate`, `owned_or_tool_window_is_not_candidate`, `tiny_window_is_not_candidate`, `tabs_shrink_when_crowded` (strip de 300 de large avec 3 slots → largeur 100), `hit_close_box_before_tab` (point dans la croix → `TabClose`), `hit_splitter`.
- [ ] **Step 2 : Vérifier l'échec** → FAIL. **Step 3 : Implémenter.** **Step 4 : Vérifier le succès** → PASS.
- [ ] **Step 5 : Commit** : `feat: candidate filter and frame hit-test`.

---

### Task 6 : Couche Win32 — ops, attributs et tracker

**Files:**
- Create: `src/win/mod.rs`, `src/win/ops_win32.rs`, `src/win/attrs.rs`, `src/win/tracker.rs`

**Interfaces:**
- Consumes : `WindowOps`, `compensate`, `WinAttrs`, `config::*`.
- Produces :
  ```rust
  pub struct Win32Ops { pub hide_mode: HideMode }   // impl WindowOps
  pub fn read_attrs(h: Hwnd, our_pid: u32) -> WinAttrs;
  pub enum TrackEvent { DragStart(Hwnd), DragEnd(Hwnd), Moved(Hwnd), Destroyed(Hwnd), TitleChanged(Hwnd) }
  pub const WM_TRACK: u32 = WM_APP + 1;
  pub fn start_tracker(notify: HWND) -> Tracker;          // installe les hooks ; Drop les retire
  pub fn drain_events() -> Vec<TrackEvent>;              // file thread_local remplie par le callback
  ```

- [ ] **Step 1 : `Win32Ops`.**
  - `place` : `BeginDeferWindowPos(n)`. Pour chaque entrée, `GetWindowRect` et `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`, puis `compensate`, puis `DeferWindowPos(..., SWP_NOACTIVATE | SWP_NOZORDER)`. En `OwnerMode::Manual`, sans `SWP_NOZORDER` et avec `hWndInsertAfter = GetWindow(frame, GW_HWNDPREV)`. Enfin `EndDeferWindowPos`.
  - `set_visible` en `HideMode::OffScreen` : déplacer à (-32000, -32000) et mémoriser le dernier rectangle, au lieu de `ShowWindow(SW_HIDE)`.
  - `set_owner` : `SetLastError(0)` puis `SetWindowLongPtrW(GWLP_HWNDPARENT)`. C'est un `Err` si le retour vaut 0 et `GetLastError != 0`.
  - `inaccessible` dans `read_attrs` : `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` échoue, ou `GetTokenInformation(TokenElevation)` dit que le processus est élevé alors que nous ne le sommes pas.
- [ ] **Step 2 : Tracker.**
  - Hooks `WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS` sur `MOVESIZESTART..MOVESIZEEND`, `OBJECT_LOCATIONCHANGE`, `OBJECT_DESTROY` et `OBJECT_NAMECHANGE` (→ `TitleChanged`), filtrés à `idObject == OBJID_WINDOW && idChild == CHILDID_SELF`. Le callback pousse dans la file puis fait `PostMessageW(notify, WM_TRACK)`.
  - Si `DRAG_DETECT == MoveSizeOrMouse` : un `Moved(h)` reçu alors que `GetAsyncKeyState(VK_LBUTTON) < 0` et hors move-size natif synthétise `DragStart(h)`. Ensuite, un timer de 16 ms démarré par le cadre (tâche 8) émet `DragEnd(h)` quand le bouton est relâché.
- [ ] **Step 3 : Vérifier à la main** : `rtk cargo build`, plus un `examples/track_log.rs` qui logue les `TrackEvent`. Glisser Notepad doit loguer `DragStart`, des `Moved` puis `DragEnd`.
- [ ] **Step 4 : Commit** : `feat(win): win32 ops, attrs and event tracker`.

---

### Task 7 : Contrôleur (pur, testé via FakeOps)

**Files:**
- Create: `src/controller.rs`

**Interfaces:**
- Consumes : `Layout`, `guides::*`, `framehit::*`, `WindowOps`, `Journal`, `config::*`.
- Produces :
  ```rust
  pub struct Slot { pub hwnd: Option<Hwnd>, pub title: String }
  pub enum DragState { Idle, Foreign { hwnd: Hwnd }, Docked { hwnd: Hwnd, slot: SlotId, origin: Rect } }
  pub struct OverlayState { pub guides: Vec<Guide>, pub highlighted: Option<usize>, pub preview: Option<Rect> } // vide = caché
  pub struct Controller<O: WindowOps> { /* layout, slots: HashMap<SlotId,Slot>, by_hwnd, drag, journal, journal_path: Option<PathBuf>, ops: O, frame: Hwnd, client_screen: Rect, scale: f32, minimized: bool, closing: Option<Instant> */ }
  impl<O: WindowOps> Controller<O> {
      pub fn new(ops: O, frame: Hwnd, journal_path: Option<PathBuf>) -> Self;
      pub fn on_drag_start(&mut self, h: Hwnd, candidate: bool, window_rect: Rect);
      pub fn on_drag_move(&mut self, cursor: Point);
      pub fn on_drag_end(&mut self, h: Hwnd, cursor: Point, window_rect: Rect);
      pub fn on_destroyed(&mut self, h: Hwnd);
      pub fn on_frame_changed(&mut self, client_screen: Rect, scale: f32, minimized: bool);
      pub fn on_tab_clicked(&mut self, slot: SlotId);
      pub fn on_slot_close(&mut self, slot: SlotId);
      pub fn on_splitter_drag(&mut self, id: &SplitterId, pos_px: i32);
      pub fn on_set_title(&mut self, h: Hwnd, title: String);
      pub fn on_before_close(&mut self) {}                 // point d'accroche Plan 2
      pub fn begin_shutdown(&mut self, now: Instant);
      pub fn shutdown_tick(&mut self, now: Instant) -> bool; // true = on peut quitter
      pub fn release_all(&mut self);                        // menu tray « Libérer toutes les fenêtres »
      pub fn overlay(&self) -> &OverlayState;
      pub fn computed(&self) -> Computed;
  }
  ```

Comportement :
- **`on_drag_start`** : si le hwnd est docké → `Docked{origin: rectangle de son emplacement}`. Sinon, si c'est un candidat → `Foreign`. Sinon, on ignore. Dans les deux premiers cas, on calcule l'overlay.
- **`on_drag_move`** : on recalcule les guides avec le curseur, la surbrillance et l'aperçu.
- **`on_drag_end`**, si `hit` est trouvé : un nouveau slot est créé pour un `Foreign`, puis on enchaîne journal `record` (et `save`), `restore_if_minmax`, `set_owner(Some(frame))` (en `Native`) ou `set_tool_window(true)` (en `Manual`), `layout.dock`, et `relayout`. Si `set_owner` échoue : pas de slot ni d'entrée de journal (on oublie l'entrée).
- **`on_drag_end` sur un `Docked`** :
  - sans `hit` et avec `distance_to(origin) > round(20 × scale)` → undock : `layout.remove`, `journal.release`, et le slot est supprimé ;
  - sans `hit` et à 20 px ou moins → `relayout` (recalage) ;
  - avec `hit` → `layout.dock` (déplacement).
- **Dans tous les cas**, l'overlay est vidé et l'état revient à `Idle`.
- **`relayout`** : `place` en une passe pour les slots actifs vivants. Les slots inactifs sont mis en `set_visible(false)` avec journal `set_hidden`, et l'actif en `set_visible(true)`. En `Manual` avec `minimized` à true, on cache tout.
- **`on_destroyed`** : si `drag` porte sur ce hwnd → `Idle` et overlay vide. Le slot garde son titre avec `hwnd = None` (onglet grisé), et l'entrée de journal est oubliée.
- **`on_slot_close`** : si le slot a un hwnd vivant → `post_close` (le slot sera vidé par `on_destroyed`). Sinon, `layout.remove` et le slot est supprimé.
- **`begin_shutdown`** : `on_before_close()`, puis on rend visibles les fenêtres cachées, puis `post_close` pour toutes.
- **`shutdown_tick`** : true quand plus aucun slot n'est vivant, ou quand `now - start >= 10 s`. Dans ce dernier cas, `journal.release_all` d'abord.

- [ ] **Step 1 : Tests (FakeOps, client_screen (0,0,1000,800), scale 1.0) :**
  ```rust
  #[test] fn drag_foreign_onto_root_docks_and_owns() {
      // on_drag_start(10, true, r) ; on_drag_end(10, centre du client, r)
      // fake.owner(10)==Some(FRAME) && fake.rect(10)==content du groupe && journal contient 10
  }
  #[test] fn non_candidate_is_ignored() { /* on_drag_start(10,false,..) → overlay().guides.is_empty() */ }
  #[test] fn drop_outside_guides_does_nothing() { /* layout vide après end loin des guides ; ops sans appel set_owner */ }
  #[test] fn docking_restores_minmax_first() { /* fake minmax=true → après dock, le log montre restore_if_minmax avant place */ }
  #[test] fn redock_moves_without_duplicating() { /* 10 et 11 dockés ; drag de 10 sur le bord droit du groupe de 11 → layout.slots().len()==2 */ }
  #[test] fn undock_beyond_threshold_releases() { /* drag de 10 relâché à 21 px de l'origine, sans hit → owner(10)==None, journal vide */ }
  #[test] fn small_move_snaps_back() { /* 20 px → toujours docké, place rappelé avec l'emplacement */ }
  #[test] fn inactive_tab_hidden_active_shown() { /* 10 puis 11 au centre → visible(11) && !visible(10) ; on_tab_clicked(slot 10) → l'inverse */ }
  #[test] fn destroyed_during_drag_resets_state() { /* drag_start(10) ; on_destroyed(10) → overlay vide ; drag_end(10,..) sans panic, layout inchangé */ }
  #[test] fn destroyed_docked_window_keeps_greyed_slot() { /* slot.hwnd==None, layout.slots() contient toujours le slot */ }
  #[test] fn owner_failure_leaves_window_untouched() { /* fail_owner={10} → layout vide, journal vide, owner(10) inchangé */ }
  #[test] fn frame_move_replaces_all_in_one_batch() { /* 3 dockés ; on_frame_changed décalé de +50 → un seul appel place contenant 3 entrées */ }
  #[test] fn shutdown_closes_then_releases_after_10s() {
      // 2 dockés ; begin_shutdown(t0) → les 2 closed ; 10 refuse (reste vivant), 11 meurt (on_destroyed)
      // shutdown_tick(t0+9s)==false ; shutdown_tick(t0+10s)==true && owner(10)==None && visible(10)
  }
  ```
- [ ] **Step 2 : Vérifier l'échec** : `rtk cargo test controller` → FAIL.
- [ ] **Step 3 : Implémenter** `controller.rs`.
- [ ] **Step 4 : Vérifier le succès** : `rtk cargo test` → tout passe.
- [ ] **Step 5 : Commit** : `feat(controller): drag state machine, relayout, shutdown`.

---

### Task 8 : Cadre, overlay, tray et main

**Files:**
- Create: `src/win/frame.rs`, `src/win/overlay.rs`, `src/win/tray.rs`
- Modify: `src/main.rs`

**Interfaces:**
- Consumes : `Controller<Win32Ops>`, `TrackEvent`, `drain_events`, `read_attrs`, `frame_hit`, `tab_rects`, `Journal`, `journal_path`.
- Produces : l'application exécutable.

- [ ] **Step 1 : `main.rs`.**
  - Au démarrage, `Journal::load(journal_path())` ; s'il n'est pas vide, `release_all(&mut Win32Ops)` puis `save`.
  - `std::panic::set_hook`, qui recharge le journal depuis le disque, fait `release_all` puis appelle le hook par défaut.
  - Créer le cadre, l'overlay et le tray, démarrer le tracker, puis lancer la boucle `GetMessageW`.
- [ ] **Step 2 : `frame.rs`.**
  - Fenêtre `WS_OVERLAPPEDWINDOW` titrée « DockEveryThing », de 1280×800 DIP. Le `Controller` est stocké dans `GWLP_USERDATA`.
  - Messages :
    - `WM_TRACK` → `drain_events` puis dispatch. `DragStart` passe par `read_attrs` (candidat) + `GetWindowRect`. Pendant un drag, timer de 16 ms : `GetCursorPos` → `on_drag_move`, plus la fin synthétique si `MoveSizeOrMouse`.
    - `WM_WINDOWPOSCHANGED` (ou `WM_WINDOWPOSCHANGING` si `docs/spike-results.md` l'a désigné) et `WM_SIZE` → `on_frame_changed` (client converti en écran, `scale = GetDpiForWindow / 96`, minimized = `IsIconic`).
    - `WM_DPICHANGED` → appliquer le rect suggéré.
    - Clics : `frame_hit` → `on_tab_clicked` / `on_slot_close` / capture pour `on_splitter_drag`. Le drag d'un onglet hors de la bande déplace la vraie fenêtre sous le curseur et réutilise `on_drag_start/move/end` avec le hwnd du slot.
    - `WM_CLOSE` → `begin_shutdown` puis un timer de 100 ms sur `shutdown_tick` ; à `true`, `DestroyWindow`.
  - `TitleChanged(h)` sur un hwnd docké → `GetWindowTextW` → `on_set_title`.
  - En build debug, l'argument `--panic-test` ajoute au menu du tray l'entrée « Panic test », qui appelle `panic!()`.
- [ ] **Step 3 : Rendu Direct2D et DirectWrite** (`ID2D1HwndRenderTarget` recréé quand `D2DERR_RECREATE_TARGET` survient).
  - Couleurs par défaut : fond `#1E1E1E`, bande `#252526`, onglet actif `#1E1E1E` avec un liseré haut de 2 px `#007ACC`, texte `#CCCCCC`, slot vide (grisé) `#6E6E6E` en italique, séparateur `#2D2D30`.
  - Titre tronqué avec ellipse.
- [ ] **Step 4 : `overlay.rs`.**
  - Fenêtre `WS_POPUP` avec `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, couvrant le client du cadre.
  - Elle dessine `OverlayState` dans un DIB 32 bpp prémultiplié, puis `UpdateLayeredWindow` : aperçu `#007ACC` à 30 % d'alpha, guides `#007ACC` opaques à 85 %, guide en surbrillance plein.
  - Cachée quand `guides` est vide.
- [ ] **Step 5 : `tray.rs`.** `Shell_NotifyIconW` avec l'icône de l'exe et un menu contextuel : « Libérer toutes les fenêtres » (→ `release_all`), « Quitter » (→ `WM_CLOSE` vers le cadre).
- [ ] **Step 6 : Vérifier** : `rtk cargo clippy -- -D warnings` et `rtk cargo test` passent ; `rtk cargo build --release` produit un exe de moins de 5 Mo.
- [ ] **Step 7 : Commit** : `feat(win): frame, overlay, tray and app wiring`.

---

### Task 9 : Recette manuelle

**Files:**
- Create: `docs/acceptance-plan1.md` (checklist cochée, avec résultats)

- [ ] **Step 1 : Lancer** `target\release\dockeverything.exe` et dérouler la checklist sur la palette de la tâche 1 :
  1. Glisser chaque appli → les guides apparaissent → la docker au centre, sur un côté, puis sur un bord du cadre.
  2. Onglets : clic pour basculer ; l'onglet inactif est invisible.
  3. Redimensionner via un séparateur : les deux fenêtres suivent et la taille minimale est respectée.
  4. Déplacer le cadre vite : rien ne traîne au-delà du seuil de 16 ms.
  5. Réduire et restaurer le cadre : tout suit. Barre des tâches et Alt-Tab : seul le cadre est visible.
  6. Undock (> 20 px) : la fenêtre redevient libre et revient dans la barre des tâches.
  7. Fermer une appli dockée : l'onglet devient grisé ; la croix le retire.
  8. Fermer le cadre avec un Notepad modifié : le dialogue « enregistrer ? » s'affiche ; sans réponse, Notepad est libéré au bout de 10 s.
  9. Tuer le processus (`taskkill /F`) pendant que des onglets sont cachés, puis relancer : les fenêtres réapparaissent avec leur owner d'origine.
  10. Faire planter volontairement (build debug, menu caché `--panic-test`) : les fenêtres sont libérées.
  11. Déplacer le cadre sur un écran au DPI différent : les guides et les onglets sont à la bonne échelle.
  12. Repos : CPU ~0 % et RAM < 30 Mo dans le Gestionnaire des tâches.
- [ ] **Step 2 : Corriger** chaque échec : ajouter d'abord un test au module pur concerné s'il est reproductible en pur.
- [ ] **Step 3 : Commit** : `test: plan 1 acceptance run`.
