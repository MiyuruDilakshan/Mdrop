//! Tests the radio: what it hears on AirDrop's channels, and whether it can send.
//! Usage: mdrop-radio [seconds per visit] [country code]
//!        mdrop-radio memory    only checks that there is memory for the card
//!
//! Needs Mdrop's driver on the card, and the right to lock memory (SYSTEM has
//! it). Apple's wireless frames are saved to awdl.pcap. Nothing else is saved.

use mdrop_awdl::frame::{ActionFrame, ChannelSequence, ElectionV2, Subtype, SyncParams, Tlv};
use mdrop_awdl::{Mac, BSSID};
use mdrop_iwx::firmware::Firmware;
use mdrop_iwx::radio::{Error, Event, Radio, Rate, Received, Width};
use mdrop_iwx::win::{lock_memory, Card};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};

const CHANNELS: [u8; 3] = [6, 44, 149];

type Failure = Box<dyn std::error::Error>;

fn main() {
    if let Err(e) = run() {
        println!("FAILED: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Failure> {
    if std::env::args().nth(1).as_deref() == Some("memory") {
        let started = Instant::now();
        lock_memory()?;
        println!("Memory for the card is available, found in {} ms", started.elapsed().as_millis());
        return Ok(());
    }
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10).clamp(1, 60);
    let firmware = std::env::current_exe()?.with_file_name("iwlwifi-QuZ-a0-hr-b0-77.ucode");
    let firmware = Firmware::parse(&std::fs::read(firmware)?)?;
    let started = Instant::now();
    let mut radio = Radio::start(Card::open()?, lock_memory()?, &firmware)?;
    println!("Card started in {} ms with firmware {}", started.elapsed().as_millis(), firmware.name);
    let rules = |radio: &Radio<Card>| CHANNELS.map(|c| format!("{c}: {:#x}", radio.rules(c))).join(", ");
    println!("Channel rules at first: {}", rules(&radio));
    if let Some(code) = std::env::args().nth(2).and_then(|c| c.into_bytes().try_into().ok()) {
        let accepted = radio.set_country(code)?;
        println!("Country accepted: {accepted}. Channel rules now: {}", rules(&radio));
    }

    let own = own_address(&radio);
    let mut capture = Capture::create(own)?;
    let mut best = (0, if radio.may_send_on(44) { 44 } else { 6 });
    radio.listen(own, CHANNELS[0], Width::Mhz20)?;
    // Several short visits, because a phone may only be awake for a while.
    for channel in [CHANNELS; 3].concat() {
        radio.set_channel(channel, Width::Mhz20)?;
        let heard = listen(&mut radio, &mut capture, Duration::from_secs(seconds), &mut |_| Ok(()))?;
        heard.report(channel, &own);
        if radio.may_send_on(channel) && heard.apple() > best.0 {
            best = (heard.apple(), channel);
        }
    }

    let channel = best.1;
    if !radio.may_send_on(channel) {
        println!("Sending was not tested: channel {channel} only allows listening.");
        return Ok(radio.stop()?);
    }
    println!("Sending our own signal on channel {channel}");
    radio.set_channel(channel, Width::Mhz20)?;
    let (clock, mut next, mut number) = (Instant::now(), Instant::now(), 0);
    let heard = listen(&mut radio, &mut capture, Duration::from_secs(seconds * 2), &mut |radio| {
        if Instant::now() >= next {
            next += Duration::from_micros(110 * 1024);
            let frame = sync_frame(own, channel, clock.elapsed().as_micros() as u64, number);
            number = (number + 1) & 0xfff;
            radio.send(&frame, Rate::Mbps6)?;
        }
        Ok(())
    })?;
    heard.report(channel, &own);
    println!("Sent {number} signals: the card confirmed {}, failed {}", heard.sent, heard.failed);
    Ok(radio.stop()?)
}

/// A private address, so the PC's real one is never broadcast.
fn own_address(radio: &Radio<Card>) -> Mac {
    let mut address = radio.address();
    let noise = std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |t| t.subsec_nanos());
    for (byte, noise) in address[2..].iter_mut().zip(noise.to_le_bytes()) {
        *byte ^= noise;
    }
    address[..2].copy_from_slice(&[0x02, 0x4d]);
    address
}

#[derive(Default)]
struct Device {
    frames: u32,
    rssi: i16,
    details: String,
    knows_us: bool,
}

#[derive(Default)]
struct Heard {
    frames: u32,
    beacons: u32,
    /// How many of each kind, by the first byte.
    kinds: BTreeMap<u8, u32>,
    sent: u32,
    failed: u32,
    devices: BTreeMap<Mac, Device>,
}

impl Heard {
    fn apple(&self) -> u32 {
        self.devices.values().map(|d| d.frames).sum()
    }

    fn report(&self, channel: u8, own: &Mac) {
        println!(
            "Channel {channel}: {} frames, {} beacons, kinds {:02x?}, {} Apple wireless frames from {} devices",
            self.frames,
            self.beacons,
            self.kinds,
            self.apple(),
            self.devices.len()
        );
        for (address, device) in self.devices.iter().filter(|(address, _)| *address != own) {
            println!(
                "  {address:02x?}: {} frames, {} dBm, names us: {}, {}",
                device.frames, device.rssi, device.knows_us, device.details
            );
        }
    }

    fn add(&mut self, frame: &Received, capture: &mut Capture, own: &Mac) {
        self.frames += 1;
        let bytes = frame.bytes;
        *self.kinds.entry(bytes[0]).or_default() += 1;
        self.beacons += u32::from(bytes[0] == 0x80);
        let Some((header, body)) = bytes.split_at_checked(24) else { return };
        if header[16..22] != BSSID {
            return;
        }
        capture.add(frame);
        let device = self.devices.entry(header[10..16].try_into().unwrap()).or_default();
        device.frames += 1;
        device.rssi = frame.rssi;
        device.knows_us |= body.windows(6).any(|w| w == own);
        if header[0] == 0xd0 {
            if let Some(sync) = ActionFrame::parse(body).as_ref().and_then(ActionFrame::sync) {
                device.details = format!("master {:02x?}, channels {:?}", sync.master, sync.channels);
            }
        }
    }
}

fn listen(
    radio: &mut Radio<Card>,
    capture: &mut Capture,
    time: Duration,
    each: &mut dyn FnMut(&mut Radio<Card>) -> Result<(), Error>,
) -> Result<Heard, Error> {
    let own = capture.own;
    let mut heard = Heard::default();
    let end = Instant::now() + time;
    while Instant::now() < end {
        radio.poll(&mut |event| match event {
            Event::Frame(frame) => heard.add(&frame, capture, &own),
            Event::Sent { ok: true, .. } => heard.sent += 1,
            Event::Sent { ok: false, .. } => heard.failed += 1,
        })?;
        each(radio)?;
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(heard)
}

/// "Here is my clock, and these are my channels", as if leading a group of one.
fn sync_frame(own: Mac, channel: u8, now: u64, number: u16) -> Vec<u8> {
    let units = now / 1024;
    let channels = ChannelSequence::social(channel, 6);
    let body = ActionFrame {
        subtype: Subtype::Psf,
        phy_tx_time: now as u32,
        target_tx_time: now as u32,
        tlvs: vec![
            Tlv::Sync(SyncParams {
                tx_channel: channel,
                tx_counter: (64 - units % 64) as u16,
                master_channel: channel,
                af_period: 110,
                flags: 0x1800,
                remaining_aw: (3 - units / 16 % 4) as u16,
                master: own,
                sequence: (units / 16) as u16,
                beacon_alignment: 0,
                channels: channels.clone(),
            }),
            Tlv::ElectionV2(ElectionV2 {
                master: own,
                sync_to: own,
                master_counter: 0,
                distance: 0,
                master_metric: 60,
                self_metric: 60,
                self_counter: 0,
            }),
            Tlv::Channels(channels),
            Tlv::SyncTree(vec![own]),
        ],
    };
    let mut frame = vec![0xd0, 0, 0, 0];
    frame.extend([0xff; 6]);
    frame.extend(own);
    frame.extend(BSSID);
    frame.extend((number << 4).to_le_bytes());
    frame.extend(body.to_bytes());
    frame
}

/// A capture file that Wireshark can open.
struct Capture {
    file: File,
    own: Mac,
}

impl Capture {
    fn create(own: Mac) -> std::io::Result<Self> {
        let mut file = File::create("awdl.pcap")?;
        const PLAIN_80211: u32 = 105;
        for word in [0xa1b2_c3d4, 2 | 4 << 16, 0, 0, 65_535, PLAIN_80211] {
            file.write_all(&u32::to_le_bytes(word))?;
        }
        Ok(Self { file, own })
    }

    fn add(&mut self, frame: &Received) {
        let (length, time) = (frame.bytes.len() as u32, frame.time_us);
        let mut record: Vec<u8> = [time / 1_000_000, time % 1_000_000, length, length].map(u32::to_le_bytes).concat();
        record.extend(frame.bytes);
        // A full disk must not end the test.
        let _ = self.file.write_all(&record);
    }
}
