//! Where sondes may be sending: the UHF chip swept over 400 to 406 MHz, and the points that stand out ([`Sweep`]). The
//! Radio task tunes and reads; whether a peak is a sonde the decoder says, on its frequency (the App's scan).
//!
//! Measured on an RT-950 Pro (Dec 30, 2026): after a move the level is right from 2.0 ms on; a sonde stands out up to
//! 5 kHz from its centre, and 10 kHz from it no more. So the points are 10 kHz apart, and one halfway between two of
//! them shows on both. A sonde sends 0.6 s of every second: each point is read twice, half a second apart, so that one
//! of the two finds it sending. That is what the four parts are for.

use crate::freq::Freq10;
use crate::sonde::BAND;

/// Between two points, 10 kHz.
const STEP: Freq10 = 1_000;
/// The wait at a point, from the move to the reading.
pub const WAIT_US: u32 = 3_000;
const PARTS: u8 = 4;
/// Points of a part, and the ones past each of its ends: a peak is judged with the points beside it.
const PART: usize = 150;
const PAST: usize = 2;
const POINTS: usize = PART + 2 * PAST;
/// The band's last point.
const LAST: usize = PARTS as usize * PART;
/// Times each point is read.
const PASSES: u8 = 2;
/// The peaks kept, the highest.
pub const PEAKS: usize = 8;
/// A peak is this far over the middle of its part, half dB. With nothing sending the noise reaches it at a point or two
/// of the 601.
const OVER: u8 = 13;

const _: () = assert!(*BAND.start() + LAST as Freq10 * STEP == *BAND.end());

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Peak {
    pub freq: Freq10,
    /// Over the noise, half dB.
    pub over: u8,
}

/// One time over the band. [`Sweep::point`] says where to tune, [`Sweep::read`] takes the level there.
#[derive(Clone, Debug)]
pub struct Sweep {
    /// The part's highest levels, half dB above -160 dBm.
    levels: [u8; POINTS],
    part: u8,
    pass: u8,
    i: u8,
    peaks: [Peak; PEAKS],
}

impl Default for Sweep {
    fn default() -> Self {
        Self::new()
    }
}

impl Sweep {
    pub const fn new() -> Self {
        Sweep { levels: [0; POINTS], part: 0, pass: 0, i: 0, peaks: [Peak { freq: 0, over: 0 }; PEAKS] }
    }

    /// The frequency of point `i` of part `part`.
    fn freq(part: u8, i: usize) -> Freq10 {
        *BAND.start() + (part as usize * PART + i) as Freq10 * STEP - PAST as Freq10 * STEP
    }

    /// Where to tune next; None once the band is done.
    pub fn point(&self) -> Option<Freq10> {
        (self.part < PARTS).then(|| Self::freq(self.part, self.i as usize))
    }

    /// The level at [`Sweep::point`], half dB above -160 dBm; on to the next point.
    pub fn read(&mut self, level: u16) {
        if self.part >= PARTS {
            return;
        }
        let l = &mut self.levels[self.i as usize];
        *l = (*l).max(level.min(255) as u8);
        self.i += 1;
        if (self.i as usize) < POINTS {
            return;
        }
        (self.i, self.pass) = (0, self.pass + 1);
        if self.pass == PASSES {
            self.pick();
            (self.pass, self.part, self.levels) = (0, self.part + 1, [0; POINTS]);
        }
    }

    /// The peaks so far, the highest first.
    pub fn peaks(&self) -> &[Peak] {
        let n = self.peaks.iter().position(|p| p.over == 0).unwrap_or(PEAKS);
        &self.peaks[..n]
    }

    /// The part's middle level: half of its points are at or below it.
    fn middle(&self) -> u8 {
        let below = |v: u8| self.levels.iter().filter(|&&l| l <= v).count();
        let (mut lo, mut hi) = (0u8, 255u8);
        while lo < hi {
            let v = lo + (hi - lo) / 2;
            if below(v) * 2 >= POINTS {
                hi = v;
            } else {
                lo = v + 1;
            }
        }
        lo
    }

    fn pick(&mut self) {
        let mid = self.middle();
        for i in 1..POINTS - 1 {
            let [a, l, b] = [self.levels[i - 1], self.levels[i], self.levels[i + 1]];
            let over = l.saturating_sub(mid);
            if over < OVER || l < a || l < b {
                continue;
            }
            let mut freq = Self::freq(self.part, i);
            // about as much at the point beside it: it is halfway between the two
            let (side, up) = if b >= a { (b, true) } else { (a, false) };
            if side.saturating_sub(mid) >= over.div_ceil(2) {
                freq = if up { freq + STEP / 2 } else { freq - STEP / 2 };
            }
            if BAND.contains(&freq) {
                self.keep(Peak { freq, over });
            }
        }
    }

    /// One more, unless a higher one is as near as the next point (a peak on a seam is in both parts).
    fn keep(&mut self, p: Peak) {
        let near = |q: &Peak| q.over != 0 && q.freq.abs_diff(p.freq) <= STEP;
        if self.peaks.iter().any(|q| near(q) && q.over >= p.over) {
            return;
        }
        let mut n = 0;
        for k in 0..PEAKS {
            let q = self.peaks[k];
            if !near(&q) {
                self.peaks[n] = q;
                n += 1;
            }
        }
        self.peaks[n..].fill(Peak::default());
        let at = self.peaks.iter().position(|q| q.over < p.over).unwrap_or(PEAKS);
        if at < PEAKS {
            self.peaks.copy_within(at..PEAKS - 1, at + 1);
            self.peaks[at] = p;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freq::mhz;
    use std::vec::Vec;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn unit(&mut self) -> f32 {
            (self.next() >> 40) as f32 / (1u64 << 24) as f32
        }
        /// About normal, spread 1.
        fn noise(&mut self) -> f32 {
            (0..12).map(|_| self.unit()).sum::<f32>() - 6.0
        }
    }

    /// Something sending: its frequency, how far over the noise it is on its centre (dB), and when it is silent.
    #[derive(Clone, Copy)]
    struct Tx {
        freq: Freq10,
        over: f32,
        /// Its second's start, s; None: a steady carrier.
        phase: Option<f32>,
    }

    /// As measured: what is lost by the distance from the centre, kHz.
    fn lost(khz: f32) -> f32 {
        const AT: [(f32, f32); 6] = [(0.0, 0.0), (2.5, 0.5), (5.0, 3.0), (7.5, 12.0), (10.0, 20.0), (12.5, 60.0)];
        let i = AT.iter().position(|a| khz < a.0).unwrap_or(AT.len() - 1).max(1);
        let ((x0, y0), (x1, y1)) = (AT[i - 1], AT[i]);
        y0 + (khz.min(x1) - x0) / (x1 - x0) * (y1 - y0)
    }

    /// A whole sweep: noise at -95 dBm with a spread of 1.3 dB, 3.6 ms a point.
    fn sweep(r: &mut Rng, all: &[Tx]) -> (Sweep, f32) {
        let (mut s, mut t) = (Sweep::new(), 0.0f32);
        while let Some(f) = s.point() {
            t += 0.0036;
            let mut db = -95.0 + 1.3 * r.noise();
            for x in all {
                if x.phase.is_none_or(|p| (t + p) % 1.0 < 0.6) {
                    db = db.max(-95.0 + x.over - lost(f.abs_diff(x.freq) as f32 / 100.0) + 0.5 * r.noise());
                }
            }
            s.read(((db + 160.0) * 2.0) as u16);
        }
        (s, t)
    }

    #[test]
    fn covers_the_band_twice() {
        let (mut s, mut seen) = (Sweep::new(), Vec::new());
        while let Some(f) = s.point() {
            seen.push(f);
            s.read(130);
        }
        assert_eq!(seen.len(), 4 * 2 * POINTS);
        for i in 0..=600 {
            assert!(seen.iter().filter(|&&f| f == mhz(400) + i * STEP).count() >= 2, "{i}");
        }
        assert_eq!(s.peaks(), []); // the same everywhere: nothing stands out
        s.read(255); // done: nothing more
        assert_eq!((s.point(), s.peaks().len()), (None, 0));
        // twice at each point, half a second apart: less than a sonde's 0.6 s of sending, more than its silence
        let apart = POINTS as f32 * 0.0036;
        assert!((0.4..0.6).contains(&apart), "{apart}");
    }

    /// Any frequency in 5 kHz steps, any moment of its second, 11 dB over the noise as the test sender's lowest power
    /// was: the highest peak, on its frequency. A sweep in a few hundred misses one halfway between two points, where it
    /// is 3 dB less; the next sweep comes 4 s later.
    #[test]
    fn finds_a_sonde_wherever_it_is() {
        let mut r = Rng(0x5EED);
        let (mut missed, mut off, mut others, mut time) = (0, 0, 0, 0.0f32);
        const N: usize = 6_000;
        for _ in 0..N {
            let freq = mhz(400) + (r.next() % 1_201) as Freq10 * 500;
            let phase = Some(r.unit());
            let (s, t) = sweep(&mut r, &[Tx { freq, over: 11.0, phase }]);
            time = time.max(t);
            match s.peaks().iter().find(|p| p.freq.abs_diff(freq) <= STEP / 2) {
                Some(p) => off += (p.freq != freq) as usize,
                None => missed += 1,
            }
            others += s.peaks().iter().filter(|p| p.freq.abs_diff(freq) > STEP / 2).count();
        }
        assert!(missed * 300 < N, "{missed} of {N} missed");
        assert!(off * 100 < N * 3, "{off} of {N} half a step off");
        assert!(others < N * 3, "{others} peaks of noise in {N} sweeps");
        assert!(time < 4.6, "{time}");
    }

    /// Off the 5 kHz steps, as a sonde drifts: never tuned further from it than half of one and a bit.
    #[test]
    fn a_frequency_between_the_steps() {
        let mut r = Rng(77);
        for _ in 0..3_000 {
            let freq = mhz(400) + 1_000 + (r.next() % 598_000) as Freq10;
            let phase = Some(r.unit());
            let (s, _) = sweep(&mut r, &[Tx { freq, over: 15.0, phase }]);
            let d = s.peaks()[0].freq.abs_diff(freq);
            assert!(d <= 400, "{freq}: {d}0 Hz off");
        }
    }

    #[test]
    fn several_and_a_carrier() {
        let mut r = Rng(9);
        for _ in 0..500 {
            let p = [r.unit(), r.unit(), r.unit()].map(Some);
            let all = [
                Tx { freq: mhz(400), over: 10.0, phase: None },
                Tx { freq: mhz(401) + 50_000, over: 30.0, phase: p[0] }, // on a seam between two parts
                Tx { freq: mhz(402) + 70_500, over: 20.0, phase: p[1] },
                Tx { freq: mhz(406), over: 14.5, phase: p[2] },
            ];
            let (s, _) = sweep(&mut r, &all);
            let got: Vec<Freq10> = s.peaks().iter().take(4).map(|p| p.freq).collect();
            assert_eq!(got, [mhz(401) + 50_000, mhz(402) + 70_500, mhz(406), mhz(400)]);
            assert!(s.peaks().windows(2).all(|w| w[0].over >= w[1].over));
        }
    }

    /// The noise alone, over the threshold a few times at most.
    #[test]
    fn nothing_there() {
        let mut r = Rng(4);
        let n: usize = (0..2_000).map(|_| sweep(&mut r, &[]).0.peaks().len()).sum();
        assert!(n < 2_000 * 3, "{n} peaks in 2,000 sweeps");
    }

    /// Any levels at all: nothing panics, the peaks in order, apart and in the band.
    #[test]
    fn any_levels() {
        let mut r = Rng(31);
        for _ in 0..3_000 {
            let (mut s, wild) = (Sweep::new(), r.next() % 3);
            while s.point().is_some() {
                let v = r.next();
                s.read(match wild {
                    0 => v as u16,
                    1 => 100 + (v % 120) as u16,
                    _ => if v % 9 == 0 { 220 } else { 60 },
                });
            }
            let p = s.peaks();
            assert!(p.iter().all(|q| BAND.contains(&q.freq) && q.over >= OVER));
            assert!(p.windows(2).all(|w| w[0].over >= w[1].over));
            for (i, a) in p.iter().enumerate() {
                assert!(p[..i].iter().all(|b| a.freq.abs_diff(b.freq) > STEP), "{p:?}");
            }
        }
    }
}
