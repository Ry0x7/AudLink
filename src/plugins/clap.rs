//! CLAP host over the C ABI (`clap_entry` → `clap.plugin-factory` → `clap_plugin`),
//! with `clap.audio-ports`, `clap.params` and `clap.gui` (win32 embedding).

use std::ffi::{c_char, c_void, CStr};
use std::path::Path;
use std::ptr::{null, null_mut};

use crate::domain::models::{PluginDescriptor, PluginFormat, PluginParamValue, MAX_PLUGIN_PARAMS};
use crate::error::Result;

use super::{c_buf_to_string, plugin_error, sanitize_block, PluginEditor, PluginInstance};

const ID_PREFIX: &str = "clap:";
const EVENT_PARAM_VALUE: u16 = 5;
const PARAM_IS_HIDDEN: u32 = 1 << 4;
const PARAM_IS_READONLY: u32 = 1 << 5;
const MAX_EVENTS: usize = 64;
const MAX_PORTS: u32 = 16;
const MAX_PORT_CHANNELS: usize = 32;

#[repr(C)]
#[derive(Clone, Copy)]
struct ClapVersion {
    major: u32,
    minor: u32,
    revision: u32,
}

const HOST_VERSION: ClapVersion = ClapVersion {
    major: 1,
    minor: 2,
    revision: 2,
};

#[repr(C)]
struct ClapEntry {
    version: ClapVersion,
    init: unsafe extern "C" fn(*const c_char) -> bool,
    deinit: unsafe extern "C" fn(),
    get_factory: unsafe extern "C" fn(*const c_char) -> *const c_void,
}

#[repr(C)]
struct PluginFactory {
    get_plugin_count: unsafe extern "C" fn(*const PluginFactory) -> u32,
    get_plugin_descriptor: unsafe extern "C" fn(*const PluginFactory, u32) -> *const Descriptor,
    create_plugin: unsafe extern "C" fn(
        *const PluginFactory,
        *const ClapHost,
        *const c_char,
    ) -> *const RawPlugin,
}

#[repr(C)]
#[allow(dead_code)]
struct Descriptor {
    version: ClapVersion,
    id: *const c_char,
    name: *const c_char,
    vendor: *const c_char,
    url: *const c_char,
    manual_url: *const c_char,
    support_url: *const c_char,
    plugin_version: *const c_char,
    description: *const c_char,
    features: *const *const c_char,
}

#[repr(C)]
struct ClapHost {
    version: ClapVersion,
    host_data: *mut c_void,
    name: *const c_char,
    vendor: *const c_char,
    url: *const c_char,
    host_version: *const c_char,
    get_extension: unsafe extern "C" fn(*const ClapHost, *const c_char) -> *const c_void,
    request_restart: unsafe extern "C" fn(*const ClapHost),
    request_process: unsafe extern "C" fn(*const ClapHost),
    request_callback: unsafe extern "C" fn(*const ClapHost),
}

#[repr(C)]
#[allow(dead_code)]
struct RawPlugin {
    desc: *const Descriptor,
    plugin_data: *mut c_void,
    init: unsafe extern "C" fn(*const RawPlugin) -> bool,
    destroy: unsafe extern "C" fn(*const RawPlugin),
    activate: unsafe extern "C" fn(*const RawPlugin, f64, u32, u32) -> bool,
    deactivate: unsafe extern "C" fn(*const RawPlugin),
    start_processing: unsafe extern "C" fn(*const RawPlugin) -> bool,
    stop_processing: unsafe extern "C" fn(*const RawPlugin),
    reset: unsafe extern "C" fn(*const RawPlugin),
    process: unsafe extern "C" fn(*const RawPlugin, *const ClapProcess) -> i32,
    get_extension: unsafe extern "C" fn(*const RawPlugin, *const c_char) -> *const c_void,
    on_main_thread: unsafe extern "C" fn(*const RawPlugin),
}

#[repr(C)]
struct AudioBuffer {
    data32: *mut *mut f32,
    data64: *mut *mut f64,
    channel_count: u32,
    latency: u32,
    constant_mask: u64,
}

#[repr(C)]
struct InputEvents {
    ctx: *mut c_void,
    size: unsafe extern "C" fn(*const InputEvents) -> u32,
    get: unsafe extern "C" fn(*const InputEvents, u32) -> *const EventHeader,
}

#[repr(C)]
struct OutputEvents {
    ctx: *mut c_void,
    try_push: unsafe extern "C" fn(*const OutputEvents, *const EventHeader) -> bool,
}

#[repr(C)]
struct ClapProcess {
    steady_time: i64,
    frames_count: u32,
    transport: *const c_void,
    audio_inputs: *const AudioBuffer,
    audio_outputs: *mut AudioBuffer,
    audio_inputs_count: u32,
    audio_outputs_count: u32,
    in_events: *const InputEvents,
    out_events: *const OutputEvents,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHeader {
    size: u32,
    time: u32,
    space_id: u16,
    event_type: u16,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ParamValueEvent {
    header: EventHeader,
    param_id: u32,
    cookie: *mut c_void,
    note_id: i32,
    port_index: i16,
    channel: i16,
    key: i16,
    value: f64,
}

#[repr(C)]
#[allow(dead_code)]
struct ParamInfo {
    id: u32,
    flags: u32,
    cookie: *mut c_void,
    name: [u8; 256],
    module: [u8; 1024],
    min_value: f64,
    max_value: f64,
    default_value: f64,
}

#[repr(C)]
#[allow(dead_code)]
struct ParamsExt {
    count: unsafe extern "C" fn(*const RawPlugin) -> u32,
    get_info: unsafe extern "C" fn(*const RawPlugin, u32, *mut ParamInfo) -> bool,
    get_value: unsafe extern "C" fn(*const RawPlugin, u32, *mut f64) -> bool,
}

#[repr(C)]
#[allow(dead_code)]
struct AudioPortInfo {
    id: u32,
    name: [u8; 256],
    flags: u32,
    channel_count: u32,
    port_type: *const c_char,
    in_place_pair: u32,
}

#[repr(C)]
struct AudioPortsExt {
    count: unsafe extern "C" fn(*const RawPlugin, bool) -> u32,
    get: unsafe extern "C" fn(*const RawPlugin, u32, bool, *mut AudioPortInfo) -> bool,
}

#[repr(C)]
struct ClapWindow {
    api: *const c_char,
    handle: *mut c_void,
}

#[repr(C)]
#[allow(dead_code)]
struct GuiExt {
    is_api_supported: unsafe extern "C" fn(*const RawPlugin, *const c_char, bool) -> bool,
    get_preferred_api:
        unsafe extern "C" fn(*const RawPlugin, *mut *const c_char, *mut bool) -> bool,
    create: unsafe extern "C" fn(*const RawPlugin, *const c_char, bool) -> bool,
    destroy: unsafe extern "C" fn(*const RawPlugin),
    set_scale: unsafe extern "C" fn(*const RawPlugin, f64) -> bool,
    get_size: unsafe extern "C" fn(*const RawPlugin, *mut u32, *mut u32) -> bool,
    can_resize: unsafe extern "C" fn(*const RawPlugin) -> bool,
    get_resize_hints: unsafe extern "C" fn(*const RawPlugin, *mut c_void) -> bool,
    adjust_size: unsafe extern "C" fn(*const RawPlugin, *mut u32, *mut u32) -> bool,
    set_size: unsafe extern "C" fn(*const RawPlugin, u32, u32) -> bool,
    set_parent: unsafe extern "C" fn(*const RawPlugin, *const ClapWindow) -> bool,
    set_transient: unsafe extern "C" fn(*const RawPlugin, *const ClapWindow) -> bool,
    suggest_title: unsafe extern "C" fn(*const RawPlugin, *const c_char),
    show: unsafe extern "C" fn(*const RawPlugin) -> bool,
    hide: unsafe extern "C" fn(*const RawPlugin) -> bool,
}

unsafe extern "C" fn host_get_extension(_: *const ClapHost, _: *const c_char) -> *const c_void {
    null()
}

unsafe extern "C" fn host_request(_: *const ClapHost) {}

fn c_str(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: CLAP strings are NUL-terminated and owned by the plugin.
    unsafe { CStr::from_ptr(p) }
        .to_string_lossy()
        .trim()
        .to_string()
}

/// Loaded CLAP binary: `entry.init` on open, `entry.deinit` on drop.
struct Module {
    entry: *const ClapEntry,
    factory: *const PluginFactory,
    _lib: libloading::Library,
}

impl Module {
    fn open(path: &Path) -> std::result::Result<Self, String> {
        // SAFETY: loading a plugin runs its DllMain; inherent to in-process hosting.
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
        // SAFETY: `clap_entry` is an exported data symbol of type `clap_plugin_entry_t`.
        let entry = unsafe { lib.get::<*const ClapEntry>(b"clap_entry\0") }
            .map(|s| *s)
            .map_err(|_| "no clap_entry export".to_string())?;
        // SAFETY: non-null entry points to the plugin's static entry struct.
        let entry_ref = unsafe { entry.as_ref() }.ok_or("null clap_entry")?;
        if entry_ref.version.major < 1 {
            return Err("incompatible CLAP version".into());
        }
        let path_c = std::ffi::CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| "path contains NUL".to_string())?;
        // SAFETY: init/get_factory per the CLAP entry contract.
        unsafe {
            if !(entry_ref.init)(path_c.as_ptr()) {
                return Err("clap_entry.init failed".into());
            }
            let factory =
                (entry_ref.get_factory)(c"clap.plugin-factory".as_ptr()) as *const PluginFactory;
            if factory.is_null() {
                (entry_ref.deinit)();
                return Err("no clap.plugin-factory".into());
            }
            Ok(Self {
                entry,
                factory,
                _lib: lib,
            })
        }
    }

    /// (descriptor id, name, vendor, is effect)
    fn descriptors(&self) -> Vec<(String, String, String, bool)> {
        let f = self.factory;
        let mut out = Vec::new();
        // SAFETY: live factory; descriptors are static plugin data.
        unsafe {
            for i in 0..((*f).get_plugin_count)(f).min(256) {
                let Some(d) = ((*f).get_plugin_descriptor)(f, i).as_ref() else {
                    continue;
                };
                let mut features = Vec::new();
                let mut p = d.features;
                while !p.is_null() && !(*p).is_null() && features.len() < 64 {
                    features.push(c_str(*p));
                    p = p.add(1);
                }
                let instrument = features.iter().any(|f| f == "instrument");
                let effect = features.iter().any(|f| f == "audio-effect");
                out.push((
                    c_str(d.id),
                    c_str(d.name),
                    c_str(d.vendor),
                    effect || !instrument,
                ));
            }
        }
        out
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: balances `init`.
        unsafe { ((*self.entry).deinit)() };
    }
}

/// Validates a `.clap` binary and lists its effect plugins.
pub fn probe(path: &Path) -> Vec<PluginDescriptor> {
    let Ok(module) = Module::open(path) else {
        return Vec::new();
    };
    module
        .descriptors()
        .into_iter()
        .filter(|d| d.3 && !d.0.is_empty())
        .map(|(id, name, vendor, _)| PluginDescriptor {
            id: format!("{ID_PREFIX}{id}"),
            name,
            vendor,
            format: PluginFormat::Clap,
            path: path.to_string_lossy().into_owned(),
        })
        .collect()
}

/// Fixed-capacity input event list (param value events only).
struct EventQueue {
    events: [ParamValueEvent; MAX_EVENTS],
    count: usize,
}

impl EventQueue {
    fn set(&mut self, id: u32, value: f64) {
        if let Some(e) = self.events[..self.count]
            .iter_mut()
            .find(|e| e.param_id == id)
        {
            e.value = value;
        } else if self.count < MAX_EVENTS {
            self.events[self.count].param_id = id;
            self.events[self.count].value = value;
            self.count += 1;
        }
    }
}

unsafe extern "C" fn in_events_size(list: *const InputEvents) -> u32 {
    unsafe { (*((*list).ctx as *const EventQueue)).count as u32 }
}

unsafe extern "C" fn in_events_get(list: *const InputEvents, index: u32) -> *const EventHeader {
    let q = unsafe { &*((*list).ctx as *const EventQueue) };
    match q.events[..q.count].get(index as usize) {
        Some(e) => &e.header,
        None => null(),
    }
}

unsafe extern "C" fn out_events_push(_: *const OutputEvents, _: *const EventHeader) -> bool {
    true
}

const IN_L: usize = 0;
const IN_R: usize = 1;
const OUT_L: usize = 2;
const OUT_R: usize = 3;
const SILENCE: usize = 4;
const TRASH: usize = 5;

/// Live CLAP effect. Buffers and the event queue are pre-allocated.
pub struct ClapPlugin {
    name: String,
    plugin: *const RawPlugin,
    params: *const ParamsExt,
    gui: *const GuiExt,
    ports: *const AudioPortsExt,
    active: bool,
    started: bool,
    _host: Box<ClapHost>,
    events: Box<EventQueue>,
    in_events: Box<InputEvents>,
    out_events: Box<OutputEvents>,
    max_block: usize,
    main_in: usize,
    main_out: usize,
    audio: Vec<Vec<f32>>,
    in_ptrs: Vec<Vec<*mut f32>>,
    out_ptrs: Vec<Vec<*mut f32>>,
    inputs: Vec<AudioBuffer>,
    outputs: Vec<AudioBuffer>,
    // Declared last: deinit/unload after the plugin is destroyed in `Drop`.
    _module: Module,
}

// SAFETY: processing is serialized by the rack lock; GUI calls run on the editor thread.
unsafe impl Send for ClapPlugin {}

impl ClapPlugin {
    pub fn load(path: &str, plugin_id: &str, sample_rate: u32, max_block: u32) -> Result<Self> {
        let module = Module::open(Path::new(path)).map_err(|e| plugin_error(path, e))?;
        let descriptors = module.descriptors();
        let wanted = plugin_id.strip_prefix(ID_PREFIX).unwrap_or(plugin_id);
        let (id, name, _, _) = descriptors
            .iter()
            .find(|d| d.0 == wanted)
            .or_else(|| descriptors.iter().find(|d| d.3))
            .cloned()
            .ok_or_else(|| plugin_error(path, "no CLAP effect in this file"))?;
        let host = Box::new(ClapHost {
            version: HOST_VERSION,
            host_data: null_mut(),
            name: c"Audiorist".as_ptr(),
            vendor: c"Chryypt".as_ptr(),
            url: c"".as_ptr(),
            host_version: c"0.1.0".as_ptr(),
            get_extension: host_get_extension,
            request_restart: host_request,
            request_process: host_request,
            request_callback: host_request,
        });
        let mut events = Box::new(EventQueue {
            events: [ParamValueEvent {
                header: EventHeader {
                    size: std::mem::size_of::<ParamValueEvent>() as u32,
                    time: 0,
                    space_id: 0,
                    event_type: EVENT_PARAM_VALUE,
                    flags: 0,
                },
                param_id: 0,
                cookie: null_mut(),
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value: 0.0,
            }; MAX_EVENTS],
            count: 0,
        });
        let in_events = Box::new(InputEvents {
            ctx: &mut *events as *mut EventQueue as *mut c_void,
            size: in_events_size,
            get: in_events_get,
        });
        let id_c = std::ffi::CString::new(id).map_err(|_| plugin_error(path, "bad plugin id"))?;
        // SAFETY: live factory; `host` is boxed and outlives the plugin.
        let plugin = unsafe {
            let f = module.factory;
            ((*f).create_plugin)(f, &*host, id_c.as_ptr())
        };
        if plugin.is_null() {
            return Err(plugin_error(path, "create_plugin returned null"));
        }
        // SAFETY: freshly created plugin; `init` must precede everything else.
        if !unsafe { ((*plugin).init)(plugin) } {
            // SAFETY: destroy is valid after a failed init.
            unsafe { ((*plugin).destroy)(plugin) };
            return Err(plugin_error(path, "clap_plugin.init failed"));
        }
        // SAFETY: get_extension is valid after init.
        let ext = |id: &CStr| unsafe { ((*plugin).get_extension)(plugin, id.as_ptr()) };
        let mut this = Self {
            name,
            plugin,
            params: ext(c"clap.params").cast(),
            gui: ext(c"clap.gui").cast(),
            ports: ext(c"clap.audio-ports").cast(),
            active: false,
            started: false,
            _host: host,
            events,
            in_events,
            out_events: Box::new(OutputEvents {
                ctx: null_mut(),
                try_push: out_events_push,
            }),
            max_block: 0,
            main_in: 0,
            main_out: 0,
            audio: Vec::new(),
            in_ptrs: Vec::new(),
            out_ptrs: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            _module: module,
        };
        this.activate(sample_rate, max_block)
            .map_err(|e| plugin_error(path, e))?;
        Ok(this)
    }

    fn port_channels(&self, is_input: bool) -> Vec<usize> {
        let Some(ports) = (unsafe { self.ports.as_ref() }) else {
            return vec![2];
        };
        // SAFETY: live plugin + extension.
        unsafe {
            (0..(ports.count)(self.plugin, is_input).min(MAX_PORTS))
                .map(|i| {
                    let mut info: AudioPortInfo = std::mem::zeroed();
                    if (ports.get)(self.plugin, i, is_input, &mut info) {
                        (info.channel_count as usize).min(MAX_PORT_CHANNELS)
                    } else {
                        0
                    }
                })
                .collect()
        }
    }

    fn activate(
        &mut self,
        sample_rate: u32,
        max_block: u32,
    ) -> std::result::Result<(), &'static str> {
        let block = max_block.clamp(1, 16_384) as usize;
        let in_ch = self.port_channels(true);
        let out_ch = self.port_channels(false);
        if out_ch.first().copied().unwrap_or(0) == 0 {
            return Err("plugin has no audio output port");
        }
        self.max_block = block;
        self.audio = vec![vec![0.0; block]; 6];
        let ptr: Vec<*mut f32> = self.audio.iter_mut().map(|b| b.as_mut_ptr()).collect();
        let route = |main: [usize; 2], spare: usize, chans: &[usize]| -> Vec<Vec<*mut f32>> {
            chans
                .iter()
                .enumerate()
                .map(|(port, &n)| {
                    (0..n)
                        .map(|ch| match (port, ch) {
                            (0, 0) => ptr[main[0]],
                            (0, 1) => ptr[main[1]],
                            _ => ptr[spare],
                        })
                        .collect()
                })
                .collect()
        };
        self.in_ptrs = route([IN_L, IN_R], SILENCE, &in_ch);
        self.out_ptrs = route([OUT_L, OUT_R], TRASH, &out_ch);
        let buffer = |ptrs: &mut Vec<*mut f32>| AudioBuffer {
            data32: ptrs.as_mut_ptr(),
            data64: null_mut(),
            channel_count: ptrs.len() as u32,
            latency: 0,
            constant_mask: 0,
        };
        self.inputs = self.in_ptrs.iter_mut().map(buffer).collect();
        self.outputs = self.out_ptrs.iter_mut().map(buffer).collect();
        self.main_in = in_ch.first().copied().unwrap_or(0);
        self.main_out = out_ch[0];
        // SAFETY: live plugin, main-thread call.
        self.active = unsafe {
            ((*self.plugin).activate)(self.plugin, f64::from(sample_rate), 1, block as u32)
        };
        if self.active {
            Ok(())
        } else {
            Err("clap_plugin.activate failed")
        }
    }

    fn deactivate(&mut self) {
        // SAFETY: live plugin; stop_processing precedes deactivate.
        unsafe {
            if self.started {
                ((*self.plugin).stop_processing)(self.plugin);
                self.started = false;
            }
            if self.active {
                ((*self.plugin).deactivate)(self.plugin);
                self.active = false;
            }
        }
    }

    /// Normalizes a plain CLAP value against the parameter range.
    fn param_range(&self, id: u32) -> Option<(f64, f64)> {
        let params = unsafe { self.params.as_ref() }?;
        // SAFETY: live plugin + extension.
        unsafe {
            for i in 0..(params.count)(self.plugin).min(1 << 16) {
                let mut info: ParamInfo = std::mem::zeroed();
                if (params.get_info)(self.plugin, i, &mut info) && info.id == id {
                    return Some((info.min_value, info.max_value));
                }
            }
        }
        None
    }
}

impl PluginInstance for ClapPlugin {
    fn name(&self) -> &str {
        &self.name
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len()).min(self.max_block);
        if n == 0 || !self.active {
            return;
        }
        if !self.started {
            // SAFETY: audio-thread call on an activated plugin.
            self.started = unsafe { ((*self.plugin).start_processing)(self.plugin) };
            if !self.started {
                return;
            }
        }
        if self.main_in == 1 {
            for ((d, l), r) in self.audio[IN_L][..n].iter_mut().zip(&*left).zip(&*right) {
                *d = 0.5 * (l + r);
            }
        } else {
            self.audio[IN_L][..n].copy_from_slice(&left[..n]);
            self.audio[IN_R][..n].copy_from_slice(&right[..n]);
        }
        self.audio[SILENCE][..n].fill(0.0);
        let process = ClapProcess {
            steady_time: -1,
            frames_count: n as u32,
            transport: null(),
            audio_inputs: self.inputs.as_ptr(),
            audio_outputs: self.outputs.as_mut_ptr(),
            audio_inputs_count: self.inputs.len() as u32,
            audio_outputs_count: self.outputs.len() as u32,
            in_events: &*self.in_events,
            out_events: &*self.out_events,
        };
        // SAFETY: buffers hold `max_block` samples and outlive the call.
        let status = unsafe { ((*self.plugin).process)(self.plugin, &process) };
        self.events.count = 0;
        if status == 0 {
            return;
        }
        left[..n].copy_from_slice(&self.audio[OUT_L][..n]);
        let r = if self.main_out >= 2 { OUT_R } else { OUT_L };
        right[..n].copy_from_slice(&self.audio[r][..n]);
        sanitize_block(&mut left[..n]);
        sanitize_block(&mut right[..n]);
    }

    fn set_format(&mut self, sample_rate: u32, max_block: u32) -> Result<()> {
        self.deactivate();
        self.activate(sample_rate, max_block)
            .map_err(|e| plugin_error(&self.name, e))
    }

    fn parameters(&mut self) -> Vec<PluginParamValue> {
        let Some(params) = (unsafe { self.params.as_ref() }) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // SAFETY: live plugin + extension.
        unsafe {
            for i in 0..(params.count)(self.plugin).min(1 << 16) {
                if out.len() >= MAX_PLUGIN_PARAMS {
                    break;
                }
                let mut info: ParamInfo = std::mem::zeroed();
                let mut value = 0.0;
                if !(params.get_info)(self.plugin, i, &mut info)
                    || info.flags & (PARAM_IS_HIDDEN | PARAM_IS_READONLY) != 0
                    || !(params.get_value)(self.plugin, info.id, &mut value)
                {
                    continue;
                }
                let span = info.max_value - info.min_value;
                let norm = if span > 0.0 {
                    (value - info.min_value) / span
                } else {
                    0.0
                };
                out.push(PluginParamValue {
                    id: info.id,
                    name: c_buf_to_string(&info.name),
                    normalized: if norm.is_finite() {
                        norm.clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    },
                });
            }
        }
        out
    }

    fn set_parameter(&mut self, id: u32, normalized: f32) {
        if !normalized.is_finite() {
            return;
        }
        if let Some((min, max)) = self.param_range(id) {
            let plain = min + (max - min) * f64::from(normalized.clamp(0.0, 1.0));
            self.events.set(id, plain);
        }
    }

    fn editor(&mut self) -> Option<Box<dyn PluginEditor>> {
        if self.gui.is_null() {
            return None;
        }
        Some(Box::new(ClapEditor {
            plugin: self.plugin,
            gui: self.gui,
            created: false,
        }))
    }
}

impl Drop for ClapPlugin {
    fn drop(&mut self) {
        self.deactivate();
        // SAFETY: plugin destroyed exactly once; `module` unloads afterwards.
        unsafe { ((*self.plugin).destroy)(self.plugin) };
    }
}

/// `clap.gui` embedded (non-floating) win32 editor.
struct ClapEditor {
    plugin: *const RawPlugin,
    gui: *const GuiExt,
    created: bool,
}

// SAFETY: used only on the editor GUI thread; the plugin outlives the editor.
unsafe impl Send for ClapEditor {}

impl ClapEditor {
    fn ensure_created(&mut self) -> bool {
        if !self.created {
            let api = c"win32".as_ptr();
            // SAFETY: live plugin + gui extension, main-thread calls.
            self.created = unsafe {
                ((*self.gui).is_api_supported)(self.plugin, api, false)
                    && ((*self.gui).create)(self.plugin, api, false)
            };
        }
        self.created
    }
}

impl PluginEditor for ClapEditor {
    fn size(&mut self) -> Option<(i32, i32)> {
        if !self.ensure_created() {
            return None;
        }
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: created gui.
        let ok = unsafe { ((*self.gui).get_size)(self.plugin, &mut w, &mut h) };
        (ok && w > 0 && h > 0).then_some((w.min(8192) as i32, h.min(8192) as i32))
    }

    fn open(&mut self, parent: isize) -> bool {
        if !self.ensure_created() {
            return false;
        }
        let window = ClapWindow {
            api: c"win32".as_ptr(),
            handle: parent as *mut c_void,
        };
        // SAFETY: created gui; `window` is read during the call only.
        unsafe { ((*self.gui).set_parent)(self.plugin, &window) && ((*self.gui).show)(self.plugin) }
    }

    fn close(&mut self) {
        if self.created {
            // SAFETY: created gui, destroyed exactly once.
            unsafe {
                ((*self.gui).hide)(self.plugin);
                ((*self.gui).destroy)(self.plugin);
            }
            self.created = false;
        }
    }
}

impl Drop for ClapEditor {
    fn drop(&mut self) {
        self.close();
    }
}
