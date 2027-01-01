//! A straight line through points that come in runs: the GPS module's bits ([`super::bits`]) and the chip's tone
//! ([`super::chip`]) are both timed by how steep theirs is. Each run is taken about its own middle, so where one began
//! doesn't matter.

/// The points a run needs to count.
const FEWEST: i64 = 20;

/// Least squares sums about each run's own middle, added up over the runs: `sxy / sxx` is the slope; `sse` what is left
/// of the y after the line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub sxx: u64,
    pub sxy: i64,
    pub sse: u64,
}

/// One run: how many points, the latest one's place and the sums over them all.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fit {
    n: i64,
    at: (i64, i64),
    x: i64,
    y: i64,
    xx: i64,
    xy: i64,
    yy: i64,
}

impl Default for Fit {
    fn default() -> Self {
        Fit::NEW
    }
}

impl Fit {
    pub(super) const NEW: Fit = Fit { n: 0, at: (0, 0), x: 0, y: 0, xx: 0, xy: 0, yy: 0 };

    pub(super) fn len(&self) -> i64 {
        self.n
    }

    /// The next point, `dx` and `dy` on from the last (the first one: nothing before it).
    pub(super) fn push(&mut self, dx: i32, dy: i32) {
        if self.n != 0 {
            self.at = (self.at.0 + dx as i64, self.at.1 + dy as i64);
        }
        let (x, y) = self.at;
        self.n += 1;
        self.x += x;
        self.y += y;
        self.xx += x * x;
        self.xy += x * y;
        self.yy += y * y;
    }

    /// Ends: added to `l` when it is long enough to count. Its length, or 0.
    pub(super) fn close(&mut self, l: &mut Line) -> u32 {
        let r = core::mem::take(self);
        if r.n < FEWEST {
            return 0;
        }
        let n = r.n as f64;
        let about = |ab: i64, a: i64, b: i64| ab as f64 - a as f64 * b as f64 / n;
        let (sxx, sxy, syy) = (about(r.xx, r.x, r.x), about(r.xy, r.x, r.y), about(r.yy, r.y, r.y));
        l.sxx += sxx as u64;
        l.sxy += sxy as i64;
        l.sse += (syy - sxy * sxy / sxx).max(0.0) as u64;
        r.n as u32
    }
}

impl Line {
    /// Its slope since it was `before`, in units of `per`, and that one's standard error with `n` points.
    pub(super) fn slope(&self, before: &Line, n: u32, per: f64) -> Option<(i32, u32)> {
        let sxx = self.sxx.checked_sub(before.sxx)? as f64;
        if sxx <= 0.0 || n == 0 {
            return None;
        }
        let err = crate::sat::fmath::sqrt((self.sse.saturating_sub(before.sse) as f64 / n as f64 / sxx / per / per) as f32);
        let v = (self.sxy - before.sxy) as f64 / sxx / per;
        Some((if v < 0.0 { v - 0.5 } else { v + 0.5 } as i32, (err + 0.5) as u32))
    }
}
