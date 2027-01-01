//! When each byte from the GPS module came, by the radio's own clock (`ferrite_core::gpsclock::bits`): for the crystal trim's
//! check against GPS (MENU 0 9 9 4) and the bench's `gps rate`.
//!
//! - **The interrupt's time:** the UART's receive interrupt comes in the middle of a byte's stop bit. It notes the
//!   microsecond counter (TMR7) and the time driver's count (TMR3, for gaps longer than the 65 ms the first one spans).
//! - **The edge's time:** TMR2, which dims the keypad light, also captures its count at a falling edge of PB11, the
//!   module's line, on channel 4 (8.3 ns, whatever the interrupt's delay): the first one after the last reading, so a
//!   byte's start (seen on the radio, Jan 1, 2027). TMR2's full remap (IOMUX_REMAP bits 9-8 =
//!   11) is what puts channel 4 there, and it keeps channel 2, the light, on PB3. Channel 3 lands on PB10, the UART's
//!   TX, and stays off; channel 1 on PA15 as before. So the light runs on, and nothing else moves (read back
//!   on the radio, Jan 1, 2027).
//! - **Only at the normal speed:** a speed switch restarts TMR2, so what came across one is thrown away; while the
//!   test is on, the governor keeps the speed up (`ON`).
use super::regs::*;
use super::{clock, modify, rd, wr};
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use ferrite_core::gpsclock::bits::{Rate, Stamp, PER_US};

/// The test is on: the interrupt notes each byte.
static ON: AtomicBool = AtomicBool::new(false);
/// 133 ms of bytes: the GPS task takes them every 50.
const N: u32 = 128;
/// A byte's microseconds (the top half) and time driver's count, and its edge's.
static TIMES: [AtomicU32; N as usize] = [const { AtomicU32::new(0) }; N as usize];
static EDGES: [AtomicU16; N as usize] = [const { AtomicU16::new(0) }; N as usize];
/// Notes ever put in (the interrupt's) and taken out (the GPS task's).
static PUT: AtomicU32 = AtomicU32::new(0);
static TAKEN: AtomicU32 = AtomicU32::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);
/// The speed switches when the notes were last taken out.
static SWITCHES: AtomicU32 = AtomicU32::new(0);

/// CM2: channel 4 an input on its own pin (C4C 01), an edge taken after 8 steady counts (C4DF 0011).
const CM2_C4_IN: u32 = 3 << 12 | 1 << 8;
/// CCTRL: channel 4 on (bit 12), at falling edges (bit 13).
const CCTRL_C4_FALL: u32 = 1 << 12 | 1 << 13;

fn remap(mux: u32) {
    critical_section::with(|_| modify(IOMUX_REMAP, IOMUX_TMR2_MUX_MASK | IOMUX_SWJTAG_MASK, mux | IOMUX_SWJTAG_SWD_ONLY));
}

/// It is on: the timers are to keep their normal speed, and the chip its tone.
#[inline(always)] // (fast code asks: memory.x has this module's name in the slow flash)
pub fn on() -> bool {
    ON.load(Relaxed)
}

pub fn start() {
    if crate::board::HAS_KEYPAD_LIGHT {
        remap(IOMUX_TMR2_MUX_PB3_PB11);
        wr(TMR2 + TMR_CM2, CM2_C4_IN);
        modify(TMR2 + TMR_CCTRL, 0, CCTRL_C4_FALL);
    }
    TAKEN.store(PUT.load(Relaxed), Relaxed);
    LOST.store(0, Relaxed);
    ON.store(true, Relaxed);
}

pub fn stop() {
    if ON.swap(false, Relaxed) && crate::board::HAS_KEYPAD_LIGHT {
        modify(TMR2 + TMR_CCTRL, CCTRL_C4_FALL, 0);
        wr(TMR2 + TMR_CM2, 0);
        remap(IOMUX_TMR2_MUX_PB3);
    }
}

/// From the UART's interrupt: a byte came. (Not from a speed switch's look at the ports: what came across one is thrown away.)
#[inline(always)]
pub(super) fn note() {
    if !on() {
        return;
    }
    let (us, tick, cap) = (super::time::us16(), rd(TMR3 + TMR_CVAL) as u16, rd(TMR2 + TMR_C4DT) as u16);
    let at = PUT.load(Relaxed);
    if at.wrapping_sub(TAKEN.load(Acquire)) >= N {
        LOST.store(LOST.load(Relaxed).wrapping_add(1), Relaxed);
        return;
    }
    let i = (at % N) as usize;
    TIMES[i].store((us as u32) << 16 | tick as u32, Relaxed);
    EDGES[i].store(cap, Relaxed);
    PUT.store(at.wrapping_add(1), Release);
}

/// The GPS task's look: what came since the last one, into `r`.
pub fn take(r: &mut Rate) {
    let switches = clock::SWITCHES.load(Relaxed);
    let steady = switches == SWITCHES.swap(switches, Relaxed) && clock::tree().tmr_hz() == PER_US as u32 * 1_000_000;
    if !steady {
        r.cut();
        r.report.slow = r.report.slow.saturating_add(1);
    }
    let to = PUT.load(Acquire);
    let mut at = TAKEN.load(Relaxed);
    while at != to {
        let i = (at % N) as usize;
        let (times, cap) = (TIMES[i].load(Relaxed), EDGES[i].load(Relaxed));
        if steady {
            r.push(Stamp { us: (times >> 16) as u16, tick: times as u16, cap });
        }
        at = at.wrapping_add(1);
        TAKEN.store(at, Release);
    }
    r.report.lost = LOST.load(Relaxed).min(u16::MAX as u32) as u16;
}
