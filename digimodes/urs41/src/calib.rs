//! The calibration a sonde repeats: 51 pieces of 16 bytes, one a frame, so 51 seconds at the best.

use crate::frame::{printable, Meas, Status};

pub const PIECES: usize = 51;

/// Where things are in it. A temperature sensor's curve is three coefficients of its resistance, then the trim of that;
/// six coefficients of the correction follow it ([`CORRECTION`] from its start).
const FREQUENCY: usize = 0x002;
const RESISTORS: usize = 0x03D;
const CAPACITORS: usize = 0x045;
const AIR_CURVE: usize = 0x04D;
const CORRECTION: usize = 0x010;
/// The humidity sensor: its capacitance when dry, pF, and a gain; then humidity by that (7 powers) and its temperature (6
/// powers in each).
const FILM: usize = 0x075;
const FILM_MAP: usize = 0x07D;
const FILM_CURVE: usize = 0x125;
const MODEL: usize = 0x218;
/// Pressure: for each power of the sensor's temperature, how many powers of its count there are and where; and the
/// count's scale.
const PRESSURE: [(usize, usize); 4] = [(0x25E, 6), (0x27A, 4), (0x28A, 4), (0x29A, 3)];
const PRESSURE_SCALE: usize = 0x276;
/// What the air's pressure does to the humidity sensor: three coefficients, and four powers of its temperature for each.
const THIN_AIR: usize = 0x2A6;
const THIN_AIR_MAP: usize = 0x2BA;

/// The pieces those lie in, all that is kept of the 816 bytes: 496. The others are only counted.
#[rustfmt::skip]
static KEPT: [u8; 31] = [
    0, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20,
    33, 34, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46,
];

/// Where piece `i` is among the [`KEPT`].
fn kept(i: usize) -> Option<usize> {
    KEPT.iter().position(|&k| k as usize == i)
}

/// One sonde's calibration as it comes in, in any order.
#[derive(Clone, Debug)]
pub struct Calib {
    serial: [u8; 8],
    /// A bit for each piece that is here.
    have: u64,
    bytes: [[u8; 16]; KEPT.len()],
}

impl Calib {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Calib { serial: [0; 8], have: 0, bytes: [[0; 16]; KEPT.len()] }
    }

    /// Takes a frame's piece. Another sonde's serial starts again from nothing; an index past the last is dropped.
    /// Whether it was new.
    pub fn add(&mut self, status: &Status) -> bool {
        if status.serial != self.serial {
            self.serial = status.serial;
            self.have = 0;
        }
        let i = status.piece_index as usize;
        if i >= PIECES {
            return false;
        }
        // (one already here is written again, with the same)
        if let Some(k) = kept(i) {
            self.bytes[k] = status.piece;
        }
        let new = self.have & 1 << i == 0;
        self.have |= 1 << i;
        new
    }

    /// The sonde whose calibration this is.
    pub fn serial(&self) -> [u8; 8] {
        self.serial
    }

    /// How many of the [`PIECES`] are here.
    pub fn pieces(&self) -> usize {
        self.have.count_ones() as usize
    }

    /// `N` bytes from `at`, when all the pieces they lie in are here.
    fn get<const N: usize>(&self, at: usize) -> Option<&[u8; N]> {
        let first = kept(at / 16)?;
        // (a value over two or three pieces: they are neighbours in KEPT too)
        let here = (at / 16..=(at + N - 1) / 16).all(|i| self.have & 1 << i != 0);
        here.then(|| self.bytes.as_flattened()[first * 16 + at % 16..].first_chunk()).flatten()
    }

    fn float(&self, at: usize) -> Option<f32> {
        self.get(at).map(|b| f32::from_le_bytes(*b))
    }

    /// The sonde's model, such as "RS41-SG", once its pieces are here.
    pub fn model(&self) -> Option<&str> {
        let name = self.get::<10>(MODEL)?;
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        printable(&name[..end]).map(|n| n.trim_end_matches(' ')).filter(|n| !n.is_empty())
    }

    /// The frequency it was set to send on, kHz. (The field reaches 400 to 410.24 MHz; None at 0.)
    pub fn frequency_khz(&self) -> Option<u32> {
        // steps of 10 kHz / 64
        let steps = u16::from_le_bytes(*self.get(FREQUENCY)?);
        (steps != 0).then_some(400_000 + (steps as u32 * 10 + 32) / 64)
    }

    /// The air's temperature, °C, once the pieces it needs are here. None too when the counts make no sense.
    pub fn temperature(&self, meas: &Meas) -> Option<f32> {
        self.corrected(meas.counts[0], AIR_CURVE)
    }

    /// The humidity sensor's own temperature, °C, as it reads: [`Calib::humidity`] corrects it.
    pub fn humidity_sensor_temperature(&self, meas: &Meas) -> Option<f32> {
        possible(self.curve(meas.counts[2], FILM_CURVE)?)
    }

    /// The air's relative humidity over water, %, 0 to 100, once pieces 3 to 20 and 42 to 46 are here. None too when the
    /// counts make no sense, or when neither the sonde's own pressure is known nor its height, `alt_m`: the sensor
    /// reads otherwise in thin air.
    pub fn humidity(&self, meas: &Meas, alt_m: Option<i32>) -> Option<f32> {
        let (air, film) = (self.temperature(meas)?, self.corrected(meas.counts[2], FILM_CURVE)?);
        let bar = self.pressure(meas).or_else(|| alt_m.map(standard_pressure))? / 1000.0;
        // a capacitor whose plastic film takes up water: how far it is from dry
        let wet = (self.between(meas.counts[1], CAPACITORS)? / self.float(FILM)? - 1.0) * self.float(FILM + 4)?;
        let warm = (film - 20.0) / 180.0;
        // less what thinner air than the factory's 1000 hPa adds
        let (mut added, mut power) = (0.0, 1.0);
        for i in 0..3 {
            let k = self.float(THIN_AIR + 4 * i)?;
            added += self.poly(THIN_AIR_MAP + 16 * i, 4, warm)? * k * (bar / (1.0 + k * bar) - power / (1.0 + k));
            power *= wet;
        }
        let wet = wet - added;
        let mut rh = 0.0;
        for i in (0..7).rev() {
            rh = rh * wet + self.poly(FILM_MAP + 24 * i, 6, warm)?;
        }
        // that is at the film, which the sonde heats: the same water is another share of what the air could hold
        let rh = rh * vapour_ratio(film, air);
        // (a little under 0 or over 100 is the sensor's error; far off, or NaN, is nonsense)
        (-20.0..=120.0).contains(&rh).then(|| rh.clamp(0.0, 100.0))
    }

    /// The air's pressure, hPa, from a sonde that has a sensor for it (RS41-SGP), once pieces 33, 34 and 37 to 42 are
    /// here. None too when the counts make no sense, and from the newer blocks, which have none.
    pub fn pressure(&self, meas: &Meas) -> Option<f32> {
        if !self.model()?.starts_with("RS41-SGP") {
            return None;
        }
        let x = self.float(PRESSURE_SCALE)? / part(meas.counts[3])?;
        let mut hpa = 0.0;
        for (at, powers) in PRESSURE.into_iter().rev() {
            hpa = hpa * (meas.pressure_sensor_cc as f32 / 100.0) + self.poly(at, powers, x)?;
        }
        (1.0..=1100.0).contains(&hpa).then_some(hpa)
    }

    /// The polynomial of `powers` coefficients from `at`, the lowest power's first, at `x`.
    fn poly(&self, at: usize, powers: usize, x: f32) -> Option<f32> {
        let mut y = 0.0;
        for i in (0..powers).rev() {
            y = y * x + self.float(at + 4 * i)?;
        }
        Some(y)
    }

    /// What a count measures, by its two references, whose values are at `at`.
    fn between(&self, counts: [u32; 3], at: usize) -> Option<f32> {
        let (low, high) = (self.float(at)?, self.float(at + 4)?);
        Some(low + (high - low) * part(counts)?)
    }

    /// A platinum sensor's temperature by the curve at `at`: its count lies between those of two known resistors.
    fn curve(&self, counts: [u32; 3], at: usize) -> Option<f32> {
        self.poly(at, 3, self.between(counts, RESISTORS)? * self.float(at + 12)?)
    }

    /// The same with the sonde's own correction.
    fn corrected(&self, counts: [u32; 3], at: usize) -> Option<f32> {
        let t = self.curve(counts, at)?;
        possible(t + self.poly(at + CORRECTION, 6, t)?)
    }
}

/// Where a sensor's count lies between those of its low and its high reference: 0 to 1, past them for some sensors. None
/// when the two are the same.
fn part([now, low, high]: [u32; 3]) -> Option<f32> {
    // (24-bit counts: their differences are exact)
    (low != high).then_some((now as f32 - low as f32) / (high as f32 - low as f32))
}

/// A temperature a sonde could be at. The rest, NaN too, are counts or a calibration that make no sense.
fn possible(t: f32) -> Option<f32> {
    (-150.0..=100.0).contains(&t).then_some(t)
}

/// How much more water vapour saturates air at `a` than at `b`, both °C, over water (Hyland and Wexler, 1983): the slope of
/// their equation's logarithm summed from one to the other, so that no logarithm is needed.
fn vapour_ratio(a: f32, b: f32) -> f32 {
    const ZERO_C: f32 = 273.15;
    let slope = |k: f32| (5_800.220_7 / k + 6.545_967) / k - 0.048_640_24 + (8.352_953_6e-5 - 4.335_628e-8 * k) * k;
    exp(area(slope, b + ZERO_C, a + ZERO_C))
}

/// The standard atmosphere's pressure at a height in metres, hPa: near enough for what it does to the humidity sensor.
fn standard_pressure(alt_m: i32) -> f32 {
    /// Each layer's top, metres, and how much warmer each metre in it is.
    static LAYERS: [(f32, f32); 4] = [(11_000.0, -0.0065), (20_000.0, 0.0), (32_000.0, 0.001), (100_000.0, 0.0028)];
    let alt = alt_m as f32;
    let (mut base, mut kelvin, mut sum) = (0.0, 288.15, 0.0);
    for (top, lapse) in LAYERS {
        sum += area(|h| 1.0 / (kelvin + lapse * (h - base)), base, alt.min(top));
        if alt <= top {
            break;
        }
        (kelvin, base) = (kelvin + lapse * (top - base), top);
    }
    // (gravity over the gas constant of air)
    1013.25 * exp(-0.034_163_2 * sum)
}

/// The area under `f` between two places (Simpson's rule, four steps: these curves are smooth).
fn area(f: impl Fn(f32) -> f32, from: f32, to: f32) -> f32 {
    let step = (to - from) / 4.0;
    let at = |i: f32| f(from + i * step);
    (at(0.0) + 4.0 * (at(1.0) + at(3.0)) + 2.0 * at(2.0) + at(4.0)) * step / 3.0
}

/// e to the power `x`, to a millionth of it within ±10, where these sums stay, and to 1e-5 within ±80; past those as at
/// them. (`core` has none.)
fn exp(x: f32) -> f32 {
    use core::f32::consts::{LN_2, LOG2_E};
    let x = x.clamp(-80.0, 80.0);
    // a power of two, and what is left of it: at most half of ln 2 either way
    let n = (x * LOG2_E + if x < 0.0 { -0.5 } else { 0.5 }) as i32;
    let r = x - n as f32 * LN_2;
    let mut y = 1.0;
    for i in (1..=7).rev() {
        y = 1.0 + y * r / i as f32;
    }
    y * f32::from_bits(((127 + n) as u32) << 23)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the standard library, and the equations as they are written, in double precision.
    #[test]
    fn its_own_mathematics() {
        for i in -800..=800 {
            let x = i as f32 / 10.0;
            let near = if x.abs() <= 10.0 { 1e-6 } else { 1e-5 };
            assert!((exp(x) as f64 / (x as f64).exp() - 1.0).abs() < near, "{x}");
        }
        assert!(exp(f32::NAN).is_nan() && exp(f32::INFINITY).is_finite() && exp(f32::NEG_INFINITY) > 0.0);
        let vapour = |c: f64| {
            let k = c + 273.15;
            (-5800.2206 / k + 1.3914993 + 6.5459673 * k.ln() - 0.048640239 * k + 4.1764768e-5 * k * k - 1.4452093e-8 * k * k * k).exp()
        };
        for air in -90..=50 {
            for film in air - 20..=air + 40 {
                let want = vapour(film as f64) / vapour(air as f64);
                assert!((vapour_ratio(film as f32, air as f32) as f64 / want - 1.0).abs() < 2e-4, "{film} {air}");
            }
        }
        // the US Standard Atmosphere's own table
        for (m, hpa) in [(-500, 1074.8), (0, 1013.25), (1_500, 845.6), (5_000, 540.2), (11_000, 226.3), (15_000, 120.4), (20_000, 54.75), (32_000, 8.68), (40_000, 2.775)] {
            assert!((standard_pressure(m) / hpa - 1.0).abs() < 2e-3, "{m} m: {}", standard_pressure(m));
        }
    }
}
