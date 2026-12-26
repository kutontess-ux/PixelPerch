//! A row of icons that goes round: the chosen one stands large in the middle
//! on a plate, the wheel or the arrow keys roll the others past it.

use std::time::Instant;

use crate::config::Rgba;
use crate::layout::RectF;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::tabs::TabWheel;

/// Sizes (DIP): from one icon to the next, the chosen icon and the others,
/// the plate behind the chosen one, and the title's line.
pub const STEP: f32 = 96.0;
const LARGE: f32 = 58.0;
const SMALL: f32 = 40.0;
const PLATE: f32 = 76.0;
const PLATE_R: f32 = 18.0;
const TITLE_H: f32 = 22.0;
const TITLE_GAP: f32 = 10.0;
/// How quickly the row gets to where it was rolled (per second).
const SPEED: f32 = 16.0;
const FRAME_MS: u32 = 10;
/// An app without a picture.
pub const APP_GLYPH: char = '\u{ECAA}';

#[derive(Default)]
pub struct Carousel {
    /// Counted on without end as the row goes round.
    chosen: i32,
    /// Where the row is on its way there.
    at: f32,
    since: Option<Instant>,
    wheel: TabWheel,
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

impl Carousel {
    /// The chosen one of `n`.
    pub fn index(&self, n: usize) -> usize {
        self.chosen.rem_euclid(n.max(1) as i32) as usize
    }

    /// Stands at `i` at once.
    pub fn stand_at(&mut self, i: usize) {
        (self.chosen, self.at, self.since) = (i as i32, i as f32, None);
    }

    pub fn step(&mut self, by: i32, n: usize) -> bool {
        if by == 0 || n < 2 {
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

    /// A notch is one item: towards the user is the next one.
    pub fn on_wheel(&mut self, delta: i32, n: usize) -> bool {
        let by = self.wheel.turn(-delta);
        self.step(by, n)
    }

    pub fn tick_ms(&self) -> Option<u32> {
        self.since.map(|_| FRAME_MS)
    }

    /// Draws the `n` icons in `area` with `title` below, leaving `under` for
    /// a line of the caller's; returns where that goes. `picture` draws one
    /// icon, `open` is what a click on it does.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, p: &mut Painter, area: RectF, n: usize, title: &str, under: f32, hits: &mut Vec<HitRegion>, picture: impl Fn(&mut Painter, usize, RectF), open: impl Fn(usize) -> Action) -> RectF {
        if let Some(t) = self.since {
            // A late frame doesn't jump.
            let dt = t.elapsed().as_secs_f32().min(0.05);
            self.at = rolled(self.at, self.chosen as f32, dt);
            self.since = (self.at != self.chosen as f32).then(Instant::now);
        }
        let text = p.theme.text;
        let middle = area.x + area.w / 2.0;
        let line = area.y + (area.h - PLATE - TITLE_GAP - TITLE_H - under) / 2.0 + PLATE / 2.0;
        // Anywhere beside the icons goes to the one in the middle.
        hits.push(HitRegion { rect: area, action: open(self.index(n)), drag: false });
        let square = |x: f32, side: f32| RectF { x: x - side / 2.0, y: line - side / 2.0, w: side, h: side };
        p.round_rect(square(middle, PLATE), PLATE_R, Rgba(text.0, text.1, text.2, 0x26));
        p.push_clip(area);
        for i in 0..n {
            let d = away(i, self.at, n);
            let x = middle + d * STEP;
            if (x - middle).abs() > area.w / 2.0 + SMALL {
                continue;
            }
            let near = (1.0 - d.abs()).max(0.0);
            picture(p, i, square(x, SMALL + (LARGE - SMALL) * near));
            let (left, right) = ((x - PLATE / 2.0).max(area.x), (x + PLATE / 2.0).min(area.x + area.w));
            if right > left {
                hits.push(HitRegion { rect: RectF { x: left, y: line - PLATE / 2.0, w: right - left, h: PLATE }, action: open(i), drag: false });
            }
        }
        p.pop_clip();
        let st = TextStyle { size: 13.0, weight: 600, color: text, align: Align::Center, ellipsis: true, ..TextStyle::default() };
        let r = RectF { x: area.x + 24.0, y: line + PLATE / 2.0 + TITLE_GAP, w: area.w - 48.0, h: TITLE_H };
        p.text(title, r, &st);
        RectF { y: r.y + r.h, h: under, ..r }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notch_is_one_item_and_the_row_goes_round() {
        let mut c = Carousel::default();
        assert_eq!(c.index(3), 0);
        assert!(c.on_wheel(-120, 3));
        assert_eq!(c.index(3), 1);
        assert!(!c.on_wheel(-60, 3), "half a notch waits for the other half");
        assert!(c.on_wheel(-60, 3) && c.on_wheel(-120, 3));
        assert_eq!(c.index(3), 0, "round again");
        c.on_wheel(120, 3);
        assert_eq!(c.index(3), 2, "and backwards");
        assert!(!Carousel::default().on_wheel(-120, 1) && !Carousel::default().on_wheel(-120, 0));
    }

    #[test]
    fn each_item_stands_once_in_the_row_the_shorter_way_round() {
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
}
