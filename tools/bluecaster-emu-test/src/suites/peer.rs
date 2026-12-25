//! The debug peer against BlueCaster, and two debug peers against each other
//! (docs/debug-peer.md). Most cases need a debug build of `bluecaster-core`.

use super::{Needs, Suite, needs_windows};
use crate::args::Options;
use crate::case::{Case, Steps};
use crate::peer::cases::PeerCase::{self, DryRun, Gamepad, Input, Push, PythonOnly, Share, Unit};
use crate::peer::cases::Shared::{Files, Keyboard};

/// Behind the ports of the other suites
const FIRST_PORT: u16 = 800;

#[rustfmt::skip]
const CASES: &[(&str, PeerCase)] = &[
    ("peer-unit", Unit),
    ("peer-push", Push),
    ("peer-gamepad", Gamepad),
    ("peer-typing", Input { scenario: "typing", seconds: 14, device: "--hid-device", recorded: true }),
    ("peer-typing-le", Input { scenario: "typing-le", seconds: 16, device: "--hid-le-device", recorded: true }),
    ("peer-lights", Input { scenario: "lights", seconds: 12, device: "--hid-device", recorded: false }),
    ("peer-dry-run", DryRun),
    ("share-typing", Share { scenario: "share-typing", what: Keyboard, audio: false }),
    ("share-reconnect", Share { scenario: "share-reconnect", what: Keyboard, audio: false }),
    ("share-audio", Share { scenario: "share-typing", what: Keyboard, audio: true }),
    ("share-classic-keyboard", Share { scenario: "share-classic-keyboard", what: Keyboard, audio: false }),
    ("share-classic-push", Share { scenario: "share-classic-push", what: Files, audio: false }),
    ("share-classic-audio", Share { scenario: "share-classic-audio", what: Keyboard, audio: true }),
    ("share-gaps", Share { scenario: "share-gaps", what: Keyboard, audio: false }),
    ("share-private", PythonOnly("run_test.py --peer only: needs set_resolving and state.private_address")),
    ("share-incoming", PythonOnly("run_test.py --peer only: needs set_scan, may_be_gone and a stand-in that takes HID channels")),
    ("share-incoming-push", PythonOnly("run_test.py --peer only: needs set_scan and the services in inquire")),
    ("share-incoming-audio", PythonOnly("run_test.py --peer only: needs a stand-in that takes HID channels")),
    ("share-incoming-headset", PythonOnly("run_test.py --peer only: needs set_scan and a headset that connects by itself")),
    ("share-unlisted", PythonOnly(OTHER_SETTINGS)),
    ("share-discover", PythonOnly(OTHER_SETTINGS)),
    ("share-discover-audio", PythonOnly("run_test.py --peer only: needs set_resolving and crowd")),
];

/// The peer has the commands, but the list of peripherals is another
const OTHER_SETTINGS: &str = "run_test.py --peer only: needs other sharing settings than this runner writes";

pub fn suite(options: &Options) -> Suite {
    let python = options.python_peer;
    let case = |(&(name, case), index): (&(&'static str, PeerCase), u16)| {
        let recorded = matches!(case, Input { recorded: true, .. });
        let windows = needs_windows(recorded.then_some("--hid-helper-record").into_iter());
        let skip = match case {
            Unit if !python => Some("tests of the Python peer; those of bluecaster-emu-peer run with cargo test"),
            Gamepad if python => Some("the Python peer is no gamepad"),
            PythonOnly(reason) => Some(reason),
            Input { .. } | DryRun => windows.or(super::hid::needs_btstack()),
            _ => None,
        };
        Case { name, folder: name.to_string(), port: FIRST_PORT + 2 * index, skip, steps: Steps::Peer(case) }
    };
    Suite {
        name: "peer",
        title: "debug peer cases",
        // Their input has the timing of a person
        one_at_a_time: true,
        needs: Needs {
            python,
            controllers: !python,
            peer: !python,
            headset: !python && !options.python_headset,
            ..Needs::default()
        },
        cases: CASES.iter().zip(0..).map(case).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new scenario is run here, or says why not
    #[test]
    fn every_scenario_has_a_case() {
        let folder = Options::default().python_folder.join("peer").join("scenarios");
        let files = std::fs::read_dir(folder).expect("the folder of the scenarios");
        for file in files {
            let path = file.expect("a file").path();
            let name = path.file_stem().expect("a name").to_string_lossy().into_owned();
            let has_it = |(case, what): &(&str, PeerCase)| match what {
                Input { scenario, .. } | Share { scenario, .. } => *scenario == name,
                PythonOnly(_) => *case == name,
                Push => name == "push",
                Gamepad => name == "gamepad",
                Unit | DryRun => false,
            };
            assert!(CASES.iter().any(has_it), "{name}");
        }
    }
}
