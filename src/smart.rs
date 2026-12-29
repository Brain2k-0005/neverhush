//! Smart Shuffle: mixes into a list fitting songs that are still missing from it.
//! Spotify's own recommendations are not accessible to apps, so they come from the list's artists and from those they
//! have made songs with.

use crate::model::{Track, fold};
use rand::seq::IndexedRandom;
use std::collections::HashSet;

/// After this many songs from the list comes a suggestion.
pub const EVERY: u32 = 3;
const TRIES: usize = 4;

#[derive(Default)]
pub struct Smart {
    /// Songs from the list since the last suggestion.
    pub since: u32,
    /// Last song counted.
    pub track: String,
    /// List that `known` belongs to.
    pub list: String,
    pub known: HashSet<String>,
    pub offered: HashSet<String>,
    pub busy: bool,
}

impl Smart {
    pub fn offered(&self, track: &Track) -> bool {
        !self.offered.is_empty() && self.offered.contains(&key(track))
    }

    /// Counts a newly started song. `true` means: time for the next suggestion.
    pub fn count(&mut self, track: &Track) -> bool {
        if track.uri.is_empty() || track.uri == self.track {
            return false;
        }
        self.track = track.uri.clone();
        self.since = if self.offered(track) { 0 } else { self.since + 1 };
        self.since >= EVERY
    }
}

/// Same song, even if it appears again as a remaster or on another album.
pub fn key(track: &Track) -> String {
    let title = [" - ", " (", " ["].iter().fold(track.title.as_str(), |t, cut| t.split(cut).next().unwrap_or(t));
    format!("{}|{}", fold(title.trim()), fold(artists(track).next().unwrap_or_default()))
}

fn artists(track: &Track) -> impl Iterator<Item = &str> {
    track.artist.split(", ").filter(|a| !a.is_empty())
}

/// Looks for a song that fits `seeds` and is not yet in `known`.
/// `search` returns an artist's songs starting at an offset, `None` on error.
pub fn suggest(
    search: impl Fn(&str, usize) -> Option<Vec<Track>>,
    seeds: &[Track],
    known: &HashSet<String>,
) -> Option<Track> {
    let mut rng = rand::rng();
    for _ in 0..TRIES {
        let names: Vec<&str> = artists(seeds.choose(&mut rng)?).collect();
        let Some(mut name) = names.choose(&mut rng).map(|n| n.to_string()) else { continue };
        let mut found = search(&name, rand::random_range(0..3) * 10)?;
        // Every second time one step further, to someone who features there.
        let others: Vec<String> =
            found.iter().filter(|t| by(t, &name)).flat_map(artists).filter(|a| *a != name).map(Into::into).collect();
        if rand::random_bool(0.5)
            && let Some(other) = others.choose(&mut rng)
        {
            name = other.clone();
            found = search(&name, 0)?;
        }
        let fresh: Vec<&Track> = found.iter().filter(|t| by(t, &name) && !known.contains(&key(t))).collect();
        if let Some(track) = fresh.choose(&mut rng) {
            return Some((*track).clone());
        }
    }
    None
}

/// The search also finds cover bands and similar names.
fn by(track: &Track, name: &str) -> bool {
    artists(track).any(|a| fold(a) == fold(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str) -> Track {
        Track { uri: format!("spotify:track:{title}"), title: title.into(), artist: artist.into(), ..Default::default() }
    }

    #[test]
    fn other_releases_count_as_the_same_song() {
        assert_eq!(key(&song("Über Nacht - Remastered 2011", "Ana, Ben")), key(&song("über nacht (Live)", "Ana")));
        assert_ne!(key(&song("Über Nacht", "Ana")), key(&song("Über Nacht", "Ben")));
    }

    #[test]
    fn suggestions_are_new_and_by_the_right_artists() {
        let known: HashSet<String> = [key(&song("Old", "Ana"))].into();
        let search = |name: &str, offset: usize| {
            Some(match (name, offset) {
                ("Ana", 0) => vec![song("Old (Live)", "Ana"), song("New", "Ana, Ben"), song("Wrong", "Ana Cover Band")],
                ("Ben", _) => vec![song("Ben's Song", "Ben")],
                _ => vec![],
            })
        };
        for _ in 0..200 {
            if let Some(t) = suggest(search, &[song("Old", "Ana")], &known) {
                assert!(["New", "Ben's Song"].contains(&t.title.as_str()), "{}", t.title);
            }
        }
        assert!((0..200).any(|_| suggest(search, &[song("Old", "Ana")], &known).is_some()));
        assert!(suggest(|_, _| None, &[song("Old", "Ana")], &known).is_none());
        assert!(suggest(search, &[], &known).is_none());
    }

    #[test]
    fn every_fourth_song_is_a_suggestion() {
        let mut smart = Smart::default();
        assert!(!smart.count(&song("1", "Ana")));
        assert!(!smart.count(&song("1", "Ana")), "the same song counts only once");
        assert!(!smart.count(&song("2", "Ana")));
        assert!(smart.count(&song("3", "Ana")));
        smart.offered.insert(key(&song("neu", "Ben")));
        assert!(!smart.count(&song("neu", "Ben")));
        assert!(!smart.count(&song("4", "Ana")));
        assert_eq!(smart.since, 1);
    }
}
