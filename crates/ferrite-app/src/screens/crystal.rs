//! Crystal trim (MENU 0 9 9 4; CAL-12, CAL-17, CAL-18; no mock-up): the owner's own correction of the clock both
//! BK4829s tune from, added to the factory's. The knob (and ◀▶, KEY-19) changes it by 0.1 ppm, ▲▼ by 1, # puts it back
//! to 0; it is heard at once and saved a moment later. Under the value, how far it moves the active slot. It never
//! touches the factory calibration, and the FM broadcast and HF receiver, another chip, doesn't use it.
//!
//! OK there measures the clock ([`ferrite_core::tetra`], the Radio task's `Clock` mode) from the TETRA stations it hears:
//! the page of [`check`], with every station it uses, its level, its state and the error by it alone, then the result to
//! two decimals. The trim it asks for is that error rounded to the nearest 0.1 ppm; it is only set by a second OK, which
//! then has the same stations measured again: whether they moved by as much as the trim, and what is left.

use super::shared::*;
use super::activity::Mode;
use super::{geometry::crystal::*, Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::Data;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, RadioCmd};
use ferrite_core::tetra::{Answer, Job, Line, Phase, Shown, State, Stop, Verdict};
use ferrite_core::xtrim;
use ferrite_ui::assets::DIG_46;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Crystal {
    /// The check's page, not the trim's.
    pub check: bool,
    /// The first station shown, where they don't all fit.
    pub top: u8,
}

/// The trim as the App has it, in tenths of a ppm, and whether the store is still to be told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trim {
    pub tenths: i16,
    new: bool,
}

/// Where the clock's check is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum At {
    #[default]
    Off,
    /// Asked for; what the Radio task reports may still be the last one's.
    Starting,
    On,
    Done,
    /// Something else took the receiver (PTT, another transmission, Low Power Mode): no result.
    Stopped,
}

/// The clock's check as the App has it: kept after it ends, when the receiver is the slots' again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Check {
    pub at: At,
    pub shown: Shown,
    /// What the Radio task is asked for.
    pub job: Job,
}

impl Default for Check {
    fn default() -> Self {
        Check { at: At::Off, shown: Shown::START, job: Job::Off }
    }
}

impl Check {
    pub fn running(&self) -> bool {
        matches!(self.at, At::Starting | At::On)
    }

    /// The result, if there is one.
    fn answer(&self) -> Option<Answer> {
        if self.at != At::Done { None } else { self.shown.end().and_then(|r| r.ok()) }
    }
}

/// The trim the check asks for, if it isn't the one in use. (Not after the second look: that says whether the trim
/// works, and would go back and forth between two as good as each other.)
pub(crate) fn better(app: &App) -> Option<i16> {
    let t = xtrim::corrected(app.trim.tenths, app.check.answer().filter(|a| a.moved.is_none())?.error);
    (t != app.trim.tenths).then_some(t)
}

/// OK: the check from the start, or its stations again. The mode follows from the page being up
/// ([`App::reconcile_mode`]).
fn start(app: &mut App, job: Job) {
    if app.low_power() {
        return app.lpm_refuse(); // PWR-24.4: nothing that keeps a receiver listening
    }
    if app.relay_refuses(Mode::Clock) {
        return;
    }
    app.check = Check { at: At::Starting, shown: job.shown(), job };
    app.screen = Screen::Crystal(Crystal { check: true, top: 0 });
}

/// Every tick, whatever screen is up: what the Radio task reports, until its end or until something else has the
/// receiver. The display stays lit meanwhile, as a key would keep it.
pub(crate) fn follow(app: &mut App, live: &LiveAll) {
    if !app.check.running() {
        return;
    }
    if app.radio.mode != Mode::Clock {
        app.check.at = At::Stopped;
        return;
    }
    app.seen = app.now;
    let ModeLive::Clock(s) = live.mode else { return };
    if s.end().is_none() {
        app.check = Check { at: At::On, shown: s, ..app.check };
    } else if app.check.at == At::On {
        app.check = Check { at: At::Done, shown: s, ..app.check }; // the reconciler stops the mode: normal receive again
    }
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
        if app.check.at != At::Off {
            app.check.at = At::Stopped; // (part of) it was measured with another trim
        }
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

impl View for Crystal {
    fn name(self) -> &'static str {
        "Crystal trim"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Trim"); // 8 or fewer, and beside the mail badge in large text (SBAR-5)
    }

    /// (The check takes two minutes, and its list stays until you leave it.)
    fn timeout(self) -> Option<u32> {
        (!self.check).then_some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        if self.check {
            return check::key(self, app, e);
        }
        let t = app.trim.tenths as i32;
        match (e.key, e.press) {
            (Key::Up, Short | Repeat) => set(app, t + 10),
            (Key::Down, Short | Repeat) => set(app, t - 10),
            (Key::Hash, Short) => set(app, 0),
            (Key::Menu, Short) => start(app, Job::Measure),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        if self.check {
            return check::scroll(self, app, d);
        }
        set(app, app.trim.tenths as i32 + d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        app.page(lcd, self.check);
        if self.check {
            return check::render(self, app, lcd);
        }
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

    fn hints(self, app: &App) -> Hints {
        if self.check {
            return check::hints(self, app);
        }
        hints!("OK" "Measure", "Knob" "0.1", "#" "Zero")
    }
}

/// The clock's check: what it is doing, the error so far, how far it is, and its stations; at the end the result, the
/// trim that puts it right, and what to make of it.
pub(crate) mod check {
    use super::*;
    use ferrite_core::tetra::{FEWEST, FEWEST_AGAIN};

    /// Hundredths of a ppm as "0.08".
    fn hundredths(b: &mut Buf<32>, n: i16) {
        let a = n.unsigned_abs();
        let _ = uwrite!(b, "{}.{}{}", a / 100, a / 10 % 10, a % 10);
    }

    /// "+0.08"; empty for none.
    pub(crate) fn signed(n: Option<i16>) -> Buf<32> {
        let mut b = Buf::<32>::new();
        if let Some(n) = n {
            b.push(if n < 0 { b"-" } else { b"+" });
            hundredths(&mut b, n);
        }
        b
    }

    /// "0.08 ppm fast": a clock's error.
    fn error(b: &mut Buf<32>, n: i16) {
        hundredths(b, n);
        b.push(if n < 0 { b" ppm slow" } else { b" ppm fast" });
    }

    /// The heading, and how many stations count so far.
    pub(crate) fn head(c: &Check) -> (Buf<32>, u8) {
        let mut b = Buf::<32>::new();
        let mut n = c.shown.so_far.map_or(0, |s| s.1);
        match (c.at, c.shown.phase) {
            (At::Stopped, _) => (b.set(b"Stopped"), n = 0).0,
            (_, Phase::Round(r, of)) if c.shown.again => {
                let _ = uwrite!(b, "Check {} of {}", r, of);
            }
            (_, Phase::Middle) if c.shown.again => b.set(b"Trim set"),
            (_, Phase::End(Ok(Answer { moved: Some((_, v)), .. }))) => {
                b.set(match v {
                    Verdict::Works => b"The trim works",
                    Verdict::Unsure => b"Too close to tell",
                    Verdict::Wrong => b"The trim is wrong",
                });
                n = 0;
            }
            (_, Phase::End(Err(_))) if c.shown.again => (b.set(b"Not checked"), n = 0).0,
            (_, Phase::Looking(mhz)) => {
                let _ = uwrite!(b, "Looking: {} MHz", mhz);
            }
            (_, Phase::Checking(found)) => {
                b.set(b"Checking");
                n = found;
            }
            (_, Phase::Middle) => b.set(b"First look"),
            (_, Phase::Round(r, of)) => {
                let _ = uwrite!(b, "Round {} of {}", r, of);
            }
            (_, Phase::End(Ok(a))) => {
                error(&mut b, a.error);
                b.push(", \u{b1}".as_bytes());
                hundredths(&mut b, a.sure);
                n = 0; // (no room beside it: under it)
            }
            (_, Phase::End(Err(_))) => (b.set(b"No result"), n = 0).0,
        }
        (b, n)
    }

    /// The line under it: the error so far; at the end the trim it asks for, or why there is none.
    pub(crate) fn under(app: &App) -> Buf<32> {
        let c = &app.check;
        let mut b = Buf::<32>::new();
        match c.shown.end().filter(|_| c.at == At::Done) {
            _ if c.at == At::Stopped => {}
            None => match c.shown.so_far {
                Some((e, _)) if c.shown.again => {
                    b.push(b"Moved ");
                    b.push(signed(Some(e)).as_bytes());
                    b.push(b" so far");
                }
                Some((e, _)) => {
                    b.push(b"So far ");
                    error(&mut b, e);
                }
                None if c.shown.again => b.set(b"Same stations again"),
                None => {}
            },
            Some(Ok(Answer { moved: Some((by, _)), error: left, .. })) => {
                b.push(b"Moved ");
                b.push(signed(Some(by)).as_bytes());
                b.push(b", now ");
                b.push(signed(Some(left)).as_bytes());
            }
            Some(Ok(_)) => match better(app) {
                Some(t) => {
                    let (new, old) = (text(t), text(app.trim.tenths));
                    for p in [b"Trim ", new.as_bytes(), b" (", old.as_bytes(), b" now)"] {
                        b.push(p);
                    }
                }
                None => b.set(b"The trim is right"),
            },
            Some(Err(why)) => match why {
                Stop::Few(0) => b.set(b"No stations here"),
                Stop::Few(n) => {
                    let _ = uwrite!(b, "Only {} here, {} needed", n, FEWEST as u8);
                }
                Stop::FewGood(n) => {
                    let _ = uwrite!(b, "Only {} good, {} needed", n, if c.shown.again { FEWEST_AGAIN } else { FEWEST } as u8);
                }
                Stop::NoMiddle => b.set(b"The stations disagree"),
                Stop::Bands => b.set(b"The bands disagree"),
                Stop::TooFar => b.set(b"More than 10 ppm off"),
            },
        }
        b
    }

    /// What to make of it, or do.
    fn note(app: &App) -> crate::text::Txt {
        match (app.check.at, app.check.answer()) {
            (At::Done, Some(Answer { moved: Some((_, v)), .. })) => match v {
                Verdict::Works => txt!("The stations moved by what the trim says."),
                Verdict::Unsure => txt!("They moved too little, or too unevenly, to say."),
                Verdict::Wrong => txt!("The stations did not move by what the trim says."),
            },
            (At::Done | At::Stopped, None) if app.check.shown.again => txt!("The trim is set, but not checked."),
            (At::Done, Some(a)) if a.one_band => txt!("One band only: it can't tell a very big error."),
            (At::Done, Some(_)) if better(app).is_none() => txt!("As close as steps of 0.1 ppm get."),
            (At::Done, Some(a)) if a.clear => txt!("This trim corrects receive and transmit."),
            (At::Done, Some(_)) => txt!("Smaller than its \u{b1}: correcting it may not help."),
            (At::Done, None) if app.check.shown.end() == Some(Err(Stop::TooFar)) => txt!("Set the trim roughly by hand, then again."),
            (At::Done, None) => txt!("Unplug the charger, or try near a window."),
            (At::Stopped, _) => txt!("Something else took the receiver."),
            _ if app.check.shown.again => txt!("Each should move by the trim. PTT ends it."),
            _ => txt!("It only listens, for 2 minutes. PTT ends it."),
        }
    }

    /// A state's word and colour: the word says it too.
    pub(crate) fn word(s: State) -> (&'static [u8], u16) {
        match s {
            State::Found => (b"Signal", SUB),
            State::Waiting => (b"Waiting", SUB),
            State::Measuring => (b"Reading", TEXT),
            State::Good => (b"Good", GREEN),
            State::Weak => (b"Weak", AMBER),
            State::LeftOut => (b"Left out", AMBER),
            State::Lost => (b"Lost", SUB),
        }
    }

    fn row(lcd: &mut impl Panel, y: i32, l: Option<&Line>) {
        ferrite_ui::canvas::banded(lcd, 0, y, W, ROW_H, BG, |lcd| {
            let Some(l) = l else { return };
            let base = y + ROW_BASE;
            let mut field = |(x, wd): (i32, i32), s: &[u8], c, a| w::field(lcd, x, wd, y, y + ROW_H, base, s, &w::st(&BODY, c, BG, a));
            let mut b = Buf::<12>::new();
            super::super::sat::mhz(l.f, true, &mut b);
            field(FREQ_X, b.as_bytes(), TEXT, Align::Left);
            if let Some(at) = DBM_X {
                let mut b = Buf::<12>::new();
                let _ = uwrite!(b, "{}{}", l.dbm, if HEADS.is_some() { "" } else { " dBm" });
                field(at, b.as_bytes(), SUB, Align::Right);
            }
            let (s, c) = word(l.state);
            // (the error has what the word leaves: "Left out" and "-10.12" side by side in large text)
            let x = STATE_X.0 + text4_width(s, &BODY);
            field((STATE_X.0, x - STATE_X.0), s, c, Align::Left);
            field((x, ERROR_X.0 + ERROR_X.1 - x), signed(l.error).as_bytes(), c, Align::Right);
        });
    }

    pub(super) fn render(this: Crystal, app: &mut App, lcd: &mut impl Panel) {
        let (h, n) = head(&app.check);
        let (y0, y1, base) = HEAD;
        if app.dirty(1, Mix::new().h(&h).h(&n).get()) {
            ferrite_ui::canvas::banded(lcd, 0, y0, W, y1 - y0, BG, |lcd| {
                let x = 8 + w::field(lcd, 8, W - 16, y0, y1, base, h.as_bytes(), const { &w::st(HEAD_F, TEXT, BG, Align::Left) });
                if n > 0 {
                    let mut b = Buf::<12>::new();
                    let _ = uwrite!(b, "{} good", n);
                    w::field(lcd, x + 8, W - 16 - x, y0, y1, base, b.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
                }
            });
        }
        let u = under(app);
        let (y0, y1, base) = UNDER;
        if app.dirty(2, Mix::new().h(&u).get()) {
            w::field(lcd, 8, W - 16, y0, y1, base, u.as_bytes(), const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
        }
        let pct = if app.check.running() { app.check.shown.percent } else { 101 };
        if app.dirty(3, pct as u32 + 1) {
            let (y, h) = BAR;
            if pct > 100 { lcd.fill(8, y, W - 16, h, BG) } else { w::progress(lcd, 8, y, W - 16, h, pct, BLUE) }
        }
        let n = app.check.shown.lines().len();
        if let Some((y0, y1, base)) = HEADS {
            let last: &[u8] = if app.check.shown.again { b"moved" } else { b"ppm" };
            if app.dirty(4, 1 + (n > 0) as u32 + 2 * app.check.shown.again as u32) {
                for ((x, wd), s, a) in [(FREQ_X, b"MHz".as_slice(), Align::Left), (DBM_X.unwrap_or_default(), b"dBm", Align::Right), (STATE_X, b"State", Align::Left), (ERROR_X, last, Align::Right)] {
                    w::field(lcd, x, wd, y0, y1, base, if n > 0 { s } else { b"" }, &w::st(&BODY, DIM, BG, a));
                }
            }
        }
        for i in 0..ROWS {
            let l = app.check.shown.lines().get(this.top as usize + i).copied();
            let m = Mix::new().h(&l.map(|l| (l.f, l.dbm, l.state as u8, l.error)));
            if app.dirty(5 + i, m.get()) {
                row(lcd, ROW_Y + i as i32 * ROW_H, l.as_ref());
            }
        }
        let t = note(app);
        app.help_txt(lcd, w::HINT_Y - HELP_H - 4, HELP_H, t, b"");
    }

    pub(super) fn scroll(this: Crystal, app: &mut App, d: i32) {
        let last = app.check.shown.lines().len().saturating_sub(ROWS) as i32;
        app.screen = Screen::Crystal(Crystal { top: (this.top as i32 + d).clamp(0, last) as u8, ..this });
    }

    pub(super) fn key(this: Crystal, app: &mut App, e: KeyEvent) {
        match (e.key, e.press) {
            (Key::Up, Press::Short | Press::Repeat) => scroll(this, app, -1),
            (Key::Down, Press::Short | Press::Repeat) => scroll(this, app, 1),
            (Key::Menu, Press::Short) if !app.check.running() => match better(app) {
                Some(t) => {
                    let by = t - app.trim.tenths;
                    app.screen = Screen::Crystal(Crystal::default());
                    set(app, t as i32);
                    start(app, Job::Again(by)); // (refused, it stays on the trim's page)
                }
                None => start(app, Job::Measure),
            },
            (Key::Exit, Press::Short) => {
                app.check.at = At::Off;
                app.screen = Screen::Crystal(Crystal::default());
            }
            _ => {}
        }
    }

    pub(super) fn hints(_: Crystal, app: &App) -> Hints {
        let more = app.check.shown.lines().len() > ROWS;
        match (app.check.running(), better(app).is_some(), more) {
            (true, _, false) => hints!("BACK" "Stop"),
            (true, _, true) => hints!(UD "Stations", "BACK" "Stop"),
            (_, true, false) => hints!("OK" "Set trim", "BACK" "Leave it"),
            (_, true, true) => hints!("OK" "Set trim", UD "List", "BACK" "Leave"),
            (_, false, false) => hints!("OK" "Again", "BACK" "Back"),
            (_, false, true) => hints!("OK" "Again", UD "Stations", "BACK" "Back"),
        }
    }
}
