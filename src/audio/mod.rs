//! Audio backends: dual-bus mixer engine, Elgato endpoint classification,
//! deterministic mock, and Windows WASAPI.

pub mod app_discovery;
pub mod app_routing;
pub mod elgato;
pub mod extras;
pub(crate) mod jitter;
pub mod mixer_engine;
pub mod mock;
#[cfg(windows)]
pub mod process_loopback;
pub mod recorder;
pub(crate) mod routing_plan;
pub mod soundboard;
pub mod wasapi_backend;

pub use app_discovery::{infer_kind_for_process, list_audio_apps};
pub use app_routing::{
    classify_virtual_sink, detect_virtual_sink_summary, pick_virtual_sink_for_app,
    reset_app_output_endpoint, set_app_output_endpoint, VirtualSinkProvider, VirtualSinkSummary,
};
pub use elgato::{is_elgato_virtual, suggested_channel_kind};
pub use extras::BackendExtras;
pub use mixer_engine::AudioMixerEngine;
pub use mock::MockAudioBackend;
#[cfg(windows)]
pub use process_loopback::{CaptureStream, ProcessLoopbackCapture};
pub use recorder::{RecorderController, RecorderTap, DEFAULT_RECORDINGS_DIR};
pub use soundboard::{list_recordings, SoundboardEngine};
pub use wasapi_backend::{create_audio_backend, wasapi_available, WasapiAudioBackend};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_selects_backends() {
        let mock = create_audio_backend("mock");
        assert_eq!(mock.backend_name(), "mock");
        assert!(mock.list_devices().unwrap().len() >= 5);

        let wasapi = create_audio_backend("wasapi");
        assert_eq!(wasapi.backend_name(), "wasapi");
        // Graceful everywhere: Ok(empty) on headless, real endpoints on Windows desktops.
        let _ = wasapi.list_devices();

        let auto = create_audio_backend("auto");
        assert!(auto.backend_name() == "mock" || auto.backend_name() == "wasapi");

        let unknown = create_audio_backend("nope");
        assert_eq!(
            unknown.backend_name(),
            "mock",
            "unknown mode falls back to mock"
        );
    }
}
