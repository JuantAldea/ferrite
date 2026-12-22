//! The frame itself: whitening, header, checks, Reed-Solomon, blocks. Nothing here needs audio.

mod common;

use common::*;
use ferrite_fuzzkit::{hex_lines, testdata_file, Rng};
use urs41::frame::id;
use urs41::{crc16, rs, whiten, Frame, Kind, EXTENDED, HEADER, HEADER_AIR, STANDARD};

/// Clear to air gives the bytes the model gives, header included, and doing it twice gives the frame back.
#[test]
fn whitening() {
    let mut f = standard();
    whiten(&mut f);
    assert_eq!(f, standard_air());
    assert_eq!(f[..8], HEADER_AIR);
    whiten(&mut f);
    assert_eq!(f, standard());
    assert_eq!(f[..8], HEADER);
}

/// The mask starts again every 64 bytes, on past a standard frame's end.
#[test]
fn whitening_repeats() {
    let mut z = [0u8; EXTENDED];
    whiten(&mut z);
    assert_eq!(z[..64], urs41::MASK);
    assert!(z.iter().enumerate().all(|(i, &b)| b == z[i % 64]));
}

/// CRC-16/CCITT-FALSE: its published check value, and nothing at all.
#[test]
fn crc_check_value() {
    assert_eq!(crc16(b"123456789"), 0x29B1);
    assert_eq!(crc16(b""), 0xFFFF);
}

/// The model's frames have the check bytes the crate makes: both lengths, both codewords.
#[test]
fn reed_solomon_matches_the_model() {
    for good in [standard(), extended()] {
        let mut f = good.clone();
        f[8..56].fill(0xAA);
        rs::encode(&mut f);
        assert_eq!(f, good);
        assert_eq!(rs::correct(&mut f), [Some(0), Some(0)]);
        assert_eq!(f, good, "a good frame isn't touched");
    }
}

/// The places of codeword k's bytes in a frame: its check bytes, then every second byte.
fn places(k: usize, len: usize) -> Vec<usize> {
    (8 + 24 * k..32 + 24 * k).chain((56 + k..len).step_by(2)).collect()
}

/// Makes `n` different bytes of codeword `k` wrong.
fn spoil(f: &mut [u8], k: usize, n: usize, r: &mut Rng) {
    let mut p = places(k, f.len());
    for _ in 0..n {
        let i = p.swap_remove(r.below(p.len()));
        f[i] ^= r.range(1, 255) as u8;
    }
}

/// Every place, check bytes too, can be put right alone.
#[test]
fn one_wrong_byte_anywhere() {
    for good in [standard(), extended()] {
        for k in 0..2 {
            for i in places(k, good.len()) {
                let mut f = good.clone();
                f[i] ^= 0x5A;
                let mut want = [Some(0); 2];
                want[k] = Some(1);
                assert_eq!(rs::correct(&mut f), want, "byte {i}");
                assert_eq!(f, good, "byte {i}");
            }
        }
    }
}

/// Up to twelve wrong bytes in each codeword at once.
#[test]
fn twelve_wrong_bytes_each() {
    let mut r = Rng::new(41);
    for good in [standard(), extended()] {
        for a in 0..=rs::MAX_ERRORS {
            for _ in 0..8 {
                let (mut f, b) = (good.clone(), r.range(0, rs::MAX_ERRORS));
                spoil(&mut f, 0, a, &mut r);
                spoil(&mut f, 1, b, &mut r);
                assert_eq!(rs::correct(&mut f), [Some(a as u8), Some(b as u8)]);
                assert_eq!(f, good, "{a} and {b} wrong");
            }
        }
    }
}

/// A fade: 24 bytes in a row are twelve in each codeword.
#[test]
fn a_fade_of_24_bytes() {
    for at in [56, 200, STANDARD - 24] {
        let mut f = standard();
        f[at..at + 24].iter_mut().for_each(|b| *b = !*b);
        assert_eq!(rs::correct(&mut f), [Some(12), Some(12)]);
        assert_eq!(f, standard());
    }
}

/// More than twelve: that codeword says so and stays as it came; the other is still put right.
#[test]
fn thirteen_wrong_bytes_are_refused() {
    let mut r = Rng::new(13);
    for good in [standard(), extended()] {
        for n in [13, 14, 16, 20, 30, 60] {
            for k in 0..2 {
                let mut f = good.clone();
                spoil(&mut f, k, n, &mut r);
                let came = f.clone();
                spoil(&mut f, k ^ 1, 5, &mut r);
                let mut want = [Some(5); 2];
                want[k] = None;
                assert_eq!(rs::correct(&mut f), want, "{n} wrong");
                assert_eq!(f, came, "{n} wrong");
            }
        }
    }
}

/// The type byte still tells the length with three bits wrong, and doesn't guess at four.
#[test]
fn length_from_the_type_byte() {
    assert_eq!((Kind::Standard.byte(), Kind::Extended.byte()), (0x0F, 0xF0));
    assert_eq!((Kind::Standard.size(), Kind::Extended.size()), (STANDARD, EXTENDED));
    for b in 0..=255u8 {
        let want = match (b ^ 0x0F).count_ones() {
            0..=3 => Some(Kind::Standard),
            4 => None,
            _ => Some(Kind::Extended),
        };
        assert_eq!(Kind::from_byte(b), want, "{b:#04x}");
    }
}

/// The blocks in order, each where a real sonde has it, and the last one ends with the frame.
#[test]
fn blocks_in_order() {
    let f = standard();
    let got: Vec<_> = Frame::new(&f).unwrap().blocks().map(|b| (b.id, b.data.len(), b.crc_ok)).collect();
    let want = [(id::STATUS, 40), (id::MEAS, 42), (id::GPS_INFO, 30), (id::GPS_RAW, 89), (id::GPS_POSITION, 21), (id::EMPTY, 17)];
    assert_eq!(got, want.map(|(i, n)| (i, n, true)));
}

/// An extended frame's add-on text.
#[test]
fn extended_frames_carry_xdata() {
    let f = extended();
    let f = Frame::new(&f).unwrap();
    assert_eq!(f.xdata().collect::<Vec<_>>(), [b"0501036402CE1BD1B01E2A"]);
    assert_eq!(f.status().unwrap().number, 1234);
    assert!(Frame::new(&standard()).unwrap().xdata().next().is_none());
    // the instrument's data comes only with its CRC right
    let mut bad = extended();
    let at = bad.windows(4).position(|w| w == b"0501").unwrap();
    bad[at] ^= 1;
    assert!(Frame::new(&bad).unwrap().xdata().next().is_none());
}

/// A bad CRC hides that block's fields and no other's.
#[test]
fn a_bad_block_hides_only_itself() {
    let mut f = standard();
    f[59] ^= 1; // the status block's first data byte
    let f = Frame::new(&f).unwrap();
    assert_eq!(f.blocks().map(|b| b.crc_ok).collect::<Vec<_>>(), [false, true, true, true, true, true]);
    assert!(f.status().is_none() && f.block(id::STATUS).is_none());
    assert!(f.position().is_some() && f.gps_time().is_some() && f.meas().is_some());
}

/// A length that runs past the end stops the walk there; what came before still reads.
#[test]
fn a_block_too_long_ends_the_walk() {
    let mut f = standard();
    f[102] = 255; // the measurements block's length
    let f = Frame::new(&f).unwrap();
    assert_eq!(f.blocks().map(|b| b.id).collect::<Vec<_>>(), [id::STATUS]);
    assert!(f.status().is_some() && f.position().is_none());
}

/// A block of the right number and a good CRC but the wrong length has no fields: no reading past its end.
#[test]
fn a_block_of_the_wrong_length_has_no_fields() {
    for n in [0, 20, 22, 41, 255] {
        let mut f = vec![0u8; EXTENDED];
        let data = vec![7u8; n];
        f[57] = id::GPS_POSITION;
        f[58] = n as u8;
        f[59..59 + n].copy_from_slice(&data);
        f[59 + n..61 + n].copy_from_slice(&crc16(&data).to_le_bytes());
        let f = Frame::new(&f).unwrap();
        assert_eq!(f.block(id::GPS_POSITION).map(<[u8]>::len), Some(n));
        assert!(f.position().is_none(), "{n} bytes");
    }
}

/// Only the two lengths are frames.
#[test]
fn only_two_lengths() {
    for n in [0, 1, 56, 57, 319, 321, 517, 519, 1024] {
        assert!(Frame::new(&vec![0; n]).is_none(), "{n} bytes");
    }
}

/// Real sondes' frames, when the test data has them (`rs41/*.hex`: PLAN.md says how to make them): no byte to correct,
/// the crate's own check bytes the same as the sonde's, every CRC good, and blocks right up to the end.
#[test]
fn real_frames() {
    let Some(dir) = testdata_file("rs41") else { return };
    let mut n = 0;
    for p in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "hex")) {
        for good in hex_lines(&p) {
            let mut f = good.clone();
            assert_eq!(rs::correct(&mut f), [Some(0), Some(0)]);
            f[8..56].fill(0);
            rs::encode(&mut f);
            assert_eq!(f, good);
            let f = Frame::new(&good).unwrap();
            assert!(f.blocks().all(|b| b.crc_ok));
            assert_eq!(57 + f.blocks().map(|b| b.data.len() + 4).sum::<usize>(), good.len());
            let s = f.status().unwrap();
            let serial = s.serial().unwrap();
            assert!(serial.len() == 8 && serial.as_bytes()[0].is_ascii_uppercase() && serial[1..].bytes().all(|c| c.is_ascii_digit()), "{serial}");
            assert_eq!(f.encrypted(), f.position().is_none(), "{serial}: a sonde in flight has a position unless it is encrypted");
            n += 1;
        }
    }
    assert!(n > 0, "no frames in the folder");
    eprintln!("{n} real frames");
}
