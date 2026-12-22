//! Frames of our own: the builder, the telemetry, whose serial they may carry, and the way to audio and back.

mod common;

use common::*;
use ferrite_fuzzkit::{hex_lines, testdata_file, Rng};
use urs41::frame::id;
use urs41::{rs, serial_from_callsign, whiten, Builder, Frame, Modulator, Receiver, Telemetry, TxConfig, EXTENDED, STANDARD};

/// A frame's own blocks through the builder.
fn rebuilt(f: &[u8]) -> Vec<u8> {
    let mut out = vec![0xEE; f.len()]; // whatever was in the buffer must not show
    let mut b = Builder::new(&mut out).unwrap();
    for x in Frame::new(f).unwrap().blocks().filter(|x| x.id != id::EMPTY) {
        assert!(b.block(x.id, x.data));
    }
    b.finish();
    out
}

/// The model's frames, byte for byte: header, type, blocks, filling, check bytes.
#[test]
fn builder_matches_the_model() {
    assert_eq!(rebuilt(&standard()), standard());
    assert_eq!(rebuilt(&extended()), extended());
}

/// Real sondes' frames taken apart and built again are the same frames (test data: PLAN.md).
#[test]
fn builder_matches_real_sondes() {
    let Some(dir) = testdata_file("rs41") else { return };
    for p in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "hex")) {
        for f in hex_lines(&p) {
            assert_eq!(rebuilt(&f), f);
        }
    }
}

/// What doesn't fit is refused and leaves no trace; what is left over is always filled with whole blocks.
#[test]
fn builder_keeps_the_frame_whole() {
    assert!(Builder::new(&mut [0; 319]).is_none());
    for len in [STANDARD, EXTENDED] {
        // a first block that leaves room for one of 247 bytes, so that the second comes to fill it exactly, to leave
        // too little for another, and to run over
        let first = vec![b'1'; len - 57 - 4 - 251];
        for n in 0..=255usize {
            let mut f = vec![0; len];
            let mut b = Builder::new(&mut f).unwrap();
            assert!(b.block(id::STATUS, &first));
            let left = 247 - n as i32;
            let fits = left == 0 || left >= 4;
            assert_eq!(b.block(id::XDATA, &vec![b'5'; n]), fits, "{n} bytes in {len}");
            b.finish();
            assert_eq!(rs::correct(&mut f), [Some(0), Some(0)]);
            let g = Frame::new(&f).unwrap();
            assert!(g.blocks().all(|b| b.crc_ok));
            assert_eq!(57 + g.blocks().map(|b| b.data.len() + 4).sum::<usize>(), len, "{n} bytes in {len}: filled to the end");
            assert_eq!(g.xdata().count(), fits as usize);
            assert!(g.blocks().filter(|b| b.id == id::EMPTY).all(|b| b.data.iter().all(|&x| x == 0)));
        }
    }
    let mut f = [0; EXTENDED];
    assert!(!Builder::new(&mut f).unwrap().block(id::XDATA, &[0; 256]), "a block's length is one byte");
}

fn the_telemetry() -> Telemetry {
    let f = standard();
    let f = Frame::new(&f).unwrap();
    Telemetry { status: f.status().unwrap(), meas: f.meas().unwrap(), time: f.gps_time().unwrap(), position: f.position().unwrap() }
}

/// Fields to frame: the model's, byte for byte, so every field sits where a decoder looks for it.
#[test]
fn telemetry_matches_the_model() {
    let mut f = [0xEE; STANDARD];
    the_telemetry().write(&mut f);
    assert_eq!(f[..], standard()[..]);
}

/// Numbers at their ends survive, signs included.
#[test]
fn telemetry_there_and_back() {
    let mut t = the_telemetry();
    t.status.number = u16::MAX;
    t.status.board_c = -128;
    t.status.battery_dv = 255;
    t.meas.counts = [[0xFF_FFFF, 0, 1]; 4];
    t.meas.pressure_sensor_cc = i16::MIN;
    t.time.ms_of_week = 604_799_999;
    t.position.cm = [i32::MIN, i32::MAX, -1];
    t.position.cm_s = [i16::MIN, i16::MAX, -1];
    let mut f = [0; STANDARD];
    t.write(&mut f);
    let f = Frame::new(&f).unwrap();
    assert_eq!((f.status(), f.meas(), f.gps_time(), f.position()), (Some(t.status), Some(t.meas), Some(t.time), Some(t.position)));
}

/// The newer blocks: what the older ones say, but for pressure and what the newer have no place for. The satellites are
/// there to count both ways: bits from byte 18 on, as one decoder does, and half bytes that aren't 0 from byte
/// 25 on, as another, which has the same bits from byte 4 on.
#[test]
fn telemetry_in_the_newer_blocks() {
    let mut t = the_telemetry();
    for n in [0, 1, 9, 32, 255] {
        t.position.satellites = n;
        let mut f = [0xEE; STANDARD];
        t.write_newer(&mut f);
        assert_eq!(rs::correct(&mut f), [Some(0), Some(0)]);
        let g = Frame::new(&f).unwrap();
        let ids: Vec<_> = g.blocks().map(|b| (b.id, b.data.len(), b.crc_ok)).collect();
        assert_eq!(ids, [(id::STATUS, 40, true), (0x7F, 27, true), (0x82, 38, true), (0x83, 41, true), (id::EMPTY, 97, true)]);
        assert_eq!((g.status(), g.date()), (Some(t.status), Some(t.time.date())));
        let (m, p) = (g.meas().unwrap(), g.position().unwrap());
        assert_eq!((&m.counts[..3], p.cm, p.cm_s), (&t.meas.counts[..3], t.position.cm, t.position.cm_s));

        let s = g.block(id::GNSS_SATELLITES).unwrap();
        let bits = |b: &[u8]| b.iter().map(|x| x.count_ones()).sum::<u32>();
        let halves = s[25..].iter().flat_map(|x| [x & 15, x >> 4]).filter(|&x| x != 0).count();
        let want = n.min(32) as u32;
        assert_eq!((bits(&s[18..22]), bits(&s[4..25]), halves as u32), (want, want, want));
    }
}

/// Our serial is the callsign. Never something a real sonde could be called.
#[test]
fn serials_from_callsigns() {
    for (call, want) in [("N0CALL", "N0CALL  "), ("n0call", "N0CALL  "), ("G4A", "G4A     "), ("VK2ABCDE", "VK2ABCDE"), ("2E0ABC", "2E0ABC  "), ("3DA0RS", "3DA0RS  ")] {
        assert_eq!(serial_from_callsign(call.as_bytes()).as_ref().map(|s| &s[..]), Some(want.as_bytes()), "{call}");
    }
    for bad in ["", "K1", "VK2ABCDEF", "NOCALL", "1234567", "N0CALL-9", "N0 CALL", " N0CALL", "N0CÄLL", "T1250448", "t1250448", "N5140102"] {
        assert_eq!(serial_from_callsign(bad.as_bytes()), None, "{bad:?}");
    }
}

/// The whole way round, as two radios would have it: telemetry, frame, 48 kHz audio, 24 kHz audio, frame, telemetry.
/// Turned over as well, as the RT-950's transmit path does.
#[test]
fn loopback() {
    for invert in [false, true] {
        let mut f = [0; STANDARD];
        the_telemetry().write(&mut f);
        whiten(&mut f);
        let mut audio = vec![0i16; 4801]; // an odd start, so the receiver's samples fall between the sender's
        audio.extend(Modulator::new(&f, TxConfig { invert, ..TxConfig::default() }));
        audio.extend([0; 2400]);
        let half: Vec<i16> = audio.as_chunks::<2>().0.iter().map(|&[a, b]| ((a as i32 + b as i32) / 2) as i16).collect();
        let mut got = Vec::new();
        Receiver::new(24_000).feed(&half, |r| got.push((r.bytes.to_vec(), r.inverted)));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, invert);
        assert_eq!(rs::correct(&mut got[0].0), [Some(0), Some(0)]);
        let g = Frame::new(&got[0].0).unwrap();
        assert_eq!(g.status(), Some(the_telemetry().status));
        assert_eq!(g.position(), Some(the_telemetry().position));
    }
}

/// The settings Ferrite sends with (`ferrite_core::sonde::Send::TX`).
const RADIO: TxConfig = TxConfig { rate_hz: 48_000, lead_ms: 0, preamble_bits: urs41::PREAMBLE_BITS, amp: 1148, invert: true, undo_low_pass_hz: 168, undo_high_pass_hz: 35 };

/// A radio chip's receiver decides each bit by a fixed level, and matches the header bit for bit. Through the
/// transmitter every bit must be well on its right side, near what a real sonde's are, also in a radio whose parts
/// are 20 to 30 % off; with the transmitter's fall and coupling not undone, some are on the wrong one.
#[test]
fn a_strict_receiver_reads_it() {
    let (air, want) = (standard_air(), burst(&standard()));
    let bit = |cfg: TxConfig, low: f64, high: f64| {
        let x: Vec<i16> = Modulator::new(&air, cfg).chain([0; 480]).collect();
        assert!(x.iter().all(|v| v.unsigned_abs() < 24_000), "room left in the DAC");
        worst_bit(&on_the_air(&x, low, high), &want)
    };
    let sonde: Vec<i16> = Modulator::new(&air, TxConfig { amp: 2400, ..TxConfig::default() }).chain([0; 480]).collect();
    let real = worst_bit(&sonde, &want);
    let ours = bit(RADIO, 168.0, 35.0);
    assert!((1200..1500).contains(&real) && ours > real * 7 / 10, "{ours} Hz, a real sonde {real}");
    for (low, high) in [(140.0, 28.0), (200.0, 45.0), (140.0, 45.0), (200.0, 28.0)] {
        assert!(bit(RADIO, low, high) > real / 2, "{low}, {high}: {}", bit(RADIO, low, high));
    }
    assert!(bit(TxConfig { undo_low_pass_hz: 0, ..RADIO }, 168.0, 35.0) < 0);
    assert!(bit(TxConfig { undo_high_pass_hz: 0, ..RADIO }, 168.0, 35.0) < ours / 2);
}

/// Through the RT-950's transmitter as the bench found it, then a receiver of the same radio: still every frame.
#[test]
fn through_the_radios_transmitter() {
    let mut f = [0; STANDARD];
    the_telemetry().write(&mut f);
    whiten(&mut f);
    let mut x = vec![0i16; 9600];
    for _ in 0..3 {
        x.extend(Modulator::new(&f, RADIO));
        x.extend([0; 19_200]);
    }
    let air = on_the_air(&x, 168.0, 35.0);
    let heard: Vec<i16> = path(&air, 48_000.0, 3100.0, 2.0).into_iter().step_by(2).collect();
    let mut n = 0;
    Receiver::new(24_000).feed(&heard, |r| {
        let mut g = r.bytes.to_vec();
        assert!(rs::correct(&mut g).iter().all(|e| e.is_some_and(|e| e <= 4)), "most of the correction left for the noise");
        n += (Frame::new(&g).unwrap().status() == Some(the_telemetry().status)) as usize;
    });
    assert_eq!(n, 3);
}

/// The modulator against the tests' own signal: a receiver of theirs, not ours, reads the bits back at any rate.
#[test]
fn modulator_sends_the_right_bits() {
    let air = standard_air();
    for rate_hz in [24_000, 48_000, 76_800] {
        let n = (rate_hz / 4800) as usize;
        for invert in [false, true] {
            let x: Vec<i16> = Modulator::new(&air, TxConfig { rate_hz, invert, ..TxConfig::default() }).collect();
            // where the bits start: the modulator's own delay is under two bits, and it stops within two of the end
            let want = burst(&standard());
            assert!((want.len() * n..=(want.len() + 4) * n).contains(&x.len()), "{} samples", x.len());
            let read = |from: usize| -> Vec<u8> { (0..want.len()).map(|i| (x.get(from + i * n).is_some_and(|&v| v > 0) != invert) as u8).collect() };
            assert!((0..3 * n).any(|from| read(from) == want), "rate {rate_hz}, invert {invert}");
        }
    }
}

/// The preamble's length is the caller's, and no preamble at all is allowed.
#[test]
fn preamble_length() {
    let air = standard_air();
    let len = |preamble_bits| Modulator::new(&air, TxConfig { preamble_bits, ..TxConfig::default() }).count();
    assert_eq!(len(320) - len(0), 3200);
    assert_eq!(len(960) - len(320), 6400);
}

/// The wait before a frame is silence, and moves the frame without changing it.
#[test]
fn lead_in() {
    let air = standard_air();
    let x = |lead_ms| Modulator::new(&air, TxConfig { lead_ms, ..TxConfig::default() }).collect::<Vec<i16>>();
    let (with, without) = (x(150), x(0));
    assert!(with[..7200].iter().all(|&s| s == 0));
    assert_eq!(with[7200..], without[..]);
}

/// The deviation is `amp`, never more, reached by long runs; and the edges are rounded, or the signal would be wider
/// than its channel (a square one jumps by twice `amp` in one sample).
#[test]
fn modulator_level_and_shape() {
    for amp in [1000, 4920, 32767] {
        let mut runs = [0u8; 40];
        runs[..10].fill(0xFF);
        runs[20..].iter_mut().step_by(2).for_each(|b| *b = 0xFF);
        let x: Vec<i32> = Modulator::new(&runs, TxConfig { amp, ..TxConfig::default() }).map(i32::from).collect();
        let amp = amp as i32;
        assert!(x.iter().all(|v| v.abs() <= amp + 1));
        assert!(x.iter().max().unwrap() * 100 >= amp * 98 && x.iter().min().unwrap() * 100 <= -amp * 98);
        let jump = x.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap();
        assert!(jump * 100 <= amp * 45, "a jump of {jump} at {amp}: too square");
        // the preamble, 0101...: smaller than a long run, but still there (about 0.87 for BT 0.5)
        let peak = x[400..2800].iter().max().unwrap() * 100 / amp;
        assert!((70..98).contains(&peak), "the preamble's peaks at {peak} % of the level");
    }
}

/// It starts and ends without a click bigger than its own steps, and after the end stays ended.
#[test]
fn modulator_ends() {
    let mut m = Modulator::new(&[0xFF; 4], TxConfig::default());
    let mut last = 0i32;
    for v in m.by_ref() {
        assert!((v as i32 - last).abs() <= 4920 * 45 / 100, "{last} to {v}");
        last = v as i32;
    }
    assert!(last.abs() <= 4920 * 45 / 100, "ends at {last}");
    assert!((0..10).all(|_| m.next().is_none()));
}

/// The transmission is as long as a sonde's: 0.6 s, so a second's cycle leaves the channel free for 0.4.
#[test]
fn time_on_the_air() {
    let n = Modulator::new(&standard_air(), TxConfig::default()).count();
    assert!((28_800..=28_840).contains(&n), "{n} samples");
}

/// Frames that differ only by chance all come back: the encoder has no value it can't send.
#[test]
fn any_block_there_and_back() {
    let mut r = Rng::new(7);
    for _ in 0..200 {
        let mut f = vec![0; *r.pick(&[STANDARD, EXTENDED])];
        let mut b = Builder::new(&mut f).unwrap();
        let mut put = Vec::new();
        for _ in 0..r.below(6) {
            let (n, len) = (r.range(0x77, 0xFF) as u8, r.below(60));
            let d = r.bytes(len);
            if b.block(n, &d) {
                put.push((n, d));
            }
        }
        b.finish();
        assert_eq!(rs::correct(&mut f), [Some(0), Some(0)]);
        let got: Vec<_> = Frame::new(&f).unwrap().blocks().filter(|b| b.id != id::EMPTY).map(|b| (b.id, b.data.to_vec())).collect();
        assert_eq!(got, put);
    }
}
