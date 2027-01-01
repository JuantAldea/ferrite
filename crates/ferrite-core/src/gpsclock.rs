//! The radio's 26 MHz crystal against GPS, without a 1PPS: three crystals compared two by two over the same minute. The
//! chip's tone by the MCU's clock ([`chip`]: 26 MHz less 8 MHz), the GPS module's serial bits by the MCU's clock ([`bits`]:
//! 8 MHz less the module's), and the module's own word on itself ([`module`]: the module's less GPS). Added up, the two in
//! between are gone, however they drift.
//!
//! [`minutes`] puts the three side by side, and [`line`] is the straight line the first two are. [`bench`] is the test that
//! tries it, `gps rate`; the adding up is the computer's (tools/gpsclock.py).
//!
//! Pure logic: nothing of the radio. Ten thousandths of a ppm throughout.

pub mod bench;
pub mod bits;
pub mod chip;
pub mod line;
pub mod minutes;
pub mod module;
