#![allow(dead_code)]
//! Abstraction over Win32 window manipulation (testable controller).

use crate::geom::Rect;
use serde::{Deserialize, Serialize};

pub type Hwnd = isize;

/// Identite d'une fenetre au moment ou on l'a prise : permet de detecter la
/// reutilisation d'un HWND (fenetre detruite puis numero recycle) avant de la restaurer.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WinIdentity {
    pub pid: u32,
    pub class: String,
    /// Date de creation du processus (FILETIME) ; 0 si illisible.
    pub created: u64,
}

#[derive(Debug)]
pub struct OpError;

pub trait WindowOps {
    fn is_alive(&self, h: Hwnd) -> bool;
    fn owner(&self, h: Hwnd) -> Option<Hwnd>;
    /// None si la fenetre est morte.
    fn identity(&self, h: Hwnd) -> Option<WinIdentity>;
    fn set_owner(&mut self, h: Hwnd, owner: Option<Hwnd>) -> Result<(), OpError>;
    fn set_visible(&mut self, h: Hwnd, visible: bool);
    /// Si la fenetre n'est pas visible (cachee par nous OU par le systeme parce que son
    /// proprietaire etait minimise) : l'afficher sans l'activer. Fin de toute liberation.
    fn ensure_visible(&mut self, h: Hwnd);
    fn restore_if_minmax(&mut self, h: Hwnd);
    /// Rectangles VISIBLES, écran ; l'impl compense.
    fn place(&mut self, batch: &[(Hwnd, Rect)]);
    fn post_close(&mut self, h: Hwnd);
    /// OwnerMode::Manual uniquement.
    fn set_tool_window(&mut self, h: Hwnd, on: bool);
    /// Au-dessus des autres fenetres, sans activation (panneau auto-hide ouvert).
    fn raise(&mut self, h: Hwnd);
}

/// Étend le rectangle visuel par les bordures invisibles (window_rect vs frame_bounds).
pub fn compensate(visual: Rect, window_rect: Rect, frame_bounds: Rect) -> Rect {
    let left = frame_bounds.x - window_rect.x;
    let top = frame_bounds.y - window_rect.y;
    let right = (window_rect.x + window_rect.w) - (frame_bounds.x + frame_bounds.w);
    let bottom = (window_rect.y + window_rect.h) - (frame_bounds.y + frame_bounds.h);
    Rect::new(visual.x - left, visual.y - top, visual.w + left + right, visual.h + top + bottom)
}

#[cfg(test)]
#[allow(unused_imports)]
pub use fake::{FakeOps, FakeWin};

#[cfg(test)]
mod fake {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Clone, Debug)]
    pub struct FakeWin {
        pub alive: bool,
        pub owner: Option<Hwnd>,
        pub visible: bool,
        pub tool: bool,
        pub minmax: bool,
        pub rect: Option<Rect>,
        pub closed: bool,
        pub identity: WinIdentity,
        /// Cachee par le systeme parce que son proprietaire est minimise (WS_VISIBLE retire).
        pub hidden_by_owner: bool,
    }

    impl Default for FakeWin {
        fn default() -> Self {
            FakeWin {
                alive: true,
                owner: None,
                visible: true,
                tool: false,
                minmax: false,
                rect: None,
                closed: false,
                identity: WinIdentity { pid: 100, class: "Fake".into(), created: 1 },
                hidden_by_owner: false,
            }
        }
    }

    #[derive(Default)]
    pub struct FakeOps {
        pub wins: HashMap<Hwnd, FakeWin>,
        pub fail_owner: HashSet<Hwnd>,
        pub log: Vec<String>,
        /// Si defini : chaque modification d'une fenetre logue d'abord l'etat du journal
        /// SUR DISQUE (`disk:<h>:recorded=<b>:hidden=<b>:tool=<b>`), pour verifier
        /// « journalise et sauve avant d'appliquer ».
        pub journal_probe: Option<std::path::PathBuf>,
    }

    impl FakeOps {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn add(&mut self, h: Hwnd, w: FakeWin) {
            self.wins.insert(h, w);
        }
        pub fn add_window(&mut self, h: Hwnd) {
            self.add(h, FakeWin::default());
        }
        pub fn visible(&self, h: Hwnd) -> bool {
            self.wins.get(&h).is_some_and(|w| w.visible)
        }
        pub fn tool(&self, h: Hwnd) -> bool {
            self.wins.get(&h).is_some_and(|w| w.tool)
        }
        pub fn rect(&self, h: Hwnd) -> Option<Rect> {
            self.wins.get(&h).and_then(|w| w.rect)
        }
        pub fn closed(&self, h: Hwnd) -> bool {
            self.wins.get(&h).is_some_and(|w| w.closed)
        }
        pub fn set_minmax(&mut self, h: Hwnd, v: bool) {
            if let Some(w) = self.wins.get_mut(&h) {
                w.minmax = v;
            }
        }
        pub fn minmax(&self, h: Hwnd) -> bool {
            self.wins.get(&h).is_some_and(|w| w.minmax)
        }
        fn probe(&mut self, h: Hwnd) {
            let Some(p) = &self.journal_probe else { return };
            let j = crate::safety::Journal::load(p);
            let e = j.entries.get(&(h as i64));
            self.log.push(format!(
                "disk:{h}:recorded={}:hidden={}:tool={}",
                e.is_some(),
                e.is_some_and(|e| e.hidden_by_us),
                e.is_some_and(|e| e.tool_window_added)
            ));
        }
        /// Minimisation du proprietaire `o` (mode Native) : le systeme cache ses fenetres
        /// possedees visibles, qui ne sont reaffichees qu'a la restauration de `o`.
        pub fn minimize_owner(&mut self, o: Hwnd) {
            for w in self.wins.values_mut() {
                if w.owner == Some(o) && w.visible {
                    w.visible = false;
                    w.hidden_by_owner = true;
                }
            }
        }
        pub fn restore_owner(&mut self, o: Hwnd) {
            for w in self.wins.values_mut() {
                if w.owner == Some(o) && w.hidden_by_owner {
                    w.visible = true;
                    w.hidden_by_owner = false;
                }
            }
        }
        pub fn kill(&mut self, h: Hwnd) {
            if let Some(w) = self.wins.get_mut(&h) {
                w.alive = false;
            }
        }
    }

    impl WindowOps for FakeOps {
        fn is_alive(&self, h: Hwnd) -> bool {
            self.wins.get(&h).is_some_and(|w| w.alive)
        }
        fn owner(&self, h: Hwnd) -> Option<Hwnd> {
            self.wins.get(&h).and_then(|w| w.owner)
        }
        fn identity(&self, h: Hwnd) -> Option<WinIdentity> {
            self.wins.get(&h).filter(|w| w.alive).map(|w| w.identity.clone())
        }
        fn set_owner(&mut self, h: Hwnd, owner: Option<Hwnd>) -> Result<(), OpError> {
            self.probe(h);
            self.log.push(format!("set_owner:{h}"));
            if self.fail_owner.contains(&h) {
                return Err(OpError);
            }
            match self.wins.get_mut(&h) {
                Some(w) => {
                    w.owner = owner;
                    Ok(())
                }
                None => Err(OpError),
            }
        }
        fn set_visible(&mut self, h: Hwnd, visible: bool) {
            self.probe(h);
            self.log.push(format!("set_visible:{h}:{visible}"));
            if let Some(w) = self.wins.get_mut(&h) {
                w.visible = visible;
                w.hidden_by_owner = false;
            }
        }
        fn ensure_visible(&mut self, h: Hwnd) {
            if !self.wins.get(&h).is_some_and(|w| w.alive && !w.visible) {
                return;
            }
            self.probe(h);
            self.log.push(format!("ensure_visible:{h}"));
            if let Some(w) = self.wins.get_mut(&h) {
                w.visible = true;
                w.hidden_by_owner = false;
            }
        }
        /// Ne logue que si la fenetre etait reellement minimisee/maximisee.
        fn restore_if_minmax(&mut self, h: Hwnd) {
            if let Some(w) = self.wins.get_mut(&h).filter(|w| w.minmax) {
                w.minmax = false;
                self.log.push(format!("restore_if_minmax:{h}"));
            }
        }
        fn place(&mut self, batch: &[(Hwnd, Rect)]) {
            let ids: Vec<String> = batch.iter().map(|(h, _)| h.to_string()).collect();
            self.log.push(format!("place:[{}]", ids.join(",")));
            for (h, r) in batch {
                if let Some(w) = self.wins.get_mut(h) {
                    w.rect = Some(*r);
                }
            }
        }
        fn post_close(&mut self, h: Hwnd) {
            self.log.push(format!("post_close:{h}"));
            if let Some(w) = self.wins.get_mut(&h) {
                w.closed = true;
            }
        }
        fn set_tool_window(&mut self, h: Hwnd, on: bool) {
            self.probe(h);
            self.log.push(format!("set_tool_window:{h}:{on}"));
            if let Some(w) = self.wins.get_mut(&h) {
                w.tool = on;
            }
        }
        fn raise(&mut self, h: Hwnd) {
            self.log.push(format!("raise:{h}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compensate_expands_by_invisible_borders() {
        let w = Rect::new(100, 100, 800, 600);
        let f = Rect::new(107, 100, 786, 593);
        let v = Rect::new(0, 0, 400, 300);
        assert_eq!(compensate(v, w, f), Rect::new(-7, 0, 414, 307));
    }
}
