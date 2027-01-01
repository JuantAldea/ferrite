//! The check's minutes: with the chip's tone ([`super::chip`]), the GPS module's bits ([`super::bits`]) and what it says of its
//! clock ([`super::module`]) taken side by side, each whole minute with a GPS fix throughout is one [`Entry`]: the three over
//! the same minute, since the radio's crystal drifts by more than is looked for within a few.
use super::{bits, chip, module};

/// The three as they stand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reports {
    pub chip: chip::Report,
    pub bits: bits::Report,
    pub module: module::Report,
}

/// One minute with a fix throughout. Rates in ten thousandths of a ppm, each with its standard error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Its end, seconds since the start.
    pub at_s: u16,
    /// NAV-CLOCK: how many, and how many of them were left out, the module not sure of them; the others' mean clock drift, and
    /// the last variance ([`module::Report::bias`], [`module::Report::facc`]).
    pub navs: u16,
    pub unsure: u16,
    pub drift: i32,
    pub facc: u32,
    /// The 26 MHz crystal less the 8 MHz one.
    pub tone: i32,
    pub tone_err: u32,
    /// How much longer than 1/9600 s the module's bits are by the 8 MHz crystal, by the captured edges or, where
    /// those don't fit, the interrupts alone.
    pub bits: i32,
    pub bits_err: u32,
    pub edges: bool,
    /// The MCU's temperature, tenths of a degree.
    pub temp: i16,
}

impl Entry {
    /// The minute from `a` to `b`, or None: too few reports of the module's clock that it is sure of (half the seconds: the
    /// drift moves by less than 0.01 ppm a minute, so it doesn't matter which), or too little tone or bytes timed.
    pub fn of(a: &Reports, b: &Reports, temp: i16) -> Option<Entry> {
        let (navs, unsure) = (b.module.navs - a.module.navs, b.module.unsure - a.module.unsure);
        let (sure, blocks, bytes) = (navs - unsure as u32, b.chip.blocks.checked_sub(a.chip.blocks)?, b.bits.bytes - a.bits.bytes);
        if sure < SPAN_MS / 2000 || blocks < SPAN_MS / 40 {
            return None;
        }
        let edges = (b.bits.odd - a.bits.odd) * 10 <= bytes;
        let (before, after) = if edges { (&a.bits.fine, &b.bits.fine) } else { (&a.bits.coarse, &b.bits.coarse) };
        let (bits, bits_err) = after.slope(before, bytes, bits::PER_E4)?;
        let (tone, tone_err) = b.chip.line.slope(&a.chip.line, blocks, chip::PER_E4)?;
        let drift = ((b.module.bias_sum - a.module.bias_sum) / sure as i64) as i32;
        Some(Entry { at_s: b.bits.secs as u16, navs: navs as u16, unsure, drift, facc: b.module.facc, tone, tone_err, bits, bits_err, edges, temp })
    }
}

/// A minute.
pub const SPAN_MS: u32 = 60_000;
/// No minute begins sooner after the start: the tone comes from two other tasks, which are at it by then.
pub(super) const SETTLE_S: u32 = 5;

/// How a minute ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Good(Entry),
    /// Too little tone or bytes timed, or too few reports of the module's clock that it is sure of.
    Poor,
    /// The module has never reported its clock: it isn't one this knows.
    NoClock,
    /// The fix went before the minute was over.
    Lost,
}

/// The minutes with a fix throughout, one after another.
#[derive(Clone, Copy, Debug, Default)]
pub struct Minutes {
    from: Option<(u32, Reports)>,
}

impl Minutes {
    pub const fn new() -> Self {
        Minutes { from: None }
    }

    /// One look at `now` (ms): a minute begins with a fix, and is over after [`SPAN_MS`] or when the fix is lost.
    pub fn look(&mut self, now: u32, fix: bool, r: &Reports, temp: i16) -> Option<Over> {
        match &self.from {
            None if fix && r.bits.secs >= SETTLE_S => self.from = Some((now, *r)),
            Some(_) if !fix => {
                self.from = None;
                return Some(Over::Lost);
            }
            Some((at, a)) if now.wrapping_sub(*at) >= SPAN_MS => {
                let o = match Entry::of(a, r, temp) {
                    Some(e) => Over::Good(e),
                    None if r.module.navs == 0 => Over::NoClock,
                    None => Over::Poor,
                };
                self.from = Some((now, *r));
                return Some(o);
            }
            _ => {}
        }
        None
    }

    /// How far into a minute it is, ms.
    pub fn ms(&self, now: u32) -> Option<u32> {
        self.from.map(|(at, _)| now.wrapping_sub(at))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::bits::BIT;
    use super::super::line::Line;
    use super::super::module::Frame;
    use super::*;

    /// A minute's sums on top of `r`'s: the tone `tone` ppm fast, the bits `bits` ppm long, the module's drift `bias`.
    pub(in super::super) fn minute(r: &mut Reports, tone: f64, bits: f64, bias: i32) {
        r.chip.blocks += 2900;
        r.chip.line.sxx += 15_000_000;
        r.chip.line.sxy += (tone * 1e4 * chip::PER_E4 * 15_000_000.0) as i64;
        r.chip.line.sse += 2900 * 8000 * 8000;
        r.bits.secs += 60;
        r.bits.bytes += 30_000;
        r.bits.fine.sxx += 125_000_000_000;
        r.bits.fine.sxy += (bits * BIT as f64 / 1e6 * 125e9) as i64;
        r.bits.fine.sse += 30_000;
        r.module.navs += 60;
        r.module.bias_sum += bias as i64 * 60;
    }

    /// How a minute ended, for who waits for an answer: a module that never says anything of its clock is another one.
    #[test]
    fn why_a_minute_is_no_use() {
        let end = |navs: u32, tone: bool, fix: bool| {
            let (mut m, mut r) = (Minutes::new(), Reports::default());
            r.bits.secs = SETTLE_S;
            assert_eq!(m.look(0, true, &r, 0), None);
            let before = r.chip;
            minute(&mut r, 1.0, 1.0, 0);
            r.module.navs = navs;
            if !tone {
                r.chip = before;
            }
            m.look(SPAN_MS, fix, &r, 0).unwrap()
        };
        assert!(matches!(end(60, true, true), Over::Good(_)));
        assert_eq!((end(0, true, true), end(9, true, true), end(60, false, true), end(60, true, false)), (Over::NoClock, Over::Poor, Over::Poor, Over::Lost));
    }

    /// A minute whose module is sure of its clock but in the seconds of `unsure`, when it is 2.6 ppm off and says so.
    fn with_unsure(unsure: impl Fn(u32) -> bool) -> Over {
        let (mut m, mut r) = (Minutes::new(), Reports::default());
        r.bits.secs = SETTLE_S;
        m.look(0, true, &r, 0);
        minute(&mut r, 1.0, 1.0, 0);
        r.module = module::Report::default();
        for s in 0..60 {
            let drift = -7_400 - 32 * s as i32; // as it went by the window, Jan 1, 2027
            r.module.frame(if unsure(s) { Frame::Clock { bias: drift + 790_000, facc: 629_273_408 } } else { Frame::Clock { bias: drift, facc: 34 } });
        }
        m.look(SPAN_MS, true, &r, 0).unwrap()
    }

    /// Seconds the module isn't sure of are left out of the minute, wherever they are, and it says how many; with fewer than
    /// half left it is no use, and that isn't a module that never reports its clock.
    #[test]
    fn unsure_seconds_do_not_count() {
        let Over::Good(all) = with_unsure(|_| false) else { panic!() };
        assert_eq!((all.navs, all.unsure, all.drift), (60, 0, -8_344));
        for (k, unsure) in [(1, 59..60), (1, 20..21), (10, 0..10), (30, 30..60), (30, 0..30)] {
            let Over::Good(e) = with_unsure(|s| unsure.contains(&s)) else { panic!("{unsure:?}") };
            assert_eq!((e.navs, e.unsure), (60, k), "{unsure:?}");
            // within 0.002 ppm of the whole minute's, at worst
            assert!((e.drift - all.drift).abs() <= 500, "{unsure:?}: {} and {}", e.drift, all.drift);
        }
        assert_eq!((with_unsure(|s| s < 31), with_unsure(|_| true)), (Over::Poor, Over::Poor));
    }

    /// The edges not fitting, the interrupts' sums count, and the entry says so.
    #[test]
    fn a_minute_without_the_capture() {
        let a = Reports::default();
        let mut b = a;
        minute(&mut b, 1.0, 3.0, 0);
        b.bits.coarse = Line { sxx: 125_000_000_000, sxy: (7.0 * BIT as f64 / 1e6 * 125e9) as i64, sse: 1 << 40 };
        b.bits.odd = 20_000;
        let e = Entry::of(&a, &b, 0).unwrap();
        assert!(!e.edges && (e.bits - 70_000).abs() <= 1, "{e:?}");
    }

    /// The tone's sums of a test before, gone back to none within the minute: no entry, and no nonsense.
    #[test]
    fn sums_that_went_back() {
        let (mut a, mut b) = (Reports::default(), Reports::default());
        (0..3).for_each(|_| minute(&mut a, 1.0, 1.0, 0));
        (0..4).for_each(|_| minute(&mut b, 1.0, 1.0, 0));
        assert!(Entry::of(&a, &b, 0).is_some());
        b.chip = chip::Report::default();
        assert_eq!(Entry::of(&a, &b, 0), None);
        b.chip.blocks = 1 << 20;
        assert_eq!(Entry::of(&a, &b, 0), None);
    }
}
