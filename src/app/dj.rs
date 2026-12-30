//! The small window for the DJ. Spotify doesn't let other apps pass a message on to its DJ, so what you write there goes
//! through the normal search, and the best match starts playing.

use super::*;

/// Words with which a wish begins, they would only confuse the search.
const POLITE: &[&str] = &[
    "please", "play", "me", "some", "something", "bitte", "spiel", "spiele", "mach", "mir", "mal", "etwas", "was", "pon", "ponme", "algo",
    "de", "mets", "joue", "moi", "du", "des",
];

fn wanted(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let first = words.iter().position(|w| !POLITE.contains(&fold(w).trim_matches(|c: char| !c.is_alphanumeric())));
    // "De La Soul" is a name and not a request: without a verb in front, everything stays.
    let asks = words.first().is_some_and(|w| POLITE[..].contains(&fold(w).as_str()) && !matches!(fold(w).as_str(), "de" | "du" | "des" | "me" | "some" | "something" | "was"));
    words[if asks { first.unwrap_or(0) } else { 0 }..].join(" ")
}

/// Whoever writes exactly the name of an artist or a song means that one. For everything else, like a mood or a decade,
/// a playlist fits best.
fn best(query: &str, found: &Found) -> Option<Collection> {
    let query = fold(query);
    let same = |c: &&Collection| fold(&c.title) == query;
    let song = |t: &Track| hints::from_song(t);
    let named = found.tracks.iter().find(|t| {
        let title = fold(&t.title);
        title == query || (query.starts_with(&title) && query.contains(&fold(&t.artist)) && !t.artist.is_empty())
    });
    let playlists = found.playlists.iter().filter(|c| c.uri != DJ);
    let by_name = found.artists.iter().find(same).cloned().or_else(|| named.map(song));
    by_name.or_else(|| found.albums.iter().find(same).cloned()).or_else(|| playlists.into_iter().next().cloned()).or_else(|| found.tracks.first().map(song))
}

impl App {
    pub(super) fn wish(&mut self, text: &str) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if !self.api.has_login() {
            return self.toast(tr("Connect your library first, you can do that on the home page."));
        }
        let v = self.view();
        v.set_wish_said((&text).into());
        v.set_wish_answer(tr("One moment").into());
        let api = self.api.clone();
        thread::spawn(move || {
            let query = wanted(&text);
            let result = api.search(&query);
            post(move |a| {
                // Only the latest wish counts.
                if !a.is_current(&api) || a.view().get_wish_said() != text.as_str() {
                    return;
                }
                let answer = match result {
                    Ok(found) => match best(&query, &found) {
                        Some(c) => a.grant(&c, &found),
                        None => tr("I couldn't find anything for that. Try other words.").into(),
                    },
                    Err(e) => {
                        a.failed(e);
                        tr("That didn't work just now.").into()
                    }
                };
                a.view().set_wish_answer(answer.into());
            });
        });
    }

    fn grant(&mut self, c: &Collection, found: &Found) -> String {
        if is_playable(&c.uri) {
            // Afterwards the other matches follow.
            let (mut first, rest): (Vec<_>, Vec<_>) = found.tracks.iter().cloned().partition(|t| t.uri == c.uri);
            first.extend(rest);
            self.play_tracks("spotify:wish:me".into(), first);
            return fill("Here comes “{}” by {}", &[&c.title, &c.subtitle]);
        }
        self.play(&c.uri);
        fill("Here comes “{}”", &[&c.title])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wishes_lose_their_polite_words() {
        assert_eq!(wanted("Spiel mir mal was Ruhiges"), "Ruhiges");
        assert_eq!(wanted("play some 90s rock"), "90s rock");
        assert_eq!(wanted("De La Soul"), "De La Soul");
        assert_eq!(wanted("Something Just Like This"), "Something Just Like This");
        assert_eq!(wanted("play"), "play");
    }

    #[test]
    fn names_beat_playlists() {
        let item = |kind: &str, title: &str| Collection { uri: format!("spotify:{kind}:1"), title: title.into(), ..Default::default() };
        let found = Found {
            tracks: vec![Track { uri: "spotify:track:1".into(), title: "One More Time".into(), artist: "Daft Punk".into(), ..Default::default() }],
            artists: vec![item("artist", "Daft Punk")],
            playlists: vec![Collection { uri: DJ.into(), ..Default::default() }, item("playlist", "Chill Mix")],
            ..Default::default()
        };
        let uri = |q: &str| best(q, &found).unwrap().uri;
        assert_eq!(uri("daft punk"), "spotify:artist:1");
        assert_eq!(uri("one more time"), "spotify:track:1");
        assert_eq!(uri("One More Time Daft Punk"), "spotify:track:1");
        assert_eq!(uri("chill"), "spotify:playlist:1");
        assert!(best("x", &Found::default()).is_none());
    }
}
