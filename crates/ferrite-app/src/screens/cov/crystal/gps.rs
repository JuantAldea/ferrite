//! The crystal trim's check against GPS: the minutes' list, the trims counted in, the result and the trim it sets, the
//! radio left alone outside, and every way it ends without a result.

use super::*;
use ferrite_core::gpsclock;
use ferrite_core::gpsclock::minutes::{Entry, Over};

/// A minute timed with the 26 MHz crystal `ppm` fast, the MCU's crystal and the module's drifting from one to the next.
fn minute(i: i32, ppm: f64) -> Over {
    let (mcu, gps) = (-15_000 + 700 * i, -400 * i);
    Over::Good(Entry {
        at_s: 60,
        navs: 60,
        unsure: 0,
        drift: gps * 30,
        facc: 300,
        tone: (ppm * 1e4).round() as i32 - mcu,
        tone_err: 35,
        bits: gpsclock::DESIGN + mcu - gps,
        bits_err: 1,
        edges: true,
        temp: 250,
    })
}

/// The GPS task's run: waiting, and then each minute in `over`, the next one begun.
fn gps(over: &[Over]) -> gpsclock::Shown {
    let mut r = gpsclock::Run::new(0);
    r.look(0, None, None, 7);
    for (i, &o) in (1..).zip(over) {
        r.look(i * 60_000, Some(o), Some(0), 9);
    }
    r.shown
}

/// What the radio reports half way, one minute of each state, for the walk through every screen.
pub(in super::super) fn shown(loud: bool) -> gpsclock::Shown {
    let m = |i| minute(i, if i % 2 == 0 { -9.99 } else { 9.99 });
    if loud { gps(&[m(0), Over::Poor, m(1), m(2), m(3), m(4), m(5), m(6), m(7)]) } else { gps(&[]) }
}

fn report_gps(t: &mut T, s: gpsclock::Shown) {
    t.live.mode = ModeLive::ClockGps(s);
    t.wait(100);
}

/// The check against GPS started from the trim's page, with a trim in use, and the radio's first report.
fn by_gps(tenths: i16) -> T {
    let mut t = open();
    t.s.set_crystal_trim(tenths);
    t.wait(100);
    t.cmds();
    t.tap(Key::Menu);
    t.reads("\"OK\" \"Start\"");
    t.tap(Key::Menu);
    assert_eq!(clock(&mut t), [Job::Gps]);
    report_gps(&mut t, gpsclock::Shown::START);
    t.shows("Waiting for GPS");
    t.reads("\"BACK\" \"Stop\"");
    assert!(t.app.auto_tx_paused(), "beacons wait");
    t
}

/// The whole of it from the keys: the wait for a fix, the minutes as they are timed, the result, and OK sets the trim; GPS
/// can't see that, so the page says what is left by the same minutes, and doesn't measure again by itself.
#[test]
fn a_whole_check_by_gps() {
    if !GPS_CLOCK {
        return;
    }
    let mut t = by_gps(0);
    report_gps(&mut t, gps(&[]));
    t.shows("7 sats");
    t.shows("Leave it under open sky");
    let m = [minute(0, 0.0843), minute(1, 0.0751), minute(2, 0.0892)];
    report_gps(&mut t, gps(&m[..1]));
    for s in ["Minute 2 of 3", "So far 0.08 ppm fast", "+0.08", "3 minutes that agree"] {
        t.shows(s);
    }
    let l = t.readback();
    for s in [r#"check by="GPS" on=1 percent=33"#, r#"minute n=1 state="Good" chip="+1.58" gps="-1.50" ppm="+0.08""#, r#"minute n=2 state="Reading""#] {
        assert!(l.iter().any(|l| l.starts_with(s)), "{s} in {l:?}");
    }
    assert_eq!(clock(&mut t), [], "it goes on");
    report_gps(&mut t, gps(&m));
    assert_eq!(clock(&mut t), [Job::Off], "the receiver given back at the end");
    t.live.mode = ModeLive::Off;
    t.wait(1000);
    for s in ["0.08 ppm fast, \u{b1}0.02", "Trim -0.1 (0.0 now)", "+0.09"] {
        t.shows(s);
    }
    t.reads("\"OK\" \"Set trim\"");
    assert_eq!((told(&mut t), t.s.crystal_trim()), (std::vec![], 0), "nothing set by itself");
    t.tap(Key::Menu);
    t.wait(200);
    assert_eq!((told(&mut t), t.s.crystal_trim(), better(&t.app)), (std::vec![-4], -1, None));
    for s in ["0.01 ppm slow, \u{b1}0.02", "The trim is right", "Worked out with your trim"] {
        t.shows(s);
    }
    assert_eq!((clock(&mut t), page(&t).page), (std::vec![], Page::Check), "nothing measured again");
    t.reads("\"OK\" \"Again\"");
    t.tap(Key::Menu);
    assert_eq!(clock(&mut t), [Job::Gps]);
    t.tap(Key::Exit);
    assert_eq!((clock(&mut t), page(&t).page), (std::vec![Job::Off], Page::Trim));
    t.shows("-0.1");
}

/// The trims in use, the owner's and the factory's, are counted in: the same crystal asks for the same trim whatever is set,
/// and with that one set for nothing.
#[test]
fn by_gps_with_a_trim_in_use() {
    if !GPS_CLOCK {
        return;
    }
    for (now, factory, shows, want) in [(0, 0, "0.09 ppm fast", Some(-1)), (20, 0, "2.09 ppm fast", Some(-1)), (-1, 0, "0.00 ppm", None), (0, 212, "4.96 ppm fast", Some(-50)), (-50, 212, "0.0", None)] {
        let mut t = by_gps(now);
        let mut s = gps(&[minute(0, 0.09), minute(1, 0.09), minute(2, 0.09)]);
        s.factory = factory;
        report_gps(&mut t, s);
        t.shows(shows);
        assert_eq!(better(&t.app), want, "{now} {factory}");
        t.shows(if want.is_some() { "Trim " } else { "The trim is right" });
    }
}

/// Every reason for no result has its words, and they fit; OK tries again.
#[test]
fn every_reason_by_gps() {
    if !GPS_CLOCK {
        return;
    }
    use gpsclock::{Phase, Stop};
    for (why, says, note) in [
        (Stop::NoFix, "No steady GPS fix", "Try outside"),
        (Stop::Few, "Too few good minutes", "Try outside"),
        (Stop::Disagree, "The minutes disagree", "Try outside"),
        (Stop::TooFar, "More than 10 ppm off", "Measure by TETRA"),
        (Stop::Module, "GPS module not known", "Measure by TETRA"),
    ] {
        let mut t = by_gps(0);
        let mut s = gps(&[minute(0, 0.0), Over::Poor]);
        report_gps(&mut t, s);
        t.shows("Left out");
        t.shows("Minute 3 of 3");
        s.phase = Phase::End(Err(why));
        report_gps(&mut t, s);
        for x in ["No result", says, note] {
            t.shows(x);
        }
        assert_eq!((better(&t.app), clock(&mut t)), (None, std::vec![Job::Off]));
        t.tap(Key::Menu);
        t.wait(300);
        assert_eq!((clock(&mut t), t.app.check.at), (std::vec![Job::Gps], At::Starting), "the old end isn't this run's");
        assert_eq!(t.app.check.shown, check::Shown::Gps(gpsclock::Shown::START));
    }
}

/// The radio lies outside for as long as the fix takes: the display goes dark as usual, and auto power off waits. BACK, PTT
/// and Low Power Mode end it, as they do from TETRA.
#[test]
fn left_alone_and_what_ends_it_by_gps() {
    if !GPS_CLOCK {
        return;
    }
    let mut t = by_gps(0);
    t.app.set.auto_off = 1;
    let off = crate::settings::AUTO_OFF_TIMES[1] as u32 * 60_000;
    t.wait(off + 120_000);
    assert_eq!((t.app.backlight_duty(), t.app.check.at, clock(&mut t)), (0, At::On, std::vec![]));
    assert!(!t.app.take_power_off(), "not switched off by itself");
    report_gps(&mut t, gps(&[minute(0, 0.0), minute(1, 0.0), minute(2, 0.0)]));
    t.live.mode = ModeLive::Off;
    t.wait(off + 120_000);
    assert!(t.app.take_power_off(), "once it is over, as set");

    let mut t = by_gps(0);
    t.tap(Key::Exit);
    assert_eq!((clock(&mut t), page(&t).page), (std::vec![Job::Off], Page::Trim));

    let mut t = by_gps(0);
    t.ptt(true);
    let c = t.cmds();
    let off = c.iter().position(|c| matches!(c, RadioCmd::Clock(Job::Off)));
    let key = c.iter().position(|c| matches!(c, RadioCmd::Transmit { on: true, .. }));
    assert!(off.is_some() && key.is_some() && off < key, "{c:?}");

    let mut t = by_gps(0);
    t.app.radio.data_keyed = true;
    t.wait(200);
    assert_eq!(clock(&mut t), [Job::Off]);
    t.shows("Stopped");
    t.shows("Something else took the receiver");

    let mut t = by_gps(0);
    t.app.set.lpm = 1;
    t.wait(200);
    assert_eq!((clock(&mut t), t.app.check.at), (std::vec![Job::Off], At::Stopped));
}

/// Ten minutes don't fit every screen: they scroll, never past the end.
#[test]
fn the_minutes_scroll_where_they_must() {
    if !GPS_CLOCK {
        return;
    }
    let mut t = by_gps(0);
    let s = shown(true);
    report_gps(&mut t, s);
    t.shows("Minute 10 of 10");
    let rows = crate::screens::geometry::crystal::ROWS;
    for _ in 0..12 {
        t.tap(Key::Down);
    }
    assert_eq!(page(&t).top as usize, 10usize.saturating_sub(rows));
    t.shows("Reading");
    t.knob(-20);
    assert_eq!(page(&t).top, 0);
}
