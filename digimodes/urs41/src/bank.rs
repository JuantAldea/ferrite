//! The receiver for audio that a radio has changed on the way.
//!
//! A sonde's bits reach from a few Hz to about 3 kHz. A radio's audio stage has coupling capacitors, which let a long
//! run of the same bit sag to nothing, and often a steep low-pass near 3 kHz; between them a bit smears over the next
//! ones and leaves a second, upside down, behind it. A short filter undoes both ([`Shape`]). How much there is to undo
//! differs from radio to radio, so a [`Bank`] has a [`Rx`] behind each of a few filters and gives the clearest of what
//! they read. That is work for as many receivers as it has filters, and the filter is the radio's, not the sonde's: once
//! one has proved the best, it listens alone for as long as it reads well.

use crate::receive::{Raw, Rx, TWIN_BITS};

/// A filter: for each of the last `T` samples, the oldest first, how much of it there is in the result, times 4096.
/// Without their signs they may add up to 65 535 at the most.
pub type Shape<const T: usize> = [i16; T];

/// Does nothing: its result is the newest sample.
pub const fn plain<const T: usize>() -> Shape<T> {
    let mut s = [0; T];
    s[T - 1] = 4096;
    s
}

/// For the 24 kHz audio of a handheld with a BK4829 (or its like) and coupling capacitors behind it, voice filters off:
/// none; for an RT-950 whose high-passes Ferrite's bench measured at 450 and 220 Hz; and for an RT-950 Pro's whole
/// answer, from its audio of ten frames whose bits were known (near three high-passes at 754, 183 and 183 Hz, and the
/// chip's wall above 3 kHz). Both still read with the parts 20% off. Made by `tools/rs41shape.py`. (A named static: only
/// those stay in Ferrite's fast flash.)
#[rustfmt::skip]
pub static HANDHELD: [Shape<31>; 3] = [
    plain(),
    [6537, -2967, -3287, -428, 1526, 674, -1339, -2553, -2462, -1291, 784, 2205, 1374, -1176, -3199, -2952, -395, 2044, 2274, 370, -2050, -2816, -1480, 913, 2258, 1189, -1848, -3509, -103, 5512, -3987],
    [-4659, 4709, 3374, -841, -2380, -951, 328, -158, -1305, -2775, -3199, -2376, -1625, -1277, -153, 1122, 711, -1311, -3233, -3339, -1125, 1408, 2209, 963, -1446, -3100, -2946, -403, 3113, 3610, -5353],
];

/// A frame less clear than this ([`Raw::blur`]) is no proof of its filter, and brings the others back: above it frames
/// start to have more wrong bytes than can be corrected (measured on an RT-950 Pro's audio, with noise added).
const CLEAR: f32 = 0.15;
/// One that gave the clearest of this many frames in a row, all of them clear, listens alone.
const SURE: u8 = 3;
/// And all listen again after this long without a frame: a sonde sends one a second.
const QUIET_S: u32 = 3;

/// `N` receivers of one signal, each hearing it through its own [`Shape`]. A frame that several read comes once, from
/// the one whose bits were the clearest. The one that keeps being that listens alone, until it reads worse or nothing.
pub struct Bank<const RING: usize, const N: usize, const T: usize> {
    shapes: &'static [Shape<T>; N],
    /// The last `T` samples, a ring, twice: from its oldest on they are in one piece.
    heard: [[i16; T]; 2],
    at: usize,
    arms: [Rx<RING>; N],
    /// The samples left to wait for a clearer reading of the frame in `best`.
    wait: u8,
    /// Which arm's, how long, received upside down.
    best: (u8, u16, bool),
    /// The arm that gave the last frame, and how many clear ones in a row by now, [`SURE`] at the most.
    winner: (u8, u8),
    /// Samples it still listens alone; 0 while all do.
    alone: u32,
}

impl<const RING: usize, const N: usize, const T: usize> Bank<RING, N, T> {
    /// Audio at `rate_hz` ([`Rx::new`]), a receiver for each of `shapes`.
    ///
    /// Written into `slot` where it lives: built by value it would be put together on the stack.
    pub fn init<'a>(slot: &'a mut core::mem::MaybeUninit<Self>, rate_hz: u32, shapes: &'static [Shape<T>; N]) -> &'a mut Self {
        use core::ptr::addr_of_mut;
        let p = slot.as_mut_ptr();
        // SAFETY: every field is written once below, the arms one by one, before `assume_init_mut`; each pointer is to
        // a field (or an element of one) of `slot`, which we hold exclusively.
        unsafe {
            addr_of_mut!((*p).shapes).write(shapes);
            let arms = addr_of_mut!((*p).arms).cast::<Rx<RING>>();
            for i in 0..N {
                arms.add(i).write(Rx::new(rate_hz));
            }
            addr_of_mut!((*p).heard).write([[0; T]; 2]);
            addr_of_mut!((*p).at).write(0);
            addr_of_mut!((*p).wait).write(0);
            addr_of_mut!((*p).best).write((0, 0, false));
            addr_of_mut!((*p).winner).write((0, 0));
            addr_of_mut!((*p).alone).write(0);
            slot.assume_init_mut()
        }
    }

    /// How many of the receivers are at work: all, or the one that has proved the best.
    pub fn listening(&self) -> usize {
        if self.alone > 0 {
            1
        } else {
            N
        }
    }

    /// `arm` gave a frame, this blurred: who listens from here on.
    fn settle(&mut self, arm: u8, blur: f32) {
        let (last, wins) = self.winner;
        let wins = match blur < CLEAR {
            true if arm == last => (wins + 1).min(SURE),
            true => 1,
            false => 0,
        };
        self.winner = (arm, wins);
        if wins < SURE {
            self.alone = 0;
            return;
        }
        if self.alone == 0 {
            // (what they were at would go on with later audio when they come back)
            self.arms.iter_mut().enumerate().filter(|(i, _)| *i != arm as usize).for_each(|(_, a)| a.pause());
        }
        self.alone = QUIET_S * crate::BAUD * self.arms[0].samples_a_bit() as u32;
    }

    /// Takes a block of samples of any length and calls `found` for each frame that ends in it.
    pub fn feed(&mut self, audio: &[i16], mut found: impl FnMut(Raw<'_>)) {
        for &x in audio {
            if self.wait > 0 {
                self.wait -= 1;
                if self.wait == 0 {
                    let (arm, size, inverted) = self.best;
                    self.arms.iter_mut().for_each(|a| a.drop_twin(size as usize));
                    let (bytes, blur) = self.arms[arm as usize].last(size as usize);
                    found(Raw { bytes, inverted, blur, arm });
                    self.settle(arm, blur);
                }
            }
            self.alone = self.alone.saturating_sub(1);
            self.heard.iter_mut().for_each(|h| h[self.at] = x);
            self.at = if self.at + 1 >= T { 0 } else { self.at + 1 };
            for (i, shape) in self.shapes.iter().enumerate() {
                if self.alone > 0 && i != self.winner.0 as usize {
                    continue;
                }
                let last = &self.heard.as_flattened()[self.at..][..T];
                // (65 535 times the loudest sample fits)
                let sum = shape.iter().zip(last).fold(0i32, |a, (&s, &x)| a.wrapping_add(s as i32 * x as i32));
                let rx = &mut self.arms[i];
                let Some((size, inverted)) = rx.sample((sum >> 12).clamp(-32768, 32767) as i16) else { continue };
                let blur = rx.last(size).1;
                let (arm, best, _) = self.best;
                if self.wait > 0 && self.arms[arm as usize].last(best as usize).1 <= blur {
                    continue;
                }
                if self.wait == 0 {
                    self.wait = (TWIN_BITS * self.arms[i].samples_a_bit()) as u8;
                }
                self.best = (i as u8, size as u16, inverted);
            }
        }
    }
}
