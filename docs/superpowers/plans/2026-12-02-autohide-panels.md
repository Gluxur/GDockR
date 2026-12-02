# DockEveryThing — Plan 2a : pin / unpin (auto-hide 4 bords)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Chaque groupe d'onglets a une punaise. La dépunaiser replie le groupe dans une bande sur le bord du cadre le plus proche. Le panneau ressort par-dessus le contenu au clic, ou au survol de 400 ms, et se referme au clic ailleurs. Re-punaiser le remet dans le layout.

**Architecture:** Extension du modèle pur. `Layout` gagne des groupes auto-hide par bord et un panneau ouvert ; `compute` réserve les bandes et rend la géométrie des bandes et du panneau. `framehit` gagne la punaise et les onglets de bande. `Controller` gagne pin, unpin, l'ouverture et la fermeture du panneau et `raise`. Côté Win32 : un événement `Foreground` dans le tracker (pour le clic ailleurs), le rendu de la punaise et des bandes, et deux petites popups possédées par le cadre (l'en-tête du panneau et la poignée de resize), parce que le cadre est sous les fenêtres dockées et ne peut pas dessiner par-dessus elles.

**Tech Stack:** identique au Plan 1 (Rust, `windows` 0.101, Direct2D/DirectWrite).

**Spec:** `docs/superpowers/specs/2026-12-02-autohide-panels-design.md` (il complète `2026-12-02-dockeverything-design.md`).

**Prérequis :** le Plan 1 est terminé et mergé dans la branche courante. Les signatures citées sont celles du code au commit de départ ; en cas d'écart, le code fait foi et l'écart est signalé.

## Global Constraints

- Toutes les contraintes du Plan 1 restent valables : pas de `SetParent`, d'injection ni de hook in-process ; toute modification de fenêtre tierce est journalisée **et sauvée** avant d'être appliquée ; fermeture en `WM_CLOSE` + 10 s puis libération ; CPU ~0 % au repos ; préfixer les commandes shell par `rtk`.
- Bandes : épaisseur de 24 DIP. Présentes seulement si elles contiennent au moins une fenêtre. Haut et bas sur toute la largeur du client ; gauche et droite entre elles.
- Ouverture au survol après **400 ms**, ou au clic. Fermeture au clic hors du panneau ou à l'ouverture d'un autre panneau, jamais au simple départ de la souris.
- Épaisseur du panneau ouvert : celle du groupe au moment de l'unpin, stockée en **ratio** de l'intérieur (client moins bandes) le long de l'axe, et bornée au rendu à `[min_pane px, 80 % de l'intérieur]`.
- Bord choisi : celui dont le **centre du groupe** (bande d'onglets + contenu) est le plus proche. Égalités résolues dans l'ordre Left, Right, Top, Bottom.
- Pin : on réinsère à côté de l'ancre mémorisée (groupe voisin + côté) si elle existe encore, sinon en `FrameEdge(bord)`.
- Une fenêtre repliée ou non affichée est cachée comme un onglet inactif (via `hide_journaled`). La fermeture, le panic et le sauvetage la traitent comme toute fenêtre dockée.
- Le panneau ouvert est au-dessus des autres fenêtres dockées (`raise`).

## Review Focus

1. **Unpin du dernier groupe de l'arbre** → l'arbre est vide mais la bande existe. Un nouveau dock en `Root` fonctionne et la bande reste. Test : tâche 1, `unpin_last_group_keeps_band_and_root_dock_works`.
2. **Fenêtre repliée détruite puis slot fermé** → le groupe auto-hide vide est supprimé et la bande disparaît. Test : tâche 1, `removing_last_autohide_slot_drops_band`.
3. **Panneau ouvert dans un cadre minuscule** → pas de taille négative, épaisseur bornée. Test : tâche 1, `open_panel_in_tiny_client_never_negative`.
4. **Fermeture du cadre avec des fenêtres repliées** → elles sont réaffichées puis reçoivent `WM_CLOSE`. Test : tâche 3, `shutdown_unhides_and_closes_collapsed_windows`.
5. **Dock d'une nouvelle fenêtre pendant qu'un panneau est ouvert** → le panneau se ferme d'abord et l'état caché/visible reste cohérent. Test : tâche 3, `docking_while_panel_open_closes_panel`.

---

### Task 1 : Modèle auto-hide dans `layout.rs` (pur)

**Files:**
- Modify: `src/layout.rs` (et les littéraux `Metrics { .. }` des tests existants ou d'autres modules, pour le nouveau champ)

**Interfaces:**
- Produces :
  ```rust
  pub struct Metrics { pub tab_strip_h: i32, pub splitter: i32, pub min_pane: i32, pub band: i32 } // band = 24 DIP × scale
  #[derive(Clone, Debug)] pub struct BandGeom { pub side: Side, pub rect: Rect, pub groups: Vec<(GroupId, Vec<SlotId>)> }
  #[derive(Clone, Debug)] pub struct PanelGeom { pub side: Side, pub group: GroupGeom /* strip + content + slots + active */, pub grip: Rect /* bord intérieur, épaisseur m.splitter */ }
  // Computed gagne : pub bands: Vec<BandGeom>, pub panel: Option<PanelGeom>, pub inner: Rect
  pub fn nearest_side(group_rect: Rect, client: Rect) -> Side;
  impl Layout {
      pub fn unpin(&mut self, group: GroupId, client: Rect, m: &Metrics) -> Option<Side>; // None si groupe absent de l'arbre
      pub fn pin(&mut self, group: GroupId) -> bool;          // groupe auto-hide → arbre ; ferme le panneau s'il était ouvert
      pub fn open_panel(&mut self, slot: SlotId) -> bool;     // ouvre le groupe auto-hide du slot, active ce slot
      pub fn close_panel(&mut self);
      pub fn open_panel_slot(&self) -> Option<SlotId>;        // slot actif du panneau ouvert
      pub fn set_panel_extent(&mut self, pos_px: i32, client: Rect, m: &Metrics); // pos du bord intérieur, en coordonnées client
      pub fn is_autohidden(&self, slot: SlotId) -> bool;
  }
  ```
- `remove`, `activate`, `group_of`, `slots` et `is_empty` couvrent aussi les groupes auto-hide. `is_empty` est vrai seulement si l'arbre **et** les bandes sont vides. Les `GroupId` sont conservés à l'unpin.

Règles :
- **`unpin`** : rect du groupe = bande d'onglets ∪ contenu (depuis `compute`) ; bord = `nearest_side`. Ancre :
  - si le parent Split a un frère suivant → `(first_group(frère suivant), Left|Top)` ;
  - sinon, avec un frère précédent → `(first_group(frère précédent), Right|Bottom)` ;
  - si le groupe est la racine → `None`.
  Ratio = largeur du contenu / `inner.w` pour Left/Right, hauteur du contenu (bande d'onglets comprise) / `inner.h` pour Top/Bottom. Le groupe est ajouté en queue de la bande du bord et retiré de l'arbre selon les mêmes règles que `remove`.
- **`pin`** : premier slot docké en `Group{ancre, Some(side)}` si l'ancre existe dans l'arbre, sinon en `FrameEdge(bord)`, ou en `Root` si l'arbre est vide. Les autres slots sont ajoutés au centre de ce groupe ; on restaure `active` et on réutilise le même `GroupId` (exposer un `dock_group` interne si nécessaire).
- **`compute`** :
  - Bandes haut/bas : pleine largeur, hauteur `m.band`. Bandes gauche/droite : entre elles, largeur `m.band`. `inner` = client moins les bandes présentes ; l'arbre est calculé dans `inner`.
  - Panneau ouvert : collé au bord intérieur de `inner` côté `side`, épaisseur `clamp(round(ratio × axe), m.min_pane, round(0.8 × axe))`, puis bornée à ≥ 0 et ≤ axe. La bande d'onglets fait `tab_strip_h` en haut du panneau.
  - `grip` : rectangle de `m.splitter` px collé au bord intérieur du panneau, à l'extérieur, dans `inner`.
- **`set_panel_extent`** : nouveau ratio = (distance entre le bord de `inner` côté `side` et `pos_px`) / axe, borné comme dans `compute`.

`const M: Metrics = Metrics { tab_strip_h: 30, splitter: 6, min_pane: 80, band: 24 };`

- [ ] **Step 1 : Tests qui échouent :**
  ```rust
  #[test] fn nearest_side_picks_closest_edge_with_tie_order() {
      let c = Rect::new(0, 0, 1000, 800);
      assert_eq!(nearest_side(Rect::new(0, 0, 200, 800), c), Side::Left);
      assert_eq!(nearest_side(Rect::new(800, 0, 200, 800), c), Side::Right);
      assert_eq!(nearest_side(Rect::new(0, 0, 1000, 100), c), Side::Top);
      assert_eq!(nearest_side(Rect::new(0, 700, 1000, 100), c), Side::Bottom);
      assert_eq!(nearest_side(Rect::new(0, 0, 1000, 800), c), Side::Left); // égalité → Left
  }
  #[test] fn unpin_left_group_reserves_left_band() {
      // dock 1 Root ; 2 à droite de g1 ; client 1006×800 ; unpin(g1) == Some(Left)
      // compute : bands.len()==1, bands[0].side==Left, bands[0].rect==Rect::new(0,0,24,800)
      // inner==Rect::new(24,0,982,800) ; groups.len()==1 et son content.x==24 && content.w==982
  }
  #[test] fn open_panel_uses_saved_ratio() {
      // même départ : g1 content.w == 500, inner au moment de l'unpin = 1006 de large → ratio = 500/1006
      // unpin(g1) ; open_panel(1) ; nouvel inner = 982 → épaisseur = round(500/1006 × 982) = 488
      // panel.side==Left ; panel.group.strip==Rect::new(24,0,488,30) ; panel.grip==Rect::new(512,0,6,800)
  }
  #[test] fn pin_restores_next_to_anchor() { /* unpin(g1) puis pin(g1) → 2 groupes, g1 à gauche de g2 (content.x de g1 < celui de g2), bands vides, panel None */ }
  #[test] fn pin_without_anchor_uses_frame_edge() { /* 1 Root ; 2 bas de g1 ; unpin(g1) ; remove(2) ; pin(g1) → 1 groupe, pas de bande */ }
  #[test] fn unpin_last_group_keeps_band_and_root_dock_works() { /* 1 Root ; unpin → bande ; dock(5, Root) → groups.len()==1 && bands.len()==1 && !is_empty() */ }
  #[test] fn removing_last_autohide_slot_drops_band() { /* unpin puis remove de tous les slots du groupe → bands vide && is_empty() si l'arbre est vide */ }
  #[test] fn open_panel_in_tiny_client_never_negative() { /* client 50×20 ; panneau ouvert → tous les w,h >= 0 */ }
  #[test] fn set_panel_extent_clamps_to_80_percent() { /* pos au bord opposé → épaisseur == round(0.8 × axe) */ }
  #[test] fn group_of_and_slots_cover_autohidden() { /* après unpin : group_of(1)==Some(g1) && slots() contient 1 && is_autohidden(1) */ }
  ```
- [ ] **Step 2 : Vérifier l'échec** : `rtk cargo test layout` → FAIL (RED à consigner).
- [ ] **Step 3 : Implémenter**, puis mettre à jour les littéraux `Metrics` ailleurs (`band: (24.0 * scale).round() as i32` dans le contrôleur).
- [ ] **Step 4 : Vérifier le succès** : `rtk cargo test` → tout passe.
- [ ] **Step 5 : Commit** : `feat(layout): auto-hide groups on 4 edges`.

---

### Task 2 : Punaise et onglets de bande dans `framehit.rs` (pur)

**Files:**
- Modify: `src/framehit.rs`

**Interfaces:**
- Consumes : `GroupGeom`, `BandGeom`, `PanelGeom`, `Computed` (bands, panel).
- Produces :
  ```rust
  pub fn pin_rect(strip: Rect, scale: f32) -> Rect;   // carré round(16×scale), centré verticalement, à round(4×scale) du bord droit de la bande d'onglets
  pub fn band_tab_rects(b: &BandGeom, scale: f32) -> Vec<(SlotId, Rect)>;
  pub enum FrameHit { Tab(SlotId), TabClose(SlotId), Pin(GroupId), BandTab(SlotId), Splitter(SplitterId), None }
  pub enum PanelHit { Tab(SlotId), TabClose(SlotId), Pin(GroupId), None }
  pub fn panel_hit(p: &PanelGeom, pt: Point, scale: f32) -> PanelHit; // pt en coordonnées client
  ```

Règles :
- **`tab_rects`** occupe désormais `strip.w − (round(16×scale) + 2×round(4×scale))` : on réserve la place de la punaise à droite.
- **`band_tab_rects`** : onglets le long de la bande, dans l'ordre des groupes puis des slots. Longueur `min(round(160×scale), longueur_bande / n)`, épaisseur = celle de la bande. Les bandes haut et bas avancent en x, les bandes gauche et droite en y.
- **Ordre de hit pour `frame_hit`** : croix, puis onglet, puis punaise, puis onglet de bande, puis séparateur. Le panneau ouvert n'est pas testé ici : il est dessiné dans une popup (tâche 4).

- [ ] **Step 1 : Tests :**
  - `pin_rect_right_of_strip` : bande `(10,20,300,30)` à l'échelle 1 → `Rect::new(290,27,16,16)`.
  - `tabs_leave_room_for_pin` : bande de 300 de large avec 3 slots → largeur d'onglet `(300-24)/3 = 92`.
  - `band_tabs_vertical_on_left` : bande gauche `(0,0,24,800)` avec 2 slots → `(0,0,24,160)` et `(0,160,24,160)`.
  - `band_tabs_shrink_when_crowded` : bande basse `(0,776,300,24)` avec 3 slots → largeur 100.
  - `hit_pin_and_band_tab` : un point dans la punaise donne `Pin(gid)`, un point dans un onglet de bande donne `BandTab(slot)`.
  - `panel_hit_pin_and_close`.
- [ ] **Step 2 : Vérifier l'échec** → FAIL (RED à consigner). **Step 3 : Implémenter.** **Step 4 : Vérifier le succès** → PASS (adapter les tests existants de `tab_rects`, dont les largeurs changent, en le disant).
- [ ] **Step 5 : Commit** : `feat(framehit): pin button and band tabs`.

---

### Task 3 : Contrôleur — pin, unpin, panneau, `raise`

**Files:**
- Modify: `src/controller.rs`, `src/ops.rs` (trait + FakeOps), `src/win/ops_win32.rs`

**Interfaces:**
- Produces :
  ```rust
  // WindowOps gagne :
  fn raise(&mut self, h: Hwnd); // Win32 : SetWindowPos(h, HWND_TOP, 0,0,0,0, SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE) ; FakeOps log "raise:h"
  impl Controller {
      pub fn on_pin_clicked(&mut self, group: GroupId);   // groupe de l'arbre → unpin ; groupe du panneau ouvert → pin
      pub fn on_band_tab(&mut self, slot: SlotId);        // ouvre (ou bascule vers) ce slot
      pub fn close_panel(&mut self);
      pub fn on_foreground(&mut self, h: Hwnd);           // ferme le panneau si h n'est pas sa fenêtre active
      pub fn on_panel_resize(&mut self, pos_px: i32);
      pub fn panel_window(&self) -> Option<Hwnd>;
  }
  ```

Règles :
- **`relayout`** :
  - Les fenêtres de l'arbre suivent les règles actuelles.
  - Toutes les fenêtres des groupes auto-hide sont cachées (`hide_journaled`), **sauf** la fenêtre active du panneau ouvert. Celle-ci est placée sur `panel.group.content` (en coordonnées écran) dans le même batch `place`, montrée si elle était cachée, puis `raise` est appelé **après** le `place`.
  - Pendant la fermeture (`closing`), rien n'est caché (comme aujourd'hui).
- **`on_drag_end`** qui docke une nouvelle fenêtre : `close_panel()` d'abord.
- **Drag d'une fenêtre repliée** (depuis sa bande, piloté par le cadre) : même logique que `Docked`. L'origine est le rectangle du panneau ou, à défaut, celui du rect de l'onglet de bande en écran ; l'undock au-delà du seuil retire le slot de la bande.
- **`on_tab_clicked`** sur un slot du panneau ouvert : active ce slot dans le groupe auto-hide.
- **`live_docked`** inclut les fenêtres repliées : c'est déjà le cas, car elles restent dans `slots`. À vérifier par le test de fermeture.

- [ ] **Step 1 : Tests (FakeOps) :**
  - `unpin_hides_group_windows` : deux groupes ; `on_pin_clicked(g1)` → `!visible(10)`, le journal note `hidden_by_us`, `place` ne contient que les fenêtres de g2.
  - `band_tab_opens_panel_and_raises` : `on_band_tab(slot de 10)` → `visible(10)` et `rect(10) == contenu du panneau en écran`, avec `raise:10` loggé après le dernier `place`.
  - `foreground_elsewhere_closes_panel` : panneau ouvert, `on_foreground(11)` → `!visible(10)` ; `on_foreground(10)` → le panneau reste ouvert.
  - `pin_from_panel_redocks` : panneau ouvert, `on_pin_clicked(g1)` → plus de bande, 10 visible et placé dans l'arbre.
  - `shutdown_unhides_and_closes_collapsed_windows` (Review Focus 4).
  - `docking_while_panel_open_closes_panel` (Review Focus 5).
  - `panel_resize_updates_extent`.
- [ ] **Step 2 : Vérifier l'échec** → FAIL (RED à consigner). **Step 3 : Implémenter.** **Step 4 : Vérifier le succès** : `rtk cargo test` → tout passe.
- [ ] **Step 5 : Commit** : `feat(controller): pin/unpin and auto-hide panel`.

---

### Task 4 : Win32 — événement Foreground, rendu, popups du panneau, câblage

**Files:**
- Modify: `src/win/tracker.rs`, `src/win/render.rs`, `src/win/frame.rs`
- Create: `src/win/panel.rs` (popups d'en-tête et de poignée du panneau)
- Modify: `examples/smoke_app.rs` (partie E)

**Interfaces:**
- Consumes : tout ce qui précède.
- Produces : `TrackEvent::Foreground(Hwnd)` (sur `EVENT_SYSTEM_FOREGROUND`, avec le même filtre `OBJID_WINDOW`/`CHILDID_SELF`), et l'application finie.

- [ ] **Step 1 : Tracker.** Ajouter la plage `EVENT_SYSTEM_FOREGROUND` et le classement correspondant, avec un test unitaire dans `classify`. Comme le tracker ignore notre propre processus, les clics sur le cadre ou sur nos popups sont traités par le cadre lui-même.
- [ ] **Step 2 : Rendu.** Dans `Scene`, ajouter la punaise par groupe (glyphe 📌 ou icône dessinée ; si DirectWrite n'affiche pas l'emoji, dessiner une punaise simple en primitives D2D) et les bandes : fond `#2D2D30`, onglets avec texte `#CCCCCC`, texte pivoté de 90° (transformée D2D) sur les bandes gauche et droite, onglet du panneau ouvert surligné `#007ACC`.
- [ ] **Step 3 : `panel.rs`.** Deux popups `WS_POPUP` possédées par le cadre (`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) :
  - l'**en-tête**, sur `panel.group.strip`, rendu avec un `Renderer` dédié (onglets, croix, punaise) et hit-testé avec `panel_hit` ;
  - la **poignée**, sur `panel.grip`, avec un curseur de resize et un drag qui appelle `on_panel_resize`.
  Elles sont montrées et placées après chaque relayout quand un panneau est ouvert, au-dessus de la fenêtre du panneau (`SetWindowPos HWND_TOP`), et cachées sinon. Leurs clics ne ferment pas le panneau.
- [ ] **Step 4 : Câblage du cadre.**
  - Clic sur la punaise → `on_pin_clicked`. Clic sur un onglet de bande → `on_band_tab`.
  - Survol d'un onglet de bande pendant 400 ms (timer unique, tué à la sortie ou au clic) → `on_band_tab`.
  - Clic n'importe où ailleurs dans le cadre avec un panneau ouvert → `close_panel`.
  - `Foreground(h)` → `on_foreground(h)`.
  - Drag d'un onglet de bande au-delà de 6 DIP → même mécanique que le drag d'onglet existant (undock possible).
  - Pas de timer actif au repos.
- [ ] **Step 5 : Smoke, partie E** (mêmes règles de sécurité que le Plan 1 : seulement des fenêtres lancées par le test, et aucune exécution si une instance de l'utilisateur tourne).
  1. Docker un Notepad dans le cadre.
  2. Cliquer sur la punaise. Sa position se calcule depuis le client du cadre : groupe seul, bande d'onglets en haut, punaise à droite.
  3. Vérifier que `IsWindowVisible(notepad) == false`.
  4. Cliquer sur l'onglet de bande (coordonnées dérivées du bord choisi) et vérifier que Notepad est visible, dans la zone du panneau.
  5. Cliquer ailleurs dans le cadre et vérifier que Notepad est caché.
  6. Rouvrir le panneau et cliquer sur sa punaise (popup d'en-tête) : Notepad doit être visible et docké.
  7. Fermer le cadre : Notepad est fermé et le journal est vide.
- [ ] **Step 6 : Vérifier** : `rtk cargo clippy -- -D warnings`, `rtk cargo test`, build release ; smoke A à E si aucune instance de l'utilisateur ne tourne (sinon, le noter).
- [ ] **Step 7 : Commit** : `feat(win): auto-hide bands, panel chrome and wiring`.

---

### Task 5 : Recette manuelle (utilisateur)

**Files:**
- Create: `docs/acceptance-plan2a.md`

- [ ] **Step 1 : Checklist remise à l'utilisateur :**
  1. Dépunaiser un groupe sur chacun des 4 bords : un groupe à gauche, en haut, en bas et à droite.
  2. Ouvrir le panneau par survol et par clic, puis travailler dedans : il reste ouvert tant qu'on n'a pas cliqué ailleurs.
  3. Clic ailleurs → il se referme.
  4. Redimensionner le panneau par sa poignée.
  5. Re-punaiser : le groupe revient à sa place.
  6. Avec plusieurs fenêtres dans un groupe dépunaisé, basculer entre les onglets du panneau.
  7. Sortir une fenêtre d'une bande par drag.
  8. Fermer le cadre avec des panneaux repliés : les applis se ferment.
  9. Faire un `taskkill` avec un panneau replié, puis relancer : les fenêtres reviennent visibles.
- [ ] **Step 2 : Corriger les retours**, en ajoutant un test au module pur quand c'est possible.
- [ ] **Step 3 : Commit** : `test: plan 2a acceptance`.

---

## Reports du Plan 1 (à traiter dans la tâche 4 ou dans une tâche dédiée)

Points mineurs relevés à la relecture finale du Plan 1 :
- Le drag d'onglet (`frame.rs` `move_visible_to`) utilise `SWP_ASYNCWINDOWPOS`. Le déplacement peut alors passer après le placement synchrone, et la fenêtre reste décalée de son slot ; une lecture de rect périmée peut aussi provoquer un recalage au lieu d'un undock. Correction : synchrone, sauf si la fenêtre est figée (`is_hung`).
- `on_minmax` (min/max d'une appli dockée) n'est pas limité : une appli qui se re-maximise en boucle déclenche des relayouts en ping-pong. Correction : une restauration par fenêtre toutes les 500 ms au plus.
- `is_resize` donne des faux positifs dans un cas limite (fenêtre restaurée pendant le drag et lâchée avec 2 bords à moins de 2 px de leur position de départ) : la fenêtre n'est pas dockée. C'est sans danger.
- `GetWindowTextW` (rafraîchissement du titre) et le `SW_RESTORE` du cadre peuvent bloquer sur une appli figée mais pas encore signalée comme telle. Correction : `SendMessageTimeout(WM_GETTEXT, SMTO_ABORTIFHUNG)`.
- Les applis du Store (UWP) refusent l'owner et ne sont pas dockables. Prévoir un mode « owner manuel » par fenêtre, en restaurant `WS_EX_APPWINDOW` avant toute activation du mode Manual.
- Mémoire : environ 50 Mo privés acceptés (Direct2D). Le rendu logiciel reste une option.
