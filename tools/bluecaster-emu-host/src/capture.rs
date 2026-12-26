//! Writes the HCI traffic in the PacketLogger format (`.pklg`): 4 bytes
//! length, 8 bytes time, 1 byte type, then the packet, all numbers with the
//! highest byte first. A thread of its own writes the file: a busy disk must
//! not hold up the device, which has to answer and to send in time.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::hci::h4;

/// The file is complete once this is dropped
pub struct Capture {
    records: Option<Sender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn create(path: &Path) -> io::Result<Capture> {
        File::create(path).map(Capture::to)
    }

    fn to(mut file: impl Write + Send + 'static) -> Capture {
        let (records, waiting) = channel::<Vec<u8>>();
        let writer = std::thread::spawn(move || {
            for record in waiting {
                if file.write_all(&record).is_err() {
                    break; // a full disk must not end the test it is only a record of
                }
            }
        });
        Capture { records: Some(records), writer: Some(writer) }
    }

    /// One packet, H4 type first, with the time of this call
    pub fn write(&self, packet: &[u8], from_controller: bool) {
        let Some((&kind, packet)) = packet.split_first() else { return };
        let kind = match (kind, from_controller) {
            (h4::COMMAND, _) => 0,
            (h4::EVENT, _) => 1,
            (h4::ACL, false) => 2,
            (h4::ACL, true) => 3,
            _ => return,
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let length = (packet.len() as u32 + 9).to_be_bytes();
        let seconds = (now.as_secs() as u32).to_be_bytes();
        // One write: a reader never sees half a record
        let record = [&length, &seconds, &now.subsec_micros().to_be_bytes(), &[kind][..], packet].concat();
        if let Some(records) = &self.records {
            let _ = records.send(record);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.records = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    /// Takes 50 ms for each record
    struct Slow(Arc<Mutex<Vec<u8>>>);

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_millis(50));
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_slow_disk_holds_nothing_up_and_loses_nothing() {
        let file = Arc::new(Mutex::new(Vec::new()));
        let capture = Capture::to(Slow(file.clone()));
        let began = Instant::now();
        (0..10).for_each(|i| capture.write(&[h4::EVENT, i], true));
        assert!(began.elapsed() < Duration::from_millis(250), "{:?}", began.elapsed());
        drop(capture);
        let file = file.lock().unwrap();
        let packets: Vec<u8> = file.chunks(14).map(|record| record[13]).collect();
        assert_eq!(packets, (0..10).collect::<Vec<u8>>());
    }
}
