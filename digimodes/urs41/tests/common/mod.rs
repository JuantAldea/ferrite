//! What the tests share: the vectors, a sonde's signal made without the crate's own modulator, and a small channel.
#![allow(dead_code)] // each test file uses its part

use ferrite_fuzzkit::{unhex, Rng};
use urs41::{HEADER, MASK};

fn vector(text: &str) -> Vec<u8> {
    unhex(&text.lines().filter(|l| !l.starts_with('#')).collect::<String>()).unwrap()
}

/// The made-up sonde's frames (tools/vectors.py), clear, and the standard one as sent.
pub fn standard() -> Vec<u8> {
    vector(include_str!("../vectors/standard.hex"))
}

pub fn extended() -> Vec<u8> {
    vector(include_str!("../vectors/extended.hex"))
}

pub fn standard_air() -> Vec<u8> {
    vector(include_str!("../vectors/standard-air.hex"))
}

pub fn calibration() -> Vec<u8> {
    vector(include_str!("../vectors/calibration.hex"))
}

/// Whitened here, not by the crate.
pub fn air(clear: &[u8]) -> Vec<u8> {
    clear.iter().enumerate().map(|(i, b)| b ^ MASK[i % 64]).collect()
}

/// Bytes to bits as sent, least significant first.
pub fn bits(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().flat_map(|b| (0..8).map(move |i| b >> i & 1)).collect()
}

/// A whole transmission's bits: the preamble (ends in a 1), then the frame.
pub fn burst(clear: &[u8]) -> Vec<u8> {
    let mut b: Vec<u8> = (0..320).map(|i| i as u8 & 1).collect();
    b.extend(bits(&air(clear)));
    b
}

/// A frame of nothing but noise after a good header: what a false start or a hopeless signal looks like.
pub fn hopeless(r: &mut Rng) -> Vec<u8> {
    let mut f = HEADER.to_vec();
    f.extend(r.bytes(312));
    f[56] = 0x0F;
    f
}

pub fn gauss(r: &mut Rng) -> f64 {
    let u = |r: &mut Rng| ((r.u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
    (-2.0 * u(r).ln()).sqrt() * (std::f64::consts::TAU * u(r)).cos()
}

/// How a sonde arrives at the decoder.
#[derive(Clone, Copy)]
pub struct Air {
    pub rate: f64,
    pub baud: f64,
    /// A long run's level: the deviation as the audio has it.
    pub level: f64,
    /// The carrier's frequency error, as audio: added to everything.
    pub offset: f64,
    /// White noise, one standard deviation.
    pub noise: f64,
    pub inverted: bool,
    /// Where in a bit the first sample falls, 0 to 1.
    pub start: f64,
}

impl Default for Air {
    fn default() -> Self {
        Air { rate: 24_000.0, baud: 4800.0, level: 6000.0, offset: 0.0, noise: 0.0, inverted: false, start: 0.0 }
    }
}

/// The normal distribution's running total (Abramowitz and Stegun 7.1.26, good to 1e-7).
fn phi(x: f64) -> f64 {
    let z = x.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let e = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-z * z).exp();
    if x < 0.0 { (1.0 - e) / 2.0 } else { (1.0 + e) / 2.0 }
}

impl Air {
    /// Bits as an FM discriminator gives them: Gaussian-shaped (BT 0.5), by its step response, bit by bit.
    pub fn audio(&self, bits: &[u8], r: &mut Rng) -> Vec<i16> {
        const SIGMA: f64 = 0.265; // bits: sqrt(ln 2) / (2 pi 0.5)
        let n = (bits.len() as f64 * self.rate / self.baud) as usize;
        let nrz = |i: i64| if i < 0 || i as usize >= bits.len() { 0.0 } else { bits[i as usize] as f64 * 2.0 - 1.0 };
        (0..n)
            .map(|k| {
                let t = k as f64 * self.baud / self.rate + self.start;
                let at = t.floor() as i64;
                let v: f64 = (at - 2..=at + 2).map(|i| nrz(i) * (phi((t - i as f64) / SIGMA) - phi((t - i as f64 - 1.0) / SIGMA))).sum();
                let v = if self.inverted { -v } else { v };
                (v * self.level + self.offset + self.noise * gauss(r)).clamp(-32768.0, 32767.0) as i16
            })
            .collect()
    }

    /// Between transmissions: a carrier with nothing on it.
    pub fn quiet(&self, seconds: f64, r: &mut Rng) -> Vec<i16> {
        (0..(seconds * self.rate) as usize).map(|_| (self.offset + self.noise * gauss(r)) as i16).collect()
    }
}

/// From the RT-950's DAC to the air with the chip's filters bypassed, in Hz of deviation: turned over, a first-order
/// low-pass at `low_pass` Hz and high-pass at `high_pass` (168 and 35 measured, crates/ferrite-core/src/txeq.rs; the
/// same bench had 1385 Hz from a 1 kHz tone of 4000).
pub fn on_the_air(x: &[i16], low_pass: f64, high_pass: f64) -> Vec<i16> {
    let share = |f: f64| 1.0 - (-std::f64::consts::TAU * f / 48_000.0).exp();
    let hz = 1385.0 / 4000.0 * (1.0 + (1000.0 / low_pass).powi(2)).sqrt();
    let (mut y, mut dc) = (0.0, 0.0);
    x.iter()
        .map(|&v| {
            y += (v as f64 - y) * share(low_pass);
            dc += (y - dc) * share(high_pass);
            (-(y - dc) * hz) as i16
        })
        .collect()
}

/// A receiver that tells a 1 from a 0 by a fixed level and never follows the signal, as a radio chip's: how far the
/// worst bit of `want` is on its right side, at the best timing (below 0: read wrong). 48 kHz.
pub fn worst_bit(x: &[i16], want: &[u8]) -> i32 {
    let y = path(x, 48_000.0, 2600.0, 0.0);
    let worst = |from: usize| want.iter().enumerate().map(|(i, &b)| y.get(from + i * 10).map_or(-9999, |&v| if b != 0 { v as i32 } else { -(v as i32) })).min().unwrap();
    (0..60).map(worst).max().unwrap()
}

/// A windowed-sinc low-pass at `cut` Hz, then a one-pole high-pass at `low` Hz (0: none): the radio's audio path.
pub fn path(x: &[i16], rate: f64, cut: f64, low: f64) -> Vec<i16> {
    const HALF: i64 = 40;
    let taps: Vec<f64> = (-HALF..=HALF)
        .map(|i| {
            let (i, w) = (i as f64, 0.54 + 0.46 * (std::f64::consts::PI * i as f64 / HALF as f64).cos());
            let a = std::f64::consts::TAU * cut / rate;
            w * if i == 0.0 { a } else { (a * i).sin() / i } / std::f64::consts::PI
        })
        .collect();
    let a = 1.0 - (-std::f64::consts::TAU * low / rate).exp();
    let mut dc = 0.0;
    (0..x.len() as i64)
        .map(|n| {
            let y: f64 = taps.iter().zip(n - HALF..).map(|(t, i)| t * x.get(i as usize).copied().unwrap_or(0) as f64).sum();
            dc += (y - dc) * a;
            (y - dc).clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}
