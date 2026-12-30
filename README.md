<img src="ui/icons/app.svg" width="96" alt="Logo: nh wearing headphones">

# Neverhush

A lightweight music player for Windows, Mac (Apple chip) and Linux, written in Rust. It plays through your Spotify Premium account and has a mode of its own: **Permaplay** makes sure there is always music on your PC.

**[Website and downloads: neverhush.com](https://neverhush.com)**

![Neverhush with an open playlist](web/static/app.webp)

Neverhush is a private project. It is not affiliated with, endorsed by or supported by Spotify. Spotify is a trademark of Spotify AB.

## Permaplay

- When the music stops, Neverhush carries on after three seconds and fades in gently.
- Other programs are ignored, so the music keeps playing alongside videos and games.
- The music can make room for individual programs (Settings, Permaplay). It then fades out after four seconds of sound and comes back afterwards.
- After you pause by hand it stays quiet for ten minutes. The settings also offer 5 or 30 minutes, or "Never", in which case Permaplay waits for you to press play.
- If Spotify is playing on another device, Permaplay doesn't interfere.

## Setup

An assistant guides you through everything on first launch. Later you find it under Settings, Setup. Spotify Premium and an internet connection are required.

1. **Download the player.** Neverhush plays through [Soloist](https://developer.spotify.com/documentation/soloist), Spotify's official player without an interface. It is downloaded straight from Spotify only after you click, then its signature is checked. Spotify offers no signature for Linux. The assistant says so there, and every new version needs a click.
2. **Soloist key.** You get your personal key in the [Spotify portal](https://developer.spotify.com/dashboard/soloist). It stays on your computer and should never be shared.
3. **Pair the device.** Pick "Neverhush" once as the device in Spotify on your phone or PC.
4. **Connect the library.** Optional: playlists, Liked Songs and search need a free app ID.

## Lists and looks

- Every playlist can be searched and sorted by title, artist, album or length. A second click reverses the order. What plays is exactly what you see.
- A short intro runs at launch, a click skips it. `packaging/letters.py` cuts its parts out of the wordmark.
- The open window syncs with Spotify, so changes made on your phone show up: as soon as you come back to the window, otherwise the heart within three minutes and playlists within ten. Spotify only allows a limited number of requests, so Neverhush asks sparingly.
- The background follows the cover, stays dark purple like the logo or takes a color of your choice (Settings, Appearance).
- Full screen (F11 or the button next to the volume) shows only the cover with its colors blurred behind it. The bar appears when you move the mouse. Spotify doesn't give videos to third-party apps.
- "Fewer animations" turns transitions off. Without a choice of your own, the Windows setting applies.

## Mini player

The button next to Minimize, Ctrl + M or the icon next to the clock make the window small. It stays on top of all other windows, except games in exclusive full screen, and remembers its place. Drag it anywhere outside the buttons. A double-click or the button on the cover brings the big window back.

## Keys while gaming

Under Settings, Shortcuts you can turn on keys that work in every program: Ctrl + Alt and P, →, ←, Enter (heart), ↑ and ↓. Each one can be changed or removed. They are off by default, because other programs no longer receive those keys.

## Sleep timer

The moon at the top right ends the music after 15 to 90 minutes or after the current song. It gets quieter over the last 30 seconds. Afterwards Permaplay stays silent too, until you press play again.

## Recap

Shows your most played songs and artists of the last four weeks, the last six months or since the beginning. A song counts after half a minute, and only what Neverhush itself plays is counted. Everything is stored in `listened.jsonl` in the data folder, never leaves your computer and can be deleted on that page.

## Profiles

- Clicking an artist's name opens their page with songs, albums and singles. The song menu lists everyone involved.
- "by …" below a playlist leads to the person who made it. Since February 2026 Spotify no longer provides pictures, followers or a complete list for other people. Neverhush therefore shows the playlists it can find through search and in your own library.
- Your own profile is in the settings under "Spotify".

## Library, devices and sound

- Hovering over a cover shows a play button. Dancing bars show where the music is coming from.
- Right-click a song or use the three dots: play next, add to a playlist, save, go to the artist or album, remove from the playlist.
- The heart next to the current song asks where it should go: Liked Songs, one of your playlists or a new one. A check mark shows where it already is, another click removes it there.
- Your own folders for playlists: create them with the plus next to "Library", sort playlists into them with a right-click. Spotify doesn't share its folders with apps, so these exist only here.
- Songs in your own playlists can be dragged to another position while the list is sorted by "Original".
- The plus next to "Library" creates new playlists, they are private. The heart on their page saves albums and podcasts.
- Podcasts show how far you got and have buttons for 15 seconds back and 30 seconds forward.
- The device icon next to the volume moves the music to your phone or a speaker and keeps controlling it there.
- The shuffle button has three levels: off, shuffle and Smart Shuffle. After every three songs Smart Shuffle adds a suggestion that isn't in the list yet, by its artists or the people they work with. Spotify's own suggestions are not available to apps.
- Output device and volume leveling are in the settings under "Sound". Soloist restarts briefly for them. "Device only for Neverhush" gives the music exclusive use of the output device, so other programs may be silent there.
- The sound quality is shown below the Permaplay button, for example "Lossless, 24-bit". A small E marks songs with explicit lyrics.

## Languages

English, German, Spanish and French. On first launch the language of your system applies, you can change it in the assistant and in the settings. English is written in the code, the translations are in `lang/<language>/LC_MESSAGES/neverhush.po`. A test reports missing ones.

## Building

```powershell
cargo build --release
```

Needs Rust, and on Windows the C++ Build Tools. The program ends up in `target/release`. On Linux, `.github/workflows/downloads.yml` lists the packages you need.

GitHub builds the downloads for all three systems: Actions, "Downloads", "Run workflow". "Installers" then turns the result of such a run into the Windows installer, the Mac disk image and the Linux packages, and tries them out. The guide and the packaging scripts are in `packaging/`, the website is in `web/`. To release a version, put the packages from Actions into `downloads/` and run `packaging/publish.sh <version>`. Without a version the script only updates the website.

## Differences on Mac and Linux

- Fading works through Soloist's volume, because there is no mixer per program.
- Mac: Neverhush can't tell whether another program is making sound, and always uses the system's output device.
- Linux: other programs and output devices come from `pactl`. Keys for every program only work on X11.
- The mini player opens in the corner of the big window instead of remembering its place.

## Keys

| Key | Action |
| --- | --- |
| Space | Play, pause |
| Ctrl + ← / → | Previous, next song |
| Ctrl + ↑ / ↓ | Louder, quieter |
| Ctrl + F | Search the open list, otherwise everywhere |
| Ctrl + K | Search everywhere |
| F11 | Full screen on and off |
| Ctrl + M | Mini player on and off |
| Esc | Back, also leaves full screen and the mini player |

## Structure

| File | Purpose |
| --- | --- |
| `src/app.rs` | Connects everything, runs on the UI thread |
| `src/app/extras.rs` | Mini player, sleep timer, shortcuts, folders, reordering, recap, syncing |
| `src/permaplay.rs` | Permaplay's rules, pure logic with tests |
| `src/audio.rs` | Which program is making sound, fading in and out |
| `src/soloist.rs` | Starts and controls Soloist |
| `src/spotify.rs` | Web API and login |
| `src/cover.rs`, `src/rows.rs` | Covers, colors, lists |
| `src/lang.rs`, `lang/` | Languages |
| `src/folders.rs`, `src/hotkeys.rs`, `src/recap.rs` | Folders, keys for every program, listening counter |
| `src/members.rs` | Remembers which song is in which of your playlists |
| `src/unix/`, `src/soloist/`, `src/hotkeys/` | What differs between systems |
| `src/online.rs` | Notices whether there is internet |
| `src/report.rs` | Remembers crashes, report for sending |
| `ui/` | Interface in Slint, `ui/fonts` contains the font |

The key, the login and Soloist itself are only stored locally and are not part of this repository. On Windows the Spotify login is encrypted with your user account, on Mac and Linux only your account can read the file.

## Credits

The interface is built with [Slint](https://slint.dev) (used under GPL-3.0). Headlines are set in [Bagel Fat One](https://github.com/JAMO-TYPEFACE/BagelFat), reduced to Latin characters (SIL Open Font License, see `ui/fonts/OFL.txt`).

## License

[GPL-3.0](LICENSE). You may use, change and share Neverhush. If you share your own version, its source code has to be available under the same license. Soloist is a separate program by Spotify with its own terms and is not part of this repository.
