use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;

use crate::process::Priority;

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

/// Kills the process groups it was told of once its input ends, however the
/// test runner ended. In a group of its own, so Ctrl+C does not end it too
const REAPER: &str = r#"
groups=" "
while read -r change group; do
    case $change in
        +) groups="$groups$group " ;;
        -) groups="${groups%% $group *} ${groups#* $group }" ;;
    esac
done
for group in $groups; do kill -KILL -- "-$group" 2>/dev/null; done
"#;

unsafe extern "C" {
    #[link_name = "kill"]
    fn send_signal(process: i32, signal: i32) -> i32;
}

fn signal(process: i32, signal: i32) -> io::Result<()> {
    // SAFETY: takes no pointer
    if unsafe { send_signal(process, signal) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The processes of a case, with those they start themselves: a process
/// group for each program
pub struct Group {
    groups: Mutex<Vec<i32>>,
    reaper: Mutex<(Child, ChildStdin)>,
}

impl Group {
    pub fn new() -> io::Result<Group> {
        let mut reaper = Command::new("/bin/sh")
            .args(["-c", REAPER])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let told = reaper.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Group { groups: Mutex::default(), reaper: Mutex::new((reaper, told)) })
    }

    pub fn spawn(&self, command: &mut Command, _: Priority) -> io::Result<Child> {
        let child = command.process_group(0).spawn()?;
        let id = child.id() as i32;
        self.tell('+', id);
        self.groups.lock().unwrap_or_else(|e| e.into_inner()).push(id);
        Ok(child)
    }

    fn tell(&self, change: char, group: i32) {
        let mut reaper = self.reaper.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(reaper.1, "{change} {group}");
    }

    /// What still runs of the group. A group that is gone is forgotten: its
    /// number may be given out again
    pub fn left(&self) -> Vec<String> {
        let mut groups = self.groups.lock().unwrap_or_else(|e| e.into_inner());
        groups.retain(|&g| {
            let alive = signal(-g, 0).is_ok();
            if !alive {
                self.tell('-', g);
            }
            alive
        });
        groups.iter().flat_map(|&g| members(g)).collect()
    }

    pub fn kill_all(&self) {
        for g in self.groups.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let _ = signal(-g, SIGKILL);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill_all();
        // The reaper's input stays open until the fields go: end it here
        let reaper = self.reaper.get_mut().unwrap_or_else(|e| e.into_inner());
        let _ = reaper.0.kill();
        let _ = reaper.0.wait();
    }
}

/// The processes of a group by name, from /proc; the group's number where
/// there is no /proc (macOS)
fn members(group: i32) -> Vec<String> {
    let Ok(processes) = std::fs::read_dir("/proc") else { return vec![format!("process group {group}")] };
    processes
        .flatten()
        .filter_map(|entry| {
            let id: u32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // "id (name) state parent group ...": the name may hold anything
            let (head, tail) = stat.rsplit_once(") ")?;
            let mut fields = tail.split(' ');
            let ended = fields.next() == Some("Z");
            let of: i32 = fields.nth(1)?.parse().ok()?;
            let name = head.split_once('(')?.1;
            (of == group && !ended).then(|| format!("{name} (process {id})"))
        })
        .collect()
}

/// Ends a process by its number
pub fn kill(id: u32) -> io::Result<()> {
    signal(id as i32, SIGTERM)
}

/// Asks a program to end
pub fn terminate(child: &mut Child) {
    let _ = signal(child.id() as i32, SIGTERM);
}

/// A file of the pairing folder; empty if there is none
pub fn read_secret(path: &Path) -> Result<Vec<u8>, String> {
    Ok(std::fs::read(path).unwrap_or_default())
}

/// The core's Unix domain socket
pub struct Connection(UnixStream);

impl Connection {
    /// `folder`: the core's XDG_RUNTIME_DIR
    pub fn open(instance: &str, folder: &Path) -> io::Result<Connection> {
        let stream = UnixStream::connect(folder.join("bluecaster").join(format!("core-{instance}.sock")))?;
        Ok(Connection(stream))
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.set_nonblocking(false)?;
        self.0.write_all(bytes)
    }

    /// What has arrived, maybe nothing
    pub fn read_waiting(&mut self) -> io::Result<Vec<u8>> {
        self.0.set_nonblocking(true)?;
        let mut bytes = vec![0; 65536];
        match self.0.read(&mut bytes) {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => {
                bytes.truncate(count);
                Ok(bytes)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
}
