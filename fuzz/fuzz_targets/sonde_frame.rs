//! RS41 radiosonde frames, as heard and built whole from any blocks, into the list the sonde screen shows.
#![no_main]
use libfuzzer_sys::fuzz_target;

#[path = "../src/sondes.rs"]
mod sondes;

fuzz_target!(|data: &[u8]| {
    sondes::sonde_frame(data);
});
