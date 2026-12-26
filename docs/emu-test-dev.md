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
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-le-headset -p bluecaster-emu-broadcast-sink -p bluecaster-emu-hearing-aid -p bluecaster-emu-peer -p bluecaster-emu-test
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
| `multi`, `sink` | `bluecaster-emu`, `bluecaster-emu-headset`, `bluecaster-emu-phone` and `bluecaster_decode`. `sink` also needs `bluecaster-emu-broadcast-sink`. |
| `voice` | `bluecaster-emu`, `bluecaster-emu-headset` and `bluecaster_decode`. The `-agent` cases need Windows. |
| `peer` | `bluecaster-emu`, `bluecaster-emu-peer`, and a debug build of `bluecaster-core` for most cases. The cases that stream audio, such as `share-audio`, also need `bluecaster-emu-headset`. |
| `hid` | `bluecaster-emu`, `bluecaster-emu-peer` and Windows. The two `-helper` cases need a debug build. |
| `le-audio` | `bluecaster-emu`, `bluecaster-emu-le-headset` and `bluecaster_decode`. The four `*-agent` cases need Windows. |
| `auracast` | `bluecaster-emu` and `bluecaster-emu-broadcast-sink` |
| `le-pairing` | `bluecaster-emu` and `bluecaster-emu-headset` |
| `asha` | `bluecaster-emu`, `bluecaster-emu-hearing-aid` and `bluecaster-emu-headset` |

None of the suites needs Python. Building `bluecaster-emu-headset` also builds
`bluecaster-emu-phone`. The runner looks for the other programs in its
own folder first, then in `target/release`.

To compare the results with the old Python devices, run the cases with
`--python-headset` or `--python-peer`. These options need the Python environment.
The suites `multi`, `sink` and `voice` always use the Rust devices. In a git worktree without `tools/emu/.venv`, set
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

On Windows, the emulated devices run at high priority, because a real device does
not slow down when the PC is busy. BlueCaster runs at normal priority.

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

### Their microphone

With `"hands_free": { "codec": "msbc" }`, the headphones have a hands-free
service with CVSD and mSBC. The value `lc3_swb` adds LC3-SWB, and `cvsd` turns
off codec negotiation. Voice connections also require adapters with the
`--sco-buffers` option.

During a voice connection, the headphones send a 1.5 kHz tone. For mSBC and
LC3-SWB, that tone is a set of prepared frames in `src/voice_frames.rs`,
because the headphones have no voice codec. The headphones check the audio that
BlueCaster sends:

- With CVSD, 90% of the last 3 seconds must be the test tone.
- With mSBC and LC3-SWB, the frame headers must be in sequence. At most 2% may
  be wrong.

The headphones print the result every second in a line that starts with
`HFP rx:`.

## The emulated phone

`bluecaster-emu-phone` finds BlueCaster, pairs with it and plays audio to the
A2DP sink tool. The phone has no encoder. The runner first runs a case of the suite
`codecs` and takes the encoded audio from the headphones' recording. The phone
then sends the same packets at the stream's average pace. If the codec case fails, the
`sink` case fails too, and the result gives that reason.

## The emulated LE Audio headphones

`bluecaster-emu-le-headset` emulates a headset, one earbud or a mono headset.
Its options set what the device supports and which problems it simulates. To list
them, use `--help`. In the runner, `src/le_audio/devices.rs` translates the
arguments of `emu_le_audio_sink.py` into these options. Adapter problems, such as
a refused stream, are [faults](virtual-controller-dev.md#control-channel) that the runner installs
in the virtual controller.

With `--microphone`, the headphones send a 1 kHz tone back to BlueCaster. The
runner looks for the tone in the WAV file that BlueCaster writes. It also
compares the number of audio packets at each step.

With `--set`, the headphones belong to a coordinated set, like a pair of
earbuds. With `--volume`, they have a volume that BlueCaster and simulated buttons
can change.

With `--client`, the headphones use one of BlueCaster's own services, for
example to pause a media player or accept a call. The option takes a list of
steps, such as `read`, `subscribe` and `ask`. The headphones print the raw
values in hexadecimal. In the runner, `src/le_audio/scripts.rs` writes the steps
and decodes the values. `src/le_audio/services.rs` checks the values.

A case fails if BlueCaster sends audio data too late for its interval. Heavy
load on the PC can cause this. If a case fails only for this reason and
`--jobs` is 1, the runner retries it once.

A busy hard disk can also cause late audio data, because every program in a case
writes logs and captures. Put the `--out` folder on an SSD.

## The emulated Auracast receiver

`bluecaster-emu-broadcast-sink` listens to one Auracast broadcast. With
`--follow`, it picks the broadcast whose name ends with the given text. With
`--assisted`, it waits until an Auracast assistant tells it which broadcast and which streams to
play.

The receiver prints the broadcast's announcements and the amount of audio data
it received. `bluecaster_decode` cannot decode broadcasts yet, so the runner does not
check the test tone itself. Instead, the receiver prints a checksum of one audio
packet from every stream. Streams that carry the same channel must have the
same checksum, and the left and right checksums must differ.

A case fails if BlueCaster sends audio data too late, as described above.

## Adding a case

Until the Python tests are gone, add each case of the suites `codecs`, `link`,
`scan`, `multi`, `sink` and `voice` to both programs. The Rust cases are in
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
| Other `--sink` cases | 32 | 32, suite `sink` | `bluecaster-emu-phone`, `bluecaster-emu-headset` and `bluecaster-emu-broadcast-sink`, no Python |
| `--peer` | 21 | 20, suite `peer` | `bluecaster-emu-peer` and `bluecaster-emu-headset`, no Python |
| `--le-audio` | 73 | 73, suite `le-audio` | `bluecaster-emu-le-headset`, no Python |
| `--link` | 40 | 40, suite `link` | `bluecaster-emu-headset`, no Python |
| `--hid` | 25 | 25, suite `hid` | `bluecaster-emu-peer`, no Python |
| `--auracast` | 16 | 16, suite `auracast` | `bluecaster-emu-broadcast-sink`, no Python |
| `--voice` | 13 | 13, suite `voice` | `bluecaster-emu-headset`, no Python |
| `--multi` | 13 | 13, suite `multi` | Two `bluecaster-emu-headset` and `bluecaster-emu-phone`, no Python |
| `--asha` | 7 | 7, suite `asha` | `bluecaster-emu-hearing-aid`, no Python |
| `--le-pairing` | 6 | 6, suite `le-pairing` | `bluecaster-emu-headset`, no Python |
| `--scan` | 3 | 3, suite `scan` | `bluecaster-emu-headset`, no Python |

The remaining case of `--peer`, `peer-unit`, runs the unit tests of the Python
peer. For the Rust peer, run
`cargo test -p bluecaster-emu-peer -p bluecaster-emu-host`. `peer-gamepad` exists
only in the runner.

### Python files to remove

The suites `peer` and `hid` cover everything that `run_test.py --peer` and
`run_test.py --hid` check, except `peer-unit`. CI no longer runs either option.

You can remove these now:

- `peer_scenario.py`. `bluecaster-emu-scenario` replaces it. Only a comment in
  `debug_peer.py` still mentions it.
- The code behind `--hid` in `run_test.py`: everything from `HID_ADDRESS` to
  `main_hid`, except `run_cli`, which `asha_tests.py` uses, and the
  `PASSKEY_LINE` that `run_cli` needs. `peer_tests.py` uses `parse_hid_line`, so remove the code behind `--peer` first or keep that function.
- The code behind `--peer` in `run_test.py`, and `peer_tests.py` except for
  `start_peer` and `HEADSET_ADDRESS`. `share_linux_test.py` imports these two, so
  move them there first. Then remove `peer_tests.py` completely.

When you remove `--hid` and `--peer`, also remove them from `building.md` and its
translations, `hid-host-dev.md`, `virtual-controller-dev.md` and `debug-peer.md`.

The suites `le-pairing` and `asha` replace the following code, so you can
remove it too:

- `asha_tests.py` and `g722.py`, with the option `--asha` in `run_test.py`
- `emu_asha.py`, with `--asha` and `--asha-out` in `emu_sink.py`
- The code behind `--le-pairing` in `run_test.py`

The suites `le-audio` and `auracast` replace the following code, so you can
remove it too:

- The code behind `--le-audio` and `--auracast` in `run_test.py`
- `emu_le_audio_sink.py` and `le_audio_tests/`. The two `relay-auracast` cases in
  `sink_tests.py` use both, so remove those cases first.
- `le_audio/`, except for `controller.py`, which `emu_hid_le.py`,
  `peer/device.py` and `lea_probe.py` import. Keep `__init__.py` as an empty file,
  because it currently imports the other files.
  `emu_sink.py` uses `bap.py` and `sink.py` for its LE Audio services, and
  `emu_asha.py` uses `sink.py`. Remove the code that uses them first.

Once the Python code for `le-pairing`, `asha`, `le-audio` and `auracast` is gone,
also remove `tests/python_le_tables.rs` in `bluecaster-emu-test`.

Keep these for now:

- `debug_peer.py` and all of `peer/*.py`. `share_linux_test.py` starts the Python peer
  and uses `peer/keys.py`. The option `--python-peer` and the
  [steps for a real adapter](debug-peer.md#using-a-real-adapter-or-a-second-pc) need them too.
- `emu_hid.py` and `emu_hid_le.py`. `peer/device.py` imports parts of both.
- `hid_reports.py`. `peer/keys.py` and the two files above import it.

Remove these files together once `share_linux_test.py` uses
`bluecaster-emu-peer`. `bluecaster-emu-peer` must also be able to open a real
adapter, unless nobody needs that. Remove the option `--python-peer` at the same
time. Keep `peer/scenarios/`, which the runner uses.

Once the suites `codecs`, `link`, `scan`, `multi`, `sink` and `voice` are green in CI,
remove `python_table.rs` and the following code, which nothing else uses:

- `multi_tests.py` and `emu_headset2.py`, with the options `--second-*` of
  `emu_sink.py`
- In `run_test.py`: the code behind `--link`, `--scan` and `--multi`. Keep
  `IpcClient`, which `hci_socket_test.py` uses.
- In `run_test.py`: the option `--voice` with `main_voice`, every voice case
  except `cvsd`, `msbc`, `lc3swb` and `msbc-reopen`, and the code that only
  those cases use: `start_voice_agent_killer`, `start_pc_link_sender`,
  `stop_pc_link_sender`, and the constants `VOICE_AGENT*`, `VOICE_MIC_GAIN`,
  `VOICE_CHOSEN`, `ROUNDTRIP_TOGGLE` and `PC_LINK_*`
- `sink_tests.py`, with the option `--sink` in `run_test.py`, and `emu_phone.py`, once
  `emu_le_audio_sink.py` is gone
- In `emu_sink.py`: the makers' control channels (`--huawei*`, `--oppo*`,
  `--vivo*`, `--sony*`, `--nothing*`, `--soundcore*`, `--earfun*`,
  `--airpods*`, `--tozo`, `--echo`), the buttons (`--avrcp-key*`), the phone
  (`--phone*`), `--ctkd*`, and the faults that only `link` uses. Once the code
  behind `--le-pairing` is gone, too: `--le-link-key`, `--le-ct2`,
  `--keeps-classic-key`, `--no-smp-br-edr` and `--le-audio-adv`

These Python files stay for now:

- `hfp_audio.py`, `voice_frames.py`, the options `--hfp` and
  `--link-policy-delay` of `emu_sink.py`, and `run_voice_case` in
  `run_test.py`: `usb_voice_test.py` runs four voice cases over a virtual USB
  adapter.
- `emu_sink.py` and the rest of `run_test.py`: `stack_smoke.py`,
  `share_linux_test.py`, `hci_socket_test.py`, `usb_voice_test.py` and
  `ui_smoke.py` need them. `stack_smoke.py` also uses
  `--check-link-key` and some of the faults: `--extra-seps`, `--ssp-host`,
  `--l2cap-after-encryption`, `--stray-reject`, `--delay-report`,
  `--opens-a2dp-during-sdp`, `--crossed-page` and
  `--leave-channel-unconfigured`.
- `run_test.py --codecs sbc-system-sound sbc-own-device`, which play audio
  through PipeWire on Linux

`sbc-system-sound` and `sbc-own-device` are listed but always skipped. They play
audio through PipeWire on Linux, which the runner does not support yet.

## Behavior kept from `run_test.py`

The checks and their limits are the same as in Python, with these exceptions:

- In the `b2b` cases, the receiver must decode every packet that was sent.
  Python accepts up to 5 missing packets.
- In the four `*-agent` cases, the runner accepts up to 1 second of
  silence at the start. Python accepts 0.3 seconds. The virtual controllers connect so
  quickly that the stream starts before the session agent is ready. For the same
  reason, `mic.wav` may lack audio that the headphones sent before the agent
  was ready.
- In the `mcp-*` cases, the headphones wait 1.5 seconds before they use the media
  player. Python waits 0.5 seconds. In two of these cases, the player runs in the
  session agent, which must be ready first.

In `msbc-reopen`, the headphones report about 8 more out-of-sequence frames
than the Python emulator does. With flow control, BTstack fills the
controller's 8 buffers with silence before the encoder starts. The check
ignores only the silence before the first voice connection. The limit is the
same as in Python.

These details are also the same:

- The `b2b` cases continue if the receiver never reports that it is ready.
- `airpods-other-vendor` and `airpods-developer-off` search for `(?m)^Buds:` as
  plain text, so that check can never fail.
- The `peer` cases always run one at a time.
- With a release build, a `peer` case that needs a debug build is skipped, or
  fails if you requested the case by name.
- A run passes even if every case is skipped.
