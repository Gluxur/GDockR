#![allow(dead_code)]
//! Rescue journal: guarantees no third-party window is ever lost.

use crate::ops::{Hwnd, WinIdentity, WindowOps};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Entry {
    pub original_owner: Option<i64>,
    pub hidden_by_us: bool,
    pub tool_window_added: bool,
    /// Identite au moment de la prise (absent dans un state.json d'avant ce champ).
    #[serde(default)]
    pub identity: Option<WinIdentity>,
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
    pub fn record(&mut self, h: Hwnd, original_owner: Option<Hwnd>, identity: Option<WinIdentity>) {
        self.entries.entry(h as i64).or_insert(Entry {
            original_owner: original_owner.map(|o| o as i64),
            hidden_by_us: false,
            tool_window_added: false,
            identity,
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

    /// En session : restaure puis oublie (l'entree est retiree meme si la fenetre est
    /// morte ou si son HWND a ete reutilise par une autre fenetre).
    /// Contrat : une fenetre restauree finit TOUJOURS visible (cf. `ensure_visible`).
    pub fn release(&mut self, h: Hwnd, ops: &mut dyn WindowOps) {
        self.release_with(h, ops, false);
    }

    pub fn release_all(&mut self, ops: &mut dyn WindowOps) {
        let keys: Vec<i64> = self.entries.keys().copied().collect();
        for k in keys {
            self.release_with(k as Hwnd, ops, false);
        }
    }

    /// Sauvetage depuis le disque (demarrage apres crash, panic) : une entree dont
    /// l'identite n'est pas verifiable (journal d'une version anterieure) est oubliee
    /// sans toucher a la fenetre : son HWND peut designer une toute autre fenetre.
    pub fn rescue_all(&mut self, ops: &mut dyn WindowOps) {
        let keys: Vec<i64> = self.entries.keys().copied().collect();
        for k in keys {
            self.release_with(k as Hwnd, ops, true);
        }
    }

    fn release_with(&mut self, h: Hwnd, ops: &mut dyn WindowOps, strict: bool) {
        let Some(e) = self.entries.remove(&(h as i64)) else { return };
        if !ops.is_alive(h) {
            return;
        }
        let same = match &e.identity {
            Some(id) => ops.identity(h).as_ref() == Some(id),
            None => !strict,
        };
        if !same {
            return; // HWND reutilise (ou inverifiable au sauvetage) : on n'y touche pas.
        }
        if e.hidden_by_us {
            ops.set_visible(h, true);
        }
        let _ = ops.set_owner(h, e.original_owner.map(|o| o as Hwnd));
        if e.tool_window_added {
            ops.set_tool_window(h, false);
        }
        // Proprietaire (cadre) minimise : le systeme a retire WS_VISIBLE ; sans
        // proprietaire, plus rien ne la reafficherait.
        ops.ensure_visible(h);
    }
}

/// Data folder name under %LOCALAPPDATA%.
pub const APP_DIR: &str = "GDockR";
/// Data folder of the builds released as "DockEveryThing" (before the rename).
pub const LEGACY_APP_DIR: &str = "DockEveryThing";
const JOURNAL_FILE: &str = "state.json";

/// `<base>\GDockR\state.json`.
pub fn journal_path_in(base: &Path) -> PathBuf {
    base.join(APP_DIR).join(JOURNAL_FILE)
}

/// `<base>\DockEveryThing\state.json`: journal written by pre-rename builds.
pub fn legacy_journal_path_in(base: &Path) -> PathBuf {
    base.join(LEGACY_APP_DIR).join(JOURNAL_FILE)
}

/// %LOCALAPPDATA% (repli : repertoire courant).
fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// %LOCALAPPDATA%\GDockR\state.json.
pub fn journal_path() -> PathBuf {
    journal_path_in(&local_app_data())
}

/// %LOCALAPPDATA%\DockEveryThing\state.json.
pub fn legacy_journal_path() -> PathBuf {
    legacy_journal_path_in(&local_app_data())
}

/// Result of [`rescue_legacy_journal`].
#[derive(Debug, PartialEq, Eq)]
pub enum LegacyRescue {
    /// No journal at the old path: nothing to do.
    Absent,
    /// Every entry was rescued, the emptied journal saved, then the old file deleted.
    Migrated,
}

/// Startup rescue of a journal left by a pre-rename ("DockEveryThing") build that
/// crashed or was killed: the windows it hid / re-owned are restored exactly like
/// with the current journal.
///
/// The old file is deleted only AFTER the rescue and a successful save of the emptied
/// journal, so a failure at any step leaves a journal on disk that is either complete
/// or already empty (never a lost window). An unreadable or corrupt file is kept as is
/// and reported as an error (the old builds treated it as empty too).
///
/// Must only run once the single-instance check has ruled out a live old instance
/// (its journal would describe windows it is still managing).
pub fn rescue_legacy_journal(legacy: &Path, ops: &mut dyn WindowOps) -> io::Result<LegacyRescue> {
    let text = match std::fs::read_to_string(legacy) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LegacyRescue::Absent),
        Err(e) => return Err(e),
    };
    let mut j: Journal = serde_json::from_str(&text).map_err(io::Error::other)?;
    j.rescue_all(ops);
    j.save(legacy)?;
    std::fs::remove_file(legacy)?;
    if let Some(dir) = legacy.parent() {
        // Only succeeds if empty: anything else the old build left there is kept.
        let _ = std::fs::remove_dir(dir);
    }
    Ok(LegacyRescue::Migrated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{FakeOps, FakeWin};

    /// Identite par defaut des fenetres de FakeOps.
    fn fid() -> Option<WinIdentity> {
        Some(FakeWin::default().identity)
    }

    #[test]
    fn release_restores_owner_visibility_and_style() {
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let mut j = Journal::default();
        j.record(10, None, fid());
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
        j.record(10, Some(5), fid());
        j.set_hidden(10, true);
        j.set_tool_window(10, true);
        ops.log.clear();
        j.release_all(&mut ops);
        assert!(ops.log.is_empty());
        assert!(j.entries.is_empty());
    }

    #[test]
    fn release_while_owner_minimized_ends_visible() {
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let mut j = Journal::default();
        j.record(10, None, fid());
        ops.set_owner(10, Some(1)).unwrap();
        ops.minimize_owner(1);
        assert!(!ops.visible(10));
        j.release(10, &mut ops);
        assert_eq!(ops.owner(10), None);
        assert!(ops.visible(10), "une fenetre liberee doit toujours finir visible");
    }

    #[test]
    fn rescue_from_disk_of_window_hidden_by_owner_minimize() {
        let dir = std::env::temp_dir().join(format!("gdockr_safety_rescue_{}", std::process::id()));
        let path = dir.join("state.json");
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let mut j = Journal::default();
        j.record(10, None, fid());
        j.save(&path).unwrap();
        ops.set_owner(10, Some(1)).unwrap();
        ops.minimize_owner(1);
        // crash : le cadre meurt minimise ; demarrage suivant.
        let mut fresh = Journal::load(&path);
        fresh.rescue_all(&mut ops);
        assert_eq!(ops.owner(10), None);
        assert!(ops.visible(10));
        assert!(fresh.entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_all_restores_live_windows_and_original_owner() {
        let mut ops = FakeOps::new();
        ops.add_window(5);
        ops.add_window(10);
        ops.add_window(11);
        let mut j = Journal::default();
        j.record(10, None, fid());
        ops.set_owner(10, Some(1)).unwrap();
        j.set_hidden(10, true);
        ops.set_visible(10, false);
        j.record(11, Some(5), fid());
        ops.set_owner(11, Some(1)).unwrap();
        j.release_all(&mut ops);
        assert_eq!(ops.owner(10), None);
        assert_eq!(ops.owner(11), Some(5));
        assert!(ops.visible(10) && ops.visible(11));
        assert!(j.entries.is_empty());
    }

    #[test]
    fn release_skips_reused_hwnd() {
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let mut j = Journal::default();
        j.record(10, None, fid());
        ops.set_owner(10, Some(1)).unwrap();
        // La fenetre meurt, le HWND est recycle par un autre processus.
        ops.wins.get_mut(&10).unwrap().identity.pid = 200;
        ops.log.clear();
        j.release(10, &mut ops);
        assert!(ops.log.is_empty(), "fenetre etrangere touchee : {:?}", ops.log);
        assert_eq!(ops.owner(10), Some(1));
        assert!(j.entries.is_empty());
        // Meme chose au sauvetage, et sur une autre classe.
        let mut j = Journal::default();
        j.record(10, None, Some(WinIdentity { pid: 200, class: "Other".into(), created: 1 }));
        j.rescue_all(&mut ops);
        assert!(ops.log.is_empty());
        assert!(j.entries.is_empty());
    }

    #[test]
    fn entry_without_identity_skipped_at_rescue_released_in_session() {
        let mut ops = FakeOps::new();
        ops.add_window(10);
        ops.set_owner(10, Some(1)).unwrap();
        let mut j = Journal::default();
        j.record(10, None, None);
        j.rescue_all(&mut ops);
        assert_eq!(ops.owner(10), Some(1), "inverifiable : non touchee au sauvetage");
        assert!(j.entries.is_empty());
        let mut j = Journal::default();
        j.record(10, None, None);
        j.release(10, &mut ops);
        assert_eq!(ops.owner(10), None);
    }

    #[test]
    fn legacy_state_json_without_identity_loads() {
        let dir = std::env::temp_dir().join(format!("gdockr_safety_legacy_{}", std::process::id()));
        let path = dir.join("state.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"entries":{"10":{"original_owner":null,"hidden_by_us":true,"tool_window_added":false}}}"#,
        )
        .unwrap();
        let j = Journal::load(&path);
        assert_eq!(j.entries[&10].identity, None);
        assert!(j.entries[&10].hidden_by_us);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_paths_new_and_legacy() {
        let base = Path::new(r"C:\base");
        assert_eq!(journal_path_in(base), Path::new(r"C:\base\GDockR\state.json"));
        assert_eq!(legacy_journal_path_in(base), Path::new(r"C:\base\DockEveryThing\state.json"));
    }

    fn tmp_base(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gdockr_legacy_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn legacy_absent_is_noop() {
        let base = tmp_base("absent");
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let r = rescue_legacy_journal(&legacy_journal_path_in(&base), &mut ops).unwrap();
        assert_eq!(r, LegacyRescue::Absent);
        assert!(ops.log.is_empty());
        assert!(!base.exists());
    }

    #[test]
    fn legacy_journal_rescued_then_deleted() {
        let base = tmp_base("migrate");
        let legacy = legacy_journal_path_in(&base);
        let current = journal_path_in(&base);
        let mut ops = FakeOps::new();
        ops.add_window(10);
        let mut old = Journal::default();
        old.record(10, None, fid());
        old.set_hidden(10, true);
        old.save(&legacy).unwrap();
        // Old build crashed: window hidden and owned by its dead frame.
        ops.set_owner(10, Some(1)).unwrap();
        ops.set_visible(10, false);
        // The current journal is independent and must stay untouched.
        let mut cur = Journal::default();
        cur.record(20, Some(3), fid());
        cur.save(&current).unwrap();

        let r = rescue_legacy_journal(&legacy, &mut ops).unwrap();
        assert_eq!(r, LegacyRescue::Migrated);
        assert_eq!(ops.owner(10), None);
        assert!(ops.visible(10));
        assert!(!legacy.exists(), "old journal deleted after rescue");
        assert!(!legacy.parent().unwrap().exists(), "empty old folder removed");
        assert_eq!(Journal::load(&current), cur);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_folder_with_other_files_is_kept() {
        let base = tmp_base("keepdir");
        let legacy = legacy_journal_path_in(&base);
        Journal::default().save(&legacy).unwrap();
        let other = legacy.parent().unwrap().join("layouts.json");
        std::fs::write(&other, "{}").unwrap();
        let mut ops = FakeOps::new();
        assert_eq!(rescue_legacy_journal(&legacy, &mut ops).unwrap(), LegacyRescue::Migrated);
        assert!(!legacy.exists());
        assert!(other.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_legacy_journal_is_kept_and_untouched() {
        let base = tmp_base("corrupt");
        let legacy = legacy_journal_path_in(&base);
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, "garbage").unwrap();
        let mut ops = FakeOps::new();
        ops.add_window(10);
        assert!(rescue_legacy_journal(&legacy, &mut ops).is_err());
        assert!(legacy.exists(), "unreadable journal never deleted");
        assert!(ops.log.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn record_keeps_first_original_owner() {
        let mut j = Journal::default();
        j.record(10, Some(5), fid());
        j.record(10, Some(99), fid());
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
        let dir = std::env::temp_dir().join(format!("gdockr_safety_test_{}", std::process::id()));
        let path = dir.join("sub").join("state.json");
        let mut j = Journal::default();
        j.record(10, Some(5), fid());
        j.set_hidden(10, true);
        j.record(11, None, fid());
        j.save(&path).unwrap();
        assert_eq!(Journal::load(&path), j);
        std::fs::write(&path, "garbage").unwrap();
        assert!(Journal::load(&path).entries.is_empty());
        assert!(Journal::load(&dir.join("absent.json")).entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
