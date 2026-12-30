//! Keeps song lists, the library and the start page on disk. They appear right away that way, and Spotify is only
//! asked again once something has changed: private apps have a fixed quota of requests.

use crate::model::Track;
use crate::spotify::PAGE;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Lists that nobody has needed for this long are deleted.
const STALE: Duration = Duration::from_secs(90 * 86_400);

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Songs {
    /// The playlist's snapshot when reading began. Empty if unknown, then the list has to be compared.
    pub snapshot: String,
    pub total: usize,
    /// From the start, but not necessarily all of them.
    pub tracks: Vec<Track>,
}

pub struct Kept(PathBuf);

impl Kept {
    pub fn new(dir: &Path) -> Self {
        let kept = Self(dir.join("lists"));
        for file in std::fs::read_dir(&kept.0).into_iter().flatten().flatten() {
            let changed = file.metadata().and_then(|m| m.modified()).ok();
            if changed.and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE) {
                let _ = std::fs::remove_file(file.path());
            }
        }
        kept
    }

    /// Addresses become file names, so only letters and digits are allowed in them.
    fn file(&self, name: &str) -> Option<PathBuf> {
        let name = name.strip_prefix("spotify:").unwrap_or(name).replace(':', "-");
        let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        plain.then(|| self.0.join(name + ".json"))
    }

    pub fn load<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&std::fs::read(self.file(name)?).ok()?).ok()
    }

    pub fn save(&self, name: &str, what: &impl Serialize) {
        if let (Some(file), Ok(json)) = (self.file(name), serde_json::to_vec(what)) {
            let _ = std::fs::create_dir_all(&self.0);
            let _ = crate::config::write_atomic(&file, &json);
        }
    }

    pub fn forget(&self, name: &str) {
        if let Some(file) = self.file(name) {
            let _ = std::fs::remove_file(file);
        }
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }

    /// Carries out a change of our own in the kept list too, so that it doesn't have to be read again.
    /// Only if it was up to date before, otherwise it is forgotten.
    pub fn change(&self, list: &str, before: &str, after: &str, edit: impl FnOnce(&mut Songs) -> bool) {
        let Some(mut songs) = self.load::<Songs>(list) else { return };
        if !before.is_empty() && !after.is_empty() && songs.snapshot == before && edit(&mut songs) {
            songs.snapshot = after.into();
            self.save(list, &songs);
        } else {
            self.forget(list);
        }
    }
}

impl Songs {
    pub fn complete(&self) -> bool {
        self.tracks.len() >= self.total
    }

    /// New songs go to the end. `false` if the list no longer fits then.
    pub fn add(&mut self, song: Option<Track>) -> bool {
        if self.complete() {
            let Some(song) = song else { return false };
            self.tracks.push(song);
        }
        self.total += 1;
        true
    }

    pub fn remove(&mut self, uri: &str) -> bool {
        let before = self.tracks.len();
        let complete = self.complete();
        self.tracks.retain(|t| t.uri != uri);
        self.total -= before - self.tracks.len();
        // Further back there could be more of the same song.
        complete
    }
}

/// New Liked Songs are always at the front. If the first page shows that only some were added there, the rest of the
/// known list still applies. `None` means that it has to be read again.
pub fn renewed(old: &[Track], old_total: usize, first: &[Track], total: usize) -> Option<Vec<Track>> {
    let same = |a: &[Track], b: &[Track]| a.iter().zip(b).all(|(a, b)| a.uri == b.uri);
    if old.is_empty() || first.is_empty() {
        return (old.is_empty() && first.is_empty() && total == 0).then(Vec::new);
    }
    let new = first.iter().position(|t| t.uri == old[0].uri)?;
    // At least a few known songs have to follow, otherwise it could be a coincidence.
    let shared = first.len() - new;
    let enough = shared >= old.len().min(PAGE / 2);
    (enough && total == old_total + new && same(&first[new..], old)).then(|| [&first[..new], old].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Collection;

    fn songs(names: std::ops::Range<usize>) -> Vec<Track> {
        names.map(|i| Track { uri: format!("spotify:track:{i}"), title: "ü".into(), ..Default::default() }).collect()
    }

    fn kept(name: &str) -> Kept {
        Kept::new(&std::env::temp_dir().join(format!("neverhush-kept-{name}-{}", std::process::id())))
    }

    #[test]
    fn lists_survive_a_restart_until_cleared() {
        let k = kept("restart");
        let list = Songs { snapshot: "1".into(), total: 3, tracks: songs(0..3) };
        k.save("spotify:playlist:a", &list);
        assert_eq!(k.load::<Songs>("spotify:playlist:a"), Some(list));
        k.save("library", &vec![Collection { title: "x".into(), ..Default::default() }]);
        assert_eq!(k.load::<Vec<Collection>>("library").unwrap()[0].title, "x");
        k.clear();
        assert_eq!(k.load::<Songs>("spotify:playlist:a"), None);
    }

    #[test]
    fn addresses_cannot_leave_the_folder() {
        let k = kept("names");
        for bad in ["", "spotify:", "../x", "spotify:playlist:..\\x", "a/b", "c.d"] {
            assert_eq!(k.file(bad), None, "{bad}");
        }
        assert!(k.file("spotify:playlist:7aB").unwrap().ends_with("playlist-7aB.json"));
    }

    #[test]
    fn own_changes_are_carried_over_only_onto_the_right_state() {
        let k = kept("change");
        let list = |s: &str| Songs { snapshot: s.into(), total: 2, tracks: songs(0..2) };
        let add = |s: &mut Songs| {
            s.total += 1;
            s.tracks.extend(songs(9..10));
            true
        };
        k.save("a", &list("1"));
        k.change("a", "1", "2", add);
        let now = k.load::<Songs>("a").unwrap();
        assert_eq!((now.snapshot.as_str(), now.total, now.complete()), ("2", 3, true));
        k.change("a", "1", "3", add);
        assert_eq!(k.load::<Songs>("a"), None, "changed elsewhere in the meantime");
        k.save("a", &list("1"));
        k.change("a", "1", "", add);
        assert_eq!(k.load::<Songs>("a"), None, "Spotify didn't name the new state");
        k.clear();
    }

    #[test]
    fn new_likes_are_put_in_front() {
        let old = songs(10..200);
        let first = |from: usize| songs(from..from + PAGE);
        assert_eq!(renewed(&old, 190, &first(10), 190), Some(old.clone()));
        assert_eq!(renewed(&old, 190, &first(8), 192), Some(songs(8..200)));
        assert_eq!(renewed(&old, 190, &first(10), 189), None, "one removed further back");
        assert_eq!(renewed(&old, 190, &first(11), 189), None, "the newest one removed");
        assert_eq!(renewed(&old, 190, &first(8), 191), None, "one added, one removed");
        assert_eq!(renewed(&songs(5..7), 2, &songs(4..7), 3), Some(songs(4..7)), "short lists");
        assert_eq!(renewed(&[], 0, &[], 0), Some(Vec::new()));
        assert_eq!(renewed(&[], 0, &songs(0..1), 1), None);
    }
}
