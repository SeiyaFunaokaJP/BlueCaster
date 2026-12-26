//! Writes the HCI traffic in the PacketLogger format (`.pklg`): 4 bytes
//! length, 8 bytes time, 1 byte type, then the packet, all numbers with the
//! highest byte first.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::hci::h4;

pub struct Capture {
    /// Takes the records to a thread of their own: a busy disk can hold a
    /// write up for a second, and the device must not stand still with it
    records: Sender<Vec<u8>>,
    /// LE links that come up before anything is written
    links_to_skip: u32,
}

impl Capture {
    pub fn create(path: &Path) -> io::Result<Capture> {
        let mut file = File::create(path)?;
        let (records, written) = channel::<Vec<u8>>();
        // One write each: a reader never sees half a record. Without room on
        // the disk the record ends early, but not the test
        std::thread::spawn(move || written.iter().try_for_each(|record| file.write_all(&record)));
        Ok(Capture { records, links_to_skip: 0 })
    }

    /// Leaves out what comes before the LE link after `links` others
    pub fn after_links(self, links: u32) -> Capture {
        Capture { links_to_skip: links + u32::from(links > 0), ..self }
    }

    /// One packet, H4 type first
    pub fn write(&mut self, packet: &[u8], from_controller: bool) {
        if self.links_to_skip > 0 {
            use crate::hci::{event::LE_META, le_event::*};
            let up =
                matches!(packet, [h4::EVENT, LE_META, _, CONNECTION_COMPLETE | ENHANCED_CONNECTION_COMPLETE, 0, ..]);
            self.links_to_skip -= u32::from(up);
            if self.links_to_skip > 0 {
                return;
            }
        }
        let Some((&kind, packet)) = packet.split_first() else { return };
        let kind = match (kind, from_controller) {
            (h4::COMMAND, _) => 0,
            (h4::EVENT, _) => 1,
            (h4::ACL, false) => 2,
            (h4::ACL, true) => 3,
            (h4::ISO, false) => 0x0C,
            (h4::ISO, true) => 0x0D,
            _ => return,
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let length = (packet.len() as u32 + 9).to_be_bytes();
        let seconds = (now.as_secs() as u32).to_be_bytes();
        let record = [&length, &seconds, &now.subsec_micros().to_be_bytes(), &[kind][..], packet].concat();
        // The thread has ended if the disk is full
        let _ = self.records.send(record);
    }
}
