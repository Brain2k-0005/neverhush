//! Mini player, sleep timer, keyboard shortcuts, folders, reordering and recap.

use super::*;
use crate::folders::{self, Folder, Line};
use crate::model::pull;
use crate::hotkeys::{self, Keys, Refused};
use crate::recap;
use crate::{Bar, Hotkey};

/// Size of the mini player, as in `ui/mini.slint`.
const MINI: [f32; 2] = [380.0, 128.0];
/// This is how long the music takes to fade down before falling asleep.
const FALL_ASLEEP: Duration = Duration::from_secs(30);
/// Stop early so that the next song doesn't start.
const BEFORE_END: Duration = Duration::from_millis(600);

/// When the sleep timer turns the music off.
#[derive(Clone, Copy, PartialEq)]
pub enum Sleep {
    /// Point in time and the chosen minutes
    At(Instant, i32),
    SongEnd,
}

impl App {
    /// At startup: on small screens the window would be larger than the space, and Windows likes to put it halfway
    /// under the taskbar.
    pub fn fit_window(&self, tries: u32) {
        let w = self.ui.window();
        if self.view().get_mini() || self.view().get_cinema() || w.is_maximized() {
            return;
        }
        match (window::spot(w), window::area(w)) {
            (Some(now), Some(area)) => {
                if let Some(to) = fitted(now, area).filter(|to| !window::put(w, *to)) {
                    place(Some(to), 12);
                }
            }
            // Right after opening, the system sometimes doesn't know the screen yet.
            _ if tries > 0 => Timer::single_shot(Duration::from_millis(30), move || post(move |a| a.fit_window(tries - 1))),
            _ => {}
        }
    }

    // ---- Sync with the phone ----

    /// Spotify doesn't report changes on its own, so Neverhush checks when you come back to the window, and rarely in
    /// between. Every request counts towards a quota that would otherwise be used up before the evening.
    pub fn sync(&mut self) {
        let busy = self.syncing || !self.moves.is_empty() || !self.changing.is_empty();
        let watching = self.visible() && !self.ui.window().is_minimized();
        if busy || !watching || self.view().get_offline() || !self.api.has_login() {
            return;
        }
        let in_front = window::in_front(self.ui.window());
        let came_back = in_front && !self.in_front;
        self.in_front = in_front;
        let due = |last: Instant, minutes: u64| last.elapsed() > Duration::from_secs(60 * if came_back { 1 } else { minutes });
        let (lists_due, like_due) = (due(self.listed, 10), due(self.like_asked.get(), 3));
        if !lists_due && !like_due {
            return;
        }
        self.syncing = true;
        let (api, song) = (self.api.clone(), self.state.track.uri.clone());
        let likes_open = lists_due && self.open.uri == LIKES;
        if lists_due {
            self.listed = Instant::now();
        }
        if like_due {
            self.like_asked.set(Instant::now());
        }
        thread::spawn(move || {
            // Errors don't matter here, the next attempt comes soon.
            let news = News {
                lists: if lists_due { api.playlists().ok() } else { None },
                liked: if like_due && is_playable(&song) { api.is_liked(&song).ok().map(|on| (song, on)) } else { None },
                likes: if likes_open { api.tracks(LIKES, 0).ok() } else { None },
            };
            post(move |a| {
                a.syncing = false;
                // Our own changes that are still in flight take precedence.
                if Arc::ptr_eq(&a.api, &api) && api.has_login() && a.moves.is_empty() && a.changing.is_empty() {
                    a.synced(news);
                }
            });
        });
    }

    pub(super) fn synced(&mut self, news: News) {
        if let Some(lists) = news.lists {
            let open = |lists: &[Collection]| lists.iter().find(|c| c.uri == self.open.uri).cloned();
            if let (Some(old), Some(new)) = (open(&self.library), open(&lists)) {
                let stale = old.snapshot != new.snapshot;
                if stale {
                    // Before the library, so that it isn't read a second time for the check marks.
                    self.reload_open(new.snapshot);
                }
                if old.title != new.title {
                    self.view().set_list_title((&new.title).into());
                    self.header.title = new.title;
                }
            }
            self.listed = Instant::now();
            self.show_library(lists);
        }
        if let Some((song, on)) = news.liked
            && self.state.track.uri == song
        {
            self.view().set_liked(on);
        }
        if let Some((first, total)) = news.likes
            && self.open.uri == LIKES
        {
            self.renew_likes(&first, total);
        }
    }

    /// One request is enough to see whether Liked Songs are still the same.
    pub(super) fn compare_likes(&mut self) {
        let api = self.api.clone();
        thread::spawn(move || {
            // Errors don't matter here, the list from last time is already visible.
            if let Ok((first, total)) = api.tracks(LIKES, 0) {
                post(move |a| {
                    if a.open.uri == LIKES && Arc::ptr_eq(&a.api, &api) {
                        a.renew_likes(&first, total);
                    }
                });
            }
        });
    }

    fn renew_likes(&mut self, first: &[Track], total: usize) {
        if self.open.loading {
            return;
        }
        match renewed(&self.open.tracks, self.open.total, first, total) {
            Some(tracks) => self.replace_open(LIKES, tracks, total),
            None => self.reload_open(String::new()),
        }
    }

    /// Rereads the open list, as far as it was already loaded. Until then the old one stays.
    /// `snapshot` is the state that Spotify named most recently for the list.
    pub(super) fn reload_open(&mut self, snapshot: String) {
        if self.open.loading {
            return;
        }
        self.open.loading = true;
        self.open.snapshot = snapshot;
        let (api, uri, have) = (self.api.clone(), self.open.uri.clone(), self.open.tracks.len().max(1));
        // A list that was completely there should be so again, even if it has grown.
        let whole = self.open.complete();
        thread::spawn(move || {
            let (mut all, mut total) = (Vec::new(), 0);
            let mut read = || -> Result<(), Error> {
                while all.len() < have || (whole && all.len() < total) {
                    let pages = (have.max(if whole { total } else { 0 }) - all.len()).div_ceil(crate::spotify::PAGE).min(5);
                    let (tracks, count) = api.pages(&uri, all.len(), pages)?;
                    total = count;
                    if tracks.is_empty() {
                        break;
                    }
                    all.extend(tracks);
                }
                Ok(())
            };
            let result = read();
            post(move |a| {
                if a.open.uri != uri {
                    return;
                }
                a.open.loading = false;
                match result {
                    Ok(()) if a.moves.is_empty() => {
                        a.open.fails = 0;
                        a.replace_open(&uri, all, total);
                    }
                    Err(e @ (Error::Slow(_) | Error::Other(_))) => {
                        // What was there last time stays visible until it works.
                        a.open.snapshot.clear();
                        let wait = again_in(&e, a.open.fails).max(Duration::from_secs(10));
                        a.open.fails += 1;
                        Timer::single_shot(wait, move || {
                            post(move |a| {
                                if a.open.uri == uri {
                                    a.reload_open(a.snapshot(&uri));
                                }
                            });
                        });
                    }
                    _ => {}
                }
            });
        });
    }

    pub(super) fn replace_open(&mut self, uri: &str, tracks: Vec<Track>, total: usize) {
        if self.open.uri != uri {
            return;
        }
        if total != self.open.total || !same_songs(&tracks, &self.open.tracks) {
            self.open.tracks = tracks;
            self.open.total = total;
            self.show_songs();
        }
        self.keep_open();
    }

    // ---- Mini player ----

    /// Makes the window itself small instead of opening a second one. That saves memory and always shows the same
    /// state.
    pub fn set_mini(&mut self, on: bool) {
        let v = self.view();
        if on == v.get_mini() || (on && v.get_wizard() >= 0) {
            return;
        }
        if on {
            self.set_cinema(false);
            let w = self.ui.window();
            self.was_maximized = w.is_maximized();
            if self.was_maximized {
                w.set_maximized(false);
            }
            let size = MINI.map(|s| (s * w.scale_factor()).round() as i32);
            let to = window::mini_spot(w, self.settings.mini_at, size);
            self.before_mini = window::spot(self.ui.window());
            let v = self.view();
            v.set_menu_open(false);
            v.set_lib_menu(SharedString::default());
            v.set_sheet(SharedString::default());
            v.set_mini(true);
            window::set_mini(true);
            place(to, 12);
        } else {
            window::set_mini(false);
            v.set_mini(false);
            place(self.before_mini, 12);
        }
        self.tray.set_mini(on);
    }

    /// The user has moved the mini player.
    #[cfg_attr(unix, allow(dead_code))]
    pub fn mini_moved(&mut self) {
        if let Some([x, y, ..]) = window::spot(self.ui.window()).filter(|_| self.view().get_mini()) {
            self.settings.mini_at = Some([x, y]);
            self.save_soon();
        }
    }

    /// The heart in the mini player: into Liked Songs or back out, without asking.
    pub(super) fn quick_like(&mut self) {
        let uri = self.state.track.uri.clone();
        if !is_playable(&uri) {
            return;
        }
        let on = !self.view().get_liked();
        self.view().set_liked(on);
        self.background(
            move |api| Ok(api.set_liked(&uri, on).map(|()| uri)),
            move |a, result| match result {
                Ok(uri) => a.toast(liked_text(on, uri.starts_with("spotify:episode:"))),
                Err(e) => {
                    a.check_like();
                    a.failed(e);
                }
            },
        );
    }

    // ---- Sleep timer ----

    /// Minutes, 0 turns it off, -1 stops after the current song.
    pub(super) fn set_sleep(&mut self, minutes: i32) {
        audio::stop_lullaby();
        self.falling_asleep = false;
        self.sleep = match minutes {
            0 => None,
            1.. => Some(Sleep::At(Instant::now() + Duration::from_secs(minutes as u64 * 60), minutes)),
            _ => Some(Sleep::SongEnd),
        };
        self.view().set_sheet(SharedString::default());
        self.toast(&match minutes {
            0 => tr("Sleep timer is off").to_string(),
            1.. => fill("The music will fade out in {} minutes", &[&minutes]),
            _ => tr("The music stops after this song").to_string(),
        });
        self.show_sleep();
        if self.sleep.is_some() {
            self.timers.sleep.start(TimerMode::Repeated, Duration::from_secs(1), || post(App::sleep_tick));
        } else {
            self.timers.sleep.stop();
        }
    }

    fn sleep_left(&self) -> Option<Duration> {
        match self.sleep? {
            Sleep::At(end, _) => Some(end.saturating_duration_since(Instant::now())),
            // Without a current song there is no end to wait for.
            Sleep::SongEnd if !self.is_playing() || self.state.track.duration_ms == 0 => None,
            Sleep::SongEnd => {
                let left = self.state.track.duration_ms.saturating_sub(self.position());
                Some(Duration::from_millis(left).saturating_sub(BEFORE_END))
            }
        }
    }

    pub(super) fn show_sleep(&self) {
        let (mode, text) = match self.sleep {
            None => (0, String::new()),
            Some(Sleep::SongEnd) => (-1, tr("End of song").into()),
            Some(Sleep::At(end, minutes)) => {
                let left = end.saturating_duration_since(Instant::now()).as_secs();
                (minutes, format!("{} min", left.div_ceil(60)))
            }
        };
        let v = self.view();
        if v.get_sleep_text() != text {
            v.set_sleep_text(text.into());
        }
        v.set_sleep_mode(mode);
    }

    pub(super) fn sleep_tick(&mut self) {
        self.show_sleep();
        let Some(left) = self.sleep_left() else { return };
        if left.is_zero() && !self.falling_asleep {
            self.fall_asleep();
        } else if left <= FALL_ASLEEP && !self.falling_asleep && self.music() == Music::Here {
            self.falling_asleep = true;
            audio::lullaby(left, || post(App::fall_asleep));
        }
    }

    /// While waiting for the end of the song: the next song has already started.
    pub(super) fn sleep_next_song(&mut self, left: Duration) {
        if self.sleep != Some(Sleep::SongEnd) {
            return;
        }
        if left < Duration::from_secs(3) {
            // It ended on its own.
            self.fall_asleep();
        } else if self.falling_asleep {
            // Someone skipped, so the new one counts now.
            audio::stop_lullaby();
            self.falling_asleep = false;
        }
    }

    fn fall_asleep(&mut self) {
        if self.sleep.take().is_none() {
            return;
        }
        self.falling_asleep = false;
        self.timers.sleep.stop();
        // Permaplay must not start up again after a few minutes now.
        self.permaplay.sleep();
        if self.is_playing() {
            self.own_pause = true;
            self.command("pause", json!({}));
        }
        self.show_sleep();
        self.show_permaplay();
    }

    // ---- Keyboard shortcuts ----

    pub(super) fn apply_hotkeys(&mut self) {
        let all = &self.settings.hotkeys;
        let keys = hotkeys::ACTIONS.iter().enumerate().filter_map(|(i, a)| Some((i, *all.get(*a)?)));
        let keys = if self.settings.hotkeys_on { keys.collect() } else { Vec::new() };
        self.taken = self.hotkeys.set(keys, |i| post(move |a| a.hotkey(i)));
        self.show_hotkeys();
    }

    pub(super) fn show_hotkeys(&self) {
        let row = |(i, a): (usize, &&str)| Hotkey {
            name: hotkeys::title(a).into(),
            keys: self.settings.hotkeys.get(*a).map(Keys::label).unwrap_or_default().into(),
            taken: self.taken.contains(&i),
        };
        let v = self.view();
        v.set_hotkeys_on(self.settings.hotkeys_on);
        v.set_hotkeys(ModelRc::new(VecModel::from_iter(hotkeys::ACTIONS.iter().enumerate().map(row))));
    }

    pub(super) fn set_hotkeys_on(&mut self, on: bool) {
        self.settings.hotkeys_on = on;
        self.save_soon();
        self.view().set_recording(-1);
        self.apply_hotkeys();
    }

    /// Waits for new keys for this action, -1 cancels.
    pub(super) fn record_hotkey(&mut self, action: i32) {
        self.view().set_recording(action);
        if action < 0 {
            self.apply_hotkeys();
        } else {
            // Otherwise Windows intercepts the previous shortcuts before they arrive here.
            self.hotkeys.set(Vec::new(), |_| {});
        }
    }

    pub(super) fn press_hotkey(&mut self, text: &str, ctrl: bool, alt: bool, shift: bool) {
        let Some(action) = hotkeys::ACTIONS.get(self.view().get_recording() as usize) else { return };
        // Backspace and Del remove the shortcut.
        if matches!(text, "\u{8}" | "\u{7f}") && !(ctrl || alt || shift) {
            self.settings.hotkeys.remove(*action);
        } else {
            match Keys::pressed(text, ctrl, alt, shift) {
                Ok(keys) => {
                    self.settings.hotkeys.retain(|_, k| *k != keys);
                    self.settings.hotkeys.insert(action.to_string(), keys);
                }
                Err(Refused::Incomplete) => return,
                Err(Refused::TooCommon) => {
                    return self.toast(tr("Add two of Ctrl, Alt and Shift, or use an F key."));
                }
                Err(Refused::Types) => {
                    return self.toast(tr("You need these keys to type a character like @. Pick another key."));
                }
            }
        }
        self.save_soon();
        self.record_hotkey(-1);
    }

    pub(super) fn hotkey(&mut self, action: usize) {
        let louder = |by: i16| (i16::from(self.state.volume) + by).clamp(0, 100) as u8;
        match hotkeys::ACTIONS.get(action).copied().unwrap_or_default() {
            "play" => self.toggle_play(),
            "next" => self.command("skip_next", json!({})),
            "previous" => self.command("skip_prev", json!({})),
            "louder" => self.set_volume(louder(5)),
            "quieter" => self.set_volume(louder(-5)),
            // In a game you can't see the heart, so a second press doesn't remove the song again.
            "heart" if self.view().get_liked() => self.toast(&fill("Already in “{}”", &[&tr("Liked Songs")])),
            "heart" => self.quick_like(),
            _ => {}
        }
    }

    // ---- Folders ----

    /// Sidebar rows with folders.
    pub(super) fn folder_rows(&self, context: &str) -> Vec<Tile> {
        let uris: Vec<&str> = self.library.iter().map(|c| c.uri.as_str()).collect();
        let row = |line| match line {
            Line::List(n, inset) => Tile { inset, ..tile(&self.library[n], context) },
            Line::Folder(i, count) => {
                let f = &self.settings.folders[i];
                Tile {
                    uri: folders::uri(i).into(),
                    title: (&f.name).into(),
                    subtitle: if count == 1 { tr("1 playlist").into() } else { fill("{} playlists", &[&count]).into() },
                    folder: true,
                    open: f.open,
                    ..Default::default()
                }
            }
        };
        folders::lines(&self.settings.folders, &uris).into_iter().map(row).collect()
    }

    /// Highlights the playing playlist, or the folder if it is inside a collapsed one.
    pub(super) fn mark_library(&self, context: &str) {
        let hides = |uri: &str| {
            let folder = folders::index(uri).and_then(|i| self.settings.folders.get(i));
            folder.is_some_and(|f| !f.open && f.lists.iter().any(|l| l == context))
        };
        self.lists.library.mark_all(|row| !context.is_empty() && (row == context || hides(row)));
    }

    fn folders_changed(&mut self) {
        self.save_soon();
        self.show_library_rows();
    }

    pub(super) fn toggle_folder(&mut self, uri: &str) {
        if let Some(f) = folders::index(uri).and_then(|i| self.settings.folders.get_mut(i)) {
            f.open ^= true;
            self.folders_changed();
        }
    }

    /// Fills the sidebar menu with the folders, the current one gets a check mark.
    pub(super) fn show_folder_menu(&self, uri: &str) {
        let one = |(i, f): (usize, &Folder)| Output {
            id: folders::uri(i).into(),
            name: (&f.name).into(),
            current: f.lists.iter().any(|l| l == uri),
            ..Default::default()
        };
        self.view().set_folders(ModelRc::new(VecModel::from_iter(self.settings.folders.iter().enumerate().map(one))));
    }

    /// Clicking the folder it is in once more takes the playlist out.
    pub(super) fn put_in_folder(&mut self, folder: &str) {
        let list = self.view().get_lib_uri().to_string();
        let to = folders::index(folder);
        let inside = to.and_then(|i| self.settings.folders.get(i)).is_some_and(|f| f.lists.contains(&list));
        folders::put(&mut self.settings.folders, &list, to.filter(|_| !inside));
        self.folders_changed();
    }

    /// Creates a folder or renames the selected one.
    pub(super) fn save_folder(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let v = self.view();
        let (rename, uri) = (v.get_sheet() == "rename-folder", v.get_lib_uri().to_string());
        v.set_sheet(SharedString::default());
        if rename {
            if let Some(f) = folders::index(&uri).and_then(|i| self.settings.folders.get_mut(i)) {
                f.name = name.into();
            }
        } else {
            self.settings.folders.push(Folder { name: name.into(), open: true, lists: Vec::new() });
            if uri.starts_with("spotify:") {
                let last = self.settings.folders.len() - 1;
                folders::put(&mut self.settings.folders, &uri, Some(last));
            }
            self.view().set_library_kind(0);
        }
        self.folders_changed();
    }

    /// Dissolves a folder, its playlists then stand on their own again.
    pub(super) fn remove_folder(&mut self) {
        if let Some(i) = folders::index(&self.view().get_lib_uri()).filter(|i| *i < self.settings.folders.len()) {
            let gone = self.settings.folders.remove(i);
            self.toast(&fill("“{}” is gone, your playlists are still there", &[&gone.name]));
            self.folders_changed();
        }
    }

    // ---- Reordering ----

    /// Drags a song to the gap before `before`. It shows immediately, Spotify learns about it afterwards.
    pub(super) fn move_song(&mut self, from: i32, before: i32) {
        let (Ok(from), Ok(before)) = (usize::try_from(from), usize::try_from(before)) else { return };
        if !self.header.editable || self.open.arranged() || !self.may_edit() {
            return;
        }
        if pull(&mut self.open.tracks, from, before).is_none() {
            return;
        }
        self.lists.songs.pull(from, before);
        self.moves.push_back((self.open.uri.clone(), from, before));
        self.send_move();
    }

    /// Only one change at a time, otherwise the positions for the next one would be wrong.
    fn send_move(&mut self) {
        if self.moving || !self.api.has_login() {
            return;
        }
        let Some((list, from, before)) = self.moves.pop_front() else { return };
        self.moving = true;
        let api = self.api.clone();
        thread::spawn(move || {
            let result = api.move_in_playlist(&list, from, before);
            post(move |a| {
                a.moving = false;
                match result {
                    Ok(snapshot) => {
                        a.changed_myself(&list, &snapshot, |s| pull(&mut s.tracks, from, before).is_some());
                        a.send_move();
                    }
                    Err(e) => {
                        a.moves.clear();
                        a.failed(e);
                        // Show what actually applies again.
                        a.playlist_changed(&list);
                    }
                }
            });
        });
    }

    // ---- Recap ----

    /// After every event: is the same song still playing?
    pub(super) fn note_heard(&mut self) {
        let playing = self.is_playing();
        if let Some(heard) = self.meter.playing(Instant::now(), playing.then_some(&self.state.track)) {
            recap::write(&self.dir, &heard);
        }
    }

    pub(super) fn show_recap(&mut self, days: i32) {
        self.view().set_recap_days(days);
        let dir = self.dir.clone();
        thread::spawn(move || {
            let found = recap::read(&dir, days.max(0) as u64);
            post(move |a| {
                if a.view().get_recap_days() == days {
                    a.fill_recap(found);
                }
            });
        });
    }

    fn fill_recap(&mut self, found: recap::Recap) {
        let v = self.view();
        let artists = if found.artists == 1 { tr("1 artist").into() } else { fill("{} artists", &[&found.artists]) };
        let note = if found.songs == 0 {
            tr("What you play most will show up here soon. Neverhush is counting from now on.").into()
        } else {
            fill("{} of music, {} and {}", &[&length(found.ms), &count(found.songs), &artists])
        };
        v.set_recap_note(note.into());
        let most = found.people.first().map_or(1, |p| p.1.max(1)) as f32;
        let bars = found.people.iter().map(|(p, ms)| Bar {
            name: (&p.name).into(),
            uri: (&p.uri).into(),
            text: length(*ms).into(),
            share: *ms as f32 / most,
        });
        v.set_recap_artists(ModelRc::new(VecModel::from_iter(bars)));
        let row = |(t, n): &(Track, u64)| Song {
            album: if *n == 1 { tr("Played once").into() } else { fill("Played {} times", &[n]).into() },
            ..self.song_row(t, &self.state.track.uri)
        };
        self.lists.recap.set(found.top.iter().map(row).collect());
        self.recap = found.top.into_iter().map(|t| t.0).collect();
    }

    pub(super) fn clear_recap(&mut self) {
        recap::clear(&self.dir);
        self.toast(tr("Your recap is deleted"));
        self.show_recap(self.view().get_recap_days());
    }

    /// The UI puts the new report on the clipboard.
    pub(super) fn make_report(&mut self) {
        let v = self.view();
        v.set_report(crate::report::text(&self.dir, &v.get_player(), &v.get_trouble()).into());
        self.toast(tr("Report copied, you can paste it now"));
    }

    /// On exit: still count the current song and don't get stuck at low volume.
    fn finish(&mut self) {
        audio::stop_lullaby();
        if self.falling_asleep {
            // Windows remembers the volume, it has to be right again before exiting.
            thread::sleep(Duration::from_millis(150));
        }
        if let Some(heard) = self.meter.finish(Instant::now()) {
            recap::write(&self.dir, &heard);
        }
        self.settings.save(&self.dir);
    }
}

pub fn finish() {
    APP.with_borrow_mut(|app| app.as_mut().map(App::finish));
}

/// What a sync returned. `None` means: no response.
pub(super) struct News {
    pub lists: Option<Vec<Collection>>,
    pub liked: Option<(String, bool)>,
    pub likes: Option<(Vec<Track>, usize)>,
}

fn same_songs(a: &[Track], b: &[Track]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.uri == b.uri)
}

/// New position for a window that extends beyond the area. It only gets smaller if it doesn't fit otherwise.
fn fitted([left, top, w, h]: window::Spot, [x, y, width, height]: window::Spot) -> Option<window::Spot> {
    if w <= width && h <= height {
        let to = [left.clamp(x, x + width - w), top.clamp(y, y + height - h), w, h];
        return (to != [left, top, w, h]).then_some(to);
    }
    let [w, h] = [(w, width), (h, height)].map(|(own, space)| own.min(space * 24 / 25));
    Some([x + (width - w) / 2, y + (height - h) / 2, w, h])
}

/// Moves the window into place as soon as the new size limits apply. That takes a frame or two.
fn place(to: Option<window::Spot>, tries: u32) {
    let Some(to) = to else { return };
    Timer::single_shot(Duration::from_millis(20), move || {
        post(move |a| {
            if window::put(a.ui.window(), to) || tries == 0 {
                if !a.view().get_mini() && std::mem::take(&mut a.was_maximized) {
                    a.ui.window().set_maximized(true);
                }
            } else {
                place(Some(to), tries - 1);
            }
        });
    });
}

fn length(ms: u64) -> String {
    match recap::hours(ms) {
        (0, minutes) => fill("{} min", &[&minutes]),
        (hours, minutes) => fill("{} h {} min", &[&hours, &minutes]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_too_big_shrinks_into_the_middle() {
        assert_eq!(fitted([240, 60, 1440, 900], [0, 0, 1920, 1032]), None);
        // Fits, but sticks out at the bottom.
        assert_eq!(fitted([208, 208, 1440, 900], [0, 0, 1920, 1032]), Some([208, 132, 1440, 900]));
        // Full HD at 150 percent, as on many laptops.
        assert_eq!(fitted([-120, -150, 2160, 1350], [0, 0, 1920, 1008]), Some([38, 20, 1843, 967]));
    }
}
