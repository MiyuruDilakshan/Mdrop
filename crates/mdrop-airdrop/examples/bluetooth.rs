//! Checks Bluetooth on this PC: broadcasts the AirDrop signal and listens for it.
//! Usage: bluetooth [seconds]

use mdrop_airdrop::bluetooth::{Listener, Signal};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn main() -> windows::core::Result<()> {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let count = Arc::new(AtomicU32::new(0));
    let heard = count.clone();
    let _listener = Listener::start(move |_| {
        let before = heard.fetch_add(1, Ordering::Relaxed);
        if before.is_multiple_of(50) {
            println!("AirDrop signal heard from another device ({} so far)", before + 1);
        }
    })?;
    let _signal = Signal::start(|status, error| println!("broadcast status {status}, error {error}"))?;
    std::thread::sleep(Duration::from_secs(seconds));
    println!("AirDrop signals heard from other devices: {}", count.load(Ordering::Relaxed));
    Ok(())
}
