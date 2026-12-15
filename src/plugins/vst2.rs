//! VST 2.4 host over the `AEffect` C ABI (`VSTPluginMain` / `main`).

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};

use crate::domain::models::{PluginDescriptor, PluginFormat, PluginParamValue};
use crate::error::Result;

use super::{c_buf_to_string, plugin_error, sanitize_block, PluginEditor, PluginInstance};

const MAGIC: i32 = i32::from_be_bytes(*b"VstP");

// Plugin opcodes.
const EFF_OPEN: i32 = 0;
const EFF_CLOSE: i32 = 1;
const EFF_GET_PARAM_NAME: i32 = 8;
const EFF_SET_SAMPLE_RATE: i32 = 10;
const EFF_SET_BLOCK_SIZE: i32 = 11;
const EFF_MAINS_CHANGED: i32 = 12;
const EFF_EDIT_GET_RECT: i32 = 13;
const EFF_EDIT_OPEN: i32 = 14;
const EFF_EDIT_CLOSE: i32 = 15;
const EFF_EDIT_IDLE: i32 = 19;
const EFF_GET_EFFECT_NAME: i32 = 45;
const EFF_GET_VENDOR_STRING: i32 = 47;
const EFF_START_PROCESS: i32 = 71;
const EFF_STOP_PROCESS: i32 = 72;

// Host (audioMaster) opcodes.
const AM_AUTOMATE: i32 = 0;
const AM_VERSION: i32 = 1;
const AM_IDLE: i32 = 3;
const AM_SIZE_WINDOW: i32 = 15;
const AM_GET_SAMPLE_RATE: i32 = 16;
const AM_GET_BLOCK_SIZE: i32 = 17;
const AM_GET_VENDOR_STRING: i32 = 32;
const AM_GET_PRODUCT_STRING: i32 = 33;
const AM_GET_VENDOR_VERSION: i32 = 34;
const AM_GET_LANGUAGE: i32 = 38;
const AM_UPDATE_DISPLAY: i32 = 42;
const AM_BEGIN_EDIT: i32 = 43;
const AM_END_EDIT: i32 = 44;

const FLAG_HAS_EDITOR: i32 = 1;
const FLAG_CAN_REPLACING: i32 = 1 << 4;
const FLAG_IS_SYNTH: i32 = 1 << 8;

type DispatcherFn = unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;
type ProcessFn = unsafe extern "C" fn(*mut AEffect, *mut *mut f32, *mut *mut f32, i32);
type SetParamFn = unsafe extern "C" fn(*mut AEffect, i32, f32);
type GetParamFn = unsafe extern "C" fn(*mut AEffect, i32) -> f32;
type HostCallback = unsafe extern "C" fn(*mut AEffect, i32, i32, isize, *mut c_void, f32) -> isize;
type EntryFn = unsafe extern "C" fn(HostCallback) -> *mut AEffect;

/// VST 2.4 `AEffect` (x64 layout).
#[repr(C)]
pub struct AEffect {
    magic: i32,
    dispatcher: Option<DispatcherFn>,
    process: *const c_void,
    set_parameter: Option<SetParamFn>,
    get_parameter: Option<GetParamFn>,
    num_programs: i32,
    num_params: i32,
    num_inputs: i32,
    num_outputs: i32,
    flags: i32,
    resvd1: isize,
    resvd2: isize,
    initial_delay: i32,
    real_qualities: i32,
    off_qualities: i32,
    io_ratio: f32,
    object: *mut c_void,
    user: *mut c_void,
    unique_id: i32,
    version: i32,
    process_replacing: Option<ProcessFn>,
    process_double_replacing: *const c_void,
    future: [u8; 56],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ERect {
    top: i16,
    left: i16,
    bottom: i16,
    right: i16,
}

/// Host state reachable from the callback through `AEffect::user`.
struct HostCtx {
    sample_rate: f32,
    block: isize,
    editor_hwnd: AtomicIsize,
}

fn copy_c_str(dst: *mut c_void, s: &str, cap: usize) {
    if dst.is_null() {
        return;
    }
    let bytes = s.as_bytes();
    let n = bytes.len().min(cap - 1);
    // SAFETY: the VST2 contract guarantees `cap` writable bytes at `dst` for these opcodes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast::<u8>(), n);
        *dst.cast::<u8>().add(n) = 0;
    }
}

unsafe extern "C" fn host_callback(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    _opt: f32,
) -> isize {
    // SAFETY: `user` is either null (during construction) or our boxed `HostCtx`.
    let ctx = unsafe {
        effect
            .as_ref()
            .and_then(|e| (e.user as *const HostCtx).as_ref())
    };
    match opcode {
        AM_VERSION => 2400,
        AM_AUTOMATE | AM_IDLE | AM_UPDATE_DISPLAY | AM_BEGIN_EDIT | AM_END_EDIT => 1,
        AM_GET_SAMPLE_RATE => ctx.map_or(48_000, |c| c.sample_rate as isize),
        AM_GET_BLOCK_SIZE => ctx.map_or(512, |c| c.block),
        AM_GET_VENDOR_STRING => {
            copy_c_str(ptr, "Chryypt", 64);
            1
        }
        AM_GET_PRODUCT_STRING => {
            copy_c_str(ptr, "Audiorist", 64);
            1
        }
        AM_GET_VENDOR_VERSION => 1,
        AM_GET_LANGUAGE => 1,
        AM_SIZE_WINDOW => {
            let hwnd = ctx.map_or(0, |c| c.editor_hwnd.load(Ordering::Acquire));
            if hwnd != 0 {
                super::editor_window::resize_client(hwnd, index, value as i32);
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

struct Loaded {
    effect: *mut AEffect,
    lib: libloading::Library,
}

fn instantiate(path: &Path) -> std::result::Result<Loaded, String> {
    // SAFETY: loading a plugin runs its DllMain; this is inherent to in-process hosting.
    let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
    // SAFETY: symbol signatures follow the VST 2.4 ABI.
    let entry: EntryFn = unsafe {
        match lib.get::<EntryFn>(b"VSTPluginMain\0") {
            Ok(f) => *f,
            Err(_) => *lib
                .get::<EntryFn>(b"main\0")
                .map_err(|_| "no VSTPluginMain/main export".to_string())?,
        }
    };
    // SAFETY: entry point contract: returns a valid `AEffect*` or null.
    let effect = unsafe { entry(host_callback) };
    // SAFETY: non-null effect points to the plugin's AEffect.
    let ok = !effect.is_null() && unsafe { (*effect).magic == MAGIC };
    if !ok {
        return Err("entry point returned no valid AEffect".into());
    }
    Ok(Loaded { effect, lib })
}

fn dispatch(
    effect: *mut AEffect,
    opcode: i32,
    index: i32,
    value: isize,
    ptr: *mut c_void,
    opt: f32,
) -> isize {
    // SAFETY: `effect` is a live AEffect owned by this host.
    unsafe {
        match (*effect).dispatcher {
            Some(d) => d(effect, opcode, index, value, ptr, opt),
            None => 0,
        }
    }
}

fn get_string(effect: *mut AEffect, opcode: i32, index: i32) -> String {
    let mut buf = [0u8; 256];
    dispatch(effect, opcode, index, 0, buf.as_mut_ptr().cast(), 0.0);
    c_buf_to_string(&buf)
}

/// Validates a VST2 DLL and reads its name/vendor/unique id. Synths are skipped.
pub fn probe(path: &Path) -> Option<PluginDescriptor> {
    let loaded = instantiate(path).ok()?;
    let effect = loaded.effect;
    dispatch(effect, EFF_OPEN, 0, 0, std::ptr::null_mut(), 0.0);
    // SAFETY: live effect.
    let (flags, outputs, unique_id) =
        unsafe { ((*effect).flags, (*effect).num_outputs, (*effect).unique_id) };
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let mut name = get_string(effect, EFF_GET_EFFECT_NAME, 0);
    if name.is_empty() {
        name = stem;
    }
    let vendor = get_string(effect, EFF_GET_VENDOR_STRING, 0);
    dispatch(effect, EFF_CLOSE, 0, 0, std::ptr::null_mut(), 0.0);
    drop(loaded.lib);
    if flags & FLAG_IS_SYNTH != 0 || flags & FLAG_CAN_REPLACING == 0 || outputs < 1 {
        return None;
    }
    Some(PluginDescriptor {
        id: format!("vst2:{:08x}:{}", unique_id as u32, name.to_lowercase()),
        name,
        vendor,
        format: PluginFormat::Vst2,
        path: path.to_string_lossy().to_string(),
    })
}

/// Live VST2 effect. Buffers and pointer arrays are pre-allocated for `max_block`.
pub struct Vst2Plugin {
    effect: *mut AEffect,
    ctx: Box<HostCtx>,
    name: String,
    max_block: usize,
    in_bufs: Vec<Vec<f32>>,
    out_bufs: Vec<Vec<f32>>,
    in_ptrs: Vec<*mut f32>,
    out_ptrs: Vec<*mut f32>,
    // Declared last: the library must unload after the effect is closed.
    _lib: libloading::Library,
}

// SAFETY: the AEffect is used by one thread at a time for processing (rack lock); editor
// calls happen on the GUI thread, which the VST2 threading model permits.
unsafe impl Send for Vst2Plugin {}

impl Vst2Plugin {
    pub fn load(path: &str, sample_rate: u32, max_block: u32) -> Result<Self> {
        let loaded = instantiate(Path::new(path)).map_err(|e| plugin_error(path, e))?;
        let effect = loaded.effect;
        let ctx = Box::new(HostCtx {
            sample_rate: sample_rate as f32,
            block: max_block as isize,
            editor_hwnd: AtomicIsize::new(0),
        });
        // SAFETY: `user` is reserved for the host.
        unsafe { (*effect).user = &*ctx as *const HostCtx as *mut c_void };
        dispatch(effect, EFF_OPEN, 0, 0, std::ptr::null_mut(), 0.0);
        // SAFETY: live effect.
        let (ins, outs, can_replace) = unsafe {
            (
                (*effect).num_inputs.clamp(0, 32) as usize,
                (*effect).num_outputs.clamp(0, 32) as usize,
                (*effect).process_replacing.is_some(),
            )
        };
        let mut name = get_string(effect, EFF_GET_EFFECT_NAME, 0);
        if name.is_empty() {
            name = Path::new(path)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
        }
        let mut plugin = Self {
            effect,
            ctx,
            name,
            max_block: 0,
            in_bufs: vec![Vec::new(); ins],
            out_bufs: vec![Vec::new(); outs],
            in_ptrs: Vec::new(),
            out_ptrs: Vec::new(),
            _lib: loaded.lib,
        };
        if !can_replace || outs == 0 {
            return Err(plugin_error(path, "no processReplacing / no audio outputs"));
        }
        plugin.activate(sample_rate, max_block);
        Ok(plugin)
    }

    fn activate(&mut self, sample_rate: u32, max_block: u32) {
        let block = max_block.max(1) as usize;
        self.ctx.sample_rate = sample_rate as f32;
        self.ctx.block = block as isize;
        self.max_block = block;
        for b in self.in_bufs.iter_mut().chain(self.out_bufs.iter_mut()) {
            b.clear();
            b.resize(block, 0.0);
        }
        self.in_ptrs = self.in_bufs.iter_mut().map(|b| b.as_mut_ptr()).collect();
        self.out_ptrs = self.out_bufs.iter_mut().map(|b| b.as_mut_ptr()).collect();
        let null = std::ptr::null_mut();
        dispatch(
            self.effect,
            EFF_SET_SAMPLE_RATE,
            0,
            0,
            null,
            sample_rate as f32,
        );
        dispatch(
            self.effect,
            EFF_SET_BLOCK_SIZE,
            0,
            block as isize,
            null,
            0.0,
        );
        dispatch(self.effect, EFF_MAINS_CHANGED, 0, 1, null, 0.0);
        dispatch(self.effect, EFF_START_PROCESS, 0, 0, null, 0.0);
    }

    fn deactivate(&mut self) {
        let null = std::ptr::null_mut();
        dispatch(self.effect, EFF_STOP_PROCESS, 0, 0, null, 0.0);
        dispatch(self.effect, EFF_MAINS_CHANGED, 0, 0, null, 0.0);
    }

    pub fn num_params(&self) -> u32 {
        // SAFETY: live effect.
        unsafe { (*self.effect).num_params.max(0) as u32 }
    }
}

impl PluginInstance for Vst2Plugin {
    fn name(&self) -> &str {
        &self.name
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len()).min(self.max_block);
        let Some(process) = (unsafe { (*self.effect).process_replacing }) else {
            return;
        };
        match self.in_bufs.len() {
            0 => {}
            1 => {
                for (d, (l, r)) in self.in_bufs[0]
                    .iter_mut()
                    .zip(left.iter().zip(right.iter()))
                    .take(n)
                {
                    *d = 0.5 * (l + r);
                }
            }
            _ => {
                self.in_bufs[0][..n].copy_from_slice(&left[..n]);
                self.in_bufs[1][..n].copy_from_slice(&right[..n]);
                for b in &mut self.in_bufs[2..] {
                    b[..n].fill(0.0);
                }
            }
        }
        for b in &mut self.out_bufs {
            b[..n].fill(0.0);
        }
        // SAFETY: pointer arrays reference `max_block`-sized buffers owned by `self`.
        unsafe {
            process(
                self.effect,
                self.in_ptrs.as_mut_ptr(),
                self.out_ptrs.as_mut_ptr(),
                n as i32,
            );
        }
        left[..n].copy_from_slice(&self.out_bufs[0][..n]);
        let r_src = if self.out_bufs.len() > 1 { 1 } else { 0 };
        right[..n].copy_from_slice(&self.out_bufs[r_src][..n]);
        sanitize_block(&mut left[..n]);
        sanitize_block(&mut right[..n]);
    }

    fn set_format(&mut self, sample_rate: u32, max_block: u32) -> Result<()> {
        self.deactivate();
        self.activate(sample_rate, max_block);
        Ok(())
    }

    fn parameters(&mut self) -> Vec<PluginParamValue> {
        let get = unsafe { (*self.effect).get_parameter };
        (0..self
            .num_params()
            .min(crate::domain::models::MAX_PLUGIN_PARAMS as u32))
            .map(|i| PluginParamValue {
                id: i,
                name: get_string(self.effect, EFF_GET_PARAM_NAME, i as i32),
                // SAFETY: live effect, index < num_params.
                normalized: get
                    .map_or(0.0, |g| unsafe { g(self.effect, i as i32) }.clamp(0.0, 1.0)),
            })
            .collect()
    }

    fn set_parameter(&mut self, index: u32, normalized: f32) {
        if index >= self.num_params() || !normalized.is_finite() {
            return;
        }
        // SAFETY: live effect, index < num_params.
        if let Some(set) = unsafe { (*self.effect).set_parameter } {
            unsafe { set(self.effect, index as i32, normalized.clamp(0.0, 1.0)) };
        }
    }

    fn editor(&mut self) -> Option<Box<dyn PluginEditor>> {
        // SAFETY: live effect.
        if unsafe { (*self.effect).flags } & FLAG_HAS_EDITOR == 0 {
            return None;
        }
        Some(Box::new(Vst2Editor {
            effect: self.effect,
            ctx: &*self.ctx,
        }))
    }
}

impl Drop for Vst2Plugin {
    fn drop(&mut self) {
        self.deactivate();
        dispatch(self.effect, EFF_CLOSE, 0, 0, std::ptr::null_mut(), 0.0);
    }
}

struct Vst2Editor {
    effect: *mut AEffect,
    ctx: *const HostCtx,
}

// SAFETY: the owning `Vst2Plugin` outlives the editor (closed before the instance drops).
unsafe impl Send for Vst2Editor {}

impl PluginEditor for Vst2Editor {
    fn size(&mut self) -> Option<(i32, i32)> {
        let mut rect: *mut ERect = std::ptr::null_mut();
        dispatch(
            self.effect,
            EFF_EDIT_GET_RECT,
            0,
            0,
            (&mut rect as *mut *mut ERect).cast(),
            0.0,
        );
        // SAFETY: the plugin returns a pointer to its own ERect (or leaves null).
        let r = unsafe { rect.as_ref() }.copied()?;
        let (w, h) = (i32::from(r.right - r.left), i32::from(r.bottom - r.top));
        (w > 0 && h > 0).then_some((w, h))
    }

    fn open(&mut self, parent: isize) -> bool {
        // SAFETY: ctx lives as long as the plugin.
        unsafe { (*self.ctx).editor_hwnd.store(parent, Ordering::Release) };
        let res = dispatch(self.effect, EFF_EDIT_OPEN, 0, 0, parent as *mut c_void, 0.0);
        if res != 0 {
            return true;
        }
        // Many VST 2.4 plugins (including ReaPlugs and JUCE VST2 builds) return 0 from
        // `effEditOpen` even when they successfully attached a child HWND or exposed an ERect.
        #[cfg(windows)]
        let has_child = unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_CHILD};
            GetWindow(HWND(parent as *mut _), GW_CHILD).is_ok_and(|c| !c.0.is_null())
        };
        #[cfg(not(windows))]
        let has_child = false;
        has_child || self.size().is_some()
    }

    fn idle(&mut self) {
        dispatch(self.effect, EFF_EDIT_IDLE, 0, 0, std::ptr::null_mut(), 0.0);
    }

    fn close(&mut self) {
        dispatch(self.effect, EFF_EDIT_CLOSE, 0, 0, std::ptr::null_mut(), 0.0);
        // SAFETY: ctx lives as long as the plugin.
        unsafe { (*self.ctx).editor_hwnd.store(0, Ordering::Release) };
    }
}
