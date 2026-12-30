//! Radiosondes (MENU 0 4 9): the list, a sonde's page and what each says when something can't be known; the frequency;
//! when the radio listens; and any frames, keys and time in any order.

use super::*;
use crate::data::{Fix, Pos};
use ferrite_core::freq::mhz;
use ferrite_core::msg::{ModeLive, RadioCmd};
use ferrite_core::sonde::{DEFAULT, KEEP, SECONDS};
use ferrite_core::sonde_sweep::Peak;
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
    const KEYS: [Key; 10] = [Key::Up, Key::Down, Key::Left, Key::Right, Key::Menu, Key::Exit, Key::Digit(4), Key::Digit(0), Key::Star, Key::Side(2)];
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
            t.live.mode = match v % 5 {
                0 | 1 => ModeLive::Sonde { freq: t.app.sonde_freq(), rssi: -100, open: v & 2 != 0 },
                2 | 3 => ModeLive::SondeSweep { sweeps: v, n: v % 9, peaks: core::array::from_fn(|i| Peak { freq: mhz(400) + v as u32 * 2_300 + i as u32 * 2_000, over: v }) },
                _ => ModeLive::Off,
            };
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

/// Something sending on the made-up band: its frequency, how far over the noise (dB), and a sonde's second: when its
/// frames start (ms), and until when it sends at all.
#[derive(Clone, Copy)]
struct OnAir {
    freq: u32,
    over: f32,
    /// None: a steady carrier.
    phase: Option<u32>,
    until: u32,
    serial: [u8; 8],
    /// Its frames come too damaged to read.
    weak: bool,
}

const ON: OnAir = OnAir { freq: 0, over: 20.0, phase: Some(0), until: u32::MAX, serial: *b"T9990001", weak: false };

/// A radio beside the app that sweeps and listens as the Radio and DSP tasks do, on a band with these sending.
struct Air {
    all: std::vec::Vec<OnAir>,
    sweep: Option<(ferrite_core::sonde_sweep::Sweep, f32)>,
    on: u32,
    /// On `on` since.
    since: u32,
    r: Rng,
    /// Every frequency listened on.
    tried: std::vec::Vec<u32>,
}

impl Air {
    fn new(all: &[OnAir], seed: u64) -> Self {
        Air { all: all.to_vec(), sweep: None, on: 0, since: 0, r: Rng::new(seed), tried: std::vec::Vec::new() }
    }

    fn noise(&mut self) -> f32 {
        (0..12).map(|_| self.r.byte() as f32 / 256.0).sum::<f32>() - 6.0
    }

    fn level(&mut self, f: u32, ms: u32) -> f32 {
        let mut db = -95.0 + 1.3 * self.noise();
        for x in self.all.clone() {
            let khz = f.abs_diff(x.freq) as f32 / 100.0;
            // as measured: 3 dB less at 5 kHz, 12 at 7.5, gone at 10
            let lost = if khz <= 5.0 { khz * 0.6 } else { 3.0 + (khz - 5.0) * 3.6 };
            let sends = ms < x.until && x.phase.is_none_or(|p| (ms + 1000 - p) % 1000 < 600);
            if sends && khz < 15.0 {
                db = db.max(-95.0 + x.over - lost);
            }
        }
        db
    }

    /// `ms` go by, in slices of 20.
    fn run(&mut self, t: &mut T, ms: u32) {
        for _ in 0..ms / 20 {
            for c in t.cmds() {
                match c {
                    RadioCmd::SondeRx(f) => {
                        (self.sweep, self.on, self.since) = (None, f, t.t);
                        self.tried.push(f);
                    }
                    RadioCmd::SondeSweep => {
                        (self.sweep, self.on) = (Some((ferrite_core::sonde_sweep::Sweep::new(), 0.0)), 0);
                        t.live.mode = ModeLive::SondeSweep { sweeps: 0, n: 0, peaks: Default::default() };
                    }
                    _ => {}
                }
            }
            if let Some((mut s, mut left)) = self.sweep.take() {
                left += 20.0;
                while left >= 3.6 {
                    left -= 3.6;
                    let level = self.level(s.point().unwrap(), t.t);
                    s.read(((level + 160.0) * 2.0) as u16);
                    if s.point().is_none() {
                        if let ModeLive::SondeSweep { sweeps, n, peaks } = &mut t.live.mode {
                            (*sweeps, *n, *peaks) = (sweeps.wrapping_add(1).max(1), s.peaks().len() as u8, Default::default());
                            peaks[..s.peaks().len()].copy_from_slice(s.peaks());
                        }
                        s = ferrite_core::sonde_sweep::Sweep::new();
                    }
                }
                self.sweep = Some((s, left));
            } else if self.on != 0 {
                t.live.mode = ModeLive::Sonde { freq: self.on, rssi: -95, open: true };
                for x in self.all.clone() {
                    let Some(p) = x.phase else { continue };
                    let into = (t.t + 1000 - p) % 1000;
                    // a frame just ended: heard if the radio was there for all of it, and read if near enough
                    if (600..620).contains(&into) && t.t < x.until && t.t - self.since >= 640 && self.on.abs_diff(x.freq) <= 500 {
                        let mut f = frame(&Telemetry { status: Status { serial: x.serial, number: (t.t / 1000) as u16, ..Status::default() }, ..said() });
                        if x.weak || self.on.abs_diff(x.freq) > 300 {
                            f[8..].iter_mut().step_by(3).for_each(|b| *b ^= 0x5A);
                        }
                        t.app.sonde_heard(&t.s, &mut f);
                    }
                }
            }
            t.t += 20;
            t.app.tick(t.t, &t.live, &t.s);
        }
        t.draw();
    }

    /// Until the scan ends by itself; how long it took, ms.
    fn ends(&mut self, t: &mut T, max: u32) -> Option<u32> {
        let from = t.t;
        while t.app.radio.sonde_scan.is_some() {
            if t.t - from > max {
                return None;
            }
            self.run(t, 100);
        }
        self.run(t, 100);
        Some(t.t - from)
    }
}

/// SIDE2 on the list: over the band, each strong spot listened to, the sondes in the list; it ends on the strongest.
#[test]
fn a_scan_finds_them() {
    let mut t = sondes(false);
    let on = |freq, over, phase, serial: &[u8; 8]| OnAir { freq, over, phase: Some(phase), serial: *serial, ..ON };
    let mut air = Air::new(
        &[
            OnAir { freq: mhz(400), over: 25.0, phase: None, ..ON }, // a carrier, the strongest of all
            on(mhz(401) + 29_500, 12.0, 300, b"T9990001"),
            on(mhz(404) + 8_000, 22.0, 900, b"T9990002"),
            on(mhz(405) + 90_500, 15.0, 50, b"T9990003"),
        ],
        7,
    );
    air.run(&mut t, 500);
    assert_eq!(t.app.screen.hints(&t.app).as_slice()[2], ("SIDE2", "Scan"));
    t.tap(Key::Side(2));
    air.run(&mut t, 1000);
    assert_eq!(t.app.screen.hints(&t.app).as_slice()[2], ("SIDE2", "Stop"));
    t.shows("400-406 scanning");
    t.shows("Scanning 400-406 MHz");
    assert!(line(&t).contains("scan=\"sweep\"") && line(&t).contains("radio=0"), "{}", line(&t));
    air.run(&mut t, 4000);
    t.shows("400.000 scanning"); // the highest first
    assert!(line(&t).contains("scan=\"400.000\""), "{}", line(&t));
    let took = air.ends(&mut t, 20_000).expect("it ends");
    assert!(took < 12_000, "{took} ms");
    assert_eq!((t.s.sonde.len(), t.app.sonde_freq()), (3, mhz(404) + 8_000));
    t.wait(1000);
    t.shows("404.080 receiving");
    assert_eq!(air.on, mhz(404) + 8_000);
    // and it listens on there
    let n = t.s.sonde.frames_on(mhz(404) + 8_000);
    air.run(&mut t, 5000);
    assert!(t.s.sonde.frames_on(mhz(404) + 8_000) >= n + 4);
}

/// Nothing there, or nothing that is a sonde: it goes on until SIDE2, and then the screen is back where it was. A steady
/// carrier is listened to once a minute, not every round.
#[test]
fn a_scan_that_finds_nothing() {
    let mut t = sondes(false);
    t.app.sonde_tune(mhz(402) + 30_000).unwrap();
    let mut air = Air::new(&[OnAir { freq: mhz(403) + 50_000, over: 25.0, phase: None, ..ON }], 3);
    air.run(&mut t, 500);
    t.tap(Key::Side(2));
    air.run(&mut t, 55_000);
    assert!(t.app.radio.sonde_scan.is_some() && t.s.sonde.is_empty());
    assert_eq!(air.tried.iter().filter(|f| **f == mhz(403) + 50_000).count(), 1);
    air.run(&mut t, 20_000);
    assert_eq!(air.tried.iter().filter(|f| **f == mhz(403) + 50_000).count(), 2);
    t.tap(Key::Star); // the screen went dark meanwhile: a key only wakes it
    t.tap(Key::Side(2));
    air.run(&mut t, 200);
    assert!(t.app.radio.sonde_scan.is_none());
    assert_eq!((air.on, t.app.sonde_freq()), (mhz(402) + 30_000, mhz(402) + 30_000));
    t.wait(1000);
    t.shows("402.300 receiving");
}

/// A sonde whose frames can't be read is tried every round, for it is one; once they can, the scan ends there. One that
/// falls silent before it is listened to is passed over.
#[test]
fn a_weak_sonde_and_one_that_goes() {
    let mut t = sondes(false);
    let f = mhz(401) + 20_000;
    let mut air = Air::new(&[OnAir { freq: f, weak: true, ..ON }, OnAir { freq: mhz(405), over: 30.0, until: t.t + 5_000, serial: *b"T9990009", ..ON }], 5);
    air.run(&mut t, 500);
    t.tap(Key::Side(2));
    air.run(&mut t, 40_000);
    assert!(t.app.radio.sonde_scan.is_some() && t.s.sonde.is_empty());
    assert_eq!(air.tried.iter().filter(|x| **x == mhz(405)).count(), 1);
    assert!((3..=5).contains(&air.tried.iter().filter(|x| **x == f).count()), "{:?}", air.tried);
    air.all[0].weak = false;
    assert!(air.ends(&mut t, 15_000).is_some());
    assert_eq!((t.s.sonde.len(), t.app.sonde_freq()), (1, f));
}

/// What goes by the screen's own frequency stops a scan and has it back first: ◀▶, a typed one, # and PTT, which never
/// sends where the scan was. Leaving ends it too.
#[test]
fn keys_in_a_scan() {
    let own = mhz(402) + 30_000;
    for wait in [2_000, 6_000] {
        for k in [Key::Right, Key::Left, Key::Digit(4), Key::Hash, Key::Exit] {
            let mut t = sondes(false);
            t.app.sonde_tune(own).unwrap();
            let mut air = Air::new(&[OnAir { freq: mhz(405), phase: None, ..ON }], 1);
            air.run(&mut t, 200);
            t.tap(Key::Side(2));
            air.run(&mut t, wait);
            assert_eq!(t.app.radio.sonde_scan.unwrap().sweeping(), wait == 2_000);
            t.tap(k);
            assert!(t.app.radio.sonde_scan.is_none(), "{k:?}");
            let to = match k {
                Key::Right => own + 1_000,
                Key::Left => own - 1_000,
                _ => own,
            };
            assert_eq!(t.app.sonde_freq(), to, "{k:?}");
            air.run(&mut t, 200);
            assert_eq!(air.on, if k == Key::Exit { 0 } else { to }, "{k:?}");
        }
        let mut t = sondes(false);
        t.app.sonde_tune(own).unwrap();
        t.app.set.extend_tx = true;
        let mut air = Air::new(&[OnAir { freq: mhz(405), phase: None, ..ON }], 1);
        air.run(&mut t, 200);
        t.tap(Key::Side(2));
        air.run(&mut t, wait);
        t.ptt(true);
        assert!(t.app.radio.sonde_scan.is_none());
        assert_eq!((t.name(), t.app.sonde_freq()), ("Sonde TX", own));
        t.ptt(false);
    }
}

/// Any frequency in 5 kHz steps, any moment of its second, one or two of them, as weak as the test sender's lowest power:
/// found in one round nearly always, and on the right frequency.
#[test]
fn scans_at_random() {
    let mut r = Rng::new(0x5CA7);
    let (mut slow, n) = (0, 150);
    for k in 0..n {
        let mut t = sondes(false);
        let mut one = |serial: &[u8; 8]| OnAir { freq: mhz(400) + 1_000 + r.u32() % 1_190 * 500, over: 11.0 + (r.byte() % 20) as f32, phase: Some(r.u32() % 1000), serial: *serial, ..ON };
        let mut all = std::vec![one(b"T9990001")];
        if k % 2 == 1 {
            let b = one(b"T9990002");
            if b.freq.abs_diff(all[0].freq) > 3_000 {
                all.push(b);
            }
        }
        let mut air = Air::new(&all, k as u64 + 1);
        air.run(&mut t, 200);
        t.tap(Key::Side(2));
        let took = air.ends(&mut t, 30_000).unwrap_or_else(|| panic!("{k}: not found"));
        slow += (took > 9_500 || (t.s.sonde.len() as usize) < all.len()) as usize;
        assert!(all.iter().any(|x| x.freq == t.app.sonde_freq()), "{k}: {} of {:?}", t.app.sonde_freq(), all.iter().map(|x| x.freq).collect::<std::vec::Vec<_>>());
    }
    assert!(slow * 20 <= n, "{slow} of {n} took more than a round, or missed one of two");
}
