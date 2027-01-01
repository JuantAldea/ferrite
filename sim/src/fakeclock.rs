//! The fake radio's clock check (MENU 0 9 9 4): the Radio task's own steps ([`ferrite_core::tetra::Run`]) every 10 ms of
//! the fake's time, among made-up TETRA stations, by a clock 1.81 ppm fast before the crystal trim. And against GPS: the
//! GPS task's steps ([`ferrite_core::gpsclock::Run`]) with a made-up module, whose crystal and the MCU's both drift.

use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::gpsclock;
use ferrite_core::gpsclock::minutes::{Entry, Over, SPAN_MS};
use ferrite_core::tetra::{Do, Job, Kept, Run, Shown};

/// The pretend radio's own error, ppm.
pub const FAST: f32 = 1.81;

/// The stations: frequency, level, their own error in ppm (one is no accurate station), and the tilt reflections give
/// their top, dB a kHz. One is too weak for its edges.
const AIR: [(Freq10, f32, f32, f32); 10] = [
    (mhz(392), -52.0, 0.0, 0.02),
    (mhz(392) + 50_000, -55.0, 0.0, -0.05),
    (mhz(393), -58.0, 0.0, 0.03),
    (mhz(393) + 51_250, -61.0, 1.4, 0.0),
    (mhz(394), -63.0, 0.0, 0.06),
    (mhz(426), -57.0, 0.0, -0.03),
    (mhz(427), -60.0, 0.0, 0.04),
    (mhz(428), -62.0, 0.0, -0.02),
    (mhz(428) + 52_500, -64.0, 0.0, 0.0),
    (mhz(429), -67.0, 0.0, 0.0),
];
/// kHz from a station's middle, and the dB it is down there: a TETRA signal in the narrow filter.
const FALL: [(f32, f32); 7] = [(0.0, 0.0), (5.0, 0.5), (10.0, 5.0), (12.0, 8.0), (14.0, 13.0), (16.0, 22.0), (20.0, 40.0)];

/// The level the receiver gives on `f` with its clock `ppm` fast: the strongest station there, its sudden drop on a weak
/// signal, a little noise (the same in every run: `n` is the reading's number).
fn level(f: Freq10, ppm: f32, quiet: bool, n: u32) -> f32 {
    let mut best = -98f32;
    for &(at, dbm, off, tilt) in AIR.iter().filter(|_| !quiet) {
        let khz = (f as f64 - at as f64) as f32 / 100.0 + at as f32 / 100.0 * (ppm - off) * 1e-6;
        let far = khz.abs();
        if let Some(w) = FALL.windows(2).find(|w| far <= w[1].0) {
            let fall = w[0].1 + (w[1].1 - w[0].1) * (far - w[0].0) / (w[1].0 - w[0].0);
            best = best.max(dbm - fall + if far < 12.0 { tilt * khz } else { 0.0 });
        }
    }
    let noise = (n.wrapping_mul(0x9E37_79B9) >> 16) as f32 / 65_536.0 - 0.5;
    best - if best < -78.0 { 20.0 } else { 0.0 } + noise
}

pub struct FakeClock {
    run: Run,
    /// The fake's time the next tick is due, ms.
    next: u32,
    f: Freq10,
    n: u32,
}

impl FakeClock {
    /// None for Off.
    pub fn new(now: u32, job: Job, kept: &Kept) -> Option<Self> {
        Run::job(2, job, kept).map(|run| FakeClock { run, next: now, f: 0, n: 0 })
    }

    /// The stations of its result, to measure them again.
    pub fn kept(&self) -> Option<Kept> {
        self.run.kept()
    }

    /// Every tick up to `now`, with a trim of `trim` ppm.
    pub fn step(&mut self, now: u32, trim: f32, quiet: bool) -> Shown {
        while now.wrapping_sub(self.next) as i32 >= 0 {
            self.n += 1;
            let raw = ((level(self.f, FAST + trim, quiet, self.n) + 160.0) * 2.0).round().max(0.0) as u16;
            if let Do::Tune { f, .. } = self.run.tick(self.next, raw) {
                self.f = f;
            }
            self.next = self.next.wrapping_add(10);
        }
        self.run.shown()
    }
}

/// Against GPS: when the fix comes, ms.
const FIX_MS: u32 = 40_000;

pub struct FakeGps {
    run: gpsclock::Run,
    began: u32,
    /// Minutes over.
    n: u32,
}

impl FakeGps {
    pub fn new(now: u32) -> Self {
        FakeGps { run: gpsclock::Run::new(now), began: now, n: 0 }
    }

    /// Minute `i`, in ten thousandths of a ppm: the MCU's crystal cools by half a ppm a minute, the module's by a tenth.
    fn entry(i: u32) -> Entry {
        let (mcu, gps, off) = (-15_000 + 5_000 * i as i32, -1_000 * i as i32, [-40, 30, 10][i as usize % 3]);
        Entry {
            at_s: (i as u16 + 1) * 60,
            navs: 60,
            unsure: 0,
            drift: gps * 30,
            facc: 300,
            tone: (FAST * 1e4) as i32 - mcu + off,
            tone_err: 35,
            bits: gpsclock::DESIGN + mcu - gps,
            bits_err: 1,
            edges: true,
            temp: 250,
        }
    }

    /// Every half second up to `now`; `quiet`: no fix.
    pub fn step(&mut self, now: u32, quiet: bool) -> gpsclock::Shown {
        let on = now.wrapping_sub(self.began);
        let into = on.checked_sub(FIX_MS).filter(|_| !quiet);
        let over = into.is_some_and(|ms| ms / SPAN_MS > self.n).then(|| {
            self.n += 1;
            Over::Good(Self::entry(self.n - 1))
        });
        let used = if quiet { 0 } else { (on / 5_000).min(9) as u8 };
        self.run.look(now, over, into.map(|ms| ms % SPAN_MS), used);
        self.run.shown
    }
}
