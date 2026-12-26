//! The open windows as a row of icons in the island: the chosen one stands
//! large in the middle with its title, the wheel or the arrow keys roll the
//! row round, and a click or Enter goes to the window.

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_RIGHT, VK_TAB, VK_UP};

use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::taskbar::tasks::TaskWindow;
use crate::taskbar::winwatch;
use crate::ui::app_icons;
use crate::ui::carousel::{APP_GLYPH, Carousel};
use crate::ui::field::Keyboard;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Debug, PartialEq)]
pub enum WindowAction {
    /// The key was pressed: take the keyboard, or go on to the next.
    Key,
    /// Go to this one.
    Open(usize),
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
    row: Carousel,
    keys: Keyboard,
}

/// Store apps are known by their id, others by their program.
fn icon_key(w: &TaskWindow) -> String {
    let exe = w.exe.to_lowercase();
    let store = exe.is_empty() || exe.contains("\\windowsapps\\") || exe.contains("\\systemapps\\") || exe.ends_with("\\applicationframehost.exe");
    w.aumid.clone().filter(|_| store).unwrap_or_else(|| w.exe.clone())
}

impl SwitcherPanel {
    fn index(&self) -> usize {
        self.row.index(self.items.len())
    }

    /// The windows from the front to the back.
    fn fill(&mut self, windows: Vec<TaskWindow>) {
        self.items = windows.into_iter().map(|w| Item { window: w.hwnd, icon: icon_key(&w), title: w.title, drawn: None }).collect();
        self.row.stand_at(0);
    }

    fn open(&mut self, i: usize, ctx: &Ctx) {
        let Some(window) = self.items.get(i).map(|w| w.window) else { return };
        if !winwatch::is_open(window) {
            // Closed since: it goes from the row.
            self.items.remove(i);
            self.row.stand_at(i.min(self.items.len().saturating_sub(1)));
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
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let (text, subtext) = (p.theme.text, p.theme.subtext);
        let Some(item) = self.items.get(self.index()) else {
            let st = TextStyle { size: 13.0, color: subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr("No open windows"), area, &st);
            return;
        };
        let title = if item.title.is_empty() { tr("Untitled window") } else { &item.title };
        let items = &self.items;
        let picture = |p: &mut Painter, i: usize, at: RectF| match items[i].drawn.clone().or_else(|| app_icons::get(&items[i].icon)) {
            Some(b) => p.scaled_image(&b, at),
            None => p.icon(APP_GLYPH, at, at.w * 0.7, text),
        };
        let open = |i| Action::Windows(WindowAction::Open(i));
        // Anywhere beside the icons goes to the one in the middle.
        let beside = open(self.row.index(items.len()));
        self.row.draw(p, area, items.len(), title, 0.0, hits, picture, open, beside);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Windows(a) = a else { return false };
        match a {
            WindowAction::Key if self.keys.has_keyboard() => return self.row.step(1, self.items.len()),
            WindowAction::Key => self.keys.focus(ctx.hwnd),
            WindowAction::Open(i) => self.open(*i, ctx),
        }
        true
    }

    fn on_event(&mut self, _e: &AppEvent, _ctx: &mut Ctx) -> bool {
        false
    }

    fn tick_ms(&self) -> Option<u32> {
        self.row.tick_ms()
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
            VK_RIGHT | VK_DOWN | VK_TAB => self.row.step(1, self.items.len()),
            VK_LEFT | VK_UP => self.row.step(-1, self.items.len()),
            _ => false,
        }
    }

    fn holds_open(&self) -> bool {
        self.keys.has_keyboard()
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.row.on_wheel(delta, self.items.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    use crate::config::Rgba;
    use crate::ui::carousel::STEP;

    fn with(titles: &[&str]) -> SwitcherPanel {
        let mut s = SwitcherPanel::default();
        s.fill(titles.iter().enumerate().map(|(i, t)| TaskWindow { hwnd: i as isize + 1, title: t.to_string(), aumid: None, exe: String::new() }).collect());
        s
    }

    /// Run with NP_SHOTS set to look at it.
    #[test]
    fn a_click_beside_the_icons_means_the_one_in_the_middle() {
        let mut s = with(&["Tin tức - Google Chrome", "Zalo", "Adobe Premiere Pro 2025", "Tài liệu", "Spotify", "Claude"]);
        s.row.stand_at(1);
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
        assert_eq!(under(60.0, 195.0), Some(Action::Windows(WindowAction::Open(1))));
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
