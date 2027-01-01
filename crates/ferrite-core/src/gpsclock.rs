//! The radio's 26 MHz crystal against GPS: what the crystal trim (MENU 0 9 9 4, [`crate::xtrim`]) should be where there is
//! no TETRA ([`crate::tetra`]), without a 1PPS or a computer.
//!
//! - **The sum:** three crystals compared two by two over the same minute ([`Minute`]). The chip's tone by the MCU's clock
//!   ([`chip`]: 26 MHz less 8 MHz), the GPS module's serial bits by the MCU's clock ([`bits`]: 8 MHz less the module's), and
//!   the module's own word on itself ([`module`]: the module's less GPS). Added up, the two in between are gone, however
//!   they drift.
//! - **The module's bits are short by design:** its clock doesn't divide to 9600 exactly. [`DESIGN`] is the only divider
//!   seen on a radio (16.369 MHz / 1705, Jan 1, 2027). The nearest other one is 30 ppm away, so with another module the
//!   crystal seems tens of ppm off: no number then, never a guess.
//! - **The trims aren't in it:** they are in the words the chips tune to, and the tone isn't one. So the crystal's error is
//!   always the bare one, and [`Answer::left`] adds the trims for what the radio is off now. It also means that this can't
//!   check a trim once it is set, as TETRA does.
//! - **Seconds the module isn't sure of don't count:** it reports its clock each second with a variance, and only those within
//!   0.01 ppm are in the minute's mean ([`module::Report::frame`]). A minute needs half of its seconds.
//! - **When it ends:** the last [`NEED`] good minutes agree, or none do in [`MOST`]; or there is no fix for a whole minute
//!   in [`WAIT_MS`]. The sum is the same whatever the crystals do, so a gap between two minutes doesn't matter.
//!
//! [`minutes`] puts the three side by side, and [`line`] is the straight line the first two are. [`bench`] is the test that
//! came first, `gps rate`.
//!
//! [`Run`] is the GPS task's; what it reports ([`Shown`]) goes to the screen by way of the Radio task, which keeps the tone
//! on meanwhile and knows the factory's trim.
//!
//! Pure logic: nothing of the radio. Ten thousandths of a ppm throughout, as in [`Entry`].

pub mod bench;
pub mod bits;
pub mod chip;
pub mod line;
pub mod minutes;
pub mod module;

use crate::xtrim::{corrected, units, MAX};
use minutes::{Entry, Over, SPAN_MS};

/// A ppm.
const PPM: i32 = 10_000;
/// How much longer than 1/9600 s the module's bits are by design: 1705 x 9600 / 16.369 MHz - 1.
pub const DESIGN: i32 = -610_911;
/// NAV-CLOCK's drift ([`Entry::drift`]) in a ten thousandth of a ppm: 300 a ppm, in thousandths.
const DRIFT: i32 = 30;
/// The minutes that have to agree, how closely, and how many are tried. (Of that day's 16, any three in a row were within
/// 0.015 ppm.)
pub const NEED: usize = 3;
pub const AGREE: i32 = PPM / 20;
pub const MOST: u8 = 10;
/// Without a whole minute with a fix for so long, it gives up.
pub const WAIT_MS: u32 = 20 * 60_000;
/// The largest error it gives a number for, as TETRA's ([`crate::tetra::LIMIT`]).
pub const LIMIT: i32 = 10 * PPM;
/// Past this the module's divider is another one: half way to the nearest.
const OTHER: i32 = 15 * PPM;
/// A minute's own standard error, past which it is no use.
const ROUGH: u32 = PPM as u32 / 20;
/// It claims no better than this: it was within 0.01 ppm of the SDRs, on one radio, once.
const FLOOR: i32 = PPM / 50;

/// One minute's three comparisons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Minute {
    /// The 26 MHz crystal less the MCU's 8 MHz one.
    pub chip: i32,
    /// The 8 MHz crystal less the GPS module's.
    pub module: i32,
    /// The GPS module's crystal less GPS.
    pub gps: i32,
}

impl Minute {
    /// None: of no use, the bits timed by the interrupts alone or a rough fit.
    pub fn of(e: &Entry) -> Option<Minute> {
        if !e.edges || e.tone_err > ROUGH || e.bits_err > ROUGH {
            return None;
        }
        // (the design's share of the rest: 6 in 100,000)
        let d = e.bits as i64 - DESIGN as i64;
        let module = d - d * DESIGN as i64 / (1_000_000 * PPM as i64);
        Some(Minute { chip: e.tone, module: module as i32, gps: near(e.drift as i64, DRIFT as i64) })
    }

    /// The 26 MHz crystal's own error, without the trims; above 0 is fast.
    pub fn error(&self) -> i32 {
        self.chip + self.module + self.gps
    }
}

/// `n / d` to the nearest (halves away from 0), `d` above 0.
fn near(n: i64, d: i64) -> i32 {
    ((n + if n < 0 { -d / 2 } else { d / 2 }) / d) as i32
}

/// Why there is no result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// No whole minute with a fix in [`WAIT_MS`].
    NoFix,
    /// [`MOST`] tried, and not [`NEED`] of them any good.
    Few,
    /// ... and no [`NEED`] good ones after another agreed.
    Disagree,
    /// More than [`LIMIT`] off.
    TooFar,
    /// The GPS module's serial clock isn't the one known, or it says nothing of its own clock.
    Module,
}

/// The 26 MHz crystal's own error and how sure it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub error: i32,
    pub sure: i32,
}

impl Answer {
    /// What the radio is off with its trims ([`moved`]), in hundredths of a ppm.
    pub fn left(&self, factory: i16, tenths: i16) -> i16 {
        hundredths(self.error + moved(factory, tenths))
    }

    /// The trim to ask for with `now` in use: only one that is better by more than this is sure of. (Half way between two
    /// steps they are as good as each other, and it would go back and forth.)
    pub fn trim(&self, factory: i16, now: i16) -> Option<i16> {
        let off = |t: i16| (self.error + moved(factory, t)).abs();
        // (the one beside it may be nearer: the words' units are coarse)
        let t = corrected(now, self.left(factory, now));
        let best = ((t - 1).max(-MAX)..=(t + 1).min(MAX)).min_by_key(|&t| off(t))?;
        (off(now) - off(best) > self.sure).then_some(best)
    }

    /// [`Answer::sure`] in hundredths of a ppm.
    pub fn sure(&self) -> i16 {
        hundredths(self.sure)
    }
}

/// How far the trims move the radio: `factory`'s in the tuning words' units (43.55 a ppm), the user's `tenths` as [`units`]
/// puts it in them.
pub fn moved(factory: i16, tenths: i16) -> i32 {
    near((factory as i64 + units(tenths) as i64) * 100 * PPM as i64, 4355)
}

/// To hundredths of a ppm, for the screen.
pub fn hundredths(e: i32) -> i16 {
    near(e as i64, PPM as i64 / 100) as i16
}

/// The minutes as they come, until the last three good ones agree.
#[derive(Clone, Copy, Debug, Default)]
pub struct Check {
    /// The last good ones, at the end; how many there are, at most [`NEED`].
    last: [i32; NEED],
    row: u8,
    /// Tried, whatever became of them.
    pub tried: u8,
}

impl Check {
    /// A minute over: None for one that couldn't be used ([`Minute::of`]). The end, if this was it.
    pub fn minute(&mut self, m: Option<Minute>) -> Option<Result<Answer, Stop>> {
        self.tried += 1;
        if let Some(m) = m {
            let e = m.error();
            if e.abs() > OTHER {
                return Some(Err(Stop::Module));
            }
            self.last.rotate_left(1);
            self.last[NEED - 1] = e;
            self.row = (self.row + 1).min(NEED as u8);
            if let Some(a) = self.agreed() {
                return Some(if a.error.abs() > LIMIT { Err(Stop::TooFar) } else { Ok(a) });
            }
        }
        (self.tried >= MOST).then_some(Err(if (self.row as usize) < NEED { Stop::Few } else { Stop::Disagree }))
    }

    /// The error so far, by the last good minutes: for the screen meanwhile.
    pub fn so_far(&self) -> Option<i32> {
        let l = self.row();
        (!l.is_empty()).then(|| near(l.iter().map(|&e| e as i64).sum(), l.len() as i64))
    }

    fn row(&self) -> &[i32] {
        &self.last[NEED - self.row as usize..]
    }

    fn agreed(&self) -> Option<Answer> {
        let l = self.row();
        let (lo, hi) = (*l.iter().min()?, *l.iter().max()?);
        if l.len() < NEED || hi - lo > AGREE {
            return None;
        }
        let error = self.so_far()?;
        Some(Answer { error, sure: FLOOR.max(hi - error).max(error - lo) })
    }
}

/// What a run is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No fix yet, or not now.
    Waiting,
    /// Timing this minute, of how many at most.
    Minute(u8, u8),
    End(Result<Answer, Stop>),
}

/// A run as the screen shows it.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// The minutes so far: the chip's part and GPS's ([`Minute`]: the other two); None for one that was no use.
    rows: [Option<(i32, i32)>; MOST as usize],
    n: u8,
    pub percent: u8,
    pub phase: Phase,
    /// The crystal's own error so far.
    pub so_far: Option<i32>,
    /// The satellites in use.
    pub used: u8,
    /// The factory's trim ([`moved`]), which the Radio task puts here.
    pub factory: i16,
}

impl PartialEq for Shown {
    /// (not derived: a function of its own stays out of the radio's fast flash, whose code compares the whole report)
    #[inline(never)]
    fn eq(&self, o: &Self) -> bool {
        let Shown { rows: _, n: _, percent, phase, so_far, used, factory } = *self;
        (percent, phase, so_far, used, factory) == (o.percent, o.phase, o.so_far, o.used, o.factory) && self.rows() == o.rows()
    }
}

impl Eq for Shown {}

impl Shown {
    /// Before the first look.
    pub const START: Shown = Shown { rows: [None; MOST as usize], n: 0, percent: 0, phase: Phase::Waiting, so_far: None, used: 0, factory: 0 };

    pub fn rows(&self) -> &[Option<(i32, i32)>] {
        &self.rows[..self.n as usize]
    }

    /// How it ended, once it has.
    pub fn end(&self) -> Option<Result<Answer, Stop>> {
        if let Phase::End(r) = self.phase { Some(r) } else { None }
    }
}

/// A run, from OK to its end: the GPS task tells it how each minute ended and how far the next one is.
#[derive(Clone, Copy, Debug)]
pub struct Run {
    check: Check,
    /// When it began, or the last whole minute ended.
    since: u32,
    pub shown: Shown,
}

impl Run {
    pub const fn new(now: u32) -> Self {
        Run { check: Check { last: [0; NEED], row: 0, tried: 0 }, since: now, shown: Shown::START }
    }

    /// One look at `now` (ms): a minute that ended just now, how far into one it is, and the satellites in use. True once
    /// it is over.
    pub fn look(&mut self, now: u32, over: Option<Over>, into: Option<u32>, used: u8) -> bool {
        if self.shown.end().is_some() {
            return true;
        }
        self.shown.used = used;
        let end = over.and_then(|o| self.over(now, o)).or((into.is_none() && now.wrapping_sub(self.since) >= WAIT_MS).then_some(Err(Stop::NoFix)));
        let (done, of) = (self.check.tried, if (self.check.tried as usize) < NEED { NEED as u8 } else { MOST });
        self.shown.percent = ((done as u32 * 100 + into.unwrap_or(0).min(SPAN_MS) / (SPAN_MS / 100)) / of as u32) as u8;
        self.shown.phase = match (end, into) {
            (Some(r), _) => Phase::End(r),
            (None, Some(_)) => Phase::Minute(done + 1, of),
            (None, None) => Phase::Waiting,
        };
        end.is_some()
    }

    /// A minute ended: into the list and the sum. The end, if this was it. (One whose fix was lost counts for nothing.)
    fn over(&mut self, now: u32, o: Over) -> Option<Result<Answer, Stop>> {
        let m = match o {
            Over::Lost => return None,
            Over::NoClock => return Some(Err(Stop::Module)),
            Over::Poor => None,
            Over::Good(e) => Minute::of(&e),
        };
        self.since = now;
        self.shown.rows[self.check.tried as usize % MOST as usize] = m.map(|m| (m.chip, m.module + m.gps));
        let end = self.check.minute(m);
        self.shown.n = self.check.tried;
        self.shown.so_far = self.check.so_far();
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    /// The run outside, as the radio printed it, and each minute's error by tools/gpsclock.py, ppm.
    fn outside() -> (Vec<Entry>, Vec<f64>) {
        let text = include_str!("../tests/gps/outside.txt");
        let (mut log, mut sums) = (vec![], vec![]);
        for l in text.lines() {
            if let Some(s) = l.strip_prefix("sums: ") {
                sums = s.split(' ').map(|n| n.parse().unwrap()).collect();
            } else if l.contains(" s: tone ") {
                // "863 s: tone 15351 +-40, bits -625008 +-1 edges, drift -12311 var 421 x60, 262 C/10"
                let n: Vec<i32> = l.split(|c: char| !c.is_ascii_digit() && c != '-').filter_map(|w| w.trim_start_matches("--").parse().ok()).collect();
                let [at, tone, tone_err, bits, bits_err, drift, var, navs, temp, _] = n[..] else { panic!("{l}: {n:?}") };
                log.push(Entry {
                    at_s: at as u16,
                    navs: navs as u16,
                    unsure: 0,
                    drift,
                    facc: var as u32,
                    tone,
                    tone_err: tone_err.unsigned_abs(),
                    bits,
                    bits_err: bits_err.unsigned_abs(),
                    edges: l.contains(" edges,"),
                    temp: temp as i16,
                });
            }
        }
        (log, sums)
    }

    /// The radio's own sum and the computer's are the same, minute by minute and on the whole.
    #[test]
    fn as_the_computer_finds_it() {
        let (log, sums) = outside();
        assert_eq!((log.len(), sums.len()), (16, 16));
        let mine: Vec<f64> = log.iter().map(|e| Minute::of(e).unwrap().error() as f64 / 1e4).collect();
        for (i, (m, s)) in mine.iter().zip(&sums).enumerate() {
            assert!((m - s).abs() < 0.000_25, "minute {i}: {m} and {s}");
        }
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        assert!((mean(&mine) - mean(&sums)).abs() < 0.000_1 && (mean(&mine) - 0.0895).abs() < 0.000_2, "{}", mean(&mine));
    }

    /// Three minutes end it, wherever in the run it begins; the trim it leads to is -0.1, and with that set it is right.
    #[test]
    fn three_minutes_outside() {
        let (log, _) = outside();
        for from in 0..=log.len() - NEED {
            let mut c = Check::default();
            let m = |i: usize| Minute::of(&log[from + i]);
            assert_eq!((c.minute(m(0)), c.minute(m(1))), (None, None));
            let a = c.minute(m(2)).unwrap().unwrap();
            assert!((800..=950).contains(&a.error) && a.sure() == 2, "{from}: {a:?}");
            assert!((8..=9).contains(&a.left(0, 0)) && a.left(0, -1).abs() <= 1, "{from}: {a:?}");
            assert_eq!((a.trim(0, 0), a.trim(0, 20), a.trim(0, -1)), (Some(-1), Some(-1), None), "{from}: {a:?}");
        }
    }

    /// A minute with the crystals `x` (26 MHz), `m` (8 MHz) and `g` (the module's) ppm fast, its bits `design` long.
    fn entry(x: f64, m: f64, g: f64, design: f64) -> Entry {
        let bits = ((1.0 + design * 1e-6) * (1.0 + m * 1e-6) / (1.0 + g * 1e-6) - 1.0) * 1e10;
        let tone = ((1.0 + x * 1e-6) / (1.0 + m * 1e-6) - 1.0) * 1e10;
        Entry { navs: 60, drift: (g * 300_000.0).round() as i32, facc: 200, tone: tone.round() as i32, tone_err: 35, bits: bits.round() as i32, bits_err: 1, edges: true, ..Entry::default() }
    }

    const KNOWN: f64 = (1705.0 * 9600.0 / 16.369e6 - 1.0) * 1e6;

    /// Whatever the two crystals in between do, for the signs of all three.
    #[test]
    fn the_crystals_between_cancel() {
        for x in [-9.9, -1.8, 0.0, 0.09, 5.0, 9.9] {
            for (m, g) in [(0.0, 0.0), (25.0, 0.0), (-25.0, 2.5), (3.3, -2.5), (-1.9, 0.5)] {
                // (two differences of 25 ppm multiplied are 0.001: left out, as by the script)
                let e = Minute::of(&entry(x, m, g, KNOWN)).unwrap().error();
                assert!((e as f64 / 1e4 - x).abs() < 0.002, "{x} {m} {g}: {e}");
            }
            // the 8 MHz one moving by 5 ppm from minute to minute
            let mut c = Check::default();
            let ends: Vec<_> = [-5.0, 0.0, 5.0].iter().map(|&m| c.minute(Minute::of(&entry(x, m, 0.1, KNOWN)))).collect();
            let a = ends[2].unwrap().unwrap();
            assert!((a.error as f64 / 1e4 - x).abs() < 0.001 && a.sure == FLOOR, "{x}: {a:?}");
        }
    }

    /// The factory's trim and the user's both count, as the tuning words have them: the trim it asks for puts the radio
    /// within a step's half (and the words' rounding), and with that in use it asks for no other.
    #[test]
    fn the_trims_count() {
        for factory in [0i16, 212, -212] {
            for error in (-80_000..=80_000).step_by(137) {
                let a = Answer { error, sure: FLOOR };
                for now in [0i16, 20, -35] {
                    let t = a.trim(factory, now).unwrap_or(now);
                    assert!(a.left(factory, t).abs() <= 7, "{factory} {error} {now}: {t} leaves {}", a.left(factory, t));
                    assert_eq!(a.trim(factory, t), None, "{factory} {error} {now}");
                }
            }
        }
        let a = Answer { error: 0, sure: FLOOR };
        assert_eq!((a.left(0, 0), a.left(0, -18), a.left(0, 200), a.left(-212, 0)), (0, -179, 2000, -487));
        assert_eq!((a.trim(0, 0), a.trim(0, 18), a.trim(-212, 0)), (None, Some(0), Some(49)));
    }

    /// Another module: its bits are made from another clock. The ones the script knows besides.
    #[test]
    fn another_module_gets_no_number() {
        for (mhz, n) in [(104e6, 10_833.0), (16.368e6, 1705.0), (26e6, 2708.0), (48e6, 5000.0), (38.4e6, 4000.0)] {
            let design = (n * 9600.0 / mhz - 1.0) * 1e6;
            for x in [-5.0, 0.09, 5.0] {
                assert_eq!(Check::default().minute(Minute::of(&entry(x, -2.0, 0.0, design))), Some(Err(Stop::Module)), "{mhz} {x}");
            }
        }
    }

    #[test]
    fn when_it_ends() {
        let good = Minute::of(&entry(0.09, -2.0, 0.0, KNOWN));
        // one of no use in between: the three good ones all the same
        let mut c = Check::default();
        assert_eq!((c.minute(good), c.minute(good), c.minute(None), c.so_far()), (None, None, None, Some(good.unwrap().error())));
        assert!(matches!(c.minute(good), Some(Ok(_))) && c.tried == 4);
        // one that is off, then three that agree
        let mut c = Check::default();
        assert_eq!(c.minute(Minute::of(&entry(0.5, -2.0, 0.0, KNOWN))), None);
        assert_eq!((c.minute(good), c.minute(good)), (None, None));
        assert!(matches!(c.minute(good), Some(Ok(a)) if (a.error - 900).abs() < 10));
        // never three
        let mut c = Check::default();
        let ends: Vec<_> = (0..MOST).map(|i| c.minute(Minute::of(&entry(i as f64 * 0.04, -2.0, 0.0, KNOWN)))).collect();
        assert!(ends[..9].iter().all(|e| e.is_none()) && ends[9] == Some(Err(Stop::Disagree)), "{ends:?}");
        // hardly any of use
        let mut c = Check::default();
        let ends: Vec<_> = (0..MOST).map(|i| c.minute(good.filter(|_| i % 8 == 0))).collect();
        assert!(ends[..9].iter().all(|e| e.is_none()) && ends[9] == Some(Err(Stop::Few)), "{ends:?}");
        // too far, either way
        for x in [-12.0, 12.0] {
            let mut c = Check::default();
            let m = Minute::of(&entry(x, -2.0, 0.0, KNOWN));
            assert_eq!((c.minute(m), c.minute(m), c.minute(m)), (None, None, Some(Err(Stop::TooFar))));
        }
        assert_eq!(LIMIT, crate::tetra::LIMIT as i32 * PPM);
    }

    /// A run with the log of that day: waiting for the fix, the minutes as they come, a fix lost, and the answer.
    #[test]
    fn a_run() {
        let (log, _) = outside();
        let t0 = u32::MAX - 100_000; // across the clock's wrap
        let at = |ms: u32| t0.wrapping_add(ms);
        let mut r = Run::new(t0);
        assert!(!r.look(at(50), None, None, 3));
        assert_eq!((r.shown.phase, r.shown.percent, r.shown.used, r.shown.rows().len()), (Phase::Waiting, 0, 3, 0));
        assert!(!r.look(at(300_000), None, Some(30_000), 9));
        assert_eq!((r.shown.phase, r.shown.percent, r.shown.so_far), (Phase::Minute(1, 3), 16, None));
        // the fix gone half way: no minute tried, and waiting again
        assert!(!r.look(at(310_000), Some(Over::Lost), None, 0));
        assert_eq!((r.shown.phase, r.shown.percent, r.shown.rows().len()), (Phase::Waiting, 0, 0));
        assert!(!r.look(at(400_000), Some(Over::Good(log[0])), Some(0), 9));
        assert_eq!((r.shown.phase, r.shown.percent, r.shown.so_far), (Phase::Minute(2, 3), 33, Some(Minute::of(&log[0]).unwrap().error())));
        assert!(!r.look(at(460_000), Some(Over::Poor), Some(0), 9));
        assert_eq!((r.shown.rows()[1], r.shown.phase), (None, Phase::Minute(3, 3)));
        assert!(!r.look(at(520_000), Some(Over::Good(log[1])), Some(0), 9));
        assert_eq!((r.shown.phase, r.shown.percent), (Phase::Minute(4, 10), 30), "more than three needed: ten at most");
        assert!(r.look(at(580_000), Some(Over::Good(log[2])), Some(0), 9));
        let a = r.shown.end().unwrap().unwrap();
        assert!((800..=950).contains(&a.error) && r.shown.rows().len() == 4, "{a:?}");
        let (chip, gps) = r.shown.rows()[0].unwrap();
        assert_eq!((hundredths(chip), hundredths(gps), hundredths(chip + gps)), (154, -145, 8), "as outside");
        // over is over
        let was = r.shown;
        assert!(r.look(at(640_000), Some(Over::NoClock), None, 0) && r.shown == was);
    }

    /// Without a fix, or with one that never lasts a minute, 20 minutes; a minute under way is waited for. A module that
    /// says nothing of its clock ends it at once.
    #[test]
    fn a_run_without_one() {
        let (log, _) = outside();
        let mut r = Run::new(0);
        assert!(!r.look(WAIT_MS - 1, None, None, 0));
        assert!(r.look(WAIT_MS, None, None, 0) && r.shown.end() == Some(Err(Stop::NoFix)));
        let mut r = Run::new(0);
        for s in (0..1_200).step_by(40) {
            assert!(!r.look(s * 1000, None, Some(0), 4) && !r.look(s * 1000 + 20_000, Some(Over::Lost), None, 2), "{s}");
        }
        assert!(!r.look(WAIT_MS, None, Some(10_000), 4));
        assert!(r.look(WAIT_MS + 1000, Some(Over::Lost), None, 0) && r.shown.end() == Some(Err(Stop::NoFix)));
        // from the last whole minute
        let mut r = Run::new(0);
        assert!(!r.look(WAIT_MS, Some(Over::Good(log[0])), None, 4) && !r.look(2 * WAIT_MS - 1, None, None, 4));
        assert!(r.look(2 * WAIT_MS, None, None, 4));
        let mut r = Run::new(0);
        assert!(r.look(60_000, Some(Over::NoClock), Some(0), 9) && r.shown.end() == Some(Err(Stop::Module)));
    }

    /// What is no measurement is no minute.
    #[test]
    fn minutes_of_no_use() {
        let e = entry(0.09, -2.0, 0.0, KNOWN);
        assert!(Minute::of(&e).is_some());
        for bad in [Entry { edges: false, ..e }, Entry { tone_err: ROUGH + 1, ..e }, Entry { bits_err: ROUGH + 1, ..e }] {
            assert_eq!(Minute::of(&bad), None, "{bad:?}");
        }
    }
}
