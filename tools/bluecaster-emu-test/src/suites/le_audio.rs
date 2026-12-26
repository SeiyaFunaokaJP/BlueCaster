//! Audio to LE Audio headphones and earbuds (`crate::le_audio`). The cases of
//! `run_test.py --le-audio` that are not here are listed in
//! `tests/python_le_tables.rs`.

use super::{Needs, Suite, needs_windows};
use crate::case::{Case, Steps};
use crate::le_audio::{Layout, LeAudioCase, MONO, Microphone, Pace, STEREO, Special};
use crate::tone::MAX_START_GAP_S;

/// The best preset for music, over one stream or two
const ONE: &str = r"LC3 48000 Hz 10 ms 155 octets, 2 channel\(s\) over 1 CIS";
const TWO: &str = r"LC3 48000 Hz 10 ms 155 octets, 2 channel\(s\) over 2 CIS";

const CIS_REFUSED: &str = r"(?s)CIG 1 removed.*cannot stream: CIS 0x[0-9a-f]+ could not be established \(0x1e\)";
const ENABLE_REJECTED: &str = r"(?s)rejected \(response 0x0e.*CIG 1 removed.*cannot stream: .*rejected \(response 0x0e";

const CASE: LeAudioCase = LeAudioCase {
    layout: Layout::Stereo,
    config: ONE,
    tones: Some(STEREO),
    sink: &[],
    args: &[],
    start_gap: MAX_START_GAP_S,
    streams: 1,
    lossy: false,
    seconds: None,
    least_audio: None,
    error: None,
    bond_first: false,
    microphone: None,
    special: &[],
};
const TWO_ASE: LeAudioCase = LeAudioCase { layout: Layout::TwoAse, config: TWO, ..CASE };
const EARBUDS: LeAudioCase = LeAudioCase { layout: Layout::Earbuds, config: TWO, ..CASE };
/// The first link ends after a while
const LINK_LOSS: LeAudioCase = LeAudioCase { streams: 2, lossy: true, seconds: Some(14), ..CASE };
const IDLE: LeAudioCase = LeAudioCase { args: &["--listen-idle"], ..CASE };
const GAME: LeAudioCase =
    LeAudioCase { sink: &["--game-codec"], args: &["--le-game-mode"], special: &[Special::GameCodec], ..CASE };

/// 7.5 ms frames that a game terminal plays
const SHORT: &str = r"LC3 48000 Hz 7\.5 ms 90 octets, 2 channel\(s\) over 1 CIS";
/// ... and those for other headphones
const SHORT_LONGER: &str = r"LC3 48000 Hz 7\.5 ms 117 octets, 2 channel\(s\) over 1 CIS";
const LOW_LATENCY: &[&str] = &["--le-low-latency"];

/// Every device says that it plays media
const PLAYS_MEDIA: Special = Special::Says("TMAP: UMR");
const TERMINAL: Special = Special::Says("GMAP: UGT");
const NO_LOW_LATENCY: Special = Special::Says("GMAP: low latency off");
const GAME_TERMINAL: LeAudioCase = LeAudioCase {
    config: SHORT,
    sink: &["--gmap-role", "0x02", "--gmap-ugt-features", "0x3C"],
    args: LOW_LATENCY,
    special: &[
        PLAYS_MEDIA,
        TERMINAL,
        Special::Says("GMAP: low latency for"),
        Special::Says("GMAP: streaming 48_3_gr, contexts 0x0008"),
        Special::Paced(Pace::Game),
    ],
    ..CASE
};
const NO_TERMINAL: Special =
    Special::Says(r"not a Unicast Game Terminal.*BAP low latency first \(48_5_1, 48_3_1, 48_1_1, 48_6_1");

/// The headphones play with the preset of their microphone, over one stream
const FOLLOWS: &str = r"LC3 32000 Hz 10 ms 80 octets, 2 channel\(s\) over 1 CIS";
const MICROPHONE: Microphone = Microphone { preset: "32_2_2", rate: 32000, follows: true, lines: &[], agent: false };
const GAME_MICROPHONE: Microphone = Microphone { preset: "16_2_1", rate: 16000, follows: false, ..MICROPHONE };
const WITH_MICROPHONE: LeAudioCase =
    LeAudioCase { config: FOLLOWS, sink: &["--mic"], microphone: Some(MICROPHONE), ..CASE };
/// The audio to the headphones is that of a game, the one from them a call
const GAME_ENABLED: &str = "Enable metadata: contexts 0x0008";
const CALL_ENABLED: &str = "Enable metadata (microphone): contexts 0x0002";
const GAME_FIRST: &str = "Game context available: 48_5_1, 48_3_1 first";

pub const CASES: &[(&str, LeAudioCase)] = &[
    ("stereo", CASE),
    // The audio comes from the session agent. BlueCaster streams silence until
    // that process has started
    ("stereo-agent", LeAudioCase { args: &["--capture-agent"], start_gap: 1.0, ..CASE }),
    ("two-ase", TWO_ASE),
    ("earbuds", EARBUDS),
    (
        "mono-16k",
        LeAudioCase {
            layout: Layout::Mono,
            config: r"LC3 16000 Hz 10 ms 40 octets, 1 channel\(s\) over 1 CIS",
            tones: Some(MONO),
            args: &["--le-preset", "16_2_1"],
            ..CASE
        },
    ),
    ("link-loss", LeAudioCase { sink: &["--drop-link-after", "3"], ..LINK_LOSS }),
    // BlueCaster ends the isochronous streams so that the headphones can
    // release theirs
    (
        "release-cis",
        LeAudioCase {
            sink: &["--ascs-release-waits-for-cis"],
            special: &[Special::Says("disconnecting CIS")],
            ..TWO_ASE
        },
    ),
    // Enable has to wait until the headphones take audio
    (
        "contexts-later",
        LeAudioCase {
            sink: &["--available-contexts-after", "3"],
            special: &[Special::Says("no audio context available for Enable")],
            ..CASE
        },
    ),
    (
        "afh",
        LeAudioCase {
            args: &["--afh", "6,11"],
            special: &[Special::Says("AFH host classification: avoid Wi-Fi")],
            ..CASE
        },
    ),
    ("no-iso-buffers", LeAudioCase { config: ".*", sink: &["--no-iso-buffers"], error: Some("ISO"), ..CASE }),
    // One of two streams is refused: the other one goes, too, also if it only
    // comes up during that (#86)
    ("cis-refused", LeAudioCase { config: ".*", sink: &["--refuse-cis", "1"], error: Some(CIS_REFUSED), ..EARBUDS }),
    (
        "cis-refused-late",
        LeAudioCase {
            config: ".*",
            sink: &["--refuse-cis", "1", "--cis-up-after", "0.5"],
            error: Some(CIS_REFUSED),
            ..EARBUDS
        },
    ),
    // The best preset needs two streams with these buffers. The adapter makes
    // only one
    (
        "two-cis-refused",
        LeAudioCase {
            config: r"LC3 48000 Hz 10 ms 120 octets, 2 channel\(s\) over 1 CIS",
            sink: &["--iso-packet-length", "251", "--refuse-cis", "1"],
            special: &[Special::Says("trying a preset that fits one CIS")],
            ..CASE
        },
    ),
    // The group is removed although none of its streams was ever made
    (
        "enable-rejected",
        LeAudioCase { config: ".*", sink: &["--reject-enable"], error: Some(ENABLE_REJECTED), ..TWO_ASE },
    ),
    // Buffers come back 40 ms late: BlueCaster has to fill more of them
    (
        "slow-completions",
        LeAudioCase {
            sink: &["--iso-buffers", "20", "--completion-delay-ms", "40"],
            special: &[Special::Says(r"parameters: NSE \d+, BN 1 / \d+, FT 4 / ")],
            ..EARBUDS
        },
    ),
    // ... or never, for one of two: the other one plays on
    (
        "cis-stalled",
        LeAudioCase { sink: &["--withhold-completions", "1"], tones: None, special: &[Special::Stalled], ..EARBUDS },
    ),
    (
        "bas-level",
        LeAudioCase {
            sink: &["--bas", "80", "--bas-change", "4:55"],
            seconds: Some(8),
            special: &[Special::Battery(&[80, 55])],
            ..CASE
        },
    ),
    // The lower level of the two is shown
    (
        "bas-earbuds",
        LeAudioCase { sink: &["--bas", "90,40"], seconds: Some(8), special: &[Special::BatteryEndsAt(40)], ..EARBUDS },
    ),
    (
        "privacy-rpa",
        LeAudioCase { sink: &["--privacy", "--drop-link-after", "3"], special: &[Special::Private], ..LINK_LOSS },
    ),
    (
        "reencrypt-drop",
        LeAudioCase {
            sink: &["--privacy", "--drop-link-after", "3", "--reencrypt-fail", "drop"],
            seconds: Some(24),
            least_audio: Some(0.4),
            special: &[Special::PrivateAndDropped],
            ..LINK_LOSS
        },
    ),
    (
        "reencrypt-key-missing",
        LeAudioCase {
            sink: &["--privacy", "--drop-link-after", "3", "--reencrypt-fail", "key-missing"],
            special: &[Special::PrivateWithoutKey],
            ..LINK_LOSS
        },
    ),
    ("game-mode", LeAudioCase { config: r"Game Mode 48000 Hz 5 ms 205 octets, 2 channel\(s\) over 1 CIS", ..GAME }),
    (
        "game-mode-tws",
        LeAudioCase {
            layout: Layout::Earbuds,
            config: r"Game Mode 48000 Hz 6.25 ms 108 octets, 2 channel\(s\) over 2 CIS",
            ..GAME
        },
    ),
    (
        "idle-watch-targeted",
        LeAudioCase {
            sink: &["--targeted-announcement"],
            seconds: Some(6),
            special: &[Special::AskedToConnect],
            ..IDLE
        },
    ),
    (
        "idle-watch-privacy",
        LeAudioCase {
            sink: &["--privacy", "--targeted-announcement"],
            seconds: Some(6),
            special: &[Special::AskedToConnect],
            bond_first: true,
            ..IDLE
        },
    ),
    ("idle-watch-general", LeAudioCase { error: Some("The device did not ask to connect"), ..IDLE }),
    // Both sides say what they are for
    (
        "tmap-role",
        LeAudioCase {
            sink: &["--tmap-read-peer"],
            special: &[
                PLAYS_MEDIA,
                NO_LOW_LATENCY,
                Special::DeviceSays(r"peer TMAP Role 0x0005 \(CG\+UMS\)"),
                Special::DeviceSays(r"peer GMAP Role 0x01 \(UGG\), UGG Features 0x07"),
            ],
            ..CASE
        },
    ),
    ("gmap-low-latency", GAME_TERMINAL),
    (
        "gmap-earbuds",
        LeAudioCase {
            layout: Layout::Earbuds,
            config: r"LC3 48000 Hz 7\.5 ms 90 octets, 2 channel\(s\) over 2 CIS",
            ..GAME_TERMINAL
        },
    ),
    (
        "gmap-off",
        LeAudioCase {
            config: ONE,
            args: &[],
            special: &[PLAYS_MEDIA, TERMINAL, NO_LOW_LATENCY, Special::Paced(Pace::Reliable)],
            ..GAME_TERMINAL
        },
    ),
    // It only receives game broadcasts: low latency as for any headphones (#828)
    (
        "gmap-not-ugt",
        LeAudioCase {
            config: SHORT_LONGER,
            sink: &["--gmap-role", "0x08"],
            args: LOW_LATENCY,
            special: &[PLAYS_MEDIA, Special::Says("GMAP: BGR"), NO_TERMINAL, Special::Paced(Pace::LowLatency(7500))],
            ..CASE
        },
    ),
    // ... and it refuses the short frames
    (
        "gmap-not-ugt-10ms",
        LeAudioCase {
            sink: &["--gmap-role", "0x08", "--reject-7500-enable"],
            args: LOW_LATENCY,
            special: &[
                PLAYS_MEDIA,
                Special::Says("GMAP: BGR"),
                NO_TERMINAL,
                Special::Says(r"the stream with 7\.5 ms frames failed"),
                Special::Says(r"BAP low latency first \(48_6_1"),
                Special::Paced(Pace::LowLatency(10000)),
            ],
            ..CASE
        },
    ),
    (
        "gmap-media-context",
        LeAudioCase {
            sink: &["--gmap-role", "0x02", "--gmap-ugt-features", "0x3C", "--gmap-available-contexts", "0x0006"],
            special: &[
                PLAYS_MEDIA,
                TERMINAL,
                Special::Says("GMAP: low latency for"),
                Special::Says(r"has no Game context available \(0x0006\): Media context instead"),
                Special::Says("GMAP: streaming 48_3_gr, contexts 0x0004"),
                Special::Paced(Pace::Game),
            ],
            ..GAME_TERMINAL
        },
    ),
    // The headphones play with the preset of their microphone (#641)
    ("mic-stereo", WITH_MICROPHONE),
    // Only the left one has a microphone
    (
        "mic-earbuds",
        LeAudioCase {
            layout: Layout::Earbuds,
            config: r"LC3 32000 Hz 10 ms 80 octets, 2 channel\(s\) over 2 CIS",
            sink: &["--mic", "1"],
            ..WITH_MICROPHONE
        },
    ),
    (
        "mic-mono-16k",
        LeAudioCase {
            layout: Layout::Mono,
            config: r"LC3 16000 Hz 10 ms 40 octets, 1 channel\(s\) over 1 CIS",
            tones: Some(MONO),
            sink: &["--mic", "--mic-rates", "16000"],
            args: &["--le-preset", "16_2_1"],
            microphone: Some(GAME_MICROPHONE),
            ..CASE
        },
    ),
    (
        "mic-rate-16k",
        LeAudioCase {
            config: r"LC3 16000 Hz 10 ms 40 octets, 2 channel\(s\) over 1 CIS",
            args: &["--mic-rate", "16000"],
            microphone: Some(Microphone { preset: "16_2_2", rate: 16000, ..MICROPHONE }),
            ..WITH_MICROPHONE
        },
    ),
    // A game with low latency, and still the microphone (#743)
    (
        "mic-ll-game",
        LeAudioCase {
            config: SHORT_LONGER,
            args: LOW_LATENCY,
            microphone: Some(Microphone { lines: &[GAME_ENABLED, CALL_ENABLED, GAME_FIRST], ..GAME_MICROPHONE }),
            ..WITH_MICROPHONE
        },
    ),
    // ... which these headphones refuse
    (
        "mic-ll-game-refused",
        LeAudioCase {
            sink: &["--mic", "--reject-game-enable"],
            args: LOW_LATENCY,
            microphone: Some(Microphone { lines: &[GAME_FIRST, "trying the usual configuration"], ..MICROPHONE }),
            ..WITH_MICROPHONE
        },
    ),
    // The same without low latency, as some adapters get it (#799)
    (
        "mic-any-chip",
        LeAudioCase {
            config: SHORT_LONGER,
            args: &["--le-mic-game-any-chip"],
            microphone: Some(Microphone {
                lines: &["one stereo headset with Game available (any controller"],
                ..GAME_MICROPHONE
            }),
            ..WITH_MICROPHONE
        },
    ),
    // Both presets chosen by hand
    (
        "mic-manual-game",
        LeAudioCase {
            config: SHORT,
            args: &["--le-preset", "48_3_1", "--le-game-mic", "16_2_1"],
            microphone: Some(Microphone { lines: &[GAME_ENABLED, CALL_ENABLED], ..GAME_MICROPHONE }),
            ..WITH_MICROPHONE
        },
    ),
    // The session agent writes the recording
    (
        "mic-stereo-agent",
        LeAudioCase {
            args: &["--session-agent"],
            // As in stereo-agent
            start_gap: 1.0,
            microphone: Some(Microphone { agent: true, ..MICROPHONE }),
            ..WITH_MICROPHONE
        },
    ),
];

pub fn suite() -> Suite {
    let case = |&(name, case): &(&'static str, LeAudioCase)| Case {
        name,
        folder: format!("le-{name}"),
        // Its programs choose their own
        port: 0,
        skip: needs_windows(case.args.iter().copied()),
        steps: Steps::LeAudio(case),
    };
    Suite {
        name: "le-audio",
        title: "LE Audio cases",
        one_at_a_time: false,
        needs: Needs { controllers: true, le_headset: true, decoder: true, ..Needs::default() },
        cases: CASES.iter().map(case).collect(),
    }
}
