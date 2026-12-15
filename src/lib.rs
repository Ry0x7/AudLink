//! Audiorist core crate: pure domain models, validation, ports, and structured errors.
//!
//! Planned sibling adapter modules (implemented by parallel workers):
//! - `dsp`: zero-allocation per-channel EQ, noise gate, compressor, and limiter chain
//! - `audio`: Windows WASAPI real-time engine and deterministic mock backend
//! - `storage`: in-memory and atomic JSON-file `ProfileRepository` implementations
//! - `api`: embedded Tokio + Axum HTTP/WebSocket control surface
//! - `ui`: event-driven GPUI desktop studio mixer console
//! - `config`: environment-driven runtime configuration

pub mod api;
pub mod audio;
pub mod config;
pub mod domain;
pub mod dsp;
pub mod error;
pub mod plugins;
pub mod storage;
pub mod system;
pub mod ui;

pub use error::{AudioristError, Result};
