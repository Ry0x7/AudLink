//! Real-time OS scheduling helpers for glitch-free audio under heavy game / CPU load.
//!
//! - Process level (`configure_process_realtime`): lifts Audiorist out of `BelowNormal`
//!   (inherited from background/launcher parents) to `ABOVE_NORMAL_PRIORITY_CLASS` and
//!   opts out of Windows 11 Efficiency Mode / EcoQoS CPU & timer-resolution throttling
//!   (`ProcessPowerThrottling`) so backgrounding behind a fullscreen game never downclocks
//!   or parks the audio engine onto throttled efficiency cores.
//! - Audio worker thread (`AudioRealtimeGuard::enter`): registers with Windows MMCSS
//!   (`"Pro Audio"` + `AVRT_PRIORITY_CRITICAL`, raising OS scheduling priority to ~22–26,
//!   matching `audiodg.exe`), falls back to `THREAD_PRIORITY_TIME_CRITICAL` if MMCSS is
//!   unavailable, and enables hardware x86_64 SSE Flush-To-Zero + Denormals-Are-Zero
//!   (`FTZ` + `DAZ`) so DSP filters, RNNoise, and VST plugins never hit subnormal stalls.
//! - Background maintenance threads (`demote_background_thread`): lowers non-RT helper
//!   threads to `THREAD_PRIORITY_BELOW_NORMAL` so probing never competes with audio or games.

/// RAII guard for a real-time audio worker thread (MMCSS `"Pro Audio"` + SSE FTZ/DAZ).
pub struct AudioRealtimeGuard {
    #[cfg(windows)]
    mmcss_handle: Option<windows::Win32::Foundation::HANDLE>,
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    prev_mxcsr: u32,
}

impl AudioRealtimeGuard {
    /// Elevates the current thread for real-time audio processing and enables hardware FTZ/DAZ.
    pub fn enter() -> Self {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        let prev_mxcsr = enable_sse_ftz_daz();

        #[cfg(windows)]
        let mmcss_handle = enter_mmcss_pro_audio();

        Self {
            #[cfg(windows)]
            mmcss_handle,
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            prev_mxcsr,
        }
    }

    /// Returns `true` when Windows MMCSS `"Pro Audio"` registration succeeded.
    #[cfg(windows)]
    pub fn mmcss_active(&self) -> bool {
        self.mmcss_handle.is_some()
    }
}

impl Drop for AudioRealtimeGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(handle) = self.mmcss_handle.take() {
            // SAFETY: `handle` was returned by `AvSetMmThreadCharacteristicsW` on this thread.
            let _ = unsafe {
                windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(handle)
            };
        }

        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        restore_sse_mxcsr(self.prev_mxcsr);
    }
}

/// Elevates the current process out of `BelowNormal`/EcoQoS so fullscreen games cannot starve audio.
pub fn configure_process_realtime() {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::System::Threading::{
            GetCurrentProcess, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
            ABOVE_NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        };

        // SAFETY: `GetCurrentProcess()` returns the current process pseudo-handle;
        // `SetPriorityClass` and `SetProcessInformation` take valid stack-owned structs.
        unsafe {
            let proc_handle = GetCurrentProcess();
            let _ = SetPriorityClass(proc_handle, ABOVE_NORMAL_PRIORITY_CLASS);

            // Opt out of Windows 11 EcoQoS execution throttling AND background timer-resolution
            // throttling. Older Windows 10 builds may reject `IGNORE_TIMER_RESOLUTION`, so retry
            // with `EXECUTION_SPEED` alone if the combined call fails.
            let full_mask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
            let state_full = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: full_mask,
                StateMask: 0,
            };
            let ok = SetProcessInformation(
                proc_handle,
                ProcessPowerThrottling,
                (&state_full as *const PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
            .is_ok();
            if !ok {
                let state_exec = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                    StateMask: 0,
                };
                let _ = SetProcessInformation(
                    proc_handle,
                    ProcessPowerThrottling,
                    (&state_exec as *const PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
                    size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                );
            }
        }
    }
}

/// Lowers the current thread to below-normal priority for non-real-time background watchers.
pub fn demote_background_thread() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: `GetCurrentThread()` is the current thread pseudo-handle.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
}

#[cfg(windows)]
fn enter_mmcss_pro_audio() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::core::w;
    use windows::Win32::System::Threading::{
        AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, GetCurrentThread, SetThreadPriority,
        AVRT_PRIORITY_CRITICAL, THREAD_PRIORITY_TIME_CRITICAL,
    };

    let mut task_index = 0u32;
    // SAFETY: static wide string literal `"Pro Audio"` and valid stack pointer `task_index`.
    unsafe {
        match AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) {
            Ok(handle) => {
                let _ = AvSetMmThreadPriority(handle, AVRT_PRIORITY_CRITICAL);
                Some(handle)
            }
            Err(_) => {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                None
            }
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn enable_sse_ftz_daz() -> u32 {
    const MXCSR_FTZ: u32 = 1 << 15; // Flush-To-Zero (0x8000)
    const MXCSR_DAZ: u32 = 1 << 6; // Denormals-Are-Zero (0x0040)
    let mut prev: u32 = 0;
    // SAFETY: SSE2 is guaranteed on x86_64 Windows; `stmxcsr`/`ldmxcsr` access thread-local MXCSR.
    unsafe {
        std::arch::asm!(
            "stmxcsr [{ptr}]",
            ptr = in(reg) &mut prev,
            options(nostack, preserves_flags),
        );
        let next = prev | MXCSR_FTZ | MXCSR_DAZ;
        std::arch::asm!(
            "ldmxcsr [{ptr}]",
            ptr = in(reg) &next,
            options(nostack, preserves_flags),
        );
    }
    prev
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn restore_sse_mxcsr(prev: u32) {
    // SAFETY: restores the exact thread-local MXCSR snapshot captured in `enable_sse_ftz_daz`.
    unsafe {
        std::arch::asm!(
            "ldmxcsr [{ptr}]",
            ptr = in(reg) &prev,
            options(nostack, preserves_flags),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_realtime_guard_enables_and_restores_cleanly() {
        let guard = AudioRealtimeGuard::enter();
        #[cfg(target_arch = "x86_64")]
        {
            // Hardware FTZ + DAZ should flush subnormal arithmetic to exact 0.0.
            let tiny = std::hint::black_box(1.0e-38_f32);
            let sub = tiny * std::hint::black_box(1.0e-4_f32);
            assert_eq!(sub, 0.0, "FTZ/DAZ should flush subnormal results to 0.0");
        }
        #[cfg(windows)]
        {
            // On desktop Windows MMCSS should normally succeed; even in minimal CI it must not panic.
            let _ = guard.mmcss_active();
        }
        drop(guard);
    }

    #[test]
    fn configure_process_and_demote_helper_do_not_panic() {
        configure_process_realtime();
        let handle = std::thread::spawn(demote_background_thread);
        handle.join().expect("background thread join");
    }
}
