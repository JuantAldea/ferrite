//! Radiosondes heard: Vaisala RS41 frames (`urs41`) corrected, read and kept a sonde each, for the sonde screen.
//!
//! The DSP task's receiver gives raw frames ([`crate::decoders::Found::Sonde`]); correcting one takes a millisecond or
//! two, so the UI task does it, in [`Log::frame`].

use crate::freq::{mhz, Freq10};
use urs41::{rs, Calib, Frame, Lla, Meas, Motion};

/// Where sondes send. (Theirs is 400.15 to 406 MHz.)
pub const BAND: core::ops::RangeInclusive<Freq10> = mhz(400)..=mhz(406);
/// Between two frequencies a sonde can be set to, as far as ◀▶ step: 10 kHz.
pub const STEP: Freq10 = 1_000;
/// Where the screen starts with nothing better: the middle of the band.
pub const DEFAULT: Freq10 = mhz(403);
/// The longest frame, bytes.
pub const FRAME_MAX: usize = urs41::EXTENDED;
/// Sondes kept.
pub const KEEP: usize = 6;
/// The seconds since power-on are the milliseconds' count (a u32) over 1000: they start again after this many.
pub const SECONDS: u32 = u32::MAX / 1000 + 1;
/// Heights a sonde can be at, metres. Outside them its GPS is wrong.
const HEIGHTS: core::ops::RangeInclusive<i32> = -1_000..=60_000;

/// How long before `now_s` it was `at_s`, seconds.
pub fn ago(now_s: u32, at_s: u32) -> u32 {
    if now_s >= at_s { now_s - at_s } else { (now_s + SECONDS).saturating_sub(at_s) }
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
/// the place of the one silent longest.
pub struct Log {
    list: [Sonde; KEEP],
    len: u8,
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
        };
        Log { list: [NONE; KEEP], len: 0, calib: Calib::new(), version: 0, bad: 0 }
    }

    /// A frame as the receiver gave it, heard at `now_s` on `freq`. It is corrected in place. False when it said nothing
    /// that can be trusted.
    ///
    /// A frame past correcting still updates a sonde already here, from the blocks whose own CRC is good; it never adds
    /// one, so damage can't make up a sonde.
    #[inline(never)]
    pub fn frame(&mut self, raw: &mut [u8], freq: Freq10, now_s: u32) -> bool {
        self.version = self.version.wrapping_add(1);
        // (`correct` takes nothing but the two lengths)
        let whole = matches!(raw.len(), urs41::STANDARD | FRAME_MAX) && rs::correct(raw).iter().all(Option::is_some);
        let read = Frame::new(raw).and_then(|f| Some((f, f.status()?)));
        let Some((frame, status)) = read.filter(|(_, s)| s.serial().is_some()) else {
            self.bad = self.bad.saturating_add(1);
            return false;
        };
        let Some(i) = self.row_of(status.serial, whole, now_s) else {
            self.bad = self.bad.saturating_add(1);
            return false;
        };
        let s = &mut self.list[i];
        (s.freq, s.at_s, s.number, s.frames) = (freq, now_s, status.number, s.frames.saturating_add(1));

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
        (0..KEEP).max_by_key(|&i| ago(now_s, self.list[i].at_s)).unwrap_or(0)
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
    use urs41::{Lla, Motion, Position, Status, Telemetry, STANDARD};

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
        log.frame(&mut sent(t), DEFAULT, now_s)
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
        assert_eq!((log.list()[1].frames, log.list()[1].top_m), (1, log.list()[1].alt_m), "nothing of the old one's");
    }

    /// Twelve wrong bytes a half are corrected. Past that a frame adds no sonde, but its good blocks still update one.
    #[test]
    fn damage() {
        let t = said(b"T1250448", 5, 9_000);
        let mut log = Log::new();
        let mut f = sent(&t);
        (0..24).for_each(|i| f[60 + i] ^= 0x55);
        assert!(log.frame(&mut f, DEFAULT, 1));
        assert!((log.list()[0].alt_m - 9_000).abs() <= 3);

        // the empty block at the end lost: more wrong bytes than can be corrected, the rest whole
        let spoil = |f: &mut [u8; STANDARD]| (0..60).for_each(|i| f[STANDARD - 62 + i] ^= 0x55);
        let mut f = sent(&said(b"T1250448", 6, 9_050));
        spoil(&mut f);
        let mut other = sent(&said(b"S4610234", 6, 9_050));
        spoil(&mut other);
        assert!(!log.frame(&mut other, DEFAULT, 2), "a new sonde from a damaged frame");
        assert!(log.frame(&mut f, DEFAULT, 2));
        assert_eq!((log.list().len(), log.list()[0].number, log.bad), (1, 6, 1));

        assert!(!log.frame(&mut [0x5A; STANDARD], DEFAULT, 3));
        assert!(!log.frame(&mut [], DEFAULT, 3));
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
            assert!(log.frame(&mut packet(&said(b"T1250448", 1, 9_000)), DEFAULT, 1));
            let first = log.list()[0];

            // nothing of it readable: only counted
            let mut f = packet(&said(b"T1250448", 2, 9_005));
            f[57..].iter_mut().for_each(|b| *b ^= 0x55);
            assert!(!log.frame(&mut f, DEFAULT, 2));
            assert_eq!((log.list(), log.bad), (&[first][..], 1));

            // the position block and more past repair, the serial whole: heard, at the last place known
            let mut f = packet(&said(b"T1250448", 3, 9_010));
            let mut at = 57;
            for b in Frame::new(&f.clone()).unwrap().blocks() {
                if b.id != urs41::frame::id::STATUS {
                    f[at + 2..at + 2 + b.data.len()].iter_mut().for_each(|x| *x ^= 0x55);
                }
                at += b.data.len() + 4;
            }
            assert!(log.frame(&mut f, DEFAULT, 3));
            let s = log.list()[0];
            assert_eq!((s.number, s.at_s), (3, 3));
            assert_eq!((s.lat, s.lon, s.alt_m, s.place_s, s.place, s.placed()), (first.lat, first.lon, first.alt_m, 1, Place::Known, true));

            assert!(log.frame(&mut packet(&said(b"T1250448", 4, 9_015)), DEFAULT, 4));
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
        assert!(log.frame(&mut f, DEFAULT, 5));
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

    /// What it costs in RAM, on the radio as here: nothing in it is wider than 8 bytes. 496 of it are the calibration.
    #[test]
    fn log_ram() {
        std::println!("sonde::Log: {} bytes, a sonde {}", core::mem::size_of::<Log>(), core::mem::size_of::<Sonde>());
        assert!(core::mem::size_of::<Log>() <= 896);
    }
}
