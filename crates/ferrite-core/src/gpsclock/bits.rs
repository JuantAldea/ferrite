//! The GPS module's serial bits timed with the radio's own clock: the 8 MHz crystal less the module's.
//!
//! - **Times:** the UART's receive interrupt gives each byte with the microsecond counter and TMR2's capture of the
//!   RX pin's falling edge (`hal::gpsstamp`), both from the radio's 8 MHz crystal. The edge is the byte's start: the
//!   capture keeps the first edge after its last reading (on the radio, Jan 1, 2027: the same place in every byte). So
//!   a run of bytes sent back to back gives a straight line: bits sent against time. When the burst began doesn't
//!   matter, only how steep the line is.
//! - **What is kept:** each run's least squares sums, added up over all runs ([`Line`]): how far the bit time is from
//!   [`BIT`]. Who reads it takes the difference of two reports, so it gets the rate over any stretch it likes. The same
//!   from the microsecond counter alone (`coarse`), for a radio where the capture shows nothing.
//! - **Gaps** within a burst, by the part of a bit left over: all in the first or last eighth, the module starts
//!   every byte on its own bit clock.
//!
//! Pure logic: the GPS task hands it the bytes' times (`hal::gpsstamp`).
use super::line::{Fit, Line};

/// The timers' clock at the radio's normal speed, in counts a microsecond.
pub const PER_US: i32 = 120;
/// Counts a bit at 9600 baud.
pub const BIT: i32 = PER_US * 1_000_000 / 9600;
/// A line's slope (counts a bit) for one ten thousandth of a ppm.
pub(super) const PER_E4: f64 = BIT as f64 / 1e10;
/// TMR2's counts a turn (the keypad light's 2 kHz), which the capture counts in.
pub const TURN: i32 = 60_000;
/// A byte starts where the one before ends: to a quarter of a bit by the interrupt's microseconds, an eighth by the
/// captured edge.
const NEAR: i32 = BIT / 4;
const NEAR_FINE: i32 = BIT / 8;
/// The most bytes in a run (then the next begins: the sums stay within 64 bits).
const MOST: i64 = 1000;
/// Time driver ticks (0.5 ms) a byte after another can take, and past which a pause is one between bursts.
const JOINED_TICKS: u16 = 5;
const PAUSE_TICKS: u16 = 100;

/// When a byte came, as its interrupt saw it: the microsecond counter, the time driver's count (0.5 ms), and TMR2's count at
/// the RX pin's falling edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub us: u16,
    pub tick: u16,
    pub cap: u16,
}

/// What `gps rate` answers: everything since `gps rate on`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub on: bool,
    pub secs: u32,
    pub bytes: u32,
    /// Runs long enough to count, and the longest.
    pub runs: u32,
    pub longest: u16,
    /// Captured edges that were no byte's start (the interrupt before came after it): the fine run begins again.
    pub odd: u32,
    /// Bytes the interrupt had no room for, and looks at which the clock wasn't at its normal speed.
    pub lost: u16,
    pub slow: u16,
    /// Gaps within a burst by the eighth of a bit left over.
    pub gaps: [u16; 8],
    pub fine: Line,
    pub coarse: Line,
}

/// The bytes' times into a [`Report`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Rate {
    /// The last byte, and whether its captured edge was its start.
    last: Option<(Stamp, bool)>,
    fine: Fit,
    coarse: Fit,
    pub report: Report,
}

impl Rate {
    /// Starts afresh.
    pub fn start(&mut self) {
        *self = Rate { report: Report { on: true, ..Report::default() }, ..Rate::default() };
    }

    /// The run ends here (the clock changed, bytes were lost).
    pub fn cut(&mut self) {
        self.close();
        self.last = None;
    }

    fn close(&mut self) {
        let r = &mut self.report;
        self.fine.close(&mut r.fine);
        let n = self.coarse.close(&mut r.coarse);
        if n != 0 {
            r.runs += 1;
            r.longest = r.longest.max(n as u16);
        }
    }

    pub fn push(&mut self, s: Stamp) {
        self.report.bytes += 1;
        let Some((l, known)) = self.last else {
            return self.first(s, true);
        };
        let us = s.us.wrapping_sub(l.us) as i32;
        // The interrupts of two bytes are as far apart as the bytes: this much later than back to back.
        let late = us * PER_US - 10 * BIT;
        // The same by the captured edges: they are a whole number of TMR2's turns further apart than its counts say,
        // the number that puts them nearest to where the microseconds do.
        let off = (s.cap as i32 - l.cap as i32 - us * PER_US).rem_euclid(TURN);
        let fine = late + if off > TURN / 2 { off - TURN } else { off };
        let fits = known && fine.abs() < NEAR_FINE;
        let ticks = s.tick.wrapping_sub(l.tick);
        if ticks > JOINED_TICKS || !fits && late.abs() >= NEAR {
            if ticks < PAUSE_TICKS && late > 0 {
                let gap = if known && (fine - late).abs() < NEAR { fine } else { late };
                let g = &mut self.report.gaps[(gap.rem_euclid(BIT) * 8 / BIT) as usize];
                *g = g.saturating_add(1);
            }
            // sooner than back to back: the interrupt before was late, and may have read after this byte's start
            return self.first(s, late > 0);
        }
        if self.coarse.len() >= MOST {
            return self.first(s, fits);
        }
        self.coarse.push(10, late);
        if fits {
            self.fine.push(10, fine);
        } else if known {
            self.report.odd += 1;
            self.fine.close(&mut self.report.fine);
        } else {
            self.fine.push(0, 0); // the byte before's edge was no start: the line goes on from this one
        }
        self.last = Some((s, fits || !known));
    }

    /// A run's first byte; `known`: its captured edge is its start.
    fn first(&mut self, s: Stamp, known: bool) {
        self.close();
        self.coarse.push(0, 0);
        if known {
            self.fine.push(0, 0);
        }
        self.last = Some((s, known));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// The module's output as the interrupt would stamp it: `bursts` of text a second apart, a bit `ppm` longer than the
    /// radio's, each byte `idle` bits after the last, the interrupt up to `jitter_us` late (over 50, a byte's half, only
    /// one in forty). The capture holds the first falling edge after the interrupt before read it.
    fn feed(r: &mut Rate, bursts: usize, len: usize, ppm: f64, idle: f64, jitter_us: f64, capture: bool) {
        let bit = BIT as f64 * (1.0 + ppm * 1e-6);
        let mut seed = 12345u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f64 / (1u32 << 24) as f64
        };
        let (mut read, mut cap) = (0.0, 0.0);
        for b in 0..bursts {
            let byte = |i: usize| b"$GNGGA,143210.000,4525.2950,N\r\n\x00\xff\x55\xba"[(i * 11 + b) % 35];
            let start = |i: usize| b as f64 * 120e6 * 1.000_013 + 777.0 + i as f64 * (10.0 + idle) * bit;
            let edges: Vec<f64> = (0..len)
                .flat_map(|i| {
                    let (v, t) = (byte(i), start(i));
                    let falls = (1..8).filter(move |&k| v >> (k - 1) & 1 != 0 && v >> k & 1 == 0);
                    core::iter::once(t).chain(falls.map(move |k| t + (k + 1) as f64 * bit)).collect::<Vec<_>>()
                })
                .collect();
            let mut next = 0;
            for i in 0..len {
                let late = if jitter_us <= 50.0 || i % 40 == 39 { rnd() * jitter_us } else { 0.0 };
                let isr = start(i) + 9.5 * bit + late * PER_US as f64;
                while next < edges.len() && edges[next] <= read {
                    next += 1;
                }
                if next < edges.len() && edges[next] <= isr {
                    cap = edges[next];
                }
                read = isr;
                let cap = if capture { (cap as u64 % TURN as u64) as u16 } else { 0 };
                r.push(Stamp { us: (isr as u64 / PER_US as u64) as u16, tick: (isr as u64 / 60_000) as u16, cap });
            }
        }
        r.cut();
    }

    fn ppm(l: Line) -> f64 {
        l.sxy as f64 / l.sxx as f64 / BIT as f64 * 1e6
    }

    #[test]
    fn a_steady_rate_is_found() {
        for want in [-1500.0, -12.34, 0.0, 0.5, 47.0, 1600.0] {
            let mut r = Rate::default();
            r.start();
            feed(&mut r, 20, 500, want, 0.0, 20.0, true);
            let rep = r.report;
            assert_eq!((rep.bytes, rep.runs, rep.longest, rep.odd, rep.gaps), (10_000, 20, 500, 0, [0; 8]), "{want}");
            assert!((ppm(rep.fine) - want).abs() < 0.01, "{want}: {}", ppm(rep.fine));
            assert!((ppm(rep.coarse) - want).abs() < 3.0, "{want}: coarse {}", ppm(rep.coarse));
            // what is left is the timer's own step
            assert!((rep.fine.sse as f64 / 10_000.0) < 2.0, "{}", rep.fine.sse);
        }
    }

    /// Two reports' difference is the stretch between them, whatever came before.
    #[test]
    fn stretches_by_difference() {
        let mut r = Rate::default();
        r.start();
        feed(&mut r, 10, 400, 5.0, 0.0, 5.0, true);
        let a = r.report.fine;
        feed(&mut r, 10, 400, -3.0, 0.0, 5.0, true);
        let b = r.report.fine;
        assert!((ppm(Line { sxx: b.sxx - a.sxx, sxy: b.sxy - a.sxy, sse: 0 }) + 3.0).abs() < 0.01);
    }

    /// Without the capture the microseconds still answer, and the report says which.
    #[test]
    fn no_capture() {
        let mut r = Rate::default();
        r.start();
        feed(&mut r, 20, 500, 30.0, 0.0, 5.0, false);
        assert!(r.report.odd > 1000 && r.report.fine.sxx < r.report.coarse.sxx / 100, "{:?}", r.report);
        assert!((ppm(r.report.coarse) - 30.0).abs() < 2.0);
    }

    /// An interrupt now and then up to 200 us late (two bits) reads after the next byte's start, and that byte's edge is
    /// lost: the line begins again there and stays as good.
    #[test]
    fn a_late_interrupt() {
        let mut r = Rate::default();
        r.start();
        feed(&mut r, 20, 500, 12.0, 0.0, 200.0, true);
        let rep = r.report;
        assert!(rep.odd <= 250 && rep.runs > 100 && rep.fine.sxx > 100_000_000, "{rep:?}");
        assert!((ppm(rep.fine) - 12.0).abs() < 0.05, "{}", ppm(rep.fine));
    }

    /// Gaps end a run, and the part of a bit left over shows whether the module keeps to its bit clock.
    #[test]
    fn gaps_by_the_part_of_a_bit() {
        for (idle, at) in [(1.06, 0), (3.56, 4), (2.9, 7)] {
            let mut r = Rate::default();
            r.start();
            feed(&mut r, 2, 50, 0.0, idle, 0.0, true);
            assert_eq!(r.report.runs, 0);
            assert!(r.report.gaps[at] == 98, "{idle}: {:?}", r.report.gaps);
        }
    }

    /// A run never outgrows its sums: a module that never stops sending.
    #[test]
    fn an_endless_burst() {
        let mut r = Rate::default();
        r.start();
        feed(&mut r, 1, 5000, 1600.0, 0.0, 10.0, true);
        assert_eq!((r.report.runs, r.report.longest), (5, 1000));
        assert!((ppm(r.report.fine) - 1600.0).abs() < 0.01);
    }
}
