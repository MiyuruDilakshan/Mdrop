//! The Bluetooth signal that wakes AirDrop on nearby devices.
//!
//! A device that wants to share broadcasts it. A receiver set to "Everyone"
//! turns on its AWDL radio when it hears any such signal.

use windows::core::{Ref, Result};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementPublisher, BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEManufacturerData, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::BluetoothError;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter};

const APPLE: u16 = 0x004c;
const AIRDROP: u8 = 0x05;
/// Figure 4 of the AirDrop paper: 8 zero bytes, version 1, four contact hashes
/// of 2 bytes, and a zero. We have no Apple ID, so the hashes stay zero.
const SIGNAL: [u8; 20] = [AIRDROP, 18, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// Apple data is a list of type, length, value.
fn wants_to_share(mut data: &[u8]) -> bool {
    while let [kind, length, rest @ ..] = data {
        if *kind == AIRDROP && rest.len() >= usize::from(*length) {
            return true;
        }
        data = rest.get(usize::from(*length)..).unwrap_or_default();
    }
    false
}

/// Calls back each time a nearby device signals that it wants to share.
pub struct Listener(BluetoothLEAdvertisementWatcher);

impl Listener {
    /// `heard` gets the signal strength in dBm. `stopped` is called if Windows
    /// ends it, for example because Bluetooth was switched off.
    pub fn start(heard: impl Fn(i16) + Send + 'static, stopped: impl Fn() + Send + 'static) -> Result<Self> {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
        watcher.Received(&TypedEventHandler::new(
            move |_, event: Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
                let event = event.ok()?;
                for data in event.Advertisement()?.GetManufacturerDataByCompanyId(APPLE)? {
                    let buffer = data.Data()?;
                    let mut bytes = vec![0; buffer.Length()? as usize];
                    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
                    if wants_to_share(&bytes) {
                        heard(event.RawSignalStrengthInDBm()?);
                    }
                }
                Ok(())
            },
        ))?;
        watcher.Stopped(&TypedEventHandler::new(
            move |_, event: Ref<BluetoothLEAdvertisementWatcherStoppedEventArgs>| {
                // Our own `Stop` is not a failure.
                if event.ok()?.Error()? != BluetoothError::Success {
                    stopped();
                }
                Ok(())
            },
        ))?;
        watcher.Start()?;
        Ok(Self(watcher))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.Stop();
    }
}

/// Broadcasts the signal until dropped.
pub struct Signal(BluetoothLEAdvertisementPublisher);

impl Signal {
    /// `changed` gets Windows' publisher status (2 means broadcasting) and error.
    pub fn start(changed: impl Fn(i32, i32) + Send + 'static) -> Result<Self> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&SIGNAL)?;
        let data = BluetoothLEManufacturerData::Create(APPLE, &writer.DetachBuffer()?)?;
        let publisher = BluetoothLEAdvertisementPublisher::new()?;
        publisher.Advertisement()?.ManufacturerData()?.Append(&data)?;
        publisher.StatusChanged(&TypedEventHandler::new(
            move |_, event: Ref<BluetoothLEAdvertisementPublisherStatusChangedEventArgs>| {
                let event = event.ok()?;
                changed(event.Status()?.0, event.Error()?.0);
                Ok(())
            },
        ))?;
        publisher.Start()?;
        Ok(Self(publisher))
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        let _ = self.0.Stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_signal_among_other_apple_data() {
        assert!(wants_to_share(&SIGNAL));
        let mut mixed = vec![0x10, 2, 0xaa, 0xbb];
        mixed.extend(SIGNAL);
        assert!(wants_to_share(&mixed));
        assert!(!wants_to_share(&[0x10, 2, AIRDROP, 0]), "only inside another value");
    }

    #[test]
    fn damaged_data_is_ignored() {
        for data in [&[][..], &[5], &[5, 18, 0], &[0x10, 200, 1], &[0x10, 255]] {
            assert!(!wants_to_share(data), "{data:?}");
        }
    }
}
