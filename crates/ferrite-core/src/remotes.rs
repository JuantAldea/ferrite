//! Fixed-code remotes (MENU 0 2 7): the frame an RF remote with DIP switches sends, made from its switches and the
//! button pressed, for the Radio task to send by switching the carrier ([`crate::ook`]).
//!
//! Each type of remote is one [`Kind`] in [`KINDS`]: how many switches and buttons, where it sends, and its frame's
//! symbols and their times. A new type is a new entry at the end (a stored remote names its type by its place here, so
//! the order stays), and the screen follows it. Only codes that never change: a rolling code can't be made this way.

use crate::freq::Freq10;
use crate::ook::{Code, How, Order, MAX};

/// How the carrier is switched at `power` (0 Low, 1 Mid, 2 High). At Low the chip's output stage, its timing measured
/// on the air. Above it the PA drive, as every unkey ends: the chip's drive gone under the PA's higher bias has shut
/// radios off (ferrite#354). Dry TX holds the PA drive at 0, so there the chip's again, or nothing would change.
pub fn how(power: u8, dry: bool) -> How {
    if power == 0 || dry { How::Chip } else { How::Pa }
}

/// A few symbols (0, 1 and S, up to 8), held in place.
#[derive(Clone, Copy)]
struct Syms {
    len: u8,
    s: [u8; 8],
}

const NONE: Syms = syms(b"");

const fn syms(b: &[u8]) -> Syms {
    let mut o = Syms { len: b.len() as u8, s: [0; 8] };
    let mut i = 0;
    while i < b.len() {
        o.s[i] = b[i];
        i += 1;
    }
    o
}

/// A type of remote. Its frame: `head`, each switch's symbols in order, the button's, `tail`; symbols as
/// [`Code::new`] takes them (0, 1 and S).
pub struct Kind {
    pub switches: u8,
    pub freq: Freq10,
    /// The two times, us, of 0, 1 and S, in the order sent.
    times: [(u16, u16); crate::ook::KINDS],
    order: Order,
    head: Syms,
    /// A switch's symbols when it is 0 and when it is 1.
    switch: [Syms; 2],
    /// Each button's symbols, [`NONE`] for those it hasn't.
    buttons: [Syms; BUTTONS_MAX as usize],
    tail: Syms,
    /// Frames in a packet, back to back: what the remote sends at least. A press of PTT sends the packets set for the
    /// remote, back to back too.
    pub frames: u8,
}

/// The types, by the number stored with a remote. In slow flash: read when a screen draws and once a press.
#[cfg_attr(target_os = "none", link_section = ".slow_rodata")]
pub static KINDS: [Kind; 1] = [
    // OOK, ten switches and two buttons. Its 12 bits, the switches then the buttons, are framed as Holtek's HT12E
    // encoder does: a gap of 36 clocks and a pulse of one (S), then three clocks a bit, gap first. A 1 is a pulse of
    // two clocks, a 0 of one, and the encoder sends four frames at least. The times were measured from a remote: a
    // clock is about 0.3 ms. Sent at 433.92 MHz, what such remotes and their receivers are made for: the remotes
    // themselves are tens of kHz off it (the one measured, 28 kHz under), and the receivers wide enough for that.
    Kind {
        switches: 10,
        freq: 43_392_000,
        times: [(703, 226), (352, 503), (10_924, 226)],
        order: Order::GapFirst,
        head: syms(b"S"),
        switch: [syms(b"0"), syms(b"1")],
        buttons: [syms(b"01"), syms(b"10"), NONE, NONE],
        tail: NONE,
        frames: 4,
    },
];

/// The most switches and buttons a type may have (the screen's room; a stored remote's switches are 32 bits).
pub const SWITCHES_MAX: u8 = 12;
pub const BUTTONS_MAX: u8 = 4;

/// Packets a press sends: 1 to this many, or 0 for as long as PTT is held.
pub const PACKETS_MAX: u8 = 99;
/// A new remote's packets.
pub const PACKETS: u8 = 10;

/// Type `kind`, if this firmware knows it.
pub fn kind(kind: u8) -> Option<&'static Kind> {
    KINDS.get(kind as usize)
}

impl Kind {
    pub fn buttons(&self) -> u8 {
        self.buttons.iter().filter(|b| b.len > 0).count() as u8
    }

    /// Its switches' bits in a stored remote.
    pub fn mask(&self) -> u32 {
        (1 << self.switches) - 1
    }

    /// The frame for `switches` (switch 1 in bit 0) and `button` (from 0); None for a button it hasn't. (An entry of
    /// [`KINDS`] that makes no frame fails the tests.) Switched by the chip: [`how`] says when not.
    pub fn code(&self, switches: u32, button: u8) -> Option<Code> {
        let button = self.buttons.get(button as usize).filter(|b| b.len > 0)?;
        let (mut s, mut n) = ([0u8; MAX], 0);
        let mut put = |b: &Syms| {
            for &c in b.s.iter().take(b.len as usize) {
                *s.get_mut(n)? = c;
                n += 1;
            }
            Some(())
        };
        put(&self.head)?;
        for i in 0..self.switches {
            put(&self.switch[(switches >> i & 1) as usize])?;
        }
        put(button)?;
        put(&self.tail)?;
        Code::new(self.times, self.order, &s[..n], How::Chip).ok()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::ook::Edges;
    use std::{string::String, vec::Vec};

    /// One frame read back as a receiver does: a pulse longer than `long` us is a 1.
    fn read(k: &Kind, c: Code, long: u32) -> String {
        let e: Vec<_> = Edges::new(c, 1_000_000, 1).collect();
        let e = if k.order == Order::PulseFirst { [std::vec![(0, true)], e].concat() } else { e };
        e.as_chunks::<2>().0.iter().map(|p| if p[1].0 - p[0].0 > long { '1' } else { '0' }).collect()
    }

    #[test]
    fn the_chip_is_never_cut_under_a_higher_bias() {
        assert_eq!([0, 1, 2].map(|p| how(p, false)), [How::Chip, How::Pa, How::Pa]);
        assert_eq!([0, 1, 2].map(|p| how(p, true)), [How::Chip; 3]);
    }

    #[test]
    fn switches_in_order_then_the_button() {
        let k = kind(0).unwrap();
        // (made-up settings; the start reads as a 0)
        assert_eq!(read(k, k.code(0b00_0000_0001, 0).unwrap(), 350), "0100000000001");
        assert_eq!(read(k, k.code(0b10_0000_0110, 1).unwrap(), 350), "0011000000110");
        assert_eq!(read(k, k.code(0x3FF, 1).unwrap(), 350), "0111111111110");
        assert_eq!(k.code(0x3FF, 0), k.code(u32::MAX, 0), "nothing past the tenth switch");
        assert!(k.code(0, 2).is_none(), "two buttons");
        assert!(kind(KINDS.len() as u8).is_none());
    }

    /// Every type fits the screen and the store, every setting of it makes a frame, and a packet ends with the carrier
    /// off, soon enough after PTT is let go; the most packets a press sends end well before the shortest time limit (0 8 1).
    #[test]
    fn every_setting_of_every_type_sends() {
        for k in &KINDS {
            assert!((1..=SWITCHES_MAX).contains(&k.switches) && (1..=BUTTONS_MAX).contains(&k.buttons()) && k.frames > 0);
            for sw in 0..=k.mask() {
                for b in 0..k.buttons() {
                    let c = k.code(sw, b).unwrap();
                    assert!(c.frame_us() * (k.frames as u32) < 250_000);
                    assert!(c.frame_us() * k.frames as u32 * (PACKETS_MAX as u32) < 25_000_000);
                    assert!(!Edges::new(c, 1_200_000, k.frames as u32).last().unwrap().1);
                }
            }
        }
    }

    /// Another sort of remote needs an entry and nothing else: here two symbols a switch, four buttons, the pulse
    /// first and the long gap last (a made-up one).
    #[test]
    fn another_type_is_an_entry() {
        let k = Kind {
            switches: 8,
            freq: 43_392_000,
            times: [(350, 1050), (1050, 350), (350, 10_850)],
            order: Order::PulseFirst,
            head: NONE,
            switch: [syms(b"00"), syms(b"01")],
            buttons: [syms(b"11000000"), syms(b"00110000"), syms(b"00001100"), syms(b"00000011")],
            tail: syms(b"S"),
            frames: 4,
        };
        assert_eq!(read(&k, k.code(0b0000_0101, 2).unwrap(), 700), "0100010000000000000011000");
        assert_eq!(k.code(0, 0).unwrap().len(), 25);
    }
}
