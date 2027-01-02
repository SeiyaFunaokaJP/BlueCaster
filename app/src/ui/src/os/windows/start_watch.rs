//! Notices a start that hangs before the first window (issue #1315: the
//! process stayed in Task Manager with no window and no error). A Windows
//! call made there, into DirectWrite, DirectX or the display driver, can
//! block without an error. The process then also holds the single instance,
//! so every later launch handed its arguments to it and ended.
//!
//! A thread waits for the start to finish. When it does not, the thread logs
//! the step, writes a report with every thread's stack (the crash reports'
//! folder), tells the user, and ends the process.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use ui_host::logging::{self, paths};
use ui_model::i18n;

/// A start takes well under a second; a slow disk or a first start after a
/// driver update takes longer
const LIMIT_SECS: u32 = 45;
/// The report may hang as well: the stuck thread can hold a lock it needs
const REPORT_LIMIT: Duration = Duration::from_secs(10);

/// The start under way
#[derive(Clone)]
pub struct StartWatch {
    done: Arc<AtomicBool>,
}

impl StartWatch {
    /// Watches from now until [`Self::done`]
    pub fn begin() -> StartWatch {
        let watch = StartWatch { done: Arc::new(AtomicBool::new(false)) };
        let done = watch.done.clone();
        let spawned = std::thread::Builder::new().name("start-watch".into()).spawn(move || {
            if !finishes(&done, LIMIT_SECS, Duration::from_secs(1)) {
                on_hang(&done);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("the start is not watched: {e}");
        }
        watch
    }

    /// The first window was asked for and the message loop is next
    pub fn done(&self) {
        self.done.store(true, Ordering::Release);
    }
}

/// Waits up to `ticks` times `tick` for `done`. Counted in ticks, not by the
/// clock: time the PC sleeps does not count.
fn finishes(done: &AtomicBool, ticks: u32, tick: Duration) -> bool {
    for _ in 0..ticks {
        if done.load(Ordering::Acquire) {
            return true;
        }
        std::thread::sleep(tick);
    }
    done.load(Ordering::Acquire)
}

fn on_hang(done: &AtomicBool) {
    tracing::error!("the window did not open within {LIMIT_SECS} s: the start hangs");
    let (tx, rx) = mpsc::channel();
    let reporter = std::thread::Builder::new().name("start-report".into()).spawn(move || {
        let _ = tx.send(logging::write_report("the start hangs: no window yet"));
    });
    match reporter.ok().and_then(|_| rx.recv_timeout(REPORT_LIMIT).ok()).flatten() {
        Some(p) => tracing::error!("report written: {}", p.file_name().unwrap_or_default().display()),
        None => tracing::error!("no report written"),
    }
    // The core has not sent the settings yet: the language is read here
    let config = paths::user_config_dir();
    if let Some(code) = language(&paths::settings_file(&config)) {
        i18n::set_language(&code);
    }
    let folder = paths::log_dir(&config).display().to_string();
    win_sys::message_box::error("BlueCaster", &i18n::tf("ui.window_stuck", &[folder.into()]));
    // It came up after all while the message showed
    if done.load(Ordering::Acquire) {
        tracing::info!("the window opened late");
        return;
    }
    tracing::error!("ending the process, so that the next start is a new one");
    // For the log's writer thread
    std::thread::sleep(Duration::from_millis(300));
    win_sys::process::end_now(1);
}

/// The language in the settings file
fn language(settings: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(settings).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(v.get("language")?.as_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_finishes_is_not_a_hang() {
        let done = Arc::new(AtomicBool::new(false));
        let later = done.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            later.store(true, Ordering::Release);
        });
        assert!(finishes(&done, 1000, Duration::from_millis(10)));
        t.join().unwrap();
    }

    #[test]
    fn a_start_that_never_finishes_is_one() {
        assert!(!finishes(&AtomicBool::new(false), 3, Duration::from_millis(1)));
    }
}
