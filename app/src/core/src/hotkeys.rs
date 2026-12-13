//! Settings > Shortcut keys (issue #867): a system-wide key for each action
//! of [`ipc::HotkeyAction`] and each saved device the user gave one, held by
//! the resident process. The actions themselves are CoreState::hotkey_pressed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ipc::HotkeyAction;

/// What a shortcut key does
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Action(HotkeyAction),
    /// Connects or disconnects the saved device of this address
    Device(String),
}

impl Target {
    fn of(name: &str) -> Option<Target> {
        HotkeyAction::from_name(name)
            .map(Target::Action)
            .or_else(|| HotkeyAction::device_of(name).map(|a| Target::Device(a.to_owned())))
    }

    /// For the log: never a device's address
    pub fn log_name(&self) -> &'static str {
        match self {
            Target::Action(a) => a.as_str(),
            Target::Device(_) => "connect_device",
        }
    }
}

/// What a key press runs, on the key's own thread
pub type OnPress = Arc<dyn Fn(&Target) + Send + Sync>;

/// The keys registered now: name -> (its key, the registration)
static HELD: Mutex<BTreeMap<String, (String, win_sys::hotkey::Hotkey)>> = Mutex::new(BTreeMap::new());

/// The key each shortcut should have: `keys` (Settings.hotkeys) written one
/// way, in [`HotkeyAction::order`]. A shortcut whose key one before it has
/// already is in the second list; a name this version does not know, or a
/// text that is not a key, is left out.
fn wanted(keys: &BTreeMap<String, String>) -> (Vec<(String, Target, String)>, Vec<String>) {
    let mut out: Vec<(String, Target, String)> = Vec::new();
    let mut taken = Vec::new();
    for name in HotkeyAction::order(keys) {
        let Some(target) = Target::of(&name) else { continue };
        let Some(spec) = keys.get(&name).filter(|s| !s.is_empty()) else { continue };
        let Some(spec) = win_sys::hotkey::normalize(spec) else {
            tracing::warn!("shortcut key for {}: {spec:?} is not a key", target.log_name());
            continue;
        };
        if out.iter().any(|(_, _, s)| *s == spec) {
            taken.push(name);
        } else {
            out.push((name, target, spec));
        }
    }
    (out, taken)
}

/// Registers the keys saved (`keys`: Settings.hotkeys); a key that did not
/// change stays registered. Returns the names of the shortcuts whose key is
/// not in force: another program holds it, or a shortcut before it has it.
pub fn apply(keys: &BTreeMap<String, String>, on_press: &OnPress) -> Vec<String> {
    let (wanted, mut failed) = wanted(keys);
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    // Changed or removed keys go first: another shortcut may take one of them
    held.retain(|name, (spec, _)| wanted.iter().any(|(n, _, s)| n == name && s == spec));
    for (name, target, spec) in wanted {
        if held.contains_key(&name) {
            continue;
        }
        let on_press = on_press.clone();
        let log = target.log_name();
        match win_sys::hotkey::Hotkey::register(&spec, move || on_press(&target)) {
            Ok(key) => {
                tracing::info!("shortcut key for {log}: {spec}");
                held.insert(name, (spec, key));
            }
            Err(e) => {
                tracing::warn!("shortcut key for {log}: {spec}: {e}");
                failed.push(name);
            }
        }
    }
    if held.is_empty() {
        tracing::info!("shortcut keys: none");
    }
    failed.sort();
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(a, k)| ((*a).to_owned(), (*k).to_owned())).collect()
    }

    #[test]
    fn a_key_two_actions_share_stays_with_the_first() {
        let (want, taken) = wanted(&keys(&[
            ("noise_cycle", "Alt+Win+N"),
            ("resync", "ctrl+alt+r"),
            ("noise_off", "win+alt+n"),
            ("mic_mute", ""),
            ("from_a_newer_version", "ctrl+alt+x"),
            ("next_device", "ctrl+tab"),
        ]));
        let want: Vec<(String, String)> = want.into_iter().map(|(n, _, s)| (n, s)).collect();
        assert_eq!(
            want,
            [("resync".to_owned(), "ctrl+alt+r".to_owned()), ("noise_cycle".to_owned(), "alt+win+n".to_owned())]
        );
        assert_eq!(taken, ["noise_off"]);
    }

    #[test]
    fn a_device_takes_a_key_after_every_action() {
        let (want, taken) = wanted(&keys(&[
            ("connect_device:AA:BB:CC:DD:EE:01", "ctrl+alt+1"),
            ("connect_device:", "ctrl+alt+2"),
            ("open_window", "ctrl+alt+1"),
        ]));
        let want: Vec<(String, Target)> = want.into_iter().map(|(n, t, _)| (n, t)).collect();
        assert_eq!(want, [("open_window".to_owned(), Target::Action(HotkeyAction::OpenWindow))]);
        assert_eq!(taken, ["connect_device:AA:BB:CC:DD:EE:01"]);
        let (want, _) = wanted(&keys(&[("connect_device:AA:BB:CC:DD:EE:01", "ctrl+alt+1")]));
        assert_eq!(want[0].1, Target::Device("AA:BB:CC:DD:EE:01".into()));
    }
}
