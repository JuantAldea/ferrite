//! The Gaussian bit pulse of GMSK and GFSK at BT 0.5: NRZ bits to a frequency, a sample at a time.

/// The filter's bandwidth in bit rates.
pub const BT: f64 = 0.5;
/// [`PULSE`]'s points a bit; it spans 3 bits (one bit's pulse, from 1.5 bits before its centre to 1.5 after).
pub const RES: usize = 64;
const LEN: usize = 3 * RES + 1;

/// One bit's pulse, Q15 (32767 for a long run of one bit), from 1.5 bits before the bit's centre to 1.5 after, [`RES`]
/// points a bit. A `static`: read per sample (fast flash).
pub static PULSE: [i16; LEN] = pulse();

/// erf, for the table (a series to |x| 4.5; beyond, 1 to within 2e-10).
const fn erf(x: f64) -> f64 {
    if x > 4.5 {
        return 1.0;
    }
    if x < -4.5 {
        return -1.0;
    }
    // 2 / sqrt(pi) * sum (-1)^n x^(2n+1) / (n! (2n+1))
    let mut term = x; // (-1)^n x^(2n+1) / n!
    let mut sum = x;
    let mut n = 1;
    while n < 120 {
        term = -term * x * x / n as f64;
        sum += term / (2 * n + 1) as f64;
        n += 1;
    }
    sum * core::f64::consts::FRAC_2_SQRT_PI
}

const fn pulse() -> [i16; LEN] {
    // A bit's frequency pulse: a unit rectangle one bit wide through a Gaussian: 0.5 (erf((u + 1/2) / s) -
    // erf((u - 1/2) / s)), s = sqrt(2) sigma = sqrt(2 ln 2) / (2 pi BT), u in bits from the bit's centre.
    let s = 1.177_410_022_515_474_7 / (2.0 * core::f64::consts::PI * BT);
    let mut t = [0i16; LEN];
    let mut j = 0;
    while j < LEN {
        let u = j as f64 / RES as f64 - 1.5;
        let p = 0.5 * (erf((u + 0.5) / s) - erf((u - 0.5) / s));
        t[j] = (p * 32767.0 + 0.5) as i16;
        j += 1;
    }
    t
}

/// The level at `phase` of a bit (2^32 a bit), Q15 for bits of +-1: the bit before, this one and the one after. A bit
/// of 0 is no signal there.
#[inline]
pub fn level(before: i8, bit: i8, after: i8, phase: u32) -> i32 {
    // The pulses of the bit after, this bit and the bit before, each at its offset in the table.
    let i = (phase >> 26) as usize; // RES = 64 points a bit
    let f = ((phase >> 10) & 0xFFFF) as i32;
    let at = |k: usize| {
        let (a, b) = (PULSE[k] as i32, PULSE[k + 1] as i32);
        a + (((b - a) * f) >> 16)
    };
    after as i32 * at(i) + bit as i32 * at(i + RES) + before as i32 * at(i + 2 * RES)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pulse is symmetric, sums to one over its shifts (a run of one bit at the full level), and peaks under one.
    #[test]
    fn the_pulse() {
        for j in 0..LEN {
            assert_eq!(PULSE[j], PULSE[LEN - 1 - j]);
        }
        for i in 0..RES {
            let sum: i32 = (0..3).map(|d| PULSE[i + d * RES] as i32).sum();
            assert!((sum - 32767).abs() <= 3, "offset {i}: {sum}");
        }
        assert!(PULSE[0] < 10 && PULSE[RES * 3 / 2] < 32767 && PULSE[RES * 3 / 2] > 25000);
    }

    /// A long run is at the full level all through, an edge is halfway where the bits meet, and one bit runs smoothly
    /// into the next.
    #[test]
    fn levels() {
        for phase in (0..=u32::MAX).step_by(0x00F1_2345) {
            assert!((level(1, 1, 1, phase) - 32767).abs() <= 4);
            assert_eq!(level(-1, -1, -1, phase), -level(1, 1, 1, phase));
            assert_eq!(level(0, 0, 0, phase), 0);
        }
        assert!(level(-1, 1, 1, 0).abs() < 200 && level(1, 1, -1, u32::MAX).abs() < 200);
        for bits in 0..16 {
            let b = |i: u32| if bits >> i & 1 != 0 { 1 } else { -1 };
            assert!((level(b(0), b(1), b(2), u32::MAX) - level(b(1), b(2), b(3), 0)).abs() < 20, "{bits:04b}");
        }
    }
}
