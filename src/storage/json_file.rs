//! Atomic JSON-file `ProfileRepository`: one `<dir>/<name>.json` per profile.
//!
//! Writes go to a uniquely named temp file in the same directory followed by
//! a rename over the target, so a crash mid-write can never corrupt the last
//! good profile. On Windows the rename is retried after removing an existing
//! target when the platform refuses to replace it in place.
//!
//! Profile names are validated with
//! [`crate::domain::validation::validate_profile_name`] before any path is
//! constructed, which blocks `/`, `\`, and `..` traversal. Corrupt or
//! unreadable files surface as [`AudioristError::Storage`] rather than
//! panicking or being silently ignored.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::domain::models::{Profile, ProfileSummary};
use crate::domain::ports::ProfileRepository;
use crate::domain::validation::validate_profile_name;
use crate::error::{AudioristError, Result};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// File-backed profile repository rooted at a single directory.
#[derive(Debug, Clone)]
pub struct JsonFileProfileRepository {
    dir: PathBuf,
}

impl JsonFileProfileRepository {
    /// Opens (creating if needed) the profile directory at `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(|err| {
            AudioristError::Storage(format!(
                "failed to create profiles dir `{}`: {err}",
                dir.display()
            ))
        })?;
        Ok(Self { dir })
    }

    /// Alias for [`JsonFileProfileRepository::new`].
    pub fn with_dir(dir: impl Into<PathBuf>) -> Result<Self> {
        Self::new(dir)
    }

    /// Root directory holding `<name>.json` profile files.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn ensure_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(|err| {
            AudioristError::Storage(format!(
                "failed to create profiles dir `{}`: {err}",
                self.dir.display()
            ))
        })
    }

    /// Path for a validated profile name. Callers must validate first.
    fn path_for_validated(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    fn read_profile_file(path: &Path) -> Result<Profile> {
        let text = fs::read_to_string(path).map_err(|err| {
            AudioristError::Storage(format!(
                "failed to read profile file `{}`: {err}",
                path.display()
            ))
        })?;
        serde_json::from_str::<Profile>(&text).map_err(|err| {
            AudioristError::Storage(format!("corrupt profile file `{}`: {err}", path.display()))
        })
    }

    /// Atomically publishes `target` contents: write temp file in the same
    /// directory, flush to disk, then rename over the target.
    fn atomic_write(path: &Path, contents: &str) -> Result<()> {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!(
            ".{}.tmp.{}-{sequence}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("profile"),
            std::process::id()
        );
        let temp_path = dir.join(temp_name);

        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&temp_path)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(AudioristError::Storage(format!(
                "failed to write temp profile file `{}`: {err}",
                temp_path.display()
            )));
        }

        match fs::rename(&temp_path, path) {
            Ok(()) => Ok(()),
            Err(first_err) => {
                // Windows may refuse to replace an existing destination via
                // rename from some APIs; fall back to remove-then-rename.
                if path.exists() {
                    fs::remove_file(path).map_err(|err| {
                        AudioristError::Storage(format!(
                            "failed to replace profile file `{}`: {err}",
                            path.display()
                        ))
                    })?;
                    match fs::rename(&temp_path, path) {
                        Ok(()) => Ok(()),
                        Err(err) => {
                            let _ = fs::remove_file(&temp_path);
                            Err(AudioristError::Storage(format!(
                                "failed to publish profile file `{}`: {err} (after: {first_err})",
                                path.display()
                            )))
                        }
                    }
                } else {
                    let _ = fs::remove_file(&temp_path);
                    Err(AudioristError::Storage(format!(
                        "failed to publish profile file `{}`: {first_err}",
                        path.display()
                    )))
                }
            }
        }
    }
}

impl ProfileRepository for JsonFileProfileRepository {
    fn list_profiles(&self) -> Result<Vec<ProfileSummary>> {
        self.ensure_dir()?;
        let entries = fs::read_dir(&self.dir).map_err(|err| {
            AudioristError::Storage(format!(
                "failed to list profiles dir `{}`: {err}",
                self.dir.display()
            ))
        })?;

        // BTreeMap keyed by profile name gives a sorted, deterministic list.
        let mut by_name: BTreeMap<String, Profile> = BTreeMap::new();
        for entry in entries {
            let entry = entry.map_err(|err| {
                AudioristError::Storage(format!("failed to read profiles dir entry: {err}"))
            })?;
            let path = entry.path();
            // Only `<name>.json` files are profiles. Temp files used by the
            // atomic writer (`.<name>.json.tmp.<pid>-<n>`) never end in
            // `.json`, so in-flight writes are invisible to listings.
            let is_profile_file = path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.'));
            if !is_profile_file {
                continue;
            }
            // Corrupt JSON is an explicit Storage error, never a silent skip,
            // so operators notice damaged profiles instead of losing them.
            let profile = Self::read_profile_file(&path)?;
            by_name.insert(profile.name.clone(), profile);
        }

        Ok(by_name.values().map(ProfileSummary::from).collect())
    }

    fn get_profile(&self, name: &str) -> Result<Option<Profile>> {
        let name = validate_profile_name(name)?;
        let path = self.path_for_validated(&name);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Profile>(&text)
                .map(Some)
                .map_err(|err| {
                    AudioristError::Storage(format!(
                        "corrupt profile file `{}`: {err}",
                        path.display()
                    ))
                }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(AudioristError::Storage(format!(
                "failed to read profile file `{}`: {err}",
                path.display()
            ))),
        }
    }

    fn save_profile(&self, mut profile: Profile) -> Result<()> {
        profile.name = validate_profile_name(&profile.name)?;
        self.ensure_dir()?;
        let path = self.path_for_validated(&profile.name);
        let contents = serde_json::to_string_pretty(&profile).map_err(|err| {
            AudioristError::Storage(format!(
                "failed to serialize profile `{}`: {err}",
                profile.name
            ))
        })?;
        Self::atomic_write(&path, &contents)
    }

    fn delete_profile(&self, name: &str) -> Result<bool> {
        let name = validate_profile_name(name)?;
        let path = self.path_for_validated(&name);
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(AudioristError::Storage(format!(
                "failed to delete profile file `{}`: {err}",
                path.display()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::MixerState;

    fn sample_profile(name: &str) -> Profile {
        Profile {
            name: name.to_owned(),
            updated_at_ms: 42,
            snapshot: MixerState::default_studio().to_snapshot(),
        }
    }

    #[test]
    fn roundtrip_overwrite_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let repo = JsonFileProfileRepository::new(dir.path()).unwrap();
        // One value reused for save + compare: `default_studio()` mints fresh
        // channel UUIDs per call, so two samples would never be equal.
        let profile = sample_profile("Studio A");
        repo.save_profile(profile.clone()).unwrap();
        assert!(dir.path().join("Studio A.json").is_file());

        // A second instance over the same directory sees the same profile.
        let repo2 = JsonFileProfileRepository::new(dir.path()).unwrap();
        assert_eq!(repo2.get_profile("Studio A").unwrap(), Some(profile));

        // Overwrite replaces contents atomically (Windows-safe path).
        let mut updated = sample_profile("Studio A");
        updated.updated_at_ms = 43;
        repo.save_profile(updated).unwrap();
        assert_eq!(
            repo2
                .get_profile("Studio A")
                .unwrap()
                .unwrap()
                .updated_at_ms,
            43
        );

        // No temp files are left behind after successful writes.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");

        assert!(repo.delete_profile("Studio A").unwrap());
        assert!(!repo.delete_profile("Studio A").unwrap());
        assert!(repo2.list_profiles().unwrap().is_empty());
    }

    #[test]
    fn corrupt_json_is_storage_error_and_traversal_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let repo = JsonFileProfileRepository::new(dir.path()).unwrap();
        fs::write(dir.path().join("Broken.json"), "not json").unwrap();

        let err = repo.list_profiles().unwrap_err();
        assert_eq!(err.error_code(), "storage_error");
        assert!(repo.get_profile("Broken").is_err());

        assert_eq!(
            repo.save_profile(sample_profile("../escape"))
                .unwrap_err()
                .http_status_code(),
            400
        );
        assert!(repo.get_profile("a/b").is_err());
        assert!(!dir.path().join("..").join("escape.json").exists());
    }
}
