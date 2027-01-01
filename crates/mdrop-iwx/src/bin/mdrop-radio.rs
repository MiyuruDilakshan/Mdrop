//! Tests the radio: what it hears on AirDrop's channels, and whether it can send.
//! Usage: mdrop-radio [seconds to look for a phone] [country code]
//!        mdrop-radio memory    only checks that there is memory for the card
//!
//! Needs Mdrop's driver on the card, and the right to lock memory (SYSTEM has
//! it). Apple's wireless frames are saved to awdl.pcap. Nothing else is saved.

use mdrop_awdl::clock::{Clock, WINDOW_US};
use mdrop_awdl::frame::{ActionFrame, ElectionV2, Subtype, SyncParams, Tlv};
use mdrop_awdl::{Mac, BSSID};
use mdrop_iwx::firmware::Firmware;
use mdrop_iwx::radio::{Error, Event, Radio, Rate, Received, Width};
use mdrop_iwx::win::{lock_memory, Card};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::time::{Duration, Instant};

const CHANNELS: [u8; 3] = [6, 44, 149];
/// What to do between checks for new frames.
type Each<'a> = &'a mut dyn FnMut(&mut Radio<Card>, &Follow) -> Result<(), Error>;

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
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(50).clamp(1, 60);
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
    let mut follow = Follow::default();
    radio.listen(own, 6, Width::Mhz20)?;
    // Phones fall asleep quickly, so look where they announce themselves and
    // where they stay, until one is awake.
    let hunt = Instant::now();
    let mut visits = [(6, 3), (149, 2), (6, 3), (44, 2)].into_iter().cycle();
    while follow.leader.is_none() && hunt.elapsed() < Duration::from_secs(seconds) {
        let (channel, visit) = visits.next().unwrap();
        radio.set_channel(channel, Width::Mhz20)?;
        let end = Instant::now() + Duration::from_secs(visit);
        while follow.leader.is_none() && Instant::now() < end {
            let short = Duration::from_millis(50);
            let heard = listen(&mut radio, &mut capture, &mut follow, short, &mut |_, _| Ok(()))?;
            if heard.apple() > 0 {
                println!("Found after {} ms", hunt.elapsed().as_millis());
                heard.report(channel, &own);
            }
        }
    }
    let Some(channel) = follow.leader.as_ref().map(|l| l.sync.channels.at(0)).filter(|c| *c != 0) else {
        println!("No Apple device was awake in {seconds} seconds");
        return Ok(radio.stop()?);
    };
    // The card must prove that it hears the main channel too.
    radio.set_channel(channel, Width::Mhz20)?;
    let time = Duration::from_secs(3);
    listen(&mut radio, &mut capture, &mut follow, time, &mut |_, _| Ok(()))?.report(channel, &own);

    println!("Following the nearest Apple device");
    let (mut number, mut refused, mut channel) = (0u16, 0, 0);
    let mut next = 0;
    let time = Duration::from_secs(20);
    let heard = listen(&mut radio, &mut capture, &mut follow, time, &mut |radio, follow| {
        let Some((now, leader)) = follow.now().zip(follow.leader.as_ref()) else { return Ok(()) };
        // Be where the iPhone is, and stay put while it is away.
        let wanted = leader.sync.channels.at(leader.clock.sequence_at(now));
        if wanted != 0 && wanted != channel {
            radio.set_channel(wanted, Width::Mhz20)?;
            channel = wanted;
        }
        if now < next || wanted == 0 {
            return Ok(());
        }
        next = now + 110 * 1024;
        match radio.send(&follower_frame(own, channel, now, number, leader), Rate::Mbps6) {
            Ok(()) => number = (number + 1) & 0xfff,
            Err(Error::ListenOnly(_)) => refused += 1,
            Err(e) => return Err(e),
        }
        Ok(())
    })?;
    heard.report(channel, &own);
    println!("Apple wireless frames by channel: {:?}", heard.channels);
    println!(
        "Sent {number} signals: the card confirmed {}, failed {}. Held back {refused} on a listen-only channel",
        heard.sent, heard.failed
    );
    Ok(radio.stop()?)
}

/// The Apple device whose clock we use.
struct Leader {
    sync: SyncParams,
    election: Option<ElectionV2>,
    clock: Clock,
}

#[derive(Default)]
struct Follow {
    leader: Option<Leader>,
    /// The card's clock at `Instant`, going by the frame that reached us fastest.
    card_time: Option<(Instant, u64)>,
}

impl Follow {
    fn now(&self) -> Option<u64> {
        self.card_time.map(|(at, time)| time + at.elapsed().as_micros() as u64)
    }

    fn heard(&mut self, frame: &Received) {
        let time = u64::from(frame.time_us);
        if self.now().is_none_or(|now| time > now || now - time > 50_000) {
            self.card_time = Some((Instant::now(), time));
        }
        let Some(action) = frame.bytes.get(24..).and_then(ActionFrame::parse) else { return };
        let Some(sync) = action.sync().cloned() else { return };
        let election = action.tlvs.iter().find_map(|t| if let Tlv::ElectionV2(e) = t { Some(e.clone()) } else { None });
        let clock = Clock::from_sync(&sync, action.phy_tx_time, action.target_tx_time, time);
        self.leader = Some(Leader { sync, election, clock });
    }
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
    /// Apple frames by channel.
    channels: BTreeMap<u8, u32>,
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

    /// Returns whether it is an Apple wireless frame.
    fn add(&mut self, frame: &Received, capture: &mut Capture, own: &Mac) -> bool {
        self.frames += 1;
        let bytes = frame.bytes;
        *self.kinds.entry(bytes[0]).or_default() += 1;
        self.beacons += u32::from(bytes[0] == 0x80);
        let Some((header, body)) = bytes.split_at_checked(24) else { return false };
        if header[16..22] != BSSID {
            return false;
        }
        capture.add(frame);
        *self.channels.entry(frame.channel).or_default() += 1;
        let device = self.devices.entry(header[10..16].try_into().unwrap()).or_default();
        device.frames += 1;
        device.rssi = frame.rssi;
        device.knows_us |= body.windows(6).any(|w| w == own);
        if header[0] == 0xd0 {
            if let Some(sync) = ActionFrame::parse(body).as_ref().and_then(ActionFrame::sync) {
                device.details = format!("channels {:?}", (0..16).map(|i| sync.channels.at(i * 4)).collect::<Vec<_>>());
            }
        }
        true
    }
}

fn listen(
    radio: &mut Radio<Card>,
    capture: &mut Capture,
    follow: &mut Follow,
    time: Duration,
    each: Each,
) -> Result<Heard, Error> {
    let own = capture.own;
    let mut heard = Heard::default();
    let end = Instant::now() + time;
    while Instant::now() < end {
        radio.poll(&mut |event| match event {
            Event::Frame(frame) => {
                if heard.add(&frame, capture, &own) {
                    follow.heard(&frame);
                }
            }
            Event::Sent { ok: true, .. } => heard.sent += 1,
            Event::Sent { ok: false, .. } => heard.failed += 1,
        })?;
        each(radio, follow)?;
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(heard)
}

/// "I follow this device: same clock, same channels."
fn follower_frame(own: Mac, channel: u8, now: u64, number: u16, leader: &Leader) -> Vec<u8> {
    let (next_slot, next_sequence) = leader.clock.next_eaw(now);
    let master = leader.sync.master;
    let election = leader.election.as_ref();
    let metric = election.map_or(520, |e| e.master_metric);
    let counter = election.map_or(0, |e| e.master_counter);
    let body = ActionFrame {
        subtype: Subtype::Mif,
        phy_tx_time: now as u32,
        target_tx_time: now as u32,
        tlvs: vec![
            Tlv::Sync(SyncParams {
                tx_channel: channel,
                tx_counter: ((next_slot - now) / 1024) as u16,
                sequence: next_sequence.wrapping_sub(1 + ((next_slot - now) / WINDOW_US) as u16),
                ..leader.sync.clone()
            }),
            Tlv::ElectionV2(ElectionV2 {
                master,
                sync_to: master,
                master_counter: counter,
                distance: 1,
                master_metric: metric,
                self_metric: 60,
                self_counter: 0,
            }),
            Tlv::Channels(leader.sync.channels.clone()),
            Tlv::SyncTree(vec![master]),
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
