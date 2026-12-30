//! Sending radiosonde frames of our own (the sonde screen's Send page, MENU 0 4 9 then #): one for a press of PTT, one a
//! second while it is held, each a data key-up of its own on the screen's frequency at the active slot's power.
//!
//! The callsign is the serial. Our position goes out only once it is switched on (OK), and that is forgotten at power
//! off, as is the newest sondes' way to say it all (#), for trying receivers with.
//! Nothing here keys by itself: PTT let go, BACK, another screen and the timeout (0 8 1) all end it.
//!
//! The UI task calls [`App::sonde_tx_step`] every turn meanwhile and does what it says with the DSP task.

use crate::chan::ChannelStore;
use crate::data::Fix;
use crate::screens::{transmit, Screen};
use crate::App;
use ferrite_core::msg::LiveAll;
use ferrite_core::sonde::{tx_check, Send, BAND, TX_SLOT};
use ferrite_core::txplan::Refusal;
use urs41::{Lla, Motion};

/// From one frame's start to the next's, as a sonde's.
const EVERY_MS: u32 = 1_000;
/// How long a key-up may take before it counts as refused; and how long a short press waits for its turn.
const KEY_WAIT_MS: u32 = 3_000;
/// A frame takes 0.7 s, its carrier first. A DSP task that never answers unkeys anyway.
const PLAY_WAIT_MS: u32 = 2_000;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Step {
    #[default]
    Idle,
    /// Asked the Radio task to key, at this time.
    Keying(u32),
    /// The DSP task has the frame, since this time.
    Playing(u32),
}

/// What the UI task is to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Nothing,
    /// The radio is keyed: this frame out of the DAC.
    Play(Send),
    /// The frame going out ends here.
    Stop,
}

#[derive(Default)]
pub struct SondeTx {
    step: Step,
    /// PTT is down.
    held: bool,
    /// A press whose first frame hasn't gone yet: a short one sends one all the same.
    due: bool,
    /// The frame under way is to end, not only be the last.
    stop: bool,
    /// When PTT went down, and when the next frame may start.
    t0: u32,
    next: u32,
    /// The Radio task's refusals counted before the key-up (TX-50).
    refusals: u8,
    /// Frames sent since power-on: the last one's number.
    pub sent: u16,
    /// Our position goes in the frames.
    pub place: bool,
    /// They say it in the newest sondes' blocks.
    pub newer: bool,
    /// Why the last press sent nothing, until the next.
    pub refused: Option<Refusal>,
}

impl SondeTx {
    /// A frame keys up or goes out: the sonde mode stays on through it.
    pub fn out(&self) -> bool {
        self.step != Step::Idle
    }

    /// The number of the frame going out, or of the last one.
    pub(crate) fn number(&self) -> u16 {
        self.sent.wrapping_add(matches!(self.step, Step::Keying(_)) as u16)
    }

    /// PTT is held, or a frame is on its way.
    pub fn busy(&self) -> bool {
        self.held || self.due || self.out()
    }
}

impl App {
    /// The serial our frames carry: the callsign without its SSID. None when there is none or it can't be one.
    pub(crate) fn sonde_serial(&self) -> Option<[u8; 8]> {
        urs41::serial_from_callsign(self.set.callsign.as_bytes().split(|&c| c == b'-').next()?)
    }

    /// Why a frame can't be sent now. What only the Radio task knows (the calibration, a transmitter too hot) comes at
    /// the key-up; another transmission under way only makes ours wait.
    pub(crate) fn sonde_refusal(&self) -> Option<Refusal> {
        if !self.radio.tx_built {
            Some(Refusal::RxOnlyBuild)
        } else if self.radio.batt_cut {
            Some(Refusal::Battery)
        } else if !ferrite_core::model::CABLE_KEYS && self.cable_link && !self.dry_tx() {
            Some(Refusal::Cable) // TX-52
        } else if let Err(r) = tx_check(self.sonde_freq(), self.set.tx_region(), self.set.extend_tx) {
            Some(r)
        } else if ferrite_core::path::Sel::rx(self.tuned_freq(self.active)).relay() {
            Some(Refusal::RelayMismatch) // the relay is the active slot's
        } else if self.sonde_serial().is_none() {
            Some(Refusal::NoCallsign)
        } else {
            None
        }
    }

    /// A refusal as the Send page and the toast say it: the reason, and what to do about it.
    pub(crate) fn sonde_why(&self, r: Refusal) -> (&'static str, &'static str) {
        match r {
            Refusal::OutOfBand if BAND.contains(&self.sonde_freq()) => ("needs Extend TX", "MENU 0 8 8 4"),
            Refusal::OutOfBand => ("outside your bands", "tune another"),
            Refusal::Emergency => ("distress frequency", "tune below 405.975"),
            Refusal::RelayMismatch => ("the slot is on HF", "tune it above 64 MHz"),
            Refusal::NoCallsign if self.set.callsign.as_bytes().is_empty() => ("no callsign set", "MENU 0 8 6 1"),
            Refusal::NoCallsign => ("callsign not usable", "3-8 letters, digits"),
            Refusal::RxOnlyBuild => ("receive-only build", "flash a TX build"),
            Refusal::Cable => ("cable connected", "disconnect Console"),
            _ => (transmit::short(r), "try again later"),
        }
    }

    /// PTT on the sonde screen.
    pub(crate) fn sonde_ptt(&mut self, down: bool) {
        if !down {
            self.sonde_tx.held = false;
            return;
        }
        // (safety) the quick menu's PTTs never key (HOME-17), nor do a remote's keys (LINK-19)
        if self.sonde_tx.held || self.qmenu.is_some() || self.remote_tx_refused() {
            return;
        }
        if let Some(r) = self.sonde_refusal() {
            return self.sonde_refused(r);
        }
        let now = self.now;
        let tx = &mut self.sonde_tx;
        (tx.held, tx.due, tx.t0, tx.refused) = (true, true, now, None);
        if tx.next.wrapping_sub(now) > EVERY_MS {
            tx.next = now; // the last frame's second is over
        }
    }

    /// No more frames, and the one going out ends now: BACK, or the screen is gone.
    pub(crate) fn sonde_stop(&mut self) {
        let tx = &mut self.sonde_tx;
        (tx.held, tx.due) = (false, false);
        tx.stop |= tx.out();
    }

    fn sonde_refused(&mut self, r: Refusal) {
        let tx = &mut self.sonde_tx;
        (tx.held, tx.due, tx.refused) = (false, false, Some(r));
        self.beep_refused(); // SND-4
        transmit::not_sent(self, b"Sonde", self.sonde_why(r).0.as_bytes());
    }

    /// The position our frames carry: only while that is switched on. As a beacon's: the radio's own fix or the fixed
    /// position, the phone's only when it is to be sent (LINK-72.1).
    pub(crate) fn sonde_place(&self, st: &impl ChannelStore) -> Option<Fix> {
        st.data().fix().filter(|f| self.sonde_tx.place && (!f.phone || f.phone_send))
    }

    fn sonde_frame(&self, st: &impl ChannelStore) -> Option<Send> {
        let place = self.sonde_place(st).map(|f| {
            let at = Lla { lat_e7: f.pos.lat, lon_e7: f.pos.lon, alt_m: if f.three_d { f.alt_m } else { 0 } };
            let moving = Motion { speed_cm_s: f.speed_kmh as u32 * 250 / 9, course: f.heading, climb_cm_s: 0 };
            (at, moving, f.used.max(4)) // under four satellites a receiver takes it for no fix: a fixed position has none
        });
        Some(Send { serial: self.sonde_serial()?, number: self.sonde_tx.sent, utc: self.sat_now(), place, newer: self.sonde_tx.newer })
    }

    /// One turn, while [`SondeTx::busy`]. `done`: the DSP task says the frame ended.
    pub fn sonde_tx_step(&mut self, st: &impl ChannelStore, live: &LiveAll, done: bool) -> Do {
        let now = self.now;
        if !matches!(self.screen, Screen::Sonde(_)) {
            self.sonde_stop();
        }
        let tx = &mut self.sonde_tx;
        let refused = transmit::data_refused(&live.tx, tx.refusals);
        match tx.step {
            Step::Idle => self.sonde_next(live),
            Step::Keying(_) if !tx.stop && live.tx.keyed && live.tx.slot == TX_SLOT => {
                tx.step = Step::Playing(now);
                tx.sent = tx.sent.wrapping_add(1);
                match self.sonde_frame(st) {
                    Some(f) => return Do::Play(f),
                    None => self.sonde_unkey(None), // the callsign went meanwhile
                }
            }
            Step::Keying(at) => {
                if tx.stop || refused.is_some() || now.wrapping_sub(at) > KEY_WAIT_MS {
                    self.sonde_unkey(refused);
                }
            }
            Step::Playing(at) => {
                let late = now.wrapping_sub(at) > PLAY_WAIT_MS;
                if done || late {
                    self.sonde_unkey(refused);
                }
                // unkeyed by the Radio task (the battery, the duty limit): the frame ends too
                if !done && (late || self.sonde_tx.stop || !live.tx.keyed) {
                    return Do::Stop;
                }
            }
        }
        Do::Nothing
    }

    /// Unkeyed after a frame, or after a key-up that came to nothing.
    fn sonde_unkey(&mut self, refused: Option<Refusal>) {
        self.sonde_tx.step = Step::Idle;
        transmit::data_unkey(self, TX_SLOT);
        if let Some(r) = refused.filter(|_| !self.sonde_tx.stop) {
            self.sonde_refused(r);
        }
        self.sonde_tx.stop = false;
    }

    /// The next frame's key-up, when PTT asks for one and its second has come.
    fn sonde_next(&mut self, live: &LiveAll) {
        let now = self.now;
        let tx = &mut self.sonde_tx;
        if !tx.held && !tx.due {
            return;
        }
        let limit = if tx.held { self.set.tx_timeout_s() * 1_000 } else { KEY_WAIT_MS };
        if now.wrapping_sub(tx.t0) >= limit {
            if core::mem::take(&mut tx.held) {
                self.show_toast(b"TX timeout", b"release PTT", false); // TX-30
                self.timeout_beep = now.wrapping_add(400).max(1);
            }
            self.sonde_tx.due = false;
            return;
        }
        // not yet: the next second, an APRS frame under way (ours after it), or the last unkey not reported so far
        if (1..=EVERY_MS).contains(&tx.next.wrapping_sub(now)) || self.tx_busy() || live.tx.keyed {
            return;
        }
        if let Some(r) = self.sonde_refusal() {
            return self.sonde_refused(r); // the callsign, the region or the frequency changed meanwhile
        }
        let tx = &mut self.sonde_tx;
        let start = if now.wrapping_sub(tx.next) < EVERY_MS { tx.next } else { now };
        (tx.next, tx.due, tx.refusals, tx.step) = (start.wrapping_add(EVERY_MS), false, live.tx.refusals, Step::Keying(now));
        let power = self.slot(self.active).cfg().power;
        transmit::key_data(self, TX_SLOT, self.sonde_freq(), power);
    }
}
