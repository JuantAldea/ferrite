//! Any audio through the RS41 radiosonde receiver in the radio's decoder slot, and every frame it gives into the list.
#![no_main]
use libfuzzer_sys::fuzz_target;

#[path = "../src/sondes.rs"]
mod sondes;

fuzz_target!(|data: &[u8]| {
    sondes::sonde_audio(data);
});
