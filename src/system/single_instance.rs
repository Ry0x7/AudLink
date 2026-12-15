//! Single-instance guard and zero-CPU window activation listener (Windows).
//!
//! Primary GUI launches hold a named Win32 mutex and block a listener thread on
//! a named auto-reset event (`WaitForMultipleObjects(..., INFINITE)`). Secondary
//! launches detect `ERROR_ALREADY_EXISTS`, signal the event to bring the running
//! tray/window instance to the foreground, and exit cleanly.

use tokio::sync::mpsc;

use crate::error::Result;

pub const DEFAULT_MUTEX_NAME: &str = r"Local\Audiorist.SingleInstance.v1";
pub const DEFAULT_EVENT_NAME: &str = r"Local\Audiorist.ActivateWindow.v1";

/// Result of attempting to claim the Audiorist GUI single-instance lock.
pub enum SingleInstanceStatus {
    /// This process is the primary instance; `activate_rx` fires whenever a
    /// secondary launch asks us to show and foreground the main window.
    Primary {
        guard: SingleInstanceGuard,
        activate_rx: mpsc::UnboundedReceiver<()>,
    },
    /// Another instance is already running and has been signaled to activate.
    SecondarySignaled,
}

/// Keeps the single-instance mutex and wake listener alive until dropped.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    _inner: imp::Guard,
    #[cfg(not(windows))]
    _tx: mpsc::UnboundedSender<()>,
}

impl SingleInstanceGuard {
    /// Claims the default Audiorist single-instance lock or wakes the existing instance.
    pub fn acquire() -> Result<SingleInstanceStatus> {
        Self::acquire_named(DEFAULT_MUTEX_NAME, DEFAULT_EVENT_NAME)
    }

    pub(crate) fn acquire_named(
        mutex_name: &str,
        event_name: &str,
    ) -> Result<SingleInstanceStatus> {
        #[cfg(windows)]
        {
            let (tx, rx) = mpsc::unbounded_channel();
            match imp::acquire(mutex_name, event_name, tx)? {
                Some(_inner) => Ok(SingleInstanceStatus::Primary {
                    guard: Self { _inner },
                    activate_rx: rx,
                }),
                None => Ok(SingleInstanceStatus::SecondarySignaled),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (mutex_name, event_name);
            let (tx, rx) = mpsc::unbounded_channel();
            Ok(SingleInstanceStatus::Primary {
                guard: Self { _tx: tx },
                activate_rx: rx,
            })
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::thread::JoinHandle;

    use tokio::sync::mpsc;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForMultipleObjects,
        EVENT_MODIFY_STATE, INFINITE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    use crate::error::{AudioristError, Result};

    /// RAII Win32 kernel handle closed on drop.
    struct OwnedHandle(HANDLE);

    impl OwnedHandle {
        fn raw(&self) -> isize {
            self.0 .0 as isize
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: owned kernel handle closed exactly once.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub struct Guard {
        _mutex: OwnedHandle,
        _activate_event: OwnedHandle,
        stop_event: OwnedHandle,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // Wake the listener thread first and join it before closing any handles.
            // SAFETY: `stop_event` is alive until after `join()` completes.
            unsafe {
                let _ = SetEvent(self.stop_event.0);
            }
            if let Some(join) = self.thread.take() {
                let _ = join.join();
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Returns `Ok(Some(Guard))` for the primary instance, or `Ok(None)` after signaling
    /// the existing primary instance.
    pub fn acquire(
        mutex_name: &str,
        event_name: &str,
        tx: mpsc::UnboundedSender<()>,
    ) -> Result<Option<Guard>> {
        let mutex_w = to_wide(mutex_name);
        let event_w = to_wide(event_name);

        // SAFETY: NUL-terminated wide string; last error is read immediately after CreateMutexW.
        let (mutex, already_exists) = unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(mutex_w.as_ptr())).map_err(|e| {
                AudioristError::Internal(format!("CreateMutexW({mutex_name}) failed: {e}"))
            })?;
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            (OwnedHandle(handle), exists)
        };

        if already_exists {
            drop(mutex);
            // SAFETY: grant the already-running instance permission to foreground its window,
            // then signal its auto-reset activation event.
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(event_w.as_ptr())) {
                    let ev = OwnedHandle(ev);
                    let _ = SetEvent(ev.0);
                }
            }
            return Ok(None);
        }

        // SAFETY: auto-reset named activation event + manual-reset unnamed shutdown event.
        let activate_event = unsafe {
            let h = CreateEventW(None, false, false, PCWSTR(event_w.as_ptr())).map_err(|e| {
                AudioristError::Internal(format!("CreateEventW({event_name}) failed: {e}"))
            })?;
            OwnedHandle(h)
        };
        let stop_event = unsafe {
            let h = CreateEventW(None, true, false, PCWSTR::null())
                .map_err(|e| AudioristError::Internal(format!("CreateEventW(stop) failed: {e}")))?;
            OwnedHandle(h)
        };

        let activate_raw = activate_event.raw();
        let stop_raw = stop_event.raw();
        let thread = std::thread::Builder::new()
            .name("audiorist-single-instance".to_owned())
            .spawn(move || {
                let handles = [
                    HANDLE(activate_raw as *mut c_void),
                    HANDLE(stop_raw as *mut c_void),
                ];
                loop {
                    // SAFETY: both handles stay valid until `Guard::drop` joins this thread.
                    let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                    if wait == WAIT_OBJECT_0 {
                        if tx.send(()).is_err() {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            })
            .map_err(|e| {
                AudioristError::Internal(format!("failed to spawn single-instance listener: {e}"))
            })?;

        Ok(Some(Guard {
            _mutex: mutex,
            _activate_event: activate_event,
            stop_event,
            thread: Some(thread),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use uuid::Uuid;

    use super::*;

    #[test]
    fn secondary_instance_wakes_primary_and_releases_cleanly_on_drop() {
        let suffix = Uuid::new_v4();
        let mutex_name = format!(r"Local\Audiorist.TestSingleInstance.{suffix}");
        let event_name = format!(r"Local\Audiorist.TestActivate.{suffix}");

        let (guard, mut rx) = match SingleInstanceGuard::acquire_named(&mutex_name, &event_name)
            .expect("primary acquire")
        {
            SingleInstanceStatus::Primary { guard, activate_rx } => (guard, activate_rx),
            SingleInstanceStatus::SecondarySignaled => {
                panic!("fresh unique mutex must yield Primary")
            }
        };

        #[cfg(windows)]
        {
            let second = SingleInstanceGuard::acquire_named(&mutex_name, &event_name)
                .expect("secondary acquire");
            assert!(matches!(second, SingleInstanceStatus::SecondarySignaled));

            // Listener thread should wake promptly and deliver an activation signal.
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut got_wake = false;
            while Instant::now() < deadline {
                if rx.try_recv().is_ok() {
                    got_wake = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(got_wake, "primary instance did not receive wake signal");

            // Dropping the guard closes the mutex and joins the listener so a new primary works.
            drop(guard);
            let third = SingleInstanceGuard::acquire_named(&mutex_name, &event_name)
                .expect("re-acquire after drop");
            assert!(matches!(third, SingleInstanceStatus::Primary { .. }));
        }
        #[cfg(not(windows))]
        let _ = (guard, &mut rx);
    }
}
