//! Action frames: how devices announce their timing, channels and master.

use crate::{Mac, Reader, APPLE_OUI};

const VENDOR_ACTION: u8 = 127;
const AWDL: u8 = 8;
const VERSION_1_0: u8 = 0x10;

/// Windows per channel entry, and per extended availability window.
pub const WINDOWS_PER_SLOT: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subtype {
    /// Periodic synchronization frame.
    Psf,
    /// Master indication frame.
    Mif,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionFrame {
    pub subtype: Subtype,
    /// Sender's clock in microseconds just before transmission.
    pub phy_tx_time: u32,
    /// Sender's clock in microseconds when the frame was filled in.
    pub target_tx_time: u32,
    pub tlvs: Vec<Tlv>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tlv {
    Sync(SyncParams),
    Channels(ChannelSequence),
    ElectionV2(ElectionV2),
    /// The path from the sender up to the top master.
    SyncTree(Vec<Mac>),
    Other { kind: u8, data: Vec<u8> },
}

/// Figure 6. Values that Apple never changes are written but not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncParams {
    pub tx_channel: u8,
    /// Time units (1024 microseconds) until the next extended window.
    pub tx_counter: u16,
    pub master_channel: u8,
    pub af_period: u16,
    pub flags: u16,
    pub remaining_aw: u16,
    pub master: Mac,
    pub sequence: u16,
    pub beacon_alignment: u16,
    pub channels: ChannelSequence,
}

/// Figure 8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSequence {
    encoding: u8,
    step: u8,
    entries: Vec<[u8; 2]>,
}

/// Layout confirmed with an iPhone 8 Plus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElectionV2 {
    pub master: Mac,
    pub sync_to: Mac,
    pub master_counter: u32,
    pub distance: u32,
    pub master_metric: u32,
    pub self_metric: u32,
    pub self_counter: u32,
}

impl ActionFrame {
    /// Returns `None` for anything that is not a complete AWDL frame.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        if r.u8()? != VENDOR_ACTION || r.array()? != APPLE_OUI || r.u8()? != AWDL {
            return None;
        }
        let _version = r.u8()?;
        let subtype = match r.u8()? {
            0 => Subtype::Psf,
            3 => Subtype::Mif,
            _ => return None,
        };
        let _reserved = r.u8()?;
        let (phy_tx_time, target_tx_time) = (r.u32()?, r.u32()?);
        let mut tlvs = Vec::new();
        while !r.0.is_empty() {
            let kind = r.u8()?;
            let length = r.u16()?;
            tlvs.push(Tlv::parse(kind, r.take(length.into())?));
        }
        Some(Self { subtype, phy_tx_time, target_tx_time, tlvs })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let subtype = match self.subtype {
            Subtype::Psf => 0,
            Subtype::Mif => 3,
        };
        let mut out = vec![VENDOR_ACTION];
        out.extend(APPLE_OUI);
        out.extend([AWDL, VERSION_1_0, subtype, 0]);
        out.extend(self.phy_tx_time.to_le_bytes());
        out.extend(self.target_tx_time.to_le_bytes());
        for tlv in &self.tlvs {
            let (kind, data) = tlv.to_bytes();
            out.push(kind);
            out.extend((data.len() as u16).to_le_bytes());
            out.extend(data);
        }
        out
    }

    pub fn sync(&self) -> Option<&SyncParams> {
        self.tlvs.iter().find_map(|tlv| match tlv {
            Tlv::Sync(sync) => Some(sync),
            _ => None,
        })
    }
}

impl Tlv {
    /// A field that doesn't make sense is kept as raw bytes, so one odd field
    /// doesn't hide the rest of the frame.
    fn parse(kind: u8, data: &[u8]) -> Self {
        let known = match kind {
            4 => SyncParams::parse(data).map(Tlv::Sync),
            18 => ChannelSequence::parse(&mut Reader(data)).map(Tlv::Channels),
            20 if data.len().is_multiple_of(6) => Some(Tlv::SyncTree(data.as_chunks().0.to_vec())),
            24 => ElectionV2::parse(data).map(Tlv::ElectionV2),
            _ => None,
        };
        known.unwrap_or_else(|| Tlv::Other { kind, data: data.to_vec() })
    }

    fn to_bytes(&self) -> (u8, Vec<u8>) {
        match self {
            Tlv::Sync(sync) => (4, sync.to_bytes()),
            Tlv::Channels(channels) => (18, channels.to_bytes()),
            Tlv::SyncTree(path) => (20, path.concat()),
            Tlv::ElectionV2(election) => (24, election.to_bytes()),
            Tlv::Other { kind, data } => (*kind, data.clone()),
        }
    }
}

impl SyncParams {
    fn parse(data: &[u8]) -> Option<Self> {
        let mut r = Reader(data);
        let tx_channel = r.u8()?;
        let tx_counter = r.u16()?;
        let master_channel = r.u8()?;
        let _guard_time = r.u8()?;
        let _aw_period = r.u16()?;
        let af_period = r.u16()?;
        let flags = r.u16()?;
        let _extension_length = r.u16()?;
        let _common_length = r.u16()?;
        let remaining_aw = r.u16()?;
        let _extensions = r.take(4)?;
        let master = r.array()?;
        let _presence_mode = r.u8()?;
        let _reserved = r.u8()?;
        Some(Self {
            tx_channel,
            tx_counter,
            master_channel,
            af_period,
            flags,
            remaining_aw,
            master,
            sequence: r.u16()?,
            beacon_alignment: r.u16()?,
            channels: ChannelSequence::parse(&mut r)?,
        })
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![self.tx_channel];
        out.extend(self.tx_counter.to_le_bytes());
        out.extend([self.master_channel, 0]);
        for value in [16, self.af_period, self.flags, 16, 16, self.remaining_aw] {
            out.extend(value.to_le_bytes());
        }
        out.extend([3, 3, 3, 3]);
        out.extend(self.master);
        out.extend([WINDOWS_PER_SLOT as u8, 0]);
        out.extend(self.sequence.to_le_bytes());
        out.extend(self.beacon_alignment.to_le_bytes());
        out.extend(self.channels.to_bytes());
        out
    }
}

impl ChannelSequence {
    /// Mostly `main`, with one visit to `second` so devices there find us too.
    pub fn social(main: u8, second: u8) -> Self {
        let m = main;
        let channels = [m, m, m, m, 0, 0, 0, 0, second, m, m, m, 0, 0, 0, 0];
        Self { encoding: 0, step: 3, entries: channels.map(|channel| [channel, 0]).to_vec() }
    }

    /// The channel during a window, or 0 when the radio is elsewhere (equation 2).
    pub fn at(&self, sequence: u16) -> u8 {
        let windows_per_entry = usize::from(self.step) + 1;
        let entry = self.entries[usize::from(sequence) / windows_per_entry % self.entries.len()];
        if self.encoding != 1 {
            return entry[0];
        }
        // Flags come first here, and wide channels are named by their middle.
        let [flags, channel] = entry;
        match flags & 0xf {
            0xd => channel.saturating_sub(2),
            0xe => channel.saturating_add(2), // Unconfirmed
            _ => channel,
        }
    }

    fn parse(r: &mut Reader) -> Option<Self> {
        let count = usize::from(r.u8()?) + 1;
        let encoding = r.u8()?;
        let _duplicates = r.u8()?;
        let step = r.u8()?;
        let _fill_channel = r.u16()?;
        let entries = match encoding {
            0 => r.take(count)?.iter().map(|&channel| [channel, 0]).collect(),
            1 | 3 => r.take(count * 2)?.as_chunks().0.to_vec(),
            _ => return None,
        };
        Some(Self { encoding, step, entries })
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![(self.entries.len() - 1) as u8, self.encoding, 0, self.step, 0xff, 0xff];
        for entry in &self.entries {
            out.extend(&entry[..if self.encoding == 0 { 1 } else { 2 }]);
        }
        out
    }
}

impl ElectionV2 {
    fn parse(data: &[u8]) -> Option<Self> {
        let mut r = Reader(data);
        let (master, sync_to) = (r.array()?, r.array()?);
        let (master_counter, distance) = (r.u32()?, r.u32()?);
        let (master_metric, self_metric) = (r.u32()?, r.u32()?);
        let _unknown = r.take(8)?;
        let self_counter = r.u32()?;
        Some(Self { master, sync_to, master_counter, distance, master_metric, self_metric, self_counter })
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = [self.master, self.sync_to].concat();
        for value in [
            self.master_counter,
            self.distance,
            self.master_metric,
            self.self_metric,
            0,
            0,
            self.self_counter,
        ] {
            out.extend(value.to_le_bytes());
        }
        out
    }
}
