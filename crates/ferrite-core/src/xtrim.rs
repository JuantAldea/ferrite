//! The user's crystal trim (CAL-12, CAL-17, CAL-18; MENU 0 9 9 4): what the owner adds to the factory's
//! ([`crate::txcal::factory_trim`]) to put the BK4829s' clock right, for receive and transmit on both bands. Kept in
//! tenths of a ppm, apart from the calibration, which is never written. A radio whose clock is fast tunes too high,
//! so it needs a trim below 0: 1.8 ppm fast is set right by -1.8.

use crate::freq::Freq10;
use crate::txcal::TRIM_MAX;

/// CAL-18: the largest trim, 20.0 ppm either way, in tenths.
pub const MAX: i16 = 200;

/// A trim in the chip word's units ([`crate::txcal::trimmed`]'s k, 43.55 a ppm), to the nearest one, within
/// ±[`MAX`]. 0 is 0: every frequency exactly as without a trim.
pub const fn units(tenths: i16) -> i16 {
    let t = if tenths > MAX {
        MAX
    } else if tenths < -MAX {
        -MAX
    } else {
        tenths
    } as i32;
    let half = if t < 0 { -500 } else { 500 };
    ((t * 4355 + half) / 1000) as i16
}
const _: () = assert!(units(MAX) == TRIM_MAX && units(-MAX) == -TRIM_MAX);

/// The trim that puts right a clock measured `error` hundredths of a ppm fast with the trim `tenths` in use: to the nearest
/// tenth (5 hundredths go away from 0), within ±[`MAX`].
pub fn corrected(tenths: i16, error: i16) -> i16 {
    let n = tenths as i32 * 10 - error as i32;
    ((n + if n < 0 { -5 } else { 5 }) / 10).clamp(-MAX as i32, MAX as i32) as i16
}

/// How far a trim moves the radio at `f`, in Hz.
pub fn hz(f: Freq10, tenths: i16) -> i32 {
    // f in 10 Hz units and 1e-7 a tenth: f * 10 * t / 1e7
    let n = f as i64 * tenths as i64;
    ((n + if n < 0 { -500_000 } else { 500_000 }) / 1_000_000) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freq::mhz;
    use crate::txcal::trimmed;

    /// CAL-18: ±20.0 ppm is the factory trim's own limit; past it, held there; 0 is no trim at all.
    #[test]
    fn units_and_limits() {
        assert_eq!((units(0), units(200), units(-200)), (0, 871, -871));
        assert_eq!((units(201), units(i16::MAX), units(i16::MIN)), (871, 871, -871));
        assert_eq!((units(10), units(-10), units(1), units(-1)), (44, -44, 4, -4), "43.55 a ppm, to the nearest");
        for t in -MAX..MAX {
            assert!(units(t) < units(t + 1), "{t}: every step moves the chip");
            assert_eq!(units(-t), -units(t), "{t}: the same both ways");
        }
    }

    /// The word the chip gets is within 0.02 ppm of the trim asked for (half a unit, and the word's own 10 Hz steps), for
    /// both signs, on both bands.
    #[test]
    fn moves_by_what_it_says() {
        for f in [mhz(145) + 50_000, mhz(223), mhz(433) + 92_000, mhz(446) + 625, mhz(520)] {
            for t in -MAX..=MAX {
                let got = (trimmed(f, units(t)) as i64 - f as i64) * 10;
                assert!((got - hz(f, t) as i64).abs() as f64 <= 12.0 + f as f64 * 10.0 * 0.0125e-6, "{f} at {t}: {got} Hz, not {}", hz(f, t));
            }
            assert_eq!(trimmed(f, units(0)), f);
        }
        assert_eq!((hz(mhz(446), 10), hz(mhz(446), -18), hz(mhz(145), 1)), (446, -803, 15));
        assert_eq!(hz(mhz(1300), -MAX), -26_000, "no overflow at the top of receive");
    }

    /// A measured error corrected: rounded to the nearest 0.1 ppm, up or down, on top of the trim it was measured with.
    #[test]
    fn corrected_to_the_nearest_tenth() {
        for (tenths, error, want) in [
            (0, 0, 0), (0, 4, 0), (0, -4, 0), (0, 5, -1), (0, -5, 1), (0, 8, -1), (0, 14, -1), (0, 15, -2), (0, 180, -18), (0, -176, 18),
            (-1, -1, -1), (-1, 7, -2), (-1, -9, 0), (-18, 3, -18), (3, 30, 0), (195, -100, MAX), (-195, 100, -MAX), (MAX, i16::MIN, MAX), (-MAX, i16::MAX, -MAX),
        ] {
            assert_eq!(corrected(tenths, error), want, "{tenths} tenths, {error} hundredths fast");
        }
    }

    /// A fast radio: its clock 1.8 ppm up, so what it tunes is 1.8 ppm too high. -1.8 puts it right.
    #[test]
    fn a_fast_radio_needs_a_trim_below_zero() {
        let f = mhz(446);
        let on_air = |word: Freq10| word as f64 * 10.0 * (1.0 + 1.8e-6);
        assert!((on_air(f) - 446e6).abs() > 800.0);
        assert!((on_air(trimmed(f, units(-18))) - 446e6).abs() < 15.0);
    }
}
