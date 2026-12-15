//! Dedicated Win32 STA GUI thread hosting plugin lifecycle and native editor windows.
//!
//! All non-RT plugin calls (`load`, `set_format`, `open`, `idle`, `close`, `drop`) execute on
//! this single STA thread (matching VST3 / VST2 / CLAP / JUCE threading requirements).
//! Commands arrive over an mpsc channel and wake a hidden `HWND_MESSAGE` control window via
//! `PostMessageW` so messages are never dropped during modal loops, menus, or drag-resizes.
//! A 30 ms `WM_TIMER` exists only while at least one editor window is open.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use uuid::Uuid;

use super::PluginEditor;
use crate::error::{AudioristError, Result};

/// Control-side handle to the STA plugin GUI thread.
pub struct EditorThread {
    tx: mpsc::Sender<Cmd>,
    ctrl_hwnd: isize,
    join: Option<JoinHandle<()>>,
}

enum Cmd {
    Run(Box<dyn FnOnce() + Send>),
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
            .name("audiorist-plugin-gui".into())
            .spawn(move || imp::run(rx, ready_tx))
            .map_err(|e| e.to_string())?;
        let ctrl_hwnd = ready_rx
            .recv_timeout(REPLY_TIMEOUT)
            .map_err(|_| "plugin GUI thread did not start".to_string())??;
        Ok(Self {
            tx,
            ctrl_hwnd,
            join: Some(join),
        })
    }

    /// Runs `f` synchronously on the dedicated STA plugin GUI thread.
    pub fn run_on_gui<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        let (reply, rx) = mpsc::channel();
        self.send(Cmd::Run(Box::new(move || {
            let _ = reply.send(f());
        })));
        rx.recv_timeout(REPLY_TIMEOUT).map_err(|_| {
            AudioristError::AudioBackend("plugin host: GUI thread did not respond".into())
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
            Ok(Err(e)) => Err(AudioristError::AudioBackend(format!("plugin editor: {e}"))),
            Err(_) => Err(AudioristError::AudioBackend(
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
            imp::wake(self.ctrl_hwnd);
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
    use windows::Win32::Graphics::Gdi::UpdateWindow;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetMessageW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW,
        SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CW_USEDEFAULT,
        HWND_MESSAGE, IDC_ARROW, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_TIMER, WNDCLASSW, WS_CAPTION,
        WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    use super::Cmd;
    use crate::plugins::PluginEditor;

    const TIMER_ID: usize = 1;
    const IDLE_MS: u32 = 30;
    const WM_WAKE: u32 = WM_APP + 1;
    const EDITOR_STYLE: WINDOW_STYLE = WINDOW_STYLE(
        WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0,
    );

    struct Window {
        slot: Uuid,
        editor: Box<dyn PluginEditor>,
    }

    thread_local! {
        static WINDOWS: RefCell<HashMap<isize, Window>> = RefCell::new(HashMap::new());
        static CMD_RX: RefCell<Option<mpsc::Receiver<Cmd>>> = const { RefCell::new(None) };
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

    pub fn wake(ctrl_hwnd: isize) {
        if ctrl_hwnd == 0 {
            return;
        }
        // SAFETY: posting to our `HWND_MESSAGE` control window delivers even through modal loops.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(ctrl_hwnd as *mut _)),
                WM_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }

    pub fn run(rx: mpsc::Receiver<Cmd>, ready: mpsc::Sender<std::result::Result<isize, String>>) {
        // SAFETY: standard Win32 STA message-loop thread; every call is made on this thread.
        unsafe {
            let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let editor_class = w!("AudioristPluginEditor");
            let ctrl_class = w!("AudioristPluginCtrl");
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
                lpszClassName: editor_class,
                ..Default::default()
            };
            RegisterClassW(&class);
            let ctrl = WNDCLASSW {
                lpfnWndProc: Some(ctrl_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: ctrl_class,
                ..Default::default()
            };
            RegisterClassW(&ctrl);

            let ctrl_hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                ctrl_class,
                w!("AudioristPluginCtrl"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance.into()),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready.send(Err(e.to_string()));
                    if com_ok {
                        CoUninitialize();
                    }
                    return;
                }
            };

            CMD_RX.with(|slot| *slot.borrow_mut() = Some(rx));
            let _ = ready.send(Ok(ctrl_hwnd.0 as isize));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            CMD_RX.with(|slot| *slot.borrow_mut() = None);
            let hwnds: Vec<isize> = WINDOWS.with(|w| w.borrow().keys().copied().collect());
            for h in hwnds {
                close_hwnd(HWND(h as *mut _));
            }
            let _ = DestroyWindow(ctrl_hwnd);
            if com_ok {
                CoUninitialize();
            }
        }
    }

    unsafe fn drain_commands() {
        let editor_class = w!("AudioristPluginEditor");
        loop {
            // Release the `CMD_RX` borrow before running each command so nested message pumps
            // inside plugin `load`/`open`/`close` can safely process further `WM_WAKE` events.
            let next =
                CMD_RX.with(|slot| slot.borrow_mut().as_mut().and_then(|rx| rx.try_recv().ok()));
            let Some(cmd) = next else {
                break;
            };
            match cmd {
                Cmd::Run(job) => job(),
                Cmd::Open {
                    slot,
                    title,
                    editor,
                    reply,
                } => {
                    let _ = reply.send(open_window(editor_class, slot, &title, editor));
                }
                Cmd::Close { slot, reply } => {
                    close_slot(slot);
                    let _ = reply.send(());
                }
                Cmd::Shutdown => {
                    PostQuitMessage(0);
                    break;
                }
            }
        }
    }

    unsafe extern "system" fn ctrl_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_WAKE {
            drain_commands();
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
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
            let _ = ShowWindow(HWND(h as *mut _), SW_SHOW);
            let _ = SetForegroundWindow(HWND(h as *mut _));
            return Ok(());
        }
        let initial_size = editor.size();
        let (cw, ch) = initial_size.unwrap_or((640, 480));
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
        // Many VST2 (ReaPlugs) and DPI-aware VST3 (JUCE) plugins report their true client rect
        // only after `open`/`attached`; sync the host window size immediately before showing it.
        if let Some((nw, nh)) = editor.size() {
            if initial_size != Some((nw, nh)) {
                resize_client(hwnd.0 as isize, nw, nh);
            }
        }
        WINDOWS.with(|w| {
            w.borrow_mut()
                .insert(hwnd.0 as isize, Window { slot, editor })
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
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

    pub fn wake(_ctrl_hwnd: isize) {}

    pub fn run(rx: mpsc::Receiver<Cmd>, ready: mpsc::Sender<std::result::Result<isize, String>>) {
        let _ = ready.send(Ok(0));
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Run(job) => job(),
                Cmd::Open { reply, .. } => {
                    let _ = reply.send(Err("native plugin editors require Windows".into()));
                }
                Cmd::Close { reply, .. } => {
                    let _ = reply.send(());
                }
                Cmd::Shutdown => break,
            }
        }
    }
}
