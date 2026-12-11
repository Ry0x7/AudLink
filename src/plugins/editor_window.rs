//! Dedicated Win32 STA GUI thread hosting floating native plugin editor windows.
//!
//! The thread blocks in `GetMessageW` (no polling). A 30 ms `WM_TIMER` exists only while at
//! least one editor is open and drives the plugin's idle callback (`effEditIdle` & co).
//! Commands arrive over an mpsc channel and wake the loop with a thread message.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use uuid::Uuid;

use super::PluginEditor;
use crate::error::{AudLinkError, Result};

/// Control-side handle to the GUI thread.
pub struct EditorThread {
    tx: mpsc::Sender<Cmd>,
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

enum Cmd {
    Open {
        slot: Uuid,
        title: String,
        editor: Box<dyn PluginEditor>,
        reply: mpsc::Sender<std::result::Result<(), String>>,
    },
    Close {
        slot: Uuid,
        reply: mpsc::Sender<()>,
    },
    Shutdown,
}

const REPLY_TIMEOUT: Duration = Duration::from_secs(15);

impl EditorThread {
    pub fn spawn() -> std::result::Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("audlink-plugin-gui".into())
            .spawn(move || imp::run(rx, ready_tx))
            .map_err(|e| e.to_string())?;
        let thread_id = ready_rx
            .recv_timeout(REPLY_TIMEOUT)
            .map_err(|_| "plugin GUI thread did not start".to_string())??;
        Ok(Self {
            tx,
            thread_id,
            join: Some(join),
        })
    }

    /// Opens (or focuses) the editor window for `slot`.
    pub fn open(&self, slot: Uuid, title: String, editor: Box<dyn PluginEditor>) -> Result<()> {
        let (reply, rx) = mpsc::channel();
        self.send(Cmd::Open {
            slot,
            title,
            editor,
            reply,
        });
        match rx.recv_timeout(REPLY_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(AudLinkError::AudioBackend(format!("plugin editor: {e}"))),
            Err(_) => Err(AudLinkError::AudioBackend(
                "plugin editor: GUI thread did not respond".into(),
            )),
        }
    }

    /// Closes the editor for `slot` (no-op if not open); returns once it is gone.
    pub fn close(&self, slot: Uuid) {
        let (reply, rx) = mpsc::channel();
        self.send(Cmd::Close { slot, reply });
        let _ = rx.recv_timeout(REPLY_TIMEOUT);
    }

    fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_ok() {
            imp::wake(self.thread_id);
        }
    }
}

impl Drop for EditorThread {
    fn drop(&mut self) {
        self.send(Cmd::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Resizes the editor window `hwnd` so its client area is `w` x `h` (plugin-requested resize).
pub fn resize_client(hwnd: isize, w: i32, h: i32) {
    imp::resize_client(hwnd, w, h);
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::mpsc;

    use uuid::Uuid;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetMessageW, KillTimer, LoadCursorW, PeekMessageW, PostThreadMessageW, RegisterClassW,
        SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CW_USEDEFAULT,
        IDC_ARROW, MSG, PM_NOREMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW,
        WINDOW_STYLE, WM_APP, WM_CLOSE, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_EX_APPWINDOW,
        WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    use super::Cmd;
    use crate::plugins::PluginEditor;

    const TIMER_ID: usize = 1;
    const IDLE_MS: u32 = 30;
    const WM_WAKE: u32 = WM_APP + 1;
    const EDITOR_STYLE: WINDOW_STYLE =
        WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

    struct Window {
        slot: Uuid,
        editor: Box<dyn PluginEditor>,
    }

    thread_local! {
        static WINDOWS: RefCell<HashMap<isize, Window>> = RefCell::new(HashMap::new());
    }

    pub fn resize_client(hwnd: isize, w: i32, h: i32) {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: w.clamp(64, 8192),
            bottom: h.clamp(64, 8192),
        };
        // SAFETY: `hwnd` is the editor window handed to the plugin by `open_window`.
        unsafe {
            let _ = AdjustWindowRectEx(&mut rect, EDITOR_STYLE, false, WS_EX_APPWINDOW);
            let _ = SetWindowPos(
                HWND(hwnd as *mut _),
                None,
                0,
                0,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn wake(thread_id: u32) {
        // SAFETY: plain thread message; fails harmlessly if the thread already exited.
        unsafe {
            let _ = PostThreadMessageW(thread_id, WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn run(rx: mpsc::Receiver<Cmd>, ready: mpsc::Sender<std::result::Result<u32, String>>) {
        // SAFETY: standard Win32 STA message-loop thread; every call is made on this thread.
        unsafe {
            let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let class_name = w!("AudLinkPluginEditor");
            let hinstance = match GetModuleHandleW(None) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready.send(Err(e.to_string()));
                    return;
                }
            };
            let class = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&class); // 0 when already registered: harmless.

            // Force creation of this thread's message queue before announcing the thread id.
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
            let _ = ready.send(Ok(GetCurrentThreadId()));

            'outer: while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.hwnd.0.is_null() && msg.message == WM_WAKE {
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            Cmd::Open {
                                slot,
                                title,
                                editor,
                                reply,
                            } => {
                                let _ = reply.send(open_window(class_name, slot, &title, editor));
                            }
                            Cmd::Close { slot, reply } => {
                                close_slot(slot);
                                let _ = reply.send(());
                            }
                            Cmd::Shutdown => break 'outer,
                        }
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let hwnds: Vec<isize> = WINDOWS.with(|w| w.borrow().keys().copied().collect());
            for h in hwnds {
                close_hwnd(HWND(h as *mut _));
            }
            if com_ok {
                CoUninitialize();
            }
        }
    }

    unsafe fn open_window(
        class_name: PCWSTR,
        slot: Uuid,
        title: &str,
        mut editor: Box<dyn PluginEditor>,
    ) -> std::result::Result<(), String> {
        let existing = WINDOWS.with(|w| {
            w.borrow()
                .iter()
                .find(|(_, win)| win.slot == slot)
                .map(|(h, _)| *h)
        });
        if let Some(h) = existing {
            let _ = SetForegroundWindow(HWND(h as *mut _));
            return Ok(());
        }
        let (cw, ch) = editor.size().unwrap_or((640, 480));
        let style = EDITOR_STYLE;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: cw.clamp(64, 8192),
            bottom: ch.clamp(64, 8192),
        };
        let _ = AdjustWindowRectEx(&mut rect, style, false, WS_EX_APPWINDOW);
        let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let hinstance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name,
            PCWSTR(wide.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        if !editor.open(hwnd.0 as isize) {
            let _ = DestroyWindow(hwnd);
            return Err("the plugin refused to open its editor".into());
        }
        WINDOWS.with(|w| {
            w.borrow_mut()
                .insert(hwnd.0 as isize, Window { slot, editor })
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        // One timer per window; it dies with the window, so nothing ticks when no editor is open.
        SetTimer(Some(hwnd), TIMER_ID, IDLE_MS, None);
        Ok(())
    }

    unsafe fn close_slot(slot: Uuid) {
        let hwnd = WINDOWS.with(|w| {
            w.borrow()
                .iter()
                .find(|(_, win)| win.slot == slot)
                .map(|(h, _)| *h)
        });
        if let Some(h) = hwnd {
            close_hwnd(HWND(h as *mut _));
        }
    }

    unsafe fn close_hwnd(hwnd: HWND) {
        let _ = KillTimer(Some(hwnd), TIMER_ID);
        if let Some(mut win) = WINDOWS.with(|w| w.borrow_mut().remove(&(hwnd.0 as isize))) {
            win.editor.close();
        }
        let _ = DestroyWindow(hwnd);
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TIMER if wparam.0 == TIMER_ID => {
                // Take the editor out so a re-entrant message cannot alias the borrow.
                let win = WINDOWS.with(|w| w.borrow_mut().remove(&(hwnd.0 as isize)));
                if let Some(mut win) = win {
                    win.editor.idle();
                    WINDOWS.with(|w| w.borrow_mut().insert(hwnd.0 as isize, win));
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                close_hwnd(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::mpsc;

    use super::Cmd;

    pub fn resize_client(_hwnd: isize, _w: i32, _h: i32) {}

    pub fn wake(_thread_id: u32) {}

    pub fn run(_rx: mpsc::Receiver<Cmd>, ready: mpsc::Sender<std::result::Result<u32, String>>) {
        let _ = ready.send(Err("native plugin editors require Windows".into()));
    }
}
