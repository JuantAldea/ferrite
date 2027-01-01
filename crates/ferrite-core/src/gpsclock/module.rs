//! The GPS module's side of the check: what it says of its own clock (NAV-CLOCK) among its NMEA ([`Frames`]), added up
//! ([`Report`]: the module's crystal less GPS), and the set-up that makes it say so: NAV-CLOCK turned on with CFG-MSG, every sentence each fix for a long burst, and both put back at the end
//! ([`Setup`]). Nothing is saved in the module. CASIC's protocol, an ATGM336H's.
//!
//! Pure logic: the GPS task hands it the bytes and sends what it asks.

/// A CASIC binary frame this cares for (protocol 2.2, 2.7.6, 2.10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// NAV-CLOCK: the clock drift and its variance, in thousandths.
    Clock { bias: i32, facc: u32 },
    /// A setting taken, or refused.
    Ack(bool),
}

/// The largest variance a clock report counts with, thousandths: 0.01 ppm, squared (300 a ppm). On the radio, Jan 1, 2027,
/// it was 1,682 at most, but for one second at 629,273,408 (2.6 ppm), which would put its whole minute 0.04 ppm off.
const SURE: u32 = 9_000;

/// What the module has said since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// NAV-CLOCK: how many, and how many of them the module wasn't sure of; the last clock drift and its variance, and the
    /// sum of the drifts it was sure of (thousandths of its unit, 300 a ppm by its protocol's AID-INI).
    pub navs: u32,
    pub unsure: u16,
    pub bias: i32,
    pub bias_sum: i64,
    pub facc: u32,
    /// CFG-MSG taken and refused.
    pub acks: u8,
    pub nacks: u8,
}

impl Report {
    /// A frame it sent. A clock report counts if the module is sure of it: a variance past [`SURE`] is a guess, and with no
    /// satellites it repeats a stored value, its variance 0.
    pub fn frame(&mut self, f: Frame) {
        match f {
            Frame::Clock { bias, facc } => {
                self.navs += 1;
                (self.bias, self.facc) = (bias, facc);
                if (1..=SURE).contains(&facc) {
                    self.bias_sum += bias as i64;
                } else {
                    self.unsure = self.unsure.saturating_add(1);
                }
            }
            Frame::Ack(true) => self.acks = self.acks.saturating_add(1),
            Frame::Ack(false) => self.nacks = self.nacks.saturating_add(1),
        }
    }
}

/// The longest payload kept (NAV-CLOCK's); a longer frame is passed over.
const PAYLOAD: usize = 64;

/// The module's binary frames out of its output, NMEA between them.
#[derive(Clone, Copy, Debug)]
pub struct Frames {
    /// Length, class and number, payload, checksum: what follows the two header bytes.
    buf: [u8; 4 + PAYLOAD + 4],
    /// Bytes of the header (0 to 2), then of `buf` after it.
    n: u8,
}

impl Frames {
    pub const fn new() -> Self {
        Frames { buf: [0; 4 + PAYLOAD + 4], n: 0 }
    }

    pub fn feed(&mut self, b: u8) -> Option<Frame> {
        match (self.n, b) {
            (0, 0xBA) | (1, 0xCE) => self.n += 1,
            (1, 0xBA) => {}
            (0 | 1, _) => self.n = 0,
            _ => {
                self.buf[self.n as usize - 2] = b;
                self.n += 1;
            }
        }
        let got = (self.n as usize).checked_sub(2)?;
        if got < 4 {
            return None;
        }
        let len = u16::from_le_bytes([self.buf[0], self.buf[1]]) as usize;
        if len > PAYLOAD || !len.is_multiple_of(4) {
            self.n = 0;
            return None;
        }
        if got < 4 + len + 4 {
            return None;
        }
        self.n = 0;
        let word = |at: usize| u32::from_le_bytes([self.buf[at], self.buf[at + 1], self.buf[at + 2], self.buf[at + 3]]);
        if checksum(&self.buf[..4 + len]) != word(4 + len) {
            return None;
        }
        let milli = |at: usize| f32::from_bits(word(4 + at)) * 1000.0; // `as` below holds it in range, NaN as 0
        match (self.buf[2], self.buf[3], len) {
            (0x01, 0x11, 64) => Some(Frame::Clock { bias: milli(4) as i32, facc: milli(12) as u32 }),
            (0x05, id, _) => Some(Frame::Ack(id == 1)),
            _ => None,
        }
    }
}

impl Default for Frames {
    fn default() -> Self {
        Self::new()
    }
}

/// The checksum of a frame from its length to the end of its payload: its words added up, class and number as the
/// first one's top half (protocol 2.2).
fn checksum(b: &[u8]) -> u32 {
    b.as_chunks::<4>().0.iter().fold(0u32, |s, w| s.wrapping_add(u32::from_le_bytes(*w)))
}

/// CFG-MSG (protocol 2.11.2): NAV-CLOCK with every fix, or not at all.
pub fn clock_msg(on: bool) -> [u8; 14] {
    let mut m = [0xBA, 0xCE, 4, 0, 0x06, 0x01, 0x01, 0x11, on as u8, 0, 0, 0, 0, 0];
    let sum = checksum(&m[2..10]);
    m[10..].copy_from_slice(&sum.to_le_bytes());
    m
}

/// What the GPS task sends next: an NMEA set ([`crate::gpspower::casic`]'s CAS03: 0 off, 1 Ferrite's, 2 everything each
/// fix) or [`clock_msg`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Send {
    Nmea(u16),
    Clock(bool),
}

/// The module's set-up for the test and back: each setting with its NMEA off, which it takes settings best in, and a
/// wait between two sentences. Without a NAV-CLOCK in [`QUIET_MS`] it is set up again, [`TRIES`] times in all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    on: bool,
    /// The next sentence (0 to 2; 3: all sent), when the last went, and how often the set-up was sent.
    step: u8,
    at: u32,
    tries: u8,
}

const GAP_MS: u32 = 200;
const QUIET_MS: u32 = 6_000;
const TRIES: u8 = 3;

impl Setup {
    pub const DONE: Setup = Setup { on: false, step: 3, at: 0, tries: 0 };

    pub fn start(on: bool, now: u32) -> Self {
        Setup { on, step: 0, at: now.wrapping_sub(GAP_MS), tries: 1 }
    }

    /// The test holds the module: from `gps rate on` until the last sentence that puts it back.
    pub fn holds(&self) -> bool {
        self.on || self.step < 3
    }

    /// One look at `now`, with the NAV-CLOCKs so far.
    pub fn step(&mut self, now: u32, navs: u32) -> Option<Send> {
        let since = now.wrapping_sub(self.at);
        if self.step == 3 {
            if self.on && navs == 0 && self.tries < TRIES && since >= QUIET_MS {
                *self = Setup { tries: self.tries + 1, ..Setup::start(true, now) };
            } else {
                return None;
            }
        } else if since < GAP_MS {
            return None;
        }
        let s = [Send::Nmea(0), Send::Clock(self.on), Send::Nmea(1 + self.on as u16)][self.step as usize];
        (self.step, self.at) = (self.step + 1, now);
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn nav_clock(bias: f32, facc: f32) -> Vec<u8> {
        let mut f = vec![0xBA, 0xCE, 64, 0, 0x01, 0x11];
        f.extend([0; 64]);
        f[10..14].copy_from_slice(&bias.to_le_bytes());
        f[18..22].copy_from_slice(&facc.to_le_bytes());
        let s = checksum(&f[2..]);
        f.extend(s.to_le_bytes());
        f
    }

    #[test]
    fn nav_clock_among_nmea() {
        let mut p = Frames::new();
        let mut got = Vec::new();
        let mut s = b"$GNGGA,1*00\r\n\xBA".to_vec();
        s.extend(nav_clock(-150.25, 0.5));
        s.extend(b"$GNRMC\r\n");
        s.extend([0xBA, 0xCE, 4, 0, 5, 1, 6, 1, 0, 0]); // ACK-ACK for CFG-MSG
        let sum = checksum(&s[s.len() - 8..]);
        s.extend(sum.to_le_bytes());
        let mut bad = nav_clock(1.0, 1.0);
        bad[11] ^= 1;
        s.extend(bad);
        s.extend([0xBA, 0xCE, 0xFF, 0xFF, 1, 1]); // longer than any kept
        s.extend(nav_clock(300.0, 900.0));
        s.iter().for_each(|&b| got.extend(p.feed(b)));
        assert_eq!(got, [Frame::Clock { bias: -150_250, facc: 500 }, Frame::Ack(true), Frame::Clock { bias: 300_000, facc: 900_000 }]);
    }

    /// What it says is counted, and its drift added up where it is sure of it.
    #[test]
    fn what_it_says() {
        let mut r = Report::default();
        let clock = |bias, facc| Frame::Clock { bias, facc };
        for f in [clock(-150_250, 500), Frame::Ack(true), clock(300_000, SURE), clock(7, SURE + 1), clock(790_000, 629_273_408), clock(-5_480, 0)] {
            r.frame(f);
        }
        assert_eq!((r.navs, r.unsure, r.bias_sum), (5, 3, 149_750));
        assert_eq!((r.bias, r.facc, r.acks, r.nacks), (-5_480, 0, 1, 0), "the last one, whatever it is");
    }

    /// CFG-MSG as the protocol adds it up: ckSum = (id << 24) + (class << 16) + len, then the payload's words.
    #[test]
    fn the_setting() {
        let sum = (0x01u32 << 24) + (0x06 << 16) + 4 + 0x0001_1101;
        assert_eq!(clock_msg(true)[..10], [0xBA, 0xCE, 4, 0, 6, 1, 1, 0x11, 1, 0]);
        assert_eq!(clock_msg(true)[10..], sum.to_le_bytes());
        assert_eq!(clock_msg(false)[8], 0);
    }

    #[test]
    fn set_up_and_back() {
        fn run(s: &mut Setup, from: u32, ms: u32, navs: u32) -> Vec<(u32, Send)> {
            (0..ms).step_by(50).filter_map(|t| s.step(from.wrapping_add(t), navs).map(|x| (t, x))).collect()
        }
        let t0 = u32::MAX - 300; // across the clock's wrap
        let mut s = Setup::start(true, t0);
        assert_eq!(run(&mut s, t0, 2000, 0), [(0, Send::Nmea(0)), (200, Send::Clock(true)), (400, Send::Nmea(2))]);
        // no NAV-CLOCK: twice more, then left
        assert_eq!(run(&mut s, t0.wrapping_add(2000), 60_000, 0).len(), 6);
        assert!(s.holds());
        let mut s = Setup::start(true, 0);
        run(&mut s, 0, 1000, 0);
        assert!(run(&mut s, 1000, 60_000, 5).is_empty() && s.holds());
        let mut s = Setup::start(false, 0);
        assert!(s.holds());
        assert_eq!(run(&mut s, 0, 1000, 5), [(0, Send::Nmea(0)), (200, Send::Clock(false)), (400, Send::Nmea(1))]);
        assert!(!s.holds() && !Setup::DONE.holds());
    }
}
