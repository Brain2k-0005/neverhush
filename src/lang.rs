//! Languages: English is in the code, the translations are in `lang/<language>/LC_MESSAGES/neverhush.po`.
//! Slint and the Rust part use the same files.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Code and file, English first.
const LANGS: [(&str, &str); 4] = [
    ("en", ""),
    ("de", include_str!("../lang/de/LC_MESSAGES/neverhush.po")),
    ("es", include_str!("../lang/es/LC_MESSAGES/neverhush.po")),
    ("fr", include_str!("../lang/fr/LC_MESSAGES/neverhush.po")),
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The system's language, otherwise English.
#[cfg(windows)]
pub fn of_system() -> &'static str {
    // SAFETY: A pure query without parameters.
    match unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff {
        0x07 => "de",
        0x0a => "es",
        0x0c => "fr",
        _ => "en",
    }
}

/// The system's language, otherwise English.
#[cfg(unix)]
pub fn of_system() -> &'static str {
    // Started from the Finder, a program on the Mac has no language variables.
    let mac = || std::process::Command::new("defaults").args(["read", "-g", "AppleLocale"]).output().ok();
    let asked = if cfg!(target_os = "macos") { mac().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()) } else { None };
    let set = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|v| !v.is_empty()));
    let name = asked.or(set).unwrap_or_default();
    LANGS.iter().map(|l| l.0).find(|code| name.starts_with(code)).unwrap_or("en")
}

pub fn set(code: &str) {
    CURRENT.store(LANGS.iter().position(|l| l.0 == code).unwrap_or(0), Ordering::Relaxed);
    // An empty name makes Slint pick the language from the code, i.e. English.
    let code = current();
    let _ = slint::select_bundled_translation(if code == "en" { "" } else { code });
}

pub fn current() -> &'static str {
    LANGS[CURRENT.load(Ordering::Relaxed)].0
}

/// Translates a text that appears exactly like this in the files.
pub fn tr(text: &'static str) -> &'static str {
    static TABLES: [OnceLock<HashMap<String, String>>; LANGS.len()] = [const { OnceLock::new() }; LANGS.len()];
    let i = CURRENT.load(Ordering::Relaxed);
    if i == 0 {
        return text;
    }
    TABLES[i].get_or_init(|| parse(LANGS[i].1)).get(text).map_or(text, |t| t)
}

/// Like `tr`, then inserts the values for `{}` in order.
pub fn fill(text: &'static str, values: &[&dyn std::fmt::Display]) -> String {
    let mut parts = tr(text).split("{}");
    let mut out = parts.next().unwrap_or_default().to_string();
    for (i, part) in parts.enumerate() {
        if let Some(v) = values.get(i) {
            out += &v.to_string();
        }
        out += part;
    }
    out
}

fn parse(po: &str) -> HashMap<String, String> {
    let quoted = |line: &str, key: &str| -> Option<String> {
        let s = line.trim().strip_prefix(key)?.trim().strip_prefix('"')?.strip_suffix('"')?;
        Some(s.replace("\\\"", "\"").replace("\\\\", "\\"))
    };
    let mut table = HashMap::new();
    let mut id = String::new();
    for line in po.lines() {
        if let Some(s) = quoted(line, "msgid") {
            id = s;
        } else if let Some(s) = quoted(line, "msgstr").filter(|_| !id.is_empty()) {
            table.insert(std::mem::take(&mut id), s);
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// All texts that appear as a literal after one of the calls.
    fn used(source: &str, calls: &[&str]) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for call in calls {
            for (at, _) in source.match_indices(call) {
                // `write_str(` ends like `tr(`, but translates nothing.
                if source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some(rest) = source[at + call.len()..].trim_start().strip_prefix('"') else { continue };
                found.extend(rest.split('"').next().map(String::from));
            }
        }
        found
    }

    #[test]
    fn every_text_is_translated() {
        let mut texts = BTreeSet::new();
        for dir in ["ui", "src", "src/app", "src/soloist", "src/hotkeys", "src/unix"] {
            for file in std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().is_file()) {
                if file.file_name() == "lang.rs" {
                    continue;
                }
                let source = std::fs::read_to_string(file.path()).unwrap();
                texts.extend(used(&source, if dir == "ui" { &["@tr("] } else { &["tr(", "fill("] }));
            }
        }
        assert!(texts.len() > 150, "only {} texts found", texts.len());
        for (code, po) in &LANGS[1..] {
            let table = parse(po);
            for text in &texts {
                let Some(t) = table.get(text) else { panic!("{code}: \"{text}\" is missing") };
                assert!(!t.is_empty(), "{code}: \"{text}\" is empty");
                assert_eq!(t.matches("{}").count(), text.matches("{}").count(), "{code}: placeholders in \"{text}\"");
            }
            let unused: Vec<_> = table.keys().filter(|k| !texts.contains(*k)).collect();
            assert!(unused.is_empty(), "{code}: unused {unused:?}");
        }
    }

    #[test]
    fn values_fill_the_gaps() {
        assert_eq!(fill("{} of {} loaded", &[&3, &"9 Songs"]), "3 of 9 Songs loaded");
    }
}
