//! Native VST3 / VST2 / CLAP plugin scanning and hosting (Windows x64).
//!
//! Threading model:
//! - Instances are created, reconfigured and destroyed on control threads (`sync_state`).
//! - The audio thread reaches them through [`PluginRack::try_process`], which uses
//!   `try_lock`: it never blocks, and plugins are bypassed for one block if a control
//!   operation briefly holds the rack.
//! - Editors run on one dedicated STA GUI thread ([`editor_window`]); an editor is always
//!   closed before its instance is dropped.

pub mod clap;
pub mod editor_window;
pub mod scanner;
pub mod vst2;
pub mod vst3;

use std::sync::{Arc, OnceLock};

use parking_lot::{Mutex, MutexGuard};
use uuid::Uuid;

use crate::domain::models::{
    ChannelId, MixerState, PluginDescriptor, PluginFormat, PluginParamValue, PluginSlotState,
};
use crate::dsp::sanitize_sample;
use crate::error::{AudLinkError, Result};

pub use scanner::{default_scan_dirs, scan_plugins};

/// A live, activated plugin. `process` runs on the audio thread; everything else at control rate.
pub trait PluginInstance: Send {
    fn name(&self) -> &str;
    /// Processes a stereo block in place (`len <= max_block`). Output is finite.
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
    /// Re-activates the plugin for a new sample rate / maximum block size.
    fn set_format(&mut self, sample_rate: u32, max_block: u32) -> Result<()>;
    /// Current parameter list with normalized values (`id` is the parameter index).
    fn parameters(&mut self) -> Vec<PluginParamValue>;
    fn set_parameter(&mut self, index: u32, normalized: f32);
    /// Editor handle for the GUI thread, `None` when the plugin has no editor.
    fn editor(&mut self) -> Option<Box<dyn PluginEditor>>;
}

/// Plugin GUI handle; every method is called on the editor GUI thread.
pub trait PluginEditor: Send {
    /// Preferred client size in pixels.
    fn size(&mut self) -> Option<(i32, i32)>;
    /// Embeds the editor into `parent` (a Win32 `HWND`).
    fn open(&mut self, parent: isize) -> bool;
    /// Periodic idle (30 ms timer while open).
    fn idle(&mut self) {}
    fn close(&mut self);
}

/// Replaces NaN/Inf/subnormal plugin output with silence and clamps to +/-4.0 (+12 dBFS),
/// so a misbehaving plugin can never blast the downstream buses.
pub(crate) fn sanitize_block(buf: &mut [f32]) {
    for s in buf {
        *s = sanitize_sample(*s).clamp(-4.0, 4.0);
    }
}

/// Loads and activates a plugin binary.
pub fn load_plugin(
    format: PluginFormat,
    path: &str,
    plugin_id: &str,
    sample_rate: u32,
    max_block: u32,
) -> Result<Box<dyn PluginInstance>> {
    match format {
        PluginFormat::Vst3 => Ok(Box::new(vst3::Vst3Plugin::load(
            path,
            plugin_id,
            sample_rate,
            max_block,
        )?)),
        PluginFormat::Vst2 => Ok(Box::new(vst2::Vst2Plugin::load(
            path,
            sample_rate,
            max_block,
        )?)),
        PluginFormat::Clap => Ok(Box::new(clap::ClapPlugin::load(
            path,
            plugin_id,
            sample_rate,
            max_block,
        )?)),
    }
}

pub(crate) fn plugin_error(path: &str, msg: impl std::fmt::Display) -> AudLinkError {
    AudLinkError::AudioBackend(format!("plugin {path}: {msg}"))
}

struct RackEntry {
    channel_id: ChannelId,
    slot: PluginSlotState,
    instance: Box<dyn PluginInstance>,
}

/// Live plugin instances shared between the control side and the audio thread.
#[derive(Default)]
pub struct PluginRack {
    entries: Mutex<Vec<RackEntry>>,
    max_block: std::sync::atomic::AtomicUsize,
}

/// Audio-thread view of the rack for one block.
pub struct RackGuard<'a> {
    entries: MutexGuard<'a, Vec<RackEntry>>,
    max_block: usize,
}

impl PluginRack {
    /// Non-blocking: `None` when empty or when a control operation holds the rack.
    pub fn try_process(&self) -> Option<RackGuard<'_>> {
        let entries = self.entries.try_lock()?;
        if entries.is_empty() {
            return None;
        }
        let max_block = self
            .max_block
            .load(std::sync::atomic::Ordering::Relaxed)
            .max(1);
        Some(RackGuard { entries, max_block })
    }

    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl RackGuard<'_> {
    /// Runs `channel_id`'s enabled slots in chain order (chunked to `max_block`).
    pub fn process(&mut self, channel_id: ChannelId, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        for entry in self
            .entries
            .iter_mut()
            .filter(|e| e.channel_id == channel_id && e.slot.enabled)
        {
            let mut start = 0;
            while start < n {
                let end = (start + self.max_block).min(n);
                entry
                    .instance
                    .process(&mut left[start..end], &mut right[start..end]);
                start = end;
            }
            sanitize_block(&mut left[..n]);
            sanitize_block(&mut right[..n]);
        }
    }
}

/// Owns the plugin rack, reconciles it with `MixerState`, and drives editor windows.
pub struct PluginHostManager {
    rack: Arc<PluginRack>,
    format: Mutex<(u32, u32)>,
    /// Last applied (channel, slot) list; skips work when unchanged.
    applied: Mutex<Vec<(ChannelId, PluginSlotState)>>,
    editors: OnceLock<std::result::Result<editor_window::EditorThread, String>>,
}

impl PluginHostManager {
    pub fn new(sample_rate: u32, max_block: u32) -> Self {
        let rack = Arc::new(PluginRack::default());
        rack.max_block.store(
            max_block.max(1) as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        Self {
            rack,
            format: Mutex::new((sample_rate.max(1), max_block.max(1))),
            applied: Mutex::new(Vec::new()),
            editors: OnceLock::new(),
        }
    }

    /// Shared rack for `AudioMixerEngine::attach_plugin_rack`.
    pub fn rack(&self) -> Arc<PluginRack> {
        Arc::clone(&self.rack)
    }

    /// Scans default folders plus `extra_dirs` (see [`scanner::scan_plugins`]).
    pub fn scan_plugins(extra_dirs: &[String]) -> Vec<PluginDescriptor> {
        scan_plugins(extra_dirs)
    }

    pub fn instance_count(&self) -> usize {
        self.rack.len()
    }

    /// Loads new slots, drops removed ones and applies enable/param/order changes.
    /// All new instances load before the rack changes: on error nothing is modified.
    pub fn sync_state(&self, state: &MixerState) -> Result<()> {
        let desired: Vec<(ChannelId, PluginSlotState)> = state
            .channels
            .iter()
            .flat_map(|ch| ch.plugins.iter().map(move |s| (ch.id, s.clone())))
            .collect();
        let mut applied = self.applied.lock();
        if *applied == desired {
            return Ok(());
        }
        let (sr, block) = *self.format.lock();

        let loaded: Vec<Uuid> = applied.iter().map(|(_, s)| s.slot_id).collect();
        let mut fresh = Vec::new();
        for (channel_id, slot) in desired.iter().filter(|(_, s)| !loaded.contains(&s.slot_id)) {
            let mut instance = load_plugin(slot.format, &slot.path, &slot.plugin_id, sr, block)?;
            for p in &slot.parameters {
                instance.set_parameter(p.id, p.normalized);
            }
            fresh.push(RackEntry {
                channel_id: *channel_id,
                slot: slot.clone(),
                instance,
            });
        }

        let removed: Vec<RackEntry> = {
            let mut entries = self.rack.entries.lock();
            let mut pool: Vec<RackEntry> = entries.drain(..).chain(fresh).collect();
            for (channel_id, slot) in &desired {
                if let Some(pos) = pool.iter().position(|e| e.slot.slot_id == slot.slot_id) {
                    let mut e = pool.swap_remove(pos);
                    for p in &slot.parameters {
                        let old = e.slot.parameters.iter().find(|o| o.id == p.id);
                        if old.map(|o| o.normalized) != Some(p.normalized) {
                            e.instance.set_parameter(p.id, p.normalized);
                        }
                    }
                    e.channel_id = *channel_id;
                    e.slot = slot.clone();
                    entries.push(e);
                }
            }
            pool
        };
        for e in &removed {
            let _ = self.close_plugin_editor(e.slot.slot_id);
        }
        drop(removed);
        *applied = desired;
        Ok(())
    }

    /// Re-activates every instance for a new engine format (control rate).
    pub fn set_format(&self, sample_rate: u32, max_block: u32) -> Result<()> {
        let fmt = (sample_rate.max(1), max_block.max(1));
        *self.format.lock() = fmt;
        let mut entries = self.rack.entries.lock();
        self.rack
            .max_block
            .store(fmt.1 as usize, std::sync::atomic::Ordering::Relaxed);
        for e in entries.iter_mut() {
            e.instance.set_format(fmt.0, fmt.1)?;
        }
        Ok(())
    }

    /// Current parameter values of a live slot.
    pub fn slot_parameters(&self, slot_id: Uuid) -> Option<Vec<PluginParamValue>> {
        let mut entries = self.rack.entries.lock();
        entries
            .iter_mut()
            .find(|e| e.slot.slot_id == slot_id)
            .map(|e| e.instance.parameters())
    }

    fn editor_thread(&self) -> Result<&editor_window::EditorThread> {
        self.editors
            .get_or_init(editor_window::EditorThread::spawn)
            .as_ref()
            .map_err(|e| AudLinkError::AudioBackend(format!("plugin editor thread: {e}")))
    }

    /// Opens (or focuses) the slot's native editor window titled `AudLink — <name>`.
    pub fn open_plugin_editor(&self, channel_id: ChannelId, slot_id: Uuid) -> Result<()> {
        let (title, editor) = {
            let mut entries = self.rack.entries.lock();
            let entry = entries
                .iter_mut()
                .find(|e| e.channel_id == channel_id && e.slot.slot_id == slot_id)
                .ok_or_else(|| AudLinkError::not_found("plugin slot", slot_id.to_string()))?;
            let editor = entry
                .instance
                .editor()
                .ok_or_else(|| AudLinkError::validation("plugin", "this plugin has no editor"))?;
            (format!("AudLink \u{2014} {}", entry.slot.name), editor)
        };
        self.editor_thread()?.open(slot_id, title, editor)
    }

    /// Closes the slot's editor window if open (blocks until the GUI thread confirms).
    pub fn close_plugin_editor(&self, slot_id: Uuid) -> Result<()> {
        if let Some(Ok(thread)) = self.editors.get() {
            thread.close(slot_id);
        }
        Ok(())
    }
}

impl Drop for PluginHostManager {
    fn drop(&mut self) {
        let ids: Vec<Uuid> = self
            .rack
            .entries
            .lock()
            .iter()
            .map(|e| e.slot.slot_id)
            .collect();
        for id in ids {
            let _ = self.close_plugin_editor(id);
        }
        self.rack.entries.lock().clear();
    }
}

/// Reads a NUL-terminated C string from a fixed buffer.
pub(crate) fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

/// Reads a NUL-terminated UTF-16 string from a fixed buffer.
pub(crate) fn utf16_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}
