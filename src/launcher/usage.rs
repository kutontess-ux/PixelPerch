//! How much each app is used: the time the Screen time tab counted, the
//! starts Windows counts for Start (the registry's UserAssist), and the times
//! it was opened from here (`data\launcher.json`). All of it stays on this PC.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, RegCloseKey, RegEnumValueW, RegOpenKeyExW};
use windows::core::{HSTRING, PWSTR};

use crate::config::data_dir;
use crate::kept;
use crate::log;
use crate::screentime::Log;
use crate::search::AppItem;
use crate::search::fold::fold;

/// Programs and app ids; and shortcuts.
const LISTS: [&str; 2] = ["{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}", "{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}"];

const FILE: &str = "launcher.json";
const PINS: &str = "launcher-pins.json";
/// What one start counts against a minute of use.
const A_START: u32 = 10;

type Opened = BTreeMap<String, u32>;

/// Windows writes the names with each letter 13 further on.
fn unrot(s: &str) -> String {
    let turn = |c: char, a: u8| char::from((c as u8 - a + 13) % 26 + a);
    s.chars()
        .map(|c| match c {
            'a'..='z' => turn(c, b'a'),
            'A'..='Z' => turn(c, b'A'),
            _ => c,
        })
        .collect()
}

/// An entry's starts and the times it came to the front, together: an app
/// opened from elsewhere only has the latter.
fn count(data: &[u8]) -> u32 {
    let at = |i: usize| data.get(i..i + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if data.len() < 16 { 0 } else { at(4).saturating_add(at(8)) }
}

/// The name an entry is looked up by: a shortcut's is its file's name.
fn key(name: &str) -> Option<String> {
    let name = unrot(name).to_lowercase();
    if name.starts_with("ueme_") {
        return None;
    }
    match name.strip_suffix(".lnk") {
        Some(link) => link.rsplit('\\').next().map(|n| format!("{n}.lnk")),
        None => Some(name),
    }
}

/// The key of the minutes a program of this name was used.
fn time_key(name: &str) -> String {
    format!("{}.minutes", fold(name))
}

/// How much `app` was used.
pub fn of(app: &AppItem, used: &HashMap<String, u32>) -> u32 {
    let by = |k: String| used.get(&k).copied().unwrap_or(0);
    let starts = by(app.id.to_lowercase()).max(by(format!("{}.lnk", app.name.to_lowercase())));
    starts.saturating_mul(A_START).saturating_add(by(time_key(&app.name)))
}

fn from_file<T: serde::de::DeserializeOwned + Default>(file: &Path) -> T {
    kept::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The app `id` was opened from here.
pub fn opened(id: &str) {
    let file = data_dir().join(FILE);
    let mut all: Opened = from_file(&file);
    *all.entry(id.to_lowercase()).or_insert(0) += 1;
    if let Err(e) = kept::save(&file, &all) {
        log::debug(&format!("keeping what was opened failed: {e}"));
    }
}

/// The apps kept in front, by id in small letters, in the order they were pinned.
pub fn pins() -> Vec<String> {
    kept::load(&data_dir().join(PINS))
}

pub fn keep_pins(pins: &Vec<String>) {
    if let Err(e) = kept::save(&data_dir().join(PINS), pins) {
        log::debug(&format!("keeping the pinned apps failed: {e}"));
    }
}

/// By app id, program, shortcut or name, in small letters.
pub fn read() -> HashMap<String, u32> {
    let mut out = counted_by_windows();
    add(&mut out, &from_file(&data_dir().join(FILE)), &from_file(&data_dir().join("screentime.json")));
    out
}

fn add(out: &mut HashMap<String, u32>, opened: &Opened, time: &Log) {
    for (id, n) in opened {
        *out.entry(id.clone()).or_insert(0) += n;
    }
    for a in time.apps(i64::MIN..=i64::MAX) {
        *out.entry(time_key(&a.name)).or_insert(0) += (a.front / 60_000) as u32;
    }
}

/// Empty when Windows doesn't keep count.
fn counted_by_windows() -> HashMap<String, u32> {
    let mut out = HashMap::new();
    for list in LISTS {
        let path = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist\{list}\Count"));
        unsafe {
            let mut open = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, &path, None, KEY_QUERY_VALUE, &mut open) != ERROR_SUCCESS {
                continue;
            }
            for i in 0.. {
                let (mut name, mut data) = ([0u16; 1024], [0u8; 256]);
                let (mut n, mut d) = (name.len() as u32, data.len() as u32);
                let r = RegEnumValueW(open, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, None, Some(data.as_mut_ptr()), Some(&mut d));
                if r == windows::Win32::Foundation::ERROR_MORE_DATA {
                    continue;
                }
                if r != ERROR_SUCCESS {
                    break;
                }
                if let Some(k) = key(&String::from_utf16_lossy(&name[..n as usize])) {
                    let c = count(&data[..d as usize]);
                    let had = out.entry(k).or_insert(0);
                    *had = c.max(*had);
                }
            }
            let _ = RegCloseKey(open);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_read_as_windows_writes_them() {
        assert_eq!(key("Puebzr").as_deref(), Some("chrome"));
        assert_eq!(key(r"{0139Q44R-6NSR-49S2-8690-3QNSPNR6SSO8}\Tbbtyr Puebzr.yax").as_deref(), Some("google chrome.lnk"));
        assert_eq!(key("HRZR_PGYFRFFVBA"), None);
        let mut data = [0u8; 72];
        (data[4], data[8]) = (3, 40);
        assert_eq!(count(&data), 43);
        assert_eq!(count(&data[..8]), 0);
    }

    #[test]
    fn an_app_is_known_by_its_id_or_its_shortcut() {
        let used = HashMap::from([("chrome".to_string(), 5), ("zalo.lnk".to_string(), 9)]);
        let app = |name: &str, id: &str| AppItem { name: name.into(), id: id.into() };
        assert_eq!(of(&app("Google Chrome", "Chrome"), &used), 50);
        assert_eq!(of(&app("Zalo", "com.vng.zalo"), &used), 90);
        assert_eq!(of(&app("Paint", "Paint!App"), &used), 0);
    }

    #[test]
    fn opening_an_app_here_and_the_time_it_was_used_count_too() {
        let mut time = Log::default();
        time.add(1, &crate::screentime::App { name: "Google Chrome".into(), exe: String::new() }, 30 * 60_000);
        time.add(2, &crate::screentime::App { name: "Google Chrome".into(), exe: String::new() }, 5 * 60_000);
        let mut used = HashMap::from([("chrome".to_string(), 1)]);
        add(&mut used, &Opened::from([("chrome".into(), 2)]), &time);
        assert_eq!(of(&AppItem { name: "Google Chrome".into(), id: "Chrome".into() }, &used), 3 * 10 + 35);
    }

    /// Live check (run with --ignored). Counts only.
    #[test]
    #[ignore]
    fn windows_keeps_count_on_this_pc() {
        let t = std::time::Instant::now();
        let used = read();
        println!("{} entries, {} used, in {} us", used.len(), used.values().filter(|c| **c > 0).count(), t.elapsed().as_micros());
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let apps: Vec<AppItem> = crate::search::shell::app_list().into_iter().map(|(name, id)| AppItem { name, id }).collect();
        let shown = super::super::in_order(apps.clone(), &used, &[]);
        println!("{} apps, {} shown, {} of them used before", apps.len(), shown.len(), shown.iter().filter(|a| of(a, &used) > 0).count());
    }
}
