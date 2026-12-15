//! VST3 host over the raw COM ABI (Windows x64, `extern "system"` vtables).
//!
//! Lifecycle: `InitDll` → `GetPluginFactory` → IComponent (+IAudioProcessor) →
//! IEditController (same object or `getControllerClassId`) → IConnectionPoint connect →
//! bus arrangements → `setupProcessing` → `setActive(1)` → `setProcessing(1)` → `process`.
//! Teardown runs in reverse, then `ExitDll` and the library unload.

use std::ffi::{c_char, c_void};
use std::fmt::Write as _;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};

use parking_lot::Mutex;

use crate::domain::models::{PluginDescriptor, PluginFormat, PluginParamValue, MAX_PLUGIN_PARAMS};
use crate::error::Result;

use super::{
    c_buf_to_string, plugin_error, sanitize_block, utf16_buf_to_string, PluginEditor,
    PluginInstance,
};

type TResult = i32;
type Tuid = [u8; 16];
type This = *mut c_void;

const RESULT_OK: TResult = 0;
const RESULT_FALSE: TResult = 1;
const NO_INTERFACE: TResult = 0x8000_4002_u32 as i32;

/// COM-compatible (Windows) TUID byte layout of `INLINE_UID(l1, l2, l3, l4)`.
const fn iid(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    let a = l1.to_le_bytes();
    let b = ((l2 >> 16) as u16).to_le_bytes();
    let c = ((l2 & 0xffff) as u16).to_le_bytes();
    let d = l3.to_be_bytes();
    let e = l4.to_be_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], e[0], e[1], e[2],
        e[3],
    ]
}

const FUNKNOWN_IID: Tuid = iid(0x0000_0000, 0x0000_0000, 0xC000_0000, 0x0000_0046);
const IPLUGIN_FACTORY2_IID: Tuid = iid(0x0007_B650, 0xF24B_4C0B, 0xA464_EDB9, 0xF00B_2ABB);
const ICOMPONENT_IID: Tuid = iid(0xE831_FF31, 0xF2D5_4301, 0x928E_BBEE, 0x2569_7802);
const IAUDIO_PROCESSOR_IID: Tuid = iid(0x4204_3F99, 0xB7DA_453C, 0xA569_E79D, 0x9AAE_C33D);
const IEDIT_CONTROLLER_IID: Tuid = iid(0xDCD7_BBE3, 0x7742_448D, 0xA874_AACC, 0x979C_759E);
const IHOST_APPLICATION_IID: Tuid = iid(0x58E5_95CC, 0xDB2D_4969, 0x8B6A_AF8C, 0x36A6_64E5);
const ICOMPONENT_HANDLER_IID: Tuid = iid(0x93A0_BEA3, 0x0BD0_45DB, 0x8E89_0B0C, 0xC1E4_6AC6);
const ICONNECTION_POINT_IID: Tuid = iid(0x70A4_156F, 0x6E6E_4026, 0x9891_48BF, 0xAA60_D8D1);
const IPARAMETER_CHANGES_IID: Tuid = iid(0xA477_9663, 0x0BB6_4A56, 0xB443_84A8, 0x466F_EB9D);
const IPARAM_VALUE_QUEUE_IID: Tuid = iid(0x0126_3A18, 0xED07_4F6F, 0x98C9_D356, 0x4686_F9BA);
const IPLUG_FRAME_IID: Tuid = iid(0x367F_AF01, 0xAFA9_4693, 0x8D4D_A2A0, 0xED08_82A3);

const AUDIO_MODULE_CLASS: &str = "Audio Module Class";
const MEDIA_AUDIO: i32 = 0;
const DIR_INPUT: i32 = 0;
const DIR_OUTPUT: i32 = 1;
const SPEAKER_STEREO: u64 = 0x3;
const SPEAKER_MONO: u64 = 1 << 19;
const PROCESS_REALTIME: i32 = 0;
const SAMPLE_32: i32 = 0;
const PARAM_READ_ONLY: i32 = 1 << 1;
const PARAM_HIDDEN: i32 = 1 << 4;
const MAX_CHANGES: usize = 64;
const MAX_BUSES: i32 = 16;
const MAX_BUS_CHANNELS: usize = 32;
const CTX_PLAYING: u32 = 1 << 1;
const CTX_TEMPO_VALID: u32 = 1 << 10;
const CTX_TIME_SIG_VALID: u32 = 1 << 13;

// --- ABI mirrors (field names follow the SDK; unread fields exist for layout) ---

#[repr(C)]
#[allow(dead_code)]
struct PFactoryInfo {
    vendor: [u8; 64],
    url: [u8; 256],
    email: [u8; 128],
    flags: i32,
}

#[repr(C)]
#[allow(dead_code)]
struct PClassInfo {
    cid: Tuid,
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
}

#[repr(C)]
#[allow(dead_code)]
struct PClassInfo2 {
    cid: Tuid,
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
    class_flags: u32,
    sub_categories: [u8; 128],
    vendor: [u8; 64],
    version: [u8; 64],
    sdk_version: [u8; 64],
}

#[repr(C)]
#[allow(dead_code)]
struct BusInfo {
    media_type: i32,
    direction: i32,
    channel_count: i32,
    name: [u16; 128],
    bus_type: i32,
    flags: u32,
}

#[repr(C)]
struct ProcessSetup {
    process_mode: i32,
    symbolic_sample_size: i32,
    max_samples_per_block: i32,
    sample_rate: f64,
}

#[repr(C)]
struct AudioBusBuffers {
    num_channels: i32,
    silence_flags: u64,
    buffers: *mut *mut f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessContext {
    state: u32,
    sample_rate: f64,
    project_time_samples: i64,
    system_time_ns: i64,
    continuous_time_samples: i64,
    project_time_music: f64,
    bar_position_music: f64,
    cycle_start_music: f64,
    cycle_end_music: f64,
    tempo: f64,
    time_sig_numerator: i32,
    time_sig_denominator: i32,
    chord: [i16; 2],
    smpte_offset_subframes: i32,
    frame_rate: [u32; 2],
    samples_to_next_clock: i32,
}

impl ProcessContext {
    fn new(sample_rate: u32) -> Self {
        Self {
            state: CTX_PLAYING | CTX_TEMPO_VALID | CTX_TIME_SIG_VALID,
            sample_rate: f64::from(sample_rate.max(1)),
            project_time_samples: 0,
            system_time_ns: 0,
            continuous_time_samples: 0,
            project_time_music: 0.0,
            bar_position_music: 0.0,
            cycle_start_music: 0.0,
            cycle_end_music: 0.0,
            tempo: 120.0,
            time_sig_numerator: 4,
            time_sig_denominator: 4,
            chord: [0; 2],
            smpte_offset_subframes: 0,
            frame_rate: [0; 2],
            samples_to_next_clock: 0,
        }
    }

    fn advance(&mut self, samples: usize) {
        let delta = samples as i64;
        self.project_time_samples = self.project_time_samples.wrapping_add(delta);
        self.continuous_time_samples = self.continuous_time_samples.wrapping_add(delta);
    }
}

#[repr(C)]
struct ProcessData {
    process_mode: i32,
    symbolic_sample_size: i32,
    num_samples: i32,
    num_inputs: i32,
    num_outputs: i32,
    inputs: *mut AudioBusBuffers,
    outputs: *mut AudioBusBuffers,
    input_parameter_changes: This,
    output_parameter_changes: This,
    input_events: This,
    output_events: This,
    process_context: This,
}

#[repr(C)]
#[allow(dead_code)]
struct ParameterInfo {
    id: u32,
    title: [u16; 128],
    short_title: [u16; 128],
    units: [u16; 128],
    step_count: i32,
    default_normalized_value: f64,
    unit_id: i32,
    flags: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ViewRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct UnknownVtbl {
    query_interface: unsafe extern "system" fn(This, *const Tuid, *mut This) -> TResult,
    add_ref: unsafe extern "system" fn(This) -> u32,
    release: unsafe extern "system" fn(This) -> u32,
}

#[repr(C)]
#[allow(dead_code)]
struct FactoryVtbl {
    unknown: UnknownVtbl,
    get_factory_info: unsafe extern "system" fn(This, *mut PFactoryInfo) -> TResult,
    count_classes: unsafe extern "system" fn(This) -> i32,
    get_class_info: unsafe extern "system" fn(This, i32, *mut PClassInfo) -> TResult,
    create_instance:
        unsafe extern "system" fn(This, *const c_char, *const c_char, *mut This) -> TResult,
}

#[repr(C)]
struct Factory2Vtbl {
    base: FactoryVtbl,
    get_class_info2: unsafe extern "system" fn(This, i32, *mut PClassInfo2) -> TResult,
}

#[repr(C)]
#[allow(dead_code)]
struct ComponentVtbl {
    unknown: UnknownVtbl,
    initialize: unsafe extern "system" fn(This, This) -> TResult,
    terminate: unsafe extern "system" fn(This) -> TResult,
    get_controller_class_id: unsafe extern "system" fn(This, *mut Tuid) -> TResult,
    set_io_mode: unsafe extern "system" fn(This, i32) -> TResult,
    get_bus_count: unsafe extern "system" fn(This, i32, i32) -> i32,
    get_bus_info: unsafe extern "system" fn(This, i32, i32, i32, *mut BusInfo) -> TResult,
    get_routing_info: unsafe extern "system" fn(This, This, This) -> TResult,
    activate_bus: unsafe extern "system" fn(This, i32, i32, i32, u8) -> TResult,
    set_active: unsafe extern "system" fn(This, u8) -> TResult,
    set_state: unsafe extern "system" fn(This, This) -> TResult,
    get_state: unsafe extern "system" fn(This, This) -> TResult,
}

#[repr(C)]
#[allow(dead_code)]
struct ProcessorVtbl {
    unknown: UnknownVtbl,
    set_bus_arrangements: unsafe extern "system" fn(This, *mut u64, i32, *mut u64, i32) -> TResult,
    get_bus_arrangement: unsafe extern "system" fn(This, i32, i32, *mut u64) -> TResult,
    can_process_sample_size: unsafe extern "system" fn(This, i32) -> TResult,
    get_latency_samples: unsafe extern "system" fn(This) -> u32,
    setup_processing: unsafe extern "system" fn(This, *mut ProcessSetup) -> TResult,
    set_processing: unsafe extern "system" fn(This, u8) -> TResult,
    process: unsafe extern "system" fn(This, *mut ProcessData) -> TResult,
    get_tail_samples: unsafe extern "system" fn(This) -> u32,
}

#[repr(C)]
#[allow(dead_code)]
struct ControllerVtbl {
    unknown: UnknownVtbl,
    initialize: unsafe extern "system" fn(This, This) -> TResult,
    terminate: unsafe extern "system" fn(This) -> TResult,
    set_component_state: unsafe extern "system" fn(This, This) -> TResult,
    set_state: unsafe extern "system" fn(This, This) -> TResult,
    get_state: unsafe extern "system" fn(This, This) -> TResult,
    get_parameter_count: unsafe extern "system" fn(This) -> i32,
    get_parameter_info: unsafe extern "system" fn(This, i32, *mut ParameterInfo) -> TResult,
    get_param_string_by_value: unsafe extern "system" fn(This, u32, f64, *mut u16) -> TResult,
    get_param_value_by_string: unsafe extern "system" fn(This, u32, *mut u16, *mut f64) -> TResult,
    normalized_param_to_plain: unsafe extern "system" fn(This, u32, f64) -> f64,
    plain_param_to_normalized: unsafe extern "system" fn(This, u32, f64) -> f64,
    get_param_normalized: unsafe extern "system" fn(This, u32) -> f64,
    set_param_normalized: unsafe extern "system" fn(This, u32, f64) -> TResult,
    set_component_handler: unsafe extern "system" fn(This, This) -> TResult,
    create_view: unsafe extern "system" fn(This, *const c_char) -> This,
}

#[repr(C)]
#[allow(dead_code)]
struct PlugViewVtbl {
    unknown: UnknownVtbl,
    is_platform_type_supported: unsafe extern "system" fn(This, *const c_char) -> TResult,
    attached: unsafe extern "system" fn(This, This, *const c_char) -> TResult,
    removed: unsafe extern "system" fn(This) -> TResult,
    on_wheel: unsafe extern "system" fn(This, f32) -> TResult,
    on_key_down: unsafe extern "system" fn(This, u16, i16, i16) -> TResult,
    on_key_up: unsafe extern "system" fn(This, u16, i16, i16) -> TResult,
    get_size: unsafe extern "system" fn(This, *mut ViewRect) -> TResult,
    on_size: unsafe extern "system" fn(This, *mut ViewRect) -> TResult,
    on_focus: unsafe extern "system" fn(This, u8) -> TResult,
    set_frame: unsafe extern "system" fn(This, This) -> TResult,
    can_resize: unsafe extern "system" fn(This) -> TResult,
    check_size_constraint: unsafe extern "system" fn(This, *mut ViewRect) -> TResult,
}

#[repr(C)]
#[allow(dead_code)]
struct ConnectionPointVtbl {
    unknown: UnknownVtbl,
    connect: unsafe extern "system" fn(This, This) -> TResult,
    disconnect: unsafe extern "system" fn(This, This) -> TResult,
    notify: unsafe extern "system" fn(This, This) -> TResult,
}

/// # Safety
/// `obj` must be a live COM object whose vtable starts with `V`'s layout.
unsafe fn vt<'a, V>(obj: This) -> &'a V {
    unsafe { &**(obj as *const *const V) }
}

unsafe fn release(obj: This) {
    if !obj.is_null() {
        unsafe { (vt::<UnknownVtbl>(obj).release)(obj) };
    }
}

unsafe fn query(obj: This, iid: &Tuid) -> This {
    let mut out = null_mut();
    if obj.is_null() {
        return out;
    }
    let ok = unsafe { (vt::<UnknownVtbl>(obj).query_interface)(obj, iid, &mut out) } == RESULT_OK;
    if ok {
        out
    } else {
        null_mut()
    }
}

fn zeroed<T>() -> T {
    // SAFETY: only used for the plain-data ABI structs above (all-zero is valid).
    unsafe { std::mem::zeroed() }
}

// --- Host-side COM objects (static vtables; lifetime owned by `Vst3Plugin`) ---

unsafe extern "system" fn host_add_ref(_: This) -> u32 {
    1
}

unsafe extern "system" fn host_release(_: This) -> u32 {
    1
}

unsafe fn query_self(this: This, iid: *const Tuid, obj: *mut This, own: &Tuid) -> TResult {
    if obj.is_null() {
        return NO_INTERFACE;
    }
    let hit = !iid.is_null() && unsafe { *iid == FUNKNOWN_IID || *iid == *own };
    unsafe { *obj = if hit { this } else { null_mut() } };
    if hit {
        RESULT_OK
    } else {
        NO_INTERFACE
    }
}

macro_rules! host_unknown {
    ($qi:ident, $iid:expr) => {{
        unsafe extern "system" fn $qi(this: This, iid: *const Tuid, obj: *mut This) -> TResult {
            unsafe { query_self(this, iid, obj, &$iid) }
        }
        UnknownVtbl {
            query_interface: $qi,
            add_ref: host_add_ref,
            release: host_release,
        }
    }};
}

#[repr(C)]
struct HostApplicationVtbl {
    unknown: UnknownVtbl,
    get_name: unsafe extern "system" fn(This, *mut u16) -> TResult,
    create_instance: unsafe extern "system" fn(This, *mut Tuid, *mut Tuid, *mut This) -> TResult,
}

#[repr(C)]
struct HostApplication {
    vtbl: &'static HostApplicationVtbl,
}

unsafe extern "system" fn host_get_name(_: This, name: *mut u16) -> TResult {
    if name.is_null() {
        return RESULT_FALSE;
    }
    for (i, c) in "Audiorist".encode_utf16().chain([0]).enumerate() {
        unsafe { *name.add(i) = c };
    }
    RESULT_OK
}

unsafe extern "system" fn host_create_instance(
    _: This,
    _: *mut Tuid,
    _: *mut Tuid,
    obj: *mut This,
) -> TResult {
    if !obj.is_null() {
        unsafe { *obj = null_mut() };
    }
    RESULT_FALSE
}

static HOST_APPLICATION_VTBL: HostApplicationVtbl = HostApplicationVtbl {
    unknown: host_unknown!(host_application_qi, IHOST_APPLICATION_IID),
    get_name: host_get_name,
    create_instance: host_create_instance,
};

#[repr(C)]
struct ComponentHandlerVtbl {
    unknown: UnknownVtbl,
    begin_edit: unsafe extern "system" fn(This, u32) -> TResult,
    perform_edit: unsafe extern "system" fn(This, u32, f64) -> TResult,
    end_edit: unsafe extern "system" fn(This, u32) -> TResult,
    restart_component: unsafe extern "system" fn(This, i32) -> TResult,
}

/// Receives GUI edits (`performEdit`, GUI thread) and queues them for the audio thread.
#[repr(C)]
struct ComponentHandler {
    vtbl: &'static ComponentHandlerVtbl,
    edits: Mutex<rtrb::Producer<(u32, f64)>>,
}

unsafe extern "system" fn handler_edit_gesture(_: This, _: u32) -> TResult {
    RESULT_OK
}

unsafe extern "system" fn handler_perform_edit(this: This, id: u32, value: f64) -> TResult {
    let handler = unsafe { &*(this as *const ComponentHandler) };
    let _ = handler.edits.lock().push((id, value));
    RESULT_OK
}

unsafe extern "system" fn handler_restart(_: This, _: i32) -> TResult {
    RESULT_OK
}

static COMPONENT_HANDLER_VTBL: ComponentHandlerVtbl = ComponentHandlerVtbl {
    unknown: host_unknown!(component_handler_qi, ICOMPONENT_HANDLER_IID),
    begin_edit: handler_edit_gesture,
    perform_edit: handler_perform_edit,
    end_edit: handler_edit_gesture,
    restart_component: handler_restart,
};

#[repr(C)]
struct ParamValueQueueVtbl {
    unknown: UnknownVtbl,
    get_parameter_id: unsafe extern "system" fn(This) -> u32,
    get_point_count: unsafe extern "system" fn(This) -> i32,
    get_point: unsafe extern "system" fn(This, i32, *mut i32, *mut f64) -> TResult,
    add_point: unsafe extern "system" fn(This, i32, f64, *mut i32) -> TResult,
}

/// One parameter change with a single point at sample offset 0.
#[repr(C)]
#[derive(Clone, Copy)]
struct ParamQueue {
    vtbl: &'static ParamValueQueueVtbl,
    id: u32,
    value: f64,
}

unsafe extern "system" fn queue_id(this: This) -> u32 {
    unsafe { (*(this as *const ParamQueue)).id }
}

unsafe extern "system" fn queue_point_count(_: This) -> i32 {
    1
}

unsafe extern "system" fn queue_get_point(
    this: This,
    index: i32,
    offset: *mut i32,
    value: *mut f64,
) -> TResult {
    if index != 0 || offset.is_null() || value.is_null() {
        return RESULT_FALSE;
    }
    unsafe {
        *offset = 0;
        *value = (*(this as *const ParamQueue)).value;
    }
    RESULT_OK
}

unsafe extern "system" fn queue_add_point(_: This, _: i32, _: f64, _: *mut i32) -> TResult {
    RESULT_FALSE
}

static PARAM_VALUE_QUEUE_VTBL: ParamValueQueueVtbl = ParamValueQueueVtbl {
    unknown: host_unknown!(param_queue_qi, IPARAM_VALUE_QUEUE_IID),
    get_parameter_id: queue_id,
    get_point_count: queue_point_count,
    get_point: queue_get_point,
    add_point: queue_add_point,
};

#[repr(C)]
struct ParameterChangesVtbl {
    unknown: UnknownVtbl,
    get_parameter_count: unsafe extern "system" fn(This) -> i32,
    get_parameter_data: unsafe extern "system" fn(This, i32) -> This,
    add_parameter_data: unsafe extern "system" fn(This, *const u32, *mut i32) -> This,
}

/// Fixed-capacity input parameter changes for one `process` call (no allocation).
#[repr(C)]
struct ParamChanges {
    vtbl: &'static ParameterChangesVtbl,
    count: usize,
    queues: [ParamQueue; MAX_CHANGES],
}

impl ParamChanges {
    fn new() -> Box<Self> {
        Box::new(Self {
            vtbl: &PARAMETER_CHANGES_VTBL,
            count: 0,
            queues: [ParamQueue {
                vtbl: &PARAM_VALUE_QUEUE_VTBL,
                id: 0,
                value: 0.0,
            }; MAX_CHANGES],
        })
    }

    fn set(&mut self, id: u32, value: f64) {
        let value = value.clamp(0.0, 1.0);
        if let Some(q) = self.queues[..self.count].iter_mut().find(|q| q.id == id) {
            q.value = value;
        } else if self.count < MAX_CHANGES {
            self.queues[self.count].id = id;
            self.queues[self.count].value = value;
            self.count += 1;
        }
    }
}

unsafe extern "system" fn changes_count(this: This) -> i32 {
    unsafe { (*(this as *const ParamChanges)).count as i32 }
}

unsafe extern "system" fn changes_data(this: This, index: i32) -> This {
    let changes = unsafe { &*(this as *const ParamChanges) };
    match usize::try_from(index) {
        Ok(i) if i < changes.count => std::ptr::addr_of!(changes.queues[i]) as This,
        _ => null_mut(),
    }
}

unsafe extern "system" fn changes_add(_: This, _: *const u32, index: *mut i32) -> This {
    if !index.is_null() {
        unsafe { *index = -1 };
    }
    null_mut()
}

static PARAMETER_CHANGES_VTBL: ParameterChangesVtbl = ParameterChangesVtbl {
    unknown: host_unknown!(param_changes_qi, IPARAMETER_CHANGES_IID),
    get_parameter_count: changes_count,
    get_parameter_data: changes_data,
    add_parameter_data: changes_add,
};

#[repr(C)]
struct PlugFrameVtbl {
    unknown: UnknownVtbl,
    resize_view: unsafe extern "system" fn(This, This, *mut ViewRect) -> TResult,
}

/// IPlugFrame: lets the editor resize its host window (GUI thread).
#[repr(C)]
struct PlugFrame {
    vtbl: &'static PlugFrameVtbl,
    hwnd: AtomicIsize,
}

unsafe extern "system" fn frame_resize_view(
    this: This,
    view: This,
    rect: *mut ViewRect,
) -> TResult {
    if view.is_null() || rect.is_null() {
        return RESULT_FALSE;
    }
    let frame = unsafe { &*(this as *const PlugFrame) };
    let r = unsafe { *rect };
    let hwnd = frame.hwnd.load(Ordering::Acquire);
    if hwnd != 0 {
        super::editor_window::resize_client(hwnd, r.right - r.left, r.bottom - r.top);
    }
    unsafe { (vt::<PlugViewVtbl>(view).on_size)(view, rect) };
    RESULT_OK
}

static PLUG_FRAME_VTBL: PlugFrameVtbl = PlugFrameVtbl {
    unknown: host_unknown!(plug_frame_qi, IPLUG_FRAME_IID),
    resize_view: frame_resize_view,
};

// --- Module (DLL + factory) ---

type ModuleFn = unsafe extern "system" fn() -> bool;
type GetFactoryFn = unsafe extern "system" fn() -> This;

struct ClassEntry {
    cid: Tuid,
    name: String,
    vendor: String,
    instrument: bool,
}

/// Loaded VST3 binary: `InitDll` on open, factory release + `ExitDll` on drop.
struct Module {
    factory: This,
    exit: Option<ModuleFn>,
    _lib: libloading::Library,
}

impl Module {
    fn open(path: &Path) -> std::result::Result<Self, String> {
        // SAFETY: loading a plugin runs its DllMain; inherent to in-process hosting.
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
        // SAFETY: export signatures follow the VST3 module ABI.
        let (init, exit, get_factory) = unsafe {
            let init = lib.get::<ModuleFn>(b"InitDll\0").ok().map(|s| *s);
            let exit = lib.get::<ModuleFn>(b"ExitDll\0").ok().map(|s| *s);
            let get = *lib
                .get::<GetFactoryFn>(b"GetPluginFactory\0")
                .map_err(|_| "no GetPluginFactory export".to_string())?;
            (init, exit, get)
        };
        if let Some(init) = init {
            // SAFETY: module entry, called once per load.
            if !unsafe { init() } {
                return Err("InitDll failed".into());
            }
        }
        // SAFETY: returns an owned IPluginFactory reference or null.
        let factory = unsafe { get_factory() };
        if factory.is_null() {
            if let Some(exit) = exit {
                // SAFETY: balances InitDll.
                unsafe { exit() };
            }
            return Err("GetPluginFactory returned null".into());
        }
        Ok(Self {
            factory,
            exit,
            _lib: lib,
        })
    }

    fn classes(&self) -> Vec<ClassEntry> {
        let f = self.factory;
        let mut out = Vec::new();
        // SAFETY: `f` is a live IPluginFactory; `f2` (if any) a live IPluginFactory2.
        unsafe {
            let fv = vt::<FactoryVtbl>(f);
            let mut info: PFactoryInfo = zeroed();
            let factory_vendor = if (fv.get_factory_info)(f, &mut info) == RESULT_OK {
                c_buf_to_string(&info.vendor)
            } else {
                String::new()
            };
            let f2 = query(f, &IPLUGIN_FACTORY2_IID);
            for i in 0..(fv.count_classes)(f).clamp(0, 256) {
                let mut ci: PClassInfo = zeroed();
                if (fv.get_class_info)(f, i, &mut ci) != RESULT_OK
                    || c_buf_to_string(&ci.category) != AUDIO_MODULE_CLASS
                {
                    continue;
                }
                let mut entry = ClassEntry {
                    cid: ci.cid,
                    name: c_buf_to_string(&ci.name),
                    vendor: factory_vendor.clone(),
                    instrument: false,
                };
                let mut ci2: PClassInfo2 = zeroed();
                if !f2.is_null() && (vt::<Factory2Vtbl>(f2).get_class_info2)(f2, i, &mut ci2) == 0 {
                    let vendor = c_buf_to_string(&ci2.vendor);
                    if !vendor.is_empty() {
                        entry.vendor = vendor;
                    }
                    let sub = c_buf_to_string(&ci2.sub_categories);
                    entry.instrument = sub.split('|').any(|s| s == "Instrument")
                        && !sub.split('|').any(|s| s == "Fx");
                }
                out.push(entry);
            }
            release(f2);
        }
        out
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: releases the factory reference from GetPluginFactory, then balances InitDll.
        unsafe {
            release(self.factory);
            if let Some(exit) = self.exit {
                exit();
            }
        }
    }
}

fn class_id_string(cid: &Tuid) -> String {
    let mut s = String::from("vst3:");
    for b in cid {
        let _ = write!(s, "{b:02X}");
    }
    s
}

/// Validates a VST3 binary and lists its audio effect classes (instruments are skipped).
pub fn probe(path: &Path) -> Vec<PluginDescriptor> {
    let Ok(module) = Module::open(path) else {
        return Vec::new();
    };
    module
        .classes()
        .into_iter()
        .filter(|c| !c.instrument)
        .map(|c| PluginDescriptor {
            id: class_id_string(&c.cid),
            name: c.name,
            vendor: c.vendor,
            format: PluginFormat::Vst3,
            path: path.to_string_lossy().into_owned(),
        })
        .collect()
}

// --- Plugin instance ---

const IN_L: usize = 0;
const IN_R: usize = 1;
const OUT_L: usize = 2;
const OUT_R: usize = 3;
const SILENCE: usize = 4;
const TRASH: usize = 5;

/// Live VST3 effect. Buffers, bus descriptors and parameter queues are pre-allocated.
pub struct Vst3Plugin {
    name: String,
    component: This,
    component_initialized: bool,
    processor: This,
    controller: This,
    controller_separate: bool,
    connection: (This, This),
    active: bool,
    processing: bool,
    host: Box<HostApplication>,
    handler: Box<ComponentHandler>,
    edits: rtrb::Consumer<(u32, f64)>,
    changes: Box<ParamChanges>,
    process_context: ProcessContext,
    max_block: usize,
    main_in: usize,
    main_out: usize,
    audio: Vec<Vec<f32>>,
    in_ptrs: Vec<Vec<*mut f32>>,
    out_ptrs: Vec<Vec<*mut f32>>,
    inputs: Vec<AudioBusBuffers>,
    outputs: Vec<AudioBusBuffers>,
    // Declared last: unloads after the instance teardown in `Drop`.
    module: Module,
}

// SAFETY: processing is serialized by the rack lock; GUI calls run on the editor thread,
// as the VST3 threading model expects.
unsafe impl Send for Vst3Plugin {}

impl Vst3Plugin {
    pub fn load(path: &str, plugin_id: &str, sample_rate: u32, max_block: u32) -> Result<Self> {
        let module = Module::open(Path::new(path)).map_err(|e| plugin_error(path, e))?;
        let classes = module.classes();
        let class = classes
            .iter()
            .find(|c| class_id_string(&c.cid) == plugin_id)
            .or_else(|| classes.iter().find(|c| !c.instrument))
            .ok_or_else(|| plugin_error(path, "no audio effect class"))?;
        let (edits_tx, edits_rx) = rtrb::RingBuffer::new(256);
        let mut plugin = Self {
            name: class.name.clone(),
            component: null_mut(),
            component_initialized: false,
            processor: null_mut(),
            controller: null_mut(),
            controller_separate: false,
            connection: (null_mut(), null_mut()),
            active: false,
            processing: false,
            host: Box::new(HostApplication {
                vtbl: &HOST_APPLICATION_VTBL,
            }),
            handler: Box::new(ComponentHandler {
                vtbl: &COMPONENT_HANDLER_VTBL,
                edits: Mutex::new(edits_tx),
            }),
            edits: edits_rx,
            changes: ParamChanges::new(),
            process_context: ProcessContext::new(sample_rate),
            max_block: 0,
            main_in: 0,
            main_out: 0,
            audio: Vec::new(),
            in_ptrs: Vec::new(),
            out_ptrs: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            module,
        };
        // From here on `Drop` tears down whatever was created.
        plugin
            .instantiate(&class.cid)
            .map_err(|e| plugin_error(path, e))?;
        plugin
            .activate(sample_rate, max_block)
            .map_err(|e| plugin_error(path, e))?;
        Ok(plugin)
    }

    fn instantiate(&mut self, cid: &Tuid) -> std::result::Result<(), &'static str> {
        let f = self.module.factory;
        let host = &*self.host as *const HostApplication as This;
        // SAFETY: all pointers come from the plugin factory and stay alive until `Drop`.
        unsafe {
            let fv = vt::<FactoryVtbl>(f);
            let mut obj = null_mut();
            let r = (fv.create_instance)(
                f,
                cid.as_ptr().cast(),
                ICOMPONENT_IID.as_ptr().cast(),
                &mut obj,
            );
            if r != RESULT_OK || obj.is_null() {
                return Err("createInstance(IComponent) failed");
            }
            self.component = obj;
            if (vt::<ComponentVtbl>(obj).initialize)(obj, host) != RESULT_OK {
                return Err("IComponent::initialize failed");
            }
            self.component_initialized = true;
            self.processor = query(obj, &IAUDIO_PROCESSOR_IID);
            if self.processor.is_null() {
                return Err("component has no IAudioProcessor");
            }

            self.controller = query(obj, &IEDIT_CONTROLLER_IID);
            if self.controller.is_null() {
                let mut ccid: Tuid = [0; 16];
                let has_cid = (vt::<ComponentVtbl>(obj).get_controller_class_id)(obj, &mut ccid)
                    == RESULT_OK
                    && ccid != [0; 16];
                let mut ctrl = null_mut();
                if has_cid
                    && (fv.create_instance)(
                        f,
                        ccid.as_ptr().cast(),
                        IEDIT_CONTROLLER_IID.as_ptr().cast(),
                        &mut ctrl,
                    ) == RESULT_OK
                    && !ctrl.is_null()
                {
                    if (vt::<ControllerVtbl>(ctrl).initialize)(ctrl, host) == RESULT_OK {
                        self.controller = ctrl;
                        self.controller_separate = true;
                    } else {
                        release(ctrl);
                    }
                }
            }
            if !self.controller.is_null() {
                let handler = &*self.handler as *const ComponentHandler as This;
                (vt::<ControllerVtbl>(self.controller).set_component_handler)(
                    self.controller,
                    handler,
                );
                if self.controller_separate {
                    let a = query(self.component, &ICONNECTION_POINT_IID);
                    let b = query(self.controller, &ICONNECTION_POINT_IID);
                    if !a.is_null() && !b.is_null() {
                        (vt::<ConnectionPointVtbl>(a).connect)(a, b);
                        (vt::<ConnectionPointVtbl>(b).connect)(b, a);
                        self.connection = (a, b);
                    } else {
                        release(a);
                        release(b);
                    }
                }
            }
        }
        Ok(())
    }

    /// Bus count, channel count and arrangement helpers (component/processor alive).
    fn bus_channels(&self, dir: i32, index: i32) -> usize {
        // SAFETY: live component/processor.
        unsafe {
            let mut arr = 0u64;
            if (vt::<ProcessorVtbl>(self.processor).get_bus_arrangement)(
                self.processor,
                dir,
                index,
                &mut arr,
            ) == RESULT_OK
            {
                return (arr.count_ones() as usize).min(MAX_BUS_CHANNELS);
            }
            let mut info: BusInfo = zeroed();
            if (vt::<ComponentVtbl>(self.component).get_bus_info)(
                self.component,
                MEDIA_AUDIO,
                dir,
                index,
                &mut info,
            ) == RESULT_OK
            {
                return (info.channel_count.max(0) as usize).min(MAX_BUS_CHANNELS);
            }
        }
        0
    }

    fn activate(
        &mut self,
        sample_rate: u32,
        max_block: u32,
    ) -> std::result::Result<(), &'static str> {
        let block = max_block.clamp(1, 16_384) as usize;
        let (c, p) = (self.component, self.processor);
        // SAFETY: live component/processor; arrays outlive the calls.
        unsafe {
            let cv = vt::<ComponentVtbl>(c);
            let pv = vt::<ProcessorVtbl>(p);
            let n_in = (cv.get_bus_count)(c, MEDIA_AUDIO, DIR_INPUT).clamp(0, MAX_BUSES);
            let n_out = (cv.get_bus_count)(c, MEDIA_AUDIO, DIR_OUTPUT).clamp(0, MAX_BUSES);
            if n_out == 0 {
                return Err("plugin has no audio output bus");
            }
            let arrangement = |dir, i| match self.bus_channels(dir, i) {
                1 => SPEAKER_MONO,
                _ => SPEAKER_STEREO,
            };
            let mut ins: Vec<u64> = (0..n_in).map(|i| arrangement(DIR_INPUT, i)).collect();
            let mut outs: Vec<u64> = (0..n_out).map(|i| arrangement(DIR_OUTPUT, i)).collect();
            if let Some(main) = ins.first_mut() {
                *main = SPEAKER_STEREO;
            }
            outs[0] = SPEAKER_STEREO;
            // A rejection keeps the plugin's own arrangement; the channel counts are re-read.
            (pv.set_bus_arrangements)(p, ins.as_mut_ptr(), n_in, outs.as_mut_ptr(), n_out);
            let in_ch: Vec<usize> = (0..n_in).map(|i| self.bus_channels(DIR_INPUT, i)).collect();
            let out_ch: Vec<usize> = (0..n_out)
                .map(|i| self.bus_channels(DIR_OUTPUT, i))
                .collect();
            if out_ch[0] == 0 {
                return Err("main output bus has no channels");
            }
            if n_in > 0 {
                (cv.activate_bus)(c, MEDIA_AUDIO, DIR_INPUT, 0, 1);
            }
            (cv.activate_bus)(c, MEDIA_AUDIO, DIR_OUTPUT, 0, 1);
            let mut setup = ProcessSetup {
                process_mode: PROCESS_REALTIME,
                symbolic_sample_size: SAMPLE_32,
                max_samples_per_block: block as i32,
                sample_rate: f64::from(sample_rate),
            };
            if (pv.setup_processing)(p, &mut setup) != RESULT_OK {
                return Err("setupProcessing rejected 32-bit realtime format");
            }
            self.build_buffers(block, &in_ch, &out_ch);
            self.process_context.sample_rate = f64::from(sample_rate.max(1));
            if (cv.set_active)(c, 1) != RESULT_OK {
                return Err("setActive(true) failed");
            }
            self.active = true;
            // kNotImplemented is allowed here.
            (pv.set_processing)(p, 1);
            self.processing = true;
        }
        Ok(())
    }

    fn deactivate(&mut self) {
        // SAFETY: live component/processor.
        unsafe {
            if self.processing {
                (vt::<ProcessorVtbl>(self.processor).set_processing)(self.processor, 0);
                self.processing = false;
            }
            if self.active {
                (vt::<ComponentVtbl>(self.component).set_active)(self.component, 0);
                self.active = false;
            }
        }
    }

    fn build_buffers(&mut self, block: usize, in_ch: &[usize], out_ch: &[usize]) {
        self.max_block = block;
        self.audio = vec![vec![0.0; block]; 6];
        let ptr: Vec<*mut f32> = self.audio.iter_mut().map(|b| b.as_mut_ptr()).collect();
        let route = |main: [usize; 2], spare: usize, chans: &[usize]| -> Vec<Vec<*mut f32>> {
            chans
                .iter()
                .enumerate()
                .map(|(bus, &n)| {
                    (0..n)
                        .map(|ch| match (bus, ch) {
                            (0, 0) => ptr[main[0]],
                            (0, 1) => ptr[main[1]],
                            _ => ptr[spare],
                        })
                        .collect()
                })
                .collect()
        };
        self.in_ptrs = route([IN_L, IN_R], SILENCE, in_ch);
        self.out_ptrs = route([OUT_L, OUT_R], TRASH, out_ch);
        let bus = |ptrs: &mut Vec<*mut f32>| AudioBusBuffers {
            num_channels: ptrs.len() as i32,
            silence_flags: 0,
            buffers: ptrs.as_mut_ptr(),
        };
        self.inputs = self.in_ptrs.iter_mut().map(bus).collect();
        self.outputs = self.out_ptrs.iter_mut().map(bus).collect();
        self.main_in = in_ch.first().copied().unwrap_or(0);
        self.main_out = out_ch[0];
    }
}

impl PluginInstance for Vst3Plugin {
    fn name(&self) -> &str {
        &self.name
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len()).min(self.max_block);
        if n == 0 || !self.active {
            return;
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
        while let Ok((id, value)) = self.edits.pop() {
            self.changes.set(id, value);
        }
        let mut data = ProcessData {
            process_mode: PROCESS_REALTIME,
            symbolic_sample_size: SAMPLE_32,
            num_samples: n as i32,
            num_inputs: self.inputs.len() as i32,
            num_outputs: self.outputs.len() as i32,
            inputs: self.inputs.as_mut_ptr(),
            outputs: self.outputs.as_mut_ptr(),
            input_parameter_changes: &mut *self.changes as *mut ParamChanges as This,
            output_parameter_changes: null_mut(),
            input_events: null_mut(),
            output_events: null_mut(),
            process_context: &mut self.process_context as *mut ProcessContext as This,
        };
        // SAFETY: buffers hold `max_block` samples and outlive the call.
        let ok =
            unsafe { (vt::<ProcessorVtbl>(self.processor).process)(self.processor, &mut data) }
                == RESULT_OK;
        self.process_context.advance(n);
        self.changes.count = 0;
        if !ok {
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
        let c = self.controller;
        if c.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        // SAFETY: live controller.
        unsafe {
            let cv = vt::<ControllerVtbl>(c);
            for i in 0..(cv.get_parameter_count)(c).clamp(0, 1 << 16) {
                if out.len() >= MAX_PLUGIN_PARAMS {
                    break;
                }
                let mut info: ParameterInfo = zeroed();
                if (cv.get_parameter_info)(c, i, &mut info) != RESULT_OK
                    || info.flags & (PARAM_READ_ONLY | PARAM_HIDDEN) != 0
                {
                    continue;
                }
                let v = (cv.get_param_normalized)(c, info.id);
                out.push(PluginParamValue {
                    id: info.id,
                    name: utf16_buf_to_string(&info.title),
                    normalized: if v.is_finite() {
                        v.clamp(0.0, 1.0) as f32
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
        let v = f64::from(normalized.clamp(0.0, 1.0));
        if !self.controller.is_null() {
            // SAFETY: live controller.
            unsafe {
                (vt::<ControllerVtbl>(self.controller).set_param_normalized)(self.controller, id, v)
            };
        }
        self.changes.set(id, v);
    }

    fn editor(&mut self) -> Option<Box<dyn PluginEditor>> {
        if self.controller.is_null() {
            return None;
        }
        Some(Box::new(Vst3Editor {
            controller: self.controller,
            view: null_mut(),
            attached: false,
            frame: Box::new(PlugFrame {
                vtbl: &PLUG_FRAME_VTBL,
                hwnd: AtomicIsize::new(0),
            }),
        }))
    }
}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        self.deactivate();
        // SAFETY: reverse of `instantiate`; every pointer is either null or owned here.
        unsafe {
            let (a, b) = self.connection;
            if !a.is_null() {
                (vt::<ConnectionPointVtbl>(a).disconnect)(a, b);
                (vt::<ConnectionPointVtbl>(b).disconnect)(b, a);
                release(a);
                release(b);
            }
            if !self.controller.is_null() {
                let cv = vt::<ControllerVtbl>(self.controller);
                (cv.set_component_handler)(self.controller, null_mut());
                if self.controller_separate {
                    (cv.terminate)(self.controller);
                }
                release(self.controller);
            }
            release(self.processor);
            if !self.component.is_null() {
                if self.component_initialized {
                    (vt::<ComponentVtbl>(self.component).terminate)(self.component);
                }
                release(self.component);
            }
        }
    }
}

/// IPlugView created lazily on the GUI thread (`createView("editor")` → `attached(HWND)`).
struct Vst3Editor {
    controller: This,
    view: This,
    attached: bool,
    frame: Box<PlugFrame>,
}

// SAFETY: used only on the editor GUI thread; the controller outlives the editor
// (editors are closed before their instance drops).
unsafe impl Send for Vst3Editor {}

impl Vst3Editor {
    fn ensure_view(&mut self) -> bool {
        if self.view.is_null() {
            // SAFETY: live controller; the view reference is owned by this editor.
            unsafe {
                let v = (vt::<ControllerVtbl>(self.controller).create_view)(
                    self.controller,
                    c"editor".as_ptr(),
                );
                if v.is_null() {
                    return false;
                }
                if (vt::<PlugViewVtbl>(v).is_platform_type_supported)(v, c"HWND".as_ptr())
                    != RESULT_OK
                {
                    release(v);
                    return false;
                }
                (vt::<PlugViewVtbl>(v).set_frame)(v, &*self.frame as *const PlugFrame as This);
                self.view = v;
            }
        }
        true
    }
}

impl PluginEditor for Vst3Editor {
    fn size(&mut self) -> Option<(i32, i32)> {
        if !self.ensure_view() {
            return None;
        }
        let mut r = ViewRect::default();
        // SAFETY: live view.
        let ok = unsafe { (vt::<PlugViewVtbl>(self.view).get_size)(self.view, &mut r) } == 0;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        (ok && w > 0 && h > 0).then_some((w, h))
    }

    fn open(&mut self, parent: isize) -> bool {
        if !self.ensure_view() {
            return false;
        }
        self.frame.hwnd.store(parent, Ordering::Release);
        // SAFETY: live view; the frame box outlives the attachment.
        unsafe {
            let pv = vt::<PlugViewVtbl>(self.view);
            (pv.set_frame)(self.view, &*self.frame as *const PlugFrame as This);
            self.attached = (pv.attached)(self.view, parent as This, c"HWND".as_ptr()) == 0;
        }
        self.attached
    }

    fn close(&mut self) {
        if self.view.is_null() {
            return;
        }
        // SAFETY: live view, released exactly once.
        unsafe {
            let pv = vt::<PlugViewVtbl>(self.view);
            if self.attached {
                (pv.removed)(self.view);
            }
            (pv.set_frame)(self.view, null_mut());
            release(self.view);
        }
        self.view = null_mut();
        self.attached = false;
        self.frame.hwnd.store(0, Ordering::Release);
    }
}

impl Drop for Vst3Editor {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iid_matches_windows_guid_layout() {
        // FUnknown == IUnknown {00000000-0000-0000-C000-000000000046}.
        assert_eq!(
            FUNKNOWN_IID,
            [0, 0, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46]
        );
        assert_eq!(&ICOMPONENT_IID[..4], &[0x31, 0xFF, 0x31, 0xE8]);
    }

    #[test]
    fn param_changes_dedupe_and_cap() {
        let mut c = ParamChanges::new();
        c.set(7, 0.2);
        c.set(7, 0.9);
        assert_eq!(c.count, 1);
        assert_eq!(c.queues[0].value, 0.9);
        for id in 0..200 {
            c.set(id, 2.0);
        }
        assert_eq!(c.count, MAX_CHANGES);
        assert!(c.queues.iter().all(|q| q.value <= 1.0));
    }

    #[test]
    fn process_context_abi_layout_and_sample_advance() {
        use std::mem::{align_of, offset_of, size_of};

        assert_eq!(align_of::<ProcessContext>(), 8);
        assert_eq!(size_of::<ProcessContext>(), 112);
        assert_eq!(offset_of!(ProcessContext, state), 0);
        assert_eq!(offset_of!(ProcessContext, sample_rate), 8);
        assert_eq!(offset_of!(ProcessContext, project_time_samples), 16);
        assert_eq!(offset_of!(ProcessContext, system_time_ns), 24);
        assert_eq!(offset_of!(ProcessContext, continuous_time_samples), 32);
        assert_eq!(offset_of!(ProcessContext, project_time_music), 40);
        assert_eq!(offset_of!(ProcessContext, tempo), 72);
        assert_eq!(offset_of!(ProcessContext, time_sig_numerator), 80);
        assert_eq!(offset_of!(ProcessContext, time_sig_denominator), 84);
        assert_eq!(offset_of!(ProcessContext, chord), 88);
        assert_eq!(offset_of!(ProcessContext, smpte_offset_subframes), 92);
        assert_eq!(offset_of!(ProcessContext, frame_rate), 96);
        assert_eq!(offset_of!(ProcessContext, samples_to_next_clock), 104);

        let mut ctx = ProcessContext::new(48_000);
        assert_eq!(
            ctx.state,
            CTX_PLAYING | CTX_TEMPO_VALID | CTX_TIME_SIG_VALID
        );
        assert_eq!(ctx.sample_rate, 48_000.0);
        assert_eq!(ctx.tempo, 120.0);
        assert_eq!((ctx.time_sig_numerator, ctx.time_sig_denominator), (4, 4));
        ctx.advance(256);
        ctx.advance(512);
        assert_eq!(ctx.project_time_samples, 768);
        assert_eq!(ctx.continuous_time_samples, 768);
    }
}
