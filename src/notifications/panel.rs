//! The Notifications tab: what Windows' notification centre holds, grouped
//! by app. Click opens the app, × dismisses (in Windows too), and the arrow
//! on a card whose words don't fit unfolds it to read them all.

use std::collections::{HashMap, HashSet};

use super::windows_settings::{self, Allowed};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::DirectWrite::{DWRITE_TEXT_METRICS, IDWriteTextLayout};
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::chime;
use super::listener::{Listener, has_package_identity};
use super::store::{NotifItem, NotifStore, is_muted, muted_with};
use super::swipe::{Lift, Swipe};
use crate::clipboard::panel::relative_time;
use crate::config::Rgba;
use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId, StripIndicator};
use crate::popups::PopupKind;
use crate::setup::identity::{self, Outcome};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD_H: f32 = 24.0;
const GROUP_H: f32 = 22.0;
const ITEM_H: f32 = 54.0;
const GAP: f32 = 6.0;
const WHEEL_STEP: f32 = 48.0;
const CLEAR_CONFIRM_MS: u64 = 3000;
const DANGER: Rgba = Rgba(0xFF, 0x45, 0x3A, 0xFF);
const GLYPH_BELL: char = '\u{EA8F}';
const GLYPH_CLOSE: char = '\u{E711}';
const GLYPH_DOT: char = '\u{E91F}';
const GLYPH_MUTE: char = '\u{E7ED}';
const GLYPH_SOUND: char = '\u{E767}';
const GLYPH_SILENT: char = '\u{E74F}';
const GLYPH_UNFOLD: char = '\u{E70D}';
const GLYPH_FOLD: char = '\u{E70E}';

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotifAction {
    Open(u32),
    Dismiss(u32),
    DismissAll,
    /// Show all of this item's words, or one line of them again.
    Unfold(u32),
    /// Never pop up this item's app again.
    Mute(u32),
    /// New ones make a sound, or don't.
    Sound,
    /// Get the identity Windows asks for.
    SetUp,
}

/// Where the panel stands with Windows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Access {
    /// The exe has no package identity yet.
    NoIdentity,
    /// It is getting one.
    SettingUp,
    Waiting,
    Denied,
    Allowed,
}

/// Items that should pop up: new since the last list, not muted, and only
/// after the first list (what was already there at start isn't news).
/// `banner`: whether Windows lets the item's app show banners.
pub fn new_popups<'a>(known: &HashSet<u32>, items: &'a [NotifItem], muted: &[String], primed: bool, banner: &dyn Fn(&NotifItem) -> bool) -> Vec<&'a NotifItem> {
    if !primed {
        return Vec::new();
    }
    items.iter().filter(|i| !known.contains(&i.id) && !is_muted(&i.app, muted) && banner(i)).collect()
}

/// The badge on the closed island counts at most this many (#73).
const BADGE_MOST: usize = 9;

/// Unread notifications after `fresh` new ones: they add up while the tab
/// is closed, and are all seen while it is open.
fn unread_after(unread: usize, fresh: usize, open: bool) -> usize {
    if open { 0 } else { unread + fresh }
}

/// The small count on the closed island; none while all are read.
fn unread_badge(n: usize) -> Option<String> {
    match n {
        0 => None,
        n if n > BADGE_MOST => Some(format!("{BADGE_MOST}+")),
        n => Some(n.to_string()),
    }
}

/// A card in view as last drawn: all of it, and the part the list shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Card {
    id: u32,
    whole: RectF,
    seen: RectF,
    /// It has the arrow that unfolds it.
    more: bool,
}

/// The card a press at (`x`, `y`) may swipe: in its shown part, and not on
/// its buttons (placed by the whole card, scrolled partly out of view or not).
fn card_at(cards: &[Card], x: f32, y: f32) -> Option<Card> {
    cards.iter().copied().find(|c| c.seen.contains(x, y) && !card_buttons(c.whole).iter().any(|b| b.contains(x, y)) && !(c.more && unfold_button(c.whole).contains(x, y)))
}

/// A card's mute and close buttons, at its top right.
fn card_buttons(r: RectF) -> [RectF; 2] {
    let at = |from_right: f32| RectF { x: r.x + r.w - from_right, y: r.y + 4.0, w: 26.0, h: 26.0 };
    [at(58.0), at(30.0)]
}

/// The arrow that unfolds a card, under its close button.
fn unfold_button(r: RectF) -> RectF {
    RectF { x: r.x + r.w - 30.0, y: r.y + 28.0, w: 26.0, h: 24.0 }
}

/// Total height of the grouped list, from the heights of each group's cards.
fn list_height(groups: &[Vec<f32>]) -> f32 {
    groups.iter().map(|v| GROUP_H + v.iter().map(|h| h + GAP).sum::<f32>()).sum()
}

/// Where a card's words start, from its left edge, and what they leave free
/// at its right: for the age and buttons, and below them for the arrow.
const WORDS_X: f32 = 12.0 + APP_ICON + 10.0;
const HEAD_RIGHT: f32 = 94.0;
const BODY_RIGHT: f32 = 40.0;

fn title_style(p: &Painter) -> TextStyle {
    TextStyle { size: 12.5, weight: 700, color: p.theme.text, ..TextStyle::default() }
}

fn body_style(p: &Painter) -> TextStyle {
    TextStyle { size: 12.0, color: p.theme.subtext, ..TextStyle::default() }
}

/// Whether a card `w` wide can't show all of `it` in its two lines.
fn has_more(p: &Painter, it: &NotifItem, w: f32) -> bool {
    let room = w - WORDS_X - HEAD_RIGHT;
    it.body.lines().count() > 1 || p.text_width(&it.title, &title_style(p)) > room || p.text_width(&it.body, &body_style(p)) > room
}

/// All the words of an unfolded card.
struct Unfolded {
    title: IDWriteTextLayout,
    body: IDWriteTextLayout,
    body_y: f32,
    h: f32,
}

fn unfolded(p: &Painter, it: &NotifItem, w: f32) -> Option<Unfolded> {
    let title = p.lines(&it.title, w - WORDS_X - HEAD_RIGHT, &title_style(p))?;
    let body = p.lines(&it.body, w - WORDS_X - BODY_RIGHT, &body_style(p))?;
    let height = |l: &IDWriteTextLayout| {
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { l.GetMetrics(&mut m) }.ok().map(|_| m.height)
    };
    // Below the buttons, the body has room up to the arrow.
    let body_y = (8.0 + height(&title)? + 3.0).max(30.0);
    let h = (body_y + height(&body)? + 10.0).max(ITEM_H);
    Some(Unfolded { title, body, body_y, h })
}

/// The sending app's picture in a notification's row (DIP).
const APP_ICON: f32 = 28.0;
/// Shown until the app's picture is ready, or when it has none.
const GLYPH_NOTE: char = '\u{EA8F}';

pub struct NotifPanel {
    store: NotifStore,
    access: Access,
    listener: Option<Listener>,
    primed: bool,
    /// New notifications since the tab was last open.
    unread: usize,
    is_open: bool,
    scroll: f32,
    clear_armed: Option<u64>,
    popups: Vec<PopupKind>,
    /// A card being pressed or swiped (#73).
    swipe: Option<Swipe>,
    /// The cards in view as last drawn, to find the one pressed.
    cards: Vec<Card>,
    /// The cards showing all their words.
    unfolded: HashSet<u32>,
    /// The newest that came while the tab was closed: unfolded when it opens.
    newest: Option<u32>,
    /// See `chime`.
    sound: bool,
}

impl NotifPanel {
    pub fn new(ctx_tx: &crate::events::EventSender) -> Self {
        let identity = has_package_identity();
        if identity {
            crate::ui::app_icons::start(ctx_tx.clone());
        }
        NotifPanel {
            store: NotifStore::default(),
            access: if identity { Access::Waiting } else { Access::NoIdentity },
            listener: identity.then(|| Listener::start(ctx_tx.clone())),
            primed: false,
            unread: 0,
            is_open: false,
            scroll: 0.0,
            clear_armed: None,
            popups: Vec::new(),
            swipe: None,
            cards: Vec::new(),
            unfolded: HashSet::new(),
            newest: None,
            sound: chime::is_on(),
        }
    }

    fn take_list(&mut self, items: &[NotifItem], ctx: &Ctx) {
        // What was turned off in Windows stays off here too.
        let mut looked: HashMap<String, Allowed> = HashMap::new();
        let mut allowed = |i: &NotifItem| *looked.entry(i.aumid.clone()).or_insert_with(|| windows_settings::for_app(&i.aumid));
        let kept: Vec<NotifItem> = items.iter().filter(|i| allowed(i) != Allowed::Nothing).cloned().collect();
        let without = ctx.cfg.notifications.without_banners;
        let banners: HashSet<u32> = kept.iter().filter(|i| windows_settings::pops(allowed(i), without)).map(|i| i.id).collect();
        let items = &kept[..];
        let known: HashSet<u32> = self.store.items.iter().map(|i| i.id).collect();
        let fresh = new_popups(&known, items, &ctx.cfg.notifications.muted_apps, self.primed, &|i| banners.contains(&i.id));
        if ctx.cfg.popups.notifications {
            self.popups.extend(fresh.iter().map(|i| PopupKind::Notification { app: i.app.clone(), title: i.title.clone(), body: i.body.clone(), aumid: i.aumid.clone() }));
            if self.sound && !fresh.is_empty() {
                chime::announce();
            }
        }
        self.unread = unread_after(self.unread, fresh.len(), self.is_open);
        if !self.is_open && let Some(i) = fresh.iter().max_by_key(|i| (i.at_ms, i.id)) {
            self.newest = Some(i.id);
        }
        let ids: HashSet<u32> = items.iter().map(|i| i.id).collect();
        self.store.sync(&ids);
        self.unfolded.retain(|id| ids.contains(id));
        for i in items {
            self.store.upsert(i.clone());
        }
        self.primed = true;
    }

    /// Opens the app that sent `id`, which is then read: it leaves the list,
    /// as in Windows' notification centre (#73).
    fn open(&mut self, id: u32) {
        if let Some(i) = self.store.items.iter().find(|i| i.id == id) {
            // Checked and opened as a shell item, never as an
            // explorer.exe command line.
            if !i.aumid.is_empty() {
                crate::search::running::go_to(&i.aumid, &i.app);
            }
        }
        self.dismiss(id);
    }

    fn dismiss(&mut self, id: u32) {
        self.store.remove(id);
        if let Some(l) = &self.listener {
            l.dismiss(id);
        }
    }

    fn draw_message(&self, p: &mut Painter, r: RectF, title: &str, sub: &str) {
        let theme = p.theme.clone();
        let mid = r.y + r.h / 2.0;
        p.icon(GLYPH_BELL, RectF { y: mid - 46.0, h: 30.0, ..r }, 22.0, theme.subtext);
        let t = TextStyle { size: 14.0, weight: 700, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.text(title, RectF { y: mid - 10.0, h: 20.0, ..r }, &t);
        let s = TextStyle { size: 12.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.text(sub, RectF { y: mid + 12.0, h: 18.0, ..r }, &s);
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, count: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let t = TextStyle { size: 13.0, weight: 700, color: theme.text, ..TextStyle::default() };
        let title = tr("Notifications");
        let tw = p.text_width(title, &t).ceil().min(r.w * 0.5);
        p.text(title, RectF { w: tw + 2.0, ..r }, &t);
        let c = TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() };
        p.text(&count.to_string(), RectF { x: r.x + (tw + 8.0).max(104.0), w: 40.0, ..r }, &c);
        let sound = |p: &mut Painter, right: f32, hits: &mut Vec<HitRegion>| {
            let b = RectF { x: right - r.h, w: r.h, ..r };
            p.icon(if self.sound { GLYPH_SOUND } else { GLYPH_SILENT }, b, 13.0, theme.subtext);
            hits.push(HitRegion { rect: b, action: Action::Notif(NotifAction::Sound), drag: false });
        };
        if count == 0 {
            sound(p, r.x + r.w, hits);
            return;
        }
        let armed = self.clear_armed.is_some_and(|t| tick_ms().saturating_sub(t) <= CLEAR_CONFIRM_MS);
        let (label, least, fg, bg) = if armed {
            (tr("Clear all?"), 84.0, DANGER, Rgba(DANGER.0, DANGER.1, DANGER.2, 0x33))
        } else {
            (tr("Clear all"), 72.0, theme.subtext, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x14))
        };
        let st = TextStyle { size: 11.5, weight: 600, color: fg, align: Align::Center, ..TextStyle::default() };
        let w = (p.text_width(label, &st).ceil() + 22.0).max(least);
        let b = RectF { x: r.x + r.w - w, w, ..r };
        p.round_rect(b, r.h / 2.0, bg);
        p.text(label, b, &st);
        hits.push(HitRegion { rect: b, action: Action::Notif(NotifAction::DismissAll), drag: false });
        sound(p, b.x - 6.0, hits);
    }

    /// How tall `it`'s card is, `w` wide.
    fn card_height(&self, p: &Painter, it: &NotifItem, w: f32) -> f32 {
        let open = self.unfolded.contains(&it.id) && has_more(p, it, w);
        open.then(|| unfolded(p, it, w)).flatten().map_or(ITEM_H, |u| u.h)
    }

    /// Draws a card; whether it has more to say than its two lines show.
    fn draw_item(&self, p: &mut Painter, r: RectF, it: &NotifItem, now: i64, hits: &mut Vec<HitRegion>) -> bool {
        let theme = p.theme.clone();
        // A card being swiped follows the pointer.
        let r = match self.swipe.filter(|s| s.id() == it.id) {
            Some(s) => RectF { x: r.x + s.offset(), ..r },
            None => r,
        };
        p.round_rect(r, 12.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x12));
        hits.push(HitRegion { rect: r, action: Action::Notif(NotifAction::Open(it.id)), drag: false });
        // The app's own picture says who sent it (#24).
        let pic = RectF { x: r.x + 12.0, y: r.y + (ITEM_H - APP_ICON) / 2.0, w: APP_ICON, h: APP_ICON };
        match crate::ui::app_icons::get(&it.aumid) {
            Some(bmp) => p.scaled_image(&bmp, pic),
            None => p.icon(GLYPH_NOTE, pic, 16.0, theme.subtext),
        }
        let x = pic.x + pic.w + 10.0;
        let w = r.x + r.w - HEAD_RIGHT - x;
        let more = has_more(p, it, r.w);
        let all = (more && self.unfolded.contains(&it.id)).then(|| unfolded(p, it, r.w)).flatten();
        match &all {
            Some(u) => {
                p.draw_lines(&u.title, x, r.y + 8.0, theme.text);
                p.draw_lines(&u.body, x, r.y + u.body_y, theme.subtext);
            }
            None => {
                let (title, body) = (title_style(p), body_style(p));
                p.text(&it.title, RectF { x, y: r.y + 8.0, w, h: 18.0 }, &title);
                let line = it.body.lines().next().unwrap_or("");
                p.text(line, RectF { x, y: r.y + 28.0, w, h: 18.0 }, &body);
            }
        }
        let age = TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
        p.text(&relative_time(now, it.at_ms), RectF { x: r.x + r.w - 94.0, y: r.y + 8.0, w: 30.0, h: 18.0 }, &age);
        let [mute, close] = card_buttons(r);
        p.icon(GLYPH_MUTE, mute, 11.0, theme.subtext);
        hits.push(HitRegion { rect: mute, action: Action::Notif(NotifAction::Mute(it.id)), drag: false });
        p.icon(GLYPH_CLOSE, close, 10.0, theme.subtext);
        hits.push(HitRegion { rect: close, action: Action::Notif(NotifAction::Dismiss(it.id)), drag: false });
        if more {
            let arrow = unfold_button(r);
            p.icon(if all.is_some() { GLYPH_FOLD } else { GLYPH_UNFOLD }, arrow, 11.0, theme.text);
            hits.push(HitRegion { rect: arrow, action: Action::Notif(NotifAction::Unfold(it.id)), drag: false });
        }
        more
    }
}

impl Panel for NotifPanel {
    fn id(&self) -> PanelId {
        PanelId::Notifications
    }

    fn on_open(&mut self, _ctx: &mut Ctx) {
        self.is_open = true;
        self.unread = 0;
        // What just came can be read at once.
        if let Some(id) = self.newest.take() {
            self.unfolded.insert(id);
            self.scroll = 0.0;
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.is_open = false;
        self.clear_armed = None;
        self.swipe = None;
        self.unfolded.clear();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        // Only what this drawing shows can be pressed.
        self.cards.clear();
        match self.access {
            Access::NoIdentity => {
                self.draw_message(p, RectF { h: area.h - 40.0, ..area }, tr("Notifications need your permission"), tr("Windows asks once; PixelPerch then restarts"));
                let accent = p.theme.accent;
                let ink = Rgba(0x10, 0x10, 0x12, 0xFF);
                let st = TextStyle { size: 12.5, weight: 700, color: ink, align: Align::Center, ..TextStyle::default() };
                let label = tr("Set up");
                let bw = (p.text_width(label, &st).ceil() + 28.0).max(92.0);
                let b = RectF { x: area.x + (area.w - bw) / 2.0, y: area.y + area.h / 2.0 + 24.0, w: bw, h: 30.0 };
                p.round_rect(b, 15.0, accent);
                p.text(label, b, &st);
                hits.push(HitRegion { rect: b, action: Action::Notif(NotifAction::SetUp), drag: false });
                return;
            }
            Access::SettingUp => {
                return self.draw_message(p, area, tr("Setting up"), tr("Say Yes when Windows asks"));
            }
            Access::Denied => {
                return self.draw_message(p, area, tr("Notification access is off"), tr("Allow it in Windows Settings › Privacy & security › Notifications"));
            }
            Access::Waiting | Access::Allowed => {}
        }
        let groups = self.store.grouped();
        self.draw_head(p, RectF { h: HEAD_H, ..area }, self.store.items.len(), hits);
        let list = RectF { y: area.y + HEAD_H + 8.0, h: area.h - HEAD_H - 8.0, ..area };
        if groups.is_empty() {
            return self.draw_message(p, list, tr("You're all caught up"), tr("New notifications from your apps show up here"));
        }
        let heights: Vec<Vec<f32>> = groups.iter().map(|(_, v)| v.iter().map(|it| self.card_height(p, it, list.w)).collect()).collect();
        let total = list_height(&heights);
        self.scroll = self.scroll.clamp(0.0, (total - list.h).max(0.0));
        crate::ui::scroll::report(list, self.scroll, total, false, WHEEL_STEP);
        let now = now_unix_ms();
        let theme = p.theme.clone();
        p.push_clip(list);
        let mut y = list.y - self.scroll;
        for ((app, items), heights) in groups.iter().zip(&heights) {
            let st = TextStyle { size: 11.5, weight: 600, color: theme.subtext, ..TextStyle::default() };
            p.text(app, RectF { x: list.x + 4.0, y, w: list.w - 8.0, h: GROUP_H }, &st);
            y += GROUP_H;
            for (it, &h) in items.iter().zip(heights) {
                let r = RectF { x: list.x, y, w: list.w, h };
                if r.y + r.h >= list.y && r.y <= list.y + list.h {
                    let more = self.draw_item(p, r, it, now, hits);
                    let seen = RectF { y: r.y.max(list.y), h: (r.y + r.h).min(list.y + list.h) - r.y.max(list.y), ..r };
                    self.cards.push(Card { id: it.id, whole: r, seen, more });
                }
                y += h + GAP;
            }
        }
        p.pop_clip();
        // Rows scrolled out of view must not take clicks.
        hits.retain(|h| !matches!(h.action, Action::Notif(NotifAction::Open(_) | NotifAction::Dismiss(_) | NotifAction::Mute(_) | NotifAction::Unfold(_)))
            || (h.rect.y + h.rect.h > list.y && h.rect.y < list.y + list.h));
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Notif(a) = a else { return false };
        match *a {
            NotifAction::Open(id) => self.open(id),
            NotifAction::Dismiss(id) => self.dismiss(id),
            NotifAction::Unfold(id) => {
                if !self.unfolded.remove(&id) {
                    self.unfolded.insert(id);
                }
            }
            NotifAction::Mute(id) => {
                let Some(app) = self.store.items.iter().find(|i| i.id == id).map(|i| i.app.clone()) else { return false };
                let list = muted_with(&ctx.cfg.notifications.muted_apps, &app);
                if let Err(e) = crate::settings::edit::save_key("notifications", "muted_apps", &crate::settings::edit::toml_array(&list)) {
                    crate::log::debug(&format!("mute failed: {e}"));
                }
            }
            NotifAction::Sound => {
                self.sound = !self.sound;
                chime::set_on(self.sound);
                // To hear what was chosen.
                if self.sound {
                    chime::play();
                }
            }
            NotifAction::SetUp => {
                self.access = Access::SettingUp;
                let tx = ctx.tx.clone();
                crate::net::spawn("identity", move || {
                    let exe = std::env::current_exe().unwrap_or_default();
                    tx.send(AppEvent::Identity(identity::set_up(&exe)));
                });
            }
            NotifAction::DismissAll => {
                let armed = self.clear_armed.is_some_and(|t| tick_ms().saturating_sub(t) <= CLEAR_CONFIRM_MS);
                if !armed {
                    self.clear_armed = Some(tick_ms());
                    return true;
                }
                self.clear_armed = None;
                self.store.clear();
                if let Some(l) = &self.listener {
                    l.dismiss_all();
                }
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::NotificationAccess(ok) => {
                self.access = if *ok { Access::Allowed } else { Access::Denied };
                true
            }
            AppEvent::Identity(how) if *how != Outcome::Done => {
                self.access = Access::NoIdentity;
                true
            }
            AppEvent::Notifications(items) if ctx.cfg.notifications.enabled => {
                self.access = Access::Allowed;
                self.take_list(items, ctx);
                true
            }
            _ => false,
        }
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }

    fn on_visibility(&mut self, visible: bool) {
        if let Some(l) = &self.listener {
            l.set_active(visible);
        }
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    /// A press on a card, not on its buttons, may become a swipe (#73).
    fn on_press(&mut self, x: f32, y: f32, _ctx: &mut Ctx) -> bool {
        self.swipe = card_at(&self.cards, x, y).map(|c| Swipe::start(c.id, x, y, c.whole.w, self.scroll));
        self.swipe.is_some()
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        if let Some(s) = &mut self.swipe {
            s.move_to(x, y);
            if let Some(to) = s.scroll() {
                self.scroll = to;
            }
        }
    }

    fn on_press_end(&mut self, let_go: bool, _ctx: &mut Ctx) -> bool {
        let Some(s) = self.swipe.take() else { return false };
        if let_go {
            match s.end() {
                Lift::Tap(id) => self.open(id),
                Lift::Dismiss(id) => self.dismiss(id),
                Lift::Back => {}
            }
        }
        true
    }

    fn strip_indicator(&self) -> Option<StripIndicator> {
        unread_badge(self.unread).map(|n| StripIndicator { glyph: GLYPH_DOT, color: DANGER, badge: Some(n) })
    }
}

fn now_unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: u32, app: &str) -> NotifItem {
        NotifItem { id, aumid: String::new(), app: app.into(), title: "t".into(), body: String::new(), at_ms: id as i64 }
    }

    #[test]
    fn a_press_on_a_half_hidden_cards_buttons_is_not_a_swipe() {
        // The card's top is scrolled under the header; its buttons are where
        // the whole card puts them, not where its visible part starts.
        let whole = RectF { x: 0.0, y: 80.0, w: 400.0, h: 60.0 };
        let seen = RectF { y: 100.0, h: 40.0, ..whole };
        let cards = [Card { id: 7, whole, seen, more: false }];
        let [mute, close] = card_buttons(whole);
        assert!(close.y + close.h > seen.y, "the close button still shows");
        assert_eq!(card_at(&cards, close.x + 5.0, seen.y + 2.0), None);
        assert_eq!(card_at(&cards, mute.x + 5.0, seen.y + 2.0), None);
        assert_eq!(card_at(&cards, 50.0, 120.0).map(|c| c.id), Some(7));
        assert_eq!(card_at(&cards, 50.0, 85.0), None, "hidden under the header");
    }

    #[test]
    fn new_notifications_add_up_until_the_tab_is_opened() {
        assert_eq!(unread_after(0, 2, false), 2);
        assert_eq!(unread_after(2, 1, false), 3);
        assert_eq!(unread_after(3, 4, true), 0, "seen while the tab is open");
    }

    #[test]
    fn the_unread_badge_is_a_small_number() {
        // #73: a count instead of a big red dot.
        assert_eq!(unread_badge(0), None);
        assert_eq!(unread_badge(3).as_deref(), Some("3"));
        assert_eq!(unread_badge(9).as_deref(), Some("9"));
        assert_eq!(unread_badge(12).as_deref(), Some("9+"));
    }

    #[test]
    fn nothing_pops_up_for_the_first_list() {
        let items = [n(1, "Mail")];
        assert!(new_popups(&HashSet::new(), &items, &[], false, &|_| true).is_empty());
    }

    #[test]
    fn only_new_unmuted_items_pop_up() {
        let items = [n(1, "Mail"), n(2, "Mail"), n(3, "Spam")];
        let got = new_popups(&HashSet::from([1]), &items, &["spam".to_string()], true, &|_| true);
        assert_eq!(got.iter().map(|i| i.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn apps_without_banners_in_windows_do_not_pop_up() {
        let items = [n(1, "Mail"), n(2, "Chat")];
        let got = new_popups(&HashSet::new(), &items, &[], true, &|i: &NotifItem| i.app != "Chat");
        assert_eq!(got.iter().map(|i| i.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn list_height_counts_headers_and_rows() {
        assert_eq!(list_height(&[vec![ITEM_H, ITEM_H]]), GROUP_H + 2.0 * (ITEM_H + GAP));
        assert_eq!(list_height(&[vec![ITEM_H], vec![90.0]]), 2.0 * GROUP_H + ITEM_H + 90.0 + 2.0 * GAP);
    }

    /// Runs `f` with a painter.
    fn painted(f: impl FnOnce(&mut Painter)) {
        use crate::ui::painter::shot;
        shot::drawn(&shot::device(), (500, 400), 1.0, (0, 0), Rgba(0, 0, 0, 0xFF), f);
    }

    fn panel_of(items: Vec<NotifItem>) -> NotifPanel {
        let (tx, _rx) = crate::events::EventSender::new(Default::default());
        let mut panel = NotifPanel::new(&tx);
        panel.access = Access::Allowed;
        panel.store.items = items;
        panel
    }

    #[test]
    fn only_a_card_whose_words_dont_fit_unfolds() {
        let long = "tin nhắn dài ".repeat(30);
        let panel = panel_of(vec![NotifItem { body: "ngắn".into(), ..n(1, "Chat") }, NotifItem { body: long, ..n(2, "Chat") }, NotifItem { body: "a\nb\nc\nd\ne".into(), ..n(3, "Chat") }]);
        painted(|p| {
            let more: Vec<bool> = panel.store.items.iter().map(|i| has_more(p, i, 480.0)).collect();
            assert_eq!(more, [false, true, true]);
            assert!(panel.store.items.iter().all(|i| panel.card_height(p, i, 480.0) == ITEM_H), "folded at first");
            let all = NotifPanel { unfolded: HashSet::from([1, 2, 3]), ..panel };
            let h: Vec<f32> = all.store.items.iter().map(|i| all.card_height(p, i, 480.0)).collect();
            assert_eq!(h[0], ITEM_H, "nothing more to show");
            assert!(h[1] > ITEM_H + 40.0 && h[2] > ITEM_H + 40.0, "{h:?}");
        });
    }

    #[test]
    fn the_sound_has_its_button_beside_clear_all_and_when_the_list_is_empty() {
        for items in [vec![], vec![n(1, "Chat")]] {
            let mut panel = panel_of(items);
            painted(|p| {
                let area = RectF { x: 0.0, y: 0.0, w: 480.0, h: 300.0 };
                let mut hits = Vec::new();
                panel.draw(p, area, &mut hits);
                let of = |a| hits.iter().find(|h| h.action == Action::Notif(a)).map(|h| h.rect);
                let b = of(NotifAction::Sound).expect("the button");
                assert!(b.x > 240.0 && b.x + b.w <= 480.0);
                if let Some(clear) = of(NotifAction::DismissAll) {
                    assert!(b.x + b.w <= clear.x);
                }
            });
        }
    }

    #[test]
    fn the_arrow_is_a_button_and_not_a_swipe() {
        let mut panel = panel_of(vec![NotifItem { body: "tin nhắn dài ".repeat(30), ..n(2, "Chat") }]);
        painted(|p| {
            let area = RectF { x: 0.0, y: 0.0, w: 480.0, h: 300.0 };
            let mut hits = Vec::new();
            panel.draw(p, area, &mut hits);
            let arrow = hits.iter().find(|h| h.action == Action::Notif(NotifAction::Unfold(2))).expect("the arrow").rect;
            let (x, y) = (arrow.x + arrow.w / 2.0, arrow.y + arrow.h / 2.0);
            assert_eq!(card_at(&panel.cards, x, y), None);
            assert_eq!(card_at(&panel.cards, 100.0, y).map(|c| c.id), Some(2));
            let before = panel.cards[0].whole.h;
            panel.unfolded.insert(2);
            panel.draw(p, area, &mut Vec::new());
            assert!(panel.cards[0].whole.h > before);
        });
    }

    #[test]
    #[ignore = "a picture, to look at"]
    fn picture_notifications_unfolded() {
        let now = now_unix_ms();
        let item = |id: u32, title: &str, body: &str| NotifItem { title: title.into(), body: body.into(), at_ms: now - id as i64 * 240_000, ..n(id, "Chat") };
        let mut panel = panel_of(vec![
            item(1, "Nhóm: Một cái tên nhóm rất dài để xem nó xuống dòng ra sao", "Bình: Đây là một tin nhắn dài để xem thẻ mở rộng có hiện đủ chữ hay không. Nó có vài câu, đủ để chiếm ba bốn dòng trong đảo.\nVà một dòng nữa."),
            item(2, "Nhóm: Lớp học", "Một tin nhắn dài khác nhưng vẫn đang thu gọn nên chỉ thấy được một dòng đầu tiên của nó thôi"),
            item(3, "Bạn", "Ngắn"),
        ]);
        panel.unfolded.insert(1);
        crate::ui::painter::shot::tab_as("notifications-unfolded", PanelId::Notifications, |p, area, hits| panel.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_notifications() {
        let (tx, _rx) = crate::events::EventSender::new(Default::default());
        let mut panel = NotifPanel::new(&tx);
        panel.access = Access::Allowed;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        let item = |id, app: &str, title: &str, body: &str| NotifItem { title: title.into(), body: body.into(), at_ms: now - id as i64 * 240_000, ..n(id, app) };
        panel.store.items = vec![
            item(1, "Mail", "Your tickets for Saturday", "Two seats, row F. Doors open at 19:30."),
            item(2, "Mail", "Book club", "Shall we take the one about the lighthouse next?"),
            item(3, "Calendar", "Dentist", "Tomorrow at 10:15"),
        ];
        crate::ui::painter::shot::tab(PanelId::Notifications, |p, area, hits| panel.draw(p, area, hits));
    }
}
