//! Embedded Tokio + Axum 0.8 local control API (HTTP REST + WebSocket).
//!
//! [`build_router`] assembles the localhost-friendly router (trace + CORS
//! layers over [`routes`] and the [`ws`] upgrade endpoint); [`serve_http`]
//! binds the listener and serves with graceful shutdown.

pub mod dto;
pub mod routes;
pub mod ws;

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::routing::{delete, get, patch, post, put};
use axum::Router;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use tracing::info;

pub use dto::{
    AddPluginRequest, ApiError, ApiResult, AuditionRequest, CreateMixRequest, DualOutputRequest,
    HealthResponse, MixSendRequest, PlayRecordingRequest, PluginParamPatch, PluginPatchRequest,
    PresetRequest, RecorderStartRequest, ReorderRequest, SaveProfileRequest, WsCommand, WsEnvelope,
};

use crate::domain::MixerService;
use crate::error::{AudTatoError, Result};

/// Builds the complete control-API router around a shared `MixerService`.
///
/// Layers: `TraceLayer` for request logging and a permissive `CorsLayer`
/// (any origin/method/header) so localhost dashboards and Stream Deck
/// tools can call the API from browsers without extra configuration.
pub fn build_router(service: Arc<MixerService>) -> Router {
    Router::new()
        .route("/health", get(routes::health))
        .route("/api/v1/state", get(routes::get_state))
        .route("/api/v1/devices", get(routes::list_devices))
        .route(
            "/api/v1/channels",
            get(routes::list_channels).post(routes::create_channel),
        )
        // Registered before `/channels/{id}` for clarity; methods differ,
        // but keep the literal segment unmistakable to readers.
        .route("/api/v1/channels/reorder", post(routes::reorder_channels))
        .route(
            "/api/v1/channels/from-app",
            post(routes::create_channel_from_app),
        )
        .route(
            "/api/v1/channels/auto-separate",
            post(routes::auto_separate_apps),
        )
        .route(
            "/api/v1/channels/{id}",
            get(routes::get_channel)
                .patch(routes::update_channel)
                .delete(routes::delete_channel),
        )
        .route("/api/v1/channels/{id}/dsp", put(routes::update_channel_dsp))
        .route(
            "/api/v1/channels/{id}/spatial",
            put(routes::set_channel_spatial),
        )
        .route(
            "/api/v1/channels/{id}/anti-feedback",
            put(routes::set_channel_anti_feedback),
        )
        .route(
            "/api/v1/channels/{id}/source",
            put(routes::set_channel_source),
        )
        .route(
            "/api/v1/channels/{id}/mixes/{mix_id}",
            put(routes::set_channel_mix_send),
        )
        .route("/api/v1/apps", get(routes::list_audio_apps))
        .route("/api/v1/sessions", get(routes::list_endpoint_app_sessions))
        .route(
            "/api/v1/sessions/volume",
            patch(routes::set_app_session_volume),
        )
        .route("/api/v1/sessions/mute", patch(routes::set_app_session_mute))
        .route(
            "/api/v1/mixes",
            get(routes::list_mixes).post(routes::create_mix),
        )
        .route(
            "/api/v1/mixes/{id}",
            patch(routes::update_mix).delete(routes::delete_mix),
        )
        .route(
            "/api/v1/channels/{id}/preset",
            post(routes::apply_channel_preset),
        )
        .route("/api/v1/buses/{bus}", patch(routes::update_bus))
        .route("/api/v1/recorder", get(routes::recorder_status))
        .route("/api/v1/recorder/start", post(routes::start_recording))
        .route("/api/v1/recorder/stop", post(routes::stop_recording))
        .route("/api/v1/recorder/files", get(routes::list_recordings))
        .route(
            "/api/v1/recorder/files/{name}",
            delete(routes::delete_recording),
        )
        .route("/api/v1/recorder/play", post(routes::play_recording))
        .route("/api/v1/soundboard/pads", get(routes::list_sound_pads))
        .route("/api/v1/soundboard/trigger/{id}", post(routes::trigger_pad))
        .route("/api/v1/soundboard/stop", post(routes::stop_soundboard))
        .route("/api/v1/plugins", get(routes::list_plugins))
        .route("/api/v1/plugins/scan", post(routes::scan_plugins))
        .route("/api/v1/channels/{id}/plugins", post(routes::add_plugin))
        .route(
            "/api/v1/channels/{id}/plugins/{slot_id}",
            patch(routes::patch_plugin).delete(routes::remove_plugin),
        )
        .route(
            "/api/v1/channels/{id}/plugins/{slot_id}/editor",
            post(routes::open_plugin_editor),
        )
        .route("/api/v1/master/audition", put(routes::set_audition))
        .route("/api/v1/master/dual-output", put(routes::set_dual_output))
        .route(
            "/api/v1/presets/voicemeeter-potato",
            post(routes::apply_voicemeeter_potato_preset),
        )
        .route(
            "/api/v1/presets/discord-stream-safe",
            post(routes::set_discord_stream_safe),
        )
        .route(
            "/api/v1/diagnostics/routing",
            get(routes::routing_diagnostics),
        )
        .route("/api/v1/engine/config", put(routes::update_engine_config))
        .route(
            "/api/v1/profiles",
            get(routes::list_profiles).post(routes::save_profile_by_body),
        )
        .route(
            "/api/v1/profiles/{name}",
            put(routes::save_profile).delete(routes::delete_profile),
        )
        .route(
            "/api/v1/profiles/{name}/activate",
            post(routes::activate_profile),
        )
        .route("/api/v1/ws", get(ws::ws_upgrade))
        .layer(TraceLayer::new_for_http())
        .layer(
            CorsLayer::permissive()
                .allow_origin(tower_http::cors::AllowOrigin::any())
                .allow_methods(tower_http::cors::AllowMethods::any())
                .allow_headers(tower_http::cors::AllowHeaders::any()),
        )
        .with_state(service)
}

/// Serves the control API on an already-bound `listener` until `shutdown`
/// resolves (graceful shutdown: listener stops accepting and in-flight
/// requests drain).
pub async fn serve_listener(
    listener: tokio::net::TcpListener,
    service: Arc<MixerService>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let bound = listener.local_addr().map_err(|err| {
        AudTatoError::Internal(format!("failed to read HTTP listener address: {err}"))
    })?;
    info!("audtato control API listening on http://{bound}");
    let router = build_router(service);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|err| AudTatoError::Internal(format!("HTTP server error: {err}")))
}

/// Binds `addr`, logs the bound address, and serves the control API until
/// `shutdown` resolves (graceful shutdown: listener stops accepting and
/// in-flight requests drain).
pub async fn serve_http(
    addr: SocketAddr,
    service: Arc<MixerService>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|err| {
        AudTatoError::Internal(format!("failed to bind HTTP listener on {addr}: {err}"))
    })?;
    serve_listener(listener, service, shutdown).await
}
