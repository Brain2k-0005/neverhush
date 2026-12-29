//! Own folders for playlists. Spotify doesn't hand its folders out to apps, so these live only here.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub name: String,
    pub open: bool,
    /// The playlists' URIs, each one is always in just one folder.
    pub lists: Vec<String>,
}

const PREFIX: &str = "folder:";

/// A folder's address in the sidebar.
pub fn uri(index: usize) -> String {
    format!("{PREFIX}{index}")
}

pub fn index(uri: &str) -> Option<usize> {
    uri.strip_prefix(PREFIX)?.parse().ok()
}

/// Puts a playlist into a folder, `None` takes it out of all of them.
pub fn put(folders: &mut [Folder], list: &str, into: Option<usize>) {
    for f in folders.iter_mut() {
        f.lists.retain(|l| l != list);
    }
    if let Some(f) = into.and_then(|i| folders.get_mut(i)) {
        f.lists.push(list.into());
    }
}

/// A sidebar row.
#[derive(Debug, PartialEq)]
pub enum Line {
    /// Folder and how many of its playlists still exist.
    Folder(usize, usize),
    /// Position in the library and whether it is in a folder.
    List(usize, bool),
}

/// First the folders with their contents, if open, then everything else in Spotify's order.
pub fn lines(folders: &[Folder], library: &[&str]) -> Vec<Line> {
    let mut lines = Vec::new();
    for (i, f) in folders.iter().enumerate() {
        let inside: Vec<usize> = (0..library.len()).filter(|&n| f.lists.iter().any(|l| l == library[n])).collect();
        lines.push(Line::Folder(i, inside.len()));
        if f.open {
            lines.extend(inside.into_iter().map(|n| Line::List(n, true)));
        }
    }
    let loose = |n: &usize| !folders.iter().any(|f| f.lists.iter().any(|l| l == library[*n]));
    lines.extend((0..library.len()).filter(loose).map(|n| Line::List(n, false)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(open: bool, lists: &[&str]) -> Folder {
        Folder { name: "Folder".into(), open, lists: lists.iter().map(|l| l.to_string()).collect() }
    }

    #[test]
    fn open_folders_show_their_playlists() {
        // "weg" no longer exists on Spotify.
        let folders = [folder(true, &["c", "weg"]), folder(false, &["a"])];
        let lines = lines(&folders, &["a", "b", "c"]);
        assert_eq!(lines, [Line::Folder(0, 1), Line::List(2, true), Line::Folder(1, 1), Line::List(1, false)]);
    }

    #[test]
    fn a_playlist_is_in_one_folder_only() {
        let mut folders = [folder(false, &["a"]), folder(false, &[])];
        put(&mut folders, "a", Some(1));
        assert!(folders[0].lists.is_empty() && folders[1].lists == ["a"]);
        put(&mut folders, "a", None);
        assert!(folders[1].lists.is_empty());
    }

    #[test]
    fn folder_addresses_round_trip() {
        assert_eq!(index(&uri(7)), Some(7));
        assert_eq!(index("spotify:playlist:7"), None);
    }
}
