//! # urs41
//!
//! Vaisala RS41 radiosonde frames for microcontrollers, both ways: a weather balloon's position and temperature from
//! the receiver's audio, and frames of our own to send. `no_std`, no allocation.
//!
//! - [`Receiver`]: discriminator audio to raw frames, either polarity. [`Bank`]: from audio that a radio has changed.
//! - [`rs`]: the Reed-Solomon code over a whole frame. Too slow for an audio interrupt: run it in a task.
//! - [`Frame`]: a corrected frame's blocks, and their fields: [`Status`], [`Meas`], [`GpsTime`], [`Position`].
//! - [`Calib`]: the calibration a sonde spreads over 51 frames; temperatures, humidity and pressure need it.
//! - [`Builder`] and [`Telemetry`]: fields to a frame. [`Modulator`]: a frame to audio.
//! - [`dummy`]: made-up sensor readings to send.
//!
//! A frame here is always **clear** (de-whitened) unless its name says `air`. On the air it is [`whiten`]ed, and each
//! byte goes least significant bit first.

#![no_std]

pub mod bank;
pub mod build;
pub mod calib;
pub mod dummy;
pub mod frame;
mod geo;
pub mod modulate;
pub mod receive;
pub mod rs;

pub use bank::{Bank, Shape};
pub use build::{serial_from_callsign, Builder, Telemetry};
pub use calib::Calib;
pub use frame::{Block, Date, Frame, GpsTime, Kind, Lla, Meas, Motion, Position, Status};
pub use modulate::{Modulator, TxConfig};
pub use receive::{ring, Raw, Receiver, Rx};

/// Bits a second.
pub const BAUD: u32 = 4800;
/// The alternating bits before each frame, ending in a 1.
pub const PREAMBLE_BITS: u16 = 320;
/// A frame's length in bytes, header included: standard, and extended (with add-on sensors' XDATA).
pub const STANDARD: usize = 320;
pub const EXTENDED: usize = 518;

/// The first eight bytes of every frame, clear.
pub const HEADER: [u8; 8] = [0x86, 0x35, 0xF4, 0x40, 0x93, 0xDF, 0x1A, 0x60];
/// The same bytes as sent: what the receiver looks for.
pub const HEADER_AIR: [u8; 8] = [0x10, 0xB6, 0xCA, 0x11, 0x22, 0x96, 0x12, 0xF8];

/// The whitening sequence, from a frame's first byte, repeated every 64.
pub static MASK: [u8; 64] = [
    0x96, 0x83, 0x3E, 0x51, 0xB1, 0x49, 0x08, 0x98, 0x32, 0x05, 0x59, 0x0E, 0xF9, 0x44, 0xC6, 0x26, //
    0x21, 0x60, 0xC2, 0xEA, 0x79, 0x5D, 0x6D, 0xA1, 0x54, 0x69, 0x47, 0x0C, 0xDC, 0xE8, 0x5C, 0xF1, //
    0xF7, 0x76, 0x82, 0x7F, 0x07, 0x99, 0xA2, 0x2C, 0x93, 0x7C, 0x30, 0x63, 0xF5, 0x10, 0x2E, 0x61, //
    0xD0, 0xBC, 0xB4, 0xB6, 0x06, 0xAA, 0xF4, 0x23, 0x78, 0x6E, 0x3B, 0xAE, 0xBF, 0x7B, 0x4C, 0xC1,
];

/// Clear to air or air to clear (the same XOR), from a frame's first byte.
pub fn whiten(frame: &mut [u8]) {
    for (b, m) in frame.iter_mut().zip(MASK.iter().cycle()) {
        *b ^= m;
    }
}

/// A block's check: CRC-16/CCITT-FALSE (0x1021, from 0xFFFF) over its data, not its number and length; sent low byte
/// first.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { crc << 1 ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}
