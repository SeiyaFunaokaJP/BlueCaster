//! Emulated LE Audio headphones, or one earbud, on a virtual adapter of
//! `bluecaster-emu`. What they do is in `headset.rs` and `ascs.rs`;
//! docs/emu-test-dev.md says how they are used.

#![forbid(unsafe_code)]

mod ascs;
mod headset;
mod microphone;
mod roles;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use bluecaster_emu_host::capture::Capture;
use bluecaster_emu_host::keys::KeyStore;
use bluecaster_emu_host::runtime::Runtime;
use bluecaster_emu_host::{Host, KeyRefusal, transport};

use ascs::Refused;
use headset::{Description, Headset, Later};
use microphone::{HZ_16000, HZ_32000};
use roles::Gaming;

const USAGE: &str = "\
bluecaster-emu-le-headset --transport tcp:HOST:PORT [options]

  --transport tcp:HOST:PORT  a virtual adapter of bluecaster-emu
  --name NAME                (default: BlueCaster LE)
  --locations N              1: front left, 2: front right, 3: both, 0: none, for mono (default: 3)
  --endpoints N              how many streams it takes (default: 2)
  --channels N[,N]           how many channels a stream may have (default: 1,2)
  --game-codec               lists the codec of Game Mode, too
  --microphone HZ[,HZ]       has a microphone, which sends a tone: 16000, 32000
  --tmap-role BITS           what it is for (default: 0x0008, it plays media)
  --gmap-role BITS           ... in games
  --game-features BITS       what it can do as a game terminal, with --gmap-role
  --read-roles               asks the client what it is for
  --privacy                  advertises with private addresses, a new one after each link
  --targeted                 asks known devices to connect
  --contexts BITS            what it takes audio for (default: 0x000f)
  --contexts-after SECONDS   takes no audio until this long after the first connection
  --refuse-enable WHICH      all, game or short-frames: these streams cannot be enabled
  --release-waits            a released stream stays until its isochronous stream is gone
  --drop-link-after SECONDS  ends the first link after this long
  --reencryption HOW         what happens when the second link is encrypted: no-key or ends-link
  --battery LEVEL            has a battery, in percent
  --battery-change SECONDS:LEVEL
                             the level changes this long after the first connection
  --capture FILE             writes its HCI traffic to a .pklg file, including addresses and keys
  --capture-after-links N    leaves out the first N links

Prints READY and its address once it can be connected to, then one line per event.";

struct Args {
    transport: String,
    description: Description,
    capture: Option<PathBuf>,
    capture_after_links: u32,
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{text}: not a number it takes"))
}

/// Bits in hexadecimal, with 0x
fn bits(text: &str) -> Result<u16, String> {
    let digits = text.strip_prefix("0x").and_then(|digits| u16::from_str_radix(digits, 16).ok());
    digits.ok_or_else(|| format!("{text}: expected 0x and hexadecimal digits"))
}

fn byte(text: &str) -> Result<u8, String> {
    bits(text)?.try_into().map_err(|_| format!("{text}: more than 8 bits"))
}

fn seconds(text: &str) -> Result<Duration, String> {
    Duration::try_from_secs_f64(number(text)?).map_err(|e| format!("{text}: {e}"))
}

fn percent(text: &str) -> Result<u8, String> {
    number(text).ok().filter(|level| *level <= 100).ok_or_else(|| format!("{text}: expected 0 to 100"))
}

/// None: the usage was asked for
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut transport = None;
    let (mut capture, mut capture_after_links) = (None, 0);
    let mut d = Description::default();
    let mut features = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg}: a value is missing"));
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--transport" => {
                let given = value()?;
                let address = given.strip_prefix("tcp:");
                transport = Some(address.ok_or_else(|| format!("{given}: expected tcp:HOST:PORT"))?.to_string());
            }
            "--name" => d.name = value()?,
            "--locations" => d.locations = number(&value()?)?,
            "--endpoints" => d.endpoints = number(&value()?)?,
            "--channels" => {
                d.channel_counts = value()?.split(',').map(number).collect::<Result<_, _>>()?;
                if d.channel_counts.iter().any(|n| !(1..=8).contains(n)) {
                    return Err("--channels: expected 1 to 8".into());
                }
            }
            "--game-codec" => d.game_codec = true,
            "--microphone" => {
                let rate = |hz: &str| match hz {
                    "16000" => Ok(HZ_16000),
                    "32000" => Ok(HZ_32000),
                    _ => Err(format!("{hz}: expected 16000 or 32000")),
                };
                d.microphone = value()?.split(',').map(rate).collect::<Result<_, _>>()?;
            }
            "--tmap-role" => d.tmap_role = bits(&value()?)?,
            "--gmap-role" => d.gaming = Some(Gaming { role: byte(&value()?)?, features: 0 }),
            "--game-features" => features = Some(byte(&value()?)?),
            "--read-roles" => d.reads_roles = true,
            "--contexts" => d.contexts = bits(&value()?)?,
            "--privacy" => d.privacy = true,
            "--targeted" => d.targeted = true,
            "--contexts-after" => d.contexts_after = Some(seconds(&value()?)?),
            "--refuse-enable" => {
                d.refused = Some(match value()?.as_str() {
                    "all" => Refused::All,
                    "game" => Refused::Game,
                    "short-frames" => Refused::ShortFrames,
                    other => return Err(format!("{other}: expected all, game or short-frames")),
                });
            }
            "--release-waits" => d.release_waits = true,
            "--drop-link-after" => d.drops_after = Some(seconds(&value()?)?),
            "--reencryption" => {
                d.reencryption = Some(match value()?.as_str() {
                    "no-key" => KeyRefusal::NoKey,
                    "ends-link" => KeyRefusal::EndsLink,
                    other => return Err(format!("{other}: expected no-key or ends-link")),
                });
            }
            "--battery" => d.battery = Some(percent(&value()?)?),
            "--battery-change" => {
                let given = value()?;
                let (after, level) = given.split_once(':').ok_or("--battery-change: expected SECONDS:LEVEL")?;
                d.battery_change = Some((seconds(after)?, percent(level)?));
            }
            "--capture" => capture = Some(value()?.into()),
            "--capture-after-links" => capture_after_links = number(&value()?)?,
            _ => return Err(format!("{arg}: unknown argument")),
        }
    }
    if let Some(features) = features {
        d.gaming.as_mut().ok_or("--game-features needs --gmap-role")?.features = features;
    }
    let transport = transport.ok_or("no --transport given")?;
    Ok(Some(Args { transport, description: d, capture, capture_after_links }))
}

fn run(args: Args) -> Result<(), String> {
    let create = |path: &PathBuf| Capture::create(path).map_err(|e| format!("{}: {e}", path.display()));
    let capture = args.capture.as_ref().map(create).transpose()?;
    let capture = capture.map(|c| c.after_links(args.capture_after_links));
    let link = transport::tcp(&args.transport).map_err(|e| format!("{}: {e}", args.transport))?;
    let host = Host::new(args.description.config(), KeyStore::in_memory());
    let (sender, put_off) = channel();
    let name = args.description.name.clone();
    let runtime = Runtime::start(link, host, Headset::new(args.description, sender), capture)?;
    let address = runtime.with(Headset::turn_on);
    println!("READY tcp:{} address={address}", args.transport);
    // Its threads do the rest, until it is stopped. This one does what is due
    let mut due: Vec<(Instant, Later)> = Vec::new();
    loop {
        due.sort_by_key(|(at, _)| *at);
        let wait = due.first().map_or(Duration::MAX, |(at, _)| at.saturating_duration_since(Instant::now()));
        match put_off.recv_timeout(wait) {
            Ok((after, what)) => due.push((Instant::now() + after, what)),
            Err(RecvTimeoutError::Timeout) => {
                let (_, what) = due.remove(0);
                match what {
                    Later::ReadRoles(link) => {
                        let (runtime, name) = (runtime.clone(), name.clone());
                        std::thread::spawn(move || match roles::read(&runtime, link) {
                            Ok(lines) => lines.iter().for_each(|line| println!("{name}: {line}")),
                            Err(e) => println!("{name}: problem: reading the roles of the client: {e}"),
                        });
                    }
                    what => runtime.with(|headset, host| headset.act(host, what)),
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                runtime.end_capture();
                return Ok(());
            }
        }
    }
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let Err(e) = run(args) else { return ExitCode::SUCCESS };
    eprintln!("{e}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_read() {
        let of = |text: &str| parse(text.split_whitespace().map(str::to_owned));
        let args =
            of("--transport tcp:x --locations 1 --endpoints 1 --channels 1 --battery-change 4:55 --refuse-enable game");
        let Args { transport, description: d, .. } = args.unwrap().unwrap();
        assert_eq!((transport.as_str(), d.locations, d.endpoints, d.channel_counts), ("x", 1, 1, vec![1]));
        assert_eq!((d.battery_change, d.refused), (Some((Duration::from_secs(4), 55)), Some(Refused::Game)));
        let games =
            "--transport tcp:x --gmap-role 0x02 --game-features 0x3C --microphone 16000,32000 --contexts 0x0006";
        let Args { description: d, .. } = of(games).unwrap().unwrap();
        assert_eq!((d.gaming, d.contexts), (Some(Gaming { role: 2, features: 0x3C }), 6));
        assert_eq!(d.microphone, [HZ_16000, HZ_32000]);
        assert!(of("--help").unwrap().is_none());
        for wrong in [
            "",
            "--transport usb:0",
            "--transport tcp:x --channels 0",
            "--transport tcp:x --contexts-after -1",
            "--transport tcp:x --battery 101",
            "--transport tcp:x --microphone 48000",
            "--transport tcp:x --contexts 6",
            "--transport tcp:x --gmap-role 0x100",
            "--transport tcp:x --game-features 0x3C",
            "--transport tcp:x --reencryption never",
        ] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }
}
