//! Wire types for the embedded Axum control API: the structured JSON error
//! envelope, health payload, request bodies, and WebSocket command/message
//! contracts shared with Stream Deck / script clients.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::domain::models::{
    AuditionMode, ChannelId, DualOutputMode, MeterSnapshot, MixId, MixKind, MixerEvent, MixerState,
    OutputBus, RecordingSource, VoicePreset, WavBitDepth,
};
use crate::error::AudTatoError;

/// Structured error envelope returned for every API failure:
///
/// ```json
/// { "error": { "code": "...", "message": "...", "field": "..." } }
/// ```
///
/// The HTTP status comes from `AudTatoError::http_status_code()`, the
/// stable machine code from `error_code()`, and `field` from `AudTatoError::field()`.
#[derive(Debug)]
pub struct ApiError(pub AudTatoError);

impl ApiError {
    pub fn new(error: AudTatoError) -> Self {
        Self(error)
    }

    /// Serialized `error` object (without HTTP status) for embedding in
    /// WebSocket error frames.
    pub fn body(&self) -> Value {
        error_body(&self.0)
    }
}

impl From<AudTatoError> for ApiError {
    fn from(error: AudTatoError) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.http_status_code())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = Json(json!({ "error": self.body() }));
        (status, body).into_response()
    }
}

/// Convenience result alias for API handlers.
pub type ApiResult<T> = Result<T, ApiError>;

/// `GET /health` telemetry payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub backend: String,
    pub engine_running: bool,
    pub xrun_count: u64,
    pub channel_count: usize,
}

/// Body of `POST /api/v1/channels/reorder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReorderRequest {
    pub channel_ids: Vec<ChannelId>,
}

/// Body of `PUT /api/v1/master/audition` (`{"bus": "monitor"|"stream"|"both"}` or `{"custom_mix_id": "<uuid>"}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditionRequest {
    #[serde(default)]
    pub bus: Option<AuditionMode>,
    #[serde(default)]
    pub custom_mix_id: Option<MixId>,
}

/// Body of `PUT /api/v1/master/dual-output` (`"primary" | "secondary" | "both"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualOutputRequest {
    pub mode: DualOutputMode,
    #[serde(default)]
    pub mirror_audition: Option<bool>,
}

/// Body of `POST /api/v1/channels/{id}/preset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetRequest {
    pub preset: VoicePreset,
}

/// Body of `POST /api/v1/recorder/start` (empty body or `{}` records the Stream bus in 16-bit PCM).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderStartRequest {
    #[serde(default)]
    pub source_bus: Option<OutputBus>,
    #[serde(default)]
    pub source: Option<RecordingSource>,
    #[serde(default)]
    pub bit_depth: Option<WavBitDepth>,
}

/// Body of `POST /api/v1/mixes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateMixRequest {
    pub name: String,
    #[serde(default)]
    pub kind: MixKind,
    #[serde(default)]
    pub output_device_id: Option<String>,
}

/// Body of `PUT /api/v1/channels/{id}/mixes/{mix_id}`; omitted fields keep their value
/// (a new send starts routed at 0 dB).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct MixSendRequest {
    #[serde(default)]
    pub gain_db: Option<f32>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub routed: Option<bool>,
}

/// Body of `POST /api/v1/channels/{id}/plugins`: a plugin id from the scanned catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddPluginRequest {
    pub plugin_id: String,
}

/// One normalized (`0.0..=1.0`) plugin parameter value.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PluginParamPatch {
    pub id: u32,
    pub normalized: f32,
}

/// Body of `PATCH /api/v1/channels/{id}/plugins/{slot_id}`; omitted fields keep their value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginPatchRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub parameters: Vec<PluginParamPatch>,
}

/// Body of `POST /api/v1/recorder/play`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayRecordingRequest {
    pub file_name: String,
}

/// Body of `POST /api/v1/presets/discord-stream-safe` (defaults to `enabled: true` when empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordStreamSafeRequest {
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
}

impl Default for DiscordStreamSafeRequest {
    fn default() -> Self {
        Self { enabled: true }
    }
}

const fn default_true_flag() -> bool {
    true
}

/// Body of `POST /api/v1/profiles` alias (save current state by name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveProfileRequest {
    pub name: String,
}

/// Client-to-server WebSocket command, sent as one JSON text frame:
///
/// ```json
/// { "type": "set_gain", "channel_id": "<uuid>", "bus": "monitor", "gain_db": -6.0 }
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsCommand {
    /// Liveness probe; the server replies with a `pong` frame.
    Ping,
    /// Sets one bus gain on a channel (honors linked-fader delta rules).
    SetGain {
        channel_id: ChannelId,
        bus: OutputBus,
        gain_db: f32,
    },
    /// Toggles mute on one bus of a channel.
    ToggleMute {
        channel_id: ChannelId,
        bus: OutputBus,
    },
    /// Switches which mix is auditioned on the monitor output (`monitor`, `stream`, or `both`).
    SetAudition { bus: AuditionMode },
    /// Activates a saved profile by name.
    ActivateProfile { name: String },
}

/// Server-to-client WebSocket envelope: `{ "type": <kind>, "data": <payload> }`.
///
/// Kinds: `state` (full `MixerState`), `meter` (`MeterSnapshot`), `event`
/// (`MixerEvent`), `ack` (command result), `pong`, `error` (structured
/// `{code, message, field}` object).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WsEnvelope {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub data: Value,
}

impl WsEnvelope {
    pub fn new(msg_type: impl Into<String>, data: Value) -> Self {
        Self {
            msg_type: msg_type.into(),
            data,
        }
    }

    pub fn state(state: &MixerState) -> Self {
        Self::new("state", serde_json::to_value(state).unwrap_or(Value::Null))
    }

    pub fn meter(snapshot: &MeterSnapshot) -> Self {
        Self::new(
            "meter",
            serde_json::to_value(snapshot).unwrap_or(Value::Null),
        )
    }

    pub fn event(event: &MixerEvent) -> Self {
        Self::new("event", serde_json::to_value(event).unwrap_or(Value::Null))
    }

    pub fn pong() -> Self {
        Self::new("pong", json!({ "status": "ok" }))
    }

    pub fn ack(data: Value) -> Self {
        Self::new("ack", data)
    }

    pub fn error(error: &AudTatoError) -> Self {
        Self::new("error", error_body(error))
    }
}

/// Builds the `{code, message, field}` object shared by HTTP and WS errors.
pub fn error_body(error: &AudTatoError) -> Value {
    json!({
        "code": error.error_code(),
        "message": error.to_string(),
        "field": error.field(),
    })
}
