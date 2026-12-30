#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Neverhush: lean music player with Permaplay.

slint::include_modules!();

mod app;
#[cfg_attr(unix, path = "unix/audio.rs")]
mod audio;
mod config;
mod cover;
mod folders;
#[cfg(feature = "demo")]
mod headless;
mod hints;
mod hotkeys;
mod kept;
mod lang;
mod members;
mod model;
mod online;
mod permaplay;
mod recap;
mod report;
mod rows;
mod smart;
mod soloist;
mod spotify;
mod update;
#[cfg_attr(unix, path = "unix/window.rs")]
mod window;

use app::{App, post};

fn main() -> Result<(), slint::PlatformError> {
    #[cfg(feature = "demo")]
    if std::env::var_os("NEVERHUSH_DEMO").is_some() && std::env::var_os("NEVERHUSH_REAL").is_none() {
        headless::install();
    }
    if !window::first_instance(|| post(App::show_window)) {
        return Ok(());
    }
    let dir = config::data_dir();
    config::make_data_dir(&dir);
    report::watch(&dir);
    let settings = config::Settings::load(&dir);
    if update::catch_up(&dir, settings.auto_update) {
        return Ok(());
    }

    let ui = AppWindow::new()?;
    let tray = Tray::new()?;
    lang::set(settings.language.as_deref().unwrap_or_else(|| lang::of_system()));
    rows::init(cover::Loader::start(|image| {
        let _ = slint::invoke_from_event_loop(move || rows::arrived(image));
    }));
    let listener = audio::Listener::start(|apps| post(move |a| a.on_sound(apps)));
    let remote = soloist::start(dir.clone(), settings.sound.clone(), |event| post(move |a| a.on_event(event)));
    let last_word = remote.clone();
    let folder = dir.clone();
    audio::connect(remote.clone());
    App::start(ui, tray, dir, settings, remote, listener);
    post(|a| {
        a.prepare_intro();
        a.show_window();
        a.fit_window(10);
        a.play_intro();
    });
    online::watch(|offline| post(move |a| a.set_offline(offline)));

    #[cfg(feature = "demo")]
    demo();

    slint::run_event_loop_until_quit()?;
    app::finish();
    // Pause properly, otherwise Spotify thinks for a while that music is still playing here.
    last_word.cmd("pause");
    std::thread::sleep(std::time::Duration::from_millis(200));
    soloist::stop();
    update::finish(&folder);
    Ok(())
}

/// `NEVERHUSH_DEMO="8 full 1 bild.png"`: alternately wait seconds and run one step.
#[cfg(feature = "demo")]
fn demo() {
    let Ok(script) = std::env::var("NEVERHUSH_DEMO") else { return };
    std::thread::spawn(move || {
        for word in script.split_whitespace().map(String::from) {
            match word.parse::<f32>() {
                Ok(secs) => std::thread::sleep(std::time::Duration::from_secs_f32(secs)),
                Err(_) if word == "quit" => drop(slint::quit_event_loop()),
                Err(_) => post(move |a| a.demo(&word)),
            }
        }
    });
}
