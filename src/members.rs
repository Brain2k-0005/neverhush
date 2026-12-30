//! Remembers which songs are in your own playlists. Spotify can't be asked that directly, so Neverhush reads every
//! playlist once and after that only when it has changed.

use crate::model::{Collection, Track};
use crate::spotify::PAGE;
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

/// How far reading the playlists has come, counted in pages, because long playlists take longer.
#[derive(Debug, PartialEq)]
pub struct Progress {
    pub percent: i32,
    /// Playlists that are done, and all of them.
    pub lists: (usize, usize),
    pub pages_left: usize,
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

    /// `read` is the number of pages already read from the playlist that is currently in progress.
    pub fn progress(&self, lists: &[Collection], read: usize) -> Progress {
        let pages = |c: &Collection| c.songs.div_ceil(PAGE).max(1);
        let (mut all, mut left, mut lists_all, mut lists_done) = (0, 0, 0, 0);
        for c in lists.iter().filter(|c| c.editable) {
            all += pages(c);
            lists_all += 1;
            if self.0.get(&c.uri).is_some_and(|e| e.snapshot == c.snapshot) { lists_done += 1 } else { left += pages(c) }
        }
        // As long as a playlist is missing, there is at least one page to go.
        let left = if left == 0 { 0 } else { left.saturating_sub(read).max(1) };
        let percent = if left == 0 { 100 } else { ((all - left) * 100 / all) as i32 };
        Progress { percent, lists: (lists_done, lists_all), pages_left: left }
    }

    pub fn learn(&mut self, list: String, snapshot: String, songs: &[Track]) {
        let songs = songs.iter().filter(|t| !t.uri.is_empty()).map(|t| short(&t.uri)).collect();
        self.0.insert(list, Entry { snapshot, songs });
    }

    /// After a change of our own that is already recorded. Without a snapshot the playlist gets read again.
    pub fn renew(&mut self, list: &str, before: &str, after: &str) {
        if let Some(e) = self.0.get_mut(list)
            && e.snapshot == before
        {
            e.snapshot = after.into();
        }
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

    fn song(uri: &str) -> Track {
        Track { uri: uri.into(), ..Default::default() }
    }

    #[test]
    fn own_changes_need_no_second_reading() {
        let mut m = Members::default();
        m.learn("a".into(), "1".into(), &[]);
        m.set("a", "x", true);
        m.renew("a", "0", "2");
        assert_eq!(m.outdated(&[list("a", "2", true)]).len(), 1, "changed elsewhere before that");
        m.renew("a", "1", "2");
        assert!(m.outdated(&[list("a", "2", true)]).is_empty());
    }

    #[test]
    fn only_changed_own_playlists_are_read_again() {
        let mut m = Members::default();
        let lists = [list("a", "1", true), list("b", "1", true), list("other", "1", false)];
        assert_eq!(m.outdated(&lists).len(), 2);
        m.learn("a".into(), "1".into(), &[song("x")]);
        m.learn("b".into(), "1".into(), &[]);
        assert!(m.outdated(&lists).is_empty());
        assert_eq!(m.outdated(&[list("a", "2", true)]), [("a".to_string(), "2".to_string())]);
        assert_eq!(m.has("b", "x"), None, "deleted playlists are forgotten");
    }

    #[test]
    fn progress_counts_pages_and_reaches_the_end() {
        let sized = |uri: &str, songs: usize| Collection { songs, ..list(uri, "1", true) };
        let lists = [sized("a", 0), sized("b", 151), list("other", "1", false)];
        let mut m = Members::default();
        assert_eq!(m.progress(&lists, 0), Progress { percent: 0, lists: (0, 2), pages_left: 5 });
        m.learn("a".into(), "1".into(), &[]);
        assert_eq!(m.progress(&lists, 0), Progress { percent: 20, lists: (1, 2), pages_left: 4 });
        assert_eq!(m.progress(&lists, 2).percent, 60);
        assert_eq!(m.progress(&lists, 9).pages_left, 1, "longer than Spotify said, but not done yet");
        m.learn("b".into(), "1".into(), &[]);
        assert_eq!(m.progress(&lists, 0), Progress { percent: 100, lists: (2, 2), pages_left: 0 });
        assert_eq!(m.progress(&[], 0).percent, 100, "someone without playlists doesn't have to wait");
    }

    #[test]
    fn knows_where_a_song_is() {
        let mut m = Members::default();
        assert_eq!(m.has("a", "x"), None);
        m.learn("a".into(), "1".into(), &[song("x")]);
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
        m.learn("a".into(), "1".into(), &[song("x")]);
        m.save(&dir);
        assert_eq!(Members::load(&dir).has("a", "x"), Some(true));
        m.clear(&dir);
        assert_eq!(Members::load(&dir).has("a", "x"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
