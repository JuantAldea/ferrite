//! The radio's clock measured with its own receiver, from TETRA stations: what the crystal trim (MENU 0 9 9 4,
//! [`crate::xtrim`]) should be, without a counter or a computer. It only receives. Those stations are accurate and
//! transmit on a 12.5 kHz grid, so the nearest grid point is a station's true frequency; a radio whose clock is fast
//! finds every station too low, by the same share of its frequency.
//!
//! The receiver passes only voice, so levels are all there is: where both edges of a station are equally strong, its
//! middle is halfway. 13 to 14 kHz out the level falls steeply, and reflections, which tilt the top of a station,
//! matter less. Further out it drops by 10 to 30 dB at once, on a weak station sooner: no use here.
//!
//! This file knows nothing of the radio. [`Check::ask`] says which frequency to tune, how long to wait and how long to
//! read; [`Check::level`] takes the level there; so on until it ends. Nothing is held between the two, so it can be
//! dropped at any reading. Once the trim is changed, [`Check::again`] measures the same stations again and says whether
//! they moved by as much ([`Moved`]). [`Check::stations`] is the list for the screen, right after every reading. [`Run`] does that
//! on the Radio task's tick, and [`Shown`] is all of it as the screen shows it.

use crate::freq::{mhz, Freq10};
use crate::sat::fmath::{floor, sqrt};

/// Where TETRA stations are looked for: 10 MHz up from each.
const BANDS: [Freq10; 3] = [mhz(390), mhz(420), mhz(460)];
/// The grid, 12.5 kHz, and a band's points on it, both ends included.
const GRID: Freq10 = 1_250;
const POINTS: u16 = 801;
/// How far a signal is over its band's noise floor (the middle one of the band's levels) to be looked at, dB.
const STRONG: i32 = 20;
/// The points it takes to know a band's noise floor well enough for the list on the way.
const FLOOR: u16 = 50;
/// The strongest signals whose shape is looked at.
const SIGNALS: usize = 20;
/// Stations measured, at most, and needed for a result.
pub const MOST: usize = 10;
pub const FEWEST: usize = 6;
/// ... and when the same ones are measured again after the trim was changed: each is compared with itself, so fewer do.
pub const FEWEST_AGAIN: usize = 4;
/// Of the stations measured, the [`FEWEST`] that lie closest together say where the error is; a station further than
/// this (ppm) from there doesn't count. A limit that grows with the scatter let one in that was 0.8 off, and averaging
/// only the closest throws good ones away.
const NEAR: f32 = 0.5;
/// The shape: a level each 5 kHz as far as 30 kHz out, twice. TETRA is some 27 kHz wide 12 dB under its top, in this
/// receiver; voice and data channels are narrower.
const SHAPE_STEP: i32 = 5_000;
const SHAPE: usize = 13;
const WIDE: core::ops::RangeInclusive<f32> = 22_000.0..=32_000.0;
/// The rough middle: both sides at this distance, where the level falls some 2 dB a kHz; done when it moves less than
/// half a ppm, given up after so many tries.
const ROUGH: i32 = 12_000;
const TRIES: u8 = 5;
/// The edges measured, Hz from the middle, in an order that evens out a level that drifts; every other round backwards.
const EDGES: [i32; 6] = [13_000, -13_000, -13_500, 13_500, 14_000, -14_000];
/// dB from the first edge to the last: 2 to 4 is right, more is the sudden drop.
const DROP: f32 = 6.0;
/// A station this much weaker than when it was found is off the air (it was [`STRONG`] over the noise at least).
const LOST: f32 = 15.0;
/// Two bands whose stations differ by more than this (ppm) are on the wrong channel: see [`Stop::Bands`]. And where only
/// their rough middles are known, which reflections move by some tenths of a ppm more.
const APART: f32 = 1.0;
const APART_ROUGH: f32 = 1.5;
/// ppm: past this it gives no result. From some 13 ppm a station is nearer the next channel than its own.
pub const LIMIT: f32 = 10.0;
/// ppm: what reflections can add to a result. It is the same in every run, so repeating doesn't help.
const PLACE: f32 = 0.15;
/// ppm: at least this unsure how far the stations moved, however alike they say it.
const ALIKE: f32 = 0.03;
/// Every other level is 0 or more dB over this: no level yet.
const NONE: f32 = -999.0;

/// ms: how long a level needs to settle after tuning, and how long it is read; and when looking, a point for each
/// (the band scope's pace), where a dB more or less doesn't matter.
pub const SETTLE_MS: u16 = 160;
pub const READ_MS: u16 = 240;
pub const LOOK_MS: u16 = 10;

/// What the radio does next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    /// Receive on `f` (FM: wide while looking, [`Check::looking`], as the band scope; then narrow, whose filter makes the
    /// edges), wait `settle_ms`, and give [`Check::level`] the mean of the levels in the next `read_ms` (0: one).
    Level { f: Freq10, settle_ms: u16, read_ms: u16 },
    /// It is over.
    End(Result<Found, Stop>),
}

/// The result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    /// The radio's error in ppm: plus is a fast clock, and needs a trim below 0.
    pub error: f32,
    /// How sure that is, ± ppm.
    pub sure: f32,
    /// How much one station scatters, ppm.
    pub scatter: f32,
    /// The stations it is made of.
    pub stations: u8,
    /// No second band had two stations measured to compare with, so it can't tell an error past 13 ppm or so from a small one the other way.
    pub one_band: bool,
    /// Measured again after the trim was changed ([`Check::again`]): what that did.
    pub moved: Option<Moved>,
}

/// How far the stations moved when the trim was changed, each compared with itself, which leaves out what reflections do
/// to it: ppm, how sure that is (±), and how far they should have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    pub by: f32,
    pub sure: f32,
    pub wanted: f32,
}

/// Whether the trim did what it should.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Works,
    /// The stations moved too unevenly to tell it from no change at all.
    Unsure,
    Wrong,
}

impl Moved {
    pub fn verdict(&self) -> Verdict {
        if (self.by - self.wanted).abs() > 3.0 * self.sure {
            Verdict::Wrong
        } else if self.by * self.wanted > 0.0 && self.by.abs() >= 2.0 * self.sure {
            Verdict::Works
        } else {
            Verdict::Unsure
        }
    }
}

impl Found {
    /// Whether the error is worth a trim: under twice its own uncertainty it may as well be 0.
    pub fn needs_trim(&self) -> bool {
        self.error.abs() >= 2.0 * self.sure
    }

    /// As the screen shows it.
    pub fn answer(&self) -> Answer {
        Answer { error: hundredths(self.error), sure: hundredths(self.sure), stations: self.stations, one_band: self.one_band, clear: self.needs_trim(), moved: self.moved.map(|m| (hundredths(m.by), m.verdict())) }
    }
}

/// [`Found`] in hundredths of a ppm, for the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub error: i16,
    pub sure: i16,
    pub stations: u8,
    pub one_band: bool,
    /// [`Found::needs_trim`].
    pub clear: bool,
    /// [`Found::moved`], and whether that is right.
    pub moved: Option<(i16, Verdict)>,
}

/// Why there is no result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Fewer than [`FEWEST`] TETRA stations are strong enough here (how many).
    Few(u8),
    /// The stations' middles can't be found.
    NoMiddle,
    /// Fewer than [`FEWEST`] could be used in the end (how many).
    FewGood(u8),
    /// The bands disagree: the clock is off by so much that stations are taken for the channel beside theirs.
    Bands,
    /// More than [`LIMIT`], for sure.
    TooFar,
}

/// A station's state, as the screen shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// A strong signal seen while looking: not known yet whether it is a TETRA station.
    Found,
    /// Not measured yet.
    Waiting,
    /// Being measured now.
    Measuring,
    /// Measured, and counted in the result.
    Good,
    /// Too weak for its edges to be measured: not counted.
    Weak,
    /// Measured, but it doesn't agree with the others: not counted.
    LeftOut,
    /// It was there when looking, but not any more: not counted.
    Lost,
}

/// A station on the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// Its true frequency.
    pub f: Freq10,
    /// Its level in the middle, dBm, read once a round (until then, the one it was found with).
    pub dbm: i16,
    pub state: State,
    /// The radio's error by this station alone, in hundredths of a ppm, once it has one; measured again, how far that
    /// moved.
    pub error: Option<i16>,
}

#[derive(Clone, Copy)]
struct Station {
    f: Freq10,
    /// The rounds' levels at [`EDGES`], added up.
    sum: [f32; EDGES.len()],
    /// The rounds in `sum`.
    rounds: u8,
    /// Waiting, Good, Weak, LeftOut or Lost; the one being measured is known from the place in the run.
    state: State,
    /// Its level when found, and now, in hundredths of a dBm.
    found: i16,
    now: i16,
    /// The radio's error by it, ppm: from its shape, then its rough middle, then its edges (a Weak one keeps the rough).
    error: f32,
    /// The same before the trim was changed; 0 the first time.
    before: f32,
}

impl Station {
    /// What is asked of it: the radio's error, or how far that moved.
    fn says(&self) -> f32 {
        self.error - self.before
    }
}

/// The stations a result is made of, to measure them again: each one's frequency, its level when found, and the error.
#[derive(Clone, Copy)]
pub struct Kept {
    list: [(Freq10, i16, f32); MOST],
    n: u8,
}

impl Kept {
    pub const NONE: Kept = Kept { list: [(0, 0, 0.0); MOST], n: 0 };
}

/// A signal seen when looking: its level in hundredths of a dBm, and its place ([`place`]). The strongest first; of
/// two alike, the higher frequency.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Signal(i16, u16);

/// The strongest signals so far.
#[derive(Clone, Copy)]
struct Strongest {
    list: [Signal; SIGNALS],
    n: u8,
}

impl Strongest {
    const EMPTY: Strongest = Strongest { list: [Signal(0, 0); SIGNALS], n: 0 };

    fn all(&self) -> &[Signal] {
        &self.list[..self.n as usize]
    }

    fn put(&mut self, s: Signal) {
        let at = self.all().iter().position(|&o| s > o).unwrap_or(self.n as usize);
        if at < SIGNALS {
            self.n = (self.n + 1).min(SIGNALS as u8);
            self.list[at..self.n as usize].rotate_right(1);
            self.list[at] = s;
        }
    }
}

/// Where it is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// The next point (over all the bands).
    Look(u16),
    /// The signal of the list whose shape is looked at, and the reading of it.
    Shape { signal: u8, i: u8 },
    /// The rough middle: the try, the station, and whether its upper side is read.
    Rough { n: u8, station: u8, low: bool },
    /// The edges: the round, the station, and the reading (0: its middle).
    Edge { round: u8, station: u8, i: u8 },
    End,
}

/// The dBm of the noise floor's first count, and how many there are, one a dB.
const LOWEST: i32 = -150;
const LEVELS: usize = 128;

/// One measurement.
#[derive(Clone)]
pub struct Check {
    at: At,
    rounds: u8,
    /// The radio's rough error, ppm.
    rough: f32,
    /// Measured again after the trim was changed: by how much, ppm.
    wanted: Option<f32>,
    stations: [Station; MOST],
    n: u8,
    end: Result<Found, Stop>,
    /// Looking: this band's levels counted by dB (its noise floor), its last four, its signals, and all the bands'.
    count: [u16; LEVELS],
    last: [f32; 4],
    band: Strongest,
    signals: Strongest,
    /// The shape's levels, added up; the rough middle's upper side is the first.
    shape: [f32; SHAPE],
}
const _: () = assert!(core::mem::size_of::<Check>() <= 1024, "under 1 KB of RAM");

/// A point's frequency: the bands one after the other.
fn place(point: u16) -> Freq10 {
    BANDS[(point / POINTS) as usize] + (point % POINTS) as Freq10 * GRID
}

/// The band `f` is in.
fn band_of(f: Freq10) -> usize {
    BANDS.iter().rposition(|&b| f >= b).unwrap_or(0)
}

/// `f` moved by so many Hz, to the nearest 10 Hz.
fn moved(f: Freq10, hz: f32) -> Freq10 {
    f.saturating_add_signed(((hz + if hz < 0.0 { -5.0 } else { 5.0 }) / 10.0) as i32)
}

/// ppm of `f` in Hz.
fn hz(f: Freq10, ppm: f32) -> f32 {
    f as f32 * 1e-5 * ppm
}

fn hundredths(x: f32) -> i16 {
    (x * 100.0 + if x < 0.0 { -0.5 } else { 0.5 }) as i16
}

/// Up to [`MOST`] values, the lowest first, and how many.
fn sorted(v: impl Iterator<Item = f32>) -> ([f32; MOST], usize) {
    let (mut s, mut n) = ([0f32; MOST], 0);
    // (put in order here: the standard library's sort would go into the radio's fast flash)
    for x in v.take(MOST) {
        let mut at = n;
        while at > 0 && s[at - 1] > x {
            s[at] = s[at - 1];
            at -= 1;
        }
        s[at] = x;
        n += 1;
    }
    (s, n)
}

/// The middle one of up to [`MOST`] values, or the mean of the middle two; 0 for none.
fn median(v: impl Iterator<Item = f32>) -> f32 {
    let (s, n) = sorted(v);
    match n {
        0 => 0.0,
        _ => (s[(n - 1) / 2] + s[n / 2]) / 2.0,
    }
}

/// How many, their mean, and how much one scatters.
fn spread(v: impl Iterator<Item = f32> + Clone) -> (u8, f32, f32) {
    let n = v.clone().count();
    let mean = v.clone().sum::<f32>() / n.max(1) as f32;
    let sq = v.map(|x| (x - mean) * (x - mean)).sum::<f32>();
    (n as u8, mean, sqrt(sq / n.saturating_sub(1).max(1) as f32))
}

/// A signal's width and its middle from the grid point, Hz, 12 dB under its top; None where an edge can't be found.
fn shape(l: &[f32; SHAPE]) -> Option<(f32, f32)> {
    let mid = SHAPE / 2;
    let line = (l[mid - 1] + l[mid] + l[mid + 1]) / 3.0 - 12.0;
    let end = |way: isize| {
        let at = |k: usize| l[mid.wrapping_add_signed(way * k as isize)];
        let k = (1..=mid).find(|&k| at(k) < line && line <= at(k - 1))?;
        Some(SHAPE_STEP as f32 * ((k - 1) as f32 + (at(k - 1) - line) / (at(k - 1) - at(k))))
    };
    let (low, high) = (end(-1)?, end(1)?);
    Some((high + low, (high - low) / 2.0))
}

impl Check {
    /// A new measurement, going round the stations so many times (2 is enough; 1 at least).
    pub const fn new(rounds: u8) -> Self {
        const NO: Station = Station { f: 0, sum: [0.0; EDGES.len()], rounds: 0, state: State::Waiting, found: 0, now: 0, error: 0.0, before: 0.0 };
        Check {
            at: At::Look(0),
            rounds: if rounds == 0 { 1 } else { rounds },
            rough: 0.0,
            wanted: None,
            stations: [NO; MOST],
            n: 0,
            end: Err(Stop::Few(0)),
            count: [0; LEVELS],
            last: [NONE; 4],
            band: Strongest::EMPTY,
            signals: Strongest::EMPTY,
            shape: [0.0; SHAPE],
        }
    }

    /// The same stations again, after the trim was changed by `wanted` ppm: straight to their middles, and then the edges
    /// as before. With none kept, a new measurement.
    pub fn again(rounds: u8, kept: &Kept, wanted: f32) -> Self {
        let mut c = Check::new(rounds);
        if kept.n > 0 {
            (c.at, c.wanted, c.n) = (At::Rough { n: 0, station: 0, low: false }, Some(wanted), kept.n);
            for (s, &(f, found, before)) in c.stations.iter_mut().zip(&kept.list[..kept.n as usize]) {
                (s.f, s.found, s.now, s.before) = (f, found, found, before);
            }
            c.rough = c.before() + wanted;
        }
        c
    }

    /// What [`Check::again`] needs, once there is a result of a first measurement.
    pub fn kept(&self) -> Option<Kept> {
        if self.at != At::End || self.end.is_err() || self.wanted.is_some() {
            return None;
        }
        let mut k = Kept::NONE;
        for s in self.list().iter().filter(|s| s.state == State::Good) {
            k.list[k.n as usize] = (s.f, s.found, s.error);
            k.n += 1;
        }
        Some(k)
    }

    /// The error before the trim was changed, by all the stations kept.
    fn before(&self) -> f32 {
        spread(self.list().iter().map(|s| s.before)).1
    }

    /// What to do now. The same until [`Check::level`] is given what it asks for.
    pub fn ask(&self) -> Ask {
        let level = |f, settle_ms, read_ms| Ask::Level { f, settle_ms, read_ms };
        // a station's middle as this radio tunes it, and so many Hz out
        let near = |station: u8, out: i32| {
            let f = self.stations[station as usize].f;
            level(moved(f, out as f32 - hz(f, self.rough)), SETTLE_MS, READ_MS)
        };
        match self.at {
            At::Look(point) => level(place(point), LOOK_MS, 0),
            At::Shape { signal, i } => {
                let out = (i as usize % SHAPE) as i32 - (SHAPE / 2) as i32;
                level(moved(place(self.signals.list[signal as usize].1), (out * SHAPE_STEP) as f32), LOOK_MS, 0)
            }
            At::Rough { station, low, .. } => near(station, if low { -ROUGH } else { ROUGH }),
            At::Edge { station, i: 0, .. } => near(station, 0),
            At::Edge { round, station, i } => near(station, EDGES[self.edge(round, i)]),
            At::End => Ask::End(self.end),
        }
    }

    /// The level asked for, in dBm.
    pub fn level(&mut self, dbm: f32) {
        match self.at {
            At::Look(point) => self.looked(point, dbm),
            At::Shape { signal, i } => self.shaped(signal, i, dbm),
            At::Rough { n, station, low } => self.leaned(n, station, low, dbm),
            At::Edge { round, station, i } => self.measured(round, station, i, dbm),
            At::End => {}
        }
    }

    /// Whether it still looks for stations (their edges not measured yet).
    pub fn looking(&self) -> bool {
        matches!(self.at, At::Look(_) | At::Shape { .. })
    }

    /// The stations being measured, the strongest first; while it still looks for them, those it has and then the
    /// signals still to be checked.
    pub fn stations(&self) -> impl Iterator<Item = Line> + '_ {
        let now = if let At::Edge { station, .. } = self.at { Some(station as usize) } else { None };
        let (signals, checked) = match self.at {
            At::Look(_) => (self.seen(), 0),
            At::Shape { signal, .. } => (self.signals, signal),
            _ => (Strongest::EMPTY, 0),
        };
        let signals = signals.list.into_iter().take(signals.n as usize).skip(checked as usize);
        self.list().iter().enumerate().map(move |(i, s)| Line {
            f: s.f,
            dbm: s.now / 100,
            state: if now == Some(i) { State::Measuring } else { s.state },
            error: (s.rounds > 0 && s.state != State::Weak).then(|| hundredths(s.says())),
        })
        .chain(signals.map(|Signal(level, point)| Line { f: place(point), dbm: level / 100, state: State::Found, error: None }))
        .take(MOST)
    }

    /// The round it is in, from 1, and of how many; None before the edges are measured and at the end.
    pub fn round(&self) -> Option<(u8, u8)> {
        if let At::Edge { round, .. } = self.at { Some((round + 1, self.rounds)) } else { None }
    }

    /// The error (measured again: how far it moved) by the stations measured so far, ppm, and how many they are.
    pub fn so_far(&self) -> Option<(f32, u8)> {
        let (n, mean, _) = spread(self.good());
        (n > 0).then_some((mean, n))
    }

    /// How far it is, in percent. It never goes back.
    pub fn percent(&self) -> u8 {
        // ms: looking, the shapes, the rough middles (as if they always took every try), then the edges
        const SLOW: u32 = (SETTLE_MS + READ_MS) as u32;
        const LOOKED: u32 = 3 * POINTS as u32 * LOOK_MS as u32;
        const SHAPED: u32 = LOOKED + (SIGNALS * SHAPE) as u32 * 2 * LOOK_MS as u32;
        let try_ms = self.n as u32 * 2 * SLOW;
        let edges = SHAPED + TRIES as u32 * try_ms;
        let round = self.n as u32 * 7 * SLOW;
        let done = match self.at {
            At::Look(p) => p as u32 * LOOK_MS as u32,
            At::Shape { signal, i } => LOOKED + (signal as u32 * 2 * SHAPE as u32 + i as u32) * LOOK_MS as u32,
            At::Rough { n, station, low } => SHAPED + n as u32 * try_ms + (station as u32 * 2 + low as u32) * SLOW,
            At::Edge { round: r, station, i } => edges + r as u32 * round + (station as u32 * 7 + i as u32) * SLOW,
            At::End => return 100,
        };
        let skipped = if self.wanted.is_some() { SHAPED } else { 0 }; // it knows its stations
        // until the stations are known, as if there were MOST
        let all = if self.n == 0 || matches!(self.at, At::Shape { .. }) {
            SHAPED + MOST as u32 * SLOW * (2 * TRIES as u32 + 7 * self.rounds as u32)
        } else {
            edges + self.rounds as u32 * round
        };
        ((done - skipped) * 100 / (all - skipped)).min(99) as u8
    }

    /// What it is doing.
    pub fn phase(&self) -> Phase {
        match self.at {
            At::Look(point) => Phase::Looking((place(point) / mhz(1)) as u16),
            At::Shape { .. } => Phase::Checking(self.n),
            At::Rough { .. } => Phase::Middle,
            At::Edge { round, .. } => Phase::Round(round + 1, self.rounds),
            At::End => Phase::End(self.end.map(|f| f.answer())),
        }
    }

    /// All of it for the screen.
    pub fn shown(&self) -> Shown {
        let mut s = Shown { lines: [NO_LINE; MOST], n: 0, percent: self.percent(), so_far: None, phase: self.phase(), again: self.wanted.is_some() };
        for (at, l) in s.lines.iter_mut().zip(self.stations()) {
            *at = l;
            s.n += 1;
        }
        if s.n > 0 {
            s.so_far = self.so_far().map(|(e, n)| (hundredths(e), n));
        }
        s
    }

    fn list(&self) -> &[Station] {
        &self.stations[..self.n as usize]
    }

    fn good(&self) -> impl Iterator<Item = f32> + Clone + '_ {
        self.list().iter().filter(|s| s.state == State::Good).map(Station::says)
    }

    /// The place in [`EDGES`] of a round's reading `i` (from 1).
    fn edge(&self, round: u8, i: u8) -> usize {
        if round % 2 == 0 { EDGES.len() - i as usize } else { i as usize - 1 }
    }

    fn stop(&mut self, why: Stop) {
        (self.at, self.end) = (At::End, Err(why));
    }

    // ---- looking ----

    /// A point of a band: counted for the noise floor, and the one two back is a signal if it is over its neighbours.
    fn looked(&mut self, point: u16, dbm: f32) {
        let bin = (floor(dbm) as i32).clamp(LOWEST, LOWEST + LEVELS as i32 - 1) - LOWEST;
        self.count[bin as usize] += 1;
        self.peak(point, dbm);
        if point % POINTS == POINTS - 1 {
            self.peak(point + 1, NONE);
            self.peak(point + 2, NONE);
            self.signals = self.seen();
            (self.band, self.count, self.last) = (Strongest::EMPTY, [0; LEVELS], [NONE; 4]);
        }
        self.at = match point + 1 {
            p if p < BANDS.len() as u16 * POINTS => At::Look(p),
            _ => At::Shape { signal: 0, i: 0 },
        };
        self.enough();
    }

    /// The signals of the bands done, and of the one being looked at those so far over its noise floor so far.
    fn seen(&self) -> Strongest {
        let mut all = self.signals;
        let points = self.count.iter().sum::<u16>();
        if points < FLOOR {
            return all;
        }
        let mut left = points / 2;
        let noise = self.count.iter().position(|&n| {
            let here = n > left;
            left = left.saturating_sub(n);
            here
        });
        let least = (LOWEST + noise.unwrap_or(0) as i32 + STRONG) * 100;
        for &s in self.band.all().iter().filter(|s| s.0 as i32 >= least) {
            all.put(s);
        }
        all
    }

    fn peak(&mut self, point: u16, dbm: f32) {
        let [a, b, c, d] = self.last;
        if c > a.max(b) && c >= d.max(dbm) {
            self.band.put(Signal(hundredths(c), point - 2));
        }
        self.last = [b, c, d, dbm];
    }

    // ---- the shapes ----

    fn shaped(&mut self, signal: u8, i: u8, dbm: f32) {
        if i == 0 {
            self.shape = [0.0; SHAPE];
        }
        self.shape[i as usize % SHAPE] += dbm / 2.0;
        self.at = At::Shape { signal, i: i + 1 };
        if i as usize + 1 < 2 * SHAPE {
            return;
        }
        self.at = At::Shape { signal: signal + 1, i: 0 };
        let Signal(level, point) = self.signals.list[signal as usize];
        if let Some((_, middle)) = shape(&self.shape).filter(|(width, _)| WIDE.contains(width)) {
            let f = place(point);
            let s = &mut self.stations[self.n as usize];
            (s.f, s.found, s.now, s.error) = (f, level, level, -middle / hz(f, 1.0));
            self.n += 1;
        }
        self.enough();
    }

    /// Stations enough, or no more signals: on to the rough middle.
    fn enough(&mut self) {
        let At::Shape { signal, .. } = self.at else { return };
        if self.n as usize == MOST || signal == self.signals.n {
            if (self.n as usize) < FEWEST {
                return self.stop(Stop::Few(self.n));
            }
            self.rough = median(self.list().iter().map(|s| s.error));
            self.at = At::Rough { n: 0, station: 0, low: false };
        }
    }

    // ---- the rough middle ----

    /// Improved until the edges are level: lopsided ones would falsify the measurement.
    fn leaned(&mut self, n: u8, station: u8, low: bool, dbm: f32) {
        if !low {
            self.shape[0] = dbm;
            self.at = At::Rough { n, station, low: true };
            return;
        }
        let s = &mut self.stations[station as usize];
        s.error = self.rough - (self.shape[0] - dbm) / 2.0 / 0.002 / hz(s.f, 1.0);
        self.at = At::Rough { n, station: station + 1, low: false };
        if station + 1 < self.n {
            return;
        }
        let step = (self.rough - median(self.list().iter().map(|s| s.error))).clamp(-5.0, 5.0);
        self.rough -= step;
        if step.abs() < 0.5 {
            self.at = At::Edge { round: 0, station: 0, i: 0 };
        } else if n + 1 < TRIES {
            self.at = At::Rough { n: n + 1, station: 0, low: false };
        } else {
            self.stop(Stop::NoMiddle);
        }
    }

    // ---- the edges ----

    fn measured(&mut self, round: u8, station: u8, i: u8, dbm: f32) {
        let edge = if i > 0 { self.edge(round, i) } else { 0 };
        let rough = self.rough;
        let s = &mut self.stations[station as usize];
        let next = if i == 0 {
            s.now = hundredths(dbm);
            let lost = dbm < s.found as f32 / 100.0 - LOST;
            if lost {
                s.state = State::Lost;
            }
            lost
        } else {
            // a round counts whole: `rounds` is raised with its last edge, and nothing reads the sums before
            s.sum[edge] += dbm;
            i as usize == EDGES.len()
        };
        if !next {
            self.at = At::Edge { round, station, i: i + 1 };
            return;
        }
        if i > 0 {
            s.rounds += 1;
            s.state = match s.by_edges(rough) {
                Some(e) => {
                    s.error = e;
                    State::Good
                }
                None => State::Weak,
            };
        }
        self.agree();
        self.at = if station + 1 < self.n {
            At::Edge { round, station: station + 1, i: 0 }
        } else if round + 1 < self.rounds {
            At::Edge { round: round + 1, station: 0, i: 0 }
        } else {
            self.end = self.judge();
            At::End
        };
    }

    /// Leaves out the stations that don't agree with the others ([`NEAR`]).
    fn agree(&mut self) {
        let used = |s: &&Station| matches!(s.state, State::Good | State::LeftOut);
        let (e, n) = sorted(self.list().iter().filter(used).map(Station::says));
        // (until there are enough: more than half of them)
        let close = if n < FEWEST { n / 2 + 1 } else { FEWEST };
        let (mut width, mut centre) = (f32::MAX, 0.0);
        for w in e[..n].windows(close) {
            if w[close - 1] - w[0] < width {
                (width, centre) = (w[close - 1] - w[0], w.iter().sum::<f32>() / close as f32);
            }
        }
        for s in &mut self.stations[..self.n as usize] {
            if used(&&*s) {
                s.state = if (s.says() - centre).abs() <= NEAR { State::Good } else { State::LeftOut };
            }
        }
    }

    /// Off by a whole channel, the stations of another band seem off by another share of their frequency: 1.6 ppm
    /// apart at least, and mostly more than 2. Says whether that shows, and whether it can: it takes two stations in
    /// each. A band that far off is too lopsided for its edges, so it looks Weak: then its rough middles have to do.
    fn bands(&self) -> (bool, bool) {
        let mut seen: [Option<(f32, bool)>; BANDS.len()] = [None; BANDS.len()];
        for (b, seen) in seen.iter_mut().enumerate() {
            let here = |rough: bool| {
                let state = move |s: State| matches!(s, State::Good | State::LeftOut) || rough && s == State::Weak;
                self.list().iter().filter(move |s| band_of(s.f) == b && state(s.state)).map(|s| s.error)
            };
            *seen = [false, true].into_iter().find(|&r| here(r).count() >= 2).map(|r| (median(here(r)), r));
        }
        let all = || seen.iter().flatten();
        let apart = all().any(|x| all().any(|y| x.0 - y.0 > if x.1 || y.1 { APART_ROUGH } else { APART }));
        (apart, all().filter(|x| !x.1).count() < 2)
    }

    fn judge(&self) -> Result<Found, Stop> {
        let (apart, one_band) = self.bands();
        if apart {
            return Err(Stop::Bands);
        }
        let (stations, mut error, scatter) = spread(self.good());
        if (stations as usize) < if self.wanted.is_some() { FEWEST_AGAIN } else { FEWEST } {
            return Err(Stop::FewGood(stations));
        }
        let over = |least: f32| sqrt(scatter * scatter / stations as f32 + least * least);
        let sure = over(PLACE);
        let moved = self.wanted.map(|wanted| Moved { by: error, sure: over(ALIKE), wanted });
        if moved.is_some() {
            // from all the stations of the first time, or one that is gone would seem to change it
            error += self.before();
        }
        if error.abs() - 2.0 * sure > LIMIT {
            return Err(Stop::TooFar);
        }
        Ok(Found { error, sure, scatter, stations, one_band, moved })
    }
}

// ---- on the radio, and on its screen ----

/// What a measurement is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Looking for signals, at this MHz.
    Looking(u16),
    /// Checking whether the strongest are TETRA stations: so many are.
    Checking(u8),
    /// Finding their rough middle.
    Middle,
    /// Measuring their edges: the round, and of how many.
    Round(u8, u8),
    End(Result<Answer, Stop>),
}

/// A measurement as the screen shows it.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    lines: [Line; MOST],
    n: u8,
    pub percent: u8,
    pub phase: Phase,
    /// The error so far, in hundredths of a ppm, and by how many stations.
    pub so_far: Option<(i16, u8)>,
    /// The same stations again after the trim was changed: every error here is how far it moved.
    pub again: bool,
}

impl PartialEq for Shown {
    /// (not derived: a function of its own stays out of the radio's fast flash, whose code compares the whole report)
    #[inline(never)]
    fn eq(&self, o: &Self) -> bool {
        let Shown { lines: _, n: _, percent, phase, so_far, again } = *self;
        (percent, phase, so_far, again) == (o.percent, o.phase, o.so_far, o.again) && self.lines() == o.lines()
    }
}

impl Eq for Shown {}

const NO_LINE: Line = Line { f: 0, dbm: 0, state: State::Waiting, error: None };

impl Shown {
    /// Before the first reading.
    pub const START: Shown = Shown { lines: [NO_LINE; MOST], n: 0, percent: 0, phase: Phase::Looking((BANDS[0] / mhz(1)) as u16), so_far: None, again: false };
    /// ... of the same stations again.
    pub const AGAIN: Shown = Shown { phase: Phase::Middle, again: true, ..Self::START };

    /// The stations, the strongest first.
    pub fn lines(&self) -> &[Line] {
        &self.lines[..self.n as usize]
    }

    /// How it ended, once it has.
    pub fn end(&self) -> Option<Result<Answer, Stop>> {
        if let Phase::End(r) = self.phase { Some(r) } else { None }
    }
}

/// What the Radio task is told to do about the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Off,
    /// A measurement from the start.
    Measure,
    /// The last one's stations again, after the trim was changed by so many tenths of a ppm.
    Again(i16),
    /// The clock against GPS instead: the GPS task measures it ([`crate::gpsclock`]), with a tone of the chip's.
    Gps,
}

impl Job {
    /// What the screen shows before the first reading (of the stations).
    pub const fn shown(self) -> Shown {
        if let Job::Again(_) = self { Shown::AGAIN } else { Shown::START }
    }
}

/// What the Radio task does after a [`Run::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Wait,
    /// Receive on `f`: FM, narrow or wide.
    Tune { f: Freq10, narrow: bool },
    /// It is over.
    End,
}

/// A tick may come this much early (ms) and still be the one waited for: the clock counts whole ms.
const EARLY_MS: u32 = 2;

/// A measurement on the Radio task's tick (10 ms).
pub struct Run {
    check: Check,
    /// When the frequency asked for was tuned; None: not yet.
    at: Option<u32>,
    /// The levels read there, half dB as the chip gives them, added up; and how many.
    sum: u32,
    n: u16,
}

impl Run {
    pub const fn new(rounds: u8) -> Self {
        Run { check: Check::new(rounds), at: None, sum: 0, n: 0 }
    }

    /// The run for a job: none for Off, nor for GPS. `kept` is what [`Run::kept`] gave last.
    pub fn job(rounds: u8, job: Job, kept: &Kept) -> Option<Self> {
        match job {
            Job::Off | Job::Gps => None,
            Job::Measure => Some(Run::new(rounds)),
            Job::Again(tenths) => Some(Run { check: Check::again(rounds, kept, tenths as f32 / 10.0), ..Run::new(rounds) }),
        }
    }

    /// [`Check::kept`].
    pub fn kept(&self) -> Option<Kept> {
        self.check.kept()
    }

    /// The tick at `now` (ms), and the level there as the BK4829 reads it (half dB over -160 dBm).
    pub fn tick(&mut self, now: u32, raw: u16) -> Do {
        if let (Some(at), Ask::Level { settle_ms, read_ms, .. }) = (self.at, self.check.ask()) {
            let been = now.wrapping_sub(at) + EARLY_MS;
            if been < settle_ms as u32 {
                return Do::Wait;
            }
            (self.sum, self.n) = (self.sum + raw as u32, self.n + 1);
            if been < (settle_ms + read_ms) as u32 {
                return Do::Wait;
            }
            self.check.level(self.sum as f32 / self.n as f32 / 2.0 - 160.0);
        }
        let Ask::Level { f, .. } = self.check.ask() else { return Do::End };
        (self.at, self.sum, self.n) = (Some(now), 0, 0);
        Do::Tune { f, narrow: !self.check.looking() }
    }

    pub fn shown(&self) -> Shown {
        self.check.shown()
    }
}

impl Station {
    /// The radio's error by this station's edges, ppm; None where an edge isn't right.
    fn by_edges(&self, rough: f32) -> Option<f32> {
        let at = |hz: i32| EDGES.iter().position(|&e| e == hz).map_or(0.0, |i| self.sum[i] / self.rounds as f32);
        let (up, down) = ([at(13_000), at(13_500), at(14_000)], [at(-13_000), at(-13_500), at(-14_000)]);
        let (fall_up, fall_down) = (up[0] - up[2], down[0] - down[2]);
        let slope = (fall_up + fall_down) / 2.0 / 1_000.0; // dB a Hz
        if fall_up.max(fall_down) > DROP || slope < 0.001 {
            return None;
        }
        let lean = (up[0] - down[0] + up[1] - down[1] + up[2] - down[2]) / 3.0;
        Some(rough - lean / 2.0 / slope / hz(self.f, 1.0))
    }
}

#[cfg(test)]
mod tests;
