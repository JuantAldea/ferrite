//! Radiosondes: while the sonde screen is open the UHF chip receives the chosen frequency in wide FM with its voice
//! filters off (the data set-up, as the APRS slot's: a sonde's signal reaches down to a few Hz) and its audio 12 dB
//! softer than stock's (`RxSetup::soft`), which goes to the decoder; the speaker stays off unless the monitor is latched;
//! the VHF chip sleeps; watch, scans, Battery Save's sleeps and the other decoders wait, as with ACARS. The relay never
//! moves (`Cause::Auto`): with the active slot on 18 to 64 MHz the UHF chip's antenna path is the relay's, and nothing is
//! heard until that slot moves.

use super::*;
use ferrite_core::sonde_sweep::{Peak, Sweep, PEAKS};

/// The sonde mode's own index in [`Radio::tuned`] (after ACARS's).
pub(super) const SONDE_TUNED: u8 = 8;

impl Radio {
    /// On (or retuned) at `f`, or off with 0: everything back as before (the next tick retunes the slots and the active
    /// slot's receive path). With `sweep` the chip, set up as for listening, goes over the band again and again
    /// ([`Sweep`]); the DSP task's decoder waits meanwhile: it runs above this task, and with it a point takes 8 ms, not
    /// 3.5.
    pub(super) async fn sonde_rx(&mut self, f: Freq10, sweep: bool) {
        if self.sonde_sweep.take().is_some() {
            self.tuned = [None; 2]; // the chip is on some point
        }
        if f == 0 {
            if self.sonde.take().is_some() {
                self.tuned = [None; 2];
                self.live.mode = ModeLive::Off;
                speaker(false);
                let a = self.slots[self.active as usize].freq;
                self.select_rx(a, Cause::Auto).await;
                log(b"sonde off", 0);
            }
            return;
        }
        if self.sonde.replace(f).is_none() {
            // Battery Save's receivers awake (the tick steps it as busy); watch and scans don't run
            let a = self.save.activity(now_ms());
            self.apply(a).await;
            self.tuned = [None; 2];
            speaker(false);
            log(b"sonde on, khz ", f / 100);
        }
        if self.path.keyed().is_none() {
            self.sonde_tune(f).await;
        }
        if sweep {
            self.sonde_sweep = Some((Sweep::new(), false));
            self.live.mode = ModeLive::SondeSweep { sweeps: 0, n: 0, peaks: [Peak::default(); PEAKS] };
        }
    }

    /// The sweep's turn: the level at the point the chip has been on for the wait, and on to the next.
    /// In slow flash (memory.x), as all of this file: once a point, 3 ms apart; the chip's writes it calls stay fast.
    fn sonde_point(&mut self, n: u8) {
        let Some((sweep, on)) = self.sonde_sweep.as_ref() else { return };
        let (point, on) = (sweep.point(), *on);
        let level = if on { self.chip(n).rssi() } else { 0 };
        let mut next = point;
        if let (true, Some((sweep, _))) = (on, self.sonde_sweep.as_mut()) {
            sweep.read(level);
            next = sweep.point();
            if next.is_none() {
                if let ModeLive::SondeSweep { sweeps, n, peaks } = &mut self.live.mode {
                    let all = sweep.peaks();
                    (*n, *peaks) = (all.len() as u8, [Peak::default(); PEAKS]);
                    peaks[..all.len()].copy_from_slice(all);
                    *sweeps = sweeps.wrapping_add(1).max(1); // (0: none yet)
                }
                *sweep = Sweep::new();
                next = sweep.point();
            }
        }
        if let Some(f) = next {
            let w = self.sqcal.rx_word(f); // CAL-12
            let bk = self.chip(n);
            bk.set_freq(w * 10);
            bk.rx_on();
        }
        if let Some((_, on)) = self.sonde_sweep.as_mut() {
            *on = true;
        }
    }

    /// A frame of ours about to go out on chip `n`: the `data` set-up is only flat from 250 Hz up and a sonde's signal needs
    /// a few Hz, so every AF filter is bypassed and the soft limiter off; the rest of the way to the air is undone in the
    /// samples (`sonde::Send::TX`). [`Radio::unkeyed`] puts them back.
    #[cfg(feature = "tx")]
    #[inline(never)] // in slow flash, not in the key-up: once a frame
    pub(super) fn sonde_flat(&mut self, n: u8) {
        self.tx.test_extra = Some((n, radio_chip::tx_test_extra(self.chip(n), true, 0, None)));
    }

    /// The chip for `f` on it, the other asleep; the receive path to it.
    async fn sonde_tune(&mut self, f: Freq10) {
        let n = Sel::rx(f).chip();
        self.tune_chip(n, Some((SONDE_TUNED, f))).await;
        self.tune_chip(n ^ 1, None).await;
        self.select_rx(f, Cause::Auto).await;
    }

    /// The tick while the sonde mode listens (instead of watch and scans), as ACARS's: keyed, the sequencer's checks;
    /// else the chip kept tuned and its audio always to the decoder.
    pub(super) async fn sonde_tick(&mut self) {
        let Some(f) = self.sonde else { return };
        let a = self.save.tick(now_ms(), true);
        self.apply(a).await;
        #[cfg(feature = "tx")]
        if self.path.keyed().is_some() {
            return self.tx_tick(now_ms() as u32).await;
        }
        let n = Sel::rx(f).chip();
        if let Some((_, on)) = self.sonde_sweep.as_mut().filter(|_| self.tuned[n as usize] != Some((SONDE_TUNED, f))) {
            *on = false; // set up anew first: whatever it reads now isn't the point's level
        }
        self.sonde_tune(f).await; // only what changed (back after an unkey, which cleared `tuned`)
        self.sonde_listen(n, f);
    }

    /// The tick's turn once the chip is tuned: the sweep's next point, or the level for the screen and the speaker.
    #[inline(never)] // in slow flash too, not in the tick
    fn sonde_listen(&mut self, n: u8, f: Freq10) {
        // not listening: no such chip, not on it, or the antenna's path is another's (the relay)
        if !self.has(n) || self.tuned[n as usize] != Some((SONDE_TUNED, f)) || self.path.rx_now() != Rx::Bk(Sel::rx(f)) {
            speaker(false);
            self.sonde_sweep = None;
            self.live.mode = ModeLive::Sonde { freq: 0, rssi: -127, open: false };
            return;
        }
        if self.sonde_sweep.is_some() {
            speaker(false);
            return self.sonde_point(n);
        }
        let bk = self.chip(n);
        let (rssi, st) = (bk.rssi_dbm(), bk.status());
        bk.af_out(AfOut::Normal);
        let monitored = self.monitor & !(self.user_mute | self.user_off) & 1 << self.active != 0;
        speaker(monitored && !self.muted);
        self.live.mode = ModeLive::Sonde { freq: f, rssi, open: st.squelch_open };
    }
}
