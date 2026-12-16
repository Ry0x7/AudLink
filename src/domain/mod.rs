pub mod models;
pub mod ports;
pub mod presets;
pub mod service;
pub mod validation;
pub mod voicemeeter_import;
pub mod vst_chain_import;

pub use models::{
    db_to_linear, linear_to_db, recommended_mic_input_mode, AntiFeedbackConfig, AudioAppInfo,
    AudioDeviceInfo, AudioDirection, AudioEngineConfig, AudioEngineStatus, AudioSource,
    AuditionMode, AuditionTarget, AutoSeparateSummary, BananaBus, BusPatch, BusRoutingMatrix,
    BusState, ChannelConfig, ChannelId, ChannelKind, ChannelMeter, ChannelMixSend, ChannelPatch,
    ChannelState, CompressorConfig, CustomMixPatch, CustomMixState, DeEsserConfig, DspChainConfig,
    DualOutputMode, EndpointAppSession, EqBandKind, EqConfig, EqPreset, HighPassFilterConfig,
    InputChannelMode, IntellipanConfig, IntellipanMode, LimiterConfig, MasterBusState,
    MeterReading, MeterSnapshot, MixColumnId, MixId, MixKind, MixMeter, MixerEvent, MixerSnapshot,
    MixerState, NoiseGateConfig, NoiseSuppressionConfig, OrbitPattern, OutputBus, ParametricEqBand,
    PluginDescriptor, PluginFormat, PluginParamValue, PluginSlotState, Profile, ProfileSummary,
    RecorderStatus, RecordingFileInfo, RecordingSource, RoutingDiagnostics, SimpleFxConfig,
    SoundPad, SpatialConfig, SpatialMode, SpatialPreset, SpectrumData, VoicePreset, WavBitDepth,
    DEFAULT_ANTI_FEEDBACK_SHIFT_HZ, DEFAULT_BUFFER_FRAMES, DEFAULT_SAMPLE_RATE, EQ_BAND_COUNT,
    MAX_ANTI_FEEDBACK_SHIFT_HZ, MAX_CHANNELS, MAX_CHANNEL_PLUGINS, MAX_CUSTOM_MIXES,
    MAX_EQ_FREQ_HZ, MAX_EQ_Q, MAX_GAIN_DB, MAX_INPUT_TRIM_DB, MAX_NAME_LEN,
    MAX_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_CROSSFEED, MAX_SPATIAL_DEPTH, MAX_SPATIAL_ORBIT_RATE_HZ,
    MAX_SPATIAL_WIDTH, MIN_ANTI_FEEDBACK_SHIFT_HZ, MIN_EQ_FREQ_HZ, MIN_EQ_Q, MIN_GAIN_DB,
    MIN_INPUT_TRIM_DB, MIN_SPATIAL_AZIMUTH_DEG, MIN_SPATIAL_CROSSFEED, MIN_SPATIAL_DEPTH,
    MIN_SPATIAL_ORBIT_RATE_HZ, MIN_SPATIAL_WIDTH, SPECTRUM_BANDS, SPECTRUM_FLOOR_DB,
};
pub use ports::{AudioBackend, ProfileRepository};
pub use presets::{apply_simple_comp_gate, apply_voice_preset};
pub use service::{analyze_routing_diagnostics, MixerService};
pub use voicemeeter_import::{
    parse_voicemeeter_xml, VoicemeeterImportResult, VoicemeeterImportSummary,
};
pub use vst_chain_import::{
    match_imported_plugins_to_catalog, parse_vst_chain, ImportedPluginSpec, VstChainImportResult,
    VstChainImportSummary, MAX_VST_CHAIN_BYTES,
};
