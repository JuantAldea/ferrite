//! The clock's check: its state in the App, and its page: what it is doing, the error so far, how far it is, and its
//! stations or minutes; at the end the result, the trim that puts it right, and what to make of it. What these say is
//! each way's own, [`tetra`]'s or [`gps`]'s; where it stands, the keys and the trim are the same for both.

use super::super::activity::Mode;
use super::*;
use crate::text::Txt;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_core::tetra::State;
use ferrite_core::{gpsclock, tetra as stations};

/// Where the check is.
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

/// What the Radio task reports, by the way it measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Tetra(stations::Shown),
    Gps(gpsclock::Shown),
}

impl Shown {
    /// Before the job's first report.
    const fn start(job: Job) -> Shown {
        if let Job::Gps = job { Shown::Gps(gpsclock::Shown::START) } else { Shown::Tetra(job.shown()) }
    }

    /// The Radio task's report now, if it is of the same way.
    fn now(&self, live: &ModeLive) -> Option<Shown> {
        match (self, live) {
            (Shown::Tetra(_), ModeLive::Clock(s)) => Some(Shown::Tetra(*s)),
            (Shown::Gps(_), ModeLive::ClockGps(s)) => Some(Shown::Gps(*s)),
            _ => None,
        }
    }

    fn over(&self) -> bool {
        match self {
            Shown::Tetra(s) => s.end().is_some(),
            Shown::Gps(s) => s.end().is_some(),
        }
    }
}

/// The check as the App has it: kept after it ends, when the receiver is the slots' again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Check {
    pub at: At,
    pub shown: Shown,
    /// What the Radio task is asked for.
    pub job: Job,
}

impl Default for Check {
    fn default() -> Self {
        Check { at: At::Off, shown: Shown::start(Job::Off), job: Job::Off }
    }
}

impl Check {
    pub fn running(&self) -> bool {
        matches!(self.at, At::Starting | At::On)
    }

    pub fn by_gps(&self) -> bool {
        matches!(self.shown, Shown::Gps(_))
    }

    pub fn percent(&self) -> u8 {
        match &self.shown {
            Shown::Tetra(s) => s.percent,
            Shown::Gps(s) => s.percent,
        }
    }

    /// The trim changed: (part of) what TETRA measured was with another one. GPS doesn't see it.
    pub(super) fn trim_changed(&mut self) {
        if self.at != At::Off && !self.by_gps() {
            self.at = At::Stopped;
        }
    }
}

/// OK: the check from the start, or its stations again. The mode follows from the page being up
/// ([`App::reconcile_mode`]).
pub(super) fn start(app: &mut App, job: Job) {
    if app.low_power() {
        return app.lpm_refuse(); // PWR-24.4: nothing that keeps a receiver listening
    }
    if app.relay_refuses(Mode::Clock) {
        return;
    }
    app.check = Check { at: At::Starting, shown: Shown::start(job), job };
    app.screen = Screen::Crystal(Crystal { page: Page::Check, top: 0 });
}

/// Every tick, whatever screen is up: what the Radio task reports, until its end or until something else has the
/// receiver. From TETRA the display stays lit meanwhile, as a key would keep it; against GPS, which may wait long for a fix,
/// only auto power off does.
pub(crate) fn follow(app: &mut App, live: &LiveAll) {
    if !app.check.running() {
        return;
    }
    if app.radio.mode != Mode::Clock {
        app.check.at = At::Stopped;
        return;
    }
    app.awake = app.now;
    if !app.check.by_gps() {
        app.seen = app.now;
    }
    let Some(shown) = app.check.shown.now(&live.mode) else { return };
    let over = shown.over();
    if over && app.check.at != At::On {
        return; // the last one's end
    }
    app.check.shown = shown;
    app.check.at = if over { At::Done } else { At::On }; // (done, the reconciler stops the mode: normal receive again)
}

/// The trim the check asks for, if it isn't the one in use.
pub(crate) fn better(app: &App) -> Option<i16> {
    if app.check.at != At::Done {
        return None;
    }
    match &app.check.shown {
        Shown::Tetra(s) => tetra::better(s, app.trim.tenths),
        Shown::Gps(s) => gps::better(s, app.trim.tenths),
    }
}

// ---- what the page says ----

/// Hundredths of a ppm as "0.08".
fn hundredths<const N: usize>(b: &mut Buf<N>, n: i16) {
    let a = n.unsigned_abs();
    let _ = uwrite!(b, "{}.{}{}", a / 100, a / 10 % 10, a % 10);
}

/// "+0.08".
pub(crate) fn signed(n: i16) -> Buf<12> {
    let mut b = Buf::<12>::new();
    b.push(if n < 0 { b"-" } else { b"+" });
    hundredths(&mut b, n);
    b
}

/// "0.08 ppm fast": a clock's error.
pub(super) fn error(b: &mut Buf<32>, n: i16) {
    hundredths(b, n);
    b.push(if n < 0 { b" ppm slow" } else { b" ppm fast" });
}

/// "0.08 ppm fast, \u{b1}0.02".
pub(super) fn result(b: &mut Buf<32>, n: i16, sure: i16) {
    error(b, n);
    b.push(", \u{b1}".as_bytes());
    hundredths(b, sure);
}

/// The trim it asks for, if it isn't the one in use.
pub(super) fn ask(b: &mut Buf<32>, app: &App) {
    match better(app) {
        Some(t) => {
            let (new, old) = (text(t), text(app.trim.tenths));
            for p in [b"Trim ", new.as_bytes(), b" (", old.as_bytes(), b" now)"] {
                b.push(p);
            }
        }
        None => b.set(b"The trim is right"),
    }
}

/// The heading, and how many stations count so far, or the satellites in use while it waits for a fix.
pub(crate) fn head(app: &App) -> (Buf<32>, u8) {
    if app.check.at == At::Stopped {
        return (Buf::from(b"Stopped"), 0);
    }
    match &app.check.shown {
        Shown::Tetra(s) => tetra::head(s),
        Shown::Gps(s) => gps::head(app, s),
    }
}

/// The line under it: the error so far; at the end the trim it asks for, or why there is none.
pub(crate) fn under(app: &App) -> Buf<32> {
    if app.check.at == At::Stopped {
        return Buf::new();
    }
    match &app.check.shown {
        Shown::Tetra(s) => tetra::under(app, s),
        Shown::Gps(s) => gps::under(app, s),
    }
}

/// What to make of it, or do.
fn note(app: &App) -> Txt {
    match &app.check.shown {
        Shown::Tetra(s) => tetra::note(app, s),
        Shown::Gps(s) => gps::note(app, s),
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

// ---- the list ----

/// A text of the list: where it is (x, width) and at which end of that, and its colour.
pub(super) struct Cell {
    at: (i32, i32),
    right: bool,
    text: Buf<12>,
    c: u16,
}

pub(super) fn left(at: (i32, i32), s: &[u8], c: u16) -> Option<Cell> {
    Some(Cell { at, right: false, text: Buf::from(s), c })
}

pub(super) fn right(at: (i32, i32), s: &[u8], c: u16) -> Option<Cell> {
    Some(Cell { at, right: true, text: Buf::from(s), c })
}

/// A row, or the names over the columns.
pub(super) type Cells = [Option<Cell>; 4];

fn mix(cells: &Cells) -> u32 {
    cells.iter().flatten().fold(Mix::new(), |m, x| m.h(&x.text).h(&x.c)).get()
}

fn draw(lcd: &mut impl Panel, cells: &Cells, y0: i32, y1: i32, base: i32) {
    for x in cells.iter().flatten() {
        let a = if x.right { Align::Right } else { Align::Left };
        w::field(lcd, x.at.0, x.at.1, y0, y1, base, x.text.as_bytes(), &w::st(&BODY, x.c, BG, a));
    }
}

/// How many stations or minutes are listed.
fn listed(app: &App) -> usize {
    match &app.check.shown {
        Shown::Tetra(s) => s.lines().len(),
        Shown::Gps(s) => gps::listed(app, s),
    }
}

/// The names over the columns.
fn heads(app: &App) -> Cells {
    match &app.check.shown {
        Shown::Tetra(s) => tetra::heads(s),
        Shown::Gps(_) => gps::heads(),
    }
}

/// Station or minute `i`; nothing past the last.
fn row(app: &App, i: usize) -> Cells {
    match &app.check.shown {
        Shown::Tetra(s) => tetra::row(s, i),
        Shown::Gps(s) => gps::row(app, s, i),
    }
}

// ---- the page ----

pub(super) fn render(this: Crystal, app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, 2 + app.check.by_gps() as u8);
    draw_head(app, lcd);
    draw_bar(app, lcd);
    draw_list(this, app, lcd);
    let t = note(app);
    app.help_txt(lcd, w::HINT_Y - HELP_H - 4, HELP_H, t, b"");
}

/// The heading with its count, and the line under it.
fn draw_head(app: &mut App, lcd: &mut impl Panel) {
    let (h, n) = head(app);
    let of = if app.check.by_gps() { "sats" } else { "good" };
    let (y0, y1, base) = HEAD;
    if app.dirty(1, Mix::new().h(&h).h(&n).get()) {
        ferrite_ui::canvas::banded(lcd, 0, y0, W, y1 - y0, BG, |lcd| {
            let x = 8 + w::field(lcd, 8, W - 16, y0, y1, base, h.as_bytes(), const { &w::st(HEAD_F, TEXT, BG, Align::Left) });
            if n > 0 {
                let mut b = Buf::<12>::new();
                let _ = uwrite!(b, "{} {}", n, of);
                w::field(lcd, x + 8, W - 16 - x, y0, y1, base, b.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
            }
        });
    }
    let u = under(app);
    let (y0, y1, base) = UNDER;
    if app.dirty(2, Mix::new().h(&u).get()) {
        w::field(lcd, 8, W - 16, y0, y1, base, u.as_bytes(), const { &w::st(&BODY_B, AMBER, BG, Align::Left) });
    }
}

/// How far it is, while it runs.
fn draw_bar(app: &mut App, lcd: &mut impl Panel) {
    let pct = app.check.running().then(|| app.check.percent());
    if app.dirty(3, pct.map_or(1, |p| p as u32 + 2)) {
        let (y, h) = BAR;
        match pct {
            Some(p) => w::progress(lcd, 8, y, W - 16, h, p, BLUE),
            None => lcd.fill(8, y, W - 16, h, BG),
        }
    }
}

/// The stations or minutes from the first one shown, under their columns' names.
fn draw_list(this: Crystal, app: &mut App, lcd: &mut impl Panel) {
    if let Some((y0, y1, base)) = HEADS {
        let mut names = heads(app);
        if listed(app) == 0 {
            names.iter_mut().flatten().for_each(|x| x.text.clear());
        }
        if app.dirty(4, mix(&names)) {
            draw(lcd, &names, y0, y1, base);
        }
    }
    for i in 0..ROWS {
        let cells = row(app, this.top as usize + i);
        if app.dirty(5 + i, mix(&cells)) {
            let y = ROW_Y + i as i32 * ROW_H;
            ferrite_ui::canvas::banded(lcd, 0, y, W, ROW_H, BG, |lcd| draw(lcd, &cells, y, y + ROW_H, y + ROW_BASE));
        }
    }
}

pub(super) fn scroll(this: Crystal, app: &mut App, d: i32) {
    let last = listed(app).saturating_sub(ROWS) as i32;
    app.screen = Screen::Crystal(Crystal { top: (this.top as i32 + d).clamp(0, last) as u8, ..this });
}

pub(super) fn key(this: Crystal, app: &mut App, e: KeyEvent) {
    match (e.key, e.press) {
        (Key::Up, Press::Short | Press::Repeat) => scroll(this, app, -1),
        (Key::Down, Press::Short | Press::Repeat) => scroll(this, app, 1),
        (Key::Menu, Press::Short) if !app.check.running() => ok(app),
        (Key::Exit, Press::Short) => {
            app.check.at = At::Off;
            app.screen = Screen::Crystal(Crystal::default());
        }
        _ => {}
    }
}

/// OK once it is over: the trim it asks for set, or else the whole check again.
fn ok(app: &mut App) {
    let by_gps = app.check.by_gps();
    match better(app) {
        // (GPS would measure the same again: the page says what is left)
        Some(t) if by_gps => set(app, t as i32),
        Some(t) => {
            let by = t - app.trim.tenths;
            app.screen = Screen::Crystal(Crystal::default());
            set(app, t as i32);
            start(app, Job::Again(by)); // (refused, it stays on the trim's page)
        }
        None => start(app, if by_gps { Job::Gps } else { Job::Measure }),
    }
}

pub(super) fn hints(app: &App) -> Hints {
    let (gps, more) = (app.check.by_gps(), listed(app) > ROWS);
    match (app.check.running(), better(app).is_some(), more) {
        (true, _, false) => hints!("BACK" "Stop"),
        (true, _, true) if gps => hints!(UD "List", "BACK" "Stop"),
        (true, _, true) => hints!(UD "Stations", "BACK" "Stop"),
        (false, true, false) => hints!("OK" "Set trim", "BACK" "Leave it"),
        (false, true, true) => hints!("OK" "Set trim", UD "List", "BACK" "Leave"),
        (false, false, false) => hints!("OK" "Again", "BACK" "Back"),
        (false, false, true) if gps => hints!("OK" "Again", UD "List", "BACK" "Back"),
        (false, false, true) => hints!("OK" "Again", UD "Stations", "BACK" "Back"),
    }
}
