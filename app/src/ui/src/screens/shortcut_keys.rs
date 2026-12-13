//! Settings > Shortcut keys (issue #867): what each row says, and the key a
//! press records. The rows themselves are Settings::shortcuts.

use gpui_kit::Keystroke;
use ipc::HotkeyAction;
use ui_model::i18n::t;

/// The row's label (translated)
pub fn action_label(action: HotkeyAction) -> String {
    t(match action {
        HotkeyAction::ConnectToggle => "ui.settings.key_connect_toggle",
        HotkeyAction::NextDevice => "ui.settings.key_next_device",
        HotkeyAction::MicMute => "ui.settings.key_mic_mute",
        HotkeyAction::Resync => "ui.settings.resync_key",
        HotkeyAction::LowLatency => "ui.settings.key_low_latency",
        HotkeyAction::NextCodec => "ui.settings.key_next_codec",
        HotkeyAction::LeAudioSwitch => "ui.settings.key_le_audio_switch",
        HotkeyAction::OpenWindow => "ui.settings.key_open_window",
        HotkeyAction::OpenFlyout => "ui.settings.key_open_flyout",
        HotkeyAction::NoiseCycle => "ui.settings.key_noise_cycle",
        HotkeyAction::NoiseOff => "ui.home.noise_off",
        HotkeyAction::NoiseCancellation => "ui.home.noise_cancellation",
        HotkeyAction::NoiseTransparency => "ui.home.noise_transparency",
        HotkeyAction::NoiseAdaptive => "ui.home.noise_adaptive",
    })
}

/// "ctrl+alt+pageup" as shown: "Ctrl+Alt+Page Up"
pub fn key_label(spec: &str) -> String {
    spec.split('+')
        .map(|p| match p.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "win" => "Win".to_owned(),
            "pageup" => "Page Up".to_owned(),
            "pagedown" => "Page Down".to_owned(),
            key if key.len() == 1 => key.to_ascii_uppercase(),
            key if key.starts_with('f') && key[1..].parse::<u8>().is_ok() => key.to_ascii_uppercase(),
            // space, home, end, insert, delete, up, down, left, right
            key => {
                let mut c = key.chars();
                c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The shortcut a key press records, as saved ("ctrl+alt+r"); None for a
/// press that is not one (no modifier, a key it cannot use)
pub fn spec_of(k: &Keystroke) -> Option<String> {
    let m = &k.modifiers;
    let key = k.key.to_ascii_lowercase();
    if !win_sys::hotkey::is_key_name(&key) {
        return None;
    }
    let parts = [(m.control, "ctrl"), (m.alt, "alt"), (m.shift, "shift"), (m.platform, "win")];
    let mut spec: Vec<&str> = parts.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    spec.push(&key);
    win_sys::hotkey::normalize(&spec.join("+"))
}

/// The shortcut before `name` in [`HotkeyAction::order`] that has the same
/// key in `keys` (Settings.hotkeys): that one keeps it
pub fn earlier_with_same_key(keys: &std::collections::BTreeMap<String, String>, name: &str) -> Option<String> {
    let norm = |n: &str| keys.get(n).and_then(|s| win_sys::hotkey::normalize(s));
    let mine = norm(name)?;
    HotkeyAction::order(keys).into_iter().take_while(|n| n != name).find(|n| norm(n).as_deref() == Some(&mine))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_windows_writes_them() {
        assert_eq!(key_label("ctrl+alt+r"), "Ctrl+Alt+R");
        assert_eq!(key_label("alt+win+pagedown"), "Alt+Win+Page Down");
        assert_eq!(key_label("ctrl+shift+f12"), "Ctrl+Shift+F12");
        assert_eq!(key_label("ctrl+space"), "Ctrl+Space");
        assert_eq!(key_label("alt+win+1"), "Alt+Win+1");
    }

    #[test]
    fn a_press_records_a_key_with_a_modifier() {
        fn press(s: &'static str) -> Option<String> {
            spec_of(&Keystroke::parse(s).unwrap())
        }
        assert_eq!(press("ctrl-alt-r").as_deref(), Some("ctrl+alt+r"));
        assert_eq!(press("shift-ctrl-f9").as_deref(), Some("ctrl+shift+f9"));
        assert_eq!(press("ctrl-pageup").as_deref(), Some("ctrl+pageup"));
        assert_eq!(press("r"), None);
        assert_eq!(press("ctrl-tab"), None);
    }

    #[test]
    fn the_first_action_with_a_key_keeps_it() {
        let keys = [("noise_cycle", "win+alt+n"), ("noise_off", "Alt+Win+N"), ("resync", "ctrl+alt+r")]
            .iter()
            .map(|(a, k)| ((*a).to_owned(), (*k).to_owned()))
            .collect();
        assert_eq!(earlier_with_same_key(&keys, "noise_off").as_deref(), Some("noise_cycle"));
        assert_eq!(earlier_with_same_key(&keys, "noise_cycle"), None);
        assert_eq!(earlier_with_same_key(&keys, "mic_mute"), None);
        // A device's shortcut comes after every action
        let mut keys = keys;
        keys.insert("connect_device:AA:BB:CC:DD:EE:01".into(), "ctrl+alt+r".into());
        assert_eq!(earlier_with_same_key(&keys, "connect_device:AA:BB:CC:DD:EE:01").as_deref(), Some("resync"));
    }
}
