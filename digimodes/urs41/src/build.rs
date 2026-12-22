//! Fields to a frame.

use crate::frame::{id, GpsTime, Kind, Meas, Position, Status, FIRST_BLOCK};
use crate::{crc16, rs, EXTENDED, HEADER, STANDARD};

/// A block with no data: its number, length and CRC.
const EMPTY_BLOCK: usize = 4;

/// Puts blocks into a frame one after another. [`Builder::finish`] fills what is left and adds the check bytes.
pub struct Builder<'a> {
    frame: &'a mut [u8],
    at: usize,
}

impl<'a> Builder<'a> {
    /// A new frame in `buf`, whatever was there: its length says which kind. None unless that is
    /// [`crate::STANDARD`] or [`crate::EXTENDED`].
    pub fn new(buf: &'a mut [u8]) -> Option<Self> {
        let kind = match buf.len() {
            STANDARD => Kind::Standard,
            EXTENDED => Kind::Extended,
            _ => return None,
        };
        let mut b = Builder { frame: buf, at: FIRST_BLOCK };
        b.start(kind);
        Some(b)
    }

    fn start(&mut self, kind: Kind) {
        self.frame[..HEADER.len()].copy_from_slice(&HEADER);
        self.frame[FIRST_BLOCK - 1] = kind.byte();
    }

    /// Adds a block. False, and nothing written, when it doesn't fit: 255 bytes of data at most, and what is left
    /// after it must be nothing or enough for an empty block (four bytes).
    #[must_use]
    pub fn block(&mut self, id: u8, data: &[u8]) -> bool {
        let left = (self.frame.len() - self.at).checked_sub(EMPTY_BLOCK + data.len());
        if data.len() > u8::MAX as usize || !left.is_some_and(|l| l == 0 || l >= EMPTY_BLOCK) {
            return false;
        }
        self.write(id, data.len(), |to| to.copy_from_slice(data));
        true
    }

    /// Writes a block that is known to fit; `fill` gives its data.
    fn write(&mut self, id: u8, len: usize, fill: impl FnOnce(&mut [u8])) {
        let b = &mut self.frame[self.at..][..EMPTY_BLOCK + len];
        self.at += b.len();
        b[0] = id;
        b[1] = len as u8;
        let (data, crc) = b[2..].split_at_mut(len);
        fill(data);
        crc.copy_from_slice(&crc16(data).to_le_bytes());
    }

    /// Empty blocks up to the end, then the check bytes. The frame is clear: [`crate::whiten`] it to send it.
    pub fn finish(mut self) {
        loop {
            let left = self.frame.len() - self.at;
            if left == 0 {
                break;
            }
            // one block when it reaches the end; else as much as leaves room for another
            let len = if left <= EMPTY_BLOCK + 255 { left - EMPTY_BLOCK } else { (left - 2 * EMPTY_BLOCK).min(255) };
            self.write(id::EMPTY, len, |to| to.fill(0));
        }
        rs::encode(self.frame);
    }
}

/// A block's data written from its start.
struct Writer<'a>(&'a mut [u8]);

impl Writer<'_> {
    fn put(&mut self, v: &[u8]) {
        let (to, rest) = core::mem::take(&mut self.0).split_at_mut(v.len());
        to.copy_from_slice(v);
        self.0 = rest;
    }
}

/// What a standard frame says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Telemetry {
    pub status: Status,
    pub meas: Meas,
    pub time: GpsTime,
    pub position: Position,
}

impl Telemetry {
    /// A whole clear frame, each block where a real sonde has it (some decoders look only there): status, measurements,
    /// satellites, raw GPS (zeros), position, an empty one.
    pub fn write(&self, frame: &mut [u8; STANDARD]) {
        let (time, p) = (&self.time, &self.position);
        let mut info = [0; 30];
        let mut to = Writer(&mut info);
        to.put(&time.week.to_le_bytes());
        to.put(&time.ms_of_week.to_le_bytes());
        for (prn, quality) in time.satellites {
            to.put(&[prn, quality]);
        }
        let mut place = [0; 21];
        self.place(&mut place).put(&[p.satellites, p.speed_accuracy, p.pdop_d]);
        self.blocks(frame, (id::MEAS, 42), [(id::GPS_INFO, &info), (id::GPS_RAW, &[0; 89]), (id::GPS_POSITION, &place)]);
    }

    /// The same in the newer blocks, all three: measurements without pressure, position with the date, satellites. No
    /// sonde is known to send just these together; every decoder goes through them block by block.
    ///
    /// The date is GPS time, as one decoder takes it. The satellites are only counted (up to 32), and get made-up
    /// numbers, 113 on: there the two decoders that read the block, each its own way, count the same.
    pub fn write_newer(&self, frame: &mut [u8; STANDARD]) {
        let mut place = [0; 38];
        let mut to = self.place(&mut place);
        let d = self.time.date();
        to.put(&d.year.to_le_bytes());
        to.put(&[d.month, d.day, d.hour, d.minute, d.second, d.centis]);

        let mut satellites = [0; 41];
        for i in 0..self.position.satellites.min(32) as usize {
            satellites[18 + i / 8] |= 1 << (i % 8); // a bit each, from byte 4 on for number 1
            satellites[25 + i / 2] |= 7 << (4 * (i % 2)); // how each does: anything but 0
        }
        self.blocks(frame, (id::MEAS_SHORT, 27), [(id::GNSS_POSITION, &place), (id::GNSS_SATELLITES, &satellites)]);
    }

    /// What both position blocks start with; the rest of `block` is still to write.
    fn place<'a>(&self, block: &'a mut [u8]) -> Writer<'a> {
        let mut to = Writer(block);
        for v in self.position.cm {
            to.put(&v.to_le_bytes());
        }
        for v in self.position.cm_s {
            to.put(&v.to_le_bytes());
        }
        to
    }

    /// The frame: status, the measurements in the block given (its number and length), then `rest`.
    fn blocks<const N: usize>(&self, frame: &mut [u8; STANDARD], sensors: (u8, usize), rest: [(u8, &[u8]); N]) {
        let Telemetry { status: s, meas, .. } = self;
        let mut status = [0; 40];
        let mut to = Writer(&mut status);
        to.put(&s.number.to_le_bytes());
        to.put(&s.serial);
        to.put(&[s.battery_dv]);
        to.put(&s.bits.to_le_bytes());
        to.put(&s.flags.to_le_bytes());
        to.put(&[s.crypto, s.board_c as u8]);
        to.put(&s.errors.to_le_bytes());
        to.put(&s.heater.to_le_bytes());
        to.put(&[s.power, s.last_piece, s.piece_index]);
        to.put(&s.piece);

        // (the short block is the long one's start)
        let mut counts = [0; 42];
        let mut to = Writer(&mut counts);
        for c in meas.counts.as_flattened() {
            to.put(&c.to_le_bytes()[..3]);
        }
        to.put(&[0; 2]);
        to.put(&meas.pressure_sensor_cc.to_le_bytes());

        let mut b = Builder { frame, at: FIRST_BLOCK };
        b.start(Kind::Standard);
        for (id, data) in [(id::STATUS, &status[..]), (sensors.0, &counts[..sensors.1])].into_iter().chain(rest) {
            b.write(id, data.len(), |to| to.copy_from_slice(data));
        }
        b.finish();
    }
}

/// The serial a transmission of ours carries: the callsign in capitals, padded with spaces to eight.
///
/// None when it isn't 3 to 8 letters and digits with at least one of each, and None for the shape of a real sonde's
/// (a letter and seven digits, `T1250448`): people chase those, and trackers would put ours on a public map.
pub fn serial_from_callsign(call: &[u8]) -> Option<[u8; 8]> {
    let letters = call.iter().filter(|c| c.is_ascii_alphabetic()).count();
    let digits = call.iter().filter(|c| c.is_ascii_digit()).count();
    let real_sondes = call.first()?.is_ascii_alphabetic() && letters == 1 && digits == 7;
    if !(3..=8).contains(&call.len()) || letters + digits != call.len() || letters == 0 || digits == 0 || real_sondes {
        return None;
    }
    let mut serial = [b' '; 8];
    for (s, c) in serial.iter_mut().zip(call) {
        *s = c.to_ascii_uppercase();
    }
    Some(serial)
}
