//! Zero-polling Windows global hotkeys engine (`RegisterHotKey` + `GetMessageW` worker thread)
//! plus keybind label formatting and GPUI-key-to-Win32-VK mapping helpers.

use crate::system::settings::{
    HotkeyAction, KeybindEntry, HOTKEY_MOD_ALT, HOTKEY_MOD_CTRL, HOTKEY_MOD_SHIFT, HOTKEY_MOD_WIN,
};

/// Formats a modifier bitmask (`1=Alt, 2=Ctrl, 4=Shift, 8=Win`) + Win32 virtual key into a
/// human-readable label such as `"Ctrl+Shift+M"` or `"Alt+F12"`.
pub fn format_hotkey_label(modifiers: u32, vk: u32) -> String {
    if vk == 0 {
        return "Unbound".to_owned();
    }
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if modifiers & HOTKEY_MOD_CTRL != 0 {
        parts.push("Ctrl".to_owned());
    }
    if modifiers & HOTKEY_MOD_ALT != 0 {
        parts.push("Alt".to_owned());
    }
    if modifiers & HOTKEY_MOD_SHIFT != 0 {
        parts.push("Shift".to_owned());
    }
    if modifiers & HOTKEY_MOD_WIN != 0 {
        parts.push("Win".to_owned());
    }
    parts.push(vk_to_label(vk));
    parts.join("+")
}

fn vk_to_label(vk: u32) -> String {
    match vk {
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "Num*".to_owned(),
        0x6B => "Num+".to_owned(),
        0x6C => "NumSep".to_owned(),
        0x6D => "Num-".to_owned(),
        0x6E => "Num.".to_owned(),
        0x6F => "Num/".to_owned(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x08 => "Backspace".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x13 => "Pause".to_owned(),
        0x1B => "Esc".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x23 => "End".to_owned(),
        0x24 => "Home".to_owned(),
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        0x2C => "PrintScreen".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0xAD => "VolumeMute".to_owned(),
        0xAE => "VolumeDown".to_owned(),
        0xAF => "VolumeUp".to_owned(),
        0xB0 => "MediaNext".to_owned(),
        0xB1 => "MediaPrev".to_owned(),
        0xB2 => "MediaStop".to_owned(),
        0xB3 => "MediaPlayPause".to_owned(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        other => format!("VK_0x{other:02X}"),
    }
}

/// Maps a GPUI keystroke key name (e.g. `"m"`, `"f9"`, `"space"`, `"numpad1"`) to its Win32
/// virtual-key code (`VK_*`). Returns `None` for bare modifiers or unmapped keys.
pub fn gpui_key_to_vk(key: &str) -> Option<u32> {
    let k = key.trim().to_ascii_lowercase();
    if k.is_empty() {
        return None;
    }
    if k.len() == 1 {
        let b = k.as_bytes()[0];
        return match b {
            b'a'..=b'z' => Some(u32::from(b.to_ascii_uppercase())),
            b'0'..=b'9' => Some(u32::from(b)),
            b';' => Some(0xBA),
            b'=' => Some(0xBB),
            b',' => Some(0xBC),
            b'-' => Some(0xBD),
            b'.' => Some(0xBE),
            b'/' => Some(0xBF),
            b'`' => Some(0xC0),
            b'[' => Some(0xDB),
            b'\\' => Some(0xDC),
            b']' => Some(0xDD),
            b'\'' => Some(0xDE),
            b' ' => Some(0x20),
            _ => None,
        };
    }
    if let Some(num) = k.strip_prefix('f') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x6F + n);
            }
        }
    }
    if let Some(rest) = k.strip_prefix("numpad").or_else(|| k.strip_prefix("num")) {
        return match rest {
            "0" => Some(0x60),
            "1" => Some(0x61),
            "2" => Some(0x62),
            "3" => Some(0x63),
            "4" => Some(0x64),
            "5" => Some(0x65),
            "6" => Some(0x66),
            "7" => Some(0x67),
            "8" => Some(0x68),
            "9" => Some(0x69),
            "*" | "multiply" => Some(0x6A),
            "+" | "add" => Some(0x6B),
            "-" | "subtract" => Some(0x6D),
            "." | "decimal" => Some(0x6E),
            "/" | "divide" => Some(0x6F),
            _ => None,
        };
    }
    match k.as_str() {
        "backspace" => Some(0x08),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "pause" => Some(0x13),
        "escape" | "esc" => Some(0x1B),
        "space" => Some(0x20),
        "pageup" | "page_up" => Some(0x21),
        "pagedown" | "page_down" => Some(0x22),
        "end" => Some(0x23),
        "home" => Some(0x24),
        "left" | "arrowleft" => Some(0x25),
        "up" | "arrowup" => Some(0x26),
        "right" | "arrowright" => Some(0x27),
        "down" | "arrowdown" => Some(0x28),
        "printscreen" | "print_screen" => Some(0x2C),
        "insert" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "volumemute" | "audiovolumemute" => Some(0xAD),
        "volumedown" | "audiovolumedown" => Some(0xAE),
        "volumeup" | "audiovolumeup" => Some(0xAF),
        "medianext" | "mediatracknext" => Some(0xB0),
        "mediaprev" | "mediatrackprevious" => Some(0xB1),
        "mediastop" => Some(0xB2),
        "mediaplaypause" => Some(0xB3),
        "minus" => Some(0xBD),
        "equal" | "equals" => Some(0xBB),
        "bracketleft" => Some(0xDB),
        "bracketright" => Some(0xDD),
        "backslash" => Some(0xDC),
        "semicolon" => Some(0xBA),
        "quote" => Some(0xDE),
        "comma" => Some(0xBC),
        "period" => Some(0xBE),
        "slash" => Some(0xBF),
        "backquote" | "grave" => Some(0xC0),
        _ => None,
    }
}

pub use platform::GlobalHotkeyManager;

#[cfg(windows)]
mod platform {
    use std::sync::{mpsc, Arc};
    use std::thread::JoinHandle;

    use parking_lot::Mutex;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY, WM_QUIT,
    };

    use super::{HotkeyAction, KeybindEntry};
    use crate::error::{AudioristError, Result};

    const WM_APP_REBIND: u32 = WM_APP + 1;
    const MOD_MASK: u32 = 0x0F;

    /// Zero-polling Win32 global hotkey manager backed by a dedicated `GetMessageW` worker thread.
    ///
    /// Dropping the manager posts `WM_QUIT`, unregisters every OS hotkey, and joins the worker.
    pub struct GlobalHotkeyManager {
        thread_id: u32,
        desired: Arc<Mutex<Vec<KeybindEntry>>>,
        thread: Option<JoinHandle<()>>,
    }

    fn apply_bindings(entries: &[KeybindEntry], registered: &mut Vec<(i32, HotkeyAction)>) {
        unregister_all(registered);
        for (idx, entry) in entries.iter().enumerate() {
            if entry.vk == 0 {
                continue;
            }
            let id = (idx + 1) as i32;
            let mods = HOT_KEY_MODIFIERS((entry.modifiers & MOD_MASK) | MOD_NOREPEAT.0);
            // SAFETY: thread-associated hotkey (`hwnd = None`), balanced by `UnregisterHotKey`.
            let res = unsafe { RegisterHotKey(None, id, mods, entry.vk) };
            match res {
                Ok(()) => registered.push((id, entry.action)),
                Err(err) => {
                    tracing::warn!(
                        hotkey = %entry.label,
                        action = ?entry.action,
                        "global hotkey registration skipped (likely in use): {err}"
                    );
                }
            }
        }
    }

    fn unregister_all(registered: &mut Vec<(i32, HotkeyAction)>) {
        for (id, _) in registered.drain(..) {
            // SAFETY: `id` was registered on this thread with `hwnd = None`.
            unsafe {
                let _ = UnregisterHotKey(None, id);
            }
        }
    }

    impl GlobalHotkeyManager {
        /// Starts the global hotkey worker thread and registers `initial` bindings immediately.
        pub fn new(
            initial: &[KeybindEntry],
            on_action: impl Fn(HotkeyAction) + Send + Sync + 'static,
        ) -> Result<Self> {
            let desired = Arc::new(Mutex::new(initial.to_vec()));
            let worker_desired = Arc::clone(&desired);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<u32>(1);

            let handle = std::thread::Builder::new()
                .name("audiorist-hotkeys".to_owned())
                .spawn(move || {
                    let mut msg = MSG::default();
                    // Force Win32 message queue creation before exposing `tid` to `PostThreadMessageW`.
                    // SAFETY: valid writable `MSG` pointer on the current thread.
                    unsafe {
                        let _ = PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
                    }
                    let mut registered: Vec<(i32, HotkeyAction)> = Vec::new();
                    {
                        let snapshot = worker_desired.lock().clone();
                        apply_bindings(&snapshot, &mut registered);
                    }
                    // SAFETY: always valid to query the current Win32 thread id.
                    let tid = unsafe { GetCurrentThreadId() };
                    let _ = ready_tx.send(tid);

                    // Blocking zero-CPU Win32 message loop; exits cleanly on `WM_QUIT` (`0`) or error (`-1`).
                    loop {
                        // SAFETY: `msg` is a valid writable `MSG` buffer on this thread.
                        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
                        if status <= 0 {
                            break;
                        }
                        match msg.message {
                            WM_HOTKEY => {
                                let id = msg.wParam.0 as i32;
                                if let Some((_, action)) =
                                    registered.iter().find(|(reg_id, _)| *reg_id == id)
                                {
                                    on_action(*action);
                                }
                            }
                            WM_APP_REBIND => {
                                let snapshot = worker_desired.lock().clone();
                                apply_bindings(&snapshot, &mut registered);
                            }
                            _ => {}
                        }
                    }

                    unregister_all(&mut registered);
                })
                .map_err(|e| AudioristError::Internal(format!("global hotkeys thread: {e}")))?;

            let thread_id = ready_rx.recv().map_err(|_| {
                AudioristError::Internal("global hotkeys worker exited during startup".to_owned())
            })?;
            Ok(Self {
                thread_id,
                desired,
                thread: Some(handle),
            })
        }

        /// Replaces active global hotkeys live without restarting the worker thread.
        pub fn update_bindings(&self, entries: &[KeybindEntry]) {
            *self.desired.lock() = entries.to_vec();
            // SAFETY: `self.thread_id` is a live thread with an initialized message queue.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_APP_REBIND, WPARAM(0), LPARAM(0));
            }
        }
    }

    impl Drop for GlobalHotkeyManager {
        fn drop(&mut self) {
            // SAFETY: wakes the blocking `GetMessageW` loop with `WM_QUIT` so it unregisters & exits.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{HotkeyAction, KeybindEntry};
    use crate::error::Result;

    /// Cross-platform no-op stub for non-Windows builds.
    pub struct GlobalHotkeyManager;

    impl GlobalHotkeyManager {
        pub fn new(
            _initial: &[KeybindEntry],
            _on_action: impl Fn(HotkeyAction) + Send + Sync + 'static,
        ) -> Result<Self> {
            Ok(Self)
        }

        pub fn update_bindings(&self, _entries: &[KeybindEntry]) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_hotkey_label_and_gpui_key_to_vk_cover_common_keys() {
        assert_eq!(
            format_hotkey_label(HOTKEY_MOD_CTRL | HOTKEY_MOD_SHIFT, 0x4D),
            "Ctrl+Shift+M"
        );
        assert_eq!(
            format_hotkey_label(HOTKEY_MOD_ALT | HOTKEY_MOD_WIN, 0x7B),
            "Alt+Win+F12"
        );
        assert_eq!(format_hotkey_label(HOTKEY_MOD_CTRL, 0x20), "Ctrl+Space");
        assert_eq!(format_hotkey_label(0, 0x61), "Num1");
        assert_eq!(format_hotkey_label(HOTKEY_MOD_CTRL, 0), "Unbound");

        assert_eq!(gpui_key_to_vk("m"), Some(0x4D));
        assert_eq!(gpui_key_to_vk("M"), Some(0x4D));
        assert_eq!(gpui_key_to_vk("0"), Some(0x30));
        assert_eq!(gpui_key_to_vk("9"), Some(0x39));
        assert_eq!(gpui_key_to_vk("f1"), Some(0x70));
        assert_eq!(gpui_key_to_vk("F24"), Some(0x87));
        assert_eq!(gpui_key_to_vk("f25"), None);
        assert_eq!(gpui_key_to_vk("space"), Some(0x20));
        assert_eq!(gpui_key_to_vk("enter"), Some(0x0D));
        assert_eq!(gpui_key_to_vk("escape"), Some(0x1B));
        assert_eq!(gpui_key_to_vk("numpad5"), Some(0x65));
        assert_eq!(gpui_key_to_vk("arrowup"), Some(0x26));
        assert_eq!(gpui_key_to_vk("-"), Some(0xBD));
        assert_eq!(gpui_key_to_vk("control"), None);
        assert_eq!(gpui_key_to_vk("shift"), None);
        assert_eq!(gpui_key_to_vk(""), None);
    }

    #[test]
    fn global_hotkey_manager_starts_rebinds_and_shuts_down_cleanly() {
        let mgr = GlobalHotkeyManager::new(&[], |_| {}).expect("start hotkey manager");
        // Live rebind with an unbound entry + a high F20 chord, then clear and drop cleanly.
        mgr.update_bindings(&[
            KeybindEntry {
                action: HotkeyAction::ToggleMicMute,
                modifiers: HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT,
                vk: 0x83, // F20
                label: "Ctrl+Alt+Shift+F20".to_owned(),
            },
            KeybindEntry {
                action: HotkeyAction::ToggleMiniMode,
                modifiers: 0,
                vk: 0,
                label: "Unbound".to_owned(),
            },
        ]);
        mgr.update_bindings(&[]);
        drop(mgr);
    }
}
