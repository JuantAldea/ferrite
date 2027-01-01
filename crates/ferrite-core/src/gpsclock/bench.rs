//! The bench's `gps rate`: the same timing without the sum, every minute kept to be read at the computer
//! (tools/gpsclock.py). It showed that the module sends the bytes of a burst back to back, and that its bit rate follows
//! the crystal its NAV-CLOCK reports on.
use super::minutes::{Entry, Over};

/// What the terminal asks of the test: how it stands, on or off, the tone's part, or the log's entry of that number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Show,
    Set(bool),
    Tone,
    Log(u8),
}

/// The minutes kept: then the test is over. Without them it is after [`LONGEST_S`].
pub const SPANS: usize = 30;
pub const LONGEST_S: u32 = 5_400;

/// The record: the minutes with a fix, and how many had one and weren't good enough.
#[derive(Clone, Copy, Debug)]
pub struct Log {
    pub n: u8,
    pub dropped: u16,
    entries: [Entry; SPANS],
}

impl Default for Log {
    fn default() -> Self {
        Self::new()
    }
}

impl Log {
    pub const fn new() -> Self {
        const NONE: Entry = Entry { at_s: 0, navs: 0, unsure: 0, drift: 0, facc: 0, tone: 0, tone_err: 0, bits: 0, bits_err: 0, edges: false, temp: 0 };
        Log { n: 0, dropped: 0, entries: [NONE; SPANS] }
    }

    pub fn get(&self, i: u8) -> Option<Entry> {
        self.entries.get(..self.n as usize)?.get(i as usize).copied()
    }

    /// A minute over.
    pub fn minute(&mut self, o: Over) {
        match o {
            Over::Good(e) if (self.n as usize) < SPANS => {
                self.entries[self.n as usize] = e;
                self.n += 1;
            }
            _ => self.dropped = self.dropped.saturating_add(1),
        }
    }

    /// The test is over after `secs`: the log is full, or it has run long enough.
    pub fn over(&self, secs: u32) -> bool {
        self.n as usize >= SPANS || secs >= LONGEST_S
    }
}

#[cfg(test)]
mod tests {
    use super::super::bits::Report;
    use super::super::minutes::{tests::minute, Minutes, Reports, SETTLE_S, SPAN_MS};
    use super::*;

    /// The minutes and the log of them, as the bench has them.
    #[derive(Default)]
    struct Kept(Minutes, Log);

    impl Kept {
        fn look(&mut self, now: u32, fix: bool, r: &Reports, temp: i16) -> bool {
            if let Some(o) = self.0.look(now, fix, r, temp) {
                self.1.minute(o);
            }
            self.1.over(r.bits.secs)
        }
    }

    /// Whole minutes with a fix, each by its own sums; what came before the fix isn't in them.
    #[test]
    fn minutes_with_a_fix() {
        let (mut l, mut r) = (Kept::default(), Reports::default());
        minute(&mut r, 50.0, 50.0, 9_000_000); // no fix yet
        let t0 = u32::MAX - 70_000; // across the clock's wrap
        assert!(!l.look(t0, false, &r, 200) && l.0.ms(t0).is_none());
        l.look(t0.wrapping_add(50), true, &r, 210);
        minute(&mut r, 1.95, -12.3456, -150_250);
        l.look(t0.wrapping_add(60_000), true, &r, 245);
        assert_eq!((l.1.n, l.0.ms(t0.wrapping_add(60_000))), (0, Some(59_950)));
        l.look(t0.wrapping_add(60_050), true, &r, 245);
        let e = l.1.get(0).unwrap();
        assert_eq!((e.at_s, e.navs, e.drift, e.edges, e.temp), (120, 60, -150_250, true, 245));
        assert!((e.tone - 19_500).abs() <= 1 && (e.bits + 123_456).abs() <= 1, "{e:?}");
        // 8000 of 2^-24 turns a block over that line, and a count a byte
        assert!((30..40).contains(&e.tone_err) && e.bits_err < 5, "{e:?}");
        // the next minute is another's, and the last one stays
        minute(&mut r, 2.14, -12.0, -150_000);
        l.look(t0.wrapping_add(120_050), true, &r, 250);
        assert_eq!((l.1.n, l.1.get(0), l.1.get(2)), (2, Some(e), None));
        assert!((l.1.get(1).unwrap().tone - 21_400).abs() <= 1);
        // the fix lost: that minute is dropped, and the next begins with the fix
        l.look(t0.wrapping_add(150_000), false, &r, 250);
        minute(&mut r, 2.14, -12.0, -150_000);
        l.look(t0.wrapping_add(200_000), true, &r, 250);
        assert_eq!((l.1.n, l.1.dropped), (2, 1));
        assert!(l.0.ms(t0).is_some());
        // a minute with the tone away
        r.module.navs += 60;
        r.bits.bytes += 30_000;
        l.look(t0.wrapping_add(260_000), true, &r, 250);
        assert_eq!((l.1.n, l.1.dropped), (2, 2));
    }

    /// It ends by itself: the log full, or an hour and a half without.
    #[test]
    fn it_ends() {
        let (mut l, mut r) = (Kept::default(), Reports::default());
        l.look(0, true, &r, 0); // too soon after the start: the next look begins the minute
        r.bits.secs = SETTLE_S;
        l.look(0, true, &r, 0);
        for k in 1..=SPANS as u32 {
            minute(&mut r, 1.0, 1.0, 0);
            assert_eq!(l.look(k * SPAN_MS, true, &r, 0), k as usize == SPANS, "{k}");
        }
        assert_eq!((l.1.n as usize, l.1.dropped), (SPANS, 0));
        let after = |secs| Kept::default().look(0, false, &Reports { bits: Report { secs, ..Report::default() }, ..Reports::default() }, 0);
        assert!(!after(LONGEST_S - 1) && after(LONGEST_S));
    }
}
