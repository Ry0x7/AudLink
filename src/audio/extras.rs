//! Plugin host + soundboard shared by every backend, so `WasapiAudioBackend` and
//! `MockAudioBackend` wire them identically.

use std::path::Path;
use std::sync::Arc;

use uuid::Uuid;

use crate::domain::models::{AudioEngineConfig, ChannelId, MixerState, SoundPad};
use crate::error::Result;
use crate::plugins::PluginHostManager;

use super::mixer_engine::AudioMixerEngine;
use super::soundboard::SoundboardEngine;

pub struct BackendExtras {
    plugins: PluginHostManager,
    soundboard: Arc<SoundboardEngine>,
}

impl BackendExtras {
    pub fn new(config: &AudioEngineConfig) -> Self {
        Self {
            plugins: PluginHostManager::new(config.sample_rate, config.buffer_frames),
            soundboard: Arc::new(SoundboardEngine::new(config.sample_rate)),
        }
    }

    pub fn soundboard(&self) -> &Arc<SoundboardEngine> {
        &self.soundboard
    }

    pub fn plugins(&self) -> &PluginHostManager {
        &self.plugins
    }

    /// Routes `engine`'s channel plugin slots and soundboard voices through this host.
    pub fn attach(&self, engine: &mut AudioMixerEngine) {
        engine.attach_plugin_rack(self.plugins.rack());
        engine.attach_soundboard(Arc::clone(&self.soundboard));
    }

    /// Adopts a new engine format (control rate).
    pub fn set_format(&self, config: &AudioEngineConfig) -> Result<()> {
        self.soundboard.set_sample_rate(config.sample_rate);
        self.plugins
            .set_format(config.sample_rate, config.buffer_frames)
    }

    /// Loads/drops plugin instances so the rack matches `state`; on error nothing changes.
    pub fn sync_state(&self, state: &MixerState) -> Result<()> {
        self.plugins.sync_state(state)
    }

    pub fn open_plugin_editor(&self, channel_id: ChannelId, slot_id: Uuid) -> Result<()> {
        self.plugins.open_plugin_editor(channel_id, slot_id)
    }

    pub fn trigger_pad(&self, pad: &SoundPad) -> Result<()> {
        self.soundboard.trigger_pad(pad)
    }

    pub fn play_wav_file(&self, path: &Path) -> Result<()> {
        self.soundboard.play_wav_file(path)
    }
}
