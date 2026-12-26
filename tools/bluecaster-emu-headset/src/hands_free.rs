//! The hands-free service of the headphones (HFP 1.8), up to the service
//! level connection and the battery level: they have no voice link. No
//! Bluetooth here: text in, commands and lines out.

use std::collections::VecDeque;

/// Remote volume control, HF indicators, S4 settings; no codec negotiation
const FEATURES: u32 = 1 << 4 | 1 << 8 | 1 << 9;
/// Of the other side
const HF_INDICATORS: u32 = 1 << 10;
/// Of 0 to 9
const BATTERY: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// These commands are left of the service level connection, after the one
    /// that waits for its answer
    Connecting,
    /// Two commands were sent at once
    Battery,
    Done,
}

/// The first command
pub fn first() -> String {
    format!("AT+BRSF={FEATURES}\r")
}

#[derive(Debug)]
pub struct HandsFree {
    phase: Phase,
    left: VecDeque<String>,
    /// Received, without its end so far
    partial: String,
    battery: Vec<String>,
}

/// What they do, in this order
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub send: Option<String>,
    pub lines: Vec<String>,
}

impl HandsFree {
    /// The first command is on its way
    pub fn new() -> HandsFree {
        let left = ["AT+CIND=?\r", "AT+CIND?\r", "AT+CMER=3,,,1\r"].map(String::from).into();
        HandsFree { phase: Phase::Connecting, left, partial: String::new(), battery: Vec::new() }
    }

    pub fn data(&mut self, bytes: &[u8]) -> Out {
        self.partial.push_str(&String::from_utf8_lossy(bytes));
        let mut out = Out::default();
        while let Some(end) = self.partial.find('\r') {
            let line = self.partial[..end].trim().to_string();
            self.partial.drain(..=end);
            if !line.is_empty() {
                self.line(&line, &mut out);
            }
        }
        out
    }

    fn line(&mut self, line: &str, out: &mut Out) {
        if let Some(features) = line.strip_prefix("+BRSF:") {
            // Both sides have to know the indicators
            if features.trim().parse().is_ok_and(|f: u32| f & HF_INDICATORS != 0) {
                self.left.extend(["AT+BIND=2\r", "AT+BIND=?\r", "AT+BIND?\r"].map(String::from));
            }
        }
        let failed = line == "ERROR" || line.starts_with("+CME ERROR");
        if line != "OK" && !failed {
            return;
        }
        match self.phase {
            Phase::Connecting if failed => {
                self.phase = Phase::Done;
                out.lines.push("HFP-HF protocol failed".into());
            }
            Phase::Connecting => {
                out.send = Some(self.left.pop_front().unwrap_or_else(|| {
                    // As an Apple accessory does: both at once
                    self.phase = Phase::Battery;
                    format!("AT+XAPL=054C-0D58-0100,2\rAT+IPHONEACCEV=1,1,{BATTERY}\r")
                }));
            }
            Phase::Battery => {
                self.battery.push(line.to_string());
                if self.battery.len() == 2 {
                    self.phase = Phase::Done;
                    out.lines.push(format!("HFP: battery sent with AT+XAPL: {}", self.battery.join(" ")));
                }
            }
            Phase::Done => {}
        }
    }
}

impl Default for HandsFree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(out: Out) -> String {
        out.send.unwrap_or_default()
    }

    #[test]
    fn a_connection_and_the_battery() {
        assert_eq!(first(), "AT+BRSF=784\r");
        let mut hf = HandsFree::new();
        assert_eq!(hf.data(b"\r\n+BRSF: 1024\r\n"), Out::default());
        assert_eq!(sent(hf.data(b"\r\nOK\r\n")), "AT+CIND=?\r");
        assert_eq!(sent(hf.data(b"\r\n+CIND: (\"service\",(0,1))\r\n\r\nO")), "");
        assert_eq!(sent(hf.data(b"K\r\n")), "AT+CIND?\r");
        for next in ["AT+CMER=3,,,1\r", "AT+BIND=2\r", "AT+BIND=?\r", "AT+BIND?\r"] {
            assert_eq!(sent(hf.data(b"\r\nOK\r\n")), next);
        }
        assert!(sent(hf.data(b"\r\nOK\r\n")).starts_with("AT+XAPL="));
        assert_eq!(hf.data(b"\r\n+XAPL=iPhone,2\r\n\r\nOK\r\n").lines, [""; 0]);
        assert_eq!(hf.data(b"\r\nOK\r\n").lines, ["HFP: battery sent with AT+XAPL: OK OK"]);
        assert_eq!(hf.data(b"\r\nOK\r\n"), Out::default());
    }

    #[test]
    fn an_error_ends_it() {
        let mut hf = HandsFree::new();
        assert_eq!(hf.data(b"\r\nERROR\r\n").lines, ["HFP-HF protocol failed"]);
        assert_eq!(hf.data(b"\r\nOK\r\n"), Out::default());
    }
}
