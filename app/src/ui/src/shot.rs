//! Pictures of the demo screens without a window on the screen, for looking
//! at a layout change from a script: `BLUECASTER_UI_SHOT=<path>` with the
//! demo core (`BLUECASTER_UI_DEMO`, see demo.rs) draws the screen into
//! `<path>.png`, describes it in `<path>.json` and exits. The window is
//! made but never shown, so it takes no focus and no input of the user's.
//!
//! Only in builds with the `ui-shot` feature (`cargo build -p bluecaster-ui
//! --features ui-shot`); a release build has none of this. Only with the
//! demo core: a picture never shows a real core's state.
//!
//! A build with the `dev-tools` feature lifts that for the developer's own
//! PC: without `BLUECASTER_UI_DEMO` the picture is of the running core's
//! screens (the one `BLUECASTER_INSTANCE` names, as for the window), and
//! the steps press the real controls: they connect, forget a device or
//! change a setting as a click of the user's would. Every request the
//! window sent goes to `<path>.calls.jsonl`, one JSON object per line.
//! Before the first request that can change what the core keeps, the
//! core's settings folder is copied beside itself (`<folder>.shot-backup-
//! <time>`, without the logs; the newest five stay), and the copy's path is
//! a line of that file. Without the copy the request is refused. To go
//! back: quit the core and put the copy in the folder's place. The
//! names of devices nearby are text other people chose: a script that reads
//! the JSON treats them as data.
//!
//! `BLUECASTER_UI_SHOT_STEPS=<file.json>` runs steps before the picture, an
//! array of:
//!
//! - `{"click": {"id": "eq-add"}}` or `{"click": {"label": "Save"}}`; with
//!   several matches, `"index"` picks one (0 is the first)
//! - `{"click_at": {"x": 120, "y": 48}}` (logical pixels in the window)
//! - `{"scroll": {"x": 400, "y": 300, "lines": -3}}` (negative: down)
//! - `{"key": "tab"}`, `{"text": "abc"}` at the focus
//! - `{"wait_ms": 500}`
//!
//! The pointer and the keys reach the window directly; the mouse and the
//! keyboard are not used.
//!
//! The JSON lists the controls the component library knows of, in logical
//! pixels: `window` (size and scale), `elements` (path of ids, role, label,
//! value, bounds, visible) and `issues`, the visible controls that reach
//! past the window's left or right edge. Plain text is not listed: only the
//! picture shows a text that is cut off. A failure is `{"error": "..."}`
//! and exit code 1.
//!
//! `BLUECASTER_UI_SIZE` may be larger than the screen. The scale is the
//! monitor's and cannot be chosen.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    App, AsyncApp, Bounds, InputEvent as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollDelta, ScrollEvent, Window, point, px,
};
use serde::Deserialize;
#[cfg(feature = "dev-tools")]
use std::sync::Arc;

#[cfg(feature = "dev-tools")]
use crate::core::Transport;
use serde_json::{Value, json};

/// The screen's first frames: icons and fonts load after the window opens
const SETTLE: Duration = Duration::from_millis(600);
/// After a step: what it started (a request, a dialog opening) has finished
const STEP_SETTLE: Duration = Duration::from_millis(250);

/// How long a real core may take to connect and send its state
const CONNECT_POLL: Duration = Duration::from_millis(100);
const CONNECT_TRIES: u32 = 150;

static FAILED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Step {
    Click(Target),
    ClickAt { x: f32, y: f32 },
    Scroll { x: f32, y: f32, lines: f32 },
    Key(String),
    Text(String),
    WaitMs(u64),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    id: Option<String>,
    label: Option<String>,
    #[serde(default)]
    index: usize,
}

/// Where the picture goes, without its extension
fn out() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("BLUECASTER_UI_SHOT")?);
    Some(if path.extension().is_some_and(|e| e == "png" || e == "json") { path.with_extension("") } else { path })
}

pub fn wanted() -> bool {
    out().is_some()
}

/// 1 when the picture was not taken
pub fn exit_code() -> i32 {
    i32::from(FAILED.load(Ordering::Relaxed))
}

/// Takes the picture of the windows open now, after the steps, then quits
pub fn start(cx: &mut App) {
    let Some(out) = out() else { return };
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(error) = run(&out, cx).await {
            tracing::error!("[shot] {error}");
            eprintln!("ui-shot: {error}");
            let _ = std::fs::write(out.with_extension("json"), json!({ "error": error }).to_string());
            FAILED.store(true, Ordering::Relaxed);
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

async fn run(out: &Path, cx: &mut AsyncApp) -> Result<(), String> {
    let steps = read_steps()?;
    wait_for_state(cx).await?;
    pause(SETTLE, cx).await;
    for (n, step) in steps.iter().enumerate() {
        if let Step::WaitMs(ms) = step {
            pause(Duration::from_millis(*ms), cx).await;
            continue;
        }
        cx.update(|cx| on_front(cx, |window, cx| apply(step, window, cx)))
            .map_err(|e| format!("step {} ({step:?}): {e}", n + 1))?;
        pause(STEP_SETTLE, cx).await;
    }
    cx.update(|cx| capture(out, cx))
}

/// The core's state has arrived: at once from the demo core, after the
/// connection from a real one
async fn wait_for_state(cx: &mut AsyncApp) -> Result<(), String> {
    for _ in 0..CONNECT_TRIES {
        let folder = cx.update(|cx| crate::app::core(cx).read(cx).snap().map(|s| s.config_dir.clone()));
        if let Some(folder) = folder {
            #[cfg(feature = "dev-tools")]
            if !folder.is_empty() {
                let _ = SETTINGS_FOLDER.set(PathBuf::from(folder));
            }
            let _ = folder;
            return Ok(());
        }
        pause(CONNECT_POLL, cx).await;
    }
    Err("the core did not send its state within 15 s".into())
}

/// A real core's connection that also writes every request of the window
/// to `<path>.calls.jsonl` (an empty file when it sent none)
#[cfg(feature = "dev-tools")]
pub fn recorded(inner: Arc<dyn Transport>) -> Arc<dyn Transport> {
    let Some(out) = out() else { return inner };
    let path = out.with_extension("calls.jsonl");
    match std::fs::File::create(&path) {
        Ok(file) => Arc::new(Recorded { inner, file: std::sync::Mutex::new(file), backed_up: AtomicBool::new(false) }),
        Err(e) => {
            // No record, no requests: the steps would act unseen
            eprintln!("ui-shot: {} was not written: {e}", path.display());
            std::process::exit(2);
        }
    }
}

#[cfg(feature = "dev-tools")]
struct Recorded {
    inner: Arc<dyn Transport>,
    file: std::sync::Mutex<std::fs::File>,
    /// The settings folder was copied for this run
    backed_up: AtomicBool,
}

/// The requests that change nothing the core keeps. Every other one, also
/// one this list does not know yet, gets the settings folder copied first.
#[cfg(feature = "dev-tools")]
const READS_ONLY: &[&str] = &[
    "state.snapshot",
    "diag.subscribe",
    "diag.recent_logs",
    "diag.info",
    "diag.flow",
    "adapter.list",
    "adapter.windows_devices",
    "adapter.firmware_files",
    "audio.devices",
    "audio.input_devices",
    "audio.apps",
    "audio.mixer",
    "auracast.mix",
    "tws.mix",
    "receiver.status",
    "sink.status",
    "hid.status",
];

/// How many copies of the settings folder stay
#[cfg(feature = "dev-tools")]
const BACKUPS_KEPT: usize = 5;

/// The core's settings folder, as its state names it (set once the state
/// has arrived, before any step runs)
#[cfg(feature = "dev-tools")]
static SETTINGS_FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Copies the core's settings folder beside itself, without the logs, and
/// removes the oldest copies over [`BACKUPS_KEPT`] -> the copy's path
#[cfg(feature = "dev-tools")]
fn back_up() -> Result<PathBuf, String> {
    use ui_host::logging::paths;
    let folder = SETTINGS_FOLDER.get().ok_or("the core's settings folder is not known yet")?;
    let name = folder.file_name().ok_or("the settings folder has no name")?.to_string_lossy().into_owned();
    let parent = folder.parent().ok_or("the settings folder has no parent")?;
    let prefix = format!("{name}.shot-backup-");
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let copy = parent.join(format!("{prefix}{seconds:012}"));
    paths::copy_dir(folder, &copy, &|entry| entry != "logs")
        .map_err(|e| format!("{} was not copied: {e}", folder.display()))?;
    // The names sort by time
    let mut copies: Vec<PathBuf> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
        .collect();
    copies.sort();
    for old in copies.iter().rev().skip(BACKUPS_KEPT) {
        let _ = std::fs::remove_dir_all(old);
    }
    Ok(copy)
}

#[cfg(feature = "dev-tools")]
impl Recorded {
    fn record(&self, line: Value) {
        use std::io::Write as _;
        if let Ok(mut file) = self.file.lock() {
            let _ = writeln!(file, "{line}");
        }
    }
}

#[cfg(feature = "dev-tools")]
impl Transport for Recorded {
    fn status(&self) -> crate::core::ConnStatus {
        self.inner.status()
    }

    fn call(
        &self,
        method: String,
        params: Option<Value>,
    ) -> tokio::sync::oneshot::Receiver<Result<Value, ipc::ErrorInfo>> {
        if !READS_ONLY.contains(&method.as_str()) && !self.backed_up.load(Ordering::Relaxed) {
            match back_up() {
                Ok(copy) => {
                    self.backed_up.store(true, Ordering::Relaxed);
                    self.record(json!({ "backup": copy }));
                }
                Err(reason) => {
                    // No copy, no change
                    self.record(json!({ "refused": method, "params": params, "reason": reason }));
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = tx.send(Err(ipc::ErrorInfo { code: "shot.no_backup".into(), message: ipc::Msg::new("") }));
                    return rx;
                }
            }
        }
        self.record(json!({ "method": method, "params": params }));
        self.inner.call(method, params)
    }
}

async fn pause(time: Duration, cx: &mut AsyncApp) {
    cx.background_executor().timer(time).await;
}

fn read_steps() -> Result<Vec<Step>, String> {
    let Some(path) = std::env::var_os("BLUECASTER_UI_SHOT_STEPS") else { return Ok(Vec::new()) };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("the steps do not open: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("the steps: {e}"))
}

/// Runs `f` on the window opened last (a dialog is part of its window)
fn on_front<R>(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) -> Result<R, String>) -> Result<R, String> {
    let handle = cx.windows().into_iter().next_back().ok_or("no window is open")?;
    handle.update(cx, |_, window, cx| f(window, cx)).map_err(|e| e.to_string())?
}

fn apply(step: &Step, window: &mut Window, cx: &mut App) -> Result<(), String> {
    // The targets come from the last frame: one with the latest state
    window.render_frame(cx);
    match step {
        Step::Click(target) => {
            let at = find(target, window)?.bounds().center();
            click_at(window, at, cx);
        }
        Step::ClickAt { x, y } => click_at(window, point(px(*x), px(*y)), cx),
        Step::Scroll { x, y, lines } => {
            let position = point(px(*x), px(*y));
            move_to(window, position, cx);
            let modifiers = window.modifiers();
            let delta = ScrollDelta::Lines(point(0., *lines));
            window.dispatch_event(
                ScrollEvent { position, delta, modifiers, ..Default::default() }.to_platform_input(),
                cx,
            );
        }
        Step::Key(key) => window.press(key, cx),
        Step::Text(text) => window.input(text, cx),
        Step::WaitMs(_) => {}
    }
    window.render_frame(cx);
    Ok(())
}

fn find(target: &Target, window: &Window) -> Result<ElementSnapshot, String> {
    let mut matches: Vec<_> = window
        .elements()
        .into_iter()
        .filter(|e| match (&target.id, &target.label) {
            (Some(id), _) => e.path().last().is_some_and(|last| last.to_string() == *id),
            (None, Some(label)) => e.label() == Some(label.as_str()),
            (None, None) => false,
        })
        .collect();
    let count = matches.len();
    if target.index >= count {
        return Err(format!("{count} matches, none with index {}", target.index));
    }
    Ok(matches.swap_remove(target.index))
}

fn move_to(window: &mut Window, position: gpui_kit::Point<Pixels>, cx: &mut App) {
    let modifiers = window.modifiers();
    window.dispatch_event(MouseMoveEvent { position, pressed_button: None, modifiers }.to_platform_input(), cx);
    window.render_frame(cx);
}

fn click_at(window: &mut Window, position: gpui_kit::Point<Pixels>, cx: &mut App) {
    move_to(window, position, cx);
    let (button, modifiers) = (MouseButton::Left, window.modifiers());
    let down = MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false };
    window.dispatch_event(down.to_platform_input(), cx);
    window.render_frame(cx);
    let up = MouseUpEvent { button, position, modifiers, click_count: 1 };
    window.dispatch_event(up.to_platform_input(), cx);
}

/// Every open window: the first into `<out>.png` and `<out>.json`, the
/// others with "-2", "-3" after the name
fn capture(out: &Path, cx: &mut App) -> Result<(), String> {
    let windows = cx.windows();
    if windows.is_empty() {
        return Err("no window is open".into());
    }
    for (n, handle) in windows.into_iter().enumerate() {
        let base = match n {
            0 => out.to_path_buf(),
            n => {
                let mut name = out.file_name().unwrap_or_default().to_os_string();
                name.push(format!("-{}", n + 1));
                out.with_file_name(name)
            }
        };
        handle.update(cx, |_, window, cx| capture_window(&base, window, cx)).map_err(|e| e.to_string())??;
    }
    Ok(())
}

fn capture_window(base: &Path, window: &mut Window, cx: &mut App) -> Result<(), String> {
    window.render_frame(cx);
    let image = window.render_to_image().map_err(|e| format!("the window was not drawn: {e:#}"))?;
    let png = base.with_extension("png");
    image.save(&png).map_err(|e| format!("{} was not written: {e}", png.display()))?;
    let json = base.with_extension("json");
    std::fs::write(&json, format!("{:#}\n", describe(window)))
        .map_err(|e| format!("{} was not written: {e}", json.display()))
}

/// Logical pixels to one decimal: x, y, width, height
fn rect(b: Bounds<Pixels>) -> Value {
    let r = |v: Pixels| (f64::from(f32::from(v)) * 10.).round() / 10.;
    json!([r(b.origin.x), r(b.origin.y), r(b.size.width), r(b.size.height)])
}

fn path(ids: &[gpui_kit::ElementId]) -> String {
    ids.iter().map(ToString::to_string).collect::<Vec<_>>().join("/")
}

fn describe(window: &Window) -> Value {
    let viewport = window.viewport_size();
    let elements: Vec<Value> = window
        .elements()
        .iter()
        .map(|e| {
            let mut v = json!({ "path": path(e.path()), "bounds": rect(e.bounds()), "visible": e.visible() });
            let mut set = |key: &str, value: Option<Value>| {
                if let Some(value) = value {
                    v[key] = value;
                }
            };
            set("role", e.role().map(|r| json!(format!("{r:?}"))));
            set("label", e.label().map(Value::from));
            set("value", e.value().map(Value::from));
            set("description", e.description().map(Value::from));
            set("placeholder", e.placeholder().map(Value::from));
            set("checked", e.checked().map(Value::from));
            set("selected", e.selected().map(Value::from));
            set("expanded", e.expanded().map(Value::from));
            set("disabled", e.disabled().filter(|d| *d).map(Value::from));
            set("focused", e.focused().filter(|f| *f).map(Value::from));
            v
        })
        .collect();
    let past_edge = |b: Bounds<Pixels>| b.left() < px(-0.5) || b.right() > viewport.width + px(0.5);
    let issues: Vec<Value> = window
        .elements()
        .iter()
        .filter(|e| e.visible() && past_edge(e.bounds()))
        .map(|e| json!({ "kind": "past_window_edge", "path": path(e.path()), "bounds": rect(e.bounds()) }))
        .collect();
    json!({
        "window": {
            "width": f32::from(viewport.width),
            "height": f32::from(viewport.height),
            "scale": window.scale_factor(),
        },
        "issues": issues,
        "elements": elements,
    })
}
