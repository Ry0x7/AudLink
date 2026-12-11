//! Embeds the Windows application icon (`assets/audlink.ico`, resource ID `1`)
//! and PE `VS_VERSION_INFO` metadata into `audlink.exe` via Windows SDK `rc.exe`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/audlink.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_path = manifest_dir.join("assets").join("audlink.ico");
    if !icon_path.is_file() {
        println!("cargo:warning=assets/audlink.ico not found; skipping Windows resource embedding");
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!(
            "cargo:warning=Windows SDK rc.exe not found; skipping Windows icon and version resource"
        );
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out_dir.join("audlink.rc");
    let res_path = out_dir.join("audlink.res");

    let rc_source = render_rc_script(&icon_path);
    if let Err(err) = fs::write(&rc_path, rc_source) {
        println!("cargo:warning=failed to write {}: {err}", rc_path.display());
        return;
    }

    let output = Command::new(&rc_exe)
        .args(["/nologo", "/c", "65001", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            println!("cargo:rustc-link-arg-bin=audlink={}", res_path.display());
        }
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            println!(
                "cargo:warning=rc.exe ({}) failed with {}: {}{}",
                rc_exe.display(),
                out.status,
                stdout.trim(),
                stderr.trim()
            );
        }
        Err(err) => {
            println!(
                "cargo:warning=failed to invoke rc.exe ({}): {err}",
                rc_exe.display()
            );
        }
    }
}

fn render_rc_script(icon_path: &Path) -> String {
    let escaped_icon = icon_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".into());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "1".into());
    let patch = env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());
    let ver_commas = format!("{major},{minor},{patch},0");
    let ver_dots = format!("{major}.{minor}.{patch}.0");

    // Numeric Win32 constants avoid requiring %INCLUDE%\winver.h outside a VS Developer Prompt.
    format!(
        r#"1 ICON "{escaped_icon}"

1 VERSIONINFO
FILEVERSION {ver_commas}
PRODUCTVERSION {ver_commas}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Chryypt\0"
            VALUE "ProductName", "AudLink\0"
            VALUE "FileDescription", "AudLink — Studio Audio Mixer & Routing Engine\0"
            VALUE "LegalCopyright", "Copyright (c) 2026 Chryypt\0"
            VALUE "OriginalFilename", "audlink.exe\0"
            VALUE "InternalName", "audlink\0"
            VALUE "FileVersion", "{ver_dots}\0"
            VALUE "ProductVersion", "{ver_dots}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    )
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut kit_bins = Vec::new();
    if let Some(sdk_dir) = env::var_os("WindowsSdkDir") {
        kit_bins.push(PathBuf::from(sdk_dir).join("bin"));
    }
    let pf86 = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    kit_bins.push(pf86.join(r"Windows Kits\10\bin"));

    for bin_root in kit_bins {
        if let Some(found) = find_newest_kit_rc(&bin_root) {
            return Some(found);
        }
    }
    None
}

fn find_newest_kit_rc(bin_root: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(bin_root).ok()?;
    let mut versioned: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        let parts: Option<Vec<u32>> = s.split('.').map(|p| p.parse::<u32>().ok()).collect();
        if let Some(ver) = parts {
            versioned.push((ver, path));
        }
    }
    versioned.sort_by(|a, b| b.0.cmp(&a.0));

    let arches = if cfg!(target_arch = "aarch64") {
        ["arm64", "x64", "x86"]
    } else {
        ["x64", "x86", "arm64"]
    };

    for (_, dir) in versioned {
        for arch in arches {
            let candidate = dir.join(arch).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for arch in arches {
        let candidate = bin_root.join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
