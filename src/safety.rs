#![allow(dead_code)]
//! Rescue journal: guarantees no third-party window is ever lost.

use crate::ops::{Hwnd, WindowOps};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Entry {
    pub original_owner: Option<i64>,
    pub hidden_by_us: bool,
    pub tool_window_added: bool,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Journal {
    pub entries: BTreeMap<i64, Entry>,
}

impl Journal {
    /// Absent ou corrompu -> journal vide.
    pub fn load(path: &Path) -> Journal {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Ecrit `<path>.tmp` puis renomme par-dessus `path`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }

    /// Ne reecrase pas une entree existante.
    pub fn record(&mut self, h: Hwnd, original_owner: Option<Hwnd>) {
        self.entries.entry(h as i64).or_insert(Entry {
            original_owner: original_owner.map(|o| o as i64),
            hidden_by_us: false,
            tool_window_added: false,
        });
    }

    pub fn set_hidden(&mut self, h: Hwnd, hidden: bool) {
        if let Some(e) = self.entries.get_mut(&(h as i64)) {
            e.hidden_by_us = hidden;
        }
    }

    pub fn set_tool_window(&mut self, h: Hwnd, on: bool) {
        if let Some(e) = self.entries.get_mut(&(h as i64)) {
            e.tool_window_added = on;
        }
    }

    /// Oublie l'entree sans toucher a la fenetre (non modifiee, ou morte).
    pub fn forget(&mut self, h: Hwnd) {
        self.entries.remove(&(h as i64));
    }

    /// Restaure puis oublie (l'entree est retiree meme si la fenetre est morte).
    pub fn release(&mut self, h: Hwnd, ops: &mut dyn WindowOps) {
        let Some(e) = self.entries.remove(&(h as i64)) else { return };
        if ops.is_alive(h) {
            if e.hidden_by_us {
                ops.set_visible(h, true);
            }
            let _ = ops.set_owner(h, e.original_owner.map(|o| o as Hwnd));
            if e.tool_window_added {
                ops.set_tool_window(h, false);
            }
        }
    }

    pub fn release_all(&mut self, ops: &mut dyn WindowOps) {
        let keys: Vec<i64> = self.entries.keys().copied().collect();
        for k in keys {
            self.release(k as Hwnd, ops);
        }
    }
}

/// %LOCALAPPDATA%\DockEveryThing\state.json (repli : repertoire courant).
pub fn journal_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("DockEveryThing").join("state.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::FakeOps;

    #[test]
    fn release_restores_owner_visibility_and_style() {
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let mut j = Journal::default();
        j.record(10, None);
        ops.set_owner(10, Some(99)).unwrap();
        j.set_hidden(10, true);
        ops.set_visible(10, false);
        j.set_tool_window(10, true);
        ops.set_tool_window(10, true);
        j.release(10, &mut ops);
        assert_eq!(ops.owner(10), None);
        assert!(ops.visible(10));
        assert!(!ops.tool(10));
        assert!(j.entries.is_empty());
    }

    #[test]
    fn release_all_skips_dead_windows() {
        let mut ops = FakeOps::new();
        ops.add_window(10);
        ops.kill(10);
        let mut j = Journal::default();
        j.record(10, Some(5));
        j.set_hidden(10, true);
        j.set_tool_window(10, true);
        ops.log.clear();
        j.release_all(&mut ops);
        assert!(ops.log.is_empty());
        assert!(j.entries.is_empty());
    }

    #[test]
    fn record_keeps_first_original_owner() {
        let mut j = Journal::default();
        j.record(10, Some(5));
        j.record(10, Some(99));
        assert_eq!(j.entries[&10].original_owner, Some(5));
    }

    #[test]
    fn set_on_unknown_hwnd_is_ignored() {
        let mut j = Journal::default();
        j.set_hidden(7, true);
        j.set_tool_window(7, true);
        assert!(j.entries.is_empty());
    }

    #[test]
    fn journal_roundtrip_and_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("det_safety_test_{}", std::process::id()));
        let path = dir.join("sub").join("state.json");
        let mut j = Journal::default();
        j.record(10, Some(5));
        j.set_hidden(10, true);
        j.record(11, None);
        j.save(&path).unwrap();
        assert_eq!(Journal::load(&path), j);
        std::fs::write(&path, "garbage").unwrap();
        assert!(Journal::load(&path).entries.is_empty());
        assert!(Journal::load(&dir.join("absent.json")).entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
