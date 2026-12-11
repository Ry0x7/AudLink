//! API-level tests for the Banana backend pack: five-bus master PATCH, voice
//! presets, and the 1-click WAV tape recorder end-to-end on `MockAudioBackend`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use audlink::api::build_router;
use audlink::audio::MockAudioBackend;
use audlink::domain::ports::AudioBackend;
use audlink::domain::{MixerService, MixerState};
use audlink::storage::InMemoryProfileRepository;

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
