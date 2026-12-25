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
| `link`, `scan` | `bluecaster-emu` and `bluecaster-emu-headset`. `link` also needs `bluecaster_decode`. |
| `multi`, `sink` | `bluecaster-emu`, `bluecaster-emu-headset`, `bluecaster-emu-phone` and `bluecaster_decode` |
| `peer` | `bluecaster-emu`, `bluecaster-emu-peer`, and a debug build of `bluecaster-core` for most cases. `share-audio` and `share-classic-audio` also need `bluecaster-emu-headset`. |
| `hid` | `bluecaster-emu`, `bluecaster-emu-peer` and Windows. The two `-helper` cases need a debug build. |

None of the suites needs Python. Building `bluecaster-emu-headset` also builds
`bluecaster-emu-phone`. The runner looks for the other programs in its
own folder first, then in `target/release`.

To compare the results with the old Python devices, run the cases with
`--python-headset` or `--python-peer`. These options need the Python environment.
The suites `multi` and `sink` always use the Rust devices. In a git worktree without `tools/emu/.venv`, set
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

For the suite `link`, the description also covers unusual behavior: headphones that
connect first, open the audio stream themselves, stop responding after a pause,
or collide with BlueCaster when the link is encrypted. For faults in the
adapter, the headphones install a [fault rule](virtual-controller-dev.md)
in their own virtual adapter.

## The emulated phone

`bluecaster-emu-phone` finds BlueCaster, pairs with it and plays audio to the
A2DP sink tool. The phone has no encoder. The runner first runs a case of the suite
`codecs` and takes the encoded audio from the headphones' recording. The phone
then sends the same packets at the same intervals. If the codec case fails, the
`sink` case fails too, and the result gives that reason.

## Adding a case

Until the Python tests are gone, add each case of the suites `codecs`, `link`,
`scan`, `multi` and `sink` to both programs. The Rust cases are in
`tools/bluecaster-emu-test/src/suites`. The test `python_table.rs` compares the
two and lists every difference.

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
| Other `--sink` cases | 32 | 30, suite `sink` | `bluecaster-emu-phone` and `bluecaster-emu-headset`, no Python |
| `--peer` | 13 | 12, suite `peer` | `bluecaster-emu-peer` and `bluecaster-emu-headset`, no Python |
| `--le-audio` | 73 | – | |
| `--link` | 40 | 40, suite `link` | `bluecaster-emu-headset`, no Python |
| `--hid` | 25 | 25, suite `hid` | `bluecaster-emu-peer`, no Python |
| `--auracast` | 16 | – | |
| `--voice` | 13 | – | |
| `--multi` | 13 | 13, suite `multi` | Two `bluecaster-emu-headset` and `bluecaster-emu-phone`, no Python |
| `--asha` | 7 | – | |
| `--le-pairing` | 6 | – | |
| `--scan` | 3 | 3, suite `scan` | `bluecaster-emu-headset`, no Python |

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

Once the suites `codecs`, `link`, `scan`, `multi` and `sink` are green in CI,
remove the matching tables in `python_table.rs` and the following code, which
nothing else uses:

- `multi_tests.py` and `emu_headset2.py`, with the options `--second-*` of
  `emu_sink.py`
- In `run_test.py`: the code behind `--link`, `--scan` and `--multi`. Keep
  `IpcClient`, which `hci_socket_test.py` uses.
- In `sink_tests.py`: everything except `relay-auracast` and
  `relay-auracast-adapter2`
- In `emu_sink.py`: the makers' control channels (`--huawei*`, `--oppo*`,
  `--vivo*`, `--sony*`, `--nothing*`, `--soundcore*`, `--earfun*`,
  `--airpods*`, `--tozo`, `--echo`), the buttons (`--avrcp-key*`), the phone
  (`--phone*`), `--ctkd*`, and the faults that only `link` uses

These Python files stay for now:

- `emu_phone.py`: `emu_le_audio_sink.py` uses it for the two `relay-auracast`
  cases.
- `emu_sink.py` and the rest of `run_test.py`: the options `--voice`,
  `--le-pairing` and `--asha` need them, and so do `stack_smoke.py`,
  `share_linux_test.py`, `hci_socket_test.py`, `usb_voice_test.py` and
  `ui_smoke.py`. `stack_smoke.py` also uses some of the faults:
  `--extra-seps`, `--ssp-host`, `--l2cap-after-encryption`, `--stray-reject`,
  `--delay-report`, `--opens-a2dp-during-sdp`, `--crossed-page` and
  `--leave-channel-unconfigured`.
- `run_test.py --codecs sbc-system-sound sbc-own-device`, which play audio
  through PipeWire on Linux

What the remaining cases need:

| Cases | Missing in the Rust devices |
|---|---|
| `--voice` | Calls and the microphone, which need SCO links |
| `--le-audio`, `--auracast`, and the two `relay-auracast` cases of `--sink` | LE Audio streams |
| `--asha` | Hearing aids |
| `--le-pairing` | Headphones that pair over LE and Classic |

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
