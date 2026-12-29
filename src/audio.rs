//! Listens to the Windows audio sessions: which program is making sound right now?
//! Also the smooth fading in and out of our own music.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, Interface, PWSTR, Result};

pub const PLAYER: &str = "soloist";

/// Here Neverhush sets the volume in the Windows mixer, Soloist is not affected.
/// Only Mac and Linux need Soloist itself for this, see `src/unix/audio.rs`.
pub fn connect(_: crate::soloist::Remote) {}
pub fn note_volume(_: u8) {}
pub fn true_volume(reported: u8) -> u8 {
    reported
}

/// Below this it is practically inaudible (-50 dB).
const AUDIBLE: f32 = 0.003;
const INTERVAL: Duration = Duration::from_millis(500);

struct Session {
    app: String,
    control: IAudioSessionControl2,
}

struct Mixer {
    devices: IMMDeviceEnumerator,
    /// `None` stands for Windows services.
    names: HashMap<u32, Option<String>>,
}

impl Mixer {
    fn new() -> Result<Self> {
        // SAFETY: COM is initialized for this thread before the first object is created.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            Ok(Self { devices, names: HashMap::new() })
        }
    }

    /// All audio sessions on all active output devices, without Windows system sounds and services.
    /// Services make no music themselves, they only pass on the sound of other programs.
    fn sessions(&mut self) -> Result<Vec<Session>> {
        let mut found = Vec::new();
        // SAFETY: pure COM calls on valid interfaces.
        unsafe {
            let list = self.devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for d in 0..list.GetCount()? {
                let Ok(manager) = list.Item(d)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let sessions = manager.GetSessionEnumerator()?;
                for i in 0..sessions.GetCount()? {
                    let Ok(control) = sessions.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else {
                        continue;
                    };
                    let pid = control.GetProcessId().unwrap_or(0);
                    if pid == 0 || control.IsSystemSoundsSession() == S_OK {
                        continue;
                    }
                    let app = self.names.entry(pid).or_insert_with(|| {
                        Some(process_name(pid)).filter(|name| !is_service(name, session_of(pid)))
                    });
                    let Some(app) = app.clone() else { continue };
                    found.push(Session { app, control });
                }
            }
        }
        Ok(found)
    }

    fn outputs(&self) -> Result<Vec<(String, String)>> {
        let mut found = Vec::new();
        // SAFETY: pure COM calls. The ID belongs to us and is freed after copying.
        unsafe {
            let list = self.devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for d in 0..list.GetCount()? {
                let device = list.Item(d)?;
                let raw = device.GetId()?;
                let id = raw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(raw.0 as _));
                let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                found.push((id, name));
            }
        }
        Ok(found)
    }

    /// Programs that are currently audible, each one once.
    fn audible(&mut self) -> Result<Vec<String>> {
        let mut apps = Vec::new();
        for s in self.sessions()? {
            // SAFETY: pure COM queries on a valid session.
            let loud = unsafe {
                s.control.cast::<IAudioMeterInformation>()?.GetPeakValue().unwrap_or(0.0) > AUDIBLE
                    && s.control.cast::<ISimpleAudioVolume>().is_ok_and(|v| {
                        v.GetMasterVolume().unwrap_or(1.0) > 0.01 && !v.GetMute().is_ok_and(|m| m.as_bool())
                    })
            };
            if loud && !apps.contains(&s.app) {
                apps.push(s.app);
            }
        }
        if self.names.len() > 200 {
            self.names.clear();
        }
        Ok(apps)
    }

    fn player_volume(&mut self) -> Vec<ISimpleAudioVolume> {
        self.sessions()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.app == PLAYER)
            .filter_map(|s| s.control.cast().ok())
            .collect()
    }
}

/// Connected output devices, each with ID and name.
pub fn outputs() -> Vec<(String, String)> {
    // This keeps COM confined to a thread of its own.
    thread::spawn(|| Mixer::new().and_then(|m| m.outputs()).unwrap_or_default()).join().unwrap_or_default()
}

/// Session 0 belongs to the services, the user's programs always run in a different one.
/// `svchost` also runs services in the user's session.
fn is_service(name: &str, session: Option<u32>) -> bool {
    session == Some(0) || name == "svchost"
}

fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: Windows writes exactly one value into `session`.
    unsafe { ProcessIdToSessionId(pid, &mut session) }.is_ok().then_some(session)
}

fn process_name(pid: u32) -> String {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buffer and length match, the handle is closed again.
    let ok = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).is_ok_and(|h| {
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(h);
            ok
        })
    };
    if !ok {
        return format!("process {pid}");
    }
    app_name(&String::from_utf16_lossy(&buf[..len as usize]))
}

fn app_name(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path).to_lowercase();
    file.strip_suffix(".exe").unwrap_or(&file).to_string()
}

/// Listens in the background while Permaplay is on, and otherwise sleeps completely.
pub struct Listener {
    on: Arc<AtomicBool>,
    thread: Thread,
}

impl Listener {
    pub fn start(report: impl Fn(Vec<String>) + Send + 'static) -> Self {
        let on = Arc::new(AtomicBool::new(false));
        let flag = on.clone();
        let handle = thread::Builder::new()
            .name("audio".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let Ok(mut mixer) = Mixer::new() else { return };
                loop {
                    if !flag.load(Ordering::Relaxed) {
                        thread::park();
                        continue;
                    }
                    // When the output device changes, a query may fail now and then; the next one counts.
                    if let Ok(apps) = mixer.audible() {
                        report(apps);
                    }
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

/// Volume in the Windows mixer to return to after fading out.
static NORMAL: Mutex<f32> = Mutex::new(1.0);
static FADE: Mutex<()> = Mutex::new(());

fn ramp(volumes: &[ISimpleAudioVolume], from: f32, to: f32, time: Duration) {
    const STEPS: u32 = 40;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        // Squared, because the ear doesn't hear loudness linearly.
        let level = if to > from { from + (to - from) * t * t } else { to + (from - to) * (1.0 - t) * (1.0 - t) };
        set_level(volumes, level);
        thread::sleep(time / STEPS);
    }
}

fn set_level(volumes: &[ISimpleAudioVolume], level: f32) {
    for v in volumes {
        // SAFETY: valid interface, event context may be null.
        let _ = unsafe { v.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null()) };
    }
}

/// Fades the music out, calls `pause` and restores the volume.
pub fn fade_out(pause: impl FnOnce() + Send + 'static) {
    thread::spawn(move || {
        let _one = FADE.lock();
        let volumes = Mixer::new().map(|mut m| m.player_volume()).unwrap_or_default();
        // SAFETY: valid interface.
        let level = volumes.first().and_then(|v| unsafe { v.GetMasterVolume().ok() }).unwrap_or(1.0);
        if level > 0.05 {
            *NORMAL.lock().unwrap() = level;
        }
        ramp(&volumes, level, 0.0, Duration::from_millis(1200));
        pause();
        thread::sleep(Duration::from_millis(500));
        set_level(&volumes, *NORMAL.lock().unwrap());
    });
}

/// Counts up as soon as a long fade-out is to be cancelled.
static LULLABY: AtomicU32 = AtomicU32::new(0);

/// Fades out very slowly over `time` and then calls `pause`. After `stop_lullaby` it gets loud again immediately.
pub fn lullaby(time: Duration, pause: impl FnOnce() + Send + 'static) {
    let mine = LULLABY.load(Ordering::Relaxed);
    thread::spawn(move || {
        let _one = FADE.lock();
        let volumes = Mixer::new().map(|mut m| m.player_volume()).unwrap_or_default();
        // SAFETY: valid interface.
        let level = volumes.first().and_then(|v| unsafe { v.GetMasterVolume().ok() }).unwrap_or(1.0);
        if level > 0.05 {
            *NORMAL.lock().unwrap() = level;
        }
        let start = Instant::now();
        let mut stopped = false;
        while !stopped && start.elapsed() < time {
            let left = 1.0 - start.elapsed().as_secs_f32() / time.as_secs_f32();
            set_level(&volumes, level * left * left);
            thread::sleep(Duration::from_millis(50));
            stopped = LULLABY.load(Ordering::Relaxed) != mine;
        }
        if !stopped {
            set_level(&volumes, 0.0);
            pause();
            thread::sleep(Duration::from_millis(900));
        }
        set_level(&volumes, *NORMAL.lock().unwrap());
    });
}

pub fn stop_lullaby() {
    LULLABY.fetch_add(1, Ordering::Relaxed);
}

/// Starts the music with `play` and fades it in.
pub fn fade_in(play: impl FnOnce() + Send + 'static) {
    thread::spawn(move || {
        let _one = FADE.lock();
        let normal = *NORMAL.lock().unwrap();
        let Ok(mut mixer) = Mixer::new() else { return play() };
        let mut volumes = mixer.player_volume();
        set_level(&volumes, 0.0);
        play();
        // On the very first playback, the audio session is only created now.
        let start = Instant::now();
        while volumes.is_empty() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(30));
            volumes = mixer.player_volume();
            set_level(&volumes, 0.0);
        }
        thread::sleep(Duration::from_millis(250));
        ramp(&volumes, 0.0, normal, Duration::from_millis(2500));
    });
}

/// Otherwise the Windows volume mixer says "soloist", it should show Neverhush with its logo there.
pub fn label_player() {
    let Ok(mut mixer) = Mixer::new() else { return };
    let icon = std::env::current_exe().map(|e| format!("{},-1", e.display())).unwrap_or_default();
    // The audio session is only created shortly after the first playback.
    for _ in 0..10 {
        let ours: Vec<_> = mixer.sessions().unwrap_or_default().into_iter().filter(|s| s.app == PLAYER).collect();
        for s in &ours {
            // SAFETY: valid interface, event context may be null.
            unsafe {
                let _ = s.control.SetDisplayName(&HSTRING::from("Neverhush"), std::ptr::null());
                let _ = s.control.SetIconPath(&HSTRING::from(&icon), std::ptr::null());
            }
        }
        if !ours.is_empty() {
            return;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// If Neverhush was closed in the middle of fading out, Soloist would otherwise stay muted for good.
pub fn repair_volume() {
    let _one = FADE.lock();
    let Ok(mut mixer) = Mixer::new() else { return };
    let volumes = mixer.player_volume();
    // SAFETY: valid interface.
    if volumes.iter().any(|v| unsafe { v.GetMasterVolume().is_ok_and(|l| l < 0.05) }) {
        set_level(&volumes, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names_are_short_and_lowercase() {
        assert_eq!(app_name(r"C:\Program Files\Discord\Discord.exe"), "discord");
        assert_eq!(app_name("chrome.exe"), "chrome");
    }

    #[test]
    fn services_are_told_apart_from_programs() {
        assert!(is_service("svchost", Some(1)));
        assert!(is_service("irgendein_dienst", Some(0)));
        assert!(!is_service("chrome", Some(1)));
        // If the session can't be read, it counts as a program.
        assert!(!is_service("chrome", None));
        // This test itself is a normal program.
        assert!(session_of(std::process::id()).is_some());
    }

    #[test]
    fn windows_sessions_can_be_read() {
        // Without an audio device (e.g. on a server) the query may be empty, but must not fail.
        assert!(Mixer::new().and_then(|mut m| m.audible()).is_ok());
    }

    #[test]
    fn outputs_have_an_id_and_a_name() {
        // Without an audio device the list is empty.
        assert!(outputs().iter().all(|(id, name)| id.starts_with('{') && !name.is_empty()));
    }

    #[test]
    #[ignore = "listens for 25 seconds to what is making sound on this PC"]
    fn live_sounds() {
        let mut mixer = Mixer::new().unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(25) {
            let mut line = String::new();
            for s in mixer.sessions().unwrap_or_default() {
                // SAFETY: pure COM queries on a valid session.
                let peak = unsafe { s.control.cast::<IAudioMeterInformation>().unwrap().GetPeakValue().unwrap_or(0.0) };
                if peak > 0.0 {
                    line += &format!("  {} {peak:.4}", s.app);
                }
            }
            println!("{:5.1}{line}", start.elapsed().as_secs_f32());
            thread::sleep(INTERVAL);
        }
    }
}
