//! Data frames, which carry IPv6 between two devices (figure 5).

use crate::{Mac, Reader, APPLE_OUI};
use std::net::Ipv6Addr;

const LLC_SNAP: [u8; 3] = [0xaa, 0xaa, 0x03];
const AWDL_PROTOCOL: [u8; 2] = [8, 0];
const MAGIC: [u8; 2] = [3, 4];

#[derive(Debug, PartialEq, Eq)]
pub struct DataFrame<'a> {
    pub sequence: u16,
    pub ethertype: u16,
    pub payload: &'a [u8],
}

impl<'a> DataFrame<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        if r.array()? != LLC_SNAP
            || r.array()? != APPLE_OUI
            || r.array()? != AWDL_PROTOCOL
            || r.array()? != MAGIC
        {
            return None;
        }
        let sequence = r.u16()?;
        let _reserved = r.u16()?;
        let ethertype = u16::from_be_bytes(r.array()?);
        Some(Self { sequence, ethertype, payload: r.0 })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.payload.len());
        out.extend(LLC_SNAP);
        out.extend(APPLE_OUI);
        out.extend(AWDL_PROTOCOL);
        out.extend(MAGIC);
        out.extend(self.sequence.to_le_bytes());
        out.extend([0, 0]);
        out.extend(self.ethertype.to_be_bytes());
        out.extend(self.payload);
        out
    }
}

/// AWDL has no address lookup: a device's IPv6 address comes from its MAC.
pub fn link_local(mac: Mac) -> Ipv6Addr {
    let [a, b, c, d, e, f] = mac;
    let mut address = [0; 16];
    address[..2].copy_from_slice(&[0xfe, 0x80]);
    address[8..].copy_from_slice(&[a ^ 2, b, c, 0xff, 0xfe, d, e, f]);
    address.into()
}
