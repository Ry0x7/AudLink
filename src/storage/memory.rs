//! Deterministic in-memory `ProfileRepository` (zero I/O, zero secrets).
//!
//! Suitable for headless runs, unit tests, and local development where
//! profile persistence across process restarts is not required.

use std::collections::BTreeMap;

use parking_lot::RwLock;

use crate::domain::models::{MixerState, Profile, ProfileSummary};
use crate::domain::ports::ProfileRepository;
use crate::domain::validation::validate_profile_name;
use crate::error::Result;

/// Thread-safe in-memory profile store keyed by profile name.
///
/// `BTreeMap` ordering keeps `list_profiles()` deterministic (sorted by name)
/// without any explicit sort step.
#[derive(Debug, Default)]
pub struct InMemoryProfileRepository {
    profiles: RwLock<BTreeMap<String, Profile>>,
}

impl InMemoryProfileRepository {
    /// Creates an empty repository.
    pub fn new() -> Self {
        Self {
            profiles: RwLock::new(BTreeMap::new()),
        }
    }

    /// Creates a repository pre-seeded with the default studio layout under
    /// two well-known names (`Default Studio`, `Podcast`) so local dev and
    /// tests work out of the box with zero filesystem setup. Seed timestamps
    /// are `0` to keep the fixture fully deterministic.
    pub fn with_default_profiles() -> Self {
        let repo = Self::new();
        let snapshot = MixerState::default_studio().to_snapshot();
        for name in ["Default Studio", "Podcast"] {
            repo.profiles.write().insert(
                name.to_owned(),
                Profile {
                    name: name.to_owned(),
                    updated_at_ms: 0,
                    snapshot: snapshot.clone(),
                },
            );
        }
        repo
    }

    /// Number of stored profiles (convenience for tests/diagnostics).
    pub fn len(&self) -> usize {
        self.profiles.read().len()
    }

    /// Whether the repository holds no profiles.
    pub fn is_empty(&self) -> bool {
        self.profiles.read().is_empty()
    }
}

impl ProfileRepository for InMemoryProfileRepository {
    fn list_profiles(&self) -> Result<Vec<ProfileSummary>> {
        // BTreeMap iteration order is sorted by name: deterministic output.
        Ok(self
            .profiles
            .read()
            .values()
            .map(ProfileSummary::from)
            .collect())
    }

    fn get_profile(&self, name: &str) -> Result<Option<Profile>> {
        let name = validate_profile_name(name)?;
        Ok(self.profiles.read().get(&name).cloned())
    }

    fn save_profile(&self, mut profile: Profile) -> Result<()> {
        profile.name = validate_profile_name(&profile.name)?;
        self.profiles.write().insert(profile.name.clone(), profile);
        Ok(())
    }

    fn delete_profile(&self, name: &str) -> Result<bool> {
        let name = validate_profile_name(name)?;
        Ok(self.profiles.write().remove(&name).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile {
            name: name.to_owned(),
            updated_at_ms: 7,
            snapshot: MixerState::default_studio().to_snapshot(),
        }
    }

    #[test]
    fn crud_and_sorted_listing() {
        let repo = InMemoryProfileRepository::new();
        assert!(repo.is_empty());
        repo.save_profile(profile("Zeta")).unwrap();
        repo.save_profile(profile("Alpha")).unwrap();
        repo.save_profile(profile("Alpha")).unwrap(); // overwrite is idempotent
        assert_eq!(repo.len(), 2);

        let listed = repo.list_profiles().unwrap();
        assert_eq!(
            listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Alpha", "Zeta"]
        );
        assert_eq!(listed[0].channel_count, 6);
        assert_eq!(repo.get_profile("Alpha").unwrap().unwrap().name, "Alpha");
        assert!(repo.get_profile("Missing").unwrap().is_none());

        assert!(repo.delete_profile("Alpha").unwrap());
        assert!(!repo.delete_profile("Alpha").unwrap());
        assert_eq!(repo.len(), 1);
    }

    #[test]
    fn rejects_traversal_and_empty_names() {
        let repo = InMemoryProfileRepository::new();
        assert_eq!(
            repo.save_profile(profile("../escape"))
                .unwrap_err()
                .http_status_code(),
            400
        );
        assert!(repo.get_profile("bad\\name").is_err());
        assert!(repo.delete_profile("").is_err());
        assert!(repo.is_empty(), "rejected writes must not be stored");
    }

    #[test]
    fn default_profiles_seed_is_deterministic() {
        let repo = InMemoryProfileRepository::with_default_profiles();
        let names: Vec<String> = repo
            .list_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Default Studio", "Podcast"]);
    }
}
