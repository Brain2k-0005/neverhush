//! What Spotify's own app can do with the library beyond playing it: follow artists, keep other people's playlists,
//! rename your own ones, show them to others or delete them.

use super::*;

/// The artists you follow, kept on disk.
const ARTISTS: &str = "artists";
/// Edge of the picture in the window for changing a playlist.
const PICTURE: u16 = 88;

impl App {
    /// Without the permission to see and change who you follow, the UI shows how to get it.
    fn may_follow(&self) -> bool {
        let may = self.api.can_follow();
        if !may {
            self.view().set_sheet("login".into());
        }
        may
    }

    /// The list from the last time appears right away, Spotify is only asked once per start.
    pub(super) fn load_followed(&mut self) {
        if self.followed_asked || !self.api.can_follow() {
            return;
        }
        self.followed_asked = true;
        if self.followed.is_none() {
            self.followed = self.kept.load(ARTISTS);
        }
        let api = self.api.clone();
        thread::spawn(move || {
            let result = api.followed();
            post(move |a| {
                if !a.is_current(&api) {
                    return;
                }
                match result {
                    Ok(all) => a.set_followed(all),
                    Err(e) => {
                        a.followed_asked = false;
                        a.failed(e);
                    }
                }
            });
        });
    }

    fn set_followed(&mut self, all: Vec<Collection>) {
        self.kept.save(ARTISTS, &all);
        self.followed = Some(all);
        self.show_followed();
        self.show_library_rows();
    }

    /// Is the artist on the page one of them?
    pub(super) fn show_followed(&self) {
        let uri = &self.place.uri;
        self.view().set_profile_followed(self.followed.iter().flatten().any(|c| c.uri == *uri));
    }

    pub(super) fn toggle_follow(&mut self) {
        let Some(who) = self.profile().map(|p| p.who.clone()) else { return };
        if !self.may_follow() {
            return;
        }
        let on = !self.view().get_profile_followed();
        self.view().set_profile_followed(on);
        let api = self.api.clone();
        thread::spawn(move || {
            let result = api.set_liked(&who.uri, on);
            post(move |a| {
                if !a.is_current(&api) {
                    return;
                }
                if let Err(e) = result {
                    a.show_followed();
                    return a.failed(e);
                }
                let name = &who.title;
                a.toast(&if on { fill("You now follow {}", &[name]) } else { fill("You no longer follow {}", &[name]) });
                // Without the list there is nothing to change, it gets read later anyway.
                if let Some(mut all) = a.followed.clone() {
                    all.retain(|c| c.uri != who.uri);
                    if on {
                        all.insert(0, who);
                    }
                    a.set_followed(all);
                }
            });
        });
    }

    /// Someone else's playlist was saved or taken out.
    pub(super) fn playlist_saved(&mut self, item: Collection, on: bool) {
        self.library.retain(|c| c.uri != item.uri);
        if on {
            self.library.insert(0, item);
        }
        self.draw_library();
    }

    /// Only your own playlists can be renamed or deleted, not the ones you may merely add songs to.
    pub(super) fn is_mine(&self, uri: &str) -> bool {
        let me = format!("spotify:user:{}", self.api.known_me());
        self.library.iter().any(|c| c.uri == uri && c.by.as_ref().is_some_and(|b| b.uri == me))
    }

    pub(super) fn open_details(&mut self, uri: &str) {
        if !self.may_edit() {
            return;
        }
        let v = self.view();
        v.set_edit_uri(uri.into());
        v.set_edit_name(self.known(uri).map(|c| c.title).unwrap_or_default().into());
        v.set_edit_about(SharedString::default());
        v.set_edit_ready(false);
        v.set_edit_picture(Default::default());
        v.set_sheet("details".into());
        self.picture = None;
        let cover = self.known(uri).map(|c| c.covers.mid).unwrap_or_default();
        let of = uri.to_string();
        with_cover(&cover, Kind::Cover(PICTURE), move |image, _| {
            with_app(move |a| {
                // A picture picked in the meantime stays.
                if a.view().get_edit_uri() == of.as_str() && a.picture.is_none() {
                    a.view().set_edit_picture(image);
                }
            });
        });
        let uri = uri.to_string();
        self.background(
            move |api| api.details(&uri).map(|d| (uri, d)),
            |a, (uri, details)| {
                let v = a.view();
                if v.get_edit_uri() == uri.as_str() {
                    v.set_edit_name((&details.name).into());
                    v.set_edit_about((&details.about).into());
                    v.set_edit_public(details.public);
                    v.set_edit_ready(true);
                    a.details = details;
                }
            },
        );
    }

    /// Asks for a picture file. The dialog belongs to the system and runs beside the UI, so the music display goes on.
    pub(super) fn pick_picture(&mut self) {
        if !self.api.can_picture() {
            return self.view().set_sheet("login".into());
        }
        window::pick_picture(self.ui.window(), |file| {
            post(move |a| match file {
                Ok(file) => a.picked(file),
                Err(()) => a.toast(tr("To pick a picture, install zenity or kdialog.")),
            })
        });
    }

    pub(super) fn picked(&mut self, file: PathBuf) {
        let of = self.view().get_edit_uri();
        let edge = (PICTURE as f32 * self.ui.window().scale_factor()).round() as u32;
        thread::spawn(move || {
            let made = crate::cover::picture(&file, edge);
            post(move |a| {
                if a.view().get_edit_uri() != of || a.view().get_sheet() != "details" {
                    return;
                }
                match made {
                    Some((jpeg, preview)) => {
                        a.picture = Some(jpeg);
                        a.view().set_edit_picture(slint::Image::from_rgba8(preview));
                    }
                    None => a.toast(tr("This file isn't a picture that works here. JPG and PNG do.")),
                }
            });
        });
    }

    fn send_picture(&mut self, uri: String, jpeg: Vec<u8>) {
        let before = self.known(&uri).map(|c| c.covers).unwrap_or_default();
        self.background(
            move |api| {
                api.set_picture(&uri, &jpeg)?;
                // Spotify needs a moment until the playlist has its new address for the picture.
                for wait in [2, 4, 8] {
                    thread::sleep(Duration::from_secs(wait));
                    if let Ok(c) = api.collection(&uri)
                        && c.covers != before
                    {
                        return Ok((uri, Some(c.covers)));
                    }
                }
                Ok((uri, None))
            },
            |a, (uri, covers)| {
                let Some(covers) = covers else {
                    return a.toast(tr("Spotify has the picture, it will show up later"));
                };
                a.toast(tr("The playlist has its new picture"));
                if let Some(c) = a.library.iter_mut().find(|c| c.uri == uri) {
                    c.covers = covers.clone();
                }
                a.draw_library();
                if a.open.uri == uri {
                    let header = Collection { covers, ..a.header.clone() };
                    a.show_header(&header);
                    a.show_count();
                }
            },
        );
    }

    pub(super) fn save_details(&mut self, name: &str, about: &str, public: bool) {
        let new = Details { name: name.trim().into(), about: about.trim().into(), public };
        let uri = self.view().get_edit_uri().to_string();
        if new.name.is_empty() {
            return;
        }
        self.view().set_sheet(SharedString::default());
        if let Some(jpeg) = self.picture.take() {
            self.send_picture(uri.clone(), jpeg);
        }
        let changes = new.changes(&self.details);
        if changes.is_empty() {
            return;
        }
        self.background(
            move |api| api.set_details(&uri, changes).map(|()| uri),
            move |a, uri| {
                a.toast(tr("Playlist changed"));
                if let Some(c) = a.library.iter_mut().find(|c| c.uri == uri) {
                    c.title = new.name.clone();
                }
                if a.open.uri == uri {
                    a.header.title = new.name.clone();
                    a.view().set_list_title(new.name.into());
                }
                a.draw_library();
            },
        );
    }

    pub(super) fn delete_playlist(&mut self) {
        let uri = self.view().get_edit_uri().to_string();
        self.view().set_sheet(SharedString::default());
        self.background(
            move |api| api.set_liked(&uri, false).map(|()| uri),
            |a, uri| {
                a.toast(tr("Playlist deleted"));
                a.library.retain(|c| c.uri != uri);
                a.kept.forget(&uri);
                a.history.retain(|p| p.uri != uri);
                a.draw_library();
                if a.place.uri == uri {
                    a.back();
                    if a.place.uri == uri {
                        a.visit(Place { page: Page::Start, uri: String::new() });
                    }
                }
            },
        );
    }
}
