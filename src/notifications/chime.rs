//! The sound of a new notification: two soft notes made here, or the user's
//! own `data\notification.wav`. Whether it plays is kept in
//! `data\notification-sound.json`.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{PlaySoundW, SND_FILENAME, SND_FLAGS, SND_MEMORY, SND_NODEFAULT, SND_SYNC, SND_SYSTEM};
use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, SHQueryUserNotificationState};
use windows::core::{HSTRING, PCWSTR};

use crate::config::data_dir;
use crate::kept;
use crate::log;

const RATE: u32 = 44_100;
const LENGTH: f32 = 0.7;
/// Each note: when it starts (s) and how high it is (Hz).
const NOTES: [(f32, f32); 2] = [(0.0, 783.99), (0.11, 1046.5)];
const LOUDEST: f32 = 0.3;
/// Several at once make one sound.
const APART: Duration = Duration::from_millis(1500);

fn file() -> PathBuf {
    data_dir().join("notification-sound.json")
}

pub fn is_on() -> bool {
    kept::read(&file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(true)
}

pub fn set_on(on: bool) {
    if let Err(e) = kept::save(&file(), &on) {
        log::debug(&format!("keeping the notification sound's switch failed: {e}"));
    }
}

/// The notes at `t` seconds, before they are brought to `LOUDEST`.
fn wave(t: f32) -> f32 {
    NOTES
        .iter()
        .filter(|(from, _)| t >= *from)
        .map(|(from, hz)| {
            let t = t - from;
            let ring = (t / 0.004).min(1.0) * (-7.0 * t).exp();
            ring * ((TAU * hz * t).sin() + 0.2 * (-9.0 * t).exp() * (TAU * hz * 2.0 * t).sin())
        })
        .sum()
}

/// The sound as a wave file: 16 bits, one channel.
fn wav() -> Vec<u8> {
    let n = (RATE as f32 * LENGTH) as usize;
    let mut s: Vec<f32> = (0..n).map(|i| wave(i as f32 / RATE as f32)).collect();
    let peak = s.iter().fold(0.001f32, |m, v| m.max(v.abs()));
    // The very end fades out: cut off, it would click.
    let fade = n / 10;
    for (i, v) in s.iter_mut().enumerate() {
        *v *= LOUDEST / peak * ((n - 1 - i) as f32 / fade as f32).min(1.0);
    }
    let size = (n * 2) as u32;
    let mut out = Vec::with_capacity(44 + n * 2);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.extend(s.iter().flat_map(|v| ((v * 32767.0) as i16).to_le_bytes()));
    out
}

/// Plays it, on a thread of its own: opening the speakers can take a moment.
pub fn play() {
    let spawned = std::thread::Builder::new().name("chime".into()).spawn(|| unsafe {
        let how = SND_SYNC | SND_NODEFAULT | SND_SYSTEM;
        let own = data_dir().join("notification.wav");
        if own.is_file() && PlaySoundW(&HSTRING::from(own.as_path()), None, SND_FLAGS(how.0 | SND_FILENAME.0)).as_bool() {
            return;
        }
        let sound = wav();
        if !PlaySoundW(PCWSTR(sound.as_ptr().cast()), None, how | SND_MEMORY).as_bool() {
            log::debug("the notification sound didn't play");
        }
    });
    if let Err(e) = spawned {
        log::debug(&format!("notification sound thread failed: {e}"));
    }
}

/// Plays it for a notification that came: not over a full-screen film or
/// game, a presentation or Windows' quiet time.
pub fn announce() {
    thread_local! {
        static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    let welcome = unsafe { SHQueryUserNotificationState() }.map_or(true, |s| s == QUNS_ACCEPTS_NOTIFICATIONS || s == QUNS_APP);
    if !welcome || LAST.get().is_some_and(|t| t.elapsed() < APART) {
        return;
    }
    LAST.set(Some(Instant::now()));
    play();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_is_a_whole_wave_file_that_neither_clips_nor_clicks() {
        let w = wav();
        let at = |i: usize| u32::from_le_bytes(w[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!((&w[..4], &w[8..16], &w[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        assert_eq!((at(4) + 8, at(40) + 44), (w.len(), w.len()));
        let s: Vec<i16> = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let peak = s.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((9_000..=9_900).contains(&peak), "{peak}");
        assert!(s[0].abs() < 50 && s[s.len() - 1].abs() < 50);
        assert!(s.windows(2).all(|p| (i32::from(p[0]) - i32::from(p[1])).abs() < 4_000), "no jumps");
    }
}
