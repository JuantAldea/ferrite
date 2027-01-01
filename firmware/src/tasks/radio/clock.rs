//! The radio's clock measured from TETRA stations (MENU 0 9 9 4, `ferrite_core::tetra`): an exclusive mode like the
//! counter; watch, scans and Battery Save wait, the speaker stays off, and nothing is transmitted. It only tunes the UHF
//! chip and reads its level, on the 10 ms tick. The slots are never touched: off, the engines tune the chips again.
//!
//! It receives as the two ways it was tried on the radio: looking, as the band scope sweeps (wide FM, the frequency and
//! receive on again); measuring the edges, as a slot is tuned (narrow FM, whose filter makes them). The crystal trims are
//! in every word tuned (CAL-12), so what it finds is the error they leave.
//!
//! None of it is in a hurry, a reading every 10 ms: this file and `ferrite_core::tetra` run from the slow flash (memory.x
//! has this module's name), [`Slow`] keeping the two that wait out of their callers, which are fast.

#[cfg(feature = "bench")]
pub(super) mod gps;

use super::*;
use ferrite_core::tetra::{Do, Job, Run};

/// Rounds of the stations' edges: more don't make it better (reflections are the same in each).
const ROUNDS: u8 = 2;

pub(super) struct ClockRun {
    run: Run,
    /// The filter the chip is set up with; None before the first tune.
    pub(super) narrow: Option<bool>,
}

/// A future polled from a function of this module, never inlined into the one that waits for it.
struct Slow<F>(F);

impl<F: core::future::Future> core::future::Future for Slow<F> {
    type Output = F::Output;
    #[inline(never)]
    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
        // SAFETY: a plain projection to the only field, which is never moved out of the pinned wrapper.
        unsafe { self.map_unchecked_mut(|s| &mut s.0) }.poll(cx)
    }
}

impl Radio {
    /// [`Radio::clock_turn`], from the tick.
    pub(super) fn clock_tick(&mut self, now: u32) -> impl core::future::Future<Output = ()> + '_ {
        Slow(self.clock_turn(now))
    }

    /// [`Radio::clock_cmd`], from the UI's command.
    pub(super) fn clock(&mut self, job: Job) -> impl core::future::Future<Output = ()> + '_ {
        Slow(self.clock_cmd(job))
    }

    /// On (from the start, whatever ran) or off: the next tick tunes the chips.
    async fn clock_cmd(&mut self, job: Job) {
        self.tuned = [None; 2];
        if job != Job::Off {
            let a = self.save.activity(now_ms()); // Battery Save's receivers awake; the tick steps it as busy
            self.apply(a).await;
        }
        self.clock_set(job);
        speaker(false);
        log(b"clock check ", match job { Job::Off => 0, Job::Measure => 1, Job::Again(_) => 2 });
    }

    /// (its own frame: the run is some 900 bytes)
    #[inline(never)]
    fn clock_set(&mut self, job: Job) {
        self.clock = Run::job(ROUNDS, job, &self.clock_kept).map(|run| ClockRun { run, narrow: None });
        self.live.mode = if job == Job::Off { ModeLive::Off } else { ModeLive::Clock(job.shown()) };
    }

    /// The tick: the level read, and the next frequency once that one is done.
    async fn clock_turn(&mut self, now: u32) {
        let a = self.save.tick(now_ms(), true); // awake throughout, as tone search
        self.apply(a).await;
        let Some((f, narrow, full)) = self.clock_step(now) else { return };
        let n = Sel::rx(f).chip();
        if !narrow && !full {
            // the band scope's points (`scope_point`)
            let w = self.sqcal.rx_word(f, self.xtrim); // CAL-12
            let bk = self.chip(n);
            bk.set_freq(w * 10);
            bk.rx_on();
            return;
        }
        if full {
            self.tuned = [None; 2]; // the filter changes too
            self.tune_chip(n ^ 1, None).await;
        }
        self.tune_chip(n, Some((SCOPE_SLOT, f))).await; // (its filter: `tune_finish`)
        self.chip(n).af_out(AfOut::Mute);
        if full {
            self.select_rx(f, Cause::Auto).await; // never the relay (SAFE-20)
        }
    }

    /// What never waits: what to tune now, if anything: the frequency, narrow, and whether the chip is set up afresh.
    #[inline(never)]
    fn clock_step(&mut self, now: u32) -> Option<(Freq10, bool, bool)> {
        let raw = if self.has(1) { self.chip(1).rssi() } else { 0 }; // every band it looks at is the UHF chip's
        let c = self.clock.as_mut()?;
        let next = c.run.tick(now, raw);
        if next == Do::Wait {
            return None;
        }
        self.live.mode = ModeLive::Clock(c.run.shown());
        let Do::Tune { f, narrow } = next else {
            if let Some(k) = c.run.kept() {
                self.clock_kept = k; // to measure the same stations again once the trim is set
            }
            return None;
        };
        let full = c.narrow != Some(narrow);
        c.narrow = Some(narrow);
        Some((f, narrow, full))
    }
}
