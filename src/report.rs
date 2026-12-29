//! Remembers crashes and writes a report that can be sent in case of problems.
//! Songs, account, keys and the user's name don't appear in it.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const FILE: &str = "crash.txt";

/// On a crash, writes down where it happened. Otherwise the window would simply vanish.
pub fn watch(dir: &Path) {
    let file = dir.join(FILE);
    let normal = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::write(&file, format!("Version {}, second {}\n{info}\n", env!("CARGO_PKG_VERSION"), now()));
        normal(info);
    }));
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn text(dir: &Path, player: &str, trouble: &str) -> String {
    let crash = std::fs::read_to_string(dir.join(FILE)).unwrap_or_else(|_| "none".into());
    let text = format!(
        "Neverhush {}\nSystem: {} {}\nPlayer: {player}\nMessage: {trouble}\nSecond: {}\nLast crash: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        now(),
        crash.trim()
    );
    let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
    without(&text, &home)
}

/// Paths often contain the real name.
fn without(text: &str, home: &str) -> String {
    if home.len() < 3 { text.into() } else { text.replace(home, "~") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_hides_the_home_folder() {
        assert_eq!(without(r"Error in C:\Users\eva\.neverhush\bin", r"C:\Users\eva"), r"Error in ~\.neverhush\bin");
        assert_eq!(without("unchanged", ""), "unchanged");
        let text = text(Path::new("does-not-exist"), "ready", "");
        assert!(text.contains(env!("CARGO_PKG_VERSION")) && text.contains("Last crash: none"));
    }
}
