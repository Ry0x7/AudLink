//! Profile persistence adapters.
//!
//! [`InMemoryProfileRepository`] is the deterministic zero-I/O default for
//! tests and headless runs; [`JsonFileProfileRepository`] persists one
//! `<dir>/<name>.json` file per profile with atomic temp-file + rename
//! writes. Selection happens in [`create_profile_repository`] and is driven
//! by `AppConfig::profiles_dir`.

pub mod json_file;
pub mod memory;

use std::path::Path;
use std::sync::Arc;

pub use json_file::JsonFileProfileRepository;
pub use memory::InMemoryProfileRepository;

use crate::domain::ports::ProfileRepository;
use crate::error::Result;

/// Builds the profile repository for the given optional directory:
/// `Some(dir)` selects atomic JSON-file storage, `None` selects the
/// deterministic in-memory repository.
pub fn create_profile_repository(
    profiles_dir: Option<&Path>,
) -> Result<Arc<dyn ProfileRepository>> {
    match profiles_dir {
        Some(dir) => Ok(Arc::new(JsonFileProfileRepository::new(dir)?)),
        None => Ok(Arc::new(InMemoryProfileRepository::new())),
    }
}
