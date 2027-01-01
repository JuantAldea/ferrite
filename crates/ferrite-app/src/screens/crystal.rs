//! Crystal trim (MENU 0 9 9 4; CAL-12, CAL-17, CAL-18; no mock-up): the owner's own correction of the clock both
//! BK4829s tune from, added to the factory's. The knob (and ◀▶, KEY-19) changes it by 0.1 ppm, ▲▼ by 1, # puts it back
//! to 0; it is heard at once and saved a moment later. Under the value, how far it moves the active slot. It never
//! touches the factory calibration, and the FM broadcast and HF receiver, another chip, doesn't use it.
//!
//! OK there asks what to measure the clock by ([`from`]), then does (the Radio task's `Clock` mode), on the page of
//! [`check`]; the result has two decimals, the trim it asks for is that rounded to the nearest 0.1 ppm, and it is only set
//! by another OK.
//!
//! - **GPS** ([`gps`], [`ferrite_core::gpsclock`]): every minute it timed, the chip's part and GPS's, and what they add up to. It
//!   can't see a trim, so the one in use is counted in, and the page says what is left once another is set. The radio is
//!   put down outside meanwhile: the display may go dark, and it isn't switched off.
//! - **TETRA** ([`tetra`], [`ferrite_core::tetra`]): every station it uses, its level, its state and the error by it alone. Once the
//!   trim is set it measures the same stations again: whether they moved by as much as the trim, and what is left.

pub(crate) mod check;
mod from;
pub(crate) mod gps;
pub(crate) mod tetra;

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
    /// What to measure by.
    From,
    Check,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Crystal {
    pub page: Page,
    /// The row picked; on the check's page the first station or minute shown, where they don't all fit.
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
        (Key::Menu, Short) => app.screen = Screen::Crystal(from::PAGE),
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

    /// (The check takes minutes, and its list stays until you leave it.)
    fn timeout(self) -> Option<u32> {
        (self.page != Page::Check).then_some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match self.page {
            Page::Trim => key(app, e),
            Page::From => from::key(self, app, e),
            Page::Check => check::key(self, app, e),
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        match self.page {
            Page::Trim => set(app, app.trim.tenths as i32 + d),
            Page::From => from::go(self, app, d),
            Page::Check => check::scroll(self, app, d),
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        match self.page {
            Page::Trim => render(app, lcd),
            Page::From => from::render(self, app, lcd),
            Page::Check => check::render(self, app, lcd),
        }
    }

    fn hints(self, app: &App) -> Hints {
        match self.page {
            Page::Trim => hints!("OK" "Measure", "Knob" "0.1", "#" "Zero"),
            Page::From => hints!("OK" "Start", UD "Move", "BACK" "Back"),
            Page::Check => check::hints(app),
        }
    }
}
