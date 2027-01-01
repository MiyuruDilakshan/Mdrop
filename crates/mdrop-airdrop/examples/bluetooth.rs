//! Checks Bluetooth on this PC: broadcasts the AirDrop signal and listens for it.
//! Usage: bluetooth [seconds]

use mdrop_airdrop::bluetooth::{Listener, Signal};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() -> windows::core::Result<()> {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let started = Instant::now();
    let count = Arc::new(AtomicU32::new(0));
    let heard = count.clone();
    let _listener = Listener::start(move |_| {
        let before = heard.fetch_add(1, Ordering::Relaxed);
        if before.is_multiple_of(50) {
            println!("{} ms: AirDrop signal heard from another device ({} so far)", started.elapsed().as_millis(), before + 1);
        }
    }, || println!("Bluetooth stopped"))?;
    // iPhones go back to sleep after a while, so start again every few seconds.
    let end = Instant::now() + Duration::from_secs(seconds);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let _signal = Signal::start(|status, error| {
            if error != 0 {
                println!("broadcast status {status}, error {error}");
            }
        })?;
        std::thread::sleep(left.min(Duration::from_secs(8)));
    }
    println!("AirDrop signals heard from other devices: {}", count.load(Ordering::Relaxed));
    Ok(())
}
