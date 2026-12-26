//! The PC's apps as a row of icons in the island, like the open windows
//! (switcher.rs): the most used come first, then the others by name; what is
//! typed narrows the row down, and a click or Enter opens the app.

mod usage;

use std::cmp::Reverse;
use std::collections::HashMap;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_TAB, VK_UP};

use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::search::fold::fold;
use crate::search::shell::Shell;
use crate::search::{AppItem, News, Target, score, score_with_slip};
use crate::ui::app_icons;
use crate::ui::carousel::{APP_GLYPH, Carousel};
use crate::ui::field::Keyboard;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The line with what is typed.
const TYPED_H: f32 = 22.0;
const MOST_TYPED: usize = 40;
/// Page Up and Page Down.
const PAGE: i32 = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum LaunchAction {
    /// The key was pressed: take the keyboard, or go on to the next.
    Key,
    /// Take the keyboard to type.
    Type,
    Open(usize),
}

#[derive(Default)]
pub struct LauncherPanel {
    shell: Option<Shell>,
    open: bool,
    /// Every app, in the row's order.
    all: Vec<AppItem>,
    /// The ones that fit what is typed.
    shown: Vec<AppItem>,
    typed: String,
    row: Carousel,
    keys: Keyboard,
    /// Made-up icons, for a picture.
    drawn: Vec<ID2D1Bitmap1>,
}

/// Start's folder also has manuals, web links and uninstallers.
fn is_app(a: &AppItem) -> bool {
    let (id, name) = (a.id.to_lowercase(), fold(&a.name));
    let papers = [".txt", ".chm", ".htm", ".html", ".pdf", ".url", ".rtf", ".md"];
    !(id.starts_with("http:") || id.starts_with("https:") || papers.iter().any(|p| id.ends_with(p)) || name.contains("uninstall") || name.starts_with("go cai dat"))
}

/// The most used first, then by name.
fn in_order(mut apps: Vec<AppItem>, used: &HashMap<String, u32>) -> Vec<AppItem> {
    apps.retain(is_app);
    apps.sort_by_cached_key(|a| (Reverse(usage::of(a, used)), fold(&a.name)));
    apps
}

/// The apps that fit `typed`, the best first and otherwise as they were.
fn fitting(all: &[AppItem], typed: &str) -> Vec<AppItem> {
    if typed.trim().is_empty() {
        return all.to_vec();
    }
    let by = |how: fn(&str, &str) -> Option<u32>| {
        let mut found: Vec<_> = all.iter().filter_map(|a| Some((how(&a.name, typed)?, a))).collect();
        found.sort_by_key(|(s, _)| *s);
        found.into_iter().map(|(_, a)| a.clone()).collect::<Vec<_>>()
    };
    let found = by(score);
    if found.is_empty() { by(score_with_slip) } else { found }
}

impl LauncherPanel {
    fn refill(&mut self) {
        self.shown = fitting(&self.all, &self.typed);
        self.row.stand_at(0);
    }

    fn open_app(&mut self, i: usize, ctx: &Ctx) {
        let Some(app) = self.shown.get(i) else { return };
        // The keyboard goes to the app, not back to the window before.
        self.keys.let_go();
        crate::search::panel::open(&Target::App(app.id.clone()), &app.name, false, &ctx.cfg.search.new_window);
        usage::opened(&app.id);
        ctx.tx.send(AppEvent::CloseIsland);
    }
}

impl Panel for LauncherPanel {
    fn id(&self) -> PanelId {
        PanelId::Apps
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        app_icons::start(ctx.tx.clone());
        self.open = true;
        self.typed.clear();
        self.all = in_order(std::mem::take(&mut self.all), &usage::read());
        self.refill();
        // What was installed or removed since comes in a moment.
        self.shell.get_or_insert_with(|| Shell::start(ctx.tx.clone())).apps();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.keys.release();
        self.open = false;
        self.typed.clear();
        self.shown.clear();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let (text, subtext) = (p.theme.text, p.theme.subtext);
        let plain = TextStyle { size: 12.0, color: subtext, align: Align::Center, ellipsis: true, ..TextStyle::default() };
        let line = if let Some(app) = self.shown.get(self.row.index(self.shown.len())) {
            let (shown, drawn) = (&self.shown, &self.drawn);
            let picture = |p: &mut Painter, i: usize, at: RectF| match drawn.get(i).cloned().or_else(|| app_icons::get(&shown[i].id)) {
                Some(b) => p.scaled_image(&b, at),
                None => p.icon(APP_GLYPH, at, at.w * 0.7, text),
            };
            self.row.draw(p, area, shown.len(), &app.name, TYPED_H, hits, picture, |i| Action::Apps(LaunchAction::Open(i)))
        } else {
            if !self.all.is_empty() {
                p.text(tr("No app by that name"), RectF { h: area.h - TYPED_H, ..area }, &TextStyle { size: 13.0, ..plain.clone() });
            }
            RectF { x: area.x + 24.0, y: area.y + area.h - TYPED_H, w: area.w - 48.0, h: TYPED_H }
        };
        if self.typed.is_empty() {
            p.text(tr("Type to find an app"), line, &plain);
        } else {
            p.text(&format!("{}|", self.typed), line, &TextStyle { color: text, ..plain });
        }
        hits.push(HitRegion { rect: line, action: Action::Apps(LaunchAction::Type), drag: false });
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Apps(a) = a else { return false };
        match a {
            LaunchAction::Key if self.keys.has_keyboard() => return self.row.step(1, self.shown.len()),
            LaunchAction::Key | LaunchAction::Type => self.keys.focus(ctx.hwnd),
            LaunchAction::Open(i) => self.open_app(*i, ctx),
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        // Search asks for the same list.
        let AppEvent::Search(News::Apps(list)) = e else { return false };
        let untouched = self.typed.is_empty() && self.row.index(self.shown.len()) == 0;
        self.all = in_order(list.clone(), &usage::read());
        if self.open && (self.shown.is_empty() || untouched) {
            self.refill();
        }
        self.open
    }

    fn tick_ms(&self) -> Option<u32> {
        self.row.tick_ms()
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        match c {
            '\r' => {
                self.open_app(self.row.index(self.shown.len()), ctx);
                return true;
            }
            '\u{1b}' if self.typed.is_empty() => {
                ctx.tx.send(AppEvent::CloseIsland);
                return true;
            }
            '\u{1b}' => self.typed.clear(),
            '\u{8}' if self.typed.pop().is_some() => {}
            ' ' if self.typed.is_empty() => return false,
            c if !c.is_control() && self.typed.chars().count() < MOST_TYPED => self.typed.push(c),
            _ => return false,
        }
        self.refill();
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        let by = match key {
            VK_RIGHT | VK_DOWN | VK_TAB => 1,
            VK_LEFT | VK_UP => -1,
            VK_NEXT => PAGE,
            VK_PRIOR => -PAGE,
            _ => return false,
        };
        self.row.step(by, self.shown.len())
    }

    fn holds_open(&self) -> bool {
        self.keys.has_keyboard()
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.row.on_wheel(delta, self.shown.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Rgba;

    fn app(name: &str, id: &str) -> AppItem {
        AppItem { name: name.into(), id: id.into() }
    }

    fn names(list: &[AppItem]) -> Vec<&str> {
        list.iter().map(|a| a.name.as_str()).collect()
    }

    #[test]
    fn the_most_used_come_first_and_what_is_no_app_is_left_out() {
        let apps = vec![
            app("Zalo", "com.vng.zalo"),
            app("Ảnh", "Photos!App"),
            app("Uninstall Zalo", r"C:\Zalo\unins.exe"),
            app("VLC website", "http://www.videolan.org/"),
            app("Release notes", r"C:\VLC\NEWS.txt"),
            app("Bộ đếm", "Clock!App"),
            app("Google Chrome", "Chrome"),
        ];
        let used = HashMap::from([("chrome".to_string(), 90), ("com.vng.zalo".to_string(), 7)]);
        assert_eq!(names(&in_order(apps, &used)), ["Google Chrome", "Zalo", "Ảnh", "Bộ đếm"]);
    }

    #[test]
    fn typing_narrows_the_row_down_without_accents_and_despite_a_slip() {
        let all = [app("Google Chrome", "a"), app("Máy tính", "b"), app("Adobe Photoshop 2025", "c"), app("Chrome Remote", "d")];
        assert_eq!(names(&fitting(&all, "may tinh")), ["Máy tính"]);
        assert_eq!(names(&fitting(&all, "chrome")), ["Chrome Remote", "Google Chrome"], "a name's start counts more");
        assert_eq!(names(&fitting(&all, "photshop")), ["Adobe Photoshop 2025"]);
        assert_eq!(fitting(&all, " ").len(), 4);
        assert!(fitting(&all, "qqq").is_empty());
    }

    /// Run with NP_SHOTS set to look at it.
    #[test]
    fn a_click_opens_an_app_and_the_line_below_takes_the_keyboard() {
        let mut s = LauncherPanel { all: ["Google Chrome", "Zalo", "Premiere Pro", "File Explorer", "Spotify", "Claude"].iter().map(|n| app(n, n)).collect(), ..Default::default() };
        s.refill();
        s.row.stand_at(1);
        for (name, typed) in [("launcher", ""), ("launcher-typed", "zal")] {
            s.typed = typed.into();
            let mut hits = Vec::new();
            crate::ui::painter::shot::take(name, 520, 290, |p| {
                let looks = [('\u{E774}', Rgba(66, 133, 244, 255)), ('\u{E8BD}', Rgba(0, 104, 255, 255)), ('\u{E714}', Rgba(120, 60, 200, 255)), ('\u{E838}', Rgba(230, 170, 40, 255)), ('\u{E8D6}', Rgba(30, 200, 90, 255)), ('\u{E99A}', Rgba(215, 120, 80, 255))];
                s.drawn = looks.map(|(glyph, c)| crate::ui::painter::shot::app_icon(p, 128, glyph, c)).to_vec();
                let full = RectF { x: 0.0, y: 0.0, w: 520.0, h: 290.0 };
                let order = [PanelId::Windows, PanelId::Apps, PanelId::Music, PanelId::Search, PanelId::Notifications];
                let area = crate::ui::tabs::draw_tabs(p, full, &order, PanelId::Apps, None, &mut hits);
                s.draw(p, area, &mut hits);
            });
            let under = |x: f32, y: f32| crate::ui::hit::hit_test(&hits, x, y).map(|h| h.action.clone());
            assert_eq!(under(260.0, 130.0), Some(Action::Apps(LaunchAction::Open(1))));
            assert_eq!(under(260.0 + crate::ui::carousel::STEP, 130.0), Some(Action::Apps(LaunchAction::Open(2))));
            let line = hits.iter().find(|h| h.action == Action::Apps(LaunchAction::Type)).unwrap().rect;
            assert_eq!(under(line.x + 5.0, line.y + 5.0), Some(Action::Apps(LaunchAction::Type)));
            assert!(line.y + line.h <= 290.0);
        }
    }
}
