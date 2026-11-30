//! Legacy USB has independent event and ACL pipes. Keep the first complete
//! ATT transaction starter seen just before an outbound LE link is registered.

use std::time::{Duration, Instant};

const CREATE: u16 = 0x200d;
const EXTENDED_CREATE: u16 = 0x2043;
const CANCEL: u16 = 0x200e;
const RESET: u16 = 0x0c03;
// Maximum age for replay, including a delayed interrupt IN completion.
const MAX_AGE: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(crate) struct EarlyAtt {
    connecting: Option<u16>,
    held: Option<(Instant, u16, Vec<u8>)>,
}

impl EarlyAtt {
    pub fn command(&mut self, packet: &[u8], sent: bool) {
        let [lo, hi, ..] = packet else { return };
        let opcode = u16::from_le_bytes([*lo, *hi]);
        match opcode {
            CREATE | EXTENDED_CREATE => {
                self.held = None;
                self.connecting = sent.then_some(opcode);
            }
            CANCEL | RESET => *self = Self::default(),
            _ => {}
        }
    }

    pub fn hold(&mut self, packet: &[u8], now: Instant, registered: impl FnOnce(u16) -> bool) -> bool {
        if self.connecting.is_none() || self.held.is_some() {
            return false;
        }
        let [lo, hi, acl_lo, acl_hi, len_lo, len_hi, 4, 0, att @ ..] = packet else { return false };
        let header = u16::from_le_bytes([*lo, *hi]);
        let handle = header & 0x0fff;
        // Complete point-to-point L2CAP PDU within the default ATT MTU.
        if !matches!(header >> 12, 0 | 2)
            || handle > 0x0eff
            || usize::from(u16::from_le_bytes([*acl_lo, *acl_hi])) != packet.len() - 4
            || usize::from(u16::from_le_bytes([*len_lo, *len_hi])) != att.len()
            || !matches!(att, [0x08, _, _, _, _, _, _] | [0x1d, _, _, ..])
            || att.len() > 23
            || registered(handle)
        {
            return false;
        }
        self.held = Some((now, handle, packet.to_vec()));
        true
    }

    /// Return the held packet for dispatch only after BTstack handles this event.
    pub fn event(&mut self, p: &[u8], now: Instant) -> Option<(u16, Vec<u8>)> {
        let connecting = self.connecting?;
        let [code, len, ..] = p else { return None };
        if usize::from(*len) + 2 != p.len() {
            return None;
        }
        match p {
            [0x0f, 4, status, _, lo, hi] if *status != 0 && u16::from_le_bytes([*lo, *hi]) == connecting => {
                *self = Self::default();
                return None;
            }
            [0x05, 4, 0, lo, hi, _]
                if self.held.as_ref().is_some_and(|(_, h, _)| *h == u16::from_le_bytes([*lo, *hi])) =>
            {
                self.held = None;
                return None;
            }
            _ => {}
        }
        if *code != 0x3e || !matches!((p.get(2), p.len()), (Some(1), 21) | (Some(0x0a), 33) | (Some(0x29), 36)) {
            return None;
        }
        // Ignore incoming links. On failure the role can be undefined.
        if p[3] == 0 && p[6] != 0 {
            return None;
        }
        self.connecting = None;
        let (received, handle, packet) = self.held.take()?;
        (p[3] == 0 && u16::from_le_bytes([p[4], p[5]]) == handle && now.duration_since(received) <= MAX_AGE)
            .then_some((handle, packet))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE_COMMAND: &[u8] = &[0x43, 0x20, 0];
    const INDICATION: &[u8] = &[0x10, 0x20, 11, 0, 7, 0, 4, 0, 0x1d, 3, 0, 1, 0, 0xff, 0xff];
    const READ: &[u8] = &[0x10, 0x20, 11, 0, 7, 0, 4, 0, 0x08, 1, 0, 0xff, 0xff, 0x3a, 0x2b];

    fn complete(handle: u8) -> [u8; 21] {
        let mut p = [0; 21];
        p[..7].copy_from_slice(&[0x3e, 19, 1, 0, handle, 0, 0]);
        p
    }

    #[test]
    fn both_early_att_packets_wait_for_the_matching_completion() {
        let now = Instant::now();
        for acl in [INDICATION, READ] {
            let mut rx = EarlyAtt::default();
            rx.command(CREATE_COMMAND, true);
            assert!(!rx.hold(acl, now, |_| true));
            assert!(rx.hold(acl, now, |_| false));
            assert_eq!(rx.event(&[0x3e, 4, 0x14, 0x10, 0, 1], now), None);
            assert_eq!(rx.event(&complete(0x10), now), Some((0x10, acl.to_vec())));
            assert_eq!(rx.event(&complete(0x10), now), None);
        }
    }

    #[test]
    fn stale_or_unrelated_acl_is_not_replayed() {
        let now = Instant::now();
        let mut rx = EarlyAtt::default();
        for (event, delay) in [(complete(0x11), Duration::ZERO), (complete(0x10), MAX_AGE * 2)] {
            rx.command(CREATE_COMMAND, true);
            assert!(rx.hold(READ, now, |_| false));
            assert_eq!(rx.event(&event, now + delay), None);
        }
        rx.command(CREATE_COMMAND, true);
        assert!(rx.hold(READ, now, |_| false));
        rx.command(&[0x0e, 0x20, 0], true);
        rx.command(CREATE_COMMAND, true);
        assert_eq!(rx.event(&complete(0x10), now), None);
    }
}
