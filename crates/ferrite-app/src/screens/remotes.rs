//! Remotes (MENU 0 2 7): fixed-code RF remotes (OOK) with DIP switches, sent by the radio.
//!
//! The list: ten places; OK (or its digit) opens one, an empty one on its switches; # names one, * deletes one (asked
//! first). A remote's page: ◄►, the knob or 1 and 2 pick its button, as they lie side by side, and PTT sends it on the
//! remote's own frequency; the active slot isn't touched. A press sends the packets set with *, here or with the
//! switches (0-99, kept with the remote) however long PTT is held; with 0 it sends until PTT is let go or 0 8 1's time
//! is up. Leaving the page ends either ([`App::code_on`]). ▲▼ set the power it is sent at, kept with it. OK there opens
//! the switches: 0 and 1 set the one marked and go on to the next, as they are read off the remote.
//!
//! How many switches and buttons there are, and what is sent, come from the remote's type
//! ([`ferrite_core::remotes::KINDS`]). There is one, so nothing asks for it yet: a second one needs a choice here when a
//! remote is added.
//!
//! PTT transmits a slot from the list and the switches, as from any screen (KEY-7). The PC's PTT (LINK-20) never sends
//! a remote's code (`App::remote_key`).

use super::shared::*;
use super::transmit;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Op, Remote, REMOTES};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::screens::geometry::dtmf::*;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, RadioCmd};
use ferrite_core::remotes::{Kind, KINDS, PACKETS};
use ferrite_core::txplan::{self, Refusal};
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const LIST: u8 = 0;
const SEND: u8 = 1;
const EDIT: u8 = 2;

/// The Radio task answers a code within this long of its last packet (the key-up, a packet's end, the unkey: about
/// 0.3 s).
const ANSWER_MS: u32 = 2000;

/// A code asked for and not answered yet.
#[derive(Clone, Copy)]
pub struct Asked {
    at: u32,
    /// Its last packet is out by then.
    due: u32,
    /// The Radio task's counts at the press: codes sent, refusals.
    sent: u8,
    refusals: u8,
    button: u8,
    /// Sent for as long as PTT is held.
    hold: bool,
    /// Told to end: PTT let go, the time up, or the page left.
    ended: bool,
}

impl Asked {
    fn time_up(&self, app: &App) -> bool {
        self.hold && app.now.wrapping_sub(self.at) >= app.set.tx_timeout_s() * 1000
    }

    /// The code goes on: the page it was sent from is still up and, for one sent while PTT is held, a PTT still is.
    fn goes_on(&self, app: &App) -> bool {
        let held = app.local_ptt & !app.ptt_cut != 0 && !self.time_up(app);
        !self.ended && matches!(app.screen, Screen::Remotes(s) if s.sends()) && (held || !self.hold)
    }
}

impl App {
    /// A remote's code may go on being sent: read by the Radio task while it sends, as it takes no command then. False
    /// ends it with the packet under way.
    pub fn code_on(&self) -> bool {
        self.radio.code.is_some_and(|a| a.goes_on(self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Remotes {
    page: u8,
    /// The list's selection: the remote open.
    pub cur: u8,
    button: u8,
    /// The switch marked on the switches' page.
    at: u8,
    /// The type of the remote open.
    kind: u8,
    /// Its power (0 Low, 1 Mid, 2 High).
    power: u8,
    /// The packets a press sends (0: while PTT is held).
    packets: u8,
    /// The switches as shown: as stored, or as they are being set.
    switches: u32,
}

impl Remotes {
    pub fn new() -> Self {
        Remotes { page: LIST, cur: 0, button: 0, at: 0, kind: 0, power: 0, packets: PACKETS, switches: 0 }
    }

    /// The open remote's type (the store gives none this firmware doesn't know).
    fn kind(self) -> &'static Kind {
        KINDS.get(self.kind as usize).unwrap_or(&KINDS[0])
    }

    /// PTT here sends a button's code, not a slot.
    pub(crate) fn sends(self) -> bool {
        self.page == SEND
    }

    /// Remote `cur` open: on its page, or on its switches when the place is empty.
    fn open_at(self, cur: u8, store: &impl ChannelStore) -> Self {
        match store.data().remote(cur) {
            Some(r) => Remotes { page: SEND, cur, button: 0, at: 0, kind: r.kind, power: r.power, packets: r.packets, switches: r.switches },
            None => Remotes { page: EDIT, cur, button: 0, at: 0, kind: 0, power: 0, packets: PACKETS, switches: 0 },
        }
    }

    fn step(&mut self, d: i32) {
        let k = self.kind();
        let go = |v: u8, n: u8| (v as i32 + d).rem_euclid(n as i32) as u8;
        match self.page {
            LIST => self.cur = go(self.cur, REMOTES),
            SEND => self.button = go(self.button, k.buttons()),
            _ => self.at = go(self.at, k.switches),
        }
    }

    /// ▲▼ step the power to its ends, hold 2 round, as it steps TX power on home (KEY-11): kept at once.
    fn step_power(&mut self, app: &mut App, key: Key, store: &impl ChannelStore) {
        let power = match key {
            Key::Down => self.power.saturating_sub(1),
            Key::Up => (self.power + 1).min(2),
            _ => (self.power + 1) % 3,
        };
        let r = store.data().remote(self.cur).filter(|_| power != self.power);
        if r.is_some_and(|r| keep(app, store, self.cur, Remote { power, ..r })) {
            self.power = power;
        }
    }

    /// OK on the switches: kept as set, and back to the remote's page; still on the switches when they couldn't be.
    fn save(&mut self, app: &mut App, store: &impl ChannelStore) {
        let stored = store.data().remote(self.cur);
        let r = Remote { kind: self.kind, power: self.power, packets: self.packets, name: stored.unwrap_or_default().name, switches: self.switches };
        if stored == Some(r) || keep(app, store, self.cur, r) {
            self.page = SEND;
        }
    }

    fn label(self, store: &impl ChannelStore, b: &mut Buf<16>) {
        b.clear();
        match store.data().remote(self.cur) {
            Some(r) if !r.name.is_empty() => b.push(r.name.as_bytes()),
            _ => {
                let _ = uwrite!(b, "Remote {}", self.cur + 1);
            }
        }
    }
}

/// A stored remote's switches as text, switch 1 first.
fn text(r: &Remote, b: &mut Buf<16>) {
    b.clear();
    for i in 0..KINDS.get(r.kind as usize).map_or(0, |k| k.switches) {
        b.push(if r.switches >> i & 1 != 0 { b"1" } else { b"0" });
    }
}

/// Remote `i` kept as `r`; false when it couldn't be, which the screen says.
fn keep(app: &mut App, store: &impl ChannelStore, i: u8, r: Remote) -> bool {
    let kept = store.data().request(Op::Remote(i, Some(r)));
    if !kept {
        app.toast_t(b"Remotes", txt!("not saved: try again"));
    }
    kept
}

/// The packets of remote `i` were typed ([`super::text::TextFor::RemotePackets`]), and the page they were asked on is
/// back: kept at once from the remote's page, with the switches' OK from theirs.
pub(crate) fn packets_set(app: &mut App, i: u8, packets: u8, store: &impl ChannelStore) {
    let Screen::Remotes(s) = app.screen else { return };
    if s.cur != i {
        return;
    }
    if s.page == SEND {
        let r = store.data().remote(i).filter(|r| r.packets != packets);
        if r.is_some_and(|r| !keep(app, store, i, Remote { packets, ..r })) {
            return;
        }
    }
    app.screen = Screen::Remotes(Remotes { packets, ..s });
}

/// Why a code can't be sent on `freq` now: the transmit checks a data key-up has (TX-17: the Radio task makes them
/// again).
fn refusal(app: &App, freq: Freq10) -> Option<Refusal> {
    if let Some(r) = transmit::person_refusal(app) {
        Some(r)
    } else if app.radio.keyed.is_some() {
        Some(Refusal::InProgress)
    } else if !app.radio.tx_built {
        Some(Refusal::RxOnlyBuild)
    } else if app.radio.batt_cut {
        Some(Refusal::Battery)
    } else if app.radio.mode == super::activity::Mode::Xb {
        Some(Refusal::Crossband)
    } else {
        txplan::check(freq, app.set.tx_region(), app.set.extend_tx).err()
    }
}

/// PTT on a remote's page: the checks ([`refusal`]), then the code, asked for once a press. The broadcast stops for it
/// as for any key-up (TX-24.1); [`tick`] lets it back.
fn send(app: &mut App, s: Remotes) {
    if app.qmenu.is_some() || app.remote_tx_refused() || app.radio.code.is_some() {
        return;
    }
    let (region, freq) = (app.set.tx_region(), s.kind().freq);
    if let Some(r) = refusal(app, freq) {
        app.beep_refused();
        return transmit::not_sent(app, b"Code", transmit::short(r).as_bytes());
    }
    let frame_us = s.kind().code(s.switches, s.button).map_or(0, |c| c.frame_us());
    let ms = frame_us * s.kind().frames as u32 / 1000 * s.packets as u32;
    app.radio.code = Some(Asked {
        at: app.now,
        due: app.now.wrapping_add(ms),
        sent: app.radio.codes_seen,
        refusals: app.radio.refusals_seen,
        button: s.button,
        hold: s.packets == 0,
        ended: false,
    });
    transmit::data_begin(app);
    let region = txplan::Region::ALL.iter().position(|&r| r == region).unwrap_or(0) as u8;
    app.out.push(RadioCmd::TxPlan { tx: freq, region, extend: app.set.extend_tx, confirmed: false });
    let [a, b, ..] = s.switches.to_le_bytes();
    app.out.push(RadioCmd::RemoteCode { slot: app.active, kind: s.kind, button: s.button, power: s.power, packets: s.packets, switches: [a, b] });
}

/// Every tick, whatever screen is up: a code's end, and the Radio task's answer to it.
pub(crate) fn tick(app: &mut App, live: &LiveAll) {
    if let Some(mut a) = app.radio.code {
        if live.tx.codes_sent != a.sent && a.time_up(app) {
            // as a voice transmission's (TX-30)
            app.show_toast(b"TX timeout", b"release PTT", false);
            app.timeout_beep = app.now.wrapping_add(400).max(1);
        } else if live.tx.codes_sent != a.sent {
            let mut b = Buf::<16>::new();
            let _ = uwrite!(b, "Button {}", a.button + 1);
            app.show_toast(b.as_bytes(), b"sent", false);
        } else if let Some(r) = transmit::data_refused(&live.tx, a.refusals) {
            transmit::not_sent(app, b"Code", transmit::short(r).as_bytes());
        } else if !a.ended && (a.hold || !a.goes_on(app)) {
            (a.due, a.ended) = (app.now, !a.goes_on(app));
            app.radio.code = Some(a);
            return;
        } else if app.now.wrapping_sub(a.due) as i32 >= ANSWER_MS as i32 {
            transmit::not_sent(app, b"Code", b"no answer");
        } else {
            return;
        }
        app.radio.code = None;
        app.radio.data_keyed = false;
        app.reconcile_mode();
    }
    app.radio.codes_seen = live.tx.codes_sent;
}

/// After a delete was confirmed ([`super::confirm::Ask::DeleteRemote`]): the list, on the same place.
pub(crate) fn after_delete(s: Remotes) -> Remotes {
    Remotes { page: LIST, ..s }
}

impl View for Remotes {
    fn name(self) -> &'static str {
        match self.page {
            LIST => "Remotes",
            SEND => "Remote",
            _ => "Switches",
        }
    }

    /// A remote's page stays up, ready to send.
    fn timeout(self) -> Option<u32> {
        (self.page != SEND).then_some(MENU_TIMEOUT_MS)
    }

    /// ◄► pick the button on a remote's page and the switch on the switches'; the knob on the list (KEY-19).
    fn own_arrows(self) -> bool {
        self.page != LIST
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let mut s = self;
        s.step(d);
        app.screen = Screen::Remotes(s);
    }

    fn ptt(self, app: &mut App, down: bool) {
        if !down {
            return; // the code was asked for at the press; `tick` sees a held one's release
        }
        if self.page == SEND {
            send(app, self);
        } else {
            super::nav::transmit(app); // KEY-7: as from any screen
        }
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let mut s = self;
        let stored = store.data().remote(s.cur);
        match (e.key, e.press) {
            // the buttons and the switches lie side by side
            (Key::Left, Short | Repeat) if s.page != LIST => s.step(-1),
            (Key::Right, Short | Repeat) if s.page != LIST => s.step(1),
            (Key::Up | Key::Down, Short) | (Key::Digit(2), Long) if s.page == SEND => s.step_power(app, e.key, store),
            (Key::Up, Short | Repeat) if s.page != SEND => s.step(-1),
            (Key::Down, Short | Repeat) if s.page != SEND => s.step(1),
            (Key::Digit(d), Short) => match s.page {
                // a digit opens its row (MENU-5), 0 the tenth
                LIST => s = s.open_at(if d == 0 { 9 } else { d - 1 }, store),
                SEND if (1..=s.kind().buttons()).contains(&d) => s.button = d - 1,
                EDIT if d <= 1 => {
                    s.switches = s.switches & !(1 << s.at) | (d as u32) << s.at;
                    s.at = (s.at + 1).min(s.kind().switches - 1);
                }
                _ => return,
            },
            (Key::Menu, Short) => match s.page {
                LIST => s = s.open_at(s.cur, store),
                SEND => (s.page, s.at) = (EDIT, 0),
                _ => s.save(app, store),
            },
            (Key::Hash, Short) if s.page != EDIT => {
                if stored.is_none() {
                    return app.toast_t(b"Empty", txt!("set its switches first"));
                }
                return super::text::open(app, super::text::TextFor::RemoteName(s.cur), store);
            }
            (Key::Star, Short) if s.page == EDIT || s.page == SEND && stored.is_some() => {
                return super::text::open(app, super::text::TextFor::RemotePackets(s.cur), store);
            }
            (Key::Star, Short) if s.page == LIST && stored.is_some() => {
                return super::confirm::ask(app, super::confirm::Ask::DeleteRemote(s.cur));
            }
            (Key::Exit, Short) => match (s.page, stored) {
                (LIST, _) => return app.back(),
                (EDIT, Some(r)) => (s.page, s.packets, s.switches) = (SEND, r.packets, r.switches), // as they were
                _ => s.page = LIST,
            },
            _ => return,
        }
        app.screen = Screen::Remotes(s);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, self.page);
        match self.page {
            LIST => self.draw_list(app, lcd, cx),
            SEND => self.draw_remote(app, lcd, cx),
            _ => self.draw_switches(app, lcd, cx),
        }
    }

    fn hints(self, _: &App) -> Hints {
        match self.page {
            LIST => hints!("OK" "Open", "#" "Name", "*" "Delete"),
            SEND => hints!("*" "Packets", UD "Power", "OK" "Switches"),
            _ => hints!("0 1" "Set", "*" "Packets", "OK" "Save"),
        }
    }
}

/// The help line's top on a remote's page and the switches'.
const HELP_Y: i32 = w::HINT_Y - HELP_H - 4;

/// The pages, drawn.
impl Remotes {
    fn draw_list(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let data = cx.store.data();
        let mut r = Buf::<16>::new();
        let _ = uwrite!(r, "{} of {}", (0..REMOTES).filter(|&i| data.remote(i).is_some()).count(), REMOTES);
        app.list_head(lcd, b"Remotes", r.as_bytes());
        let top = self.cur.saturating_sub(super::lists::ROWS1 as u8 - 1);
        for k in 0..super::lists::ROWS1 as u8 {
            let i = top + k;
            let stored = data.remote(i);
            let mut name = Buf::<16>::new();
            let _ = uwrite!(name, "{} ", i + 1);
            let mut v = Buf::<16>::from(b"-");
            if let Some(m) = stored {
                name.push(m.name.as_bytes());
                text(&m, &mut v);
            }
            app.row1(lcd, k as usize, name.as_bytes(), v.as_bytes(), false, i == self.cur, stored.is_none());
        }
        app.help_txt(lcd, MEM_HELP.0, MEM_HELP.1, txt!("OK opens one; # names it; * deletes it.", rm08 = "Push: open, # name, * delete"), b"MENU 0 2 7");
    }

    /// A remote's page: its buttons, and what a press sends.
    fn draw_remote(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let mut name = Buf::<16>::new();
        self.label(cx.store, &mut name);
        app.list_head(lcd, name.as_bytes(), w::freq3(self.kind().freq).as_bytes());
        self.boxes(app, lcd);
        let mut t = Buf::<32>::new();
        let sending = app.radio.code.is_some();
        let power = crate::aprs::POWERS[self.power as usize % 3];
        let _ = match self.packets {
            _ if sending => uwrite!(t, "Sending"),
            0 => uwrite!(t, "{} power, while held", power),
            1 => uwrite!(t, "{} power, 1 packet", power),
            n => uwrite!(t, "{} power, {} packets", power, n),
        };
        if app.dirty(R_LINE, Mix::new().h(&t).get()) {
            w::field(lcd, 8, W - 16, SLOT_Y, SLOT_Y + BODY_LINE + 1, SLOT_Y + BODY_ASC + 1, t.as_bytes(), &w::st(&BODY, if sending { RED } else { SUB }, BG, Align::Center));
        }
        // (the wide screen has no room for them here)
        if H > W {
            self.bank(app, lcd, SLOT_Y + BODY_LINE + 10, None);
        }
        app.help_txt(lcd, HELP_Y, HELP_H, txt!("PTT sends it. # names it."), b"MENU 0 2 7");
    }

    /// The switches' page, as they are typed.
    fn draw_switches(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let mut name = Buf::<16>::new();
        self.label(cx.store, &mut name);
        let mut n = Buf::<16>::new();
        let _ = uwrite!(n, "{} of {}", self.at + 1, self.kind().switches);
        app.list_head(lcd, name.as_bytes(), n.as_bytes());
        self.bank(app, lcd, BOX_Y + 8, Some(self.at));
        let mut t = Buf::<32>::new();
        let _ = match self.packets {
            0 => uwrite!(t, "Sends while PTT held"),
            1 => uwrite!(t, "1 packet a press"),
            n => uwrite!(t, "{} packets a press", n),
        };
        // (the wide screen has no room for it)
        if H > W && app.dirty(R_LINE, Mix::new().h(&t).get()) {
            let y = BOX_Y + 2 * BODY_LINE + 44;
            w::field(lcd, 8, W - 16, y, y + BODY_LINE + 1, y + BODY_ASC + 1, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
        }
        app.help_txt(lcd, HELP_Y, HELP_H, txt!("Type 0 or 1 for each switch, as set in the remote."), b"MENU 0 2 7");
    }

    /// The buttons side by side, the one PTT sends filled.
    fn boxes(self, app: &mut App, lcd: &mut impl Panel) {
        let buttons = self.kind().buttons();
        if !app.dirty(R_NOTE, Mix::new().n(self.button as u32).n(buttons as u32).get()) {
            return;
        }
        ferrite_ui::canvas::banded(lcd, 8, BOX_Y, W - 16, 60, BG, move |lcd| {
            let bw = (W - 8 - 8 * buttons as i32) / buttons as i32;
            for i in 0..buttons {
                let x = 8 + i as i32 * (bw + 8);
                let mut t = Buf::<16>::new();
                let _ = uwrite!(t, "Button {}", i + 1);
                let (fg, bg) = if i == self.button { (BLUE_FG, BLUE) } else { (TEXT, BG) };
                if i == self.button {
                    lcd.fill_r(x, BOX_Y, bw, 60, 4, BLUE);
                } else {
                    lcd.frame_r(x, BOX_Y, bw, 60, 4, LINE);
                }
                w::field(lcd, x + 4, bw - 8, BOX_Y + 14, BOX_Y + 46, BOX_Y + 30 + BODY_MID, t.as_bytes(), &w::st(&BODY, fg, bg, Align::Center));
            }
        });
    }

    /// The switches in a row from `y`, each under its number, a 1 filled; `mark`: the one being set.
    fn bank(self, app: &mut App, lcd: &mut impl Panel, y: i32, mark: Option<u8>) {
        let n = self.kind().switches;
        if !app.dirty(R_INFO, Mix::new().n(self.switches).n(n as u32).n(mark.map_or(0xFF, |m| m as u32)).get()) {
            return;
        }
        let cell = (W - 16) / n as i32;
        let left = (W - cell * n as i32) / 2;
        const TOP: i32 = BODY_LINE + 4;
        const BOX: i32 = BODY_LINE + 10;
        ferrite_ui::canvas::banded(lcd, left, y, cell * n as i32, TOP + BOX + 6, BG, move |lcd| {
            for i in 0..n {
                let x = left + i as i32 * cell;
                let (on, marked) = (self.switches >> i & 1 != 0, mark == Some(i));
                let mut n = Buf::<16>::new();
                let _ = uwrite!(n, "{}", i + 1);
                w::field(lcd, x, cell, y, y + BODY_LINE, y + BODY_ASC, n.as_bytes(), &w::st(&BODY, if marked { TEXT } else { DIM }, BG, Align::Center));
                let (bx, by, bw) = (x + 2, y + TOP, cell - 4);
                if on {
                    lcd.fill_r(bx, by, bw, BOX, 3, BLUE);
                } else {
                    lcd.frame_r(bx, by, bw, BOX, 3, LINE);
                }
                let (fg, bg) = if on { (BLUE_FG, BLUE) } else { (TEXT, BG) };
                w::field(lcd, bx + 3, bw - 6, by + 4, by + BOX - 4, by + 5 + BODY_ASC, if on { b"1" } else { b"0" }, &w::st(&BODY, fg, bg, Align::Center));
                if marked {
                    lcd.fill(bx, by + BOX + 2, bw, 3, TEXT);
                }
            }
        });
    }
}
