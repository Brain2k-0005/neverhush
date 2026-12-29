//! Soloist on Mac and Linux: download, verify, start and stop again.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_osx_arm64.tar.gz";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_arm64.tar.gz";

pub const EXE: &str = "soloist";
/// For Linux, Spotify publishes neither a signature nor a checksum, and the file behind the URL changes constantly.
/// There only the encrypted connection to Spotify vouches for it. The setup wizard says so, and every new version
/// needs its own click.
pub const SIGNED: bool = cfg!(target_os = "macos");

/// Process ID of the running Soloist, 0 if none.
static RUNNING: AtomicI32 = AtomicI32::new(0);

pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl is allowed after fork and only changes the new process.
        unsafe {
            command.pre_exec(|| {
                // Ends Soloist together with Neverhush, even after a crash.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    command
}

pub struct Leash;

impl Leash {
    /// After a crash on the Mac the old Soloist is still running and would disturb the new one.
    pub fn new(exe: &Path) -> Self {
        let _ = Command::new("pkill").arg("-f").arg(exact(exe)).stderr(Stdio::null()).status();
        Self
    }

    pub fn hold(&self, child: &Child) {
        RUNNING.store(child.id() as i32, Ordering::Relaxed);
    }
}

/// `pkill` treats the path as a pattern, so every special character is preceded by a backslash.
fn exact(exe: &Path) -> String {
    let mut pattern = String::from("^");
    for c in exe.to_string_lossy().chars() {
        if !c.is_alphanumeric() && !"/_- ".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern + " "
}

pub fn stop() {
    let pid = RUNNING.swap(0, Ordering::Relaxed);
    if pid > 0 {
        // SAFETY: only sends a signal to the process we started ourselves.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

/// `tar` is standard equipment on both systems.
pub fn unpack(archive: Vec<u8>, to: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let dir = to.with_extension("unpacked");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let mut tar = Command::new("tar").arg("-xzf").arg("-").arg("-C").arg(&dir).stdin(Stdio::piped()).spawn()?;
    if let Some(mut input) = tar.stdin.take() {
        input.write_all(&archive)?;
    }
    let done = tar.wait()?.success();
    let found = find(&dir, 3).filter(|_| done);
    let moved = found.map(|exe| std::fs::rename(exe, to));
    std::fs::remove_dir_all(&dir)?;
    moved.ok_or("Soloist is missing from the archive")??;
    Ok(std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755))?)
}

fn find(dir: &Path, depth: u8) -> Option<PathBuf> {
    let inside: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| Some((e.path(), e.file_type().ok()?))).collect();
    let here = inside.iter().find(|(p, kind)| kind.is_file() && p.file_name().is_some_and(|n| n == EXE));
    let deeper = || inside.iter().filter(|(_, kind)| kind.is_dir() && depth > 0).find_map(|(p, _)| find(p, depth - 1));
    here.map(|(p, _)| p.clone()).or_else(deeper)
}

/// Mac only, see `SIGNED`.
pub fn from_spotify(exe: &Path) -> bool {
    // Apple issued the certificate, and it belongs to Spotify's developer team.
    let rule = "-R=anchor apple generic and certificate leaf[subject.OU] = \"2FNC3A47ZF\"";
    Command::new("/usr/bin/codesign").args(["--verify", "--strict", rule]).arg(exe).status().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_archive_is_searched_for_the_player() {
        let dir = std::env::temp_dir().join(format!("neverhush-tar-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("soloist-2.1/bin")).unwrap();
        std::fs::write(dir.join("soloist-2.1/bin/soloist"), "player").unwrap();
        let tar = Command::new("tar").args(["-czf", "-", "-C"]).arg(&dir).arg("soloist-2.1").output().unwrap();
        let to = dir.join("soloist-new");
        unpack(tar.stdout, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "player");
        assert!(unpack(b"not an archive".to_vec(), &dir.join("nothing")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_our_own_player_is_ended() {
        assert_eq!(exact(Path::new("/home/a.b/.neverhush/bin/soloist")), r"^/home/a\.b/\.neverhush/bin/soloist ");
    }
}
