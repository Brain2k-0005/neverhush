//! Starts Spotify's Soloist as a background process and talks to it over WebSocket.

use crate::audio;
use crate::config::Sound;
use crate::lang::{fill, tr};
use crate::model::{Covers, Person, Track};
use crate::rows::DJ_COVER;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

#[cfg_attr(windows, path = "soloist/windows.rs")]
#[cfg_attr(unix, path = "soloist/unix.rs")]
mod system;
#[cfg(windows)]
mod beacon;
pub use system::{SIGNED, stop};
use system::{EXE, Leash, URL, quiet};

const EXIT_EXPIRED: i32 = 10;
/// Soloist expires 90 days after its build, it gets renewed before that.
const REFRESH_AFTER: Duration = Duration::from_secs(75 * 86_400);
pub const DEVICE: &str = "Neverhush";

#[derive(Debug, Clone)]
pub enum Event {
    Auth { logged_in: bool },
    Playing(PlayState),
    Status(String),
    Track(Track),
    Context { uri: String, name: String },
    Position { ms: u64, speed: f32 },
    Volume(u8),
    Active(bool),
    Options { shuffle: bool, repeat: String },
    Queue(Vec<Track>),
    /// Soloist rejected a command.
    Rejected(String),
    /// Soloist is downloading, progress in percent.
    Loading(u8),
    KeySaved(Result<(), String>),
    /// Soloist is not running, with the reason for display.
    Down(Trouble),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// Waiting for consent to download.
    NotInstalled,
    NeedsKey,
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct PlayState {
    pub status: String,
    pub track: Track,
    pub context: String,
    pub context_name: String,
    pub position_ms: u64,
    pub speed: f32,
    pub volume: u8,
    pub active: bool,
    pub shuffle: bool,
    pub repeat: String,
    /// low, normal, high, very_high or lossless, otherwise empty or unknown.
    pub quality: String,
    /// Only known for lossless, otherwise 0.
    pub bits: u8,
}

type Socket = WebSocket<TcpStream>;

#[derive(Clone, Default)]
pub struct Remote {
    socket: Arc<Mutex<Option<Socket>>>,
    wishes: Arc<(Mutex<Wishes>, Condvar)>,
}

/// What the supervisor thread should do next.
#[derive(Default)]
struct Wishes {
    sound: Sound,
    install: bool,
    key: Option<String>,
    /// Don't wait any longer, restart immediately.
    restart: bool,
}

impl Remote {
    /// Sends a command. Without a connection it is dropped, the UI shows that via `Down`.
    pub fn send(&self, command: &str, args: Value) {
        let mut msg = json!({ "type": "command", "command": command });
        if let (Some(m), Value::Object(a)) = (msg.as_object_mut(), args) {
            m.extend(a);
        }
        if let Some(ws) = self.socket.lock().unwrap().as_mut() {
            let _ = ws.send(Message::text(msg.to_string()));
        }
    }

    /// The user agrees to Soloist being downloaded from Spotify.
    pub fn install(&self) {
        self.wish(|w| w.install = true);
    }

    /// Saves the Soloist key and restarts Soloist with it.
    pub fn set_key(&self, key: String) {
        self.wish(|w| w.key = Some(key));
        self.hang_up();
    }

    /// Restarts Soloist with a different output device or different volume normalization.
    pub fn set_sound(&self, sound: Sound) {
        self.wish(|w| w.sound = sound);
        self.hang_up();
    }

    /// Only for the next start, in case Soloist updates itself or crashes.
    pub fn note_volume(&self, volume: u8) {
        self.wishes.0.lock().unwrap().sound.volume = Some(volume);
    }

    fn hang_up(&self) {
        // Dropping the connection wakes the supervisor thread, if Soloist is currently running.
        if let Some(ws) = self.socket.lock().unwrap().as_ref() {
            let _ = ws.get_ref().shutdown(std::net::Shutdown::Both);
        }
    }

    fn wish(&self, change: impl FnOnce(&mut Wishes)) {
        let mut w = self.wishes.0.lock().unwrap();
        change(&mut w);
        w.restart = true;
        self.wishes.1.notify_all();
    }

    /// Waits at most this long, a new request ends the wait.
    fn nap(&self, longest: Duration) {
        let w = self.wishes.0.lock().unwrap();
        let (mut w, _) = self.wishes.1.wait_timeout_while(w, longest, |w| !w.restart).unwrap();
        w.restart = false;
    }

    pub fn cmd(&self, command: &str) {
        self.send(command, json!({}));
    }

    pub fn set_repeat(&self, mode: &str) {
        let (first, second) = match mode {
            "track" => (("set_repeat_context", false), ("set_repeat_track", true)),
            "context" => (("set_repeat_track", false), ("set_repeat_context", true)),
            _ => (("set_repeat_track", false), ("set_repeat_context", false)),
        };
        for (name, on) in [first, second] {
            self.send(name, json!({ "enabled": on }));
        }
    }
}

pub fn start(dir: PathBuf, sound: Sound, report: impl Fn(Event) + Send + 'static) -> Remote {
    let remote = Remote::default();
    remote.wishes.0.lock().unwrap().sound = sound;
    let shared = remote.clone();
    thread::Builder::new()
        .name("soloist".into())
        .spawn(move || supervise(&dir, &shared, &report))
        .expect("start the Soloist thread");
    remote
}

fn supervise(dir: &Path, remote: &Remote, report: &impl Fn(Event)) {
    let exe = dir.join("bin").join(EXE);
    let leash = Leash::new(&exe);
    let mut wait = Duration::from_secs(2);
    // Without a signature nothing is renewed silently, only once the old version has expired and the user agrees.
    let mut update = SIGNED && exe.is_file() && is_old(&exe);
    let mut expired = false;
    loop {
        if !exe.is_file() || expired {
            // Without consent in the setup wizard nothing is downloaded.
            if !remote.wishes.0.lock().unwrap().install {
                report(Event::Down(Trouble::NotInstalled));
                remote.nap(Duration::MAX);
                continue;
            }
            update = true;
        }
        if update {
            report(Event::Loading(0));
            if let Err(e) = install(dir, report)
                && !exe.is_file()
            {
                remote.wishes.0.lock().unwrap().install = false;
                report(Event::Down(Trouble::Failed(fill("Soloist could not be downloaded: {}.", &[&e]))));
                remote.nap(Duration::MAX);
                continue;
            }
            update = false;
            expired = false;
            if !SIGNED {
                remote.wishes.0.lock().unwrap().install = false;
            }
        }
        let key = remote.wishes.0.lock().unwrap().key.take();
        if let Some(key) = key {
            report(Event::KeySaved(save_key(dir, &exe, &key)));
        }
        let started = Instant::now();
        let end = match launch(dir, &exe, &sound_args(remote), &leash) {
            Ok((mut child, port)) => {
                let end = talk(dir, &mut child, port, remote, report);
                *remote.socket.lock().unwrap() = None;
                let _ = child.kill();
                let _ = child.wait();
                end
            }
            Err(e) => End::Failed(fill("Soloist doesn't start: {}", &[&e])),
        };
        if remote.wishes.0.lock().unwrap().restart {
            remote.nap(Duration::ZERO);
            continue;
        }
        match end {
            End::Expired => {
                update = true;
                expired = !SIGNED;
                if expired {
                    // An earlier click doesn't count for the new version.
                    remote.wishes.0.lock().unwrap().install = false;
                }
            }
            End::Failed(why) => {
                let log = std::fs::read_to_string(dir.join("soloist.log")).unwrap_or_default();
                let trouble = if log.contains("setup-api-key") { Trouble::NeedsKey } else { Trouble::Failed(why) };
                report(Event::Down(trouble));
            }
        }
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(2);
        }
        remote.nap(wait);
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

enum End {
    Expired,
    Failed(String),
}

/// Passes the key via standard input, so it doesn't show up in any process list.
fn save_key(dir: &Path, exe: &Path, key: &str) -> Result<(), String> {
    let run = || -> std::io::Result<bool> {
        let mut child = quiet(&mut Command::new(exe))
            .arg("setup-api-key")
            .arg("--data-dir")
            .arg(dir.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut input) = child.stdin.take() {
            writeln!(input, "{key}")?;
        }
        Ok(child.wait()?.success())
    };
    match run() {
        Ok(true) => Ok(()),
        Ok(false) => Err(tr("Soloist doesn't accept this key.").into()),
        Err(e) => Err(fill("The key could not be saved: {}", &[&e])),
    }
}

fn sound_args(remote: &Remote) -> Vec<String> {
    let sound = remote.wishes.0.lock().unwrap().sound.clone();
    // An unplugged headset must not leave Soloist silent, in that case the Windows device applies.
    let output = sound.output.filter(|id| audio::outputs().iter().any(|o| o.0 == *id));
    let mut args = args_for(output, &sound.loudness, sound.volume);
    if sound.exclusive {
        args.push("--exclusive".into());
    }
    args
}

fn args_for(output: Option<String>, loudness: &str, volume: Option<u8>) -> Vec<String> {
    let loudness = if matches!(loudness, "off" | "quiet" | "loud") { loudness } else { "normal" };
    let mut args = vec!["--volume-normalization".to_string(), loudness.into()];
    if let Some(volume) = volume {
        args.extend(["--initial-volume".into(), volume.min(100).to_string()]);
    }
    if let Some(id) = output {
        args.extend(["--audio-device".into(), id]);
    }
    args
}

fn launch(dir: &Path, exe: &Path, sound: &[String], leash: &Leash) -> std::io::Result<(Child, u16)> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let log = File::create(dir.join("soloist.log"))?;
    let child = quiet(&mut Command::new(exe))
        .args(["--device-name", DEVICE, "--cache-size", "500"])
        .arg("--data-dir")
        .arg(dir.join("data"))
        .arg("--cache-dir")
        .arg(dir.join("cache"))
        .args(["--ws", &format!("127.0.0.1:{port}")])
        .args(sound)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    leash.hold(&child);
    Ok((child, port))
}

#[cfg_attr(unix, allow(unused_variables))]
fn talk(dir: &Path, child: &mut Child, port: u16, remote: &Remote, report: &impl Fn(Event)) -> End {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut ws = loop {
        if let Ok(Some(status)) = child.try_wait() {
            return ended(status.code());
        }
        if let Ok(ws) = connect(port) {
            break ws;
        }
        if Instant::now() > deadline {
            return End::Failed(tr("Soloist is not responding.").into());
        }
        thread::sleep(Duration::from_millis(100));
    };
    if let Ok(stream) = ws.get_ref().try_clone() {
        *remote.socket.lock().unwrap() = Some(WebSocket::from_raw_socket(stream, Role::Client, None));
    }
    if remote.wishes.0.lock().unwrap().restart {
        return End::Failed(String::new());
    }
    // Only kept, dropping it ends the announcement.
    #[cfg(windows)]
    let mut _beacon = None;
    loop {
        match ws.read() {
            Ok(Message::Text(text)) => {
                if let Some(event) = serde_json::from_str(&text).ok().and_then(|v| parse(&v)) {
                    #[cfg(windows)]
                    if let Event::Auth { logged_in } = event {
                        _beacon = (!logged_in).then(|| beacon::Beacon::new(child.id(), dir.join("data")));
                    }
                    report(event);
                }
            }
            Ok(_) => {}
            Err(_) => {
                thread::sleep(Duration::from_millis(300));
                return ended(child.try_wait().ok().flatten().and_then(|s| s.code()));
            }
        }
    }
}

fn connect(port: u16) -> Result<Socket, Box<dyn std::error::Error>> {
    let stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_nodelay(true)?;
    Ok(tungstenite::client(format!("ws://127.0.0.1:{port}"), stream)?.0)
}

fn ended(code: Option<i32>) -> End {
    match code {
        Some(EXIT_EXPIRED) => End::Expired,
        Some(c) => End::Failed(fill("Soloist was closed (code {}).", &[&c])),
        None => End::Failed(tr("The connection to Soloist was lost.").into()),
    }
}

fn is_old(exe: &Path) -> bool {
    let modified = exe.metadata().and_then(|m| m.modified());
    modified.is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age > REFRESH_AFTER))
}

/// Downloads Soloist directly from Spotify and only swaps it in if the signature checks out.
fn install(dir: &Path, report: &impl Fn(Event)) -> Result<(), Box<dyn std::error::Error>> {
    let mut response = ureq::get(URL).call()?;
    let size = response.body().content_length().unwrap_or(0);
    let mut reader = response.body_mut().as_reader();
    let (mut zip, mut part, mut shown) = (Vec::new(), vec![0; 64 * 1024], 0);
    loop {
        let n = reader.read(&mut part)?;
        if n == 0 {
            break;
        }
        zip.extend_from_slice(&part[..n]);
        let percent = (zip.len() as u64 * 100).checked_div(size).unwrap_or(0).min(100) as u8;
        if percent != shown {
            shown = percent;
            report(Event::Loading(percent));
        }
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    let fresh = bin.join(format!("neu-{EXE}"));
    system::unpack(zip, &fresh)?;
    if SIGNED && !system::from_spotify(&fresh) {
        std::fs::remove_file(&fresh)?;
        return Err(tr("the signature is not from Spotify").into());
    }
    std::fs::rename(fresh, bin.join(EXE))?;
    Ok(())
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn name(entity: &Value) -> String {
    text(&entity["decorations"]["identity"]["name"])
}

/// What Spotify's DJ says between the songs.
fn is_speech(e: &Value) -> bool {
    e["uri"].as_str().is_some_and(|uri| uri.starts_with("spotify:media:"))
}

pub fn track(e: &Value) -> Track {
    if is_speech(e) {
        // Comes with a title like "Welcome" and nothing else.
        let covers = Covers { mid: DJ_COVER.into(), large: DJ_COVER.into() };
        return Track { uri: text(&e["uri"]), title: "DJ".into(), artist: "Spotify".into(), covers, ..Default::default() };
    }
    let d = &e["decorations"];
    let cover = |size: &str| {
        let list = d["visual_identity"]["cover"].as_array();
        list.and_then(|l| l.iter().find(|c| c["size"] == size)).map(|c| text(&c["url"])).unwrap_or_default()
    };
    let by: Vec<_> = d["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| Person { uri: text(&c["entity"]["uri"]), name: name(&c["entity"]) })
        .filter(|p| !p.name.is_empty())
        .collect();
    Track {
        uri: text(&e["uri"]),
        title: name(e),
        artist: by.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "),
        by,
        album: name(&d["parent"]["entity"]),
        album_uri: text(&d["parent"]["entity"]["uri"]),
        duration_ms: d["playback"]["duration_ms"].as_u64().unwrap_or(0),
        covers: Covers { mid: cover("default"), large: cover("large") },
        explicit: d["playback"]["content_ratings"].as_array().is_some_and(|r| r.iter().any(|v| v == "explicit")),
    }
}

fn position(p: &Value) -> (u64, f32) {
    let at = p["position_ms"].as_u64().unwrap_or(0);
    let speed = p["speed"].as_f64().unwrap_or(0.0) as f32;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let passed = now.saturating_sub(p["timestamp_ms"].as_u64().unwrap_or(now));
    (at + (passed as f32 * speed) as u64, speed)
}

fn parse(v: &Value) -> Option<Event> {
    let volume = || v["volume"].as_u64().unwrap_or(0).min(100) as u8;
    let active = || v["is_active"].as_bool().unwrap_or(false);
    let options = |o: &Value| (o["shuffle"].as_bool().unwrap_or(false), text(&o["repeat"]));
    Some(match v["type"].as_str()? {
        "auth_state" => Event::Auth { logged_in: v["logged_in"].as_bool()? },
        "playback_state" => {
            let (position_ms, speed) = position(&v["position"]);
            let (shuffle, repeat) = options(&v["options"]);
            Event::Playing(PlayState {
                status: text(&v["status"]),
                track: track(&v["item"]),
                context: text(&v["context"]["uri"]),
                context_name: name(&v["context"]),
                position_ms,
                speed,
                volume: volume(),
                active: active(),
                shuffle,
                repeat,
                quality: text(&v["audio_quality"]["tier"]),
                bits: v["audio_quality"]["source_bit_depth"].as_u64().and_then(|b| b.try_into().ok()).unwrap_or(0),
            })
        }
        "track_changed" => Event::Track(track(&v["item"])),
        "playback_changed" => Event::Status(text(&v["status"])),
        "volume_changed" => Event::Volume(volume()),
        "device_changed" => Event::Active(active()),
        "context_changed" => Event::Context { uri: text(&v["context"]["uri"]), name: name(&v["context"]) },
        "options_changed" => {
            let (shuffle, repeat) = options(&v["options"]);
            Event::Options { shuffle, repeat }
        }
        "position_sync" => {
            let (ms, speed) = position(&v["position"]);
            Event::Position { ms, speed }
        }
        "queue_changed" => Event::Queue(v["upcoming"].as_array()?.iter().map(|q| &q["item"]).filter(|e| !is_speech(e)).map(track).collect()),
        "error" => Event::Rejected(text(&v["message"])),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_settings_become_arguments() {
        assert_eq!(args_for(None, "nonsense", None), ["--volume-normalization", "normal"]);
        let all = args_for(Some("{0.0.0}.{x}".into()), "off", Some(120));
        let wanted = ["--volume-normalization", "off", "--initial-volume", "100", "--audio-device", "{0.0.0}.{x}"];
        assert_eq!(all, wanted);
    }

    #[test]
    fn what_the_dj_says_is_not_a_song() {
        let speech = json!({ "uri": "spotify:media:1", "decorations": { "identity": { "name": "Welcome" } } });
        let t = track(&speech);
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.covers.mid.as_str()), ("DJ", "Spotify", DJ_COVER));
        let queue = json!({ "type": "queue_changed", "upcoming": [{ "item": speech }, { "item": song() }] });
        let Some(Event::Queue(next)) = parse(&queue) else { panic!() };
        assert_eq!(next.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), ["spotify:track:1"]);
    }

    fn song() -> Value {
        json!({
            "uri": "spotify:track:1", "entity_type": "track",
            "decorations": {
                "identity": { "name": "Night Air" },
                "visual_identity": { "cover": [
                    { "url": "https://a/64", "size": "small" },
                    { "url": "https://a/300", "size": "default" },
                    { "url": "https://a/640", "size": "large" }
                ]},
                "parent": { "entity": { "uri": "spotify:album:9", "decorations": { "identity": { "name": "Album" } } } },
                "creators": [
                    { "entity": { "uri": "spotify:artist:1", "decorations": { "identity": { "name": "One" } } } },
                    { "entity": { "decorations": { "identity": { "name": "Two" } } } }
                ],
                "playback": { "duration_ms": 189011, "content_ratings": ["explicit"] }
            }
        })
    }

    #[test]
    fn reads_a_full_song() {
        let t = track(&song());
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.album.as_str()), ("Night Air", "One, Two", "Album"));
        assert_eq!((t.duration_ms, t.covers.mid.as_str()), (189011, "https://a/300"));
        assert_eq!((t.by.len(), t.by[0].uri.as_str()), (2, "spotify:artist:1"));
        assert!(t.explicit);
    }

    #[test]
    fn survives_songs_without_details() {
        let t = track(&json!({ "uri": "spotify:track:2", "decorations": {} }));
        assert_eq!(t.uri, "spotify:track:2");
        assert!(t.title.is_empty() && t.covers.mid.is_empty() && !t.explicit);
    }

    #[test]
    fn reads_playback_state() {
        let v = json!({
            "type": "playback_state", "status": "playing", "item": song(), "volume": 42, "is_active": true,
            "context": { "uri": "spotify:playlist:7", "decorations": { "identity": { "name": "Liked Songs" } } },
            "position": { "position_ms": 5000, "timestamp_ms": 0, "speed": 0 },
            "options": { "shuffle": true, "repeat": "context" },
            "audio_quality": { "tier": "lossless", "source_bit_depth": 24 }
        });
        let Some(Event::Playing(s)) = parse(&v) else { panic!("wrong event") };
        assert_eq!((s.quality.as_str(), s.bits), ("lossless", 24));
        assert_eq!((s.volume, s.position_ms, s.active, s.shuffle), (42, 5000, true, true));
        assert_eq!((s.repeat.as_str(), s.context.as_str()), ("context", "spotify:playlist:7"));
    }

    #[test]
    fn only_spotifys_signature_is_accepted() {
        // Signed by Microsoft, so valid, but from the wrong publisher.
        assert!(!system::from_spotify(Path::new(r"C:\Windows\explorer.exe")));
        assert!(!system::from_spotify(Path::new("does-not-exist.exe")));
        let soloist = Path::new(env!("CARGO_MANIFEST_DIR")).join(r".soloist\bin\soloist.exe");
        if soloist.is_file() {
            assert!(system::from_spotify(&soloist));
        }
    }

    #[test]
    fn ignores_unknown_events() {
        assert!(parse(&json!({ "type": "etwas_neues" })).is_none());
        assert!(parse(&json!({})).is_none());
    }

    #[test]
    #[ignore = "downloads Soloist from Spotify"]
    fn soloist_can_be_fetched_and_started() {
        let dir = std::env::temp_dir().join(format!("neverhush-laden-{}", std::process::id()));
        install(&dir, &|_| {}).unwrap();
        let exe = dir.join("bin").join(EXE);
        let out = quiet(&mut Command::new(&exe)).arg("--help").output().unwrap();
        println!("{}\n{}{}", out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
