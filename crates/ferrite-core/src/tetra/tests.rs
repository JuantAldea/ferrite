//! A pretend radio with a known clock error among made-up stations: what the method finds, when it gives no result,
//! and what it says of each station on the way.

use super::*;
use std::vec::Vec;

/// kHz from a station's middle, and the dB it is down there.
const FALL: [(f64, f64); 8] = [(0.0, 0.0), (5.0, 0.5), (10.0, 5.0), (12.0, 8.0), (14.0, 13.0), (16.0, 22.0), (20.0, 40.0), (999.0, 40.0)];

fn fall(khz: f64) -> f64 {
    FALL.windows(2).find(|w| khz <= w[1].0).map_or(40.0, |w| w[0].1 + (w[1].1 - w[0].1) * (khz - w[0].0) / (w[1].0 - w[0].0))
}

#[derive(Clone)]
struct Emitter {
    f: Freq10,
    dbm: f64,
    /// Its own error, ppm (0 for a TETRA station).
    off: f64,
    /// The tilt reflections give its top, dB a kHz.
    tilt: f64,
    /// A voice channel: narrower.
    narrow: bool,
    /// The reading it goes off the air at.
    until: u32,
}

struct Radio {
    ppm: f64,
    /// A reading's, dB. 0.2 makes a station say 0.08 ppm more or less from run to run, as on the radio; 0.5 is worse.
    noise: f64,
    air: Vec<Emitter>,
    seed: u64,
    reads: u32,
    ms: u32,
}

/// Eight stations in one band, three in the next (made up).
fn stations() -> Vec<Freq10> {
    (0..8).map(|n| mhz(392) + n * 50_000).chain([mhz(426), mhz(427), mhz(428)]).collect()
}

impl Radio {
    fn new(ppm: f64, stations: &[Freq10]) -> Self {
        let mut r = Radio { ppm, noise: 0.5, air: Vec::new(), seed: 1, reads: 0, ms: 0 };
        for &f in stations {
            let tilt = r.gauss() * 0.05;
            r.air.push(Emitter { f, dbm: -60.0, off: 0.0, tilt, narrow: false, until: u32::MAX });
        }
        r
    }

    fn with(mut self, n: usize, change: impl Fn(&mut Emitter)) -> Self {
        change(&mut self.air[n]);
        self
    }

    fn random(&mut self) -> f64 {
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.seed >> 33) as f64 + 0.5) / (1u64 << 31) as f64
    }

    fn gauss(&mut self) -> f64 {
        let (a, b) = (self.random(), self.random());
        (-2.0 * a.ln()).sqrt() * (b * std::f64::consts::TAU).cos()
    }

    /// The level the receiver gives when told to tune `f`, with the real one's sudden drop on a weak signal.
    fn hears(&mut self, f: Freq10) -> f32 {
        self.reads += 1;
        let at = f as f64 * 10.0 * (1.0 + self.ppm * 1e-6);
        let mut best = -98f64;
        for e in self.air.iter().filter(|e| self.reads < e.until) {
            let khz = (at - e.f as f64 * 10.0 * (1.0 + e.off * 1e-6)) / 1000.0;
            if e.narrow {
                best = best.max(e.dbm - 6.0 * khz.abs());
            } else if khz.abs() < 40.0 {
                best = best.max(e.dbm - fall(khz.abs()) + if khz.abs() < 12.0 { e.tilt * khz } else { 0.0 });
            }
        }
        (best - if best < -78.0 { 20.0 } else { 0.0 } + self.gauss() * self.noise) as f32
    }

    /// A whole measurement, `each` looking on after every reading.
    fn watched(&mut self, rounds: u8, each: impl FnMut(&Check)) -> (Result<Found, Stop>, Vec<Line>) {
        self.through(&mut Check::new(rounds), each)
    }

    fn through(&mut self, c: &mut Check, mut each: impl FnMut(&Check)) -> (Result<Found, Stop>, Vec<Line>) {
        loop {
            match c.ask() {
                Ask::End(r) => return (r, c.stations().collect()),
                Ask::Level { f, settle_ms, read_ms } => {
                    assert!(BANDS.iter().any(|&b| (b - 5_000..=b + 1_005_000).contains(&f)), "{f}: outside the bands");
                    self.ms += (settle_ms + read_ms) as u32;
                    let dbm = self.hears(f);
                    c.level(dbm);
                    each(c);
                    assert!(self.reads < 10_000, "it never ends");
                }
            }
        }
    }

    fn run(&mut self, rounds: u8) -> (Result<Found, Stop>, Vec<Line>) {
        self.watched(rounds, |_| ())
    }
}

fn state(lines: &[Line], f: Freq10) -> Option<State> {
    lines.iter().find(|l| l.f == f).map(|l| l.state)
}

// ---- as selfcheck's own tests ----

#[test]
fn finds_the_error() {
    for ppm in [-10.0, -3.0, -0.2, 0.0, 0.1, 2.0, 10.0] {
        let (r, lines) = Radio::new(ppm, &stations()).run(8);
        let r = r.unwrap_or_else(|e| panic!("{ppm}: {e:?} {lines:?}"));
        assert!((r.error as f64 - ppm).abs() < 0.15, "{ppm}: {r:?}");
        assert!((0.15..0.2).contains(&r.sure), "{r:?}");
        assert_eq!(r.needs_trim(), ppm.abs() >= 0.3, "{ppm}: {r:?}");
        assert!(!r.one_band);
    }
}

#[test]
fn leaves_out_what_is_no_accurate_station() {
    let s = stations();
    let mut radio = Radio::new(1.0, &s[..10]).with(2, |e| e.off = 1.5);
    radio.air.push(Emitter { f: mhz(425), dbm: -55.0, off: 0.0, tilt: 0.0, narrow: true, until: u32::MAX });
    let (r, lines) = radio.run(8);
    let r = r.unwrap();
    assert!((r.error - 1.0).abs() < 0.15, "{r:?}");
    assert_eq!(state(&lines, mhz(425)), None, "a voice channel, the strongest of all, isn't measured");
    assert_eq!(state(&lines, s[2]), Some(State::LeftOut));
    let wrong = lines.iter().find(|l| l.f == s[2]).and_then(|l| l.error).unwrap();
    assert!((-90..=-10).contains(&wrong), "its own error is on the list: 1.0 less 1.5, not {wrong}");
    assert_eq!(r.stations as usize, lines.iter().filter(|l| l.state == State::Good).count());
}

/// Its edges fall off the sudden drop, which puts the middle anywhere.
#[test]
fn leaves_out_a_weak_station_and_says_so() {
    let s = stations();
    let (r, lines) = Radio::new(1.0, &s[..10]).with(0, |e| e.dbm = -66.0).run(8);
    assert!((r.unwrap().error - 1.0).abs() < 0.15, "{r:?}");
    assert_eq!(state(&lines, s[0]), Some(State::Weak));
    assert_eq!(lines.iter().find(|l| l.f == s[0]).unwrap().error, None);
}

/// The same stations again once the trim is set: how far they moved, whether that is right, and what is left; in half
/// the time.
#[test]
fn again_after_the_trim() {
    for (ppm, wanted, moves, verdict) in [
        (1.84, -1.8, -1.8, Verdict::Works),
        (-3.97, 4.0, 4.0, Verdict::Works),
        (0.09, -0.1, -0.1, Verdict::Works),
        (1.84, -1.8, 0.0, Verdict::Wrong), // it never got to the chip
        (1.84, -1.8, 1.8, Verdict::Wrong), // the wrong way
        (0.09, -0.1, 0.1, Verdict::Wrong),
    ] {
        let s = stations();
        let mut radio = Radio::new(ppm, &s).with(2, |e| e.off = 1.5);
        radio.noise = 0.2;
        let mut first = Check::new(2);
        assert!(first.kept().is_none());
        let before = radio.through(&mut first, |_| {}).0.unwrap();
        assert_eq!(before.moved, None);
        let kept = first.kept().unwrap();
        assert_eq!(kept.n, before.stations);
        (radio.ppm, radio.ms) = (ppm + moves, 0);
        let mut c = Check::again(2, &kept, wanted);
        let mut percent = 0;
        let (r, lines) = radio.through(&mut c, |c| {
            assert!(!c.looking() && c.shown().again && c.percent() >= percent, "{} after {percent}", c.percent());
            percent = c.percent();
        });
        let (r, what) = (r.unwrap(), std::format!("{ppm}, trimmed by {wanted}, moved by {moves}"));
        let m = r.moved.unwrap();
        assert!((m.by as f64 - moves).abs() < 0.05 && m.sure < 0.05, "{what}: {m:?}");
        assert_eq!(m.verdict(), verdict, "{what}: {m:?}");
        assert!((r.error as f64 - ppm - moves).abs() < 0.1 && (r.error - before.error - m.by).abs() < 1e-4, "{what}: {r:?}");
        assert_eq!(state(&lines, s[2]), None, "{what}: one left out isn't asked again");
        assert!(lines.iter().all(|l| (l.error.unwrap() as f64 / 100.0 - moves).abs() < 0.2), "{what}: {lines:?}");
        assert!(radio.ms < 65_000, "{what}: {} ms", radio.ms);
        assert!(c.kept().is_none(), "the first one's stay");
    }
}

/// Stations gone since: the others say it, and what is left is not changed by who is missing; too few say nothing. With
/// none kept it is a new measurement.
#[test]
fn again_with_stations_gone() {
    let s = stations();
    let mut radio = Radio::new(1.84, &s);
    radio.noise = 0.2;
    let mut first = Check::new(2);
    let before = radio.through(&mut first, |_| {}).0.unwrap();
    let kept = first.kept().unwrap();
    radio.ppm = 0.04;
    for gone in 1..=kept.n as usize {
        let f = |i: usize| kept.list[i].0;
        for e in radio.air.iter_mut().filter(|e| e.f == f(gone - 1)) {
            e.until = 0;
        }
        let (r, lines) = radio.through(&mut Check::again(2, &kept, -1.8), |_| {});
        assert_eq!(state(&lines, f(0)), Some(State::Lost));
        let left = kept.n as usize - gone;
        if left < FEWEST_AGAIN {
            assert!(matches!(r, Err(Stop::FewGood(_) | Stop::NoMiddle)), "{gone} gone: {r:?}");
        } else if let Ok(r) = r {
            let m = r.moved.unwrap();
            assert_eq!((r.stations as usize, m.verdict()), (left, Verdict::Works), "{gone} gone: {m:?}");
            assert!((r.error - before.error + 1.8).abs() < 3.0 * m.sure, "{gone} gone: {r:?}");
        } else {
            assert!(gone > 2, "{gone} gone: {r:?}");
        }
    }
    let c = Check::again(2, &Kept::NONE, -1.8);
    assert!(c.looking() && !c.shown().again);
}

/// A move too uneven to tell from none is called that.
#[test]
fn the_verdict() {
    let says = |by, sure, wanted| Moved { by, sure, wanted }.verdict();
    assert_eq!(says(-0.11, 0.03, -0.1), Verdict::Works);
    assert_eq!(says(-0.05, 0.03, -0.1), Verdict::Unsure);
    assert_eq!(says(0.0, 0.03, -0.1), Verdict::Wrong);
    assert_eq!(says(-0.1, 0.08, -0.1), Verdict::Unsure);
    assert_eq!(says(0.1, 0.08, -0.1), Verdict::Unsure);
    assert_eq!(says(-1.70, 0.04, -1.8), Verdict::Works);
    assert_eq!(says(-1.60, 0.04, -1.8), Verdict::Wrong);
}

/// Who counts: all within half a ppm of where six lie closest together, however much those scatter.
#[test]
fn who_counts() {
    let good = |errors: &[f32]| {
        let mut c = Check::new(2);
        c.n = errors.len() as u8;
        for (s, &e) in c.stations.iter_mut().zip(errors) {
            (s.error, s.state) = (e, State::Good);
        }
        c.agree();
        let (n, mean, _) = spread(c.good());
        (n, (mean * 1000.0).round() / 1000.0)
    };
    // a run on the radio: the last one counted, and made 0.07 of it
    assert_eq!(good(&[0.05, -0.08, 0.02, -0.35, -0.33, 0.33, 0.13, 0.77]), (7, -0.033));
    // none thrown away when all agree; three that don't, though they agree with each other
    assert_eq!(good(&[1.69, 1.59, 1.94, 1.44, 1.41, 2.15, 1.97]), (7, 1.741));
    assert_eq!(good(&[-4.3, -4.1, 0.1, -0.1, 0.2, 0.0, -0.2, 0.0, 0.0, -4.2]), (7, 0.0));
    // on the way: one alone, two that disagree, and the odd one of three
    assert_eq!(good(&[1.2]), (1, 1.2));
    assert_eq!(good(&[0.0, 2.0]).0, 0);
    assert_eq!(good(&[0.1, 1.9, -0.1]), (2, 0.0));
    assert_eq!(good(&[]).0, 0);
}

#[test]
fn no_result_rather_than_a_bad_one() {
    let s = stations();
    assert_eq!(Radio::new(0.0, &s[..5]).run(8).0, Err(Stop::Few(5)));
    assert_eq!(Radio::new(0.0, &[]).run(8).0, Err(Stop::Few(0)));
    let mut radio = Radio::new(0.0, &s);
    for (n, e) in radio.air.iter_mut().enumerate() {
        e.off = (n as f64 % 5.0 - 2.0) * 1.2;
    }
    let r = radio.run(8).0;
    assert!(matches!(r, Err(Stop::FewGood(_) | Stop::Bands)), "{r:?}");
}

// ---- more than selfcheck looks at ----

/// An edge that hardly falls says nothing of the middle, and one that falls too far has gone over the sudden drop.
#[test]
fn edges_too_flat_or_too_steep() {
    let by = |fall: f32, more: f32| {
        // the levels at EDGES, in its order: `fall` dB from 13 to 14 kHz, the upper side `more` dB on top
        let l = |hz: i32| -72.0 - fall * (hz.abs() - 13_000) as f32 / 1_000.0 - if hz == 14_000 { more } else { 0.0 };
        Station { f: mhz(400), sum: EDGES.map(|e| 2.0 * l(e)), rounds: 2, state: State::Waiting, found: 0, now: 0, error: 0.0, before: 0.0 }.by_edges(1.5)
    };
    assert_eq!(by(0.95, 0.0), None);
    assert!((by(1.05, 0.0).unwrap() - 1.5).abs() < 1e-4, "both sides alike: the rough middle was right");
    assert!((by(5.9, 0.0).unwrap() - 1.5).abs() < 1e-4);
    assert_eq!(by(6.1, 0.0), None);
    assert_eq!(by(3.0, 3.1), None, "one side over the drop is enough");
}

/// Two rounds, as the radio does it, among many different reflections and noises: never far off.
#[test]
fn two_rounds_are_enough() {
    let (mut worst, mut n) = (0f64, 0);
    for seed in 1..=60 {
        for ppm in [-7.3, -1.8, 0.09, 4.4] {
            let mut radio = Radio::new(ppm, &[]);
            radio.seed = seed * 7919;
            for f in stations() {
                let (tilt, dbm) = (radio.gauss() * 0.05, -52.0 - radio.random() * 10.0);
                radio.air.push(Emitter { f, dbm, off: 0.0, tilt, narrow: false, until: u32::MAX });
            }
            let (r, lines) = radio.run(2);
            let r = r.unwrap_or_else(|e| panic!("seed {seed}, {ppm}: {e:?} {lines:?}"));
            worst = worst.max((r.error as f64 - ppm).abs());
            n += 1;
        }
    }
    assert!(worst < 0.3, "{worst:.2} ppm off at worst of {n} runs");
}

/// Off by a channel or nearly: with two bands it never gives the wrong channel's result; with one band it says that it
/// can't tell.
#[test]
fn a_clock_far_off() {
    let s = stations();
    for tenths in (105..=400).step_by(5) {
        for ppm in [tenths as f64 / 10.0, -tenths as f64 / 10.0] {
            let r = Radio::new(ppm, &s).run(2).0;
            if let Ok(r) = r {
                assert!((r.error as f64 - ppm).abs() < 0.5, "{ppm} ppm off, and it says {r:?}");
            }
        }
    }
    for ppm in [11.5, -11.5] {
        assert_eq!(Radio::new(ppm, &s).run(2).0, Err(Stop::TooFar), "{ppm}");
    }
    assert_eq!(Radio::new(30.0, &s).run(2).0, Err(Stop::Bands));
    let one = Radio::new(31.5, &s[..8]).run(2).0.unwrap();
    assert!(one.one_band && one.error.abs() < 2.0, "a channel off, and it can't know: {one:?}");
    assert!(Radio::new(0.5, &s[..9]).run(2).0.unwrap().one_band, "one station in the other band is no proof");
}

/// A station that goes off the air is Lost, whenever it does, and not counted; the result stays right.
#[test]
fn a_station_goes_off_the_air() {
    let s = stations();
    // readings in the whole run; its last 140 are the two rounds
    let mut total = 0;
    Radio::new(1.0, &s[..10]).watched(2, |_| total += 1).0.unwrap();
    let round = 10 * 7;
    for until in [total - 2 * round + 5, total - round - 5, total - round + 5] {
        let (r, lines) = Radio::new(1.0, &s[..10]).with(3, |e| e.until = until).run(2);
        assert!((r.unwrap().error - 1.0).abs() < 0.3, "{until}: {r:?}");
        assert_eq!(state(&lines, s[3]), Some(State::Lost), "{until} of {total}: {lines:?}");
        assert!(lines.iter().find(|l| l.f == s[3]).unwrap().dbm < -90, "and the level it has now");
    }
    // all but five gone: no result
    let mut radio = Radio::new(1.0, &s[..10]);
    radio.air[..5].iter_mut().for_each(|e| e.until = total - 2 * round);
    assert_eq!(radio.run(2).0, Err(Stop::FewGood(5)));
}

/// What the screen gets after every reading: the stations as soon as they are known, strongest first; one Measuring at
/// a time; an error from a station's first round on; the progress never going back.
#[test]
fn the_list_on_the_way() {
    let s = stations();
    let mut radio = Radio::new(1.0, &s[..10]).with(2, |e| e.off = 1.5).with(0, |e| e.dbm = -66.0);
    for (n, e) in radio.air.iter_mut().enumerate().skip(1) {
        e.dbm = -50.0 - n as f64;
    }
    let (mut before, mut percent, mut seen, mut rounds) = (Vec::new(), 0, Vec::new(), Vec::new());
    let (r, end) = radio.watched(2, |c| {
        let now: Vec<Line> = c.stations().collect();
        assert!(c.percent() >= percent && c.percent() <= 100, "{} after {percent}", c.percent());
        percent = c.percent();
        if c.looking() {
            // it fills as they are found, and those known to be stations come first
            assert!(now.iter().all(|l| l.error.is_none()) && now.is_sorted_by_key(|l| l.state == State::Found), "{now:?}");
            if c.phase() == Phase::Looking(399) {
                assert_eq!(now.len(), 8, "the first band's, before it is done: {now:?}");
            }
            return;
        }
        assert!(before.is_empty() || now.len() == before.len(), "the list stays");
        assert!(now.iter().zip(&before).all(|(a, b): (&Line, &Line)| a.f == b.f), "in its order");
        for (l, b) in now.iter().zip(&before) {
            assert!(l.error.is_some() || b.error.is_none() || matches!(l.state, State::Weak | State::Measuring), "{b:?} then {l:?}");
        }
        let busy = now.iter().filter(|l| l.state == State::Measuring).count();
        assert_eq!(busy, c.round().is_some() as usize);
        if let Some(round) = c.round() {
            assert!(!now.is_empty());
            if rounds.last() != Some(&round) {
                rounds.push(round);
            }
            if round.0 == 1 {
                let at = now.iter().position(|l| l.state == State::Measuring).unwrap();
                assert!(now[..at].iter().all(|l| l.state != State::Waiting) && now[at + 1..].iter().all(|l| l.state == State::Waiting));
                assert_eq!(c.so_far().is_some(), now[..at].iter().any(|l| l.state == State::Good));
            }
        }
        for l in &now {
            if !seen.contains(&l.state) {
                seen.push(l.state);
            }
            assert!(l.error.is_none() || l.state != State::Weak);
        }
        before = now;
    });
    let r = r.unwrap();
    assert_eq!(rounds, [(1, 2), (2, 2)]);
    assert_eq!((percent, end.len()), (100, 10));
    assert!(end.windows(2).all(|w| w[0].dbm >= w[1].dbm - 2), "strongest first: {end:?}");
    for want in [State::Waiting, State::Measuring, State::Good, State::Weak, State::LeftOut] {
        assert!(seen.contains(&want), "{want:?} was never shown: {seen:?}");
    }
    assert!(end.iter().all(|l| !matches!(l.state, State::Waiting | State::Measuring)));
    let good: Vec<f32> = end.iter().filter(|l| l.state == State::Good).map(|l| l.error.unwrap() as f32 / 100.0).collect();
    assert!((good.iter().sum::<f32>() / good.len() as f32 - r.error).abs() < 0.01, "the result is the Good ones' mean");
}

/// The plan's time: under two minutes with ten stations and two rounds.
#[test]
fn under_two_minutes() {
    let mut radio = Radio::new(0.1, &stations());
    radio.run(2).0.unwrap();
    std::println!("{} s", radio.ms / 1000);
    assert!((60_000..120_000).contains(&radio.ms), "{} ms", radio.ms);
}

/// Nothing is kept outside: given up at any reading, the next one starts clean and finds the same.
#[test]
fn given_up_at_any_reading() {
    let s = stations();
    let whole = Radio::new(1.0, &s).run(2);
    for n in [1, 800, 2403, 2500, 2700, 2800] {
        let (mut c, mut radio) = (Check::new(2), Radio::new(1.0, &s));
        for _ in 0..n {
            if let Ask::Level { f, .. } = c.ask() {
                c.level(radio.hears(f));
            }
        }
        assert_eq!(Radio::new(1.0, &s).run(2), whole);
    }
}

/// Levels no receiver gives don't break it: it ends, with no result.
#[test]
fn nonsense_levels() {
    for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -300.0, 1e30] {
        let (mut c, mut n) = (Check::new(2), 0);
        while let Ask::Level { .. } = c.ask() {
            c.level(v);
            n += 1;
            assert!(n < 10_000);
        }
        assert!(matches!(c.ask(), Ask::End(Err(_))), "{v}");
        c.level(-60.0);
        assert!(matches!(c.ask(), Ask::End(Err(_))));
    }
    // random ones too, among them every kind
    let mut r = Radio::new(0.0, &[]);
    for _ in 0..300 {
        let mut c = Check::new(1);
        while let Ask::Level { .. } = c.ask() {
            let x = r.random();
            c.level(if x < 0.02 { f32::NAN } else if x < 0.04 { 1e30 } else { -140.0 + 120.0 * r.random() as f32 });
            let _ = (c.percent(), c.so_far(), c.stations().count());
        }
    }
}
