use thiserror::Error;

/// Canonical result alias for Audiorist domain and adapter operations.
pub type Result<T> = std::result::Result<T, AudioristError>;

/// Structured application error shared across domain, adapters, API, and UI.
#[derive(Debug, Error)]
pub enum AudioristError {
    #[error("validation error on `{field}`: {message}")]
    Validation { field: String, message: String },

    #[error("{entity} `{id}` not found")]
    NotFound { entity: &'static str, id: String },

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("{resource} limit exceeded (max {max})")]
    LimitExceeded { resource: &'static str, max: usize },

    #[error("audio backend error: {0}")]
    AudioBackend(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl AudioristError {
    pub fn validation(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Validation {
            field: field.into(),
            message: message.into(),
        }
    }

    pub fn not_found(entity: &'static str, id: impl Into<String>) -> Self {
        Self::NotFound {
            entity,
            id: id.into(),
        }
    }

    /// Maps domain/adapter errors to HTTP status codes without coupling domain to Axum.
    pub const fn http_status_code(&self) -> u16 {
        match self {
            Self::Validation { .. } => 400,
            Self::NotFound { .. } => 404,
            Self::Conflict(_) => 409,
            Self::LimitExceeded { .. } => 422,
            Self::AudioBackend(_) => 503,
            Self::Storage(_) | Self::Internal(_) => 500,
        }
    }

    /// Stable machine-readable error code for API and UI clients.
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::Validation { .. } => "validation_error",
            Self::NotFound { .. } => "not_found",
            Self::Conflict(_) => "conflict",
            Self::LimitExceeded { .. } => "limit_exceeded",
            Self::AudioBackend(_) => "audio_backend_error",
            Self::Storage(_) => "storage_error",
            Self::Internal(_) => "internal_error",
        }
    }

    /// Returns the offending field name for validation errors, if any.
    pub fn field(&self) -> Option<&str> {
        match self {
            Self::Validation { field, .. } => Some(field.as_str()),
            _ => None,
        }
    }
}
