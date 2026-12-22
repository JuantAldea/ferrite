//! Fields to things a person reads: who, where, how fast, how cold.

mod common;

use common::*;
use urs41::frame::id;
use urs41::{crc16, Calib, Date, Frame, GpsTime, Lla, Meas, Position, Status};

fn frame_with(id: u8, data: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8; 320];
    f[57] = id;
    f[58] = data.len() as u8;
    f[59..59 + data.len()].copy_from_slice(data);
    f[59 + data.len()..61 + data.len()].copy_from_slice(&crc16(data).to_le_bytes());
    f
}

/// Every field of the status block, from the model's frame.
#[test]
fn status_fields() {
    let f = standard();
    let s = Frame::new(&f).unwrap().status().unwrap();
    let mut piece = [0; 16];
    piece[8..15].copy_from_slice(b"FERRITE");
    let want = Status { number: 1234, serial: *b"N0CALL  ", battery_dv: 29, bits: 0, flags: 0x0801, crypto: 0, board_c: 21, errors: 0, heater: 150, power: 3, last_piece: 50, piece_index: 33, piece };
    assert_eq!(s, want);
    assert_eq!(s.serial(), Some("N0CALL"));
    assert!(s.in_flight() && !s.descending() && !s.battery_low());
}

/// The three flags each on its own bit, and a board below zero.
#[test]
fn status_flags() {
    let s = |flags| Status { flags, ..Status::default() };
    let read = |s: Status| (s.in_flight(), s.descending(), s.battery_low());
    assert_eq!(read(s(0)), (false, false, false));
    assert_eq!(read(s(1)), (true, false, false));
    assert_eq!(read(s(1 << 1)), (false, true, false));
    assert_eq!(read(s(1 << 12)), (false, false, true));
    let mut f = standard();
    let mut d = f[59..99].to_vec();
    d[0x10] = 0xF6;
    f = frame_with(id::STATUS, &d);
    assert_eq!(Frame::new(&f).unwrap().status().unwrap().board_c, -10);
}

/// A serial goes on the screen and into the log, so only printable ASCII does.
#[test]
fn serials_are_printable() {
    let s = |serial: &[u8; 8]| Status { serial: *serial, ..Status::default() };
    assert_eq!(s(b"T1250448").serial(), Some("T1250448"));
    assert_eq!(s(b"AB1     ").serial(), Some("AB1"));
    for bad in [b"T12\x00\x00\x00\x00\x00", b"T125044\x7F", b"T\x1B[2J  1", b"T125044\xC3", b"        "] {
        assert_eq!(s(bad).serial(), None, "{bad:?}");
    }
}

#[test]
fn measurements() {
    let f = standard();
    let m = Frame::new(&f).unwrap().meas().unwrap();
    assert_eq!(m.counts, [[170206, 132352, 191917], [556984, 489593, 557883], [166311, 132351, 191918], [329520, 287401, 414470]]);
    assert_eq!(m.pressure_sensor_cc, 2345);
}

#[test]
fn gps_time() {
    let f = standard();
    let t = Frame::new(&f).unwrap().gps_time().unwrap();
    assert_eq!((t.week, t.ms_of_week), (2400, 345_678_000));
    assert_eq!((t.satellites[0], t.satellites[11]), ((1, 0x70), (12, 0x7B)));
    // 2021-08-16 23:40:31 UTC
    let t = GpsTime { week: 2171, ms_of_week: 171_649_000, satellites: [(0, 0); 12] };
    assert_eq!(t.unix(18), 1_629_157_231);
    // the first second of a week is still the week before in UTC
    let t = GpsTime { week: 2171, ms_of_week: 0, satellites: [(0, 0); 12] };
    assert_eq!(t.unix(18), 1_628_985_600 - 18);
    // and back, to the epoch and the last second a u32 holds
    for utc in [1_629_157_231, 1_628_985_582, 1_628_985_581, 315_964_800, u32::MAX - 18] {
        let t = GpsTime::from_unix(utc, 18);
        assert!(t.unix(18) == utc && t.ms_of_week < 604_800_000, "{utc}: {t:?}");
    }
    assert_eq!(GpsTime::from_unix(0, 18), GpsTime::default());
}

/// The model's position block, as numbers and as a place: 48.2 N, 16.37 E, 12 345 m; 10 m/s east, 5 south, 5.2 up.
#[test]
fn position_and_movement() {
    let f = standard();
    let p = Frame::new(&f).unwrap().position().unwrap();
    assert_eq!(p, Position { cm: [409440083, 120271853, 474093079], cm_s: [408, 1162, 54], satellites: 9, speed_accuracy: 3, pdop_d: 17 });
    let m = p.motion();
    assert!(m.speed_cm_s.abs_diff(1118) <= 3, "{m:?}");
    assert!(m.course.abs_diff(117) <= 1, "{m:?}");
    assert!((m.climb_cm_s - 520).abs() <= 3, "{m:?}");
}

/// Metres apart, near enough for two places close together.
fn apart(a: Lla, b: Lla) -> f64 {
    let north = (a.lat_e7 as f64 - b.lat_e7 as f64) * 0.011132;
    let turn = (a.lon_e7 as f64 - b.lon_e7 as f64 + 5.4e9).rem_euclid(3.6e9) - 1.8e9;
    let east = turn * 0.011132 * (a.lat_e7 as f64 * 1e-7).to_radians().cos();
    north.hypot(east).hypot(a.alt_m as f64 - b.alt_m as f64)
}

const PLACES: [(Lla, [i32; 3]); 7] = [
    (Lla { lat_e7: 0, lon_e7: 0, alt_m: 0 }, [637813700, 0, 0]),
    (Lla { lat_e7: 482000000, lon_e7: 163700000, alt_m: 12345 }, [409440083, 120271853, 474093079]),
    (Lla { lat_e7: -338688000, lon_e7: 1512093000, alt_m: 35000 }, [-467151994, 256720248, -355387764]),
    (Lla { lat_e7: 641466000, lon_e7: -219426000, alt_m: 150 }, [258691458, -104216788, 571699531]),
    (Lla { lat_e7: -548000000, lon_e7: -683000000, alt_m: 27000 }, [136820082, -343813685, -521064433]),
    (Lla { lat_e7: 782300000, lon_e7: 154000000, alt_m: 10 }, [125836671, 34661194, 622223474]),
    (Lla { lat_e7: 1000, lon_e7: -1799999000, alt_m: 1000 }, [-637913700, -1113, 1106]),
];

/// All four quarters of the earth, near a pole, beside the 180th meridian: within 3 m, which f32 can do.
#[test]
fn places_on_the_earth() {
    for (want, cm) in PLACES {
        let got = Position { cm, satellites: 8, ..Position::default() }.lla();
        assert!(apart(got, want) <= 3.0, "{got:?}, want {want:?}");
        assert!((-1_800_000_000..=1_800_000_000).contains(&got.lon_e7));
    }
}

/// Anywhere at all, from the sea to 40 km up, against 64-bit arithmetic the other way.
#[test]
fn places_all_over() {
    let mut r = ferrite_fuzzkit::Rng::new(1);
    let mut part = || r.u64() as f64 / u64::MAX as f64;
    for _ in 0..20_000 {
        let (lat, lon, h) = (part() * 180.0 - 90.0, part() * 360.0 - 180.0, part() * 40_000.0);
        let ((s, c), (sin_lon, cos_lon)) = (lat.to_radians().sin_cos(), lon.to_radians().sin_cos());
        let e2 = 6.694_379_990_14e-3;
        let n = 6_378_137.0 / (1.0 - e2 * s * s).sqrt();
        let cm = [(n + h) * c * cos_lon, (n + h) * c * sin_lon, (n * (1.0 - e2) + h) * s].map(|v| (v * 100.0).round() as i32);
        let got = Position { cm, satellites: 8, ..Position::default() }.lla();
        let want = Lla { lat_e7: (lat * 1e7) as i32, lon_e7: (lon * 1e7) as i32, alt_m: h.round() as i32 };
        assert!(apart(got, want) <= 4.0, "{got:?}, want {want:?}");
    }
}

/// And back, for our own frames.
#[test]
fn places_to_earth_axes() {
    for (at, want) in PLACES {
        let p = Position::from_lla(at, Default::default(), 8);
        let d = (0..3).map(|i| (p.cm[i] as f64 - want[i] as f64).powi(2)).sum::<f64>().sqrt();
        assert!(d <= 300.0, "{at:?}: {:?}, want {want:?}", p.cm);
        assert_eq!((p.cm_s, p.satellites), ([0; 3], 8));
    }
}

/// A movement survives both ways, all round the compass, going up and down.
#[test]
fn movement_there_and_back() {
    for (at, _) in PLACES {
        for course in (0..360).step_by(30) {
            for climb_cm_s in [-3000, 0, 500] {
                let want = urs41::Motion { speed_cm_s: 2500, course, climb_cm_s };
                let got = Position::from_lla(at, want, 8).motion();
                let turn = (got.course as i32 - course as i32).rem_euclid(360);
                assert!(got.speed_cm_s.abs_diff(2500) <= 5 && (got.climb_cm_s - climb_cm_s).abs() <= 5 && (turn <= 1 || turn >= 359) && got.course < 360, "{at:?}: {got:?}, want {want:?}");
            }
        }
    }
}

/// No fix is no position, not a place in the Gulf of Guinea or the middle of the earth.
#[test]
fn no_fix_no_position() {
    let block = |cm: [i32; 3], satellites| {
        let mut d: Vec<u8> = cm.iter().flat_map(|v| v.to_le_bytes()).collect();
        d.extend([0, 0, 0, 0, 0, 0, satellites, 0, 0]);
        frame_with(id::GPS_POSITION, &d)
    };
    let cm = PLACES[1].1;
    assert!(Frame::new(&block(cm, 4)).unwrap().position().is_some());
    assert!(Frame::new(&block(cm, 3)).unwrap().position().is_none());
    assert!(Frame::new(&block([0; 3], 9)).unwrap().position().is_none());
}

/// The newer position block: the same place and movement in its first 18 bytes, then a date. It counts no satellites, so
/// only zeros are no fix; one of another length isn't known. The short measurements are the long ones without pressure.
#[test]
fn newer_blocks() {
    let old = standard();
    let old = Frame::new(&old).unwrap();
    let mut d = old.block(id::GPS_POSITION).unwrap()[..18].to_vec();
    d.extend([0xEA, 0x07, 12, 29, 23, 59, 58, 97]); // 2026
    d.extend([0; 12]);
    let f = frame_with(id::GNSS_POSITION, &d);
    let f = Frame::new(&f).unwrap();
    let want = old.position().unwrap();
    assert_eq!(f.position(), Some(Position { satellites: 0, speed_accuracy: 0, pdop_d: 0, ..want }));
    assert_eq!((f.position().unwrap().lla(), f.position().unwrap().motion()), (want.lla(), want.motion()));
    assert_eq!(f.date(), Some(Date { year: 2026, month: 12, day: 29, hour: 23, minute: 59, second: 58, centis: 97 }));
    assert!(f.has_position() && !f.encrypted() && old.date().is_none());

    let none = frame_with(id::GNSS_POSITION, &[0; 38]);
    let none = Frame::new(&none).unwrap();
    assert!(none.has_position() && none.position().is_none());
    for len in [21, 37, 39] {
        let f = frame_with(id::GNSS_POSITION, &vec![1; len]);
        let f = Frame::new(&f).unwrap();
        assert!(!f.has_position() && f.position().is_none() && f.date().is_none(), "{len} bytes");
    }

    let long = old.meas().unwrap();
    let f = frame_with(id::MEAS_SHORT, &old.block(id::MEAS).unwrap()[..27]);
    let short = Frame::new(&f).unwrap().meas().unwrap();
    assert_eq!((&short.counts[..3], short.counts[3], short.pressure_sensor_cc), (&long.counts[..3], [0; 3], 0));
    let mut c = Calib::new();
    (0..51).for_each(|i| assert!(c.add(&piece(i))));
    assert_eq!(c.temperature(&short), c.temperature(&long));
    for len in [26, 28, 42] {
        assert!(Frame::new(&frame_with(id::MEAS_SHORT, &vec![1; len])).unwrap().meas().is_none(), "{len} bytes");
    }
}

/// Every day from GPS time's first to 2099's last follows the one before it, leap days and all; and the time of day.
#[test]
fn dates() {
    let long = |y: u16| y % 4 == 0;
    let mut want = Date { year: 1980, month: 1, day: 6, ..Date::default() };
    for days in 0..43_825 {
        let t = GpsTime { week: (days / 7) as u16, ms_of_week: days % 7 * 86_400_000, ..GpsTime::default() };
        assert_eq!(t.date(), want, "day {days}");
        want.day += 1;
        let last = [31, 28 + long(want.year) as u8, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][want.month as usize - 1];
        if want.day > last {
            (want.month, want.day) = (want.month % 12 + 1, 1);
            want.year += (want.month == 1) as u16;
        }
    }
    assert_eq!((want.year, want.month, want.day), (2100, 1, 1));
    // 2021-08-16 23:40:49.28 GPS
    let t = GpsTime { week: 2171, ms_of_week: 171_649_287, ..GpsTime::default() };
    assert_eq!(t.date(), Date { year: 2021, month: 8, day: 16, hour: 23, minute: 40, second: 49, centis: 28 });
    // nonsense gives something, and no panic
    GpsTime { week: u16::MAX, ms_of_week: u32::MAX, ..GpsTime::default() }.date();
}

/// Any 21 bytes give some answer: no panic, no division by zero (the earth's centre, its axis, the largest numbers).
#[test]
fn absurd_positions() {
    for cm in [[0, 0, 1], [1, 0, 0], [0, 0, i32::MAX], [0, 0, i32::MIN], [i32::MIN; 3], [i32::MAX; 3], [0, 0, 635675231]] {
        for cm_s in [[0; 3], [i16::MIN; 3], [i16::MAX; 3]] {
            let p = Position { cm, cm_s, satellites: 9, ..Position::default() };
            let (at, m) = (p.lla(), p.motion());
            assert!((-900_000_000..=900_000_000).contains(&at.lat_e7) && m.course < 360, "{cm:?}: {at:?} {m:?}");
        }
    }
}

/// The RS41-SGM: its own block instead of position and measurements. Named as encrypted, not shown as "no fix".
#[test]
fn encrypted_sondes() {
    for (crypto, want) in [(0, false), (1, false), (2, false), (3, true), (4, true)] {
        let f = standard();
        let mut d = f[59..99].to_vec();
        d[0x0F] = crypto;
        let f = frame_with(id::STATUS, &d);
        let f = Frame::new(&f).unwrap();
        assert_eq!(f.encrypted(), want, "mode {crypto}");
        assert_eq!(f.status().unwrap().serial(), Some("N0CALL"));
    }
    // the status block lost: the encrypted block alone says it
    let f = frame_with(id::CRYPTO, &[0x5A; 167]);
    assert!(Frame::new(&f).unwrap().encrypted());
}

/// The status that carries piece `i` of the made-up sonde's calibration.
fn piece(i: usize) -> Status {
    let c = calibration();
    Status { serial: *b"N0CALL  ", last_piece: 50, piece_index: i as u8, piece: c[i * 16..i * 16 + 16].try_into().unwrap(), ..Status::default() }
}

fn the_meas() -> Meas {
    Frame::new(&standard()).unwrap().meas().unwrap()
}

/// 51 frames, joined halfway through the sonde's cycle: everything known, and the temperatures the model gives.
#[test]
fn calibration_comes_in_pieces() {
    let mut c = Calib::new();
    assert_eq!((c.pieces(), c.model(), c.frequency_khz(), c.temperature(&the_meas())), (0, None, None, None));
    for i in (30..51).chain(0..30) {
        assert!(c.add(&piece(i)));
        assert!(!c.add(&piece(i)), "piece {i} again isn't new");
    }
    assert_eq!(c.pieces(), 51);
    assert_eq!(c.model(), Some("FERRITE"));
    assert_eq!(c.frequency_khz(), Some(403_500));
    let (air, hum) = (c.temperature(&the_meas()).unwrap(), c.humidity_sensor_temperature(&the_meas()).unwrap());
    assert!((air + 1.4353).abs() < 0.01, "{air}");
    assert!((hum - 2.6932).abs() < 0.01, "{hum}");
}

/// The air's temperature needs bytes 0x3D to 0x74 (pieces 3 to 7) and no others; the model needs its own two.
#[test]
fn temperature_needs_its_own_pieces() {
    for missing in 3..=7 {
        let mut c = Calib::new();
        (3..=7).filter(|&i| i != missing).for_each(|i| assert!(c.add(&piece(i))));
        assert_eq!(c.temperature(&the_meas()), None, "without piece {missing}");
        c.add(&piece(missing));
        assert!(c.temperature(&the_meas()).is_some());
        assert_eq!((c.humidity_sensor_temperature(&the_meas()), c.model()), (None, None));
    }
}

/// Counts, the pressure sensor's 1/100 °C and the height, on the way up; then what tools/vectors.py makes of them: the
/// air's °C, hPa, and % with that pressure and with the height's.
type OnTheWay = ([u32; 4], i16, i32, f32, f32, f32, f32);
#[rustfmt::skip]
static ON_THE_WAY: [OnTheWay; 7] = [
    ([176000, 562500, 171200, 311200], 2345, 120, 7.623, 1011.559, 67.537, 67.477),
    ([168000, 564500, 163900, 315100], 1800, 2500, -4.876, 760.824, 97.618, 97.616),
    ([160000, 563000, 156700, 322000], 900, 5600, -17.316, 517.400, 90.065, 90.169),
    ([148000, 560100, 146500, 340900], -650, 10300, -35.867, 265.311, 79.703, 79.902),
    ([138000, 556600, 140300, 382700], -1400, 15800, -51.226, 123.297, 62.622, 63.271),
    ([139000, 555700, 141500, 559700], -2100, 24000, -49.694, 33.949, 40.554, 40.732),
    ([143000, 555300, 145600, 1080500], -2550, 33500, -43.558, 5.526, 26.431, 26.384),
];

/// Those counts, between the made-up sonde's own references.
fn on_the_way(at: &OnTheWay) -> Meas {
    let mut m = Meas { pressure_sensor_cc: at.1, ..the_meas() };
    at.0.iter().zip(&mut m.counts).for_each(|(n, c)| c[0] = *n);
    m
}

/// The made-up sonde's calibration, all but `missing`, as an RS41-SGP's (it has the pressure sensor) or an RS41-SG's.
fn calib(barometer: bool, missing: Option<usize>) -> Calib {
    let mut c = Calib::new();
    let model = |i| match i {
        0x21 if barometer => *b"        RS41-SGP",
        0x21 => *b"        RS41-SG ",
        0x22 => [b' '; 16],
        _ => piece(i).piece,
    };
    (0..51).filter(|&i| Some(i) != missing).for_each(|i| assert!(c.add(&Status { piece: model(i), ..piece(i) })));
    c
}

/// Humidity and pressure from the ground to 33 km, against a model in double precision that shares no code with this:
/// every coefficient of theirs is in use. Without a pressure sensor the height says how thin the air is.
#[test]
fn humidity_and_pressure() {
    let (sgp, sg) = (calib(true, None), calib(false, None));
    for x in &ON_THE_WAY {
        let (m, alt, near) = (on_the_way(x), x.2, |a: Option<f32>, b: f32, by: f32| assert!(a.is_some_and(|a| (a - b).abs() < by), "{a:?}, not {b}, at {} m", x.2));
        near(sgp.temperature(&m), x.3, 0.01);
        near(sgp.pressure(&m), x.4, 0.05);
        near(sgp.humidity(&m, Some(alt)), x.5, 0.03);
        near(sgp.humidity(&m, None), x.5, 0.03);
        assert_eq!((sg.pressure(&m), sg.humidity(&m, None)), (None, None), "no sensor, and no height");
        near(sg.humidity(&m, Some(alt)), x.6, 0.03);
        // the newer blocks have no pressure: as a sonde without the sensor
        let short = Meas { counts: [m.counts[0], m.counts[1], m.counts[2], [0; 3]], pressure_sensor_cc: 0 };
        assert_eq!(sgp.pressure(&short), None);
        near(sgp.humidity(&short, Some(alt)), x.6, 0.03);
    }
}

/// Each reading needs its own pieces and no others.
#[test]
fn humidity_and_pressure_need_their_own_pieces() {
    let m = on_the_way(&ON_THE_WAY[1]);
    for missing in 0..51 {
        let c = calib(true, Some(missing));
        assert_eq!(c.pressure(&m).is_none(), matches!(missing, 33 | 34 | 37..=42), "without piece {missing}");
        assert_eq!(c.humidity(&m, Some(2_500)).is_none(), matches!(missing, 3..=20 | 42..=46), "without piece {missing}");
    }
}

/// A little under 0 % or over 100 is a sensor's error and shows as those; far off, a broken sensor or a calibration of
/// nonsense is no reading at all, and never NaN.
#[test]
fn no_humidity_or_pressure_from_nonsense() {
    let c = calib(true, None);
    let with = |humidity: u32, pressure: u32| {
        let mut m = on_the_way(&ON_THE_WAY[0]);
        (m.counts[1][0], m.counts[3][0]) = (humidity, pressure);
        (c.humidity(&m, Some(120)), c.pressure(&m))
    };
    assert_eq!(with(554_600, 311_200).0, Some(0.0));
    assert_eq!(with(566_500, 311_200).0, Some(100.0));
    for broken in [0, 0xFF_FFFF] {
        assert_eq!(with(broken, 311_200).0, None, "{broken}");
    }
    // (at its low reference and under it; its high one is a height no balloon reaches)
    for broken in [0, 287_401, 300_000] {
        assert_eq!(with(562_500, broken).1, None, "{broken}");
    }
    let mut m = on_the_way(&ON_THE_WAY[0]);
    m.counts[1] = [562_500, 489_593, 489_593];
    m.counts[3] = [311_200, 414_470, 414_470];
    assert_eq!((c.humidity(&m, Some(120)), c.pressure(&m)), (None, None), "two references the same");
    assert_eq!((c.humidity(&Meas::default(), Some(120)), c.pressure(&Meas::default())), (None, None));
    let mut c = Calib::new();
    (0..51).for_each(|i| assert!(c.add(&Status { piece: [0xFF; 16], ..piece(i) })));
    assert_eq!((c.humidity(&the_meas(), Some(0)), c.pressure(&the_meas())), (None, None));
}

/// The model's name lies over two pieces, and real sondes fill it up with spaces; a blank one is none, nor is a
/// frequency of 0. The last piece changes as the sonde runs: the newest counts.
#[test]
fn model_and_frequency() {
    let with = |i: u8, piece: [u8; 16]| Status { serial: *b"N0CALL  ", piece_index: i, piece, ..Status::default() };
    let mut c = Calib::new();
    c.add(&with(0x21, *b"        RS41-SGP"));
    assert_eq!(c.model(), None, "half of it");
    c.add(&with(0x22, *b"  RSM421    P251"));
    assert_eq!(c.model(), Some("RS41-SGP"));
    c.add(&with(0x21, [b' '; 16]));
    assert_eq!(c.model(), None);
    c.add(&with(0x21, [0; 16]));
    assert_eq!((c.model(), c.pieces()), (None, 2));
    c.add(&with(0, [0; 16]));
    assert_eq!(c.frequency_khz(), None);
    c.add(&with(0, [0, 0, 0x80, 0x84, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    assert_eq!(c.frequency_khz(), Some(405_300));
}

/// Two sondes on one frequency: never one's readings with the other's calibration.
#[test]
fn another_sonde_starts_again() {
    let mut c = Calib::new();
    (0..51).for_each(|i| assert!(c.add(&piece(i))));
    assert!(c.add(&Status { serial: *b"N0CALL1 ", ..piece(4) }));
    assert_eq!((c.pieces(), c.model(), c.temperature(&the_meas())), (1, None, None));
    // also when what it sends is no piece
    (0..51).for_each(|i| assert!(c.add(&Status { serial: *b"N0CALL1 ", ..piece(i) }) != (i == 4)));
    assert!(c.temperature(&the_meas()).is_some());
    assert!(!c.add(&piece_past_the_end()));
    assert_eq!((c.serial(), c.pieces(), c.temperature(&the_meas())), (piece(0).serial, 0, None));
}

fn piece_past_the_end() -> Status {
    Status { piece_index: 51, ..piece(0) }
}

/// An index past the end is dropped, not written over something else.
#[test]
fn piece_index_out_of_range() {
    let mut c = Calib::new();
    for i in 51..=255 {
        assert!(!c.add(&Status { piece_index: i, piece: [0xFF; 16], ..piece(0) }), "piece {i}");
    }
    assert_eq!(c.pieces(), 0);
}

/// A sensor's two references reading the same, or a calibration of nonsense, is no temperature; never NaN.
#[test]
fn no_temperature_from_nonsense() {
    let mut c = Calib::new();
    (0..51).for_each(|i| assert!(c.add(&piece(i))));
    assert_eq!(c.temperature(&Meas::default()), None);
    // a broken sensor: far past its upper reference, or far under the lower
    for now in [0, 0xFF_FFFF] {
        let mut m = the_meas();
        (m.counts[0][0], m.counts[2][0]) = (now, now);
        assert_eq!((c.temperature(&m), c.humidity_sensor_temperature(&m)), (None, None), "{now}");
    }
    let mut c = Calib::new();
    (0..51).for_each(|i| assert!(c.add(&Status { piece: [0xFF; 16], ..piece(i) })));
    assert_eq!(c.temperature(&the_meas()), None);
    assert_eq!(c.model(), None, "not printable");
}

/// The made-up readings: 51 frames give a whole calibration with a good check; 21.0 °C from its pieces 3 to 7 on,
/// 1000 hPa from piece 42 and 45 % from piece 46.
#[test]
fn dummy_readings() {
    let mut c = Calib::new();
    let mut bytes = [[0; 16]; 51];
    for number in 1..=51 {
        let s = urs41::dummy::status(*b"N0CALL  ", number);
        assert_eq!((s.number, s.battery_dv, s.piece_index as u16, s.last_piece), (number, 30, number % 51, 50));
        assert!(c.add(&s));
        bytes[s.piece_index as usize] = s.piece;
        assert_eq!(c.temperature(&urs41::dummy::MEAS).is_some(), number >= 7);
        assert_eq!(c.pressure(&urs41::dummy::MEAS).is_some(), number >= 42);
        assert_eq!(c.humidity(&urs41::dummy::MEAS, None).is_some(), number >= 46);
    }
    let bytes = bytes.as_flattened();
    let check = crc16(&bytes[2..0x320]);
    assert_eq!(check.to_le_bytes(), bytes[..2], "CHECK is to be {check:#06X}");
    let (air, hum) = (c.temperature(&urs41::dummy::MEAS).unwrap(), c.humidity_sensor_temperature(&urs41::dummy::MEAS).unwrap());
    assert!((air - 21.0).abs() < 0.01 && (hum - 21.0).abs() < 0.01, "{air} {hum}");
    let (hpa, rh) = (c.pressure(&urs41::dummy::MEAS).unwrap(), c.humidity(&urs41::dummy::MEAS, None).unwrap());
    assert!((hpa - 1000.0).abs() < 0.01 && (rh - 45.0).abs() < 0.01, "{hpa} {rh}");
    assert_eq!((c.pieces(), c.model()), (51, Some("RS41-SGP")));
}
