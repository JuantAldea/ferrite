//! The check's page from TETRA ([`ferrite_core::tetra`]): the stations, and a second look at them once the trim is set.

use super::check::{ask, error, left, result, right, signed, word, At, Cells};
use super::*;
use crate::text::Txt;
use ferrite_core::tetra::{Answer, Phase, Shown, Stop, Verdict, FEWEST, FEWEST_AGAIN};

/// The trim it asks for with `now` in use. (Not after the second look: that says whether the trim works, and would go back
/// and forth between two as good as each other.)
pub(super) fn better(s: &Shown, now: i16) -> Option<i16> {
    let a = s.end()?.ok().filter(|a| a.moved.is_none())?;
    let t = xtrim::corrected(now, a.error);
    (t != now).then_some(t)
}

pub(super) fn head(s: &Shown) -> (Buf<32>, u8) {
    let mut b = Buf::<32>::new();
    let mut n = s.so_far.map_or(0, |s| s.1);
    match s.phase {
        Phase::Looking(mhz) => {
            let _ = uwrite!(b, "Looking: {} MHz", mhz);
        }
        Phase::Checking(found) => {
            b.set(b"Checking");
            n = found;
        }
        Phase::Middle => b.set(if s.again { b"Trim set" } else { b"First look" }),
        Phase::Round(r, of) => {
            let _ = uwrite!(b, "{} {} of {}", if s.again { "Check" } else { "Round" }, r, of);
        }
        Phase::End(r) => {
            n = 0; // (no room beside the result: the line under it)
            match r {
                Ok(Answer { moved: Some((_, v)), .. }) => b.set(match v {
                    Verdict::Works => b"The trim works",
                    Verdict::Unsure => b"Too close to tell",
                    Verdict::Wrong => b"The trim is wrong",
                }),
                Ok(a) => result(&mut b, a.error, a.sure),
                Err(_) => b.set(if s.again { b"Not checked" } else { b"No result" }),
            }
        }
    }
    (b, n)
}

pub(super) fn under(app: &App, s: &Shown) -> Buf<32> {
    let mut b = Buf::<32>::new();
    match (s.end(), s.so_far) {
        (None, Some((e, _))) if s.again => {
            b.push(b"Moved ");
            b.push(signed(e).as_bytes());
            b.push(b" so far");
        }
        (None, Some((e, _))) => {
            b.push(b"So far ");
            error(&mut b, e);
        }
        (None, None) if s.again => b.set(b"Same stations again"),
        (None, None) => {}
        (Some(Ok(Answer { moved: Some((by, _)), error: left, .. })), _) => {
            b.push(b"Moved ");
            b.push(signed(by).as_bytes());
            b.push(b", now ");
            b.push(signed(left).as_bytes());
        }
        (Some(Ok(_)), _) => ask(&mut b, app),
        (Some(Err(why)), _) => no_result(&mut b, why, s.again),
    }
    b
}

fn no_result(b: &mut Buf<32>, why: Stop, again: bool) {
    match why {
        Stop::Few(0) => b.set(b"No TETRA here"),
        Stop::Few(n) => {
            let _ = uwrite!(b, "Only {} here, {} needed", n, FEWEST as u8);
        }
        Stop::FewGood(n) => {
            let _ = uwrite!(b, "Only {} good, {} needed", n, if again { FEWEST_AGAIN } else { FEWEST } as u8);
        }
        Stop::NoMiddle => b.set(b"The stations disagree"),
        Stop::Bands => b.set(b"The bands disagree"),
        Stop::TooFar => b.set(b"More than 10 ppm off"),
    }
}

pub(super) fn note(app: &App, s: &Shown) -> Txt {
    const UNCHECKED: Txt = txt!("The trim is set, but not checked.");
    if app.check.at == At::Stopped {
        return if s.again { UNCHECKED } else { txt!("Something else took the receiver.") };
    }
    match s.end() {
        None if s.again => txt!("Each should move by the trim. PTT ends it."),
        None => txt!("It only listens, for 2 minutes. PTT ends it."),
        Some(Ok(a)) => match a.moved {
            Some((_, Verdict::Works)) => txt!("The stations moved by what the trim says."),
            Some((_, Verdict::Unsure)) => txt!("They moved too little, or too unevenly, to say."),
            Some((_, Verdict::Wrong)) => txt!("The stations did not move by what the trim says."),
            None if a.one_band => txt!("One band only: it can't tell a very big error."),
            None if better(s, app.trim.tenths).is_none() => txt!("As close as steps of 0.1 ppm get."),
            None if a.clear => txt!("This trim corrects receive and transmit."),
            None => txt!("Smaller than its \u{b1}: correcting it may not help."),
        },
        Some(Err(_)) if s.again => UNCHECKED,
        Some(Err(Stop::TooFar)) => txt!("Set the trim roughly by hand, then again."),
        Some(Err(_)) => txt!("Unplug the charger, or try near a window."),
    }
}

pub(super) fn heads(s: &Shown) -> Cells {
    let last: &[u8] = if s.again { b"moved" } else { b"ppm" };
    [left(FREQ_X, b"MHz", DIM), DBM_X.and_then(|x| right(x, b"dBm", DIM)), left(STATE_X, b"State", DIM), right(ERROR_X, last, DIM)]
}

pub(super) fn row(s: &Shown, i: usize) -> Cells {
    let Some(l) = s.lines().get(i) else { return Default::default() };
    let (mut f, mut dbm) = (Buf::<12>::new(), Buf::<12>::new());
    crate::screens::sat::mhz(l.f, true, &mut f);
    let _ = uwrite!(dbm, "{}{}", l.dbm, if HEADS.is_some() { "" } else { " dBm" });
    let (state, c) = word(l.state);
    // (the error has what the word leaves: "Left out" and "-10.12" side by side in large text)
    let x = STATE_X.0 + text4_width(state, &BODY);
    [
        left(FREQ_X, f.as_bytes(), TEXT),
        DBM_X.and_then(|x| right(x, dbm.as_bytes(), SUB)),
        left((STATE_X.0, x - STATE_X.0), state, c),
        l.error.and_then(|e| right((x, ERROR_X.0 + ERROR_X.1 - x), signed(e).as_bytes(), c)),
    ]
}
