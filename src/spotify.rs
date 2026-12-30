//! Spotify Web API: sign-in (PKCE), library, search and starting specific songs.
//! All calls block and therefore run on their own threads.

use crate::config;
use crate::app::count;
use crate::lang::{self, fill, tr};
use crate::model::{Collection, Covers, Device, Person, Track, split_uri, fold};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const API: &str = "https://api.spotify.com/v1";
const TOKEN: &str = "https://accounts.spotify.com/api/token";
const SCOPES: &str = "playlist-read-private playlist-read-collaborative user-library-read user-library-modify \
                      playlist-modify-public playlist-modify-private user-read-playback-position \
                      user-read-recently-played user-top-read user-read-playback-state user-modify-playback-state \
                      user-follow-read user-follow-modify ugc-image-upload";
pub const REDIRECT: &str = "http://127.0.0.1:8000/callback";
pub const PAGE: usize = 50;

/// Pause between requests nobody is waiting for.
pub const CALM: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub enum Error {
    /// Sign-in is missing or has expired.
    LoggedOut,
    Status(u16),
    /// Too many requests, Spotify wants to be left alone for this many seconds.
    Slow(u64),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::LoggedOut => f.write_str(tr("Your Spotify login has expired.")),
            Error::Status(403) => f.write_str(tr("Spotify doesn't allow this for this login.")),
            Error::Status(404) => f.write_str(tr("This is not on Spotify (anymore).")),
            Error::Slow(..90) => f.write_str(tr("Spotify is asking for a short break.")),
            Error::Slow(s @ ..5400) => f.write_str(&fill("Spotify is asking for a break of about {} min.", &[&s.div_ceil(60)])),
            Error::Slow(s) => {
                f.write_str(&fill("The Spotify quota for your app ID is used up for now, it continues in about {} hours.", &[&((s + 1800) / 3600)]))
            }
            Error::Status(c) => f.write_str(&fill("Spotify replied with error {}.", &[c])),
            Error::Other(e) => f.write_str(&fill("No connection to Spotify: {}", &[e])),
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Up to here Spotify only wants to be asked more slowly. Longer breaks mean that a quota is used up.
const SHORT: u64 = 120;

#[derive(Serialize, Deserialize)]
struct Remembered {
    client_id: String,
    me: String,
    breaks: HashMap<String, u64>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Requests that presumably share a quota: the same address, no matter for which playlist or artist. Spotify doesn't
/// publish the exact groups.
fn kind(method: &str, path: &str) -> String {
    let mut out = method.to_string() + " ";
    let mut id = false;
    for part in path.split('?').next().unwrap_or_default().split('/').skip(1) {
        out += "/";
        out += if id { "*" } else { part };
        id = !id && matches!(part, "playlists" | "albums" | "shows" | "artists" | "users") && !out.starts_with(&format!("{method} /me/"));
    }
    out
}

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(e.to_string())
}

struct Token {
    access: String,
    expires: Instant,
}

pub struct Api {
    /// Address of the Web API, the tests use their own server.
    base: String,
    client_id: String,
    file: PathBuf,
    agent: ureq::Agent,
    token: Mutex<Option<Token>>,
    /// May this sign-in change playlists? Sign-ins from older versions may not.
    can_edit: AtomicBool,
    can_follow: AtomicBool,
    can_picture: AtomicBool,
    /// Audiobooks only exist in a few countries. Where the search refuses them, it isn't asked for them again.
    no_books: AtomicBool,
    me: Mutex<String>,
    /// Until when Spotify wants no requests, in seconds since 1970, for each kind of request. Everything under "".
    /// Personal apps only get a certain number of requests per kind, and a break can last for many hours.
    breaks: Mutex<HashMap<String, u64>>,
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    pub tracks: Vec<Track>,
    pub episodes: Vec<Track>,
    pub shows: Vec<Collection>,
    pub books: Vec<Collection>,
    pub albums: Vec<Collection>,
    pub artists: Vec<Collection>,
    pub playlists: Vec<Collection>,
}

/// What can be changed about your own playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub name: String,
    pub about: String,
    pub public: bool,
}

impl Details {
    /// Only what is different from `old`: Spotify refuses an empty description, even if it was empty before.
    pub fn changes(&self, old: &Details) -> serde_json::Map<String, Value> {
        let mut changes = serde_json::Map::new();
        if self.name != old.name {
            changes.insert("name".into(), json!(self.name));
        }
        if self.about != old.about {
            changes.insert("description".into(), json!(self.about));
        }
        if self.public != old.public {
            changes.insert("public".into(), json!(self.public));
        }
        changes
    }
}

/// Everything for an artist page or a user's profile.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub who: Collection,
    pub me: bool,
    pub songs: Vec<Track>,
    pub albums: Vec<Collection>,
    pub singles: Vec<Collection>,
    pub playlists: Vec<Collection>,
}

/// Every new sign-in ends an older one that is still waiting.
static LOGIN: AtomicU32 = AtomicU32::new(0);

impl Api {
    pub fn new(client_id: &str, file: PathBuf) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .build()
            .into();
        // Demo pictures and tests talk to a server on this machine that plays Spotify.
        #[cfg(feature = "demo")]
        if let Ok(base) = std::env::var("NEVERHUSH_API") {
            let token = Token { access: "demo".into(), expires: Instant::now() + Duration::from_secs(3600) };
            let mut api = Self::with(client_id, file, agent);
            (api.base, api.token) = (base, Mutex::new(Some(token)));
            api.can_follow = AtomicBool::new(std::env::var_os("NEVERHUSH_OLD_LOGIN").is_none());
            api.can_picture = AtomicBool::new(std::env::var_os("NEVERHUSH_OLD_LOGIN").is_none());
            return api;
        }
        Self::with(client_id, file, agent)
    }

    fn with(client_id: &str, file: PathBuf, agent: ureq::Agent) -> Self {
        Self { base: API.into(), client_id: client_id.into(), file, agent, token: Mutex::new(None), can_edit: AtomicBool::new(false), can_follow: AtomicBool::new(false), can_picture: AtomicBool::new(false), no_books: AtomicBool::new(false), me: Mutex::default(), breaks: Mutex::default() }.remembering()
    }

    /// Breaks and the account's ID survive a restart, otherwise every start would ask in vain again.
    fn remembering(self) -> Self {
        let saved: Option<Remembered> = self.memory().and_then(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok());
        if let Some(saved) = saved.filter(|s| s.client_id == self.client_id) {
            *self.me.lock().unwrap() = saved.me;
            *self.breaks.lock().unwrap() = saved.breaks;
        }
        self
    }

    fn remember(&self) {
        let (me, mut breaks) = (self.me.lock().unwrap().clone(), self.breaks.lock().unwrap().clone());
        breaks.retain(|_, until| *until > now());
        let all = Remembered { client_id: self.client_id.clone(), me, breaks };
        if let (Some(path), Ok(json)) = (self.memory(), serde_json::to_vec(&all)) {
            let _ = config::write_atomic(&path, &json);
        }
    }

    fn memory(&self) -> Option<PathBuf> {
        self.file.parent().filter(|p| p.is_dir()).map(|p| p.join("spotify-breaks.json"))
    }

    pub fn has_login(&self) -> bool {
        (!self.client_id.is_empty() && self.file.is_file()) || (self.base != API && self.token.lock().unwrap().is_some())
    }

    /// Logins from before version 0.2.6 don't have this permission yet.
    pub fn can_follow(&self) -> bool {
        self.can_follow.load(Ordering::Relaxed)
    }

    /// May Neverhush give playlists a picture of their own?
    pub fn can_picture(&self) -> bool {
        self.can_picture.load(Ordering::Relaxed)
    }

    pub fn can_edit(&self) -> bool {
        self.can_edit.load(Ordering::Relaxed)
    }

    pub fn logout(&self) {
        *self.token.lock().unwrap() = None;
        let _ = std::fs::remove_file(&self.file);
        self.me.lock().unwrap().clear();
        self.breaks.lock().unwrap().clear();
        if let Some(path) = self.memory() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Opens Spotify's sign-in page in the browser and waits for the return.
    pub fn login(&self, open: impl Fn(&str)) -> Result<()> {
        let mine = LOGIN.fetch_add(1, Ordering::SeqCst) + 1;
        let verifier = random();
        let state = random();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let listener = TcpListener::bind("127.0.0.1:0").map_err(other)?;
        let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(other)?.port());
        open(&format!(
            "https://accounts.spotify.com/authorize?response_type=code&client_id={}&scope={}&redirect_uri={}\
             &state={state}&code_challenge_method=S256&code_challenge={challenge}",
            encode(&self.client_id),
            encode(SCOPES),
            encode(&redirect),
        ));
        let code = wait_for_code(&listener, &state, mine)?;
        self.exchange(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", &self.client_id),
            ("code_verifier", &verifier),
        ])
        .map(drop)
    }

    fn exchange(&self, form: &[(&str, &str)]) -> Result<String> {
        let mut r = self.agent.post(TOKEN).send_form(form.iter().copied()).map_err(other)?;
        match r.status().as_u16() {
            200 => {}
            400 | 401 => return Err(Error::LoggedOut),
            429 => {
                self.take_break("", 30);
                return Err(Error::Slow(30));
            }
            code => return Err(Error::Status(code)),
        }
        let v: Value = r.body_mut().read_json().map_err(other)?;
        self.can_edit.store(text(&v["scope"]).contains("playlist-modify-private"), Ordering::Relaxed);
        self.can_follow.store(text(&v["scope"]).contains("user-follow-modify"), Ordering::Relaxed);
        self.can_picture.store(text(&v["scope"]).contains("ugc-image-upload"), Ordering::Relaxed);
        let access = v["access_token"].as_str().ok_or(Error::LoggedOut)?.to_string();
        if let Some(refresh) = v["refresh_token"].as_str() {
            config::save_secret(&self.file, refresh).map_err(other)?;
        }
        let lifetime = Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60));
        *self.token.lock().unwrap() = Some(Token { access: access.clone(), expires: Instant::now() + lifetime });
        Ok(access)
    }

    fn access(&self) -> Result<String> {
        // Only one thread refreshes, because Spotify invalidates the old token in the process.
        static REFRESH: Mutex<()> = Mutex::new(());
        let _one = REFRESH.lock().unwrap();
        if let Some(t) = self.token.lock().unwrap().as_ref()
            && t.expires > Instant::now()
        {
            return Ok(t.access.clone());
        }
        let refresh = config::load_secret(&self.file).ok_or(Error::LoggedOut)?;
        self.exchange(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &self.client_id)])
    }

    /// How long Spotify still wants to be left alone with this kind of request, in seconds.
    fn break_left(&self, kind: &str) -> Option<u64> {
        let breaks = self.breaks.lock().unwrap();
        let until = *breaks.get(kind).max(breaks.get(""))?;
        until.checked_sub(now()).filter(|left| *left > 0)
    }

    fn take_break(&self, kind: &str, seconds: u64) {
        let until = now() + seconds.clamp(1, 24 * 3600);
        let mut breaks = self.breaks.lock().unwrap();
        let entry = breaks.entry(kind.into()).or_default();
        *entry = until.max(*entry);
        drop(breaks);
        if seconds > SHORT {
            self.remember();
        }
    }

    /// A body that is only text is a picture, those are sent as Base64.
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let kind = kind(method, path);
        for attempt in 0..3 {
            match self.break_left(&kind) {
                // Short breaks go unnoticed.
                Some(left @ ..=3) if attempt < 2 => thread::sleep(Duration::from_secs(left)),
                Some(left) => return Err(Error::Slow(left)),
                None => {}
            }
            let auth = format!("Bearer {}", self.access()?);
            let url = format!("{}{path}", self.base);
            let sent = match method {
                "GET" => self.agent.get(&url).header("Authorization", &auth).call(),
                "DELETE" if body.is_none() => self.agent.delete(&url).header("Authorization", &auth).call(),
                _ => {
                    let request = match method {
                        "DELETE" => self.agent.delete(&url).force_send_body(),
                        "POST" => self.agent.post(&url),
                        _ => self.agent.put(&url),
                    };
                    let request = request.header("Authorization", &auth);
                    match &body {
                        Some(Value::String(picture)) => request.header("Content-Type", "image/jpeg").send(picture),
                        Some(b) => request.send_json(b),
                        None => request.send_empty(),
                    }
                }
            };
            let mut r = sent.map_err(other)?;
            match r.status().as_u16() {
                204 => return Ok(Value::Null),
                200..=299 => return Ok(r.body_mut().read_json().unwrap_or(Value::Null)),
                401 if attempt == 0 => *self.token.lock().unwrap() = None,
                429 => {
                    let asked = r.headers().get("retry-after").and_then(|h| h.to_str().ok()?.parse().ok()).unwrap_or(5);
                    let answer: Value = r.body_mut().read_json().unwrap_or_default();
                    // Too fast applies to everything. A used up quota only applies to this kind of request.
                    let quota = answer["error"]["reason"] == "QUOTA_EXCEEDED" || asked > SHORT;
                    self.take_break(if quota { &kind } else { "" }, asked);
                }
                401 => return Err(Error::LoggedOut),
                code => return Err(Error::Status(code)),
            }
        }
        Err(Error::Slow(self.break_left(&kind).unwrap_or(1)))
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.call("GET", path, None)
    }

    pub fn my_name(&self) -> Result<String> {
        let me = self.get("/me")?;
        *self.me.lock().unwrap() = text(&me["id"]);
        self.remember();
        Ok(text(&me["display_name"]))
    }

    /// Own ID, to tell own playlists apart from followed ones.
    pub fn me(&self) -> String {
        if self.me.lock().unwrap().is_empty() {
            let _ = self.my_name();
        }
        self.me.lock().unwrap().clone()
    }

    /// The own ID without asking for it, empty if it isn't known yet.
    pub fn known_me(&self) -> String {
        self.me.lock().unwrap().clone()
    }

    /// All pages of a list from the library.
    fn all(&self, path: &str, one: impl Fn(&Value) -> Collection) -> Result<Vec<Collection>> {
        let mut all = Vec::new();
        let mut offset = 0;
        loop {
            let v = self.get(&format!("{path}?limit={PAGE}&offset={offset}"))?;
            let page = list(&v["items"]);
            all.extend(page.iter().filter(|p| !p.is_null()).map(&one));
            offset += PAGE;
            if page.len() < PAGE || v["next"].is_null() {
                return Ok(all);
            }
        }
    }

    pub fn playlists(&self) -> Result<Vec<Collection>> {
        // Without the ID, none of the playlists would count as your own.
        if self.me.lock().unwrap().is_empty() {
            self.my_name()?;
        }
        let me = self.me();
        self.all("/me/playlists", |p| playlist(p, &me))
    }

    /// Creates a private playlist.
    pub fn create_playlist(&self, name: &str) -> Result<Collection> {
        let me = self.me();
        Ok(playlist(&self.call("POST", "/me/playlists", Some(json!({ "name": name, "public": false })))?, &me))
    }

    /// Like every change to a playlist, this returns its new snapshot.
    pub fn add_to_playlist(&self, playlist: &str, uri: &str) -> Result<String> {
        self.change_playlist("POST", playlist, json!({ "uris": [uri] }))
    }

    /// Removes a song, even if it appears several times in the playlist.
    pub fn remove_from_playlist(&self, playlist: &str, uri: &str) -> Result<String> {
        self.change_playlist("DELETE", playlist, json!({ "items": [{ "uri": uri }] }))
    }

    /// Moves a song. `before` counts as if the song were still in its old place.
    pub fn move_in_playlist(&self, playlist: &str, from: usize, before: usize) -> Result<String> {
        self.change_playlist("PUT", playlist, json!({ "range_start": from, "insert_before": before, "range_length": 1 }))
    }

    fn change_playlist(&self, method: &str, playlist: &str, body: Value) -> Result<String> {
        let Some(("playlist", id)) = split_uri(playlist) else { return Err(Error::Status(404)) };
        self.call(method, &format!("/playlists/{id}/items"), Some(body)).map(|v| text(&v["snapshot_id"]))
    }

    /// Several pages at once. If one fails, everything before it counts.
    pub fn pages(&self, uri: &str, offset: usize, count: usize) -> Result<(Vec<Track>, usize)> {
        let pages: Vec<_> = thread::scope(|s| {
            let jobs: Vec<_> = (0..count).map(|i| s.spawn(move || self.tracks(uri, offset + i * PAGE))).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or(Err(Error::Status(500)))).collect()
        });
        let mut pages = pages.into_iter();
        let (mut all, total) = pages.next().unwrap_or(Err(Error::Status(404)))?;
        for (tracks, _) in pages.map_while(|p| p.ok()) {
            all.extend(tracks);
        }
        Ok((all, total))
    }

    /// All songs in a playlist. Takes its time, so that Spotify doesn't throttle: nobody waits for this,
    /// and right after installing there may be hundreds of pages. `read` hears about every finished page.
    pub fn members(&self, playlist: &str, read: impl Fn(usize)) -> Result<Vec<Track>> {
        let (mut all, mut offset) = (Vec::new(), 0);
        loop {
            let (tracks, total) = self.tracks(playlist, offset)?;
            offset += PAGE;
            let done = tracks.is_empty() || offset >= total;
            all.extend(tracks);
            if done {
                return Ok(all);
            }
            read(offset / PAGE);
            thread::sleep(CALM);
        }
    }

    /// One page of songs from `offset`, plus the total count.
    pub fn tracks(&self, uri: &str, offset: usize) -> Result<(Vec<Track>, usize)> {
        let path = match split_uri(uri) {
            Some(("likes", _)) => format!("/me/tracks?limit={PAGE}&offset={offset}"),
            Some(("episodes", _)) => format!("/me/episodes?limit={PAGE}&offset={offset}"),
            Some(("playlist", id)) => format!("/playlists/{id}/items?limit={PAGE}&offset={offset}"),
            Some(("album", id)) => format!("/albums/{id}/tracks?limit={PAGE}&offset={offset}"),
            Some(("show", id)) => format!("/shows/{id}/episodes?limit={PAGE}&offset={offset}"),
            Some(("audiobook", id)) => format!("/audiobooks/{id}/chapters?limit={PAGE}&offset={offset}"),
            _ => return Err(Error::Status(404)),
        };
        let v = self.get(&path)?;
        // Empty entries count too, otherwise the next page would be shifted.
        let mut found: Vec<Track> = list(&v["items"]).iter().map(|i| track(inner(i))).collect();
        if let Some(("album", id)) = split_uri(uri)
            && let Ok(album) = self.get(&format!("/albums/{id}"))
        {
            for t in &mut found {
                t.album = text(&album["name"]);
                t.covers = covers(&album["images"]);
            }
        }
        if let Some(("show", id)) = split_uri(uri)
            && let Ok(show) = self.get(&format!("/shows/{id}"))
        {
            for t in &mut found {
                t.artist = text(&show["name"]);
            }
        }
        if let Some(("audiobook", id)) = split_uri(uri)
            && let Ok(book) = self.get(&format!("/audiobooks/{id}"))
        {
            found.iter_mut().for_each(|t| of_book(t, &book));
        }
        Ok((found, v["total"].as_u64().unwrap_or(0) as usize))
    }

    pub fn collection(&self, uri: &str) -> Result<Collection> {
        match split_uri(uri) {
            Some(("playlist", id)) => Ok(playlist(&self.get(&format!("/playlists/{id}"))?, &self.me())),
            Some(("album", id)) => Ok(album(&self.get(&format!("/albums/{id}"))?)),
            Some(("show", id)) => Ok(show(&self.get(&format!("/shows/{id}"))?)),
            Some(("artist", id)) => Ok(artist(&self.get(&format!("/artists/{id}"))?)),
            Some(("audiobook", id)) => Ok(audiobook(&self.get(&format!("/audiobooks/{id}"))?)),
            _ => Err(Error::Status(404)),
        }
    }

    pub fn saved_albums(&self) -> Result<Vec<Collection>> {
        self.all("/me/albums", |i| album(&i["album"]))
    }

    pub fn saved_shows(&self) -> Result<Vec<Collection>> {
        self.all("/me/shows", |i| show(&i["show"]))
    }

    pub fn saved_books(&self) -> Result<Vec<Collection>> {
        self.all("/me/audiobooks", audiobook)
    }

    /// Where an audiobook continues: the chapters from the first unfinished one, and how far that one got.
    pub fn rest_of_book(&self, uri: &str) -> Result<(Vec<String>, u64)> {
        let Some(("audiobook", id)) = split_uri(uri) else { return Err(Error::Status(404)) };
        let (mut all, mut offset) = (Vec::new(), 0);
        loop {
            let v = self.get(&format!("/audiobooks/{id}/chapters?limit={PAGE}&offset={offset}"))?;
            all.extend(list(&v["items"]).iter().filter(|c| !c.is_null()).cloned());
            offset += PAGE;
            // One page after the first unfinished chapter is enough to go on with.
            if list(&v["items"]).is_empty() || v["next"].is_null() || unfinished(&all) + PAGE < all.len() {
                break;
            }
        }
        let from = unfinished(&all);
        let at = all.get(from).and_then(|c| c["resume_point"]["resume_position_ms"].as_u64()).unwrap_or(0);
        // A book that was heard to the end starts over.
        let (from, at) = if from < all.len() { (from, at) } else { (0, 0) };
        Ok((all[from..].iter().map(|c| text(&c["uri"])).take(100).collect(), at))
    }

    /// The artists you follow. Unlike everywhere else, the next page starts after the last artist, not at a number.
    pub fn followed(&self) -> Result<Vec<Collection>> {
        let mut all = Vec::new();
        let mut after = String::new();
        loop {
            let v = self.get(&format!("/me/following?type=artist&limit={PAGE}{after}"))?;
            all.extend(list(&v["artists"]["items"]).iter().filter(|a| !a.is_null()).map(artist));
            match v["artists"]["cursors"]["after"].as_str() {
                Some(next) if !next.is_empty() => after = format!("&after={}", encode(next)),
                _ => return Ok(all),
            }
        }
    }

    /// What can be changed about a playlist.
    pub fn details(&self, uri: &str) -> Result<Details> {
        let Some(("playlist", id)) = split_uri(uri) else { return Err(Error::Status(404)) };
        let v = self.get(&format!("/playlists/{id}"))?;
        Ok(Details { name: text(&v["name"]), about: plain(&text(&v["description"])), public: v["public"] == true })
    }

    pub fn set_details(&self, uri: &str, changes: serde_json::Map<String, Value>) -> Result<()> {
        let Some(("playlist", id)) = split_uri(uri) else { return Err(Error::Status(404)) };
        self.call("PUT", &format!("/playlists/{id}"), Some(changes.into())).map(drop)
    }

    /// Gives a playlist its own picture, a JPEG of at most `cover::UPLOAD` bytes.
    pub fn set_picture(&self, uri: &str, jpeg: &[u8]) -> Result<()> {
        let Some(("playlist", id)) = split_uri(uri) else { return Err(Error::Status(404)) };
        self.call("PUT", &format!("/playlists/{id}/images"), Some(STANDARD.encode(jpeg).into())).map(drop)
    }

    pub fn top_tracks(&self) -> Result<Vec<Track>> {
        Ok(list(&self.get("/me/top/tracks?limit=20&time_range=short_term")?["items"]).iter().map(track).collect())
    }

    /// Recently played, each song once.
    pub fn recent(&self) -> Result<Vec<Track>> {
        let v = self.get(&format!("/me/player/recently-played?limit={PAGE}"))?;
        let mut seen = Vec::<Track>::new();
        for t in list(&v["items"]).iter().map(|i| track(&i["track"])) {
            if !seen.iter().any(|s| s.uri == t.uri) {
                seen.push(t);
            }
        }
        Ok(seen)
    }

    pub fn search(&self, query: &str) -> Result<Found> {
        let ask = |books: &str| {
            self.get(&format!("/search?q={}&type=track,album,artist,playlist,show,episode{books}&limit=10", encode(query)))
        };
        let v = if self.no_books.load(Ordering::Relaxed) {
            ask("")?
        } else {
            match ask(",audiobook") {
                Err(Error::Status(400 | 403 | 404)) => {
                    let v = ask("")?;
                    self.no_books.store(true, Ordering::Relaxed);
                    v
                }
                other => other?,
            }
        };
        let all = |key: &str, f: fn(&Value) -> Collection| {
            list(&v[key]["items"]).iter().filter(|i| !i.is_null()).map(f).collect()
        };
        Ok(Found {
            tracks: list(&v["tracks"]["items"]).iter().map(track).collect(),
            episodes: list(&v["episodes"]["items"]).iter().filter(|i| !i.is_null()).map(track).collect(),
            shows: all("shows", show),
            books: all("audiobooks", audiobook),
            albums: all("albums", album),
            artists: all("artists", artist),
            playlists: all("playlists", |p| playlist(p, "")),
        })
    }

    /// Songs by an artist, ten from `offset`.
    pub fn songs_by(&self, artist: &str, offset: usize) -> Result<Vec<Track>> {
        let query = encode(&format!("artist:\"{}\"", artist.replace('"', "")));
        let v = self.get(&format!("/search?q={query}&type=track&limit=10&offset={offset}"))?;
        Ok(list(&v["tracks"]["items"]).iter().filter(|i| !i.is_null()).map(track).collect())
    }

    /// Artist page. Spotify no longer hands out a list of top songs, but search sorts in a similar way.
    pub fn artist(&self, uri: &str) -> Result<Profile> {
        let Some((_, id)) = split_uri(uri) else { return Err(Error::Status(404)) };
        let who = artist(&self.get(&format!("/artists/{id}"))?);
        let releases = |group: &str, offset: usize| -> Vec<Collection> {
            let path = format!("/artists/{id}/albums?include_groups={group}&limit=10&offset={offset}");
            self.get(&path).map(|v| list(&v["items"]).iter().map(release).collect()).unwrap_or_default()
        };
        let songs = |offset| self.songs_by(&who.title, offset).unwrap_or_default();
        Ok(thread::scope(|s| {
            let songs = [0, 10].map(|at| s.spawn(move || songs(at)));
            let albums = [0, 10, 20].map(|at| s.spawn(move || releases("album", at)));
            let singles = [0, 10].map(|at| s.spawn(move || releases("single", at)));
            let mut songs: Vec<Track> = songs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect();
            // Search also finds namesakes, and many songs exist more than once.
            songs.retain(|t| t.by.iter().any(|p| p.uri == uri));
            let albums = albums.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect();
            let singles = singles.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect();
            let mut seen = Vec::new();
            songs.retain(|t| {
                let new = !seen.contains(&t.title);
                seen.push(t.title.clone());
                new
            });
            Profile { songs, albums: once(albums), singles: once(singles), who: who.clone(), ..Default::default() }
        }))
    }

    /// Finds an artist when only the name is known.
    pub fn find_artist(&self, name: &str) -> Result<Collection> {
        let v = self.get(&format!("/search?q={}&type=artist&limit=10", encode(name)))?;
        let found: Vec<_> = list(&v["artists"]["items"]).iter().filter(|a| !a.is_null()).map(artist).collect();
        let exact = found.iter().find(|a| fold(&a.title) == fold(name));
        exact.or(found.first()).cloned().ok_or(Error::Status(404))
    }

    /// A user's profile. For others, Spotify now only gives out what is in the playlists themselves.
    pub fn user(&self, uri: &str, name: &str) -> Result<Profile> {
        let me = split_uri(uri).is_some_and(|u| u.1 == self.me());
        let mut who = Collection { uri: uri.into(), title: name.into(), ..Default::default() };
        if me {
            let v = self.get("/me")?;
            who.title = text(&v["display_name"]);
            who.covers = covers(&v["images"]);
            return Ok(Profile { who, me, ..Default::default() });
        }
        let query = encode(name);
        let pages = thread::scope(|s| {
            let jobs = [0, 10, 20].map(|at| {
                let path = format!("/search?q={query}&type=playlist&limit=10&offset={at}");
                s.spawn(move || self.get(&path))
            });
            jobs.map(|j| j.join().unwrap_or(Err(Error::Status(500))))
        });
        let mut playlists = Vec::new();
        for (i, page) in pages.into_iter().enumerate() {
            match page {
                Ok(v) => playlists.extend(
                    list(&v["playlists"]["items"]).iter().filter(|p| !p.is_null()).map(|p| playlist(p, "")),
                ),
                Err(e) if i == 0 => return Err(e),
                Err(_) => {}
            }
        }
        playlists.retain(|p| p.by.as_ref().is_some_and(|b| b.uri == uri));
        Ok(Profile { who, playlists: once(playlists), ..Default::default() })
    }

    pub fn is_liked(&self, uri: &str) -> Result<bool> {
        Ok(self.get(&format!("/me/library/contains?uris={}", encode(uri)))?[0].as_bool().unwrap_or(false))
    }

    pub fn set_liked(&self, uri: &str, on: bool) -> Result<()> {
        let method = if on { "PUT" } else { "DELETE" };
        self.call(method, &format!("/me/library?uris={}", encode(uri)), None).map(drop)
    }

    /// Devices that can be remote-controlled.
    pub fn devices(&self) -> Result<Vec<Device>> {
        let v = self.get("/me/player/devices")?;
        let usable = list(&v["devices"]).iter().filter(|d| d["id"].is_string() && d["is_restricted"] != true);
        Ok(usable
            .map(|d| Device {
                id: text(&d["id"]),
                name: text(&d["name"]),
                kind: text(&d["type"]).to_lowercase(),
                active: d["is_active"] == true,
            })
            .collect())
    }

    fn device_id(&self, name: &str) -> Result<String> {
        self.devices()?.into_iter().find(|d| d.name == name).map(|d| d.id).ok_or(Error::Status(404))
    }

    /// Moves the current playback to another device.
    pub fn transfer(&self, id: &str) -> Result<()> {
        self.call("PUT", "/me/player", Some(json!({ "device_ids": [id], "play": true }))).map(drop)
    }

    /// Controls the device that is currently playing music. The commands are named as in Soloist.
    pub fn control(&self, command: &str, args: &Value) -> Result<()> {
        let (method, path) = remote_call(command, args).ok_or(Error::Status(404))?;
        self.call(method, &format!("/me/player/{path}"), None).map(drop)
    }

    /// Starts a playlist, an album or an artist, optionally at a specific song.
    pub fn play_in(&self, device: &str, context: &str, track: Option<&str>) -> Result<()> {
        let mut body = json!({ "context_uri": context });
        if let Some(uri) = track {
            body["offset"] = json!({ "uri": uri });
        }
        self.play(device, body)
    }

    pub fn play_list(&self, device: &str, uris: &[String]) -> Result<()> {
        self.play(device, json!({ "uris": uris }))
    }

    /// Starts in the middle of the first one.
    pub fn play_list_at(&self, device: &str, uris: &[String], ms: u64) -> Result<()> {
        self.play(device, json!({ "uris": uris, "position_ms": ms }))
    }

    fn play(&self, device: &str, body: Value) -> Result<()> {
        let id = self.device_id(device)?;
        self.call("PUT", &format!("/me/player/play?device_id={}", encode(&id)), Some(body)).map(drop)
    }
}

fn remote_call(command: &str, args: &Value) -> Option<(&'static str, String)> {
    Some(match command {
        "play" => ("PUT", "play".into()),
        "pause" => ("PUT", "pause".into()),
        "skip_next" => ("POST", "next".into()),
        "skip_prev" => ("POST", "previous".into()),
        "seek" => ("PUT", format!("seek?position_ms={}", args["position_ms"])),
        "set_volume" => ("PUT", format!("volume?volume_percent={}", args["volume"])),
        "set_shuffle" => ("PUT", format!("shuffle?state={}", args["enabled"])),
        "set_repeat" => ("PUT", format!("repeat?state={}", args["mode"].as_str()?)),
        "add_to_queue" => ("POST", format!("queue?uri={}", encode(args["uri"].as_str()?))),
        _ => return None,
    })
}

fn wait_for_code(listener: &TcpListener, state: &str, mine: u32) -> Result<String> {
    listener.set_nonblocking(true).map_err(other)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline && LOGIN.load(Ordering::SeqCst) == mine {
        let Ok((mut stream, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(150));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        let answer = callback(&line, state);
        let (head, message) = match &answer {
            None => ("404 Not Found", tr("There is nothing here.")),
            Some(Ok(_)) => ("200 OK", tr("Neverhush is connected. You can close this window.")),
            Some(Err(_)) => ("200 OK", tr("The login didn't work. Try again in Neverhush.")),
        };
        let page = format!(
            "<!doctype html><meta charset=utf-8><title>Neverhush</title><body style=\"font:600 22px system-ui;\
             background:#0b171b;color:#fff;display:grid;place-content:center;justify-items:center;gap:28px;height:90vh\">\
             <div style=\"width:112px\">{}</div>{message}",
            include_str!("../ui/icons/app.svg")
        );
        let _ = write!(
            stream,
            "HTTP/1.1 {head}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        if let Some(result) = answer {
            return result;
        }
    }
    Err(Error::Other(tr("the login was not completed").into()))
}

/// Evaluates the first line of the browser request. `None` means: not part of our login.
fn callback(line: &str, state: &str) -> Option<Result<String>> {
    let query = line.strip_prefix("GET /callback?")?.split(' ').next()?;
    let get = |key: &str| query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).map(decode);
    if get("state").as_deref() != Some(state) {
        return None;
    }
    Some(get("code").ok_or_else(|| Error::Other(tr("access was denied").into())))
}

fn random() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 48]>())
}

fn encode(s: &str) -> String {
    s.bytes().fold(String::with_capacity(s.len()), |mut out, b| {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
        out
    })
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// Depending on the endpoint, songs sit in `item`, `track` or directly in the entry.
fn inner(entry: &Value) -> &Value {
    ["item", "track", "episode"].iter().map(|k| &entry[*k]).find(|v| v.is_object()).unwrap_or(entry)
}

/// Spotify sends descriptions the way they would stand in a web page.
fn plain(text: &str) -> String {
    let signs = [("&#x27;", "'"), ("&#39;", "'"), ("&quot;", "\""), ("&#x2F;", "/"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")];
    signs.iter().fold(text.to_string(), |t, (from, to)| t.replace(from, to))
}

fn covers(images: &Value) -> Covers {
    let all = list(images);
    // Spotify sorts from large to small. If the width is missing, it's a single image.
    let mid = all.iter().rev().find(|i| i["width"].as_u64().is_none_or(|w| w >= 200)).or(all.first());
    let url = |i: Option<&Value>| i.map(|i| text(&i["url"])).unwrap_or_default();
    Covers { mid: url(mid), large: url(all.first()) }
}

fn artists(v: &Value) -> String {
    people(v).iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
}

fn people(v: &Value) -> Vec<Person> {
    let all = list(&v["artists"]).iter().map(|a| Person { uri: text(&a["uri"]), name: text(&a["name"]) });
    all.filter(|p| !p.name.is_empty()).collect()
}

/// Each title only once, some albums are in the catalog in several editions.
fn once(mut all: Vec<Collection>) -> Vec<Collection> {
    let mut seen = Vec::new();
    all.retain(|c| {
        let key = fold(&c.title);
        let new = !seen.contains(&key);
        seen.push(key);
        new
    });
    all
}

/// Album on its artist's page: the year says more there than the name.
fn release(a: &Value) -> Collection {
    let year = a["release_date"].as_str().and_then(|d| d.get(..4)).unwrap_or_default();
    Collection { subtitle: year.into(), ..album(a) }
}

fn track(t: &Value) -> Track {
    match t["type"].as_str() {
        Some("episode") => return episode(t),
        Some("chapter") => return chapter(t),
        _ => {}
    }
    Track {
        uri: text(&t["uri"]),
        title: text(&t["name"]),
        artist: artists(t),
        by: people(t),
        album: text(&t["album"]["name"]),
        album_uri: text(&t["album"]["uri"]),
        duration_ms: t["duration_ms"].as_u64().unwrap_or(0),
        covers: covers(&t["album"]["images"]),
        explicit: t["explicit"] == true,
    }
}

/// A podcast episode. The album column shows when it's from and how far you got.
fn episode(e: &Value) -> Track {
    let about = [Some(date(&text(&e["release_date"]), lang::current())), progress(e)];
    Track {
        uri: text(&e["uri"]),
        title: text(&e["name"]),
        artist: text(&e["show"]["name"]),
        album: about.into_iter().flatten().collect::<Vec<_>>().join(", "),
        album_uri: text(&e["show"]["uri"]),
        duration_ms: e["duration_ms"].as_u64().unwrap_or(0),
        covers: covers(&e["images"]),
        explicit: e["explicit"] == true,
        ..Default::default()
    }
}

/// How far you got in an episode or a chapter.
fn progress(e: &Value) -> Option<String> {
    let total = e["duration_ms"].as_u64().unwrap_or(0);
    let heard = e["resume_point"]["resume_position_ms"].as_u64().unwrap_or(0);
    if e["resume_point"]["fully_played"] == true {
        Some(tr("played").into())
    } else {
        (heard > 0).then(|| fill("{} min left", &[&(total.saturating_sub(heard) / 60_000).max(1)]))
    }
}

/// A chapter doesn't say which book it is from, see `of_book`.
fn chapter(c: &Value) -> Track {
    Track {
        uri: text(&c["uri"]),
        title: text(&c["name"]),
        album: progress(c).unwrap_or_default(),
        duration_ms: c["duration_ms"].as_u64().unwrap_or(0),
        covers: covers(&c["images"]),
        explicit: c["explicit"] == true,
        ..Default::default()
    }
}

fn of_book(t: &mut Track, book: &Value) {
    t.artist = text(&book["name"]);
    if t.covers.mid.is_empty() {
        t.covers = covers(&book["images"]);
    }
}

/// Position of the first chapter that hasn't been heard to the end.
fn unfinished(chapters: &[Value]) -> usize {
    chapters.iter().position(|c| c["resume_point"]["fully_played"] != true).unwrap_or(chapters.len())
}

/// `2026-12-29` the way you write it in the language. Some podcasts only give the year or month.
fn date(iso: &str, lang: &str) -> String {
    let parts: Vec<&str> = iso.split('-').collect();
    match (parts.as_slice(), lang) {
        ([y, m, d], "de") => format!("{d}.{m}.{y}"),
        ([y, m, d], "es" | "fr") => format!("{d}/{m}/{y}"),
        _ => iso.into(),
    }
}

fn album(a: &Value) -> Collection {
    Collection {
        uri: text(&a["uri"]),
        title: text(&a["name"]),
        subtitle: artists(a),
        by: people(a).into_iter().next(),
        covers: covers(&a["images"]),
        ..Default::default()
    }
}

fn show(s: &Value) -> Collection {
    Collection {
        uri: text(&s["uri"]),
        title: text(&s["name"]),
        subtitle: s["publisher"].as_str().unwrap_or(tr("Podcast")).into(),
        covers: covers(&s["images"]),
        ..Default::default()
    }
}

/// The address is built from the ID, because Spotify sometimes hands out audiobooks with the address of a podcast.
fn audiobook(b: &Value) -> Collection {
    let authors: Vec<String> = list(&b["authors"]).iter().map(|a| text(&a["name"])).filter(|a| !a.is_empty()).collect();
    Collection {
        uri: format!("spotify:audiobook:{}", text(&b["id"])),
        title: text(&b["name"]),
        subtitle: if authors.is_empty() { tr("Audiobook").into() } else { authors.join(", ") },
        covers: covers(&b["images"]),
        ..Default::default()
    }
}

fn artist(a: &Value) -> Collection {
    Collection {
        uri: text(&a["uri"]),
        title: text(&a["name"]),
        subtitle: tr("Artist").into(),
        covers: covers(&a["images"]),
        ..Default::default()
    }
}

fn playlist(p: &Value, me: &str) -> Collection {
    let total = ["items", "tracks"].iter().find_map(|k| p[*k]["total"].as_u64());
    let subtitle = match total {
        Some(n) => count(n as usize),
        None => text(&p["owner"]["display_name"]),
    };
    let editable = p["collaborative"] == true || (!me.is_empty() && p["owner"]["id"] == me);
    let id = text(&p["owner"]["id"]);
    let by = (!id.is_empty()).then(|| Person { uri: format!("spotify:user:{id}"), name: text(&p["owner"]["display_name"]) });
    let by = by.map(|b| if b.name.is_empty() { Person { name: id, ..b } } else { b });
    Collection { uri: text(&p["uri"]), title: text(&p["name"]), subtitle, by, covers: covers(&p["images"]), editable, snapshot: text(&p["snapshot_id"]), songs: total.unwrap_or(0) as usize }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn everything_knows_who_made_it() {
        let p = playlist(&json!({ "uri": "u", "owner": { "id": "mia", "display_name": "Mia" } }), "");
        assert_eq!(p.by, Some(Person { uri: "spotify:user:mia".into(), name: "Mia".into() }));
        assert_eq!(playlist(&json!({ "uri": "u", "owner": { "id": "mia" } }), "").by.unwrap().name, "mia");
        assert!(playlist(&json!({ "uri": "u" }), "").by.is_none());
        let song = json!({ "uri": "t", "artists": [{ "uri": "spotify:artist:1", "name": "A, B" }, { "uri": "spotify:artist:2", "name": "C" }] });
        let t = track(&song);
        assert_eq!((t.artist.as_str(), t.by.len(), t.by[1].uri.as_str()), ("A, B, C", 2, "spotify:artist:2"));
    }

    #[test]
    fn releases_appear_once_with_their_year() {
        let made = |name: &str| release(&json!({ "uri": name, "name": name, "release_date": "2024-05-01" }));
        let found = once(vec![made("Heath"), made("HEATH"), made("Mine")]);
        assert_eq!(found.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Heath", "Mine"]);
        assert_eq!(found[0].subtitle, "2024");
        assert_eq!(release(&json!({ "name": "x" })).subtitle, "");
    }

    #[test]
    fn only_own_and_shared_playlists_are_editable() {
        let made = |owner: &str, shared: bool| json!({ "uri": "u", "owner": { "id": owner }, "collaborative": shared });
        assert!(playlist(&made("ich", false), "ich").editable);
        assert!(playlist(&made("du", true), "ich").editable);
        assert!(!playlist(&made("du", false), "ich").editable);
        assert!(!playlist(&made("", false), "").editable);
    }

    #[test]
    fn episodes_show_their_podcast_and_date() {
        let e = json!({
            "type": "episode", "uri": "spotify:episode:1", "name": "Episode 1", "duration_ms": 3_600_000,
            "release_date": "2026-12-29", "show": { "name": "Podcast", "uri": "spotify:show:1" },
            "resume_point": { "fully_played": false, "resume_position_ms": 600_000 },
        });
        let t = track(&e);
        assert_eq!((t.artist.as_str(), t.album_uri.as_str()), ("Podcast", "spotify:show:1"));
        assert_eq!(t.album, "2026-12-29, 50 min left");
        assert_eq!(date("2026-12-29", "fr"), "29/12/2026");
        assert_eq!(date("2026", "de"), "2026");
    }

    #[test]
    fn audiobooks_continue_at_the_first_unfinished_chapter() {
        let c = |done: bool, at: u64| json!({
            "type": "chapter", "uri": format!("spotify:episode:{at}"), "name": "Chapter", "duration_ms": 1_200_000,
            "resume_point": { "fully_played": done, "resume_position_ms": at },
        });
        let all = [c(true, 0), c(false, 600_000), c(false, 0)];
        assert_eq!((unfinished(&all), unfinished(&all[..1]), unfinished(&[])), (1, 1, 0));
        let mut t = track(&all[1]);
        of_book(&mut t, &json!({ "name": "Book", "images": [{ "url": "x" }] }));
        assert_eq!((t.artist.as_str(), t.album.as_str(), t.covers.mid.as_str()), ("Book", "10 min left", "x"));
        let b = audiobook(&json!({ "id": "1", "uri": "spotify:show:1", "name": "Book", "authors": [{ "name": "A" }, { "name": "B" }] }));
        assert_eq!((b.uri.as_str(), b.subtitle.as_str()), ("spotify:audiobook:1", "A, B"));
    }

    #[test]
    fn soloist_commands_map_to_the_web_api() {
        let of = |c: &str, a: Value| remote_call(c, &a).unwrap();
        assert_eq!(of("seek", json!({ "position_ms": 1500 })), ("PUT", "seek?position_ms=1500".into()));
        assert_eq!(of("set_repeat", json!({ "mode": "track" })), ("PUT", "repeat?state=track".into()));
        assert_eq!(of("add_to_queue", json!({ "uri": "spotify:track:1" })), ("POST", "queue?uri=spotify%3Atrack%3A1".into()));
        assert!(remote_call("activate", &json!({})).is_none());
    }

    #[test]
    fn urls_round_trip() {
        assert_eq!(encode("Björk & Co"), "Bj%C3%B6rk%20%26%20Co");
        assert_eq!(decode("Bj%C3%B6rk%20%26%20Co"), "Björk & Co");
        assert_eq!(decode("100%"), "100%");
    }

    #[test]
    fn callback_needs_the_right_state() {
        let ok = callback("GET /callback?code=abc&state=s1 HTTP/1.1", "s1");
        assert!(matches!(ok, Some(Ok(c)) if c == "abc"));
        assert!(callback("GET /callback?code=abc&state=wrong HTTP/1.1", "s1").is_none());
        assert!(callback("GET /favicon.ico HTTP/1.1", "s1").is_none());
        assert!(matches!(callback("GET /callback?error=access_denied&state=s1 HTTP/1.1", "s1"), Some(Err(_))));
    }

    #[test]
    fn a_break_is_kept_without_asking_again() {
        // No login either: if the break didn't come first, the answer would be `LoggedOut`.
        let api = Api::new("", "does-not-exist".into());
        assert!(api.break_left("GET /me").is_none());
        assert!(matches!(api.get("/me"), Err(Error::LoggedOut)));
        api.take_break("", 600);
        api.take_break("", 5);
        assert!(matches!(api.get("/me"), Err(Error::Slow(595..=600))), "a shorter break must not end a longer one");
    }

    /// Answers each request with the next text and returns how many came in.
    fn server(answers: Vec<&'static str>) -> (Api, Arc<AtomicU32>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut api = Api::new("x", "does-not-exist".into());
        api.base = format!("http://{}", listener.local_addr().unwrap());
        *api.token.lock().unwrap() = Some(Token { access: "x".into(), expires: Instant::now() + Duration::from_secs(60) });
        let count = Arc::new(AtomicU32::new(0));
        let seen = count.clone();
        thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                seen.fetch_add(1, Ordering::SeqCst);
                let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
                let _ = stream.write_all(format!("HTTP/1.1 {answer}").as_bytes());
            }
        });
        (api, count)
    }

    #[test]
    fn followed_artists_come_page_by_page() {
        let answer = |body: Value| -> &'static str {
            let body = body.to_string();
            format!("200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).leak()
        };
        let page = |name: &str, cursors: Value| {
            answer(json!({ "artists": { "items": [{ "uri": "spotify:artist:x", "name": name }], "cursors": cursors } }))
        };
        let (first, last) = (page("A", json!({ "after": "x" })), page("B", json!({})));
        let (api, count) = server(vec![first, last]);
        let all = api.followed().unwrap();
        assert_eq!(all.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn only_changed_details_are_sent() {
        let old = Details { name: "A".into(), about: String::new(), public: false };
        assert!(old.changes(&old).is_empty());
        let new = Details { name: "B".into(), ..old.clone() };
        assert_eq!(Value::Object(new.changes(&old)), json!({ "name": "B" }));
        assert_eq!(plain("Rock &amp; Roll &#x27;n&#x27; &lt;3 &amp;lt;"), "Rock & Roll 'n' <3 &lt;");
    }

    #[test]
    fn after_too_many_requests_it_stays_quiet() {
        let slow = "429 Too Many Requests\r\nRetry-After: 600\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (api, count) = server(vec![slow; 5]);
        for _ in 0..5 {
            assert!(matches!(api.get("/me"), Err(Error::Slow(590..=601))));
        }
        assert_eq!(count.load(Ordering::SeqCst), 1, "only the first request may reach Spotify");
    }

    #[test]
    fn a_used_up_quota_only_stops_its_own_kind() {
        let used_up = "429 Too Many Requests\r\nRetry-After: 54300\r\nContent-Length: 46\r\nConnection: close\r\n\r\n\
                       {\"error\":{\"reason\":\"QUOTA_EXCEEDED\",\"a\":1234}}";
        let fine = "200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"id\":\"a\"}";
        let (mut api, count) = server(vec![used_up, fine]);
        let dir = std::env::temp_dir().join(format!("neverhush-breaks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        api.file = dir.join("spotify.session");
        assert!(matches!(api.get("/playlists/a/items?limit=50"), Err(Error::Slow(54000..))));
        assert!(matches!(api.get("/playlists/b/items?limit=50"), Err(Error::Slow(54000..))));
        assert_eq!(api.my_name().unwrap(), "");
        assert_eq!(count.load(Ordering::SeqCst), 2);
        let restarted = Api::new("x", dir.join("spotify.session"));
        assert!(matches!(restarted.get("/playlists/c/items"), Err(Error::Slow(54000..))), "still known after a restart");
        assert_eq!(restarted.me(), "a");
        assert!(Api::new("y", dir.join("spotify.session")).break_left("GET /playlists/*/items").is_none());
        restarted.logout();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn requests_of_the_same_kind_belong_together() {
        assert_eq!(kind("GET", "/playlists/37i9/items?limit=50"), "GET /playlists/*/items");
        assert_eq!(kind("GET", "/me/playlists?limit=50"), "GET /me/playlists");
        assert_eq!(kind("GET", "/me/albums?offset=50"), "GET /me/albums");
        assert_eq!(kind("GET", "/artists/x"), "GET /artists/*");
        assert_ne!(kind("PUT", "/me/library?uris=a"), kind("DELETE", "/me/library?uris=a"));
    }

    #[test]
    fn a_short_break_goes_unnoticed() {
        let slow = "429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let fine = "200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"id\":\"a\"}";
        let (api, count) = server(vec![slow, fine]);
        assert_eq!(api.get("/me").unwrap()["id"], "a");
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn picks_sensible_cover_sizes() {
        let c = covers(&json!([
            { "url": "640", "width": 640 }, { "url": "300", "width": 300 }, { "url": "64", "width": 64 }
        ]));
        assert_eq!((c.mid.as_str(), c.large.as_str()), ("300", "640"));
        assert_eq!(covers(&json!([{ "url": "x", "width": null }])).mid, "x");
        assert_eq!(covers(&json!([{ "url": "small", "width": 64 }])).mid, "small");
        assert_eq!(covers(&Value::Null), Covers::default());
    }

    #[test]
    fn reads_songs_from_every_kind_of_list() {
        let song = json!({ "uri": "spotify:track:1", "name": "Salt", "duration_ms": 1000,
                           "artists": [{ "name": "Heath" }], "album": { "name": "A", "images": [] } });
        for entry in [json!({ "item": song }), json!({ "track": song }), song.clone()] {
            assert_eq!(track(inner(&entry)).title, "Salt");
        }
    }

    /// Queries the real account, changes nothing. Run: `cargo test live -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a login and internet"]
    fn live_library() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".soloist");
        let api = Api::new(&config::Settings::load(&dir).client_id, dir.join("spotify.session"));
        let lists = api.playlists();
        println!("Playlists: {:?}", lists.as_ref().map(Vec::len));
        for p in lists.iter().flatten().take(6) {
            println!("  songs readable: {:?}", api.tracks(&p.uri, 0).map(|t| (t.0.len(), t.1)));
        }
        println!("Likes: {:?}", api.tracks("spotify:likes:me", 0).map(|t| (t.0.len(), t.1)));
        println!("Recent: {:?}", api.recent().map(|t| t.len()));
        println!("Oft: {:?}", api.top_tracks().map(|t| t.len()));
        println!("Albums: {:?}", api.saved_albums().map(|t| t.len()));
        let found = api.search("Edwin Rosen");
        println!("Search: {:?}", found.map(|f| (f.tracks.len(), f.albums.len(), f.artists.len(), f.playlists.len())));
        let artist = api.find_artist("Edwin Rosen").and_then(|a| api.artist(&a.uri));
        println!("Artist: {:?}", artist.map(|p| (p.songs.len(), p.albums.len(), p.singles.len())));
        println!("User: {:?}", api.user("spotify:user:spotify", "Spotify").map(|p| p.playlists.len()));
        println!("Like status: {:?}", api.is_liked("spotify:track:05FN4XjxvZLo4qwmQC7yxh"));
        println!("Device found: {:?}", api.device_id("Neverhush").map(|_| true));
    }

    #[test]
    fn playlist_shows_its_size() {
        assert_eq!(playlist(&json!({ "name": "x", "items": { "total": 48 } }), "").subtitle, "48 songs");
        assert_eq!(playlist(&json!({ "name": "x", "items": { "total": 1 } }), "").subtitle, "1 song");
    }
}
