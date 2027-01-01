//! Apple Wireless Direct Link: frames, timing and election. No I/O.
//!
//! Written from "One Billion Apples' Secret Sauce" (MobiCom 2018). Comments name
//! the figure or equation. Layouts the paper leaves out are marked Unconfirmed
//! until a capture from a real iPhone agrees.

pub mod clock;
pub mod data;
pub mod election;
pub mod frame;

pub type Mac = [u8; 6];

/// Every AWDL frame carries this network address.
pub const BSSID: Mac = [0x00, 0x25, 0x00, 0xff, 0x94, 0x73];
pub(crate) const APPLE_OUI: [u8; 3] = [0x00, 0x17, 0xf2];

/// Reads received bytes without ever going past the end.
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(count)?;
        self.0 = tail;
        Some(head)
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }
}
