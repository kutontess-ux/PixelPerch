//! The names of the files on this PC's own drives, read by PixelPerch itself:
//! Windows' index leaves out every folder it wasn't told about. Kept in
//! memory only, and read again when Search opens and they have grown old.

use std::cmp::Reverse;
use std::os::windows::fs::MetadataExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
use windows::core::HSTRING;

use super::fold::{fold, fold_into};
use super::score;
use crate::log;

/// Names are read again after this long.
const OLD: Duration = Duration::from_secs(10 * 60);
/// Most names kept of one drive.
const MOST_NAMES: usize = 800_000;
/// `DRIVE_FIXED` (winbase.h).
const FIXED: u32 = 3;
const HIDDEN: u32 = 2;

/// Folders nobody looks into by hand.
const SKIP: [&str; 20] = [
    "node_modules", "appdata", "__pycache__", "site-packages", "$recycle.bin", "winsxs", "programdata", "target", "windows", "program files",
    "program files (x86)", "windowsapps", "system volume information", "recovery", "venv", "steamapps", "$windows.~bt", "$windows.~ws", "windows.old",
    "perflogs",
];

fn skipped(dir: &str) -> bool {
    dir.starts_with(['.', '$']) || SKIP.iter().any(|s| dir.eq_ignore_ascii_case(s))
}

struct Entry {
    dir: u32,
    /// Where its name is in `text`.
    at: u32,
    len: u16,
    /// Seconds since 1970, or 0.
    changed: u32,
}

/// The files and folders under one place.
#[derive(Default)]
pub struct Names {
    dirs: Vec<String>,
    text: String,
    entries: Vec<Entry>,
}

impl Names {
    fn add(&mut self, dir: u32, name: &str, changed: u32) {
        let (Ok(at), Ok(len)) = (u32::try_from(self.text.len()), u16::try_from(name.len())) else { return };
        self.text.push_str(name);
        self.entries.push(Entry { dir, at, len, changed });
    }

    /// Everything under `root` ("D:\"), folders nearer to it first.
    pub fn read(root: &str) -> Names {
        let mut out = Names { dirs: vec![root.trim_end_matches('\\').to_string()], ..Names::default() };
        let mut next = 0;
        while next < out.dirs.len() && out.entries.len() < MOST_NAMES {
            let here = format!("{}\\", out.dirs[next]);
            // Folders that may not be read are left out.
            for e in std::fs::read_dir(&here).into_iter().flatten().flatten() {
                let (Ok(kind), Ok(name)) = (e.file_type(), e.file_name().into_string()) else { continue };
                if name.starts_with(['.', '~']) {
                    continue;
                }
                // Windows gives these with the name: no file is opened.
                let Ok(meta) = e.metadata() else { continue };
                if meta.file_attributes() & HIDDEN != 0 {
                    continue;
                }
                // A link could lead round in a circle.
                if kind.is_dir() {
                    if skipped(&name) {
                        continue;
                    }
                    out.dirs.push(format!("{here}{name}"));
                }
                let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as u32);
                out.add(next as u32, &name, changed);
            }
            next += 1;
        }
        out.text.shrink_to_fit();
        out.entries.shrink_to_fit();
        out
    }

    /// Adds what answers `query` to `out`, as (score, newest first, path).
    fn find(&self, query: &str, out: &mut Vec<(u32, Reverse<u32>, String)>) {
        let folded = fold(query);
        let words: Vec<&str> = folded.split_whitespace().collect();
        // "tailieu" for "Tài liệu".
        let joined = words.len() == 1 && folded.trim().chars().count() > 3;
        let (mut plain, mut close) = (String::new(), String::new());
        for e in &self.entries {
            let name = &self.text[e.at as usize..e.at as usize + e.len as usize];
            plain.clear();
            fold_into(name, &mut plain);
            if !words.iter().all(|w| plain.contains(w)) {
                if !joined {
                    continue;
                }
                close.clear();
                close.extend(plain.chars().filter(|c| c.is_alphanumeric()));
                if !close.contains(words[0]) {
                    continue;
                }
            }
            if let Some(s) = score(name, query) {
                out.push((s, Reverse(e.changed), format!("{}\\{name}", self.dirs[e.dir as usize])));
            }
        }
    }
}

/// The best `most` paths for `query` among all drives.
fn best(drives: &[Arc<Names>], query: &str, most: usize) -> Vec<String> {
    let mut all = Vec::new();
    if fold(query).chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return Vec::new();
    }
    for d in drives {
        d.find(query, &mut all);
    }
    all.sort_unstable();
    all.truncate(most);
    all.into_iter().map(|(_, _, path)| path).collect()
}

#[derive(Default)]
struct State {
    drives: Vec<(char, Arc<Names>)>,
    reading: bool,
    read_at: Option<Instant>,
}

/// The names of every drive, shared with the thread that reads them.
#[derive(Clone, Default)]
pub struct Drives(Arc<Mutex<State>>);

impl Drives {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the names if there are none yet or they are old.
    pub fn refresh(&self) {
        {
            let mut s = self.state();
            if s.reading || s.read_at.is_some_and(|t| t.elapsed() < OLD) {
                return;
            }
            s.reading = true;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("file-names".into()).spawn(move || {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
            }
            for letter in 'A'..='Z' {
                let root = format!("{letter}:\\");
                if unsafe { GetDriveTypeW(&HSTRING::from(root.as_str())) } != FIXED {
                    me.state().drives.retain(|(l, _)| *l != letter);
                    continue;
                }
                let names = Arc::new(Names::read(&root));
                let mut s = me.state();
                s.drives.retain(|(l, _)| *l != letter);
                s.drives.push((letter, names));
            }
            let mut s = me.state();
            s.reading = false;
            s.read_at = Some(Instant::now());
        });
        if let Err(e) = spawned {
            log::debug(&format!("reading file names failed: {e}"));
            self.state().reading = false;
        }
    }

    pub fn find(&self, query: &str, most: usize) -> Vec<String> {
        let drives: Vec<Arc<Names>> = self.state().drives.iter().map(|(_, n)| n.clone()).collect();
        best(&drives, query, most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Arc<Names> {
        let mut n = Names { dirs: vec!["D:".into(), "D:\\Công việc".into()], ..Names::default() };
        n.add(0, "Công việc", 5);
        n.add(1, "Tài liệu dự án.docx", 10);
        n.add(1, "tai lieu cu.txt", 90);
        n.add(1, "Hợp đồng mua bán.pdf", 20);
        n.add(1, "IMG_2041.jpg", 30);
        Arc::new(n)
    }

    #[test]
    fn files_are_found_without_the_accents_and_with_them() {
        let find = |q: &str| best(&[some()], q, 9);
        assert_eq!(find("hop dong"), ["D:\\Công việc\\Hợp đồng mua bán.pdf"]);
        assert_eq!(find("dự án"), ["D:\\Công việc\\Tài liệu dự án.docx"]);
        assert_eq!(find("tai lieu").len(), 2);
        assert_eq!(find("Tài liệu")[0], "D:\\Công việc\\Tài liệu dự án.docx", "written the same way first");
        assert_eq!(find("tailieu").len(), 2);
        assert_eq!(find("2041"), ["D:\\Công việc\\IMG_2041.jpg"]);
        assert_eq!(find("cong viec"), ["D:\\Công việc"]);
        assert!(find("a").is_empty() && find("  ").is_empty() && find("xyzw").is_empty());
    }

    #[test]
    fn a_folder_is_read_without_what_programs_keep() {
        let root = std::env::temp_dir().join(format!("np-names-{}", std::process::id()));
        for d in ["Ảnh", "node_modules", ".git"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("Đám cưới.png"), "x").unwrap();
        }
        let n = Arc::new(Names::read(&root.display().to_string()));
        assert_eq!(best(&[n], "dam cuoi", 9), [root.join("Ảnh").join("Đám cưới.png").display().to_string()]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Live check (run with --ignored): every drive, times and counts only.
    #[test]
    #[ignore]
    fn drives_are_read_on_this_pc() {
        let d = Drives::default();
        let t = Instant::now();
        d.refresh();
        while d.state().reading {
            std::thread::sleep(Duration::from_millis(50));
        }
        for (l, n) in &d.state().drives {
            println!("{l}: {} names, {} folders, {} KB of text", n.entries.len(), n.dirs.len(), n.text.len() / 1024);
        }
        println!("read in {} ms", t.elapsed().as_millis());
        for q in ["an", "video", "tai lieu", "hop dong"] {
            let t = Instant::now();
            println!("{q}: {} in {} ms", d.find(q, 40).len(), t.elapsed().as_millis());
        }
    }
}
