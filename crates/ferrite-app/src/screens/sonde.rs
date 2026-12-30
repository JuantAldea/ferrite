//! Radiosondes (MENU 0 4 9): the sondes heard, in the order they were first heard, with each one's distance, height and
//! the way to it; one sonde's page; and the page that sends (#, or PTT on any of them: [`crate::sonde_tx`]). While it is
//! open the radio listens on the header's frequency ([`crate::sonde`]); SIDE2 on the list scans for sondes
//! ([`crate::sonde_scan`]).
//!
//! What can't be known is said, never guessed: a sonde without a GPS fix, encrypted, or of a kind that gives its
//! position some other way has no place, or its last one, marked as old.

use super::entry::{Entry, EntryFor, FreqSet};
use super::gps::{alt_u, speed_u};
use super::lists::*;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Fix, Pos};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_core::sat::look::Observer;
use ferrite_core::sonde::{ago, Place, Seen, Sonde};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A sonde sends every second: not heard for this long, it is out of range or down.
const LOST_S: u32 = 30;
/// A height is news as the highest only when it is this much over the height now, metres.
const FELL_M: i32 = 100;
/// Climbing or falling slower than this, it is neither, cm/s.
const STILL_CM_S: u16 = 50;
/// The most rows a sonde's page has.
const ROWS: usize = 12;
/// The row whose value [`marks`] gives and blocks show.
const TEN: &[u8] = b"Last 10 s";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    List,
    /// The one selected.
    Sonde,
    /// What our own frames say, and whether they can go.
    Send,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SondeScr {
    pub cur: Cursor,
    pub page: Page,
}

crate::screens::shared::mix_enum!(Page);
crate::screens::shared::mix_fields!(SondeScr { cur, page });

pub fn open(app: &mut App) -> Screen {
    app.sonde_open();
    Screen::Sonde(SondeScr { cur: Cursor::default(), page: Page::List })
}

const ALL: fn(u16) -> bool = |_| true;

fn count(st: &impl ChannelStore) -> u16 {
    st.data().sonde().map_or(0, |l| l.len())
}

/// What the radio does, for the header (short: Ferrite XL's has room for 21 characters, the frequency's nine in them).
fn listening(app: &App, live: &LiveAll) -> &'static [u8] {
    if app.radio.sonde_scan.is_some() {
        return b"scanning";
    }
    match live.mode {
        ModeLive::Sonde { freq, open, .. } if freq == app.sonde_freq() => {
            if open { b"receiving" } else { b"listening" }
        }
        _ => b"off",
    }
}

/// A scan goes over the whole band just now, on no frequency.
fn sweeping(app: &App) -> bool {
    app.radio.sonde_scan.is_some_and(|s| s.sweeping())
}

/// Where it was last.
fn pos_of(s: &Sonde) -> Pos {
    Pos { lat: s.lat, lon: s.lon }
}

/// Why there is no place.
fn lacks(p: Place) -> &'static str {
    match p {
        Place::NoFix => "no GPS fix",
        Place::Encrypted => "encrypted",
        Place::Unreadable => "not readable",
        Place::Unknown | Place::Known => "not heard yet",
    }
}

/// "+5.2 m/s", "-17.1 ft/s".
fn climb(cm_s: i16, units: u8, b: &mut Buf<40>) {
    let (tenths, unit) = if units == 1 { (cm_s.unsigned_abs() as u32 * 1000 / 3048, "ft/s") } else { (cm_s.unsigned_abs() as u32 / 10, "m/s") };
    let _ = uwrite!(b, "{}{}.{} {}", if cm_s < 0 { "-" } else { "+" }, tenths / 10, tenths % 10, unit);
}

/// How high we are, when that is known: by a 3D fix, or as entered with the fixed position (0 m is also what it is without
/// one). A stand-in fix has no height of its own (GPS-3).
fn our_height(app: &App, here: Fix) -> Option<i32> {
    match app.set.fixed_alt {
        _ if here.three_d => Some(here.alt_m),
        set if here.age_s == crate::gpsdata::FIXED_AGE && set != 0 => Some(set as i32),
        _ => None,
    }
}

/// From here to it: "23.4 km 312°, 31° up"; without the angle while our own height isn't known.
fn way(app: &App, s: &Sonde, here: Fix, b: &mut Buf<40>) {
    let (m, deg) = dist_bearing(here.pos, pos_of(s));
    let mut d = Buf::<12>::new();
    dist_text(m, app.set.units, &mut d);
    let _ = uwrite!(b, "{} {}\u{b0}", Txt(d.as_bytes()), deg);
    if let Some(h) = our_height(app, here) {
        let el = Observer::new(here.pos.lat, here.pos.lon, h).look_at(s.lat, s.lon, s.alt_m).el;
        let el = (el + if el < 0.0 { -0.5 } else { 0.5 }) as i32;
        let _ = uwrite!(b, ", {}\u{b0} {}", el.unsigned_abs(), if el < 0 { "down" } else { "up" });
    }
}

/// What came of it in each of the last ten seconds, the oldest first: `#` read, `x` not readable, `.` nothing.
pub(crate) fn marks(s: &Sonde, now_ms: u32, b: &mut Buf<40>) {
    for came in s.last_ten(now_ms) {
        b.push(match came {
            Seen::Read => b"#",
            Seen::Unreadable => b"x",
            Seen::Nothing => b".",
        });
    }
}

/// A label, its text and the text's colour.
type Row = (&'static [u8], Buf<40>, u16);

/// A page's rows, the ones that matter most first: a screen too short for them all leaves out the last.
struct Rows {
    rows: [Row; ROWS],
    n: usize,
}

impl Rows {
    fn new() -> Self {
        Rows { rows: [(b"", Buf::new(), TEXT); ROWS], n: 0 }
    }

    /// One more, its text written by `f`.
    fn add(&mut self, label: &'static [u8], c: u16, f: &mut dyn FnMut(&mut Buf<40>)) {
        let row = &mut self.rows[self.n];
        (row.0, row.2) = (label, c);
        f(&mut row.1);
        self.n += 1;
    }

    fn text(&mut self, label: &'static [u8], c: u16, text: &[u8]) {
        self.add(label, c, &mut |b| b.set(text));
    }

    fn list(&self) -> &[Row] {
        &self.rows[..self.n]
    }
}

/// A sonde's page.
#[inline(never)]
fn rows_of(app: &App, s: &Sonde, model: &[u8], here: Option<Fix>) -> Rows {
    let mut rows = Rows::new();
    if s.placed() {
        place_rows(app, s, here, &mut rows);
    } else {
        rows.text(b"Position", AMBER, lacks(s.place).as_bytes());
    }
    heard_rows(app, s, &mut rows);
    weather_rows(s, &mut rows);
    if !model.is_empty() {
        rows.text(b"Model", TEXT, model);
    }
    rows
}

/// Where it is and how it moves: its place now, or an old one, in amber, and why there is none now.
fn place_rows(app: &App, s: &Sonde, here: Option<Fix>, rows: &mut Rows) {
    let units = app.set.units;
    let fresh = s.place == Place::Known;
    let c = if fresh { TEXT } else { AMBER };
    match here {
        Some(h) => rows.add(b"From you", c, &mut |b| way(app, s, h, b)),
        None => rows.text(b"From you", SUB, b"No GPS fix here"),
    }
    rows.add(b"Altitude", c, &mut |b| {
        alt_u(s.alt_m, units, b);
        if fresh {
            b.push(b", ");
            climb(s.climb, units, b);
        }
    });
    if s.top_m > s.alt_m.saturating_add(FELL_M) {
        rows.add(b"Highest", TEXT, &mut |b| alt_u(s.top_m, units, b));
    }
    if fresh {
        rows.add(b"Speed", TEXT, &mut |b| {
            speed_u(((s.speed as u32 * 36 + 500) / 1000) as u16, units, b);
            let _ = uwrite!(b, " {}", compass_name(s.course));
        });
    }
    rows.add(b"Position", c, &mut |b| {
        let mut p = Buf::<32>::new();
        pos_text(pos_of(s), app.set.coord_fmt, &mut p);
        b.set(p.as_bytes());
    });
    if !fresh {
        rows.add(b"Now", AMBER, &mut |b| {
            let mut t = Buf::<12>::new();
            age_text(ago(app.now / 1000, s.place_s), &mut t);
            let _ = uwrite!(b, "{} for {}", lacks(s.place), Txt(t.as_bytes()));
        });
    }
}

/// When it was heard: how long ago, and the last ten seconds. In large text there isn't room for both: these while anything
/// came in them, then how long ago it was.
fn heard_rows(app: &App, s: &Sonde, rows: &mut Rows) {
    let lately = s.last_ten(app.now).iter().any(|c| *c != Seen::Nothing);
    if !ferrite_ui::fonts::LARGE || !lately {
        let age = ago(app.now / 1000, s.at_s);
        rows.add(b"Heard", if age >= LOST_S { AMBER } else { TEXT }, &mut |b| {
            let mut t = Buf::<12>::new();
            age_text(age, &mut t);
            let _ = uwrite!(b, "{} ago, no. {}", Txt(t.as_bytes()), s.number);
        });
    }
    if !ferrite_ui::fonts::LARGE || lately {
        rows.add(TEN, TEXT, &mut |b| marks(s, app.now, b));
    }
}

/// What its sensors say, each once it is known. In large text on one row: "-52.4 °C, 38%".
fn weather_rows(s: &Sonde, rows: &mut Rows) {
    let (own_row, beside) = if ferrite_ui::fonts::LARGE { (None, s.humidity()) } else { (s.humidity(), None) };
    if let Some(t) = s.temperature() {
        rows.add(if beside.is_some() { b"Air" } else { b"Air temp" }, TEXT, &mut |b| {
            let _ = uwrite!(b, "{}{}.{} \u{b0}C", if t < 0 { "-" } else { "" }, t.unsigned_abs() / 10, t.unsigned_abs() % 10);
            if let Some(h) = beside {
                let _ = uwrite!(b, ", {}%", h);
            }
        });
    }
    if let Some(h) = own_row {
        rows.add(b"Humidity", TEXT, &mut |b| {
            let _ = uwrite!(b, "{}%", h);
        });
    }
    if let Some(p) = s.pressure() {
        rows.add(b"Pressure", TEXT, &mut |b| {
            let _ = uwrite!(b, "{}.{} hPa", p / 10, p % 10);
        });
    }
}

/// The Send page's rows: what happens now, then what a frame says.
#[inline(never)]
fn send_rows(app: &App, here: Option<Fix>) -> Rows {
    let mut rows = Rows::new();
    let tx = &app.sonde_tx;
    let mut b = Buf::<40>::new();
    if tx.busy() {
        let _ = uwrite!(b, "Sending no. {}", tx.number());
        rows.text(b"Now", RED, b.as_bytes());
    } else if let Some(r) = app.sonde_refusal().or(tx.refused) {
        let (why, what) = app.sonde_why(r);
        rows.text(b"Blocked", AMBER, why.as_bytes());
        rows.text(b"To send", AMBER, what.as_bytes());
    } else {
        rows.text(b"Now", TEXT, b"hold PTT to send");
    }
    if let Some(s) = app.sonde_serial() {
        rows.text(b"Serial", TEXT, s.trim_ascii_end());
    }
    let a = app.active();
    let level = ferrite_core::txcal::band_power(app.sonde_freq(), app.slot(a).cfg().power);
    b.clear();
    let _ = uwrite!(b, "{}, slot {}'s", ["Low", "Mid", "High"][level as usize % 3], (b'A' + a) as char);
    if app.dry_tx() {
        b.set(super::transmit::DRY_NOTE);
    }
    rows.text(b"Power", TEXT, b.as_bytes());
    match here {
        _ if !tx.place => rows.text(b"Position", TEXT, b"not sent"),
        None => rows.text(b"Position", AMBER, b"not sent, no GPS fix"),
        Some(f) => {
            let mut p = Buf::<32>::new();
            pos_text(f.pos, app.set.coord_fmt, &mut p);
            rows.text(b"Position", TEXT, p.as_bytes());
        }
    }
    rows.text(b"Format", TEXT, if tx.newer { b"newest sondes'" } else { b"usual" });
    rows.text(b"Time", TEXT, if app.sat_now().is_some() { b"sent" } else { b"not sent, not known" });
    b.clear();
    let _ = uwrite!(b, "{} since power-on", tx.sent);
    rows.text(b"Sent", TEXT, b.as_bytes());
    rows
}

/// A page's rows, as many as the screen has room for.
fn draw_rows(app: &mut App, lcd: &mut impl Panel, rows: &[Row]) {
    let (mut y, mut drawn) = (LIST_Y, 0);
    for (i, (label, v, c)) in rows.iter().enumerate() {
        let h = w::kv_h(&w::KV_DETAIL, v.as_bytes(), 0);
        if y + h > w::HINT_Y - 2 {
            break;
        }
        if *label == TEN {
            if app.dirty(R_ROW + i, Mix::new().h(label).h(&v.as_bytes()).h(&y).get()) {
                w::kv_blocks(lcd, y, h, &w::KV_DETAIL, label, v.as_bytes(), app.cue());
            }
            y += h;
        } else {
            y = app.kv(lcd, i, y, 0, &w::KV_DETAIL, label, v.as_bytes(), *c, false);
        }
        drawn = i + 1;
    }
    // rows that end higher than last time clear what the old ones left below
    let was = app.drawn.table_end as i32;
    if was > y {
        lcd.fill(0, y, W, was - y, BG);
    }
    app.drawn.table_end = y as i16;
    app.forget(R_ROW + drawn, ROWS - drawn);
}

impl SondeScr {
    fn render_list(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let n = count(cx.store);
        let here = cx.store.data().fix();
        let now_s = app.now / 1000;
        let mut f = Buf::<16>::new();
        if sweeping(app) {
            f.set(b"400-406");
        } else {
            mhz_text(app.sonde_freq(), &mut f);
        }
        app.list_head(lcd, f.as_bytes(), listening(app, cx.live));
        let rows = self.cur.rows(n, ROWS2, &ALL, |row, i| {
            let Some(s) = cx.store.data().sonde().and_then(|l| l.get(i)) else { return };
            let age_s = ago(now_s, s.at_s);
            let (mut age, mut sub, mut dist) = (Buf::<12>::new(), Buf::<40>::new(), Buf::<12>::new());
            age_text(age_s, &mut age);
            let mut arrow = Some(None);
            if s.placed() {
                arrow = here.map(|h| {
                    let (m, deg) = dist_bearing(h.pos, pos_of(&s));
                    dist_text(m, app.set.units, &mut dist);
                    Some(deg)
                });
            }
            if s.placed() && s.place == Place::Known {
                alt_u(s.alt_m, app.set.units, &mut sub);
                if s.climb.unsigned_abs() >= STILL_CM_S {
                    sub.push(if s.climb < 0 { b", down" } else { b", up" });
                }
            } else {
                sub.set(lacks(s.place).as_bytes()); // (its page has the last height)
            }
            let r = Row2 {
                title: s.serial(),
                big: true,
                right: dist.as_bytes(),
                arrow,
                sub: sub.as_bytes(),
                sub_right: age.as_bytes(),
                sub_c: if s.place != Place::Known || age_s >= LOST_S { AMBER } else { 0 },
                selected: i == self.cur.sel,
                ..Row2::default()
            };
            app.row2(lcd, row, &r);
        });
        app.rows_end(lcd, rows, ROWS2, ROW2_H);
        app.list_cue(lcd, self.cur, n, ROWS2, ROW2_H, rows, &ALL);
        if n == 0 {
            let what = if app.radio.sonde_scan.is_some() { "Scanning 400-406 MHz" } else { "They send on 400-406 MHz" };
            let (why, what) = app.sonde_deaf().unwrap_or(("No sondes heard yet", what));
            app.empty(lcd, why.as_bytes(), what.as_bytes());
        }
    }

    fn render_page(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let Some((s, model)) = cx.store.data().sonde().and_then(|l| l.get(self.cur.sel).map(|s| (s, l.model(&s)))) else {
            return app.empty(lcd, b"No such sonde", b"The list changed");
        };
        let mut f = Buf::<16>::new();
        mhz_text(s.freq, &mut f);
        app.list_head(lcd, s.serial(), f.as_bytes());
        let rows = rows_of(app, &s, model.as_bytes(), cx.store.data().fix());
        draw_rows(app, lcd, rows.list());
    }

    fn render_send(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let mut f = Buf::<16>::new();
        mhz_text(app.sonde_freq(), &mut f);
        app.list_head(lcd, f.as_bytes(), if app.sonde_tx.out() { b"on the air" } else { b"send" });
        let rows = send_rows(app, app.sonde_place(cx.store));
        draw_rows(app, lcd, rows.list());
    }
}

impl View for SondeScr {
    fn name(self) -> &'static str {
        match self.page {
            Page::List => "Sondes",
            Page::Sonde => "Sonde",
            Page::Send => "Sonde TX",
        }
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, st: &impl ChannelStore) {
        use Press::*;
        let to = |app: &mut App, page| app.screen = Screen::Sonde(SondeScr { page, ..self });
        // what goes by the screen's frequency has it back from a scan first
        if matches!(
            (e.key, e.press, self.page),
            (Key::Digit(_) | Key::Left | Key::Right, Short, Page::List) | (Key::Hash, Short, Page::List | Page::Sonde)
        ) {
            app.sonde_scan_stop();
        }
        match (e.key, e.press, self.page) {
            (Key::Exit, Short, Page::Send) if app.sonde_tx.busy() => app.sonde_stop(),
            (Key::Exit, Short, Page::List) => app.back(),
            (Key::Exit, Short, _) => to(app, Page::List),
            (Key::Menu, Short, Page::Send) => app.sonde_tx.place = !app.sonde_tx.place,
            (Key::Menu, Short, Page::List) if self.cur.sel < count(st) => to(app, Page::Sonde),
            (Key::Side(2), Short, Page::List) => app.sonde_scan_toggle(),
            (Key::Hash, Short, Page::List | Page::Sonde) => to(app, Page::Send),
            (Key::Hash, Short, Page::Send) => app.sonde_tx.newer = !app.sonde_tx.newer,
            (Key::Left | Key::Right, Short | Repeat, Page::Sonde) => self.knob(app, if e.key == Key::Left { -1 } else { 1 }, st),
            (Key::Left | Key::Right, Short | Repeat, _) => app.sonde_step(e.key == Key::Right),
            (Key::Digit(d), Short, Page::List | Page::Send) => app.open_screen(Screen::Entry(Entry::new(EntryFor::Setting(FreqSet::Sonde), Some(d)))),
            (Key::Up | Key::Down, Short | Repeat, _) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, st),
            _ => {}
        }
    }

    /// PTT sends from any of the pages, on the one that shows what goes out.
    fn ptt(self, app: &mut App, down: bool) {
        if down {
            app.sonde_scan_stop(); // never on a frequency the scan was on
            app.screen = Screen::Sonde(SondeScr { page: Page::Send, ..self });
            app.sonde_ptt(true);
        } // (its release: `App::ptt_released`, whatever screen is up by then)
    }

    fn knob(self, app: &mut App, d: i32, st: &impl ChannelStore) {
        if self.page != Page::Send {
            let cur = self.cur.step(d, count(st), ROWS2, &ALL);
            app.screen = Screen::Sonde(SondeScr { cur, ..self });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        // each sonde its own page; the list keeps one as it moves
        if app.page(lcd, (self.page, if self.page == Page::Sonde { self.cur.sel } else { 0 })) {
            app.drawn.table_end = 0;
        }
        // every age on it moves by the second
        let ver = cx.store.data().sonde().map_or(0, |l| l.version());
        let tx = &app.sonde_tx;
        let sending = (self.page == Page::Send).then(|| (tx.busy(), (tx.out(), tx.number(), tx.sent), (tx.place, tx.newer), app.sonde_refusal().or(tx.refused).map(|r| app.sonde_why(r))));
        if !app.gate((self, ver, app.now / 1000, cx.store.data().fix(), app.sonde_freq(), (sweeping(app), listening(app, cx.live)), (app.sonde_deaf().is_some(), sending))) {
            return;
        }
        match self.page {
            Page::List => self.render_list(app, lcd, cx),
            Page::Sonde => self.render_page(app, lcd, cx),
            Page::Send => self.render_send(app, lcd, cx),
        }
    }

    fn hints(self, app: &App) -> Hints {
        match self.page {
            Page::List if app.radio.sonde_scan.is_some() => hints!("OK" "Open", "#" "Send", "SIDE2" "Stop"),
            Page::List => hints!("OK" "Open", "#" "Send", "SIDE2" "Scan"),
            Page::Sonde => hints!(LR "Prev/next", "BACK" "List"),
            Page::Send if app.sonde_tx.busy() => hints!("BACK" "Stop"),
            Page::Send => hints!("PTT" "Send", "OK" "Position", "#" "Format"),
        }
    }
}
