//! Lists for the UI. Covers are only loaded once a row becomes visible, and are kept in a small shared cache.

use crate::cover::{Kind, Loaded, Loader};
use crate::model::{Collection, Track, clock};
use crate::{Song, Tile};
use slint::{Image, Model, ModelNotify, ModelRc, ModelTracker, Timer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

pub const LIKES_COVER: &str = "likes";
pub const DJ_COVER: &str = "dj";

pub trait Row: Clone + 'static {
    fn url(&self) -> &str;
    fn set_cover(&mut self, image: Image);
    fn uri(&self) -> &str;
    fn current(&mut self) -> &mut bool;
}

macro_rules! row {
    ($t:ty) => {
        impl Row for $t {
            fn url(&self) -> &str {
                &self.cover_url
            }
            fn set_cover(&mut self, image: Image) {
                self.cover = image;
            }
            fn uri(&self) -> &str {
                &self.uri
            }
            fn current(&mut self) -> &mut bool {
                &mut self.current
            }
        }
    };
}
row!(Song);
row!(Tile);

pub fn song(t: &Track, current: &str) -> Song {
    Song {
        uri: (&t.uri).into(),
        title: (&t.title).into(),
        artist: (&t.artist).into(),
        artist_uri: t.by.first().map(|p| (&p.uri).into()).unwrap_or_default(),
        album: (&t.album).into(),
        album_uri: (&t.album_uri).into(),
        time: if t.duration_ms > 0 { clock(t.duration_ms).into() } else { Default::default() },
        cover_url: (&t.covers.mid).into(),
        cover: Image::default(),
        current: t.uri == current,
        suggested: false,
        explicit: t.explicit,
    }
}

pub fn tile(c: &Collection, current: &str) -> Tile {
    Tile {
        uri: (&c.uri).into(),
        title: (&c.title).into(),
        subtitle: (&c.subtitle).into(),
        cover_url: (&c.covers.mid).into(),
        cover: Image::default(),
        current: c.uri == current,
        ..Default::default()
    }
}

trait Changed {
    fn changed(&self, row: usize);
}

pub struct Rows<T: Row> {
    rows: RefCell<Vec<T>>,
    kind: Kind,
    notify: ModelNotify,
    me: Weak<Self>,
    /// Called when the end of the list comes into view.
    near_end: Option<fn()>,
}

impl<T: Row> Rows<T> {
    pub fn new(kind: Kind, near_end: Option<fn()>) -> Rc<Self> {
        Rc::new_cyclic(|me| Self { rows: RefCell::default(), kind, notify: ModelNotify::default(), me: me.clone(), near_end })
    }

    pub fn filled(kind: Kind, rows: Vec<T>) -> Rc<Self> {
        let new = Self::new(kind, None);
        *new.rows.borrow_mut() = rows;
        new
    }

    pub fn set(&self, rows: Vec<T>) {
        *self.rows.borrow_mut() = rows;
        self.notify.reset();
    }

    pub fn extend(&self, rows: Vec<T>) {
        let (start, count) = (self.rows.borrow().len(), rows.len());
        self.rows.borrow_mut().extend(rows);
        self.notify.row_added(start, count);
    }

    /// Moves a row to the gap before `before` without rebuilding the list.
    pub fn pull(&self, from: usize, before: usize) {
        let to = crate::model::pull(&mut self.rows.borrow_mut(), from, before);
        for i in to.into_iter().flat_map(|to| from.min(to)..=from.max(to)) {
            self.notify.row_changed(i);
        }
    }

    /// Marks the current entry and only reports rows that change.
    pub fn mark(&self, uri: &str) {
        self.mark_all(|row| !uri.is_empty() && row == uri);
    }

    pub fn mark_all(&self, on: impl Fn(&str) -> bool) {
        let mut changed = Vec::new();
        for (i, row) in self.rows.borrow_mut().iter_mut().enumerate() {
            let now = on(row.uri());
            if std::mem::replace(row.current(), now) != now {
                changed.push(i);
            }
        }
        for i in changed {
            self.notify.row_changed(i);
        }
    }
}

impl<T: Row> Changed for Rows<T> {
    fn changed(&self, row: usize) {
        if row < self.rows.borrow().len() {
            self.notify.row_changed(row);
        }
    }
}

impl<T: Row> Model for Rows<T> {
    type Data = T;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<T> {
        let (mut data, len) = {
            let rows = self.rows.borrow();
            (rows.get(row)?.clone(), rows.len())
        };
        if let Some(more) = self.near_end
            && row + 15 >= len
        {
            more();
        }
        let waiter = || Waiter::Row(self.me.clone() as Weak<dyn Changed>, row);
        if let Some(image) = cover(&data.url().to_string(), self.kind, waiter) {
            data.set_cover(image);
        }
        Some(data)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

pub fn model<T: Row>(rows: &Rc<Rows<T>>) -> ModelRc<T> {
    ModelRc::from(rows.clone())
}

type Then = Box<dyn FnOnce(Image, Option<[u8; 3]>)>;

enum Waiter {
    Row(Weak<dyn Changed>, usize),
    Then(Then),
}

struct Entry {
    image: Image,
    accent: Option<[u8; 3]>,
    used: u64,
}

struct Gallery {
    loader: Loader,
    ready: HashMap<(String, Kind), Entry>,
    waiting: HashMap<(String, Kind), Vec<Waiter>>,
    /// How many times an image has already failed to load.
    failed: HashMap<(String, Kind), u8>,
    clock: u64,
    scale: f32,
    likes: Image,
    /// Small and large, because the corners are part of the picture.
    dj: [Image; 2],
}

/// After that the placeholder stays until the window is reopened.
const MAX_FAILS: u8 = 4;

thread_local! {
    static GALLERY: RefCell<Option<Gallery>> = const { RefCell::new(None) };
}

fn capacity(kind: Kind) -> usize {
    match kind {
        Kind::Cover(..=80) => 260,
        Kind::Cover(..=250) => 60,
        _ => 3,
    }
}

pub fn init(loader: Loader) {
    let likes = Image::load_from_svg_data(include_bytes!("../ui/icons/likes.svg")).unwrap_or_default();
    let dj = include_str!("../ui/icons/dj.svg");
    let dj = [dj.into(), dj.replace("rx=\"25\"", "rx=\"8\"")]
        .map(|svg: String| Image::load_from_svg_data(svg.as_bytes()).unwrap_or_default());
    GALLERY.set(Some(Gallery { loader, ready: HashMap::new(), waiting: HashMap::new(), failed: HashMap::new(), clock: 0, scale: 1.0, likes, dj }));
}

fn lookup(url: &str, kind: Kind, waiter: impl FnOnce() -> Waiter) -> Option<(Image, Option<[u8; 3]>)> {
    if url.is_empty() {
        return None;
    }
    GALLERY.with_borrow_mut(|g| {
        let g = g.as_mut()?;
        if url == LIKES_COVER {
            return Some((g.likes.clone(), None));
        }
        if url == DJ_COVER {
            return Some((g.dj[matches!(kind, Kind::Cover(120..)) as usize].clone(), None));
        }
        g.clock += 1;
        let key = (url.to_string(), kind);
        if let Some(entry) = g.ready.get_mut(&key) {
            entry.used = g.clock;
            return Some((entry.image.clone(), entry.accent));
        }
        if g.failed.get(&key).is_some_and(|n| *n >= MAX_FAILS) {
            return None;
        }
        let waiting = g.waiting.entry(key).or_default();
        if waiting.is_empty() {
            g.loader.request(url, kind, g.scale);
        }
        waiting.push(waiter());
        None
    })
}

fn cover(url: &str, kind: Kind, waiter: impl FnOnce() -> Waiter) -> Option<Image> {
    lookup(url, kind, waiter).map(|c| c.0)
}

/// Fetches a single image and calls `then` as soon as it is there (also immediately).
pub fn with_cover(url: &str, kind: Kind, then: impl FnOnce(Image, Option<[u8; 3]>) + 'static) {
    let mut then: Option<Then> = Some(Box::new(then));
    if let Some((image, accent)) = lookup(url, kind, || Waiter::Then(then.take().unwrap())) {
        then.take().unwrap()(image, accent);
    }
}

/// Receives a finished image from the loader thread.
pub fn arrived(result: Result<Loaded, (String, Kind)>) {
    let (key, image, accent) = match result {
        Ok(l) => ((l.url, l.kind), Some(Image::from_rgba8(l.pixels)), l.accent),
        Err(key) => (key, None, None),
    };
    let waiting = GALLERY.with_borrow_mut(|g| {
        let g = g.as_mut()?;
        if image.is_none() {
            let fails = g.failed.entry(key.clone()).or_default();
            *fails += 1;
            if *fails < MAX_FAILS {
                // Whoever is waiting stays registered, the next attempt comes shortly.
                let (key, wait) = (key.clone(), Duration::from_secs(2 << *fails));
                Timer::single_shot(wait, move || again(&key));
                return None;
            }
        }
        if let Some(image) = &image {
            let kind = key.1;
            if g.ready.keys().filter(|k| k.1 == kind).count() >= capacity(kind) {
                let oldest = g.ready.iter().filter(|(k, _)| k.1 == kind).min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone());
                oldest.and_then(|k| g.ready.remove(&k));
            }
            g.ready.insert(key.clone(), Entry { image: image.clone(), accent, used: g.clock });
        }
        g.waiting.remove(&key)
    });
    let Some(image) = image else { return };
    for w in waiting.into_iter().flatten() {
        match w {
            Waiter::Row(rows, i) => {
                if let Some(rows) = rows.upgrade() {
                    rows.changed(i);
                }
            }
            Waiter::Then(then) => then(image.clone(), accent),
        }
    }
}

fn again(key: &(String, Kind)) {
    GALLERY.with_borrow(|g| {
        if let Some(g) = g
            && g.waiting.contains_key(key)
        {
            g.loader.request(&key.0, key.1, g.scale);
        }
    });
}

/// When the window opens: adopt the screen scaling and allow failed images again.
pub fn refresh(scale: f32) {
    GALLERY.with_borrow_mut(|g| {
        if let Some(g) = g {
            g.failed.clear();
            if g.scale != scale {
                g.scale = scale;
                g.ready.clear();
            }
        }
    });
}

/// Releases covers that were only needed for the open window.
pub fn trim() {
    GALLERY.with_borrow_mut(|g| {
        if let Some(g) = g {
            g.ready.retain(|k, _| matches!(k.1, Kind::Backdrop));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(n: usize) -> Vec<Song> {
        (0..n).map(|i| song(&Track { uri: format!("spotify:track:{i}"), ..Default::default() }, "")).collect()
    }

    #[test]
    fn marking_moves_the_current_song() {
        let rows = Rows::filled(Kind::ROW, songs(3));
        rows.mark("spotify:track:1");
        assert!(rows.row_data(1).unwrap().current && !rows.row_data(0).unwrap().current);
        rows.mark("spotify:track:2");
        assert!(rows.row_data(2).unwrap().current && !rows.row_data(1).unwrap().current);
        rows.mark("");
        assert!((0..3).all(|i| !rows.row_data(i).unwrap().current));
    }

    #[test]
    fn lists_grow_page_by_page() {
        let rows = Rows::filled(Kind::ROW, songs(2));
        rows.extend(songs(3));
        assert_eq!(rows.row_count(), 5);
        assert!(rows.row_data(5).is_none());
    }
}
