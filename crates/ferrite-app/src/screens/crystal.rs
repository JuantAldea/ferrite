//! Crystal trim (MENU 0 9 9 4; CAL-12, CAL-17, CAL-18; no mock-up): the owner's own correction of the clock both
//! BK4829s tune from, added to the factory's. The knob (and ◀▶, KEY-19) changes it by 0.1 ppm, ▲▼ by 1, # puts it back
//! to 0; it is heard at once and saved a moment later. Under the value, how far it moves the active slot. It never
//! touches the factory calibration, and the FM broadcast and HF receiver, another chip, doesn't use it.
//!
//! OK there measures the clock ([`ferrite_core::tetra`], the Radio task's `Clock` mode) from the TETRA stations it hears:
//! the page of [`check`], with every station it uses, its level, its state and the error by it alone, then the result to
//! two decimals. The trim it asks for is that error rounded to the nearest 0.1 ppm; it is only set by a second OK, which
//! then has the same stations measured again: whether they moved by as much as the trim, and what is left.

pub(crate) mod check;
mod tetra;

pub(crate) use check::{follow, Check};

use super::shared::*;
use super::{geometry::crystal::*, Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::Data;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;
use ferrite_core::tetra::Job;
use ferrite_core::xtrim;
use ferrite_ui::assets::DIG_46;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Page {
    #[default]
    Trim,
    Check,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Crystal {
    pub page: Page,
    /// On the check's page: the first station shown, where they don't all fit.
    pub top: u8,
}

/// The trim as the App has it, in tenths of a ppm, and whether the store is still to be told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trim {
    pub tenths: i16,
    new: bool,
}

/// A trim as "-1.8" (tenths of a ppm; no plus sign: the big digits have none).
pub fn text(tenths: i16) -> Buf<12> {
    let mut b = Buf::<12>::new();
    let a = tenths.unsigned_abs();
    let _ = uwrite!(b, "{}{}.{}", if tenths < 0 { "-" } else { "" }, a / 10, a % 10);
    b
}

/// The trim set: the Radio task told now, the store at the next tick.
fn set(app: &mut App, tenths: i32) {
    let t = tenths.clamp(-xtrim::MAX as i32, xtrim::MAX as i32) as i16;
    if t != app.trim.tenths {
        app.check.trim_changed();
        app.trim = Trim { tenths: t, new: true };
        app.out.push(RadioCmd::CrystalTrim(xtrim::units(t)));
    }
}

/// Every tick: a change goes to the store; the store's own (at power-on, after a reset) goes to the Radio task.
pub(crate) fn sync(app: &mut App, data: &dyn Data) {
    if core::mem::take(&mut app.trim.new) {
        data.set_crystal_trim(app.trim.tenths);
    }
    let t = data.crystal_trim();
    if t != app.trim.tenths {
        set(app, t as i32);
        app.trim.new = false;
    }
}

/// "A, 446.000: -803 Hz": the active slot's frequency and how far the trim moves it; empty while the slot plays the
/// broadcast receiver, which has a clock of its own.
fn moved(app: &App) -> Buf<40> {
    let mut b = Buf::<40>::new();
    let a = app.active;
    if super::home::card_kind(app, a) == 2 {
        return b;
    }
    let f = app.slot(a).freq();
    let hz = xtrim::hz(f, app.trim.tenths);
    b.push(&[b'A' + a]);
    b.push(b", ");
    b.push(w::freq3(f).as_bytes());
    b.push(b": ");
    let _ = uwrite!(b, "{}{} Hz", if hz > 0 { "+" } else { "" }, hz);
    b
}

/// The keys on the trim's own page.
fn key(app: &mut App, e: KeyEvent) {
    use Press::*;
    let t = app.trim.tenths as i32;
    match (e.key, e.press) {
        (Key::Up, Short | Repeat) => set(app, t + 10),
        (Key::Down, Short | Repeat) => set(app, t - 10),
        (Key::Hash, Short) => set(app, 0),
        (Key::Menu, Short) => check::start(app, Job::Measure),
        (Key::Exit, Short) => app.back(),
        _ => {}
    }
}

/// The trim's own page.
fn render(app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, 0u8);
    // The value in home's frequency digits, "ppm" after it.
    let v = text(app.trim.tenths);
    let (ny, nh) = NUM;
    if app.dirty(1, Mix::new().h(&v).get()) {
        let nw = text4_width(v.as_bytes(), &DIG_46);
        let x = (W - nw - text4_width(b" ppm", &TITLE)) / 2 + nw;
        let base = ny + (nh + w::digit_h(&DIG_46)) / 2;
        w::field(lcd, 0, x, ny, ny + nh, base, v.as_bytes(), const { &w::st(&DIG_46, TEXT, BG, Align::Right) });
        w::field(lcd, x, W - x, ny, ny + nh, base, b" ppm", const { &w::st(&TITLE, SUB, BG, Align::Left) });
    }
    let m = moved(app);
    let (y0, y1, base) = MOVED;
    if app.dirty(2, Mix::new().h(&m).get()) {
        w::field(lcd, 8, W - 16, y0, y1, base, m.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
    }
    let help = txt!("For both bands. A clock 1 ppm fast needs -1.0.");
    app.help_txt(lcd, w::HINT_Y - HELP_H - 4, HELP_H, help, b"MENU 0 9 9 4");
}

impl View for Crystal {
    fn name(self) -> &'static str {
        "Crystal trim"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Trim"); // 8 or fewer, and beside the mail badge in large text (SBAR-5)
    }

    /// (The check takes two minutes, and its list stays until you leave it.)
    fn timeout(self) -> Option<u32> {
        (self.page != Page::Check).then_some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match self.page {
            Page::Trim => key(app, e),
            Page::Check => check::key(self, app, e),
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        match self.page {
            Page::Trim => set(app, app.trim.tenths as i32 + d),
            Page::Check => check::scroll(self, app, d),
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        match self.page {
            Page::Trim => render(app, lcd),
            Page::Check => check::render(self, app, lcd),
        }
    }

    fn hints(self, app: &App) -> Hints {
        match self.page {
            Page::Trim => hints!("OK" "Measure", "Knob" "0.1", "#" "Zero"),
            Page::Check => check::hints(app),
        }
    }
}
