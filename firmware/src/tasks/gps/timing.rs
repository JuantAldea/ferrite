//! The radio's crystals timed against GPS (`ferrite_core::gpsclock`), the GPS task's part: the bench's `gps rate`. While it
//! holds the module it powers it, whatever 0 6 1 says, and the power manager and the NMEA set wait.

use super::send_casic;
use crate::hal::{gpsstamp, uart};
use crate::report::UART_GPS;
use core::sync::atomic::Ordering::Relaxed;
use ferrite_core::gpsclock::bench::{Ask, Log};
use ferrite_core::gpsclock::bits::Rate;
use ferrite_core::gpsclock::chip::Tone;
use ferrite_core::gpsclock::minutes::{Minutes, Reports};
use ferrite_core::gpsclock::module::{self, clock_msg, Frames, Send, Setup};
use ferrite_core::gpspower::{NmeaSet, CAS_NMEA};
use ferrite_core::msg::DebugAns;

pub(super) struct Timing {
    /// The chip's tone and the module's bytes timed, and what the module says of its clock in its own frames.
    tone: Tone,
    rate: Rate,
    frames: Frames,
    said: module::Report,
    /// The module's set-up.
    setup: Setup,
    minutes: Minutes,
    /// When it began.
    at: u32,
    log: Log,
}

impl Timing {
    pub(super) fn new() -> Self {
        Timing {
            tone: Tone::default(),
            rate: Rate::default(),
            frames: Frames::new(),
            said: module::Report::default(),
            setup: Setup::DONE,
            minutes: Minutes::new(),
            at: 0,
            log: Log::new(),
        }
    }

    /// It has the module: until the last sentence that puts it back.
    pub(super) fn holds(&self) -> bool {
        self.setup.holds()
    }

    /// From the start, whatever ran.
    fn start(&mut self, now: u32) {
        self.rate.start();
        (self.tone, self.frames, self.said) = (Tone::default(), Frames::new(), module::Report::default());
        (self.setup, self.minutes, self.log, self.at) = (Setup::start(true, now), Minutes::new(), Log::new(), now);
        gpsstamp::start();
    }

    /// Ended, its sums kept to be read; `setup` puts the module back, if it is still there.
    fn end(&mut self, setup: Setup) {
        if self.rate.report.on {
            gpsstamp::stop();
            self.rate.cut();
            self.rate.report.on = false;
            crate::bringup::line(b"gps: clock timing over");
        }
        self.setup = setup;
    }

    /// The terminal's `gps rate`: started, ended or only asked; answered with what it has so far.
    #[inline(never)] // in .slow_text (memory.x)
    pub(super) fn command(&mut self, ask: Ask, busy: bool, now: u32) {
        let ans = match ask {
            Ask::Set(true) if busy => DebugAns::Refused("a standby test is running"),
            Ask::Tone => DebugAns::GpsTone(self.tone.report),
            Ask::Log(i) => DebugAns::GpsLog { n: self.log.n, dropped: self.log.dropped, entry: self.log.get(i) },
            _ => {
                if ask == Ask::Set(true) {
                    self.start(now);
                    crate::bringup::line(b"gps: bench: bit rate test on");
                } else if ask == Ask::Set(false) && self.rate.report.on {
                    self.end(Setup::start(false, now));
                }
                DebugAns::GpsRate(self.rate.report, self.said)
            }
        };
        crate::chan::GPS_ANS.signal(ans);
        crate::chan::TERM_WAKE.signal(());
    }

    /// The module's power came or went. Off, it is over; on, because this asked for it, the set-up goes out from here.
    pub(super) fn power(&mut self, on: bool, now: u32) {
        if !on {
            self.end(Setup::DONE);
        } else if self.rate.report.on {
            self.setup = Setup::start(true, now);
        }
    }

    /// A byte of the module's, for the frames among its NMEA.
    pub(super) fn byte(&mut self, c: u8) {
        if let Some(f) = self.frames.feed(c).filter(|_| self.rate.report.on) {
            self.said.frame(f);
        }
    }

    /// The task's look while the module has power.
    #[inline(never)] // in .slow_text (memory.x)
    pub(super) fn look(&mut self, set: &mut NmeaSet, fix: bool, keyed: bool, now: u32) {
        if self.rate.report.on && self.measure(fix, now) {
            self.end(Setup::start(false, now));
        }
        if !keyed {
            self.set_up(set, now); // (keyed, PB10 is low)
        }
    }

    /// What was timed since the last look taken in, and the minute it may have ended. True: it is over, the log full, or long
    /// enough on the battery.
    fn measure(&mut self, fix: bool, now: u32) -> bool {
        gpsstamp::take(&mut self.rate);
        self.rate.report.secs = now.wrapping_sub(self.at) / 1000;
        while let Ok(b) = crate::tasks::dsp::TONE.try_receive() {
            self.tone.block(b);
        }
        let all = Reports { chip: self.tone.report, bits: self.rate.report, module: self.said };
        if let Some(o) = self.minutes.look(now, fix, &all, crate::chan::MCU_TEMP.load(Relaxed)) {
            self.log.minute(o);
        }
        self.log.over(self.rate.report.secs)
    }

    /// The next sentence of the module's set-up, or of what puts it back.
    fn set_up(&mut self, set: &mut NmeaSet, now: u32) {
        match self.setup.step(now, self.said.navs) {
            Some(Send::Nmea(arg)) => {
                send_casic(CAS_NMEA, arg);
                set.bench_sent(CAS_NMEA, arg, now);
            }
            Some(Send::Clock(on)) => {
                uart::write(UART_GPS, &clock_msg(on));
                crate::bringup::line(if on { b"gps: > CFG-MSG, NAV-CLOCK with each fix" } else { b"gps: > CFG-MSG, NAV-CLOCK off" });
            }
            None => {}
        }
    }
}
