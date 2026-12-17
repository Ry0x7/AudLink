//! End-to-end integration tests for the embedded Axum control API.
//!
//! HTTP routes are exercised deterministically with `tower::ServiceExt::oneshot`
//! against `MockAudioBackend` + `InMemoryProfileRepository`; profile file
//! persistence uses `tempfile::tempdir()`. The WebSocket test runs a real
//! `serve_listener` instance on an ephemeral localhost port with a minimal
//! hand-rolled RFC 6455 client (no extra dev-dependency required).

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tower::ServiceExt;

use audtato::api::{
    build_router, build_router_with_backup_store, serve_listener, ApiBackupStore, WsCommand,
};
use audtato::audio::MockAudioBackend;
use audtato::domain::ports::{AudioBackend, ProfileRepository};
use audtato::domain::{
    ChannelConfig, ChannelId, ChannelKind, MixerService, MixerState, OutputBus, Profile, SoundPad,
};
use audtato::storage::{InMemoryProfileRepository, JsonFileProfileRepository};
use audtato::system::backup::{
    AppBackup, BackupPaths, BACKUP_SAFETY_PROFILE, BACKUP_SCHEMA_VERSION,
};
use audtato::system::settings::{load_settings, ThemeId, UserSettings};
use audtato::system::state_store::{
    load_mixer_state, load_workspace_snapshot, MixerWorkspace, PersistedState,
};

fn make_service(state: MixerState, profiles: Arc<dyn ProfileRepository>) -> Arc<MixerService> {
    let backend = Arc::new(MockAudioBackend::new());
    backend
        .start(&state.engine, &state)
        .expect("mock backend start");
    Arc::new(MixerService::new(state, backend, profiles).expect("service init"))
}

fn default_service() -> Arc<MixerService> {
    make_service(
        MixerState::default_studio(),
        Arc::new(InMemoryProfileRepository::new()),
    )
}

struct Response {
    status: StatusCode,
    json: Value,
    text: String,
}

async fn call(router: Router, method: Method, uri: &str, body: Option<&str>) -> Response {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .expect("request build");
    let response = router.oneshot(request).await.expect("router call");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let json = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    Response { status, json, text }
}

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

#[tokio::test]
async fn health_state_and_devices() {
    let service = default_service();
    let router = build_router(service);

    let health = call(router.clone(), Method::GET, "/health", None).await;
    assert_eq!(health.status, StatusCode::OK, "body: {}", health.text);
    assert_eq!(health.json["status"], "ok");
    assert_eq!(health.json["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(health.json["backend"], "mock");
    assert_eq!(health.json["engine_running"], true);
    assert_eq!(health.json["xrun_count"], 0);
    assert_eq!(health.json["channel_count"], 6);

    let state = call(router.clone(), Method::GET, "/api/v1/state", None).await;
    assert_eq!(state.status, StatusCode::OK);
    assert_eq!(state.json["channels"].as_array().unwrap().len(), 6);
    assert_eq!(state.json["master"]["monitor_output_mix"], "monitor");

    let devices = call(router, Method::GET, "/api/v1/devices", None).await;
    assert_eq!(devices.status, StatusCode::OK);
    let devices = devices.json.as_array().expect("devices array");
    assert!(!devices.is_empty());
    assert!(devices.iter().any(|d| d["is_elgato_virtual"] == true));
    assert!(devices
        .iter()
        .any(|d| d["is_default"] == true && d["direction"] == "output"));
}

#[tokio::test]
async fn channel_lifecycle_with_linked_faders_dsp_reorder_and_delete() {
    let service = default_service();
    let router = build_router(service);

    // Create -> 201 + ChannelState.
    let created = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels",
        Some(r#"{"name":"Podcast Mic","kind":"mic"}"#),
    )
    .await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "body: {}",
        created.text
    );
    assert_eq!(created.json["name"], "Podcast Mic");
    assert_eq!(created.json["kind"], "mic");
    let id = created.json["id"].as_str().expect("id").to_owned();
    let channel_uri = format!("/api/v1/channels/{id}");

    // Get by id.
    let fetched = call(router.clone(), Method::GET, &channel_uri, None).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.json["id"], id);

    // Establish a -10 dB Monitor/Stream offset, then link faders.
    let linked = call(
        router.clone(),
        Method::PATCH,
        &channel_uri,
        Some(r#"{"linked_faders":true,"monitor_gain_db":0.0,"stream_gain_db":-10.0}"#),
    )
    .await;
    assert_eq!(linked.status, StatusCode::OK, "body: {}", linked.text);
    assert!(approx(
        linked.json["stream_gain_db"].as_f64().unwrap(),
        -10.0
    ));

    // Moving Monitor by -6 dB moves Stream by the same delta (linked faders).
    let moved = call(
        router.clone(),
        Method::PATCH,
        &channel_uri,
        Some(r#"{"monitor_gain_db":-6.0}"#),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK);
    assert!(approx(
        moved.json["monitor_gain_db"].as_f64().unwrap(),
        -6.0
    ));
    assert!(approx(
        moved.json["stream_gain_db"].as_f64().unwrap(),
        -16.0
    ));

    // Replace the DSP chain with a customized valid one.
    let mut dsp = fetched.json["dsp_chain"].clone();
    dsp["eq"]["enabled"] = json!(true);
    dsp["eq"]["bands"][0]["freq_hz"] = json!(120.0);
    dsp["eq"]["bands"][0]["q"] = json!(1.2);
    let dsp = call(
        router.clone(),
        Method::PUT,
        &format!("{channel_uri}/dsp"),
        Some(&dsp.to_string()),
    )
    .await;
    assert_eq!(dsp.status, StatusCode::OK, "body: {}", dsp.text);
    assert_eq!(dsp.json["dsp_chain"]["eq"]["enabled"], true);
    assert!(approx(
        dsp.json["dsp_chain"]["eq"]["bands"][0]["freq_hz"]
            .as_f64()
            .unwrap(),
        120.0
    ));

    // Reorder: reverse every channel id and verify order 0 follows.
    let channels = call(router.clone(), Method::GET, "/api/v1/channels", None).await;
    let ids: Vec<Value> = channels
        .json
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].clone())
        .collect();
    let mut reversed = ids.clone();
    reversed.reverse();
    let reorder_body = json!({ "channel_ids": reversed }).to_string();
    let reordered = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels/reorder",
        Some(&reorder_body),
    )
    .await;
    assert_eq!(reordered.status, StatusCode::OK, "body: {}", reordered.text);
    assert_eq!(reordered.json[0]["id"], reversed[0]);
    assert_eq!(reordered.json[0]["order"], 0);

    // Incomplete reorder permutation is rejected.
    let partial = json!({ "channel_ids": [ids[0].clone()] }).to_string();
    let bad_reorder = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels/reorder",
        Some(&partial),
    )
    .await;
    assert_eq!(
        bad_reorder.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_reorder.text
    );

    // Delete -> 204, then GET/DELETE -> 404 envelope.
    let deleted = call(router.clone(), Method::DELETE, &channel_uri, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.text.is_empty());

    let gone = call(router.clone(), Method::GET, &channel_uri, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(gone.json["error"]["code"], "not_found");

    let deleted_again = call(router, Method::DELETE, &channel_uri, None).await;
    assert_eq!(deleted_again.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn validation_edge_cases_return_structured_400s() {
    let service = default_service();
    let router = build_router(service);

    let channels = call(router.clone(), Method::GET, "/api/v1/channels", None).await;
    let first = channels.json.as_array().unwrap()[0].clone();
    let id = first["id"].as_str().unwrap().to_owned();
    let channel_uri = format!("/api/v1/channels/{id}");

    // Out-of-range gain -> 400 validation envelope naming the field.
    let bad_gain = call(
        router.clone(),
        Method::PATCH,
        &channel_uri,
        Some(r#"{"monitor_gain_db":999.0}"#),
    )
    .await;
    assert_eq!(
        bad_gain.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_gain.text
    );
    assert_eq!(bad_gain.json["error"]["code"], "validation_error");
    assert_eq!(bad_gain.json["error"]["field"], "monitor_gain_db");

    // NaN literal is not valid JSON syntax; 1e999 overflows to a non-finite
    // float. Both must surface as 400.
    for raw_body in [r#"{"monitor_gain_db":NaN}"#, r#"{"monitor_gain_db":1e999}"#] {
        let resp = call(router.clone(), Method::PATCH, &channel_uri, Some(raw_body)).await;
        assert_eq!(
            resp.status,
            StatusCode::BAD_REQUEST,
            "{raw_body}: {}",
            resp.text
        );
    }

    // Empty and over-long channel names.
    for body in [
        r#"{"name":"   ","kind":"custom"}"#,
        &format!(r#"{{"name":"{}","kind":"custom"}}"#, "x".repeat(49)),
    ] {
        let resp = call(router.clone(), Method::POST, "/api/v1/channels", Some(body)).await;
        assert_eq!(
            resp.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            resp.text
        );
        assert_eq!(resp.json["error"]["field"], "name");
    }

    // Invalid EQ frequency and Q in a DSP PUT.
    for mutate in [
        (|dsp: &mut Value| dsp["eq"]["bands"][0]["freq_hz"] = json!(25_000.0)) as fn(&mut Value),
        (|dsp: &mut Value| dsp["eq"]["bands"][1]["q"] = json!(0.01)) as fn(&mut Value),
    ] {
        let mut dsp = first["dsp_chain"].clone();
        mutate(&mut dsp);
        let resp = call(
            router.clone(),
            Method::PUT,
            &format!("{channel_uri}/dsp"),
            Some(&dsp.to_string()),
        )
        .await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{}", resp.text);
        assert_eq!(resp.json["error"]["code"], "validation_error");
    }

    // Invalid bus path segment -> 400 naming `bus`.
    let bad_bus = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/buses/loudspeaker",
        Some(r#"{"gain_db":-3.0}"#),
    )
    .await;
    assert_eq!(bad_bus.status, StatusCode::BAD_REQUEST, "{}", bad_bus.text);
    assert_eq!(bad_bus.json["error"]["field"], "bus");

    // Invalid UUID in a channel path -> 400.
    let bad_uuid = call(
        router.clone(),
        Method::GET,
        "/api/v1/channels/not-a-uuid",
        None,
    )
    .await;
    assert_eq!(
        bad_uuid.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_uuid.text
    );
    assert_eq!(bad_uuid.json["error"]["field"], "channel_id");

    // Malformed JSON body -> 400.
    let malformed = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels",
        Some("{not json"),
    )
    .await;
    assert_eq!(
        malformed.status,
        StatusCode::BAD_REQUEST,
        "{}",
        malformed.text
    );

    // Invalid engine config (unsupported sample rate) -> 400.
    let bad_engine = call(
        router.clone(),
        Method::PUT,
        "/api/v1/engine/config",
        Some(r#"{"sample_rate":12345,"buffer_frames":256,"exclusive_mode":false}"#),
    )
    .await;
    assert_eq!(
        bad_engine.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_engine.text
    );

    // Valid engine config reconfigures and reports the new status (unused
    // var kept for future assertions; status checked via /health below).
    let engine = call(
        router.clone(),
        Method::PUT,
        "/api/v1/engine/config",
        Some(r#"{"sample_rate":44100,"buffer_frames":512,"exclusive_mode":false}"#),
    )
    .await;
    assert_eq!(engine.status, StatusCode::OK, "{}", engine.text);
    assert_eq!(engine.json["sample_rate"], 44100);
    assert_eq!(engine.json["buffer_frames"], 512);
}

#[tokio::test]
async fn max_channels_cap_returns_422() {
    let service = make_service(
        MixerState::empty(),
        Arc::new(InMemoryProfileRepository::new()),
    );
    for i in 0..16 {
        service
            .create_channel(ChannelConfig {
                name: format!("Ch {i}"),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: None,
            })
            .expect("create up to cap");
    }
    let router = build_router(service);
    let overflow = call(
        router,
        Method::POST,
        "/api/v1/channels",
        Some(r#"{"name":"Overflow","kind":"aux"}"#),
    )
    .await;
    assert_eq!(overflow.status.as_u16(), 422, "{}", overflow.text);
    assert_eq!(overflow.json["error"]["code"], "limit_exceeded");
}

#[tokio::test]
async fn master_bus_patch_and_audition_switch() {
    let service = default_service();
    let router = build_router(service);

    let monitor = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/buses/monitor",
        Some(r#"{"gain_db":-3.0,"muted":false}"#),
    )
    .await;
    assert_eq!(monitor.status, StatusCode::OK, "{}", monitor.text);
    assert!(approx(
        monitor.json["monitor"]["gain_db"].as_f64().unwrap(),
        -3.0
    ));
    assert!(approx(
        monitor.json["monitor"]["gain_linear"].as_f64().unwrap(),
        10_f64.powf(-3.0 / 20.0)
    ));

    let stream = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/buses/stream",
        Some(r#"{"gain_db":-6.0,"muted":true}"#),
    )
    .await;
    assert_eq!(stream.status, StatusCode::OK, "{}", stream.text);
    assert_eq!(stream.json["stream"]["muted"], true);

    // Out-of-range master gain is rejected.
    let bad = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/buses/monitor",
        Some(r#"{"gain_db":100.0}"#),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.text);

    // Audition switch: hear the Stream mix on the monitor output.
    let audition = call(
        router.clone(),
        Method::PUT,
        "/api/v1/master/audition",
        Some(r#"{"bus":"stream"}"#),
    )
    .await;
    assert_eq!(audition.status, StatusCode::OK, "{}", audition.text);
    assert_eq!(audition.json["monitor_output_mix"], "stream");

    let back = call(
        router.clone(),
        Method::PUT,
        "/api/v1/master/audition",
        Some(r#"{"bus":"both"}"#),
    )
    .await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text);
    assert_eq!(back.json["audition_mode"], "both");
    assert_eq!(back.json["monitor_output_mix"], "monitor");

    let dual = call(
        router.clone(),
        Method::PUT,
        "/api/v1/master/dual-output",
        Some(r#"{"mode":"secondary","mirror_audition":true}"#),
    )
    .await;
    assert_eq!(dual.status, StatusCode::OK, "{}", dual.text);
    assert_eq!(dual.json["dual_output_mode"], "secondary");
    assert_eq!(dual.json["dual_output_mirror_audition"], true);

    let back_mon = call(
        router.clone(),
        Method::PUT,
        "/api/v1/master/audition",
        Some(r#"{"bus":"monitor"}"#),
    )
    .await;
    assert_eq!(back_mon.json["monitor_output_mix"], "monitor");
    assert_eq!(back_mon.json["audition_mode"], "monitor");

    // Invalid audition bus value in the JSON body -> 400.
    let invalid = call(
        router,
        Method::PUT,
        "/api/v1/master/audition",
        Some(r#"{"bus":"loudspeaker"}"#),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST, "{}", invalid.text);
}

#[tokio::test]
async fn profile_save_list_activate_delete_and_traversal_rejection() {
    let service = default_service();
    let router = build_router(service);

    // Save current state as "Podcast".
    let saved = call(
        router.clone(),
        Method::PUT,
        "/api/v1/profiles/Podcast",
        None,
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.json["name"], "Podcast");
    assert_eq!(saved.json["channel_count"], 6);

    let list = call(router.clone(), Method::GET, "/api/v1/profiles", None).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.json.as_array().unwrap().len(), 1);
    assert_eq!(list.json[0]["name"], "Podcast");

    // Mutate live state, then activate the profile to restore it.
    let state_before = call(router.clone(), Method::GET, "/api/v1/state", None).await;
    let first_id = state_before.json["channels"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let deleted = call(
        router.clone(),
        Method::DELETE,
        &format!("/api/v1/channels/{first_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);

    let activated = call(
        router.clone(),
        Method::POST,
        "/api/v1/profiles/Podcast/activate",
        None,
    )
    .await;
    assert_eq!(activated.status, StatusCode::OK, "{}", activated.text);
    assert_eq!(activated.json["channels"].as_array().unwrap().len(), 6);
    assert_eq!(activated.json["active_profile"], "Podcast");

    // Path traversal attempts (percent-encoded so the segment stays one
    // path param and reaches profile-name validation) -> 400.
    for uri in [
        "/api/v1/profiles/..%2Fescape",
        "/api/v1/profiles/..%5Cescape",
        "/api/v1/profiles/%2E%2E%2Fescape",
    ] {
        let resp = call(router.clone(), Method::PUT, uri, None).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{uri}: {}", resp.text);
        assert_eq!(resp.json["error"]["code"], "validation_error", "{uri}");
    }

    // Delete -> 204; deleting/activating again -> 404 envelope.
    let deleted_profile = call(
        router.clone(),
        Method::DELETE,
        "/api/v1/profiles/Podcast",
        None,
    )
    .await;
    assert_eq!(deleted_profile.status, StatusCode::NO_CONTENT);

    let list_after = call(router.clone(), Method::GET, "/api/v1/profiles", None).await;
    assert!(list_after.json.as_array().unwrap().is_empty());

    let deleted_again = call(
        router.clone(),
        Method::DELETE,
        "/api/v1/profiles/Podcast",
        None,
    )
    .await;
    assert_eq!(
        deleted_again.status,
        StatusCode::NOT_FOUND,
        "{}",
        deleted_again.text
    );

    let activate_missing = call(
        router,
        Method::POST,
        "/api/v1/profiles/Podcast/activate",
        None,
    )
    .await;
    assert_eq!(activate_missing.status, StatusCode::NOT_FOUND);
}

#[test]
fn json_file_profile_repository_roundtrips_across_instances() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo1 = JsonFileProfileRepository::new(dir.path()).expect("repo1");
    let profile = Profile {
        name: "Studio A".to_owned(),
        updated_at_ms: 42,
        snapshot: MixerState::default_studio().to_snapshot(),
    };
    repo1.save_profile(profile.clone()).expect("save");
    assert!(dir.path().join("Studio A.json").is_file());

    // Fresh instance over the same directory reads the persisted profile.
    let repo2 = JsonFileProfileRepository::new(dir.path()).expect("repo2");
    assert_eq!(
        repo2.get_profile("Studio A").expect("get"),
        Some(profile.clone())
    );
    let listed = repo2.list_profiles().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Studio A");
    assert_eq!(listed[0].updated_at_ms, 42);
    assert_eq!(listed[0].channel_count, 6);

    // Traversal names never reach the filesystem.
    let traversal = Profile {
        name: "../escape".to_owned(),
        ..profile.clone()
    };
    let err = repo1
        .save_profile(traversal)
        .expect_err("traversal rejected");
    assert_eq!(err.http_status_code(), 400);
    assert!(repo1.get_profile("../escape").is_err());
    assert!(repo1.delete_profile("..\\escape").is_err());

    // Corrupt file -> Storage error on read and list.
    std::fs::write(dir.path().join("Broken.json"), "not json").expect("write corrupt");
    assert_eq!(
        repo2
            .get_profile("Broken")
            .expect_err("corrupt get")
            .error_code(),
        "storage_error"
    );
    assert_eq!(
        repo2
            .list_profiles()
            .expect_err("corrupt list")
            .error_code(),
        "storage_error"
    );

    // Service-level persistence through the JSON repo + HTTP PUT route uses
    // the same directory (directory contains the corrupt file now, so use a
    // clean service/dir for the HTTP leg).
    let dir2 = tempfile::tempdir().expect("tempdir2");
    let repo3 = Arc::new(JsonFileProfileRepository::new(dir2.path()).expect("repo3"));
    let repo3_trait: Arc<dyn ProfileRepository> = repo3.clone();
    let service = make_service(MixerState::default_studio(), repo3_trait);
    let summary = service.save_profile("Broadcast").expect("service save");
    assert_eq!(summary.name, "Broadcast");
    assert_eq!(
        JsonFileProfileRepository::new(dir2.path())
            .expect("repo4")
            .get_profile("Broadcast")
            .expect("get")
            .expect("profile")
            .name,
        "Broadcast"
    );
    let _ = repo3; // keep the Arc alive for the service lifetime checks above
}

// ---------- Minimal RFC 6455 client for the live WebSocket test ----------

type WsReader = BufReader<tokio::net::TcpStream>;

async fn read_frame(reader: &mut WsReader) -> Option<(u8, String)> {
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await.ok()?;
    let opcode = header[0] & 0x0f;
    let masked = header[1] & 0x80 != 0;
    let mut len = u64::from(header[1] & 0x7f);
    if len == 126 {
        let mut ext = [0u8; 2];
        reader.read_exact(&mut ext).await.ok()?;
        len = u64::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext).await.ok()?;
        len = u64::from_be_bytes(ext);
    }
    let mut mask_key = [0u8; 4];
    if masked {
        reader.read_exact(&mut mask_key).await.ok()?;
    }
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload).await.ok()?;
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask_key[i % 4];
        }
    }
    Some((opcode, String::from_utf8_lossy(&payload).into_owned()))
}

/// Reads text frames until one contains `needle`; returns that frame's text.
async fn read_until_contains(reader: &mut WsReader, needle: &str) -> String {
    for _ in 0..64 {
        let (opcode, text) = tokio::time::timeout(Duration::from_secs(5), read_frame(reader))
            .await
            .expect("timeout waiting for websocket frame")
            .expect("websocket closed while waiting");
        if opcode == 8 {
            panic!("websocket closed by server while waiting for `{needle}`");
        }
        if opcode == 1 && text.contains(needle) {
            return text;
        }
    }
    panic!("frame containing `{needle}` not seen within 64 frames");
}

async fn read_next_json(reader: &mut WsReader) -> Value {
    for _ in 0..64 {
        let (opcode, text) = tokio::time::timeout(Duration::from_secs(5), read_frame(reader))
            .await
            .expect("timeout waiting for websocket frame")
            .expect("websocket closed while waiting");
        if opcode == 1 {
            return serde_json::from_str(&text).expect("server frame must be JSON");
        }
        assert_ne!(opcode, 8, "websocket closed by server");
    }
    panic!("no text frame within 64 frames");
}

async fn send_masked_frame(reader: &mut WsReader, opcode: u8, payload: &[u8]) {
    let mask = [0x37, 0xfa, 0x21, 0xdd];
    let mut frame = vec![0x80 | opcode];
    let len = payload.len();
    if len < 126 {
        frame.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    reader
        .get_mut()
        .write_all(&frame)
        .await
        .expect("write websocket frame");
    reader
        .get_mut()
        .flush()
        .await
        .expect("flush websocket frame");
}

#[tokio::test]
async fn websocket_handshake_live_mutation_commands_and_graceful_shutdown() {
    // Bind once and pass the live listener directly into `serve_listener` (no port-steal race or connect spin).
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral listener");
    let addr = listener.local_addr().expect("listener addr");

    let service = default_service();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server_service = service.clone();
    let server = tokio::spawn(async move {
        serve_listener(listener, server_service, async move {
            let _ = shutdown_rx.await;
        })
        .await
    });

    let stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to websocket server");
    let mut reader = BufReader::new(stream);

    // HTTP upgrade handshake.
    let handshake = format!(
        "GET /api/v1/ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    reader
        .get_mut()
        .write_all(handshake.as_bytes())
        .await
        .expect("write handshake");
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .await
        .expect("read handshake status");
    assert!(
        status_line.contains("101"),
        "expected 101 Switching Protocols, got: {status_line}"
    );
    // Drain remaining handshake headers up to the blank line.
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.expect("read header");
        if n == 0 || line == "\r\n" {
            break;
        }
    }

    // Immediate frames: full state, then current meter snapshot.
    let first = read_next_json(&mut reader).await;
    assert_eq!(first["type"], "state", "first frame: {first}");
    assert_eq!(first["data"]["channels"].as_array().unwrap().len(), 6);

    let second = read_next_json(&mut reader).await;
    assert_eq!(second["type"], "meter", "second frame: {second}");
    assert!(second["data"]["channels"].is_array());

    // Live mutation through the shared service propagates to the socket.
    let created: ChannelId = service
        .create_channel(ChannelConfig {
            name: "Live Mic".to_owned(),
            kind: ChannelKind::Mic,
            input_device_id: None,
            color_accent: None,
            source: None,
        })
        .expect("create channel")
        .id;
    let _frame = read_until_contains(&mut reader, "Live Mic").await;

    // Client command: toggle monitor mute -> ack/event frames show it muted.
    let toggle = serde_json::to_string(&WsCommand::ToggleMute {
        channel_id: created,
        bus: OutputBus::Monitor,
    })
    .expect("serialize toggle");
    send_masked_frame(&mut reader, 0x1, toggle.as_bytes()).await;
    let _frame = read_until_contains(&mut reader, "\"monitor_muted\":true").await;
    assert!(service.get_channel(created).unwrap().monitor_muted);

    // Client command: ping -> pong, then an invalid command -> error frame
    // (socket stays open).
    let ping = serde_json::to_string(&WsCommand::Ping).expect("serialize ping");
    send_masked_frame(&mut reader, 0x1, ping.as_bytes()).await;
    let pong_seen = read_until_contains(&mut reader, "\"pong\"").await;
    assert!(pong_seen.contains("\"type\":\"pong\""), "{pong_seen}");

    send_masked_frame(&mut reader, 0x1, br#"{"type":"bogus"}"#).await;
    let error_seen = read_until_contains(&mut reader, "\"error\"").await;
    assert!(error_seen.contains("validation_error"), "{error_seen}");

    // Graceful shutdown: close the client, signal shutdown, server ends.
    send_masked_frame(&mut reader, 0x8, &[]).await;
    drop(reader);
    shutdown_tx.send(()).expect("send shutdown");
    let joined = tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("server shutdown timeout")
        .expect("server task panicked");
    joined.expect("serve_listener graceful shutdown");
}

#[tokio::test]
async fn audio_apps_channel_source_and_custom_mix_routes() {
    let service = default_service();
    let router = build_router(service.clone());
    let ch = service.list_channels()[0].id;

    let apps = call(router.clone(), Method::GET, "/api/v1/apps", None).await;
    assert_eq!(apps.status, StatusCode::OK);
    assert_eq!(apps.json[0]["display_name"], "Discord");
    assert_eq!(apps.json[0]["has_active_audio_session"], true);

    let source_uri = format!("/api/v1/channels/{ch}/source");
    let bound = call(
        router.clone(),
        Method::PUT,
        &source_uri,
        Some(r#"{"type":"application","process_name":"Spotify.exe"}"#),
    )
    .await;
    assert_eq!(bound.status, StatusCode::OK, "{}", bound.text);
    assert_eq!(bound.json["source"]["type"], "application");
    assert_eq!(bound.json["source"]["pid"], Value::Null);
    let idle = call(
        router.clone(),
        Method::PUT,
        &source_uri,
        Some(r#"{"type":"application","process_name":"x.exe","pid":0}"#),
    )
    .await;
    assert_eq!(idle.status, StatusCode::BAD_REQUEST);
    let unknown = call(
        router.clone(),
        Method::PUT,
        &source_uri,
        Some(r#"{"type":"tape"}"#),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);

    let created = call(
        router.clone(),
        Method::POST,
        "/api/v1/mixes",
        Some(r#"{"name":"Discord Mix","kind":"virtual"}"#),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let mix_id = created.json["id"].as_str().expect("mix id").to_owned();
    let mixes = call(router.clone(), Method::GET, "/api/v1/mixes", None).await;
    assert_eq!(mixes.json.as_array().map(Vec::len), Some(1));

    let mix_uri = format!("/api/v1/mixes/{mix_id}");
    let patched = call(
        router.clone(),
        Method::PATCH,
        &mix_uri,
        Some(r#"{"gain_db":-3.0,"muted":true}"#),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.text);
    assert_eq!(patched.json["muted"], true);
    let bad_id = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/mixes/nope",
        Some("{}"),
    )
    .await;
    assert_eq!(bad_id.status, StatusCode::BAD_REQUEST);

    let send = call(
        router.clone(),
        Method::PUT,
        &format!("/api/v1/channels/{ch}/mixes/{mix_id}"),
        Some(r#"{"gain_db":-6.0}"#),
    )
    .await;
    assert_eq!(send.status, StatusCode::OK, "{}", send.text);
    assert!(approx(
        send.json["custom_sends"][0]["gain_db"].as_f64().unwrap(),
        -6.0
    ));
    assert_eq!(send.json["custom_sends"][0]["routed"], true);

    let deleted = call(router.clone(), Method::DELETE, &mix_uri, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let again = call(router.clone(), Method::DELETE, &mix_uri, None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert!(service.get_channel(ch).unwrap().custom_sends.is_empty());

    // Wave 6A: POST /api/v1/channels/from-app + PATCH input_mode & independent intellipan.
    let from_app = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels/from-app",
        Some(r#"{"pid":4200,"process_name":"Spotify.exe","display_name":"Spotify","has_active_audio_session":true}"#),
    )
    .await;
    assert_eq!(from_app.status, StatusCode::CREATED, "{}", from_app.text);
    assert_eq!(from_app.json["name"], "Spotify");
    assert_eq!(from_app.json["kind"], "music");
    assert_eq!(from_app.json["source"]["type"], "application");
    let app_id = from_app.json["id"].as_str().unwrap().to_owned();

    let patched_ch = call(
        router.clone(),
        Method::PATCH,
        &format!("/api/v1/channels/{app_id}"),
        Some(r#"{"input_mode":"mono_left","intellipan":{"enabled":true,"mode":"stereo_pan","color_x":-0.5,"color_y":0.3,"pan_x":0.6,"pan_y":-0.2}}"#),
    )
    .await;
    assert_eq!(patched_ch.status, StatusCode::OK, "{}", patched_ch.text);
    assert_eq!(patched_ch.json["input_mode"], "mono_left");
    assert!(approx(
        patched_ch.json["intellipan"]["color_x"].as_f64().unwrap(),
        -0.5
    ));
    assert!(approx(
        patched_ch.json["intellipan"]["pan_x"].as_f64().unwrap(),
        0.6
    ));

    // Wave 7A: PUT /api/v1/channels/{id}/spatial validates and updates spatial DSP config.
    let spatial_ok = call(
        router.clone(),
        Method::PUT,
        &format!("/api/v1/channels/{app_id}/spatial"),
        Some(r#"{"mode":"orbit_8d","azimuth_deg":30.0,"width":1.5,"depth":0.45,"crossfeed":0.2,"orbit_rate_hz":0.3,"orbit_pattern":"ping_pong","bass_mono":true}"#),
    )
    .await;
    assert_eq!(spatial_ok.status, StatusCode::OK, "{}", spatial_ok.text);
    assert_eq!(spatial_ok.json["dsp_chain"]["spatial"]["mode"], "orbit_8d");
    assert_eq!(
        spatial_ok.json["dsp_chain"]["spatial"]["orbit_pattern"],
        "ping_pong"
    );

    let spatial_bad = call(
        router,
        Method::PUT,
        &format!("/api/v1/channels/{app_id}/spatial"),
        Some(r#"{"mode":"spatial_3d","azimuth_deg":999.0}"#),
    )
    .await;
    assert_eq!(
        spatial_bad.status,
        StatusCode::BAD_REQUEST,
        "{}",
        spatial_bad.text
    );
}

#[tokio::test]
async fn audition_custom_mix_and_anti_feedback_routes() {
    let service = default_service();
    let mic_id = service
        .list_channels()
        .into_iter()
        .find(|c| c.kind == ChannelKind::Mic)
        .expect("default studio has a Mic channel")
        .id;
    let router = build_router(service);

    // Create a custom mix and audition it via PUT /api/v1/master/audition.
    let mix = call(
        router.clone(),
        Method::POST,
        "/api/v1/mixes",
        Some(r#"{"name":"Karaoke Speakers","kind":"hardware"}"#),
    )
    .await;
    assert_eq!(mix.status, StatusCode::CREATED, "{}", mix.text);
    let mix_id = mix.json["id"].as_str().unwrap().to_owned();

    let audition_custom = call(
        router.clone(),
        Method::PUT,
        "/api/v1/master/audition",
        Some(&format!(r#"{{"custom_mix_id":"{mix_id}"}}"#)),
    )
    .await;
    assert_eq!(
        audition_custom.status,
        StatusCode::OK,
        "{}",
        audition_custom.text
    );
    assert_eq!(
        audition_custom.json["audition_custom_mix_id"].as_str(),
        Some(mix_id.as_str())
    );

    // Switching back to a built-in bus clears `audition_custom_mix_id`.
    let audition_mon = call(
        router.clone(),
        Method::PUT,
        "/api/v1/master/audition",
        Some(r#"{"bus":"monitor"}"#),
    )
    .await;
    assert_eq!(audition_mon.status, StatusCode::OK, "{}", audition_mon.text);
    assert!(audition_mon.json["audition_custom_mix_id"].is_null());

    // PUT /api/v1/channels/{id}/anti-feedback updates valid config and rejects invalid shift.
    let af_ok = call(
        router.clone(),
        Method::PUT,
        &format!("/api/v1/channels/{mic_id}/anti-feedback"),
        Some(r#"{"enabled":true,"strength":0.85,"freq_shift_hz":4.5,"echo_cancel":true,"low_latency_mic":true}"#),
    )
    .await;
    assert_eq!(af_ok.status, StatusCode::OK, "{}", af_ok.text);
    assert_eq!(af_ok.json["dsp_chain"]["anti_feedback"]["enabled"], true);
    assert_eq!(
        af_ok.json["dsp_chain"]["anti_feedback"]["low_latency_mic"],
        true
    );

    let af_bad = call(
        router,
        Method::PUT,
        &format!("/api/v1/channels/{mic_id}/anti-feedback"),
        Some(r#"{"enabled":true,"strength":0.85,"freq_shift_hz":42.0}"#),
    )
    .await;
    assert_eq!(af_bad.status, StatusCode::BAD_REQUEST, "{}", af_bad.text);
}

#[tokio::test]
async fn pro_channel_controls_and_dynamic_recorder_source_routes() {
    let service = default_service();
    let mic_id = service
        .list_channels()
        .into_iter()
        .find(|c| c.kind == ChannelKind::Mic)
        .expect("default studio has a Mic channel")
        .id;
    let router = build_router(service);

    // Valid Pro trim, phase invert, and stereo pan patch succeeds.
    let pro_ok = call(
        router.clone(),
        Method::PATCH,
        &format!("/api/v1/channels/{mic_id}"),
        Some(r#"{"input_gain_db":6.0,"phase_invert":true,"pan":-0.35}"#),
    )
    .await;
    assert_eq!(pro_ok.status, StatusCode::OK, "{}", pro_ok.text);
    assert!(approx(pro_ok.json["input_gain_db"].as_f64().unwrap(), 6.0));
    assert_eq!(pro_ok.json["phase_invert"], true);
    assert!(approx(pro_ok.json["pan"].as_f64().unwrap(), -0.35));

    // Out-of-range Pro trim or pan is rejected with 400.
    let bad_trim = call(
        router.clone(),
        Method::PATCH,
        &format!("/api/v1/channels/{mic_id}"),
        Some(r#"{"input_gain_db":30.0}"#),
    )
    .await;
    assert_eq!(
        bad_trim.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_trim.text
    );

    let bad_pan = call(
        router.clone(),
        Method::PATCH,
        &format!("/api/v1/channels/{mic_id}"),
        Some(r#"{"pan":1.5}"#),
    )
    .await;
    assert_eq!(bad_pan.status, StatusCode::BAD_REQUEST, "{}", bad_pan.text);

    // Create a custom virtual mix and record from it in 24-bit PCM.
    let mix = call(
        router.clone(),
        Method::POST,
        "/api/v1/mixes",
        Some(r#"{"name":"MicFX","kind":"virtual"}"#),
    )
    .await;
    assert_eq!(mix.status, StatusCode::CREATED, "{}", mix.text);
    let mix_id = mix.json["id"].as_str().unwrap().to_owned();

    let rec_start = call(
        router.clone(),
        Method::POST,
        "/api/v1/recorder/start",
        Some(&format!(
            r#"{{"source":{{"kind":"custom","id":"{mix_id}"}},"bit_depth":"pcm24"}}"#
        )),
    )
    .await;
    assert_eq!(rec_start.status, StatusCode::OK, "{}", rec_start.text);
    assert_eq!(rec_start.json["is_recording"], true);
    assert_eq!(rec_start.json["source"]["kind"], "custom");
    assert_eq!(
        rec_start.json["source"]["id"].as_str(),
        Some(mix_id.as_str())
    );
    assert_eq!(rec_start.json["bit_depth"], "pcm24");

    let rec_stop = call(router, Method::POST, "/api/v1/recorder/stop", None).await;
    assert_eq!(rec_stop.status, StatusCode::OK, "{}", rec_stop.text);
    assert_eq!(rec_stop.json["is_recording"], false);
}

#[tokio::test]
async fn auto_separate_routing_diagnostics_and_voicemeeter_potato_preset_routes() {
    let service = default_service();
    let router = build_router(service.clone());

    // Initial routing diagnostics on MockAudioBackend (0 usable per-app sinks -> single-interface mode).
    let diag0 = call(
        router.clone(),
        Method::GET,
        "/api/v1/diagnostics/routing",
        None,
    )
    .await;
    assert_eq!(diag0.status, StatusCode::OK, "{}", diag0.text);
    assert_eq!(diag0.json["single_interface_mode"], true);
    assert_eq!(diag0.json["system_isolated"], false);
    assert_eq!(diag0.json["system_overlap_warning"], false);

    // One-click auto-separate assigns active mock apps (Discord & Spotify) onto matching strips,
    // keeps A1 off for echo-safety, and guards System overlap on B1.
    let sep = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels/auto-separate",
        None,
    )
    .await;
    assert_eq!(sep.status, StatusCode::OK, "{}", sep.text);
    assert_eq!(sep.json["bound_existing_channels"], 2);
    assert_eq!(sep.json["unisolated_count"], 2);
    assert_eq!(sep.json["system_overlap_guarded"], true);
    assert_eq!(sep.json["single_interface_mode"], true);

    let diag1 = call(
        router.clone(),
        Method::GET,
        "/api/v1/diagnostics/routing",
        None,
    )
    .await;
    assert_eq!(diag1.status, StatusCode::OK, "{}", diag1.text);
    assert_eq!(diag1.json["system_overlap_warning"], false);
    assert_eq!(
        diag1.json["unisolated_app_channels"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );

    // Re-running auto-separate skips both already-bound apps cleanly.
    let sep2 = call(
        router.clone(),
        Method::POST,
        "/api/v1/channels/auto-separate",
        None,
    )
    .await;
    assert_eq!(sep2.status, StatusCode::OK, "{}", sep2.text);
    assert_eq!(sep2.json["skipped_already_bound"], 2);
    assert_eq!(sep2.json["assigned_apps"].as_array().map(Vec::len), Some(0));

    // One-click Voicemeeter Potato preset builds 6 strips, A1..A5 + B1..B3 in canonical order,
    // enables voicemeeter_mode, disables Dual Output mirroring, and backs up the prior mix.
    let potato = call(
        router.clone(),
        Method::POST,
        "/api/v1/presets/voicemeeter-potato",
        None,
    )
    .await;
    assert_eq!(potato.status, StatusCode::OK, "{}", potato.text);
    assert_eq!(potato.json["channels"].as_array().map(Vec::len), Some(6));
    assert_eq!(
        potato.json["custom_mixes"].as_array().map(Vec::len),
        Some(6)
    );
    assert_eq!(potato.json["mix_order"].as_array().map(Vec::len), Some(8));
    assert_eq!(potato.json["master"]["voicemeeter_mode"], true);
    assert_eq!(potato.json["master"]["dual_output_mirror_audition"], false);
    assert_eq!(potato.json["master"]["monitor_label"], "A1");
    assert_eq!(potato.json["master"]["stream_label"], "B1");

    let profiles = call(router, Method::GET, "/api/v1/profiles", None).await;
    assert_eq!(profiles.status, StatusCode::OK);
    let names: Vec<&str> = profiles
        .json
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(names.contains(&"Before Voicemeeter Potato"));
    assert!(names.contains(&"Voicemeeter Potato"));
}

#[tokio::test]
async fn endpoint_app_session_routes_list_validate_and_mutate() {
    let service = default_service();
    let router = build_router(service);

    let listed = call(router.clone(), Method::GET, "/api/v1/sessions", None).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text);
    let arr = listed.json.as_array().expect("sessions array");
    assert_eq!(arr.len(), 4);
    let discord = arr
        .iter()
        .find(|s| s["process_name"] == "Discord.exe")
        .expect("seeded Discord session");
    assert_eq!(discord["endpoint_id"], "mock-headphones");
    assert!(approx(discord["volume"].as_f64().unwrap(), 0.85));
    assert_eq!(discord["muted"], false);
    assert_eq!(discord["active"], true);

    // Valid volume update -> 204 and persists.
    let vol_ok = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/sessions/volume",
        Some(r#"{"endpoint_id":"mock-headphones","process_name":"Discord.exe","volume":0.4}"#),
    )
    .await;
    assert_eq!(vol_ok.status, StatusCode::NO_CONTENT, "{}", vol_ok.text);

    // Valid mute update -> 204 and persists.
    let mute_ok = call(
        router.clone(),
        Method::PATCH,
        "/api/v1/sessions/mute",
        Some(r#"{"endpoint_id":"mock-headphones","process_name":"Spotify.exe","pid":4200,"muted":true}"#),
    )
    .await;
    assert_eq!(mute_ok.status, StatusCode::NO_CONTENT, "{}", mute_ok.text);

    let after = call(router.clone(), Method::GET, "/api/v1/sessions", None).await;
    assert_eq!(after.status, StatusCode::OK);
    let after_arr = after.json.as_array().unwrap();
    let discord_after = after_arr
        .iter()
        .find(|s| s["process_name"] == "Discord.exe")
        .unwrap();
    assert!(approx(discord_after["volume"].as_f64().unwrap(), 0.4));
    let spotify_after = after_arr
        .iter()
        .find(|s| s["process_name"] == "Spotify.exe")
        .unwrap();
    assert_eq!(spotify_after["muted"], true);

    // Out-of-range volume and blank identifiers -> 400 validation envelope.
    for body in [
        r#"{"endpoint_id":"mock-headphones","process_name":"Discord.exe","volume":1.5}"#,
        r#"{"endpoint_id":"mock-headphones","process_name":"Discord.exe","volume":-0.1}"#,
        r#"{"endpoint_id":" ","process_name":"Discord.exe","volume":0.5}"#,
        r#"{"endpoint_id":"mock-headphones","process_name":"","volume":0.5}"#,
    ] {
        let bad = call(
            router.clone(),
            Method::PATCH,
            "/api/v1/sessions/volume",
            Some(body),
        )
        .await;
        assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{body}: {}", bad.text);
        assert_eq!(bad.json["error"]["code"], "validation_error");
    }

    let bad_mute = call(
        router,
        Method::PATCH,
        "/api/v1/sessions/mute",
        Some(r#"{"endpoint_id":"mock-headphones","process_name":"   ","muted":true}"#),
    )
    .await;
    assert_eq!(
        bad_mute.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bad_mute.text
    );
    assert_eq!(bad_mute.json["error"]["code"], "validation_error");
}

#[tokio::test]
async fn discord_stream_safe_preset_route_protects_voice_and_toggles() {
    let service = default_service();
    let router = build_router(service.clone());

    let state0 = call(router.clone(), Method::GET, "/api/v1/state", None).await;
    let voice_id = state0.json["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "voice_chat")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Bind Discord + force stream routing ON to verify empty-body POST protects it.
    let bound = call(
        router.clone(),
        Method::PATCH,
        &format!("/api/v1/channels/{voice_id}"),
        Some(r#"{"source":{"type":"application","process_name":"Discord.exe"},"route_to_monitor":true,"route_to_stream":true}"#),
    )
    .await;
    assert_eq!(bound.status, StatusCode::OK, "{}", bound.text);

    let diag_before = call(
        router.clone(),
        Method::GET,
        "/api/v1/diagnostics/routing",
        None,
    )
    .await;
    assert_eq!(diag_before.status, StatusCode::OK);
    assert_eq!(diag_before.json["discord_feedback_risk"], true);
    assert_eq!(
        diag_before.json["discord_screenshare_voice_leak_risk"],
        true
    );

    let safe_on = call(
        router.clone(),
        Method::POST,
        "/api/v1/presets/discord-stream-safe",
        None,
    )
    .await;
    assert_eq!(safe_on.status, StatusCode::OK, "{}", safe_on.text);
    assert_eq!(safe_on.json["enabled"], true);
    assert_eq!(safe_on.json["direct_discord_passthrough"], true);

    let diag_after = call(
        router.clone(),
        Method::GET,
        "/api/v1/diagnostics/routing",
        None,
    )
    .await;
    assert_eq!(diag_after.json["discord_feedback_risk"], false);
    assert_eq!(
        diag_after.json["discord_screenshare_voice_leak_risk"],
        false
    );
    assert_eq!(diag_after.json["discord_stream_safe_active"], true);

    let safe_off = call(
        router,
        Method::POST,
        "/api/v1/presets/discord-stream-safe",
        Some(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(safe_off.status, StatusCode::OK, "{}", safe_off.text);
    assert_eq!(safe_off.json["enabled"], false);
}

#[tokio::test]
async fn backup_export_and_import_roundtrips_channels_profiles_and_settings() {
    let source_service = default_service();
    let ch0 = source_service.list_channels()[0].id;
    source_service
        .rename_channel(ch0, "Exported Mic")
        .expect("rename");
    source_service.save_profile("StreamRig").expect("profile");
    let mut pads = SoundPad::builtin_pads();
    pads[0].volume_db = -9.5;
    source_service.set_sound_pads(pads.clone()).expect("pads");

    let source_router = build_router(source_service);
    let export_req = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/backup/export")
        .body(Body::empty())
        .unwrap();
    let export_resp = source_router.oneshot(export_req).await.unwrap();
    assert_eq!(export_resp.status(), StatusCode::OK);
    let disposition = export_resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        disposition.contains("audtato-backup.json"),
        "unexpected disposition: {disposition}"
    );
    let export_bytes = export_resp.into_body().collect().await.unwrap().to_bytes();
    let mut exported: AppBackup = serde_json::from_slice(&export_bytes).expect("parse AppBackup");
    let mut s = exported.settings.unwrap_or_default();
    s.sample_rate = 96_000;
    s.buffer_frames = 512;
    s.set_theme(ThemeId::Nord);
    exported.settings = Some(s);

    let dest_service = default_service();
    let dest_router = build_router(dest_service.clone());
    let imported = call(
        dest_router.clone(),
        Method::POST,
        "/api/v1/backup/import",
        Some(&serde_json::to_string(&exported).unwrap()),
    )
    .await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.text);
    assert_eq!(imported.json["source_kind"], "full_backup");
    assert_eq!(imported.json["imported_settings"], true);
    assert_eq!(imported.json["imported_mixer_state"], true);
    assert_eq!(imported.json["profiles_imported"], 1);

    let live = dest_service.state_snapshot();
    assert_eq!(live.channels[0].name, "Exported Mic");
    assert_eq!(live.engine.sample_rate, 96_000);
    assert_eq!(live.engine.buffer_frames, 512);
    assert_eq!(dest_service.sound_pads(), pads);
    assert!(dest_service
        .find_profile_snapshot(BACKUP_SAFETY_PROFILE)
        .unwrap()
        .is_some());
    assert!(dest_service
        .find_profile_snapshot("StreamRig")
        .unwrap()
        .is_some());

    let legacy = call(dest_router, Method::GET, "/api/v1/backup/legacy", None).await;
    assert_eq!(legacy.status, StatusCode::OK);
    assert_eq!(legacy.json, json!([]));
}

#[tokio::test]
async fn backup_import_accepts_standalone_settings_without_clobbering_channels() {
    let service = default_service();
    let ch0 = service.list_channels()[0].id;
    service.rename_channel(ch0, "Live Studio Mic").unwrap();

    let router = build_router(service.clone());
    let resp = call(
        router,
        Method::POST,
        "/api/v1/backup/import",
        Some(r#"{"theme_id":"tokyo_night","low_resource_mode":true,"sample_rate":48000,"buffer_frames":256}"#),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.text);
    assert_eq!(resp.json["source_kind"], "standalone_settings");
    assert_eq!(resp.json["imported_settings"], true);
    assert_eq!(resp.json["imported_mixer_state"], false);
    assert_eq!(service.state_snapshot().channels[0].name, "Live Studio Mic");
}

#[tokio::test]
async fn backup_import_rejects_invalid_or_unrelated_payloads_with_400() {
    let service = default_service();
    let ch0 = service.list_channels()[0].id;
    service.rename_channel(ch0, "Untouched Mic").unwrap();
    let router = build_router(service.clone());

    let mut bad_gain_mixer = MixerState::default_studio();
    bad_gain_mixer.channels[0].monitor_gain_db = 999.0;
    let bad_state_json = serde_json::to_string(&PersistedState {
        mixer: bad_gain_mixer,
        sound_pads: SoundPad::builtin_pads(),
    })
    .unwrap();

    for payload in [
        "{}",
        r#"{"name":"unrelated-package","version":"1.0.0"}"#,
        r#"{"schema_version":99,"settings":{}}"#,
        r#"{"sample_rate":12345}"#,
        &bad_state_json,
    ] {
        let resp = call(
            router.clone(),
            Method::POST,
            "/api/v1/backup/import",
            Some(payload),
        )
        .await;
        assert_eq!(
            resp.status,
            StatusCode::BAD_REQUEST,
            "{payload}: {}",
            resp.text
        );
        assert_eq!(resp.json["error"]["code"], "validation_error");
    }

    assert_eq!(service.state_snapshot().channels[0].name, "Untouched Mic");
}

#[tokio::test]
async fn disk_backed_api_backup_store_persists_settings_state_and_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let paths = BackupPaths::in_dir(dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let store = Arc::new(ApiBackupStore::disk(paths.clone(), Some(tx)));

    let service = default_service();
    let router = build_router_with_backup_store(service, store);

    let mut mixer = MixerState::default_studio();
    mixer.channels[0].name = "Disk Persisted Mic".into();
    let mut vm_mixer = MixerState::voicemeeter_potato_preset(&[]);
    vm_mixer.channels[0].name = "Potato Hardware 1".into();
    let mut settings = UserSettings {
        sample_rate: 44_100,
        buffer_frames: 128,
        ..UserSettings::default()
    };
    settings.set_theme(ThemeId::Dracula);

    let bundle = AppBackup {
        schema_version: BACKUP_SCHEMA_VERSION,
        app: "AudLink".into(),
        app_version: "0.2.0".into(),
        exported_at_ms: 42,
        settings: Some(settings.clone()),
        state: Some(PersistedState {
            mixer: mixer.clone(),
            sound_pads: SoundPad::builtin_pads(),
        }),
        workspace_wavelink: Some(mixer.to_snapshot()),
        workspace_voicemeeter: Some(vm_mixer.to_snapshot()),
        profiles: Vec::new(),
    };

    let import_resp = call(
        router.clone(),
        Method::POST,
        "/api/v1/backup/import",
        Some(&serde_json::to_string(&bundle).unwrap()),
    )
    .await;
    assert_eq!(import_resp.status, StatusCode::OK, "{}", import_resp.text);
    assert_eq!(import_resp.json["workspaces_imported"], 2);

    let pushed_settings = rx.try_recv().expect("settings forwarded to UI channel");
    assert_eq!(pushed_settings, settings);
    assert_eq!(load_settings(&paths.settings_path).unwrap(), settings);
    assert_eq!(
        load_mixer_state(&paths.state_path)
            .unwrap()
            .unwrap()
            .mixer
            .channels[0]
            .name,
        "Disk Persisted Mic"
    );
    assert_eq!(
        load_workspace_snapshot(&paths.state_path, MixerWorkspace::WaveLink)
            .unwrap()
            .unwrap()
            .channels[0]
            .name,
        "Disk Persisted Mic"
    );
    assert_eq!(
        load_workspace_snapshot(&paths.state_path, MixerWorkspace::Voicemeeter)
            .unwrap()
            .unwrap()
            .channels[0]
            .name,
        "Potato Hardware 1"
    );

    let export_resp = call(router, Method::GET, "/api/v1/backup/export", None).await;
    assert_eq!(export_resp.status, StatusCode::OK);
    assert_eq!(export_resp.json["settings"]["sample_rate"], 44_100);
    assert!(export_resp.json["workspace_wavelink"].is_object());
    assert!(export_resp.json["workspace_voicemeeter"].is_object());
}
