//! Soloist on Windows: download, verify, start invisibly.

use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

pub const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
pub const EXE: &str = "soloist.exe";
/// Windows verifies Spotify's signature.
pub const SIGNED: bool = true;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn quiet(command: &mut Command) -> &mut Command {
    command.creation_flags(CREATE_NO_WINDOW)
}

/// The job object ends Soloist together with Neverhush, even after a crash.
pub struct Leash(Option<HANDLE>);

impl Leash {
    pub fn new(_: &Path) -> Self {
        // SAFETY: struct and size match the information class. The handle deliberately stays open until the end.
        Self(unsafe {
            CreateJobObjectW(None, None).ok().filter(|job| {
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = size_of_val(&info) as u32;
                SetInformationJobObject(*job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size).is_ok()
            })
        })
    }

    pub fn hold(&self, child: &Child) {
        if let Some(job) = self.0 {
            // SAFETY: both handles are valid, `child` is still alive.
            let _ = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) };
        }
    }
}

/// On exit the job object takes care of everything.
pub fn stop() {}

pub fn unpack(archive: Vec<u8>, to: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive))?;
    std::io::copy(&mut archive.by_name(EXE)?, &mut File::create(to)?)?;
    Ok(())
}

pub fn from_spotify(exe: &Path) -> bool {
    // GetNameInfo returns the publisher's name fully parsed, without taking any text apart ourselves.
    let script = "$s = Get-AuthenticodeSignature -LiteralPath $env:NEVERHUSH_CHECK; \
                  if ($s.Status -eq 'Valid') { $s.SignerCertificate.GetNameInfo('SimpleName', $false) }";
    let mut buf = [0u16; 260];
    // SAFETY: The buffer is passed with its real length.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    let Some(system) = buf.get(..len).filter(|s| !s.is_empty()) else { return false };
    let powershell = Path::new(&String::from_utf16_lossy(system)).join(r"WindowsPowerShell\v1.0\powershell.exe");
    quiet(Command::new(powershell).args(["-NoProfile", "-NonInteractive", "-Command", script]).env("NEVERHUSH_CHECK", exe))
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "Spotify AB")
}
