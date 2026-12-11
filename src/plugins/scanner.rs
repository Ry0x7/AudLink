//! Plugin folder scanner: resolves VST3 bundles / flat `.vst3` files, VST2 `.dll`s and
//! `.clap` files, then validates their entry exports and reads name/vendor/id.
//! Non-plugin DLLs (missing exports, load failures) are skipped silently.

use std::path::{Path, PathBuf};

use crate::domain::models::PluginDescriptor;

const MAX_DEPTH: usize = 6;

/// Standard Windows plugin folders (missing folders are ignored by the scan).
pub fn default_scan_dirs() -> Vec<PathBuf> {
    [
        r"C:\Program Files\Common Files\VST3",
        r"C:\Program Files\VSTPlugins",
        r"C:\Program Files\Steinberg\VstPlugins",
        r"C:\Program Files\Common Files\VST2",
        r"C:\Program Files\Elgato\VSTs",
        r"C:\Program Files\Common Files\CLAP",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Candidate {
    Vst3(PathBuf),
    Vst2(PathBuf),
    Clap(PathBuf),
}

/// Scans the default folders plus `extra_dirs`; results are de-duplicated and sorted by name.
pub fn scan_plugins(extra_dirs: &[String]) -> Vec<PluginDescriptor> {
    let mut dirs = default_scan_dirs();
    dirs.extend(extra_dirs.iter().map(PathBuf::from));
    scan_dirs(&dirs)
}

/// Scans exactly `dirs` (recursively).
pub fn scan_dirs(dirs: &[PathBuf]) -> Vec<PluginDescriptor> {
    let mut candidates = Vec::new();
    for dir in dirs {
        collect(dir, 0, &mut candidates);
    }
    candidates.dedup();
    let mut out: Vec<PluginDescriptor> = Vec::new();
    for c in candidates {
        let found = match &c {
            Candidate::Vst3(p) => super::vst3::probe(p),
            Candidate::Vst2(p) => super::vst2::probe(p).into_iter().collect(),
            Candidate::Clap(p) => super::clap::probe(p),
        };
        for d in found {
            if !out.iter().any(|o| o.id == d.id && o.path == d.path) {
                out.push(d);
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Resolves a `Foo.vst3` bundle directory to its x86_64 binary.
pub fn resolve_vst3_bundle(bundle: &Path) -> Option<PathBuf> {
    let arch = bundle.join("Contents").join("x86_64-win");
    let mut bins: Vec<PathBuf> = std::fs::read_dir(&arch)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && has_ext(p, "vst3"))
        .collect();
    bins.sort();
    bins.into_iter().next()
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<Candidate>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if has_ext(&path, "vst3") {
                if let Some(bin) = resolve_vst3_bundle(&path) {
                    out.push(Candidate::Vst3(bin));
                }
            } else {
                collect(&path, depth + 1, out);
            }
        } else if has_ext(&path, "vst3") {
            out.push(Candidate::Vst3(path));
        } else if has_ext(&path, "dll") {
            out.push(Candidate::Vst2(path));
        } else if has_ext(&path, "clap") {
            out.push(Candidate::Clap(path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_bundles_flat_files_and_skips_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp
            .path()
            .join("Foo.vst3")
            .join("Contents")
            .join("x86_64-win");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("FooBinary.vst3"), b"x").unwrap();
        std::fs::write(tmp.path().join("Flat.vst3"), b"x").unwrap();
        std::fs::write(tmp.path().join("Old.dll"), b"x").unwrap();
        std::fs::write(tmp.path().join("New.clap"), b"x").unwrap();
        std::fs::write(tmp.path().join("readme.txt"), b"x").unwrap();
        let mut out = Vec::new();
        collect(tmp.path(), 0, &mut out);
        assert_eq!(out.len(), 4);
        assert!(out.contains(&Candidate::Vst3(bundle.join("FooBinary.vst3"))));
        // Garbage binaries are not plugins: probing skips them without panicking.
        assert!(scan_dirs(&[tmp.path().to_path_buf()]).is_empty());
    }
}
