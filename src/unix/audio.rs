//! Audio on Mac and Linux, with the same calls as `src/audio.rs` on Windows.
//!
//! There is no per-app mixer here that Neverhush could control. So fading in and out goes through Soloist's volume,
//! while the slider in the UI stays put.

use crate::soloist::Remote;
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

pub const PLAYER: &str = "soloist";
const INTERVAL: Duration = Duration::from_millis(if cfg!(target_os = "linux") { 1000 } else { 500 });

static REMOTE: OnceLock<Remote> = OnceLock::new();
/// What the user has set, even while it is currently quieter.
static CHOSEN: AtomicU8 = AtomicU8::new(100);
static FADING: AtomicBool = AtomicBool::new(false);
static FADE: Mutex<()> = Mutex::new(());
/// Counts up whenever a long fade-out should be cancelled.
static LULLABY: AtomicU32 = AtomicU32::new(0);

pub fn connect(remote: Remote) {
    let _ = REMOTE.set(remote);
}

/// Remembers the volume the user chose.
pub fn note_volume(volume: u8) {
    CHOSEN.store(volume, Ordering::Relaxed);
}

/// Soloist reports every intermediate step while fading. None of that should show in the UI.
pub fn true_volume(reported: u8) -> u8 {
    if !FADING.load(Ordering::Relaxed) {
        note_volume(reported);
    }
    CHOSEN.load(Ordering::Relaxed)
}

/// Sets a fraction of the chosen volume, 1 is normal.
fn set_level(level: f32, last: &mut Option<u8>) {
    let volume = share(CHOSEN.load(Ordering::Relaxed), level);
    if *last != Some(volume)
        && let Some(remote) = REMOTE.get()
    {
        remote.send("set_volume", json!({ "volume": volume }));
        *last = Some(volume);
    }
}

fn share(chosen: u8, level: f32) -> u8 {
    (f32::from(chosen) * level.clamp(0.0, 1.0)).round() as u8
}

/// Performs a fade-in or fade-out and then restores the chosen volume.
fn fade(steps: impl FnOnce(&mut Option<u8>) + Send + 'static) {
    thread::spawn(move || {
        let _one = FADE.lock();
        FADING.store(true, Ordering::Relaxed);
        let mut last = None;
        steps(&mut last);
        set_level(1.0, &mut last);
        // Soloist's reports about the last steps are still to come.
        thread::sleep(Duration::from_millis(400));
        FADING.store(false, Ordering::Relaxed);
    });
}

fn ramp(last: &mut Option<u8>, up: bool, time: Duration) {
    const STEPS: u32 = 30;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        // Squared, because the ear doesn't hear volume linearly.
        set_level(if up { t * t } else { (1.0 - t) * (1.0 - t) }, last);
        thread::sleep(time / STEPS);
    }
}

/// Fades the music out, calls `pause` and restores the volume.
pub fn fade_out(pause: impl FnOnce() + Send + 'static) {
    fade(move |last| {
        ramp(last, false, Duration::from_millis(1200));
        pause();
        thread::sleep(Duration::from_millis(500));
    });
}

/// Starts the music with `play` and fades it in.
pub fn fade_in(play: impl FnOnce() + Send + 'static) {
    fade(move |last| {
        set_level(0.0, last);
        play();
        thread::sleep(Duration::from_millis(250));
        ramp(last, true, Duration::from_millis(2500));
    });
}

/// Fades out very slowly over `time` and then calls `pause`. After `stop_lullaby` it's loud again immediately.
pub fn lullaby(time: Duration, pause: impl FnOnce() + Send + 'static) {
    let mine = LULLABY.load(Ordering::Relaxed);
    fade(move |last| {
        let start = Instant::now();
        while start.elapsed() < time {
            let left = 1.0 - start.elapsed().as_secs_f32() / time.as_secs_f32();
            set_level(left * left, last);
            thread::sleep(Duration::from_millis(50));
            if LULLABY.load(Ordering::Relaxed) != mine {
                return;
            }
        }
        set_level(0.0, last);
        pause();
        thread::sleep(Duration::from_millis(900));
    });
}

pub fn stop_lullaby() {
    LULLABY.fetch_add(1, Ordering::Relaxed);
}

/// Names in the volume mixer and stuck volume levels only exist on Windows.
pub fn label_player() {}
pub fn repair_volume() {}

/// Asks PipeWire or PulseAudio. If `pactl` is missing, the answer stays empty.
fn pactl(what: &[&str]) -> Value {
    let out = Command::new("pactl").args(["-f", "json"]).args(what).stderr(Stdio::null()).output();
    out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default()
}

/// Connected output devices, each with ID and name. On the Mac, the system's device always applies.
pub fn outputs() -> Vec<(String, String)> {
    // Only with PipeWire can a device be selected for Soloist.
    if !cfg!(target_os = "linux") || !pactl(&["info"])["server_name"].as_str().is_some_and(|n| n.contains("PipeWire")) {
        return Vec::new();
    }
    sinks(&pactl(&["list", "sinks"]))
}

fn sinks(list: &Value) -> Vec<(String, String)> {
    let one = |s: &Value| Some((s["name"].as_str()?.to_string(), s["description"].as_str()?.to_string()));
    list.as_array().into_iter().flatten().filter_map(one).collect()
}

/// Programs that are currently outputting audio, each once.
fn audible(list: &Value) -> Vec<String> {
    let mut apps = Vec::new();
    for s in list.as_array().into_iter().flatten() {
        let p = &s["properties"];
        let name = p["application.process.binary"].as_str().or(p["application.name"].as_str());
        let quiet = s["corked"].as_bool() == Some(true) || s["mute"].as_bool() == Some(true);
        if let Some(name) = name.filter(|_| !quiet).map(str::to_lowercase)
            && !apps.contains(&name)
        {
            apps.push(name);
        }
    }
    apps
}

/// Listens in the background while Permaplay is on, and otherwise sleeps completely.
pub struct Listener {
    on: Arc<AtomicBool>,
    thread: Thread,
}

impl Listener {
    /// On the Mac, the system doesn't say which program is making sound. The report is always empty there, Permaplay
    /// still needs it as its clock.
    pub fn start(report: impl Fn(Vec<String>) + Send + 'static) -> Self {
        let on = Arc::new(AtomicBool::new(false));
        let flag = on.clone();
        let handle = thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                loop {
                    if !flag.load(Ordering::Relaxed) {
                        thread::park();
                        continue;
                    }
                    let linux = cfg!(target_os = "linux");
                    report(if linux { audible(&pactl(&["list", "sink-inputs"])) } else { Vec::new() });
                    thread::park_timeout(INTERVAL);
                }
            })
            .expect("start the audio thread");
        Self { on, thread: handle.thread().clone() }
    }

    pub fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
        self.thread.unpark();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sounding_programs_count() {
        let list = json!([
            { "corked": false, "mute": false, "properties": { "application.name": "Firefox", "application.process.binary": "firefox" } },
            { "corked": false, "mute": false, "properties": { "application.name": "Firefox", "application.process.binary": "firefox" } },
            { "corked": true, "mute": false, "properties": { "application.name": "mpv" } },
            { "corked": false, "mute": true, "properties": { "application.name": "Discord" } },
            { "corked": false, "mute": false, "properties": { "application.name": "Game" } }
        ]);
        assert_eq!(audible(&list), ["firefox", "game"]);
        assert!(audible(&Value::Null).is_empty());
    }

    #[test]
    fn outputs_have_an_id_and_a_name() {
        let list = json!([{ "name": "alsa_output.usb", "description": "Headphones" }, { "name": "broken" }]);
        assert_eq!(sinks(&list), [("alsa_output.usb".to_string(), "Headphones".to_string())]);
    }

    #[test]
    fn fading_never_changes_the_chosen_volume() {
        assert_eq!((share(80, 1.0), share(80, 0.5), share(80, 0.0), share(80, 7.0)), (80, 40, 0, 80));
        note_volume(80);
        FADING.store(true, Ordering::Relaxed);
        assert_eq!(true_volume(12), 80);
        FADING.store(false, Ordering::Relaxed);
        assert_eq!(true_volume(55), 55);
    }
}
