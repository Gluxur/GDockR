#![allow(dead_code)]
//! Pure dock controller: layout, slots, drag state machine, overlay, shutdown.
//! Drives windows only through `WindowOps` (unit-tested with `FakeOps`).

use crate::config::{OWNER_MODE, OwnerMode};
use crate::geom::{Point, Rect};
use crate::guides::{self, Guide};
use crate::layout::{Computed, DropTarget, GroupId, Layout, Metrics, Orientation, Side, SlotId, SplitterId};
use crate::ops::{Hwnd, WindowOps};
use crate::safety::Journal;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// Variation de taille (px) au-dela de laquelle un MOVESIZE est un redimensionnement.
const RESIZE_TOL: i32 = 4;
/// Tolerance (px) pour considerer qu'un bord n'a pas bouge.
const EDGE_TOL: i32 = 2;
/// Au plus une restauration par fenetre sur cet intervalle (`on_minmax`) : une fenetre
/// qui se re-maximise aussitot ne provoque pas de ping-pong de relayouts.
const MINMAX_INTERVAL: Duration = Duration::from_millis(500);

/// MOVESIZESTART/END sont aussi emis pour un redimensionnement par les bords.
/// Un redimensionnement change la taille en gardant au moins un bord vertical ET un
/// bord horizontal fixes (le bord ou le coin oppose). La restauration d'une fenetre
/// maximisee tiree par sa barre de titre change la taille mais deplace gauche et droite :
/// c'est un deplacement.
pub fn is_resize(start: Rect, now: Rect) -> bool {
    let fixed = |a: i32, b: i32| (a - b).abs() <= EDGE_TOL;
    let sized = (now.w - start.w).abs() > RESIZE_TOL || (now.h - start.h).abs() > RESIZE_TOL;
    let h_fixed = fixed(start.x, now.x) || fixed(start.x + start.w, now.x + now.w);
    let v_fixed = fixed(start.y, now.y) || fixed(start.y + start.h, now.y + now.h);
    sized && h_fixed && v_fixed
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub hwnd: Option<Hwnd>,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragState {
    Idle,
    Foreign { hwnd: Hwnd },
    Docked { hwnd: Hwnd, slot: SlotId, origin: Rect },
}

/// Vide = cache.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverlayState {
    pub guides: Vec<Guide>,
    pub highlighted: Option<usize>,
    pub preview: Option<Rect>,
}

pub struct Controller<O: WindowOps> {
    layout: Layout,
    slots: HashMap<SlotId, Slot>,
    by_hwnd: HashMap<Hwnd, SlotId>,
    next_slot: SlotId,
    drag: DragState,
    /// Rectangle visible de la fenetre au debut du glisser (detection du redimensionnement).
    drag_start: Rect,
    /// Derniere mise a jour du glisser = redimensionnement (overlay masque).
    resizing: bool,
    /// Bords (gauche, haut, droite, bas) d'une fenetre dockee deplaces pendant ce
    /// redimensionnement : ils pilotent les separateurs adjacents (collants jusqu'a la fin).
    resize_edges: [bool; 4],
    overlay: OverlayState,
    journal: Journal,
    journal_path: Option<PathBuf>,
    ops: O,
    frame: Hwnd,
    client_screen: Rect,
    scale: f32,
    minimized: bool,
    closing: Option<Instant>,
    /// Derniere restauration `on_minmax` par fenetre (limitation de frequence).
    minmax_last: HashMap<Hwnd, Instant>,
    /// Restaurations differees (evenement arrive avant la fin de l'intervalle).
    minmax_pending: HashSet<Hwnd>,
}

fn metrics(scale: f32) -> Metrics {
    let px = |v: f32| (v * scale).round() as i32;
    Metrics { tab_strip_h: px(30.0), splitter: px(6.0), min_pane: px(80.0), band: px(24.0) }
}

fn offset(r: Rect, by: Rect) -> Rect {
    Rect::new(r.x + by.x, r.y + by.y, r.w, r.h)
}

impl<O: WindowOps> Controller<O> {
    pub fn new(ops: O, frame: Hwnd, journal_path: Option<PathBuf>) -> Self {
        // Entrees d'une session precedente conservees (jamais ecrasees par un save).
        let journal = journal_path.as_deref().map(Journal::load).unwrap_or_default();
        Controller {
            layout: Layout::new(),
            slots: HashMap::new(),
            by_hwnd: HashMap::new(),
            next_slot: 1,
            drag: DragState::Idle,
            drag_start: Rect::default(),
            resizing: false,
            resize_edges: [false; 4],
            overlay: OverlayState::default(),
            journal,
            journal_path,
            ops,
            frame,
            client_screen: Rect::default(),
            scale: 1.0,
            minimized: false,
            closing: None,
            minmax_last: HashMap::new(),
            minmax_pending: HashSet::new(),
        }
    }

    // ---- helpers -------------------------------------------------------

    fn client_rect(&self) -> Rect {
        Rect::new(0, 0, self.client_screen.w, self.client_screen.h)
    }

    fn save_journal(&self) {
        if let Some(p) = &self.journal_path {
            let _ = self.journal.save(p);
        }
    }

    fn hidden_by_us(&self, h: Hwnd) -> bool {
        self.journal.entries.get(&(h as i64)).is_some_and(|e| e.hidden_by_us)
    }

    fn reset_drag(&mut self) {
        self.drag = DragState::Idle;
        self.resizing = false;
        self.resize_edges = [false; 4];
        self.overlay = OverlayState::default();
    }

    /// Abandonne le glisser en cours sans dock ni undock ; une fenetre dockee est recalee.
    fn cancel_drag(&mut self) {
        let docked = matches!(self.drag, DragState::Docked { .. });
        self.reset_drag();
        if docked {
            self.relayout();
        }
    }

    /// Rectangle ecran de l'emplacement d'un slot (contenu de son groupe).
    /// Slot replie : contenu du panneau s'il en est la fenetre active, sinon sa bande.
    fn slot_rect(&self, slot: SlotId) -> Option<Rect> {
        let c = self.computed();
        if self.layout.open_panel_slot() == Some(slot)
            && let Some(p) = &c.panel
        {
            return Some(offset(p.group.content, self.client_screen));
        }
        c.groups
            .iter()
            .find(|g| g.slots.contains(&slot))
            .map(|g| g.content)
            .or_else(|| c.bands.iter().find(|b| b.groups.iter().any(|(_, s)| s.contains(&slot))).map(|b| b.rect))
            .map(|r| offset(r, self.client_screen))
    }

    fn update_overlay(&mut self, cursor: Point) {
        let computed = self.computed();
        let gs = guides::guides(self.client_screen, &computed, cursor, self.scale);
        let highlighted = gs.iter().position(|g| g.rect.contains(cursor));
        let preview = highlighted.map(|i| guides::preview_rect(gs[i].target, &computed, self.client_screen));
        self.overlay = OverlayState { guides: gs, highlighted, preview };
    }

    fn hit_at(&self, cursor: Point) -> Option<DropTarget> {
        let computed = self.computed();
        let gs = guides::guides(self.client_screen, &computed, cursor, self.scale);
        guides::hit(&gs, cursor)
    }

    fn live_docked(&self) -> Vec<Hwnd> {
        let mut v: Vec<Hwnd> =
            self.slots.values().filter_map(|s| s.hwnd).filter(|&h| self.ops.is_alive(h)).collect();
        v.sort();
        v
    }

    /// Journalise (et sauve) le masquage AVANT de l'appliquer.
    fn hide_journaled(&mut self, hide: &[Hwnd]) {
        if hide.is_empty() {
            return;
        }
        for &h in hide {
            self.journal.set_hidden(h, true);
        }
        self.save_journal();
        for &h in hide {
            self.ops.set_visible(h, false);
        }
    }

    /// Redimensionnement d'une fenetre dockee par ses propres bords = redimensionnement
    /// de sa boite (comportement VS). Chaque bord du rectangle VISIBLE `r` (ecran) qui a
    /// bouge depuis le debut du glisser deplace le separateur qui touche ce bord de la
    /// region du groupe (bande + contenu ; pour un arbre imbrique c'est le bon ancetre),
    /// ou la poignee du panneau auto-hide ouvert. Bord sur le cadre : ignore.
    /// true seulement si la geometrie a reellement change (separateurs ou panneau) :
    /// un tick sans mouvement de bord ne relance pas de placement inter-processus.
    fn resize_box(&mut self, slot: SlotId, r: Rect) -> bool {
        let s = self.drag_start;
        let moved = |a: i32, b: i32| (a - b).abs() > EDGE_TOL;
        let now = [
            moved(r.x, s.x),
            moved(r.y, s.y),
            moved(r.x + r.w, s.x + s.w),
            moved(r.y + r.h, s.y + s.h),
        ];
        for (e, n) in self.resize_edges.iter_mut().zip(now) {
            *e |= n;
        }
        let [left, top, right, bottom] = self.resize_edges;
        // Bords en coordonnees client.
        let cs = self.client_screen;
        let (l, t, rt, b) = (r.x - cs.x, r.y - cs.y, r.x + r.w - cs.x, r.y + r.h - cs.y);
        let m = metrics(self.scale);
        let client = self.client_rect();
        let c = self.computed();
        if self.layout.open_panel_slot() == Some(slot) {
            let Some(p) = &c.panel else { return false };
            // Position de la poignee (cf. `Layout::set_panel_extent`).
            let pos = match p.side {
                Side::Left if right => rt,
                Side::Right if left => l,
                Side::Top if bottom => b,
                Side::Bottom if top => t - p.group.strip.h,
                _ => return false,
            };
            let before = p.group.content;
            self.layout.set_panel_extent(pos, client, &m);
            return self.computed().panel.is_some_and(|p| p.group.content != before);
        }
        let Some(g) = c.groups.iter().find(|g| g.slots.contains(&slot)) else { return false };
        let region = Rect::new(g.strip.x, g.strip.y, g.strip.w, g.strip.h + g.content.h);
        let mut moves = Vec::new();
        for sp in &c.splitters {
            let q = sp.rect;
            // pos = bord lointain de l'enfant gauche/haut (cf. `Layout::drag_splitter`).
            let pos = if sp.orientation == Orientation::Horizontal {
                if q.y > region.y || q.y + q.h < region.y + region.h {
                    continue;
                }
                if left && q.x + q.w == region.x {
                    l - m.splitter
                } else if right && q.x == region.x + region.w {
                    rt
                } else {
                    continue;
                }
            } else {
                if q.x > region.x || q.x + q.w < region.x + region.w {
                    continue;
                }
                if top && q.y + q.h == region.y {
                    t - g.strip.h - m.splitter
                } else if bottom && q.y == region.y + region.h {
                    b
                } else {
                    continue;
                }
            };
            moves.push((sp.id.clone(), pos));
        }
        if moves.is_empty() {
            return false;
        }
        for (id, pos) in &moves {
            self.layout.drag_splitter(id, *pos, client, &m);
        }
        let rects = |c: &Computed| c.splitters.iter().map(|s| s.rect).collect::<Vec<_>>();
        rects(&self.computed()) != rects(&c)
    }

    fn relayout(&mut self) {
        self.relayout_except(None);
    }

    /// `skip` : fenetre en cours de redimensionnement par l'utilisateur (boucle modale du
    /// systeme) : ni placee ni remontee, pour ne pas lutter contre lui. Placee a la fin.
    fn relayout_except(&mut self, skip: Option<Hwnd>) {
        // Pendant la grace de fermeture, on ne recache rien (un onglet inactif peut
        // afficher sa boite « enregistrer ? ») : on ne fait que replacer.
        let closing = self.closing.is_some();
        if self.minimized {
            if OWNER_MODE == OwnerMode::Manual && !closing {
                let hide: Vec<Hwnd> =
                    self.live_docked().into_iter().filter(|&h| !self.hidden_by_us(h)).collect();
                self.hide_journaled(&hide);
            }
            // Native : le proprietaire (frame) gere la minimisation.
            return;
        }
        let computed = self.computed();
        let mut batch = Vec::new();
        let mut show = Vec::new();
        let mut hide = Vec::new();
        for g in &computed.groups {
            for (i, sid) in g.slots.iter().enumerate() {
                let Some(h) = self.slots.get(sid).and_then(|s| s.hwnd) else { continue };
                if !self.ops.is_alive(h) {
                    continue;
                }
                if i == g.active {
                    if Some(h) == skip {
                        continue;
                    }
                    batch.push((h, offset(g.content, self.client_screen)));
                    if self.hidden_by_us(h) {
                        show.push(h);
                    }
                } else if !closing && !self.hidden_by_us(h) {
                    hide.push(h);
                }
            }
        }
        // Groupes auto-hide : tout est cache sauf la fenetre active du panneau ouvert,
        // placee dans le meme batch puis remontee au-dessus des autres.
        let panel_slot = computed.panel.as_ref().and_then(|p| p.group.slots.get(p.group.active).copied());
        let mut raise = None;
        for b in &computed.bands {
            for (_, slots) in &b.groups {
                for sid in slots {
                    let Some(h) = self.slots.get(sid).and_then(|s| s.hwnd) else { continue };
                    if !self.ops.is_alive(h) {
                        continue;
                    }
                    if Some(*sid) == panel_slot
                        && let Some(p) = &computed.panel
                    {
                        if Some(h) == skip {
                            continue;
                        }
                        batch.push((h, offset(p.group.content, self.client_screen)));
                        if self.hidden_by_us(h) {
                            show.push(h);
                        }
                        raise = Some(h);
                    } else if !closing && !self.hidden_by_us(h) {
                        hide.push(h);
                    }
                }
            }
        }
        self.hide_journaled(&hide);
        // Minimisee/maximisee via sa propre barre de titre : restauree avant placement.
        for &(h, _) in &batch {
            self.ops.restore_if_minmax(h);
        }
        if !batch.is_empty() {
            self.ops.place(&batch);
        }
        // Montrer : on applique puis on journalise (l'etat sur ecran est le plus sur).
        for &h in &show {
            self.ops.set_visible(h, true);
            self.journal.set_hidden(h, false);
        }
        if !show.is_empty() {
            self.save_journal();
        }
        if let Some(h) = raise {
            self.ops.raise(h);
        }
    }

    /// Nouveau slot pour une fenetre etrangere ; false si la prise de possession echoue.
    /// Toute modification est journalisee ET sauvee avant d'etre appliquee.
    fn dock_foreign(&mut self, h: Hwnd, target: DropTarget) -> bool {
        if !self.ops.is_alive(h) || self.by_hwnd.contains_key(&h) {
            return false;
        }
        // Identite (pid, classe, creation du processus) : verifiee avant toute restauration.
        let Some(identity) = self.ops.identity(h) else { return false };
        let original = self.ops.owner(h);
        self.journal.record(h, original, Some(identity));
        match OWNER_MODE {
            OwnerMode::Native => {
                self.save_journal();
                if self.ops.set_owner(h, Some(self.frame)).is_err() {
                    // Fenetre non modifiee : on oublie l'entree sans appel ops.
                    self.journal.forget(h);
                    self.save_journal();
                    return false;
                }
            }
            OwnerMode::Manual => {
                self.journal.set_tool_window(h, true);
                self.save_journal();
                self.ops.set_tool_window(h, true);
            }
        }
        self.ops.restore_if_minmax(h);
        let slot = self.next_slot;
        self.next_slot += 1;
        self.slots.insert(slot, Slot { hwnd: Some(h), title: String::new() });
        self.by_hwnd.insert(h, slot);
        self.layout.dock(slot, target);
        self.relayout();
        true
    }

    fn undock(&mut self, h: Hwnd, slot: SlotId) {
        if self.panel_window() == Some(h) {
            self.layout.close_panel();
        }
        self.layout.remove(slot);
        self.journal.release(h, &mut self.ops);
        self.slots.remove(&slot);
        self.by_hwnd.remove(&h);
        self.save_journal();
        self.relayout();
    }

    // ---- events --------------------------------------------------------

    /// `window_rect` : rectangle VISIBLE de la fenetre (reference du redimensionnement).
    /// Un glisser en cours d'une AUTRE fenetre est perime (MOVESIZEEND perdu) : il est
    /// annule (ni dock ni undock, recalage) et remplace.
    pub fn on_drag_start(&mut self, h: Hwnd, candidate: bool, window_rect: Rect) {
        if self.closing.is_some() {
            return;
        }
        if self.dragged().is_some_and(|d| d != h) {
            self.cancel_drag();
        }
        self.drag_start = window_rect;
        self.resizing = false;
        self.resize_edges = [false; 4];
        if let Some(&slot) = self.by_hwnd.get(&h) {
            let origin = self.slot_rect(slot).unwrap_or(window_rect);
            self.drag = DragState::Docked { hwnd: h, slot, origin };
        } else if candidate {
            self.drag = DragState::Foreign { hwnd: h };
        } else {
            return;
        }
        self.update_overlay(window_rect.center());
    }

    /// `window_rect` : rectangle VISIBLE courant si connu (None : inchange, ex. glisser
    /// d'onglet ou nous deplacons la fenetre nous-memes). Pendant un redimensionnement
    /// l'overlay reste masque.
    /// Redimensionnement d'une fenetre dockee : la boite suit en direct (voisins
    /// replaces, pas la fenetre elle-meme). true si la disposition a change (le cadre
    /// redessine ses separateurs).
    pub fn on_drag_move(&mut self, cursor: Point, window_rect: Option<Rect>) -> bool {
        if self.drag == DragState::Idle {
            return false;
        }
        if let Some(r) = window_rect {
            // Collant : un bord deja parti garde le redimensionnement jusqu'a la fin.
            self.resizing = is_resize(self.drag_start, r) || self.resize_edges.iter().any(|&e| e);
        }
        if !self.resizing {
            self.update_overlay(cursor);
            return false;
        }
        self.overlay = OverlayState::default();
        if let (DragState::Docked { hwnd, slot, .. }, Some(r)) = (self.drag, window_rect)
            && self.slots.contains_key(&slot)
            && self.resize_box(slot, r)
        {
            self.relayout_except(Some(hwnd));
            return true;
        }
        false
    }

    /// `window_rect` : rectangle VISIBLE de la fenetre en coordonnees ecran
    /// (compense DWM, sans bordures invisibles), comparable a l'emplacement place.
    /// Une fin de glisser d'un autre hwnd que celui en cours est ignoree (etat intact).
    pub fn on_drag_end(&mut self, h: Hwnd, cursor: Point, window_rect: Rect) {
        let drag = self.drag;
        match drag {
            DragState::Foreign { hwnd } | DragState::Docked { hwnd, .. } if hwnd != h => return,
            _ => {}
        }
        // Un redimensionnement revenu a sa taille d'origine reste un redimensionnement.
        let resize = drag != DragState::Idle
            && (is_resize(self.drag_start, window_rect) || self.resize_edges.iter().any(|&e| e));
        if resize {
            // Redimensionnement : jamais de dock/undock ; une fenetre dockee redimensionne
            // sa boite (bords sur un separateur) puis est recalee dans son emplacement.
            if let DragState::Docked { slot, .. } = drag
                && self.slots.contains_key(&slot)
            {
                self.resize_box(slot, window_rect);
                self.reset_drag();
                self.relayout();
            } else {
                self.reset_drag();
            }
            return;
        }
        self.reset_drag();
        match drag {
            DragState::Idle => {}
            DragState::Foreign { .. } => {
                if let Some(target) = self.hit_at(cursor) {
                    // Le panneau ouvert se referme avant toute prise de possession.
                    self.close_panel();
                    self.dock_foreign(h, target);
                }
            }
            DragState::Docked { slot, origin, .. } => {
                if !self.slots.contains_key(&slot) {
                    return;
                }
                match self.hit_at(cursor) {
                    None => {
                        let threshold = (20.0 * self.scale).round() as i32;
                        if window_rect.distance_to(&origin) > threshold {
                            self.undock(h, slot);
                        } else {
                            self.relayout();
                        }
                    }
                    Some(target) => {
                        let own = self.layout.group_of(slot);
                        let own_len = self
                            .computed()
                            .groups
                            .iter()
                            .find(|g| Some(g.id) == own)
                            .map_or(0, |g| g.slots.len());
                        // Deposer sur son propre groupe (centre, ou bord s'il est seul) = recalage.
                        let snap_back = matches!(target,
                            DropTarget::Group { group, side } if Some(group) == own && (side.is_none() || own_len == 1));
                        if !snap_back {
                            // Fenetre du panneau re-dockee : le panneau se referme
                            // (sinon un onglet frere y surgirait).
                            if self.panel_window() == Some(h) {
                                self.layout.close_panel();
                            }
                            self.layout.dock(slot, target);
                        }
                        self.relayout();
                    }
                }
            }
        }
    }

    pub fn on_destroyed(&mut self, h: Hwnd) {
        let dragging = match self.drag {
            DragState::Foreign { hwnd } | DragState::Docked { hwnd, .. } => hwnd == h,
            DragState::Idle => false,
        };
        if dragging {
            self.reset_drag();
        }
        if self.panel_window() == Some(h) {
            self.close_panel();
        }
        if let Some(slot) = self.by_hwnd.remove(&h) {
            // Onglet grise : le slot garde son titre.
            if let Some(s) = self.slots.get_mut(&slot) {
                s.hwnd = None;
            }
            self.journal.forget(h);
            self.save_journal();
        }
    }

    pub fn on_frame_changed(&mut self, client_screen: Rect, scale: f32, minimized: bool) {
        self.client_screen = client_screen;
        self.scale = scale;
        self.minimized = minimized;
        self.relayout();
    }

    /// Fenetre dockee minimisee/maximisee par sa propre barre de titre : restauree et
    /// replacee. Ignore les fenetres non dockees et celle en cours de glisser.
    /// Au plus une fois par fenetre toutes les 500 ms (`now` injecte : tests
    /// deterministes) ; un evenement plus rapproche est DIFFERE (`minmax_tick` a
    /// `next_minmax_deadline`), jamais perdu.
    pub fn on_minmax(&mut self, h: Hwnd, now: Instant) {
        if !self.by_hwnd.contains_key(&h) || self.dragged() == Some(h) {
            return;
        }
        if self.minmax_last.get(&h).is_some_and(|&t| now.saturating_duration_since(t) < MINMAX_INTERVAL) {
            self.minmax_pending.insert(h);
            return;
        }
        let pending = &self.minmax_pending;
        self.minmax_last.retain(|w, &mut t| pending.contains(w) || now.saturating_duration_since(t) < MINMAX_INTERVAL);
        self.minmax_last.insert(h, now);
        self.minmax_pending.remove(&h);
        self.relayout();
    }

    /// Prochaine echeance d'une restauration differee (`None` : rien en attente, le
    /// cadre n'arme aucun timer).
    pub fn next_minmax_deadline(&self) -> Option<Instant> {
        self.minmax_pending.iter().filter_map(|h| self.minmax_last.get(h)).map(|&t| t + MINMAX_INTERVAL).min()
    }

    /// Applique les restaurations differees dont l'echeance est passee (un relayout
    /// restaure toutes les fenetres placees). Les fenetres plus dockees sont oubliees.
    pub fn minmax_tick(&mut self, now: Instant) {
        let pending: Vec<Hwnd> = self.minmax_pending.iter().copied().collect();
        let mut due = false;
        for h in pending {
            if !self.by_hwnd.contains_key(&h) {
                self.minmax_pending.remove(&h);
                self.minmax_last.remove(&h);
                continue;
            }
            if self.minmax_last.get(&h).is_none_or(|&t| now.saturating_duration_since(t) >= MINMAX_INTERVAL) {
                self.minmax_pending.remove(&h);
                if self.dragged() != Some(h) {
                    self.minmax_last.insert(h, now);
                    due = true;
                }
            }
        }
        if due {
            self.relayout();
        }
    }

    pub fn on_tab_clicked(&mut self, slot: SlotId) {
        self.layout.activate(slot);
        self.relayout();
    }

    pub fn on_slot_close(&mut self, slot: SlotId) {
        let Some(s) = self.slots.get(&slot) else { return };
        match s.hwnd {
            // Le slot sera vide par on_destroyed.
            Some(h) if self.ops.is_alive(h) => self.ops.post_close(h),
            hwnd => {
                if let Some(h) = hwnd {
                    self.by_hwnd.remove(&h);
                    self.journal.forget(h);
                    self.save_journal();
                }
                self.layout.remove(slot);
                self.slots.remove(&slot);
                self.relayout();
            }
        }
    }

    /// `pos_px` en coordonnees client.
    pub fn on_splitter_drag(&mut self, id: &SplitterId, pos_px: i32) {
        let client = self.client_rect();
        self.layout.drag_splitter(id, pos_px, client, &metrics(self.scale));
        self.relayout();
    }

    // ---- auto-hide -------------------------------------------------------

    /// Groupe de l'arbre -> replie en bande ; groupe auto-hide (panneau ouvert ou non) -> reepingle.
    pub fn on_pin_clicked(&mut self, group: GroupId) {
        let in_tree = self.computed().groups.iter().any(|g| g.id == group);
        if in_tree {
            let client = self.client_rect();
            self.layout.unpin(group, client, &metrics(self.scale));
        } else {
            self.layout.pin(group);
        }
        self.relayout();
    }

    /// Ouvre le panneau sur ce slot (ou bascule vers lui) ; deja ouvert = reste ouvert.
    pub fn on_band_tab(&mut self, slot: SlotId) {
        if self.layout.open_panel(slot) {
            self.relayout();
        }
    }

    pub fn close_panel(&mut self) {
        if self.layout.open_panel_slot().is_none() {
            return;
        }
        self.layout.close_panel();
        self.relayout();
    }

    /// Comportement VS : toute autre fenetre au premier plan ferme le panneau, sauf
    /// celles possedees (directement ou non) par la fenetre du panneau.
    /// Ignore pendant la fermeture et pendant un glisser.
    pub fn on_foreground(&mut self, h: Hwnd) {
        if self.closing.is_some() || self.drag != DragState::Idle {
            return;
        }
        let Some(panel) = self.panel_window() else {
            // Panneau ouvert sans fenetre (onglet grise) : rien a garder.
            self.close_panel();
            return;
        };
        // La fenetre du panneau ou une de ses boites (Enregistrer sous, Rechercher...) :
        // chaine des proprietaires remontee, bornee (cycles).
        let mut cur = Some(h);
        for _ in 0..8 {
            match cur {
                Some(w) if w == panel => return,
                Some(w) => cur = self.ops.owner(w),
                None => break,
            }
        }
        self.close_panel();
    }

    /// `pos_px` en coordonnees client (position de la poignee du panneau).
    pub fn on_panel_resize(&mut self, pos_px: i32) {
        let client = self.client_rect();
        self.layout.set_panel_extent(pos_px, client, &metrics(self.scale));
        self.relayout();
    }

    /// Fenetre active du panneau ouvert.
    pub fn panel_window(&self) -> Option<Hwnd> {
        self.layout.open_panel_slot().and_then(|s| self.slots.get(&s)).and_then(|s| s.hwnd)
    }

    /// Idempotent : stocke seulement.
    pub fn on_set_title(&mut self, h: Hwnd, title: String) {
        if let Some(s) = self.by_hwnd.get(&h).and_then(|slot| self.slots.get_mut(slot)) {
            s.title = title;
        }
    }

    /// Point d'accroche Plan 2.
    pub fn on_before_close(&mut self) {}

    pub fn begin_shutdown(&mut self, now: Instant) {
        self.on_before_close();
        self.reset_drag();
        let live = self.live_docked();
        for &h in &live {
            if self.hidden_by_us(h) {
                self.ops.set_visible(h, true);
                self.journal.set_hidden(h, false);
            }
        }
        self.save_journal();
        for &h in &live {
            self.ops.post_close(h);
        }
        self.closing = Some(now);
    }

    /// true = on peut quitter.
    pub fn shutdown_tick(&mut self, now: Instant) -> bool {
        let Some(start) = self.closing else { return false };
        if self.live_docked().is_empty() {
            // Tout est ferme : on libere encore les entrees restantes (mortes ignorees,
            // orphelines vivantes restaurees) et on vide le journal sur disque.
            self.journal.release_all(&mut self.ops);
            self.save_journal();
            return true;
        }
        if now.saturating_duration_since(start) >= SHUTDOWN_TIMEOUT {
            self.journal.release_all(&mut self.ops);
            self.save_journal();
            return true;
        }
        false
    }

    /// Menu tray « Liberer toutes les fenetres ».
    pub fn release_all(&mut self) {
        self.reset_drag();
        self.journal.release_all(&mut self.ops);
        self.layout = Layout::new();
        self.slots.clear();
        self.by_hwnd.clear();
        self.save_journal();
    }

    pub fn overlay(&self) -> &OverlayState {
        &self.overlay
    }

    /// Slot (titre, hwnd ; `hwnd == None` = onglet grise) pour le rendu.
    pub fn slot(&self, id: SlotId) -> Option<&Slot> {
        self.slots.get(&id)
    }

    /// Slot occupe par `h`, s'il est docke.
    pub fn slot_of(&self, h: Hwnd) -> Option<SlotId> {
        self.by_hwnd.get(&h).copied()
    }

    /// Fenetre en cours de glisser (etrangere ou dockee).
    pub fn dragged(&self) -> Option<Hwnd> {
        match self.drag {
            DragState::Idle => None,
            DragState::Foreign { hwnd } | DragState::Docked { hwnd, .. } => Some(hwnd),
        }
    }

    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    /// Geometrie en coordonnees CLIENT.
    pub fn computed(&self) -> Computed {
        self.layout.compute(self.client_rect(), &metrics(self.scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Side;
    use crate::ops::FakeOps;

    const FRAME: Hwnd = 1;
    const CLIENT: Rect = Rect::new(0, 0, 1000, 800);
    const WR: Rect = Rect::new(300, 300, 400, 300);

    fn ctl() -> Controller<FakeOps> {
        let mut ops = FakeOps::new();
        for h in [10, 11, 12] {
            ops.add_window(h);
        }
        let mut c = Controller::new(ops, FRAME, None);
        c.on_frame_changed(CLIENT, 1.0, false);
        c
    }

    fn group_of_hwnd(c: &Controller<FakeOps>, h: Hwnd) -> u32 {
        c.layout.group_of(c.by_hwnd[&h]).unwrap()
    }

    /// Ecran : centre du contenu du groupe.
    fn group_center(c: &Controller<FakeOps>, group: u32) -> Point {
        let g = c.computed().groups.into_iter().find(|g| g.id == group).unwrap();
        Point { x: g.content.center().x + c.client_screen.x, y: g.content.center().y + c.client_screen.y }
    }

    /// Glisse `h` et le lache sur le guide de `target`.
    fn drop_on(c: &mut Controller<FakeOps>, h: Hwnd, target: DropTarget) {
        let wr = c.ops.rect(h).unwrap_or(WR);
        let start = match target {
            DropTarget::Group { group, .. } => group_center(c, group),
            _ => c.client_screen.center(),
        };
        c.on_drag_start(h, true, wr);
        c.on_drag_move(start, None);
        let p = c
            .overlay()
            .guides
            .iter()
            .find(|g| g.target == target)
            .expect("guide for target")
            .rect
            .center();
        c.on_drag_move(p, None);
        c.on_drag_end(h, p, wr);
    }

    fn place_entries(c: &Controller<FakeOps>) -> Vec<String> {
        c.ops.log.iter().filter(|l| l.starts_with("place:")).cloned().collect()
    }

    #[test]
    fn drag_foreign_onto_root_docks_and_owns() {
        let mut c = ctl();
        c.on_drag_start(10, true, WR);
        c.on_drag_end(10, CLIENT.center(), WR);
        assert_eq!(c.ops.owner(10), Some(FRAME));
        let content = c.computed().groups[0].content;
        assert_eq!(c.ops.rect(10), Some(content));
        assert!(c.journal.entries.contains_key(&10));
        assert_eq!(c.drag, DragState::Idle);
        assert_eq!(*c.overlay(), OverlayState::default());
    }

    #[test]
    fn non_candidate_is_ignored() {
        let mut c = ctl();
        c.on_drag_start(10, false, WR);
        assert!(c.overlay().guides.is_empty());
        c.on_drag_move(CLIENT.center(), None);
        assert!(c.overlay().guides.is_empty());
        assert_eq!(c.drag, DragState::Idle);
    }

    #[test]
    fn drop_outside_guides_does_nothing() {
        let mut c = ctl();
        c.on_drag_start(10, true, WR);
        c.on_drag_end(10, Point { x: 5, y: 5 }, WR);
        assert!(c.layout.is_empty());
        assert!(!c.ops.log.iter().any(|l| l.starts_with("set_owner")));
        assert!(c.journal.entries.is_empty());
    }

    #[test]
    fn docking_restores_minmax_first() {
        let mut c = ctl();
        c.ops.set_minmax(10, true);
        drop_on(&mut c, 10, DropTarget::Root);
        let restore = c.ops.log.iter().position(|l| l == "restore_if_minmax:10").unwrap();
        let place = c.ops.log.iter().position(|l| l.starts_with("place:")).unwrap();
        assert!(restore < place);
        assert!(!c.ops.minmax(10));
    }

    #[test]
    fn redock_moves_without_duplicating() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: Some(Side::Right) });
        let g11 = group_of_hwnd(&c, 11);
        assert_ne!(g10, g11);
        drop_on(&mut c, 10, DropTarget::Group { group: g11, side: Some(Side::Right) });
        assert_eq!(c.layout.slots().len(), 2);
        assert_eq!(c.slots.len(), 2);
        assert_eq!(c.computed().groups.len(), 2);
    }

    #[test]
    fn drop_on_own_single_group_side_snaps_back() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        let origin = c.ops.rect(10).unwrap();
        drop_on(&mut c, 10, DropTarget::Group { group: g10, side: Some(Side::Left) });
        assert_eq!(group_of_hwnd(&c, 10), g10);
        assert_eq!(c.ops.rect(10), Some(origin));
        assert_eq!(c.computed().groups.len(), 1);
    }

    #[test]
    fn undock_beyond_threshold_releases() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let origin = c.ops.rect(10).unwrap();
        let moved = Rect::new(origin.x + 21, origin.y, origin.w, origin.h);
        c.on_drag_start(10, true, origin);
        // (300,200) : dans le contenu, hors de tout guide.
        c.on_drag_end(10, Point { x: 300, y: 200 }, moved);
        assert_eq!(c.ops.owner(10), None);
        assert!(c.journal.entries.is_empty());
        assert!(c.layout.is_empty());
        assert!(c.slots.is_empty());
        assert!(!c.by_hwnd.contains_key(&10));
    }

    #[test]
    fn small_move_snaps_back() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let origin = c.ops.rect(10).unwrap();
        let moved = Rect::new(origin.x + 20, origin.y, origin.w, origin.h);
        c.on_drag_start(10, true, origin);
        c.ops.log.clear();
        c.on_drag_end(10, Point { x: 300, y: 200 }, moved);
        assert_eq!(c.ops.owner(10), Some(FRAME));
        assert_eq!(c.layout.slots().len(), 1);
        assert_eq!(place_entries(&c), vec!["place:[10]".to_string()]);
        assert_eq!(c.ops.rect(10), Some(origin));
    }

    #[test]
    fn inactive_tab_hidden_active_shown() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        assert!(c.ops.visible(11) && !c.ops.visible(10));
        assert!(c.journal.entries[&10].hidden_by_us);
        let s10 = c.by_hwnd[&10];
        c.on_tab_clicked(s10);
        assert!(c.ops.visible(10) && !c.ops.visible(11));
        assert!(!c.journal.entries[&10].hidden_by_us);
        assert!(c.journal.entries[&11].hidden_by_us);
    }

    #[test]
    fn destroyed_during_drag_resets_state() {
        let mut c = ctl();
        c.on_drag_start(10, true, WR);
        c.ops.kill(10);
        c.on_destroyed(10);
        assert_eq!(*c.overlay(), OverlayState::default());
        assert_eq!(c.drag, DragState::Idle);
        c.on_drag_end(10, CLIENT.center(), WR);
        assert!(c.layout.is_empty());
        assert!(c.slots.is_empty());
    }

    #[test]
    fn destroyed_docked_window_keeps_greyed_slot() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let s10 = c.by_hwnd[&10];
        c.on_set_title(10, "Bloc-notes".into());
        c.ops.kill(10);
        c.on_destroyed(10);
        assert_eq!(c.slots[&s10].hwnd, None);
        assert_eq!(c.slots[&s10].title, "Bloc-notes");
        assert!(c.layout.slots().contains(&s10));
        assert!(c.journal.entries.is_empty());
        // fermeture de l'onglet grise -> retire
        c.on_slot_close(s10);
        assert!(c.layout.is_empty());
        assert!(c.slots.is_empty());
    }

    #[test]
    fn owner_failure_leaves_window_untouched() {
        let mut c = ctl();
        c.ops.fail_owner.insert(10);
        drop_on(&mut c, 10, DropTarget::Root);
        assert!(c.layout.is_empty());
        assert!(c.slots.is_empty());
        assert!(c.journal.entries.is_empty());
        assert_eq!(c.ops.owner(10), None);
        assert!(place_entries(&c).is_empty());
    }

    #[test]
    fn frame_move_replaces_all_in_one_batch() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        drop_on(&mut c, 11, DropTarget::FrameEdge(Side::Right));
        drop_on(&mut c, 12, DropTarget::FrameEdge(Side::Bottom));
        assert_eq!(c.computed().groups.len(), 3);
        c.ops.log.clear();
        c.on_frame_changed(Rect::new(50, 50, 1000, 800), 1.0, false);
        let places = place_entries(&c);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].trim_start_matches("place:[").trim_end_matches(']').split(',').count(), 3);
        let g = c.computed().groups.into_iter().find(|g| g.slots == vec![c.by_hwnd[&10]]).unwrap();
        assert_eq!(c.ops.rect(10), Some(Rect::new(g.content.x + 50, g.content.y + 50, g.content.w, g.content.h)));
    }

    #[test]
    fn slot_close_posts_close_to_live_window() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let s10 = c.by_hwnd[&10];
        c.on_slot_close(s10);
        assert!(c.ops.closed(10));
        assert!(c.layout.slots().contains(&s10));
    }

    #[test]
    fn release_all_frees_everything() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        c.release_all();
        assert_eq!((c.ops.owner(10), c.ops.owner(11)), (None, None));
        assert!(c.ops.visible(10) && c.ops.visible(11));
        assert!(c.layout.is_empty() && c.slots.is_empty() && c.journal.entries.is_empty());
    }

    #[test]
    fn release_all_while_frame_minimized_shows_windows() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        c.on_frame_changed(CLIENT, 1.0, true);
        c.ops.minimize_owner(FRAME);
        assert!(!c.ops.visible(10) && !c.ops.visible(11));
        c.release_all();
        assert_eq!((c.ops.owner(10), c.ops.owner(11)), (None, None));
        assert!(c.ops.visible(10) && c.ops.visible(11));
    }

    #[test]
    fn shutdown_while_frame_minimized_releases_visible() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        c.on_frame_changed(CLIENT, 1.0, true);
        c.ops.minimize_owner(FRAME);
        let t0 = Instant::now();
        c.begin_shutdown(t0);
        assert!(c.shutdown_tick(t0 + Duration::from_secs(10)));
        assert_eq!(c.ops.owner(10), None);
        assert!(c.ops.visible(10));
    }

    #[test]
    fn shutdown_closes_then_releases_after_10s() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        assert!(!c.ops.visible(10));
        let t0 = Instant::now();
        c.begin_shutdown(t0);
        assert!(c.ops.closed(10) && c.ops.closed(11));
        // 10 refuse (reste vivant), 11 meurt
        c.ops.kill(11);
        c.on_destroyed(11);
        assert!(!c.shutdown_tick(t0 + Duration::from_secs(9)));
        assert!(c.shutdown_tick(t0 + Duration::from_secs(10)));
        assert_eq!(c.ops.owner(10), None);
        assert!(c.ops.visible(10));
    }

    #[test]
    fn shutdown_ends_early_when_all_closed() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let t0 = Instant::now();
        c.begin_shutdown(t0);
        c.ops.kill(10);
        c.on_destroyed(10);
        assert!(c.shutdown_tick(t0 + Duration::from_secs(1)));
    }

    fn tmp_journal(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("gdockr_ctl_{name}_{}", std::process::id()))
            .join("state.json")
    }

    /// L'entree de log juste avant `op` est la sonde disque attendue.
    fn assert_probe_before(log: &[String], op: &str, probe: &str) {
        let i = log.iter().position(|l| l == op).unwrap_or_else(|| panic!("{op} absent: {log:?}"));
        assert!(i > 0 && log[i - 1] == probe, "avant {op} : attendu {probe}, log {log:?}");
    }

    #[test]
    fn journal_saved_before_window_modified() {
        let path = tmp_journal("order");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut ops = FakeOps::new();
        ops.add_window(10);
        ops.add_window(11);
        ops.journal_probe = Some(path.clone());
        let mut c = Controller::new(ops, FRAME, Some(path.clone()));
        c.on_frame_changed(CLIENT, 1.0, false);
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        let log = c.ops.log.clone();
        // set_owner : l'entree est deja sur disque.
        assert_probe_before(&log, "set_owner:10", "disk:10:recorded=true:hidden=false:tool=false");
        assert_probe_before(&log, "set_owner:11", "disk:11:recorded=true:hidden=false:tool=false");
        // masquage de l'onglet inactif : hidden_by_us deja sauve.
        assert_probe_before(&log, "set_visible:10:false", "disk:10:recorded=true:hidden=true:tool=false");
        assert!(!c.ops.visible(10));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn owner_failure_forgets_entry_on_disk() {
        let path = tmp_journal("ownerfail");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut ops = FakeOps::new();
        ops.add_window(10);
        ops.fail_owner.insert(10);
        let mut c = Controller::new(ops, FRAME, Some(path.clone()));
        c.on_frame_changed(CLIENT, 1.0, false);
        drop_on(&mut c, 10, DropTarget::Root);
        assert!(Journal::load(&path).entries.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn shutdown_grace_does_not_rehide() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        let t0 = Instant::now();
        c.begin_shutdown(t0);
        assert!(c.ops.visible(10) && c.ops.visible(11));
        c.on_frame_changed(Rect::new(50, 50, 1000, 800), 1.0, false);
        assert!(c.ops.visible(10) && c.ops.visible(11));
        let s10 = c.by_hwnd[&10];
        c.on_tab_clicked(s10);
        assert!(c.ops.visible(10) && c.ops.visible(11));
        assert!(!c.journal.entries[&10].hidden_by_us && !c.journal.entries[&11].hidden_by_us);
    }

    #[test]
    fn drag_end_of_other_hwnd_is_ignored() {
        let mut c = ctl();
        c.on_drag_start(10, true, WR);
        let overlay = c.overlay().clone();
        c.on_drag_end(11, CLIENT.center(), WR);
        assert_eq!(c.drag, DragState::Foreign { hwnd: 10 });
        assert_eq!(*c.overlay(), overlay);
        assert!(c.layout.is_empty());
        c.on_drag_end(10, CLIENT.center(), WR);
        assert_eq!(c.ops.owner(10), Some(FRAME));
    }

    #[test]
    fn shutdown_all_closed_cleans_journal() {
        let path = tmp_journal("allclosed");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut ops = FakeOps::new();
        ops.add_window(10);
        ops.add_window(12);
        let mut c = Controller::new(ops, FRAME, Some(path.clone()));
        c.on_frame_changed(CLIENT, 1.0, false);
        drop_on(&mut c, 10, DropTarget::Root);
        // Entree orpheline : fenetre vivante modifiee mais hors de tout slot.
        c.journal.record(12, None, c.ops.identity(12));
        c.save_journal();
        c.ops.set_owner(12, Some(FRAME)).unwrap();
        let t0 = Instant::now();
        c.begin_shutdown(t0);
        c.ops.kill(10);
        c.on_destroyed(10);
        assert!(c.shutdown_tick(t0 + Duration::from_secs(1)));
        assert!(c.journal.entries.is_empty());
        assert!(Journal::load(&path).entries.is_empty());
        assert_eq!(c.ops.owner(12), None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn tab_click_restores_minmaxed_windows() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: None });
        // Minimise/maximise via sa propre barre de titre.
        c.ops.set_minmax(11, true);
        c.ops.set_minmax(10, true);
        c.ops.log.clear();
        let s11 = c.by_hwnd[&11];
        c.on_tab_clicked(s11);
        assert!(!c.ops.minmax(11), "onglet actif restaure");
        let restore = c.ops.log.iter().position(|l| l == "restore_if_minmax:11").unwrap();
        let place = c.ops.log.iter().position(|l| l.starts_with("place:")).unwrap();
        assert!(restore < place);
        let s10 = c.by_hwnd[&10];
        c.on_tab_clicked(s10);
        assert!(!c.ops.minmax(10));
    }

    #[test]
    fn new_drag_start_replaces_stale_drag() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let origin = c.ops.rect(10).unwrap();
        c.on_drag_start(10, true, origin);
        // MOVESIZEEND perdu ; la fenetre est restee deplacee.
        c.ops.wins.get_mut(&10).unwrap().rect = Some(Rect::new(origin.x + 200, origin.y + 100, origin.w, origin.h));
        c.on_drag_start(11, true, WR);
        assert_eq!(c.dragged(), Some(11));
        assert!(c.slot_of(10).is_some(), "l'ancien drag est annule, pas un undock");
        assert_eq!(c.ops.owner(10), Some(FRAME));
        assert_eq!(c.ops.rect(10), Some(origin), "recale dans son emplacement");
        c.on_drag_end(11, CLIENT.center(), WR);
        assert_eq!(c.ops.owner(11), Some(FRAME));
    }

    #[test]
    fn docked_left_edge_resize_stays_docked() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let origin = c.ops.rect(10).unwrap();
        c.on_drag_start(10, true, origin);
        // Bord gauche tire de 50 px vers la gauche : droite, haut et bas fixes.
        let resized = Rect::new(origin.x - 50, origin.y, origin.w + 50, origin.h);
        let cursor = Point { x: resized.x, y: resized.center().y };
        c.on_drag_move(cursor, Some(resized));
        assert_eq!(*c.overlay(), OverlayState::default(), "pas de guides pendant un redimensionnement");
        c.ops.log.clear();
        c.on_drag_end(10, cursor, resized);
        assert!(c.slot_of(10).is_some(), "un redimensionnement n'undocke pas");
        assert_eq!(c.ops.owner(10), Some(FRAME));
        assert_eq!(place_entries(&c), vec!["place:[10]".to_string()]);
        assert_eq!(c.ops.rect(10), Some(origin));
        assert_eq!(c.dragged(), None);
    }

    #[test]
    fn foreign_resize_ending_over_guide_does_not_dock() {
        let mut c = ctl();
        c.on_drag_start(10, true, WR);
        let p = CLIENT.center(); // guide Root
        // Coin bas-droit tire : gauche et haut fixes.
        let resized = Rect::new(WR.x, WR.y, WR.w + 60, WR.h + 40);
        c.on_drag_move(p, Some(resized));
        assert!(c.overlay().guides.is_empty());
        c.on_drag_end(10, p, resized);
        assert!(c.layout.is_empty());
        assert!(!c.ops.log.iter().any(|l| l.starts_with("set_owner")));
        assert!(c.journal.entries.is_empty());
    }

    #[test]
    fn restore_from_maximized_during_drag_is_a_move() {
        let mut c = ctl();
        // Fenetre maximisee tiree par sa barre de titre : restauree sous le curseur,
        // seul le haut reste a peu pres en place -> deplacement, pas redimensionnement.
        let maxed = Rect::new(-50, 0, 1100, 900);
        c.on_drag_start(10, true, maxed);
        let p = CLIENT.center();
        c.on_drag_move(p, Some(Rect::new(p.x - 200, 0, 400, 300)));
        assert!(!c.overlay().guides.is_empty());
        c.on_drag_end(10, p, Rect::new(p.x - 200, p.y - 10, 400, 300));
        assert_eq!(c.ops.owner(10), Some(FRAME));
    }

    #[test]
    fn on_minmax_restores_and_relayouts_docked_window() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let origin = c.ops.rect(10).unwrap();
        c.ops.set_minmax(10, true);
        c.ops.wins.get_mut(&10).unwrap().rect = Some(Rect::new(0, 0, 1920, 1040));
        c.on_minmax(10, Instant::now());
        assert!(!c.ops.minmax(10));
        assert_eq!(c.ops.rect(10), Some(origin));
        // Fenetre non dockee : ignoree.
        c.ops.set_minmax(11, true);
        c.on_minmax(11, Instant::now());
        assert!(c.ops.minmax(11));
    }

    #[test]
    fn on_minmax_rate_limited_per_window() {
        let mut c = ctl();
        drop_on(&mut c, 10, DropTarget::Root);
        let g10 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 11, DropTarget::Group { group: g10, side: Some(Side::Right) });
        let t0 = Instant::now();
        let ms = |v: u64| t0 + Duration::from_millis(v);
        let restores = |c: &Controller<FakeOps>, h: Hwnd| {
            c.ops.log.iter().filter(|l| **l == format!("restore_if_minmax:{h}")).count()
        };
        c.ops.log.clear();
        assert_eq!(c.next_minmax_deadline(), None, "rien en attente : pas de timer");
        c.ops.set_minmax(10, true);
        c.on_minmax(10, t0);
        assert_eq!(restores(&c, 10), 1);
        assert!(!c.ops.minmax(10));
        assert_eq!(c.next_minmax_deadline(), None);
        // Re-maximisee aussitot : differee (pas perdue) jusqu'a 500 ms apres la restauration.
        c.ops.set_minmax(10, true);
        c.on_minmax(10, ms(100));
        c.on_minmax(10, ms(499));
        assert_eq!(restores(&c, 10), 1);
        assert!(c.ops.minmax(10));
        assert_eq!(c.next_minmax_deadline(), Some(ms(500)));
        c.minmax_tick(ms(499));
        assert!(c.ops.minmax(10), "pas encore");
        c.minmax_tick(ms(500));
        assert!(!c.ops.minmax(10), "restauree a l'echeance");
        assert_eq!(restores(&c, 10), 2);
        assert_eq!(c.next_minmax_deadline(), None);
        // Une autre fenetre n'est pas limitee par la premiere.
        c.ops.set_minmax(11, true);
        c.on_minmax(11, ms(600));
        assert!(!c.ops.minmax(11));
        // Fenetre en attente puis non dockee : rien a refaire.
        c.ops.set_minmax(11, true);
        c.on_minmax(11, ms(700));
        assert!(c.next_minmax_deadline().is_some());
        let s11 = c.by_hwnd[&11];
        c.on_drag_start(11, true, WR);
        c.on_drag_end(11, Point { x: 5000, y: 5000 }, Rect::new(4000, 4000, 400, 300));
        assert!(c.slot(s11).is_none(), "11 libere");
        c.minmax_tick(ms(1200));
        assert_eq!(c.next_minmax_deadline(), None);
    }

    // ---- auto-hide -------------------------------------------------------

    const SCREEN: Rect = Rect::new(50, 40, 1000, 800);

    /// Cadre decale a l'ecran ; 10 a gauche (g1), 11 au bord droit (g2).
    fn two_groups() -> (Controller<FakeOps>, u32) {
        let mut c = ctl();
        c.on_frame_changed(SCREEN, 1.0, false);
        drop_on(&mut c, 10, DropTarget::Root);
        drop_on(&mut c, 11, DropTarget::FrameEdge(Side::Right));
        let g1 = group_of_hwnd(&c, 10);
        assert_ne!(g1, group_of_hwnd(&c, 11));
        (c, g1)
    }

    /// two_groups + g1 replie + panneau ouvert sur 10.
    fn panel_open() -> (Controller<FakeOps>, u32) {
        let (mut c, g1) = two_groups();
        c.on_pin_clicked(g1);
        let s10 = c.by_hwnd[&10];
        c.on_band_tab(s10);
        assert_eq!(c.panel_window(), Some(10));
        (c, g1)
    }

    fn panel_content_screen(c: &Controller<FakeOps>) -> Rect {
        offset(c.computed().panel.expect("panneau ouvert").group.content, c.client_screen)
    }

    #[test]
    fn unpin_hides_group_windows() {
        let (mut c, g1) = two_groups();
        c.ops.log.clear();
        c.on_pin_clicked(g1);
        let s10 = c.by_hwnd[&10];
        assert!(c.layout.is_autohidden(s10));
        assert_eq!(c.computed().bands.len(), 1);
        assert!(!c.ops.visible(10));
        assert!(c.journal.entries[&10].hidden_by_us);
        assert_eq!(place_entries(&c), vec!["place:[11]".to_string()]);
        assert!(c.ops.visible(11));
        let g2 = c.computed().groups.into_iter().find(|g| g.slots == vec![c.by_hwnd[&11]]).unwrap();
        assert_eq!(c.ops.rect(11), Some(offset(g2.content, SCREEN)));
        assert_eq!(c.panel_window(), None);
        assert!(!c.ops.log.iter().any(|l| l.starts_with("raise:")));
    }

    #[test]
    fn band_tab_opens_panel_and_raises() {
        let (mut c, g1) = two_groups();
        c.on_pin_clicked(g1);
        c.ops.log.clear();
        let s10 = c.by_hwnd[&10];
        c.on_band_tab(s10);
        assert_eq!(c.panel_window(), Some(10));
        assert!(c.ops.visible(10));
        assert!(!c.journal.entries[&10].hidden_by_us);
        assert_eq!(c.ops.rect(10), Some(panel_content_screen(&c)));
        let places = place_entries(&c);
        assert_eq!(places.len(), 1, "un seul batch : {places:?}");
        assert!(places[0].contains("10") && places[0].contains("11"), "{places:?}");
        let last_place = c.ops.log.iter().rposition(|l| l.starts_with("place:")).unwrap();
        let raise = c.ops.log.iter().position(|l| l == "raise:10").expect("raise:10");
        assert!(raise > last_place);
        // Deuxieme clic sur le meme onglet : le panneau reste ouvert (pas de bascule).
        c.on_band_tab(s10);
        assert_eq!(c.panel_window(), Some(10));
        assert!(c.ops.visible(10));
    }

    #[test]
    fn panel_window_restores_minmax_before_place() {
        let (mut c, g1) = two_groups();
        c.on_pin_clicked(g1);
        c.ops.set_minmax(10, true);
        c.ops.log.clear();
        c.on_band_tab(c.by_hwnd[&10]);
        assert!(!c.ops.minmax(10));
        let restore = c.ops.log.iter().position(|l| l == "restore_if_minmax:10").unwrap();
        let place = c.ops.log.iter().position(|l| l.starts_with("place:")).unwrap();
        assert!(restore < place);
    }

    #[test]
    fn destroyed_panel_window_closes_panel() {
        let (mut c, _) = panel_open();
        c.ops.kill(10);
        c.on_destroyed(10);
        assert_eq!(c.layout.open_panel_slot(), None);
        assert!(c.computed().panel.is_none());
    }

    #[test]
    fn redocking_panel_window_into_tree_closes_panel() {
        let (mut c, g1) = two_groups();
        // g1 = onglets 10 + 12 : apres le re-dock de 10, 12 ne doit pas surgir dans le panneau.
        drop_on(&mut c, 12, DropTarget::Group { group: g1, side: None });
        c.on_pin_clicked(g1);
        c.on_band_tab(c.by_hwnd[&10]);
        assert_eq!(c.panel_window(), Some(10));
        let g2 = group_of_hwnd(&c, 11);
        drop_on(&mut c, 10, DropTarget::Group { group: g2, side: None });
        assert_eq!(group_of_hwnd(&c, 10), g2);
        assert_eq!(c.layout.open_panel_slot(), None);
        assert!(c.computed().panel.is_none());
    }

    #[test]
    fn foreground_elsewhere_closes_panel() {
        let (mut c, _) = panel_open();
        c.on_foreground(10);
        assert_eq!(c.panel_window(), Some(10), "sa propre fenetre garde le panneau ouvert");
        assert!(c.ops.visible(10));
        c.on_foreground(11);
        assert_eq!(c.panel_window(), None);
        assert!(c.computed().panel.is_none());
        assert!(!c.ops.visible(10));
        assert!(c.journal.entries[&10].hidden_by_us);
        assert!(c.ops.visible(11));
    }

    #[test]
    fn foreground_of_panel_dialog_keeps_panel_open() {
        use crate::ops::FakeWin;
        let (mut c, _) = panel_open();
        let s10 = c.by_hwnd[&10];
        c.ops.add(20, FakeWin { owner: Some(10), ..Default::default() });
        c.ops.add(21, FakeWin { owner: Some(20), ..Default::default() });
        c.on_foreground(20);
        assert_eq!(c.panel_window(), Some(10), "boite de dialogue de la fenetre du panneau");
        c.on_foreground(21);
        assert_eq!(c.panel_window(), Some(10), "proprietaire indirect");
        // Cycle de proprietaires : borne, et le panneau se ferme.
        c.ops.add(40, FakeWin { owner: Some(41), ..Default::default() });
        c.ops.add(41, FakeWin { owner: Some(40), ..Default::default() });
        c.on_foreground(40);
        assert_eq!(c.panel_window(), None);
        c.on_band_tab(s10);
        c.ops.add(30, FakeWin::default());
        c.on_foreground(30);
        assert_eq!(c.panel_window(), None, "fenetre sans rapport : fermeture");
    }

    #[test]
    fn foreground_ignored_while_dragging_or_closing() {
        let (mut c, _) = panel_open();
        c.on_drag_start(12, true, WR);
        c.on_foreground(12);
        assert_eq!(c.panel_window(), Some(10));
        c.on_drag_end(12, Point { x: 5, y: 5 }, WR);
        c.begin_shutdown(Instant::now());
        c.on_foreground(11);
        assert!(c.ops.visible(10));
    }

    #[test]
    fn pin_from_panel_redocks() {
        let (mut c, g1) = panel_open();
        c.on_pin_clicked(g1);
        let s10 = c.by_hwnd[&10];
        assert!(c.computed().bands.is_empty());
        assert!(c.computed().panel.is_none());
        assert_eq!(c.panel_window(), None);
        assert!(!c.layout.is_autohidden(s10));
        assert_eq!(c.layout.group_of(s10), Some(g1));
        assert!(c.ops.visible(10) && c.ops.visible(11));
        assert!(!c.journal.entries[&10].hidden_by_us);
        let g = c.computed().groups.into_iter().find(|g| g.id == g1).unwrap();
        assert_eq!(c.ops.rect(10), Some(offset(g.content, SCREEN)));
    }

    #[test]
    fn pin_from_band_without_panel_redocks() {
        let (mut c, g1) = two_groups();
        c.on_pin_clicked(g1);
        assert!(!c.ops.visible(10));
        c.on_pin_clicked(g1);
        assert!(c.computed().bands.is_empty());
        assert!(c.ops.visible(10));
        assert!(!c.journal.entries[&10].hidden_by_us);
    }

    #[test]
    fn shutdown_unhides_and_closes_collapsed_windows() {
        let (mut c, g1) = two_groups();
        c.on_pin_clicked(g1);
        assert!(!c.ops.visible(10));
        let t0 = Instant::now();
        c.begin_shutdown(t0);
        // Fenetre repliee : comptee comme dockee, reaffichee et fermee.
        assert!(c.ops.visible(10));
        assert!(!c.journal.entries[&10].hidden_by_us);
        assert!(c.ops.closed(10) && c.ops.closed(11));
        // Pendant la grace, un relayout ne la recache pas.
        c.on_frame_changed(Rect::new(60, 60, 1000, 800), 1.0, false);
        assert!(c.ops.visible(10));
        // 11 se ferme, 10 refuse : liberee au bout de 10 s.
        c.ops.kill(11);
        c.on_destroyed(11);
        assert!(!c.shutdown_tick(t0 + Duration::from_secs(9)));
        assert!(c.shutdown_tick(t0 + Duration::from_secs(10)));
        assert_eq!(c.ops.owner(10), None);
        assert!(c.ops.visible(10));
        assert!(c.journal.entries.is_empty());
    }

    #[test]
    fn docking_while_panel_open_closes_panel() {
        let (mut c, _) = panel_open();
        c.ops.log.clear();
        drop_on(&mut c, 12, DropTarget::FrameEdge(Side::Bottom));
        assert_eq!(c.ops.owner(12), Some(FRAME));
        assert!(c.slot_of(12).is_some());
        assert_eq!(c.panel_window(), None);
        assert!(c.computed().panel.is_none());
        assert!(!c.ops.visible(10));
        assert!(c.journal.entries[&10].hidden_by_us);
        // Le panneau est ferme (10 cachee) avant la prise de possession de 12.
        let hide = c.ops.log.iter().position(|l| l == "set_visible:10:false").unwrap();
        let own = c.ops.log.iter().position(|l| l == "set_owner:12").unwrap();
        assert!(hide < own);
        assert!(!c.ops.log.iter().skip(own).any(|l| l == "raise:10"));
    }

    #[test]
    fn panel_resize_updates_extent() {
        let (mut c, _) = panel_open();
        let panel = c.computed().panel.unwrap();
        let inner = c.computed().inner;
        let before = panel.group.content;
        // 300 px d'epaisseur depuis le bord du panneau.
        let pos = match panel.side {
            Side::Left => inner.x + 300,
            Side::Right => inner.x + inner.w - 300,
            Side::Top => inner.y + 300,
            Side::Bottom => inner.y + inner.h - 300,
        };
        c.ops.log.clear();
        c.on_panel_resize(pos);
        let after = c.computed().panel.unwrap().group.content;
        let thickness = match panel.side {
            Side::Left | Side::Right => after.w,
            Side::Top | Side::Bottom => after.h + c.computed().panel.unwrap().group.strip.h,
        };
        assert_eq!(thickness, 300);
        assert_ne!(after, before);
        assert_eq!(c.ops.rect(10), Some(offset(after, SCREEN)));
        assert!(c.ops.log.iter().any(|l| l == "raise:10"));
        assert_eq!(c.panel_window(), Some(10));
    }

    #[test]
    fn tab_click_in_panel_switches_active_window() {
        let (mut c, g1) = two_groups();
        // 12 rejoint le groupe de 10 avant le repli.
        drop_on(&mut c, 12, DropTarget::Group { group: g1, side: None });
        c.on_pin_clicked(g1);
        c.on_band_tab(c.by_hwnd[&10]);
        assert_eq!(c.panel_window(), Some(10));
        assert!(!c.ops.visible(12));
        c.on_tab_clicked(c.by_hwnd[&12]);
        assert_eq!(c.panel_window(), Some(12));
        assert!(c.ops.visible(12) && !c.ops.visible(10));
        assert_eq!(c.ops.rect(12), Some(panel_content_screen(&c)));
    }

    #[test]
    fn undock_open_panel_window_with_siblings_closes_panel_first() {
        let (mut c, g1) = two_groups();
        drop_on(&mut c, 12, DropTarget::Group { group: g1, side: None });
        c.on_pin_clicked(g1);
        c.on_band_tab(c.by_hwnd[&10]);
        assert_eq!(c.panel_window(), Some(10));
        let origin = panel_content_screen(&c);
        c.on_drag_start(10, true, origin);
        let moved = Rect::new(origin.x + 200, origin.y + 100, origin.w, origin.h);
        c.ops.log.clear();
        c.on_drag_end(10, Point { x: 5, y: 5 }, moved);
        assert!(c.slot_of(10).is_none());
        assert_eq!(c.panel_window(), None);
        assert!(c.layout.open_panel_slot().is_none());
        assert!(!c.ops.log.iter().any(|l| l == "set_visible:12:true"), "{:?}", c.ops.log);
    }

    #[test]
    fn foreground_closes_panel_whose_active_slot_is_greyed() {
        let (mut c, g1) = two_groups();
        drop_on(&mut c, 12, DropTarget::Group { group: g1, side: None });
        c.on_pin_clicked(g1);
        let s10 = c.by_hwnd[&10];
        c.on_band_tab(s10);
        c.ops.kill(10);
        c.on_destroyed(10);
        c.on_band_tab(s10);
        assert_eq!(c.layout.open_panel_slot(), Some(s10));
        assert_eq!(c.panel_window(), None);
        c.on_foreground(11);
        assert_eq!(c.layout.open_panel_slot(), None);
        assert!(c.computed().panel.is_none());
    }

    #[test]
    fn drag_collapsed_window_out_undocks() {
        let (mut c, _) = panel_open();
        let origin = panel_content_screen(&c);
        c.on_drag_start(10, true, origin);
        assert!(matches!(c.drag, DragState::Docked { hwnd: 10, origin: o, .. } if o == origin));
        let moved = Rect::new(origin.x + 200, origin.y + 100, origin.w, origin.h);
        c.on_drag_end(10, Point { x: 5, y: 5 }, moved);
        assert!(c.slot_of(10).is_none());
        assert!(c.computed().bands.is_empty());
        assert_eq!(c.panel_window(), None);
        assert_eq!(c.ops.owner(10), None);
        assert!(c.ops.visible(10));
    }

    #[test]
    fn drag_collapsed_band_window_uses_band_origin() {
        let (mut c, g1) = two_groups();
        c.on_pin_clicked(g1);
        let band = offset(c.computed().bands[0].rect, SCREEN);
        c.on_drag_start(10, true, WR);
        assert!(matches!(c.drag, DragState::Docked { hwnd: 10, origin: o, .. } if o == band));
        c.cancel_drag();
    }

    #[test]
    fn accessors_expose_slots_and_drag() {
        let mut c = ctl();
        assert_eq!(c.dragged(), None);
        c.on_drag_start(10, true, WR);
        assert_eq!(c.dragged(), Some(10));
        c.on_drag_end(10, CLIENT.center(), WR);
        assert_eq!(c.dragged(), None);
        let s = c.slot_of(10).unwrap();
        c.on_set_title(10, "T".into());
        assert_eq!(c.slot(s), Some(&Slot { hwnd: Some(10), title: "T".into() }));
        assert!(!c.is_closing());
        c.begin_shutdown(Instant::now());
        assert!(c.is_closing());
    }

    // ---- redimensionnement par le bord d'une fenetre dockee = boite (VS) ------

    /// Redimensionne `h` (rect visible ecran) de `origin` a `to`, deplacement puis fin.
    fn edge_resize(c: &mut Controller<FakeOps>, h: Hwnd, to: Rect) {
        let origin = c.ops.rect(h).unwrap();
        c.on_drag_start(h, true, origin);
        let cursor = to.center();
        c.on_drag_move(cursor, Some(to));
        c.on_drag_end(h, cursor, to);
    }

    /// Hwnds de chaque `place:[..]` du journal des ops.
    fn placed(c: &Controller<FakeOps>) -> Vec<Vec<Hwnd>> {
        place_entries(c)
            .iter()
            .map(|l| {
                let ids = l.trim_start_matches("place:[").trim_end_matches(']');
                ids.split(',').filter(|x| !x.is_empty()).map(|x| x.parse().unwrap()).collect()
            })
            .collect()
    }

    /// Cote a cote : 10 a gauche, 11 a droite.
    fn side_by_side() -> Controller<FakeOps> {
        side_by_side_at(1.0)
    }

    fn side_by_side_at(scale: f32) -> Controller<FakeOps> {
        let mut c = ctl();
        c.on_frame_changed(SCREEN, scale, false);
        drop_on(&mut c, 10, DropTarget::Root);
        drop_on(&mut c, 11, DropTarget::FrameEdge(Side::Right));
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        assert!(a.x + a.w < b.x);
        c
    }

    /// Empiles : 10 en haut, 11 en bas.
    fn stacked() -> Controller<FakeOps> {
        stacked_at(1.0)
    }

    fn stacked_at(scale: f32) -> Controller<FakeOps> {
        let mut c = ctl();
        c.on_frame_changed(SCREEN, scale, false);
        drop_on(&mut c, 10, DropTarget::Root);
        drop_on(&mut c, 11, DropTarget::FrameEdge(Side::Bottom));
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        assert!(a.y + a.h < b.y);
        c
    }

    #[test]
    fn edge_resize_back_near_start_stays_resizing_and_followed() {
        let mut c = side_by_side();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        c.on_drag_start(11, true, b);
        let far = Rect::new(b.x - 50, b.y, b.w + 50, b.h);
        c.on_drag_move(far.center(), Some(far));
        // Retour pres du depart (taille dans RESIZE_TOL) : toujours un redimensionnement.
        let near = Rect::new(b.x - 3, b.y, b.w + 3, b.h);
        c.on_drag_move(Point { x: near.x, y: near.center().y }, Some(near));
        assert_eq!(*c.overlay(), OverlayState::default(), "pas de guides en cours de redimensionnement");
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w - 3, a.h)), "la boite suit");
        c.on_drag_end(11, near.center(), near);
        assert_eq!(c.ops.rect(11), Some(near));
    }

    #[test]
    fn edge_resize_same_rect_twice_does_not_relayout() {
        let mut c = side_by_side();
        let b = c.ops.rect(11).unwrap();
        c.on_drag_start(11, true, b);
        let to = Rect::new(b.x - 50, b.y, b.w + 50, b.h);
        assert!(c.on_drag_move(to.center(), Some(to)));
        c.ops.log.clear();
        assert!(!c.on_drag_move(to.center(), Some(to)), "rien n'a change");
        assert!(placed(&c).is_empty(), "{:?}", placed(&c));
        c.on_drag_end(11, to.center(), to);
    }

    #[test]
    fn edge_resize_corner_moves_two_splitters() {
        // H[V[10, 12], 11] : coin bas-droit de 10.
        let mut c = side_by_side();
        let g1 = group_of_hwnd(&c, 10);
        drop_on(&mut c, 12, DropTarget::Group { group: g1, side: Some(Side::Bottom) });
        let (a, b, d) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap(), c.ops.rect(12).unwrap());
        edge_resize(&mut c, 10, Rect::new(a.x, a.y, a.w + 30, a.h + 20));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w + 30, a.h + 20)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x + 30, b.y, b.w - 30, b.h)));
        assert_eq!(c.ops.rect(12), Some(Rect::new(d.x, d.y + 20, d.w + 30, d.h - 20)));
    }

    #[test]
    fn edge_resize_in_tabbed_group() {
        let mut c = side_by_side();
        let g2 = group_of_hwnd(&c, 11);
        drop_on(&mut c, 12, DropTarget::Group { group: g2, side: None });
        let active = if c.ops.visible(12) { 12 } else { 11 };
        let other = 23 - active;
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(active).unwrap());
        edge_resize(&mut c, active, Rect::new(b.x - 50, b.y, b.w + 50, b.h));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w - 50, a.h)));
        assert_eq!(c.ops.rect(active), Some(Rect::new(b.x - 50, b.y, b.w + 50, b.h)));
        assert!(!c.ops.visible(other), "l'onglet inactif reste cache");
        assert_eq!(group_of_hwnd(&c, other), group_of_hwnd(&c, active));
    }

    #[test]
    fn edge_resize_at_scale_1_5() {
        let mut c = side_by_side_at(1.5);
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        assert_eq!(b.x - (a.x + a.w), 9, "separateur 6 DIP a 150 %");
        edge_resize(&mut c, 11, Rect::new(b.x - 50, b.y, b.w + 50, b.h));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w - 50, a.h)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x - 50, b.y, b.w + 50, b.h)));

        let mut c = stacked_at(1.5);
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        edge_resize(&mut c, 11, Rect::new(b.x, b.y - 30, b.w, b.h + 30));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w, a.h - 30)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x, b.y - 30, b.w, b.h + 30)));
    }

    #[test]
    fn edge_resize_right_panel_left_edge() {
        let (mut c, _) = two_groups();
        let g2 = group_of_hwnd(&c, 11);
        c.on_pin_clicked(g2);
        c.on_band_tab(c.by_hwnd[&11]);
        let panel = c.computed().panel.unwrap();
        assert_eq!(panel.side, Side::Right);
        let w0 = panel.group.content.w;
        let r = c.ops.rect(11).unwrap();
        edge_resize(&mut c, 11, Rect::new(r.x - 40, r.y, r.w + 40, r.h));
        assert_eq!(c.computed().panel.unwrap().group.content.w, w0 + 40);
        assert_eq!(c.ops.rect(11), Some(Rect::new(r.x - 40, r.y, r.w + 40, r.h)));
    }

    #[test]
    fn edge_resize_bottom_panel_top_edge() {
        let mut c = stacked();
        let g2 = group_of_hwnd(&c, 11);
        c.on_pin_clicked(g2);
        c.on_band_tab(c.by_hwnd[&11]);
        let panel = c.computed().panel.unwrap();
        assert_eq!(panel.side, Side::Bottom);
        let h0 = panel.group.content.h;
        let r = c.ops.rect(11).unwrap();
        edge_resize(&mut c, 11, Rect::new(r.x, r.y - 40, r.w, r.h + 40));
        assert_eq!(c.computed().panel.unwrap().group.content.h, h0 + 40);
        assert_eq!(c.ops.rect(11), Some(Rect::new(r.x, r.y - 40, r.w, r.h + 40)));
    }

    #[test]
    fn edge_resize_right_window_left_edge_moves_splitter() {
        let mut c = side_by_side();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        edge_resize(&mut c, 11, Rect::new(b.x - 50, b.y, b.w + 50, b.h));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w - 50, a.h)), "le voisin de gauche retrecit");
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x - 50, b.y, b.w + 50, b.h)));
        assert_eq!(c.slot_of(11).map(|_| c.ops.owner(11)), Some(Some(FRAME)));
        assert_eq!(c.dragged(), None);
    }

    #[test]
    fn edge_resize_left_window_right_edge_enlarges() {
        let mut c = side_by_side();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        edge_resize(&mut c, 10, Rect::new(a.x, a.y, a.w + 40, a.h));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w + 40, a.h)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x + 40, b.y, b.w - 40, b.h)));
    }

    #[test]
    fn edge_resize_stacked_bottom_edge() {
        let mut c = stacked();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        edge_resize(&mut c, 10, Rect::new(a.x, a.y, a.w, a.h + 30));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w, a.h + 30)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x, b.y + 30, b.w, b.h - 30)));
    }

    #[test]
    fn edge_resize_stacked_top_edge() {
        let mut c = stacked();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        // Le haut de la fenetre est sous la bande d'onglets : la bande suit.
        edge_resize(&mut c, 11, Rect::new(b.x, b.y - 30, b.w, b.h + 30));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w, a.h - 30)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x, b.y - 30, b.w, b.h + 30)));
    }

    #[test]
    fn edge_resize_nested_moves_ancestor_splitter() {
        // H[10, V[11, 12]] : le bord gauche de 11 est le separateur racine.
        let mut c = side_by_side();
        let g2 = group_of_hwnd(&c, 11);
        drop_on(&mut c, 12, DropTarget::Group { group: g2, side: Some(Side::Bottom) });
        let (a, b, d) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap(), c.ops.rect(12).unwrap());
        assert_eq!(b.x, d.x);
        edge_resize(&mut c, 11, Rect::new(b.x - 50, b.y, b.w + 50, b.h));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w - 50, a.h)));
        assert_eq!(c.ops.rect(11), Some(Rect::new(b.x - 50, b.y, b.w + 50, b.h)));
        assert_eq!(c.ops.rect(12), Some(Rect::new(d.x - 50, d.y, d.w + 50, d.h)));
    }

    #[test]
    fn edge_resize_on_frame_border_snaps_back() {
        let mut c = side_by_side();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        // Bord gauche de 10 = bord du cadre : aucun separateur.
        edge_resize(&mut c, 10, Rect::new(a.x - 50, a.y, a.w + 50, a.h));
        assert_eq!(c.ops.rect(10), Some(a));
        assert_eq!(c.ops.rect(11), Some(b));
        assert!(c.slot_of(10).is_some());
    }

    #[test]
    fn edge_resize_live_moves_neighbour_but_not_dragged_window() {
        let mut c = side_by_side();
        let (a, b) = (c.ops.rect(10).unwrap(), c.ops.rect(11).unwrap());
        c.on_drag_start(11, true, b);
        c.ops.log.clear();
        let to = Rect::new(b.x - 50, b.y, b.w + 50, b.h);
        // La fenetre est redimensionnee par le systeme (boucle modale), pas par nous.
        c.ops.wins.get_mut(&11).unwrap().rect = Some(to);
        c.on_drag_move(to.center(), Some(to));
        assert_eq!(c.ops.rect(10), Some(Rect::new(a.x, a.y, a.w - 50, a.h)), "le voisin suit en direct");
        assert!(!placed(&c).is_empty());
        assert!(
            placed(&c).iter().all(|b| !b.contains(&11)),
            "la fenetre redimensionnee n'est pas placee pendant la boucle: {:?}",
            placed(&c)
        );
        c.on_drag_end(11, to.center(), to);
        assert_eq!(c.ops.rect(11), Some(to));
    }

    #[test]
    fn edge_resize_panel_inner_edge_resizes_panel() {
        let (mut c, _) = panel_open();
        let panel = c.computed().panel.unwrap();
        assert_eq!(panel.side, Side::Left);
        let w0 = panel.group.content.w;
        let r = c.ops.rect(10).unwrap();
        edge_resize(&mut c, 10, Rect::new(r.x, r.y, r.w - 60, r.h));
        assert_eq!(c.computed().panel.unwrap().group.content.w, w0 - 60);
        assert_eq!(c.ops.rect(10), Some(Rect::new(r.x, r.y, r.w - 60, r.h)));
        assert_eq!(c.panel_window(), Some(10));
    }
}
