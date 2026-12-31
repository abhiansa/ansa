//! Watches the trigger key of a registered Windows shortcut until it is
//! released, so hold-to-talk can finish on key-up. `RegisterHotKey` only
//! reports presses; polling `GetAsyncKeyState` observes the physical key
//! without installing another hook.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::shortcut::ShortcutChord;

/// Polls a shortcut's trigger key until it comes up, then invokes `on_release`.
/// Dropping the watcher stops it without invoking the callback.
pub struct ShortcutReleaseWatcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ShortcutReleaseWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShortcutReleaseWatcher")
            .field("active", &self.thread.is_some())
            .finish()
    }
}

impl ShortcutReleaseWatcher {
    /// Starts watching `chord`. The callback runs on the watcher thread once,
    /// when the trigger key is observed up.
    pub fn spawn(chord: ShortcutChord, on_release: impl FnOnce() + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let virtual_key = chord.win32_virtual_key() as i32;
        let thread = thread::Builder::new()
            .name("ansa-hotkey-release".into())
            .spawn(move || {
                let mut on_release = Some(on_release);
                while !worker_stop.load(Ordering::Acquire) {
                    // SAFETY: GetAsyncKeyState is a read-only global key query
                    // with no pointer arguments.
                    let state = unsafe { GetAsyncKeyState(virtual_key) };
                    let down = (state as u16 & 0x8000) != 0;
                    if !down {
                        if let Some(callback) = on_release.take() {
                            callback();
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(8));
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for ShortcutReleaseWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
