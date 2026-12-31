//! The TETRA measurement (`ferrite_core::tetra`) against selfcheck, the Python tool it comes from, which measures a radio
//! from the computer over the cable: `tests/tetra/*.txt` are runs of it on pretend radios (made-up stations), with
//! every level it heard and what it made of them. Given the same levels, this one must tune the same frequencies in
//! the same order and find the same error for every station, to 0.01 ppm. Which stations count is its own rule (the
//! tool's let a wrong one in now and then), so that rule is written a second time here. `TETRA_TRACES` names a folder
//! with more runs.

use ferrite_core::tetra::{Ask, Check, Line, State, Stop};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Trace {
    rounds: u8,
    look: HashMap<u32, f32>,
    /// A signal's shape (13 levels), by its frequency.
    shape: HashMap<u32, Vec<f32>>,
    level: Vec<(u32, f32)>,
    /// Each station's error (None: weak).
    stations: Vec<(u32, Option<f64>)>,
}

impl Trace {
    /// Whether an error counts, and the result: the error, and how sure. The six that lie closest together say where,
    /// and all within half a ppm of their mean count; six at least.
    fn answer(&self) -> (impl Fn(f64) -> bool + use<>, Option<(f64, f64)>) {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let mut e: Vec<f64> = self.stations.iter().filter_map(|s| s.1).collect();
        e.sort_by(f64::total_cmp);
        let close = if e.len() < 6 { e.len() / 2 + 1 } else { 6 };
        let centre = e.windows(close).min_by(|a, b| (a[close - 1] - a[0]).total_cmp(&(b[close - 1] - b[0]))).map_or(0.0, mean);
        let counts = move |x: f64| (x - centre).abs() <= 0.5;
        e.retain(|&x| counts(x));
        let (n, m) = (e.len() as f64, mean(&e));
        let scatter2 = e.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0);
        (counts, (e.len() >= 6).then(|| (m, (scatter2 / n + 0.15 * 0.15).sqrt())))
    }
}

fn read(p: &Path) -> Trace {
    let mut t = Trace::default();
    for l in std::fs::read_to_string(p).unwrap().lines() {
        let w: Vec<&str> = l.split(' ').collect();
        let f = || w[1].parse::<u32>().unwrap();
        let num = |s: &&str| s.parse::<f32>().unwrap();
        match w[0] {
            "rounds" => t.rounds = f() as u8,
            "look" => t.look.extend(w[2..].iter().enumerate().map(|(i, v)| (f() + 1_250 * i as u32, num(v)))),
            "shape" => drop(t.shape.insert(f(), w[2..].iter().map(num).collect())),
            "level" => t.level.push((f(), num(&w[2]))),
            "station" => t.stations.push((f(), w[2].parse().ok())),
            // (the tool's own result, by its own rule for who counts)
            _ => assert!(matches!(w[0], "result" | "stopped")),
        }
    }
    t
}

/// The run on a trace's levels, every frequency it asks for checked: (its end, its list, how far the results differ).
fn replay(name: &str, t: &Trace) -> (Result<f64, Stop>, f64) {
    let mut c = Check::new(t.rounds);
    let (mut looks, mut next, mut signal, mut shapes) = (0, 0, 0u32, 0);
    let end = loop {
        let f = match c.ask() {
            Ask::End(r) => break r,
            Ask::Level { f, .. } => f,
        };
        if looks < t.look.len() {
            looks += 1;
            c.level(t.look[&f]);
        } else if c.looking() {
            // the shapes: from 30 kHz under a signal to 30 over, twice, each time the mean the tool made of its two
            let i = shapes % 13;
            if shapes % 26 == 0 {
                signal = f + 3_000;
            }
            assert_eq!(f + 3_000, signal + 500 * i as u32, "{name}");
            let s = t.shape.get(&signal).unwrap_or_else(|| panic!("{name}: the tool didn't look at {signal}"));
            shapes += 1;
            c.level(s[i]);
        } else {
            // a station's middle, once a round, is for the list alone: the tool doesn't read it
            let busy: Option<Line> = c.stations().find(|l| l.state == State::Measuring);
            if let Some(l) = busy.filter(|l| l.f.abs_diff(f) < 600) {
                c.level(l.dbm as f32);
                continue;
            }
            let (told, dbm) = *t.level.get(next).unwrap_or_else(|| panic!("{name}: more readings than the tool's"));
            assert!(f.abs_diff(told) <= 1, "{name}: reading {next} at {f}, the tool's at {told}");
            next += 1;
            c.level(dbm);
        }
    };
    assert_eq!(next, t.level.len(), "{name}: every one of the tool's readings");
    let lines: Vec<Line> = c.stations().collect();
    match end {
        // it stopped before the edges: the tool has nothing on a station
        Err(Stop::Few(n)) => assert!(lines.len() == n as usize && t.level.is_empty(), "{name}"),
        Err(Stop::NoMiddle) => assert!(t.stations.is_empty() && !t.level.is_empty(), "{name}"),
        _ => assert_eq!(lines.len(), t.stations.len(), "{name}"),
    }
    let mut off = 0f64;
    let (counts, result) = t.answer();
    for (l, (f, e)) in lines.iter().zip(&t.stations) {
        assert_eq!((l.f, l.state), (*f, e.map_or(State::Weak, |e| if counts(e) { State::Good } else { State::LeftOut })), "{name}");
        if let Some(e) = e {
            // the list has whole hundredths
            off = off.max((l.error.unwrap() as f64 / 100.0 - e).abs() - 0.005);
        }
    }
    if let (Ok(r), Some((e, sure))) = (&end, result) {
        off = off.max((r.error as f64 - e).abs()).max((r.sure as f64 - sure).abs());
    }
    (end.map(|r| r.error as f64), off)
}

fn all(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "txt")).collect();
    v.sort();
    v
}

#[test]
fn the_same_answer_as_selfcheck() {
    let mut files = all(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tetra"));
    assert!(files.len() >= 3);
    if let Some(d) = std::env::var_os("TETRA_TRACES") {
        files.extend(all(Path::new(&d)));
    }
    let (mut results, mut none, mut safer, mut worst) = (0, 0, 0, 0f64);
    for p in &files {
        let (name, t) = (p.file_stem().unwrap().to_string_lossy(), read(p));
        let (end, off) = replay(&name, &t);
        assert!(off <= 0.01, "{name}: {off:.4} ppm from the tool's");
        worst = worst.max(off);
        match (end, t.answer().1) {
            (Ok(_), Some(_)) => results += 1,
            (Err(_), None) => none += 1,
            // it compares the bands too, which the tool doesn't
            (Err(why @ (Stop::Bands | Stop::TooFar)), Some(r)) => {
                println!("{name}: {why:?}, the tool {r:?}");
                safer += 1
            }
            (end, tool) => panic!("{name}: {end:?}, and the tool {tool:?}"),
        }
    }
    println!("{} runs: {results} results within {worst:.1e} ppm, {none} without one in both, {safer} refused here alone", files.len());
}
