//! Storage location, settings and the encrypted Spotify sign-in.

use crate::folders::Folder;
use crate::hotkeys::{self, Keys};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use windows::Win32::Foundation::{HLOCAL, LocalFree};
#[cfg(windows)]
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

/// Where the colors come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// From the cover of the current song, without a song the app's color.
    #[default]
    Cover,
    /// Always the app's color.
    Standard,
    /// Chosen by the user.
    Own,
}

/// The purple from the logo.
pub const STANDARD: [u8; 3] = [203, 178, 249];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub client_id: String,
    pub permaplay: bool,
    /// Minutes of quiet after a manual pause. 0 means: until someone presses play.
    pub hold_minutes: u16,
    pub close_to_tray: bool,
    /// Look for new versions, and on Windows install them.
    pub auto_update: bool,
    /// The version that ran last.
    pub version: String,
    /// Programs the music makes way for (lowercase, without .exe). Permaplay ignores all others.
    pub yields_to: Vec<String>,
    /// Last played playlist or album, so that Permaplay can continue after a restart.
    pub last_context: Option<String>,
    pub last_track: Option<String>,
    pub likes_context: Option<String>,
    /// Was the music last playing on this PC?
    pub played_here: bool,
    pub look: Look,
    /// Color chosen by the user.
    pub colour: [u8; 3],
    /// Reduced animations. `None` follows Windows.
    pub calm: Option<bool>,
    /// Code such as `de`. `None` follows Windows.
    pub language: Option<String>,
    /// The setup wizard has already been finished once.
    pub welcomed: bool,
    /// Shuffle mixes in matching songs.
    pub smart_shuffle: bool,
    pub sound: Sound,
    pub folders: Vec<Folder>,
    /// Where the mini player was last, in physical pixels.
    pub mini_at: Option<[i32; 2]>,
    /// Do the keyboard shortcuts also work in other programs?
    pub hotkeys_on: bool,
    pub hotkeys: BTreeMap<String, Keys>,
}

/// What Soloist starts with. Changes require a restart of Soloist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    /// ID of the output device. `None` follows the Windows setting.
    pub output: Option<String>,
    /// Volume normalization: off, quiet, normal or loud.
    pub loudness: String,
    pub volume: Option<u8>,
    /// The output device exclusively, other programs are then silent on it.
    pub exclusive: bool,
}

impl Default for Sound {
    fn default() -> Self {
        // "normal" is also the default in the Spotify app.
        Self { output: None, loudness: "normal".into(), volume: None, exclusive: false }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            permaplay: true,
            hold_minutes: 10,
            // Some Linux desktops show no icons next to the clock, then the window would simply be gone.
            close_to_tray: !cfg!(target_os = "linux"),
            auto_update: true,
            version: String::new(),
            yields_to: Vec::new(),
            last_context: None,
            last_track: None,
            likes_context: None,
            played_here: false,
            look: Look::default(),
            colour: STANDARD,
            calm: None,
            language: None,
            welcomed: false,
            smart_shuffle: false,
            sound: Sound::default(),
            folders: Vec::new(),
            mini_at: None,
            hotkeys_on: false,
            hotkeys: hotkeys::defaults(),
        }
    }
}

/// Folder with Soloist, session and settings: `.soloist` right next to the program, in the project folder when
/// building with Cargo, otherwise in the user folder.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NEVERHUSH_DATA") {
        return dir.into();
    }
    // On Mac and Linux everything is in the user folder: next to the program, other accounts might be able to write
    // there.
    #[cfg(windows)]
    let beside = local_dir(&std::env::current_exe().unwrap_or_default()).filter(|dir| dir.is_dir());
    #[cfg(unix)]
    let beside: Option<PathBuf> = None;
    beside.unwrap_or_else(|| PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default()).join(".neverhush"))
}

/// Creates the data folder. On Mac and Linux only the user's own account may look inside.
pub fn make_data_dir(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    let _ = std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
}

/// Deliberately doesn't search further up: in `C:\` any account may create folders, and Neverhush would otherwise
/// start programs planted there.
#[cfg(windows)]
fn local_dir(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let target = dir.parent().filter(|t| t.file_name().is_some_and(|n| n == "target"));
    let base = target.and_then(Path::parent).unwrap_or(dir);
    // Directly on the drive doesn't count, then the user folder applies.
    base.parent()?;
    Some(base.join(".soloist"))
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        let read = |name: &str| -> Option<Self> { serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok() };
        read("neverhush.json")
            .or_else(|| {
                // Until the rename this was the file's name, and the app existed only in German.
                let old = read("rustify.json")?;
                Some(Self { language: old.language.clone().or(Some("de".into())), ..old })
            })
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = write_atomic(&dir.join("neverhush.json"), &json);
        }
    }
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

/// Stores a secret so that only this Windows account can read it again.
#[cfg(windows)]
pub fn save_secret(path: &Path, secret: &str) -> std::io::Result<()> {
    write_atomic(path, &dpapi(secret.as_bytes(), true).map_err(std::io::Error::other)?)
}

#[cfg(windows)]
pub fn load_secret(path: &Path) -> Option<String> {
    String::from_utf8(dpapi(&std::fs::read(path).ok()?, false).ok()?).ok()
}

/// On Mac and Linux only the user's own account may open the file.
#[cfg(unix)]
pub fn save_secret(path: &Path, secret: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(secret.as_bytes())?;
    std::fs::rename(tmp, path)
}

#[cfg(unix)]
pub fn load_secret(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> windows::core::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points to `data`, which outlives the call. `out` is ours afterwards and gets freed.
    unsafe {
        if protect {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_survives_a_round_trip_and_stays_private() {
        let path = std::env::temp_dir().join(format!("neverhush-test-{}", std::process::id()));
        save_secret(&path, "secret-äöü").unwrap();
        assert_eq!(load_secret(&path).as_deref(), Some("secret-äöü"));
        #[cfg(windows)]
        assert!(!std::fs::read(&path).unwrap().windows(6).any(|w| w == b"secret"));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&path.metadata().unwrap().permissions()) & 0o777, 0o600);
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn data_lives_next_to_the_program_or_in_the_project() {
        let dir = |exe: &str| local_dir(Path::new(exe)).unwrap();
        assert_eq!(dir(r"C:\Apps\Neverhush\neverhush.exe"), Path::new(r"C:\Apps\Neverhush\.soloist"));
        assert_eq!(dir(r"C:\code\Neverhush\target\release\neverhush.exe"), Path::new(r"C:\code\Neverhush\.soloist"));
for exe in [r"C:\neverhush.exe", r"C:\target\release\neverhush.exe"] {
            assert_eq!(local_dir(Path::new(exe)), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn strangers_cannot_look_into_the_data_folder() {
        let dir = std::env::temp_dir().join(format!("neverhush-rechte-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        make_data_dir(&dir);
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&dir.metadata().unwrap().permissions()) & 0o777, 0o700);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_settings_files_get_new_defaults() {
        // The programs to be ignored used to be listed there. Now this applies to all of them.
        let s: Settings = serde_json::from_str(r#"{"client_id":"abc","ignored":["discord"]}"#).unwrap();
        assert_eq!(s.client_id, "abc");
        assert!(s.permaplay && s.yields_to.is_empty());
    }

    #[test]
    fn old_settings_are_kept() {
        let dir = std::env::temp_dir().join(format!("neverhush-alt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rustify.json"), r#"{ "client_id": "abc", "permaplay": false, "look": "own" }"#).unwrap();
        let old = Settings::load(&dir);
        assert_eq!((old.client_id.as_str(), old.permaplay, old.language.as_deref()), ("abc", false, Some("de")));
        assert_eq!((old.look, Settings::default().look), (Look::Own, Look::Cover));
        Settings { language: Some("fr".into()), look: Look::Cover, ..old }.save(&dir);
        let new = Settings::load(&dir);
        assert_eq!((new.language.as_deref(), new.look), (Some("fr"), Look::Cover));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
