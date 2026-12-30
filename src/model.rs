//! Lean data types that travel between Soloist, Web API and UI.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Covers {
    /// About 300 px, for lists and tiles.
    pub mid: String,
    /// About 640 px, for the large view.
    pub large: String,
}

/// Artist or Spotify user whose profile can be opened.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub uri: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub uri: String,
    pub title: String,
    pub artist: String,
    /// The artists individually. Empty for podcast episodes.
    pub by: Vec<Person>,
    pub album: String,
    pub album_uri: String,
    pub duration_ms: u64,
    pub covers: Covers,
    pub explicit: bool,
}

/// Playlist, album, artist or podcast.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub covers: Covers,
    /// Who the playlist or album is by.
    pub by: Option<Person>,
    /// Own or collaborative playlist in which songs can be changed.
    pub editable: bool,
    /// A playlist's snapshot, changes with its contents.
    pub snapshot: String,
    /// How many songs a playlist has, if Spotify says so.
    pub songs: usize,
}

/// A device on which Spotify is currently open.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub active: bool,
}

pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// `spotify:album:abc` → (`album`, `abc`)
pub fn split_uri(uri: &str) -> Option<(&str, &str)> {
    let mut parts = uri.strip_prefix("spotify:")?.split(':');
    Some((parts.next()?, parts.next()?))
}

/// What an open list is sorted by, in the order of the buttons.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Original,
    Title,
    Artist,
    Album,
    Length,
}

impl Sort {
    pub fn from_index(i: i32) -> Self {
        [Self::Original, Self::Title, Self::Artist, Self::Album, Self::Length]
            .get(i as usize)
            .copied()
            .unwrap_or_default()
    }
}

/// Lowercase without accents, so that "uber" also finds "Über".
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ä' | 'à' | 'á' | 'â' | 'ã' | 'å' => 'a',
            'ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ø' => 'o',
            'ü' | 'ù' | 'ú' | 'û' => 'u',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// Every word must appear somewhere in title, artist or album.
pub fn matches(t: &Track, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let text = fold(&format!("{} {} {}", t.title, t.artist, t.album));
    words.iter().all(|w| text.contains(w))
}

pub fn words(filter: &str) -> Vec<String> {
    fold(filter).split_whitespace().map(String::from).collect()
}

/// Moves an entry to the gap before `before`, counted with it still in its old place.
/// Returns its new position, or `None` if nothing changes.
pub fn pull<T>(list: &mut Vec<T>, from: usize, before: usize) -> Option<usize> {
    if from >= list.len() || before > list.len() || before == from || before == from + 1 {
        return None;
    }
    let to = if before > from { before - 1 } else { before };
    let item = list.remove(from);
    list.insert(to, item);
    Some(to)
}

/// Which songs are shown, and in which order.
pub fn arrange(tracks: &[Track], filter: &str, sort: Sort, reverse: bool) -> Vec<usize> {
    let words = words(filter);
    let mut order: Vec<usize> = (0..tracks.len()).filter(|&i| matches(&tracks[i], &words)).collect();
    match sort {
        Sort::Original => {}
        Sort::Title => order.sort_by_cached_key(|&i| fold(&tracks[i].title)),
        Sort::Artist => order.sort_by_cached_key(|&i| (fold(&tracks[i].artist), fold(&tracks[i].title))),
        Sort::Album => order.sort_by_cached_key(|&i| fold(&tracks[i].album)),
        Sort::Length => order.sort_by_key(|&i| tracks[i].duration_ms),
    }
    if reverse {
        order.reverse();
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_tracks() -> Vec<Track> {
        [("Über den Wolken", "Reinhard Mey", 200), ("Alles neu", "Peter Fox", 260), ("Wolke 4", "Dante", 100)]
            .map(|(title, artist, ms)| Track {
                title: title.into(),
                artist: artist.into(),
                duration_ms: ms,
                ..Default::default()
            })
            .to_vec()
    }

    #[test]
    fn filter_needs_every_word_and_ignores_accents() {
        let t = some_tracks();
        assert_eq!(arrange(&t, "wolke", Sort::Original, false), [0, 2]);
        assert_eq!(arrange(&t, " MEY uber ", Sort::Original, false), [0]);
        assert!(arrange(&t, "wolke fox", Sort::Original, false).is_empty());
    }

    #[test]
    fn lists_can_be_sorted_both_ways() {
        let t = some_tracks();
        assert_eq!(arrange(&t, "", Sort::Title, false), [1, 0, 2]);
        assert_eq!(arrange(&t, "", Sort::Length, false), [2, 0, 1]);
        assert_eq!(arrange(&t, "", Sort::Length, true), [1, 0, 2]);
        assert_eq!(arrange(&t, "", Sort::Original, true), [2, 1, 0]);
    }

    #[test]
    fn songs_are_pulled_into_a_gap() {
        let pulled = |from, before| {
            let mut l = vec!['a', 'b', 'c', 'd'];
            (pull(&mut l, from, before), l.into_iter().collect::<String>())
        };
        assert_eq!(pulled(0, 4), (Some(3), "bcda".into()));
        assert_eq!(pulled(3, 0), (Some(0), "dabc".into()));
        assert_eq!(pulled(1, 3), (Some(2), "acbd".into()));
        assert_eq!((pulled(1, 1).0, pulled(1, 2).0, pulled(9, 0).0, pulled(0, 9).0), (None, None, None, None));
    }

    #[test]
    fn clock_formats_like_a_player() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(189_011), "3:09");
        assert_eq!(clock(3_725_000), "1:02:05");
    }

    #[test]
    fn uris_are_split() {
        assert_eq!(split_uri("spotify:album:abc"), Some(("album", "abc")));
        assert_eq!(split_uri("https://open.spotify.com"), None);
    }
}
