//! Suggestions while typing into the search box. What the library already knows appears with every letter and costs no
//! request, Spotify's own results join them after a short pause.

use crate::lang::tr;
use crate::model::{Collection, Track, fold, split_uri};
use crate::spotify::Found;

const MOST: usize = 8;
/// So many come from the library at most, the rest is left for Spotify.
const OWN: usize = 3;

pub fn from_song(t: &Track) -> Collection {
    Collection {
        uri: t.uri.clone(),
        title: t.title.clone(),
        subtitle: t.artist.clone(),
        covers: t.covers.clone(),
        by: t.by.first().cloned(),
        ..Default::default()
    }
}

/// How well a title fits: the beginning beats the start of a word, that beats the middle.
fn rank(title: &str, query: &str) -> Option<u8> {
    let title = fold(title);
    match title.find(query)? {
        0 => Some(0),
        _ if title.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(query)) => Some(1),
        _ if title.contains(&format!(" {query}")) => Some(1),
        _ => (query.chars().count() > 2).then_some(2),
    }
}

/// `fresh`: do Spotify's results belong to exactly this text? Otherwise only those stay that still fit.
pub fn list<'a>(query: &str, own: impl Iterator<Item = &'a Collection>, found: &Found, fresh: bool) -> Vec<Collection> {
    let query = fold(query.trim());
    if query.is_empty() {
        return Vec::new();
    }
    let mut all: Vec<Collection> = Vec::new();
    let mut add = |c: Collection, most: usize| {
        if all.len() < most && !all.iter().any(|o| o.uri == c.uri) {
            all.push(c);
        }
    };
    let mut mine: Vec<_> = own.filter_map(|c| Some((rank(&c.title, &query)?, c))).collect();
    mine.sort_by_key(|m| m.0);
    mine.into_iter().for_each(|m| add(m.1.clone(), OWN));

    let fits = |c: &Collection| fresh || fold(&c.title).contains(&query) || fold(&c.subtitle).contains(&query);
    let songs: Vec<_> = found.tracks.iter().map(from_song).filter(|c| fits(c)).collect();
    let artists: Vec<_> = found.artists.iter().filter(|c| fits(c)).collect();
    // Whoever types a name usually means the person.
    let person = artists.iter().find(|a| rank(&a.title, &query) == Some(0)).copied();
    person.into_iter().for_each(|a| add(a.clone(), MOST));
    songs.iter().take(3).for_each(|s| add(s.clone(), MOST));
    artists.iter().take(1).for_each(|a| add((*a).clone(), MOST));
    for group in [&found.albums, &found.playlists, &found.shows, &found.books] {
        group.iter().find(|c| fits(c)).into_iter().for_each(|c| add(c.clone(), MOST));
    }
    songs.into_iter().skip(3).for_each(|s| add(s, MOST));
    all
}

/// "Song · Artist": in a mixed list, the kind has to be there too.
pub fn about(c: &Collection) -> String {
    let kind = match split_uri(&c.uri) {
        Some(("track", _)) => tr("Song"),
        Some(("episode", _)) => tr("Episode"),
        Some(("artist", _)) => tr("Artist"),
        Some(("album", _)) => tr("Album"),
        Some(("show", _)) => tr("Podcast"),
        Some(("audiobook", _)) => tr("Audiobook"),
        Some(("playlist", _)) => tr("Playlist"),
        _ => return c.subtitle.clone(),
    };
    if c.subtitle.is_empty() || c.subtitle == kind { kind.into() } else { format!("{kind} · {}", c.subtitle) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, title: &str) -> Collection {
        Collection { uri: format!("spotify:{kind}:{}", title.replace(' ', "")), title: title.into(), ..Default::default() }
    }

    fn song(title: &str) -> Track {
        Track { uri: format!("spotify:track:{title}"), title: title.into(), ..Default::default() }
    }

    fn titles(all: &[Collection]) -> Vec<&str> {
        all.iter().map(|c| c.title.as_str()).collect()
    }

    #[test]
    fn the_library_answers_right_away() {
        let own = ["Unforgiven", "Late Drive", "Drive", "Överdrive"].map(|t| item("playlist", t));
        let all = list("dri", own.iter(), &Found::default(), true);
        assert_eq!(titles(&all), ["Drive", "Late Drive", "Överdrive"]);
        assert_eq!(titles(&list("över", own.iter(), &Found::default(), true)), ["Överdrive"]);
        assert!(list("  ", own.iter(), &Found::default(), true).is_empty());
    }

    #[test]
    fn spotify_adds_a_bit_of_everything() {
        let found = Found {
            tracks: ["Drake One", "Two", "Three", "Four", "Five", "Six", "Seven"].map(song).to_vec(),
            artists: vec![item("artist", "Nick Drake"), item("artist", "Drake")],
            albums: vec![item("album", "Views")],
            playlists: vec![item("playlist", "This Is Drake")],
            ..Default::default()
        };
        let own = [item("playlist", "This Is Drake")];
        let all = list("drake", own.iter(), &found, true);
        assert_eq!(titles(&all), ["This Is Drake", "Drake", "Drake One", "Two", "Three", "Nick Drake", "Views", "Four"]);
        // While the next answer is still on its way, only what still fits stays.
        assert_eq!(titles(&list("drake o", [].iter(), &found, false)), ["Drake One"]);
    }

    #[test]
    fn the_kind_is_only_named_once() {
        let artist = Collection { subtitle: tr("Artist").into(), ..item("artist", "A") };
        assert_eq!(about(&artist), tr("Artist"));
        assert!(about(&Collection { subtitle: "Mia".into(), ..item("track", "A") }).ends_with(" · Mia"));
    }
}
