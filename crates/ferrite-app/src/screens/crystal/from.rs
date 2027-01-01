//! What to measure the clock by: GPS or TETRA, each with what it needs. Nothing chooses by itself: the radio can't know
//! whether it is about to be taken outside.

use super::*;
use crate::screens::groups::Help;
use crate::text::Txt;
use ferrite_core::model::GPS_CLOCK;

/// A way to measure it: a row of the list.
struct Way {
    name: &'static str,
    /// Where it works, beside the name.
    place: &'static str,
    /// What it needs, in the box below.
    needs: Txt,
    /// Why it can't be used on this radio, if it can't (MENU-14).
    greyed: Option<&'static str>,
    job: Job,
}

const WAYS: &[Way; 2] = &[
    Way {
        name: "GPS",
        place: "outside",
        needs: txt!("Under open sky: 3 minutes once GPS has a fix."),
        greyed: if GPS_CLOCK { None } else { Some(crate::NO_BSAVE_WHY) },
        job: Job::Gps,
    },
    Way { name: "TETRA", place: "indoors too", needs: txt!("Needs 6 TETRA stations: about 2 minutes."), greyed: None, job: Job::Measure },
];
const ROWS: u8 = WAYS.len() as u8;

/// Opened on the first one this radio has.
pub(super) const PAGE: Crystal = Crystal { page: Page::From, top: !GPS_CLOCK as u8 };

pub(super) fn go(this: Crystal, app: &mut App, d: i32) {
    app.screen = Screen::Crystal(Crystal { top: (this.top as i32 + d).rem_euclid(ROWS as i32) as u8, ..this });
}

fn open(row: u8, app: &mut App) {
    let way = &WAYS[row as usize];
    match way.greyed {
        Some(why) => app.show_toast(way.name.as_bytes(), why.as_bytes(), false),
        None => check::start(app, way.job),
    }
}

pub(super) fn key(this: Crystal, app: &mut App, e: KeyEvent) {
    match (e.key, e.press) {
        (Key::Up, Press::Short | Press::Repeat) => go(this, app, -1),
        (Key::Down, Press::Short | Press::Repeat) => go(this, app, 1),
        (Key::Menu, Press::Short) => open(this.top, app),
        (Key::Digit(n @ 1..=ROWS), Press::Short) => {
            app.screen = Screen::Crystal(Crystal { top: n - 1, ..this });
            open(n - 1, app);
        }
        (Key::Exit, Press::Short) => app.screen = Screen::Crystal(Crystal::default()),
        _ => {}
    }
}

pub(super) fn render(this: Crystal, app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, 1u8);
    let (y0, y1, base) = HEAD;
    if app.dirty(1, 1) {
        w::field(lcd, 8, W - 16, y0, y1, base, b"Measure by", const { &w::st(HEAD_F, TEXT, BG, Align::Left) });
    }
    let (y, h) = FROM;
    for (i, way) in WAYS.iter().enumerate() {
        let selected = i == this.top as usize;
        let value = way.greyed.filter(|_| !selected).unwrap_or(way.place).as_bytes(); // (selected, the box below says why)
        let r = w::Row { num: Some(i as u8 + 1), name: way.name.as_bytes(), value, dot: false, selected, grey: way.greyed.is_some() };
        app.menu_row(lcd, i, y + i as i32 * h, h, &r);
    }
    let way = &WAYS[this.top as usize];
    let help = way.greyed.map_or(Help::Note(Some(way.needs)), Help::Why);
    app.help_note(lcd, w::HINT_Y - HELP_H - 4, HELP_H, help, b"MENU 0 9 9 4");
}
