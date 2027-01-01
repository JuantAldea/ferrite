//! Crystal trim (MENU 0 9 9 4; CAL-12, CAL-17, CAL-18): the knob, ▲▼ and #, its limits, what the Radio task is told
//! and when, and what the store keeps; and its check (OK): what to measure by, and from TETRA ([`gps`]: against GPS) the
//! stations' list, the result, the trim it sets, and every way it ends without one.

pub(super) mod gps;

use super::*;
use super::super::crystal::check::{self, better, At};
use super::super::crystal::{Crystal, Page};
use crate::data::{Data, Op};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::model::GPS_CLOCK;
use ferrite_core::msg::{ModeLive, RadioCmd};
use ferrite_core::tetra::{Do, Job, Phase, Run, Shown, State, Stop};
use ferrite_ui::text::Buf;

fn open() -> T {
    let mut t = T::ready();
    t.open(Dest::CrystalTrim);
    assert_eq!(t.name(), "Crystal trim");
    t.cmds();
    t
}

/// What the Radio task was told since the last look.
fn told(t: &mut T) -> Vec<i16> {
    t.cmds().iter().filter_map(|c| if let RadioCmd::CrystalTrim(k) = c { Some(*k) } else { None }).collect()
}

fn line(t: &T) -> String {
    t.readback().into_iter().find(|l| l.starts_with("crystal ")).unwrap_or_else(|| panic!("no crystal line in {}", t.ui()))
}

/// 0.0 until it is set, and then nothing is ever sent. The knob is 0.1 ppm a click, ▲▼ 1 ppm, # 0 again; each change
/// goes to the Radio task once, and the store has it.
#[test]
fn knob_keys_and_zero() {
    let mut t = open();
    t.shows("0.0");
    t.shows("ppm");
    t.wait(500);
    assert_eq!(told(&mut t), [], "no trim: the Radio task hears nothing");
    t.knob(-1);
    t.shows("-0.1");
    assert_eq!(told(&mut t), [-4]);
    t.tap(Key::Down);
    t.shows("-1.1");
    t.knob(-7);
    t.shows("-1.8");
    assert_eq!(told(&mut t).last(), Some(&-78));
    assert!(line(&t).contains(r#"ppm="-1.8" units=-78"#), "{}", line(&t));
    t.wait(100);
    assert_eq!(t.s.crystal_trim(), -18, "kept");
    t.tap(Key::Up);
    t.tap(Key::Up);
    t.shows("0.2");
    t.tap(Key::Hash);
    t.shows("0.0");
    assert_eq!(told(&mut t).last(), Some(&0));
    t.tap(Key::Hash);
    t.wait(100);
    assert_eq!(told(&mut t), [], "0 already: nothing to tell");
    assert_eq!(t.s.crystal_trim(), 0);
    t.tap(Key::Exit);
    assert_ne!(t.name(), "Crystal trim");
}

/// CAL-18: a level stops at its ends, 20.0 ppm either way.
#[test]
fn stops_at_twenty() {
    let mut t = open();
    t.knob(120);
    t.knob(120);
    t.shows("20.0");
    assert_eq!(told(&mut t).last(), Some(&871));
    t.tap(Key::Up);
    t.knob(1);
    t.shows("20.0");
    assert_eq!(told(&mut t), [], "at its end: nothing changes");
    for _ in 0..45 {
        t.tap(Key::Down);
    }
    t.shows("-20.0");
    assert_eq!(told(&mut t).last(), Some(&-871));
}

/// Under the value: how far it moves the active slot, with its sign.
#[test]
fn shows_what_it_does_to_the_slot() {
    let mut t = open();
    let f = t.app.slot(t.app.active).freq();
    t.knob(10);
    let hz = ferrite_core::xtrim::hz(f, 10);
    assert!(hz > 0);
    t.shows(&std::format!("+{hz} Hz"));
    t.knob(-20);
    t.shows(&std::format!(": -{hz} Hz"));
    t.knob(10);
    t.shows(": 0 Hz");
}

/// At power-on the Radio task gets the trim the store kept, once, without the screen; a reset takes it away.
#[test]
fn from_the_store_at_power_on_and_gone_with_a_reset() {
    let mut t = T::ready();
    t.cmds();
    t.s.set_crystal_trim(-18);
    t.wait(100);
    assert_eq!(told(&mut t), [-78]);
    t.wait(1000);
    assert_eq!(told(&mut t), [], "once");
    assert_eq!(t.s.crystal_trim(), -18, "and not written back as another");
    assert!(t.s.request(Op::Wipe));
    t.wait(100);
    assert_eq!(told(&mut t), [0]);
}

/// The menu row shows it, with the changed dot; the settings' own reset leaves it (it isn't one of them, CAL-17).
#[test]
fn menu_row() {
    let mut t = open();
    let mut b = Buf::<24>::new();
    let row = |t: &T, b: &mut Buf<24>| crate::screens::groups::wired(&t.app, &t.dev, &[9, 9, 4], b);
    assert_eq!((row(&t, &mut b), b.as_bytes()), (Some(false), b"0.0 ppm".as_slice()));
    t.knob(-18);
    b.clear();
    assert_eq!((row(&t, &mut b), b.as_bytes()), (Some(true), b"-1.8 ppm".as_slice()));
    crate::screens::confirm::reset_settings(&mut t.app);
    t.wait(100);
    assert_eq!(t.s.crystal_trim(), -18);
}

/// What to measure by: a list as any other, with digits; it opens on the first this radio has, and BACK is the trim again.
/// The RM-08 can't by GPS: greyed, and it says so.
#[test]
fn gps_or_tetra() {
    let mut t = open();
    t.tap(Key::Menu);
    for s in ["Measure by", "GPS", "TETRA"] {
        t.shows(s);
    }
    let first = !GPS_CLOCK as u8;
    assert_eq!((page(&t), clock(&mut t)), (Crystal { page: Page::From, top: first }, std::vec![]));
    t.shows(if GPS_CLOCK { "Under open sky" } else { "Needs 6 TETRA" });
    t.knob(1);
    assert_eq!(page(&t).top, 1 - first);
    t.tap(Key::Down);
    assert_eq!(page(&t).top, first, "it wraps");
    t.tap(Key::Up);
    assert_eq!(page(&t).top, 1 - first);
    t.tap(Key::Exit);
    assert_eq!((page(&t).page, clock(&mut t)), (Page::Trim, std::vec![]));
    if !GPS_CLOCK {
        t.tap(Key::Menu);
        t.shows("RT-950 only");
        t.tap(Key::Digit(1));
        assert_eq!((clock(&mut t), page(&t).page, t.toast()), (std::vec![], Page::From, "GPS / RT-950 only".into()));
        t.tap(Key::Menu);
        assert_eq!((clock(&mut t), page(&t)), (std::vec![], Crystal { page: Page::From, top: 0 }));
    }
}

// ---- its check ----

/// Made-up stations, `n` of them (two in the second band), heard by a clock `ppm` fast: as the Radio task runs it.
struct Air {
    run: Run,
    /// As of its last reading.
    shown: Shown,
    f: Freq10,
    ms: u32,
    n: u32,
    ppm: f32,
}

impl Air {
    fn new(n: u32, ppm: f32) -> Air {
        Air { run: Run::new(2), shown: Shown::START, f: 0, ms: 0, n, ppm }
    }

    /// The same stations again, after a trim of so many tenths that moved the clock by `ppm`.
    fn again(&self, tenths: i16, ppm: f32) -> Air {
        let run = Run::job(2, Job::Again(tenths), &self.run.kept().unwrap()).unwrap();
        Air { run, shown: Shown::AGAIN, ms: self.ms, ppm: self.ppm + ppm, ..*self }
    }

    fn level(&self) -> f32 {
        let at = |k: u32| if k < self.n - self.n.min(2) { mhz(392) + k * 50_000 } else { mhz(426) + k * 50_000 };
        let khz = |f: Freq10| ((self.f as f64 - f as f64) as f32 / 100.0 + f as f32 / 100.0 * self.ppm * 1e-6).abs();
        let near = (0..self.n).map(at).map(khz).fold(99.0, f32::min);
        const FALL: [(f32, f32); 7] = [(0.0, 0.0), (5.0, 0.5), (10.0, 5.0), (12.0, 8.0), (14.0, 13.0), (16.0, 22.0), (20.0, 40.0)];
        let down = FALL.windows(2).find(|w| near <= w[1].0).map_or(58.0, |w| w[0].1 + (w[1].1 - w[0].1) * (near - w[0].0) / (w[1].0 - w[0].0));
        // (a little noise, or the chip's half-dB steps would hide a small error)
        -60.0 - down + (self.ms.wrapping_mul(0x9E37_79B9) >> 16) as f32 / 65_536.0 - 0.5
    }

    /// One 10 ms tick: true at the end.
    fn tick(&mut self) -> bool {
        self.ms += 10;
        match self.run.tick(self.ms, ((self.level() + 160.0) * 2.0).round() as u16) {
            Do::Tune { f, .. } => self.f = f,
            Do::Wait => return false,
            Do::End => {}
        }
        self.shown = self.run.shown();
        self.shown.end().is_some()
    }

    /// Until `done` or its end.
    fn until(&mut self, done: impl Fn(&Shown) -> bool) -> Shown {
        while !self.tick() && !done(&self.shown) {
            assert!(self.ms < 300_000, "it never ends");
        }
        self.shown
    }

    fn end(&mut self) -> Shown {
        self.until(|_| false)
    }
}

/// What the radio reports half way (`loud`: with stations, one of each state), for the walk through every screen.
pub(super) fn shown(loud: bool) -> Shown {
    if loud { Air::new(12, -9.99).until(|s| s.percent > 90) } else { Shown::START }
}

fn clock(t: &mut T) -> Vec<Job> {
    t.cmds().iter().filter_map(|c| if let RadioCmd::Clock(job) = c { Some(*job) } else { None }).collect()
}

/// The stations as the check's page has them.
fn stations(t: &T) -> Shown {
    let check::Shown::Tetra(s) = t.app.check.shown else { panic!("by GPS") };
    s
}

/// A station's frequency as its row has it.
fn freq(s: &Shown, row: usize) -> String {
    let f = s.lines()[row].f;
    std::format!("{}.{:04}", f / 100_000, f % 100_000 / 10)
}

fn page(t: &T) -> Crystal {
    let Screen::Crystal(c) = t.screen() else { panic!("{}", t.name()) };
    c
}

/// OK on the trim's page, and the second row.
fn by_tetra(t: &mut T) {
    t.tap(Key::Menu);
    t.shows("Measure by");
    t.tap(Key::Digit(2));
}

/// The check started from the trim's page, and the radio's first report.
fn checking() -> T {
    checking_from(0)
}

/// ... with a trim in use.
fn checking_from(tenths: i16) -> T {
    let mut t = open();
    t.s.set_crystal_trim(tenths);
    t.wait(100);
    t.cmds();
    by_tetra(&mut t);
    assert_eq!(clock(&mut t), [Job::Measure]);
    report(&mut t, Shown::START);
    t.shows("Looking: ");
    t.reads("\"BACK\" \"Stop\"");
    assert!(t.app.auto_tx_paused(), "beacons wait");
    t
}

fn report(t: &mut T, s: Shown) {
    t.live.mode = ModeLive::Clock(s);
    t.wait(100);
}

/// A whole check: the list fills in, the result has two decimals, and the trim it asks for is that rounded to a tenth;
/// only OK sets it. The radio is the slots' again as soon as it ends.
#[test]
fn a_whole_check() {
    let mut t = checking();
    let mut air = Air::new(9, 1.84);
    report(&mut t, air.until(|s| s.percent > 80));
    t.shows("Round ");
    t.shows(&freq(&stations(&t), 0));
    t.shows("Good");
    t.shows("So far 1.");
    assert_eq!(clock(&mut t), [], "it goes on");
    let end = air.end();
    let Some(Ok(a)) = end.end() else { panic!("{end:?}") };
    assert!((a.error - 184).abs() <= 5, "{a:?}");
    report(&mut t, end);
    assert_eq!(clock(&mut t), [Job::Off], "the receiver given back at the end");
    t.shows(&std::format!("{}.{:02} ppm fast, \u{b1}0.", a.error / 100, a.error % 100));
    t.shows("Trim -1.8 (0.0 now)");
    t.live.mode = ModeLive::Off;
    t.wait(15 * 60 * 1000);
    t.shows(&freq(&end, 0)); // the list stays
    assert_eq!((told(&mut t), t.s.crystal_trim()), (std::vec![], 0), "nothing set by itself");
    let l = t.readback();
    assert!(l.iter().any(|l| l.starts_with(r#"check by="TETRA" on=0 percent=100"#)) && l.iter().filter(|l| l.starts_with("station freq=")).count() == 9, "{l:?}");
    t.tap(Key::Menu); // (dark by now: it only wakes the screen)
    assert_eq!(told(&mut t), []);
    t.tap(Key::Menu);
    let c = t.cmds();
    let (trim, again) = (c.iter().position(|c| *c == RadioCmd::CrystalTrim(-78)), c.iter().position(|c| *c == RadioCmd::Clock(Job::Again(-18))));
    assert!(trim.is_some() && trim < again, "the trim, then the same stations again: {c:?}");
    t.wait(100);
    assert_eq!(t.s.crystal_trim(), -18);
    t.shows("Trim set");
    t.shows("Same stations again");

    // whether it worked
    let mut air = air.again(-18, -1.8);
    report(&mut t, air.until(|s| s.percent > 60));
    t.shows("Check ");
    t.shows("Moved -1.");
    t.shows(" so far");
    t.reads("\"BACK\" \"Stop\"");
    report(&mut t, air.end());
    assert_eq!(clock(&mut t), [Job::Off]);
    t.shows("The trim works");
    t.shows(", now ");
    t.reads("\"OK\" \"Again\"");
    assert_eq!((better(&t.app), t.app.trim.tenths), (None, -18));
    t.tap(Key::Exit);
    assert_eq!(page(&t).page, Page::Trim, "and back on the trim");
    t.shows("-1.8");
}

/// The second look says so when the trim did something else, when it can't tell, and when there is nothing to tell it by;
/// the trim stays as set, and OK measures from the start.
#[test]
fn a_trim_that_does_not_work() {
    for (ppm, by, moves, says) in [(1.84, -18, 0.0, "The trim is wrong"), (1.84, -18, 1.8, "The trim is wrong"), (0.09, -1, -0.04, "Too close to tell")] {
        let mut t = checking();
        let mut air = Air::new(9, ppm);
        report(&mut t, air.end());
        t.tap(Key::Menu);
        assert_eq!(clock(&mut t), [Job::Off, Job::Again(by)]);
        report(&mut t, Shown::AGAIN);
        report(&mut t, air.again(by, moves).end());
        t.shows(says);
        t.shows("Moved ");
        assert_eq!(t.app.trim.tenths, by);
        clock(&mut t);
        t.tap(Key::Menu);
        assert_eq!(clock(&mut t), [Job::Measure]);
    }

    let again = || {
        let mut t = checking();
        let mut air = Air::new(9, 1.84);
        report(&mut t, air.end());
        t.tap(Key::Menu);
        report(&mut t, Shown::AGAIN);
        t.cmds();
        (t, air)
    };
    let (mut t, air) = again();
    report(&mut t, Air { n: 3, ..air.again(-18, -1.8) }.end());
    t.shows("Not checked");
    t.shows("set, but not checked");
    let (mut t, _) = again();
    t.app.radio.data_keyed = true;
    t.wait(200);
    assert_eq!(clock(&mut t), [Job::Off]);
    t.shows("Stopped");
    t.shows("set, but not checked");
    assert_eq!(t.app.trim.tenths, -18);
}

/// The two decimals decide: up or down to the nearest tenth, on top of the trim in use; nothing to set when that is it.
#[test]
fn rounds_to_the_nearest_tenth() {
    for (ppm, now, want) in [(0.14, 0, Some(-1)), (0.17, 0, Some(-2)), (-0.23, 0, Some(2)), (0.02, 0, None), (0.12, -18, Some(-19)), (-0.02, -18, None)] {
        let mut t = checking_from(now);
        report(&mut t, Air::new(9, ppm).end());
        let a = stations(&t).end().unwrap().unwrap();
        assert_eq!(better(&t.app), want, "{ppm} ppm with {now} tenths: measured {a:?}");
        t.shows(if want.is_some() { "Trim " } else { "The trim is right" });
        t.reads(if want.is_some() { "\"OK\" \"Set trim\"" } else { "\"OK\" \"Again\"" });
    }
}

/// BACK while it runs stops it, and is the trim's page again; at the end BACK leaves the trim as it was.
#[test]
fn back_stops_it_and_sets_nothing() {
    let mut t = checking();
    t.tap(Key::Exit);
    assert_eq!(clock(&mut t), [Job::Off]);
    assert_eq!(page(&t).page, Page::Trim);
    let mut t = checking();
    report(&mut t, Air::new(9, 3.0).end());
    t.tap(Key::Exit);
    t.wait(200);
    assert_eq!((told(&mut t), t.s.crystal_trim(), t.app.trim.tenths), (std::vec![], 0, 0));
    t.shows("0.0");
}

/// Too few stations: it says how many and gives no number; OK tries again, and the last run's end, still reported as the
/// new one starts, doesn't end it.
#[test]
fn no_result_and_again() {
    let mut t = checking();
    report(&mut t, Air::new(4, 0.0).end());
    t.shows("No result");
    t.shows("Only 4 here, 6 needed");
    t.shows("Unplug the charger");
    assert_eq!((better(&t.app), clock(&mut t)), (None, std::vec![Job::Off]));
    t.tap(Key::Menu);
    t.wait(300);
    assert_eq!((clock(&mut t), t.app.check.at), (std::vec![Job::Measure], At::Starting), "the old end isn't this run's");
    report(&mut t, Shown::START);
    assert_eq!(t.app.check.at, At::On);
}

/// Every reason for no result has its words, and they fit.
#[test]
fn every_reason() {
    for (why, says) in [
        (Stop::Few(0), "No TETRA here"),
        (Stop::Few(5), "Only 5 here"),
        (Stop::NoMiddle, "The stations disagree"),
        (Stop::FewGood(3), "Only 3 good"),
        (Stop::Bands, "The bands disagree"),
        (Stop::TooFar, "More than 10 ppm off"),
    ] {
        let mut t = checking();
        let mut s = Shown::START;
        s.phase = Phase::End(Err(why));
        report(&mut t, s);
        t.shows("No result");
        t.shows(says);
        t.reads("\"OK\" \"Again\"");
    }
}

/// PTT transmits as everywhere, ending the check first; it doesn't start again by itself. So does the link going to Low
/// Power Mode, where OK is refused; and on 18-64 MHz it would hear nothing.
#[test]
fn what_ends_it_without_a_result() {
    let mut t = checking();
    t.ptt(true);
    let c = t.cmds();
    let off = c.iter().position(|c| matches!(c, RadioCmd::Clock(Job::Off)));
    let key = c.iter().position(|c| matches!(c, RadioCmd::Transmit { on: true, .. }));
    assert!(off.is_some() && key.is_some() && off < key, "{c:?}");
    t.ptt(false);
    t.wait(2000);
    assert_eq!(clock(&mut t), []);

    if !ferrite_core::model::NO_LPM {
        let mut t = checking();
        t.app.set.lpm = 1;
        t.wait(200);
        assert_eq!(clock(&mut t), [Job::Off]);
        assert_eq!(t.app.check.at, At::Stopped);
        t.open(Dest::CrystalTrim);
        by_tetra(&mut t);
        assert_eq!((clock(&mut t), page(&t).page), (std::vec![], Page::From), "refused in Low Power Mode");
    }

    // a transmission that doesn't leave the screen (a message sent from Console)
    let mut t = checking();
    t.app.radio.data_keyed = true;
    t.wait(200);
    t.app.radio.data_keyed = false;
    t.wait(2000);
    assert_eq!(clock(&mut t), [Job::Off], "and not on again by itself");
    t.shows("Stopped");
    t.tap(Key::Menu);
    assert_eq!(clock(&mut t), [Job::Measure]);

    let mut t = T::ready();
    t.tune(2_840_000);
    t.open(Dest::CrystalTrim);
    t.cmds();
    by_tetra(&mut t);
    assert_eq!((clock(&mut t), t.app.check.at), (std::vec![], At::Off));
    assert!(t.toast().starts_with("Trim / slot"), "{}", t.toast());
}

/// The display stays lit while it runs, not after.
#[test]
fn lit_while_it_runs() {
    let mut t = checking();
    t.wait(140_000);
    assert!(t.app.backlight_duty() > 0, "two minutes without a key");
    report(&mut t, Air::new(9, 0.0).end());
    t.wait(15 * 60 * 1000);
    assert_eq!(t.app.backlight_duty(), 0);
}

/// ▲▼ and the knob look down the list where it doesn't all fit, and never past its end; the trim stays.
#[test]
fn the_list_scrolls_where_it_must() {
    let mut t = checking();
    report(&mut t, Air::new(9, 0.0).end());
    let first = |t: &T| page(t).top;
    t.knob(3);
    t.tap(Key::Down);
    let low = first(&t);
    for _ in 0..12 {
        t.tap(Key::Down);
    }
    let rows = super::super::geometry::crystal::ROWS;
    assert_eq!(first(&t) as usize, 9usize.saturating_sub(rows));
    assert!(low <= first(&t));
    let last = freq(&stations(&t), 8);
    t.shows(&last);
    t.knob(-20);
    assert_eq!(first(&t), 0);
    assert_eq!(told(&mut t), []);
}

/// Each state's word is on the list in its place (the ones a good run hasn't).
#[test]
fn a_station_of_each_state() {
    let mut t = checking();
    let s = Air::new(9, 0.0).until(|s| s.lines().iter().any(|l| l.state == State::Measuring));
    report(&mut t, s);
    t.shows("Reading");
    t.shows("Waiting");
}
