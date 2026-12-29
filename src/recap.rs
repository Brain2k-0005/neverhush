//! Recap: what was played how often. Every song heard becomes a line in a file on this PC, which is only read when
//! someone opens the recap.

use crate::model::{Covers, Person, Track};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FILE: &str = "listened.jsonl";
/// Anything played for less time doesn't count.
const ENOUGH: u64 = 30_000;
pub const DAY: u64 = 86_400;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heard {
    /// Seconds since 1970
    at: u64,
    ms: u64,
    plays: u64,
    uri: String,
    title: String,
    artist: String,
    artist_uri: String,
    album: String,
    album_uri: String,
    cover: String,
    length: u64,
    explicit: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Measures how long the current song was actually heard.
#[derive(Default)]
pub struct Meter {
    track: Track,
    ms: u64,
    since: Option<Instant>,
}

impl Meter {
    /// Call on every change, with the song playing from now on. Returns the previous one if it counts.
    pub fn playing(&mut self, now: Instant, track: Option<&Track>) -> Option<Heard> {
        if let Some(since) = self.since.take() {
            // If the PC was asleep in between, at most the whole song counts, once.
            let passed = (now - since).as_millis() as u64;
            self.ms += if self.track.duration_ms > 0 { passed.min(self.track.duration_ms) } else { passed };
        }
        let Some(track) = track else { return None };
        self.since = Some(now);
        if track.uri == self.track.uri {
            return None;
        }
        let done = self.take();
        self.track = track.clone();
        done
    }

    /// Finishes off the current song, for example on exit.
    pub fn finish(&mut self, at: Instant) -> Option<Heard> {
        self.playing(at, None);
        self.take()
    }

    fn take(&mut self) -> Option<Heard> {
        let (t, ms) = (std::mem::take(&mut self.track), std::mem::take(&mut self.ms));
        // Podcasts stay out, the recap is about music.
        if ms < ENOUGH || !t.uri.starts_with("spotify:track:") {
            return None;
        }
        Some(Heard {
            at: now(),
            ms,
            // When a song is on repeat, no new one is reported in between.
            plays: 1 + (ms - ENOUGH) / t.duration_ms.max(ENOUGH),
            artist_uri: t.by.first().map(|p| p.uri.clone()).unwrap_or_default(),
            artist: t.by.first().map_or(t.artist, |p| p.name.clone()),
            uri: t.uri,
            title: t.title,
            album: t.album,
            album_uri: t.album_uri,
            cover: t.covers.mid,
            length: t.duration_ms,
            explicit: t.explicit,
        })
    }
}

pub fn write(dir: &Path, heard: &Heard) {
    let Ok(mut line) = serde_json::to_vec(heard) else { return };
    line.push(b'\n');
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(FILE)) {
        let _ = file.write_all(&line);
    }
}

pub fn clear(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FILE));
}

#[derive(Debug, Default, PartialEq)]
pub struct Recap {
    pub ms: u64,
    pub songs: usize,
    pub artists: usize,
    /// The most-played songs, each with how often.
    pub top: Vec<(Track, u64)>,
    /// The most-played artists, each with how long.
    pub people: Vec<(Person, u64)>,
}

/// Totals up the last `days` days, 0 means everything.
pub fn read(dir: &Path, days: u64) -> Recap {
    let text = std::fs::read_to_string(dir.join(FILE)).unwrap_or_default();
    // A line half-written during a power cut must not take the rest down with it.
    let all = text.lines().filter_map(|l| serde_json::from_str::<Heard>(l).ok());
    let from = if days == 0 { 0 } else { now().saturating_sub(days * DAY) };
    sum(all.filter(|h| h.at >= from))
}

fn sum(all: impl Iterator<Item = Heard>) -> Recap {
    let mut songs: HashMap<String, (Heard, u64, u64)> = HashMap::new();
    let mut people: HashMap<String, (Person, u64)> = HashMap::new();
    let mut ms = 0;
    for h in all {
        ms += h.ms;
        people.entry(h.artist.clone()).or_insert_with(|| (Person { uri: h.artist_uri.clone(), name: h.artist.clone() }, 0)).1 += h.ms;
        let song = songs.entry(h.uri.clone()).or_insert_with(|| (h.clone(), 0, 0));
        song.1 += h.plays;
        song.2 += h.ms;
        song.0 = h;
    }
    let (count, artists) = (songs.len(), people.len());
    let mut top: Vec<_> = songs.into_values().collect();
    top.sort_by(|a, b| (b.1, b.2, &a.0.title).cmp(&(a.1, a.2, &b.0.title)));
    let mut people: Vec<_> = people.into_values().collect();
    people.sort_by(|a, b| (b.1, &a.0.name).cmp(&(a.1, &b.0.name)));
    top.truncate(50);
    people.truncate(8);
    Recap { ms, songs: count, artists, top: top.into_iter().map(|(h, plays, _)| (h.into(), plays)).collect(), people }
}

impl From<Heard> for Track {
    fn from(h: Heard) -> Self {
        Track {
            uri: h.uri,
            title: h.title,
            by: vec![Person { uri: h.artist_uri, name: h.artist.clone() }],
            artist: h.artist,
            album: h.album,
            album_uri: h.album_uri,
            duration_ms: h.length,
            covers: Covers { mid: h.cover.clone(), large: h.cover },
            explicit: h.explicit,
        }
    }
}

/// Made-up history for the images in demo mode.
#[cfg(feature = "demo")]
pub fn sample(dir: &Path, tracks: &[Track]) {
    let names = ["The Examples", "Hillside", "Moon over Main", "Cassette", "Northern Light"];
    for (i, t) in tracks.iter().enumerate() {
        let name = names[i % names.len()];
        let plays = 40 / (i as u64 + 1) + 1;
        write(dir, &Heard {
            at: now(), ms: plays * t.duration_ms, plays, uri: t.uri.clone(), title: t.title.clone(), artist: name.into(),
            artist_uri: format!("spotify:artist:{name}"), album: t.album.clone(), length: t.duration_ms, explicit: t.explicit, ..Default::default()
        });
    }
}

/// "12 h 40 min" in numbers: hours and minutes.
pub fn hours(ms: u64) -> (u64, u64) {
    let minutes = Duration::from_millis(ms).as_secs() / 60;
    (minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track { uri: format!("spotify:track:{id}"), title: id.into(), artist: "Heath".into(), duration_ms: 200_000, ..Default::default() }
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn a_song_counts_after_half_a_minute_of_real_listening() {
        let (mut m, t) = (Meter::default(), Instant::now());
        assert_eq!(m.playing(t, Some(&track("a"))), None);
        // Pauses don't count.
        assert_eq!(m.playing(t + secs(20), None), None);
        assert_eq!(m.playing(t + secs(500), Some(&track("a"))), None);
        let heard = m.playing(t + secs(515), Some(&track("b"))).unwrap();
        assert_eq!((heard.title.as_str(), heard.ms, heard.plays), ("a", 35_000, 1));
        assert_eq!(m.playing(t + secs(520), Some(&track("c"))), None, "only played for five seconds");
    }

    #[test]
    fn endless_repeat_counts_every_round() {
        let (mut m, t) = (Meter::default(), Instant::now());
        for round in 0..4 {
            assert_eq!(m.playing(t + secs(200 * round), Some(&track("a"))), None);
        }
        assert_eq!(m.finish(t + secs(800)).unwrap().plays, 4);
        assert_eq!(m.finish(t + secs(900)), None);
    }

    #[test]
    fn sleep_and_podcasts_do_not_inflate_the_numbers() {
        let (mut m, t) = (Meter::default(), Instant::now());
        m.playing(t, Some(&track("a")));
        assert_eq!(m.finish(t + secs(30_000)).unwrap().ms, 200_000);
        m.playing(t, Some(&Track { uri: "spotify:episode:1".into(), ..track("x") }));
        assert_eq!(m.finish(t + secs(100)), None);
    }

    #[test]
    fn the_file_survives_broken_lines_and_old_entries_drop_out() {
        let dir = std::env::temp_dir().join(format!("neverhush-recap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let heard = |title: &str, at: u64, plays: u64| Heard {
            at, ms: plays * 100_000, plays, uri: title.into(), title: title.into(), artist: title.to_uppercase(), ..Default::default()
        };
        write(&dir, &heard("alt", now() - 40 * DAY, 9));
        std::fs::OpenOptions::new().append(true).open(dir.join(FILE)).unwrap().write_all(b"{\"at\":12,\"ti\n").unwrap();
        write(&dir, &heard("a", now(), 1));
        write(&dir, &heard("b", now(), 2));
        write(&dir, &heard("a", now(), 3));
        let month = read(&dir, 28);
        let titles: Vec<_> = month.top.iter().map(|t| (t.0.title.as_str(), t.1)).collect();
        assert_eq!(titles, [("a", 4), ("b", 2)]);
        assert_eq!((month.ms, month.songs, month.artists, month.people[0].0.name.as_str()), (600_000, 2, 2, "A"));
        assert_eq!(read(&dir, 0).top[0].0.title, "alt");
        clear(&dir);
        assert_eq!(read(&dir, 0), Recap::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn time_is_split_into_hours_and_minutes() {
        assert_eq!(hours(45_600_000), (12, 40));
    }
}
