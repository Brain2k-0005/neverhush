//! Looks for new versions. On Windows, Neverhush downloads the installer in the background and runs it when it is
//! closed or next started, never in the middle of the music. Elsewhere it only points to the website.
//!
//! What is installed has to be signed with a key that exists neither on GitHub nor on the website. Someone who gets
//! hold of the download page still can't slip anything onto anyone's computer that way.

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Duration;

const DOWNLOADS: &str = "https://github.com/Brain2k-0005/neverhush-download/releases";
/// The public part of the key, the secret one signs in `packaging/publish.sh`.
const KEY: [u8; 32] = hex(b"fbb899538db3ae8f2ec83da028b4a8d689baad1acbea75a0539987e2449c99c8");
const SETUP: &str = "Neverhush-Setup.exe";
const OWN: &str = env!("CARGO_PKG_VERSION");
/// Larger than any installer will ever be. Otherwise a faulty answer could fill up the disk.
const MOST: u64 = 100 << 20;

/// Should the installer start Neverhush again afterwards?
static RESTART: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq)]
pub struct News {
    pub version: String,
    /// Downloaded and checked, gets installed on closing. Otherwise it is only available on the website.
    pub ready: bool,
    pub changes: Vec<Release>,
}

/// What changed in a version, for each language.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Release {
    pub version: String,
    #[serde(flatten)]
    texts: HashMap<String, Vec<String>>,
}

impl Release {
    pub fn texts(&self, language: &str) -> &[String] {
        self.texts.get(language).or_else(|| self.texts.get("en")).map_or(&[], Vec::as_slice)
    }

    pub fn is_new(&self) -> bool {
        newer(&self.version, OWN)
    }
}

/// Everything there is to know: what is on its way and what this version already knows about.
pub fn releases(coming: &[Release]) -> Vec<Release> {
    let known: Vec<Release> = serde_json::from_str(include_str!("../changelog.json")).unwrap_or_default();
    coming.iter().filter(|r| r.is_new()).cloned().chain(known).collect()
}

/// `update.json` on the download page.
#[derive(Debug, Deserialize)]
struct Offer {
    version: String,
    /// Of the Windows installer.
    size: u64,
    sha256: String,
    #[serde(default)]
    changes: Vec<Release>,
}

type Failure = Box<dyn std::error::Error>;

/// Is Neverhush able to update itself here? Only if it was put there by the installer.
pub fn possible() -> bool {
    cfg!(windows) && std::env::current_exe().is_ok_and(|exe| exe.with_file_name("unins000.exe").is_file())
}

pub fn restart_afterwards() {
    RESTART.store(true, Relaxed);
}

/// Switches looking for updates on or off, and looks right away when switched on.
pub struct Updater(Sender<()>);

impl Updater {
    pub fn start(dir: &Path, on: bool, report: impl Fn(News) + Send + 'static) -> Self {
        ON.store(on, Relaxed);
        let folder = dir.join("update");
        let (wake, woken) = channel();
        let _ = thread::Builder::new().name("update".into()).spawn(move || {
            // Right after starting, everything else is more important.
            let mut wait = Duration::from_secs(if cfg!(feature = "demo") { 1 } else { 30 });
            loop {
                match woken.recv_timeout(wait) {
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    _ => while woken.try_recv().is_ok() {},
                }
                wait = Duration::from_secs(6 * 3600);
                if !ON.load(Relaxed) {
                    continue;
                }
                match look(&folder) {
                    Ok(news) => news.into_iter().for_each(&report),
                    // Without internet or with GitHub down, there is plenty of time.
                    Err(_) => wait = Duration::from_secs(1800),
                }
            }
        });
        Self(wake)
    }

    pub fn set(&self, on: bool) {
        ON.store(on, Relaxed);
        let _ = self.0.send(());
    }
}

/// The address of the download page, for tests also one on this computer.
fn page() -> Option<String> {
    cfg!(feature = "demo").then(|| std::env::var("NEVERHUSH_UPDATE").ok()).flatten()
}

fn key() -> [u8; 32] {
    #[cfg(feature = "demo")]
    if let Some(key) = std::env::var("NEVERHUSH_UPDATE_KEY").ok().filter(|k| k.len() == 64) {
        return hex(key.as_bytes().try_into().unwrap());
    }
    KEY
}

fn look(folder: &Path) -> Result<Option<News>, Failure> {
    let page = page();
    let latest = page.clone().unwrap_or_else(|| format!("{DOWNLOADS}/latest/download"));
    let (offer, signature) = (fetch(&format!("{latest}/update.json"), 100_000)?, fetch(&format!("{latest}/update.sig"), 1000)?);
    let new = read(&offer, &signature, &key()).ok_or("the signature doesn't match")?;
    if !newer(&new.version, OWN) {
        // The installer may still have been running at the start, now it can go.
        let _ = std::fs::remove_dir_all(folder);
        return Ok(None);
    }
    if !possible() || tries(folder, &new.version) >= 2 {
        return Ok(Some(News { version: new.version, ready: false, changes: new.changes }));
    }
    if waiting(folder).is_none_or(|(have, _)| have.version != new.version) {
        // The version is part of the address, so that it fits even if the next one appears right now.
        let from = page.unwrap_or_else(|| format!("{DOWNLOADS}/download/v{}", new.version));
        let setup = fetch(&format!("{from}/{SETUP}"), new.size)?;
        if !fits(&setup, &new) {
            return Err("the installer doesn't match".into());
        }
        std::fs::create_dir_all(folder)?;
        std::fs::write(folder.join(SETUP), setup)?;
        std::fs::write(folder.join("update.sig"), signature)?;
        // Last, because an update only counts together with this file.
        crate::config::write_atomic(&folder.join("update.json"), &offer)?;
    }
    Ok(Some(News { version: new.version, ready: true, changes: new.changes }))
}

fn fetch(address: &str, most: u64) -> Result<Vec<u8>, Failure> {
    let mut all = Vec::new();
    ureq::get(address).call()?.body_mut().as_reader().take(most.min(MOST) + 1).read_to_end(&mut all)?;
    if all.len() as u64 > most { Err("larger than announced".into()) } else { Ok(all) }
}

/// Only returns what was signed with the key. The version ends up in addresses, so it may contain nothing but numbers.
fn read(offer: &[u8], signature: &[u8], key: &[u8]) -> Option<Offer> {
    UnparsedPublicKey::new(&ED25519, key).verify(offer, signature).ok()?;
    let offer: Offer = serde_json::from_slice(offer).ok()?;
    numbers(&offer.version).map(|_| offer)
}

fn fits(setup: &[u8], offer: &Offer) -> bool {
    let sum: String = Sha256::digest(setup).iter().map(|b| format!("{b:02x}")).collect();
    setup.len() as u64 == offer.size && sum == offer.sha256
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|p| p.parse().ok().filter(|_| !p.starts_with('+'))).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// An older version is never installed, even if it was once signed.
fn newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// The downloaded update. Everything is checked again, it may have been lying there for days.
fn waiting(folder: &Path) -> Option<(Offer, PathBuf)> {
    let file = |name: &str| std::fs::read(folder.join(name)).ok();
    let offer = read(&file("update.json")?, &file("update.sig")?, &key())?;
    (newer(&offer.version, OWN) && fits(&file(SETUP)?, &offer)).then(|| (offer, folder.join(SETUP)))
}

/// How often this version has already been tried. If it doesn't work, Neverhush must not end up in a loop.
fn tries(folder: &Path, version: &str) -> usize {
    let tried = std::fs::read_to_string(folder.join("tried")).unwrap_or_default();
    tried.lines().filter(|v| *v == version).count()
}

/// On starting, for example after the computer was simply switched off. `true`: Neverhush has to close now, the
/// installer opens it again.
pub fn catch_up(dir: &Path, on: bool) -> bool {
    let folder = dir.join("update");
    // Perhaps it is being installed at this very moment. Then the installer takes care of everything.
    let just_now = |t: std::time::SystemTime| t.elapsed().is_ok_and(|age| age < Duration::from_secs(30));
    let running = folder.join("tried").metadata().and_then(|m| m.modified()).is_ok_and(just_now);
    on && !running && install(&folder, true)
}

/// On closing.
pub fn finish(dir: &Path) {
    if ON.load(Relaxed) {
        install(&dir.join("update"), RESTART.load(Relaxed));
    }
}

fn install(folder: &Path, restart: bool) -> bool {
    if !possible() {
        return false;
    }
    let Some((offer, setup)) = waiting(folder) else { return false };
    if tries(folder, &offer.version) >= 2 {
        return false;
    }
    let tried = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("tried"));
    // Without this note there would be no protection against a loop.
    if tried.and_then(|mut f| std::io::Write::write_all(&mut f, format!("{}\n", offer.version).as_bytes())).is_err() {
        return false;
    }
    let mut command = Command::new(setup);
    command.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]);
    if restart {
        command.arg("/OPEN=1");
    }
    command.spawn().is_ok()
}

const fn hex(text: &[u8; 64]) -> [u8; 32] {
    const fn digit(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => 0,
        }
    }
    let (mut out, mut i) = ([0; 32], 0);
    while i < 32 {
        out[i] = digit(text[i * 2]) << 4 | digit(text[i * 2 + 1]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    fn offer(version: &str, setup: &[u8]) -> Vec<u8> {
        let sum: String = Sha256::digest(setup).iter().map(|b| format!("{b:02x}")).collect();
        format!(r#"{{"version":"{version}","size":{},"sha256":"{sum}"}}"#, setup.len()).into_bytes()
    }

    #[test]
    fn only_what_is_signed_counts() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let (public, text) = (pair.public_key().as_ref().to_vec(), offer("1.2.3", b"setup"));
        let signature = pair.sign(&text);
        let good = read(&text, signature.as_ref(), &public).unwrap();
        assert!(fits(b"setup", &good) && !fits(b"setuP", &good) && !fits(b"setup!", &good));
        assert!(read(&offer("1.2.4", b"setup"), signature.as_ref(), &public).is_none(), "changed afterwards");
        assert!(read(&text, signature.as_ref(), &KEY).is_none(), "someone else's key");
        assert!(read(&text, b"", &public).is_none());
        let odd = offer("1.2.3/../x", b"setup");
        assert!(read(&odd, pair.sign(&odd).as_ref(), &public).is_none(), "signed, but not a version");
    }

    #[test]
    fn the_changelog_is_complete() {
        let all = releases(&[]);
        assert_eq!(all[0].version, OWN, "this version is missing in changelog.json");
        assert!(all.windows(2).all(|w| newer(&w[0].version, &w[1].version)), "newest first");
        for r in &all {
            let counts = ["en", "de", "es", "fr"].map(|l| r.texts.get(l).map_or(0, Vec::len));
            assert!(counts[0] > 0 && counts.iter().all(|n| *n == counts[0]), "{} {counts:?}", r.version);
        }
        let coming: Vec<Release> = serde_json::from_str(r#"[{"version":"99.0.0","en":["x"]},{"version":"0.0.1","en":["y"]}]"#).unwrap();
        let both = releases(&coming);
        assert_eq!((both.len(), both[0].texts("de")), (all.len() + 1, &["x".to_string()][..]), "only what is new, English if need be");
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(newer("0.2.10", "0.2.9") && newer("1.0.0", "0.9.9"));
        assert!(!newer("0.2.9", "0.2.9") && !newer("0.2.8", "0.2.9"));
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.-3", "+1.2.3", "v1.2.3"] {
            assert!(!newer(bad, "0.0.0"), "{bad}");
        }
    }

    #[test]
    fn a_version_is_given_up_after_two_tries() {
        let dir = std::env::temp_dir().join(format!("neverhush-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tried"), "1.0.0\n1.0.1\n1.0.0\n").unwrap();
        assert_eq!((tries(&dir, "1.0.0"), tries(&dir, "1.0.1"), tries(&dir, "2.0.0")), (2, 1, 0));
        assert!(waiting(&dir).is_none(), "nothing downloaded");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tests_never_install_anything() {
        assert!(!possible());
    }
}
