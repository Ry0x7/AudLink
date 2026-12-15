//! Environment-driven runtime configuration.
//!
//! All values carry sane local-first defaults so the binary runs with zero
//! environment setup and zero secrets. Every variable is validated; invalid
//! values produce [`AudioristError::Validation`] instead of panicking.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use crate::domain::models::{
    AudioEngineConfig, DEFAULT_BUFFER_FRAMES, DEFAULT_SAMPLE_RATE, MAX_BUFFER_FRAMES,
    MIN_BUFFER_FRAMES, SUPPORTED_SAMPLE_RATES,
};
use crate::domain::ports::ProfileRepository;
use crate::error::{AudioristError, Result};
use crate::storage::create_profile_repository;

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:1824";
const DEFAULT_LOG_FILTER: &str = "audiorist=info,tower_http=info";

/// Runtime configuration for the Audiorist binary (audio backend, embedded
/// HTTP API bind address, profile storage location, engine parameters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    /// Local control API bind address (`AUDIORIST_BIND_ADDR`).
    pub bind_addr: SocketAddr,
    /// Audio backend selector: `"auto" | "wasapi" | "mock"` (`AUDIORIST_AUDIO_BACKEND`).
    pub audio_backend: String,
    /// Directory for JSON profile files (`AUDIORIST_PROFILES_DIR`).
    ///
    /// `None` selects the in-memory profile repository; `Some(dir)` selects
    /// the atomic JSON-file repository rooted at `dir`.
    pub profiles_dir: Option<PathBuf>,
    /// Runs without the GPUI desktop window when `true` (`AUDIORIST_HEADLESS`).
    pub headless: bool,
    /// Audio engine sample rate in Hz (`AUDIORIST_SAMPLE_RATE`).
    pub sample_rate: u32,
    /// Audio engine buffer size in frames (`AUDIORIST_BUFFER_FRAMES`).
    pub buffer_frames: u32,
    /// `tracing_subscriber` env-filter directive (`AUDIORIST_LOG_FILTER`).
    pub log_filter: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            // The default literal is a compile-checked constant shape.
            bind_addr: DEFAULT_BIND_ADDR
                .parse()
                .expect("default bind address must parse"),
            audio_backend: "auto".to_owned(),
            profiles_dir: None,
            headless: false,
            sample_rate: DEFAULT_SAMPLE_RATE,
            buffer_frames: DEFAULT_BUFFER_FRAMES,
            log_filter: DEFAULT_LOG_FILTER.to_owned(),
        }
    }
}

impl AppConfig {
    /// Builds configuration from `AUDIORIST_*` environment variables,
    /// falling back to [`Default`] values for unset variables.
    ///
    /// Invalid values (unparseable bind address, unsupported sample rate,
    /// out-of-range buffer size, unknown backend, malformed boolean) return
    /// [`AudioristError::Validation`] naming the offending variable.
    pub fn from_env() -> Result<Self> {
        let defaults = Self::default();

        let bind_addr = match env_non_empty("AUDIORIST_BIND_ADDR") {
            Some(raw) => raw.parse::<SocketAddr>().map_err(|err| {
                AudioristError::validation(
                    "AUDIORIST_BIND_ADDR",
                    format!("must be a valid socket address (got `{raw}`): {err}"),
                )
            })?,
            None => defaults.bind_addr,
        };

        let audio_backend = match env_non_empty("AUDIORIST_AUDIO_BACKEND") {
            Some(raw) => {
                let normalized = raw.trim().to_ascii_lowercase();
                if matches!(normalized.as_str(), "auto" | "wasapi" | "mock") {
                    normalized
                } else {
                    return Err(AudioristError::validation(
                        "AUDIORIST_AUDIO_BACKEND",
                        format!("must be one of `auto`, `wasapi`, or `mock` (got `{raw}`)"),
                    ));
                }
            }
            None => defaults.audio_backend,
        };

        let profiles_dir = env_non_empty("AUDIORIST_PROFILES_DIR").map(PathBuf::from);

        let headless = match env_non_empty("AUDIORIST_HEADLESS") {
            Some(raw) => parse_bool_env("AUDIORIST_HEADLESS", &raw)?,
            None => defaults.headless,
        };

        let sample_rate = match env_non_empty("AUDIORIST_SAMPLE_RATE") {
            Some(raw) => {
                let parsed: u32 = raw.trim().parse().map_err(|err| {
                    AudioristError::validation(
                        "AUDIORIST_SAMPLE_RATE",
                        format!("must be an unsigned integer (got `{raw}`): {err}"),
                    )
                })?;
                if !SUPPORTED_SAMPLE_RATES.contains(&parsed) {
                    return Err(AudioristError::validation(
                        "AUDIORIST_SAMPLE_RATE",
                        format!("must be one of {SUPPORTED_SAMPLE_RATES:?} (got {parsed})"),
                    ));
                }
                parsed
            }
            None => defaults.sample_rate,
        };

        let buffer_frames = match env_non_empty("AUDIORIST_BUFFER_FRAMES") {
            Some(raw) => {
                let parsed: u32 = raw.trim().parse().map_err(|err| {
                    AudioristError::validation(
                        "AUDIORIST_BUFFER_FRAMES",
                        format!("must be an unsigned integer (got `{raw}`): {err}"),
                    )
                })?;
                if !(MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES).contains(&parsed) {
                    return Err(AudioristError::validation(
                        "AUDIORIST_BUFFER_FRAMES",
                        format!(
                            "must be between {MIN_BUFFER_FRAMES} and {MAX_BUFFER_FRAMES} (got {parsed})"
                        ),
                    ));
                }
                parsed
            }
            None => defaults.buffer_frames,
        };

        let log_filter = env_non_empty("AUDIORIST_LOG_FILTER").unwrap_or(defaults.log_filter);

        Ok(Self {
            bind_addr,
            audio_backend,
            profiles_dir,
            headless,
            sample_rate,
            buffer_frames,
            log_filter,
        })
    }

    /// Audio engine stream parameters derived from this configuration.
    pub fn audio_engine_config(&self) -> AudioEngineConfig {
        AudioEngineConfig {
            sample_rate: self.sample_rate,
            buffer_frames: self.buffer_frames,
            exclusive_mode: false,
        }
    }

    /// Alias matching the field-oriented naming used by the binary entrypoint.
    pub fn engine_config(&self) -> AudioEngineConfig {
        self.audio_engine_config()
    }

    /// `true` when profiles persist to JSON files instead of memory.
    pub fn uses_file_profiles(&self) -> bool {
        self.profiles_dir.is_some()
    }

    /// Builds the profile repository selected by `profiles_dir`: JSON-file
    /// storage when a directory is configured, in-memory otherwise.
    pub fn profile_repository(&self) -> Result<Arc<dyn ProfileRepository>> {
        create_profile_repository(self.profiles_dir.as_deref())
    }

    /// Alias for [`AppConfig::profile_repository`].
    pub fn create_profile_repository(&self) -> Result<Arc<dyn ProfileRepository>> {
        self.profile_repository()
    }
}

fn env_non_empty(name: &str) -> Option<String> {
    match std::env::var(name) {
        // Treat whitespace-only values as unset so `VAR=` in a shell profile
        // or CI job cannot silently break startup.
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}

fn parse_bool_env(field: &str, raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(AudioristError::validation(
            field,
            format!("must be a boolean such as `true` or `false` (got `{raw}`)"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_documented_values() {
        let config = AppConfig::default();
        assert_eq!(config.bind_addr.to_string(), "127.0.0.1:1824");
        assert_eq!(config.audio_backend, "auto");
        assert_eq!(config.profiles_dir, None);
        assert!(!config.headless);
        assert_eq!(config.sample_rate, 48_000);
        assert_eq!(config.buffer_frames, 256);
        assert_eq!(config.log_filter, "audiorist=info,tower_http=info");
        assert!(!config.uses_file_profiles());
        assert_eq!(config.audio_engine_config().sample_rate, 48_000);
        assert_eq!(config.audio_engine_config().buffer_frames, 256);
    }

    #[test]
    fn from_env_parses_valid_and_rejects_invalid_values() {
        // Single test touching process env to avoid cross-test races.
        let keys = [
            "AUDIORIST_BIND_ADDR",
            "AUDIORIST_AUDIO_BACKEND",
            "AUDIORIST_PROFILES_DIR",
            "AUDIORIST_HEADLESS",
            "AUDIORIST_SAMPLE_RATE",
            "AUDIORIST_BUFFER_FRAMES",
            "AUDIORIST_LOG_FILTER",
        ];
        for key in keys {
            std::env::remove_var(key);
        }

        std::env::set_var("AUDIORIST_BIND_ADDR", "127.0.0.1:9000");
        std::env::set_var("AUDIORIST_AUDIO_BACKEND", "Mock");
        std::env::set_var("AUDIORIST_HEADLESS", "true");
        std::env::set_var("AUDIORIST_SAMPLE_RATE", "96000");
        std::env::set_var("AUDIORIST_BUFFER_FRAMES", "512");
        std::env::set_var("AUDIORIST_PROFILES_DIR", "profiles");
        std::env::set_var("AUDIORIST_LOG_FILTER", "audiorist=debug");

        let config = AppConfig::from_env().expect("valid env parses");
        assert_eq!(config.bind_addr.to_string(), "127.0.0.1:9000");
        assert_eq!(config.audio_backend, "mock");
        assert!(config.headless);
        assert_eq!(config.sample_rate, 96_000);
        assert_eq!(config.buffer_frames, 512);
        assert_eq!(config.profiles_dir, Some(PathBuf::from("profiles")));
        assert_eq!(config.log_filter, "audiorist=debug");
        assert!(config.uses_file_profiles());

        for (key, bad) in [
            ("AUDIORIST_BIND_ADDR", "not-an-address"),
            ("AUDIORIST_AUDIO_BACKEND", "alsa"),
            ("AUDIORIST_HEADLESS", "maybe"),
            ("AUDIORIST_SAMPLE_RATE", "12345"),
            ("AUDIORIST_SAMPLE_RATE", "loud"),
            ("AUDIORIST_BUFFER_FRAMES", "16"),
            ("AUDIORIST_BUFFER_FRAMES", "99999"),
        ] {
            std::env::set_var(key, bad);
            let err = AppConfig::from_env().expect_err("invalid env must be rejected");
            assert_eq!(err.http_status_code(), 400, "{key}={bad}: {err}");
            assert_eq!(err.error_code(), "validation_error", "{key}={bad}");
        }

        for key in keys {
            std::env::remove_var(key);
        }
        assert_eq!(AppConfig::from_env().unwrap(), AppConfig::default());
    }
}
