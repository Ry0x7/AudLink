//! REST handlers for the embedded control API.
//!
//! Every handler delegates validation and state mutation to `MixerService`
//! and maps failures through [`ApiError`] into the structured JSON envelope.

use std::str::FromStr;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::Json;

use crate::api::dto::{
    AddPluginRequest, ApiError, ApiResult, AuditionRequest, CreateMixRequest,
    DiscordStreamSafeRequest, DualOutputRequest, HealthResponse, MixSendRequest,
    PlayRecordingRequest, PluginPatchRequest, PresetRequest, RecorderStartRequest, ReorderRequest,
    SaveProfileRequest,
};
use crate::api::ApiBackupStore;
use crate::audio::soundboard::{delete_recording as remove_recording_file, recording_path};
use crate::audio::{list_recordings as list_recording_files, DEFAULT_RECORDINGS_DIR};
use crate::domain::models::{
    AntiFeedbackConfig, AudioAppInfo, AudioDeviceInfo, AudioEngineConfig, AudioEngineStatus,
    AudioSource, AutoSeparateSummary, BananaBus, BusPatch, ChannelConfig, ChannelId, ChannelPatch,
    ChannelState, CustomMixPatch, CustomMixState, DiscordStreamSafeSummary, DspChainConfig,
    EndpointAppSession, MasterBusState, MixId, MixerState, PluginDescriptor, ProfileSummary,
    RecorderStatus, RecordingFileInfo, RecordingSource, RoutingDiagnostics, SoundPad,
    SpatialConfig, WavBitDepth,
};
use crate::domain::MixerService;
use crate::error::AudTatoError;
use crate::plugins::scan_plugins as scan_plugin_dirs;
use crate::system::backup::{
    parse_backup_json, AppBackup, BackupImportSummary, LegacyAppInstallation,
};

type SharedService = State<Arc<MixerService>>;

/// Maps an Axum JSON extraction rejection (malformed body, wrong types,
/// non-finite numbers such as `NaN`) onto the structured validation envelope
/// so clients always see `400` + `{error:{code,message,field}}`.
fn json_body<T>(payload: Result<Json<T>, JsonRejection>) -> ApiResult<T> {
    payload.map(|Json(value)| value).map_err(|rejection| {
        ApiError::from(AudTatoError::validation(
            "body",
            format!("invalid JSON body: {rejection}"),
        ))
    })
}

fn parse_channel_id(raw: &str) -> ApiResult<ChannelId> {
    ChannelId::from_str(raw).map_err(ApiError::from)
}

fn parse_mix_id(raw: &str) -> ApiResult<MixId> {
    MixId::parse_str(raw.trim()).map_err(|_| {
        ApiError::from(AudTatoError::validation(
            "mix_id",
            format!("invalid mix id: {raw}"),
        ))
    })
}

/// Accepts `monitor|a1`, `stream|b1`, `a2`, `a3`, `b2`.
fn parse_bus(raw: &str) -> ApiResult<BananaBus> {
    BananaBus::from_str(raw).map_err(ApiError::from)
}

pub async fn health(State(service): SharedService) -> ApiResult<Json<HealthResponse>> {
    let status = service.engine_status();
    Ok(Json(HealthResponse {
        status: "ok".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        backend: status.backend_name.clone(),
        engine_running: status.running,
        xrun_count: status.xrun_count,
        channel_count: service.list_channels().len(),
    }))
}

pub async fn get_state(State(service): SharedService) -> Json<MixerState> {
    Json(service.state_snapshot())
}

pub async fn list_devices(State(service): SharedService) -> ApiResult<Json<Vec<AudioDeviceInfo>>> {
    Ok(Json(service.list_devices()?))
}

pub async fn list_audio_apps(State(service): SharedService) -> ApiResult<Json<Vec<AudioAppInfo>>> {
    Ok(Json(service.list_audio_apps()?))
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct AppSessionVolumeRequest {
    pub endpoint_id: String,
    pub process_name: String,
    #[serde(default)]
    pub pid: Option<u32>,
    pub volume: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct AppSessionMuteRequest {
    pub endpoint_id: String,
    pub process_name: String,
    #[serde(default)]
    pub pid: Option<u32>,
    pub muted: bool,
}

pub async fn list_endpoint_app_sessions(
    State(service): SharedService,
) -> ApiResult<Json<Vec<EndpointAppSession>>> {
    Ok(Json(service.list_endpoint_app_sessions()?))
}

pub async fn set_app_session_volume(
    State(service): SharedService,
    payload: Result<Json<AppSessionVolumeRequest>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let req: AppSessionVolumeRequest = json_body(payload)?;
    service.set_app_session_volume(&req.endpoint_id, &req.process_name, req.pid, req.volume)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_app_session_mute(
    State(service): SharedService,
    payload: Result<Json<AppSessionMuteRequest>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let req: AppSessionMuteRequest = json_body(payload)?;
    service.set_app_session_mute(&req.endpoint_id, &req.process_name, req.pid, req.muted)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn auto_separate_apps(
    State(service): SharedService,
) -> ApiResult<Json<AutoSeparateSummary>> {
    Ok(Json(service.auto_separate_apps()?))
}

pub async fn apply_voicemeeter_potato_preset(
    State(service): SharedService,
) -> ApiResult<Json<MixerState>> {
    Ok(Json(service.apply_voicemeeter_potato_preset()?))
}

pub async fn set_discord_stream_safe(
    State(service): SharedService,
    body: axum::body::Bytes,
) -> ApiResult<Json<DiscordStreamSafeSummary>> {
    let req: DiscordStreamSafeRequest = if body.iter().all(u8::is_ascii_whitespace) {
        DiscordStreamSafeRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ApiError::from(AudTatoError::validation("body", e.to_string())))?
    };
    Ok(Json(service.set_discord_stream_safe(req.enabled)?))
}

pub async fn routing_diagnostics(
    State(service): SharedService,
) -> ApiResult<Json<RoutingDiagnostics>> {
    Ok(Json(service.routing_diagnostics()?))
}

pub async fn set_channel_source(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<AudioSource>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let source: AudioSource = json_body(payload)?;
    Ok(Json(service.set_channel_source(id, source)?))
}

pub async fn list_mixes(State(service): SharedService) -> Json<Vec<CustomMixState>> {
    Json(service.list_mixes())
}

pub async fn create_mix(
    State(service): SharedService,
    payload: Result<Json<CreateMixRequest>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<CustomMixState>)> {
    let req: CreateMixRequest = json_body(payload)?;
    let mix = service.create_mix(&req.name, req.kind, req.output_device_id)?;
    Ok((StatusCode::CREATED, Json(mix)))
}

pub async fn update_mix(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<CustomMixPatch>, JsonRejection>,
) -> ApiResult<Json<CustomMixState>> {
    let id = parse_mix_id(&id)?;
    let patch: CustomMixPatch = json_body(payload)?;
    Ok(Json(service.update_mix(id, patch)?))
}

pub async fn delete_mix(
    State(service): SharedService,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    service.delete_mix(parse_mix_id(&id)?)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_channel_mix_send(
    State(service): SharedService,
    Path((id, mix_id)): Path<(String, String)>,
    payload: Result<Json<MixSendRequest>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let mix_id = parse_mix_id(&mix_id)?;
    let req: MixSendRequest = json_body(payload)?;
    Ok(Json(service.set_channel_mix_send(
        id,
        mix_id,
        req.gain_db,
        req.muted,
        req.routed,
    )?))
}

pub async fn list_channels(State(service): SharedService) -> Json<Vec<ChannelState>> {
    Json(service.list_channels())
}

pub async fn create_channel(
    State(service): SharedService,
    payload: Result<Json<ChannelConfig>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<ChannelState>)> {
    let config: ChannelConfig = json_body(payload)?;
    let created = service.create_channel(config)?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn create_channel_from_app(
    State(service): SharedService,
    payload: Result<Json<AudioAppInfo>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<ChannelState>)> {
    let app: AudioAppInfo = json_body(payload)?;
    let created = service.create_app_channel(app)?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn get_channel(
    State(service): SharedService,
    Path(id): Path<String>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    Ok(Json(service.get_channel(id)?))
}

pub async fn update_channel(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<ChannelPatch>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let patch: ChannelPatch = json_body(payload)?;
    Ok(Json(service.update_channel(id, patch)?))
}

pub async fn delete_channel(
    State(service): SharedService,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = parse_channel_id(&id)?;
    service.delete_channel(id)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn update_channel_dsp(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<DspChainConfig>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let dsp: DspChainConfig = json_body(payload)?;
    Ok(Json(service.update_channel_dsp(id, dsp)?))
}

pub async fn set_channel_spatial(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<SpatialConfig>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let spatial: SpatialConfig = json_body(payload)?;
    Ok(Json(service.set_channel_spatial(id, spatial)?))
}

pub async fn set_channel_anti_feedback(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<AntiFeedbackConfig>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let config: AntiFeedbackConfig = json_body(payload)?;
    Ok(Json(service.set_channel_anti_feedback(id, config)?))
}

pub async fn reorder_channels(
    State(service): SharedService,
    payload: Result<Json<ReorderRequest>, JsonRejection>,
) -> ApiResult<Json<Vec<ChannelState>>> {
    let request: ReorderRequest = json_body(payload)?;
    Ok(Json(service.reorder_channels(request.channel_ids)?))
}

pub async fn update_bus(
    State(service): SharedService,
    Path(bus): Path<String>,
    payload: Result<Json<BusPatch>, JsonRejection>,
) -> ApiResult<Json<MasterBusState>> {
    let bus = parse_bus(&bus)?;
    let patch: BusPatch = json_body(payload)?;
    Ok(Json(service.update_banana_bus(bus, patch)?))
}

pub async fn apply_channel_preset(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<PresetRequest>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let req: PresetRequest = json_body(payload)?;
    Ok(Json(service.apply_channel_voice_preset(id, req.preset)?))
}

pub async fn recorder_status(State(service): SharedService) -> Json<RecorderStatus> {
    Json(service.recorder_status())
}

/// An empty body records the Stream bus; a malformed body is still a 400.
pub async fn start_recording(
    State(service): SharedService,
    body: axum::body::Bytes,
) -> ApiResult<Json<RecorderStatus>> {
    let req: RecorderStartRequest = if body.iter().all(u8::is_ascii_whitespace) {
        RecorderStartRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ApiError::from(AudTatoError::validation("body", e.to_string())))?
    };
    let source = req
        .source
        .or_else(|| req.source_bus.map(RecordingSource::from))
        .unwrap_or(RecordingSource::Stream);
    let bit_depth = req.bit_depth.unwrap_or(WavBitDepth::Pcm16);
    Ok(Json(service.start_recording_source(source, bit_depth)?))
}

pub async fn stop_recording(State(service): SharedService) -> ApiResult<Json<RecorderStatus>> {
    Ok(Json(service.stop_recording()?))
}

pub async fn set_audition(
    State(service): SharedService,
    payload: Result<Json<AuditionRequest>, JsonRejection>,
) -> ApiResult<Json<MasterBusState>> {
    let request: AuditionRequest = json_body(payload)?;
    if let Some(mix_id) = request.custom_mix_id {
        return Ok(Json(service.set_audition_custom_mix(mix_id)?));
    }
    let bus = request.bus.ok_or_else(|| {
        ApiError::from(AudTatoError::validation(
            "bus",
            "must provide `bus` (`monitor`, `stream`, `both`) or `custom_mix_id`",
        ))
    })?;
    Ok(Json(service.set_audition_mode(bus)?))
}

pub async fn set_dual_output(
    State(service): SharedService,
    payload: Result<Json<DualOutputRequest>, JsonRejection>,
) -> ApiResult<Json<MasterBusState>> {
    let request: DualOutputRequest = json_body(payload)?;
    if let Some(mirror) = request.mirror_audition {
        service.set_dual_output_mirror(mirror)?;
    }
    Ok(Json(service.set_dual_output_mode(request.mode)?))
}

pub async fn update_engine_config(
    State(service): SharedService,
    payload: Result<Json<AudioEngineConfig>, JsonRejection>,
) -> ApiResult<Json<AudioEngineStatus>> {
    let config: AudioEngineConfig = json_body(payload)?;
    service.reconfigure_engine(config)?;
    Ok(Json(service.engine_status()))
}

pub async fn list_profiles(State(service): SharedService) -> ApiResult<Json<Vec<ProfileSummary>>> {
    Ok(Json(service.list_profiles()?))
}

/// `PUT /api/v1/profiles/{name}`: saves the current mixer state as a profile.
pub async fn save_profile(
    State(service): SharedService,
    Path(name): Path<String>,
) -> ApiResult<Json<ProfileSummary>> {
    Ok(Json(service.save_profile(&name)?))
}

/// `POST /api/v1/profiles` alias: saves the current state under a body name.
pub async fn save_profile_by_body(
    State(service): SharedService,
    payload: Result<Json<SaveProfileRequest>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<ProfileSummary>)> {
    let request: SaveProfileRequest = json_body(payload)?;
    let summary = service.save_profile(&request.name)?;
    Ok((StatusCode::CREATED, Json(summary)))
}

pub async fn activate_profile(
    State(service): SharedService,
    Path(name): Path<String>,
) -> ApiResult<Json<MixerState>> {
    Ok(Json(service.activate_profile(&name)?))
}

pub async fn delete_profile(
    State(service): SharedService,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    service.delete_profile(&name)?;
    Ok(StatusCode::NO_CONTENT)
}

fn parse_slot_id(raw: &str) -> ApiResult<uuid::Uuid> {
    uuid::Uuid::parse_str(raw.trim()).map_err(|_| {
        ApiError::from(AudTatoError::validation(
            "slot_id",
            format!("invalid plugin slot id: {raw}"),
        ))
    })
}

fn recordings_dir(service: &MixerService) -> std::path::PathBuf {
    match service.recorder_status().recordings_dir.trim() {
        "" => DEFAULT_RECORDINGS_DIR.into(),
        dir => dir.into(),
    }
}

pub async fn list_recordings(State(service): SharedService) -> Json<Vec<RecordingFileInfo>> {
    Json(list_recording_files(&recordings_dir(&service)))
}

pub async fn delete_recording(
    State(service): SharedService,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    remove_recording_file(&recordings_dir(&service), &name)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn play_recording(
    State(service): SharedService,
    payload: Result<Json<PlayRecordingRequest>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let req: PlayRecordingRequest = json_body(payload)?;
    let path = recording_path(&recordings_dir(&service), &req.file_name)?;
    service.play_wav_file(&path)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_sound_pads(State(service): SharedService) -> Json<Vec<SoundPad>> {
    Json(service.sound_pads())
}

pub async fn trigger_pad(
    State(service): SharedService,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    service.trigger_sound_pad(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn stop_soundboard(State(service): SharedService) -> StatusCode {
    service.stop_soundboard();
    StatusCode::NO_CONTENT
}

/// Catalog of the last scan; scans once if nothing has been scanned yet.
pub async fn list_plugins(State(service): SharedService) -> ApiResult<Json<Vec<PluginDescriptor>>> {
    match service.plugin_catalog() {
        Some(catalog) => Ok(Json(catalog)),
        None => scan_plugins(State(service)).await,
    }
}

/// Rescans the default plugin folders plus configured extras (off the async runtime).
pub async fn scan_plugins(State(service): SharedService) -> ApiResult<Json<Vec<PluginDescriptor>>> {
    let dirs = service.plugin_scan_dirs();
    let catalog = tokio::task::spawn_blocking(move || scan_plugin_dirs(&dirs))
        .await
        .map_err(|e| ApiError::from(AudTatoError::Internal(format!("plugin scan failed: {e}"))))?;
    service.set_plugin_catalog(catalog.clone());
    Ok(Json(catalog))
}

pub async fn add_plugin(
    State(service): SharedService,
    Path(id): Path<String>,
    payload: Result<Json<AddPluginRequest>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<ChannelState>)> {
    let id = parse_channel_id(&id)?;
    let req: AddPluginRequest = json_body(payload)?;
    let channel = service.add_channel_plugin_by_id(id, &req.plugin_id)?;
    Ok((StatusCode::CREATED, Json(channel)))
}

pub async fn patch_plugin(
    State(service): SharedService,
    Path((id, slot_id)): Path<(String, String)>,
    payload: Result<Json<PluginPatchRequest>, JsonRejection>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    let slot_id = parse_slot_id(&slot_id)?;
    let req: PluginPatchRequest = json_body(payload)?;
    let params: Vec<(u32, f32)> = req
        .parameters
        .iter()
        .map(|p| (p.id, p.normalized))
        .collect();
    Ok(Json(service.update_channel_plugin(
        id,
        slot_id,
        req.enabled,
        &params,
    )?))
}

pub async fn remove_plugin(
    State(service): SharedService,
    Path((id, slot_id)): Path<(String, String)>,
) -> ApiResult<Json<ChannelState>> {
    let id = parse_channel_id(&id)?;
    Ok(Json(
        service.remove_channel_plugin(id, parse_slot_id(&slot_id)?)?,
    ))
}

pub async fn open_plugin_editor(
    State(service): SharedService,
    Path((id, slot_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let id = parse_channel_id(&id)?;
    service.open_plugin_editor(id, parse_slot_id(&slot_id)?)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn export_backup(
    State(service): SharedService,
    State(store): State<Arc<ApiBackupStore>>,
) -> ApiResult<(HeaderMap, Json<AppBackup>)> {
    let backup = store.export_backup(&service)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"audtato-backup.json\""),
    );
    Ok((headers, Json(backup)))
}

pub async fn import_backup(
    State(service): SharedService,
    State(store): State<Arc<ApiBackupStore>>,
    body: axum::body::Bytes,
) -> ApiResult<Json<BackupImportSummary>> {
    let (backup, kind) = parse_backup_json(&body)?;
    let summary = store.import_backup(&service, &backup, kind)?;
    Ok(Json(summary))
}

pub async fn list_legacy_installations(
    State(store): State<Arc<ApiBackupStore>>,
) -> Json<Vec<LegacyAppInstallation>> {
    Json(store.detect_legacy())
}
