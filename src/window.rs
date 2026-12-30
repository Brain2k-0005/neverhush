//! Small Windows chores: rounded corners, opening the browser, only one Neverhush at a time.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::path::PathBuf;
use std::thread;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH, DefSubclassProc, SetWindowSubclass, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, MA_NOACTIVATE, SM_CXICON, SM_CXSMICON,
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SetForegroundWindow,
    SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongW, SetWindowPos, SystemParametersInfoW, WM_EXITSIZEMOVE, WM_MOUSEACTIVATE, WM_NCACTIVATE, WM_NCLBUTTONDOWN, WM_NCPAINT, WM_SETICON, WM_SETTEXT, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, w};

static FULLSCREEN: AtomicBool = AtomicBool::new(false);
static MINI: AtomicBool = AtomicBool::new(false);
/// Has Windows reported the end of a move?
static MOVED: AtomicBool = AtomicBool::new(false);

fn handle(window: &slint::Window) -> Option<HWND> {
    match window.window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as _)),
        _ => None,
    }
}

/// Square and borderless in fullscreen, otherwise rounded.
fn frame(hwnd: HWND) {
    let full = FULLSCREEN.load(Ordering::Relaxed);
    let corner = if full { DWMWCP_DONOTROUND.0 as u32 } else { DWMWCP_ROUND.0 as u32 };
    let border = if full { DWMWA_COLOR_NONE } else { DWMWA_COLOR_DEFAULT };
    for (what, value) in [(DWMWA_WINDOW_CORNER_PREFERENCE, corner), (DWMWA_BORDER_COLOR, border)] {
        // SAFETY: valid window handle, pointer and size belong to the same value.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, what, (&raw const value).cast(), size_of_val(&value) as u32) };
    }
}

/// Call before switching to fullscreen and after leaving it.
pub fn set_fullscreen(window: &slint::Window, on: bool) {
    FULLSCREEN.store(on, Ordering::Relaxed);
    if let Some(hwnd) = handle(window) {
        frame(hwnd);
    }
}

/// Position and size in physical pixels: left, top, width, height.
pub type Spot = [i32; 4];

pub fn spot(window: &slint::Window) -> Option<Spot> {
    let mut r = RECT::default();
    // SAFETY: valid window handle, Windows writes exactly one RECT.
    unsafe { GetWindowRect(handle(window)?, &mut r) }.ok()?;
    Some([r.left, r.top, r.right - r.left, r.bottom - r.top])
}

/// Moves the window there. Returns `true` once it really is that way.
pub fn put(window: &slint::Window, to: Spot) -> bool {
    if let Some(hwnd) = handle(window) {
        // SAFETY: valid window handle.
        let _ = unsafe { SetWindowPos(hwnd, None, to[0], to[1], to[2], to[3], SWP_NOZORDER | SWP_NOACTIVATE) };
    }
    spot(window) == Some(to)
}

/// Is this the window the user is currently working in?
pub fn in_front(window: &slint::Window) -> bool {
    // SAFETY: takes nothing and only reads.
    handle(window).is_some_and(|hwnd| unsafe { GetForegroundWindow() } == hwnd)
}

/// From now on the window counts as the mini player: clicking it doesn't bring it to the front, so a game stays
/// active.
pub fn set_mini(on: bool) {
    MINI.store(on, Ordering::Relaxed);
}

/// Where the mini player goes: to its last position, otherwise to the bottom right of the app's screen.
/// The usable area of the screen the window is on, i.e. without the taskbar.
pub fn area(window: &slint::Window) -> Option<Spot> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: pure query, `info` carries its size.
    unsafe { GetMonitorInfoW(MonitorFromWindow(handle(window)?, MONITOR_DEFAULTTONEAREST), &mut info) }.ok().ok()?;
    let r = info.rcWork;
    Some([r.left, r.top, r.right - r.left, r.bottom - r.top])
}

pub fn mini_spot(window: &slint::Window, last: Option<[i32; 2]>, [w, h]: [i32; 2]) -> Option<Spot> {
    // SAFETY: pure queries.
    unsafe {
        // The screen from back then may no longer be connected.
        let there = |[x, y]: &[i32; 2]| {
            let corner = |dx, dy| !MonitorFromPoint(POINT { x: x + dx, y: y + dy }, MONITOR_DEFAULTTONULL).is_invalid();
            corner(w / 4, h / 2) && corner(w * 3 / 4, h / 2)
        };
        if let Some([x, y]) = last.filter(there) {
            return Some([x, y, w, h]);
        }
    }
    let ([x, y, width, height], gap) = (area(window)?, h / 6);
    Some([x + width - w - gap, y + height - h - gap, w, h])
}

/// Fixes two things that winit leaves open.
///
/// Moving: winit locks up while dragging until Windows reports the end. If you release the mouse very quickly, Windows
/// never starts a move at all, and the window could not be moved again until restart.
///
/// Fullscreen: otherwise Windows paints its old title bar into the picture on every new window title.
unsafe extern "system" fn repairs(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    // Undocumented: WM_NCUAHDRAWCAPTION and WM_NCUAHDRAWFRAME draw the same frame.
    const DRAW: [u32; 3] = [WM_NCPAINT, 0xAE, 0xAF];
    // SAFETY: only passes the message on, the style is restored afterwards.
    unsafe {
        #[cfg(feature = "demo")]
        if matches!(msg, WM_NCLBUTTONDOWN | WM_EXITSIZEMOVE) {
            eprintln!("window {msg:#x}");
        }
        match msg {
            WM_NCLBUTTONDOWN => {
                MOVED.store(false, Ordering::Relaxed);
                // Only returns once the move is over.
                let result = DefSubclassProc(hwnd, msg, w, l);
                if !MOVED.load(Ordering::Relaxed) {
                    SendMessageW(hwnd, WM_EXITSIZEMOVE, None, None);
                }
                return result;
            }
            WM_EXITSIZEMOVE => {
                MOVED.store(true, Ordering::Relaxed);
                if MINI.load(Ordering::Relaxed) {
                    crate::app::post(crate::app::App::mini_moved);
                }
            }
            WM_MOUSEACTIVATE if MINI.load(Ordering::Relaxed) => return LRESULT(MA_NOACTIVATE as isize),
            _ => {}
        }
        if !FULLSCREEN.load(Ordering::Relaxed) {
            return DefSubclassProc(hwnd, msg, w, l);
        }
        match msg {
            _ if DRAW.contains(&msg) => LRESULT(0),
            // -1 means: toggle, but don't draw anything.
            WM_NCACTIVATE => DefSubclassProc(hwnd, msg, w, LPARAM(-1)),
            // Windows doesn't redraw an invisible window.
            WM_SETTEXT | WM_SETICON => {
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_VISIBLE.0 as i32));
                let result = DefSubclassProc(hwnd, msg, w, l);
                SetWindowLongW(hwnd, GWL_STYLE, style);
                result
            }
            _ => DefSubclassProc(hwnd, msg, w, l),
        }
    }
}

/// Rounded corners (Windows 11 doesn't round frameless windows by itself) and the icon.
pub fn polish(window: &slint::Window) {
    let Some(hwnd) = handle(window) else { return };
    frame(hwnd);
    // SAFETY: same thread as the window, `repairs` and the icon live until the program ends.
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(repairs), 1, 0);
        // Slint only sets the small icon, the taskbar also needs the large one.
        if let Ok(module) = GetModuleHandleW(None) {
            for (kind, size) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
                let px = GetSystemMetrics(size);
                let id = PCWSTR(std::ptr::without_provenance(1));
                if let Ok(icon) = LoadImageW(Some(module.into()), id, IMAGE_ICON, px, px, LR_SHARED) {
                    SendMessageW(hwnd, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
                }
            }
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Has the user turned off animation effects in Windows?
pub fn animations_off() -> bool {
    let mut on = 1i32;
    // SAFETY: Windows writes exactly one BOOL into `on`.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && on == 0
}

/// Opens a web page in the default browser. Other addresses are ignored.
pub fn browse(url: &str) {
    if url.starts_with("https://") {
        // SAFETY: all strings live until the call ends.
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    }
}

/// Lets the user pick a picture. `then` only gets called if there is one.
pub fn pick_picture(window: &slint::Window, then: impl FnOnce(Result<PathBuf, ()>) + Send + 'static) {
    // The dialog gets its own thread, because it blocks and wants COM the way the UI thread may not have it.
    let owner = handle(window).map(|h| h.0 as isize);
    thread::spawn(move || {
        // SAFETY: everything stays on this thread, and the strings live until the dialog is closed.
        let file = unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                return;
            }
            let file = ask_for_picture(owner.map(|h| HWND(h as _)));
            CoUninitialize();
            file
        };
        if let Ok(file) = file {
            then(Ok(file));
        }
    });
}

/// Cancelling counts as an error too.
unsafe fn ask_for_picture(owner: Option<HWND>) -> windows::core::Result<PathBuf> {
    // SAFETY: called on a thread with COM, the path is freed after it has been copied.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let kinds = [COMDLG_FILTERSPEC { pszName: w!("JPG, PNG"), pszSpec: w!("*.jpg;*.jpeg;*.png") }];
        dialog.SetFileTypes(&kinds)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.Show(owner)?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let file = path.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as _));
        Ok(file?)
    }
}

/// Returns `false` if Neverhush is already running. The running window then comes to the front.
pub fn first_instance(show: impl Fn() + Send + 'static) -> bool {
    // SAFETY: the name is constant. The handle stays open until the program ends.
    unsafe {
        // The old name stays, so that an older version never runs alongside on the same data folder.
        // With its own data folder (for testing), Neverhush runs next to the normal one.
        let own = std::env::var("NEVERHUSH_DATA").map(|d| d.replace(['\\', '/', ':'], ".")).unwrap_or_default();
        let name = HSTRING::from(format!("Local\\Neverhush.Show{own}"));
        let Ok(event) = CreateEventW(None, false, false, &name) else { return true };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = SetEvent(event);
            return false;
        }
        let event = event.0 as usize;
        thread::spawn(move || {
            loop {
                WaitForSingleObject(HANDLE(event as _), INFINITE);
                show();
            }
        });
    }
    true
}
