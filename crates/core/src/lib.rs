pub mod app_profiles;
pub mod auto_profile;
pub mod battery_care;
pub mod battery_history;
pub mod boards;
pub mod config;
pub mod crash_guard;
pub mod error;
pub mod history;
pub mod i18n;
pub mod logging;
pub mod models;
pub mod overlay;
pub mod portable;
pub mod support_bundle;
pub mod telemetry_csv;
pub mod thermal;
pub mod traits;
pub mod updater;

pub use app_profiles::{AppProfileRule, AppProfilesConfig};
pub use battery_care::{apply_charge_mode_verified, ChargeWriteVerification};
pub use battery_history::{BatteryHealthHistory, BatteryHealthRecord};
pub use config::{
    AppConfig, BatteryProfile, ConfigLoadOutcome, CustomThemeConfig, LightingProfile,
};
pub use crash_guard::{crash_guard_path_for, CrashGuardState, SafeModeReason};
pub use error::{OmvixError, Result};
pub use history::{ChangeDomain, ChangeHistory, HardwareChangeEntry, RevertPayload};
pub use i18n::I18n;
pub use logging::{
    clear_logs, default_filter_directive, default_log_dir, init_logging, list_log_files, tail_logs,
    total_log_bytes, LogConfig, LogHandle, LogLevel, SizeRotatingWriter,
};
pub use models::*;
pub use overlay::{
    FpsSnapshot, FpsSource, FpsTracker, OverlayConfig, OverlayLayout, OverlayPosition,
    SparklineRing,
};
pub use portable::{
    is_portable_mode, is_portable_mode_for_exe, portable_data_dir, portable_data_dir_for_exe,
    resolve_config_path_for_exe, resolve_log_dir_for_exe, PORTABLE_DATA_DIR_NAME,
    PORTABLE_FLAG_FILE,
};
pub use telemetry_csv::TelemetryCsvRow;
pub use traits::*;
pub use updater::{
    AuthenticodeInfo, ReleaseAsset, ReleaseInfo, SemVer, StagedUpdate, UpdateSignatureStatus,
    UpdateUiStatus,
};

pub fn is_path_reparse_or_symlink(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

pub fn has_reparse_or_symlink_ancestor(path: &std::path::Path) -> bool {
    let mut cur = path.parent();
    while let Some(anc) = cur {
        if anc.as_os_str().is_empty() {
            break;
        }
        if is_path_reparse_or_symlink(anc) {
            return true;
        }
        cur = anc.parent();
    }
    false
}

/// Reads a regular non-symlink/non-reparse UTF-8 text file bounded by `max_bytes`.
pub fn read_file_to_string_bounded(path: &std::path::Path, max_bytes: u64) -> Result<String> {
    use std::io::Read;

    if is_path_reparse_or_symlink(path) || has_reparse_or_symlink_ancestor(path) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to read symlink or reparse path {}",
            path.display()
        )));
    }
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(OmvixError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Expected regular file at {}", path.display()),
        )));
    }
    if meta.len() > max_bytes {
        return Err(OmvixError::Config(format!(
            "File {} exceeds maximum allowed size of {} bytes",
            path.display(),
            max_bytes
        )));
    }
    let cap = usize::try_from(meta.len().min(max_bytes)).unwrap_or(0);
    let mut buf = Vec::with_capacity(cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > max_bytes {
        return Err(OmvixError::Config(format!(
            "File {} exceeded {} bytes while reading",
            path.display(),
            max_bytes
        )));
    }
    String::from_utf8(buf).map_err(|e| OmvixError::Config(format!("Invalid UTF-8: {e}")))
}

static ATOMIC_WRITE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn write_bytes_atomically(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::ffi::OsString;
    use std::io::Write;

    if has_reparse_or_symlink_ancestor(path) || is_path_reparse_or_symlink(path) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing atomic write through symlink or reparse point at {}",
            path.display()
        )));
    }

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if is_path_reparse_or_symlink(parent) {
            return Err(OmvixError::PermissionDenied(format!(
                "Refusing to write inside symlink or reparse parent {}",
                parent.display()
            )));
        }
        std::fs::create_dir_all(parent)?;
    }

    let Some(file_name) = path.file_name() else {
        return Err(OmvixError::Config(format!(
            "Atomic write target missing file name: {}",
            path.display()
        )));
    };
    let pid = std::process::id();

    let mut chosen_tmp = None;
    let mut opened_file = None;
    for _ in 0..16 {
        let seq = ATOMIC_WRITE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut tmp_name = OsString::from(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let candidate = path.with_file_name(tmp_name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                chosen_tmp = Some(candidate);
                opened_file = Some(f);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }

    let (Some(tmp_path), Some(mut file)) = (chosen_tmp, opened_file) else {
        return Err(OmvixError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "Could not allocate unique temporary file for atomic write",
        )));
    };

    if let Err(err) = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })() {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    drop(file);

    if is_path_reparse_or_symlink(path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(OmvixError::PermissionDenied(format!(
            "Target became symlink or reparse point before rename: {}",
            path.display()
        )));
    }

    #[cfg(windows)]
    let rename_res = {
        const OS_ERR_ACCESS_DENIED: i32 = 5;
        const OS_ERR_SHARING_VIOLATION: i32 = 32;
        let mut last_res = Ok(());
        for attempt in 0..10 {
            last_res = std::fs::rename(&tmp_path, path);
            match &last_res {
                Err(e)
                    if attempt < 9
                        && matches!(
                            e.raw_os_error(),
                            Some(OS_ERR_ACCESS_DENIED | OS_ERR_SHARING_VIOLATION)
                        ) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                _ => break,
            }
        }
        last_res
    };
    #[cfg(not(windows))]
    let rename_res = std::fs::rename(&tmp_path, path);

    if let Err(err) = rename_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod lib_tests {
    use super::*;

    #[test]
    fn write_bytes_atomically_handles_bare_filename_and_overwrites_cleanly() {
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!(
            "omvix_atomic_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("config.toml");

        write_bytes_atomically(&target, b"first=1").unwrap();
        assert_eq!(
            read_file_to_string_bounded(&target, 1024).unwrap(),
            "first=1"
        );
        write_bytes_atomically(&target, b"second=2").unwrap();
        assert_eq!(
            read_file_to_string_bounded(&target, 1024).unwrap(),
            "second=2"
        );
        assert!(read_file_to_string_bounded(&target, 4).is_err());

        // Relative filename with empty parent() must not fail create_dir_all("").
        assert_eq!(Path::new("rel.txt").parent(), Some(Path::new("")));
        assert!(Path::new("rel.txt")
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
