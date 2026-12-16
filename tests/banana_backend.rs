//! API-level tests for the Banana backend pack: five-bus master PATCH, voice
//! presets, and the 1-click WAV tape recorder end-to-end on `MockAudioBackend`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use audtato::api::build_router;
use audtato::audio::MockAudioBackend;
use audtato::domain::ports::AudioBackend;
use audtato::domain::{MixerService, MixerState};
use audtato::storage::InMemoryProfileRepository;

fn service_with(backend: Arc<MockAudioBackend>) -> Arc<MixerService> {
    let state = MixerState::default_studio();
    backend.start(&state.engine, &state).expect("mock start");
    Arc::new(
        MixerService::new(state, backend, Arc::new(InMemoryProfileRepository::new()))
            .expect("service init"),
    )
}

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let req = builder
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn patch_aux_buses_and_aliases() {
    let router = build_router(service_with(Arc::new(MockAudioBackend::new())));

    let (status, body) = call(
        &router,
        Method::PATCH,
        "/api/v1/buses/a2",
        Some(r#"{"gain_db":-9}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["a2"]["gain_db"], -9.0);
    assert_eq!(body["monitor"]["gain_db"], 0.0);

    let (status, body) = call(
        &router,
        Method::PATCH,
        "/api/v1/buses/B1",
        Some(r#"{"muted":true}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stream"]["muted"], true, "B1 aliases the Stream bus");

    let (status, body) = call(&router, Method::PATCH, "/api/v1/buses/c9", Some("{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["field"], "bus");
}

#[tokio::test]
async fn channel_voice_preset() {
    let router = build_router(service_with(Arc::new(MockAudioBackend::new())));
    let (_, channels) = call(&router, Method::GET, "/api/v1/channels", None).await;
    let id = channels[0]["id"].as_str().unwrap().to_owned();
    let uri = format!("/api/v1/channels/{id}/preset");

    let (status, ch) = call(
        &router,
        Method::POST,
        &uri,
        Some(r#"{"preset":"broadcast"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ch}");
    assert_eq!(ch["simple_fx"]["preset"], "broadcast");
    assert_eq!(ch["dsp_chain"]["compressor"]["enabled"], true);

    let (status, _) = call(&router, Method::POST, &uri, Some(r#"{"preset":"loud"}"#)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn recorder_writes_valid_wav_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(MockAudioBackend::new().with_recordings_dir(dir.path()));
    let router = build_router(service_with(Arc::clone(&backend)));

    let (status, idle) = call(&router, Method::GET, "/api/v1/recorder", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(idle["is_recording"], false);

    let (status, started) = call(
        &router,
        Method::POST,
        "/api/v1/recorder/start",
        Some(r#"{"source_bus":"monitor"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    assert_eq!(started["is_recording"], true);
    assert_eq!(started["source_bus"], "monitor");

    let (status, _) = call(&router, Method::POST, "/api/v1/recorder/start", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "single session at a time");

    for _ in 0..20 {
        backend.render_block_deterministic(256);
    }

    let (status, stopped) = call(&router, Method::POST, "/api/v1/recorder/stop", None).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["is_recording"], false);
    assert_eq!(stopped["frames_written"], 20 * 256);
    let path = stopped["last_file"].as_str().unwrap();

    let wav = std::fs::read(path).unwrap();
    let u32_at = |o: usize| u32::from_le_bytes(wav[o..o + 4].try_into().unwrap());
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32_at(24), 48_000);
    assert_eq!(u32_at(40), 20 * 256 * 4);
    assert_eq!(u32_at(4) as usize, wav.len() - 8);
    assert!(wav[44..].iter().any(|&b| b != 0), "non-silent PCM");

    // Stop is idempotent; a default (empty-body) start records the Stream bus.
    let (status, _) = call(&router, Method::POST, "/api/v1/recorder/stop", None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, again) = call(&router, Method::POST, "/api/v1/recorder/start", None).await;
    assert_eq!(again["source_bus"], "stream");
    let (_, done) = call(&router, Method::POST, "/api/v1/recorder/stop", None).await;
    assert_ne!(done["last_file"].as_str().unwrap(), path);

    let (status, _) = call(
        &router,
        Method::POST,
        "/api/v1/recorder/start",
        Some("{bad"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn duplicate_loopback_guards_bus_detach_and_unisolated_app_echo_safety() {
    let router = build_router(service_with(Arc::new(MockAudioBackend::new())));
    let (_, channels) = call(&router, Method::GET, "/api/v1/channels", None).await;
    let game_id = channels[1]["id"].as_str().unwrap().to_owned();
    let music_id = channels[2]["id"].as_str().unwrap().to_owned();
    let voice_id = channels[3]["id"].as_str().unwrap().to_owned();

    // Assign a playback loopback device to Game.
    let (status, _) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/channels/{game_id}/source"),
        Some(r#"{"type":"loopback_device","device_id":"mock-speakers"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Assigning the same LoopbackDevice to Music fails with 400 validation error on `source`.
    let (status, dup) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/channels/{music_id}/source"),
        Some(r#"{"type":"loopback_device","device_id":"mock-speakers"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{dup}");
    assert_eq!(dup["error"]["field"], "source");

    // Assigning A1 to `mock-speakers` detaches Game's LoopbackDevice to `none`,
    // and capturing A1's active output device is rejected.
    let (status, _) = call(
        &router,
        Method::PATCH,
        "/api/v1/buses/a1",
        Some(r#"{"output_device_id":"mock-speakers"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, game) = call(
        &router,
        Method::GET,
        &format!("/api/v1/channels/{game_id}"),
        None,
    )
    .await;
    assert_eq!(game["source"]["type"], "none");

    let (status, feedback) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/channels/{music_id}/source"),
        Some(r#"{"type":"loopback_device","device_id":"mock-speakers"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{feedback}");
    assert_eq!(feedback["error"]["field"], "source");

    // Binding Discord stays echo-safe (both A1 Monitor and B1 Stream OFF so peer voices never echo).
    let (status, bound) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/channels/{voice_id}/source"),
        Some(r#"{"type":"application","process_name":"Discord.exe"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bound}");
    assert_eq!(bound["route_to_monitor"], false);
    assert_eq!(bound["route_to_stream"], false);

    // Binding a non-voice app (Spotify) keeps A1 OFF (un-isolated) and B1 ON.
    let (_s, game_ch) = call(
        &router,
        Method::POST,
        "/api/v1/channels",
        Some(r#"{"name":"MusicApp","kind":"music","source":{"type":"application","process_name":"Spotify.exe"}}"#),
    )
    .await;
    assert_eq!(game_ch["route_to_monitor"], false);
    assert_eq!(game_ch["route_to_stream"], true);
}
