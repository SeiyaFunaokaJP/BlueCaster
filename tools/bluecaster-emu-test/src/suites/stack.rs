//! BlueCaster's own Bluetooth stack against emulated headphones: the example
//! `host_smoke` of `bt-stack-host` streams the test tone as SBC through
//! `bt_api::Host`, in the order the core makes its calls.

use std::time::Duration;

use super::codecs::{config, strings};
use super::{Needs, Suite};
use crate::args::Options;
use crate::case::{Case, Count, Headset, LogCheck, Steps, StreamCheck};
use crate::headphones::describe;
use crate::process::{Command, Running};
use crate::stage::{Outcome, Stage};
use crate::{SINK_ADDRESS, checks};

/// Behind the ports of the other suites
const FIRST_PORT: u16 = 900;
const LOG: &str = "source.log";

#[derive(Debug, Clone, Copy)]
pub struct Row {
    name: &'static str,
    /// Options of the headphones ([`describe`])
    headphones: &'static [&'static str],
    /// How often the example connects and streams
    rounds: u32,
    /// The headphones forget the PC whenever it disconnects
    forget: bool,
    /// How often the stack finds its link key refused
    refused: Option<LogCheck>,
}

const fn row(name: &'static str, headphones: &'static [&'static str]) -> Row {
    Row { name, headphones, rounds: 1, forget: false, refused: None }
}

const fn said(text: &'static str, times: usize) -> Option<LogCheck> {
    Some(LogCheck { file: LOG, text, count: Count::Times(times) })
}

const ROWS: &[Row] = &[
    row("stack-plain", &[]),
    row("stack-seps18", &["--extra-seps", "8"]),
    row("stack-ssp", &["--l2cap-after-encryption"]),
    row("stack-stray-reject", &["--stray-reject"]),
    row("stack-delay-report", &["--delay-report", "150"]),
    row("stack-opens-during-sdp", &["--opens-a2dp-during-sdp", "0.001"]),
    row("stack-crossed", &["--crossed-page"]),
    row("stack-unconfigured", &["--leave-channel-unconfigured"]),
    // The second round goes by the key of the first
    Row {
        rounds: 2,
        refused: said("authentication failed", 0),
        ..row("stack-reconnect", &["--l2cap-after-encryption"])
    },
    // The headphones refuse the first round's key in the second: it has to be
    // dropped, and paired again
    Row {
        rounds: 2,
        forget: true,
        refused: said("authentication failed, dropping the stored link key", 1),
        ..row("stack-stale-key", &[])
    },
];

pub fn suite(options: &Options) -> Suite {
    let there = options.stack_example.exists();
    let skip = (!there).then_some("needs the example: cargo build --release -p bt-stack-host --example host_smoke");
    let case = |(row, port): (&'static Row, u16)| Case {
        name: row.name,
        folder: row.name.to_string(),
        port,
        skip,
        steps: Steps::Stack(row),
    };
    Suite {
        name: "stack",
        title: "cases of the own Bluetooth stack",
        one_at_a_time: false,
        needs: Needs { controllers: there, headset: there, decoder: there, ..Needs::default() },
        cases: ROWS.iter().zip(FIRST_PORT..).map(case).collect(),
    }
}

pub fn run(stage: &Stage, row: &Row) -> Result<Outcome, String> {
    let mut what = describe(&strings(&[row.headphones]))?;
    what.links.forgets_the_pc = row.forget;
    let (mut devices, ports) = stage.headphones(&Headset::new(what))?;
    let duration = stage.options.duration;
    let command = Command::new(&stage.options.stack_example)
        .args([format!("127.0.0.1:{}", ports[0]), SINK_ADDRESS.to_string()])
        .args([stage.out.join("bluecaster.pklg")])
        .args([duration.to_string(), row.rounds.to_string()])
        .env("NO_COLOR", "1");
    let limit = Duration::from_secs(u64::from(60 + 2 * row.rounds * duration));
    let exit = stage.programs.start(&command, &stage.out.join(LOG))?.finish(limit);
    devices.iter_mut().for_each(Running::stop);
    let mut outcome = Outcome::default();
    if !exit.ok() {
        outcome.failures.push(format!("the example exited with {exit} (see {LOG})"));
    }
    outcome.failures.extend(row.refused.and_then(|check| checks::log(&stage.out, &check)));
    let check = StreamCheck { streams: row.rounds as usize, ..StreamCheck::of(config("sbc")) };
    checks::stream(stage, &check, &mut outcome);
    Ok(outcome)
}
