//! The cases of LE pairing, LE Audio and hearing aids are those of
//! `tools/emu`, for as long as both exist.

use std::process::Command;

use bluecaster_emu_test::args::Options;
use bluecaster_emu_test::auracast::AuracastCase;
use bluecaster_emu_test::case::Count;
use bluecaster_emu_test::hearing_aid::{Behavior, HearingAidCase, LEFT, Layout, VOLUME};
use bluecaster_emu_test::le_audio::{Layout as Devices, LeAudioCase};
use bluecaster_emu_test::le_pairing::{LePairingCase, LinkKey};
use bluecaster_emu_test::suites::{auracast, hearing_aid, le_audio, le_pairing};
use serde_json::{Value, json};

/// Runs a script beside the Python tests, which needs only the standard library
fn python(script: &str) -> Value {
    let options = Options::default();
    let own = options.python.exists().then(|| options.python.into_os_string());
    for python in own.into_iter().chain(["python3".into(), "python".into()]) {
        let mut command = Command::new(&python);
        command.args(["-B", "-c", script]).current_dir(&options.python_folder).env("PYTHONUTF8", "1");
        // Windows' stand-in for a Python that is not installed fails, too
        let Ok(output) = command.output() else { continue };
        if output.status.success() {
            return serde_json::from_slice(&output.stdout).expect("the tables as JSON");
        }
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!said.contains("Traceback"), "the tables do not load:\n{said}");
    }
    panic!("no Python to read tools/emu with");
}

fn assert_same(python: Value, rust: Vec<(&str, Value)>) {
    let mut left = python.as_object().expect("a table").clone();
    for (name, case) in rust {
        assert_eq!(left.remove(name), Some(case), "{name}");
    }
    assert!(left.is_empty(), "only in Python: {:?}", left.keys());
}

fn pairing_case(name: &str, case: &LePairingCase) -> Value {
    let sink: Vec<&str> = case.sink.iter().flat_map(|l| l.iter().copied()).collect();
    let mut runs: Vec<&str> = case.runs.iter().map(|r| r.name()).collect();
    let key = match case.key {
        LinkKey::Derived => json!(true),
        LinkKey::Unchanged => json!(false),
        LinkKey::Dropped => Value::Null,
    };
    let mut logs: Vec<Value> = Vec::new();
    // Bumble calls the key of every classic pairing authenticated. The virtual
    // controllers do not, for BlueCaster shows no number to compare: such a
    // key is written here, as one that was taken over from Windows
    if name == "drops-authenticated" {
        assert_eq!(runs[0], "seed");
        runs[0] = "classic";
        logs.push(json!(["bluecaster-1-classic.log", "new link key from pairing with 00:A2:D0:00:00:02", 1]));
    }
    logs.extend(case.logs.iter().map(|check| {
        let count = match check.count {
            Count::Present => json!(true),
            Count::Absent => json!(false),
            Count::Times(n) => json!(n),
        };
        json!([check.file, check.text, count])
    }));
    json!([sink, runs, key, logs])
}

#[test]
fn le_pairing_cases_are_those_of_run_test_py() {
    let table = python(
        "
import json, sys, unittest.mock
for other in 'multi_tests', 'sink_tests':
    sys.modules[other] = unittest.mock.MagicMock()
import run_test as rt
print(json.dumps({name: [rt.LE_PAIRING_SINK + case[0], *case[1:]] for name, case in rt.LE_PAIRING_CASES.items()}))
",
    );
    assert_same(table, le_pairing::CASES.iter().map(|(name, case)| (*name, pairing_case(name, case))).collect());
}

fn hearing_aid_case(case: &HearingAidCase) -> Value {
    let (script, device): (&str, &[&str]) = match (case.layout, case.behavior) {
        (Layout::BesideHeadphones, _) => ("emu_sink.py", &["--asha", "right"]),
        (Layout::Pair, _) => ("emu_asha.py", &["--layout", "pair"]),
        (_, Behavior::Usual) => ("emu_asha.py", &["--layout", "left"]),
        (_, Behavior::DropsFirst) => ("emu_asha.py", &["--layout", "left", "--drop-first", "1"]),
        (_, Behavior::DropsFirstPrivately) => ("emu_asha.py", &["--layout", "left", "--drop-first", "1", "--privacy"]),
        (_, Behavior::NewAddress) => ("emu_asha.py", &["--layout", "left", "--new-address-after-scan"]),
    };
    let tones = match case.layout {
        Layout::Pair => json!({"left": [[1000], [1500]], "right": [[1500], [1000]]}),
        Layout::Left => json!({"left": [[1000, 1500], []]}),
        Layout::BesideHeadphones => json!({"right": [[1500], [1000]]}),
    };
    json!([[script, device, case.args(), tones], case.again])
}

#[test]
fn hearing_aid_cases_are_those_of_asha_tests_py() {
    let table = python(
        "
import json
import asha_tests as a
print(json.dumps({'cases': {name: [case, name in a.AGAIN] for name, case in a.CASES.items()},
                  'left': a.LEFT, 'volume': a.VOLUME}))
",
    );
    assert_eq!((&table["left"], &table["volume"]), (&json!(LEFT), &json!(VOLUME)));
    let rust = hearing_aid::CASES.iter().map(|(name, case)| (*name, hearing_aid_case(case))).collect();
    assert_same(table["cases"].clone(), rust);
}

fn le_audio_case(case: &LeAudioCase) -> Value {
    let layout = match case.layout {
        Devices::Stereo => "stereo",
        Devices::TwoAse => "two-ase",
        Devices::Earbuds => "earbuds",
        Devices::Mono => "mono",
    };
    json!({
        "layout": layout,
        "config": case.config,
        "tones": case.tones,
        "sink_args": case.sink,
        "bluecaster_args": case.args,
        "streams": case.streams,
        "lossy": case.lossy,
        "duration": case.seconds.unwrap_or(0),
        "min_audio": case.least_audio,
        "expect_error": case.error,
        "bond_first": case.bond_first,
        "first_address_only": case.first_only,
        "play_on_s": case.plays_on,
        // What no case needs
        "max_underruns": 0,
    })
}

/// What the cases look at besides is in functions there: not compared
#[test]
fn le_audio_cases_are_those_of_le_audio_tests() {
    let table = python(
        "
import dataclasses, json
import le_audio_tests as t
case = lambda c: {k: v for k, v in dataclasses.asdict(c).items() if k not in ('name', 'tags')}
print(json.dumps({c.name: {**case(c), 'play_on_s': float(c.play_on_s)}
                  for m in t.MODULES for c in getattr(m, 'CASES', [])}))
",
    );
    let rust = le_audio::CASES.iter().map(|(name, case)| (*name, le_audio_case(case))).collect();
    assert_same(table, rust);
}

fn auracast_case(case: &AuracastCase) -> Value {
    let broadcasts: Vec<Value> = case
        .broadcasts
        .iter()
        .map(|b| {
            let suffix = (!b.suffix.is_empty()).then_some(b.suffix);
            json!([suffix, b.rate, b.octets, b.streams, b.labels, b.sizes])
        })
        .collect();
    json!({
        "broadcasts": broadcasts,
        "rtn": case.retransmissions,
        "bluecaster_args": case.args,
        "code": case.code,
        "log": case.logs,
        "assisted": case.assisted,
        "duration": case.seconds,
        "digest_seq": case.digest_of,
    })
}

#[test]
fn auracast_cases_are_those_of_auracast_py() {
    let table = python(
        "
import dataclasses, json
import le_audio_tests.auracast as a
def row(case):
    fields = {f.name: getattr(case, f.name) for f in dataclasses.fields(case) if f.name != 'name'}
    fields['broadcasts'] = [[getattr(b, f.name) for f in dataclasses.fields(b)] for b in case.broadcasts]
    return fields
print(json.dumps({'auracast-' + case.name: row(case) for case in a.CASES}))
",
    );
    assert_same(table, auracast::CASES.iter().map(|(name, case)| (*name, auracast_case(case))).collect());
}
