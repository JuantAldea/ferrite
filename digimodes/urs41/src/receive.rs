//! Discriminator audio to raw frames.
//!
//! **Finding a frame.** At every sample the last 64 bits' averages are correlated with the header, less their mean and
//! over their spread, so the audio's level, offset and polarity don't matter. The match's best place gives the bit
//! timing, and the levels of its 0s and 1s give the threshold. All of it comes from one ring of running sums: a
//! stretch's sum is the difference of its two ends, so the header's 1s cost one read where each run of them begins and
//! one where it ends, and whole numbers never drift. After a hopeless sample the next one is passed over.
//!
//! **Reading it.** A bit is its average against the threshold. The averages a sample early and a sample late say which
//! way the timing is off; the threshold follows the carrier slowly.

use crate::{whiten, Kind, BAUD, EXTENDED, HEADER_AIR, MASK};

/// A frame as heard: clear, not yet corrected ([`crate::rs::correct`] is for a task, not the audio path).
#[derive(Clone, Copy, Debug)]
pub struct Raw<'a> {
    /// [`crate::STANDARD`] or [`crate::EXTENDED`] bytes.
    pub bytes: &'a [u8],
    /// Received upside down (put right here): the receiver's audio turns it over, or the sender does.
    pub inverted: bool,
    /// How far off the levels of a 0 and a 1 its bits were, squared, on average, over half the way between the two
    /// (squared as well). 0 is a perfect signal; over about 0.2 few frames can be corrected.
    pub blur: f32,
    /// Which of a [`crate::Bank`]'s receivers read it; 0 without one.
    pub arm: u8,
}

/// The most samples a bit may have.
const MAX_SAMPLES: usize = 10;

/// The running sums a receiver keeps ([`Rx`]) for this many samples a bit, or fewer.
pub const fn ring(samples_a_bit: usize) -> usize {
    (BITS + 1) * samples_a_bit + 1
}

/// The header as sent, its first bit lowest: its length in bits, and how many are 1 and 0.
const HEADER: u64 = u64::from_le_bytes(HEADER_AIR);
const BITS: usize = 64;
const ONES: i32 = HEADER.count_ones() as i32;
const ZEROS: i32 = HEADER.count_zeros() as i32;

/// Where its 1s begin and end, in turn, as bits: the first run of them begins at the first and ends before the second.
static EDGES: [u8; edge_count()] = edges();

/// Does bit `b` differ from the one before? (0s come before the header and after it.)
const fn is_edge(b: usize) -> bool {
    let before = if b == 0 { 0 } else { HEADER >> (b - 1) & 1 };
    let here = if b == BITS { 0 } else { HEADER >> b & 1 };
    before != here
}

const fn edge_count() -> usize {
    let (mut n, mut b) = (0, 0);
    while b <= BITS {
        n += is_edge(b) as usize;
        b += 1;
    }
    n
}

const fn edges() -> [u8; edge_count()] {
    let mut out = [0; edge_count()];
    let (mut n, mut b) = (0, 0);
    while b <= BITS {
        if is_edge(b) {
            out[n] = b as u8;
            n += 1;
        }
        b += 1;
    }
    out
}

/// A timing step waits for this many more bits to say early than late, or late than early.
const TIMING_VOTES: i32 = 24;
/// Receivers of one signal complete a frame this many bits apart at the most ([`crate::Bank`]): their filters hold the
/// signal back by up to some 6 bits, each its own.
pub(crate) const TWIN_BITS: usize = 10;
/// The part of a bit's error the threshold follows.
const FOLLOW: f32 = 1.0 / 128.0;

/// One sonde's signal. Looks for the header in either polarity, whatever the audio's level and offset. `RING` is
/// [`ring`] of the samples a bit has: most of its memory.
pub struct Rx<const RING: usize> {
    /// Samples a bit.
    n: usize,
    /// Running sums of the audio (they wrap; their differences don't mind), the newest at `at`: the header's 64 bits
    /// and the one before, `65 n + 1` in use.
    sums: [i32; RING],
    at: usize,
    /// For each place in a bit, the last 64 bits' sums there, squared and added.
    squares: [i64; MAX_SAMPLES],
    place: usize,
    header: Option<Match>,
    /// The next sample needn't be searched.
    skip: bool,
    reading: Option<Reading>,
    frame: [u8; EXTENDED],
    /// The last frame's [`Raw::blur`].
    blur: f32,
}

/// Any rate it can do, up to 48 kHz.
pub type Receiver = Rx<{ ring(MAX_SAMPLES) }>;

/// The header's best match so far.
#[derive(Clone, Copy)]
struct Match {
    /// The correlation, squared.
    score: f32,
    /// Samples since.
    age: usize,
    /// Halfway between its 0s' level and its 1s', and from there to its 1s': below 0 upside down.
    middle: f32,
    swing: f32,
}

/// Where the frame being read has got to.
struct Reading {
    middle: f32,
    /// Without its sign, which is `inverted`.
    swing: f32,
    inverted: bool,
    /// Samples until the one after the next bit's middle, and what the two before it gave.
    left: usize,
    early: f32,
    centre: f32,
    /// Votes for a later sample, less those for an earlier one.
    votes: i32,
    /// [`Raw::blur`], added up.
    blur: f32,
    /// Bits read, and the frame's length: [`EXTENDED`] until the length byte is in.
    bits: usize,
    size: usize,
}

impl<const RING: usize> Rx<RING> {
    /// Audio at `rate_hz`: 24 000 (five samples a bit) in Ferrite, up to 48 000. Panics unless it is a whole multiple
    /// of 4800, from 4 to 10 of it, and no more than `RING` has room for.
    pub fn new(rate_hz: u32) -> Self {
        let n = (rate_hz / BAUD) as usize;
        assert!(rate_hz.is_multiple_of(BAUD) && matches!(n, 4..=MAX_SAMPLES), "4 to 10 samples a bit");
        assert!(ring(n) <= RING, "no room for so many samples a bit");
        Rx {
            n,
            sums: [0; RING],
            at: 0,
            squares: [0; MAX_SAMPLES],
            place: 0,
            header: None,
            skip: false,
            reading: None,
            frame: [0; EXTENDED],
            blur: 0.0,
        }
    }

    /// Takes a block of samples of any length and calls `found` for each frame that ends in it.
    pub fn feed(&mut self, audio: &[i16], mut found: impl FnMut(Raw<'_>)) {
        for &x in audio {
            if let Some((size, inverted)) = self.sample(x) {
                found(Raw { bytes: &self.frame[..size], inverted, blur: self.blur, arm: 0 });
            }
        }
    }

    /// Forgets the frame being read (the radio was retuned).
    pub fn reset(&mut self) {
        // (in place: a new one would be 3 KB on the stack)
        self.sums.fill(0);
        self.squares.fill(0);
        self.header = None;
        self.skip = false;
        self.reading = None;
    }

    /// Nothing more will be heard for a while: forgets the frame being read, not the audio. (Its sums stay those of the
    /// audio it was given, so it can go on with later audio as it is.)
    pub(crate) fn pause(&mut self) {
        self.header = None;
        self.skip = false;
        self.reading = None;
    }

    pub(crate) fn samples_a_bit(&self) -> usize {
        self.n
    }

    /// The last frame, `size` bytes of it (until the next one's header is heard), and its [`Raw::blur`].
    pub(crate) fn last(&self, size: usize) -> (&[u8], f32) {
        (&self.frame[..size], self.blur)
    }

    /// Forgets a frame still being read that began when one of `size` bytes, complete a moment ago, did.
    pub(crate) fn drop_twin(&mut self, size: usize) {
        if self.reading.as_ref().is_some_and(|r| r.bits.abs_diff(size * 8) <= 2 * TWIN_BITS) {
            self.reading = None;
        }
    }

    /// One sample. A frame's length and polarity when it is complete.
    pub(crate) fn sample(&mut self, x: i16) -> Option<(usize, bool)> {
        let now = self.sums[self.at].wrapping_add(x as i32);
        self.at = if self.at == (BITS + 1) * self.n { 0 } else { self.at + 1 };
        self.sums[self.at] = now;
        self.place = if self.place + 1 == self.n { 0 } else { self.place + 1 };

        let start = self.sum_at(1);
        let bit = now.wrapping_sub(self.sum_at(BITS));
        let before = start.wrapping_sub(self.sum_at(0));
        self.squares[self.place] += bit as i64 * bit as i64 - before as i64 * before as i64;

        let done = self.read(bit as f32);
        // (after reading: a header that ends inside a frame starts the next one)
        if self.skip {
            self.skip = false;
        } else {
            self.search(bit, now.wrapping_sub(start));
        }
        done
    }

    /// The running sum where a bit begins: 0 is the one before the last 64, 65 is now.
    #[inline(always)] // 16 times a sample in a loop: a call there costs more than the work
    fn sum_at(&self, bit: usize) -> i32 {
        let len = (BITS + 1) * self.n + 1;
        let i = self.at + 1 + bit * self.n;
        self.sums[if i >= len { i - len } else { i }]
    }

    /// Does the header end here? `bit` is the last bit's sum, `all` that of the last 64.
    fn search(&mut self, bit: i32, all: i32) {
        // The sum of the bits that are 1 in the header. Each edge's running sum less what the edges before it came to:
        // so they add and subtract in turn, and the last one, an end, adds.
        let mut ones = 0i32;
        for &e in &EDGES {
            ones = self.sum_at(e as usize + 1).wrapping_sub(ones);
        }

        // The correlation is `with` over the root of `most`. A match is one over 0.718: that squared is 33/64.
        let with = BITS as i64 * ones as i64 - ONES as i64 * all as i64;
        let most = (BITS as i64 * self.squares[self.place] - all as i64 * all as i64) * (ONES * ZEROS) as i64;
        let square = with * with;
        if square > (most >> 1) + (most >> 6) {
            let score = square as f32 / most as f32;
            if !self.header.is_some_and(|m| m.score >= score) {
                let (one, zero) = (ones as f32 / ONES as f32, (all - ones) as f32 / ZEROS as f32);
                self.header = Some(Match { score, age: 0, middle: (one + zero) * 0.5, swing: (one - zero) * 0.5 });
                return;
            }
        }
        // A sample on it is nearly the same: under 0.5 here it can't be a match there.
        self.skip = self.header.is_none() && square < most >> 2;
        let Some(m) = &mut self.header else { return };
        m.age += 1;
        // No better one came: this is the sample before the first bit's middle.
        if m.age == self.n - 1 {
            let (middle, swing) = (m.middle, m.swing);
            self.header = None;
            self.frame[..HEADER_AIR.len()].copy_from_slice(&HEADER_AIR);
            self.reading = Some(Reading {
                middle,
                swing: if swing < 0.0 { -swing } else { swing },
                inverted: swing < 0.0,
                left: 2,
                early: bit as f32,
                centre: 0.0,
                votes: 0,
                blur: 0.0,
                bits: BITS,
                size: EXTENDED,
            });
        }
    }

    /// The frame's next sample, if one is being read; its length and polarity when that ends it.
    fn read(&mut self, bit: f32) -> Option<(usize, bool)> {
        let r = self.reading.as_mut()?;
        r.left -= 1;
        match r.left {
            2 => r.early = bit,
            1 => r.centre = bit,
            _ => {}
        }
        if r.left > 0 {
            return None;
        }

        let off = r.centre - r.middle;
        let high = off > 0.0;
        let wrong = off - if high { r.swing } else { -r.swing };
        r.middle += wrong * FOLLOW;
        r.blur += wrong * wrong;
        let byte = &mut self.frame[r.bits / 8];
        *byte = *byte >> 1 | ((high != r.inverted) as u8) << 7;
        r.bits += 1;

        // further out a sample later than a sample earlier: the middle is later
        let later = if high { bit - r.early } else { r.early - bit };
        r.votes += (later > 0.0) as i32 - (later < 0.0) as i32;
        r.left = self.n;
        if r.votes > TIMING_VOTES {
            r.left += 1;
            r.votes = 0;
        } else if r.votes < -TIMING_VOTES {
            r.left -= 1;
            r.votes = 0;
        }

        if r.bits == 57 * 8 {
            match Kind::from_byte(self.frame[56] ^ MASK[56]) {
                Some(k) => r.size = k.size(),
                None => {
                    self.reading = None;
                    return None;
                }
            }
        }
        if r.bits < r.size * 8 {
            return None;
        }
        let end = (r.size, r.inverted);
        self.blur = r.blur / (r.swing * r.swing * (r.bits - BITS) as f32);
        self.reading = None;
        whiten(&mut self.frame[..end.0]);
        Some(end)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// The edges are the header's: its 1s between them, no more and no less.
    #[test]
    fn edges_are_the_header() {
        assert_eq!(EDGES.len() % 2, 0, "the last run has no end");
        let bits = EDGES.chunks(2).flat_map(|run| run[0]..run[1]).fold(0u64, |h, b| h | 1 << b);
        assert_eq!(bits.to_le_bytes(), HEADER_AIR);
    }

    /// The squares kept for each place in a bit are those of the audio in the window, after any amount of the loudest
    /// audio.
    #[test]
    fn running_sums_stay_exact() {
        let mut rx = Receiver::new(24_000);
        let mut r = ferrite_fuzzkit::Rng::new(1);
        let x: Vec<i16> = (0..200_000).map(|i| if i < 150_000 { i16::MIN } else { r.u16() as i16 }).collect();
        rx.feed(&x, |_| {});
        let last = &x[x.len() - BITS * 5..];
        let bit = |b: usize| last[b * 5..][..5].iter().map(|&v| v as i64).sum::<i64>();
        assert_eq!(rx.squares[rx.place], (0..BITS).map(|b| bit(b).pow(2)).sum::<i64>());
    }
}
