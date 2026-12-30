//! The radiosondes heard since power-on ([`SondeLive`], RAM only, held beside ACARS's messages in the store's
//! [`crate::data::Data`]), the frequency their screen listens on, and the made-up sondes the simulator shows.
//!
//! While the screen is open the Radio task has the UHF chip on [`App::sonde_freq`]
//! ([`crate::screens::activity::Mode::Sonde`]); the DSP task's receiver runs once the radio says it listens there
//! ([`App::sonde_decoding`]), and the UI task hands each frame to [`App::sonde_heard`]. A scan ([`crate::sonde_scan`])
//! moves the frequency by itself.

use crate::App;
use core::cell::RefCell;
use ferrite_core::freq::Freq10;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_core::sonde::{band, Log, Sonde, BAND, DEFAULT, STEP};
use ferrite_ui::text::Buf;

/// The sondes heard since power-on.
pub struct SondeLive {
    log: RefCell<Log>,
}

impl Default for SondeLive {
    fn default() -> Self {
        Self::new()
    }
}

impl SondeLive {
    pub const fn new() -> Self {
        SondeLive { log: RefCell::new(Log::new()) }
    }

    /// A frame as the receiver gave it, heard at `now_ms` on `freq`; it is corrected in place. Whether it said anything.
    pub fn frame(&self, raw: &mut [u8], freq: Freq10, now_ms: u32) -> bool {
        self.log.borrow_mut().frame(raw, freq, now_ms)
    }

    pub fn len(&self) -> u16 {
        self.log.borrow().list().len() as u16
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn version(&self) -> u32 {
        self.log.borrow().version
    }

    /// Frames that couldn't be read.
    pub fn bad(&self) -> u16 {
        self.log.borrow().bad
    }

    pub fn get(&self, i: u16) -> Option<Sonde> {
        self.log.borrow().list().get(i as usize).copied()
    }

    /// The one at `i` stays however long it is silent, until another is kept: its page is open, or it is being looked for.
    pub(crate) fn keep(&self, i: u16) {
        self.log.borrow_mut().keep(i as usize);
    }

    /// Frames read, of the sondes last heard on `freq`: another number after each more.
    pub(crate) fn frames_on(&self, freq: Freq10) -> u32 {
        self.log.borrow().list().iter().filter(|s| s.freq == freq).map(|s| s.frames as u32).sum()
    }

    /// Its model, such as "RS41-SGP"; empty while not known.
    pub fn model(&self, s: &Sonde) -> Buf<12> {
        Buf::from(self.log.borrow().model(s).unwrap_or("").as_bytes())
    }

    pub fn clear(&self) {
        self.log.borrow_mut().clear();
    }
}

impl App {
    /// The frequency the sonde screen listens on.
    pub fn sonde_freq(&self) -> Freq10 {
        match self.radio.sonde {
            0 => DEFAULT,
            f => f,
        }
    }

    /// The screen opens: on the active slot's frequency when a sonde could be there, else where it was last.
    pub(crate) fn sonde_open(&mut self) {
        let f = self.tuned_freq(self.active);
        if BAND.contains(&f) {
            self.radio.sonde = f;
        }
    }

    /// A frequency typed: the sondes' band, or an amateur band, where we may send and others do with converted sondes.
    pub(crate) fn sonde_tune(&mut self, f: Freq10) -> Result<(), &'static str> {
        if band(f, self.set.tx_region()).is_none() {
            return Err("Out of range: 400-406 or amateur");
        }
        self.radio.sonde = f;
        self.sonde_tx.refused = None;
        Ok(())
    }

    /// ◀▶: the next multiple of [`STEP`] up or down, to the band's ends.
    pub(crate) fn sonde_step(&mut self, up: bool) {
        let f = self.sonde_freq();
        // (none: the region changed under it)
        let (lo, hi) = band(f, self.set.tx_region()).unwrap_or((*BAND.start(), *BAND.end()));
        let to = if up { f / STEP * STEP + STEP } else { (f - 1) / STEP * STEP };
        self.radio.sonde = to.clamp(lo, hi / STEP * STEP);
        self.sonde_tx.refused = None;
    }

    /// The decoder wanted: the sonde mode running and the radio listening on its frequency.
    pub fn sonde_decoding(&self, live: &LiveAll) -> bool {
        self.radio.mode == crate::screens::activity::Mode::Sonde && matches!(live.mode, ModeLive::Sonde { freq, .. } if freq == self.sonde_freq())
    }

    /// Why no sonde can be heard whatever the frequency, as the screen says it: the reason and what to do.
    pub(crate) fn sonde_deaf(&self) -> Option<(&'static str, &'static str)> {
        if self.low_power() {
            Some(("Low Power Mode is on", "Sondes can't be heard in it"))
        } else if ferrite_core::path::Sel::rx(self.tuned_freq(self.active)).relay() {
            // (the relay is the active slot's: the radio never moves it for this)
            Some(("The radio is on HF", "Tune the slot above 64 MHz"))
        } else {
            None
        }
    }

    /// A frame the receiver gave; it is corrected in place, which takes a millisecond or two.
    pub fn sonde_heard(&self, st: &impl crate::chan::ChannelStore, raw: &mut [u8]) {
        if let Some(live) = st.data().sonde() {
            live.frame(raw, self.sonde_freq(), self.now);
        }
    }
}

/// Made-up sondes near Ottawa, where the simulator's radio is: one going up, one coming down, one without a GPS fix and
/// an encrypted one.
pub mod sample {
    use super::SondeLive;
    use ferrite_core::sonde::BAND;
    use urs41::{Lla, Meas, Motion, Position, Status, Telemetry, STANDARD};

    /// The calibration's pieces a receiver reads, made up: the model's name (33, 34), and what the air's temperature,
    /// humidity and pressure need.
    const PIECES: [u8; 30] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 33, 34, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46,
    ];

    fn piece(i: u8) -> [u8; 16] {
        #[rustfmt::skip]
        const FLOATS: [(usize, f32); 16] = [
            // two reference resistors and a capacitor; the air sensor's curve and its trim, and the humidity sensor's
            (0x3D, 750.0), (0x41, 1100.0), (0x49, 47.0),
            (0x4D, -243.911), (0x51, 0.187_654), (0x55, 8.2e-6), (0x59, 1.2798),
            (0x125, -243.911), (0x129, 0.187_654), (0x12D, 8.2e-6), (0x131, 1.2798),
            // humidity: 4 (C / 40 pF - 1), in hundreds of a percent; pressure: 500 hPa over the count's place
            (0x75, 40.0), (0x79, 4.0), (0x95, 100.0), (0x262, 1.0), (0x276, 500.0),
        ];
        let mut all = [0u8; 47 * 16];
        for (at, v) in FLOATS {
            all[at..][..4].copy_from_slice(&v.to_le_bytes());
        }
        all[0x218..][..8].copy_from_slice(b"RS41-SGP");
        *all[i as usize * 16..].first_chunk().unwrap()
    }

    /// The rising sonde's last frame in [`feed`]; the simulator's radio goes on from it.
    pub const LAST: u16 = 2_474;

    /// The sonde going up, `number` its frame's: a frame a second, 5.2 m higher each.
    pub fn rising(number: u16) -> [u8; STANDARD] {
        let at = Lla { lat_e7: 453_120_000 + number as i32 * 400, lon_e7: -758_340_000 + number as i32 * 2_900, alt_m: 5 * number as i32 };
        let t = Telemetry {
            status: Status {
                serial: *b"T1250448",
                number,
                battery_dv: 28,
                flags: 1,
                piece_index: PIECES[number as usize % PIECES.len()],
                piece: piece(PIECES[number as usize % PIECES.len()]),
                ..Status::default()
            },
            // -52.4 °C, 38 % and 183 hPa
            meas: Meas {
                counts: [[132_496, 130_000, 190_000], [535_915, 480_000, 540_000], [132_496, 130_000, 190_000], [573_224, 300_000, 400_000]],
                ..Meas::default()
            },
            position: Position::from_lla(at, Motion { speed_cm_s: 2_390, course: 78, climb_cm_s: 520 }, 9),
            ..Telemetry::default()
        };
        written(&t)
    }

    fn written(t: &Telemetry) -> [u8; STANDARD] {
        let mut f = [0; STANDARD];
        t.write(&mut f);
        f
    }

    /// All four, the first heard `now_s`, the others up to 25 minutes before.
    pub fn feed(live: &SondeLive, now_s: u32) {
        // (late in their second, so that those from before the simulator's power-on are whole seconds ago too)
        let ago = |s: u32| (now_s * 1000).wrapping_add(704).wrapping_sub(s * 1000);
        let down = |number, alt_m| Telemetry {
            status: Status { serial: *b"S4610234", number, flags: 3, ..Status::default() },
            position: Position::from_lla(Lla { lat_e7: 458_410_000, lon_e7: -751_120_000, alt_m }, Motion { speed_cm_s: 940, course: 141, climb_cm_s: -1_180 }, 11),
            ..Telemetry::default()
        };
        let other = |serial, crypto| Telemetry { status: Status { serial, number: 88, crypto, ..Status::default() }, ..Telemetry::default() };
        let mid = (BAND.start() + BAND.end()) / 2;
        let hear = |mut f: [u8; STANDARD], freq, s| live.frame(&mut f, freq, ago(s));
        hear(rising(2_460), mid, 1_500);
        hear(written(&down(6_020, 31_870)), mid + 150_000, 1_400);
        hear(written(&down(8_110, 4_210)), mid + 150_000, 48);
        hear(written(&other(*b"U1960307", 0)), mid - 100_000, 310);
        hear(written(&other(*b"V2730915", 3)), mid - 40_000, 190);
        (0..PIECES.len() as u16).for_each(|i| {
            let before = PIECES.len() as u16 - 1 - i;
            hear(rising(LAST - before), mid, before as u32);
        });
    }
}
