//! Radiosondes (MENU 0 4 9): the list, a sonde's page and what each says when something can't be known; the frequency;
//! when the radio listens; and any frames, keys and time in any order.

use super::*;
use crate::data::{Fix, Pos};
use ferrite_core::freq::mhz;
use ferrite_core::msg::{ModeLive, RadioCmd};
use ferrite_core::sonde::{DEFAULT, KEEP, SECONDS};
use ferrite_ui::gfx::{AMBER, GREEN};
use ferrite_ui::widgets::HINT_Y;
use crate::screens::lists::LIST_Y;
use ferrite_fuzzkit::{Fuzz, Rng};
use urs41::{Builder, Frame, Lla, Motion, Position, Status, Telemetry, STANDARD};

/// The screen open on the sample's sondes, or on none.
fn sondes(samples: bool) -> T {
    let mut t = T::ready();
    if !samples {
        t.s.sonde.clear();
    }
    t.open(Dest::Sondes);
    t
}

fn line(t: &T) -> String {
    t.readback().into_iter().find(|l| l.starts_with("sonde ")).unwrap_or_else(|| panic!("no sonde line in {}", t.ui()))
}

fn hear(t: &mut T, f: &[u8; STANDARD]) {
    t.app.sonde_heard(&t.s, &mut f.clone());
    t.wait(100);
}

/// A sonde at 30 km over a place some 100 km off, falling.
fn said() -> Telemetry {
    let at = Lla { lat_e7: 462_000_000, lon_e7: -750_000_000, alt_m: 30_000 };
    Telemetry {
        status: Status { serial: *b"T9990001", number: 7_000, ..Status::default() },
        position: Position::from_lla(at, Motion { speed_cm_s: 6_100, course: 95, climb_cm_s: -4_560 }, 8),
        ..Telemetry::default()
    }
}

/// The weather goes from a sonde's page when another was heard in between, as its calibration starts again, and is back
/// with it. The rest of the page stays.
#[test]
fn old_weather_goes() {
    let mut t = sondes(false);
    let hear_no = |t: &mut T, number| {
        let status = urs41::dummy::status(*b"T9990001", number);
        hear(t, &frame(&Telemetry { status, meas: urs41::dummy::MEAS, ..said() }));
    };
    let weather = " temp=21.0 humidity=45 pressure=1000.0";
    (0..51).for_each(|n| hear_no(&mut t, n));
    t.tap(Key::Menu);
    assert!(line(&t).contains(weather), "{}", line(&t));
    ["21.0", "45%", "1000.0 hPa"].iter().for_each(|x| t.shows(x));

    hear(&mut t, &frame(&Telemetry { status: Status { serial: *b"T9990002", ..said().status }, ..said() }));
    assert!(line(&t).contains(weather), "not heard since: its last");
    hear_no(&mut t, 51);
    assert!(line(&t).contains(r#"serial="T9990001""#) && line(&t).contains(" no=51 "), "{}", line(&t));
    assert!(!["temp=", "humidity=", "pressure="].iter().any(|x| line(&t).contains(x)), "{}", line(&t));
    ["21.0", "45%", "hPa"].iter().for_each(|x| t.hides(x));
    (52..102).for_each(|n| hear_no(&mut t, n));
    assert!(line(&t).contains(weather), "{}", line(&t));
    ["21.0", "45%", "1000.0 hPa"].iter().for_each(|x| t.shows(x));
}

/// The sonde commands sent since the last look.
fn rx(t: &mut T) -> std::vec::Vec<RadioCmd> {
    t.cmds().into_iter().filter(|c| matches!(c, RadioCmd::SondeRx(_))).collect()
}

fn frame(t: &Telemetry) -> [u8; STANDARD] {
    let mut f = [0; STANDARD];
    t.write(&mut f);
    f
}

/// MENU 0 4 9 opens the list on the first sonde; OK opens its page, ◀▶ the ones beside it, round the ends; BACK goes
/// back to the list, then leaves.
#[test]
fn opens_from_the_menu() {
    let mut t = T::ready();
    t.taps(&[Key::Menu, Key::Digit(0), Key::Digit(4), Key::Digit(9)]);
    assert_eq!(t.name(), "Sondes");
    assert!(line(&t).starts_with(r#"sonde page="list" n=4 sel=0 freq="403.000" radio=0"#), "{}", line(&t));
    t.shows("403.000 off");
    t.reads(r#"hints "OK" "Open""#);
    t.tap(Key::Menu);
    assert_eq!(t.name(), "Sonde");
    assert!(line(&t).contains(r#"serial="T1250448" place=known no=2474"#), "{}", line(&t));
    t.tap(Key::Left);
    assert!(line(&t).contains(r#"sel=3 "#) && line(&t).contains("place=encrypted"), "{}", line(&t));
    t.tap(Key::Right);
    t.knob(1);
    assert!(line(&t).contains(r#"serial="S4610234""#), "{}", line(&t));
    t.tap(Key::Exit);
    assert_eq!(t.name(), "Sondes");
    assert!(line(&t).contains("sel=1"), "the list stays on the sonde looked at");
    t.tap(Key::Exit);
    assert_ne!(t.name(), "Sondes");
}

/// What the page says of a sonde heard now, one long silent, one without a fix, an encrypted one, one that lost its fix,
/// and one whose position block isn't known.
#[test]
fn sonde_screens() {
    let mut t = sondes(true);
    t.tap(Key::Menu);
    for x in ["T1250448", "403.000", "From you", "up", "12370 m, +5.2 m/s", "86 km/h E", "Air", "-52.", "38%", "Pressure", "183.0 hPa", "Last 10 s"] {
        t.shows(x);
    }
    if ferrite_ui::panel::H > 240 {
        t.shows("RS41-SGP"); // (the RM-08's screen has no room left for it)
    }
    if !ferrite_ui::fonts::LARGE {
        t.shows("Humidity");
        t.shows("no. 2474"); // (in large text only once it is silent)
    }
    assert!(line(&t).contains(" no=2474 "), "{}", line(&t));
    assert!(line(&t).contains(" last10=\"##########\" "), "{}", line(&t));
    assert!(line(&t).contains(" temp=-52.") && line(&t).ends_with(" humidity=38 pressure=183.0"), "{}", line(&t));
    t.hides("Now"); // nothing old
    t.hides("Highest"); // it is there now

    t.tap(Key::Right); // coming down
    // (a position in 1 cm steps, worked out in single precision: the height is right to a metre)
    let (alt, top) = t.s.sonde.get(1).map(|s| (s.alt_m, s.top_m)).unwrap();
    assert!(alt.abs_diff(4_210) <= 1 && top.abs_diff(31_870) <= 1, "{alt} {top}");
    for x in ["S4610234", "404.500", &std::format!("{alt} m, -11.8 m/s"), "Highest", &std::format!("{top} m"), "34 km/h SE"] {
        t.shows(x);
    }
    t.hides("Air temp"); // its calibration hasn't come, and the other sonde's isn't its
    t.hides("Humidity");
    t.hides("%");
    t.hides("Pressure");
    t.hides("RS41-SGP");

    t.tap(Key::Right);
    t.shows("Position no GPS fix");
    t.hides("From you");
    t.tap(Key::Right);
    t.shows("Position encrypted");
    t.hides("From you");

    // heard with a place, then without a fix: the old place stays, said to be old, and its movement goes
    let mut x = said();
    let mut t = sondes(false);
    hear(&mut t, &frame(&x));
    t.shows("30000 m, down");
    t.tap(Key::Menu);
    t.shows("-45.6 m/s");
    x.position.satellites = 0;
    t.wait(20_000);
    hear(&mut t, &frame(&x));
    t.shows("Now no GPS fix for 20 s");
    t.shows("30000 m");
    t.hides("m/s");
    t.hides("Speed");

    // a whole frame with a position block of another kind
    let whole = frame(&x);
    let mut f = [0; STANDARD];
    let mut b = Builder::new(&mut f).unwrap();
    assert!(b.block(urs41::frame::id::STATUS, Frame::new(&whole).unwrap().block(urs41::frame::id::STATUS).unwrap()));
    assert!(b.block(0x82, &[3; 21]));
    b.finish();
    hear(&mut t, &f);
    t.shows("Now not readable for 20 s");
    t.tap(Key::Exit);
    t.shows("not readable");
    t.hides("30000 m");
}

/// Without a fix of our own there is no way to it, and its place still shows. Every unit and position format fits.
#[test]
fn units_and_no_fix_here() {
    for units in 0..3 {
        for coord in 0..4 {
            let mut t = sondes(true);
            (t.app.set.units, t.app.set.coord_fmt) = (units, coord);
            t.wait(1000);
            for _ in 0..2 {
                t.tap(Key::Menu);
                t.shows("From you");
                t.shows(if units == 1 { "ft/s" } else { "m/s" });
                t.tap(Key::Exit);
                t.tap(Key::Down);
            }
        }
    }
    let mut t = sondes(true);
    t.s.fix.set(None);
    t.wait(1000);
    t.shows("12370 m, up");
    t.tap(Key::Menu);
    t.shows("No GPS fix here");
    t.shows("12370 m");
}

/// How far up it is needs our own height: a 3D fix's, or the one entered with the fixed position. Without one there is no
/// angle, only the way there: a position without a height isn't at 0 m.
#[test]
fn the_angle_needs_our_height() {
    let mut t = sondes(false);
    let there = Lla { lat_e7: 453_000_000, lon_e7: -757_000_000, alt_m: 745 };
    hear(&mut t, &frame(&Telemetry { position: Position::from_lla(there, Motion::default(), 9), ..said() }));
    t.tap(Key::Menu);
    // 1,001 m south of it
    let here = Fix { pos: Pos { lat: 452_910_000, lon: -757_000_000 }, ..Sample::sample_fix().unwrap() };
    let fixed = Fix { three_d: false, alt_m: 0, used: 0, age_s: crate::gpsdata::FIXED_AGE, ..here };
    let phone = Fix { phone: true, used: 0, ..here };
    for (what, fix, set, angle) in [
        ("a 3D fix", Fix { alt_m: 690, ..here }, 0, "3\u{b0} up"),
        ("above it", Fix { alt_m: 1_745, ..here }, 0, "45\u{b0} down"),
        ("a 3D fix by the sea", Fix { alt_m: 0, ..here }, 690, "37\u{b0} up"),
        ("a 2D fix", Fix { three_d: false, alt_m: 0, ..here }, 690, ""),
        ("the fixed position", fixed, 690, "3\u{b0} up"),
        ("the fixed position, below the sea", fixed, -256, "45\u{b0} up"),
        ("the fixed position without a height", fixed, 0, ""),
        ("the phone's", Fix { alt_m: 690, ..phone }, 0, "3\u{b0} up"),
        ("the phone's without a height", Fix { three_d: false, alt_m: 0, ..phone }, 690, ""),
    ] {
        t.app.set.fixed_alt = set;
        t.s.fix.set(Some(fix));
        t.wait(1100);
        let drawn = t.texts();
        assert!(drawn.contains("1.0 km 0\u{b0}"), "{what}: {drawn}"); // the way there: north
        match angle {
            "" => ["\u{b0} up", "\u{b0} down", "\u{b0},"].iter().for_each(|x| assert!(!drawn.contains(x), "{what}: {x} in {drawn}")),
            _ => assert!(drawn.contains(angle), "{what}: no {angle} in {drawn}"),
        }
    }
}

/// The last ten seconds as blocks: whole ones for frames read, half ones in amber for those that couldn't be, empty ones
/// for nothing; they move on by the second, and one frame that is only due leaves no gap.
#[test]
fn the_last_ten_seconds_in_blocks() {
    let mut t = sondes(false);
    hear(&mut t, &frame(&said()));
    t.tap(Key::Menu);
    // (from the first after the page's own text: its colours are nowhere else on it)
    let blocks = |t: &T| (t.px(LIST_Y, HINT_Y, GREEN), t.px(LIST_Y, HINT_Y, AMBER));
    let ten = |t: &T| String::from(&line(t).split("last10=\"").nth(1).unwrap()[..10]);
    t.shows("Last 10 s");
    let one = blocks(&t).0;
    assert!(one > 50 && blocks(&t).1 == 0 && ten(&t) == ".........#", "{one} {}", ten(&t));
    t.wait(900);
    hear(&mut t, &frame(&said()));
    assert_eq!((blocks(&t), ten(&t)), ((2 * one, 0), "........##".into()));
    t.wait(900);
    hear(&mut t, &[0x5A; STANDARD]);
    let half = blocks(&t).1;
    assert!(half * 2 >= one - 4 && half < one && blocks(&t).0 == 2 * one, "{half} of {one}");
    assert_eq!(ten(&t), ".......##x");
    t.wait(3_000);
    assert_eq!((blocks(&t), ten(&t)), ((2 * one, half), ".....##x..".into()), "two seconds of nothing, the third only due");
    t.wait(10_000);
    assert_eq!((blocks(&t), ten(&t)), ((0, 0), "..........".into()));
    t.shows(" s ago"); // (in large text in the blocks' place)
    if ferrite_ui::fonts::LARGE {
        t.hides("Last 10 s");
    } else {
        t.shows("Last 10 s");
    }
}

/// Ages go on by the second, amber once it has been silent for half a minute.
#[test]
fn ages() {
    let mut t = sondes(false);
    let amber = |t: &T| t.px(LIST_Y, HINT_Y, AMBER);
    let mut other = said();
    other.status.serial = *b"T9990002";
    hear(&mut t, &frame(&said()));
    hear(&mut t, &frame(&other));
    t.wait(5_000);
    t.shows("5 s");
    assert_eq!(amber(&t), 0);
    t.wait(30_000);
    t.shows("35 s");
    assert!(amber(&t) > 0, "the second row (the first is highlighted)");
    t.tap(Key::Menu);
    t.shows("35 s ago");
    assert!(amber(&t) > 0, "the page's row");
}

/// The frequency: ◀▶ by 10 kHz to the band's ends; typed, 400 to 406 MHz or an amateur band; the active slot's when a sonde could be
/// there. The radio follows, and is let go on leaving.
#[test]
fn the_frequency() {
    let mut t = sondes(false);
    t.shows("No sondes heard yet");
    t.shows("403.000 off");
    assert_eq!(t.cmds().iter().filter(|c| matches!(c, RadioCmd::SondeRx(DEFAULT))).count(), 1);
    t.tap(Key::Right);
    assert_eq!(rx(&mut t), [RadioCmd::SondeRx(DEFAULT + 1_000)]);
    t.live.mode = ModeLive::Sonde { freq: DEFAULT, rssi: -90, open: true };
    t.wait(100);
    t.shows("403.010 off"); // the radio is still on the last one
    assert!(!t.app.sonde_decoding(&t.live));
    t.live.mode = ModeLive::Sonde { freq: DEFAULT + 1_000, rssi: -90, open: true };
    t.wait(1000);
    t.shows("403.010 receiving");
    assert!(t.app.sonde_decoding(&t.live) && line(&t).contains("radio=1"));

    // typed: over the band's end it says why and stays; then right
    for (d, end) in [(7, false), (5, true)] {
        t.taps(&[Key::Digit(4), Key::Digit(0), Key::Digit(d)]);
        t.shows("Sonde frequency, MHz");
        t.shows("400-406 or amateur");
        t.taps(&[Key::Digit(3), Key::Digit(5), Key::Menu]);
        assert_eq!(t.name() == "Sondes", end, "{}", t.toast());
        if !end {
            assert_eq!(t.toast(), "Out of range / 400-406 or amateur");
            while t.name() != "Sondes" {
                t.tap(Key::Exit);
            }
        }
    }
    assert_eq!(t.app.sonde_freq(), mhz(405) + 35_000);
    assert_eq!(t.cmds().last(), Some(&RadioCmd::SondeRx(mhz(405) + 35_000)));
    // between two steps, ◀▶ go to the one beside it; and never past the ends
    for (from, k, to) in [
        (mhz(402) + 71_250, Key::Right, mhz(402) + 72_000),
        (mhz(402) + 71_250, Key::Left, mhz(402) + 71_000),
        (mhz(406), Key::Right, mhz(406)),
        (mhz(400), Key::Left, mhz(400)),
        (mhz(450) - 1, Key::Right, mhz(450) - 1_000),
        (mhz(420), Key::Left, mhz(420)),
    ] {
        t.app.sonde_tune(from).unwrap();
        t.live.mode = ModeLive::Sonde { freq: from, rssi: -90, open: true };
        t.wait(1000);
        t.shows("receiving"); // whole beside the longest frequency
        t.tap(k);
        assert_eq!(t.app.sonde_freq(), to);
    }
    t.cmds();
    t.tap(Key::Exit);
    t.wait(100);
    assert!(t.cmds().contains(&RadioCmd::SondeRx(0)));
    assert!(!t.app.sonde_decoding(&t.live));

    // opened again: where it was, or where the slot is
    t.app.sonde_tune(mhz(400)).unwrap();
    t.open(Dest::Sondes);
    assert_eq!(t.app.sonde_freq(), mhz(400));
    t.tap(Key::Exit);
    t.tune(mhz(404) + 20_000);
    t.open(Dest::Sondes);
    assert_eq!(t.app.sonde_freq(), mhz(404) + 20_000);
}

/// Where no sonde can be heard whatever the frequency, the empty list says why: the active slot on the HF side of the
/// relay, and Low Power Mode, which doesn't start the receiver at all.
#[test]
fn why_nothing_is_heard() {
    let mut t = T::ready();
    t.s.sonde.clear();
    t.tune(mhz(28));
    t.open(Dest::Sondes);
    t.shows("The radio is on HF");
    t.shows("Tune the slot above 64 MHz");

    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    let mut t = T::ready();
    t.s.sonde.clear();
    t.app.set.lpm = 1;
    t.wait(100);
    assert!(t.app.low_power());
    t.open(Dest::Sondes);
    t.wait(1000);
    t.shows("Low Power Mode is on");
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::SondeRx(_))));
}

/// The way there needs our own position: the GPS runs while the screen is open, unless a fixed one stands in.
#[test]
fn the_gps_runs() {
    let mut t = sondes(false);
    let needs = |t: &T| crate::gpsdata::needs(&t.app, false, false).screen;
    assert!(needs(&t) && crate::gpsdata::demand(&t.app, &t.s, false, t.t).watch);
    t.app.set.fixed_on = true;
    assert!(!needs(&t));
    t.app.set.fixed_on = false;
    t.tap(Key::Exit);
    assert!(!needs(&t) && !crate::gpsdata::demand(&t.app, &t.s, false, t.t).watch);
}

/// A frame with anything in it: any place, movement, serial and calibration, some encrypted; damaged now and then.
fn any_frame(r: &mut Rng) -> std::vec::Vec<u8> {
    // (any byte, but of the printable ones only capitals and digits, as a sonde's: the big title has no room for a tail under
    // the line, a pixel of which its second line covers)
    let odd = match r.byte() {
        b if b.is_ascii_graphic() && !b.is_ascii_uppercase() && !b.is_ascii_digit() => b'A' + b % 26,
        b => b,
    };
    let names = [*b"T1250448", *b"S4610234", *b"U1960307", *b"V2730915", *b"W0530119", *b"X1111111", *b"N5140102", [odd; 8]];
    let far = |r: &mut Rng| r.u32() as i32;
    let t = Telemetry {
        status: Status {
            serial: *r.pick(&names),
            number: r.u16(),
            crypto: if r.one_in(5) { r.byte() } else { 0 },
            piece_index: r.byte() % 60,
            piece: core::array::from_fn(|_| r.byte()),
            ..Status::default()
        },
        position: if r.one_in(4) {
            Position { cm: [far(r), far(r), far(r)], cm_s: [r.u16() as i16, r.u16() as i16, r.u16() as i16], satellites: r.byte() % 13, ..Position::default() }
        } else {
            let at = Lla { lat_e7: far(r) % 900_000_000, lon_e7: far(r) % 1_800_000_000, alt_m: far(r) % 61_000 };
            let m = Motion { speed_cm_s: r.u32() % 40_000, course: r.u16() % 360, climb_cm_s: far(r) % 32_000 };
            Position::from_lla(at, m, r.byte() % 13)
        },
        ..Telemetry::default()
    };
    let mut f = frame(&t).to_vec();
    if r.one_in(4) {
        for _ in 0..r.below(60) {
            let i = r.below(f.len());
            f[i] = r.byte();
        }
    }
    if r.one_in(20) {
        f.truncate(r.below(STANDARD));
    }
    f
}

/// One thing that happens to the screen, from the bytes: a frame, a key, the knob, a wait, the radio's state, our fix.
fn happen(t: &mut T, op: u8, v: u8) {
    const KEYS: [Key; 9] = [Key::Up, Key::Down, Key::Left, Key::Right, Key::Menu, Key::Exit, Key::Digit(4), Key::Digit(0), Key::Star];
    match op % 8 {
        0..=2 => {
            let mut f = any_frame(&mut Rng::new(u64::from_le_bytes([op, v, t.t as u8, (t.t >> 8) as u8, 0, 0, 0, 1])));
            t.app.sonde_heard(&t.s, &mut f);
            t.wait(100);
        }
        3 | 4 => t.press(KEYS[v as usize % KEYS.len()], if v > 200 { 900 } else { 60 }),
        5 => t.knob(v as i8 % 20),
        6 => t.wait(100 + v as u32 * 20),
        _ => {
            t.live.mode = if v & 1 != 0 { ModeLive::Sonde { freq: t.app.sonde_freq(), rssi: -100, open: v & 2 != 0 } } else { ModeLive::Off };
            (t.app.set.units, t.app.set.coord_fmt) = (v >> 2 & 3, v >> 4 & 3);
            t.s.fix.set(t.s.fix.get().filter(|_| v < 230));
        }
    }
    assert!(t.s.sonde.len() as usize <= KEEP);
    if !matches!(t.screen(), Screen::Sonde(_) | Screen::Entry(_)) {
        t.open(Dest::Sondes);
    }
    t.texts();
    t.readback();
}

/// Any frames, keys, knob turns and waits: nothing panics, no text is cut off, the list stays its size, and a good frame
/// after it all still shows.
#[test]
fn fuzz_sonde_screen() {
    Fuzz::new("sonde screen", 0x5000_0409, 60).slow_ms(20_000).run(
        |r| {
            let n = r.range(4, 120);
            r.bytes(n)
        },
        |b| {
            let mut t = sondes(b.first().is_some_and(|x| x & 1 != 0));
            b.as_chunks::<2>().0.iter().for_each(|&[op, v]| happen(&mut t, op, v));
            hear(&mut t, &frame(&said()));
            let all: std::vec::Vec<_> = (0..t.s.sonde.len()).filter_map(|i| t.s.sonde.get(i)).collect();
            assert!(all.iter().any(|s| s.serial() == b"T9990001" && s.number == 7_000));
        },
    );
}

/// The clock going on by hours and days, and starting again after 49: every age is right or at least a sane one, and
/// frames go on being taken.
#[test]
fn sonde_clock() {
    let mut t = sondes(false);
    // (the App's clock put a minute before its end, as after 49 days on)
    t.t = u32::MAX - 60_000;
    t.app.tick(t.t, &t.live, &t.s);
    hear(&mut t, &frame(&said()));
    for (ms, want) in [(30_000u32, "30 s"), (90_000, "2 min"), (3 * 3_600_000, "3 h")] {
        t.t = t.t.wrapping_add(ms);
        t.app.tick(t.t, &t.live, &t.s);
        t.draw();
        t.shows(want);
    }
    assert!(t.app.now / 1000 < SECONDS / 2, "past the clock's end");
    hear(&mut t, &frame(&said()));
    t.shows("0 s");
}
