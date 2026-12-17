//! Launch-at-login via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use crate::error::Result;

#[cfg(windows)]
mod imp {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };

    use crate::error::{AudTatoError, Result};

    const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const VALUE_NAME: PCWSTR = w!("AudTato");
    const LEGACY_VALUE_NAMES: [PCWSTR; 2] = [w!("AudLink"), w!("Audiorist")];

    /// Closes the registry key on drop.
    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a key handle opened by `RegOpenKeyExW` and closed exactly once.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Result<Key> {
        let mut hkey = HKEY::default();
        // SAFETY: valid NUL-terminated key path; `hkey` is a valid out pointer.
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut hkey) };
        if status == ERROR_SUCCESS {
            Ok(Key(hkey))
        } else {
            Err(AudTatoError::Internal(format!(
                "cannot open Run registry key: {status:?}"
            )))
        }
    }

    pub fn is_enabled() -> bool {
        let Ok(key) = open(KEY_QUERY_VALUE) else {
            return false;
        };
        // SAFETY: only queries the value's existence; null data/size pointers are allowed.
        unsafe { RegQueryValueExW(key.0, VALUE_NAME, None, None, None, None) == ERROR_SUCCESS }
    }

    pub fn set_enabled(command: Option<&str>) -> Result<()> {
        let key = open(KEY_SET_VALUE)?;
        // SAFETY: `key` is open with KEY_SET_VALUE; buffers outlive the calls.
        let status = unsafe {
            match command {
                Some(cmd) => {
                    let wide: Vec<u8> = cmd
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .flat_map(u16::to_le_bytes)
                        .collect();
                    RegSetValueExW(key.0, VALUE_NAME, None, REG_SZ, Some(&wide))
                }
                None => RegDeleteValueW(key.0, VALUE_NAME),
            }
        };
        // Deleting an already-absent value is success.
        if status == ERROR_SUCCESS || (command.is_none() && status == ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(AudTatoError::Internal(format!(
                "cannot update startup registry value: {status:?}"
            )))
        }
    }

    pub fn cleanup_legacy_entries() -> Result<usize> {
        let key = open(KEY_SET_VALUE)?;
        let mut removed = 0usize;
        for name in LEGACY_VALUE_NAMES {
            // SAFETY: `key` is open with KEY_SET_VALUE and `name` is a static NUL-terminated string.
            let status = unsafe { RegDeleteValueW(key.0, name) };
            if status == ERROR_SUCCESS {
                removed += 1;
            } else if status != ERROR_FILE_NOT_FOUND {
                return Err(AudTatoError::Internal(format!(
                    "cannot delete legacy startup registry value: {status:?}"
                )));
            }
        }
        Ok(removed)
    }
}

/// Run-key command line: `"C:\path\audtato.exe"` plus ` --minimized` when requested.
pub fn startup_command(exe: &std::path::Path, start_minimized: bool) -> String {
    let flag = if start_minimized { " --minimized" } else { "" };
    format!("\"{}\"{flag}", exe.display())
}

/// Whether the `AudTato` Run value exists for the current user.
#[cfg(windows)]
pub fn is_startup_enabled() -> bool {
    imp::is_enabled()
}

/// Adds (or removes) the Run value that launches this executable at login.
#[cfg(windows)]
pub fn set_startup_enabled(enabled: bool, start_minimized: bool) -> Result<()> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| {
            crate::error::AudTatoError::Internal(format!("cannot resolve current exe: {e}"))
        })?;
        imp::set_enabled(Some(&startup_command(&exe, start_minimized)))?;
        let _ = cleanup_legacy_startup_entries();
        Ok(())
    } else {
        imp::set_enabled(None)
    }
}

/// Removes legacy `AudLink` and `Audiorist` Run registry entries, returning how many were deleted.
#[cfg(windows)]
pub fn cleanup_legacy_startup_entries() -> Result<usize> {
    imp::cleanup_legacy_entries()
}

#[cfg(not(windows))]
pub fn is_startup_enabled() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set_startup_enabled(_enabled: bool, _start_minimized: bool) -> Result<()> {
    Ok(())
}

/// Removes legacy `AudLink` and `Audiorist` Run registry entries, returning how many were deleted.
#[cfg(not(windows))]
pub fn cleanup_legacy_startup_entries() -> Result<usize> {
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::startup_command;

    #[test]
    fn startup_command_appends_minimized_flag_only_when_requested() {
        let exe = Path::new(r"C:\Program Files\AudTato\audtato.exe");
        assert_eq!(
            startup_command(exe, false),
            r#""C:\Program Files\AudTato\audtato.exe""#
        );
        assert_eq!(
            startup_command(exe, true),
            r#""C:\Program Files\AudTato\audtato.exe" --minimized"#
        );
    }
}
