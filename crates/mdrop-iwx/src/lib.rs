//! Runs an Intel AX201 Wi-Fi card from a normal program.
//!
//! The card is reached through Mdrop's small driver (registers) and locked
//! memory (frames). Written in Rust from OpenBSD's `iwx` driver; see
//! LICENSE-THIRD-PARTY.md.

pub mod dma;
pub mod firmware;
pub mod radio;
pub mod regs;
#[cfg(windows)]
pub mod win;
