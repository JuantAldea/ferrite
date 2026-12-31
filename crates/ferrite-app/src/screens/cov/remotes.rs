//! Remotes (MENU 0 2 7); on the radio that hasn't them (`model::NO_REMOTES`) its row is greyed and nothing else runs.
use super::*;
use crate::data::{Data, Remote};
use ferrite_core::remotes::KINDS;
use ferrite_core::txplan::{Refusal, Region};
use ferrite_ui::text::Buf;

fn codes(t: &mut T) -> Vec<RadioCmd> {
    t.cmds().into_iter().filter(|c| matches!(c, RadioCmd::RemoteCode { .. } | RadioCmd::Transmit { .. } | RadioCmd::TransmitData { .. })).collect()
}

/// The sample's remote open, ready to send; None on the radio without remotes.
fn open() -> Option<T> {
    if ferrite_core::model::NO_REMOTES {
        return None;
    }
    let mut t = T::ready();
    t.app.set_region(Some(Region::Us), false);
    t.taps(&[Key::Menu, Key::Digit(0), Key::Digit(2), Key::Digit(7)]);
    assert_eq!(t.name(), "Remotes");
    t.tap(Key::Digit(1));
    assert_eq!(t.name(), "Remote");
    t.cmds();
    Some(t)
}

/// The radio's answer: the packet is out.
fn answer(t: &mut T) {
    t.live.tx.codes_sent = t.live.tx.codes_sent.wrapping_add(1);
    t.wait(100);
}

/// The journey: an empty place opened, its ten switches typed, saved, named, its power set, sent, deleted.
#[test]
fn a_remote_added_named_sent_and_deleted() {
    let Some(mut t) = open() else { return };
    t.tap(Key::Exit);
    t.tap(Key::Digit(3));
    assert_eq!(t.name(), "Switches", "an empty place opens on its switches");
    for d in [1, 0, 1, 1, 0, 0, 0, 0, 1, 0] {
        t.tap(Key::Digit(d));
    }
    assert!(t.s.remote(2).is_none(), "nothing kept until OK");
    t.tap(Key::Menu);
    assert_eq!(t.s.remote(2), Some(Remote { switches: 0b01_0000_1101, ..Remote::default() }), "switch 1 first, Low power");
    assert_eq!(t.name(), "Remote");
    t.tap(Key::Hash);
    assert_eq!(t.name(), "Text entry");
    t.taps(&[Key::Digit(4), Key::Digit(4), Key::Digit(4), Key::Menu]); // I
    assert_eq!((t.name(), t.s.remote(2).unwrap().name.as_bytes()), ("Remote", &b"I"[..]));
    t.tap(Key::Up);
    assert_eq!(t.s.remote(2), Some(Remote { kind: 0, power: 1, packets: 10, name: Buf::from(b"I"), switches: 0b01_0000_1101 }), "the power kept with it, the rest as it was");
    t.tap(Key::Digit(2));
    t.cmds();
    t.ptt(true);
    assert_eq!(codes(&mut t), [RadioCmd::RemoteCode { slot: 0, kind: 0, button: 1, power: 1, packets: 10, switches: [0b0000_1101, 1] }]);
    answer(&mut t);
    t.ptt(false);
    t.tap(Key::Exit);
    t.tap(Key::Star);
    assert!(t.s.remote(2).is_some(), "asked first");
    t.tap(Key::Menu);
    assert_eq!((t.s.remote(2), t.name()), (None, "Remotes"));
}

/// The packets are asked for once a press, however long PTT is held and whatever the answer, and nothing at the release.
#[test]
fn holding_ptt_sends_no_more_than_set() {
    let Some(mut t) = open() else { return };
    t.ptt(true);
    let c = t.cmds();
    let plan = c.iter().position(|c| *c == RadioCmd::TxPlan { tx: KINDS[0].freq, region: 0, extend: false, confirmed: false });
    let code = c.iter().position(|c| matches!(c, RadioCmd::RemoteCode { button: 0, power: 0, .. }));
    assert!(plan.is_some() && plan < code, "the plan, on the remote's own frequency, then the code: {c:?}");
    answer(&mut t);
    t.wait(20_000);
    t.ptt(false);
    t.wait(1_000);
    assert_eq!(codes(&mut t), [], "held 20 s: no more, and no unkey of the slot");
    assert!(t.app.radio.keyed.is_none() && !t.app.radio.data_keyed && t.app.radio.code.is_none());
    t.ptt(true);
    assert_eq!(codes(&mut t).len(), 1, "the next press sends the next");
    // not answered yet: a second press waits for it
    t.ptt(false);
    t.ptt(true);
    assert_eq!(codes(&mut t), []);
    t.ptt(false);
}

/// * types the packets: kept with the remote, sent from the next press on; OK with nothing typed stays, BACK leaves.
#[test]
fn packets_are_typed_and_kept() {
    let Some(mut t) = open() else { return };
    for (keys, n) in [(&[3u8][..], 3u8), (&[0], 0), (&[9, 9, 9], 99), (&[0, 7], 7)] {
        t.tap(Key::Star);
        assert_eq!(t.name(), "Text entry");
        assert!(t.app.text.is_empty(), "typed at once, nothing to clear");
        t.tap(Key::Menu);
        assert_eq!((t.name(), t.toast().as_str()), ("Text entry", "Packets / 0 to 99"));
        for &d in keys {
            t.tap(Key::Digit(d));
        }
        t.tap(Key::Menu);
        assert_eq!((t.name(), t.s.remote(0).unwrap().packets), ("Remote", n));
        t.cmds();
        t.ptt(true);
        assert!(matches!(codes(&mut t)[..], [RadioCmd::RemoteCode { packets, .. }] if packets == n));
        t.ptt(false);
        answer(&mut t);
        assert!(t.app.radio.code.is_none());
    }
    t.taps(&[Key::Star, Key::Exit]);
    assert_eq!((t.name(), t.s.remote(0).unwrap().packets), ("Remote", 7));
    // the switches and the power saved after it keep it
    t.taps(&[Key::Menu, Key::Digit(1), Key::Menu, Key::Up]);
    assert_eq!(t.s.remote(0).unwrap().packets, 7);
}

/// * on the switches' page: the count goes with the switches being set, kept by OK, given up by BACK.
#[test]
fn packets_are_set_with_the_switches() {
    let Some(mut t) = open() else { return };
    let was = t.s.remote(0).unwrap();
    for (last, packets, switches) in [(Key::Exit, was.packets, was.switches), (Key::Menu, 5, was.switches ^ 1)] {
        t.taps(&[Key::Menu, Key::Digit(1 - (was.switches & 1) as u8), Key::Star, Key::Digit(5), Key::Menu]);
        assert_eq!((t.name(), t.s.remote(0)), ("Switches", Some(was)), "back on the switches, nothing kept yet");
        t.tap(last);
        assert_eq!((t.name(), t.s.remote(0)), ("Remote", Some(Remote { packets, switches, ..was })));
        t.cmds();
        t.ptt(true);
        assert!(matches!(codes(&mut t)[..], [RadioCmd::RemoteCode { packets: p, switches: [s, _], .. }] if p == packets && s as u32 == switches & 0xFF));
        t.ptt(false);
        answer(&mut t);
    }
    // a new remote: before it is kept at all
    t.taps(&[Key::Exit, Key::Digit(4), Key::Digit(1), Key::Star, Key::Digit(0), Key::Menu]);
    assert_eq!((t.name(), t.s.remote(3)), ("Switches", None));
    t.tap(Key::Menu);
    assert_eq!(t.s.remote(3), Some(Remote { packets: 0, switches: 1, ..Remote::default() }));
}

/// The remote open with `n` packets a press, and PTT down on it.
fn sending(n: u8) -> Option<T> {
    let mut t = open()?;
    let r = t.s.remote(0).unwrap();
    assert!(t.s.request(crate::data::Op::Remote(0, Some(Remote { packets: n, ..r }))));
    t.tap(Key::Exit);
    t.tap(Key::Digit(1));
    t.cmds();
    assert!(!t.app.code_on());
    t.ptt(true);
    assert!(t.app.code_on() && t.app.radio.data_keyed);
    Some(t)
}

/// 0 packets: on while PTT is held, ended by the release, by leaving the page and by 0 8 1's time; the radio's answer
/// is waited for only from then on.
#[test]
fn none_set_sends_while_ptt_is_held() {
    let Some(mut t) = sending(0) else { return };
    t.wait(20_000);
    assert!(t.app.code_on() && t.app.radio.code.is_some(), "held 20 s");
    t.ptt(false);
    assert!(!t.app.code_on() && t.app.radio.code.is_some(), "ending: the answer still to come");
    t.wait(500);
    t.ptt(true);
    assert!(!t.app.code_on(), "a press before the answer starts nothing");
    t.ptt(false);
    answer(&mut t);
    assert_eq!((t.toast().as_str(), t.app.radio.code.is_none(), t.app.radio.data_keyed), ("Button 1 / sent", true, false));

    let mut t = sending(0).unwrap();
    t.tap(Key::Exit);
    assert!(!t.app.code_on(), "the page left with PTT held");
    t.tap(Key::Digit(1));
    assert!(!t.app.code_on(), "and back on it");
    answer(&mut t);

    let mut t = sending(0).unwrap();
    t.app.power_off();
    assert!(!t.app.code_on(), "power off, before any tick");

    let mut t = sending(0).unwrap();
    let limit = t.app.set.tx_timeout_s() * 1000;
    t.wait(limit - 1_000);
    assert!(t.app.code_on());
    t.wait(1_000);
    assert!(!t.app.code_on(), "0 8 1's time is up");
    answer(&mut t);
    assert_eq!(t.toast(), "TX timeout / release PTT");
    t.wait(5_000);
    assert!(!t.app.code_on() && t.app.radio.code.is_none(), "PTT still held: nothing more");

    let mut t = sending(0).unwrap();
    t.ptt(false);
    t.wait(2_200);
    assert!(t.app.radio.code.is_none() && !t.app.radio.data_keyed, "no answer: over");
}

/// A count goes on after PTT is let go, and only leaving the page cuts it short; its answer may take as long as it does.
#[test]
fn a_count_is_sent_whole() {
    let Some(mut t) = sending(99) else { return };
    t.ptt(false);
    t.wait(8_000);
    assert!(t.app.code_on() && t.app.radio.code.is_some(), "99 packets take 8.7 s");
    t.wait(3_000);
    assert!(t.app.radio.code.is_none(), "no answer 2 s after them: over");
    let mut t = sending(99).unwrap();
    t.ptt(false);
    t.wait(1_000);
    t.tap(Key::Exit);
    assert!(!t.app.code_on(), "BACK ends it");
    answer(&mut t);
    assert!(t.app.radio.code.is_none() && !t.app.radio.data_keyed);
}

/// ◄► and the knob pick the button PTT sends, and leave the power alone.
#[test]
fn left_and_right_pick_the_button() {
    let Some(mut t) = open() else { return };
    let was = t.s.remote(0);
    for (k, button) in [(Key::Right, 1), (Key::Left, 0), (Key::Left, 1), (Key::Right, 0), (Key::Digit(2), 1), (Key::Digit(1), 0)] {
        t.tap(k);
        t.ptt(true);
        assert!(matches!(codes(&mut t)[..], [RadioCmd::RemoteCode { button: b, power: 0, .. }] if b == button), "{k:?}");
        t.ptt(false);
        answer(&mut t);
    }
    assert_eq!(t.s.remote(0), was);
}

/// ▲▼ stop at the ends, hold 2 goes round (KEY-11).
#[test]
fn power_steps() {
    let Some(mut t) = open() else { return };
    let mut at = |k: Key, hold: bool| {
        if hold { t.hold(k) } else { t.tap(k) }
        t.s.remote(0).unwrap().power
    };
    assert_eq!([Key::Down, Key::Up, Key::Up, Key::Up, Key::Down].map(|k| at(k, false)), [0, 1, 2, 2, 1]);
    assert_eq!([0; 3].map(|_| at(Key::Digit(2), true)), [2, 0, 1]);
}

/// Refused here and by the Radio task, or not answered: said, nothing keyed, and the next press tries again.
#[test]
fn refusals_are_said() {
    let Some(mut t) = open() else { return };
    t.app.radio.tx_built = false;
    t.ptt(true);
    assert_eq!(codes(&mut t), [], "a receive-only build");
    t.ptt(false);
    t.app.radio.tx_built = true;
    t.ptt(true);
    assert_eq!(codes(&mut t).len(), 1);
    (t.live.tx.refused, t.live.tx.refusals) = (Some(Refusal::NotCalibrated), t.live.tx.refusals.wrapping_add(1));
    t.wait(100);
    t.ptt(false);
    assert!(t.app.radio.code.is_none() && !t.app.radio.data_keyed);
    t.ptt(true);
    assert_eq!(codes(&mut t).len(), 1, "an old refusal doesn't answer the next");
    t.wait(3_100);
    assert!(t.app.radio.code.is_none() && !t.app.radio.data_keyed, "no answer: over");
    t.ptt(false);
    assert_eq!(t.name(), "Remote", "still there");
}

/// The list and the switches transmit the slot as any screen does (KEY-7), and BACK there keeps what was stored.
#[test]
fn ptt_elsewhere_is_the_slots() {
    let Some(mut t) = open() else { return };
    let was = t.s.remote(0);
    t.taps(&[Key::Menu, Key::Digit(0), Key::Digit(0), Key::Exit]);
    assert_eq!((t.name(), t.s.remote(0)), ("Remote", was));
    t.tap(Key::Exit);
    t.cmds();
    t.ptt(true);
    assert_eq!(codes(&mut t), [RadioCmd::Transmit { slot: 0, on: true }]);
    t.ptt(false);
}

/// The RM-08's row says why, and doesn't open (MENU-14).
#[test]
fn greyed_where_there_are_none() {
    let t = T::ready();
    let why = crate::screens::groups::greyed(&t.app, &[2, 7]);
    assert_eq!(why, ferrite_core::model::NO_REMOTES.then_some(crate::NO_BSAVE_WHY));
}
