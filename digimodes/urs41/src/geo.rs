//! Earth-fixed axes to a place and a movement, and back, in f32 (no `std`, no f64 on the radio).
//!
//! Angles come out as whole 1e-7 degrees: an f32 holds 180° only to about 2 m on the ground, so each is an exact
//! multiple of 45° and an f32 of at most 22.5°. Over a million places up to 40 km high, the worst was 1.2 m across and
//! 2.5 m up from the exact answer.

use core::f32::consts::PI;

/// WGS84: the equator's radius and the pole's, metres; the first eccentricity squared, and the second.
const A: f32 = 6_378_137.0;
const B: f32 = 6_356_752.5;
const E2: f32 = 6.694_38e-3;
const EP2: f32 = 6.739_496_7e-3;

fn abs(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

/// The square root, by Newton's method from a first guess on the bits; 0 for what has none.
fn sqrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut r = f32::from_bits(0x1fbd_1df5 + (x.to_bits() >> 1));
    for _ in 0..3 {
        r = 0.5 * (r + x / r);
    }
    r
}

/// The angle of (x, y) from the x axis in 1e-7 degree, -180° to 180°; 0 for (0, 0).
fn angle_e7(y: f32, x: f32) -> i32 {
    let (ax, ay) = (abs(x), abs(y));
    if ax == 0.0 && ay == 0.0 {
        return 0;
    }
    // within 45° of the nearer axis, then within 22.5° of that or of 45°
    let steep = ay > ax;
    let (n, d) = if steep { (ax, ay) } else { (ay, ax) };
    let (t, base) = if n > 0.414_213_57 * d { ((n - d) / (n + d), 450_000_000) } else { (n / d, 0) };
    let z = t * t;
    // Cephes' atanf
    let a = t + t * z * (((8.053_745e-2 * z - 1.387_768_5e-1) * z + 1.997_771_1e-1) * z - 3.333_295e-1);
    let a = base + (a * (1.8e9 / PI)) as i32;
    let a = if steep { 900_000_000 - a } else { a };
    let a = if x < 0.0 { 1_800_000_000 - a } else { a };
    if y < 0.0 { -a } else { a }
}

/// The sine and cosine of an angle in 1e-7 degree: the nearest quarter turn taken off in whole numbers, then Cephes'
/// polynomials.
fn sin_cos_e7(a: i32) -> (f32, f32) {
    let quarters = (a as i64 + 450_000_000).div_euclid(900_000_000);
    let r = (a as i64 - quarters * 900_000_000) as i32 as f32 * (PI / 1.8e9);
    let z = r * r;
    let s = r + r * z * (-1.666_665_5e-1 + z * (8.332_161e-3 + z * -1.951_529_6e-4));
    let c = 1.0 - 0.5 * z + z * z * (4.166_664_6e-2 + z * (-1.388_731_6e-3 + z * 2.443_315_7e-5));
    match quarters & 3 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// To the nearest whole number.
fn round(x: f32) -> i32 {
    (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i32
}

/// The ellipsoid's radius across the meridian, metres.
fn across(sin_lat: f32) -> f32 {
    A / sqrt(1.0 - E2 * sin_lat * sin_lat)
}

/// Which way is up at a place: the sines and cosines of its latitude and longitude.
pub struct Up {
    sin_lat: f32,
    cos_lat: f32,
    sin_lon: f32,
    cos_lon: f32,
}

impl Up {
    /// At a latitude and longitude in 1e-7 degree.
    pub fn at(lat_e7: i32, lon_e7: i32) -> Up {
        let ((sin_lat, cos_lat), (sin_lon, cos_lon)) = (sin_cos_e7(lat_e7), sin_cos_e7(lon_e7));
        Up { sin_lat, cos_lat, sin_lon, cos_lon }
    }

    /// The place `alt_m` metres over the ellipsoid here, earth-fixed, cm.
    pub fn earth_axes(&self, alt_m: i32) -> [i32; 3] {
        let (n, h) = (across(self.sin_lat), alt_m as f32);
        let axis = (n + h) * self.cos_lat;
        [axis * self.cos_lon, axis * self.sin_lon, (n * (1.0 - E2) + h) * self.sin_lat].map(|m| round(m * 100.0))
    }

    /// A movement over the ground (cm/s, whole degrees) and a climb (cm/s) here, earth-fixed, cm/s.
    pub fn earth_movement(&self, speed: u32, course: u16, climb: i32) -> [i16; 3] {
        let course = (course % 360) as i32;
        let course = if course > 180 { course - 360 } else { course };
        let (sin, cos) = sin_cos_e7(course * 10_000_000);
        let (east, north, climb) = (speed as f32 * sin, speed as f32 * cos, climb as f32);
        let out = climb * self.cos_lat - north * self.sin_lat; // away from the axis
        let v = [out * self.cos_lon - east * self.sin_lon, out * self.sin_lon + east * self.cos_lon, north * self.cos_lat + climb * self.sin_lat];
        v.map(|v| round(v).clamp(i16::MIN as i32, i16::MAX as i32) as i16)
    }
}

/// Up at an earth-fixed place, and how far that is from the axis, metres. By Bowring's formula: one step is good to
/// well under a millimetre at any height a balloon reaches.
fn up(m: [f32; 3]) -> (Up, f32) {
    let [x, y, z] = m;
    let p = sqrt(x * x + y * y);
    let (cos_lon, sin_lon) = if p > 0.0 { (x / p, y / p) } else { (1.0, 0.0) };
    // the reduced latitude, as a direction
    let (s, c) = (z * A, p * B);
    let h = sqrt(s * s + c * c).max(1.0);
    let (s, c) = (s / h, c / h);
    // (below 0 only for places deep inside the earth: any answer will do, but it must be one)
    let (s, c) = (z + EP2 * B * s * s * s, (p - E2 * A * c * c * c).max(0.0));
    let h = sqrt(s * s + c * c);
    let (sin_lat, cos_lat) = if h > 0.0 { (s / h, c / h) } else { (0.0, 1.0) };
    (Up { sin_lat, cos_lat, sin_lon, cos_lon }, p)
}

fn metres(cm: [i32; 3]) -> [f32; 3] {
    cm.map(|v| v as f32 * 0.01)
}

/// Latitude and longitude, 1e-7 degree, and the height above the ellipsoid in metres.
pub fn place(cm: [i32; 3]) -> (i32, i32, i32) {
    let m = metres(cm);
    let (u, axis) = up(m);
    // along the way up, from the ellipsoid: an error in the latitude hardly moves it
    let h = axis * u.cos_lat + m[2] * u.sin_lat - A * sqrt(1.0 - E2 * u.sin_lat * u.sin_lat);
    (angle_e7(u.sin_lat, u.cos_lat), angle_e7(m[1], m[0]), round(h))
}

/// Speed over the ground (cm/s), course (whole degrees, 0 to 359) and climb (cm/s) of a movement at a place.
pub fn movement(cm: [i32; 3], cm_s: [i16; 3]) -> (u32, u16, i32) {
    let (u, _) = up(metres(cm));
    let [x, y, z] = cm_s.map(|v| v as f32);
    let out = u.cos_lon * x + u.sin_lon * y; // away from the axis
    let east = u.cos_lon * y - u.sin_lon * x;
    let north = u.cos_lat * z - u.sin_lat * out;
    let climb = u.cos_lat * out + u.sin_lat * z;
    let course = (angle_e7(east, north) + 5_000_000).div_euclid(10_000_000).rem_euclid(360);
    ((sqrt(east * east + north * north) + 0.5) as u32, course as u16, round(climb))
}
