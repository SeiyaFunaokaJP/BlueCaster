//! The table of cases is the same as in `tools/emu/run_test.py`, for as long
//! as both exist: a case added or changed in one belongs in the other.

use std::process::Command;

use bluecaster_emu_test::args::Options;
use bluecaster_emu_test::case::Count;
use bluecaster_emu_test::clients::Kind;
use bluecaster_emu_test::multi;
use bluecaster_emu_test::pairing::Look;
use bluecaster_emu_test::sink::SinkCase;
use bluecaster_emu_test::suites::codec_table::{Args, CONFIGS, ROWS, Row};
use bluecaster_emu_test::suites::codecs::NOT_DECODED;
use bluecaster_emu_test::suites::{link_table, multi_table, scan, sink, voice};
use bluecaster_emu_test::voice::{Agent, Mode, VoiceCase, judge};
use serde_json::{Map, Value, json};

/// Prints the tables of run_test.py. Without its other suites, some of which
/// need Bumble, it needs only the standard library
const DUMP: &str = r#"
import json, sys, unittest.mock
for other in "multi_tests", "sink_tests":
    sys.modules[other] = unittest.mock.MagicMock()
import run_test as rt
codecs = [{
    'name': name, 'codec': codec, 'sink': sink, 'expected': expected or '', 'core': core,
    'settings': rt.DEV_SETTINGS.get(name), 'device_codecs': rt.SEED_CODECS.get(name),
    'logs': rt.LOG_CHECKS.get(name, []), 'error': rt.EXPECT_ERROR.get(name),
    'eq': rt.EQ_POINTS.get(name, []), 'le_keys': name in rt.CTKD_CASES, 'le_side': rt.LE_GATT_FILES.get(name),
    'agent_first': name in rt.AGENT_FIRST, 'agent_killed': rt.AGENT_KILL.get(name),
    'system_sound': name in rt.SYSTEM_SOUND, 'config': rt.CONFIG_PATTERN.get(expected),
    'decoded': expected not in rt.NO_DECODER,
} for name in rt.CODECS + list(rt.NEGOTIATION)
  for codec, sink, expected, core in [rt.NEGOTIATION.get(name, (name, [], name, []))]]
link = [{
    'name': name, 'sink': sink, 'core': core, 'checks': checks, 'settings': rt.LINK_SETTINGS.get(name),
    'client': getattr(rt.LINK_CLIENTS.get(name), '__name__', None), 'address': rt.LINK_ADDRESSES.get(name),
} for name, (sink, core, checks) in rt.LINK_CASES.items()]
scan = [{'name': name, 'sink': sink, 'pattern': pattern, 'most': most, 'core': rt.SCAN_LE_CASES.get(name, [])}
        for name, (sink, pattern, most) in rt.SCAN_CASES.items()]
for needs_bumble in "emu_phone", "rust_controllers":
    sys.modules[needs_bumble] = unittest.mock.MagicMock()
del sys.modules['multi_tests'], sys.modules['sink_tests']
import multi_tests as mt, sink_tests as st
multi = [{
    'name': 'multi-' + name, 'core': core, 'first_args': first_args, 'second_args': second_args,
    'first': mt.CONFIGS[first], 'second': mt.CONFIGS[second], 'log': mt.CODEC_LOG.get(name),
} for name, (core, first_args, second_args, first, second) in mt.CASES.items()]
sink = [{
    'name': 'sink-' + name, 'codec': st.CODEC_CASES.get(name), 'lead_byte': name in st.LEAD_BYTE_CASES,
    'ppm': st.CLOCK_CASES.get(name), 'relay': st.RELAY_CASES.get(name), 'second': name in st.ADAPTER2_CASES,
    'prefers_opus': st.PREFER_OPUS_CASES.get(name, [None, None, None])[2],
} for name in st.CASES if name not in st.B2B_CASES]
voice = [{
    'name': name, 'codec': codec, 'rate': rate, 'offered': name.split('-')[0], 'chosen': rt.VOICE_CHOSEN.get(name),
    'gain': rt.VOICE_MIC_GAIN.get(name, 0), 'auto': name.endswith('-auto'), 'pc_link': '-pc-link' in name,
    'agent': rt.VOICE_AGENT_LINES if name in rt.VOICE_AGENT else None,
    'killed': [rt.VOICE_AGENT_KILL[name], rt.VOICE_AGENT_KILLED_LINES] if name in rt.VOICE_AGENT_KILL else None,
    'sender_agent': rt.PC_LINK_SENDER_AGENT_LINES, 'tone': rt.MIC_TONE,
    'toggle': rt.ROUNDTRIP_TOGGLE if name.endswith('-roundtrip') else rt.REOPEN_TOGGLE if name.endswith('-reopen') else None,
    'late': rt.REOPEN_LINK_POLICY_DELAY if name.endswith('-reopen') else None,
} for name, (codec, rate) in rt.VOICE_CASES.items()]
print(json.dumps({'voice': voice, 'codecs': codecs, 'link': link, 'scan': scan, 'multi': multi, 'sink': sink}))
"#;

/// The Python of the emulated devices, or the system's
fn python_table(suite: &str) -> Vec<Value> {
    let options = Options::default();
    let own = options.python.exists().then(|| options.python.into_os_string());
    let candidates = own.into_iter().chain(["python3".into(), "python".into()]);
    for python in candidates {
        let mut command = Command::new(&python);
        command.args(["-B", "-c", DUMP]).current_dir(&options.python_folder).env("PYTHONUTF8", "1");
        // Windows' stand-in for a Python that is not installed fails, too
        let Ok(output) = command.output() else { continue };
        if output.status.success() {
            let mut tables: Value = serde_json::from_slice(&output.stdout).expect("the tables as JSON");
            let Value::Array(table) = tables[suite].take() else { panic!("no table of {suite}") };
            return table;
        }
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!said.contains("Traceback"), "run_test.py does not load:\n{said}");
    }
    panic!("no Python to read tools/emu/run_test.py with");
}

fn joined(args: Args) -> Vec<&'static str> {
    args.iter().flat_map(|l| l.iter().copied()).collect()
}

fn parsed(json: Option<&str>) -> Value {
    json.map_or(Value::Null, |text| serde_json::from_str(text).expect("the JSON of a row"))
}

fn rust_table() -> Vec<Value> {
    let row = |row: &Row| {
        let logs = row.logs.iter().flat_map(|l| l.iter()).map(|check| {
            let count = match check.count {
                Count::Present => json!(true),
                Count::Absent => json!(false),
                Count::Times(n) => json!(n),
            };
            json!([check.file, check.text, count])
        });
        let look = |look| if look == Look::Done { "done" } else { "tried" };
        json!({
            "name": row.name, "codec": row.codec, "sink": joined(row.sink), "expected": row.expected,
            "core": joined(row.core), "settings": parsed(row.settings), "device_codecs": parsed(row.device_codecs),
            "logs": logs.collect::<Vec<_>>(), "error": row.error, "eq": row.eq, "le_keys": row.le_keys,
            "le_side": row.le_side.map(|(saved, l)| json!([saved, look(l)])), "agent_first": row.agent_first,
            "agent_killed": row.agent_killed, "system_sound": row.system_sound,
            "config": CONFIGS.iter().find(|(name, _)| *name == row.expected).map(|(_, pattern)| pattern),
            "decoded": !NOT_DECODED.contains(&row.expected),
        })
    };
    ROWS.iter().map(row).collect()
}

/// Compares the tables of a suite by the names of the cases
fn compare(suite: &str, rust: &[Value], least: usize) {
    let python = python_table(suite);
    let by_name = |table: &[Value]| -> Map<String, Value> {
        table.iter().map(|row| (row["name"].as_str().unwrap_or_default().to_string(), row.clone())).collect()
    };
    let (python, rust) = (by_name(&python), by_name(rust));
    assert!(python.len() >= least, "{} cases read", python.len());
    let mut wrong = Vec::new();
    for name in python.keys().chain(rust.keys().filter(|n| !python.contains_key(*n))) {
        if python.get(name) != rust.get(name) {
            wrong.push(format!("{name}:\n  Python {:?}\n  Rust   {:?}", python.get(name), rust.get(name)));
        }
    }
    assert!(wrong.is_empty(), "{suite}: the table and run_test.py differ in:\n{}", wrong.join("\n"));
}

#[test]
fn the_codec_cases_are_those_of_run_test_py() {
    compare("codecs", &rust_table(), 199);
}

#[test]
fn the_link_cases_are_those_of_run_test_py() {
    let row = |row: &link_table::Row| {
        let checks = row.checks.iter().map(|check| {
            let said = link_table::SAID_OTHERWISE.iter().find(|(_, ours)| *ours == check.pattern);
            json!([check.file, said.map_or(check.pattern, |(python, _)| python), check.present])
        });
        let client = row.client.map(|kind| match kind {
            Kind::Rfcomm => "rfcomm_client",
            Kind::Buttons => "buttons_client",
            Kind::Noise(_) if row.address.is_some() => "tozo_client",
            Kind::Noise(_) => "noise_client",
            Kind::OtherApp => "other_app_client",
            Kind::Equalizer => "eq_client",
        });
        json!({
            "name": row.name, "sink": row.sink, "core": row.core, "checks": checks.collect::<Vec<_>>(),
            "settings": parsed(row.settings), "client": client, "address": row.address,
        })
    };
    compare("link", &link_table::ROWS.iter().map(row).collect::<Vec<_>>(), 40);
}

#[test]
fn the_scan_cases_are_those_of_run_test_py() {
    let row = |row: &scan::Row| {
        let (pattern, most) = if row.check.name_asked_for { ("remote name", 15.0) } else { ("inquiry result", 3.0) };
        json!({"name": row.name, "sink": row.sink, "pattern": pattern, "most": most, "core": row.core})
    };
    compare("scan", &scan::ROWS.iter().map(row).collect::<Vec<_>>(), 3);
}

#[test]
fn the_cases_with_several_headphones_are_those_of_multi_tests_py() {
    let row = |row: &multi_table::Row| {
        let delay = |option: &str, ms: Option<f32>| -> Vec<String> {
            ms.map(|ms| vec![option.to_string(), ms.to_string()]).unwrap_or_default()
        };
        let mut second = vec!["--second-codecs".to_string()];
        second.extend(row.second_codecs.iter().map(|c| c.to_string()));
        second.extend(delay("--second-delay-report", row.second_delay));
        // The other lines it looks for are in its code
        let log = row.logs.iter().find(|l| l.starts_with("more headphones: ") && l.ends_with(')'));
        json!({
            "name": row.name, "core": row.core, "first_args": delay("--delay-report", row.first_delay),
            "second_args": second, "first": multi::config(row.first), "second": multi::config(row.second),
            "log": log.filter(|_| row.name != "multi-switch"),
        })
    };
    compare("multi", &multi_table::ROWS.iter().map(row).collect::<Vec<_>>(), 13);
}

#[test]
fn the_sink_cases_are_those_of_sink_tests_py() {
    let row = |&(name, case): &(&str, SinkCase)| {
        let mut row = json!({
            "name": name, "codec": null, "lead_byte": false, "ppm": null, "relay": null, "second": false,
            "prefers_opus": null,
        });
        match case {
            SinkCase::Codec { source, said, lead_byte } => {
                row["codec"] = json!([source, said]);
                row["lead_byte"] = json!(lead_byte);
            }
            SinkCase::Clock(ppm) => row["ppm"] = json!(ppm),
            SinkCase::Relay { source, said, rate } => {
                let more = rate.map(|r| vec!["--rate".to_string(), r.to_string()]).unwrap_or_default();
                row["relay"] = json!([source, "sbc", more, said]);
            }
            SinkCase::SecondAdapter(_) => row["second"] = json!(true),
            // Whether the phone falls back to its second choice
            SinkCase::PrefersOpus { offered } => row["prefers_opus"] = json!(!offered),
            SinkCase::Volume | SinkCase::Concurrent | SinkCase::PcLink { .. } => {}
        }
        row
    };
    let mut rust: Vec<Value> = sink::CASES.iter().map(row).collect();
    let nothing = SinkCase::Volume;
    rust.extend(sink::PYTHON_ONLY.iter().map(|name| row(&(name, nothing))));
    compare("sink", &rust, 32);
}

#[test]
fn the_voice_cases_are_those_of_run_test_py() {
    let row = |(name, case): &(&str, VoiceCase)| {
        let (codec, rate) = judge::of(case.codec());
        let killed = match case.agent {
            Some(Agent::KilledAfter(seconds)) => json!([seconds, judge::AGENT_KILLED_LINES]),
            _ => Value::Null,
        };
        let toggle = if let Mode::Toggled(seconds) = case.mode { json!(seconds) } else { Value::Null };
        // As text, for the number has no exact form in the type of ours
        let late = case.link_policy_late.map(|s| s.to_string().parse::<f64>().expect("a number"));
        json!({
            "name": name, "codec": codec, "rate": rate, "offered": case.offered.name(),
            "chosen": case.chosen.map(|c| [c.name(), c.name()]), "gain": case.gain_db,
            "auto": case.mode == Mode::Auto, "pc_link": case.pc_link, "agent": case.agent.map(|_| judge::AGENT_LINES),
            "killed": killed, "sender_agent": judge::SENDER_AGENT_LINES, "tone": judge::MICROPHONE, "toggle": toggle,
            "late": late,
        })
    };
    compare("voice", &voice::CASES.iter().map(row).collect::<Vec<_>>(), 13);
}
