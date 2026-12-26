//! The cases that use this Linux system's own Bluetooth: its driver, its
//! input devices, and its Bluetooth service. They need root, and take all of
//! that for themselves, so they run with `--system` only, best in a virtual
//! machine (`tools/emu/hci_socket_test.sh`, `share_linux_test.sh`).
//!
//! - `usb`: the virtual USB adapter that the kernel gets
//! - `voice`: the headset microphone over an adapter BlueCaster opens itself
//! - `hci`: an adapter used through the system's driver
//! - `share`: an adapter shared with the system; `input`: what the kernel's
//!   input devices report
//! - `ground`: BlueCaster as a user without rights

#[cfg(target_os = "linux")]
mod ground;
#[cfg(target_os = "linux")]
mod hci;
#[cfg(target_os = "linux")]
mod input;
#[cfg(target_os = "linux")]
mod share;
#[cfg(target_os = "linux")]
mod usb;
#[cfg(target_os = "linux")]
mod voice;

#[cfg(target_os = "linux")]
pub use linux::run;

use crate::voice::VoiceCase;

/// What of the helper program BlueCaster finds beside it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Helper {
    None,
    WithoutRights,
    /// With these capabilities, as `setcap` takes them
    With(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub enum SystemCase {
    Voice {
        call: VoiceCase,
        /// The system's driver has the adapter first
        driver: bool,
        /// Two in a row of every this many transfers to the system get lost
        lose: Option<u32>,
    },
    /// Two debug peers, one with a USB adapter, taken from the system's
    /// driver
    Peer,
    Hci(HciCase, Helper),
    Share(ShareCase, Helper),
}

/// BlueCaster uses an adapter through the system's driver
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HciCase {
    Stream,
    /// The controller is on already, and something turns it on again and
    /// again, as the system's Bluetooth service may
    PoweredOn,
    /// Another program has it
    Busy,
    /// Airplane mode
    Blocked,
    /// There is no controller of that name
    Missing,
    /// Unplugged for good: the core tries to reconnect, then gives up
    Unplug,
    /// Plugged in again after a few seconds: the stream goes on
    Replug,
    /// The core is killed: the system gets the controller back
    Killed,
    // From here on the core that keeps running, which finds the adapter and
    // the way to it by itself
    Resident,
    /// The first adapter is plugged in after the start
    ResidentLate,
    /// Another program has the controller at first
    ResidentTaken,
    /// The adapter has another name after a replug, and its old name another
    /// adapter
    ResidentRenumbered,
    /// The user may open the USB device: that way comes first
    ResidentDirect,
    /// Both ways work, and the setting takes the system's driver
    ResidentChosenWay,
    /// The helper lacks its rights
    NoCapability,
    NoHelper,
    ResidentNoCapability,
    ResidentNoHelper,
    /// The core finds an installed helper by itself
    Installed,
}

/// BlueCaster shares its adapter with the system
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareCase {
    /// The whole way: keyboard, broker, kernel, BlueZ, input devices
    Typing,
    /// The adapter is one the system runs, used through its driver...
    System,
    /// ...or opened directly
    Direct,
    /// A classic keyboard and mouse
    Classic,
    /// The LE keyboard is switched off and on again: BlueZ connects to it
    Reconnect,
    /// The core dies: the system's controller goes with it
    Killed,
    /// BlueZ does not run at first: the audio goes on
    NoService,
    /// The kernel has no virtual controllers
    NoNode,
    NoPermission,
    NoHelper,
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::time::Duration;

    use super::usb::{ID, Kind, PORT_FOLDER, UsbAdapter};
    use super::{SystemCase, hci, share, voice};
    use crate::os::is_root;
    use crate::peer::cases::push_over;
    use crate::process::{Command, wait_for};
    use crate::stage::{Outcome, Stage};

    /// The system's controllers
    pub const CONTROLLERS: &str = "/sys/class/bluetooth";

    pub fn run(stage: &Stage, case: SystemCase) -> Result<Outcome, String> {
        if !is_root() {
            return Err("the cases with --system need root".into());
        }
        match case {
            SystemCase::Voice { call, driver, lose } => {
                load(stage, &["vhci-hcd"])?;
                voice::run(stage, &call, driver, lose)
            }
            SystemCase::Peer => {
                load(stage, &["bluetooth", "btusb", "vhci-hcd"])?;
                peer(stage)
            }
            SystemCase::Hci(case, helper) => {
                load(stage, &["bluetooth", "btusb", "vhci-hcd"])?;
                hci::run(stage, case, helper)
            }
            SystemCase::Share(case, helper) => {
                load(stage, &["hci_vhci", "uhid", "hid_generic", "hidp", "btusb", "vhci_hcd"])?;
                share::run(stage, case, helper)
            }
        }
    }

    fn peer(stage: &Stage) -> Result<Outcome, String> {
        let mut adapter = None;
        let mut outcome = push_over(stage, 0, |port| {
            adapter = Some(UsbAdapter::plug_in(port, Kind::default())?);
            // The driver sets it up
            std::thread::sleep(Duration::from_secs(3));
            Ok(format!("usb:{ID}"))
        })?;
        let back = wait_for(Duration::from_secs(5), || (!controllers().is_empty()).then_some(()));
        if back.is_none() {
            outcome.failures.push("the system's driver did not get the adapter back".into());
        }
        Ok(outcome)
    }

    /// Loads kernel modules. One may be built in, or missing: then something
    /// else is, too, which the cases name
    fn load(stage: &Stage, modules: &[&str]) -> Result<(), String> {
        for module in modules {
            stage.programs.output(&Command::new("modprobe").args([module]))?;
        }
        let there = Path::new(PORT_FOLDER).join("attach").exists();
        if there { Ok(()) } else { Err("the kernel has no virtual USB port (module vhci-hcd)".into()) }
    }

    /// The names of the system's controllers ("hci0"), without their
    /// connections
    pub fn controllers() -> BTreeSet<String> {
        let entries = std::fs::read_dir(CONTROLLERS).into_iter().flatten().flatten();
        entries.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.contains(':')).collect()
    }

    /// The USB device file of a controller's adapter
    pub fn usb_node(controller: &str) -> Result<String, String> {
        let link = Path::new(CONTROLLERS).join(controller).join("device");
        let interface = link.canonicalize().map_err(|e| format!("{}: {e}", link.display()))?;
        let device = interface.parent().unwrap_or(&interface);
        let number = |file: &str| {
            crate::read_text(&device.join(file)).trim().parse::<u32>().map_err(|e| format!("{controller}, {file}: {e}"))
        };
        Ok(format!("/dev/bus/usb/{:03}/{:03}", number("busnum")?, number("devnum")?))
    }

    /// Lets everyone open an adapter, as a udev rule does
    pub fn give_access(controller: &str) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let node = usb_node(controller)?;
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o666)).map_err(|e| format!("{node}: {e}"))
    }
}

#[cfg(target_os = "linux")]
use linux::{CONTROLLERS, controllers, give_access};

#[cfg(not(target_os = "linux"))]
pub fn run(_: &crate::stage::Stage, _: SystemCase) -> Result<crate::stage::Outcome, String> {
    Err("needs Linux".into())
}
