//! Remembers which songs are in your own playlists. Spotify can't be asked that directly, so Neverhush reads every
//! playlist once and after that only when it has changed.

use crate::model::Collection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const FILE: &str = "songs-in-playlists.json";

#[derive(Default, Serialize, Deserialize)]
struct Entry {
    /// The playlist's snapshot, Spotify assigns a new one after every change.
    snapshot: String,
    /// Short hashes instead of whole URIs, which saves memory with thousands of songs.
    songs: HashSet<u64>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Members(HashMap<String, Entry>);

fn short(uri: &str) -> u64 {
    u64::from_be_bytes(Sha256::digest(uri)[..8].try_into().unwrap())
}

impl Members {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        if let Ok(json) = serde_json::to_vec(self) {
            let _ = crate::config::write_atomic(&dir.join(FILE), &json);
        }
    }

    pub fn clear(&mut self, dir: &Path) {
        self.0.clear();
        let _ = std::fs::remove_file(dir.join(FILE));
    }

    /// Forgets deleted playlists and names those that need to be read again.
    pub fn outdated(&mut self, lists: &[Collection]) -> Vec<(String, String)> {
        let own: Vec<&Collection> = lists.iter().filter(|c| c.editable).collect();
        self.0.retain(|uri, _| own.iter().any(|c| c.uri == *uri));
        let old = |c: &&&Collection| self.0.get(&c.uri).is_none_or(|e| e.snapshot != c.snapshot);
        own.iter().filter(old).map(|c| (c.uri.clone(), c.snapshot.clone())).collect()
    }

    pub fn learn(&mut self, list: String, snapshot: String, songs: &[String]) {
        self.0.insert(list, Entry { snapshot, songs: songs.iter().map(|s| short(s)).collect() });
    }

    /// Record your own change right away. The old snapshot stays, so the playlist gets read again soon.
    pub fn set(&mut self, list: &str, song: &str, on: bool) {
        if let Some(e) = self.0.get_mut(list) {
            if on { e.songs.insert(short(song)) } else { e.songs.remove(&short(song)) };
        }
    }

    /// `None` as long as the playlist has not been read yet.
    pub fn has(&self, list: &str, song: &str) -> Option<bool> {
        self.0.get(list).map(|e| e.songs.contains(&short(song)))
    }

    pub fn anywhere(&self, song: &str) -> bool {
        let song = short(song);
        self.0.values().any(|e| e.songs.contains(&song))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(uri: &str, snapshot: &str, editable: bool) -> Collection {
        Collection { uri: uri.into(), snapshot: snapshot.into(), editable, ..Default::default() }
    }

    #[test]
    fn only_changed_own_playlists_are_read_again() {
        let mut m = Members::default();
        let lists = [list("a", "1", true), list("b", "1", true), list("other", "1", false)];
        assert_eq!(m.outdated(&lists).len(), 2);
        m.learn("a".into(), "1".into(), &["x".into()]);
        m.learn("b".into(), "1".into(), &[]);
        assert!(m.outdated(&lists).is_empty());
        assert_eq!(m.outdated(&[list("a", "2", true)]), [("a".to_string(), "2".to_string())]);
        assert_eq!(m.has("b", "x"), None, "deleted playlists are forgotten");
    }

    #[test]
    fn knows_where_a_song_is() {
        let mut m = Members::default();
        assert_eq!(m.has("a", "x"), None);
        m.learn("a".into(), "1".into(), &["x".into()]);
        assert_eq!((m.has("a", "x"), m.has("a", "y")), (Some(true), Some(false)));
        m.set("a", "y", true);
        m.set("a", "x", false);
        assert!(m.anywhere("y") && !m.anywhere("x"));
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("neverhush-members-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = Members::default();
        m.learn("a".into(), "1".into(), &["x".into()]);
        m.save(&dir);
        assert_eq!(Members::load(&dir).has("a", "x"), Some(true));
        m.clear(&dir);
        assert_eq!(Members::load(&dir).has("a", "x"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
