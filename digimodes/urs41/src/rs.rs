//! A frame's Reed-Solomon code: RS(255,231) on GF(256) with 0x11D, roots α⁰ to α²³, shortened.
//!
//! Two codewords, interleaved: codeword k's message is every second byte from 56 + k, its 24 check bytes sit together
//! at 8 + 24k. Both run upwards: the first check byte is x⁰'s coefficient, the first message byte x²⁴'s. The header
//! isn't covered. (`ufx25::rs` is on the same field but its roots start at α¹, so its decoder doesn't fit as it is.)
//!
//! The decoder is Berlekamp-Massey, Chien search and Forney, about 0.3 KB of stack.

use crate::{EXTENDED, STANDARD};
use ufx25::gf::{self, div, mul, mul_exp, pow};

/// Check bytes in a codeword, and the wrong bytes it can put right.
pub const PARITY: usize = 24;
pub const MAX_ERRORS: usize = 12;

/// The generator (x + α⁰)(x + α¹)...(x + α²³), x⁰'s coefficient first; x²⁴'s, a 1, left out.
static GENERATOR: [u8; PARITY] = generator();

const fn generator() -> [u8; PARITY] {
    let mut g = [0u8; PARITY + 1];
    g[0] = 1;
    let mut root = 1u8;
    let mut i = 0;
    while i < PARITY {
        let mut j = PARITY;
        while j > 0 {
            g[j] = g[j - 1] ^ const_mul(g[j], root);
            j -= 1;
        }
        g[0] = const_mul(g[0], root);
        root = const_mul(root, 2);
        i += 1;
    }
    let mut out = [0; PARITY];
    let mut i = 0;
    while i < PARITY {
        out[i] = g[i];
        i += 1;
    }
    out
}

/// `gf::mul` without its tables, which a constant can't read.
const fn const_mul(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut p) = (a as u16, b, 0u16);
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        a <<= 1;
        if a & 0x100 != 0 {
            a ^= gf::POLY;
        }
        b >>= 1;
    }
    p as u8
}

/// The frame's byte that is x^d's coefficient in codeword k.
#[inline]
fn place(k: usize, d: usize) -> usize {
    if d < PARITY { 8 + PARITY * k + d } else { 56 + k + 2 * (d - PARITY) }
}

/// A codeword's length in a frame of `len` bytes.
fn codeword(len: usize) -> usize {
    assert!(len == STANDARD || len == EXTENDED, "not a frame's length");
    PARITY + (len - 56) / 2
}

/// Writes the check bytes (8 to 55) of a frame whose bytes from 56 on are final.
///
/// Panics unless the frame is [`crate::STANDARD`] or [`crate::EXTENDED`] bytes.
pub fn encode(frame: &mut [u8]) {
    let n = codeword(frame.len());
    for k in 0..2 {
        // the message times x²⁴, divided by the generator from the top: what remains is the check bytes
        let mut r = [0u8; PARITY];
        for d in (PARITY..n).rev() {
            let f = frame[place(k, d)] ^ r[PARITY - 1];
            for j in (1..PARITY).rev() {
                r[j] = r[j - 1] ^ mul(f, GENERATOR[j]);
            }
            r[0] = mul(f, GENERATOR[0]);
        }
        frame[place(k, 0)..place(k, 0) + PARITY].copy_from_slice(&r);
    }
}

/// Corrects a clear frame in place.
///
/// For each codeword, the bytes put right, or None when it has more than [`MAX_ERRORS`] wrong: that codeword is then
/// left as it came (its blocks may still pass their own CRCs).
///
/// Panics unless the frame is [`crate::STANDARD`] or [`crate::EXTENDED`] bytes.
pub fn correct(frame: &mut [u8]) -> [Option<u8>; 2] {
    let n = codeword(frame.len());
    [correct_one(frame, 0, n), correct_one(frame, 1, n)]
}

/// Codeword k, `n` bytes long.
#[inline(never)]
fn correct_one(frame: &mut [u8], k: usize, n: usize) -> Option<u8> {
    // Syndromes: the codeword at each root.
    let mut s = [0u8; PARITY];
    for (i, s) in s.iter_mut().enumerate() {
        *s = (0..n).rev().fold(0, |acc, d| mul_exp(acc, i) ^ frame[place(k, d)]);
    }
    if s == [0; PARITY] {
        return Some(0);
    }

    // Berlekamp-Massey: the shortest recurrence behind the syndromes, the error locator Λ.
    let mut locator = [0u8; PARITY + 1];
    let mut before = [0u8; PARITY + 1];
    locator[0] = 1;
    before[0] = 1;
    let (mut len, mut shift, mut before_gap) = (0, 1, 1);
    for i in 0..PARITY {
        let gap = (1..=len).fold(s[i], |acc, j| acc ^ mul(locator[j], s[i - j]));
        if gap == 0 {
            shift += 1;
            continue;
        }
        let was = locator;
        let f = div(gap, before_gap);
        for j in shift..=PARITY {
            locator[j] ^= mul(f, before[j - shift]);
        }
        if 2 * len <= i {
            len = i + 1 - len;
            (before, before_gap, shift) = (was, gap, 1);
        } else {
            shift += 1;
        }
    }
    if len > MAX_ERRORS {
        return None;
    }
    let locator = &locator[..=len];

    // The evaluator Ω = S·Λ mod x²⁴; its degree is below the locator's.
    let mut evaluator = [0u8; MAX_ERRORS];
    for (i, o) in evaluator[..len].iter_mut().enumerate() {
        *o = (0..=i).fold(0, |acc, j| acc ^ mul(locator[j], s[i - j]));
    }

    // Chien: byte d is wrong where Λ(α^-d) = 0. Forney: by α^d Ω(α^-d) / Λ'(α^-d). Nothing is written before every
    // error the locator promises has been found inside the frame (a place in the shortened part is never one).
    let mut errors = [(0u8, 0u8); MAX_ERRORS];
    let mut found = 0;
    for d in 0..n {
        let x = (255 - d) % 255; // α^-d, as a power
        let at = |p: &[u8]| p.iter().rev().fold(0, |acc, &c| mul_exp(acc, x) ^ c);
        if at(locator) != 0 {
            continue;
        }
        // the derivative keeps the odd powers, each one down
        let slope = (1..=len).step_by(2).fold(0, |acc, j| acc ^ mul(locator[j], pow(x * (j - 1))));
        if slope == 0 || found == len {
            return None;
        }
        errors[found] = (d as u8, mul(pow(d), div(at(&evaluator[..len]), slope)));
        found += 1;
    }
    if found != len {
        return None;
    }
    for &(d, e) in &errors[..found] {
        frame[place(k, d as usize)] ^= e;
    }
    Some(found as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The generator is zero at each of its 24 roots, and at the next one it isn't.
    #[test]
    fn generator_roots() {
        let at = |i: usize| GENERATOR.iter().rev().fold(1, |acc, &c| mul_exp(acc, i) ^ c);
        assert!((0..PARITY).all(|i| at(i) == 0));
        assert!(at(PARITY) != 0 && at(254) != 0);
    }

    /// The constant multiplication agrees with the tables.
    #[test]
    fn multiplications_agree() {
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                assert_eq!(const_mul(a, b), mul(a, b), "{a} x {b}");
            }
        }
    }
}
