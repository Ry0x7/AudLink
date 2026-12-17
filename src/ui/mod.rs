//! Native GPUI studio console bootstrap: module tree, font/icon assets, Win32 chrome helpers,
//! System Tray integration, and window lifecycle (`run_app`).

pub mod components;
pub mod design;
pub mod layout;
pub mod model;
pub mod overlays;
pub mod pages;
pub mod state;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    prelude::*, px, size, AnyWindowHandle, App, Application, Bounds, Entity, TitlebarOptions,
    Window, WindowBounds, WindowOptions,
};
use tokio::sync::oneshot;
use tracing::warn;

use crate::config::AppConfig;
use crate::domain::models::{AuditionMode, ChannelKind, DualOutputMode, OutputBus};
use crate::domain::ports::AudioBackend;
use crate::domain::service::MixerService;
use crate::error::Result;
use crate::system::hotkeys::GlobalHotkeyManager;
use crate::system::settings::{HotkeyAction, UserSettings};
use design::tokens::{
    FULL_WINDOW_HEIGHT_PX, FULL_WINDOW_WIDTH_PX, MINI_WINDOW_HEIGHT_PX, MINI_WINDOW_WIDTH_PX,
};
pub use state::MixerView;

#[cfg(windows)]
mod win32_window {
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, IsIconic,
        IsWindowVisible, IsZoomed, LoadImageW, PostMessageW, SendMessageW, SetClassLongPtrW,
        SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GCLP_HICON, GCLP_HICONSM,
        GWL_STYLE, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, SC_MAXIMIZE, SC_MINIMIZE,
        SC_RESTORE, SM_CXICON, SM_CXSMICON, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, WM_SETICON, WM_SYSCOMMAND,
        WS_MAXIMIZEBOX,
    };

    pub fn window_hwnd(window: &Window) -> isize {
        match HasWindowHandle::window_handle(window) {
            Ok(handle) => match handle.as_raw() {
                RawWindowHandle::Win32(win32) => win32.hwnd.get(),
                _ => 0,
            },
            Err(_) => 0,
        }
    }

    pub fn is_visible_unminimized(hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live top-level Win32 window handle owned by this process.
        unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() }
    }

    pub fn window_render_tier(hwnd: isize) -> super::WindowRenderTier {
        if hwnd == 0 {
            return super::WindowRenderTier::Foreground;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: read-only Win32 window state / rect queries on live HWNDs.
        unsafe {
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return super::WindowRenderTier::Hidden;
            }
            let fg = GetForegroundWindow();
            if fg == h {
                return super::WindowRenderTier::Foreground;
            }
            if !fg.0.is_null() && IsWindowVisible(fg).as_bool() && !IsIconic(fg).as_bool() {
                let mut our_r = RECT::default();
                let mut fg_r = RECT::default();
                if GetWindowRect(h, &mut our_r).is_ok()
                    && GetWindowRect(fg, &mut fg_r).is_ok()
                    && super::rect_covers(
                        (fg_r.left, fg_r.top, fg_r.right, fg_r.bottom),
                        (our_r.left, our_r.top, our_r.right, our_r.bottom),
                    )
                {
                    return super::WindowRenderTier::Hidden;
                }
            }
            super::WindowRenderTier::Background
        }
    }

    pub fn is_hwnd_maximized(hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live top-level Win32 window handle owned by this process.
        unsafe { IsZoomed(h).as_bool() }
    }

    /// Posts `WM_SYSCOMMAND` (`SC_MAXIMIZE` / `SC_RESTORE`) so Windows runs the full native
    /// resize path into GPUI's `WM_SIZE` D3D11 swapchain resize (eliminating white void).
    pub fn toggle_maximize_hwnd(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live top-level Win32 window handle owned by this process.
        unsafe {
            let cmd = if IsZoomed(h).as_bool() {
                SC_RESTORE
            } else {
                SC_MAXIMIZE
            };
            let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
        }
    }

    /// Posts `WM_SYSCOMMAND` (`SC_MINIMIZE`) to keep DWM & GPUI window state synchronized.
    pub fn minimize_hwnd(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live top-level Win32 window handle owned by this process.
        unsafe {
            let _ = PostMessageW(
                Some(h),
                WM_SYSCOMMAND,
                WPARAM(SC_MINIMIZE as usize),
                LPARAM(0),
            );
        }
    }

    /// Applies embedded `.ico` resource ID `1` at the system big/small icon metrics to both the
    /// window (`WM_SETICON`) and its class (`GCLP_HICON`/`GCLP_HICONSM`), so the titlebar,
    /// taskbar, Alt-Tab and pinned shortcuts all show the AudTato logo (no-op if absent).
    pub fn apply_window_icon(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: queries the current executable module and assigns its shared resource icon #1;
        // `LR_SHARED` handles are system-owned for the process lifetime and never destroyed here.
        unsafe {
            let Ok(module) = GetModuleHandleW(PCWSTR::null()) else {
                return;
            };
            let hinst = HINSTANCE(module.0);
            // Win32 MAKEINTRESOURCEW(1): integer resource ID encoded in the low 16 bits.
            let res_id = PCWSTR(std::ptr::without_provenance(1));
            for (metric, fallback, kind, class_slot) in [
                (SM_CXICON, 32, ICON_BIG, GCLP_HICON),
                (SM_CXSMICON, 16, ICON_SMALL, GCLP_HICONSM),
            ] {
                let size = match GetSystemMetrics(metric) {
                    0 => fallback,
                    s => s,
                };
                let Ok(icon) = LoadImageW(Some(hinst), res_id, IMAGE_ICON, size, size, LR_SHARED)
                else {
                    continue;
                };
                if icon.is_invalid() {
                    continue;
                }
                let _ = SendMessageW(
                    h,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
                SetClassLongPtrW(h, class_slot, icon.0 as isize);
            }
        }
    }

    /// Prepares the native Win32 window style/state for Mini Mode vs Full Mode:
    /// - Entering Mini Mode restores any active `WS_MAXIMIZE` state synchronously first (otherwise
    ///   `window.resize` shrinks the HWND while `WS_MAXIMIZE` stays set, so grabbing the titlebar
    ///   triggers Windows Aero un-maximize back to `1280x820`), then strips `WS_MAXIMIZEBOX` so
    ///   titlebar double-clicks and monitor-edge Aero Snap cannot blow Mini Mode up to full size.
    /// - Leaving Mini Mode restores `WS_MAXIMIZEBOX`.
    pub fn sync_mini_mode_hwnd(hwnd: isize, mini_mode: bool) {
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live top-level Win32 window handle owned by this process.
        unsafe {
            if mini_mode && IsZoomed(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let current = GetWindowLongPtrW(h, GWL_STYLE);
            let next = super::mini_mode_window_style(current, mini_mode, WS_MAXIMIZEBOX.0 as isize);
            if next != current {
                SetWindowLongPtrW(h, GWL_STYLE, next);
                let _ = SetWindowPos(
                    h,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    pub fn hide_hwnd(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live Win32 window handle owned by this process.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }

    pub fn show_hwnd(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: `h` is a live Win32 window handle owned by this process.
        unsafe {
            let _ = ShowWindow(
                h,
                if IsIconic(h).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Visibility/focus tier governing how aggressively UI VU meters repaint the D3D11 swapchain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowRenderTier {
    /// Minimized, hidden to tray, or fully covered behind a fullscreen game: 0 meter redraws.
    Hidden,
    /// Visible (e.g. on a second monitor) while another app/game has focus: throttled ~15 Hz meters.
    Background,
    /// Active foreground window: smooth ~30 Hz meters.
    Foreground,
}

/// True when `outer` (`left, top, right, bottom`) completely encloses `inner` with positive area.
pub(crate) fn rect_covers(outer: (i32, i32, i32, i32), inner: (i32, i32, i32, i32)) -> bool {
    let (ol, ot, or, ob) = outer;
    let (il, it, ir, ib) = inner;
    ir > il && ib > it && ol <= il && ot <= it && or >= ir && ob >= ib
}

/// Queries the native window's visibility & occlusion tier without blocking or allocating.
pub(crate) fn window_render_tier(hwnd: isize) -> WindowRenderTier {
    #[cfg(windows)]
    {
        win32_window::window_render_tier(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        WindowRenderTier::Foreground
    }
}

/// Returns true when the native window is maximized (queries Win32 `IsZoomed` directly).
pub(crate) fn is_window_maximized(window: &Window) -> bool {
    #[cfg(windows)]
    {
        let hwnd = win32_window::window_hwnd(window);
        if hwnd != 0 {
            return win32_window::is_hwnd_maximized(hwnd);
        }
    }
    window.is_maximized()
}

/// Pure Win32 `GWL_STYLE` helper: clears `maximize_box_mask` in Mini Mode (preventing Aero Snap
/// and double-click maximize) and restores it in Full Mode.
pub(crate) const fn mini_mode_window_style(
    current_style: isize,
    mini_mode: bool,
    maximize_box_mask: isize,
) -> isize {
    if mini_mode {
        current_style & !maximize_box_mask
    } else {
        current_style | maximize_box_mask
    }
}

/// Synchronizes native window maximize/snap capabilities with Mini Mode before resizing.
pub(crate) fn sync_window_mini_mode(window: &Window, mini_mode: bool) {
    #[cfg(windows)]
    {
        let hwnd = win32_window::window_hwnd(window);
        if hwnd != 0 {
            win32_window::sync_mini_mode_hwnd(hwnd, mini_mode);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, mini_mode);
    }
}

/// Toggles maximize/restore via Win32 `PostMessageW(WM_SYSCOMMAND, SC_MAXIMIZE/SC_RESTORE)`.
pub(crate) fn toggle_maximize_window(window: &Window) {
    #[cfg(windows)]
    {
        let hwnd = win32_window::window_hwnd(window);
        if hwnd != 0 {
            win32_window::toggle_maximize_hwnd(hwnd);
            return;
        }
    }
    window.zoom_window();
}

/// Minimizes the native window to the taskbar via Win32 `PostMessageW(WM_SYSCOMMAND, SC_MINIMIZE)`.
pub(crate) fn minimize_window_to_taskbar(window: &Window) {
    #[cfg(windows)]
    {
        let hwnd = win32_window::window_hwnd(window);
        if hwnd != 0 {
            win32_window::minimize_hwnd(hwnd);
            return;
        }
    }
    window.minimize_window();
}

/// Hides the GPUI desktop window to the Windows notification area (fallback: minimize).
pub(crate) fn hide_window_to_tray(window: &Window) {
    #[cfg(windows)]
    {
        let hwnd = win32_window::window_hwnd(window);
        if hwnd != 0 {
            win32_window::hide_hwnd(hwnd);
            return;
        }
    }
    minimize_window_to_taskbar(window);
}

/// Cycles `Monitor -> Stream -> Both -> Monitor`.
pub(crate) const fn next_audition_mode(current: AuditionMode) -> AuditionMode {
    match current {
        AuditionMode::Monitor => AuditionMode::Stream,
        AuditionMode::Stream => AuditionMode::Both,
        AuditionMode::Both => AuditionMode::Monitor,
    }
}

/// Cycles `Primary -> Secondary -> Both -> Primary`.
pub(crate) const fn next_dual_output_mode(current: DualOutputMode) -> DualOutputMode {
    match current {
        DualOutputMode::Primary => DualOutputMode::Secondary,
        DualOutputMode::Secondary => DualOutputMode::Both,
        DualOutputMode::Both => DualOutputMode::Primary,
    }
}

/// Dispatches non-window tray commands (`ToggleMicMute`, `ToggleAudition`) against `MixerService`.
pub(crate) fn handle_tray_service_command(
    service: &MixerService,
    cmd: crate::system::tray::TrayCommand,
) {
    use crate::system::tray::TrayCommand;
    match cmd {
        TrayCommand::ToggleMicMute => {
            handle_hotkey_service_action(service, HotkeyAction::ToggleMicMute);
        }
        TrayCommand::ToggleAudition => {
            let current = service.state_snapshot().master.monitor_output_mix;
            let next = match current {
                OutputBus::Monitor => OutputBus::Stream,
                OutputBus::Stream => OutputBus::Monitor,
            };
            if let Err(err) = service.set_monitor_output_mix(next) {
                warn!("tray audition toggle failed: {err}");
            }
        }
        TrayCommand::ShowHide | TrayCommand::Quit => {}
    }
}

/// Dispatches service-backed global hotkey actions directly against `MixerService`.
pub(crate) fn handle_hotkey_service_action(service: &MixerService, action: HotkeyAction) {
    match action {
        HotkeyAction::ToggleMicMute => {
            let snap = service.state_snapshot();
            let target = snap
                .channels
                .iter()
                .find(|c| c.kind == ChannelKind::Mic)
                .or_else(|| snap.channels.first());
            if let Some(ch) = target {
                if let Err(err) = service.toggle_channel_mute_all_routed(ch.id) {
                    warn!("hotkey mic mute failed: {err}");
                }
            }
        }
        HotkeyAction::CycleAudition => {
            let next =
                next_audition_mode(service.state_snapshot().master.effective_audition_mode());
            if let Err(err) = service.set_audition_mode(next) {
                warn!("hotkey cycle audition failed: {err}");
            }
        }
        HotkeyAction::CycleDualOutput => {
            let next = next_dual_output_mode(service.state_snapshot().master.dual_output_mode);
            if let Err(err) = service.set_dual_output_mode(next) {
                warn!("hotkey cycle dual output failed: {err}");
            }
        }
        HotkeyAction::ToggleRecording => {
            let rec = service.recorder_status();
            let res = if rec.is_recording {
                service.stop_recording()
            } else {
                service.start_recording(rec.source_bus)
            };
            if let Err(err) = res {
                warn!("hotkey toggle recording failed: {err}");
            }
        }
        HotkeyAction::TriggerSoundPad(idx) => {
            if let Some(pad) = service.sound_pads().get(usize::from(idx)) {
                if let Err(err) = service.trigger_sound_pad(&pad.id) {
                    warn!("hotkey trigger sound pad {idx} failed: {err}");
                }
            }
        }
        HotkeyAction::ToggleMiniMode | HotkeyAction::ShowHideWindow => {}
    }
}

/// Launches the AudTato GPUI desktop console using an already-constructed `gpui::Application`.
///
/// Opens a centered `1280×780` window (or `400×560` in Mini Mode) with unified transparent
/// titlebar, installs the event-driven Windows System Tray (zero polling), honors
/// `start_minimized` / `minimize_to_tray` / `close_to_tray`, and cleanly stops audio + HTTP on exit.
#[allow(clippy::too_many_arguments)]
pub fn run_with_application(
    app: Application,
    service: Arc<MixerService>,
    audio: Arc<dyn AudioBackend>,
    config: AppConfig,
    settings: UserSettings,
    start_minimized: bool,
    startup_error: Option<String>,
    startup_notice: Option<String>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    activate_rx: Option<tokio::sync::mpsc::UnboundedReceiver<()>>,
    api_settings_rx: Option<tokio::sync::mpsc::UnboundedReceiver<UserSettings>>,
) {
    let shutdown_slot = Rc::new(RefCell::new(shutdown_tx));
    let shutdown_on_quit = shutdown_slot.clone();
    let audio_on_quit = audio.clone();
    let startup_notice_slot = RefCell::new(startup_notice);
    let api_settings_slot = RefCell::new(api_settings_rx);

    app.run(move |cx: &mut App| {
        let close_to_tray_flag = Rc::new(Cell::new(settings.close_to_tray));
        let quitting = Rc::new(Cell::new(false));
        let main_window_handle: Rc<RefCell<Option<AnyWindowHandle>>> = Rc::new(RefCell::new(None));
        let main_view_entity: Rc<RefCell<Option<Entity<MixerView>>>> = Rc::new(RefCell::new(None));
        let main_window_hwnd = Rc::new(Cell::new(0isize));

        // Windows System Tray (desktop mode only, event-driven over unbounded channel).
        #[cfg(windows)]
        let (tray_handle_slot, tray_available, tray_rx) = {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            match crate::system::tray::SystemTrayHandle::new(move |cmd| {
                let _ = tx.send(cmd);
            }) {
                Ok(handle) => (Rc::new(RefCell::new(Some(handle))), true, Some(rx)),
                Err(err) => {
                    warn!("system tray unavailable: {err}");
                    (Rc::new(RefCell::new(None)), false, None)
                }
            }
        };
        #[cfg(not(windows))]
        let tray_available = false;

        // Windows Global Hotkeys (zero-polling `GetMessageW` worker, event-driven over unbounded channel).
        #[cfg(windows)]
        let (hotkey_manager, hotkey_rx) = {
            let (hk_tx, hk_rx) = tokio::sync::mpsc::unbounded_channel();
            match GlobalHotkeyManager::new(&settings.keybinds, move |action| {
                let _ = hk_tx.send(action);
            }) {
                Ok(mgr) => (Some(Arc::new(mgr)), Some(hk_rx)),
                Err(err) => {
                    warn!("global hotkeys unavailable: {err}");
                    (None, None)
                }
            }
        };
        #[cfg(not(windows))]
        let hotkey_manager: Option<Arc<GlobalHotkeyManager>> = None;

        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        #[cfg(windows)]
        let tray_on_quit = tray_handle_slot.clone();
        let hotkeys_on_quit = hotkey_manager.clone();
        let quitting_on_quit = quitting.clone();
        let service_on_quit = service.clone();
        cx.on_app_quit(move |_cx| {
            quitting_on_quit.set(true);
            // Runs on normal quit and on Windows session end (GPUI exits right after).
            crate::system::state_store::flush_mixer_state(
                &service_on_quit,
                &crate::system::state_store::default_state_path(),
            );
            if let Some(hk) = &hotkeys_on_quit {
                hk.update_bindings(&[]);
            }
            #[cfg(windows)]
            {
                // Drop tray handle on the UI thread before exiting the Win32 message loop.
                let _ = tray_on_quit.borrow_mut().take();
            }
            if let Some(tx) = shutdown_on_quit.borrow_mut().take() {
                let _ = tx.send(());
            }
            if let Err(err) = audio_on_quit.stop() {
                warn!("audio backend stop on quit returned error: {err}");
            }
            async {}
        })
        .detach();

        let effective_minimized = start_minimized && tray_available;
        let initial_size = if settings.mini_mode {
            size(px(MINI_WINDOW_WIDTH_PX), px(MINI_WINDOW_HEIGHT_PX))
        } else {
            size(px(FULL_WINDOW_WIDTH_PX), px(FULL_WINDOW_HEIGHT_PX))
        };
        let bounds = Bounds::centered(None, initial_size, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(MINI_WINDOW_WIDTH_PX), px(MINI_WINDOW_HEIGHT_PX))),
            show: !effective_minimized,
            focus: !effective_minimized,
            titlebar: Some(TitlebarOptions {
                title: Some("AudTato".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            ..Default::default()
        };

        let service_for_tray = service.clone();
        let service_for_hk = service.clone();
        let handle_slot_open = main_window_handle.clone();
        let view_slot_open = main_view_entity.clone();
        let hwnd_slot_open = main_window_hwnd.clone();
        let close_flag_open = close_to_tray_flag.clone();
        let close_flag_should_close = close_to_tray_flag.clone();
        let quitting_should_close = quitting.clone();
        let hotkeys_for_view = hotkey_manager.clone();

        cx.open_window(options, move |window, cx| {
            *handle_slot_open.borrow_mut() = Some(window.window_handle());
            #[cfg(windows)]
            {
                let hwnd = win32_window::window_hwnd(window);
                hwnd_slot_open.set(hwnd);
                win32_window::apply_window_icon(hwnd);
                if settings.mini_mode {
                    win32_window::sync_mini_mode_hwnd(hwnd, true);
                }
                if effective_minimized {
                    win32_window::hide_hwnd(hwnd);
                }
            }
            #[cfg(not(windows))]
            let _ = &hwnd_slot_open;

            window.on_window_should_close(cx, move |window, _cx| {
                if !quitting_should_close.get() && close_flag_should_close.get() && tray_available {
                    hide_window_to_tray(window);
                    return false;
                }
                true
            });

            let hwnd_for_view = hwnd_slot_open.clone();
            let startup_notice_for_view = startup_notice_slot.borrow_mut().take();
            let api_settings_for_view = api_settings_slot.borrow_mut().take();
            let entity = cx.new(|cx| {
                let view = MixerView::new(
                    service,
                    audio,
                    config,
                    settings,
                    tray_available,
                    close_flag_open,
                    hwnd_for_view,
                    hotkeys_for_view,
                    startup_error,
                    startup_notice_for_view,
                    api_settings_for_view,
                    cx,
                );
                if !effective_minimized {
                    view.focus_handle().focus(window, cx);
                }
                view
            });
            *view_slot_open.borrow_mut() = Some(entity.clone());
            entity
        })
        .detach_and_log_err(cx);

        #[cfg(windows)]
        fn show_and_focus_window(
            win_hwnd: &Cell<isize>,
            win_handle: &RefCell<Option<AnyWindowHandle>>,
            view_entity: &RefCell<Option<Entity<MixerView>>>,
            cx: &mut gpui::AsyncApp,
        ) {
            let hwnd = win_hwnd.get();
            win32_window::show_hwnd(hwnd);
            if let Some(handle) = *win_handle.borrow() {
                let ent = view_entity.borrow().clone();
                let _ = handle.update(cx, |_, window, cx| {
                    window.activate_window();
                    if let Some(v) = ent {
                        v.update(cx, |view, cx| {
                            view.focus_handle().focus(window, cx);
                            cx.notify();
                        });
                    }
                    cx.activate(true);
                });
            }
        }

        #[cfg(windows)]
        fn toggle_window_visibility(
            win_hwnd: &Cell<isize>,
            win_handle: &RefCell<Option<AnyWindowHandle>>,
            view_entity: &RefCell<Option<Entity<MixerView>>>,
            cx: &mut gpui::AsyncApp,
        ) {
            let hwnd = win_hwnd.get();
            if win32_window::is_visible_unminimized(hwnd) {
                win32_window::hide_hwnd(hwnd);
            } else {
                show_and_focus_window(win_hwnd, win_handle, view_entity, cx);
            }
        }

        #[cfg(windows)]
        if let Some(mut rx) = activate_rx {
            let win_handle = main_window_handle.clone();
            let view_entity = main_view_entity.clone();
            let win_hwnd = main_window_hwnd.clone();
            cx.spawn(async move |cx| {
                while rx.recv().await.is_some() {
                    show_and_focus_window(&win_hwnd, &win_handle, &view_entity, cx);
                }
            })
            .detach();
        }

        #[cfg(windows)]
        if let Some(mut rx) = tray_rx {
            let win_handle = main_window_handle.clone();
            let view_entity = main_view_entity.clone();
            let win_hwnd = main_window_hwnd.clone();
            let quitting_tray = quitting.clone();
            cx.spawn(async move |cx| {
                use crate::system::tray::TrayCommand;
                while let Some(cmd) = rx.recv().await {
                    match cmd {
                        TrayCommand::ShowHide => {
                            toggle_window_visibility(&win_hwnd, &win_handle, &view_entity, cx);
                        }
                        TrayCommand::ToggleMicMute | TrayCommand::ToggleAudition => {
                            handle_tray_service_command(&service_for_tray, cmd);
                        }
                        TrayCommand::Quit => {
                            quitting_tray.set(true);
                            cx.update(|cx| cx.quit());
                            break;
                        }
                    }
                }
            })
            .detach();
        }

        #[cfg(windows)]
        if let Some(mut hk_rx) = hotkey_rx {
            let win_handle = main_window_handle.clone();
            let view_entity = main_view_entity.clone();
            let win_hwnd = main_window_hwnd.clone();
            cx.spawn(async move |cx| {
                while let Some(action) = hk_rx.recv().await {
                    match action {
                        HotkeyAction::ShowHideWindow => {
                            toggle_window_visibility(&win_hwnd, &win_handle, &view_entity, cx);
                        }
                        HotkeyAction::ToggleMiniMode => {
                            if let (Some(handle), Some(ent)) =
                                (*win_handle.borrow(), view_entity.borrow().clone())
                            {
                                let _ = handle.update(cx, |_, window, cx| {
                                    ent.update(cx, |view, cx| view.toggle_mini_mode(window, cx));
                                });
                            }
                        }
                        other => {
                            if let Some(ent) = view_entity.borrow().clone() {
                                ent.update(cx, |view, cx| {
                                    view.handle_global_hotkey(other, cx);
                                });
                            } else {
                                handle_hotkey_service_action(&service_for_hk, other);
                            }
                        }
                    }
                }
            })
            .detach();
        }
        #[cfg(not(windows))]
        let _ = (
            &service_for_tray,
            &service_for_hk,
            &main_window_handle,
            &main_view_entity,
            &main_window_hwnd,
            activate_rx,
        );

        if !effective_minimized {
            cx.activate(true);
        }
    });

    // Idempotent fallback cleanup if `app.run` returns without firing `on_app_quit`.
    let remaining = shutdown_slot.borrow_mut().take();
    if let Some(tx) = remaining {
        let _ = tx.send(());
    }
}

/// Launches the native GPUI desktop application (`gpui::platform::application()`) with the
/// embedded Lucide icon set registered as its asset source.
#[allow(clippy::too_many_arguments)]
pub fn run_app(
    service: Arc<MixerService>,
    audio: Arc<dyn AudioBackend>,
    config: AppConfig,
    settings: UserSettings,
    start_minimized: bool,
    startup_error: Option<String>,
    startup_notice: Option<String>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    activate_rx: Option<tokio::sync::mpsc::UnboundedReceiver<()>>,
    api_settings_rx: Option<tokio::sync::mpsc::UnboundedReceiver<UserSettings>>,
) -> Result<()> {
    run_with_application(
        gpui::platform::application().with_assets(design::icons::AppIcons),
        service,
        audio,
        config,
        settings,
        start_minimized,
        startup_error,
        startup_notice,
        shutdown_tx,
        activate_rx,
        api_settings_rx,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MockAudioBackend;
    use crate::domain::models::MixerState;
    use crate::storage::InMemoryProfileRepository;
    use crate::system::tray::TrayCommand;

    #[test]
    fn tray_service_commands_toggle_mic_mute_and_audition() {
        let audio = Arc::new(MockAudioBackend::new());
        let profiles = Arc::new(InMemoryProfileRepository::with_default_profiles());
        let service = MixerService::new(MixerState::default_studio(), audio, profiles).unwrap();

        let mic_before = service
            .state_snapshot()
            .channels
            .into_iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .unwrap();
        assert!(!mic_before.stream_muted);

        handle_tray_service_command(&service, TrayCommand::ToggleMicMute);
        let mic_after = service.get_channel(mic_before.id).unwrap();
        assert!(mic_after.stream_muted);

        assert_eq!(
            service.state_snapshot().master.monitor_output_mix,
            OutputBus::Monitor
        );
        handle_tray_service_command(&service, TrayCommand::ToggleAudition);
        assert_eq!(
            service.state_snapshot().master.monitor_output_mix,
            OutputBus::Stream
        );
    }

    #[test]
    fn hotkey_service_actions_cycle_audition_dual_output_and_toggle_recording() {
        let audio = Arc::new(MockAudioBackend::new());
        let profiles = Arc::new(InMemoryProfileRepository::with_default_profiles());
        let service = MixerService::new(MixerState::default_studio(), audio, profiles).unwrap();

        assert_eq!(
            service.state_snapshot().master.effective_audition_mode(),
            AuditionMode::Monitor
        );
        handle_hotkey_service_action(&service, HotkeyAction::CycleAudition);
        assert_eq!(
            service.state_snapshot().master.effective_audition_mode(),
            AuditionMode::Stream
        );
        handle_hotkey_service_action(&service, HotkeyAction::CycleAudition);
        assert_eq!(
            service.state_snapshot().master.effective_audition_mode(),
            AuditionMode::Both
        );
        handle_hotkey_service_action(&service, HotkeyAction::CycleAudition);
        assert_eq!(
            service.state_snapshot().master.effective_audition_mode(),
            AuditionMode::Monitor
        );

        assert_eq!(
            service.state_snapshot().master.dual_output_mode,
            DualOutputMode::Primary
        );
        handle_hotkey_service_action(&service, HotkeyAction::CycleDualOutput);
        assert_eq!(
            service.state_snapshot().master.dual_output_mode,
            DualOutputMode::Secondary
        );
        handle_hotkey_service_action(&service, HotkeyAction::CycleDualOutput);
        assert_eq!(
            service.state_snapshot().master.dual_output_mode,
            DualOutputMode::Both
        );
        handle_hotkey_service_action(&service, HotkeyAction::CycleDualOutput);
        assert_eq!(
            service.state_snapshot().master.dual_output_mode,
            DualOutputMode::Primary
        );
    }

    #[test]
    fn rect_covers_detects_same_monitor_fullscreen_vs_second_monitor() {
        // Fullscreen game on Monitor 1 covers AudTato on Monitor 1.
        assert!(rect_covers((0, 0, 1920, 1080), (320, 150, 1600, 930)));
        // Fullscreen game on Monitor 1 does NOT cover AudTato sitting on Monitor 2.
        assert!(!rect_covers((0, 0, 1920, 1080), (1985, 207, 3281, 995)));
        // Partial overlap does NOT hide AudTato.
        assert!(!rect_covers((0, 0, 1200, 1080), (320, 150, 1600, 930)));
        // Degenerate zero-area inner rect is never treated as covered.
        assert!(!rect_covers((0, 0, 1920, 1080), (100, 100, 100, 100)));
    }

    #[test]
    fn mini_mode_window_style_strips_and_restores_maximize_box_cleanly() {
        const MAX_BOX: isize = 0x0001_0000;
        const OTHER_BITS: isize = 0x10C6_0000;
        let full_style = OTHER_BITS | MAX_BOX;

        let mini = mini_mode_window_style(full_style, true, MAX_BOX);
        assert_eq!(mini & MAX_BOX, 0, "Mini Mode must clear WS_MAXIMIZEBOX");
        assert_eq!(
            mini & OTHER_BITS,
            OTHER_BITS,
            "Mini Mode must preserve non-maximize window style bits"
        );
        assert_eq!(
            mini_mode_window_style(mini, true, MAX_BOX),
            mini,
            "Entering Mini Mode is idempotent"
        );

        let restored = mini_mode_window_style(mini, false, MAX_BOX);
        assert_eq!(
            restored, full_style,
            "Leaving Mini Mode must restore WS_MAXIMIZEBOX"
        );
    }
}
