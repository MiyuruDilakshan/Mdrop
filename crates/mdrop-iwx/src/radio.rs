//! Starts the card, listens on a channel, and sends raw 802.11 frames.

use crate::dma::{Dma, Pool};
use crate::firmware::{Firmware, MAX_IMAGES};
use crate::regs::{self, *};
use mdrop_awdl::Mac;
use std::sync::atomic::{fence, Ordering};
use std::time::{Duration, Instant};
use std::{fmt, io};

const RX_SLOTS: usize = 512;
const TX_SLOTS: usize = 256;
const BUFFER: usize = 4096;
/// Frames left unsent before `send` says the queue is full.
const TX_LIMIT: usize = 224;
const DESCRIPTOR: usize = 256;
/// The card always loads this much of a command by itself first.
const FIRST_PART: usize = 20;

const COMMAND_QUEUE: u8 = 0;
const SEND_QUEUE: u8 = 1;
const STATION: u8 = 2;
const MANAGEMENT_TID: u8 = 15;

const LONG: u8 = 1;
const SYSTEM: u8 = 2;
const PHY_OPS: u8 = 4;
const DATA_PATH: u8 = 5;
const NVM: u8 = 0xc;

const ADD: u32 = 1;
const MODIFY: u32 = 2;
const REMOVE: u32 = 3;

const COMMAND_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// A step of starting the card ran out of time.
    Timeout(&'static str),
    Unsupported(String),
    /// Wi-Fi is switched off by a key or a switch on the PC.
    SwitchedOff,
    NoMemory,
    Refused { group: u8, code: u8 },
    /// The card's firmware stopped. The text is its own report.
    Crashed(String),
    /// Local radio rules don't allow sending on this channel.
    ListenOnly(u8),
    QueueFull,
    BadFrame,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "the card could not be reached: {e}"),
            Self::Timeout(step) => write!(f, "the card did not answer: {step}"),
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
            Self::SwitchedOff => f.write_str("Wi-Fi is switched off on this PC"),
            Self::NoMemory => f.write_str("there is not enough free memory for the card"),
            Self::Refused { group, code } => write!(f, "the card refused command {group}/{code:#04x}"),
            Self::Crashed(report) => write!(f, "the card's firmware stopped: {report}"),
            Self::ListenOnly(channel) => write!(f, "sending is not allowed on channel {channel} here"),
            Self::QueueFull => f.write_str("too many frames are waiting to be sent"),
            Self::BadFrame => f.write_str("the frame is too short or too long"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

/// Names the step a poll timed out in.
fn step(name: &'static str) -> impl Fn(io::Error) -> Error {
    move |e| if e.kind() == io::ErrorKind::TimedOut { Error::Timeout(name) } else { Error::Io(e) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Mhz20,
    Mhz40,
    Mhz80,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    Mbps6,
    Mbps12,
    Mbps24,
    /// 802.11ac.
    Vht { mcs: u8, streams: u8, width: Width },
}

impl Rate {
    /// The firmware's second rate format.
    fn bits(self) -> u32 {
        const ANTENNA_A: u32 = 1 << 14;
        const ANTENNAS_AB: u32 = 3 << 14;
        const OFDM: u32 = 1 << 8;
        const VHT: u32 = 3 << 8;
        match self {
            Self::Mbps6 => ANTENNA_A | OFDM,
            Self::Mbps12 => ANTENNA_A | OFDM | 2,
            Self::Mbps24 => ANTENNA_A | OFDM | 4,
            Self::Vht { mcs, streams, width } => {
                let antennas = if streams > 1 { ANTENNAS_AB | 1 << 4 } else { ANTENNA_A };
                antennas | VHT | u32::from(mcs & 0xf) | (width as u32) << 11
            }
        }
    }
}

pub struct Received<'a> {
    /// The 802.11 frame, without its checksum.
    pub bytes: &'a [u8],
    pub rssi: i16,
    pub channel: u8,
    /// The card's own clock, which wraps after 71 minutes.
    pub time_us: u32,
    pub rate: u32,
}

pub enum Event<'a> {
    Frame(Received<'a>),
    /// The result of one `send`, in the order they were sent.
    Sent { ok: bool, retries: u8 },
}

/// A ring of descriptors, each pointing at its own buffer.
struct Queue {
    id: u8,
    descriptors: Dma,
    byte_counts: Dma,
    buffers: Vec<Dma>,
    next: u8,
    oldest: u8,
}

impl Queue {
    fn new(id: u8, pool: &mut Pool) -> Option<Self> {
        Some(Self {
            id,
            descriptors: pool.take(TX_SLOTS * DESCRIPTOR, 256)?,
            byte_counts: pool.take((TX_SLOTS + 64) * 2, 64)?,
            buffers: (0..TX_SLOTS).map(|_| pool.take(BUFFER, BUFFER)).collect::<Option<_>>()?,
            next: 0,
            oldest: 0,
        })
    }

    fn waiting(&self) -> usize {
        self.next.wrapping_sub(self.oldest).into()
    }

    /// Queues parts of the current buffer and returns the register write that
    /// tells the card. `air_bytes` is the frame length, for the scheduler.
    fn push(&mut self, parts: &[(usize, usize)], air_bytes: usize) -> Op {
        let slot = usize::from(self.next);
        let mut descriptor = (parts.len() as u16).to_le_bytes().to_vec();
        for (offset, len) in parts {
            descriptor.extend((*len as u16).to_le_bytes());
            descriptor.extend((self.buffers[slot].physical() + *offset as u64).to_le_bytes());
        }
        let chunks = descriptor.len().div_ceil(64) - 1;
        let count = (air_bytes.div_ceil(4) | chunks << 12) as u16;
        self.byte_counts.write(slot * 2, &count.to_le_bytes());
        self.descriptors.write(slot * DESCRIPTOR, &descriptor);
        fence(Ordering::SeqCst);
        self.next = self.next.wrapping_add(1);
        write(TX_DOORBELL, u32::from(self.id) << 16 | u32::from(self.next))
    }
}

/// What the firmware said, apart from frames.
#[derive(Default)]
struct Heard {
    alive: Option<bool>,
    ready: bool,
    answer: Option<(u8, bool, Vec<u8>)>,
    error_logs: [u32; 2],
}

pub struct Radio<R: Registers> {
    registers: R,
    receive_buffers: Vec<Dma>,
    free_list: Dma,
    status: Dma,
    next_receive: usize,
    commands: Queue,
    sends: Queue,
    heard: Heard,
    address: Mac,
    antennas: u32,
    /// What the card allows on each channel.
    rules: Vec<(u8, u32)>,
    /// When another device was last heard on a channel.
    last_heard: Option<(u8, Instant)>,
    channel: u8,
    last_check: Instant,
    // The card uses these for as long as it runs.
    _images: Vec<Dma>,
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn is_5ghz(channel: u8) -> bool {
    channel > 14
}

/// Where each channel is in the firmware's lists.
fn channel_numbers() -> impl Iterator<Item = u8> {
    (1..=14).chain((36..=144).step_by(4)).chain((149..=181).step_by(4))
}

impl<R: Registers> Radio<R> {
    pub fn start(mut registers: R, mut pool: Pool, firmware: &Firmware) -> Result<Self> {
        let mut info = [read(HW_REV)];
        registers.run(&mut info)?;
        // The last digit is the chip's revision.
        if info[0].value & 0xfff0 != 0x350 {
            return Err(Error::Unsupported(format!("Wi-Fi card version {:#x}", info[0].value)));
        }
        registers.set_stop(&regs::stop())?;
        let mut radio = Self {
            registers,
            receive_buffers: (0..RX_SLOTS)
                .map(|_| pool.take(BUFFER, BUFFER))
                .collect::<Option<_>>()
                .ok_or(Error::NoMemory)?,
            free_list: pool.take(RX_SLOTS * 8, 256).ok_or(Error::NoMemory)?,
            status: pool.take(16, 16).ok_or(Error::NoMemory)?,
            next_receive: 0,
            commands: Queue::new(COMMAND_QUEUE, &mut pool).ok_or(Error::NoMemory)?,
            sends: Queue::new(SEND_QUEUE, &mut pool).ok_or(Error::NoMemory)?,
            heard: Heard::default(),
            address: [0; 6],
            antennas: 0,
            rules: Vec::new(),
            last_heard: None,
            channel: 0,
            last_check: Instant::now(),
            _images: Vec::new(),
        };
        radio.reset()?;
        radio.load(firmware, &mut pool, info[0].value & 3)?;
        radio.configure(firmware)?;
        Ok(radio)
    }

    pub fn address(&self) -> Mac {
        self.address
    }

    pub fn may_send_on(&self, channel: u8) -> bool {
        const USABLE: u32 = 1;
        const ACTIVE: u32 = 1 << 3;
        const RADAR: u32 = 1 << 4;
        const RECENT: Duration = Duration::from_secs(5);
        let rules = self.rules(channel);
        // Listen-only channels are for following others, not for going first.
        let in_use = self.last_heard.is_some_and(|(n, at)| n == channel && at.elapsed() < RECENT);
        rules & USABLE != 0 && (rules & ACTIVE != 0 || rules & RADAR == 0 && in_use)
    }

    /// The card's own flags for a channel, for test reports.
    pub fn rules(&self, channel: u8) -> u32 {
        self.rules.iter().find(|(n, _)| *n == channel).map_or(0, |(_, flags)| *flags)
    }

    /// Takes the card from any state to powered up and idle.
    fn reset(&mut self) -> Result<()> {
        const READY: u32 = 1 << 22;
        const PREPARE: u32 = 1 << 27;
        let run = &mut self.registers;
        let mut claim = [set(HW_IF_CONFIG, READY), poll(HW_IF_CONFIG, READY, READY, 50), set(MBOX_SET, 0x20)];
        if run.run(&mut claim).is_err() {
            // Another owner (the management engine) has it: ask, then retry.
            run.run(&mut [set(DBG_LINK_PWR, 1 << 31), delay(1000), set(HW_IF_CONFIG, PREPARE)])?;
            let deadline = Instant::now() + Duration::from_millis(1500);
            while let Err(e) = run.run(&mut claim) {
                if Instant::now() > deadline {
                    return Err(step("taking ownership")(e));
                }
                run.run(&mut [delay(200)])?;
            }
        }

        let mut debug = prph_read(HPM_DEBUG);
        run.run(&mut debug)?;
        const PERSIST: u32 = 1 << 12;
        if debug[1].value != 0xa5a5_a5a0 && debug[1].value & PERSIST != 0 {
            let mut protect = prph_read(WRITE_PROTECT);
            run.run(&mut protect)?;
            if protect[1].value & PERSIST != 0 {
                return Err(Error::Unsupported("the card is locked by its last driver".into()));
            }
            run.run(&mut prph_write(HPM_DEBUG, debug[1].value & !PERSIST))?;
        }

        let restart = [set(RESET, 0x80), delay(5000)];
        let clock = poll(GP_CNTRL, CLOCK_READY, CLOCK_READY, 25_000);
        run.run(&mut restart.clone())?;
        run.run(&mut [set(GP_CNTRL, INIT_DONE), delay(20), clock]).map_err(step("starting its clock"))?;
        run.run(&mut wake()).map_err(step("waking up"))?;
        for (bits, on) in [(1 << 10, true), (3, true), (1 << 10, false)] {
            let mut now = prph_read(HPM_HIPM);
            run.run(&mut now)?;
            let value = if on { now[1].value | bits } else { now[1].value & !bits };
            run.run(&mut prph_write(HPM_HIPM, value))?;
            run.run(&mut [delay(20)])?;
        }
        run.run(&mut restart.clone())?;
        self.power_up()?;
        let run = &mut self.registers;
        run.run(&mut wake()).map_err(step("waking up"))?;
        // Plain interrupts, which then stay masked: memory is polled instead.
        run.run(&mut prph_write(UREG_CHICK, 1 << 24))?;
        let mut switch = [read(GP_CNTRL)];
        run.run(&mut switch)?;
        if switch[0].value & RADIO_SWITCH_ON == 0 {
            return Err(Error::SwitchedOff);
        }
        Ok(())
    }

    fn power_up(&mut self) -> Result<()> {
        self.registers
            .run(&mut [
                set(GIO_CHICKEN, 0x0080_0000),
                set(DBG_HPET_MEM, 0xffff_0000),
                set(HW_IF_CONFIG, 0x0008_0000),
                set(GIO, 2),
                set(GP_CNTRL, INIT_DONE),
                poll(GP_CNTRL, CLOCK_READY, CLOCK_READY, 25_000),
            ])
            .map_err(step("powering up"))
    }

    fn load(&mut self, firmware: &Firmware, pool: &mut Pool, revision: u32) -> Result<()> {
        self.registers.run(&mut [
            write(INT, !0),
            write(INT_MASK, 0),
            write(DRV_GP1_CLR, 2),
            write(DRV_GP1_CLR, 4),
            write(INT, !0),
        ])?;
        self.power_up()?;
        let phy = firmware.phy_config;
        let config = revision << 2 | (phy & 3) << 10 | (phy >> 2 & 3) << 14 | (phy >> 4 & 3) << 12;
        self.registers.run(&mut [
            clear(HW_IF_CONFIG, 0xff0f),
            set(HW_IF_CONFIG, config),
            write8(INT_COALESCING, 0x40),
            set(MAC_SHADOW, 0x800f_ffff),
        ])?;

        self.fill_free_list();
        let used_list = pool.take(RX_SLOTS * 4, 256).ok_or(Error::NoMemory)?;
        let context = pool.take(1792, 4096).ok_or(Error::NoMemory)?;
        const LONG_DESCRIPTORS: u32 = 1 << 8;
        const BUFFERS_4K: u32 = 4 << 9;
        let slots = RX_SLOTS.ilog2() << 4;
        context.write(4, &(1792u16 / 4).to_le_bytes());
        context.write(0, &(0x350 | revision as u16).to_le_bytes());
        context.write(8, &(LONG_DESCRIPTORS | BUFFERS_4K | slots).to_le_bytes());
        for (offset, piece) in
            [(24, &self.free_list), (32, &used_list), (40, &self.status), (48, &self.commands.descriptors)]
        {
            context.write(offset, &piece.physical().to_le_bytes());
        }
        context.write(56, &[queue_size()]);
        for (table, images) in [&firmware.umac, &firmware.lmac, &firmware.paging].into_iter().enumerate() {
            for (i, image) in images.iter().enumerate() {
                let piece = pool.take(image.len(), 4096).ok_or(Error::NoMemory)?;
                piece.write(0, image);
                context.write(192 + (table * MAX_IMAGES + i) * 8, &piece.physical().to_le_bytes());
                self._images.push(piece);
            }
        }
        fence(Ordering::SeqCst);

        // 250 microseconds, both kinds, while starting.
        let latency = 0x88fa_88fa;
        let address = context.physical();
        let mut go = vec![write(CONTEXT_ADDRESS, address as u32), write(CONTEXT_ADDRESS + 4, (address >> 32) as u32)];
        go.extend(wake());
        go.extend(prph_write(HPM_MAC_LTR, 0xf));
        go.extend(prph_write(HPM_UMAC_LTR, latency));
        go.extend(prph_write(CPU_INIT_RUN, 1));
        go.push(poll(INT, 1, 1, 1_000_000));
        self._images.extend([context, used_list]);
        self.registers.run(&mut go).map_err(step("loading its firmware"))?;

        // The firmware has set up receiving, so give it the buffers again.
        self.registers.run(&mut [write(INT, 1)])?;
        self.fill_free_list();
        self.registers.run(&mut [write(RX_DOORBELL, 8)])?;
        self.wait(Error::Timeout("starting its firmware"), |heard| heard.alive.is_some())?;
        if self.heard.alive != Some(true) {
            return Err(Error::Crashed("it reported a failed start".into()));
        }
        Ok(())
    }

    fn fill_free_list(&self) {
        for (i, buffer) in self.receive_buffers.iter().enumerate() {
            self.free_list.write(i * 8, &(buffer.physical() | i as u64).to_le_bytes());
        }
        fence(Ordering::SeqCst);
    }

    fn configure(&mut self, firmware: &Firmware) -> Result<()> {
        self.command(SYSTEM, 0x03, 0, &bytes(&[1 << 1]))?;
        self.command(NVM, 0x00, 0, &bytes(&[0]))?;
        self.wait(Error::Timeout("calibrating"), |heard| heard.ready)?;

        let info = self.command(NVM, 0x02, 0, &bytes(&[0]))?;
        let word = |body: &[u8], i: usize| body.get(i * 4..i * 4 + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        let (Some(tx), Some(rx)) = (word(&info, 3), word(&info, 4)) else {
            return Err(Error::Unsupported("the card's stored settings".into()));
        };
        let allowed = |fused: u32, built: u32| if fused == 0 { built } else { fused & built };
        let tx = allowed(tx, firmware.phy_config >> 16 & 0xf);
        self.antennas = allowed(rx, firmware.phy_config >> 20 & 0xf);
        self.read_address()?;

        self.command(LONG, 0x98, 0, &bytes(&[tx]))?;
        self.command(LONG, 0x9b, 0, &bytes(&[3, 0]))?; // share the antenna with Bluetooth
        self.command(SYSTEM, 0x01, 0, &bytes(&[0, 500]))?; // clock settling time
        self.command(PHY_OPS, 0x04, 0, &[0; 20])?; // the card handles overheating
        self.command(LONG, 0x77, 0, &[0; 4])?; // no power saving

        // "ZZ" asks for the rules the card already has.
        const CURRENT: u8 = 0x10;
        self.country(*b"ZZ", CURRENT)?;
        Ok(())
    }

    /// Tells the card which country it is in. The card decides what that
    /// allows, and returns `false` if it keeps the rules it had.
    /// An AX201 in a laptop normally trusts only its own settings.
    pub fn set_country(&mut self, code: [u8; 2]) -> Result<bool> {
        const FROM_SOFTWARE: u8 = 9;
        self.country(code, FROM_SOFTWARE)
    }

    fn country(&mut self, code: [u8; 2], source: u8) -> Result<bool> {
        let mut command = vec![code[1], code[0], source, 0];
        command.extend([0; 24]);
        let answer = self.command(LONG, 0xc8, 0, &command)?;
        let word = |i: usize| answer.get(i * 4..i * 4 + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        const NEW_RULES: u32 = 0;
        const SAME_RULES: u32 = 1;
        if !matches!(word(0), Some(NEW_RULES | SAME_RULES)) {
            return Ok(false);
        }
        let count = word(4).unwrap_or(0) as usize;
        self.rules = channel_numbers().enumerate().take(count).filter_map(|(i, n)| Some((n, word(5 + i)?))).collect();
        Ok(true)
    }

    fn read_address(&mut self) -> Result<()> {
        let mut words = [0, 4, 8, 12].map(|i| read(MAC_ADDRESS + i));
        self.registers.run(&mut words)?;
        for pair in [&words[2..], &words[..2]] {
            let (a, b) = (pair[0].value.to_be_bytes(), pair[1].value.to_be_bytes());
            let address = [a[0], a[1], a[2], a[3], b[2], b[3]];
            if address[0] & 1 == 0 && address != [0; 6] {
                self.address = address;
                break;
            }
        }
        Ok(())
    }

    /// Starts receiving everything on `channel`, and makes sending possible.
    pub fn listen(&mut self, address: Mac, channel: u8, width: Width) -> Result<()> {
        self.phy(ADD, channel, width)?;

        const EVERYTHING: u32 = 1 | 1 << 1 | 1 << 2 | 1 << 6 | 1 << 12;
        const LISTENER: u32 = 2;
        let mut role = bytes(&[0, ADD, LISTENER, 0]);
        role.extend(address);
        role.extend([0; 2]);
        role.extend([0xff; 6]);
        role.extend([0; 2]);
        role.extend(bytes(&[0, 0, 0, 0, 0, EVERYTHING, 0]));
        role.resize(148, 0);
        role[132..136].copy_from_slice(&10u32.to_le_bytes()); // listen interval
        self.command(LONG, 0x28, 0, &role)?;
        self.bind(ADD)?;

        let mut station = vec![0; 48];
        station[16] = STATION;
        station[20..28].copy_from_slice(&bytes(&[0, 0xf << 26])[..]);
        station[35] = 1; // general purpose
        let answer = self.command(LONG, 0x18, 0, &station)?;
        if answer.first() != Some(&1) {
            return Err(Error::Refused { group: LONG, code: 0x18 });
        }

        let mut queue = bytes(&[0, 1 << STATION, MANAGEMENT_TID.into(), 0, queue_size().into()]);
        queue.extend(self.sends.byte_counts.physical().to_le_bytes());
        queue.extend(self.sends.descriptors.physical().to_le_bytes());
        let answer = self.command(DATA_PATH, 0x17, 0, &queue)?;
        if answer.get(..2) != Some(&[SEND_QUEUE, 0]) || answer.get(4..6) != Some(&[self.sends.next, 0]) {
            return Err(Error::Refused { group: DATA_PATH, code: 0x17 });
        }
        Ok(())
    }

    pub fn set_channel(&mut self, channel: u8, width: Width) -> Result<()> {
        if is_5ghz(channel) == is_5ghz(self.channel) {
            return self.phy(MODIFY, channel, width);
        }
        // Changing band needs a new channel entry.
        self.bind(REMOVE)?;
        self.phy(REMOVE, self.channel, Width::Mhz20)?;
        self.phy(ADD, channel, width)?;
        self.bind(ADD)
    }

    fn phy(&mut self, action: u32, channel: u8, width: Width) -> Result<()> {
        let position = control_position(channel, width);
        let mut command = bytes(&[0, action, channel.into()]);
        command.extend([u8::from(!is_5ghz(channel)), width as u8, position, 0]);
        command.extend([0; 16]);
        self.command(LONG, 0x08, 0, &command)?;
        if action != REMOVE {
            self.channel = channel;
            let count = self.antennas.count_ones();
            let chains = self.antennas << 1 | count << 10 | count << 12;
            self.command(DATA_PATH, 0x08, 2, &bytes(&[0, chains, 0, 0, 0, 0, 0, 0]))?;
        }
        Ok(())
    }

    fn bind(&mut self, action: u32) -> Result<()> {
        let answer = self.command(LONG, 0x2b, 0, &bytes(&[0, action, 0, !0, !0, 0, 0]))?;
        if answer.get(..4) != Some(&[0; 4]) {
            return Err(Error::Refused { group: LONG, code: 0x2b });
        }
        Ok(())
    }

    /// Sends one command and waits for its answer. Frames that arrive in the
    /// meantime are dropped.
    fn command(&mut self, group: u8, code: u8, version: u8, body: &[u8]) -> Result<Vec<u8>> {
        let index = self.commands.next;
        let buffer = &self.commands.buffers[usize::from(index)];
        let length = (body.len() as u16).to_le_bytes();
        buffer.write(0, &[code, group, index, COMMAND_QUEUE, length[0], length[1], 0, version]);
        buffer.write(8, body);
        let total = 8 + body.len();
        let mut parts = vec![(0, total.min(FIRST_PART))];
        if total > FIRST_PART {
            parts.push((FIRST_PART, total - FIRST_PART));
        }
        self.heard.answer = None;
        let doorbell = self.commands.push(&parts, 0);
        self.registers.run(&mut [doorbell])?;
        self.wait(Error::Timeout("a command"), |heard| heard.answer.as_ref().is_some_and(|a| a.0 == index))
            .map_err(|e| match e {
                Error::Timeout(_) => Error::Unsupported(format!("no answer to command {group}/{code:#04x}")),
                e => e,
            })?;
        match self.heard.answer.take() {
            Some((_, true, body)) => Ok(body),
            _ => Err(Error::Refused { group, code }),
        }
    }

    fn wait(&mut self, late: Error, done: impl Fn(&Heard) -> bool) -> Result<()> {
        let deadline = Instant::now() + COMMAND_WAIT * 2;
        loop {
            self.receive(&mut |_| {})?;
            if done(&self.heard) {
                return Ok(());
            }
            self.check()?;
            if Instant::now() > deadline {
                return Err(late);
            }
            std::thread::yield_now();
        }
    }

    /// Queues a whole 802.11 frame, without its checksum.
    pub fn send(&mut self, frame: &[u8], rate: Rate) -> Result<()> {
        if !self.may_send_on(self.channel) {
            return Err(Error::ListenOnly(self.channel));
        }
        if self.sends.waiting() >= TX_LIMIT {
            return Err(Error::QueueFull);
        }
        let header = header_length(frame).filter(|h| *h <= frame.len() && frame.len() <= 3800).ok_or(Error::BadFrame)?;
        let padding = header.next_multiple_of(4) - header;
        const PADDED: u16 = 1 << 13;
        const FIXED_RATE: u32 = 1;
        const NO_ENCRYPTION: u32 = 1 << 1;
        let assist = (header as u16 / 2) << 8 | if padding > 0 { PADDED } else { 0 };
        let mut command = vec![0x1c, 0, self.sends.next, SEND_QUEUE];
        command.extend((frame.len() as u16).to_le_bytes());
        command.extend(assist.to_le_bytes());
        command.extend((FIXED_RATE | NO_ENCRYPTION).to_le_bytes());
        command.extend([0; 8]);
        command.extend(rate.bits().to_le_bytes());
        command.extend(&frame[..header]);
        command.extend(&[0; 3][..padding]);

        let buffer = &self.sends.buffers[usize::from(self.sends.next)];
        buffer.write(0, &command);
        buffer.write(command.len(), &frame[header..]);
        let mut parts = vec![(0, FIRST_PART), (FIRST_PART, command.len() - FIRST_PART)];
        if frame.len() > header {
            parts.push((command.len(), frame.len() - header));
        }
        let doorbell = self.sends.push(&parts, frame.len());
        self.registers.run(&mut [doorbell])?;
        Ok(())
    }

    /// Hands over everything that happened since the last call.
    pub fn poll(&mut self, on: &mut dyn FnMut(Event)) -> Result<()> {
        self.receive(on)?;
        if self.last_check.elapsed() > Duration::from_millis(100) {
            self.check()?;
        }
        Ok(())
    }

    fn receive(&mut self, on: &mut dyn FnMut(Event)) -> Result<()> {
        let closed = usize::from(self.status.read_u16(0)) % RX_SLOTS;
        if closed == self.next_receive {
            return Ok(());
        }
        fence(Ordering::SeqCst);
        let mut buffer = [0; BUFFER];
        while self.next_receive != closed {
            self.receive_buffers[self.next_receive].read(0, &mut buffer);
            self.next_receive = (self.next_receive + 1) % RX_SLOTS;
            self.packets(&buffer, on);
        }
        // The card wants this in steps of eight.
        let given_back = ((closed + RX_SLOTS - 1) % RX_SLOTS) & !7;
        self.registers.run(&mut [write(RX_DOORBELL, given_back as u32)])?;
        Ok(())
    }

    fn packets(&mut self, mut buffer: &[u8], on: &mut dyn FnMut(Event)) {
        const INVALID: u32 = 0x5555_0000;
        while let Some((head, _)) = buffer.split_first_chunk::<8>() {
            let flags = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
            let [.., code, group, index, queue] = *head;
            let end = 4 + (flags & 0x3fff) as usize;
            if flags == INVALID || [code, group, index, queue & 0x7f] == [0; 4] || end < 8 || end > buffer.len() {
                return;
            }
            self.packet(code, group, index, queue, &buffer[8..end], on);
            buffer = buffer.get(end.next_multiple_of(64)..).unwrap_or_default();
        }
    }

    fn packet(&mut self, code: u8, group: u8, index: u8, queue: u8, body: &[u8], on: &mut dyn FnMut(Event)) {
        const FAILED: u8 = 0x40;
        let word = |at: usize| body.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        match (queue, group, code) {
            (_, _, 0xc1) if queue != COMMAND_QUEUE => {
                if let Some((frame, info)) = received(body) {
                    if info.channel == self.channel {
                        self.last_heard = Some((info.channel, Instant::now()));
                    }
                    on(Event::Frame(Received { bytes: &frame, ..info }));
                }
            }
            (SEND_QUEUE, _, 0x1c) => {
                let (Some(status), Some(next)) = (body.get(40), word(44)) else { return };
                let next = next as u8;
                // Ignore reports about frames that are not waiting.
                let done = usize::from(next.wrapping_sub(self.sends.oldest));
                if done <= self.sends.waiting() {
                    self.sends.oldest = next;
                }
                on(Event::Sent { ok: matches!(status, 1 | 2), retries: body[3] });
            }
            (COMMAND_QUEUE, ..) => self.heard.answer = Some((index, group & FAILED == 0, body.to_vec())),
            (_, 0, 0x01) => {
                self.heard.error_logs = [word(20).unwrap_or(0), word(108).unwrap_or(0)];
                self.heard.alive = Some(body.starts_with(&0xcafeu16.to_le_bytes()));
            }
            (_, 0, 0x04) => self.heard.ready = true,
            _ => {}
        }
    }

    /// Notices a firmware or hardware failure.
    fn check(&mut self) -> Result<()> {
        self.last_check = Instant::now();
        let mut causes = [read(INT)];
        self.registers.run(&mut causes)?;
        let causes = causes[0].value;
        if causes == !0 {
            return Err(Error::Crashed("the card is no longer there".into()));
        }
        if causes & (1 << 25 | 1 << 29) == 0 {
            return Ok(());
        }
        let mut report = format!("causes {causes:#x}");
        for (name, log) in ["lmac", "umac"].into_iter().zip(self.heard.error_logs) {
            let mut ops = vec![write(MEM_READ_ADDRESS, log)];
            ops.extend([read(MEM_READ_DATA); 24]);
            if log != 0 && self.registers.run(&mut ops).is_ok() {
                let words: Vec<_> = ops[1..].iter().map(|op| format!("{:x}", op.value)).collect();
                report += &format!("; {name} {}", words.join(" "));
            }
        }
        Err(Error::Crashed(report))
    }

    /// Stops the card. Also done by the driver if this program ends first.
    pub fn stop(mut self) -> Result<()> {
        for op in regs::stop() {
            let _ = self.registers.run(&mut [op]);
        }
        Ok(())
    }
}

/// The card's code for 256 queue slots.
fn queue_size() -> u8 {
    (TX_SLOTS.ilog2() - 3) as u8
}

/// Where the main 20 MHz is inside a wider channel.
fn control_position(channel: u8, width: Width) -> u8 {
    let first = if channel >= 149 { 149 } else { 36 };
    let place = channel.wrapping_sub(first) / 4;
    match width {
        Width::Mhz20 => 0,
        Width::Mhz40 => [0, 4][usize::from(place % 2)],
        Width::Mhz80 => [1, 0, 4, 5][usize::from(place % 4)],
    }
}

/// How long an 802.11 header is, from its first two bytes.
fn header_length(frame: &[u8]) -> Option<usize> {
    let [kind, flags, ..] = *frame else { return None };
    Some(match kind >> 2 & 3 {
        0 => 24,
        1 => match kind >> 4 {
            0xc | 0xd => 10, // CTS and ACK
            _ => 16,
        },
        _ => {
            let four_addresses = if flags & 3 == 3 { 6 } else { 0 };
            let quality = if kind & 0x80 != 0 { 2 } else { 0 };
            let high_throughput = if kind & 0x80 != 0 && flags & 0x80 != 0 { 4 } else { 0 };
            24 + four_addresses + quality + high_throughput
        }
    })
}

/// Checks one received frame and removes the card's padding.
fn received(body: &[u8]) -> Option<(Vec<u8>, Received<'static>)> {
    const INFO: usize = 48;
    const GOOD: u8 = 0b11; // checksum and buffer space
    const PADDED: u8 = 0x20;
    let (info, data) = body.split_at_checked(INFO)?;
    const CHECKSUM: usize = 4;
    let length = usize::from(u16::from_le_bytes([info[0], info[1]])).checked_sub(CHECKSUM)?;
    if info[12] & GOOD != GOOD || length < 10 {
        return None;
    }
    let bytes = if info[3] & PADDED != 0 {
        // The length counts the padding.
        let header = header_length(data)?;
        [data.get(..header)?, data.get(header + 2..length)?].concat()
    } else {
        data.get(..length)?.to_vec()
    };
    let strength = |raw: u8| if raw == 0 { -256 } else { -i16::from(raw) };
    let word = |at: usize| u32::from_le_bytes(info[at..at + 4].try_into().unwrap());
    let info = Received {
        bytes: &[],
        rssi: strength(info[32]).max(strength(info[33])),
        channel: info[34],
        time_us: word(36),
        rate: word(28),
    };
    Some((bytes, info))
}
