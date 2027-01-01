//! Starts the radio against a pretend card that reads the same memory the real
//! one would, and answers like its firmware.

use mdrop_iwx::dma::{Pool, Run};
use mdrop_iwx::firmware::Firmware;
use mdrop_iwx::radio::{Error, Event, Radio, Rate, Width};
use mdrop_iwx::regs::{Op, OpKind, Registers};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::rc::Rc;

const PAGE: usize = 4096;

/// Memory whose "physical" address is its real one.
fn memory(pages: usize) -> Pool {
    #[repr(align(4096))]
    #[derive(Clone)]
    struct Page(#[allow(dead_code)] [u8; PAGE]);
    let block = Box::leak(vec![Page([0xee; PAGE]); pages].into_boxed_slice());
    let start = block.as_mut_ptr().cast::<u8>();
    unsafe { Pool::new(vec![Run { at: start, physical: start as u64, bytes: pages * PAGE }]) }
}

fn tlv(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = [kind.to_le_bytes(), (body.len() as u32).to_le_bytes()].concat();
    out.extend(body);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

fn section(offset: u32, body: &[u8]) -> Vec<u8> {
    tlv(19, &[&offset.to_le_bytes()[..], body].concat())
}

fn firmware_file() -> Vec<u8> {
    let mut file = vec![0u8; 88];
    file[4..8].copy_from_slice(b"IWL\n");
    file[8..12].copy_from_slice(b"test");
    file.extend(section(0x1000, b"lmac one"));
    file.extend(section(0x2000, b"lmac two"));
    file.extend(section(0xffff_cccc, &[0; 4]));
    file.extend(section(0x3000, b"umac"));
    file.extend(section(0xaaaa_bbbb, &[0; 4]));
    file.extend(section(0, b"page"));
    file.extend(tlv(23, &0x0033_0018u32.to_le_bytes()));
    file.extend(tlv(48, &[8, 1, 4, 0, 28, 1, 9, 7]));
    file
}

#[derive(Default)]
struct Card {
    registers: HashMap<u32, u32>,
    internal: HashMap<u32, u32>,
    context: u64,
    closed: u16,
    commands: Vec<(u8, u8, Vec<u8>)>,
    sent: Vec<Vec<u8>>,
    data_ring: u64,
    stop: usize,
    refuse: Option<(u8, u8)>,
}

fn peek(at: u64, len: usize) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(at as *const u8, len).to_vec() }
}
fn u64_at(at: u64) -> u64 {
    u64::from_le_bytes(peek(at, 8).try_into().unwrap())
}
fn u16_at(at: u64) -> u16 {
    u16::from_le_bytes(peek(at, 2).try_into().unwrap())
}

impl Card {
    fn give(&mut self, packets: &[Vec<u8>]) {
        let free = u64_at(self.context + 24);
        let slot = u64_at(free + 8 * u64::from(self.closed));
        assert_eq!(slot & 0xfff, u64::from(self.closed), "buffer carries its number");
        let mut bytes = Vec::new();
        for packet in packets {
            bytes.extend(packet);
            bytes.resize(bytes.len().next_multiple_of(64), 0);
        }
        bytes.extend(0x5555_0000u32.to_le_bytes());
        bytes.resize(bytes.len() + 8, 0);
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), (slot & !0xfff) as *mut u8, bytes.len());
            self.closed = (self.closed + 1) % 512;
            (u64_at(self.context + 40) as *mut u16).write_volatile(self.closed);
        }
    }

    fn doorbell(&mut self, value: u32) {
        let (queue, next) = (value >> 16, (value & 0xffff) as u8);
        let index = next.wrapping_sub(1);
        let ring = if queue == 0 { u64_at(self.context + 48) } else { self.data_ring };
        let descriptor = ring + 256 * u64::from(index);
        let mut bytes = Vec::new();
        for part in 0..u64::from(u16_at(descriptor)) {
            let at = descriptor + 2 + 10 * part;
            bytes.extend(peek(u64_at(at + 2), u16_at(at).into()));
        }
        if queue != 0 {
            self.sent.push(bytes);
            let mut body = vec![0u8; 48];
            (body[0], body[3], body[40]) = (1, 2, 1);
            body[44] = next;
            self.give(&[packet(0x1c, 0, index, queue as u8, &body)]);
            return;
        }
        let (code, group, index) = (bytes[0], bytes[1], bytes[2]);
        assert_eq!(bytes[3], 0);
        assert_eq!(usize::from(u16::from_le_bytes([bytes[4], bytes[5]])), bytes.len() - 8);
        let body = bytes[8..].to_vec();
        let mut answer = vec![0u8; 4];
        match (group, code) {
            (1, 0x18) => answer[0] = 1,
            (5, 0x17) => {
                answer = vec![1, 0, 0, 0, 0, 0, 0, 0];
                self.data_ring = u64::from_le_bytes(body[28..36].try_into().unwrap());
            }
            (0xc, 2) => {
                answer = vec![0; 24 + 110 * 4];
                (answer[12], answer[16], answer[20]) = (3, 3, 1);
            }
            (1, 0xc8) => {
                answer = vec![0; 20 + 110 * 4];
                answer[16] = 110;
                answer[20 + 4 * 16] = 0b1001; // channel 44: may transmit
                answer[20 + 4 * 42] = 0b0001; // channel 149: listen only
                if body[..2] == *b"KL" {
                    answer[4..6].copy_from_slice(b"KL");
                    answer[20 + 4 * 42] = 0b1001;
                } else if body[..2] != *b"ZZ" {
                    answer[0] = 2; // not a country it knows
                    answer[20 + 4 * 16] = 0;
                }
            }
            _ => {}
        }
        let failed = if self.refuse == Some((group, code)) { 0x40 } else { 0 };
        self.commands.push((group, code, body));
        let mut answers = vec![packet(code, group | failed, index, 0, &answer)];
        if (group, code) == (0xc, 0) {
            answers.push(packet(4, 0, 0, 0x80, &[]));
        }
        self.give(&answers);
    }

    fn write(&mut self, at: u32, value: u32) {
        match at {
            0x44c => {
                let target = self.registers[&0x444] & 0xfffff;
                self.internal.insert(target, value);
                if target == 0x05c44 {
                    self.context = u64::from(self.registers[&0x40]) | u64::from(self.registers[&0x44]) << 32;
                    self.registers.insert(8, 1);
                }
            }
            0x460 => self.doorbell(value),
            8 => {}
            0x1c80 if self.closed == 0 => {
                let mut alive = vec![0u8; 144];
                alive[..2].copy_from_slice(&0xcafeu16.to_le_bytes());
                self.give(&[packet(1, 0, 0, 0x80, &alive)]);
            }
            _ => {
                self.registers.insert(at, value);
            }
        }
    }
}

fn packet(code: u8, group: u8, index: u8, queue: u8, body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 4).to_le_bytes().to_vec();
    out.extend([code, group, index, queue]);
    out.extend(body);
    out
}

#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Card>>);

impl Registers for Shared {
    fn run(&mut self, ops: &mut [Op]) -> io::Result<()> {
        let mut card = self.0.borrow_mut();
        for op in ops {
            let now = match op.offset {
                0x24 => 0x0800_0001 | card.registers.get(&0x24).copied().unwrap_or(0),
                0x28 => 0x351,
                0x450 => card.internal.get(&(card.registers[&0x448] & 0xfffff)).copied().unwrap_or(0),
                at => card.registers.get(&at).copied().unwrap_or(0),
            };
            match op.kind {
                OpKind::Read32 => op.value = now,
                OpKind::Write32 => card.write(op.offset, op.value),
                OpKind::Write8 | OpKind::Delay => {}
                OpKind::SetBits => card.write(op.offset, now | op.value),
                OpKind::ClearBits => card.write(op.offset, now & !op.value),
                OpKind::Poll if now & op.mask == op.value || op.offset == 0x20 => {}
                OpKind::Poll => return Err(io::ErrorKind::TimedOut.into()),
            }
        }
        Ok(())
    }

    fn set_stop(&mut self, ops: &[Op]) -> io::Result<()> {
        let mut card = self.0.borrow_mut();
        assert_eq!(card.context, 0, "the stop list comes before the card can touch memory");
        card.stop = ops.len();
        Ok(())
    }
}

fn start() -> (Shared, Radio<Shared>) {
    let card = Shared::default();
    let firmware = Firmware::parse(&firmware_file()).unwrap();
    let radio = Radio::start(card.clone(), memory(2048), &firmware).unwrap();
    (card, radio)
}

fn received(frame: &[u8], padded: bool) -> Vec<u8> {
    let mut body = vec![0u8; 48];
    // The card counts its own padding and the checksum.
    let length = frame.len() as u16 + 4 + if padded { 2 } else { 0 };
    body[..2].copy_from_slice(&length.to_le_bytes());
    body[3] = if padded { 0x20 } else { 0 };
    body[12] = 3;
    (body[32], body[33], body[34]) = (60, 41, 44);
    body[36..40].copy_from_slice(&123_456u32.to_le_bytes());
    if padded {
        body.extend(&frame[..26]);
        body.extend([0, 0]);
        body.extend(&frame[26..]);
    } else {
        body.extend(frame);
    }
    body.extend(*b"CRC!");
    packet(0xc1, 0, 0, 0x80, &body)
}

#[test]
fn firmware_reaches_the_card_in_the_right_places() {
    let (card, _radio) = start();
    let card = card.0.borrow();
    assert!(card.stop > 0);
    let images = card.context + 192;
    assert_eq!(peek(u64_at(images), 4), b"umac");
    assert_eq!(peek(u64_at(images + 512), 8), b"lmac one");
    assert_eq!(peek(u64_at(images + 520), 8), b"lmac two");
    assert_eq!(u64_at(images + 528), 0);
    assert_eq!(peek(u64_at(images + 1024), 4), b"page");
    // Long descriptors, 512 receive slots, 4 KiB buffers.
    assert_eq!(peek(card.context + 8, 4), ((1u32 << 8) | (9 << 4) | (4 << 9)).to_le_bytes());
}

#[test]
fn start_up_sends_the_sizes_this_firmware_expects() {
    let (card, mut radio) = start();
    radio.listen([2, 0, 0, 0, 0, 1], 44, Width::Mhz20).unwrap();
    let card = card.0.borrow();
    let size = |group, code| {
        let found = card.commands.iter().find(|c| (c.0, c.1) == (group, code));
        found.unwrap_or_else(|| panic!("{group}/{code:#x} was not sent")).2.len()
    };
    assert_eq!(size(2, 3), 4); // start-up mode
    assert_eq!(size(1, 0x08), 32); // channel
    assert_eq!(size(5, 0x08), 32); // antennas
    assert_eq!(size(1, 0x28), 148); // network role
    assert_eq!(size(1, 0x2b), 28); // role to channel
    assert_eq!(size(1, 0x18), 48); // station
    assert_eq!(size(5, 0x17), 36); // send queue
    let channel = card.commands.iter().find(|c| (c.0, c.1) == (1, 8)).unwrap();
    assert_eq!(channel.2[8..14], [44, 0, 0, 0, 0, 0]);
    // Everything, but without checksums at the end of frames.
    let role = card.commands.iter().find(|c| (c.0, c.1) == (1, 0x28)).unwrap();
    assert_eq!(role.2[52..56], 0x1047u32.to_le_bytes());
}

#[test]
fn frames_arrive_whole() {
    let (card, mut radio) = start();
    radio.listen([2, 0, 0, 0, 0, 1], 44, Width::Mhz20).unwrap();
    let frame: Vec<u8> = [0x88, 0].into_iter().chain(2..90).collect();
    card.0.borrow_mut().give(&[received(&frame[..60], false), received(&frame, true)]);
    let mut frames = Vec::new();
    radio
        .poll(&mut |event| {
            if let Event::Frame(f) = event {
                frames.push((f.bytes.to_vec(), f.rssi, f.channel, f.time_us));
            }
        })
        .unwrap();
    assert_eq!(frames, [(frame[..60].to_vec(), -41, 44, 123_456), (frame, -41, 44, 123_456)]);
}

#[test]
fn damaged_lengths_are_dropped() {
    let (card, mut radio) = start();
    let mut lying = received(&[0x80; 60], false);
    lying[8..10].copy_from_slice(&3000u16.to_le_bytes());
    let mut bad_checksum = received(&[0x80; 60], false);
    bad_checksum[8 + 12] = 2;
    let huge = (0x3fffu32).to_le_bytes().into_iter().chain([0xc1, 0, 0, 0x80]).collect();
    card.0.borrow_mut().give(&[lying, bad_checksum, huge]);
    radio.poll(&mut |_| panic!("nothing here is a good frame")).unwrap();
}

#[test]
fn receiving_keeps_working_after_the_ring_wraps() {
    let (card, mut radio) = start();
    let mut count = 0;
    for _ in 0..1200 {
        card.0.borrow_mut().give(&[received(&[0x80; 60], false)]);
        radio.poll(&mut |_| count += 1).unwrap();
    }
    assert_eq!(count, 1200);
}

#[test]
fn a_sent_frame_is_split_as_the_card_needs() {
    let (card, mut radio) = start();
    radio.listen([2, 0, 0, 0, 0, 1], 44, Width::Mhz20).unwrap();
    let frame: Vec<u8> = [0x88, 0].into_iter().chain((2..100).map(|b| b as u8)).collect();
    radio.send(&frame, Rate::Mbps24).unwrap();
    let card_ref = card.0.borrow();
    let sent = &card_ref.sent[0];
    assert_eq!(sent[0], 0x1c);
    assert_eq!(u16::from_le_bytes([sent[4], sent[5]]), 100);
    // A 26-byte header, two bytes of padding, then the rest.
    assert_eq!(u16::from_le_bytes([sent[6], sent[7]]), (13 << 8) | (1 << 13));
    assert_eq!(u32::from_le_bytes(sent[20..24].try_into().unwrap()), (1 << 14) | (1 << 8) | 4);
    assert_eq!(sent[24..50], frame[..26]);
    assert_eq!(sent[52..], frame[26..]);
    drop(card_ref);
    let mut result = None;
    radio
        .poll(&mut |event| {
            if let Event::Sent { ok, retries } = event {
                result = Some((ok, retries));
            }
        })
        .unwrap();
    assert_eq!(result, Some((true, 2)));
}

#[test]
fn sending_more_than_the_queue_holds_is_refused_until_there_is_room() {
    let (_card, mut radio) = start();
    radio.listen([2, 0, 0, 0, 0, 1], 44, Width::Mhz20).unwrap();
    let mut accepted = 0;
    while radio.send(&[0xd0; 40], Rate::Mbps6).is_ok() {
        accepted += 1;
        assert!(accepted < 256);
    }
    assert!(accepted >= 200);
    radio.poll(&mut |_| {}).unwrap();
    radio.send(&[0xd0; 40], Rate::Mbps6).unwrap();
}

#[test]
fn nothing_is_sent_where_the_rules_only_allow_listening() {
    let (card, mut radio) = start();
    radio.listen([2, 0, 0, 0, 0, 1], 149, Width::Mhz20).unwrap();
    assert!(matches!(radio.send(&[0xd0; 40], Rate::Mbps6), Err(Error::ListenOnly(149))));
    radio.set_channel(44, Width::Mhz20).unwrap();
    radio.send(&[0xd0; 40], Rate::Mbps6).unwrap();
    assert_eq!(card.0.borrow().sent.len(), 1);
}

#[test]
fn a_refused_command_is_an_error() {
    let (card, mut radio) = start();
    card.0.borrow_mut().refuse = Some((1, 0x28));
    let error = radio.listen([2, 0, 0, 0, 0, 1], 44, Width::Mhz20).unwrap_err();
    assert!(matches!(error, Error::Refused { group: 1, code: 0x28 }), "{error}");
}

#[test]
fn cut_firmware_files_are_rejected() {
    let file = firmware_file();
    assert!(Firmware::parse(&file).is_ok());
    for len in [0, 50, 88, 95, file.len() - 3] {
        assert!(Firmware::parse(&file[..len]).is_err(), "{len} bytes");
    }
}

#[test]
fn contiguous_pages_are_found_in_scattered_memory() {
    use mdrop_iwx::dma::contiguous;
    assert_eq!(contiguous(&mut [9, 3, 4, 20, 5, 10]), [(3, 3), (9, 2), (20, 1)]);
}

/// Needs Intel's file, which is not in the repository.
#[test]
fn intels_real_file_is_understood() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/downloads/firmware/iwlwifi-QuZ-a0-hr-b0-77.ucode");
    let Ok(file) = std::fs::read(file) else {
        eprintln!("skipped: {file} is not downloaded");
        return;
    };
    let firmware = Firmware::parse(&file).unwrap();
    assert_eq!((firmware.lmac.len(), firmware.umac.len(), firmware.paging.len()), (14, 15, 20));
    Radio::start(Shared::default(), memory(2048), &firmware).unwrap();
}

#[test]
fn memory_is_enough_only_with_long_unbroken_pieces() {
    use mdrop_iwx::dma::choose;
    let singles = |count: usize| (0..count).map(|i| (1_000_000 + i * 2, 1));
    assert!(choose(singles(100_000).collect()).is_none(), "only loose pages");
    let mixed: Vec<_> = (0..60).map(|i| (i * 100, 16)).chain(singles(5000)).collect();
    let chosen = choose(mixed).expect("60 long pieces and plenty of loose pages");
    let pages: usize = chosen.iter().map(|(_, length)| length).sum();
    assert!((2048..2100).contains(&pages), "keeps only what is needed, not {pages}");

    // The choice must be enough for a real start.
    const LENGTH: usize = 8;
    let barely: Vec<_> = (0..2).map(|i| (i * 100, 16)).chain((0..52).map(|i| (1000 + i * 100, LENGTH))).chain(singles(5000)).collect();
    let runs = choose(barely).unwrap();
    let pool = runs
        .iter()
        .map(|(_, length)| {
            let layout = std::alloc::Layout::from_size_align(length * PAGE, PAGE).unwrap();
            let at = unsafe { std::alloc::alloc(layout) };
            Run { at, physical: at as u64, bytes: length * PAGE }
        })
        .collect();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/downloads/firmware/iwlwifi-QuZ-a0-hr-b0-77.ucode");
    let firmware = Firmware::parse(&std::fs::read(file).unwrap_or_else(|_| firmware_file())).unwrap();
    Radio::start(Shared::default(), unsafe { Pool::new(pool) }, &firmware).unwrap();
}

#[test]
fn the_card_decides_what_a_country_allows() {
    let (_card, mut radio) = start();
    assert!(!radio.may_send_on(149));
    assert!(radio.set_country(*b"LK").unwrap());
    assert!(radio.may_send_on(149));

    // An answer of "no" must not change the rules.
    assert!(!radio.set_country(*b"QQ").unwrap());
    assert!(radio.may_send_on(44) && radio.may_send_on(149));
}

#[test]
fn a_listen_only_channel_opens_while_others_use_it() {
    let (card, mut radio) = start();
    radio.listen([2, 0, 0, 0, 0, 1], 149, Width::Mhz20).unwrap();
    let hear = |radio: &mut Radio<Shared>, channel: u8| {
        let mut heard = received(&[0x80; 60], false);
        heard[8 + 34] = channel;
        card.0.borrow_mut().give(&[heard]);
        radio.poll(&mut |_| ()).unwrap();
    };
    assert!(matches!(radio.send(&[0xd0; 40], Rate::Mbps6), Err(Error::ListenOnly(149))));
    hear(&mut radio, 149);
    radio.send(&[0xd0; 40], Rate::Mbps6).unwrap();

    hear(&mut radio, 36); // not usable here at all
    assert!(!radio.may_send_on(36));
}
