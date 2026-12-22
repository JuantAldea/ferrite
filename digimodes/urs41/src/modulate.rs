//! A frame to audio for an FM modulator: 4800-baud Gaussian FSK (BT 0.5), a sample at a time.

use udsp::gauss;

/// Settings for transmission.
#[derive(Clone, Copy, Debug)]
pub struct TxConfig {
    /// A whole number of samples a bit: 48 000 is ten.
    pub rate_hz: u32,
    /// Silence before the preamble, plain carrier on the air: for a receiver that takes a while to get going, and for a
    /// transmitter whose carrier takes a while to settle at its frequency. A receiver that tunes itself once, at the
    /// preamble, loses a frame if the carrier then moves on.
    pub lead_ms: u16,
    /// Alternating bits before the frame, ending in a 1.
    pub preamble_bits: u16,
    /// What a long run of equal bits settles at, full scale 32767: the deviation. (With `undo_low_pass_hz` set the
    /// samples reach some 15 times that at the bits' edges.)
    pub amp: i16,
    /// Off, a 1 is a positive sample. The RT-950's way from the DAC to the air turns it over, so its firmware sets it.
    pub invert: bool,
    /// The transmitter's way to the air has a first-order low-pass at this corner, which is undone here. 0: none.
    pub undo_low_pass_hz: u16,
    /// It has a first-order high-pass at this corner (a coupling capacitor), moved down to about 4 Hz here. 0: none.
    ///
    /// A run of equal bits sinks towards the middle through it. [`crate::Receiver`] follows that; a radio chip that
    /// tells a 1 from a 0 by a fixed level doesn't.
    pub undo_high_pass_hz: u16,
}

impl Default for TxConfig {
    fn default() -> Self {
        TxConfig { rate_hz: 48_000, lead_ms: 0, preamble_bits: crate::PREAMBLE_BITS, amp: 4920, invert: false, undo_low_pass_hz: 0, undo_high_pass_hz: 0 }
    }
}

/// The silence asked for, the preamble, then `air`'s bytes, least significant bit first: an iterator of samples.
///
/// It starts and ends at 0, a bit's time before the first bit and after the last, so the carrier slides out and back.
pub struct Modulator<'a> {
    air: &'a [u8],
    /// Samples of silence still to come.
    lead: u32,
    preamble: usize,
    /// Of a 1; below 0 upside down.
    amp: i32,
    /// Samples a bit, those of this bit done, and what one is of a bit (2^32 a bit).
    n: u32,
    done: u32,
    step: u32,
    /// Where `after` is in the whole transmission.
    at: usize,
    /// The bit before, this one and the one after: +-1, or 0 before the first and past the last.
    before: i8,
    bit: i8,
    after: i8,
    /// The low-pass undone: how much of the step from the last level is added (1/256ths), and that level (Q15).
    edge: i32,
    last: i32,
    /// The high-pass undone: how much of the sum of all levels so far is added (1/65536ths), and that sum (Q15), which
    /// itself fades at 4 Hz.
    sum_gain: i32,
    sum: i64,
}

/// The sum's fade a sample, as a shift: 48 kHz / 2^11 / 2 pi = 3.7 Hz.
const FADE: u32 = 11;

impl<'a> Modulator<'a> {
    /// `air` is a [`crate::whiten`]ed frame. Panics unless `rate_hz` is a whole multiple of 4800, from 4 to 16 of it.
    pub fn new(air: &'a [u8], cfg: TxConfig) -> Self {
        let n = cfg.rate_hz / crate::BAUD;
        assert!(cfg.rate_hz.is_multiple_of(crate::BAUD) && (4..=16).contains(&n), "4 to 16 samples a bit");
        let amp = if cfg.invert { -(cfg.amp as i32) } else { cfg.amp as i32 };
        let step = ((1u64 << 32) / n as u64) as u32;
        // p / (1 - p) of the low-pass's pole p, by its series: rate / (2 pi corner) - 1/2
        let edge = match cfg.undo_low_pass_hz as u64 {
            0 => 0,
            hz => (cfg.rate_hz as u64 * 256_000 / (6283 * hz)) as i32 - 128,
        };
        // 2 pi corner / rate, less what the sum's own fade takes off
        let sum_gain = match cfg.undo_high_pass_hz as u64 {
            0 => 0,
            hz => ((6283 * hz * 65_536 / (cfg.rate_hz as u64 * 1000)) as i32 - (65_536 >> FADE)).max(0),
        };
        let mut m = Modulator { air, lead: cfg.rate_hz / 1000 * cfg.lead_ms as u32, preamble: cfg.preamble_bits as usize, amp, n, done: 0, step, at: 0, before: 0, bit: 0, after: 0, edge, last: 0, sum_gain, sum: 0 };
        m.after = m.bit_at(0);
        m
    }

    fn bits(&self) -> usize {
        self.preamble + self.air.len() * 8
    }

    /// Bit `i` of the transmission, +-1; 0 past its end.
    fn bit_at(&self, i: usize) -> i8 {
        let one = if i < self.preamble {
            !(self.preamble - i).is_multiple_of(2)
        } else {
            let i = i - self.preamble;
            let Some(byte) = self.air.get(i / 8) else { return 0 };
            byte >> (i % 8) & 1 != 0
        };
        if one { 1 } else { -1 }
    }
}

impl Iterator for Modulator<'_> {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        if self.lead > 0 {
            self.lead -= 1;
            return Some(0);
        }
        // `at` is one past the end while the last bit goes out, two past while its pulse dies away
        if self.at > self.bits() + 1 {
            return None;
        }
        // (the sample is in the middle of its share of the bit)
        let level = gauss::level(self.before, self.bit, self.after, self.done * self.step + self.step / 2);
        self.done += 1;
        if self.done == self.n {
            self.done = 0;
            self.at += 1;
            (self.before, self.bit, self.after) = (self.bit, self.after, self.bit_at(self.at));
        }
        let level = level * self.amp;
        let mut x = level as i64 + (((level - self.last) as i64 * self.edge as i64) >> 8);
        self.last = level;
        if self.sum_gain != 0 {
            self.sum += x - (self.sum >> FADE);
            x += (self.sum * self.sum_gain as i64) >> 16;
        }
        Some((x >> 15).clamp(-32767, 32767) as i16)
    }
}
