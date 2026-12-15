//! Live WebSocket control surface (`GET /api/v1/ws`).
//!
//! On connect the server immediately pushes the full `MixerState` and the
//! current `MeterSnapshot`. The socket loop is purely event-driven via
//! `tokio::select!` over three sources — no polling timers or sleep loops:
//!
//! 1. `MixerEvent` broadcast (`state` re-sends on `RecvError::Lagged`),
//! 2. `watch::Receiver<MeterSnapshot>::changed()` (fires only while audio flows),
//! 3. incoming client [`WsCommand`] text frames.

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use serde_json::{to_string, to_value};
use tokio::sync::broadcast::error::RecvError;

use crate::api::dto::{WsCommand, WsEnvelope};
use crate::domain::MixerService;
use crate::error::AudioristError;

pub async fn ws_upgrade(
    State(service): State<Arc<MixerService>>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, service))
}

async fn handle_socket(mut socket: WebSocket, service: Arc<MixerService>) {
    let mut event_rx = service.subscribe_events();
    let mut meter_rx = service.subscribe_meters();

    // Immediate snapshot: full state first, then current meters.
    if send_envelope(&mut socket, &WsEnvelope::state(&service.state_snapshot())).await {
        return;
    }
    let initial_meter = meter_rx.borrow().clone();
    if send_envelope(&mut socket, &WsEnvelope::meter(&initial_meter)).await {
        return;
    }

    loop {
        tokio::select! {
            event = event_rx.recv() => {
                match event {
                    Ok(mixer_event) => {
                        if send_envelope(&mut socket, &WsEnvelope::event(&mixer_event)).await {
                            return;
                        }
                        // Follow every domain event with a fresh full state so
                        // simple clients can track revision/order without
                        // reconstructing diffs.
                        let state = service.state_snapshot();
                        if send_envelope(&mut socket, &WsEnvelope::state(&state)).await {
                            return;
                        }
                    }
                    Err(RecvError::Lagged(_skipped)) => {
                        // Client fell behind: resync with a full state frame
                        // (and fresh meters) instead of closing the socket.
                        if send_envelope(&mut socket, &WsEnvelope::state(&service.state_snapshot())).await {
                            return;
                        }
                        let fresh_meter = meter_rx.borrow().clone();
                        let _ =
                            send_envelope(&mut socket, &WsEnvelope::meter(&fresh_meter)).await;
                    }
                    Err(RecvError::Closed) => return,
                }
            }
            meter_changed = meter_rx.changed() => {
                if meter_changed.is_err() {
                    // Meter sender dropped: `changed()` would error forever,
                    // so end the socket after one final meter frame.
                    let final_meter = meter_rx.borrow().clone();
                    let _ =
                        send_envelope(&mut socket, &WsEnvelope::meter(&final_meter)).await;
                    return;
                }
                let snapshot = meter_rx.borrow().clone();
                if send_envelope(&mut socket, &WsEnvelope::meter(&snapshot)).await {
                    return;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if handle_command(&mut socket, &service, &text).await {
                            return;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => return,
                    Some(Ok(_)) => {
                        // Binary/frames we do not consume: ignore and continue.
                    }
                    Some(Err(_)) => return,
                }
            }
        }
    }
}

/// Executes one client command. Returns `true` when the socket is gone and
/// the handler should return.
async fn handle_command(socket: &mut WebSocket, service: &Arc<MixerService>, text: &str) -> bool {
    let command: WsCommand = match serde_json::from_str(text) {
        Ok(command) => command,
        Err(err) => {
            let envelope = WsEnvelope::error(&AudioristError::validation(
                "type",
                format!("invalid WebSocket command: {err}"),
            ));
            return send_envelope(socket, &envelope).await;
        }
    };

    if matches!(command, WsCommand::Ping) {
        return send_envelope(socket, &WsEnvelope::pong()).await;
    }

    let result: Result<serde_json::Value, AudioristError> = match command {
        WsCommand::Ping => unreachable!("ping handled above"),
        WsCommand::SetGain {
            channel_id,
            bus,
            gain_db,
        } => service
            .set_channel_gain(channel_id, bus, gain_db)
            .map(|channel| to_value(&channel).unwrap_or(serde_json::Value::Null)),
        WsCommand::ToggleMute { channel_id, bus } => service
            .toggle_channel_mute(channel_id, bus)
            .map(|channel| to_value(&channel).unwrap_or(serde_json::Value::Null)),
        WsCommand::SetAudition { bus } => service
            .set_audition_mode(bus)
            .map(|master| to_value(&master).unwrap_or(serde_json::Value::Null)),
        WsCommand::ActivateProfile { name } => service
            .activate_profile(&name)
            .map(|state| to_value(&state).unwrap_or(serde_json::Value::Null)),
    };

    match result {
        Ok(data) => send_envelope(socket, &WsEnvelope::ack(data)).await,
        Err(error) => send_envelope(socket, &WsEnvelope::error(&error)).await,
    }
}

/// Sends one envelope; returns `true` if the socket failed (caller returns).
async fn send_envelope(socket: &mut WebSocket, envelope: &WsEnvelope) -> bool {
    let text = to_string(envelope).unwrap_or_else(|_| "{}".to_owned());
    socket.send(Message::Text(text.into())).await.is_err()
}
