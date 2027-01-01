//! Lists of register accesses, and the registers used.

use std::io;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Read32 = 0,
    Write32 = 1,
    Write8 = 2,
    SetBits = 3,
    ClearBits = 4,
    /// Wait until `register & mask == value`.
    Poll = 5,
    /// Wait `value` microseconds.
    Delay = 6,
}

/// One access, laid out as `MDROP_OP` in driver/mdrop_card.h.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Op {
    pub kind: OpKind,
    pub offset: u32,
    pub value: u32,
    pub mask: u32,
    pub timeout_us: u32,
}

pub trait Registers {
    /// Does every access in order. Reads leave their result in `value`. A poll
    /// that runs out of time ends the list with `ErrorKind::TimedOut`.
    fn run(&mut self, ops: &mut [Op]) -> io::Result<()>;
    /// What to do to the card if this program goes away.
    fn set_stop(&mut self, ops: &[Op]) -> io::Result<()>;
}

const fn op(kind: OpKind, offset: u32, value: u32) -> Op {
    Op { kind, offset, value, mask: 0, timeout_us: 0 }
}
pub const fn read(offset: u32) -> Op {
    op(OpKind::Read32, offset, 0)
}
pub const fn write(offset: u32, value: u32) -> Op {
    op(OpKind::Write32, offset, value)
}
pub const fn write8(offset: u32, value: u8) -> Op {
    op(OpKind::Write8, offset, value as u32)
}
pub const fn set(offset: u32, bits: u32) -> Op {
    op(OpKind::SetBits, offset, bits)
}
pub const fn clear(offset: u32, bits: u32) -> Op {
    op(OpKind::ClearBits, offset, bits)
}
pub const fn delay(us: u32) -> Op {
    op(OpKind::Delay, 0, us)
}
pub const fn poll(offset: u32, mask: u32, value: u32, timeout_us: u32) -> Op {
    Op { kind: OpKind::Poll, offset, value, mask, timeout_us }
}

pub const HW_IF_CONFIG: u32 = 0x000;
pub const INT_COALESCING: u32 = 0x004;
pub const INT: u32 = 0x008;
pub const INT_MASK: u32 = 0x00c;
pub const RESET: u32 = 0x020;
pub const GP_CNTRL: u32 = 0x024;
pub const HW_REV: u32 = 0x028;
pub const GIO: u32 = 0x03c;
pub const CONTEXT_ADDRESS: u32 = 0x040;
pub const DRV_GP1_CLR: u32 = 0x05c;
pub const MBOX_SET: u32 = 0x088;
pub const MAC_SHADOW: u32 = 0x0a8;
pub const GIO_CHICKEN: u32 = 0x100;
pub const DBG_HPET_MEM: u32 = 0x240;
pub const DBG_LINK_PWR: u32 = 0x250;
pub const MAC_ADDRESS: u32 = 0x380;
pub const MEM_READ_ADDRESS: u32 = 0x40c;
pub const MEM_READ_DATA: u32 = 0x41c;
pub const PRPH_WRITE_ADDRESS: u32 = 0x444;
pub const PRPH_READ_ADDRESS: u32 = 0x448;
pub const PRPH_WRITE_DATA: u32 = 0x44c;
pub const PRPH_READ_DATA: u32 = 0x450;
pub const TX_DOORBELL: u32 = 0x460;
pub const RX_DOORBELL: u32 = 0x1c80;

// Inside the card, reached through the PRPH registers.
pub const HPM_DEBUG: u32 = 0xa03440;
pub const HPM_HIPM: u32 = 0xa03458;
pub const HPM_UMAC_LTR: u32 = 0xa03480;
pub const HPM_MAC_LTR: u32 = 0xa0348c;
pub const WRITE_PROTECT: u32 = 0xa04d00;
pub const UREG_CHICK: u32 = 0xa05c00;
pub const CPU_INIT_RUN: u32 = 0xa05c44;

pub const CLOCK_READY: u32 = 1;
pub const INIT_DONE: u32 = 1 << 2;
pub const ACCESS_REQUEST: u32 = 1 << 3;
pub const GOING_TO_SLEEP: u32 = 1 << 4;
pub const RADIO_SWITCH_ON: u32 = 1 << 27;

const PRPH_DWORD: u32 = 3 << 24;

/// The card must be awake (see `wake`) for these two.
pub fn prph_write(address: u32, value: u32) -> [Op; 2] {
    [write(PRPH_WRITE_ADDRESS, address & 0xfffff | PRPH_DWORD), write(PRPH_WRITE_DATA, value)]
}
pub fn prph_read(address: u32) -> [Op; 2] {
    [write(PRPH_READ_ADDRESS, address & 0xfffff | PRPH_DWORD), read(PRPH_READ_DATA)]
}

/// Keeps the card awake until the next reset.
pub fn wake() -> [Op; 3] {
    [
        set(GP_CNTRL, ACCESS_REQUEST),
        delay(2),
        poll(GP_CNTRL, CLOCK_READY | GOING_TO_SLEEP, CLOCK_READY, 150_000),
    ]
}

/// Stops the card's memory access, then resets it.
pub fn stop() -> [Op; 7] {
    [
        write(INT_MASK, 0),
        clear(GP_CNTRL, ACCESS_REQUEST),
        set(RESET, 0x200),
        poll(RESET, 0x100, 0x100, 10_000),
        clear(GP_CNTRL, INIT_DONE),
        set(RESET, 0x80),
        delay(5_000),
    ]
}
