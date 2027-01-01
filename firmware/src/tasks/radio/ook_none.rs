//! In place of `ook.rs` in a build with neither the remotes (the `remotes` feature) nor the bench test: no key-up sends a
//! code, and what the transmit path asks of it compiles to nothing.
use super::*;

impl Radio {
    pub(super) fn ook_remote(&self) -> bool {
        false
    }

    pub(super) fn ook_arm(&mut self, data: Option<u8>) -> Option<u8> {
        data
    }

    pub(super) fn ook_key_up(&mut self, _n: u8) {}

    pub(super) fn ook_stop(&mut self) {}
}
