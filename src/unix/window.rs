//! Window on Mac and Linux, with the same calls as `src/window.rs` on Windows.

use slint::winit_030::WinitWindowAccessor;
use slint::{PhysicalPosition, PhysicalSize};
use std::io::ErrorKind;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;

/// Rounded corners, borders and click behavior are handled by the system here.
pub fn set_fullscreen(_: &slint::Window, _: bool) {}
pub fn set_mini(_: bool) {}
pub fn polish(_: &slint::Window) {}

/// Is this the window the user is currently working in?
pub fn in_front(window: &slint::Window) -> bool {
    window.with_winit_window(|w| w.has_focus()).unwrap_or(true)
}

/// Position and size in physical pixels: left, top, width, height.
pub type Spot = [i32; 4];

pub fn spot(window: &slint::Window) -> Option<Spot> {
    let (at, size) = (window.position(), window.size());
    Some([at.x, at.y, size.width as i32, size.height as i32])
}

/// Moves the window there. Returns `true` once the size matches: under Wayland the system decides the position.
pub fn put(window: &slint::Window, to: Spot) -> bool {
    window.set_size(PhysicalSize::new(to[2] as u32, to[3] as u32));
    window.set_position(PhysicalPosition::new(to[0], to[1]));
    spot(window).is_some_and(|now| now[2..] == to[2..])
}

/// The screen the window is on, with some margin for menu bar, dock or panels at the edge.
pub fn area(window: &slint::Window) -> Option<Spot> {
    window.with_winit_window(|w| {
        let monitor = w.current_monitor()?;
        let (at, size, scale) = (monitor.position(), monitor.size(), monitor.scale_factor());
        let [top, both] = [40.0, 120.0].map(|gap| (gap * scale) as i32);
        Some([at.x, at.y + top, size.width as i32, size.height as i32 - both])
    })?
}

/// The mini player goes to the bottom right corner of the large window, but always stays on screen.
pub fn mini_spot(window: &slint::Window, _: Option<[i32; 2]>, [w, h]: [i32; 2]) -> Option<Spot> {
    let [x, y, width, height] = spot(window)?;
    let mut at = [x + (width - w).max(0), y + (height - h).max(0)];
    if let Some([left, top, wide, high]) = area(window) {
        at = [at[0].min(left + wide - w).max(left), at[1].min(top + high - h).max(top)];
    }
    Some([at[0], at[1], w, h])
}

fn ask(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stderr(Stdio::null()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// Has the user turned off motion in the system?
pub fn animations_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        if cfg!(target_os = "macos") {
            ask("defaults", &["read", "com.apple.universalaccess", "reduceMotion"]) == "1"
        } else {
            ask("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]) == "false"
        }
    })
}

/// Opens a web page in the default browser. Other addresses are ignored.
pub fn browse(url: &str) {
    if url.starts_with("https://") {
        let open = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let started = Command::new(open).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = started {
            // Otherwise the finished program would linger as a zombie.
            thread::spawn(move || child.wait());
        }
    }
}

/// Lets the user pick a picture with what the system brings along. `then` only gets called if there is one, or with an
/// error if there is no dialog at all.
pub fn pick_picture(_: &slint::Window, then: impl FnOnce(Result<PathBuf, ()>) + Send + 'static) {
    const MAC: &str = "POSIX path of (choose file of type {\"public.jpeg\", \"public.png\"})";
    let programs: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("osascript", &["-e", MAC])]
    } else {
        &[
            ("zenity", &["--file-selection", "--file-filter=JPG, PNG | *.jpg *.jpeg *.png *.JPG *.JPEG *.PNG"]),
            ("kdialog", &["--getopenfilename", ".", "*.jpg *.jpeg *.png *.JPG *.JPEG *.PNG"]),
        ]
    };
    thread::spawn(move || {
        for (program, args) in programs {
            // If the program doesn't exist, the next one gets its turn.
            let Ok(out) = Command::new(program).args(*args).stdin(Stdio::null()).stderr(Stdio::null()).output() else { continue };
            let path = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
            if out.status.success() && !path.is_empty() {
                then(Ok(path.into()));
            }
            return;
        }
        then(Err(()));
    });
}

/// Returns `false` if Neverhush is already running. The running window then comes to the front.
pub fn first_instance(show: impl Fn() + Send + 'static) -> bool {
    let dir = crate::config::data_dir();
    crate::config::make_data_dir(&dir);
    let path = dir.join("neverhush.sock");
    let listener = match UnixListener::bind(&path) {
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            if UnixStream::connect(&path).is_ok() {
                return false;
            }
            // Nobody is listening anymore: the file is left over from a crash.
            let _ = std::fs::remove_file(&path);
            UnixListener::bind(&path)
        }
        result => result,
    };
    if let Ok(listener) = listener {
        thread::spawn(move || listener.incoming().for_each(|_| show()));
    }
    true
}
