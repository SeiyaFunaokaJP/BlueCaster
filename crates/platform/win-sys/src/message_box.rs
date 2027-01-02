//! A plain Windows message box, for a failure the app's own windows cannot
//! show

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
use windows::core::HSTRING;

/// Shows an error with an OK button and waits until it is closed. It has no
/// owner window, so it works from any thread, also while the UI thread hangs.
pub fn error(title: &str, text: &str) {
    let (title, text) = (HSTRING::from(title), HSTRING::from(text));
    // SAFETY: NUL-terminated strings that outlive the call; no owner window
    unsafe { MessageBoxW(None, &text, &title, MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}
