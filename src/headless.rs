//! Windowless UI for demo mode: renders images without getting in the way on screen.

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, WindowAdapter, update_timers_and_animations};
use slint::{EventLoopError, PhysicalSize, PlatformError};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

type Task = Box<dyn FnOnce() + Send>;

struct Headless {
    window: Rc<MinimalSoftwareWindow>,
    /// Does the main window have its surface yet?
    taken: Cell<bool>,
    size: PhysicalSize,
    tasks: Receiver<Option<Task>>,
    sender: Sender<Option<Task>>,
}

struct Proxy(Sender<Option<Task>>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        self.0.send(None).map_err(|_| EventLoopError::EventLoopTerminated)
    }

    fn invoke_from_event_loop(&self, event: Task) -> Result<(), EventLoopError> {
        self.0.send(Some(event)).map_err(|_| EventLoopError::EventLoopTerminated)
    }
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        // The tray icon loads the font too and gets its own surface for that.
        Ok(if self.taken.replace(true) { MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer) } else { self.window.clone() })
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.sender.clone())))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        self.window.set_size(self.size);
        let width = self.size.width as usize;
        let mut picture = vec![PremultipliedRgbaColor::default(); width * self.size.height as usize];
        loop {
            update_timers_and_animations();
            // Lists and visibility only come into being when drawing.
            self.window.draw_if_needed(|r| {
                r.render(&mut picture, width);
            });
            match self.tasks.recv_timeout(Duration::from_millis(15)) {
                Ok(Some(task)) => task(),
                Ok(None) => return Ok(()),
                Err(_) => {}
            }
        }
    }
}

/// `NEVERHUSH_SIZE="1000x640"` changes the size.
pub fn install() {
    let size = std::env::var("NEVERHUSH_SIZE").unwrap_or_default();
    let (w, h) = size.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or((1440, 900));
    let (sender, tasks) = channel();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let _ = slint::platform::set_platform(Box::new(Headless { window, taken: Cell::new(false), size: PhysicalSize::new(w, h), tasks, sender }));
}
