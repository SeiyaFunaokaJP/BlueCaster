//! Links that go down, come up by themselves or fail, and what else the
//! headphones do besides taking a stream. The cases are in
//! [`super::link_table`].

use std::time::Duration;

use super::codecs::{counterpart, strings};
use super::link_table::{ROWS, Row};
use super::{Needs, Suite, needs_windows};
use crate::SINK_ADDRESS;
use crate::args::Options;
use crate::case::{After, Case, Check, Core, Counterpart, ExitCheck, Plan, Steps, Until};

/// Behind the ports of the other suites
const FIRST_PORT: u16 = 300;

pub fn suite(options: &Options) -> Suite {
    Suite {
        name: "link",
        title: "link cases",
        one_at_a_time: false,
        needs: Needs {
            python: options.python_headset,
            controllers: !options.python_headset,
            headset: !options.python_headset,
            ..Needs::default()
        },
        cases: ROWS.iter().zip(FIRST_PORT..).map(|(row, port)| case(options, row, port)).collect(),
    }
}

/// The headphones of a case, with adapters that have a name to tell: the
/// link details are checked, too
fn headphones(options: &Options, row: &Row) -> Counterpart {
    let mut counterpart = counterpart(options, row.name, strings(&[row.sink]));
    if let Counterpart::Headset(headset) = &mut counterpart {
        headset.address = row.address.unwrap_or(SINK_ADDRESS);
        headset.adapter = "--link-quality 230";
        // Airoha
        headset.own_adapter = "--company 0x0094";
        headset.what.pc.no_contact_counter = true;
    }
    counterpart
}

fn case(options: &Options, row: &Row, port: u16) -> Case {
    let mut args: Vec<String> = ["--cli", "--hci-tcp", "127.0.0.1:{port}", "-d", row.address.unwrap_or(SINK_ADDRESS)]
        .iter()
        .chain(&["--test-tone", "--hci-capture-keep", "audio", "--hci-capture", "{out}/bluecaster.pklg"])
        .chain(row.core)
        .map(|a| a.to_string())
        .collect();
    if !row.core.contains(&"-c") {
        args.extend(["-c", "sbc"].map(String::from));
    }
    let core = Core {
        name: "bluecaster",
        title: "BlueCaster",
        args,
        config: "config",
        own_instance: true,
        debug_log: true,
        client: row.client,
        until: Until::Ends(Duration::from_secs(120)),
        after: After::Stopped,
        exit: ExitCheck::Success,
    };
    let plan = Plan {
        counterpart: headphones(options, row),
        files: row.settings.map(|json| ("config/settings.json", json)).into_iter().collect(),
        cores: vec![core],
        agent_kill: None,
        system_sound: false,
        checks: row.checks.iter().copied().map(Check::Pattern).collect(),
    };
    let skip = needs_windows(row.core.iter().copied());
    Case { name: row.name, folder: format!("link-{}", row.name), port, skip, steps: Steps::Plan(Box::new(plan)) }
}
