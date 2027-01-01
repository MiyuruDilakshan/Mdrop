//! AirDrop file transfer over any connected stream.
//!
//! The order of requests follows "A Billion Open Interfaces for Eve and Mallory"
//! (USENIX Security 2019), figure 2. The paper leaves out the exact field names;
//! they still have to be checked against a real iPhone.

pub mod archive;
pub mod bluetooth;
pub mod client;
mod http;
pub mod message;
mod names;
pub mod server;
pub mod tls;

use std::io;

pub(crate) fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
