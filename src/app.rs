//! Connects Soloist, Web API, Permaplay and UI. Runs entirely on the UI thread, everything slow happens in separate
//! threads and reports back via `post`.

use crate::audio::{self, Listener};
use crate::config::{Look, STANDARD, Settings};
use crate::hotkeys::Hotkeys;
use crate::update::{self, News as Update, Release, Updater};
use crate::hints;
use crate::kept::{Kept, Songs, renewed};
use crate::lang::{self, fill, tr};
use crate::cover::{self, Kind};
use crate::members::Members;
use crate::model::{Collection, Covers, Device, Sort, Track, arrange, clock, fold, matches, split_uri, words};
use crate::permaplay::{Action, Echoes, Music, Permaplay, Rules, Status};
use crate::recap::Meter;
use crate::rows::{self, Rows, model, song, tile, with_cover};
use crate::smart::{self, Smart};
use crate::soloist::{DEVICE, Event, PlayState, Remote, Trouble};
use crate::spotify::{Api, Details, Error, Found, REDIRECT, Profile};
use crate::{AppWindow, Do, Output, Page, Shelf, Song, SoundApp, Tile, Tray, View, window};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

mod extras;
mod dj;
mod library;
pub use extras::finish;
use extras::Sleep;

pub const LIKES: &str = "spotify:likes:me";
pub const EPISODES: &str = "spotify:episodes:me";
pub const RECENT: &str = "spotify:recent:me";
pub const QUEUE: &str = "spotify:queue:me";
/// Spotify's DJ. It talks between the songs and has no list that could be shown, so it can only be played.
const DJ: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";
const PORTAL: &str = "https://developer.spotify.com/dashboard";
const KEY_PORTAL: &str = "https://developer.spotify.com/dashboard/soloist";

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs something on the UI thread. Always deferred, so that nothing gets in its own way.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        APP.with_borrow_mut(|app| {
            if let Some(app) = app {
                f(app);
            }
        });
    });
}

#[derive(Clone, PartialEq)]
struct Place {
    page: Page,
    uri: String,
}

/// The opened playlist, the album or one of the app's own lists.
#[derive(Default)]
struct Open {
    uri: String,
    tracks: Vec<Track>,
    total: usize,
    loading: bool,
    /// Consecutive failed attempts, after that it retries at growing intervals.
    fails: u32,
    /// The playlist's snapshot when reading began.
    snapshot: String,
    filter: String,
    sort: Sort,
    reverse: bool,
}

impl Open {
    fn complete(&self) -> bool {
        self.uri == QUEUE || (self.total > 0 && self.tracks.len() >= self.total)
    }

    /// Filtering and sorting need all songs, not just the ones already scrolled to.
    fn arranged(&self) -> bool {
        self.sort != Sort::Original || self.reverse || !self.filter.trim().is_empty()
    }

    fn order(&self) -> Vec<usize> {
        arrange(&self.tracks, &self.filter, self.sort, self.reverse)
    }
}

struct Lists {
    library: Rc<Rows<Tile>>,
    quick: Rc<Rows<Tile>>,
    shelves: Vec<Rc<Rows<Tile>>>,
    found_shelves: Vec<Rc<Rows<Tile>>>,
    hints: Rc<Rows<Tile>>,
    songs: Rc<Rows<Song>>,
    found: Rc<Rows<Song>>,
    queue: Rc<Rows<Song>>,
    up_next: Rc<Rows<Song>>,
    /// Playlists that songs can be added to.
    own: Rc<Rows<Tile>>,
    profile_songs: Rc<Rows<Song>>,
    recap: Rc<Rows<Song>>,
    profile_shelves: Vec<Rc<Rows<Tile>>>,
}

/// The intro lasts this many seconds, as in `ui/intro.slint`.
const INTRO: f32 = 2.95;

#[derive(Default)]
struct Timers {
    progress: Timer,
    beat: Timer,
    toast: Timer,
    egg: Timer,
    save: Timer,
    volume: Timer,
    sleep: Timer,
    sync: Timer,
    learn: Timer,
    waits: Timer,
    intro: Timer,
}

pub struct App {
    ui: AppWindow,
    tray: Tray,
    dir: PathBuf,
    settings: Settings,
    updater: Updater,
    /// What the version waiting to be installed brings.
    coming: Vec<Release>,
    remote: Remote,
    listener: Listener,
    api: Arc<Api>,
    permaplay: Permaplay,
    state: PlayState,
    /// Point in time at which `state.position_ms` was valid.
    anchor: Instant,
    ready: bool,
    /// After a restart, Spotify sometimes still reports our own old playback as another device.
    ghost: bool,
    /// Consecutive unsuccessful start attempts.
    tries: u32,
    /// A crossfade is running until then, new decisions wait.
    busy_until: Instant,
    /// The next pause comes from Permaplay, not from the user.
    own_pause: bool,
    queue: Vec<Track>,
    library: Vec<Collection>,
    members: Members,
    kept: Kept,
    learning: bool,
    /// The playlist that is currently being read.
    reading: String,
    /// Pages already read from the playlist that is currently in progress.
    pages_read: usize,
    /// Has Spotify sent the playlists since signing in?
    library_known: bool,
    /// Spotify wants a break or the network is having trouble, reading the library is on hold.
    sync_stuck: Option<String>,
    /// Breaks that are being counted down on screen.
    waits: Vec<Wait>,
    /// Playlists that are currently being changed.
    changing: HashSet<String>,
    /// When the playlists were last fetched.
    listed: Instant,
    /// When Neverhush last asked about the heart.
    like_asked: Cell<Instant>,
    /// Was the window in front at the last look?
    in_front: bool,
    /// A sync with the phone is currently running.
    syncing: bool,
    /// Saved albums and podcasts, `None` until they are loaded.
    saved: Option<[Vec<Collection>; 2]>,
    /// The artists you follow, and whether Spotify was asked about them since the start.
    followed: Option<Vec<Collection>>,
    followed_asked: bool,
    /// What Spotify said about the playlist whose details are being changed.
    details: Details,
    /// The picture that was picked for it, as a finished JPEG.
    picture: Option<Vec<u8>>,
    library_filter: String,
    /// Recently opened profiles, the newest at the end. This way paging back doesn't reload anything.
    profiles: Vec<Profile>,
    /// Names for profile addresses. For other users, Spotify only includes them in their playlists.
    names: HashMap<String, String>,
    /// Header of the open list.
    header: Collection,
    /// Songs last started from Liked Songs or history. Spotify names no context for these.
    source: (String, Vec<String>),
    /// Other device that is being controlled from here, and since when.
    away: Option<(String, Instant)>,
    devices: Vec<Device>,
    outputs: Vec<(String, String)>,
    /// Song and position where playback resumes after a restart of Soloist.
    rejoin: Option<(String, u64)>,
    found: Found,
    /// The text `found` belongs to, and the one Spotify was asked about last.
    found_for: String,
    asked: String,
    /// Suggestions below the search box, and what was picked from them last.
    hints: Vec<Collection>,
    searches: Vec<Collection>,
    place: Place,
    history: Vec<Place>,
    open: Open,
    lists: Lists,
    timers: Timers,
    heard: Vec<(String, Instant)>,
    echoes: Echoes,
    /// Cover the background currently comes from, and which of the two images is visible.
    backdrop: (String, bool),
    volume_before_mute: u8,
    /// When the user last changed repeat.
    repeat_set: Option<Instant>,
    was_full: bool,
    was_maximized: bool,
    smart: Smart,
    keys: String,
    /// Position of the large window while the mini player is visible.
    before_mini: Option<window::Spot>,
    sleep: Option<Sleep>,
    /// The music is currently fading down.
    falling_asleep: bool,
    hotkeys: Hotkeys,
    /// Actions whose keys another program is already using.
    taken: Vec<usize>,
    /// Moved songs that Spotify doesn't know about yet: playlist, old position, new gap.
    moves: VecDeque<(String, usize, usize)>,
    moving: bool,
    meter: Meter,
    /// Songs in the open recap
    recap: Vec<Track>,
}

/// Quiet period after a manual pause, 0 means until the next play.
fn hold(minutes: u16) -> Option<Duration> {
    (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60))
}

/// If the Web API wants a break, the player on this PC starts the music itself. It only takes a single address, so
/// what comes after the song is up to Spotify.
fn or_directly(started: Result<(), Error>, player: Option<Remote>, uri: &str) -> Result<(), Error> {
    match (started, player) {
        (Err(Error::Slow(_)), Some(player)) => {
            player.send("play", json!({ "uri": uri }));
            Ok(())
        }
        (other, _) => other,
    }
}

/// Names under which the library and the start page are kept.
const LIBRARY: &str = "library";
/// What was picked from the search suggestions last.
const SEARCHES: &str = "searches";
const START: &str = "start";
/// Whose lists these are.
const OWNER: &str = "owner";

fn is_book(c: &Collection) -> bool {
    c.uri.starts_with("spotify:audiobook:")
}

/// Everything for the shelves on the start page: heard recently, played often, saved albums and podcasts. The podcasts
/// also contain the audiobooks.
type StartPage = (Vec<Collection>, Vec<Collection>, [Vec<Collection>; 2]);

/// `None` stands for a shelf that Spotify didn't hand out.
fn start_page(api: &Api) -> Result<[Option<Vec<Collection>>; 5], Error> {
    /// One missing shelf doesn't matter, but during a break all of them would be missing.
    fn or_none<T>(shelf: Result<T, Error>) -> Result<Option<T>, Error> {
        if let Err(e @ Error::Slow(..=120)) = shelf { Err(e) } else { Ok(shelf.ok()) }
    }
    let recent = or_none(api.recent())?;
    let mut albums = Vec::<Collection>::new();
    let known = recent.is_some();
    for t in recent.into_iter().flatten().filter(|t| !t.album_uri.is_empty()) {
        if !albums.iter().any(|a| a.uri == t.album_uri) {
            albums.push(Collection {
                uri: t.album_uri,
                title: t.album,
                subtitle: t.artist,
                by: t.by.first().cloned(),
                covers: t.covers,
                ..Default::default()
            });
        }
    }
    let top = or_none(api.top_tracks())?.map(|top| {
        let one = |t: Track| Collection { uri: t.uri, title: t.title, subtitle: t.artist, covers: t.covers, ..Default::default() };
        top.into_iter().map(one).collect()
    });
    Ok([known.then_some(albums), top, or_none(api.saved_albums())?, or_none(api.saved_shows())?, or_none(api.saved_books())?])
}

/// Where it says that Spotify wants a break.
#[derive(Clone, Copy, PartialEq)]
enum Hint {
    /// In the wizard and above the playlists.
    Sync,
    Home,
    Songs,
}

struct Wait {
    place: Hint,
    /// In seconds since 1970.
    until: u64,
    /// If there is something else by now, it is left alone.
    shown: String,
}

/// The error and what Neverhush does about it.
fn and_then(e: &Error) -> String {
    match e {
        Error::Slow(5400..) => fill("{} Neverhush then carries on by itself.", &[e]),
        _ => fill("{} Neverhush will try again shortly.", &[e]),
    }
}

/// When to try again after an error: when Spotify says so, otherwise with growing distance.
fn again_in(e: &Error, attempt: u32) -> Duration {
    Duration::from_secs(if let Error::Slow(s) = e { *s } else { 2 << attempt.min(4) })
}

impl App {
    pub fn start(ui: AppWindow, tray: Tray, dir: PathBuf, settings: Settings, remote: Remote, listener: Listener) {
        let session = dir.join("spotify.session");
        // "login" in the demo script simulates the sign-in only arriving while the app is already running.
        #[cfg(feature = "demo")]
        let session = if std::env::var("NEVERHUSH_DEMO").is_ok_and(|s| s.contains(" login ")) { dir.join("missing") } else { session };
        let api = Arc::new(Api::new(&settings.client_id, session));
        let lists = Lists {
            library: Rows::new(Kind::ROW, None),
            quick: Rows::new(Kind::QUICK, None),
            shelves: Vec::new(),
            found_shelves: Vec::new(),
            hints: Rows::new(Kind::ROW, None),
            songs: Rows::new(Kind::ROW, Some(|| post(App::load_more))),
            found: Rows::new(Kind::ROW, None),
            queue: Rows::new(Kind::ROW, None),
            up_next: Rows::new(Kind::ROW, None),
            own: Rows::new(Kind::ROW, None),
            profile_songs: Rows::new(Kind::ROW, None),
            recap: Rows::new(Kind::ROW, None),
            profile_shelves: Vec::new(),
        };
        let members = Members::load(&dir);
        let kept = Kept::new(&dir);
        let updater = Updater::start(&dir, settings.auto_update, |news| post(move |a| a.show_update(news)));
        let mut app = App {
            ui,
            tray,
            dir,
            updater,
            coming: Vec::new(),
            remote,
            listener,
            api,
            permaplay: Permaplay::new(Rules { manual_hold: hold(settings.hold_minutes), ..Rules::default() }),
            state: PlayState::default(),
            anchor: Instant::now(),
            ready: false,
            ghost: settings.played_here,
            tries: 0,
            busy_until: Instant::now(),
            own_pause: false,
            queue: Vec::new(),
            library: Vec::new(),
            members,
            kept,
            learning: false,
            reading: String::new(),
            pages_read: 0,
            library_known: false,
            sync_stuck: None,
            waits: Vec::new(),
            changing: HashSet::new(),
            listed: Instant::now(),
            like_asked: Cell::new(Instant::now()),
            in_front: false,
            syncing: false,
            saved: None,
            followed: None,
            followed_asked: false,
            details: Details::default(),
            picture: None,
            library_filter: String::new(),
            header: Collection::default(),
            source: Default::default(),
            away: None,
            devices: Vec::new(),
            outputs: Vec::new(),
            rejoin: None,
            found: Found::default(),
            found_for: String::new(),
            asked: String::new(),
            hints: Vec::new(),
            searches: Vec::new(),
            profiles: Vec::new(),
            names: HashMap::new(),
            place: Place { page: Page::Start, uri: String::new() },
            history: Vec::new(),
            open: Open::default(),
            lists,
            timers: Timers::default(),
            heard: Vec::new(),
            echoes: Echoes::default(),
            backdrop: (String::new(), false),
            volume_before_mute: 50,
            repeat_set: None,
            was_full: false,
            was_maximized: false,
            smart: Smart::default(),
            keys: String::new(),
            before_mini: None,
            sleep: None,
            falling_asleep: false,
            hotkeys: Hotkeys::default(),
            taken: Vec::new(),
            moves: VecDeque::new(),
            moving: false,
            meter: Meter::default(),
            recap: Vec::new(),
            settings,
        };
        app.bind();
        app.note_version();
        app.show_look(false);
        app.apply_hotkeys();
        app.set_permaplay(app.settings.permaplay);
        if app.api.has_login() {
            app.load_library();
        }
        APP.set(Some(app));
    }

    fn view(&self) -> View<'_> {
        self.ui.global::<View>()
    }

    /// Connects lists and buttons to the UI, once.
    fn bind(&self) {
        let v = self.view();
        v.set_library(model(&self.lists.library));
        v.set_quick(model(&self.lists.quick));
        v.set_songs(model(&self.lists.songs));
        v.set_found_songs(model(&self.lists.found));
        v.set_hints(model(&self.lists.hints));
        v.set_queue(model(&self.lists.queue));
        v.set_up_next(model(&self.lists.up_next));
        v.set_own_lists(model(&self.lists.own));
        v.set_profile_songs(model(&self.lists.profile_songs));
        v.set_recap_songs(model(&self.lists.recap));
        v.set_loudness((&self.settings.sound.loudness).into());
        v.set_hold_minutes(self.settings.hold_minutes.into());
        v.set_exclusive(self.settings.sound.exclusive);
        v.set_redirect(REDIRECT.into());
        v.set_client_id((&self.settings.client_id).into());
        v.set_close_to_tray(self.settings.close_to_tray);
        v.set_auto_update(self.settings.auto_update);
        v.set_updates_itself(update::possible());
        v.set_version(env!("CARGO_PKG_VERSION").into());
        v.set_player_signed(crate::soloist::SIGNED);
        v.set_hotkeys_possible(crate::hotkeys::possible());
        v.set_connected(self.api.has_login());
        v.set_language(lang::current().into());
        self.show_player("starting");
        // Anyone who is already set up shouldn't see the wizard again. Whoever closed Neverhush while it was still
        // reading the playlists ends up there again.
        v.set_wizard(match (self.settings.welcomed, self.settings.client_id.is_empty()) {
            (true, _) => -1,
            (false, true) => 0,
            (false, false) => if self.api.has_login() { 5 } else { 3 },
        });
        self.show_sync();

        let d = self.ui.global::<Do>();
        d.on_toggle_play(|| post(App::toggle_play));
        d.on_next(|| post(|a| a.command("skip_next", json!({}))));
        d.on_previous(|| post(|a| a.command("skip_prev", json!({}))));
        d.on_skip_by(|secs| post(move |a| a.skip_by(secs)));
        d.on_seek(|v| post(move |a| a.seek(v)));
        d.on_set_volume(|v| post(move |a| a.set_volume((v * 100.0).round() as u8)));
        d.on_toggle_mute(|| post(App::toggle_mute));
        d.on_toggle_shuffle(|| post(App::toggle_shuffle));
        d.on_cycle_repeat(|| post(App::cycle_repeat));
        d.on_toggle_permaplay(|| post(|a| a.set_permaplay(!a.permaplay.enabled())));
        d.on_toggle_like(|| post(App::toggle_like));
        d.on_open_add(|| post(|a| a.show_members()));
        d.on_open_heart(|| post(App::open_heart));
        d.on_go(|page| post(move |a| a.visit(Place { page, uri: String::new() })));
        d.on_back(|| post(App::back));
        d.on_open(|uri| post(move |a| a.open(&uri)));
        d.on_open_person(|uri, name| post(move |a| a.open_person(&uri, &name)));
        d.on_open_me(|| {
            post(|a| a.background(|api| Ok(api.me()), |a, id| a.open_person(&format!("spotify:user:{id}"), &a.view().get_account())))
        });
        d.on_menu_opened(|uri| post(move |a| a.show_menu_people(&uri)));
        d.on_play(|uri| post(move |a| a.play_or_pause(&uri)));
        d.on_play_song(|uri| post(move |a| a.play_song(&uri)));
        d.on_play_queued(|i| post(move |a| a.play_queued(i as usize)));
        d.on_add_to_queue(|uri, title| post(move |a| a.add_to_queue(&uri, &title)));
        d.on_search(|q| post(move |a| a.search(&q)));
        d.on_suggest(|| post(|a| a.suggest()));
        d.on_look_up(|q| post(move |a| a.look_up(&q)));
        d.on_open_hint(|i| post(move |a| a.open_hint(i as usize)));
        d.on_forget_searches(|| post(App::forget_searches));
        d.on_connect(|id| post(move |a| a.connect(&id)));
        d.on_cancel_connect(|| post(|a| a.view().set_connecting(false)));
        d.on_disconnect(|| post(App::disconnect));
        d.on_open_portal(|| window::browse(PORTAL));
        d.on_open_key_portal(|| window::browse(KEY_PORTAL));
        d.on_set_language(|code| post(move |a| a.set_language(&code)));
        d.on_open_wizard(|step| post(move |a| a.open_wizard(step)));
        d.on_install_player(|| post(App::install_player));
        d.on_save_key(|key| post(move |a| a.save_key(&key)));
        d.on_finish(|| post(App::finish_wizard));
        d.on_copied(|| post(|a| a.toast(tr("Copied"))));
        d.on_set_auto_update(|on| post(move |a| a.set_auto_update(on)));
        d.on_update_now(|| post(App::update_now));
        d.on_open_changes(|| post(|a| a.open_changes()));
        d.on_set_close_to_tray(|on| post(move |a| a.set_close_to_tray(on)));
        d.on_set_yields(|app, on| post(move |a| a.set_yields(&app, on)));
        d.on_egg(|what| post(move |a| a.egg(&what)));
        d.on_filter(|text| post(move |a| a.filter(&text)));
        d.on_sort(|by| post(move |a| a.sort(by)));
        d.on_filter_library(|text| post(move |a| a.filter_library(&text)));
        d.on_show_library(|kind| {
            post(move |a| {
                a.view().set_library_kind(kind);
                if kind == 3 {
                    a.load_followed();
                }
                a.show_library_rows();
            })
        });
        d.on_toggle_save(|| post(App::toggle_save));
        d.on_toggle_follow(|| post(App::toggle_follow));
        d.on_open_details(|uri| post(move |a| a.open_details(&uri)));
        d.on_save_details(|name, about, public| post(move |a| a.save_details(&name, &about, public)));
        d.on_delete_playlist(|| post(App::delete_playlist));
        d.on_pick_picture(|| post(|a| a.pick_picture()));
        d.on_wish(|text| post(move |a| a.wish(&text)));
        d.on_like_song(|uri| post(move |a| a.like_song(&uri)));
        d.on_add_to_playlist(|list| post(move |a| a.toggle_in_playlist(&list)));
        d.on_create_playlist(|name| post(move |a| a.create_playlist(&name)));
        d.on_remove_song(|uri| post(move |a| a.remove_song(&uri)));
        d.on_relogin(|| post(|a| a.connect(&a.settings.client_id.clone())));
        d.on_load_devices(|| post(App::load_devices));
        d.on_use_device(|id| post(move |a| a.use_device(&id)));
        d.on_set_output(|id| post(move |a| a.set_output(&id)));
        d.on_set_hold(|minutes| post(move |a| a.set_hold(minutes)));
        d.on_set_exclusive(|on| {
            post(move |a| {
                a.settings.sound.exclusive = on;
                a.view().set_exclusive(on);
                a.apply_sound();
            })
        });
        d.on_set_loudness(|level| post(move |a| a.set_loudness(&level)));
        d.on_show_kind(|kind| post(move |a| a.show_kind(kind)));
        d.on_set_look(|look| post(move |a| a.set_look(&look)));
        d.on_set_colour(|c| post(move |a| a.set_colour([c.red(), c.green(), c.blue()])));
        d.on_set_hex(|text| post(move |a| a.set_hex(&text)));
        d.on_set_calm(|on| post(move |a| a.set_calm(on)));
        d.on_art_changed(|| post(App::show_track));
        d.on_minimize(|| post(|a| a.ui.window().set_minimized(true)));
        d.on_toggle_maximize(|| post(|a| a.ui.window().set_maximized(!a.ui.window().is_maximized())));
        d.on_set_cinema(|on| post(move |a| a.set_cinema(on)));
        d.on_close(|| post(App::close));
        d.on_make_report(|| post(App::make_report));
        d.on_set_mini(|on| post(move |a| a.set_mini(on)));
        d.on_quick_like(|| post(App::quick_like));
        d.on_set_sleep(|minutes| post(move |a| a.set_sleep(minutes)));
        d.on_set_hotkeys_on(|on| post(move |a| a.set_hotkeys_on(on)));
        d.on_record_hotkey(|action| post(move |a| a.record_hotkey(action)));
        d.on_press_hotkey(|text, ctrl, alt, shift| post(move |a| a.press_hotkey(&text, ctrl, alt, shift)));
        d.on_toggle_folder(|uri| post(move |a| a.toggle_folder(&uri)));
        d.on_library_menu(|uri| {
            post(move |a| {
                a.view().set_lib_mine(a.is_mine(&uri));
                a.show_folder_menu(&uri);
            })
        });
        d.on_put_in_folder(|folder| post(move |a| a.put_in_folder(&folder)));
        d.on_save_folder(|name| post(move |a| a.save_folder(&name)));
        d.on_remove_folder(|| post(App::remove_folder));
        d.on_move_song(|from, before| post(move |a| a.move_song(from, before)));
        d.on_show_recap(|days| post(move |a| a.show_recap(days)));
        d.on_clear_recap(|| post(App::clear_recap));
        self.ui.window().on_close_requested(|| {
            post(App::close);
            slint::CloseRequestResponse::KeepWindowShown
        });

        self.tray.on_show_window(|| post(App::show_window));
        self.tray.on_toggle_play(|| post(App::toggle_play));
        self.tray.on_next(|| post(|a| a.command("skip_next", json!({}))));
        self.tray.on_toggle_permaplay(|| post(|a| a.set_permaplay(!a.permaplay.enabled())));
        self.tray.on_toggle_mini(|| {
            post(|a| {
                a.show_window();
                a.set_mini(!a.view().get_mini());
            })
        });
        self.tray.on_quit(|| {
            let _ = slint::quit_event_loop();
        });
    }

    // ---- Window ----

    pub fn show_window(&mut self) {
        let _ = self.ui.show();
        self.ui.window().set_minimized(false);
        window::polish(self.ui.window());
        rows::refresh(self.ui.window().scale_factor());
        self.show_track();
        self.update_timers();
        self.sync();
        if !self.timers.sync.running() {
            self.timers.sync.start(TimerMode::Repeated, Duration::from_secs(5), || post(App::sync));
        }
    }

    /// The intro plays once per program start, not every time the window opens and not with reduced animations.
    pub fn prepare_intro(&self) {
        let demo = cfg!(feature = "demo") && std::env::var_os("NEVERHUSH_DEMO").is_some();
        self.view().set_intro(!demo && !self.calm());
    }

    /// Starts once the window is up. The fixed tick rate is easy on the CPU: Slint draws its own animations as fast as
    /// it can.
    pub fn play_intro(&self) {
        let began = Instant::now() + Duration::from_millis(150);
        self.view().set_intro_time(0.0);
        self.timers.intro.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            post(move |a| {
                let time = Instant::now().saturating_duration_since(began).as_secs_f32();
                a.view().set_intro_time(time);
                if time >= INTRO || !a.view().get_intro() {
                    a.view().set_intro(false);
                    a.timers.intro.stop();
                }
            });
        });
    }

    pub fn set_offline(&mut self, offline: bool) {
        self.view().set_offline(offline);
    }

    fn close(&mut self) {
        if !self.settings.close_to_tray {
            let _ = slint::quit_event_loop();
            return;
        }
        self.set_cinema(false);
        let _ = self.ui.hide();
        // While hidden, Neverhush needs no images, the window fetches them again when it opens.
        let v = self.view();
        v.set_full(false);
        v.set_cover_large(Default::default());
        rows::trim();
        self.update_timers();
    }

    /// Full screen with just the cover. Afterwards the view it came from is back.
    fn set_cinema(&mut self, on: bool) {
        if on == self.view().get_cinema() {
            return;
        }
        if on {
            self.was_full = self.view().get_full();
            // From a maximized window, Windows would leave the taskbar's space free.
            self.was_maximized = self.ui.window().is_maximized();
            if self.was_maximized {
                self.ui.window().set_maximized(false);
            }
            window::set_fullscreen(self.ui.window(), true);
        }
        let v = self.view();
        v.set_full(on || self.was_full);
        v.set_cinema(on);
        self.ui.window().set_fullscreen(on);
        if !on {
            window::set_fullscreen(self.ui.window(), false);
            if self.was_maximized {
                self.ui.window().set_maximized(true);
            }
        }
        // In full screen the background always comes from the cover.
        if on && self.settings.look != Look::Cover {
            self.backdrop.0.clear();
            self.show_track();
        } else if self.settings.look != Look::Cover {
            self.show_look(true);
        }
    }

    fn visible(&self) -> bool {
        self.ui.window().is_visible()
    }

    fn update_timers(&self) {
        if !(self.is_playing() && self.visible()) {
            self.timers.progress.stop();
            self.timers.beat.stop();
            self.show_progress();
            return;
        }
        if !self.timers.progress.running() {
            self.timers.progress.start(TimerMode::Repeated, Duration::from_millis(500), || post(|a| a.show_progress()));
        }
        if self.calm() {
            self.timers.beat.stop();
        } else if !self.timers.beat.running() {
            self.timers.beat.start(TimerMode::Repeated, Duration::from_millis(110), || {
                post(|a| {
                    if !a.ui.window().is_minimized() {
                        let v = a.view();
                        v.set_beat(v.get_beat().wrapping_add(1) % 360);
                    }
                });
            });
        }
    }

    fn toast(&self, text: &str) {
        self.view().set_toast(text.into());
        self.timers.toast.start(TimerMode::SingleShot, Duration::from_millis(3500), || {
            post(|a| a.view().set_toast(SharedString::default()));
        });
    }

    // ---- Events from Soloist ----

    pub fn on_event(&mut self, event: Event) {
        #[cfg(feature = "demo")]
        trace(&format!("{event:?}"));
        match event {
            Event::Auth { logged_in } => {
                if logged_in && !self.ready {
                    // Before sign-in, Soloist rejects these queries.
                    self.remote.cmd("get_state");
                    self.remote.send("get_queue", json!({ "limit": 50 }));
                }
                self.ready = logged_in;
                if logged_in && self.rejoin.is_some() {
                    // After sign-in, Soloist needs a moment before it shows up as a device.
                    self.busy_until = Instant::now() + Duration::from_secs(5);
                    Timer::single_shot(Duration::from_millis(1200), || post(|a| a.resume_music(false)));
                }
                self.show_player(if logged_in { "ready" } else { "pair" });
                thread::spawn(audio::repair_volume);
            }
            Event::Playing(state) => {
                let was = self.music();
                self.anchor = Instant::now();
                self.ghost &= state.track.uri.is_empty() || Some(&state.track.uri) == self.settings.last_track.as_ref();
                let repeat = self.settled_repeat(state.repeat.clone());
                let volume = audio::true_volume(state.volume);
                self.state = PlayState { repeat, volume, ..state };
                self.came_home();
                self.keep_volume();
                self.music_changed(was);
                self.remember();
                self.show_track();
                self.show_context();
                self.show_options();
            }
            Event::Status(status) => {
                let was = self.music();
                self.anchor_now();
                self.state.speed = if status == "playing" { 1.0 } else { 0.0 };
                self.state.status = status;
                self.music_changed(was);
            }
            Event::Track(track) => {
                let left = self.state.track.duration_ms.saturating_sub(self.position());
                self.state.track = track;
                self.state.position_ms = 0;
                self.anchor = Instant::now();
                self.remember();
                self.show_track();
                self.show_context();
                self.sleep_next_song(Duration::from_millis(left));
                self.smart_step();
            }
            Event::Context { uri, name } => {
                self.state.context = uri;
                self.state.context_name = name;
                self.remember();
                self.show_context();
            }
            Event::Position { ms, speed } => {
                self.state.position_ms = ms;
                self.state.speed = speed;
                self.anchor = Instant::now();
                self.show_progress();
            }
            Event::Volume(v) => {
                self.state.volume = audio::true_volume(v);
                self.keep_volume();
                self.show_options();
            }
            Event::Active(active) => {
                let was = self.music();
                self.anchor_now();
                self.state.active = active;
                self.came_home();
                self.music_changed(was);
            }
            Event::Options { shuffle, repeat } => {
                self.state.shuffle = shuffle;
                self.state.repeat = self.settled_repeat(repeat);
                self.show_options();
            }
            Event::Queue(tracks) => self.show_queue(tracks),
            Event::Rejected(why) if self.ready => {
                self.toast(&fill("Spotify rejected this: {}", &[&why]));
                // The buttons show the requested state immediately, now the real state counts again.
                self.repeat_set = None;
                self.remote.cmd("get_state");
            }
            Event::Rejected(_) => {}
            Event::Loading(percent) => {
                self.view().set_player_percent(percent as i32);
                self.show_player("loading");
            }
            Event::KeySaved(Ok(())) => self.show_player("starting"),
            Event::KeySaved(Err(why)) => {
                self.show_player("key");
                self.toast(&why);
            }
            Event::Down(trouble) => {
                self.ready = false;
                let was = self.music();
                self.state.status = "idle".into();
                self.music_changed(was);
                match trouble {
                    Trouble::NotInstalled => self.show_player("missing"),
                    Trouble::NeedsKey => self.show_player("key"),
                    Trouble::Failed(why) => {
                        self.show_player("failed");
                        self.view().set_trouble(why.into());
                    }
                }
            }
        }
        self.note_heard();
    }

    /// Soloist also reports what other devices on the account are playing.
    fn music(&self) -> Music {
        match (self.state.status.as_str(), self.state.active) {
            ("playing" | "buffering", true) => Music::Here,
            ("playing" | "buffering", false) if !self.ghost => Music::Elsewhere,
            _ => Music::Silent,
        }
    }

    /// Is music playing that can be controlled from here?
    fn is_playing(&self) -> bool {
        match self.music() {
            Music::Here => true,
            Music::Elsewhere => self.away.is_some(),
            Music::Silent => false,
        }
    }

    fn music_changed(&mut self, was: Music) {
        let now = self.music();
        if now == Music::Here && was != Music::Here {
            self.permaplay.resumed();
            self.own_pause = false;
            self.tries = 0;
        }
        // At the end of a playlist ("idle") Permaplay may continue right away, after a pause it may not.
        if now == Music::Here && was != Music::Here {
            thread::spawn(audio::label_player);
            if let Some((_, ms)) = self.rejoin.take().filter(|r| r.0 == self.state.track.uri) {
                Timer::single_shot(Duration::from_millis(700), move || post(move |a| a.seek_to(ms)));
            }
        }
        if now == Music::Silent && was != Music::Silent && self.state.status == "paused" && !self.own_pause {
            self.permaplay.paused_by_user(Instant::now());
        }
        if self.state.active || self.state.status == "paused" {
            self.ghost = false;
        }
        let here = now == Music::Here;
        if self.settings.played_here != here && !self.ghost {
            self.settings.played_here = here;
            self.settings.save(&self.dir);
        }
        let playing = self.is_playing();
        self.view().set_playing(playing);
        self.tray.set_playing(playing);
        self.update_timers();
        self.show_permaplay();
    }

    /// Shows how far along the Spotify player is and what is still missing.
    fn show_player(&self, player: &str) {
        let v = self.view();
        v.set_player(player.into());
        v.set_trouble(match player {
            "missing" => tr("The Spotify player is still missing.").into(),
            "key" => tr("The Soloist key is still missing.").into(),
            "starting" => tr("Spotify player is starting").into(),
            "loading" => fill("Downloading Spotify player, {}%", &[&v.get_player_percent()]).into(),
            "pair" => {
                fill("Open Spotify on your phone or PC and choose “{}” as the device, then everything is connected.", &[&DEVICE])
                    .into()
            }
            "ready" => SharedString::default(),
            _ => return,
        });
    }

    fn set_language(&mut self, code: &str) {
        lang::set(code);
        self.view().set_language(lang::current().into());
        self.settings.language = Some(lang::current().into());
        self.save_soon();
        // Rewrite texts from the Rust side, the UI does its own.
        self.show_player(&self.view().get_player());
        self.show_permaplay();
        self.show_sleep();
        self.show_hotkeys();
        for artist in &mut self.found.artists {
            artist.subtitle = tr("Artist").into();
        }
        self.show_found();
        self.show_profile();
        let uri = self.open.uri.clone();
        if let Some(c) = self.known(&uri).filter(|_| !uri.is_empty()) {
            self.show_header(&c);
            self.show_count();
        }
        if !self.api.has_login() {
            return;
        }
        // What was kept only needs its texts redone, there is nothing new to ask Spotify for.
        match self.kept.load(START) {
            Some(start) if self.library_known => {
                for c in self.library.iter_mut().filter(|c| c.songs > 0) {
                    c.subtitle = count(c.songs);
                }
                self.draw_library();
                self.show_start(start);
            }
            _ => self.load_library(),
        }
    }

    /// Remembers what Permaplay continues with after a restart.
    fn remember(&mut self) {
        let context = Some(self.state.context.clone()).filter(|c| split_uri(c).is_some());
        let track = Some(self.state.track.uri.clone()).filter(|t| is_playable(t));
        // The list can't continue from a suggestion after a restart, since it isn't in it.
        if context.is_none()
            || self.smart.offered(&self.state.track)
            || (context == self.settings.last_context && track == self.settings.last_track) {
            return;
        }
        if matches!(self.state.context_name.as_str(), "Liked Songs" | "Lieblingssongs")
            || self.state.context.ends_with(":collection")
        {
            self.settings.likes_context = context.clone();
        }
        self.settings.last_context = context;
        self.settings.last_track = track;
        self.settings.save(&self.dir);
    }

    // ---- Display ----

    fn position(&self) -> u64 {
        let passed = if self.is_playing() { self.anchor.elapsed().as_millis() as f32 * self.state.speed } else { 0.0 };
        let end = if self.state.track.duration_ms > 0 { self.state.track.duration_ms } else { u64::MAX };
        (self.state.position_ms + passed as u64).min(end)
    }

    fn anchor_now(&mut self) {
        self.state.position_ms = self.position();
        self.anchor = Instant::now();
    }

    fn show_progress(&self) {
        let (at, total) = (self.position(), self.state.track.duration_ms);
        let v = self.view();
        v.set_time_now(clock(at).into());
        v.set_progress(if total > 0 { at as f32 / total as f32 } else { 0.0 });
    }

    fn show_track(&mut self) {
        let t = self.state.track.clone();
        let v = self.view();
        let changed = v.get_track_uri() != t.uri;
        v.set_title((&t.title).into());
        v.set_artist((&t.artist).into());
        v.set_artist_uri(t.by.first().map(|p| (&p.uri).into()).unwrap_or_default());
        v.set_track_uri((&t.uri).into());
        v.set_suggested(self.smart.offered(&t));
        v.set_explicit(t.explicit);
        v.set_episode(t.uri.starts_with("spotify:episode:"));
        v.set_time_total(clock(t.duration_ms).into());
        self.tray.set_song(if t.title.is_empty() { "".into() } else { format!("{} – {}", t.title, t.artist).into() });
        self.show_progress();
        for list in [&self.lists.songs, &self.lists.found, &self.lists.profile_songs, &self.lists.recap] {
            list.mark(&t.uri);
        }
        let mine = move |a: &App, url: &str| a.state.track.covers.mid == url;
        let url = t.covers.mid.clone();
        with_cover(&t.covers.mid, Kind::BAR, move |image, _| {
            with_app(move |a| {
                if mine(a, &url) {
                    a.view().set_cover(image);
                }
            });
        });
        if self.visible() {
            let url = t.covers.mid.clone();
            let art = Kind::Cover(self.view().get_art().round() as u16);
            with_cover(&t.covers.large, art, move |image, _| {
                with_app(move |a| {
                    if mine(a, &url) {
                        a.view().set_cover_large(image);
                    }
                });
            });
        }
        let from_cover = self.settings.look == Look::Cover || self.view().get_cinema();
        // While the DJ is talking, the background stays.
        let from_cover = from_cover && t.covers.mid != rows::DJ_COVER;
        if from_cover && self.backdrop.0 != t.covers.mid && !t.covers.mid.is_empty() {
            self.backdrop.0 = t.covers.mid.clone();
            let url = t.covers.mid.clone();
            with_cover(&t.covers.mid, Kind::Backdrop, move |image, accent| {
                with_app(move |a| {
                    let by_look = a.settings.look == Look::Cover;
                    if mine(a, &url) && (by_look || a.view().get_cinema()) {
                        a.show_backdrop(image, accent.filter(|_| by_look), true);
                    }
                });
            });
        }
        if changed {
            self.check_like();
        }
    }

    /// Crossfades to the new background by swapping the currently hidden image.
    fn show_backdrop(&mut self, image: slint::Image, accent: Option<[u8; 3]>, fade: bool) {
        self.backdrop.1 ^= fade;
        let flip = self.backdrop.1;
        let v = self.view();
        if flip { v.set_backdrop_b(image) } else { v.set_backdrop_a(image) }
        v.set_backdrop_flip(flip);
        if let Some(c) = accent {
            self.show_accent(c);
        }
    }

    fn show_accent(&self, [r, g, b]: [u8; 3]) {
        let light = 0.3 * r as f32 + 0.59 * g as f32 + 0.11 * b as f32;
        let v = self.view();
        v.set_accent(slint::Color::from_rgb_u8(r, g, b));
        v.set_accent_is_dark(light < 125.0);
    }

    // ---- Appearance ----

    fn calm(&self) -> bool {
        self.settings.calm.unwrap_or_else(window::animations_off)
    }

    fn show_look(&mut self, fade: bool) {
        let v = self.view();
        v.set_calm(self.calm());
        v.set_look(
            match self.settings.look {
                Look::Cover => "cover",
                Look::Standard => "standard",
                Look::Own => "own",
            }
            .into(),
        );
        let [r, g, b] = self.settings.colour;
        v.set_own_colour(slint::Color::from_rgb_u8(r, g, b));
        let colour = match self.settings.look {
            // Until the first cover is there, the default color applies.
            Look::Cover if !self.state.track.covers.mid.is_empty() => {
                self.backdrop.0.clear();
                self.show_track();
                return;
            }
            Look::Own => self.settings.colour,
            _ => STANDARD,
        };
        let (from, to) = cover::shades(colour);
        self.show_backdrop(slint::Image::from_rgba8(cover::gradient(from, to)), Some(colour), fade);
    }

    fn save_soon(&self) {
        self.timers.save.start(TimerMode::SingleShot, Duration::from_millis(500), || {
            post(|a| a.settings.save(&a.dir));
        });
    }

    fn set_look(&mut self, look: &str) {
        self.settings.look = match look {
            "standard" => Look::Standard,
            "own" => Look::Own,
            _ => Look::Cover,
        };
        self.save_soon();
        self.show_look(true);
    }

    fn set_colour(&mut self, colour: [u8; 3]) {
        // Recolor immediately while dragging the slider, crossfade smoothly when the theme changes.
        let was_own = std::mem::replace(&mut self.settings.look, Look::Own) == Look::Own;
        self.settings.colour = colour;
        self.save_soon();
        self.show_look(!was_own);
    }

    fn set_hex(&mut self, text: &str) {
        match hex(text) {
            Some(colour) => self.set_colour(colour),
            None => self.toast(tr("A color looks like this: #ff8800")),
        }
    }

    fn set_calm(&mut self, on: bool) {
        self.settings.calm = Some(on);
        self.save_soon();
        self.view().set_calm(on);
        self.update_timers();
    }

    /// The address under which the current context appears in the app's own lists.
    fn context(&self) -> &str {
        let c = self.state.context.as_str();
        if !c.is_empty() && (self.settings.likes_context.as_deref() == Some(c) || c.ends_with(":collection")) {
            LIKES
        } else if !matches!(split_uri(c), Some(("playlist" | "album" | "artist" | "show", _)))
            && self.source.1.contains(&self.state.track.uri)
        {
            &self.source.0
        } else {
            c
        }
    }

    fn show_context(&self) {
        let context = self.context().to_string();
        self.mark_library(&context);
        self.lists.quick.mark(&context);
        for s in self.lists.shelves.iter().chain(&self.lists.found_shelves).chain(&self.lists.profile_shelves) {
            s.mark(&context);
        }
        let v = self.view();
        v.set_list_playing(!context.is_empty() && context == self.open.uri);
        v.set_profile_playing(!context.is_empty() && context == self.place.uri);
        v.set_context(context.into());
    }

    fn show_options(&self) {
        self.view().set_quality(quality_text(&self.state.quality, self.state.bits).into());
        let v = self.view();
        v.set_volume(self.state.volume as f32 / 100.0);
        v.set_shuffle(self.state.shuffle);
        v.set_smart(self.is_smart());
        v.set_repeat((&self.state.repeat).into());
    }

    fn show_queue(&mut self, tracks: Vec<Track>) {
        self.lists.queue.set(tracks.iter().map(|t| self.song_row(t, "")).collect());
        self.lists.up_next.set(tracks.iter().take(4).map(|t| self.song_row(t, "")).collect());
        if self.open.uri == QUEUE {
            self.open.total = tracks.len();
            self.open.tracks = tracks.clone();
            self.show_songs();
        }
        self.queue = tracks;
        #[cfg(feature = "demo")]
        self.fill_demo();
    }

    // ---- Playback ----

    fn toggle_play(&mut self) {
        #[cfg(feature = "demo")]
        trace("toggle_play");
        if self.is_playing() {
            self.command("pause", json!({}));
        } else if self.away.is_some() {
            self.command("play", json!({}));
        } else if self.state.track.uri.is_empty() || !self.state.active {
            self.resume_music(false);
        } else {
            self.remote.cmd("play");
        }
    }

    /// Command to the device the music is playing on: Soloist on this PC or another one via the Web API.
    fn command(&self, command: &'static str, args: Value) {
        if self.away.is_none() {
            self.remote.send(command, args);
        } else {
            self.background(move |api| api.control(command, &args), |_, ()| {});
        }
    }

    /// The player on this PC, unless the music is playing on another device.
    fn at_home(&self) -> Option<Remote> {
        self.away.is_none().then(|| self.remote.clone())
    }

    /// Where playlists and songs are started.
    fn target(&self) -> String {
        self.away.as_ref().map_or(DEVICE.into(), |a| a.0.clone())
    }

    /// Starts an address as it is.
    fn start_uri(&self, uri: String) {
        #[cfg(feature = "demo")]
        trace(&format!("start {uri}"));
        if self.away.is_none() {
            return self.remote.send("play", json!({ "uri": uri }));
        }
        let target = self.target();
        self.background(
            move |api| {
                if is_playable(&uri) { api.play_list(&target, &[uri]) } else { api.play_in(&target, &uri, None) }
            },
            |_, ()| {},
        );
    }

    /// The button on covers: starts the list, or pauses it if it is already playing.
    fn play_or_pause(&mut self, uri: &str) {
        if !self.state.track.uri.is_empty() && self.context() == uri { self.toggle_play() } else { self.play(uri) }
    }

    fn seek(&mut self, to: f32) {
        self.seek_to((to.clamp(0.0, 1.0) * self.state.track.duration_ms as f32) as u64);
    }

    fn seek_to(&mut self, ms: u64) {
        self.state.position_ms = ms;
        self.anchor = Instant::now();
        self.show_progress();
        self.command("seek", json!({ "position_ms": ms }));
    }

    /// Jump by a few seconds, for podcasts.
    fn skip_by(&mut self, secs: i32) {
        let to = self.position().saturating_add_signed(secs as i64 * 1000);
        self.seek_to(to.min(self.state.track.duration_ms.saturating_sub(1000)));
    }

    fn set_volume(&mut self, volume: u8) {
        if volume != self.state.volume {
            self.state.volume = volume;
            audio::note_volume(volume);
            if self.away.is_none() {
                self.remote.send("set_volume", json!({ "volume": volume }));
            } else {
                // Don't send a request to Spotify for every step while dragging the slider.
                self.timers.volume.start(TimerMode::SingleShot, Duration::from_millis(250), || {
                    post(|a| a.command("set_volume", json!({ "volume": a.state.volume })));
                });
            }
            self.show_options();
        }
    }

    fn toggle_mute(&mut self) {
        if self.state.volume > 0 {
            self.volume_before_mute = self.state.volume;
            self.set_volume(0);
        } else {
            self.set_volume(self.volume_before_mute);
        }
    }

    /// The button cycles through: off, shuffle, Smart Shuffle.
    fn toggle_shuffle(&mut self) {
        let was = self.state.shuffle;
        let smart = was && !self.is_smart() && self.api.has_login();
        let on = !was || smart;
        self.settings.smart_shuffle = smart;
        self.save_soon();
        self.state.shuffle = on;
        self.show_options();
        self.toast(match (on, smart) {
            (_, true) => tr("Smart Shuffle mixes in matching songs"),
            (true, _) => tr("Shuffle is on"),
            _ => tr("Shuffle is off"),
        });
        if on != was {
            self.command("set_shuffle", json!({ "enabled": on }));
        }
        if smart {
            // The very next song should be a suggestion, so that you notice the difference.
            self.smart.since = smart::EVERY;
            self.mix_in();
        }
    }

    // ---- Smart Shuffle ----

    fn is_smart(&self) -> bool {
        self.settings.smart_shuffle && self.state.shuffle
    }

    fn song_row(&self, t: &Track, current: &str) -> Song {
        Song { suggested: self.smart.offered(t), ..song(t, current) }
    }

    /// Keeps count with every new song and queues a suggestion in time.
    fn smart_step(&mut self) {
        if self.is_smart() && self.context() != DJ && self.is_playing() && self.smart.count(&self.state.track) {
            self.mix_in();
        }
    }

    fn mix_in(&mut self) {
        if self.smart.busy || !self.api.has_login() || !self.state.track.uri.starts_with("spotify:track:") {
            return;
        }
        self.smart.busy = true;
        let list = self.context().to_string();
        // Load the list's songs only once, after that memory is enough.
        let load = Some(list.clone()).filter(|l| *l != self.smart.list);
        let mut seeds: Vec<Track> = self.queue.iter().take(10).filter(|t| !self.smart.offered(t)).cloned().collect();
        seeds.push(self.state.track.clone());
        let mut known: HashSet<String> = self.smart.offered.iter().cloned().chain(seeds.iter().map(smart::key)).collect();
        if load.is_none() {
            known.extend(self.smart.known.iter().cloned());
        }
        let api = self.api.clone();
        thread::spawn(move || {
            // Spotify doesn't hand out some lists, then only the queue and the current song count.
            let loaded: Option<HashSet<String>> =
                load.map(|l| api.pages(&l, 0, 6).map(|p| p.0.iter().map(smart::key).collect()).unwrap_or_default());
            known.extend(loaded.iter().flatten().cloned());
            let found = smart::suggest(|name, at| api.songs_by(name, at).ok(), &seeds, &known);
            post(move |a| a.mixed_in(list, loaded, found));
        });
    }

    fn mixed_in(&mut self, list: String, loaded: Option<HashSet<String>>, found: Option<Track>) {
        self.smart.busy = false;
        if let Some(known) = loaded {
            self.smart.list = list;
            self.smart.known = known;
        }
        // Turned off in the meantime? If nothing was found, the next song tries again.
        let Some(track) = found.filter(|_| self.is_smart()) else { return };
        self.smart.since = 0;
        self.smart.offered.insert(smart::key(&track));
        self.command("add_to_queue", json!({ "uri": track.uri }));
    }

    /// Soloist needs two commands to switch and briefly reports "off" in between.
    fn settled_repeat(&self, reported: String) -> String {
        let fresh = self.repeat_set.is_some_and(|t| t.elapsed() < Duration::from_millis(800));
        if fresh { self.state.repeat.clone() } else { reported }
    }

    fn cycle_repeat(&mut self) {
        let next = match self.state.repeat.as_str() {
            "off" | "" => "context",
            "context" => "track",
            _ => "off",
        };
        self.state.repeat = next.into();
        self.repeat_set = Some(Instant::now());
        self.show_options();
        self.toast(match next {
            "context" => tr("Repeats the whole list"),
            "track" => tr("Repeats this song"),
            _ => tr("Repeat is off"),
        });
        if self.away.is_none() {
            self.remote.set_repeat(next);
        } else {
            self.command("set_repeat", json!({ "mode": next }));
        }
    }

    /// Starts a whole playlist, an album or one of the app's own lists.
    fn play(&mut self, uri: &str) {
        if self.open.uri == uri && self.open.arranged() {
            if let Some(first) = self.open.order().first().map(|&i| self.open.tracks[i].uri.clone()) {
                return self.play_song(&first);
            }
            // The filter hides everything, that is different from a list that hasn't arrived yet.
            if !self.open.tracks.is_empty() {
                return;
            }
        }
        let uri = match (uri, &self.settings.likes_context) {
            (LIKES, Some(known)) => known.clone(),
            _ => uri.to_string(),
        };
        match split_uri(&uri) {
            Some(("likes" | "episodes" | "recent" | "queue", _)) => {
                if self.open.uri == uri && !self.open.tracks.is_empty() {
                    let first = self.open.tracks[0].uri.clone();
                    self.play_song(&first);
                    return;
                }
                let from = uri.clone();
                self.background(
                    move |api| match uri.as_str() {
                        RECENT => api.recent(),
                        _ => api.tracks(&uri, 0).map(|t| t.0),
                    },
                    move |a, tracks| a.play_tracks(from, tracks),
                );
            }
            Some(("audiobook", _)) => {
                let (target, remote) = (self.target(), self.at_home());
                self.background(
                    move |api| {
                        let (chapters, at) = api.rest_of_book(&uri)?;
                        let first = chapters.first().ok_or(Error::Status(404))?;
                        or_directly(api.play_list_at(&target, &chapters, at), remote, first)?;
                        Ok((uri, chapters))
                    },
                    |a, source| {
                        a.source = source;
                        a.show_context();
                    },
                );
            }
            Some(("artist", _)) => {
                let (target, remote) = (self.target(), self.at_home());
                self.background(move |api| or_directly(api.play_in(&target, &uri, None), remote, &uri), |_, _| {});
            }
            _ => {
                if uri == DJ {
                    // Takes a few seconds, Spotify puts together the songs and the first announcement.
                    self.toast(tr("The DJ is getting ready"));
                }
                self.start_uri(uri);
            }
        }
    }

    /// Starts a song and then the rest of the list it comes from.
    fn play_song(&mut self, uri: &str) {
        let uri = uri.to_string();
        if self.place.page == Page::Profile
            && let Some(p) = self.profile()
        {
            let rest: Vec<Track> = p.songs.iter().skip_while(|t| t.uri != uri).cloned().collect();
            if !rest.is_empty() {
                self.play_tracks(self.place.uri.clone(), rest);
                return;
            }
        }
        if self.place.page == Page::Recap {
            let rest: Vec<Track> = self.recap.iter().skip_while(|t| t.uri != uri).cloned().collect();
            return self.play_tracks("spotify:recap:me".into(), rest);
        }
        if self.place.page != Page::Collection || !self.api.has_login() {
            self.start_uri(uri);
            return;
        }
        if self.open.uri == QUEUE {
            let at = self.queue.iter().position(|t| t.uri == uri).unwrap_or(0);
            self.play_queued(at);
            return;
        }
        let context = match self.open.uri.as_str() {
            // When re-sorted or filtered, playback continues with exactly what is visible.
            _ if self.open.arranged() => None,
            LIKES => self.settings.likes_context.clone(),
            RECENT | EPISODES => None,
            book if book.starts_with("spotify:audiobook:") => None,
            other => Some(other.to_string()),
        };
        let rest = self.open.order().into_iter().map(|i| &self.open.tracks[i].uri);
        let rest: Vec<String> = rest.skip_while(|u| **u != uri).take(100).cloned().collect();
        if context.is_none() {
            self.source = (self.open.uri.clone(), rest.clone());
        }
        let (api, remote, target) = (self.api.clone(), self.remote.clone(), self.target());
        thread::spawn(move || {
            let started = context.is_some_and(|c| api.play_in(&target, &c, Some(&uri)).is_ok())
                || api.play_list(&target, &rest).is_ok();
            if !started {
                remote.send("play", json!({ "uri": uri }));
            }
        });
    }

    fn play_tracks(&mut self, from: String, tracks: Vec<Track>) {
        let uris: Vec<String> = tracks.into_iter().take(100).map(|t| t.uri).collect();
        if !uris.is_empty() {
            self.source = (from, uris.clone());
            let (target, remote) = (self.target(), self.at_home());
            self.background(move |api| or_directly(api.play_list(&target, &uris), remote, &uris[0]), |_, _| {});
        }
    }

    /// Jumps ahead in the queue; for that, Soloist only knows "next song".
    fn play_queued(&mut self, index: usize) {
        let (api, remote, away) = (self.api.clone(), self.remote.clone(), self.away.is_some());
        let paused = !self.is_playing();
        thread::spawn(move || {
            let send = |command: &str| {
                if away { drop(api.control(command, &json!({}))) } else { remote.cmd(command) }
            };
            for _ in 0..=index.min(49) {
                send("skip_next");
                thread::sleep(Duration::from_millis(120));
            }
            if paused {
                send("play");
            }
        });
    }

    fn add_to_queue(&mut self, uri: &str, title: &str) {
        let args = json!({ "uri": uri });
        if uri.starts_with("spotify:episode:") {
            // Soloist only accepts songs into the queue.
            self.background(move |api| api.control("add_to_queue", &args), |_, ()| {});
        } else {
            self.command("add_to_queue", args);
        }
        self.toast(&fill("“{}” is up next", &[&title]));
    }

    // ---- Devices and audio ----

    fn set_away(&mut self, name: Option<String>) {
        self.away = name.map(|n| (n, Instant::now()));
        self.view().set_away(self.away.as_ref().map(|a| a.0.as_str()).unwrap_or_default().into());
        self.show_devices();
    }

    /// Is the music playing on this PC again? Shortly after a switch, Soloist still reports the old state.
    fn came_home(&mut self) {
        if self.state.active && self.away.as_ref().is_some_and(|a| a.1.elapsed() > Duration::from_secs(3)) {
            self.set_away(None);
        }
    }

    fn load_devices(&mut self) {
        self.view().set_devices_loading(true);
        self.show_devices();
        self.background(Api::devices, |a, devices| {
            a.devices = devices.into_iter().filter(|d| d.name != DEVICE).collect();
            a.view().set_devices_loading(false);
            a.show_devices();
        });
    }

    fn show_devices(&self) {
        let away = self.away.as_ref().map(|a| a.0.as_str());
        let elsewhere = away.is_some() || self.music() == Music::Elsewhere;
        let here = Output { id: "".into(), name: tr("This PC").into(), kind: "computer".into(), current: !elsewhere };
        let others = self.devices.iter().map(|d| Output {
            id: (&d.id).into(),
            name: (&d.name).into(),
            kind: (&d.kind).into(),
            current: away.map_or(elsewhere && d.active, |a| a == d.name),
        });
        let rows: Vec<Output> = std::iter::once(here).chain(others).collect();
        self.view().set_devices(ModelRc::new(VecModel::from(rows)));
    }

    /// Moves the music to another device, or without an ID back to this PC.
    fn use_device(&mut self, id: &str) {
        self.view().set_sheet(SharedString::default());
        let Some(device) = self.devices.iter().find(|d| d.id == id).cloned() else {
            self.set_away(None);
            if self.music() != Music::Here {
                self.tries = 0;
                self.resume_music(false);
            }
            return;
        };
        let id = device.id.clone();
        self.background(
            move |api| api.transfer(&id),
            move |a, ()| {
                a.toast(&fill("Now playing on {}", &[&device.name]));
                a.set_away(Some(device.name));
            },
        );
    }

    fn load_outputs(&mut self) {
        thread::spawn(|| {
            let found = audio::outputs();
            post(move |a| {
                a.outputs = found;
                a.show_outputs();
            });
        });
    }

    fn show_outputs(&self) {
        let chosen = self.settings.sound.output.as_deref().unwrap_or_default();
        let row = |id: &str, name: &str| Output {
            id: id.into(),
            name: name.into(),
            kind: "speaker".into(),
            current: id == chosen,
        };
        let mut rows = vec![row("", tr("Same as the system"))];
        rows.extend(self.outputs.iter().map(|(id, name)| row(id, name)));
        if !rows.iter().any(|r| r.current) {
            rows.push(row(chosen, tr("Chosen device, currently not connected")));
        }
        self.view().set_outputs(ModelRc::new(VecModel::from(rows)));
    }

    fn set_output(&mut self, id: &str) {
        let output = Some(id.to_string()).filter(|i| !i.is_empty());
        if output != self.settings.sound.output {
            self.settings.sound.output = output;
            self.apply_sound();
        }
        self.show_outputs();
    }

    fn set_hold(&mut self, minutes: i32) {
        self.settings.hold_minutes = minutes.clamp(0, 24 * 60) as u16;
        self.settings.save(&self.dir);
        self.permaplay.rules.manual_hold = hold(self.settings.hold_minutes);
        self.view().set_hold_minutes(self.settings.hold_minutes.into());
        self.show_permaplay();
    }

    fn set_loudness(&mut self, level: &str) {
        if level != self.settings.sound.loudness {
            self.settings.sound.loudness = level.into();
            self.view().set_loudness(level.into());
            self.apply_sound();
        }
    }

    /// Soloist only takes these settings at startup, so restart briefly and resume playing there.
    fn apply_sound(&mut self) {
        self.settings.save(&self.dir);
        let was = self.music();
        if was == Music::Here {
            self.rejoin = Some((self.state.track.uri.clone(), self.position()));
            self.ghost = true;
            self.tries = 0;
        }
        if self.ready {
            self.show_player("starting");
        }
        self.ready = false;
        if was == Music::Here {
            self.state.status = "idle".into();
            self.state.active = false;
            self.music_changed(was);
        }
        self.remote.set_sound(self.settings.sound.clone());
    }

    /// Otherwise Soloist always starts with the same volume.
    fn keep_volume(&mut self) {
        let volume = Some(self.state.volume);
        if self.state.active && self.away.is_none() && self.settings.sound.volume != volume {
            self.settings.sound.volume = volume;
            self.remote.note_volume(self.state.volume);
            self.save_soon();
        }
    }

    // ---- Permaplay ----

    fn set_permaplay(&mut self, on: bool) {
        self.permaplay.set_enabled(on);
        self.listener.set_on(on);
        if self.settings.permaplay != on {
            self.settings.permaplay = on;
            self.settings.save(&self.dir);
            self.toast(if on { tr("Permaplay is on, from now on there is always music") } else { tr("Permaplay is off") });
        }
        self.view().set_permaplay(on);
        self.tray.set_permaplay(on);
        self.show_permaplay();
    }

    /// Arrives twice per second with all programs that are currently making sound.
    pub fn on_sound(&mut self, apps: Vec<String>) {
        let now = Instant::now();
        let mut others = Vec::new();
        let mut new = false;
        for app in apps.into_iter().filter(|a| a != audio::PLAYER) {
            self.echoes.heard(&app, now);
            if self.settings.yields_to.contains(&app) && !self.echoes.is_echo(&app) {
                others.push(app.clone());
            }
            match self.heard.iter_mut().find(|h| h.0 == app) {
                Some(h) => h.1 = now,
                None => {
                    self.heard.push((app, now));
                    new = true;
                }
            }
        }
        if new || self.place.page == Page::Settings {
            self.show_sound_apps();
        }
        // Music shouldn't suddenly start during setup.
        if !self.ready || now < self.busy_until || self.falling_asleep || self.view().get_wizard() >= 0 {
            return;
        }
        match self.permaplay.step(now, !others.is_empty(), self.music()) {
            Some(Action::Yield) => {
                self.echoes.yielded(now, others);
                self.own_pause = true;
                self.busy_until = now + Duration::from_secs(3);
                let remote = self.remote.clone();
                audio::fade_out(move || remote.cmd("pause"));
            }
            Some(Action::Start) => {
                for app in self.echoes.resumed() {
                    self.toast(&fill("{} only plays back your music and is ignored", &[&capitalized(&app)]));
                }
                self.busy_until = now + Duration::from_secs(5);
                self.resume_music(true);
            }
            None => {}
        }
        self.show_permaplay();
    }

    /// Continues where the music stopped. If Spotify no longer knows that or doesn't respond, it starts with the last
    /// playlist or Liked Songs.
    fn resume_music(&mut self, automatic: bool) {
        #[cfg(feature = "demo")]
        trace(&format!("resume_music automatic={automatic}"));
        self.set_away(None);
        let resumable = !self.state.track.uri.is_empty() && self.state.status != "idle" && self.tries % 2 == 0;
        // Only take over the device once Spotify sees the playback elsewhere.
        let take_over = !self.state.active && matches!(self.state.status.as_str(), "playing" | "buffering");
        self.tries += 1;
        let (api, remote) = (self.api.clone(), self.remote.clone());
        let context = self.settings.last_context.clone().or(self.settings.likes_context.clone());
        // The DJ always begins with something new.
        let track = self.settings.last_track.clone().filter(|_| context.as_deref() != Some(DJ));
        let play = move || {
            if take_over {
                remote.cmd("activate");
                thread::sleep(Duration::from_millis(700));
            }
            let Some(context) = context.filter(|_| !resumable) else { return remote.cmd("play") };
            let exact = api.has_login() && track.is_some_and(|t| api.play_in(DEVICE, &context, Some(&t)).is_ok());
            if !exact {
                remote.send("play", json!({ "uri": context }));
            }
        };
        if automatic {
            audio::fade_in(play);
        } else {
            thread::spawn(play);
        }
    }

    fn show_permaplay(&self) {
        let hint = match self.permaplay.status(Instant::now(), self.music()) {
            Status::Off | Status::Playing => String::new(),
            Status::Listening => tr("Waiting for the other sound to end").into(),
            Status::Holding(None) => tr("Paused until you press play").into(),
            Status::Holding(Some(left)) => fill("Paused, resuming in {} min", &[&left.as_secs().div_ceil(60)]),
            Status::Elsewhere => tr("Music is playing on another device").into(),
            Status::Waiting => tr("Resuming shortly").into(),
        };
        let v = self.view();
        if v.get_permaplay_hint() != hint {
            v.set_permaplay_hint(hint.into());
        }
    }

    fn show_sound_apps(&mut self) {
        let now = Instant::now();
        let rows: Vec<SoundApp> = self
            .heard
            .iter()
            .map(|(name, at)| SoundApp {
                name: name.into(),
                label: capitalized(name).into(),
                yields: self.settings.yields_to.contains(name) && !self.echoes.is_echo(name),
                audible: now - *at < Duration::from_millis(1500),
            })
            .collect();
        let old = self.view().get_sound_apps();
        if old.row_count() == rows.len() && old.iter().eq(rows.iter().cloned()) {
            return;
        }
        if old.row_count() == rows.len() {
            for (i, row) in rows.into_iter().enumerate() {
                old.set_row_data(i, row);
            }
        } else {
            self.view().set_sound_apps(ModelRc::new(VecModel::from(rows)));
        }
    }

    fn set_yields(&mut self, app: &str, on: bool) {
        self.echoes.forget(app);
        self.settings.yields_to.retain(|a| a != app);
        if on {
            self.settings.yields_to.push(app.into());
        }
        self.settings.save(&self.dir);
        self.show_sound_apps();
    }

    fn set_close_to_tray(&mut self, on: bool) {
        self.settings.close_to_tray = on;
        self.settings.save(&self.dir);
        self.view().set_close_to_tray(on);
    }

    // ---- Updates ----

    fn set_auto_update(&mut self, on: bool) {
        self.settings.auto_update = on;
        self.settings.save(&self.dir);
        self.updater.set(on);
        let v = self.view();
        v.set_auto_update(on);
        if !on {
            v.set_new_version(SharedString::default());
            v.set_popup(SharedString::default());
        }
    }

    fn show_update(&mut self, news: Update) {
        // Switched off while it was still looking?
        if !self.settings.auto_update {
            return;
        }
        let v = self.view();
        // Whoever has closed the popup doesn't get it again for the same version.
        if v.get_new_version() != news.version.as_str() {
            v.set_popup("update".into());
        }
        v.set_new_version(news.version.into());
        v.set_update_ready(news.ready);
        self.coming = news.changes;
    }

    fn open_changes(&self) {
        let own = env!("CARGO_PKG_VERSION");
        let one = |r: &Release| crate::Release {
            version: (&r.version).into(),
            state: if r.is_new() { "new" } else if r.version == own { "own" } else { "" }.into(),
            changes: ModelRc::new(VecModel::from_iter(r.texts(lang::current()).iter().map(SharedString::from))),
        };
        let v = self.view();
        v.set_releases(ModelRc::new(VecModel::from_iter(update::releases(&self.coming).iter().map(one))));
        v.set_popup(SharedString::default());
        v.set_sheet("changes".into());
    }

    /// Either restarts with the new version or opens the page where it can be downloaded.
    fn update_now(&mut self) {
        if self.view().get_update_ready() {
            update::restart_afterwards();
            let _ = slint::quit_event_loop();
        } else {
            let code = lang::current();
            window::browse(&if code == "en" { "https://neverhush.com/#en".to_string() } else { format!("https://neverhush.com/{code}/") });
        }
    }

    /// After an update, says so once.
    fn note_version(&mut self) {
        let own = env!("CARGO_PKG_VERSION");
        if self.settings.version == own {
            return;
        }
        if !self.settings.version.is_empty() {
            self.view().set_popup("updated".into());
        }
        self.settings.version = own.into();
        self.settings.save(&self.dir);
    }

    // ---- Pages ----

    fn visit(&mut self, place: Place) {
        if place == self.place {
            return;
        }
        self.history.push(std::mem::replace(&mut self.place, place));
        self.show_place();
    }

    fn back(&mut self) {
        if let Some(place) = self.history.pop() {
            self.place = place;
            self.show_place();
        }
    }

    fn show_place(&mut self) {
        let place = self.place.clone();
        if place.page == Page::Collection {
            self.load_collection(&place.uri);
        }
        if place.page == Page::Settings {
            self.load_outputs();
        }
        if place.page == Page::Recap {
            self.show_recap(self.view().get_recap_days());
        }
        if place.page == Page::Profile {
            self.load_profile(&place.uri);
        }
        let v = self.view();
        v.set_page(place.page);
        v.set_hinting(false);
        v.set_can_go_back(!self.history.is_empty());
        v.set_full(false);
    }

    fn open(&mut self, uri: &str) {
        match split_uri(uri) {
            Some(_) if uri == DJ => {
                if self.context() != DJ || !self.is_playing() {
                    self.play_or_pause(DJ);
                }
            }
            Some(("track" | "episode", _)) => self.start_uri(uri.into()),
            Some(("artist" | "user", _)) => self.visit(Place { page: Page::Profile, uri: uri.into() }),
            Some(_) => self.visit(Place { page: Page::Collection, uri: uri.into() }),
            None => {}
        }
    }

    /// Opens a profile. If the address is missing, for artists the name helps out.
    fn open_person(&mut self, uri: &str, name: &str) {
        if split_uri(uri).is_some() {
            self.names.insert(uri.into(), name.into());
            self.open(uri);
            return;
        }
        // Such a link only appears on the current song, where the names are known individually.
        let name = self.state.track.by.first().map_or(name, |p| &p.name).to_string();
        self.background(move |api| api.find_artist(&name), |a, who| a.open_person(&who.uri, &who.title));
    }

    /// Who is involved in the song, for the menu.
    fn show_menu_people(&self, uri: &str) {
        let profile = self.profile().map(|p| p.songs.iter());
        let all = self.open.tracks.iter().chain(&self.found.tracks).chain(&self.queue).chain(&self.recap).chain(profile.into_iter().flatten());
        let by = all.filter(|t| t.uri == uri).map(|t| &t.by).next();
        let people = by.into_iter().flatten().take(4).map(|p| crate::Person { uri: (&p.uri).into(), name: (&p.name).into() });
        self.view().set_menu_people(ModelRc::new(VecModel::from(people.collect::<Vec<_>>())));
    }

    // ---- Profiles ----

    fn profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.who.uri == self.place.uri)
    }

    fn load_profile(&mut self, uri: &str) {
        self.show_profile();
        if uri.starts_with("spotify:artist:") {
            self.load_followed();
        }
        if self.profile().is_some() {
            return;
        }
        self.view().set_loading(self.api.has_login());
        let (uri, name) = (uri.to_string(), self.names.get(uri).cloned().unwrap_or_default());
        let artist = uri.starts_with("spotify:artist:");
        self.background(
            move |api| if artist { api.artist(&uri) } else { api.user(&uri, &name) },
            |a, profile| {
                a.view().set_loading(false);
                a.profiles.retain(|p| p.who.uri != profile.who.uri);
                if a.profiles.len() >= 8 {
                    a.profiles.remove(0);
                }
                a.profiles.push(profile);
                a.show_profile();
            },
        );
    }

    /// As long as nothing is loaded, what is known about the person is already shown.
    fn show_profile(&mut self) {
        if self.place.page != Page::Profile {
            return;
        }
        let uri = self.place.uri.clone();
        let artist = uri.starts_with("spotify:artist:");
        let loaded = self.profile().cloned();
        let ready = loaded.is_some();
        let mut p = loaded.unwrap_or_else(|| Profile {
            who: Collection {
                title: self.names.get(&uri).cloned().unwrap_or_default(),
                ..self.known(&uri).unwrap_or_default()
            },
            ..Default::default()
        });
        if !artist {
            // What the library already has from this person comes first.
            let mine = self.library.iter().filter(|c| c.by.as_ref().is_some_and(|b| b.uri == uri));
            let mut all: Vec<Collection> = mine.cloned().collect();
            p.playlists.retain(|c| all.iter().all(|a| a.uri != c.uri));
            all.append(&mut p.playlists);
            p.playlists = all;
        }
        let v = self.view();
        v.set_profile_uri((&uri).into());
        v.set_profile_artist(artist);
        self.show_followed();
        v.set_profile_title((&p.who.title).into());
        v.set_profile_letter(p.who.title.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default().into());
        v.set_profile_note(
            match (artist, ready, p.me) {
                (true, ..) => tr("Artist"),
                (_, false, _) => "",
                (_, _, true) => tr("This is you"),
                _ => tr("For other people, Spotify only shares their name and public playlists here."),
            }
            .into(),
        );
        v.set_profile_empty(ready && p.songs.is_empty() && p.albums.is_empty() && p.singles.is_empty() && p.playlists.is_empty());
        v.set_profile_image(Default::default());
        v.set_profile_image_small(Default::default());
        for kind in [Kind::FACE, Kind::FACE_SMALL] {
            let uri = uri.clone();
            with_cover(&p.who.covers.large, kind, move |image, _| {
                with_app(move |a| {
                    if a.place.uri != uri {
                        return;
                    }
                    if kind == Kind::FACE { a.view().set_profile_image(image) } else { a.view().set_profile_image_small(image) }
                });
            });
        }
        let current = self.state.track.uri.clone();
        self.lists.profile_songs.set(p.songs.iter().map(|t| self.song_row(t, &current)).collect());
        let groups = vec![(tr("Albums"), p.albums), (tr("Singles and EPs"), p.singles), (tr("Playlists"), p.playlists)];
        let (rows, shelves) = self.shelves(groups, 40);
        self.lists.profile_shelves = rows;
        self.view().set_profile_shelves(shelves);
        self.show_context();
    }

    fn known(&self, uri: &str) -> Option<Collection> {
        let simple = |title: &str, cover: &str| Collection {
            uri: uri.into(),
            title: title.into(),
            subtitle: String::new(),
            covers: Covers { mid: cover.into(), large: cover.into() },
            ..Default::default()
        };
        match uri {
            LIKES => return Some(simple(tr("Liked Songs"), rows::LIKES_COVER)),
            EPISODES => return Some(Collection { subtitle: tr("Podcasts").into(), ..simple(tr("Saved episodes"), rows::LIKES_COVER) }),
            DJ => return Some(simple("DJ", rows::DJ_COVER)),
            RECENT => return Some(simple(tr("Recently played"), "")),
            QUEUE => return Some(simple(tr("Queue"), "")),
            _ => {}
        }
        let saved = self.saved.iter().flatten().flatten();
        let found = self.found.albums.iter().chain(&self.found.playlists).chain(&self.found.artists);
        let saved = saved.chain(self.followed.iter().flatten());
        let shown = self.profiles.iter().flat_map(|p| p.albums.iter().chain(&p.singles).chain(&p.playlists));
        self.library.iter().chain(saved).chain(found).chain(shown).find(|c| c.uri == uri).cloned().or_else(|| {
            let tiles = self.lists.shelves.iter().chain(&self.lists.found_shelves);
            tiles.flat_map(|s| s.iter()).find(|t| t.uri == uri).map(|t| Collection {
                uri: uri.into(),
                title: t.title.into(),
                subtitle: t.subtitle.into(),
                covers: Covers { mid: t.cover_url.to_string(), large: t.cover_url.into() },
                ..Default::default()
            })
        })
    }

    fn load_collection(&mut self, uri: &str) {
        self.open = Open { uri: uri.into(), ..Default::default() };
        self.lists.songs.set(Vec::new());
        let v = self.view();
        v.set_list_uri(uri.into());
        v.set_empty_hint(tr("There is nothing here yet.").into());
        v.set_loading(false);
        v.set_list_filter(SharedString::default());
        v.set_list_sort(0);
        v.set_list_reverse(false);
        let kind = split_uri(uri).map_or("", |u| u.0);
        v.set_list_podcast(matches!(kind, "show" | "episodes"));
        v.set_list_book(kind == "audiobook");
        v.set_list_can_save(matches!(kind, "album" | "show" | "audiobook") && self.api.has_login());
        v.set_list_saved(false);
        v.set_list_editable(false);
        v.set_list_mine(false);
        if v.get_list_can_save() {
            self.check_saved();
        }
        self.show_context();
        match self.known(uri) {
            // Home page tiles don't yet say who the list is by.
            Some(c) if c.by.is_some() || !matches!(kind, "album" | "playlist") || !self.api.has_login() => self.show_header(&c),
            c => {
                self.show_header(&c.unwrap_or_default());
                let uri = uri.to_string();
                self.background(
                    move |api| api.collection(&uri),
                    |a, c| {
                        if a.open.uri == c.uri {
                            a.show_header(&c);
                            if !a.open.tracks.is_empty() {
                                a.show_count();
                            }
                        }
                    },
                );
            }
        }
        if uri == QUEUE {
            self.show_queue(self.queue.clone());
        } else if self.api.has_login() {
            if !self.show_kept(uri) {
                self.open.snapshot = self.snapshot(uri);
                self.load_more();
            }
        } else {
            self.view().set_empty_hint(tr("Connect your library first, you can do that on the home page.").into());
        }
    }

    /// The current snapshot, empty for lists that don't have one.
    fn snapshot(&self, uri: &str) -> String {
        self.known(uri).map(|c| c.snapshot).unwrap_or_default()
    }

    /// Shows the list from the last time and only asks Spotify if it may have changed.
    fn show_kept(&mut self, uri: &str) -> bool {
        let Some(songs) = self.kept.load::<Songs>(uri).filter(|s| !s.tracks.is_empty()) else { return false };
        let up_to_date = uri.starts_with("spotify:album:") || (!songs.snapshot.is_empty() && songs.snapshot == self.snapshot(uri));
        self.open.tracks = songs.tracks;
        self.open.total = songs.total;
        self.open.snapshot = songs.snapshot;
        self.show_songs();
        if uri == LIKES {
            self.compare_likes();
        } else if !up_to_date && self.reading != uri {
            // If it is being read in the background right now, it shows up by itself afterwards.
            self.reload_open(self.snapshot(uri));
        }
        true
    }

    /// Keeps the open list for next time.
    fn keep_open(&mut self) {
        let o = &self.open;
        let kind = split_uri(&o.uri).map_or("", |u| u.0);
        let unsettled = !self.moves.is_empty() || self.moving || self.changing.contains(&o.uri);
        if !self.api.has_login() || !matches!(kind, "playlist" | "album" | "likes") || o.tracks.is_empty() || unsettled {
            return;
        }
        let songs = Songs { snapshot: o.snapshot.clone(), total: o.total, tracks: o.tracks.clone() };
        self.kept.save(&o.uri, &songs);
        // Then it doesn't have to be read a second time for the check marks either.
        let own = self.library.iter().any(|c| c.uri == o.uri && c.editable && c.snapshot == o.snapshot);
        if own && songs.complete() {
            self.members.learn(o.uri.clone(), songs.snapshot, &songs.tracks);
            self.members.save(&self.dir);
            self.show_members();
        }
    }

    /// Carries a change of our own over to everything Neverhush has kept, so that nothing has to be read again.
    /// `after` is the snapshot that Spotify named for it.
    fn changed_myself(&mut self, list: &str, after: &str, edit: impl FnOnce(&mut Songs) -> bool) {
        let before = self.snapshot(list);
        let mut total = None;
        self.kept.change(list, &before, after, |s| {
            let fits = edit(s);
            total = fits.then_some(s.total);
            fits
        });
        if after.is_empty() || before.is_empty() {
            return self.load_playlists(0);
        }
        self.members.renew(list, &before, after);
        self.members.save(&self.dir);
        if self.open.uri == list && self.open.snapshot == before {
            self.open.snapshot = after.into();
        }
        if let Some(c) = self.library.iter_mut().find(|c| c.uri == list) {
            c.snapshot = after.into();
            if let Some(total) = total {
                c.songs = total;
                c.subtitle = count(total);
            }
        }
        if total.is_none() {
            // Without a kept list the new number of songs isn't known.
            self.load_playlists(0);
        }
        self.draw_library();
    }

    fn show_header(&mut self, c: &Collection) {
        self.header = c.clone();
        let v = self.view();
        v.set_list_editable(c.editable);
        // For playlists, the library already says whether they are saved.
        if c.uri.starts_with("spotify:playlist:") && c.uri != DJ {
            let mine = self.is_mine(&c.uri);
            v.set_list_mine(mine);
            v.set_list_can_save(self.api.has_login() && self.library_known && !mine);
            v.set_list_saved(self.library.iter().any(|l| l.uri == c.uri));
        }
        v.set_list_title((&c.title).into());
        // For albums, the artist is already shown below as a link.
        let album = c.uri.starts_with("spotify:album:") && c.by.is_some();
        v.set_list_subtitle(if album { SharedString::default() } else { (&c.subtitle).into() });
        let by = c.by.clone().unwrap_or_default();
        v.set_list_by(by.name.into());
        v.set_list_by_uri(by.uri.into());
        v.set_list_cover(Default::default());
        v.set_list_cover_small(Default::default());
        for kind in [Kind::HEAD, Kind::HEAD_SMALL] {
            let uri = self.open.uri.clone();
            with_cover(&c.covers.mid, kind, move |image, _| {
                with_app(move |a| {
                    if a.open.uri != uri {
                        return;
                    }
                    if kind == Kind::HEAD { a.view().set_list_cover(image) } else { a.view().set_list_cover_small(image) }
                });
            });
        }
    }

    // ---- Filtering and sorting ----

    /// Rebuilds the visible list.
    fn show_songs(&mut self) {
        let current = self.state.track.uri.clone();
        let rows: Vec<Song> = self.open.order().into_iter().map(|i| self.song_row(&self.open.tracks[i], &current)).collect();
        self.lists.songs.set(rows);
        self.show_count();
    }

    fn show_count(&self) {
        let o = &self.open;
        if !o.arranged() {
            let own = split_uri(&o.uri).is_some_and(|u| matches!(u.0, "show" | "episodes" | "audiobook") || (u.0 == "album" && self.header.by.is_none()));
            self.view().set_list_subtitle(if own { (&self.header.subtitle).into() } else { count(o.total).into() });
            return;
        }
        let shown = self.lists.songs.row_count();
        let text = match (o.filter.trim().is_empty(), o.complete()) {
            (true, true) => count(o.total),
            (false, true) => fill("{} of {}", &[&shown, &count(o.total)]),
            (true, false) => fill("{} of {} loaded", &[&o.tracks.len(), &count(o.total)]),
            (false, false) => fill("{} found, {} of {} searched", &[&shown, &o.tracks.len(), &count(o.total)]),
        };
        self.view().set_list_subtitle(text.into());
        self.view().set_empty_hint(tr("No song matches your filter.").into());
    }

    fn rearrange(&mut self) {
        self.show_songs();
        if self.open.arranged() && !self.open.complete() {
            self.load_more();
        }
    }

    fn filter(&mut self, text: &str) {
        self.open.filter = text.into();
        self.rearrange();
    }

    /// Clicking the same button again reverses the order.
    fn sort(&mut self, by: i32) {
        let sort = Sort::from_index(by);
        self.open.reverse = sort == self.open.sort && !self.open.reverse;
        self.open.sort = sort;
        let v = self.view();
        v.set_list_sort(by);
        v.set_list_reverse(self.open.reverse);
        self.rearrange();
    }

    fn filter_library(&mut self, text: &str) {
        self.library_filter = fold(text.trim());
        self.show_library_rows();
    }

    fn show_kind(&mut self, kind: i32) {
        self.view().set_found_kind(kind);
        self.show_found();
    }

    /// Loads the next page of the open list as soon as its end comes into view.
    fn load_more(&mut self) {
        let have = self.open.tracks.len();
        if self.open.loading || self.open.complete() {
            return;
        }
        self.open.loading = true;
        self.view().set_loading(true);
        // Filtering and sorting need all songs, so several pages at once then.
        let pages = if self.open.arranged() && have > 0 { 5 } else { 1 };
        let (api, uri) = (self.api.clone(), self.open.uri.clone());
        thread::spawn(move || {
            let page = if uri == RECENT {
                api.recent().map(|t| {
                    let n = t.len();
                    (t, n)
                })
            } else {
                api.pages(&uri, have, pages)
            };
            post(move |a| {
                if a.is_current(&api) {
                    a.show_page(&uri, page);
                }
            });
        });
    }

    fn show_page(&mut self, uri: &str, page: Result<(Vec<Track>, usize), Error>) {
        if self.open.uri != uri {
            return;
        }
        self.open.loading = false;
        self.view().set_loading(false);
        match page {
            Ok((tracks, total)) => {
                self.open.fails = 0;
                let words = words(&self.open.filter);
                let in_order = self.open.sort == Sort::Original && !self.open.reverse;
                if in_order {
                    let new = tracks.iter().filter(|t| matches(t, &words)).map(|t| song(t, &self.state.track.uri));
                    self.lists.songs.extend(new.collect());
                }
                // Empty page despite a higher total: don't keep loading forever.
                let ended = tracks.is_empty();
                self.open.tracks.extend(tracks);
                self.open.total = if ended { self.open.tracks.len() } else { total };
                let complete = ended || self.open.complete();
                if complete && !in_order {
                    self.show_songs();
                } else {
                    self.show_count();
                }
                self.keep_open();
                if !complete && self.open.arranged() {
                    self.load_more();
                }
            }
            Err(Error::Status(403 | 404)) => {
                self.open.total = self.open.tracks.len();
                self.view().set_empty_hint(
                    tr("Spotify doesn't share the songs in this playlist. Playing it still works.").into(),
                );
            }
            Err(Error::LoggedOut) => self.failed(Error::LoggedOut),
            Err(e) => {
                self.explain(Hint::Songs, &e);
                let uri = uri.to_string();
                let wait = again_in(&e, self.open.fails);
                self.open.fails += 1;
                Timer::single_shot(wait, move || {
                    post(move |a| {
                        if a.open.uri == uri {
                            a.load_more();
                        }
                    });
                });
            }
        }
    }

    fn search(&mut self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() {
            self.found = Found::default();
            self.found_for.clear();
            self.asked.clear();
            self.show_found();
            return;
        }
        self.visit(Place { page: Page::Search, uri: String::new() });
        if self.api.has_login() {
            self.view().set_loading(self.found_for != query);
            self.ask(query);
        }
    }

    /// Asks Spotify, but only once for the same text.
    fn ask(&mut self, query: String) {
        if self.asked == query || self.found_for == query {
            return;
        }
        self.asked = query.clone();
        self.background(
            move |api| api.search(&query).map(|found| (query, found)),
            |a, (query, found)| {
                // An older response must not overwrite a newer search.
                if a.view().get_query().trim() == query {
                    a.asked.clear();
                    a.found_for = query;
                    a.found = found;
                    if a.place.page == Page::Search {
                        a.view().set_loading(false);
                    }
                    a.show_found();
                    a.show_hints();
                }
            },
        );
    }

    // ---- Suggestions while typing ----

    fn suggest(&mut self) {
        self.view().set_hint(-1);
        self.show_hints();
    }

    /// Typing has paused. A single letter finds nothing useful and isn't worth a request.
    fn look_up(&mut self, query: &str) {
        let query = query.trim();
        if query.chars().count() > 1 && self.api.has_login() {
            self.ask(query.into());
        }
    }

    fn show_hints(&mut self) {
        let v = self.view();
        if !v.get_hinting() {
            return;
        }
        let query = v.get_query();
        let query = query.trim();
        let hints = if query.is_empty() {
            self.searches.clone()
        } else {
            let songs: Vec<_> = self.open.tracks.iter().chain(&self.queue).map(hints::from_song).collect();
            let own = self.library.iter().chain(self.saved.iter().flatten().flatten()).chain(self.followed.iter().flatten()).chain(&self.searches).chain(&songs);
            hints::list(query, own, &self.found, self.found_for == query)
        };
        let current = self.state.track.uri.clone();
        // The answer from Spotify must not move the selection to something else.
        let picked = usize::try_from(v.get_hint()).ok().and_then(|i| self.lists.hints.iter().nth(i)).map(|t| t.uri);
        let line = |c: &Collection| Tile { subtitle: hints::about(c).into(), ..tile(c, &current) };
        self.lists.hints.set(hints.iter().map(line).collect());
        let at = picked.and_then(|uri| hints.iter().position(|c| uri == c.uri.as_str()));
        v.set_hint(at.map_or(-1, |i| i as i32));
        self.hints = hints;
    }

    fn open_hint(&mut self, i: usize) {
        self.view().set_hinting(false);
        let Some(item) = self.hints.get(i).cloned() else { return };
        self.searches.retain(|c| c.uri != item.uri);
        self.searches.insert(0, item.clone());
        self.searches.truncate(8);
        self.kept.save(SEARCHES, &self.searches);
        self.open(&item.uri);
    }

    fn forget_searches(&mut self) {
        self.searches.clear();
        self.kept.forget(SEARCHES);
        self.show_hints();
    }

    /// Shows the results, all or just one kind depending on the button.
    fn show_found(&mut self) {
        let kind = self.view().get_found_kind();
        let current = self.state.track.uri.clone();
        let songs = match kind {
            0 => 6,
            1 | 5 => usize::MAX,
            _ => 0,
        };
        let (title, tracks) =
            if kind == 5 { (tr("Episodes"), &self.found.episodes) } else { (tr("Songs"), &self.found.tracks) };
        self.view().set_found_title(title.into());
        self.lists.found.set(tracks.iter().take(songs).map(|t| song(t, &current)).collect());
        let groups = [
            (2, tr("Artists"), &self.found.artists),
            (3, tr("Albums"), &self.found.albums),
            (4, tr("Playlists"), &self.found.playlists),
            (5, tr("Podcasts"), &self.found.shows),
            (5, tr("Audiobooks"), &self.found.books),
        ];
        let groups = groups.into_iter().filter(|g| kind == 0 || kind == g.0).map(|g| (g.1, g.2.clone())).collect();
        self.show_found_shelves(groups);
    }

    fn show_found_shelves(&mut self, groups: Vec<(&str, Vec<Collection>)>) {
        let (rows, shelves) = self.shelves(groups, 10);
        self.lists.found_shelves = rows;
        self.view().set_found_shelves(shelves);
    }

    /// Up to `most` tiles per heading.
    fn shelves(&self, groups: Vec<(&str, Vec<Collection>)>, most: usize) -> (Vec<Rc<Rows<Tile>>>, ModelRc<Shelf>) {
        let context = self.context();
        let (rows, shelves): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .filter(|g| !g.1.is_empty())
            .map(|(title, items)| {
                let rows = Rows::filled(Kind::CARD, items.iter().take(most).map(|c| tile(c, context)).collect());
                let shelf = Shelf { title: title.into(), tiles: model(&rows) };
                (rows, shelf)
            })
            .unzip();
        (rows, ModelRc::new(VecModel::from(shelves)))
    }

    // ---- Spotify account ----

    /// Calls the Web API in a thread and processes the result on the UI thread.
    fn background<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Api) -> Result<T, Error> + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        if !self.api.has_login() {
            self.toast(tr("Connect your library first, you can do that on the home page."));
            return;
        }
        let api = self.api.clone();
        thread::spawn(move || {
            let result = work(&api);
            post(move |a| match result {
                Ok(v) => then(a, v),
                Err(e) => a.failed(e),
            });
        });
    }

    fn failed(&mut self, e: Error) {
        self.asked.clear();
        self.view().set_loading(false);
        self.view().set_devices_loading(false);
        self.toast(&e.to_string());
        if matches!(e, Error::LoggedOut) && self.view().get_connected() {
            self.disconnect();
        }
    }

    fn connect(&mut self, id: &str) {
        let id = id.trim().to_string();
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            self.toast(tr("The Client ID has 32 characters, only digits and a to f."));
            return;
        }
        self.settings.client_id = id.clone();
        self.settings.save(&self.dir);
        self.api = Arc::new(Api::new(&id, self.dir.join("spotify.session")));
        self.view().set_connecting(true);
        let api = self.api.clone();
        thread::spawn(move || {
            let result = api.login(window::browse);
            post(move |a| {
                // Cancelled in the meantime, or restarted with a different ID?
                if !Arc::ptr_eq(&a.api, &api) {
                    return;
                }
                a.view().set_connecting(false);
                match result {
                    Ok(()) => a.connected(),
                    Err(e) => a.toast(&e.to_string()),
                }
            });
        });
    }

    fn connected(&mut self) {
        self.view().set_connected(true);
        self.view().set_can_edit(self.api.can_edit());
        self.toast(tr("Spotify is connected"));
        self.load_library();
        self.show_window();
    }

    fn disconnect(&mut self) {
        self.api.logout();
        self.library.clear();
        self.library_known = false;
        self.sync_stuck = None;
        self.forget_account();
        self.moves.clear();
        self.lists.own.set(Vec::new());
        self.lists.library.set(Vec::new());
        self.lists.quick.set(Vec::new());
        self.lists.shelves.clear();
        self.profiles.clear();
        let v = self.view();
        v.set_shelves(ModelRc::default());
        v.set_library_hint(SharedString::default());
        v.set_home_hint(SharedString::default());
        v.set_connected(false);
        v.set_can_like(false);
        v.set_account(SharedString::default());
        self.show_sync();
    }

    /// Deletes everything that was kept from an account.
    fn forget_account(&mut self) {
        self.members.clear(&self.dir);
        self.kept.clear();
        self.library.clear();
        self.saved = None;
        self.followed = None;
        self.followed_asked = false;
        self.searches.clear();
        self.hints.clear();
        self.lists.hints.set(Vec::new());
        if self.open.uri != QUEUE {
            self.open = Open { uri: std::mem::take(&mut self.open.uri), ..Default::default() };
            self.lists.songs.set(Vec::new());
        }
    }

    /// Says what is wrong. If Spotify wants a break, the remaining time counts down.
    fn explain(&mut self, place: Hint, e: &Error) {
        let text = and_then(e);
        self.waits.retain(|w| w.place != place);
        if let Error::Slow(seconds) = e {
            self.waits.push(Wait { place, until: crate::spotify::now() + seconds, shown: text.clone() });
            if !self.timers.waits.running() {
                self.timers.waits.start(TimerMode::Repeated, Duration::from_secs(5), || post(App::count_down));
            }
        }
        match place {
            Hint::Sync => {
                self.sync_stuck = Some(text);
                self.show_sync();
            }
            Hint::Home => self.view().set_home_hint(text.into()),
            Hint::Songs => self.view().set_empty_hint(text.into()),
        }
    }

    fn count_down(&mut self) {
        let mut waits = std::mem::take(&mut self.waits);
        waits.retain_mut(|w| {
            let v = self.view();
            let there = match w.place {
                Hint::Sync => self.sync_stuck.as_deref() == Some(&w.shown),
                Hint::Home => v.get_home_hint() == w.shown.as_str(),
                Hint::Songs => v.get_empty_hint() == w.shown.as_str(),
            };
            let left = w.until.saturating_sub(crate::spotify::now());
            if !there || left == 0 {
                return false;
            }
            let text = and_then(&Error::Slow(left));
            if text != w.shown {
                match w.place {
                    Hint::Sync => {
                        if v.get_library_hint() == w.shown.as_str() {
                            v.set_library_hint((&text).into());
                        }
                        self.sync_stuck = Some(text.clone());
                        self.show_sync();
                    }
                    Hint::Home => v.set_home_hint((&text).into()),
                    Hint::Songs => v.set_empty_hint((&text).into()),
                }
                w.shown = text;
            }
            true
        });
        self.waits = waits;
        if self.waits.is_empty() {
            self.timers.waits.stop();
        }
    }

    /// How far along Neverhush is with the library. The wizard only opens the app once everything has been read.
    fn show_sync(&self) {
        let v = self.view();
        if !v.get_connected() {
            return v.set_syncing(false);
        }
        let now = self.members.progress(&self.library, self.pages_read);
        let minutes = (now.pages_left as u64 * crate::spotify::CALM.as_secs()).div_ceil(60);
        v.set_syncing(!self.library_known || now.pages_left > 0);
        v.set_sync_percent(if self.library_known { now.percent } else { 0 });
        v.set_sync_text(match (&self.sync_stuck, self.library_known) {
            (Some(why), _) => why.into(),
            (None, false) => tr("Loading your playlists.").into(),
            (None, true) => {
                let (done, all) = now.lists;
                fill("Playlist {} of {}, about {} min left", &[&(done + 1).min(all), &all, &minutes]).into()
            }
        });
        // Nobody should be locked out because Spotify wants a long break or there are hundreds of playlists.
        v.set_sync_optional(self.sync_stuck.is_some() || minutes > 10);
    }

    fn load_library(&mut self) {
        self.view().set_home_hint(tr("Loading.").into());
        if let Some(lists) = self.kept.load::<Vec<Collection>>(LIBRARY) {
            self.library_known = true;
            self.library = lists;
            self.draw_library();
            self.show_sync();
        }
        self.searches = self.kept.load(SEARCHES).unwrap_or_default();
        if let Some(start) = self.kept.load(START) {
            self.show_start(start);
        }
        self.insist(
            0,
            |api| api.my_name().map(|name| (name, api.can_edit())),
            |a, (name, can_edit)| {
                let id = a.api.me();
                let before: Option<String> = a.kept.load(OWNER);
                if before.as_ref() != Some(&id) {
                    a.kept.save(OWNER, &id);
                }
                if before.is_some_and(|b| b != id) {
                    // Signed in again, but with a different account.
                    a.forget_account();
                    a.kept.save(OWNER, &id);
                    a.load_library();
                }
                a.view().set_account(name.into());
                a.view().set_can_edit(can_edit);
            },
        );
        self.load_playlists(0);
        self.insist(0, start_page, |a, [recent, top, albums, shows, books]| {
            // What Spotify doesn't hand out right now stays as it was last time.
            let old: StartPage = a.kept.load(START).unwrap_or_default();
            let [old_albums, old_shows] = old.2;
            let (old_books, old_shows) = old_shows.into_iter().partition(is_book);
            let mut shows = shows.unwrap_or(old_shows);
            shows.extend(books.unwrap_or(old_books));
            let saved = [albums.unwrap_or(old_albums), shows];
            let start = (recent.unwrap_or(old.0), top.unwrap_or(old.1), saved);
            a.kept.save(START, &start);
            a.show_start(start);
        });
        self.check_like();
    }

    fn show_start(&mut self, (recent, top, saved): StartPage) {
        let [albums, shows] = saved.clone();
        let (books, shows) = shows.into_iter().partition(is_book);
        self.saved = Some(saved);
        self.view().set_home_hint(SharedString::default());
        self.show_library_rows();
        self.show_shelves(vec![
            (tr("Keep listening"), recent),
            (tr("Often played"), top),
            (tr("Your albums"), albums),
            (tr("Your podcasts"), shows),
            (tr("Your audiobooks"), books),
        ]);
    }

    /// Like `background`, but for things that are only fetched once at startup: if Spotify wants a break or the
    /// network is having trouble, it tries again until it works.
    fn insist<T: Send + 'static>(&self, attempt: u32, work: fn(&Api) -> Result<T, Error>, then: fn(&mut App, T)) {
        let api = self.api.clone();
        if !api.has_login() {
            return;
        }
        thread::spawn(move || {
            let result = work(&api);
            post(move |a| {
                // Signed out or reconnected in the meantime?
                if !a.is_current(&api) {
                    return;
                }
                match result {
                    Ok(v) => then(a, v),
                    Err(e @ (Error::Slow(_) | Error::Other(_))) => {
                        a.explain(Hint::Home, &e);
                        Timer::single_shot(again_in(&e, attempt), move || post(move |a| a.insist(attempt + 1, work, then)));
                    }
                    Err(e) => a.failed(e),
                }
            });
        });
    }

    /// Fetches the playlists and doesn't give up if Spotify is throttling or the network is having trouble.
    fn load_playlists(&mut self, attempt: u32) {
        self.listed = Instant::now();
        let api = self.api.clone();
        thread::spawn(move || {
            let result = api.playlists();
            post(move |a| {
                // Signed out or reconnected in the meantime?
                if !a.is_current(&api) {
                    return;
                }
                match result {
                    Ok(lists) => a.show_library(lists),
                    Err(Error::LoggedOut) => a.failed(Error::LoggedOut),
                    Err(e) => {
                        a.explain(Hint::Sync, &e);
                        a.view().set_library_hint(a.sync_stuck.as_deref().unwrap_or_default().into());
                        Timer::single_shot(again_in(&e, attempt), move || {
                            post(move |a| a.load_playlists(attempt + 1));
                        });
                    }
                }
            });
        });
    }

    fn show_library(&mut self, lists: Vec<Collection>) {
        self.library_known = true;
        if !self.learning {
            self.sync_stuck = None;
        }
        if !lists.is_empty() && lists == self.library {
            self.learn_members();
            return;
        }
        // Same snapshot, but a different number of songs: someone else changed something at the same time as us.
        for new in &lists {
            if self.library.iter().any(|old| old.uri == new.uri && old.snapshot == new.snapshot && new.songs > 0 && old.songs != new.songs) {
                self.kept.forget(&new.uri);
                self.members.renew(&new.uri, &new.snapshot, "");
            }
        }
        self.library = lists;
        self.draw_library();
        self.learn_members();
    }

    fn draw_library(&mut self) {
        if self.api.has_login() {
            self.kept.save(LIBRARY, &self.library);
        }
        let context = self.context().to_string();
        self.lists.own.set(self.library.iter().filter(|c| c.editable).map(|c| tile(c, "")).collect());
        self.show_library_rows();
        let mut quick: Vec<Tile> = [LIKES, DJ].iter().filter_map(|uri| self.known(uri)).map(|c| tile(&c, &context)).collect();
        quick.extend(self.library.iter().filter(|c| c.uri != DJ).take(4).map(|c| tile(c, &context)));
        self.lists.quick.set(quick);
        self.show_members();
    }

    fn show_library_rows(&mut self) {
        let context = self.context().to_string();
        let loading = &Vec::new();
        let shows: Vec<_> = match &self.saved {
            // Saved episodes belong to the podcasts, but are a list of their own.
            Some([_, shows]) => self.known(EPISODES).into_iter().chain(shows.iter().cloned()).collect(),
            None => Vec::new(),
        };
        let (items, none) = match (self.view().get_library_kind(), &self.saved) {
            (0, _) if !self.library_known => {
                (loading, self.sync_stuck.as_deref().unwrap_or_else(|| tr("Loading your playlists.")))
            }
            (0, _) => (&self.library, tr("You don't have any playlists yet.")),
            (3, _) if !self.api.can_follow() && self.api.has_login() => (loading, tr("Open an artist and click the heart, then Spotify asks for your permission once.")),
            (3, _) => match &self.followed {
                Some(all) => (all, tr("You don't follow any artists yet. Use the heart on an artist's page.")),
                None => (loading, tr("Loading.")),
            },
            (_, None) => (loading, tr("Loading.")),
            (1, Some([albums, _])) => (albums, tr("You haven't saved any albums yet. Use the heart on an album page.")),
            (_, Some(_)) => (&shows, ""),
        };
        if self.view().get_library_kind() == 0 && self.library_filter.is_empty() && !self.settings.folders.is_empty() {
            self.lists.library.set(self.folder_rows(&context));
            self.mark_library(&context);
        } else {
            let shown = items.iter().filter(|c| fold(&c.title).contains(&self.library_filter));
            // Audiobooks sit among the podcasts and say so.
            let row = |c: &Collection| if is_book(c) { Tile { subtitle: hints::about(c).into(), ..tile(c, &context) } } else { tile(c, &context) };
            self.lists.library.set(shown.map(row).collect());
        }
        let hint = if items.is_empty() { none } else { tr("Nothing here has that name.") };
        self.view().set_library_hint(hint.into());
    }

    fn show_shelves(&mut self, groups: Vec<(&str, Vec<Collection>)>) {
        let (rows, shelves) = self.shelves(groups, 10);
        self.lists.shelves = rows;
        self.view().set_shelves(shelves);
    }

    fn check_like(&self) {
        let uri = self.state.track.uri.clone();
        let can = self.api.has_login() && is_playable(&uri);
        let v = self.view();
        v.set_can_like(can);
        v.set_liked(false);
        v.set_in_playlist(self.members.anywhere(&uri));
        if !can {
            return;
        }
        self.like_asked.set(Instant::now());
        // Errors here are unimportant, the heart just stays empty.
        let api = self.api.clone();
        thread::spawn(move || {
            if let Ok(liked) = api.is_liked(&uri) {
                post(move |a| {
                    if a.state.track.uri == uri {
                        a.view().set_liked(liked);
                    }
                    if a.view().get_menu_song().uri == uri {
                        a.view().set_sheet_liked(liked);
                    }
                });
            }
        });
    }

    /// Asks where the current song should go: Liked Songs or a playlist.
    fn open_heart(&mut self) {
        // Maybe something has changed on the phone.
        if self.listed.elapsed() > Duration::from_secs(60) && self.api.has_login() {
            self.load_playlists(0);
        }
        let row = self.song_row(&self.state.track, "");
        let v = self.view();
        v.set_menu_song(row);
        v.set_sheet_liked(v.get_liked());
        v.set_sheet("heart".into());
        self.show_members();
    }

    /// Applies to the song the window was opened with, even if the next one is playing by now.
    fn toggle_like(&mut self) {
        let v = self.view();
        let on = !v.get_sheet_liked();
        let uri = v.get_menu_song().uri.to_string();
        v.set_sheet_liked(on);
        if self.state.track.uri == uri {
            v.set_liked(on);
        }
        self.background(
            move |api| Ok(api.set_liked(&uri, on).map(|()| uri)),
            move |a, result| match result {
                Ok(uri) => a.toast(liked_text(on, uri.starts_with("spotify:episode:"))),
                Err(e) => {
                    a.view().set_sheet_liked(!on);
                    a.check_like();
                    a.failed(e);
                }
            },
        );
    }

    fn like_song(&mut self, uri: &str) {
        let uri = uri.to_string();
        let song = uri.clone();
        self.background(
            move |api| api.set_liked(&uri, true),
            move |a, ()| {
                if a.state.track.uri == song {
                    a.view().set_liked(true);
                }
                a.toast(liked_text(true, song.starts_with("spotify:episode:")));
            },
        );
    }

    // ---- Managing albums, podcasts and playlists ----

    fn check_saved(&self) {
        let uri = self.open.uri.clone();
        let api = self.api.clone();
        thread::spawn(move || {
            if let Ok(saved) = api.is_liked(&uri) {
                post(move |a| {
                    if a.open.uri == uri {
                        a.view().set_list_saved(saved);
                    }
                });
            }
        });
    }

    fn toggle_save(&mut self) {
        let playlist = self.open.uri.starts_with("spotify:playlist:");
        if playlist && !self.may_edit() {
            return;
        }
        let on = !self.view().get_list_saved();
        self.view().set_list_saved(on);
        let uri = self.open.uri.clone();
        let item = Collection { uri: uri.clone(), ..self.header.clone() };
        self.background(
            move |api| api.set_liked(&uri, on),
            move |a, ()| {
                if playlist {
                    a.playlist_saved(item, on);
                } else if let Some([albums, shows]) = &mut a.saved {
                    let list = if item.uri.starts_with("spotify:show:") || is_book(&item) { shows } else { albums };
                    list.retain(|c| c.uri != item.uri);
                    if on {
                        list.insert(0, item);
                    }
                }
                a.show_library_rows();
                a.toast(if on { tr("Saved to your library") } else { tr("Removed from your library") });
            },
        );
    }

    /// Without the new permission, the UI shows how to get it.
    fn may_edit(&self) -> bool {
        let v = self.view();
        if !v.get_can_edit() {
            v.set_sheet("login".into());
        }
        v.get_can_edit()
    }

    /// Puts the selected song into the playlist, or takes it out if it is already in there.
    fn toggle_in_playlist(&mut self, list: &str) {
        if !self.may_edit() || !self.api.has_login() || !self.changing.insert(list.to_string()) {
            return;
        }
        let uri = self.view().get_menu_song().uri.to_string();
        let name = self.library.iter().find(|c| c.uri == list).map(|c| c.title.clone()).unwrap_or_default();
        let known = self.members.has(list, &uri);
        let on = known != Some(true);
        self.members.set(list, &uri, on);
        self.show_members();
        let song = self.track(&uri);
        let (list, api) = (list.to_string(), self.api.clone());
        thread::spawn(move || {
            // Not read yet? Then look first, so that nothing gets added twice.
            let result = match known {
                Some(true) => api.remove_from_playlist(&list, &uri).map(Some),
                Some(false) => api.add_to_playlist(&list, &uri).map(Some),
                None => api.members(&list, |_| {}).and_then(|songs| {
                    let new = songs.iter().all(|t| t.uri != uri);
                    if new { api.add_to_playlist(&list, &uri).map(Some) } else { Ok(None) }
                }),
            };
            post(move |a| {
                a.changing.remove(&list);
                match result {
                    Ok(changed) => {
                        let text = match (on, changed.is_some()) {
                            (true, true) => fill("Added to “{}”", &[&name]),
                            (true, false) => fill("Already in “{}”", &[&name]),
                            _ => fill("Removed from “{}”", &[&name]),
                        };
                        a.toast(&text);
                        if let Some(snapshot) = changed {
                            a.changed_myself(&list, &snapshot, |s| if on { s.add(song) } else { s.remove(&uri) });
                        }
                        a.show_again(&list);
                    }
                    Err(e) => {
                        a.members.set(&list, &uri, !on);
                        a.show_members();
                        a.failed(e);
                    }
                }
            });
        });
    }

    /// Check marks on the playlists containing the selected song, filled heart for the current one.
    fn show_members(&self) {
        let v = self.view();
        let song = v.get_menu_song().uri.to_string();
        self.lists.own.mark_all(|list| self.members.has(list, &song) == Some(true));
        v.set_in_playlist(self.members.anywhere(&self.state.track.uri));
    }

    /// Reads changed playlists one after another in the background.
    fn learn_members(&mut self) {
        if self.learning || !self.api.has_login() {
            return;
        }
        let mut todo = self.members.outdated(&self.library);
        if todo.is_empty() {
            self.show_members();
            self.show_sync();
            return;
        }
        // What the user is looking at comes first. If it is being loaded already, it counts as read afterwards.
        let open = &self.open.uri;
        todo.retain(|(list, _)| !(self.open.loading && list == open) && !self.changing.contains(list));
        todo.sort_by_key(|(list, _)| list != open);
        let Some((list, snapshot)) = todo.into_iter().next() else { return self.learn_in(Duration::from_secs(2)) };
        self.learning = true;
        self.reading = list.clone();
        self.pages_read = 0;
        self.sync_stuck = None;
        self.show_sync();
        let api = self.api.clone();
        thread::spawn(move || {
            let result = api.members(&list, |pages| {
                post(move |a| {
                    a.pages_read = pages;
                    a.show_sync();
                })
            });
            post(move |a| {
                a.learning = false;
                a.reading.clear();
                if !a.is_current(&api) {
                    return;
                }
                a.pages_read = 0;
                let songs = match result {
                    Ok(tracks) => Some(tracks),
                    // Spotify doesn't hand out this playlist, don't keep asking again.
                    Err(Error::Status(403 | 404)) => None,
                    Err(e) => {
                        a.explain(Hint::Sync, &e);
                        return a.learn_in(again_in(&e, 0).max(Duration::from_secs(60)));
                    }
                };
                // During a change of our own, what was read may already be outdated, so try again later.
                if !a.changing.contains(&list) && a.moves.is_empty() && !a.moving {
                    a.learned(list, snapshot, songs);
                }
                a.show_sync();
                a.learn_in(crate::spotify::CALM);
            });
        });
    }

    /// Answers that arrive after signing out or with another account must neither be shown nor kept.
    fn is_current(&self, api: &Arc<Api>) -> bool {
        Arc::ptr_eq(&self.api, api) && api.has_login()
    }

    fn learn_in(&self, wait: Duration) {
        self.timers.learn.start(TimerMode::SingleShot, wait, || post(App::learn_members));
    }

    /// Saves right away, so that nothing has to be read twice after closing in between.
    fn learned(&mut self, list: String, snapshot: String, songs: Option<Vec<Track>>) {
        self.members.learn(list.clone(), snapshot.clone(), songs.as_deref().unwrap_or_default());
        self.members.save(&self.dir);
        self.show_members();
        let Some(tracks) = songs else { return };
        let songs = Songs { snapshot, total: tracks.len(), tracks };
        self.kept.save(&list, &songs);
        if self.open.uri == list && !self.open.loading {
            self.open.snapshot = songs.snapshot;
            self.replace_open(&list, songs.tracks, songs.total);
        }
    }

    /// Creates a playlist. If the request comes from the song menu or the heart, the song goes right into it.
    fn create_playlist(&mut self, name: &str) {
        let name = name.trim().to_string();
        if name.is_empty() || !self.may_edit() {
            return;
        }
        let v = self.view();
        let song = matches!(v.get_sheet().as_str(), "add" | "heart").then(|| v.get_menu_song().uri.to_string());
        v.set_sheet(SharedString::default());
        self.background(
            move |api| {
                let made = api.create_playlist(&name)?;
                if let Some(song) = song {
                    api.add_to_playlist(&made.uri, &song)?;
                }
                Ok(made)
            },
            |a, made| {
                a.toast(&fill("“{}” has been created", &[&made.title]));
                a.view().set_library_kind(0);
                a.playlist_changed(&made.uri);
            },
        );
    }

    fn remove_song(&mut self, uri: &str) {
        if !self.may_edit() {
            return;
        }
        let (list, uri) = (self.open.uri.clone(), uri.to_string());
        let (from, song) = (list.clone(), uri.clone());
        self.background(
            move |api| api.remove_from_playlist(&from, &song),
            move |a, snapshot| {
                a.toast(tr("Removed from the playlist"));
                a.members.set(&list, &uri, false);
                a.changed_myself(&list, &snapshot, |s| s.remove(&uri));
                if a.open.uri == list {
                    let before = a.open.tracks.len();
                    a.open.tracks.retain(|t| t.uri != uri);
                    a.open.total -= (before - a.open.tracks.len()).min(a.open.total);
                    a.show_songs();
                }
            },
        );
    }

    fn playlist_changed(&mut self, uri: &str) {
        self.load_playlists(0);
        self.show_again(uri);
    }

    fn show_again(&mut self, uri: &str) {
        if self.open.uri == uri && self.place.page == Page::Collection {
            self.load_collection(uri);
        }
    }

    /// Everything known about a song that is visible somewhere.
    fn track(&self, uri: &str) -> Option<Track> {
        let profile = self.profile().map(|p| p.songs.iter());
        let all = self.open.tracks.iter().chain(&self.found.tracks).chain(&self.queue).chain(&self.recap).chain(profile.into_iter().flatten());
        all.chain([&self.state.track]).find(|t| t.uri == uri).cloned()
    }

    // ---- Setup wizard ----

    fn open_wizard(&mut self, step: i32) {
        self.view().set_full(false);
        self.view().set_wizard(step);
    }

    fn finish_wizard(&mut self) {
        self.view().set_wizard(-1);
        self.settings.welcomed = true;
        self.settings.save(&self.dir);
        self.show_permaplay();
    }

    fn install_player(&mut self) {
        self.view().set_player_percent(0);
        self.show_player("loading");
        self.remote.install();
    }

    fn save_key(&mut self, key: &str) {
        let key = key.trim();
        if key.len() < 12 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            self.toast(tr("That doesn't look like a key. Please copy all of it from the portal."));
            return;
        }
        self.show_player("starting");
        self.remote.set_key(key.to_string());
    }

    // ---- Easter Egg ----

    fn egg(&mut self, what: &str) {
        self.keys.push_str(what);
        let from = self.keys.len().saturating_sub(10);
        self.keys = self.keys.split_off(from);
        if self.keys == "uuddlrlrba" {
            self.keys.clear();
            self.disco(0);
        }
    }

    /// Konami code: the accent color runs through the rainbow once.
    fn disco(&mut self, step: u32) {
        const STEPS: u32 = 120;
        if step == 0 {
            self.toast("Disco!");
        }
        if step >= STEPS {
            self.show_look(true);
            return;
        }
        self.view().set_accent(slint::Color::from_hsva((step * 18 % 360) as f32, 0.55, 1.0, 1.0));
        self.timers.egg.start(TimerMode::SingleShot, Duration::from_millis(100), move || {
            post(move |a| a.disco(step + 1));
        });
    }

    #[cfg(feature = "demo")]
    fn fill_demo(&mut self) {
        if self.api.has_login() || !self.settings.client_id.is_empty() || !self.library.is_empty() || self.queue.is_empty() {
            return;
        }
        let made = |offset: usize| -> Vec<Collection> {
            let names = ["Night Drive", "Kitchen Loud", "Focus", "Sunday Morning", "Running", "Summer 26", "Rainy Day", "Garage"];
            (0..8)
                .map(|i| Collection {
                    uri: format!("spotify:playlist:demo{offset}{i}"),
                    title: names[(i + offset) % 8].into(),
                    subtitle: count(40 + i * 13),
                    covers: self.queue[(i + offset) % self.queue.len()].covers.clone(),
                    ..Default::default()
                })
                .collect()
        };
        let (library, one, two) = (made(0), made(3), made(6));
        self.view().set_connected(true);
        self.show_library(library);
        self.show_shelves(vec![(tr("Keep listening"), one), (tr("Often played"), two)]);
    }

    /// Made-up library, so that every view can be checked without an account.
    #[cfg(feature = "demo")]
    fn fill_sample(&mut self, podcast: bool) {
        let made = |kind: &str, names: &[&str], subtitle: &str| -> Vec<Collection> {
            let made = names.iter().enumerate().map(|(i, name)| Collection {
                uri: format!("spotify:{kind}:sample{i}"),
                title: name.to_string(),
                subtitle: subtitle.into(),
                by: (kind != "show").then(|| crate::model::Person { uri: "spotify:user:mia".into(), name: "Mia".into() }),
                editable: kind == "playlist" && i != 1,
                ..Default::default()
            });
            made.collect()
        };
        let names = ["Night Drive", "Kitchen Loud", "Focus", "Sunday Morning", "Running", "Summer 26", "Rainy Day", "Garage"];
        let v = self.view();
        v.set_connected(true);
        v.set_can_edit(true);
        v.set_account("Sample".into());
        v.set_wizard(-1);
        v.set_player("ready".into());
        v.set_trouble("".into());
        let shows = made("show", &["Mixed Radio", "Tech Tonight", "True Finds"], "Sample Media");
        let albums = made("album", &["Long Nights", "Front Row"], "The Examples");
        self.saved = Some([albums.clone(), shows.clone()]);
        self.show_library(made("playlist", &names, &count(42)));
        self.show_shelves(vec![(tr("Your albums"), albums), (tr("Your podcasts"), shows)]);
        let kind = if podcast { "episode" } else { "track" };
        let tracks: Vec<Track> = (0..14)
            .map(|i| Track {
                uri: format!("spotify:{kind}:sample{i}"),
                title: format!("{} {}", names[i % 8], i + 1),
                artist: if podcast { "Mixed Radio" } else { "The Examples" }.into(),
                by: if podcast { Vec::new() } else { ["The Examples", "Hillside"][..1 + i % 2].iter().map(|n| crate::model::Person { uri: format!("spotify:artist:{n}"), name: n.to_string() }).collect() },
                album: if podcast { "12/29/2026, 12 min left" } else { "Long Nights" }.into(),
                album_uri: "spotify:album:sample0".into(),
                duration_ms: 180_000 + i as u64 * 7000,
                explicit: i % 3 == 0,
                ..Default::default()
            })
            .collect();
        let uri = if podcast { "spotify:show:sample0" } else { "spotify:playlist:sample0" };
        self.visit(Place { page: Page::Collection, uri: uri.into() });
        self.view().set_list_can_save(podcast);
        self.open.total = tracks.len();
        self.open.tracks = tracks.clone();
        self.show_songs();
        self.state.track = tracks[0].clone();
        self.state.context = uri.into();
        self.state.status = "playing".into();
        self.state.active = true;
        self.state.volume = 60;
        self.devices = [("Living room", "speaker"), ("Phone", "smartphone")]
            .map(|(name, kind)| Device { id: name.into(), name: name.into(), kind: kind.into(), active: false })
            .into();
        self.view().set_playing(true);
        self.view().set_can_like(true);
        self.show_track();
        self.show_context();
        self.show_options();
        self.show_devices();
        self.update_timers();
    }

    #[cfg(feature = "demo")]
    pub fn demo(&mut self, step: &str) {
        let v = self.view();
        match step {
            "full" => v.set_full(true),
            "cinema" => self.set_cinema(true),
            "leave" => self.set_cinema(false),
            // Changes the song, so that the window title changes too.
            cmd if cmd.starts_with("song:") => {
                self.state.track = self.open.tracks[cmd[5..].parse::<usize>().unwrap_or(0) % self.open.tracks.len()].clone();
                self.show_track();
            }
            cmd if cmd.starts_with("cover:") => {
                let url = format!("file:{}", &cmd[6..]);
                self.state.track.covers = Covers { mid: url.clone(), large: url };
                self.show_track();
            }
            "settings" => self.visit(Place { page: Page::Settings, uri: String::new() }),
            "queue" => self.open(QUEUE),
            "setup" => {
                self.disconnect();
                self.library.clear();
            }
            "hide" => self.close(),
            "toggle" => self.toggle_play(),
            "max" => self.ui.window().set_maximized(true),
            "home" => v.set_full(false),
            "show" => self.show_window(),
            "start" => self.visit(Place { page: Page::Start, uri: String::new() }),
            "likes" => self.open(LIKES),
            "playing" => {
                self.state.status = "playing".into();
                self.state.active = true;
                self.view().set_playing(true);
                self.update_timers();
            }
            cmd if cmd.starts_with("filter:") => {
                v.set_list_filter(cmd[7..].into());
                self.filter(&cmd[7..]);
            }
            cmd if cmd.starts_with("type:") || cmd.starts_with("press:") => {
                use slint::platform::{Key, WindowEvent};
                let keys: Vec<SharedString> = match &cmd[cmd.find(':').unwrap_or(0) + 1..] {
                    "down" => vec![Key::DownArrow.into()],
                    "up" => vec![Key::UpArrow.into()],
                    "enter" => vec![Key::Return.into()],
                    "esc" => vec![Key::Escape.into()],
                    words => words.replace('_', " ").chars().map(SharedString::from).collect(),
                };
                for text in keys {
                    self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                    self.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
                }
            }
            cmd if cmd.starts_with("click:") => {
                use slint::platform::{PointerEventButton, WindowEvent};
                let (x, y) = cmd[6..].split_once(',').unwrap_or_default();
                let position = slint::LogicalPosition::new(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                let button = PointerEventButton::Left;
                self.ui.window().dispatch_event(WindowEvent::PointerMoved { position });
                self.ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
                self.ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
            }
            cmd if cmd.starts_with("hover:") => {
                let (x, y) = cmd[6..].split_once(',').unwrap_or_default();
                let position = slint::LogicalPosition::new(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                self.ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
            }
            cmd if cmd.starts_with("sheet:") => v.set_sheet(cmd[6..].into()),
            cmd if cmd.starts_with("quality:") => {
                self.state.quality = cmd[8..].into();
                self.state.bits = 24;
                self.show_options();
            }
            "long" => {
                self.state.track.artist = "Der Heimer, Symba, SDP, The Examples, Hillside and many more".into();
                self.show_track();
            }
            "mini" => self.set_mini(true),
            "big" => self.set_mini(false),
            "recap" => {
                crate::recap::clear(&self.dir);
                crate::recap::sample(&self.dir, &self.open.tracks);
                self.visit(Place { page: Page::Recap, uri: String::new() });
            }
            "recap0" => self.visit(Place { page: Page::Recap, uri: String::new() }),
            "folders" => {
                let list = |i: usize| self.library[i].uri.clone();
                self.settings.folders = vec![
                    crate::folders::Folder { name: "Gaming".into(), open: true, lists: vec![list(1), list(4)] },
                    crate::folders::Folder { name: "Calm".into(), open: false, lists: vec![list(0), list(2), list(6)] },
                ];
                self.show_library_rows();
            }
            "keys" => self.set_hotkeys_on(true),
            "taken" => {
                self.taken = vec![2];
                self.show_hotkeys();
            }
            cmd if cmd.starts_with("record:") => self.record_hotkey(cmd[7..].parse().unwrap_or(0)),
            cmd if cmd.starts_with("doze:") => {
                self.set_sleep(1);
                let seconds = Duration::from_secs(cmd[5..].parse().unwrap_or(2));
                self.sleep = Some(Sleep::At(Instant::now() + seconds, 1));
            }
            "report" => self.make_report(),
            "offline" => v.set_offline(true),
            // Simulates a song having been added on the phone to the open playlist and to Liked Songs.
            "phone" => {
                let mut lists = self.library.clone();
                lists[0].snapshot = "neu".into();
                lists[0].title = "Renamed on phone".into();
                let (uri, mut tracks) = (self.open.uri.clone(), self.open.tracks.clone());
                tracks.insert(0, Track { uri: "spotify:track:handy".into(), title: "Added on phone".into(), ..tracks[0].clone() });
                let total = tracks.len();
                let song = self.state.track.uri.clone();
                self.synced(extras::News { lists: Some(lists), liked: Some((song, true)), likes: None });
                self.replace_open(&uri, tracks, total);
            }
            "intro" => {
                v.set_intro(true);
                self.play_intro();
            }
            "asleep" => eprintln!(
                "timer {} fading out {} own pause {} Permaplay {:?}",
                self.sleep.is_some(),
                self.falling_asleep,
                self.own_pause,
                self.view().get_permaplay_hint().as_str()
            ),
            cmd if cmd.starts_with("sleep:") => self.set_sleep(cmd[6..].parse().unwrap_or(0)),
            // Only the UI, Spotify doesn't notice any of this.
            "own" => {
                self.header.editable = true;
                self.view().set_list_editable(true);
            }
            cmd if cmd.starts_with("down:") || cmd.starts_with("move:") || cmd.starts_with("up:") => {
                use slint::platform::{PointerEventButton, WindowEvent};
                let (what, at) = cmd.split_once(':').unwrap_or_default();
                let (x, y) = at.split_once(',').unwrap_or_default();
                let position = slint::LogicalPosition::new(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                let button = PointerEventButton::Left;
                self.ui.window().dispatch_event(match what {
                    "down" => WindowEvent::PointerPressed { position, button },
                    "up" => WindowEvent::PointerReleased { position, button },
                    _ => WindowEvent::PointerMoved { position },
                });
            }
            "order" => {
                let titles: Vec<&str> = self.open.tracks.iter().map(|t| t.title.as_str()).collect();
                eprintln!("order {titles:?} pending {:?}", self.moves);
            }
            "nohint" => v.set_permaplay_hint(SharedString::default()),
            "inside" => {
                for list in self.library.iter().skip(2).step_by(3) {
                    self.members.learn(list.uri.clone(), String::new(), std::slice::from_ref(&self.state.track));
                }
                self.show_members();
            }
            cmd if cmd.starts_with("library:") => self.ui.global::<Do>().invoke_show_library(cmd[8..].parse().unwrap_or(0)),
            "speech" => {
                let said = json!({ "uri": "spotify:media:1", "decorations": { "identity": { "name": "Welcome" } } });
                self.on_event(Event::Track(crate::soloist::track(&said)));
            }
            cmd if cmd.starts_with("context:") => {
                self.state.context = cmd[8..].into();
                self.show_context();
            }
            "sample" => self.fill_sample(false),
            "podcast" => self.fill_sample(true),
            "artist" | "person" => {
                let uri = if step == "artist" { "spotify:artist:The Examples" } else { "spotify:user:mia" };
                let [albums, _] = self.saved.clone().unwrap_or_default();
                let mut profile = Profile { who: Collection { uri: uri.into(), title: "Mia".into(), ..Default::default() }, ..Default::default() };
                if step == "artist" {
                    profile.who.title = "The Examples".into();
                    profile.songs = self.open.tracks.clone();
                    profile.singles = albums.iter().map(|a| Collection { subtitle: "2026".into(), ..a.clone() }).collect();
                    profile.albums = profile.singles.clone();
                }
                self.profiles.push(profile);
                self.open(uri);
            }
            "menu" => self.show_menu_people(&self.view().get_menu_song().uri),
            "smart" => {
                self.api = Arc::new(Api::new("0", self.dir.join("neverhush.json")));
                self.settings.smart_shuffle = true;
                self.smart.offered.insert(smart::key(&self.open.tracks[2]));
                self.smart.offered.insert(smart::key(&self.state.track));
                self.state.shuffle = true;
                self.show_track();
                self.show_songs();
                self.show_options();
            }
            "paused" => {
                self.permaplay.set_enabled(true);
                self.state.status = "paused".into();
                self.permaplay.paused_by_user(Instant::now());
                self.show_permaplay();
            }
            "heart" => self.open_heart(),
            "liked" => v.set_liked(true),
            "noedit" => v.set_can_edit(false),
            "edit" => v.set_can_edit(true),
            cmd if cmd.starts_with("hold:") => self.set_hold(cmd[5..].parse().unwrap_or(10)),
            "grey" => self.show_accent([226, 224, 236]),
            "install" => self.install_player(),
            "finish" => self.finish_wizard(),
            cmd if cmd.starts_with("key:") => self.save_key(&cmd[4..]),
            cmd if cmd.starts_with("lang:") => self.set_language(&cmd[5..]),
            cmd if cmd.starts_with("wizard:") => self.open_wizard(cmd[7..].parse().unwrap_or(0)),
            cmd if cmd.starts_with("player:") => v.set_player(cmd[7..].into()),
            cmd if cmd.starts_with("sort:") => self.sort(cmd[5..].parse().unwrap_or(0)),
            cmd if cmd.starts_with("look:") => self.set_look(&cmd[5..]),
            cmd if cmd.starts_with("hex:") => self.set_hex(&cmd[4..]),
            cmd if cmd.starts_with("find:") => {
                v.set_query(cmd[5..].into());
                self.search(&cmd[5..]);
            }
            cmd if cmd.starts_with("lib:") => self.ui.global::<Do>().invoke_show_library(cmd[4..].parse().unwrap_or(0)),
            cmd if cmd.starts_with("picture:") => self.picked(cmd[8..].into()),
            "dialog" => self.pick_picture(),
            cmd if cmd.starts_with("details:") => self.open_details(&cmd[8..]),
            cmd if cmd.starts_with("kind:") => self.show_kind(cmd[5..].parse().unwrap_or(0)),
            "login" => {
                self.api = Arc::new(Api::new(&self.settings.client_id, self.dir.join("spotify.session")));
                self.connected();
            }
            cmd if cmd.starts_with("visit:") => self.open(&cmd[6..]),
            // Puts the nth song of the open list into a playlist or takes it out again.
            cmd if cmd.starts_with("put:") => {
                let (list, n) = cmd[4..].rsplit_once(':').unwrap_or_default();
                let row = song(&self.open.tracks[n.parse::<usize>().unwrap_or(0)], "");
                v.set_menu_song(row);
                self.toggle_in_playlist(list);
            }
            cmd if cmd.starts_with("take:") => {
                let uri = self.open.tracks[cmd[5..].parse::<usize>().unwrap_or(0)].uri.clone();
                self.remove_song(&uri);
            }
            cmd if cmd.starts_with("pull:") => {
                let (from, before) = cmd[5..].split_once('>').unwrap_or_default();
                self.move_song(from.parse().unwrap_or(0), before.parse().unwrap_or(0));
            }
            "back" => self.back(),
            "logout" => self.disconnect(),
            "update" | "available" => {
                let changes = r#"[{"version":"9.9.9","en":["A first change","A second one that is so long that it needs more than a single line in this window, no matter what"]}]"#;
                self.show_update(Update { version: "9.9.9".into(), ready: step == "update", changes: serde_json::from_str(changes).unwrap() });
            }
            "updated" => v.set_popup("updated".into()),
            "changes" => self.open_changes(),
            "restart" => self.update_now(),
            "end" => self.load_more(),
            cmd if cmd.starts_with("open?") => {
                let ids = |t: &[Track]| t.iter().map(|t| t.uri.rsplit(':').next().unwrap_or("").to_string()).collect::<Vec<_>>().join(" ");
                let t = &self.open.tracks;
                let last = &t[t.len().saturating_sub(3)..];
                eprintln!(
                    "OPEN {} {}: {}/{} [{} .. {}] state {:?}, library {}, unread {}",
                    &cmd[5..], self.open.uri, t.len(), self.open.total, ids(&t[..t.len().min(4)]), ids(last),
                    self.open.snapshot, self.library.len(), self.members.outdated(&self.library).len()
                );
            }
            "first" => {
                if let Some(uri) = self.library.get(1).map(|c| c.uri.clone()) {
                    self.open(&uri);
                }
            }
            "scroll" | "sidebar" => {
                use slint::platform::WindowEvent;
                let position = slint::LogicalPosition::new(if step == "scroll" { 700.0 } else { 150.0 }, 500.0);
                self.ui.window().dispatch_event(WindowEvent::PointerMoved { position });
                self.ui.window().dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -600.0 });
            }
            cmd if cmd.starts_with("cmd:") => {
                trace(cmd);
                self.remote.cmd(&cmd[4..]);
            }
            path => {
                if let Ok(shot) = self.ui.window().take_snapshot() {
                    let _ = image::save_buffer(path, shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8);
                }
            }
        }
    }
}

/// Songs and podcast episodes, everything else is a list.
fn is_playable(uri: &str) -> bool {
    uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:")
}

fn liked_text(on: bool, episode: bool) -> &'static str {
    match (on, episode) {
        (true, false) => tr("Added to Liked Songs"),
        (false, false) => tr("Removed from Liked Songs"),
        (true, true) => tr("Episode saved"),
        (false, true) => tr("Episode removed"),
    }
}

/// Audio quality in words, empty if Soloist doesn't know it.
fn quality_text(tier: &str, bits: u8) -> String {
    match tier {
        "low" => tr("Low quality").into(),
        "normal" => tr("Normal quality").into(),
        "high" => tr("High quality").into(),
        "very_high" => tr("Very high quality").into(),
        "lossless" if bits > 0 => fill("Lossless, {} bit", &[&bits]),
        "lossless" => "Lossless".into(),
        _ => String::new(),
    }
}

/// `#ff8800` or `ff8800`
fn hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim().trim_start_matches('#');
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

/// Like `post`, but for things that must not leave the UI thread (images).
fn with_app(f: impl FnOnce(&mut App) + 'static) {
    Timer::single_shot(Duration::ZERO, move || {
        APP.with_borrow_mut(|app| {
            if let Some(app) = app {
                f(app);
            }
        });
    });
}

#[cfg(feature = "demo")]
fn trace(what: &str) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let line: String = what.chars().take(110).collect();
    eprintln!("{:7.2} {line}", START.get_or_init(Instant::now).elapsed().as_secs_f32());
}

/// Name of a program for display.
fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

pub fn count(n: usize) -> String {
    if n == 1 { tr("1 song").into() } else { fill("{} songs", &[&n]) }
}

