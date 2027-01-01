//! Intel's firmware file: a header, then a list of (kind, length, body).

/// The parts of the file this driver uses.
#[derive(Default)]
pub struct Firmware {
    pub name: String,
    pub lmac: Vec<Vec<u8>>,
    pub umac: Vec<Vec<u8>>,
    pub paging: Vec<Vec<u8>>,
    pub phy_config: u32,
}

const HEADER: usize = 88;
const SECTION: u32 = 19;
const PHY_CONFIG: u32 = 23;
const COMMAND_VERSIONS: u32 = 48;
const CPU_SEPARATOR: u32 = 0xffff_cccc;
const PAGING_SEPARATOR: u32 = 0xaaaa_bbbb;
/// How many images of each kind the card's start-up table has room for.
pub(crate) const MAX_IMAGES: usize = 64;

/// (group, command, command version, answer version) that `radio` is written
/// for. Other versions have other layouts.
const NEEDED: [(u8, u8, u8, u8); 2] = [(1, 0x08, 4, 0), (1, 0x1c, 9, 7)];

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl Firmware {
    pub fn parse(file: &[u8]) -> Result<Self, &'static str> {
        const CUT: &str = "the firmware file is incomplete";
        if file.len() < HEADER {
            return Err(CUT);
        }
        if file[..4] != [0; 4] || file[4..8] != *b"IWL\n" {
            return Err("this is not an Intel Wi-Fi firmware file");
        }
        let name = &file[8..72];
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let mut firmware = Self { name: String::from_utf8_lossy(name).into(), ..Self::default() };
        let mut versions: Vec<[u8; 4]> = Vec::new();
        let mut separators = 0;
        let mut rest = &file[HEADER..];
        while !rest.is_empty() {
            let kind = u32_at(rest, 0).ok_or(CUT)?;
            let len = u32_at(rest, 4).ok_or(CUT)? as usize;
            let body = rest.get(8..8 + len).ok_or(CUT)?;
            rest = rest.get(8 + len.next_multiple_of(4)..).ok_or(CUT)?;
            match kind {
                SECTION => match u32_at(body, 0).ok_or(CUT)? {
                    CPU_SEPARATOR | PAGING_SEPARATOR => separators += 1,
                    _ => {
                        let images = match separators {
                            0 => &mut firmware.lmac,
                            1 => &mut firmware.umac,
                            _ => &mut firmware.paging,
                        };
                        images.push(body[4..].to_vec());
                    }
                },
                PHY_CONFIG => firmware.phy_config = u32_at(body, 0).ok_or(CUT)?,
                COMMAND_VERSIONS => versions.extend(body.as_chunks::<4>().0),
                _ => {}
            }
        }
        let images = [&firmware.lmac, &firmware.umac, &firmware.paging];
        if images.iter().any(|i| i.is_empty() || i.len() > MAX_IMAGES) {
            return Err(CUT);
        }
        for (group, command, sent, answered) in NEEDED {
            if !versions.contains(&[command, group, sent, answered]) {
                return Err("this firmware version is not supported");
            }
        }
        Ok(firmware)
    }
}
