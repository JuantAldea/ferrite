//! A clear, corrected frame's blocks and their fields.
//!
//! From byte 57 on a frame is a chain of blocks: number, length, data, CRC. Every number is little-endian.

use crate::{crc16, geo, EXTENDED, STANDARD};

/// Block numbers.
pub mod id {
    pub const EMPTY: u8 = 0x76;
    pub const STATUS: u8 = 0x79;
    pub const MEAS: u8 = 0x7A;
    pub const GPS_POSITION: u8 = 0x7B;
    pub const GPS_INFO: u8 = 0x7C;
    pub const GPS_RAW: u8 = 0x7D;
    pub const XDATA: u8 = 0x7E;
    /// Measurements without pressure. Known from the RS41-SGM's modes that aren't encrypted.
    pub const MEAS_SHORT: u8 = 0x7F;
    /// The military RS41-SGM's: measurements and position, encrypted.
    pub const CRYPTO: u8 = 0x80;
    /// Position and date, and satellites of several systems, from sondes of firmware 0x50DD (seen since 2025) in place
    /// of the three GPS blocks.
    pub const GNSS_POSITION: u8 = 0x82;
    pub const GNSS_SATELLITES: u8 = 0x83;
}

/// Where the blocks start.
pub const FIRST_BLOCK: usize = 57;

/// The byte before the blocks: which length the frame has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Standard,
    Extended,
}

impl Kind {
    /// The nearer of 0x0F and 0xF0, which differ in all eight bits: up to three wrong bits still tell. None at four.
    /// (The receiver needs the length before the frame can be corrected.)
    pub fn from_byte(b: u8) -> Option<Kind> {
        match (b ^ Kind::Standard.byte()).count_ones() {
            0..=3 => Some(Kind::Standard),
            4 => None,
            _ => Some(Kind::Extended),
        }
    }

    pub fn byte(self) -> u8 {
        match self {
            Kind::Standard => 0x0F,
            Kind::Extended => 0xF0,
        }
    }

    /// The whole frame, bytes.
    pub fn size(self) -> usize {
        match self {
            Kind::Standard => STANDARD,
            Kind::Extended => EXTENDED,
        }
    }
}

/// One block as received.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block<'a> {
    pub id: u8,
    pub data: &'a [u8],
    pub crc_ok: bool,
}

/// A clear frame. Every field comes from the first block of its number whose CRC passes, and has its right length.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a>(&'a [u8]);

impl<'a> Frame<'a> {
    /// None unless it is [`crate::STANDARD`] or [`crate::EXTENDED`] bytes. The header isn't looked at.
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        (bytes.len() == STANDARD || bytes.len() == EXTENDED).then_some(Frame(bytes))
    }

    /// Every block, bad ones too, up to the first that would run past the frame's end.
    pub fn blocks(&self) -> impl Iterator<Item = Block<'a>> + 'a {
        let mut rest = &self.0[FIRST_BLOCK..];
        core::iter::from_fn(move || {
            let (&[id, len], after) = rest.split_first_chunk()?;
            let (data, after) = after.split_at_checked(len as usize)?;
            let (&crc, after) = after.split_first_chunk()?;
            rest = after;
            Some(Block { id, data, crc_ok: crc16(data) == u16::from_le_bytes(crc) })
        })
    }

    /// The first block of this number with a good CRC.
    pub fn block(&self, id: u8) -> Option<&'a [u8]> {
        self.blocks().find(|b| b.id == id && b.crc_ok).map(|b| b.data)
    }

    /// That block as fields, when it has exactly their length.
    fn fields<const N: usize>(&self, id: u8) -> Option<Fields<'a>> {
        self.block(id).filter(|d| d.len() == N).map(Fields)
    }

    pub fn status(&self) -> Option<Status> {
        let mut d = self.fields::<40>(id::STATUS)?;
        Some(Status {
            number: d.u16(),
            serial: d.take(),
            battery_dv: d.u8(),
            bits: d.u16(),
            flags: d.u16(),
            crypto: d.u8(),
            board_c: d.u8() as i8,
            errors: d.u16(),
            heater: d.u16(),
            power: d.u8(),
            last_piece: d.u8(),
            piece_index: d.u8(),
            piece: d.take(),
        })
    }

    /// The measurements, from either block: the short one leaves pressure zero.
    pub fn meas(&self) -> Option<Meas> {
        let whole = self.fields::<42>(id::MEAS);
        let sensors = if whole.is_some() { 4 } else { 3 };
        let mut d = whole.or_else(|| self.fields::<27>(id::MEAS_SHORT))?;
        let mut m = Meas::default();
        for c in m.counts[..sensors].iter_mut().flatten() {
            let [low, mid, high] = d.take();
            *c = u32::from_le_bytes([low, mid, high, 0]);
        }
        if sensors == 4 {
            d.u16();
            m.pressure_sensor_cc = d.u16() as i16;
        }
        Some(m)
    }

    pub fn gps_time(&self) -> Option<GpsTime> {
        let mut d = self.fields::<30>(id::GPS_INFO)?;
        let (week, ms_of_week) = (d.u16(), u32::from_le_bytes(d.take()));
        Some(GpsTime { week, ms_of_week, satellites: core::array::from_fn(|_| (d.u8(), d.u8())) })
    }

    /// The position, from either block; None too when the sonde has no fix (all zero, or fewer than four satellites
    /// where the block counts them: the newer one doesn't).
    pub fn position(&self) -> Option<Position> {
        let gps = self.fields::<21>(id::GPS_POSITION);
        let counted = gps.is_some();
        let mut d = gps.or_else(|| self.fields::<38>(id::GNSS_POSITION))?;
        let mut p = Position {
            cm: core::array::from_fn(|_| i32::from_le_bytes(d.take())),
            cm_s: core::array::from_fn(|_| d.u16() as i16),
            ..Position::default()
        };
        if counted {
            (p.satellites, p.speed_accuracy, p.pdop_d) = (d.u8(), d.u8(), d.u8());
        }
        ((p.satellites >= 4 || !counted) && p.cm != [0; 3]).then_some(p)
    }

    /// Whether it has a position block known here, with a fix or without.
    pub fn has_position(&self) -> bool {
        self.fields::<21>(id::GPS_POSITION).is_some() || self.fields::<38>(id::GNSS_POSITION).is_some()
    }

    /// The newer position block's date. GPS time or UTC: the two decoders that read it disagree (one takes 18 s
    /// off, the other none).
    pub fn date(&self) -> Option<Date> {
        let mut d = self.fields::<38>(id::GNSS_POSITION)?;
        d.take::<18>();
        Some(Date { year: d.u16(), month: d.u8(), day: d.u8(), hour: d.u8(), minute: d.u8(), second: d.u8(), centis: d.u8() })
    }

    /// Add-on sensors' text, one item a block.
    pub fn xdata(&self) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.blocks().filter(|b| b.id == id::XDATA && b.crc_ok).map(|b| b.data)
    }

    /// An encrypted sonde: its number and battery can be read, its position and measurements can't.
    pub fn encrypted(&self) -> bool {
        self.status().is_some_and(|s| matches!(s.crypto, 3 | 4)) || self.block(id::CRYPTO).is_some()
    }
}

/// A block's data read from its start. The caller has checked the length: reading past it panics.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (&v, rest) = self.0.split_first_chunk().unwrap();
        self.0 = rest;
        v
    }

    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }
}

/// Block 0x79: who it is and how it is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Counts up by one a frame, a frame a second.
    pub number: u16,
    /// ASCII; padded with spaces when shorter.
    pub serial: [u8; 8],
    /// Tenths of a volt.
    pub battery_dv: u8,
    pub bits: u16,
    /// Bit 0 in flight, bit 1 coming down, bit 12 battery low.
    pub flags: u16,
    /// 0 on every civil sonde; 3 and 4 are the RS41-SGM's encrypted modes.
    pub crypto: u8,
    /// The circuit board's temperature, °C.
    pub board_c: i8,
    pub errors: u16,
    pub heater: u16,
    /// 0 to 7.
    pub power: u8,
    /// The last calibration piece's index (50) and this frame's piece.
    pub last_piece: u8,
    pub piece_index: u8,
    pub piece: [u8; 16],
}

impl Status {
    /// The serial without its padding; None when it has anything but printable ASCII.
    pub fn serial(&self) -> Option<&str> {
        let end = self.serial.iter().rposition(|&c| c != b' ')? + 1;
        printable(&self.serial[..end])
    }

    pub fn in_flight(&self) -> bool {
        self.flags & 1 != 0
    }

    pub fn descending(&self) -> bool {
        self.flags & 1 << 1 != 0
    }

    pub fn battery_low(&self) -> bool {
        self.flags & 1 << 12 != 0
    }
}

/// The bytes as text when all of them are printable ASCII: what comes off the air goes on a screen and into a log.
pub(crate) fn printable(b: &[u8]) -> Option<&str> {
    core::str::from_utf8(b).ok().filter(|s| s.bytes().all(|c| (b' '..=b'~').contains(&c)))
}

/// Blocks 0x7A and 0x7F: what the sensors read, before calibration ([`crate::Calib`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meas {
    /// Air temperature, humidity, the humidity sensor's temperature, pressure: each the sensor's count, then those of
    /// its low and its high reference. 24 bits.
    pub counts: [[u32; 3]; 4],
    /// The pressure sensor's temperature, hundredths of °C.
    pub pressure_sensor_cc: i16,
}

/// 1980-01-06, seconds since 1970.
const GPS_EPOCH: u32 = 315_964_800;
const WEEK_S: u32 = 7 * 86_400;

/// Block 0x7C: GPS time, and the satellites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpsTime {
    /// Counted from 1980 without the 1024-week wrap.
    pub week: u16,
    pub ms_of_week: u32,
    /// PRN and signal quality; PRN 0 for an empty place.
    pub satellites: [(u8, u8); 12],
}

impl GpsTime {
    /// UTC seconds since 1970, given the leap seconds GPS is ahead by (18 since 2017). A nonsense week wraps round.
    pub fn unix(&self, leap: u32) -> u32 {
        GPS_EPOCH.wrapping_add((self.week as u32).wrapping_mul(WEEK_S)).wrapping_add(self.ms_of_week / 1000).wrapping_sub(leap)
    }

    /// The other way: no satellites, and the epoch for a time before it.
    pub fn from_unix(utc: u32, leap: u32) -> GpsTime {
        let s = utc.saturating_add(leap).saturating_sub(GPS_EPOCH);
        GpsTime { week: (s / WEEK_S) as u16, ms_of_week: s % WEEK_S * 1000, ..GpsTime::default() }
    }

    /// The same time in the calendar, still GPS time. (Up to 2100; a nonsense week gives a date some days off.)
    pub fn date(&self) -> Date {
        let s = self.ms_of_week / 1000;
        // days since 1 March 1976, in fours of years that end with their leap day
        let days = self.week as u32 * 7 + s / 86_400 + 1_406;
        let (fours, rest) = (days / 1_461, days % 1_461);
        let y = (rest / 365).min(3);
        let day = rest - y * 365;
        let m = (5 * day + 2) / 153; // from March
        let month = if m < 10 { m + 3 } else { m - 9 };
        Date {
            year: (1976 + 4 * fours + y + (month <= 2) as u32) as u16,
            month: month as u8,
            day: (day - (153 * m + 2) / 5 + 1) as u8,
            hour: (s / 3_600 % 24) as u8,
            minute: (s / 60 % 60) as u8,
            second: (s % 60) as u8,
            centis: (self.ms_of_week / 10 % 100) as u8,
        }
    }
}

/// A date and time of day, as block 0x82 has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Date {
    pub year: u16,
    /// From 1, as the day.
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub centis: u8,
}

/// Blocks 0x7B and 0x82: where it is and how it moves, in earth-fixed axes (WGS84 ECEF).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Position {
    pub cm: [i32; 3],
    pub cm_s: [i16; 3],
    /// These three are 0 from block 0x82, which has none of them.
    pub satellites: u8,
    /// The speed's accuracy, as the sonde gives it.
    pub speed_accuracy: u8,
    /// Position dilution of precision, tenths.
    pub pdop_d: u8,
}

/// Latitude and longitude, 1e-7 degree (the GPS's units), and height above the ellipsoid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lla {
    pub lat_e7: i32,
    pub lon_e7: i32,
    pub alt_m: i32,
}

/// How it moves over the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Motion {
    pub speed_cm_s: u32,
    /// Degrees from true north, 0 to 359.
    pub course: u16,
    /// Up is positive.
    pub climb_cm_s: i32,
}

impl Position {
    pub fn lla(&self) -> Lla {
        let (lat_e7, lon_e7, alt_m) = geo::place(self.cm);
        Lla { lat_e7, lon_e7, alt_m }
    }

    pub fn motion(&self) -> Motion {
        let (speed_cm_s, course, climb_cm_s) = geo::movement(self.cm, self.cm_s);
        Motion { speed_cm_s, course, climb_cm_s }
    }

    /// The block for a place and a movement: what a frame of ours says.
    pub fn from_lla(at: Lla, moving: Motion, satellites: u8) -> Position {
        let up = geo::Up::at(at.lat_e7, at.lon_e7);
        Position {
            cm: up.earth_axes(at.alt_m),
            cm_s: up.earth_movement(moving.speed_cm_s, moving.course, moving.climb_cm_s),
            satellites,
            ..Position::default()
        }
    }
}
