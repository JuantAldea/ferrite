//! The check's page against GPS ([`ferrite_core::gpsclock`]): the minutes timed. It can't see a trim, so the ones in use are
//! counted in here, and nothing is measured again once another is set: the page says what is left.

use super::check::{ask, error, left, result, right, signed, word, At, Cells};
use super::*;
use crate::text::Txt;
use ferrite_core::gpsclock::{hundredths, moved, Phase, Shown, Stop};
use ferrite_core::tetra::State;

/// The trim it asks for with `now` in use.
pub(super) fn better(s: &Shown, now: i16) -> Option<i16> {
    s.end()?.ok()?.trim(s.factory, now)
}

pub(super) fn head(app: &App, s: &Shown) -> (Buf<32>, u8) {
    let mut b = Buf::<32>::new();
    match s.phase {
        Phase::Waiting => {
            b.set(b"Waiting for GPS");
            return (b, s.used);
        }
        Phase::Minute(i, of) => {
            let _ = uwrite!(b, "Minute {} of {}", i, of);
        }
        Phase::End(Ok(a)) => result(&mut b, a.left(s.factory, app.trim.tenths), a.sure()),
        Phase::End(Err(_)) => b.set(b"No result"),
    }
    (b, 0)
}

pub(super) fn under(app: &App, s: &Shown) -> Buf<32> {
    let mut b = Buf::<32>::new();
    match (s.end(), s.so_far) {
        (None, Some(e)) => {
            b.push(b"So far ");
            error(&mut b, hundredths(e + moved(s.factory, app.trim.tenths)));
        }
        (None, None) => {}
        (Some(Ok(_)), _) => ask(&mut b, app),
        (Some(Err(why)), _) => b.set(match why {
            Stop::NoFix => b"No steady GPS fix",
            Stop::Few => b"Too few good minutes",
            Stop::Disagree => b"The minutes disagree",
            Stop::TooFar => b"More than 10 ppm off",
            Stop::Module => b"GPS module not known",
        }),
    }
    b
}

pub(super) fn note(app: &App, s: &Shown) -> Txt {
    if app.check.at == At::Stopped {
        return txt!("Something else took the receiver.");
    }
    match s.end() {
        None if s.phase == Phase::Waiting => txt!("Leave it under open sky. PTT ends it."),
        None => txt!("3 minutes that agree end it. So does PTT."),
        Some(Ok(_)) if better(s, app.trim.tenths).is_some() => txt!("This trim corrects receive and transmit."),
        Some(Ok(_)) if app.trim.tenths != 0 => txt!("Worked out with your trim, not measured again."),
        Some(Ok(_)) => txt!("As close as steps of 0.1 ppm get."),
        Some(Err(Stop::TooFar | Stop::Module)) => txt!("Measure by TETRA, or set it by hand."),
        Some(Err(_)) => txt!("Try outside, with the sky all around."),
    }
}

/// A minute of the list, in hundredths of a ppm.
pub(crate) enum Minute {
    /// The chip's part with its trims, GPS's, and the two added up.
    Good([i16; 3]),
    LeftOut,
    /// The one it is at.
    Now,
}

impl Minute {
    pub(crate) fn word(&self) -> (&'static [u8], u16) {
        word(match self {
            Minute::Good(_) => State::Good,
            Minute::LeftOut => State::LeftOut,
            Minute::Now => State::Measuring,
        })
    }
}

/// Minute `i`, if it is listed.
pub(crate) fn minute(app: &App, s: &Shown, i: usize) -> Option<Minute> {
    if i >= listed(app, s) {
        return None;
    }
    Some(match s.rows().get(i) {
        Some(&Some((chip, gps))) => {
            let chip = chip + moved(s.factory, app.trim.tenths);
            Minute::Good([chip, gps, chip + gps].map(hundredths))
        }
        Some(None) => Minute::LeftOut,
        None => Minute::Now,
    })
}

/// The minutes over, and the one it is at.
pub(super) fn listed(app: &App, s: &Shown) -> usize {
    s.rows().len() + (app.check.running() && matches!(s.phase, Phase::Minute(..))) as usize
}

pub(super) fn heads() -> Cells {
    let [chip, gps] = PARTS_X.map_or([None, None], |[a, b]| [right(a, b"Chip", DIM), right(b, b"GPS", DIM)]);
    [left(FREQ_X, b"Minute", DIM), chip, gps, right(ERROR_X, b"ppm", DIM)]
}

/// Where the screen is wide enough a good minute has its two parts, and the state's word stands for itself; or else the
/// word and the sum.
pub(super) fn row(app: &App, s: &Shown, i: usize) -> Cells {
    let Some(m) = minute(app, s, i) else { return Default::default() };
    let mut b = Buf::<12>::new();
    let _ = uwrite!(b, "{}{}", if PARTS_X.is_some() { "" } else { "Min " }, i as u32 + 1);
    let (n, (state, c)) = (left(FREQ_X, b.as_bytes(), TEXT), m.word());
    let sum = |e| right(ERROR_X, signed(e).as_bytes(), c);
    match (m, PARTS_X) {
        (Minute::Good([chip, gps, e]), Some([a, b])) => [n, right(a, signed(chip).as_bytes(), SUB), right(b, signed(gps).as_bytes(), SUB), sum(e)],
        (Minute::Good([_, _, e]), None) => [n, left(STATE_X, state, c), sum(e), None],
        (_, Some([a, b])) => [n, right((a.0, b.0 + b.1 - a.0), state, c), None, None],
        (_, None) => [n, left(STATE_X, state, c), None, None],
    }
}
