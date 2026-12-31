//! CAL-17: the user's crystal trim (MENU 0 9 9 4) on the simulated chip: saved 2 s after its last change and at power
//! off, read back at the next power-on, gone with a reset; the power cut at every step of a save leaves the old one or
//! the new one; the factory calibration beside it is never touched.

use ferrite_app::data::{Data, NoData, Op};
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::App;
use ferrite_core::layout::{CALIBRATION, TRIMS};
use ferrite_store::sim::SimFlash;
use ferrite_store::store::Job;
use ferrite_store::{block, FlashStore, Nor};

type Store = FlashStore<SimFlash, NoData>;

fn app() -> App {
    App::new(Box::leak(Box::new(Settings::DEFAULT)), Box::leak(Box::new(AlertInfo::NONE)))
}

fn mount(f: SimFlash) -> Store {
    FlashStore::mount(f, NoData)
}

fn cycle(s: Store) -> Store {
    mount(s.into_parts().0)
}

fn save(s: &Store, t: i16) -> bool {
    s.set_crystal_trim(t) && block(s.run(Job::TrimSave))
}

#[test]
fn saved_two_seconds_after_the_last_change() {
    let (s, a) = (mount(SimFlash::new()), app());
    assert!(s.save(&a));
    assert_eq!(s.crystal_trim(), 0, "a new radio has none");
    s.autosave(1000, &a);
    s.set_crystal_trim(-1);
    s.autosave(2500, &a);
    s.set_crystal_trim(-18); // the knob still turning
    let erased = |s: &Store| s.nor().erases[(TRIMS.start / 4096) as usize];
    let blank = |s: &Store| {
        let mut b = [0u8; 16];
        s.nor().read(TRIMS.start, &mut b).unwrap();
        b == [0xFF; 16]
    };
    s.autosave(3500, &a);
    assert!(blank(&s), "2 s from the last change, not the first");
    s.autosave(4600, &a);
    assert!(!blank(&s));
    let e = erased(&s);
    for t in (5000..60_000).step_by(500) {
        s.autosave(t, &a);
    }
    assert_eq!(erased(&s), e, "written once");
    assert_eq!(cycle(s).crystal_trim(), -18);
}

#[test]
fn saved_at_power_off_and_gone_with_a_reset() {
    let (s, a) = (mount(SimFlash::new()), app());
    assert!(s.save(&a));
    s.set_crystal_trim(31);
    s.flush(&a);
    let s = cycle(s);
    assert_eq!(s.crystal_trim(), 31);
    assert!(s.request(Op::Wipe));
    assert_eq!(s.crystal_trim(), 0);
    assert_eq!(cycle(s).crystal_trim(), 0);
}

/// CAL-18: never over 20 ppm, asked for or stored.
#[test]
fn held_at_twenty_ppm() {
    let s = mount(SimFlash::new());
    assert!(save(&s, i16::MAX));
    let s = cycle(s);
    assert_eq!(s.crystal_trim(), 200);
    assert!(save(&s, i16::MIN));
    assert_eq!(cycle(s).crystal_trim(), -200);
}

/// The power cut at every step of a save (the first one, a change, back to 0): the next power-on has the trim from
/// before or the new one, the calibration is as it was, and the next save works.
#[test]
fn power_cut_at_every_step_of_a_save() {
    let fresh = {
        let cal: Vec<u8> = (0..256u32).map(|i| i as u8 ^ 0x5A).collect();
        let s = mount(SimFlash::with_image(CALIBRATION.start, &cal));
        assert!(s.save(&app()));
        s.into_parts().0
    };
    let cal = |s: &Store| {
        let mut b = vec![0u8; CALIBRATION.len()];
        s.nor().read(CALIBRATION.start, &mut b).unwrap();
        (b, s.nor().erases[(CALIBRATION.start / 4096) as usize])
    };
    let want = cal(&mount(fresh.clone()));
    let set = {
        let s = mount(fresh.clone());
        assert!(save(&s, -18));
        s.into_parts().0
    };
    for (base, old, new) in [(&fresh, 0, -18), (&set, -18, 31), (&set, -18, 0)] {
        let steps = {
            let s = mount(base.clone());
            let at = s.nor().ops;
            assert!(save(&s, new));
            let n = s.nor().ops - at;
            n
        };
        assert!(steps > 0);
        let mut seen = [0u32; 2];
        for k in 0..steps {
            // Every step near the start and the end, and every 7th of the sector's copies between
            if k > 64 && k + 64 < steps && k % 7 != 0 {
                continue;
            }
            let s = mount(base.clone());
            let at = s.nor().ops;
            s.nor().cut_at = Some(at + k + 1);
            let _ = save(&s, new);
            let mut f = s.into_parts().0;
            f.power_on();
            let s = mount(f);
            let t = s.crystal_trim();
            assert!(t == old || t == new, "{old} to {new}, cut at step {k} of {steps}: read {t}");
            seen[(t == new) as usize] += 1;
            assert!(cal(&s) == want, "{old} to {new}, cut at {k}: the calibration changed");
            assert!(save(&s, 7), "{old} to {new}, cut at {k}: the next save");
            assert_eq!(cycle(s).crystal_trim(), 7);
        }
        assert!(seen[0] > 0, "{old} to {new}: a cut early keeps the old one");
    }
}
