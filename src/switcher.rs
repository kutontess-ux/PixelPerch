//! The open windows as a row of icons in the island: the chosen one stands
//! large in the middle with its title, the wheel or the arrow keys roll the
//! row round, and a click or Enter goes to the window.

use std::time::Instant;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_RIGHT, VK_TAB, VK_UP};

use crate::config::Rgba;
use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::taskbar::tasks::TaskWindow;
use crate::taskbar::winwatch;
use crate::ui::app_icons;
use crate::ui::field::Keyboard;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::tabs::TabWheel;

/// Sizes (DIP): from one icon to the next, the chosen icon and the others,
/// the plate behind the chosen one, and the title's line.
const STEP: f32 = 96.0;
const LARGE: f32 = 58.0;
const SMALL: f32 = 40.0;
const PLATE: f32 = 76.0;
const PLATE_R: f32 = 18.0;
const TITLE_H: f32 = 22.0;
const TITLE_GAP: f32 = 10.0;
/// How quickly the row gets to where it was rolled (per second).
const SPEED: f32 = 16.0;
const FRAME_MS: u32 = 10;
const APP_GLYPH: char = '\u{ECAA}';

#[derive(Clone, Debug, PartialEq)]
pub enum WindowAction {
    /// The key was pressed: take the keyboard, or go on to the next.
    Key,
    /// Go to this one, or to the one in the middle.
    Open(usize),
    OpenChosen,
}

struct Item {
    window: isize,
    title: String,
    /// Whose icon it shows (see `app_icons::get`).
    icon: String,
    /// A made-up icon, for a picture.
    drawn: Option<ID2D1Bitmap1>,
}

#[derive(Default)]
pub struct SwitcherPanel {
    items: Vec<Item>,
    /// Counted on without end as the row goes round.
    chosen: i32,
    /// Where the row is on its way there.
    at: f32,
    since: Option<Instant>,
    wheel: TabWheel,
    keys: Keyboard,
}

/// How far item `i` of `n` stands from the middle, the shorter way round.
fn away(i: usize, at: f32, n: usize) -> f32 {
    let n = n.max(1) as f32;
    let d = (i as f32 - at).rem_euclid(n);
    if d > n / 2.0 { d - n } else { d }
}

/// Where the row is `dt` seconds later.
fn rolled(at: f32, to: f32, dt: f32) -> f32 {
    let next = to + (at - to) * (-SPEED * dt).exp();
    if (next - to).abs() < 0.004 { to } else { next }
}

/// Store apps are known by their id, others by their program.
fn icon_key(w: &TaskWindow) -> String {
    let exe = w.exe.to_lowercase();
    let store = exe.is_empty() || exe.contains("\\windowsapps\\") || exe.contains("\\systemapps\\") || exe.ends_with("\\applicationframehost.exe");
    w.aumid.clone().filter(|_| store).unwrap_or_else(|| w.exe.clone())
}

impl SwitcherPanel {
    fn index(&self) -> usize {
        self.chosen.rem_euclid(self.items.len().max(1) as i32) as usize
    }

    fn step(&mut self, by: i32) -> bool {
        if by == 0 || self.items.len() < 2 {
            return false;
        }
        self.chosen += by;
        if crate::ui::hover::animations_on() {
            self.since.get_or_insert_with(Instant::now);
        } else {
            self.at = self.chosen as f32;
        }
        true
    }

    /// The windows from the front to the back.
    fn fill(&mut self, windows: Vec<TaskWindow>) {
        self.items = windows.into_iter().map(|w| Item { window: w.hwnd, icon: icon_key(&w), title: w.title, drawn: None }).collect();
        (self.chosen, self.at, self.since) = (0, 0.0, None);
    }

    fn open(&mut self, i: usize, ctx: &Ctx) {
        let Some(window) = self.items.get(i).map(|w| w.window) else { return };
        if !winwatch::is_open(window) {
            // Closed since: it goes from the row.
            self.items.remove(i);
            (self.chosen, self.since) = (i.min(self.items.len().saturating_sub(1)) as i32, None);
            self.at = self.chosen as f32;
            return;
        }
        // The keyboard goes to that window, not back to the one before.
        self.keys.let_go();
        winwatch::activate_from(ctx.hwnd, window);
        ctx.tx.send(AppEvent::CloseIsland);
    }
}

impl Panel for SwitcherPanel {
    fn id(&self) -> PanelId {
        PanelId::Windows
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        app_icons::start(ctx.tx.clone());
        self.fill(winwatch::enum_tasks());
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.keys.release();
        self.items.clear();
        self.since = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        if self.items.is_empty() {
            let st = TextStyle { size: 13.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr("No open windows"), area, &st);
            return;
        }
        if let Some(t) = self.since {
            // A late frame doesn't jump.
            let dt = t.elapsed().as_secs_f32().min(0.05);
            self.at = rolled(self.at, self.chosen as f32, dt);
            self.since = (self.at != self.chosen as f32).then(Instant::now);
        }
        let n = self.items.len();
        let middle = area.x + area.w / 2.0;
        let line = area.y + (area.h - PLATE - TITLE_GAP - TITLE_H) / 2.0 + PLATE / 2.0;
        // Anywhere beside the icons goes to the one in the middle.
        hits.push(HitRegion { rect: area, action: Action::Windows(WindowAction::OpenChosen), drag: false });
        let square = |x: f32, side: f32| RectF { x: x - side / 2.0, y: line - side / 2.0, w: side, h: side };
        p.round_rect(square(middle, PLATE), PLATE_R, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x26));
        p.push_clip(area);
        for (i, item) in self.items.iter().enumerate() {
            let d = away(i, self.at, n);
            let x = middle + d * STEP;
            if (x - middle).abs() > area.w / 2.0 + SMALL {
                continue;
            }
            let near = (1.0 - d.abs()).max(0.0);
            let at = square(x, SMALL + (LARGE - SMALL) * near);
            match item.drawn.clone().or_else(|| app_icons::get(&item.icon)) {
                Some(b) => p.scaled_image(&b, at),
                None => p.icon(APP_GLYPH, at, at.w * 0.7, theme.text),
            }
            let (left, right) = ((x - PLATE / 2.0).max(area.x), (x + PLATE / 2.0).min(area.x + area.w));
            if right > left {
                hits.push(HitRegion { rect: RectF { x: left, y: line - PLATE / 2.0, w: right - left, h: PLATE }, action: Action::Windows(WindowAction::Open(i)), drag: false });
            }
        }
        p.pop_clip();
        let item = &self.items[self.index()];
        let title = if item.title.is_empty() { tr("Untitled window") } else { &item.title };
        let st = TextStyle { size: 13.0, weight: 600, color: theme.text, align: Align::Center, ellipsis: true, ..TextStyle::default() };
        p.text(title, RectF { x: area.x + 24.0, y: line + PLATE / 2.0 + TITLE_GAP, w: area.w - 48.0, h: TITLE_H }, &st);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Windows(a) = a else { return false };
        match a {
            WindowAction::Key if self.keys.has_keyboard() => return self.step(1),
            WindowAction::Key => self.keys.focus(ctx.hwnd),
            WindowAction::Open(i) => self.open(*i, ctx),
            WindowAction::OpenChosen => self.open(self.index(), ctx),
        }
        true
    }

    fn on_event(&mut self, _e: &AppEvent, _ctx: &mut Ctx) -> bool {
        false
    }

    fn tick_ms(&self) -> Option<u32> {
        self.since.map(|_| FRAME_MS)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        match c {
            '\r' => self.open(self.index(), ctx),
            '\u{1b}' => ctx.tx.send(AppEvent::CloseIsland),
            _ => return false,
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        match key {
            VK_RIGHT | VK_DOWN | VK_TAB => self.step(1),
            VK_LEFT | VK_UP => self.step(-1),
            _ => false,
        }
    }

    fn holds_open(&self) -> bool {
        self.keys.has_keyboard()
    }

    /// A notch is one window: towards the user is the next one back.
    fn on_wheel(&mut self, delta: i32) -> bool {
        let by = self.wheel.turn(-delta);
        self.step(by)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(titles: &[&str]) -> SwitcherPanel {
        let mut s = SwitcherPanel::default();
        s.fill(titles.iter().enumerate().map(|(i, t)| TaskWindow { hwnd: i as isize + 1, title: t.to_string(), aumid: None, exe: String::new() }).collect());
        s
    }

    #[test]
    fn a_notch_is_one_window_and_the_row_goes_round() {
        let mut s = with(&["a", "b", "c"]);
        assert_eq!(s.index(), 0);
        assert!(s.on_wheel(-120));
        assert_eq!(s.index(), 1);
        assert!(!s.on_wheel(-60), "half a notch waits for the other half");
        assert!(s.on_wheel(-60) && s.on_wheel(-120));
        assert_eq!(s.index(), 0, "round again");
        s.on_wheel(120);
        assert_eq!(s.index(), 2, "and backwards");
        assert!(!with(&["a"]).on_wheel(-120) && !with(&[]).on_wheel(-120));
    }

    #[test]
    fn each_window_stands_once_in_the_row_the_shorter_way_round() {
        assert_eq!([0, 1, 2, 3, 4].map(|i| away(i, 0.0, 5)), [0.0, 1.0, 2.0, -2.0, -1.0]);
        assert_eq!([0, 1].map(|i| away(i, 1.0, 2)), [1.0, 0.0]);
        assert_eq!(away(0, 0.0, 1), 0.0);
        // Counted on past the end.
        assert_eq!(away(2, 7.0, 5), 0.0);
    }

    #[test]
    fn the_row_comes_to_rest() {
        let (mut at, mut frames) = (0.0, 0);
        while at != 1.0 {
            at = rolled(at, 1.0, 0.01);
            frames += 1;
            assert!(frames < 60 && at <= 1.0);
        }
    }

    /// Run with NP_SHOTS set to look at it.
    #[test]
    fn a_click_beside_the_icons_means_the_one_in_the_middle() {
        let mut s = with(&["Tin tức - Google Chrome", "Zalo", "Adobe Premiere Pro 2025", "Tài liệu", "Spotify", "Claude"]);
        s.on_wheel(-120);
        s.at = s.chosen as f32;
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("switcher", 540, 220, |p| {
            let looks = [('\u{E774}', Rgba(66, 133, 244, 255)), ('\u{E8BD}', Rgba(0, 104, 255, 255)), ('\u{E714}', Rgba(120, 60, 200, 255)), ('\u{E838}', Rgba(230, 170, 40, 255)), ('\u{E8D6}', Rgba(30, 200, 90, 255)), ('\u{E99A}', Rgba(215, 120, 80, 255))];
            for (item, (glyph, c)) in s.items.iter_mut().zip(looks) {
                item.drawn = Some(crate::ui::painter::shot::app_icon(p, 128, glyph, c));
            }
            let full = RectF { x: 0.0, y: 0.0, w: 540.0, h: 220.0 };
            let order = [PanelId::Windows, PanelId::Music, PanelId::Search, PanelId::Tools, PanelId::Notifications];
            let area = crate::ui::tabs::draw_tabs(p, full, &order, PanelId::Windows, None, &mut hits);
            s.draw(p, area, &mut hits);
        });
        let under = |x: f32, y: f32| crate::ui::hit::hit_test(&hits, x, y).map(|h| h.action.clone());
        assert_eq!(under(270.0, 110.0), Some(Action::Windows(WindowAction::Open(1))));
        assert_eq!(under(270.0 + STEP, 110.0), Some(Action::Windows(WindowAction::Open(2))));
        assert_eq!(under(270.0 - STEP, 110.0), Some(Action::Windows(WindowAction::Open(0))));
        assert_eq!(under(60.0, 195.0), Some(Action::Windows(WindowAction::OpenChosen)));
        assert!(hits.iter().all(|h| h.rect.x >= 0.0 && h.rect.x + h.rect.w <= 540.0));
    }

    /// Live check (run with --ignored): how long the island waits for the list.
    #[test]
    #[ignore]
    fn windows_are_listed_quickly_on_this_pc() {
        for _ in 0..3 {
            let t = Instant::now();
            println!("{} windows in {} ms", winwatch::enum_tasks().len(), t.elapsed().as_millis());
        }
    }
}
