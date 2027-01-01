//! The BK4829's own tone timed with the MCU's clock: the 26 MHz crystal less the 8 MHz one.
//!
//! - **The tone:** word x 26 MHz / 2^28, put on PA2 by REG_47's route 2 while the chip receives (on the radio, Jan 1,
//!   2027: 70 dB over its surroundings). The Radio task keeps it on; nothing is transmitted.
//! - **Nobody hears it:** the speaker is off, and the chip's audio volume is at its lowest step ([`QUIET`]), in case some
//!   gets past: 32 dB under what a heard slot has, and still timed well enough (amplitude 31 instead of 1234 of 2048,
//!   over 1.5 of noise; 7 s gave +-0.014 ppm, as the loud one: on the radio, Jan 1, 2027).
//! - **Its phase:** every [`BLOCK`] samples (20 ms) are mixed with what the tone would be by the MCU's clock. The phase
//!   left over drifts by how far apart the crystals are: for 2 ppm 0.00007 of a turn a block, so it is fitted over
//!   [`STRETCH`] blocks, as the GPS module's bits are ([`Line`]).
//! - **Samples lost or doubled:** the phase jumps, and the stretch ends there ([`Report::cuts`]), without the blocks that
//!   touch the jump, which may hold a part of it too small to see. So a jump costs time, not truth. (On the radio, Jan 1,
//!   2027: one sample too many at most battery readings, every 2 s.)
//!
//! Pure logic, in two parts: the DSP task mixes the samples ([`Mix`]) and sends each block's sums; the GPS task makes
//! phases of them and fits the line ([`Tone`]).
use super::line::{Fit, Line};
use crate::sat::fmath::{atan2, sqrt};

/// REG_71: 1733 Hz, away from the keypad light's 2 kHz and from mains harmonics.
pub const WORD: u16 = 17_892;
/// REG_70: tone 1 on, at a gain that stays well under full scale.
pub const GAIN: u16 = 0xA000;
/// REG_48's bits that are its volume (the DAC gain, 15 in receive): all 0 is its lowest step, not a mute. REG_70's gain
/// can't do it: at 0 the tone is still half as strong.
pub const QUIET: u16 = 0x000F;
/// The samples a phase is taken over, at [`crate::audio::ADC_HZ`].
pub const BLOCK: u32 = crate::audio::ADC_HZ / 50;
/// The blocks a stretch is fitted over (5 s).
const STRETCH: i64 = 250;
/// The tone's turns in a block by the MCU's clock, in 2^-32 of a turn: `WORD` x 26 MHz / 2^28 x 20 ms x 2^32.
const TURNS: u64 = WORD as u64 * 26_000_000 / 50 * 16;
/// The tone's step a sample: cos and sin of 2 pi `WORD` x 26 MHz / 2^28 / 48000 (the test checks them).
const STEP: (f32, f32) = (0.974_380_6, 0.224_905_39);
/// More than this from one block to the next is no clock's difference but lost samples: 0.05 rad, in 2^-32 turns.
const JUMP: u32 = 34_000_000;
/// Under this amplitude (of 2048) there is no tone to time: a third of what [`QUIET`] leaves.
const WEAK: f32 = 10.0;

/// What has been measured since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The phase against the blocks: 2^-24 turns a block ([`PER_E4`]).
    pub line: Line,
    /// The blocks in it, the stretches a jump ended, and the blocks with too little tone.
    pub blocks: u32,
    pub cuts: u32,
    pub weak: u32,
    /// The tone's amplitude in the last block, of 2048.
    pub level: u16,
}

/// `sxy / sxx` of [`Report::line`] for one ten thousandth of a ppm.
pub const PER_E4: f64 = TURNS as f64 / 256.0 / 1e10;

/// A block's number since the mixing began, and its sums.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub i: u32,
    pub sum: (f32, f32),
}

/// The samples mixed with the tone as it would be by the MCU's clock.
#[derive(Clone, Copy, Debug)]
pub struct Mix {
    /// That tone at this sample.
    at: (f32, f32),
    sum: (f32, f32),
    /// The block's samples so far and their sum; the block before's mean, taken off as the signal's rest.
    n: u32,
    raw: u32,
    rest: f32,
    i: u32,
}

/// A fresh one, as a named static: an unnamed constant template would sit in slow flash (`firmware/memory.x`).
pub static FRESH: Mix = Mix { at: (1.0, 0.0), sum: (0.0, 0.0), n: 0, raw: 0, rest: 2048.0, i: 0 };

impl Mix {
    /// One ADC1 sample (12 bits, unsigned); the block when it ended one. Inlined into the DSP task: the rest of this
    /// module is in the slow flash.
    #[inline(always)]
    pub fn push(&mut self, s: u16) -> Option<Block> {
        let (x, (c, d)) = (s as f32 - self.rest, self.at);
        self.raw += s as u32;
        self.sum = (self.sum.0 + x * c, self.sum.1 - x * d);
        self.at = (c * STEP.0 - d * STEP.1, d * STEP.0 + c * STEP.1);
        self.n += 1;
        if self.n < BLOCK {
            return None;
        }
        let b = Block { i: self.i, sum: self.sum };
        *self = Mix { at: (1.0, 0.0), sum: (0.0, 0.0), n: 0, raw: 0, rest: self.raw as f32 / BLOCK as f32, i: self.i.wrapping_add(1) };
        Some(b)
    }
}

/// The blocks' phases into a [`Report`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Tone {
    /// The last block's number and its phase less the tone's turns by the MCU's clock up to it (2^-32).
    last: Option<(u32, u32)>,
    /// The last block's step, into the run only once the next one joins on.
    step: Option<(i32, i32)>,
    run: Fit,
    pub report: Report,
}

impl Tone {
    pub fn block(&mut self, b: Block) {
        let (re, im) = b.sum;
        let level = sqrt(re * re + im * im) * (2.0 / BLOCK as f32);
        self.report.level = level as u16;
        if level < WEAK {
            self.report.weak += 1;
            self.close();
            self.last = None;
            return;
        }
        // in 2^-32 turns; the cast of a negative angle wraps, as the turns do
        let phase = ((atan2(im, re) * (4_294_967_296.0 / core::f32::consts::TAU)) as i64 as u32).wrapping_sub((TURNS as u32).wrapping_mul(b.i));
        // a block missing in between, or the mixing begun afresh, is a cut too
        let moved = self.last.replace((b.i, phase)).map(|(i, l)| (b.i.wrapping_sub(i) == 1, phase.wrapping_sub(l) as i32));
        match moved {
            Some((true, d)) if d.unsigned_abs() < JUMP => {
                if let Some((x, y)) = self.step.replace((1, (d + 128) >> 8)) {
                    self.run.push(x, y);
                    if self.run.len() >= STRETCH {
                        // the next stretch begins at the block after, whose step doesn't count
                        self.report.blocks += self.run.close(&mut self.report.line);
                    }
                }
            }
            // a jump: the block before (waiting in `step`) and this one are left out. One within a block shows in two
            // steps, and counts once.
            Some(_) => {
                self.report.cuts += self.step.is_some() as u32;
                self.close();
            }
            // the first, or the one after a weak one: it may hold where the tone came back
            None => self.close(),
        }
    }

    fn close(&mut self) {
        self.step = None;
        self.report.blocks += self.run.close(&mut self.report.line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ADC_HZ;
    use std::f64::consts::TAU;

    const HZ: f64 = WORD as f64 * 26e6 / (1u64 << 28) as f64;

    /// Both halves together.
    struct Both(Mix, Tone);

    fn fresh() -> Both {
        Both(FRESH, Tone::default())
    }

    /// `secs` of the tone `ppm` fast, with noise and the battery readings' loss (`lost` samples every 2 s and a bit, so
    /// anywhere in a block; less than 0: too many).
    fn feed(Both(mix, tone): &mut Both, secs: u32, ppm: f64, amp: f64, noise: f64, lost: i32) {
        let (mut seed, mut skipped) = (99u32, 0i32);
        for i in 0..secs * ADC_HZ {
            if i != 0 && i % (2 * ADC_HZ + 331) == 0 {
                skipped += lost;
            }
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 8) as f64 / (1u32 << 24) as f64 - 0.5;
            let at = (i as i32 + skipped) as f64 / ADC_HZ as f64;
            let x = 2071.0 + amp * (TAU * HZ * (1.0 + ppm * 1e-6) * at + 1.0).sin() + noise * n;
            if let Some(b) = mix.push(x.clamp(0.0, 4095.0) as u16) {
                tone.block(b);
            }
        }
    }

    fn ppm(r: &Report) -> f64 {
        r.line.sxy as f64 / r.line.sxx as f64 / PER_E4 / 1e4
    }

    #[test]
    fn the_constants() {
        let w = TAU * HZ / ADC_HZ as f64;
        assert!((STEP.0 as f64 - w.cos()).abs() < 1e-7 && (STEP.1 as f64 - w.sin()).abs() < 1e-7);
        assert!((TURNS as f64 / (1u64 << 32) as f64 - HZ / 50.0).abs() < 1e-9);
        assert_eq!(BLOCK, 960);
    }

    #[test]
    fn the_crystals_difference_is_found() {
        for want in [-40.0, -2.0, 0.0, 0.09, 1.95, 25.0] {
            let mut t = fresh();
            feed(&mut t, 31, want, 800.0, 60.0, 0);
            let r = t.1.report;
            assert!((ppm(&r) - want).abs() < 0.01, "{want}: {} {r:?}", ppm(&r));
            assert_eq!((r.blocks, r.cuts, r.weak), (1500, 0, 0), "{want}");
            assert!((780..820).contains(&r.level), "{}", r.level);
        }
    }

    /// As it was on the radio: ten samples gone every 2 s. Each is a cut, and the answer stays.
    #[test]
    fn lost_samples_cost_no_truth() {
        let mut t = fresh();
        feed(&mut t, 31, 1.95, 800.0, 60.0, 10);
        let r = t.1.report;
        assert_eq!(r.cuts, 15);
        assert!(r.blocks > 1300 && (ppm(&r) - 1.95).abs() < 0.03, "{} {r:?}", ppm(&r));
    }

    /// As it is with the battery readings between samples: one too many now and then, anywhere in a block. A part of that
    /// jump can be too small to see, and mustn't lean on the answer.
    #[test]
    fn a_doubled_sample_leaves_no_lean() {
        let mut t = fresh();
        feed(&mut t, 61, 1.95, 800.0, 10.0, -1);
        let r = t.1.report;
        assert!(r.cuts == 30 && r.blocks > 2700, "{r:?}");
        assert!((ppm(&r) - 1.95).abs() < 0.004, "{} {r:?}", ppm(&r));
    }

    /// As quiet as the radio plays it ([`QUIET`]), with the noise it has there: a minute is within 0.015 ppm, and the check
    /// wants three that agree to 0.05. Even with a sample too many every 2 s it stays under that.
    #[test]
    fn a_quiet_tone_is_enough() {
        for (lost, within) in [(0, 0.015), (-1, 0.05)] {
            for want in [-12.0, 0.09, 1.95] {
                let mut t = fresh();
                feed(&mut t, 61, want, 30.7, 10.0, lost);
                let r = t.1.report;
                assert!((29..32).contains(&r.level) && r.weak == 0 && r.blocks > 2700, "{r:?}");
                assert!((ppm(&r) - want).abs() < within, "{want}: {} {r:?}", ppm(&r));
            }
        }
    }

    /// The tone off, or noise alone: nothing is timed. Back on, it goes on.
    #[test]
    fn no_tone_no_answer() {
        let mut t = fresh();
        feed(&mut t, 4, 0.0, 0.0, 100.0, 0);
        assert_eq!((t.1.report.blocks, t.1.report.line, t.1.report.weak), (0, Line::default(), 200));
        feed(&mut t, 11, -3.0, 500.0, 60.0, 0);
        assert!(t.1.report.blocks >= 500 && (ppm(&t.1.report) + 3.0).abs() < 0.03, "{:?}", t.1.report);
    }

    /// Blocks that never reached the GPS task, and the mixing begun again under it: a cut each, no nonsense.
    #[test]
    fn missing_blocks() {
        let (mut mix, mut tone) = (FRESH, Tone::default());
        let mut k = 0;
        for i in 0..31 * ADC_HZ {
            if i == 20 * ADC_HZ {
                mix = FRESH;
            }
            let x = 2048.0 + 700.0 * (TAU * HZ * (1.0 + 1.95e-6) * i as f64 / ADC_HZ as f64).sin();
            if let Some(b) = mix.push(x as u16) {
                k += 1;
                if !(500..503).contains(&k) {
                    tone.block(b);
                }
            }
        }
        let r = tone.report;
        assert_eq!((r.cuts, r.weak), (2, 0));
        assert!(r.blocks > 1000 && (ppm(&r) - 1.95).abs() < 0.03, "{} {r:?}", ppm(&r));
    }
}
