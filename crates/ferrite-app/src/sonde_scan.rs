//! The scan for sondes that SIDE2 starts on their screen, as on the ACARS one: the Radio task sweeps 400 to 406 MHz and
//! says what stands out ([`ferrite_core::sonde_sweep`]); the scan listens on each, the highest first, and a frame read
//! puts the sonde in the list. After a round that had any it ends, on the strongest; else it goes on until it is stopped,
//! and then the screen is back on the frequency it was on.

use crate::chan::ChannelStore;
use crate::App;
use ferrite_core::freq::Freq10;
use ferrite_core::msg::{LiveAll, ModeLive, RadioCmd};
use ferrite_core::sonde::BAND;
use ferrite_core::sonde_sweep::{Peak, PEAKS};

/// Listening on a peak: a whole frame is always in this (one starts every second and takes 0.6 s), and so much again
/// after each frame that came but couldn't be read: a sonde it is.
const TRY_MS: u32 = 2_300;
/// But no longer in all.
const TRY_MAX_MS: u32 = 7_000;
/// The radio isn't on a frequency it was told this long ago: the next.
const TUNE_MAX_MS: u32 = 1_000;
/// A peak where no frame came (a steady carrier) is left out this long, s.
const PASS_S: u16 = 60;
const PASSED: usize = 8;

/// A peak in 4 bytes: its frequency in 5 kHz steps from the band's start, and how far over the noise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Spot {
    at: u16,
    over: u8,
}

impl Spot {
    const STEP: Freq10 = 500;

    fn of(p: Peak) -> Spot {
        Spot { at: (p.freq.saturating_sub(*BAND.start()) / Spot::STEP).min(1_200) as u16, over: p.over }
    }

    fn freq(self) -> Freq10 {
        *BAND.start() + self.at as Freq10 * Self::STEP
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The Radio task sweeps; the sweep it has finished isn't looked at yet.
    Sweep,
    /// On peak `i` since `at`; the rest from when the radio listens there.
    Try { i: u8, at: u32, heard: Option<Heard> },
}

/// What had been heard when listening on a peak began, and since when nothing has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Heard {
    read: u32,
    bad: u16,
    /// Since when it waits for a frame.
    mark: u32,
    came: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct SondeScan {
    step: Step,
    peaks: [Spot; PEAKS],
    n: u8,
    /// The strongest that gave a frame in this round.
    best: Spot,
    /// Peaks where none came ([`Spot::at`], and 1 more: 0 is none), and the second it was.
    passed: [(u16, u16); PASSED],
    next: u8,
    /// The screen's frequency before (0: none chosen).
    from: Freq10,
}

impl SondeScan {
    /// Sweeping, not listening.
    pub fn sweeping(&self) -> bool {
        self.step == Step::Sweep
    }

    /// A new round, over the peaks a sweep has found.
    fn round(&mut self, n: u8, peaks: [Peak; PEAKS]) {
        (self.n, self.best, self.peaks) = (n.min(PEAKS as u8), Spot::default(), peaks.map(Spot::of));
    }

    /// A turn on the peak listened on. True when it is done with: a frame was read there, and it may be the round's best;
    /// or none came for long enough, and with nothing damaged either it is left out for a while.
    ///
    /// `tuned`: the radio listens there. `read` and `bad`: the frames read on it so far, and those that couldn't be.
    fn tried(&mut self, now: u32, tuned: bool, read: u32, bad: u16) -> bool {
        let Step::Try { i, at, heard } = &mut self.step else { return false };
        let (peak, spent) = (self.peaks[*i as usize % PEAKS], now.wrapping_sub(*at));
        let Some(h) = heard else {
            if tuned {
                *heard = Some(Heard { read, bad, mark: now, came: false });
            }
            return !tuned && spent >= TUNE_MAX_MS;
        };
        if read != h.read {
            if peak.over > self.best.over {
                self.best = peak;
            }
            return true;
        }
        if bad != h.bad {
            (h.bad, h.mark, h.came) = (bad, now, true);
        }
        if now.wrapping_sub(h.mark) < TRY_MS && spent < TRY_MAX_MS {
            return false;
        }
        if !h.came {
            self.pass(peak, now);
        }
        true
    }

    /// Nothing came on `p`: left out from now on, for [`PASS_S`].
    fn pass(&mut self, p: Spot, now: u32) {
        let f = p.at + 1;
        let i = self.passed.iter().position(|p| p.0 == f).unwrap_or(self.next as usize % PASSED);
        self.next = self.next.wrapping_add((self.passed[i].0 != f) as u8);
        self.passed[i] = (f, (now / 1000) as u16);
    }

    /// The first peak from `i` on that isn't left out.
    fn from(&self, i: u8, now: u32) -> Option<u8> {
        let now = (now / 1000) as u16;
        let out = |f: u16| self.passed.iter().any(|p| p.0 != 0 && (p.0 - 1).abs_diff(f) <= 1 && now.wrapping_sub(p.1) < PASS_S);
        (i..self.n).find(|&i| !out(self.peaks[i as usize].at))
    }
}

impl App {
    /// SIDE2: a scan starts, or stops (back on the frequency the screen was on).
    pub(crate) fn sonde_scan_toggle(&mut self) {
        if self.radio.sonde_scan.is_some() {
            return self.sonde_scan_stop();
        }
        if self.sonde_deaf().is_some() || self.sonde_tx.busy() {
            return;
        }
        let (none, from) = (Spot::default(), self.radio.sonde);
        self.radio.sonde_scan = Some(SondeScan { step: Step::Sweep, peaks: [none; PEAKS], n: 0, best: none, passed: [(0, 0); PASSED], next: 0, from });
        self.sonde_sweep();
    }

    /// The scan ends without a sonde: whatever needs the screen's own frequency (typing one, ◀▶, sending) comes after.
    pub(crate) fn sonde_scan_stop(&mut self) {
        if let Some(s) = self.radio.sonde_scan.take() {
            self.radio.sonde = s.from;
            self.radio.sonde_sent = 0; // (it may be the one last sent, and the radio sweeps)
        }
    }

    /// The Radio task sweeps, from now until a frequency is sent.
    fn sonde_sweep(&mut self) {
        if self.radio.mode == crate::screens::activity::Mode::Sonde {
            self.radio.sonde_sent = 0;
            self.radio.lease_at = self.now;
            self.out.push(RadioCmd::SondeSweep);
        }
    }

    /// One turn of a scan. It ends with the sonde mode.
    pub(crate) fn sonde_scan_tick(&mut self, live: &LiveAll, st: &impl ChannelStore) {
        let Some(mut s) = self.radio.sonde_scan else { return };
        let now = self.now;
        if self.sonde_deaf().is_some() || self.sonde_tx.busy() {
            return self.sonde_scan_stop();
        }
        let next = match s.step {
            Step::Sweep => {
                let ModeLive::SondeSweep { sweeps: 1.., n, peaks } = live.mode else { return };
                s.round(n, peaks);
                let first = s.from(0, now);
                if first.is_none() {
                    return; // (nothing new: the radio goes on sweeping by itself)
                }
                first
            }
            Step::Try { i, .. } => {
                let (log, f) = (st.data().sonde(), s.peaks[i as usize % PEAKS].freq());
                let (read, bad) = (log.map_or(0, |l| l.frames_on(f)), log.map_or(0, |l| l.bad()));
                if !s.tried(now, self.sonde_decoding(live), read, bad) {
                    self.radio.sonde_scan = Some(s);
                    return;
                }
                s.from(i + 1, now)
            }
        };
        self.sonde_scan_on(s, next);
    }

    /// On to peak `next`. After a round's last one the scan ends on the strongest that gave a frame; with none, the radio
    /// sweeps again.
    fn sonde_scan_on(&mut self, mut s: SondeScan, next: Option<u8>) {
        match next {
            Some(i) => {
                s.step = Step::Try { i, at: self.now, heard: None };
                self.radio.sonde = s.peaks[i as usize].freq();
            }
            None if s.best.over != 0 => {
                self.radio.sonde = s.best.freq();
                self.radio.sonde_scan = None;
                return;
            }
            None => {
                s.step = Step::Sweep;
                self.sonde_sweep();
            }
        }
        self.radio.sonde_scan = Some(s);
    }
}
