//! The sonde screen's side of the UI task, beside ACARS's: the DSP task's decoder slot is the RS41 receiver's while the
//! Radio task listens for sondes ([`ferrite_app::App::sonde_decoding`], [`DspCmd::Sonde`]). Each frame it hears waits in
//! a row of [`ROW_RING`], named on [`SONDE_RX`]; it is corrected and read here, which takes a millisecond or two.
//!
//! Sending is the App's ([`App::sonde_tx_step`]): here its frames only go to the DSP task, as SSTV's pictures do.

use super::dsp::{ToSend, SONDE_RX, SSTV_DONE, SSTV_STOP, SSTV_TX};
use crate::chan::DSP;
use crate::store::Store;
use core::sync::atomic::Ordering::Relaxed;
use ferrite_app::sonde_tx::Do;
use ferrite_app::App;
use ferrite_core::msg::{DspCmd, LiveAll};
use ferrite_core::sonde::FRAME_MAX;
use ferrite_core::sstv::ROW_RING;

pub struct Sonde {
    /// What the DSP task was last told (None: not yet).
    on: Option<bool>,
}

impl Sonde {
    pub const fn new() -> Self {
        Sonde { on: None }
    }

    /// Whether the next turn has anything to do.
    pub fn due(&self, app: &App, live: &LiveAll) -> bool {
        self.on != Some(app.sonde_decoding(live)) || !SONDE_RX.is_empty() || app.sonde_tx.busy()
    }

    /// One turn of the UI task's loop.
    #[inline(never)] // the frame (518 B) in its own stack frame, not the UI task's (SAFE-8.3)
    pub fn poll(&mut self, app: &mut App, store: &Store, live: &LiveAll) {
        let want = app.sonde_decoding(live);
        if self.on != Some(want) && DSP.try_send(DspCmd::Sonde(want)).is_ok() {
            self.on = Some(want);
        }
        while let Ok((row, len)) = SONDE_RX.try_receive() {
            let mut raw = [0u8; FRAME_MAX];
            let raw = &mut raw[..(len as usize).min(FRAME_MAX)];
            let read = ROW_RING.bytes(row, |b| raw.copy_from_slice(&b[..raw.len()]));
            ROW_RING.free(row);
            if read.is_some() {
                app.sonde_heard(store, raw);
            }
        }
        if app.sonde_tx.busy() {
            // (only a frame's end: a picture's is SSTV's to take, and ours waits while one goes out)
            let done = app.sonde_tx.out() && SSTV_DONE.try_take().is_some();
            match app.sonde_tx_step(store, live, done) {
                Do::Nothing => {}
                Do::Play(f) => {
                    SSTV_DONE.reset(); // an earlier frame's late end isn't this one's
                    SSTV_TX.signal(ToSend::Sonde(f));
                }
                Do::Stop => SSTV_STOP.store(true, Relaxed),
            }
        }
    }
}
