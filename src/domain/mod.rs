pub mod models;
pub mod ports;
pub mod presets;
pub mod service;
pub mod validation;

pub use models::{
    db_to_linear, linear_to_db, AudioAppInfo, AudioDeviceInfo, AudioDirection, AudioEngineConfig,
    AudioEngineStatus, AudioSource, AuditionMode, BananaBus, BusPatch, BusRoutingMatrix, BusState,
    ChannelConfig, ChannelId, ChannelKind, ChannelMeter, ChannelMixSend, ChannelPatch,
    ChannelState, CompressorConfig, CustomMixPatch, CustomMixState, DeEsserConfig, DspChainConfig,
    DualOutputMode, EqBandKind, EqConfig, EqPreset, HighPassFilterConfig, InputChannelMode,
    IntellipanConfig, IntellipanMode, LimiterConfig, MasterBusState, MeterReading, MeterSnapshot,
    MixId, MixKind, MixerEvent, MixerSnapshot, MixerState, NoiseGateConfig, NoiseSuppressionConfig,
    OrbitPattern, OutputBus, ParametricEqBand, PluginDescriptor, PluginFormat, PluginParamValue,
    PluginSlotState, Profile, ProfileSummary, RecorderStatus, RecordingFileInfo, SimpleFxConfig,
    SoundPad, SpatialConfig, SpatialMode, SpatialPreset, SpectrumData, VoicePreset,
    DEFAULT_BUFFER_FRAMES, DEFAULT_SAMPLE_RATE, EQ_BAND_COUNT, MAX_CHANNELS, MAX_CHANNEL_PLUGINS,
    MAX_CUSTOM_MIXES, MAX_EQ_FREQ_HZ, MAX_EQ_Q, MAX_GAIN_DB, MAX_NAME_LEN, MAX_SPATIAL_AZIMUTH_DEG,
    MAX_SPATIAL_CROSSFEED, MAX_SPATIAL_DEPTH, MAX_SPATIAL_ORBIT_RATE_HZ, MAX_SPATIAL_WIDTH,
    MIN_EQ_FREQ_HZ, MIN_EQ_Q, MIN_GAIN_DB, MIN_SPATIAL_AZIMUTH_DEG, MIN_SPATIAL_CROSSFEED,
    MIN_SPATIAL_DEPTH, MIN_SPATIAL_ORBIT_RATE_HZ, MIN_SPATIAL_WIDTH, SPECTRUM_BANDS,
    SPECTRUM_FLOOR_DB,
};
pub use ports::{AudioBackend, ProfileRepository};
pub use presets::{apply_simple_comp_gate, apply_voice_preset};
pub use service::MixerService;
