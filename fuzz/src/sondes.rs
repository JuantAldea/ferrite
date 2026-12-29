//! Radiosondes (digimodes/urs41, ferrite_core::sonde): what the `sonde_*` targets feed. Apart from `harness.rs`, which
//! ferrite-app's tests build too, without the radiosondes.

use ferrite_core::decoders::Found;

/// Everything a sonde's row and page read.
fn sondes_read(live: &ferrite_app::sonde::SondeLive, now_s: u32) {
    use ferrite_core::sonde::{ago, KEEP, SECONDS};
    assert!(live.len() as usize <= KEEP);
    for i in 0..live.len() {
        let s = live.get(i).expect("every sonde counted is there");
        assert!(!s.serial().is_empty() && s.serial().iter().all(|c| (0x20..0x7F).contains(c)));
        assert!(live.model(&s).as_bytes().iter().all(|c| (0x20..0x7F).contains(c)));
        assert!(s.course < 360 && ago(now_s, s.at_s) < SECONDS);
        assert!(s.temperature().is_none_or(|t| (-1500..=1000).contains(&t)));
        assert_eq!(s.last_ten(now_s * 1000).len(), ferrite_core::sonde::TEN);
        assert!(s.humidity().is_none_or(|h| h <= 100) && s.pressure().is_none_or(|p| (10..=11_000).contains(&p)));
    }
}

/// An RS41's frames into the list the screen shows. Input: operations, each a byte and what it takes: a frame's 320 or
/// 518 bytes as heard (shorter ones too); a frame built whole, its check bytes good, from blocks of any number, length
/// and content (so the fields are reached); time passing. Returns how many sondes are listed.
pub fn sonde_frame(data: &[u8]) -> usize {
    use urs41::{Builder, EXTENDED, STANDARD};
    let live = ferrite_app::sonde::SondeLive::new();
    let (mut d, mut now_s) = (data, 0u32);
    while let Some((&op, rest)) = d.split_first() {
        d = rest;
        let size = if op & 0x80 != 0 { EXTENDED } else { STANDARD };
        match op % 4 {
            0 => {
                let (f, rest) = d.split_at(size.min(d.len()));
                d = rest;
                let _ = live.frame(&mut f.to_vec(), ferrite_core::sonde::DEFAULT, now_s * 1000);
            }
            1 | 2 => {
                let mut f = vec![0; size];
                let mut b = Builder::new(&mut f).expect("a frame's length");
                while let [id, len, rest @ ..] = d {
                    let (block, rest) = rest.split_at((*len as usize).min(rest.len()));
                    if !b.block(*id, block) {
                        break; // full: the next frame starts here
                    }
                    d = rest;
                    if op & 0x40 != 0 && *id == 0x76 {
                        break;
                    }
                }
                b.finish();
                let _ = live.frame(&mut f, ferrite_core::sonde::DEFAULT, now_s * 1000);
            }
            _ => now_s = (now_s + (op as u32) * (op as u32) * 60) % ferrite_core::sonde::SECONDS,
        }
        sondes_read(&live, now_s);
    }
    live.len() as usize
}

/// Any audio through the radio's decoder slot with the RS41 receiver in it, in the DSP task's blocks; every frame it gives
/// into the list. Input: 16-bit samples at 24 kHz. Returns how many sondes are listed.
pub fn sonde_audio(data: &[u8]) -> usize {
    use ferrite_core::decoders::Claim;
    let x: Vec<i16> = data.as_chunks::<2>().0.iter().map(|&c| i16::from_le_bytes(c)).collect();
    let live = ferrite_app::sonde::SondeLive::new();
    let mut d = ferrite_core::decoders::Decoder::afsk();
    d.set(Claim::Sonde, ferrite_core::msg::DecoderKind::Off);
    for block in x.chunks(96) {
        d.push(block, |f| {
            let Found::Sonde(b) = f else { panic!("the sonde's receiver gave something else") };
            assert!(b.len() == urs41::STANDARD || b.len() == urs41::EXTENDED);
            let _ = live.frame(&mut b.to_vec(), ferrite_core::sonde::DEFAULT, 1000);
        });
    }
    sondes_read(&live, 1);
    live.len() as usize
}
