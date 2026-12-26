//! A real Bluetooth adapter on USB (Core Vol 4 Part B): commands on the
//! control pipe, events on the interrupt pipe, data on the bulk pipes.
//!
//! The adapter has to work without a firmware file: none is loaded.

use std::io::{self, Read};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use bluecaster_emu_host::hci::length_from_controller;
use bluecaster_emu_host::transport::{Sink, Source, Transport};
use nusb::transfer::{Bulk, BulkOrInterrupt, ControlOut, ControlType, Direction, In, Interrupt, Out, Recipient};
use nusb::{DeviceInfo, Endpoint, Interface, MaybeFuture};

/// Wireless controller, radio frequency, Bluetooth
const BLUETOOTH: (u8, u8, u8) = (0xE0, 1, 1);
const HCI_INTERFACE: u8 = 0;
const COMMAND: u8 = 1;
const ACL: u8 = 2;
const EVENT: u8 = 4;
const SEND_LIMIT: Duration = Duration::from_secs(2);
/// How soon a reader notices that it is over
const LOOK_UP: Duration = Duration::from_millis(200);
const TRANSFERS: usize = 16;
/// Packets that wait for the host
const WAITING: usize = 256;

/// Which adapter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// By its place among the Bluetooth adapters, from 0
    Number(usize),
    /// Vendor and product
    Id(u16, u16),
}

impl FromStr for Choice {
    type Err = String;

    fn from_str(text: &str) -> Result<Choice, String> {
        let hex = |digits: &str| u16::from_str_radix(digits, 16).ok().filter(|_| digits.len() == 4);
        let id = text.split_once(':').and_then(|(vendor, product)| Some(Choice::Id(hex(vendor)?, hex(product)?)));
        let choice = id.or_else(|| text.parse().ok().map(Choice::Number));
        choice.ok_or_else(|| format!("usb:{text}: expected a number, or VENDOR:PRODUCT such as 0a12:0001"))
    }
}

fn is_bluetooth(device: &DeviceInfo) -> bool {
    let own = (device.class(), device.subclass(), device.protocol());
    own == BLUETOOTH || device.interfaces().any(|i| (i.class(), i.subclass(), i.protocol()) == BLUETOOTH)
}

/// Takes the adapter, also from the system's driver on Linux, which gets it
/// back at the end
pub fn open(choice: Choice) -> io::Result<Transport> {
    let mut devices = nusb::list_devices().wait()?;
    let found = match choice {
        Choice::Number(number) => devices.filter(is_bluetooth).nth(number),
        Choice::Id(vendor, product) => devices.find(|d| (d.vendor_id(), d.product_id()) == (vendor, product)),
    };
    let device = found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such Bluetooth adapter"))?;
    let device = device.open().wait()?;
    let interface = device.detach_and_claim_interface(HCI_INTERFACE).wait()?;
    let missing = || io::Error::other("the adapter lacks a USB endpoint");
    let (mut events, mut received, mut sent) = (None, None, None);
    for endpoint in interface.descriptor().ok_or_else(missing)?.endpoints() {
        use nusb::descriptors::TransferType;
        let place = match (endpoint.transfer_type(), endpoint.direction()) {
            (TransferType::Interrupt, Direction::In) => &mut events,
            (TransferType::Bulk, Direction::In) => &mut received,
            (TransferType::Bulk, Direction::Out) => &mut sent,
            _ => continue,
        };
        place.get_or_insert(endpoint.address());
    }
    let events = interface.endpoint::<Interrupt, In>(events.ok_or_else(missing)?)?;
    let received = interface.endpoint::<Bulk, In>(received.ok_or_else(missing)?)?;
    let data = interface.endpoint::<Bulk, Out>(sent.ok_or_else(missing)?)?;

    let over = Arc::new(AtomicBool::new(false));
    let (packets, waiting) = sync_channel(WAITING);
    read(events, EVENT, packets.clone(), over.clone());
    read(received, ACL, packets, over.clone());
    Ok(Transport { sink: Box::new(UsbSink { interface, data, over }), source: Box::new(UsbSource(waiting)) })
}

struct UsbSink {
    interface: Interface,
    data: Endpoint<Bulk, Out>,
    over: Arc<AtomicBool>,
}

impl Sink for UsbSink {
    fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        match packet.split_first() {
            Some((&COMMAND, command)) => {
                let transfer = ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Device,
                    request: 0,
                    value: 0,
                    index: 0,
                    data: command,
                };
                Ok(self.interface.control_out(transfer, SEND_LIMIT).wait()?)
            }
            Some((&ACL, data)) => Ok(self.data.transfer_blocking(data.to_vec().into(), SEND_LIMIT).status?),
            _ => Err(io::Error::new(io::ErrorKind::Unsupported, "only commands and ACL data go over USB")),
        }
    }
}

impl Drop for UsbSink {
    /// The source stops waiting, too
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
    }
}

struct UsbSource(Receiver<io::Result<Vec<u8>>>);

impl Source for UsbSource {
    fn receive(&mut self) -> io::Result<Vec<u8>> {
        self.0.recv().unwrap_or_else(|_| Err(io::ErrorKind::UnexpectedEof.into()))
    }
}

/// Passes on the packets of an endpoint, H4 type first, until it is over
fn read<T: BulkOrInterrupt + Send + 'static>(
    endpoint: Endpoint<T, In>,
    kind: u8,
    packets: SyncSender<io::Result<Vec<u8>>>,
    over: Arc<AtomicBool>,
) {
    // One USB packet per transfer: nothing tells the end of a longer transfer
    // if the last USB packet is a full one
    let size = endpoint.max_packet_size();
    let mut reader = endpoint.reader(size).with_num_transfers(TRANSFERS).with_read_timeout(LOOK_UP);
    std::thread::spawn(move || {
        let (mut parts, mut chunk) = (Parts { kind, bytes: Vec::new() }, vec![0; size]);
        while !over.load(Ordering::Relaxed) {
            let read = match reader.read(&mut chunk) {
                Ok(count) => parts.add(&chunk[..count]),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => continue,
                Err(e) => Err(e),
            };
            let failed = read.is_err();
            let mut results = read.map_or_else(|e| vec![Err(e)], |all| all.into_iter().map(Ok).collect()).into_iter();
            if results.any(|result| packets.send(result).is_err()) || failed {
                return;
            }
        }
    });
}

/// Puts packets together
struct Parts {
    kind: u8,
    bytes: Vec<u8>,
}

impl Parts {
    fn add(&mut self, bytes: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        self.bytes.extend_from_slice(bytes);
        let mut whole = Vec::new();
        while let Some(length) = length_from_controller(self.kind, &self.bytes).map_err(io::Error::other)?
            && length <= self.bytes.len()
        {
            let packet: Vec<u8> = self.bytes.drain(..length).collect();
            whole.push([&[self.kind][..], &packet].concat());
        }
        Ok(whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_are_chosen() {
        assert_eq!("0".parse(), Ok(Choice::Number(0)));
        assert_eq!("0A12:0001".parse(), Ok(Choice::Id(0x0A12, 1)));
        for wrong in ["", "x", "0a12", "0a12:1", "0a12:0001:2"] {
            assert!(wrong.parse::<Choice>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn packets_are_put_together() {
        let mut parts = Parts { kind: EVENT, bytes: Vec::new() };
        assert_eq!(parts.add(&[0x0E, 4, 1]).unwrap(), Vec::<Vec<u8>>::new());
        let whole = parts.add(&[3, 12, 0, 0x13, 1, 0, 5]).unwrap();
        assert_eq!(whole, [vec![4, 0x0E, 4, 1, 3, 12, 0], vec![4, 0x13, 1, 0]]);
        assert_eq!(parts.bytes, [5]);
    }
}
