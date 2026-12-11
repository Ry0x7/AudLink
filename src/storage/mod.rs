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

use crate::domain::models::{MixerState, Profile};
use crate::domain::ports::ProfileRepository;
use crate::error::Result;

/// Built-in presets seeded into an empty profile store.
pub const DEFAULT_PROFILE_NAMES: [&str; 3] = ["Studio", "Gaming", "Podcast"];

/// Seeds [`DEFAULT_PROFILE_NAMES`] only when `repo` holds no profiles, so
/// user profiles are never overwritten. Returns whether seeding happened.
pub fn seed_default_profiles(repo: &dyn ProfileRepository) -> Result<bool> {
    if !repo.list_profiles()?.is_empty() {
        return Ok(false);
    }
    let snapshot = MixerState::default_studio().to_snapshot();
    for name in DEFAULT_PROFILE_NAMES {
        repo.save_profile(Profile {
            name: name.to_owned(),
            updated_at_ms: 0,
            snapshot: snapshot.clone(),
        })?;
    }
    Ok(true)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_once_and_never_overwrites_user_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let repo = JsonFileProfileRepository::new(dir.path()).unwrap();
        assert!(seed_default_profiles(&repo).unwrap());
        let names: Vec<_> = repo
            .list_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Gaming", "Podcast", "Studio"]);

        let mut studio = repo.get_profile("Studio").unwrap().unwrap();
        studio.snapshot.channels.truncate(2);
        studio.updated_at_ms = 42;
        repo.save_profile(studio).unwrap();
        repo.delete_profile("Gaming").unwrap();

        // A restart over the same dir must keep the user's edits and deletions.
        let reopened = JsonFileProfileRepository::new(dir.path()).unwrap();
        assert!(!seed_default_profiles(&reopened).unwrap());
        let studio = reopened.get_profile("Studio").unwrap().unwrap();
        assert_eq!(studio.updated_at_ms, 42);
        assert_eq!(studio.snapshot.channels.len(), 2);
        assert!(reopened.get_profile("Gaming").unwrap().is_none());
    }
}
