//! A fixed-code remote's frame (`ferrite_core::ook`), sent by switching the keyed carrier on and off: a remote's button
//! (MENU 0 2 7, [`Radio::remote_code`]), and `ook`, a bench test, at a PTT. A key-up sends the packets set for the remote,
//! or goes on until PTT is let go when that is 0; the bench test sends one.
//!
//! The key-up is a data one at the remote's power (the bench test's at Low), whatever the slot's level: with `chip` the
//! RF chip's drive comes and goes under the PA's bias, and at High a drive that dropped out like that has shut a radio
//! off (ferrite#354), so above Low it is `pa` (`ferrite_core::remotes::how`). Dry TX holds
//! the PA drive at 0 as always; `chip` still switches the little that leaks past the PA then, `pa` nothing.
//!
//! Timing: TMR5's interrupt (as `afsk-bk`'s, which never plays at the same time) makes each change itself, one REG_30
//! write (about 75 us, the same every time) or one DAC write. Pulses are 0.3 ms and up, and the Radio task's own wake
//! can be late by that much when the DSP task runs. The bus is the Radio task's alone, so the task waits here, touching
//! no chip, until the last packet is out ([`Radio::ook_run`]). It takes no command meanwhile: the UI ends a run through
//! `chan::CODE_ON`, and the sequencer's limits (the time, the duty, the battery) are looked at here.
//!
//! In builds with the `remotes` feature, and bench builds for the test; the others have `ook_none.rs`.
//!
//! The interrupt and what it calls run from the fast flash, the rest from the slow one (memory.x).
use super::*;
use bk4829::reg;
use core::cell::RefCell;
use critical_section::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::signal::Signal;
use ferrite_core::ook::{Code, Edges, How, Order};
#[cfg(feature = "bench")]
use ferrite_core::ook::{Ask, Report};

/// TMR5's priority, as `afskbk`'s: above every executor.
const PRIO: u8 = 4;
/// About how long the bench test's packet lasts.
#[cfg(feature = "bench")]
const RUN_US: u32 = 200_000;
/// From the start of a run to its first symbol: the timer set up, and the chip's output stage off for a moment.
const LEAD_US: u32 = 3_000;
/// While a run goes out: how often its end is asked about, and the sequencer's limits.
const LOOK_MS: u64 = 20;
const LIMITS_MS: u64 = 100;
/// The packets of a run sent until it is ended: hours, far past the sequencer's timeout.
const HOLD: u32 = 1 << 20;

/// What the interrupt switches.
#[derive(Clone)]
enum Switch {
    Chip(Wire, Out),
    /// The PA drive's level while on.
    Pa(u8),
}

impl Switch {
    fn set(&mut self, on: bool) {
        match self {
            Switch::Chip(wire, cs) => wire.write(cs, reg::POWER, bk4829::tx::power_keyed(on)),
            Switch::Pa(level) => crate::hal::pa::key(if on { *level } else { 0 }),
        }
    }
}

/// A run going out: the changes to come, the count at tick 0, what to switch, and the change armed now (None: the end).
struct Run {
    edges: Edges,
    t0: u16,
    sw: Switch,
    next: Option<bool>,
}

static RUN: Mutex<RefCell<Option<Run>>> = Mutex::new(RefCell::new(None));
/// The last frame's gap is over.
static DONE: Signal<M, ()> = Signal::new();

/// TMR5's interrupt, if a run is on (false: the timer is `afsk-bk`'s): the change due made, the next one armed.
pub fn on_interrupt() -> bool {
    let act = critical_section::with(|cs| {
        let mut g = RUN.borrow_ref_mut(cs);
        let r = g.as_mut()?; // not ours
        crate::hal::edge::ack();
        let Some(on) = r.next else { return Some((None, true)) };
        r.next = match r.edges.next() {
            Some((at, on)) => {
                crate::hal::edge::arm(r.t0.wrapping_add(at as u16));
                Some(on)
            }
            None => None,
        };
        Some((Some((r.sw.clone(), on)), r.next.is_none()))
    });
    let Some((change, last)) = act else { return false };
    // outside the critical section: the write is about 75 us
    if let Some((mut sw, on)) = change {
        sw.set(on);
    }
    // the last change is the end of the last frame, the carrier off
    if last {
        DONE.signal(());
    }
    true
}

/// A run of `frames` started, the carrier off until its first pulse: the interrupt makes every change from here on.
fn ook_start(sw: &mut Switch, code: Code, frames: u32) {
    sw.set(false);
    DONE.reset();
    let hz = crate::hal::edge::TICK_HZ;
    let t0 = crate::hal::edge::start(PRIO).wrapping_add((LEAD_US as u64 * hz as u64 / 1_000_000) as u16);
    // tick 0 starts the first symbol, with its pulse or its gap; `edges` gives the changes after it
    let first = code.order() == Order::PulseFirst;
    critical_section::with(|cs| *RUN.borrow_ref_mut(cs) = Some(Run { edges: Edges::new(code, hz, frames), t0, sw: sw.clone(), next: Some(first) }));
    crate::hal::edge::arm(t0);
}

/// The run over, however it ended: the timer stopped, the carrier off.
fn ook_off(sw: &mut Switch) {
    crate::hal::edge::stop();
    critical_section::with(|cs| *RUN.borrow_ref_mut(cs) = None);
    sw.set(false);
}

/// One poll of `f`, never built into its caller's: the compiler otherwise merges an async step into the one that waits for
/// it, here [`Radio::cmd`]'s, which is fast. On its own, memory.x puts it in slow flash by the name of `f`.
#[cfg(feature = "remotes")]
#[inline(never)]
pub(super) fn apart<F: core::future::Future>(f: core::pin::Pin<&mut F>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
    f.poll(cx)
}

/// The code the next key-up sends, and what has been sent.
#[derive(Clone, Copy, Default)]
pub(super) struct OokState {
    code: Option<Code>,
    /// Frames in a packet.
    frames: u8,
    /// Packets a key-up sends; 0: until `chan::CODE_ON` ends it.
    packets: u8,
    /// The key-up's power (0 Low, 1 Mid, 2 High).
    power: u8,
    /// A remote's (MENU 0 2 7), not the bench test's.
    remote: bool,
    /// The key-up being made is for it, not one with data of its own.
    armed: bool,
    /// Keyed, its packet not sent yet.
    due: bool,
    sent: u32,
    /// The chip sending now.
    chip: Option<u8>,
}

/// A remote's run goes on: its PTT held, its page open (`App::code_on`).
#[cfg(feature = "remotes")]
fn goes_on() -> bool {
    crate::chan::CODE_ON.load(core::sync::atomic::Ordering::SeqCst)
}
/// The bench test's alone: one packet, never cut.
#[cfg(not(feature = "remotes"))]
fn goes_on() -> bool {
    true
}

impl Radio {
    /// The key-up is a remote's: on the remote's frequency, nothing of the slot's.
    pub(super) fn ook_remote(&self) -> bool {
        self.ook.remote
    }

    /// A remote's button (MENU 0 2 7): keyed at `power`, its packets, unkeyed, all here, so PTT held longer sends no more
    /// (0 packets: until it is let go). The plan (`TxPlan`) came just before.
    #[cfg(feature = "remotes")]
    pub(super) async fn remote_code(&mut self, slot: u8, kind: u8, button: u8, power: u8, packets: u8, switches: [u8; 2]) {
        let [a, b] = switches;
        let power = power.min(2);
        if self.path.keyed().is_some() {
            return self.refuse(slot, Refusal::InProgress);
        }
        // (never on a radio that only runs dry: its chips don't leave receive, `ferrite_radio::dry`)
        let made = ferrite_core::remotes::kind(kind).filter(|_| !ferrite_radio::dry::ON).and_then(|k| Some((k.code(u32::from_le_bytes([a, b, 0, 0]), button)?, k.frames)));
        let Some((mut code, frames)) = made else { return self.refuse(slot, Refusal::Locked) };
        code.how = ferrite_core::remotes::how(power, crate::chan::DRY_TX.load(core::sync::atomic::Ordering::SeqCst));
        let armed = core::mem::replace(&mut self.ook, OokState { code: Some(code), frames, packets, power, remote: true, ..OokState::default() });
        self.transmit(slot, true, None).await; // refused: it has said so
        if self.path.keyed().is_some() {
            self.publish(); // keyed, for the UI: the main loop's comes after the run
            self.ook_run().await;
            let (sent, cut) = (self.ook.sent != 0, self.path.keyed().is_none()); // cut: the sequencer has said why
            self.transmit(slot, false, None).await;
            if sent {
                self.live.tx.codes_sent = self.live.tx.codes_sent.wrapping_add(1);
            } else if !cut {
                self.refuse(slot, Refusal::Locked);
            }
        }
        self.ook = armed; // the bench test's, if one was
    }

    #[cfg(feature = "bench")]
    pub(super) fn ook_ask(&mut self, a: Ask) -> DebugAns {
        match a {
            Ask::Show => {}
            _ if self.path.keyed().is_some() => return DebugAns::Refused("transmitting: try again after the unkey"),
            // never on a radio that only runs dry: its chips don't leave receive (`ferrite_radio::dry`)
            Ask::Set(_) if ferrite_radio::dry::ON => return DebugAns::Refused("this radio's transmit is dry only"),
            Ask::Set(c) => {
                self.tx.test = None; // one test signal per key-up: the last armed
                self.ook = OokState { code: Some(c), frames: (RUN_US / c.frame_us().max(1)).clamp(1, 32) as u8, packets: 1, ..OokState::default() };
            }
            Ask::Off => self.ook = OokState::default(),
        }
        DebugAns::Ook(Report { code: self.ook.code, sent: self.ook.sent })
    }

    /// A key-up begins, `data` its power level if it has data to send. Without, one that sends the code is a data key-up
    /// too, at the code's power.
    pub(super) fn ook_arm(&mut self, data: Option<u8>) -> Option<u8> {
        self.ook.armed = data.is_none() && self.ook.code.is_some();
        if self.ook.armed { Some(self.ook.power) } else { data }
    }

    /// Keyed on chip `n`: if to send the code, the microphone off, nothing modulating the carrier.
    pub(super) fn ook_key_up(&mut self, n: u8) {
        if !self.ook.armed {
            return;
        }
        radio_chip::keyed_quiet(self.chip(n));
        (self.ook.chip, self.ook.due) = (Some(n), true);
        log(b"ook on chip ", n as u32);
    }

    /// Keyed: the packets, once, waited out here with the bus left alone. The carrier stays off after them. The
    /// sequencer may unkey meanwhile, as in [`Radio::tx_tick`].
    pub(super) async fn ook_run(&mut self) {
        let (Some(code), Some(n)) = (self.ook.code, self.ook.chip) else { return };
        if !core::mem::take(&mut self.ook.due) || self.path.keyed().is_none() || !self.has(n) {
            return;
        }
        let OokState { frames, packets, remote, .. } = self.ook;
        let per = frames.max(1) as u32;
        let mut frames = per * if packets == 0 { HOLD } else { packets as u32 };
        let ms_of = |frames: u32| (LEAD_US as u64 + frames as u64 * code.frame_us() as u64) / 1000 + 50;
        let mut sw = self.ook_switch(n, code.how);
        ook_start(&mut sw, code, frames);
        let start = now_ms();
        let (mut most, mut limits, mut ended) = (ms_of(frames), LIMITS_MS, false);
        loop {
            if embassy_time::with_timeout(embassy_time::Duration::from_millis(LOOK_MS), DONE.wait()).await.is_ok() {
                ook_off(&mut sw);
                self.ook.sent = self.ook.sent.wrapping_add(frames);
                return;
            }
            let ms = now_ms() - start;
            if ms >= most {
                ook_off(&mut sw);
                return log(b"ook run cut, ms ", ms as u32);
            }
            if remote && !ended && !goes_on() {
                ended = true;
                frames -= critical_section::with(|cs| RUN.borrow_ref_mut(cs).as_mut().map_or(0, |r| r.edges.end_packet(per)));
                most = most.min(ms + ms_of(per));
            }
            if ms >= limits {
                limits = ms + LIMITS_MS;
                if let Some((e, st)) = self.ook_limit() {
                    ook_off(&mut sw); // the bus is the task's again, for the unkey's steps
                    self.run(&st).await;
                    return self.tx_ended(e);
                }
            }
        }
    }

    /// What a run on chip `n` switches.
    fn ook_switch(&mut self, n: u8, how: How) -> Switch {
        match how {
            How::Chip => {
                let b = self.chip(n).bus();
                Switch::Chip(b.wire.clone(), b.cs.clone())
            }
            How::Pa => Switch::Pa(self.tx.pa),
        }
    }

    /// While a run goes out: the sequencer's limit that ends it (the time, the duty, the battery), with its unkey's steps.
    fn ook_limit(&mut self) -> Option<(txseq::Event, Steps)> {
        let (batt, cfg, mut st) = (self.battery_ok(), self.tx_cfg(), Steps::default());
        match self.tx.seq.tick(&cfg, batt, &mut self.path, now_ms() as u32, &mut st) {
            None | Some(txseq::Event::PreAlert | txseq::Event::HotSoon) => None, // no warning beep in a data key-up
            Some(e) => Some((e, st)),
        }
    }

    /// The unkey (any): nothing more is sent. The chip's and the PA's own unkey steps follow or are done.
    pub(super) fn ook_stop(&mut self) {
        self.ook.due = false;
        if self.ook.chip.take().is_some() {
            log(b"ook frames ", self.ook.sent);
        }
    }
}
