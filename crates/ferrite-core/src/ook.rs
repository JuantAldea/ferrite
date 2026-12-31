//! On/off keying: a fixed-code remote's frame, sent by switching the carrier (the Remotes screen's, [`crate::remotes`],
//! and the bench test `ook`'s).
//!
//! A cheap remote (one set with DIP switches, or with a code of its own) sends one short frame again and again while
//! its button is held: each symbol is the carrier on for a time and off for a time, in one order or the other
//! ([`Order`]). A [`Code`] is that frame as recorded (`tools/ookrec.py read`): up to [`KINDS`] kinds of symbol, each a
//! pair of times, and up to [`MAX`] symbols. The long gap between frames belongs to a symbol: the last one's when the
//! pulse comes first, the first one's when the gap does. Nothing here knows an encoder chip: whatever was recorded is
//! what goes out.
//!
//! [`Edges`] gives the changes one by one, in timer ticks from the start, so that they never drift however late each
//! one is served.

/// Kinds of symbol: 0, 1 and S (the sync or start symbol).
pub const KINDS: usize = 3;
/// Symbols in a frame.
pub const MAX: usize = 64;
/// The shortest and longest on or off time, us: a register write takes about 75 us, and the timer's compare looks at
/// most half a turn (27 ms) ahead.
pub const MIN_US: u16 = 150;
pub const MAX_US: u16 = 25_000;
/// The longest frame, us, its gap included: the Radio task takes no command until a run of frames is out.
pub const FRAME_MAX_US: u32 = 150_000;

/// How the carrier is switched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum How {
    /// The chip's own output stage (REG_30 bit 3): the synthesiser keeps running, the PA drive stays as it is.
    #[default]
    Chip,
    /// The PA drive (DAC channel 2), the chip's carrier left on. Does nothing with Dry TX on.
    Pa,
}

/// Which half of a symbol is sent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Order {
    /// On, then off.
    #[default]
    PulseFirst,
    /// Off, then on: the frame starts with its long gap and ends with a pulse.
    GapFirst,
}

/// A frame: symbol kinds with their two times (us) in the order sent, and the symbols, first sent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code {
    kinds: [(u16, u16); KINDS],
    /// Two bits a symbol, the first in the lowest (bytes, not a u128: its alignment of 16 pads what holds a code).
    symbols: [u8; MAX / 4],
    len: u8,
    order: Order,
    pub how: How,
}

/// Why a code was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// No symbols, or more than [`MAX`].
    Length,
    /// A symbol that isn't 0, 1 or S.
    Symbol,
    /// A time outside [`MIN_US`] to [`MAX_US`], for a kind the frame uses.
    Time,
    /// A frame longer than [`FRAME_MAX_US`].
    Long,
}

impl Code {
    /// `text`: the frame's symbols, `0`, `1` and `S` (or `s`); `kinds`: their two times in us as `order` sends them,
    /// for 0, 1 and S. A kind the frame doesn't use may have any times.
    pub fn new(kinds: [(u16, u16); KINDS], order: Order, text: &[u8], how: How) -> Result<Code, Bad> {
        if text.is_empty() || text.len() > MAX {
            return Err(Bad::Length);
        }
        let mut c = Code { kinds, symbols: [0; MAX / 4], len: text.len() as u8, order, how };
        for (i, &b) in text.iter().enumerate() {
            let k = match b {
                b'0' => 0usize,
                b'1' => 1,
                b'S' | b's' => 2,
                _ => return Err(Bad::Symbol),
            };
            let ok = |us: u16| (MIN_US..=MAX_US).contains(&us);
            if !ok(kinds[k].0) || !ok(kinds[k].1) {
                return Err(Bad::Time);
            }
            c.symbols[i / 4] |= (k as u8) << (2 * (i % 4));
        }
        if c.frame_us() > FRAME_MAX_US {
            return Err(Bad::Long);
        }
        Ok(c)
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn order(&self) -> Order {
        self.order
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Symbol `i`'s two times, us, first sent first.
    fn symbol(&self, i: usize) -> (u16, u16) {
        self.kinds[(self.symbols[i / 4 % (MAX / 4)] >> (2 * (i % 4)) & 3) as usize % KINDS]
    }

    /// One frame with its gap, us.
    pub fn frame_us(&self) -> u32 {
        (0..self.len()).map(|i| self.symbol(i)).map(|(a, b)| a as u32 + b as u32).sum()
    }
}

/// The changes of a run of frames, from tick 0, when the first symbol starts: on with [`Order::PulseFirst`], off with
/// [`Order::GapFirst`]. [`Edges::next`] gives each later change: when, in ticks from the start, and whether the
/// carrier is on after it. The last one is the end of the last frame, the carrier off; then None.
#[derive(Clone, Copy, Debug)]
pub struct Edges {
    code: Code,
    /// Ticks a second.
    hz: u32,
    frames: u32,
    symbol: u8,
    /// In the symbol's second half now.
    second: bool,
    /// From the start to the last change given, us.
    at_us: u32,
}

impl Edges {
    pub fn new(code: Code, hz: u32, frames: u32) -> Edges {
        Edges { code, hz, frames, symbol: 0, second: false, at_us: 0 }
    }

    /// Ends the run with the packet of `per` frames under way (the run a whole number of them): the frames it drops.
    pub fn end_packet(&mut self, per: u32) -> u32 {
        let left = if self.frames == 0 { 0 } else { (self.frames - 1) % per.max(1) + 1 };
        core::mem::replace(&mut self.frames, left) - left
    }
}

impl Iterator for Edges {
    type Item = (u32, bool);

    fn next(&mut self) -> Option<(u32, bool)> {
        if self.frames == 0 {
            return None;
        }
        let (a, b) = self.code.symbol(self.symbol as usize);
        let gap_first = self.code.order == Order::GapFirst;
        let on = if !self.second {
            self.at_us += a as u32;
            self.second = true;
            gap_first
        } else {
            self.at_us += b as u32;
            self.second = false;
            self.symbol += 1;
            if self.symbol >= self.code.len {
                self.symbol = 0;
                self.frames -= 1;
            }
            // a gap sent last leaves the carrier off after the last frame
            !gap_first && self.frames > 0
        };
        Some(((self.at_us as u64 * self.hz as u64 / 1_000_000) as u32, on))
    }
}

/// What `ook` asks the Radio task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// `ook`: what is set, and the frames sent.
    Show,
    /// `ook off`: PTT transmits as normal again.
    Off,
    /// `ook chip|pa ...`: every PTT key-up sends this code, again and again, until the release.
    Set(Code),
}

/// What `ook` answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub code: Option<Code>,
    /// Frames sent since the code was set.
    pub sent: u32,
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{vec, vec::Vec};

    /// A run ended early goes on to the end of its packet: whole packets, one at least, the carrier off after it.
    #[test]
    fn an_ended_run_finishes_its_packet() {
        let c = code(b"0110S");
        let whole: Vec<_> = Edges::new(c, 1_200_000, 12).collect();
        for cut in 0..=whole.len() {
            let mut e = Edges::new(c, 1_200_000, 12);
            let mut got: Vec<_> = e.by_ref().take(cut).collect();
            let dropped = e.end_packet(4);
            got.extend(e);
            assert_eq!((got.len() % (2 * 5 * 4), dropped % 4), (0, 0), "cut at {cut}");
            assert_eq!(got.len(), whole.len() - 2 * 5 * dropped as usize);
            assert!(got.len() >= cut.max(2 * 5 * 4) && got.len() <= cut + 2 * 5 * 4, "cut at {cut}: {} changes", got.len());
            assert!(!got.last().unwrap().1);
            assert_eq!(got[..got.len() - 1], whole[..got.len() - 1]);
        }
    }

    const T: u16 = 350;
    const KINDS_2262: [(u16, u16); KINDS] = [(T, 3 * T), (3 * T, T), (T, 31 * T)];

    fn code(s: &[u8]) -> Code {
        Code::new(KINDS_2262, Order::PulseFirst, s, How::Chip).unwrap()
    }

    /// The changes back to (on, off) pairs, as a receiver would time them.
    fn pairs(c: Code, frames: u32) -> Vec<(u32, u32)> {
        let e: Vec<_> = Edges::new(c, 1_000_000, frames).collect();
        let mut at = 0;
        let mut out = vec![];
        for p in e.chunks(2) {
            assert!(!p[0].1, "off after an on");
            out.push((p[0].0 - at, p[1].0 - p[0].0));
            at = p[1].0;
        }
        out
    }

    #[test]
    fn a_frame_goes_out_as_recorded() {
        let one = [(350, 1050), (1050, 350), (350, 10_850)];
        assert_eq!(pairs(code(b"01S"), 1), one);
        assert_eq!(pairs(code(b"01s"), 3), [one, one, one].concat());
        assert_eq!(code(b"01S").frame_us(), 14_000);
    }

    /// Encoders that send the gap first: the frame opens with its long gap and ends on a pulse, which the next frame's
    /// long gap follows. As made-up here: a start pulse, then two bits.
    #[test]
    fn gap_first() {
        let c = Code::new([(700, 230), (350, 500), (10_900, 230)], Order::GapFirst, b"S01", How::Chip).unwrap();
        assert_eq!(c.frame_us(), 12_910);
        let e: Vec<_> = Edges::new(c, 1_000_000, 2).collect();
        let one = [(10_900, true), (11_130, false), (11_830, true), (12_060, false), (12_410, true), (12_910, false)];
        assert_eq!(e[..6], one);
        assert_eq!(e[6..], one.map(|(at, on)| (at + 12_910, on)));
    }

    #[test]
    fn ends_with_the_carrier_off() {
        for frames in 1..=4 {
            let e: Vec<_> = Edges::new(code(b"0110S"), 1_200_000, frames).collect();
            assert_eq!(e.len(), 2 * 5 * frames as usize);
            assert!(!e.last().unwrap().1);
            // on and off in turn until then
            assert!(e[..e.len() - 1].iter().enumerate().all(|(i, x)| x.1 == (i % 2 == 1)));
        }
        assert_eq!(Edges::new(code(b"01S"), 1_200_000, 0).next(), None);
    }

    /// Ticks come from the time since the start, so a time that isn't a whole number of ticks never adds up.
    #[test]
    fn never_drifts() {
        let c = Code::new([(333, 667), (667, 333), (333, 9_999)], Order::PulseFirst, &[b'0'; MAX], How::Chip).unwrap();
        let last = Edges::new(c, 1_000_000 / 7, 2).last().unwrap().0;
        assert_eq!(last, 2 * MAX as u32 * 1000 / 7);
    }

    #[test]
    fn the_longest_frame_keeps_every_symbol() {
        let s: Vec<u8> = (0..MAX).map(|i| b"01S"[i * 7 % 3]).collect();
        let c = Code::new([(200, 300), (300, 200), (400, 500)], Order::PulseFirst, &s, How::Pa).unwrap();
        let want: Vec<_> = s.iter().map(|b| [(200, 300), (300, 200), (400, 500)][match b { b'0' => 0, b'1' => 1, _ => 2 }]).collect();
        assert_eq!(pairs(c, 1), want);
    }

    #[test]
    fn refused() {
        let new = |k, s: &[u8]| Code::new(k, Order::PulseFirst, s, How::Chip);
        assert_eq!(new(KINDS_2262, b""), Err(Bad::Length));
        assert_eq!(new(KINDS_2262, &[b'0'; MAX + 1]), Err(Bad::Length));
        assert_eq!(new(KINDS_2262, b"01F"), Err(Bad::Symbol));
        assert_eq!(new([(MIN_US - 1, 1000), (1000, 1000), (0, 0)], b"01"), Err(Bad::Time));
        assert_eq!(new([(350, MAX_US + 1), (1000, 1000), (0, 0)], b"01"), Err(Bad::Time));
        assert!(new([(350, 1000), (1000, 350), (0, 0)], b"01").is_ok(), "S not used: its times don't matter");
        assert_eq!(new([(1000, 3000), (3000, 1000), (0, 0)], &[b'0'; 40]), Err(Bad::Long));
    }

    /// The timer's compare looks at most half a turn of its 16-bit count ahead.
    #[test]
    fn every_change_is_within_the_timers_reach() {
        assert!(MAX_US as u64 * 1_200_000 / 1_000_000 < 0x8000);
    }
}
