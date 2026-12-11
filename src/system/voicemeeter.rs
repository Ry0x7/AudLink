//! Lazy, zero-polling discovery of existing Voicemeeter `.xml` exports on Windows.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_DETECTED_XMLS: usize = 5;
const PREFERRED_DEFAULT_XMLS: [&str; 2] = [
    "voicemeeterpotatodefault.xml",
    "voicemeeterbananadefault.xml",
];

/// Scans standard Voicemeeter XML locations once (never call from a timer or render loop):
/// `%USERPROFILE%\Documents\Voicemeeter\*.xml`, `%USERPROFILE%\Documents\VoiceMeeter*.xml`,
/// and `%APPDATA%\VoiceMeeter*.xml`.
///
/// Prioritizes `VoiceMeeterPotatoDefault.xml` and `VoiceMeeterBananaDefault.xml` first, then
/// newest modified, capped at 5 files.
pub fn detect_voicemeeter_xml_paths() -> Vec<PathBuf> {
    let userprofile = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let appdata = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    detect_voicemeeter_xml_paths_in(userprofile.as_deref(), appdata.as_deref())
}

pub(crate) fn detect_voicemeeter_xml_paths_in(
    userprofile: Option<&Path>,
    appdata: Option<&Path>,
) -> Vec<PathBuf> {
    let mut found: Vec<(PathBuf, bool, SystemTime, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut scan_dir = |dir: &Path, require_vm_prefix: bool| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let lower = file_name.to_ascii_lowercase();
            if !lower.ends_with(".xml") {
                continue;
            }
            if require_vm_prefix && !lower.starts_with("voicemeeter") {
                continue;
            }
            let dedup_key = path.to_string_lossy().to_ascii_lowercase();
            if !seen.insert(dedup_key) {
                continue;
            }
            let is_preferred = PREFERRED_DEFAULT_XMLS.contains(&lower.as_str());
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((path, is_preferred, modified, lower));
        }
    };

    if let Some(home) = userprofile {
        let docs = home.join("Documents");
        scan_dir(&docs.join("Voicemeeter"), false);
        scan_dir(&docs, true);
    }
    if let Some(roaming) = appdata {
        scan_dir(roaming, true);
    }

    found.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    found
        .into_iter()
        .take(MAX_DETECTED_XMLS)
        .map(|(path, _, _, _)| path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_prioritizes_banana_default_filters_prefix_and_caps_at_five() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let docs = home.join("Documents");
        let vm_dir = docs.join("Voicemeeter");
        let appdata = tmp.path().join("appdata");
        fs::create_dir_all(&vm_dir).unwrap();
        fs::create_dir_all(&appdata).unwrap();

        // Non-Voicemeeter XML directly in Documents or AppData must be ignored.
        fs::write(docs.join("OtherApp.xml"), "<x/>").unwrap();
        fs::write(appdata.join("Random.xml"), "<x/>").unwrap();
        // Non-XML inside Documents\Voicemeeter must be ignored.
        fs::write(vm_dir.join("notes.txt"), "hello").unwrap();

        // Populate 6 valid XMLs across all three locations; BananaDefault must rank #1.
        for name in ["a.xml", "b.xml", "c.xml", "d.xml"] {
            fs::write(vm_dir.join(name), "<VBAudioVoicemeeterSettings/>").unwrap();
        }
        fs::write(
            docs.join("VoiceMeeterCustom.xml"),
            "<VBAudioVoicemeeterSettings/>",
        )
        .unwrap();
        let preferred = appdata.join("VoiceMeeterBananaDefault.xml");
        fs::write(&preferred, "<VBAudioVoicemeeterSettings/>").unwrap();

        let detected = detect_voicemeeter_xml_paths_in(Some(&home), Some(&appdata));
        assert_eq!(detected.len(), MAX_DETECTED_XMLS);
        assert_eq!(detected[0], preferred);
        assert!(detected.iter().all(|p| {
            let name = p.file_name().unwrap().to_str().unwrap();
            name != "OtherApp.xml" && name != "Random.xml" && name != "notes.txt"
        }));
    }

    #[test]
    fn prioritizes_potato_default_alongside_banana_default_ahead_of_other_xmls() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let vm_dir = home.join("Documents").join("Voicemeeter");
        let appdata = tmp.path().join("appdata");
        fs::create_dir_all(&vm_dir).unwrap();
        fs::create_dir_all(&appdata).unwrap();

        for name in ["a.xml", "b.xml", "c.xml", "d.xml", "e.xml"] {
            fs::write(vm_dir.join(name), "<VBAudioVoicemeeterSettings/>").unwrap();
        }
        let potato = appdata.join("VoiceMeeterPotatoDefault.xml");
        fs::write(&potato, "<VBAudioVoicemeeterSettings/>").unwrap();

        let detected = detect_voicemeeter_xml_paths_in(Some(&home), Some(&appdata));
        assert_eq!(detected.len(), MAX_DETECTED_XMLS);
        assert_eq!(detected[0], potato);

        let banana = appdata.join("VoiceMeeterBananaDefault.xml");
        fs::write(&banana, "<VBAudioVoicemeeterSettings/>").unwrap();
        let detected_both = detect_voicemeeter_xml_paths_in(Some(&home), Some(&appdata));
        assert_eq!(detected_both.len(), MAX_DETECTED_XMLS);
        assert!(detected_both[..2].contains(&potato));
        assert!(detected_both[..2].contains(&banana));
    }
}
