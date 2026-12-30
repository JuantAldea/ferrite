//! Sending from the sonde screen (MENU 0 4 9, #): only on PTT, only where a frame may go, at the slot's power, with the
//! callsign as the serial, and our position only once it is switched on. Against a radio and a DAC made up here.

use super::*;
use crate::data::{Fix, Pos};
use crate::sonde_tx::Do;
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::sonde::{tx_check, Send, TX_SLOT};
use ferrite_core::txplan::{emergency, Refusal, Region};
use ferrite_fuzzkit::Fuzz;
use std::vec;

/// A frame on the air: when it began, on what frequency, at what power, and what it says.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sent {
    at: u32,
    freq: Freq10,
    power: u8,
    frame: Send,
}

/// The sonde screen, and the Radio and DSP tasks as it sees them.
struct Rig {
    t: T,
    /// The plan for the next key-up; one under way, answered at this time; and what is keyed.
    plan: Option<(Freq10, bool)>,
    asked: Option<(u32, u8)>,
    keyed: Option<(Freq10, u8)>,
    /// When the frame going out ends.
    ends: Option<u32>,
    sent: Vec<Sent>,
    /// Frames cut short.
    cut: u32,
    key_ups: u32,
    /// The Radio task refuses for this; it never answers; the DSP task never does.
    refuse: Option<Refusal>,
    mute: bool,
    stuck: bool,
}

/// The callsign set.
fn call(t: &mut T, name: &str) {
    t.app.set.callsign.set(name.as_bytes());
}

impl Rig {
    /// On 432.500 MHz, with a callsign, ready to send.
    fn new() -> Rig {
        let mut t = T::ready();
        call(&mut t, "VE7GPL");
        t.s.sonde.clear();
        t.open(Dest::Sondes);
        t.app.sonde_tune(mhz(432) + 50_000).unwrap();
        t.wait(100);
        t.cmds();
        Rig { t, plan: None, asked: None, keyed: None, ends: None, sent: vec![], cut: 0, key_ups: 0, refuse: None, mute: false, stuck: false }
    }

    /// `ms` go by, in the UI task's turns.
    fn run(&mut self, ms: u32) {
        for _ in 0..ms.div_ceil(20) {
            self.t.t += 20;
            self.t.app.tick(self.t.t, &self.t.live, &self.t.s);
            let now = self.t.t;
            if self.t.app.sonde_tx.busy() {
                let done = self.ends.is_some_and(|e| now >= e) && !self.stuck;
                if done {
                    self.ends = None;
                }
                match self.t.app.sonde_tx_step(&self.t.s, &self.t.live, done) {
                    Do::Nothing => {}
                    Do::Play(frame) => {
                        let (freq, power) = self.keyed.expect("a frame into a radio that isn't keyed");
                        assert!(self.ends.is_none_or(|e| now >= e), "two frames at once");
                        self.sent.push(Sent { at: now, freq, power, frame });
                        self.ends = Some(now + 620);
                    }
                    Do::Stop => {
                        self.cut += self.ends.is_some_and(|e| e > now + 20) as u32;
                        self.ends = self.ends.map(|e| e.min(now + 20));
                    }
                }
            }
            for c in self.t.cmds() {
                match c {
                    RadioCmd::TxPlan { tx, extend, confirmed, .. } => {
                        assert!(!confirmed, "nobody confirmed a distress frequency");
                        self.plan = Some((tx, extend));
                    }
                    RadioCmd::TransmitData { slot, power, on: true } => {
                        assert_eq!((slot, self.keyed), (TX_SLOT, None));
                        let (f, extend) = self.plan.expect("a plan first");
                        assert_eq!(tx_check(f, self.t.app.set.tx_region(), extend), Ok(()), "keyed on {f}");
                        assert!(!emergency(f));
                        self.key_ups += 1;
                        self.asked = Some((now + 60, power));
                    }
                    RadioCmd::TransmitData { on: false, .. } => self.unkeyed(),
                    RadioCmd::Transmit { on: true, .. } => panic!("voice from the sonde screen"),
                    _ => {}
                }
            }
            if let Some((_, power)) = self.asked.filter(|a| now >= a.0 && !self.mute) {
                self.asked = None;
                match self.refuse {
                    Some(r) => self.refused(r),
                    None => {
                        self.keyed = self.plan.take().map(|p| (p.0, power));
                        (self.t.live.tx.keyed, self.t.live.tx.slot) = (true, TX_SLOT);
                    }
                }
            }
            assert!(self.t.app.mode_settled());
        }
        self.t.draw();
    }

    fn unkeyed(&mut self) {
        (self.asked, self.keyed) = (None, None);
        self.t.live.tx.keyed = false;
    }

    /// The Radio task refuses a key-up, or ends one.
    fn refused(&mut self, r: Refusal) {
        self.unkeyed();
        self.t.live.tx.refused = Some(r);
        self.t.live.tx.refusals = self.t.live.tx.refusals.wrapping_add(1);
    }

    fn ptt(&mut self, down: bool) {
        let t = &mut self.t;
        if down {
            t.app.key_down(Key::PTT, t.t, &t.s);
        } else {
            t.app.key_up(Key::PTT, t.t, &t.s);
        }
    }

    /// PTT held for `ms`, then a while without.
    fn press(&mut self, ms: u32) {
        self.ptt(true);
        self.run(ms);
        self.ptt(false);
        self.run(2_000);
    }

    /// Nothing on the air, and nothing on its way there.
    fn quiet(&self) -> bool {
        !self.t.app.sonde_tx.busy() && self.keyed.is_none() && self.asked.is_none() && !self.t.app.radio.data_keyed
    }

    fn line(&self) -> String {
        self.t.readback().into_iter().find(|l| l.starts_with("sonde ")).expect("the sonde screen")
    }
}

/// Nothing keys by itself, whatever page is up. A press sends one frame, holding PTT one a second; letting go ends it
/// after the frame going out, BACK, another screen and the timeout end it too, and each unkeys.
#[test]
fn sonde_tx_only_on_ptt() {
    let mut r = Rig::new();
    for k in [Key::Hash, Key::Menu, Key::Menu, Key::Right, Key::Left, Key::Exit] {
        r.t.tap(k);
        r.run(5_000);
    }
    assert_eq!((r.key_ups, r.sent.len()), (0, 0));

    r.press(60);
    assert_eq!((r.sent.len(), r.key_ups, r.cut), (1, 1, 0), "a short press: one whole frame");
    assert!(r.quiet());

    r.press(5_300);
    let s = r.sent.split_off(1);
    assert_eq!((s.len(), r.cut), (6, 0), "at 0, 1, 2, 3, 4 and 5 s");
    assert!(s.windows(2).all(|w| (980..=1_020).contains(&(w[1].at - w[0].at)) && w[1].frame.number == w[0].frame.number + 1), "{s:?}");
    assert!(r.quiet());
    let n = r.key_ups;
    r.run(60_000);
    assert_eq!(r.key_ups, n, "PTT is up");

    // BACK: the frame ends at once, and PTT still down sends no more; again BACK is the list's
    r.ptt(true);
    r.run(300);
    r.t.app.key_down(Key::Exit, r.t.t, &r.t.s);
    r.run(100);
    r.t.app.key_up(Key::Exit, r.t.t, &r.t.s);
    r.run(3_000);
    assert_eq!((r.cut, r.key_ups), (1, n + 1));
    assert!(r.quiet() && r.t.name() == "Sonde TX");
    r.ptt(false);
    r.t.tap(Key::Exit);
    assert_eq!(r.t.name(), "Sondes");

    // another screen over it, PTT still down
    r.ptt(true);
    r.run(300);
    r.t.app.go_home();
    r.run(3_000);
    assert_eq!((r.cut, r.key_ups), (2, n + 2));
    assert!(r.quiet());
    r.ptt(false);

    // the timeout (0 8 1), and PTT must come up before the next
    let mut r = Rig::new();
    r.t.app.set.tx_timeout = 1; // 30 s
    r.ptt(true);
    r.run(30_500);
    assert_eq!((r.sent.len(), r.cut), (30, 0));
    assert_eq!(r.t.toast(), "TX timeout / release PTT");
    assert!(r.quiet());
    r.run(30_000);
    assert_eq!(r.sent.len(), 30);
    r.ptt(false);
    r.press(60);
    assert_eq!(r.sent.len(), 31);
}

/// The distress frequencies stay shut with Extend TX on, however often PTT is pressed: no prompt, no second press.
#[test]
fn sonde_tx_never_on_distress() {
    let mut r = Rig::new();
    r.t.app.set.extend_tx = true;
    for f in [mhz(405) + 97_500, mhz(405) + 99_990, mhz(406)] {
        r.t.app.sonde_tune(f).unwrap();
        for _ in 0..4 {
            r.press(60);
            r.press(1_500);
        }
        assert_eq!(r.t.name(), "Sonde TX");
        r.t.shows("distress frequency");
    }
    assert_eq!(r.key_ups, 0);
    r.t.app.sonde_tune(mhz(405) + 97_000).unwrap();
    r.press(60);
    assert_eq!(r.sent.last().map(|s| s.freq), Some(mhz(405) + 97_000));
}

/// 400 to 406 MHz needs Extend TX and the page says so; an amateur band doesn't.
#[test]
fn sonde_tx_needs_extend_tx_there() {
    let mut r = Rig::new();
    r.t.app.sonde_tune(mhz(403)).unwrap();
    let beeps = r.t.app.refusal_beeps;
    r.press(60);
    assert_eq!((r.key_ups, r.t.app.refusal_beeps), (0, beeps.wrapping_add(1)));
    r.t.shows("Blocked needs Extend TX");
    r.t.shows("MENU 0 8 8 4");
    assert!(r.line().contains(r#"refused="needs Extend TX""#), "{}", r.line());
    r.t.app.set.extend_tx = true;
    r.press(60);
    assert_eq!((r.sent.len(), r.sent[0].freq), (1, mhz(403)));
    r.t.hides("Blocked");

    // the region decides which amateur frequencies there are, at the key-up as well as when typed
    r.t.app.sonde_tune(mhz(445)).unwrap();
    r.t.app.set_region(Some(Region::Uk), false);
    r.press(60);
    assert_eq!(r.sent.len(), 1);
    r.t.shows("outside your bands");
    assert!(r.t.app.sonde_tune(mhz(445)).is_err() && r.t.app.sonde_tune(mhz(146) + 50_000).is_err() && r.t.app.sonde_tune(mhz(28)).is_err());
}

/// Low, Mid and High go to the radio as MENU 2 has them, on 70 cm and in 400 to 406 MHz; a change while a frame is out
/// counts from the next. The page says the level, and when Dry TX keeps it off the air.
#[test]
fn sonde_tx_uses_the_slots_power() {
    let mut r = Rig::new();
    r.t.app.set.extend_tx = true;
    let set = |r: &mut Rig, p: u8| {
        let a = r.t.app.active as usize;
        r.t.app.slots[a].cfg.power = p;
        r.t.app.slots[a].vfo_mode = true;
    };
    for f in [mhz(432) + 50_000, mhz(403) + 50_000] {
        r.t.app.sonde_tune(f).unwrap();
        for (p, name) in [(0, "Low, slot A's"), (1, "Mid, slot A's"), (2, "High, slot A's")] {
            set(&mut r, p);
            r.press(60);
            let s = r.sent.last().unwrap();
            assert_eq!((s.freq, s.power), (f, p));
            r.t.shows(name);
        }
    }
    r.sent.clear();
    r.ptt(true);
    r.run(300);
    set(&mut r, 0);
    r.run(1_000);
    r.ptt(false);
    r.run(2_000);
    assert_eq!(r.sent.iter().map(|s| s.power).collect::<Vec<_>>(), [2, 0]);
    r.t.app.set_dry_tx(true);
    r.run(1_000);
    r.t.shows("Dry TX: no RF");
}

/// The callsign is the serial, without its SSID. None, or one that can't be a serial or looks like a real sonde's:
/// refused, the page saying why.
#[test]
fn sonde_tx_needs_a_callsign() {
    let mut r = Rig::new();
    for (name, why) in [("", "no callsign set"), ("T1250448", "callsign not usable"), ("VE7GPLXYZ", "callsign not usable"), ("VE", "callsign not usable"), ("-9", "callsign not usable")] {
        call(&mut r.t, name);
        r.press(60);
        r.t.shows(why);
        r.t.hides("Serial");
    }
    assert_eq!(r.key_ups, 0);
    for (name, serial) in [("VE7GPL", b"VE7GPL  "), ("ve7gpl-11", b"VE7GPL  "), ("2E0ABC", b"2E0ABC  ")] {
        call(&mut r.t, name);
        r.press(60);
        assert_eq!(&r.sent.last().unwrap().frame.serial, serial);
        r.t.shows(core::str::from_utf8(serial).unwrap().trim_end());
    }
    // gone between the key-up and the frame: unkeyed without one
    let n = r.sent.len();
    r.ptt(true);
    r.run(20);
    call(&mut r.t, "");
    r.ptt(false);
    r.run(3_000);
    assert!(r.sent.len() == n && r.quiet());
}

/// The position: off, and then nothing of it is in the frame, until OK on the Send page; the page shows what goes out.
/// The phone's only when it is to be sent, and a fixed one counts as a place.
#[test]
fn sonde_tx_position_is_opt_in() {
    let mut r = Rig::new();
    let fix = Fix { pos: Pos { lat: 454_215_300, lon: -756_972_000 }, three_d: true, alt_m: 70, speed_kmh: 36, heading: 90, hdop_x10: 9, used: 8, age_s: 0, utc_s: 0, phone: false, phone_send: false };
    let place_bytes = |s: &Send| {
        let mut f = s.air();
        urs41::whiten(&mut f);
        urs41::Frame::new(&f).unwrap().block(urs41::frame::id::GPS_POSITION).unwrap().to_vec()
    };
    r.t.s.fix.set(Some(fix));
    r.press(60);
    let s = r.sent[0].frame;
    assert_eq!(s.place, None);
    assert_eq!(place_bytes(&s), [0; 21]);
    r.t.shows("Position not sent");

    r.t.tap(Key::Menu);
    r.run(1_000);
    r.t.shows("45\u{b0}25.291");
    r.press(60);
    let s = r.sent[1].frame;
    let (at, moving, n) = s.place.expect("our place");
    assert_eq!((at.lat_e7, at.lon_e7, at.alt_m, moving.speed_cm_s, moving.course, n), (454_215_300, -756_972_000, 70, 1_000, 90, 8));
    assert_ne!(place_bytes(&s), [0; 21]);

    // the phone's, not to be sent; then to be; a fixed position; no position at all
    let phone = Fix { phone: true, used: 0, three_d: false, ..fix };
    for (f, sent) in [(Some(phone), false), (Some(Fix { phone_send: true, ..phone }), true), (Some(Fix { used: 0, age_s: crate::gpsdata::FIXED_AGE, ..fix }), true), (None, false)] {
        r.t.s.fix.set(f);
        r.press(60);
        let p = r.sent.last().unwrap().frame.place;
        assert_eq!(p.is_some(), sent);
        assert!(p.is_none_or(|p| p.2 >= 4), "few satellites are no fix to a receiver");
        if !sent {
            r.t.shows("not sent, no GPS fix");
        }
    }
    r.t.tap(Key::Menu);
    r.t.s.fix.set(Some(fix));
    r.press(60);
    assert_eq!(r.sent.last().unwrap().frame.place, None, "off again");
    assert!(!T::ready().app.sonde_tx.place, "and off at power-on");
}

/// # on the Send page: the same, said in the newest sondes' blocks, and back; the usual ones at power-on. A sonde of
/// them is on the list like any other.
#[test]
fn sonde_tx_newer_blocks() {
    let mut r = Rig::new();
    let fix = Fix { pos: Pos { lat: 454_215_300, lon: -756_972_000 }, three_d: true, alt_m: 70, speed_kmh: 36, heading: 90, hdop_x10: 9, used: 8, age_s: 0, utc_s: 0, phone: false, phone_send: false };
    r.t.s.fix.set(Some(fix));
    r.t.taps(&[Key::Hash, Key::Menu]);
    r.t.shows("Format usual");
    r.t.reads(r##"hints "PTT" "Send""##);
    for newer in [false, true, false] {
        assert!(r.line().contains(if newer { "position=1 newer=1" } else { "position=1 newer=0" }), "{}", r.line());
        r.t.shows(if newer { "Format newest sondes'" } else { "Format usual" });
        r.press(60);
        let s = r.sent.last().unwrap().frame;
        assert_eq!((s.newer, s.place.is_some()), (newer, true));
        let mut f = s.air();
        urs41::whiten(&mut f);
        let ids: Vec<u8> = urs41::Frame::new(&f).unwrap().blocks().map(|b| b.id).collect();
        assert_eq!(ids, if newer { vec![0x79, 0x7F, 0x82, 0x83, 0x76] } else { vec![0x79, 0x7A, 0x7C, 0x7D, 0x7B, 0x76] });
        r.t.s.sonde.clear();
        r.t.app.sonde_heard(&r.t.s, &mut f);
        let x = r.t.s.sonde.get(0).unwrap();
        assert!(x.serial() == b"VE7GPL" && x.placed() && x.lat.abs_diff(454_215_300) < 300 && x.alt_m.abs_diff(70) <= 3, "{x:?}");
        r.t.tap(Key::Hash);
        r.run(1_000);
    }
    assert!(!T::ready().app.sonde_tx.newer);
}

/// The Radio task refuses, or unkeys a frame under way (too hot, the battery): said on the page, and PTT held sends no
/// more. One that never answers, and a DSP task that never does, end unkeyed too.
#[test]
fn sonde_tx_the_radio_says_no() {
    let mut r = Rig::new();
    r.refuse = Some(Refusal::Hot);
    r.ptt(true);
    r.run(5_000);
    assert_eq!((r.key_ups, r.sent.len()), (1, 0));
    r.t.shows("Blocked transmitter cooling");
    assert!(r.quiet());
    r.ptt(false);
    r.refuse = None;
    r.press(60);
    assert_eq!(r.sent.len(), 1);
    r.t.hides("cooling");

    r.ptt(true);
    r.run(300);
    r.refused(Refusal::Battery);
    r.run(3_000);
    assert_eq!((r.sent.len(), r.cut), (2, 1));
    r.t.shows("battery low");
    assert!(r.quiet());
    r.ptt(false);

    r.mute = true;
    r.press(60);
    r.run(4_000);
    assert!(r.quiet() && r.sent.len() == 2);
    (r.mute, r.stuck) = (false, true);
    r.press(60);
    r.run(4_000);
    assert!(!r.t.app.sonde_tx.busy() && r.keyed.is_none() && r.sent.len() == 3);
}

/// An APRS frame or a picture under way: ours waits for it, and a short press isn't kept waiting for long.
#[test]
fn sonde_tx_waits_its_turn() {
    let mut r = Rig::new();
    r.t.app.radio.data_keyed = true;
    r.ptt(true);
    r.run(100);
    r.ptt(false);
    r.run(1_000);
    assert_eq!(r.key_ups, 0);
    r.t.app.radio.data_keyed = false;
    r.run(1_000);
    assert_eq!(r.sent.len(), 1);
    r.t.app.radio.data_keyed = true;
    r.press(60);
    r.run(3_000);
    r.t.app.radio.data_keyed = false;
    r.run(5_000);
    assert_eq!(r.sent.len(), 1);
}

/// What else presses PTT, and PTTs that mean something else: a remote's key-up is refused here, the lock with "All"
/// holds, a receive-only build and the battery refuse; with C the active APRS slot PTT still sends here.
#[test]
fn sonde_tx_other_ptts() {
    let mut r = Rig::new();
    let t = &mut r.t;
    assert_eq!(t.app.remote_key(0, crate::remote::BY_TERM, t.t, &t.s), Err("sondes: PTT on the radio"));
    r.run(2_000);
    assert_eq!(r.key_ups, 0);

    for (set, why) in [
        ((|t| t.app.radio.tx_built = false) as fn(&mut T), "receive-only build"),
        (|t| t.app.radio.batt_cut = true, "battery low"),
        (|t| t.tune(mhz(28) + 50_000), "the slot is on HF"),
    ] {
        let mut r = Rig::new();
        set(&mut r.t);
        r.ptt(true);
        assert_eq!(r.t.app.sonde_tx.refused.map(|x| r.t.app.sonde_why(x).0), Some(why));
        r.ptt(false);
        r.run(20);
        assert_eq!(r.key_ups, 0, "{why}");
    }
}

/// PTT on the list and on a sonde's page opens the Send page; # does without sending. Every row fits, whatever it says.
#[test]
fn sonde_tx_page() {
    let mut r = Rig::new();
    r.t.tap(Key::Hash);
    assert_eq!(r.t.name(), "Sonde TX");
    for x in ["432.500", "hold PTT to send", "VE7GPL", "Position not sent", "0 since power-on"] {
        r.t.shows(x);
    }
    r.t.reads(r#"hints "PTT" "Send""#);
    assert!(r.line().contains(r#"page="send""#) && r.line().contains("sending=0 sent=0 position=0 newer=0"), "{}", r.line());
    r.ptt(true);
    r.run(300);
    r.t.shows("on the air");
    r.t.shows("Sending no. 1");
    r.t.shows("1 since power-on");
    r.t.reads(r#"hints "BACK" "Stop""#);
    r.ptt(false);
    r.run(2_000);
    r.t.shows("1 since power-on");
    r.t.tap(Key::Right);
    assert_eq!(r.t.app.sonde_freq(), mhz(432) + 51_000);
    r.t.taps(&[Key::Digit(4), Key::Digit(3), Key::Digit(3), Key::Menu]);
    assert_eq!((r.t.name(), r.t.app.sonde_freq()), ("Sonde TX", mhz(433)));
    r.t.tap(Key::Exit);
    assert_eq!(r.t.name(), "Sondes");

    // everything it can say, at its longest
    call(&mut r.t, "VE7GPLXY");
    r.t.app.sonde_tx.sent = u16::MAX;
    r.t.app.sonde_tx.place = true;
    r.t.tap(Key::Hash);
    let all = [Refusal::OutOfBand, Refusal::Emergency, Refusal::NoCallsign, Refusal::RelayMismatch, Refusal::Hot, Refusal::NotCalibrated, Refusal::Locked, Refusal::PttAtBoot, Refusal::Cable, Refusal::RxOnlyBuild, Refusal::Broadcast];
    for coord in 0..4 {
        r.t.app.set.coord_fmt = coord;
        for f in [mhz(432) + 51_250, mhz(403)] {
            r.t.app.sonde_tune(f).unwrap();
            for x in all {
                r.t.app.sonde_tx.refused = Some(x);
                r.run(1_000);
                let (why, what) = r.t.app.sonde_why(x);
                assert!(ferrite_ui::widgets::toast_fits(b"Not sent:", why.as_bytes(), false) || ferrite_ui::widgets::toast_fits(b"Not sent", why.as_bytes(), false), "{why}");
                if f != mhz(403) {
                    r.t.shows(why);
                    r.t.shows(what);
                }
            }
        }
    }
}

/// PTT, keys, screens, settings and a radio that refuses, in any order: never keyed where a frame may not go (the rig
/// checks each key-up), never two frames at once; and with PTT up everything is off the air within seconds.
#[test]
fn fuzz_sonde_tx() {
    const KEYS: [Key; 9] = [Key::Menu, Key::Exit, Key::Hash, Key::Left, Key::Right, Key::Up, Key::Digit(4), Key::Digit(0), Key::Star];
    Fuzz::new("sonde sending", 0x5000_0410, 60).slow_ms(20_000).run(
        |r| {
            let n = r.range(4, 120);
            r.bytes(n)
        },
        |b| {
            let mut r = Rig::new();
            for &[op, v] in b.as_chunks::<2>().0 {
                match op % 10 {
                    // (while a frequency is typed PTT is the slot's voice, as on every other screen)
                    0 | 1 if matches!(r.t.screen(), Screen::Entry(_)) => {}
                    0 | 1 => r.ptt(true),
                    2 => r.ptt(false),
                    3 | 4 => r.run(v as u32 * 20),
                    5 => {
                        let k = KEYS[v as usize % KEYS.len()];
                        r.t.app.key_down(k, r.t.t, &r.t.s);
                        r.run(100);
                        r.t.app.key_up(k, r.t.t, &r.t.s);
                    }
                    6 => {
                        r.t.app.set.extend_tx = v & 1 != 0;
                        r.t.app.set_region(Region::ALL.get(v as usize >> 1).copied(), false);
                    }
                    7 => {
                        let f = [mhz(403), mhz(405) + 97_500, mhz(406), mhz(432) + 50_000, mhz(445), mhz(420) + 50_000, mhz(145)][v as usize % 7];
                        let _ = r.t.app.sonde_tune(f);
                    }
                    8 => (r.refuse, r.mute, r.stuck) = ((v & 3 == 1).then_some(Refusal::Hot), v & 12 == 4, v & 48 == 16),
                    _ if r.t.live.tx.keyed => r.refused(Refusal::Battery),
                    _ => call(&mut r.t, if v & 1 != 0 { "VE7GPL" } else { "" }),
                }
                if !matches!(r.t.screen(), Screen::Sonde(_) | Screen::Entry(_)) {
                    r.run(200);
                    r.t.app.open(Dest::Sondes);
                }
            }
            r.ptt(false);
            (r.refuse, r.mute, r.stuck) = (None, false, false);
            r.run(6_000);
            assert!(r.quiet(), "still sending with PTT up");
        },
    );
}
