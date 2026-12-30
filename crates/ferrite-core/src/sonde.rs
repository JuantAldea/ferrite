//! Radiosondes heard: Vaisala RS41 frames (`urs41`) corrected, read and kept a sonde each, for the sonde screen.
//!
//! The DSP task's receiver gives raw frames ([`crate::decoders::Found::Sonde`]); correcting one takes a millisecond or
//! two, so the UI task does it, in [`Log::frame`].
//!
//! And frames of our own: where they may be sent ([`tx_check`]) and what one says ([`Send`]).

use crate::freq::{mhz, Freq10};
use crate::txplan::{self, Refusal, Region};
pub use urs41::Modulator;
use urs41::{dummy, rs, Calib, Frame, GpsTime, Lla, Meas, Motion, Position, Telemetry, TxConfig, STANDARD};

/// Where sondes send. (Theirs is 400.15 to 406 MHz.)
pub static BAND: core::ops::RangeInclusive<Freq10> = mhz(400)..=mhz(406);
/// Between two frequencies a sonde can be set to, as far as ◀▶ step: 10 kHz.
pub const STEP: Freq10 = 1_000;
/// Where the screen starts with nothing better: the middle of the band.
pub const DEFAULT: Freq10 = mhz(403);
/// The radio's transmit slot for the screen's own frequency (0 to 2 are A to C, 3 HF mode's, 4 the satellites').
pub const TX_SLOT: u8 = 5;
/// The longest frame, bytes.
pub const FRAME_MAX: usize = urs41::EXTENDED;
/// Sondes kept.
pub const KEEP: usize = 6;
/// The seconds since power-on are the milliseconds' count (a u32) over 1000: they start again after this many.
pub const SECONDS: u32 = u32::MAX / 1000 + 1;
/// Heights a sonde can be at, metres. Outside them its GPS is wrong.
const HEIGHTS: core::ops::RangeInclusive<i32> = -1_000..=60_000;

/// The region's amateur band `f` is in, from 2 m up.
fn amateur(f: Freq10, region: Region) -> Option<&'static txplan::TxBand> {
    txplan::bands(region).iter().find(|b| (b.lo..b.hi).contains(&f))
}

/// The frequencies the screen can be on around `f`, both ends included: the sondes' band, or an amateur band, where
/// people send with converted sondes. None anywhere else.
pub fn band(f: Freq10, region: Region) -> Option<(Freq10, Freq10)> {
    if BAND.contains(&f) {
        return Some((*BAND.start(), *BAND.end()));
    }
    amateur(f, region).map(|b| (b.lo, b.hi - 1))
}

/// Whether a sonde frame may be sent on `f`: in the region's amateur bands from 2 m up; with Extend TX in the sondes'
/// band too, and nowhere else. Never on a distress frequency, whatever the settings: no second PTT opens those here.
pub fn tx_check(f: Freq10, region: Region, extend: bool) -> Result<(), Refusal> {
    if txplan::emergency(f) {
        Err(Refusal::Emergency)
    } else if amateur(f, region).is_some() || extend && BAND.contains(&f) {
        Ok(())
    } else {
        Err(Refusal::OutOfBand)
    }
}

/// Whether the Radio task may key up for the sonde screen: with `data`, a frame, and never for voice; and where
/// [`tx_check`] allows it, asked again there whatever the screen has checked.
#[inline(never)] // in the firmware's slow flash, not in the key-up: once a frame
pub fn may_send(data: bool, f: Freq10, region: Region, extend: bool) -> Result<(), Refusal> {
    if !data {
        return Err(Refusal::Locked);
    }
    tx_check(f, region, extend)
}

/// A frame of our own to send. The sensors and the battery are made up ([`urs41::dummy`]); the satellites are zeros, and
/// so is the place unless the user switched it on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Send {
    /// From [`urs41::serial_from_callsign`].
    pub serial: [u8; 8],
    pub number: u16,
    /// UTC, seconds since 1970, when the radio knows the time.
    pub utc: Option<u32>,
    /// Where we are, how we move, and the satellites that say so.
    pub place: Option<(Lla, Motion, u8)>,
    /// Said in the newest sondes' blocks ([`Telemetry::write_newer`]): to try receivers with.
    pub newer: bool,
}

impl Send {
    /// The modulator's settings for the radio's DAC, for a chip whose transmit filters are bypassed
    /// (`ferrite_radio::chip::tx_test_extra`; the `data` set-up is only flat from 250 Hz up, and a sonde's signal goes
    /// down to a few Hz). That way to the air turns the signal over, falls from 168 Hz up and passes nothing below
    /// 35 Hz ([`crate::txeq`]'s channel, measured on the bench).
    ///
    /// The level is 2.4 kHz of deviation: a 1 kHz tone of 4000 gave 1385 Hz there, and the fall from 168 Hz costs that
    /// tone a factor of 6.04.
    ///
    /// 100 ms of plain carrier first, for the receiver: some take 70 to 110 ms to get going, and the preamble is only 67.
    /// Without it a sonde receiver read 22 of 22 frames and a UV-K5 found 7; with 50 ms or more 48 of 48 and 47. 100 ms is
    /// the least that let the UV-K5 start at once each time. After a long rest it also hides that the carrier starts louder.
    ///
    /// It isn't there for the audio stage and line, whose switching on moves the carrier: those are on 150 ms before the
    /// key-up ([`crate::txseq::Req::stage_first`]). All of it takes 1.007 s a frame on an RT-950 Pro, so there is no room
    /// for more at one a second. Measured in digimodes/urs41/PLAN.md, phase 5.
    pub const TX: TxConfig = TxConfig {
        rate_hz: crate::audio::DAC_HZ,
        lead_ms: 100,
        preamble_bits: urs41::PREAMBLE_BITS,
        amp: 1148,
        invert: true,
        undo_low_pass_hz: 168,
        undo_high_pass_hz: 35,
    };

    /// The whole frame as it goes on the air, whitened.
    #[inline(never)]
    pub fn air(&self) -> [u8; STANDARD] {
        /// GPS is ahead of UTC by this many seconds (since 2017).
        const LEAP: u32 = 18;
        let t = Telemetry {
            status: dummy::status(self.serial, self.number),
            meas: dummy::MEAS,
            time: self.utc.map_or(GpsTime::default(), |u| GpsTime::from_unix(u, LEAP)),
            position: self.place.map_or(Position::default(), |(at, moving, n)| Position::from_lla(at, moving, n)),
        };
        let mut f = [0; STANDARD];
        if self.newer {
            t.write_newer(&mut f);
        } else {
            t.write(&mut f);
        }
        urs41::whiten(&mut f);
        f
    }
}

/// How long before `now_s` it was `at_s`, seconds.
pub fn ago(now_s: u32, at_s: u32) -> u32 {
    if now_s >= at_s { now_s - at_s } else { (now_s + SECONDS).saturating_sub(at_s) }
}

/// Milliseconds from `then` to `now`, both a count that starts again after 49 days; 0 when `then` is still to come.
fn since(now: u32, then: u32) -> u32 {
    (now.wrapping_sub(then) as i32).max(0) as u32
}

/// What is known of where a sonde is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// Nothing yet.
    #[default]
    Unknown,
    /// It says where it is.
    Known,
    /// It has no GPS fix (any more).
    NoFix,
    /// It is encrypted: its position can't be read.
    Encrypted,
    /// It gives its position in some other way than the RS41s known here.
    Unreadable,
}

/// What came of a sonde in one second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Nothing,
    /// A frame that couldn't be read: it is in range, but too weak or disturbed.
    Unreadable,
    Read,
}

/// The seconds [`Sonde::last_ten`] says something of.
pub const TEN: usize = 10;

/// One sonde, as last heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sonde {
    serial: [u8; 8],
    /// The frequency it was heard on.
    pub freq: Freq10,
    /// When its last frame came, seconds since power-on.
    pub at_s: u32,
    /// Its last position, 1e-7 degree and metres, and when it came. Only when [`Sonde::placed`].
    pub lat: i32,
    pub lon: i32,
    pub alt_m: i32,
    pub place_s: u32,
    /// The highest it was heard at.
    pub top_m: i32,
    /// Its last frame's number, and the frames heard.
    pub number: u16,
    pub frames: u16,
    /// Over the ground, cm/s and degrees from true north; and up, cm/s.
    pub speed: u16,
    pub course: u16,
    pub climb: i16,
    /// Air temperature, tenths of a degree. Only when `warm`.
    temp_dc: i16,
    warm: bool,
    /// Relative humidity, %. Only when `moist`.
    humidity: u8,
    moist: bool,
    /// The air's pressure, tenths of a hPa; 0 when not known.
    pressure_dhpa: u16,
    placed: bool,
    pub place: Place,
    /// What came in the [`TEN`] seconds up to `seen_ms`, two bits each ([`Seen`]), the newest lowest.
    seen: u32,
    /// When a frame of it last came, read or not, milliseconds since power-on.
    seen_ms: u32,
}

impl Sonde {
    /// Its serial number, such as "T1250448".
    pub fn serial(&self) -> &[u8] {
        self.serial.trim_ascii_end()
    }

    /// Whether a position of it is here: its last one, which may be old ([`Sonde::place`] says what it sends now).
    pub fn placed(&self) -> bool {
        self.placed
    }

    /// The air's temperature, tenths of a degree, once enough of its calibration has come.
    pub fn temperature(&self) -> Option<i16> {
        self.warm.then_some(self.temp_dc)
    }

    /// The air's relative humidity, %, once enough of its calibration has come.
    pub fn humidity(&self) -> Option<u8> {
        self.moist.then_some(self.humidity)
    }

    /// The air's pressure, tenths of a hPa, the same; only from a sonde with a sensor for it.
    pub fn pressure(&self) -> Option<u16> {
        (self.pressure_dhpa != 0).then_some(self.pressure_dhpa)
    }

    /// What came in each of the last ten seconds, the oldest first. A second counts as missed once its frame is half a
    /// second late, so one that is only due isn't shown as missing.
    pub fn last_ten(&self, now_ms: u32) -> [Seen; TEN] {
        let seen = self.seen_by(since(now_ms, self.seen_ms).saturating_sub(500) / 1000);
        core::array::from_fn(|i| match seen >> (2 * (TEN - 1 - i)) & 3 {
            0 => Seen::Nothing,
            1 => Seen::Unreadable,
            _ => Seen::Read,
        })
    }

    /// `seen` with nothing in the `seconds` since.
    fn seen_by(&self, seconds: u32) -> u32 {
        const ALL: u32 = (1 << (2 * TEN)) - 1;
        if seconds < TEN as u32 { self.seen << (2 * seconds) & ALL } else { 0 }
    }

    /// A frame of it came. They are a second apart, give or take the sender's and our own clock: the nearest second is
    /// the one it stands for, and of two in the same one the better counts.
    fn came(&mut self, how: Seen, now_ms: u32) {
        let seen = self.seen_by((since(now_ms, self.seen_ms) + 500) / 1000);
        (self.seen, self.seen_ms) = (seen & !3 | (seen & 3).max(how as u32), now_ms);
    }

    /// Where it is now, and how it moves.
    fn moved(&mut self, l: Lla, m: Motion, now_s: u32) {
        (self.lat, self.lon, self.alt_m, self.place_s) = (l.lat_e7, l.lon_e7, l.alt_m, now_s);
        self.top_m = if self.placed { self.top_m.max(l.alt_m) } else { l.alt_m };
        (self.speed, self.course) = (m.speed_cm_s.min(u16::MAX as u32) as u16, m.course);
        self.climb = m.climb_cm_s.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.placed = true;
    }

    /// What its sensors measured, as far as its calibration is known; the rest stays as it was. `alt_m`: its height now.
    fn weather(&mut self, calib: &Calib, m: &Meas, alt_m: Option<i32>) {
        if let Some(t) = calib.temperature(m) {
            (self.temp_dc, self.warm) = ((t * 10.0 + if t < 0.0 { -0.5 } else { 0.5 }) as i16, true);
        }
        if let Some(h) = calib.humidity(m, alt_m) {
            (self.humidity, self.moist) = ((h + 0.5) as u8, true);
        }
        if let Some(p) = calib.pressure(m) {
            self.pressure_dhpa = (p * 10.0 + 0.5) as u16;
        }
    }
}

/// The sondes heard since power-on. Each keeps its row: a new one goes on the end, or, when all [`KEEP`] are taken, in
/// the place of the one silent longest, but for the one being looked for ([`Log::keep`]).
pub struct Log {
    list: [Sonde; KEEP],
    len: u8,
    /// One more than the row that is never given away; 0 for none.
    kept: u8,
    /// The calibration of the sonde heard last: one frequency is listened to, so one sonde at a time.
    calib: Calib,
    /// Moves on with every change.
    pub version: u32,
    /// Frames that couldn't be read.
    pub bad: u16,
}

impl Default for Log {
    fn default() -> Self {
        Self::new()
    }
}

impl Log {
    /// All zero bytes: no cost in flash as a static.
    pub const fn new() -> Self {
        const NONE: Sonde = Sonde {
            serial: [0; 8],
            freq: 0,
            at_s: 0,
            lat: 0,
            lon: 0,
            alt_m: 0,
            place_s: 0,
            top_m: 0,
            number: 0,
            frames: 0,
            speed: 0,
            course: 0,
            climb: 0,
            temp_dc: 0,
            warm: false,
            humidity: 0,
            moist: false,
            pressure_dhpa: 0,
            placed: false,
            place: Place::Unknown,
            seen: 0,
            seen_ms: 0,
        };
        Log { list: [NONE; KEEP], len: 0, kept: 0, calib: Calib::new(), version: 0, bad: 0 }
    }

    /// A frame as the receiver gave it, heard at `now_ms` on `freq`. It is corrected in place. False when it said nothing
    /// that can be trusted.
    ///
    /// A frame past correcting still updates a sonde already here, from the blocks whose own CRC is good; it never adds
    /// one, so damage can't make up a sonde.
    #[inline(never)]
    pub fn frame(&mut self, raw: &mut [u8], freq: Freq10, now_ms: u32) -> bool {
        let now_s = now_ms / 1000;
        self.version = self.version.wrapping_add(1);
        // (`correct` takes nothing but the two lengths)
        let whole = matches!(raw.len(), urs41::STANDARD | FRAME_MAX) && rs::correct(raw).iter().all(Option::is_some);
        let read = Frame::new(raw).and_then(|f| Some((f, f.status()?)));
        let Some((frame, status)) = read.filter(|(_, s)| s.serial().is_some()) else {
            self.unreadable(freq, now_ms);
            return false;
        };
        let Some(i) = self.row_of(status.serial, whole, now_s) else {
            self.bad = self.bad.saturating_add(1);
            return false;
        };
        let s = &mut self.list[i];
        (s.freq, s.at_s, s.number, s.frames) = (freq, now_s, status.number, s.frames.saturating_add(1));
        s.came(Seen::Read, now_ms);

        if self.calib.serial() != s.serial {
            // another was heard in between, and this one's calibration starts again: its readings are old until then
            (s.warm, s.moist, s.pressure_dhpa) = (false, false, 0);
        }
        self.calib.add(&status);

        let at = frame.position().map(|p| (p.lla(), p.motion())).filter(|(l, _)| HEIGHTS.contains(&l.alt_m));
        if let Some((l, m)) = at {
            s.moved(l, m, now_s);
        }
        if let Some(m) = frame.meas() {
            s.weather(&self.calib, &m, at.map(|(l, _)| l.alt_m));
        }
        s.place = if frame.encrypted() {
            Place::Encrypted
        } else if at.is_some() {
            Place::Known
        } else if frame.has_position() {
            Place::NoFix
        } else if whole {
            Place::Unreadable
        } else {
            s.place // the block was lost on the way: nothing new
        };
        true
    }

    /// A frame that doesn't say whose it is. Most likely it was that of the one heard last there.
    fn unreadable(&mut self, freq: Freq10, now_ms: u32) {
        self.bad = self.bad.saturating_add(1);
        let here = self.list[..self.len as usize].iter_mut().filter(|s| s.freq == freq);
        if let Some(s) = here.min_by_key(|s| ago(now_ms / 1000, s.at_s)) {
            s.came(Seen::Unreadable, now_ms);
        }
    }

    /// The row of the sonde `serial`. One not here yet gets its own from a whole frame, and none from any other.
    fn row_of(&mut self, serial: [u8; 8], whole: bool, now_s: u32) -> Option<usize> {
        let known = self.list[..self.len as usize].iter().position(|s| s.serial == serial);
        if known.is_some() || !whole {
            return known;
        }
        let i = self.row(now_s);
        self.list[i] = Sonde { serial, ..Sonde::default() };
        Some(i)
    }

    /// The row for a sonde not here yet: a new one, or the one silent longest.
    fn row(&mut self, now_s: u32) -> usize {
        if (self.len as usize) < KEEP {
            self.len += 1;
            return self.len as usize - 1;
        }
        (0..KEEP).filter(|&i| i + 1 != self.kept as usize).max_by_key(|&i| ago(now_s, self.list[i].at_s)).unwrap_or(0)
    }

    /// The sonde in row `i` stays however long it is silent, until another is kept: one on the ground is soon the one
    /// silent longest, and it is the one looked for.
    pub fn keep(&mut self, i: usize) {
        if i < self.len as usize {
            self.kept = i as u8 + 1;
        }
    }

    pub fn list(&self) -> &[Sonde] {
        &self.list[..self.len as usize]
    }

    /// The model of `s`, such as "RS41-SGP": known only for the sonde heard last, once that part of its calibration
    /// has come.
    pub fn model(&self, s: &Sonde) -> Option<&str> {
        self.calib.model().filter(|_| self.calib.serial() == s.serial)
    }

    pub fn clear(&mut self) {
        let version = self.version.wrapping_add(1);
        *self = Log { version, ..Log::new() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use urs41::Status;

    const HERE: Lla = Lla { lat_e7: 492_827_300, lon_e7: -1_231_207_400, alt_m: 12_340 };

    fn said(serial: &[u8; 8], number: u16, alt_m: i32) -> Telemetry {
        let moving = Motion { speed_cm_s: 2_400, course: 270, climb_cm_s: 520 };
        Telemetry {
            status: Status { serial: *serial, number, piece_index: 99, ..Status::default() },
            position: Position::from_lla(Lla { alt_m, ..HERE }, moving, 9),
            ..Telemetry::default()
        }
    }

    fn sent(t: &Telemetry) -> [u8; STANDARD] {
        let mut f = [0; STANDARD];
        t.write(&mut f);
        f
    }

    fn hear(log: &mut Log, t: &Telemetry, now_s: u32) -> bool {
        log.frame(&mut sent(t), DEFAULT, now_s * 1000)
    }

    /// A frame's samples start with 100 ms of nothing, plain carrier on the air, for receivers that take a while to get
    /// going; then comes the preamble. (The stage and the line are ready before all that: `the_stage_ready_on_the_pins` in
    /// ferrite-radio.) The wait for those, the frame and the unkey leave 50 ms of a second for the key-up and our turns.
    #[test]
    fn a_frame_after_100_ms_of_carrier() {
        let air = Send::default().air();
        let first = Modulator::new(&air, Send::TX).position(|x| x != 0).unwrap() as u32;
        let lead = crate::audio::DAC_HZ / 10;
        assert!((lead..lead + 10).contains(&first), "{first}");
        let ms = Modulator::new(&air, Send::TX).count() as u32 / (crate::audio::DAC_HZ / 1000);
        assert!(crate::path::STAGE_READY_MS + ms + crate::path::UNKEY_WAIT_MS as u32 <= 951, "{ms} ms");
    }

    /// Where a frame may go, in every region: its amateur bands from 144 MHz up; with Extend TX 400 to 406 MHz as well,
    /// and nothing else that Extend TX opens for voice.
    #[test]
    fn sonde_tx_bands() {
        use Refusal::OutOfBand;
        for r in Region::ALL {
            for extend in [false, true] {
                let can = |f| tx_check(f, r, extend);
                assert_eq!(can(mhz(432) + 50_000), Ok(()), "{r:?}");
                assert_eq!(can(mhz(144) + 50_000), Ok(()), "{r:?}");
                let wide = matches!(r, Region::Us | Region::Australia);
                assert_eq!(can(mhz(420) + 50_000).is_ok(), wide, "{r:?}: 70 cm starts at 420 there, or not");
                for f in [mhz(400), mhz(403) + 50_000, mhz(405) + 97_000] {
                    assert_eq!(can(f), if extend { Ok(()) } else { Err(OutOfBand) }, "{r:?} {f}");
                }
                let shut = [mhz(400) - 1, mhz(410), mhz(162) + 55_000, mhz(28) + 40_000, mhz(50) + 10_000, mhz(462) + 56_250, 0, u32::MAX];
                for f in shut {
                    assert_eq!(can(f), Err(OutOfBand), "{r:?} {f}");
                }
                // the distress frequencies: to the last 10 Hz of each edge, and nothing opens them
                for f in [mhz(405) + 97_500, mhz(406), mhz(406) + 2_500, mhz(406) + 12_500, mhz(243), mhz(121) + 50_000] {
                    assert_eq!(can(f), Err(Refusal::Emergency), "{r:?} {f}");
                }
                assert_ne!(can(mhz(405) + 97_499), Err(Refusal::Emergency));
            }
        }
    }

    /// The Radio task's question: never for voice, wherever it is; for a frame, where [`tx_check`] says.
    #[test]
    fn sonde_tx_is_never_voice() {
        for r in Region::ALL {
            for f in (mhz(100)..mhz(530)).step_by(12_500) {
                for extend in [false, true] {
                    assert_eq!(may_send(false, f, r, extend), Err(Refusal::Locked), "{r:?} {f}");
                    assert_eq!(may_send(true, f, r, extend), tx_check(f, r, extend), "{r:?} {f}");
                }
            }
        }
    }

    /// Wherever a frame may be sent the voice rules let the radio key as well, so the Radio task's own check never
    /// says otherwise; and the screen can be tuned there.
    #[test]
    fn sonde_tx_within_the_voice_rules() {
        for r in Region::ALL {
            for f in (mhz(100)..mhz(530)).step_by(1_250) {
                for extend in [false, true] {
                    if tx_check(f, r, extend).is_ok() {
                        assert_eq!(txplan::check(f, r, extend), Ok(()), "{r:?} {f}");
                        let (lo, hi) = band(f, r).unwrap();
                        assert!((lo..=hi).contains(&f) && band(lo, r).is_some() && band(hi, r).is_some());
                    }
                }
            }
        }
        assert_eq!(band(mhz(403), Region::Uk), Some((mhz(400), mhz(406))));
        assert_eq!(band(mhz(28), Region::Us), None);
    }

    /// A frame of ours, through the radio's modulator and a receiver, is a sonde with our name; its place only when
    /// it was given one.
    #[test]
    fn a_frame_of_ours() {
        let here = (HERE, Motion { speed_cm_s: 500, course: 90, climb_cm_s: 0 }, 7);
        let without = Send { serial: *b"VE7GPL  ", number: 9, utc: Some(1_629_157_231), place: None, newer: false };
        let with = Send { place: Some(here), ..without };
        for s in [without, with, Send { newer: true, ..without }, Send { newer: true, ..with }] {
            let mut air = s.air();
            urs41::whiten(&mut air);
            let f = Frame::new(&air).unwrap();
            assert_eq!(f.status().unwrap().serial(), Some("VE7GPL"));
            use urs41::frame::id::{GNSS_POSITION, GPS_POSITION};
            let bytes = if s.newer {
                let d = f.date().unwrap();
                assert_eq!((d.year, d.month, d.day, d.hour, d.minute, d.second), (2021, 8, 16, 23, 40, 49), "GPS time");
                &f.block(GNSS_POSITION).unwrap()[..18]
            } else {
                assert_eq!(f.gps_time().unwrap().unix(18), 1_629_157_231);
                f.block(GPS_POSITION).unwrap()
            };
            assert_eq!(bytes.iter().all(|&b| b == 0), s.place.is_none(), "{bytes:?}");

            let mut log = Log::new();
            assert!(log.frame(&mut air, mhz(432), 1_000));
            let x = log.list()[0];
            assert_eq!((x.serial(), x.number, x.placed()), (&b"VE7GPL"[..], 9, s.place.is_some()));
            assert_eq!(x.place, if s.place.is_some() { Place::Known } else { Place::NoFix });
            assert!(s.place.is_none() || x.alt_m.abs_diff(HERE.alt_m) <= 3 && x.speed.abs_diff(500) <= 2, "{x:?}");
            assert!(x.temperature().is_none() && x.humidity().is_none() && x.pressure().is_none() && log.model(&x).is_none());
            // the made-up sensors: read once the calibration they need has come, a piece a frame
            for number in 10..61 {
                let mut air = Send { number, ..s }.air();
                urs41::whiten(&mut air);
                assert!(log.frame(&mut air, mhz(432), number as u32 * 1000));
            }
            let x = log.list()[0];
            assert_eq!((log.list().len(), x.temperature(), log.model(&x)), (1, Some(210), Some("RS41-SGP")));
            // (the newer blocks have no pressure; without it only a height says how thin the air is)
            assert_eq!(x.pressure(), (!s.newer).then_some(10_000));
            assert_eq!(x.humidity(), (!s.newer || s.place.is_some()).then_some(45));
        }

        // as the DAC plays it and the transmitter's way to the air leaves it (168 Hz low-pass, 35 Hz high-pass, turned
        // over; Hz of deviation): the sonde's own 2.4 kHz, the right way up, and gone in time for the next second's
        let air = without.air();
        let sound: std::vec::Vec<i16> = Modulator::new(&air, Send::TX).collect();
        assert!(sound.len() < crate::audio::DAC_HZ as usize * 17 / 20, "{} samples", sound.len());
        assert!(sound.iter().all(|x| x.unsigned_abs() < 24_000), "room left in the DAC");
        let share = |hz: f32| 1.0 - (-core::f32::consts::TAU * hz / crate::audio::DAC_HZ as f32).exp();
        let (mut y, mut dc) = (0.0, 0.0);
        let sound: std::vec::Vec<i16> = sound
            .iter()
            .map(|&x| {
                y += (x as f32 - y) * share(168.0);
                dc += (y - dc) * share(35.0);
                (-(y - dc) * 1385.0 / 4000.0 * 6.036) as i16
            })
            .collect();
        let most = sound.iter().map(|x| x.unsigned_abs()).max().unwrap();
        assert!((2_250..2_900).contains(&most), "{most} Hz");
        let mut rx = std::boxed::Box::new(urs41::Receiver::new(crate::audio::DAC_HZ));
        let mut heard = std::vec::Vec::new();
        for part in [&sound[..], &[0; 2_000]] {
            rx.feed(part, |raw| heard.push((raw.bytes.to_vec(), raw.inverted)));
        }
        let mut clear = air;
        urs41::whiten(&mut clear);
        assert_eq!(heard, [(clear.to_vec(), false)]);
    }

    /// Another sonde heard in between costs the calibration: the readings made with it go too, until enough of it is here
    /// again, and never come from the other's. What needs no calibration stays, and so do the readings of a sonde that
    /// goes on being heard, whatever is lost of a frame.
    #[test]
    fn readings_go_with_their_calibration() {
        let read = |log: &Log, i: usize| (log.list()[i].temperature(), log.list()[i].humidity(), log.list()[i].pressure());
        let mut log = Log::new();
        let mut now_s = 0;
        let mut next = |log: &mut Log, serial, number| {
            let t = Telemetry { status: urs41::dummy::status(serial, number), meas: urs41::dummy::MEAS, ..said(&serial, number, 12_340) };
            now_s += 1;
            assert!(hear(log, &t, now_s));
        };
        let all = (Some(210), Some(45), Some(10_000));
        (0..51).for_each(|n| next(&mut log, *b"T1250448", n));
        assert_eq!(read(&log, 0), all);

        next(&mut log, *b"S4610234", 3);
        assert_eq!((read(&log, 0), read(&log, 1)), (all, (None, None, None)), "the last ones of the first stay while it is silent");
        next(&mut log, *b"T1250448", 51);
        let a = log.list()[0];
        assert_eq!((read(&log, 0), log.model(&a)), ((None, None, None), None), "heard again: those are old");
        assert_eq!((a.place, a.number, a.frames), (Place::Known, 51, 52));
        (52..102).for_each(|n| next(&mut log, *b"T1250448", n));
        assert_eq!(read(&log, 0), all);

        // a frame without measurements, or whose piece isn't one, takes nothing from the sonde whose calibration is here
        assert!(hear(&mut log, &said(b"T1250448", 102, 12_340), 200));
        assert_eq!(read(&log, 0), all);
        // and such a frame of another gets no reading by it
        let other = Telemetry { meas: urs41::dummy::MEAS, ..said(b"S4610234", 4, 800) };
        assert!(hear(&mut log, &other, 201));
        assert_eq!((read(&log, 0), read(&log, 1)), (all, (None, None, None)));
    }

    /// One row a sonde, in the order they were first heard, each with its latest; the number's wrap is nothing special.
    #[test]
    fn sonde_list() {
        let mut log = Log::new();
        assert!(hear(&mut log, &said(b"T1250448", 65_535, 12_340), 10));
        assert!(hear(&mut log, &said(b"S4610234", 7, 800), 11));
        assert!(hear(&mut log, &said(b"T1250448", 0, 12_300), 12));
        let [a, b] = log.list() else { panic!("{} rows", log.list().len()) };
        assert_eq!((a.serial(), a.number, a.frames, a.at_s, a.freq), (&b"T1250448"[..], 0, 2, 12, DEFAULT));
        assert_eq!((b.serial(), b.number, b.frames), (&b"S4610234"[..], 7, 1));
        assert!((a.alt_m - 12_300).abs() <= 3 && (a.top_m - 12_340).abs() <= 3, "{} top {}", a.alt_m, a.top_m);
        assert!((a.lat - HERE.lat_e7).abs() < 200 && (a.lon - HERE.lon_e7).abs() < 300, "{} {}", a.lat, a.lon);
        assert!(a.speed.abs_diff(2_400) <= 2 && a.climb.abs_diff(520) <= 2 && a.course.abs_diff(270) <= 1, "{a:?}");
        assert_eq!((a.place, a.placed()), (Place::Known, true));
    }

    /// A full list gives up the sonde silent longest, and no other row moves.
    #[test]
    fn the_seventh_sonde() {
        let mut log = Log::new();
        let name = |i: usize| [b'T', b'0', b'0', b'0', b'0', b'0', b'0', b'0' + i as u8];
        (0..KEEP).for_each(|i| assert!(hear(&mut log, &said(&name(i), 1, 100), 10 + i as u32)));
        assert!(hear(&mut log, &said(&name(0), 2, 100), 50));
        assert!(hear(&mut log, &said(&name(9), 1, 100), 51));
        let rows: std::vec::Vec<_> = log.list().iter().map(|s| s.serial[7] - b'0').collect();
        assert_eq!(rows, [0, 9, 2, 3, 4, 5]);

        // the one looked for stays, though silent longest, and the next longest goes; until another is
        let rows = |log: &Log| log.list().iter().map(|s| s.serial[7] - b'0').collect::<std::vec::Vec<_>>();
        log.keep(2);
        assert!(hear(&mut log, &said(&name(8), 1, 100), 52));
        assert_eq!(rows(&log), [0, 9, 2, 8, 4, 5]);
        log.keep(KEEP); // no such row
        assert!(hear(&mut log, &said(&name(7), 1, 100), 53));
        assert_eq!(rows(&log), [0, 9, 2, 8, 7, 5]);
        log.keep(0);
        assert!(hear(&mut log, &said(&name(6), 1, 100), 54));
        assert_eq!(rows(&log), [0, 9, 6, 8, 7, 5]);
        assert_eq!((log.list()[1].frames, log.list()[1].top_m), (1, log.list()[1].alt_m), "nothing of the old one's");
        log.clear();
        assert_eq!(log.kept, 0);
    }

    /// Twelve wrong bytes a half are corrected. Past that a frame adds no sonde, but its good blocks still update one.
    #[test]
    fn damage() {
        let t = said(b"T1250448", 5, 9_000);
        let mut log = Log::new();
        let mut f = sent(&t);
        (0..24).for_each(|i| f[60 + i] ^= 0x55);
        assert!(log.frame(&mut f, DEFAULT, 1_000));
        assert!((log.list()[0].alt_m - 9_000).abs() <= 3);

        // the empty block at the end lost: more wrong bytes than can be corrected, the rest whole
        let spoil = |f: &mut [u8; STANDARD]| (0..60).for_each(|i| f[STANDARD - 62 + i] ^= 0x55);
        let mut f = sent(&said(b"T1250448", 6, 9_050));
        spoil(&mut f);
        let mut other = sent(&said(b"S4610234", 6, 9_050));
        spoil(&mut other);
        assert!(!log.frame(&mut other, DEFAULT, 2_000), "a new sonde from a damaged frame");
        assert!(log.frame(&mut f, DEFAULT, 2_000));
        assert_eq!((log.list().len(), log.list()[0].number, log.bad), (1, 6, 1));

        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT, 3));
        assert!(!log.frame(&mut [], DEFAULT, 3_000));
        assert_eq!((log.list().len(), log.bad), (1, 3));
    }

    /// A packet that can't be read, or whose position block is lost, takes nothing away: the last place stays, with the
    /// time it came, until a good packet brings the next.
    #[test]
    fn a_lost_packet_keeps_the_place() {
        for newer in [false, true] {
            let packet = |t: &Telemetry| {
                let mut f = [0; STANDARD];
                if newer { t.write_newer(&mut f) } else { t.write(&mut f) }
                f
            };
            let mut log = Log::new();
            assert!(log.frame(&mut packet(&said(b"T1250448", 1, 9_000)), DEFAULT, 1_000));
            let first = log.list()[0];

            // nothing of it readable: only counted
            let mut f = packet(&said(b"T1250448", 2, 9_005));
            f[57..].iter_mut().for_each(|b| *b ^= 0x55);
            assert!(!log.frame(&mut f, DEFAULT, 2_000));
            let same = Sonde { seen: first.seen, seen_ms: first.seen_ms, ..log.list()[0] };
            assert_eq!((log.list().len(), same, log.bad), (1, first, 1), "but for the second it came in");

            // the position block and more past repair, the serial whole: heard, at the last place known
            let mut f = packet(&said(b"T1250448", 3, 9_010));
            let mut at = 57;
            for b in Frame::new(&f.clone()).unwrap().blocks() {
                if b.id != urs41::frame::id::STATUS {
                    f[at + 2..at + 2 + b.data.len()].iter_mut().for_each(|x| *x ^= 0x55);
                }
                at += b.data.len() + 4;
            }
            assert!(log.frame(&mut f, DEFAULT, 3_000));
            let s = log.list()[0];
            assert_eq!((s.number, s.at_s), (3, 3));
            assert_eq!((s.lat, s.lon, s.alt_m, s.place_s, s.place, s.placed()), (first.lat, first.lon, first.alt_m, 1, Place::Known, true));

            assert!(log.frame(&mut packet(&said(b"T1250448", 4, 9_015)), DEFAULT, 4_000));
            let s = log.list()[0];
            assert!((s.alt_m - 9_015).abs() <= 3 && s.place_s == 4, "{s:?}");
        }
    }

    /// No fix, a height no sonde reaches, encrypted, a position block not known: each is told apart, and the last good
    /// position stays with its time.
    #[test]
    fn where_it_is() {
        let mut log = Log::new();
        assert!(hear(&mut log, &said(b"T1250448", 1, 9_000), 1));
        let last = log.list()[0];
        let now = |log: &Log| {
            let s = log.list()[0];
            assert_eq!((s.lat, s.lon, s.alt_m, s.place_s, s.placed()), (last.lat, last.lon, last.alt_m, 1, true));
            s.place
        };
        let mut t = said(b"T1250448", 2, 9_000);
        t.position.satellites = 2;
        assert!(hear(&mut log, &t, 2));
        assert_eq!(now(&log), Place::NoFix);
        assert!(hear(&mut log, &said(b"T1250448", 3, 20_000_000), 3));
        assert_eq!(now(&log), Place::NoFix);

        let mut t = said(b"T1250448", 4, 9_000);
        t.status.crypto = 3;
        t.position = Position::default();
        assert!(hear(&mut log, &t, 4));
        assert_eq!(now(&log), Place::Encrypted);

        let mut f = [0; STANDARD];
        let mut b = urs41::Builder::new(&mut f).unwrap();
        let whole = sent(&said(b"T1250448", 5, 9_000));
        assert!(b.block(urs41::frame::id::STATUS, Frame::new(&whole).unwrap().block(urs41::frame::id::STATUS).unwrap()));
        assert!(b.block(0x82, &[1; 21]));
        b.finish();
        assert!(log.frame(&mut f, DEFAULT, 5_000));
        assert_eq!(now(&log), Place::Unreadable);
        assert_eq!(log.list()[0].at_s, 5);
    }

    /// The seconds start again after 49 days, with sondes on the list from before.
    #[test]
    fn the_clock_starts_again() {
        assert_eq!((ago(10, 4), ago(4, 4), ago(3, SECONDS - 5), ago(0, u32::MAX)), (6, 0, 8, 0));
        let mut log = Log::new();
        let name = |i: u32| [b'T', b'0', b'0', b'0', b'0', b'0', b'0', b'0' + i as u8];
        (0..KEEP as u32).for_each(|i| assert!(hear(&mut log, &said(&name(i), 1, 100), SECONDS - 60 + i)));
        assert!(hear(&mut log, &said(&name(0), 2, 100), 1));
        assert!(hear(&mut log, &said(&name(9), 1, 100), 2));
        assert_eq!((log.list()[0].serial(), log.list()[1].serial()), (&name(0)[..], &name(9)[..]));
    }

    /// Ten seconds of a sonde that sends every 0.993 s or 1.007 s, the times such senders have: none is ever shown as
    /// missing, at any moment. A frame lost, one that can't be read and silence each show in their own second.
    #[test]
    fn the_last_ten_seconds() {
        let text = |log: &Log, i: usize, ms: u32| -> std::string::String { log.list()[i].last_ten(ms).iter().map(|s| ['.', 'x', '#'][*s as usize]).collect() };
        let t = said(b"T1250448", 1, 9_000);
        for period in [993, 1_000, 1_007] {
            // (over the count's end, too)
            for start in [5_300, u32::MAX - 20_000] {
                let mut log = Log::new();
                for n in 0..60 {
                    let at = start.wrapping_add_signed(n * period + (n * 7 % 5 - 2) * 40);
                    assert!(log.frame(&mut sent(&t), DEFAULT, at));
                    let whole = (n as usize + 1).min(TEN);
                    for later in [0, 400, 900, 1_100] {
                        assert_eq!(text(&log, 0, at.wrapping_add(later)), [".".repeat(TEN - whole), "#".repeat(whole)].concat(), "{n}, {later} ms after");
                    }
                }
            }
        }

        let mut log = Log::new();
        let read = |log: &mut Log, s: u32| assert!(log.frame(&mut sent(&t), DEFAULT, s * 1000));
        (0..10).for_each(|s| read(&mut log, s));
        assert_eq!(text(&log, 0, 9_000), "##########");
        assert_eq!(text(&log, 0, 10_499), "##########", "the next is only due");
        assert_eq!(text(&log, 0, 10_500), "#########.");
        read(&mut log, 11);
        assert_eq!(text(&log, 0, 11_000), "########.#");
        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT, 12_000));
        assert_eq!(text(&log, 0, 12_000), "#######.#x");
        // noise found in the same second as a good frame, before or after it
        read(&mut log, 13);
        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT, 13_300));
        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT, 13_800));
        read(&mut log, 14);
        assert_eq!(text(&log, 0, 14_000), "#####.#x##");
        // silence empties it from the right
        assert_eq!(text(&log, 0, 17_500), "##.#x##...");
        assert_eq!(text(&log, 0, 24_000), "#.........");
        assert_eq!(text(&log, 0, 24_500), "..........");
        read(&mut log, 60);
        assert_eq!(text(&log, 0, 60_000), ".........#");

        // what can't be read counts for the one heard last on that frequency, and for none on another
        assert!(log.frame(&mut sent(&said(b"T1250449", 1, 9_000)), DEFAULT, 61_000));
        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT, 62_000));
        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT + STEP, 62_000));
        assert_eq!((text(&log, 0, 62_000), text(&log, 1, 62_000)), ("........#.".into(), "........#x".into()));
    }

    /// What it costs in RAM, on the radio as here: nothing in it is wider than 8 bytes. 496 of it are the calibration.
    #[test]
    fn log_ram() {
        std::println!("sonde::Log: {} bytes, a sonde {}", core::mem::size_of::<Log>(), core::mem::size_of::<Sonde>());
        assert!(core::mem::size_of::<Log>() <= 912);
    }
}
