//! Made-up sensor readings to send, for a sender without sensors: a receiver shows 21.0 °C, 45 % humidity and 1000 hPa,
//! always the same (no pressure from a frame of the newer blocks, which have none).
//!
//! A frame has only the sensors' counts. A receiver turns them into readings with the calibration, so a made-up one
//! goes with them, a piece a frame: the temperature shows once pieces 3 to 7 are in, the rest within 51 frames ([`Calib`]).
//!
//! [`Calib`]: crate::Calib

use crate::calib::PIECES;
use crate::frame::{Meas, Status};

/// Air temperature and the humidity sensor's: the references are the sonde's 750 and 1100 ohm resistors.
const WARM: [u32; 3] = [238_447, 130_000, 195_000];

/// The counts every frame carries.
pub static MEAS: Meas = Meas {
    // temperature; humidity, between 0 and 47 pF; the humidity sensor's temperature; pressure, halfway
    counts: [WARM, [536_809, 480_000, 540_000], WARM, [400_000, 300_000, 500_000]],
    pressure_sensor_cc: 2_100,
};

/// What is not zero in the calibration. A platinum sensor's nominal curve without trims, and the simplest numbers that
/// make humidity and pressure of the counts above.
const FLOATS: [(usize, f32); 16] = [
    // the references: ohms, picofarads
    (0x03D, 750.0),
    (0x041, 1100.0),
    (0x049, 47.0),
    // air temperature, and the humidity sensor's
    (0x04D, -243.9108),
    (0x051, 0.187654),
    (0x055, 8.2e-6),
    (0x059, 1.0),
    (0x125, -243.9108),
    (0x129, 0.187654),
    (0x12D, 8.2e-6),
    (0x131, 1.0),
    // humidity: 4 (C / 40 pF - 1), in hundreds of a percent
    (0x075, 40.0),
    (0x079, 4.0),
    (0x095, 100.0),
    // pressure: 500 hPa times how much further away the high reference is than the count
    (0x262, 1.0),
    (0x276, 500.0),
];

/// The timers that switch a sonde off: none runs.
const TIMERS: [usize; 3] = [0x027, 0x316, 0x320];

/// The model, which says that there is a pressure sensor.
const MODEL: (usize, &[u8; 8]) = (0x218, b"RS41-SGP");

/// The check of bytes 2 to 0x31F ([`crate::crc16`]), at the start.
const CHECK: u16 = 0xCB60;

static CALIBRATION: [[u8; 16]; PIECES] = {
    let mut c = [[0; 16]; PIECES];
    let mut put = [(0, 0); 2 + 4 * FLOATS.len() + 2 * TIMERS.len() + MODEL.1.len()];
    let mut n = 2;
    [put[0], put[1]] = [(0, CHECK.to_le_bytes()[0]), (1, CHECK.to_le_bytes()[1])];
    let mut i = 0;
    while i < 4 * FLOATS.len() {
        let (at, v) = FLOATS[i / 4];
        put[n] = (at + i % 4, v.to_le_bytes()[i % 4]);
        (n, i) = (n + 1, i + 1);
    }
    i = 0;
    while i < 2 * TIMERS.len() {
        put[n] = (TIMERS[i / 2] + i % 2, 0xFF);
        (n, i) = (n + 1, i + 1);
    }
    i = 0;
    while i < MODEL.1.len() {
        put[n] = (MODEL.0 + i, MODEL.1[i]);
        (n, i) = (n + 1, i + 1);
    }
    i = 0;
    while i < n {
        c[put[i].0 / 16][put[i].0 % 16] = put[i].1;
        i += 1;
    }
    c
};

/// The status of frame `number` from `serial`: 3.0 V, 21 °C inside, and that frame's piece of the calibration.
pub fn status(serial: [u8; 8], number: u16) -> Status {
    let piece = number as usize % PIECES;
    Status {
        serial,
        number,
        battery_dv: 30,
        board_c: 21,
        last_piece: PIECES as u8 - 1,
        piece_index: piece as u8,
        piece: CALIBRATION[piece],
        ..Status::default()
    }
}
