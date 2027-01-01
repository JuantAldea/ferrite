//! The remotes' records (MENU 0 2 7; the `remotes` feature), as the other fixed-size ones ([`crate::records`]): each at a
//! place of its own, after the pager names in their sector. A build without the feature leaves them as they are.

use crate::records::{pager_name_addr, PAGER_NAME_LEN};
use crate::{crc16, u16_at, u32_at};
use ferrite_app::data::{Remote, REMOTES};
use ferrite_core::remotes::{PACKETS, PACKETS_MAX};
use ferrite_ui::text::Buf;

/// A remote's record (MENU 0 2 7), 32 B: its type (a place in `ferrite_core::remotes::KINDS`), its power (0-2), name
/// (10 bytes, 0-padded), the switches (u32, switch 1 in bit 0), the packets a press sends (0-99; 0xFF, as before it was kept: a new
/// remote's), 13 bytes held for other types of remote (0xFF), CRC-16 over the first 30. Ten of them after the pager names, in the same sector.
pub const REMOTE_LEN: usize = 32;

pub fn remote_addr(i: u8) -> u32 {
    pager_name_addr(0) + ferrite_app::pager::NAMES as u32 * PAGER_NAME_LEN as u32 + (i % REMOTES) as u32 * REMOTE_LEN as u32
}

/// A remote as stored; None when erased, torn (the CRC) or of a type this firmware doesn't know.
pub fn remote_decode(b: &[u8]) -> Option<Remote> {
    let kind = ferrite_core::remotes::kind(b[0])?;
    if crc16(&b[..30]) != u16_at(b, 30) {
        return None;
    }
    let n = b[2..12].iter().position(|&c| c == 0).unwrap_or(10);
    let packets = if b[16] <= PACKETS_MAX { b[16] } else { PACKETS };
    Some(Remote { kind: b[0], power: b[1].min(2), packets, name: Buf::from(&b[2..2 + n]), switches: u32_at(b, 12) & kind.mask() })
}

pub fn remote_encode(r: &Remote) -> [u8; REMOTE_LEN] {
    let mut b = [0xFFu8; REMOTE_LEN];
    (b[0], b[1]) = (r.kind, r.power);
    b[2..12].fill(0);
    let n = r.name.len().min(10);
    b[2..2 + n].copy_from_slice(&r.name.as_bytes()[..n]);
    b[12..16].copy_from_slice(&r.switches.to_le_bytes());
    b[16] = r.packets;
    let c = crc16(&b[..30]);
    b[30..].copy_from_slice(&c.to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SECTOR;
    use ferrite_core::layout::PAGER_NAMES;

    #[test]
    fn remotes_round_trip() {
        assert_eq!(remote_addr(0), pager_name_addr(ferrite_app::pager::NAMES - 1) + PAGER_NAME_LEN as u32);
        assert!(remote_addr(REMOTES - 1) + REMOTE_LEN as u32 <= PAGER_NAMES.start + SECTOR - 32, "clear of the scratch footer");
        for r in [Remote { packets: 0, name: Buf::from(b"Porch"), switches: 0x155, ..Remote::default() }, Remote { kind: 0, power: 2, packets: PACKETS_MAX, name: Buf::from(b"ABCDEFGHIJ"), switches: 0x3FF }, Remote::default()] {
            assert_eq!(remote_decode(&remote_encode(&r)), Some(r));
        }
        assert!(remote_decode(&[0xFF; REMOTE_LEN]).is_none(), "erased");
        assert!(remote_decode(&[0; REMOTE_LEN]).is_none(), "zeros: the CRC doesn't hold");
        assert!(remote_decode(&remote_encode(&Remote { kind: 200, ..Remote::default() })).is_none(), "a type from a later firmware");
        let mut b = remote_encode(&Remote { name: Buf::from(b"Porch"), switches: 3, ..Remote::default() });
        b[12] ^= 1;
        assert!(remote_decode(&b).is_none(), "torn");
        // kept before the packets were, or a count past the most: a new remote's, never "while PTT is held"
        for v in [0xFF, PACKETS_MAX + 1] {
            let mut b = remote_encode(&Remote { packets: 0, switches: 3, ..Remote::default() });
            b[16] = v;
            let c = crc16(&b[..30]);
            b[30..].copy_from_slice(&c.to_le_bytes());
            assert_eq!(remote_decode(&b).unwrap().packets, PACKETS);
        }
    }
}
