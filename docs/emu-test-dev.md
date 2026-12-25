---
title: The emulator test runner (developer note)
layout: default
nav_exclude: true
english_only: true
---

# The emulator test runner (developer note)

`bluecaster-emu-test` runs BlueCaster against emulated Bluetooth devices, then
checks what BlueCaster sent and what the device received. It is written in Rust
and will replace `tools/emu/run_test.py` suite by suite. Until then, both exist.

## Running it

Build BlueCaster, the virtual adapters and the runner:

```
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-peer -p bluecaster-emu-test
```

Then run some cases:

```
target/release/bluecaster-emu-test --list              # every case, by suite
target/release/bluecaster-emu-test "b2b/*"
target/release/bluecaster-emu-test sbc aac "huawei-*"
target/release/bluecaster-emu-test "codecs/*" --jobs 8
target/release/bluecaster-emu-test "peer/*" --bluecaster target/debug/bluecaster-core
```

`--help` lists the options. On Windows, add `.exe` to the path after
`--bluecaster`.

| Suite | Needs |
|---|---|
| `b2b` | `bluecaster-emu` |
| `codecs` | `bluecaster-emu`, `bluecaster-emu-headset` and `bluecaster_decode` (see [Building](building.md)) |
| `peer` | `bluecaster-emu`, `bluecaster-emu-peer`, and a debug build of `bluecaster-core` for most cases. `share-audio` and `share-classic-audio` also need `bluecaster-emu-headset`. |
| `hid` | `bluecaster-emu`, `bluecaster-emu-peer` and Windows. The two `-helper` cases need a debug build. |

None of the suites needs Python. The runner looks for the other programs in its
own folder first, then in `target/release`.

To compare the results with the old Python devices, run the cases with
`--python-headset` or `--python-peer`. These options need the Python environment. In a git worktree without `tools/emu/.venv`, set
`BLUECASTER_EMU_VENV` to an existing environment.

Each case writes its logs, captures and audio to its own folder under `--out`.
With `--jobs` above 1, a failed case is retried once on its own, because the
load from other cases can cause failures. Files from the first attempt are kept
in a folder ending in `-try1`. The summary names the cases that needed
a second attempt.

## Processes

All programs in a case belong to one group: a job object on Windows, a process
group on Linux and macOS. When the case ends, the runner terminates the whole
group.
This also happens when the runner itself crashes or is killed.

If a program is still running 5 seconds after its case ends, the case fails and
the result names the program. `run_test.py` does not check this.

## The emulated headphones

`bluecaster-emu-headset` emulates the headphones. A description in JSON sets
what they offer and how they behave. For example, these headphones offer only
SBC and AAC and report a delay of 150 ms:

```json
{ "codecs": ["sbc", "aac"], "delay_report": 150 }
```

For the full list of fields, see `src/description.rs` in
`tools/bluecaster-emu-headset`. Unknown fields cause an error.

The runner builds the description from the arguments in `codec_table.rs`. These
are the same arguments that `emu_sink.py` takes. `src/headphones.rs` translates
them. A case with an unknown argument fails.

The headphones do not decode audio. They record the Bluetooth traffic for
`bluecaster_decode` to check. They also count the audio packets themselves. A
case fails if the count differs from the recording. It also fails if packets are
lost or out of order.

## Adding a case

Until `run_test.py` is gone, add codec cases to both programs: to its tables, and
to `tools/bluecaster-emu-test/src/suites/codec_table.rs`. The test
`python_table.rs` compares the two and lists every difference.

Other cases are `Case` values (`src/case.rs`). Each one defines the programs to
start, when to stop them, and what to check. `src/suites/b2b.rs` is the shortest example.

The runner's own tests are in `tests/broken_cases.rs`. They run cases that must
fail and check the reason for each failure. If you add a check, add a case there that breaks it.
These tests use a stand-in for BlueCaster and need neither Python nor a
Bluetooth stack. One more test breaks real cases:

```
BLUECASTER_EMU_TEST_ARGS="--bluecaster PATH --controllers PATH --decoder PATH" \
    cargo test -p bluecaster-emu-test --test broken_cases -- --ignored --nocapture
```

## Porting status

| `run_test.py` | Cases | In the runner | Devices |
|---|---|---|---|
| Default (`--codecs`) | 199 | 197, suite `codecs` | `bluecaster-emu-headset`, no Python |
| `--sink b2b-*` | 3 | 3, suite `b2b` | `bluecaster-emu` and a second BlueCaster, no Python |
| Other `--sink` cases | 32 | – | |
| `--peer` | 13 | 12, suite `peer` | `bluecaster-emu-peer` and `bluecaster-emu-headset`, no Python |
| `--le-audio` | 73 | – | |
| `--link` | 40 | – | |
| `--hid` | 25 | 25, suite `hid` | `bluecaster-emu-peer`, no Python |
| `--auracast` | 16 | – | |
| `--voice` | 13 | – | |
| `--multi` | 13 | – | |
| `--asha` | 7 | – | |
| `--le-pairing` | 6 | – | |
| `--scan` | 3 | – | |

The thirteenth case of `--peer`, `peer-unit`, runs the unit tests of the Python
peer. For the Rust peer, run
`cargo test -p bluecaster-emu-peer -p bluecaster-emu-host`. `peer-gamepad` exists
only in the runner.

### Python files to remove

Once the suites `peer` and `hid` are green in CI, `peer_tests.py` and
`peer_scenario.py` in `tools/emu` are no longer needed. Remove the code behind
`--hid` and `--peer` in `run_test.py` at the same time, and the CI step that runs
`run_test.py --peer`.

`debug_peer.py` stays until `bluecaster-emu-peer` can open a real adapter, or
until nobody needs that. Then remove it together with:

- The files it uses: `peer/*.py`, `emu_hid.py`, `emu_hid_le.py` and
  `hid_reports.py`. Keep `peer/scenarios/`, which the runner uses.
- The option `--python-peer`

In the suite `codecs`, `sbc-system-sound` and `sbc-own-device` still need
`run_test.py`.

The suites that are not ported still need `emu_sink.py`, `emu_headset2.py`, the
rest of `run_test.py` and the Bumble environment. These features of
`emu_sink.py` are not ported to Rust yet:

- Calls and the microphone (`--hfp`, `--phone`), for `--voice`
- LE Audio and hearing aids (`--le-audio-adv`, `--asha`)
- Links that fail or connect at a bad moment, such as `--opens-a2dp`,
  `--pages-first` and `--hangs-after-suspend`, for `--link`
- Noise control and equalizer settings (`--sony-nc`, `--sony-eq`,
  `--earfun-nc`, `--tozo`) and buttons (`--avrcp-key`)
- The names that a device scan finds, for `--scan`

`emu_headset2.py` is the second headset of `--multi`. Once the runner supports
`--multi`, a second `bluecaster-emu-headset` can replace it.

`sbc-system-sound` and `sbc-own-device` are listed but always skipped. They play
audio through PipeWire on Linux, which the runner does not support yet.

## Behavior kept from `run_test.py`

The checks and their limits are the same as in Python, with one exception: in
the `b2b` cases, the receiver must decode every packet that was sent. Python
accepts up to 5 missing packets.

These details are also the same:

- The `b2b` cases continue if the receiver never reports that it is ready.
- `airpods-other-vendor` and `airpods-developer-off` search for `(?m)^Buds:` as
  plain text, so that check can never fail.
- The `peer` cases always run one at a time.
- With a release build, a `peer` case that needs a debug build is skipped, or
  fails if you requested the case by name.
- A run passes even if every case is skipped.
