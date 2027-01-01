//! The clock measured against GPS (`ferrite_core::gpsclock`), the Radio task's part: the UHF chip stays on one frequency with
//! its own tone on PA2 (REG_47's route 2) in place of what it receives. The DSP task times the tone by the MCU's clock, and
//! the GPS task the rest.
//!
//! - **Nobody hears it:** the speaker is off, and the tone at the lowest volume (REG_48) in case some gets past.
//! - **Never transmitted:** a key-up's set-up turns the generator off (TX-49.1), and [`Radio::clock_tone_key`] once more,
//!   leaving it so.
//! - **The bench's `gps rate`** uses the tone too, by the chip receiving the active slot ([`Radio::clock_tone_bench`]).
//!   Meanwhile that slot alone is watched, Battery Save keeps awake and the speaker is off.
//!
//! In the slow flash by this module's name (memory.x); what the fast code asks at every tick is inlined there.

use super::super::*;
use ferrite_core::gpsclock::chip::{GAIN, QUIET, WORD};
use ferrite_core::gpsclock::Shown;

/// Where the chip is meanwhile: nothing it hears there gets through.
const PARK: Freq10 = ferrite_core::freq::mhz(435);
/// How often the generator's registers are looked at: DTMF's and the modem's set-ups write them too.
const TONE_LOOK_MS: u32 = 500;

/// The chip whose tone is on, its REG_70 and REG_71 before, and when they were last looked at.
#[derive(Clone, Copy)]
pub(in crate::tasks::radio) struct Tone {
    chip: u8,
    was: [u16; 2],
    at: u32,
}

impl Radio {
    /// The clock is being measured against GPS.
    #[inline(always)]
    pub(in crate::tasks::radio) fn clock_gps_on(&self) -> bool {
        self.clock.as_ref().is_some_and(|c| c.gps())
    }

    /// The tick against GPS: the chip kept where it is with its tone on PA2, and what the GPS task reports.
    pub(super) async fn clock_gps(&mut self, now: u32) {
        if self.path.keyed().is_some() {
            return; // (the mode ends before a key-up: this is for one that doesn't ask)
        }
        let n = Sel::rx(PARK).chip();
        self.tune_chip(n ^ 1, None).await;
        self.tune_chip(n, Some((SCOPE_SLOT, PARK))).await; // only what changed
        if self.has(n) && self.tuned[n as usize] == Some((SCOPE_SLOT, PARK)) {
            self.clock_tone_on(n, now); // (quiet before it has the way out)
            self.chip(n).af_out(AfOut::Tone);
        }
        if let Some(s) = crate::chan::GPS_CLOCK_SHOWN.try_take() {
            self.live.mode = self.clock_gps_shown(s);
        }
    }

    /// The GPS task's report with the factory's trim, which it doesn't know.
    pub(super) fn clock_gps_shown(&self, mut s: Shown) -> ModeLive {
        s.factory = self.sqcal.trim();
        ModeLive::ClockGps(s)
    }

    /// Every tick, in any mode: the DSP task told whether to time the tone, when that changes.
    #[inline(always)]
    pub(in crate::tasks::radio) fn clock_tone_tell(&mut self) {
        #[cfg(feature = "bench")]
        let bench = self.clock.is_none() && crate::hal::gpsstamp::on();
        #[cfg(not(feature = "bench"))]
        let bench = false;
        let on = bench || self.clock_gps_on();
        if on != self.clock_sent {
            self.clock_tell(on);
        }
    }

    /// (again at the next tick if it has no room for it now)
    #[inline(never)]
    fn clock_tell(&mut self, on: bool) {
        if crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Clock(on)).is_ok() {
            self.clock_sent = on;
        }
    }

    /// `gps rate`, each receive tick: the tone on while the test is, off after it. The chip whose tone PA2 has, if any.
    /// Only on FM, where it was seen to work; on an AM or HF slot nothing is timed.
    #[cfg(feature = "bench")]
    #[inline(never)]
    pub(in crate::tasks::radio) fn clock_tone_bench(&mut self, now: u32) -> Option<u8> {
        let (on, a) = (crate::hal::gpsstamp::on() && self.si.mode().is_none(), self.active);
        let want = (0..2u8).find(|&n| on && !self.slots[a as usize].am && self.tuned[n as usize].is_some_and(|(s, _)| s == a));
        match want {
            Some(n) => self.clock_tone_on(n, now),
            None => self.clock_tone_off(),
        }
        want
    }

    /// Chip `n`'s generator on at the lowest volume, or looked at again: the generator's registers before are kept for
    /// [`Radio::clock_tone_off`].
    fn clock_tone_on(&mut self, n: u8, now: u32) {
        use bk4829::reg::{AF_GAIN, TONE, TONE1_FREQ};
        let was = match self.clock_tone {
            Some(t) if t.chip == n => {
                if now.wrapping_sub(t.at) < TONE_LOOK_MS {
                    return;
                }
                Some(t.was)
            }
            _ => {
                self.clock_tone_off();
                None
            }
        };
        let bk = self.chip(n);
        // first: a receive set-up put it back up, and the tone mustn't start loud
        bk.write(AF_GAIN, bk4829::AF_GAIN_RX & !QUIET);
        let is = [bk.read(TONE), bk.read(TONE1_FREQ)];
        if is != [GAIN, WORD] {
            bk.write(TONE1_FREQ, WORD);
            bk.write(TONE, GAIN);
        }
        self.clock_tone = Some(Tone { chip: n, was: was.unwrap_or(is), at: now });
    }

    /// The generator as it was: the timing over, or its chip on something else.
    pub(super) fn clock_tone_off(&mut self) {
        if let Some(Tone { chip, was: [gain, word], .. }) = self.clock_tone.take() {
            self.clock_tone_end(chip, gain, Some(word));
        }
    }

    /// The generator's registers and, after them, the volume received audio has: a light retune (SQL-18.10) wouldn't put
    /// it back. A chip without its supply isn't written: it starts afresh with its own. One let go of but kept receiving
    /// (BCR-23.1) is.
    fn clock_tone_end(&mut self, n: u8, gain: u16, word: Option<u16>) {
        if self.tuned[n as usize].is_some() || self.rx_kept & 1 << n != 0 {
            let bk = self.chip(n);
            bk.write(bk4829::reg::TONE, gain);
            if let Some(w) = word {
                bk.write(bk4829::reg::TONE1_FREQ, w);
            }
            bk.af_gain_rx();
        }
    }

    /// A key-up about to begin, its chip set up: the generator off, and the volume back for when it receives again. Not
    /// [`Radio::clock_tone_off`]: what REG_70 held before may be DTMF detection's, which has the generator on.
    #[cfg(feature = "tx")]
    #[inline(never)]
    pub(in crate::tasks::radio) fn clock_tone_key(&mut self) {
        if let Some(t) = self.clock_tone.take() {
            self.clock_tone_end(t.chip, 0, None);
        }
    }
}
