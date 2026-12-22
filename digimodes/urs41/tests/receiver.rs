//! Audio to frames: the signal comes from `common`, not from the crate's modulator.

mod common;

use common::*;
use ferrite_fuzzkit::{read_wav, testdata_file, Rng};
use urs41::{bank, ring, rs, Bank, Frame, Receiver};

/// What the receiver gives for some audio, in the DSP task's blocks (8 ms at 24 kHz).
fn receive(x: &[i16]) -> Vec<(Vec<u8>, bool)> {
    receive_in(24_000, x, 192)
}

fn receive_in(rate: u32, x: &[i16], block: usize) -> Vec<(Vec<u8>, bool)> {
    let mut rx = Receiver::new(rate);
    let mut out = Vec::new();
    x.chunks(block).for_each(|c| rx.feed(c, |r| out.push((r.bytes.to_vec(), r.inverted))));
    out
}

/// The made-up sonde's frame with another number, clear.
fn numbered(n: u16) -> Vec<u8> {
    let mut f = standard();
    f[59..61].copy_from_slice(&n.to_le_bytes());
    let crc = urs41::crc16(&f[59..99]);
    f[99..101].copy_from_slice(&crc.to_le_bytes());
    rs::encode(&mut f);
    f
}

/// How many of `sent` came back whole after correction, in order; nothing else may pass as a frame.
fn good(sent: &[Vec<u8>], got: Vec<(Vec<u8>, bool)>) -> usize {
    let mut sent = sent.iter();
    got.into_iter()
        .filter_map(|(mut f, _)| (rs::correct(&mut f) != [None; 2]).then_some(f))
        .filter(|f| rs::correct(&mut f.clone()) == [Some(0); 2])
        .inspect(|f| assert!(sent.any(|s| s == f), "a frame nobody sent"))
        .count()
}

/// One clean burst, either way up, wherever the samples fall in a bit: its bytes exactly, once.
#[test]
fn clean_frames() {
    let mut r = Rng::new(1);
    for f in [standard(), extended()] {
        for inverted in [false, true] {
            for tenth in 0..10 {
                let a = Air { inverted, start: tenth as f64 / 10.0, ..Air::default() };
                let mut x = a.quiet(0.05, &mut r);
                x.extend(a.audio(&burst(&f), &mut r));
                x.extend(a.quiet(0.05, &mut r));
                assert_eq!(receive(&x), [(f.clone(), inverted)], "start {tenth}/10, inverted {inverted}");
            }
        }
    }
}

/// A minute of a sonde, a frame a second: all of them, whatever the size of the audio's blocks.
#[test]
fn a_frame_a_second() {
    let mut r = Rng::new(2);
    let a = Air { noise: 600.0, ..Air::default() };
    let sent: Vec<_> = (0..20).map(|i| numbered(60_000 + i)).collect();
    let mut x = Vec::new();
    for f in &sent {
        x.extend(a.audio(&burst(f), &mut r));
        x.extend(a.quiet(0.4, &mut r));
    }
    for block in [1, 7, 192, 5000, x.len()] {
        assert_eq!(good(&sent, receive_in(24_000, &x, block)), 20, "blocks of {block}");
    }
}

/// Sampling rates from four samples a bit to ten.
#[test]
fn sample_rates() {
    let mut r = Rng::new(3);
    for rate in [19_200, 24_000, 38_400, 48_000] {
        let a = Air { rate: rate as f64, start: 0.3, ..Air::default() };
        let mut x = a.audio(&burst(&standard()), &mut r);
        x.extend(a.quiet(0.05, &mut r));
        assert_eq!(receive_in(rate, &x, 192), [(standard(), false)], "{rate} Hz");
    }
}

/// Quiet to full audio, and a carrier off by as much as the deviation and a half: no gain or frequency to set.
#[test]
fn any_level_and_offset() {
    let mut r = Rng::new(4);
    for level in [200.0, 1000.0, 6000.0, 12_000.0] {
        for offset in [-1.5, -0.5, 0.0, 0.5, 1.5] {
            let a = Air { level, offset: level * offset, ..Air::default() };
            let mut x = a.quiet(0.1, &mut r);
            x.extend(a.audio(&burst(&standard()), &mut r));
            x.extend(a.quiet(0.05, &mut r));
            assert_eq!(receive(&x), [(standard(), false)], "level {level}, offset {offset} of it");
        }
    }
}

/// The sender's clock 200 ppm off either way (half a bit by a standard frame's end, 0.8 by an extended one's).
#[test]
fn sender_clock_off() {
    let mut r = Rng::new(5);
    for ppm in [-200.0, -50.0, 50.0, 200.0] {
        for f in [standard(), extended()] {
            let a = Air { baud: 4800.0 * (1.0 + ppm * 1e-6), noise: 600.0, ..Air::default() };
            let mut x = a.audio(&burst(&f), &mut r);
            x.extend(a.quiet(0.05, &mut r));
            assert_eq!(good(&[f], receive(&x)), 1, "{ppm} ppm");
        }
    }
}

/// Noise 6 dB under a long run, over the audio's whole 12 kHz: about one bit in 450 wrong, and nearly every frame still
/// comes out whole after correction. Not much further to go: with a third more noise most are lost.
#[test]
fn noisy_frames() {
    let mut r = Rng::new(6);
    let a = Air { noise: 3000.0, ..Air::default() };
    let sent: Vec<_> = (0..40).map(numbered).collect();
    let mut x = Vec::new();
    for f in &sent {
        x.extend(a.quiet(0.1, &mut r));
        x.extend(a.audio(&burst(f), &mut r));
    }
    x.extend(a.quiet(0.1, &mut r));
    let got = receive(&x);
    let wrong: u32 = got.iter().zip(&sent).flat_map(|(g, s)| g.0.iter().zip(s)).map(|(a, b)| (a ^ b).count_ones()).sum();
    assert!(wrong > 0, "the noise should cost something, or this tests nothing");
    let n = good(&sent, got);
    assert!(n >= 38, "{n} of 40");
}

/// The same at four samples a bit, where a sample is a quarter of one: reading a sample off the bit's middle would
/// lose half of these.
#[test]
fn reads_the_middle_of_a_bit() {
    let mut r = Rng::new(15);
    let sent: Vec<_> = (0..60).map(numbered).collect();
    let mut x = Vec::new();
    for (i, f) in sent.iter().enumerate() {
        let a = Air { rate: 19_200.0, noise: 3200.0, start: (i % 10) as f64 / 10.0, ..Air::default() };
        x.extend(a.quiet(0.02, &mut r));
        x.extend(a.audio(&burst(f), &mut r));
    }
    x.extend([0; 400]);
    let n = good(&sent, receive_in(19_200, &x, 154));
    assert!(n >= 42, "{n} of 60");
}

/// A carrier that slides by the whole deviation, 2.4 kHz, while the frame is sent.
#[test]
fn a_drifting_carrier() {
    let mut r = Rng::new(16);
    let a = Air { noise: 1500.0, ..Air::default() };
    for way in [-1.0, 1.0] {
        let mut x = a.audio(&burst(&standard()), &mut r);
        let slide = a.level * way / x.len() as f64;
        x.iter_mut().enumerate().for_each(|(i, v)| *v = (*v as f64 + slide * i as f64) as i16);
        x.extend([(a.level * way) as i16; 400]);
        assert_eq!(good(&[standard()], receive(&x)), 1, "{way}");
    }
}

/// The radio's own audio: the chip's usual 3.1 kHz wall or route 9's wider one, and a low end cut at 2 Hz (the
/// decimator's DC removal) or, to have some room, 20 Hz. The voice set-up's 300 Hz high-pass is past helping: it takes
/// the long runs away, so this decoder needs the data set-up.
#[test]
fn through_the_radios_audio_path() {
    let mut r = Rng::new(7);
    let a = Air { rate: 48_000.0, offset: 3000.0, noise: 600.0, ..Air::default() };
    let sent: Vec<_> = (0..4).map(numbered).collect();
    let mut x = a.quiet(1.0, &mut r);
    for f in &sent {
        x.extend(a.audio(&burst(f), &mut r));
        x.extend(a.quiet(0.4, &mut r));
    }
    for (cut, low) in [(3100.0, 2.0), (5000.0, 2.0), (8000.0, 2.0), (3100.0, 20.0)] {
        let y: Vec<i16> = path(&x, 48_000.0, cut, low).into_iter().step_by(2).collect();
        assert_eq!(good(&sent, receive(&y)), 4, "{low} Hz to {cut} Hz");
    }
}

/// Tuned in with the burst under way: 16 bits of the preamble are enough.
#[test]
fn a_short_preamble() {
    let mut r = Rng::new(8);
    let a = Air::default();
    let mut x = a.audio(&burst(&standard())[304..], &mut r);
    x.extend(a.quiet(0.05, &mut r));
    assert_eq!(receive(&x), [(standard(), false)]);
}

/// Up to four of the header's 64 bits wrong, and up to three of the length byte's.
#[test]
fn a_damaged_header() {
    let mut r = Rng::new(9);
    for f in [standard(), extended()] {
        for case in 0..40 {
            let (mut sent, a) = (burst(&f), Air::default());
            let header = case % 5;
            let mut spots: Vec<usize> = (320..384).collect();
            (0..header).for_each(|_| sent[spots.swap_remove(r.below(spots.len()))] ^= 1);
            let mut spots: Vec<usize> = (320 + 56 * 8..320 + 57 * 8).collect();
            (0..case % 4).for_each(|_| sent[spots.swap_remove(r.below(spots.len()))] ^= 1);
            let mut x = a.audio(&sent, &mut r);
            x.extend(a.quiet(0.05, &mut r));
            assert_eq!(good(std::slice::from_ref(&f), receive(&x)), 1, "{header} header bits and {} length bits wrong", case % 4);
        }
    }
}

/// Five minutes of noise, some of it speech-shaped: next to no false starts, and none that passes for a frame.
#[test]
fn noise_is_not_a_sonde() {
    let mut r = Rng::new(10);
    let a = Air { noise: 6000.0, ..Air::default() };
    let hiss = a.quiet(200.0, &mut r);
    let soft = path(&a.quiet(100.0, &mut r), 24_000.0, 2500.0, 300.0);
    let got: Vec<_> = receive(&hiss).into_iter().chain(receive(&soft)).collect();
    assert!(got.len() <= 3, "{} false starts", got.len());
    assert_eq!(good(&[], got), 0);
}

/// An alternating tone for ever (a sonde's preamble, a test transmitter), a steady carrier, silence: no frames.
#[test]
fn steady_signals_give_nothing() {
    let mut r = Rng::new(11);
    let a = Air::default();
    let tone: Vec<u8> = (0..48_000).map(|i| i as u8 & 1).collect();
    assert!(receive(&a.audio(&tone, &mut r)).is_empty());
    assert!(receive(&vec![9000; 240_000]).is_empty());
    assert!(receive(&vec![0; 240_000]).is_empty());
    assert!(receive(&vec![i16::MIN; 240_000]).is_empty());
}

/// Stuck never: a frame cut off, and another sonde's starting while the rest of the first is still awaited.
#[test]
fn receiver_recovers_from_a_cut_frame() {
    let mut r = Rng::new(12);
    let a = Air { noise: 300.0, ..Air::default() };
    for bytes in [9, 57, 100, 300] {
        let mut x = a.audio(&burst(&extended())[..320 + bytes * 8], &mut r);
        x.extend(a.audio(&burst(&standard()), &mut r));
        x.extend(a.quiet(0.6, &mut r));
        assert_eq!(good(&[standard()], receive(&x)), 1, "cut after {bytes} bytes");
    }
}

/// After noise, full-scale clicks and a hopeless frame, the next good one is decoded.
#[test]
fn receiver_recovers_from_garbage() {
    let mut r = Rng::new(13);
    let a = Air::default();
    for _ in 0..20 {
        let mut x: Vec<i16> = (0..r.range(0, 9000)).map(|_| if r.one_in(3) { i16::MIN } else { r.u16() as i16 }).collect();
        x.extend(a.audio(&burst(&hopeless(&mut r)), &mut r));
        x.extend(a.quiet(0.1, &mut r));
        x.extend(a.audio(&burst(&standard()), &mut r));
        x.extend(a.quiet(0.05, &mut r));
        assert_eq!(good(&[standard()], receive(&x)), 1);
    }
}

/// Retuned in mid-frame: the half read is gone, the next frame is whole.
#[test]
fn reset_forgets() {
    let mut r = Rng::new(14);
    let a = Air::default();
    let x = a.audio(&burst(&standard()), &mut r);
    let mut rx = Receiver::new(24_000);
    let mut n = 0;
    rx.feed(&x[..x.len() / 2], |_| n += 1);
    rx.reset();
    rx.feed(&x[x.len() / 2..], |_| n += 1);
    rx.feed(&a.quiet(0.5, &mut r), |_| n += 1);
    assert_eq!(n, 0);
    let mut y = x;
    y.extend(a.quiet(0.05, &mut r));
    rx.feed(&y, |f| {
        assert_eq!(f.bytes, standard());
        n += 1;
    });
    assert_eq!(n, 1);
}

/// The RAM a decoder slot has (`ferrite_core::decoders::BUDGET`, 13 KB): a sonde must fit with room to spare.
#[test]
fn receiver_is_small() {
    let n = std::mem::size_of::<Receiver>();
    assert!(n <= 4096, "{n} bytes");
}

/// Real recordings, when the test data has them (`rs41/NAME-N.wav`: at least N frames with every CRC good).
#[test]
fn recordings_decode() {
    let Some(dir) = testdata_file("rs41") else { return };
    for p in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "wav")) {
        let name = p.file_stem().unwrap().to_string_lossy().to_string();
        let want: usize = name.rsplit('-').next().and_then(|n| n.parse().ok()).expect("name ends in -N");
        let (x, rate) = read_wav(&p).unwrap();
        let step = rate as f64 / 24_000.0;
        let x: Vec<i16> = (0..((x.len() - 1) as f64 / step) as usize)
            .map(|i| {
                let (k, f) = ((i as f64 * step) as usize, (i as f64 * step).fract());
                (x[k] as f64 * (1.0 - f) + x[k + 1] as f64 * f) as i16
            })
            .collect();
        let mut n = 0;
        for (mut f, _) in receive(&x) {
            rs::correct(&mut f);
            n += Frame::new(&f).unwrap().blocks().all(|b| b.crc_ok) as usize;
        }
        eprintln!("{name}: {n} good frames");
        assert!(n >= want, "{name}: {n} good frames, want {want}");
    }
}

// ---- Audio as a radio leaves it ----

/// The high-passes of the receive audio: an RT-950's, as Ferrite's bench has them (tools/bench-blade/rxdata.py), and an
/// RT-950 Pro's, from its answer to one bit (Dec 29, 2026).
const BOARDS: [&[f64]; 2] = [&[450.0, 220.0], &[754.0, 183.0, 183.0]];

/// The audio through one of them, its corners times `part` (a radio's parts are up to some 30% off), and the BK4829's
/// low-pass (as measured, 10 dB down at 3.2 kHz and 20 at 3.4: a sixteenth-order Butterworth at 3 kHz); then a 12-bit converter with a step of noise and a
/// wander of `wander` (one standard deviation, under some 20 Hz). Not the design's (tools/rs41shape.py), which has the
/// measured answer itself.
fn board(x: &[i16], corners: &[f64], part: f64, wander: f64, r: &mut Rng) -> Vec<i16> {
    let share: Vec<f64> = corners.iter().map(|hz| 1.0 - (-std::f64::consts::TAU * hz * part / 24_000.0).exp()).collect();
    let w = (std::f64::consts::PI * 3000.0 / 24_000.0).tan();
    // (the bilinear transform's: gain, then the two feedback terms)
    let low = [1.0f64, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0].map(|k| {
        let d = 2.0 * (std::f64::consts::PI * k / 32.0).sin() * w;
        let a = 1.0 + d + w * w;
        (w * w / a, 2.0 * (w * w - 1.0) / a, (1.0 - d + w * w) / a)
    });
    let (mut level, mut slow, mut state) = (vec![0.0; corners.len()], 0.0, [[0.0; 2]; 8]);
    x.iter()
        .map(|&v| {
            let mut y = v as f64;
            for (l, s) in level.iter_mut().zip(&share) {
                *l += (y - *l) * s;
                y -= *l;
            }
            for ((g, a1, a2), s) in low.iter().zip(&mut state) {
                let u = g * y;
                y = u + s[0];
                s[0] = 2.0 * u - a1 * y + s[1];
                s[1] = u - a2 * y;
            }
            slow += (gauss(r) - slow) * 0.005;
            (((y + 16.0 * gauss(r) + slow * 20.0 * wander) / 16.0).round() * 16.0).clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}

/// What Ferrite's bank gives.
fn receive_banked(x: &[i16], block: usize) -> Vec<(Vec<u8>, bool)> {
    let mut slot = Box::new(core::mem::MaybeUninit::<Bank<{ ring(5) }, 3, 31>>::uninit());
    let rx = Bank::init(&mut slot, 24_000, &bank::HANDHELD);
    let mut out = Vec::new();
    x.chunks(block).for_each(|c| rx.feed(c, |r| out.push((r.bytes.to_vec(), r.inverted))));
    out
}

/// Twenty frames a tenth of a second apart, a carrier a little off between them.
fn twenty(noise: f64, inverted: bool, r: &mut Rng) -> (Vec<Vec<u8>>, Vec<i16>) {
    let a = Air { noise, inverted, offset: -1500.0, ..Air::default() };
    let sent: Vec<_> = (0..20).map(numbered).collect();
    let mut x = a.quiet(0.2, r);
    for f in &sent {
        x.extend(a.audio(&burst(f), r));
        x.extend(a.quiet(0.1, r));
    }
    (sent, x)
}

/// The filters add up to what a sum of 32 bits holds.
#[test]
fn shapes_fit() {
    for s in &bank::HANDHELD {
        let sum: u32 = s.iter().map(|v| v.unsigned_abs() as u32).sum();
        assert!(sum <= 65_535, "{sum}");
    }
}

/// Either board, its parts off either way, either polarity: the receiver alone reads few (an RT-950
/// Pro, Dec 29, 2026: 10 of 10 heard, none read); the bank reads every frame, each once.
#[test]
fn through_the_boards() {
    let mut r = Rng::new(21);
    let mut alone = 0;
    for (corners, parts) in [(BOARDS[0], [0.8, 1.0, 1.25]), (BOARDS[1], [0.7, 1.0, 1.3])] {
        for part in parts {
            for inverted in [false, true] {
                let (sent, x) = twenty(1000.0, inverted, &mut r);
                let y = board(&x, corners, part, 5.0, &mut r);
                let n = good(&sent, receive(&y));
                eprintln!("{corners:?} x {part}, inverted {inverted}: {n} of 20 without the bank");
                alone += n;
                let got = receive_banked(&y, 192);
                assert!(got.iter().all(|g| g.1 == inverted), "{corners:?} x {part}");
                assert_eq!((got.len(), good(&sent, got)), (20, 20), "{corners:?} x {part}, inverted {inverted}");
            }
        }
    }
    assert!(alone <= 60, "{alone} of 240 without the bank: nothing to test");
}

/// Audio that lost nothing (a radio wired another way) reads as well as without a bank, in blocks of any size.
#[test]
fn a_bank_on_whole_audio() {
    let mut r = Rng::new(22);
    let (sent, x) = twenty(2500.0, false, &mut r);
    let x = path(&x, 24_000.0, 3100.0, 4.0);
    for block in [1, 192, x.len()] {
        let got = receive_banked(&x, block);
        assert_eq!((got.len(), good(&sent, got)), (20, 20), "blocks of {block}");
    }
    let a = Air::default();
    let mut x = a.audio(&burst(&extended()), &mut r);
    x.extend(a.quiet(0.05, &mut r));
    assert_eq!(receive_banked(&x, 192), [(extended(), false)]);
}

/// Which receiver read a frame, and how clearly: the plain one whole audio, another a board's.
#[test]
fn a_frame_says_who_read_it() {
    let mut r = Rng::new(25);
    let (_, x) = twenty(300.0, false, &mut r);
    for (y, arm) in [(x.clone(), 0), (board(&x, BOARDS[0], 1.0, 0.0, &mut r), 1), (board(&x, BOARDS[1], 1.0, 0.0, &mut r), 2)] {
        let mut slot = Box::new(core::mem::MaybeUninit::<Bank<{ ring(5) }, 3, 31>>::uninit());
        let rx = Bank::init(&mut slot, 24_000, &bank::HANDHELD);
        rx.feed(&y, |f| assert!(f.arm == arm && f.blur < 0.2, "arm {} read arm {arm}'s, blur {}", f.arm, f.blur));
    }
}

/// The audio through a bank, in the DSP task's blocks: the frames read, and how many receivers were at work after each.
fn listen(rx: &mut Bank<{ ring(5) }, 3, 31>, x: &[i16]) -> (Vec<(Vec<u8>, bool)>, Vec<usize>) {
    let (mut got, mut at_work) = (Vec::new(), Vec::new());
    for c in x.chunks(192) {
        let before = got.len();
        rx.feed(c, |r| got.push((r.bytes.to_vec(), r.inverted)));
        at_work.extend((before..got.len()).map(|_| rx.listening()));
    }
    (got, at_work)
}

/// The filter that gave three clear frames in a row listens alone and loses none; after 3 s of nothing, and not before,
/// all listen again, and another radio's audio is read from its first frame on.
#[test]
fn the_best_one_listens_alone() {
    let mut r = Rng::new(26);
    let mut slot = Box::new(core::mem::MaybeUninit::<Bank<{ ring(5) }, 3, 31>>::uninit());
    let rx = Bank::init(&mut slot, 24_000, &bank::HANDHELD);
    for corners in [BOARDS[1], BOARDS[0]] {
        let (sent, x) = twenty(300.0, false, &mut r);
        let (got, at_work) = listen(rx, &board(&x, corners, 1.0, 5.0, &mut r));
        assert_eq!((got.len(), good(&sent, got)), (20, 20), "{corners:?}");
        assert!(at_work[..2] == [3, 3] && at_work[2..].iter().all(|&n| n == 1), "{corners:?}: {at_work:?}");
        let mut quiet = |s: f64| listen(rx, &board(&Air { noise: 300.0, ..Air::default() }.quiet(s, &mut r), corners, 1.0, 5.0, &mut Rng::new(1))).0.len();
        // (a tenth of a second has gone since the last frame)
        assert_eq!(quiet(2.7), 0);
        assert_eq!(rx.listening(), 1, "{corners:?}: it gave up early");
        let mut r = Rng::new(27);
        listen(rx, &board(&Air { noise: 300.0, ..Air::default() }.quiet(0.4, &mut r), corners, 1.0, 5.0, &mut Rng::new(1)));
        assert_eq!(rx.listening(), 3, "{corners:?}: nobody else came back");
    }
}

/// The audio changes while one listens alone: the others are back with the first frame it reads badly, or after 3 s.
#[test]
fn a_change_while_one_listens() {
    let mut r = Rng::new(28);
    for (from, to) in [(BOARDS[1], BOARDS[0]), (BOARDS[0], BOARDS[1]), (BOARDS[1], &[]), (BOARDS[0], &[])] {
        let mut slot = Box::new(core::mem::MaybeUninit::<Bank<{ ring(5) }, 3, 31>>::uninit());
        let rx = Bank::init(&mut slot, 24_000, &bank::HANDHELD);
        let (_, x) = twenty(300.0, false, &mut r);
        listen(rx, &board(&x, from, 1.0, 5.0, &mut r));
        assert_eq!(rx.listening(), 1, "{from:?}");
        let (sent, x) = twenty(300.0, false, &mut r);
        let (got, _) = listen(rx, &board(&x, to, 1.0, 5.0, &mut r));
        // (3 s are five of these frames; a corrected one isn't the same bytes)
        let mut late = got.clone();
        late.retain_mut(|g| rs::correct(&mut g.0).iter().all(|c| c.is_some()) && sent[5..].contains(&g.0));
        eprintln!("{from:?} to {to:?}: {} of 20 found, {} of the last 15 read", got.len(), late.len());
        assert_eq!(late.len(), 15, "{from:?} to {to:?}");
        assert_eq!(rx.listening(), 1, "{to:?}: nobody proved the best");
    }
}

/// A signal near the limit is never left to one: any of the three may give the frame that can still be corrected.
#[test]
fn a_weak_one_is_heard_by_all() {
    let mut r = Rng::new(29);
    for corners in BOARDS {
        let mut slot = Box::new(core::mem::MaybeUninit::<Bank<{ ring(5) }, 3, 31>>::uninit());
        let rx = Bank::init(&mut slot, 24_000, &bank::HANDHELD);
        let (_, x) = twenty(5000.0, false, &mut r);
        let (got, at_work) = listen(rx, &board(&x, corners, 1.0, 5.0, &mut r));
        assert!(got.len() >= 10 && at_work.iter().all(|&n| n == 3), "{corners:?}: {at_work:?}");
    }
}

/// The audio stage wanders by many of the converter's steps under 20 Hz.
#[test]
fn a_wandering_low_end() {
    let mut r = Rng::new(23);
    let (sent, x) = twenty(1000.0, false, &mut r);
    for corners in BOARDS {
        let n = good(&sent, receive_banked(&board(&x, corners, 1.0, 40.0, &mut r), 192));
        assert_eq!(n, 20, "{corners:?}");
    }
}
