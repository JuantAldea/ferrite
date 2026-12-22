//! Whatever is on the air: no panic, no hang, nothing out of range (digimodes/FUZZING.md).

mod common;

use common::*;
use ferrite_fuzzkit::{bytes_to_samples, mutate, samples_to_bytes, Fuzz};
use urs41::{ring, rs, serial_from_callsign, Bank, Calib, Frame, Receiver, Status, Telemetry, EXTENDED, STANDARD};

/// Everything a screen would read from a frame.
fn read_all(f: &[u8]) {
    let f = Frame::new(f).unwrap();
    assert!(f.blocks().count() <= EXTENDED / 4);
    f.xdata().for_each(|x| assert!(x.len() <= 255));
    let _ = f.encrypted();
    if let Some(s) = f.status() {
        assert!(s.serial().is_none_or(|t| !t.is_empty() && t.bytes().all(|c| (0x20..0x7F).contains(&c))));
    }
    if let Some(t) = f.gps_time() {
        let _ = (t.unix(18), t.date());
    }
    assert!(f.has_position() || f.position().is_none() && f.date().is_none());
    if let Some(p) = f.position() {
        assert!((-900_000_000..=900_000_000).contains(&p.lla().lat_e7) && p.motion().course < 360);
    }
    let _ = f.meas();
}

/// Frames bent every way, before and after correction; their CRCs sometimes made good again, to get past them.
#[test]
fn fuzz_rs41_frame() {
    let mut newer = [0; STANDARD];
    let s = standard();
    let s = Frame::new(&s).unwrap();
    Telemetry { status: s.status().unwrap(), meas: s.meas().unwrap(), time: s.gps_time().unwrap(), position: s.position().unwrap() }.write_newer(&mut newer);
    let seeds = [standard(), extended(), newer.to_vec()];
    Fuzz::new("rs41_frame", 0x4_1041, 4000).run(
        |r| {
            let mut f = r.pick(&seeds).clone();
            mutate(r, &mut f, EXTENDED, &seeds);
            f.resize(*r.pick(&[STANDARD, EXTENDED]), 0);
            if r.one_in(2) {
                let mut p = 57;
                while p + 4 <= f.len() && p + 4 + f[p + 1] as usize <= f.len() {
                    let end = p + 2 + f[p + 1] as usize;
                    let crc = urs41::crc16(&f[p + 2..end]);
                    f[end..end + 2].copy_from_slice(&crc.to_le_bytes());
                    p = end + 2;
                }
            }
            f
        },
        |f| {
            // a regression file may have any length
            let mut f = f.to_vec();
            f.resize(if f.len() > STANDARD { EXTENDED } else { STANDARD }, 0);
            read_all(&f);
            let came = f.clone();
            let fixed = rs::correct(&mut f);
            assert!(fixed.iter().flatten().all(|&n| n as usize <= rs::MAX_ERRORS));
            assert_eq!(f.iter().zip(&came).filter(|(a, b)| a != b).count(), fixed.iter().flatten().map(|&n| n as usize).sum::<usize>());
            let again = rs::correct(&mut f.clone());
            assert!(fixed.iter().zip(again).all(|(a, b)| a.map(|_| 0) == b), "a corrected codeword has nothing left to correct");
            read_all(&f);
        },
    );
}

/// Any pieces, any counts: a reading is one that could be or nothing, and the model printable.
#[test]
fn fuzz_rs41_calibration() {
    let mut c = Calib::new();
    let seeds: Vec<Vec<u8>> = calibration().chunks(16).enumerate().map(|(i, p)| [&[i as u8], p].concat()).collect();
    let meas = Frame::new(&standard()).unwrap().meas().unwrap();
    Fuzz::new("rs41_calibration", 0x4_1044, 5000).run(
        |r| {
            let mut p = r.pick(&seeds).clone();
            if r.one_in(3) {
                mutate(r, &mut p, 17, &seeds);
            }
            p.resize(17, 0);
            // mostly the right counts, so the sums are reached
            p.extend(if r.one_in(3) { r.bytes(12) } else { Vec::new() });
            p
        },
        |x| {
            if x.len() < 17 {
                return;
            }
            c.add(&Status { serial: *b"N0CALL  ", piece_index: x[0], piece: x[1..17].try_into().unwrap(), ..Status::default() });
            assert!(c.pieces() <= 51 && c.model().is_none_or(|m| m.bytes().all(|b| (0x20..0x7F).contains(&b))));
            let mut m = meas;
            if let Some(n) = x.get(17..29) {
                let n: Vec<u32> = n.chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) & 0xFF_FFFF).collect();
                m.counts = [[n[0], n[1], n[2]]; 4];
            }
            assert!([c.temperature(&m), c.humidity_sensor_temperature(&m)].iter().flatten().all(|t| (-150.0..=100.0).contains(t)));
            let alt = i32::from_le_bytes(x[13..17].try_into().unwrap());
            assert!([None, Some(alt), Some(alt >> 16)].iter().filter_map(|&a| c.humidity(&m, a)).all(|h| (0.0..=100.0).contains(&h)));
            assert!(c.pressure(&m).is_none_or(|p| (1.0..=1100.0).contains(&p)));
        },
    );
}

/// Any audio in blocks of any size: only whole frames come out, no more often than one can be sent.
#[test]
fn fuzz_rs41_audio() {
    let mut r = ferrite_fuzzkit::Rng::new(1);
    let a = Air { noise: 1000.0, ..Air::default() };
    let seeds: Vec<Vec<u8>> = [standard(), extended()].iter().map(|f| samples_to_bytes(&a.audio(&burst(f), &mut r))).collect();
    let mut rx = Receiver::new(24_000);
    let mut bank = Box::new(core::mem::MaybeUninit::<Bank<{ ring(5) }, 3, 31>>::uninit());
    let bank = Bank::init(&mut bank, 24_000, &urs41::bank::HANDHELD);
    Fuzz::new("rs41_audio", 0x4_1042, 300).slow_ms(4000).run(
        |r| {
            let mut x = r.pick(&seeds).clone();
            mutate(r, &mut x, 80_000, &seeds);
            x
        },
        |x| {
            let x = bytes_to_samples(x);
            let (mut n, mut banked) = (0, 0);
            for c in x.chunks(1 + x.len() % 500) {
                bank.feed(c, |f| {
                    assert!([STANDARD, EXTENDED].contains(&f.bytes.len()));
                    banked += 1;
                });
                rx.feed(c, |f| {
                    assert!([STANDARD, EXTENDED].contains(&f.bytes.len()));
                    n += 1;
                });
            }
            assert!(n <= 1 + x.len() / (STANDARD * 8 * 5), "{n} frames in {} samples", x.len());
            // (its three may each begin on a header of their own, in noise)
            assert!(banked <= 3 + 3 * x.len() / (STANDARD * 8 * 5), "{banked} frames in {} samples, banked", x.len());
        },
    );
}

/// Callsigns as typed, or from a damaged settings store.
#[test]
fn fuzz_rs41_serial() {
    Fuzz::new("rs41_serial", 0x4_1043, 5000).run(
        |r| {
            let n = r.below(12);
            if r.one_in(2) { r.bytes(n) } else { r.words(&["N0", "CALL", "T", "1250448", " ", "-9", "ä", "a"], 16) }
        },
        |call| {
            let Some(s) = serial_from_callsign(call) else { return };
            assert!(s.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b' '));
            assert!(!(s[0].is_ascii_uppercase() && s[1..].iter().all(u8::is_ascii_digit)), "a real sonde's shape");
        },
    );
}
