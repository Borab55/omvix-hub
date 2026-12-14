use crate::autostart;
use crate::battery_service;
use crate::paths;
use crate::security_fs::{
    has_reparse_ancestor, is_reparse_point, remove_dir_tree_no_reparse, schedule_delete_on_reboot,
};
use crate::system_info::is_process_elevated;
use omvix_core::{OmvixError, Result};
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UninstallCleanupOptions {
    pub purge_user_data: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UninstallCleanupReport {
    pub service_removed: bool,
    pub autostart_removed: bool,
    pub program_data_removed: bool,
    pub user_data_removed: bool,
    pub deferred_reboot: bool,
    pub warnings: Vec<String>,
}

/// Resolves `%APPDATA%\OmvixHub` and `%LOCALAPPDATA%\OmvixHub`, deduplicating case-insensitively.
pub fn resolve_user_data_dirs_from(
    appdata: Option<&OsStr>,
    local_appdata: Option<&OsStr>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen_lower = Vec::new();
    for raw in [appdata, local_appdata].into_iter().flatten() {
        if raw.is_empty() {
            continue;
        }
        let candidate = PathBuf::from(raw).join("OmvixHub");
        let lower = candidate.to_string_lossy().to_ascii_lowercase();
        if !seen_lower.contains(&lower) {
            seen_lower.push(lower);
            dirs.push(candidate);
        }
    }
    dirs
}

/// Removes explicit `OmvixHub` user data directories without traversing reparse points.
/// Returns `(all_removed_cleanly, warnings)`.
pub fn purge_user_data_dirs(dirs: &[PathBuf]) -> (bool, Vec<String>) {
    let mut warnings = Vec::new();
    let mut removed_any = false;
    for dir in dirs {
        let is_omvix_leaf = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("OmvixHub"));
        if !is_omvix_leaf {
            warnings.push(format!(
                "Refusing to delete unexpected directory outside OmvixHub leaf: {}",
                dir.display()
            ));
            continue;
        }
        if has_reparse_ancestor(dir) {
            warnings.push(format!(
                "Refusing to delete user data directory with reparse ancestor: {}",
                dir.display()
            ));
            continue;
        }
        if !dir.exists() && !is_reparse_point(dir) {
            continue;
        }
        match remove_dir_tree_no_reparse(dir) {
            Ok(()) => {
                removed_any = true;
            }
            Err(err) => {
                warnings.push(format!("Failed removing {}: {err}", dir.display()));
            }
        }
    }
    (removed_any, warnings)
}

/// Runs elevated uninstaller cleanup for `OmvixBatteryService`, autostart Scheduled Task /
/// Registry entries, PawnIO runtime files, `C:\ProgramData\OmvixHub`, and optionally user data
/// folders (`%APPDATA%\OmvixHub`, `%LOCALAPPDATA%\OmvixHub`).
///
/// Leaves Inno Setup's own application binaries (`omvix-hub.exe`, `omvix-cli.exe`, `unins000.*`)
/// untouched so `unins000.exe` completes file deletion right after `[UninstallRun]`.
pub fn run_uninstall_cleanup(opts: UninstallCleanupOptions) -> Result<UninstallCleanupReport> {
    if !is_process_elevated() {
        return Err(OmvixError::PermissionDenied(
            "Administrator privileges are required to run uninstall cleanup.".to_string(),
        ));
    }

    let mut report = UninstallCleanupReport {
        service_removed: battery_service::stop_and_delete_scm_service(),
        ..Default::default()
    };
    battery_service::restore_battery_auto_best_effort();

    let svc_exe = paths::installed_service_exe();
    if svc_exe.exists() && !is_reparse_point(&svc_exe) && fs::remove_file(&svc_exe).is_err() {
        if schedule_delete_on_reboot(&svc_exe) {
            report.deferred_reboot = true;
        } else {
            report.warnings.push(format!(
                "Could not remove service binary: {}",
                svc_exe.display()
            ));
        }
    }

    let pawnio_dir = paths::pawnio_module_dir();
    if (pawnio_dir.exists() || is_reparse_point(&pawnio_dir))
        && remove_dir_tree_no_reparse(&pawnio_dir).is_err()
    {
        if schedule_delete_on_reboot(&pawnio_dir) {
            report.deferred_reboot = true;
        } else {
            report.warnings.push(format!(
                "Could not remove PawnIO directory: {}",
                pawnio_dir.display()
            ));
        }
    }

    let staging_dir = paths::install_dir().join(".update_staging");
    if (staging_dir.exists() || is_reparse_point(&staging_dir))
        && remove_dir_tree_no_reparse(&staging_dir).is_err()
        && schedule_delete_on_reboot(&staging_dir)
    {
        report.deferred_reboot = true;
    }

    autostart::remove_autostart_entries_only();
    report.autostart_removed = true;

    let pd_dir = paths::omvix_program_data_dir();
    if pd_dir.exists() || is_reparse_point(&pd_dir) {
        match remove_dir_tree_no_reparse(&pd_dir) {
            Ok(()) => {
                report.program_data_removed = true;
            }
            Err(err) => {
                if schedule_delete_on_reboot(&pd_dir) {
                    report.deferred_reboot = true;
                    report.program_data_removed = true;
                } else {
                    report.warnings.push(format!(
                        "Could not remove ProgramData directory {}: {err}",
                        pd_dir.display()
                    ));
                }
            }
        }
    }

    if opts.purge_user_data {
        let roaming = paths::roaming_app_data_dir();
        let local = paths::local_app_data_dir();
        let user_dirs = resolve_user_data_dirs_from(
            roaming.as_deref().map(std::path::Path::as_os_str),
            local.as_deref().map(std::path::Path::as_os_str),
        );
        let (removed, warnings) = purge_user_data_dirs(&user_dirs);
        report.user_data_removed = removed;
        report.warnings.extend(warnings);
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolve_user_data_dirs_from_builds_and_deduplicates_paths() {
        let dirs = resolve_user_data_dirs_from(
            Some(OsStr::new(r"C:\Users\Test\AppData\Roaming")),
            Some(OsStr::new(r"C:\Users\Test\AppData\Local")),
        );
        assert_eq!(
            dirs,
            vec![
                PathBuf::from(r"C:\Users\Test\AppData\Roaming\OmvixHub"),
                PathBuf::from(r"C:\Users\Test\AppData\Local\OmvixHub"),
            ]
        );

        let dedup = resolve_user_data_dirs_from(
            Some(OsStr::new(r"C:\Shared\Profile")),
            Some(OsStr::new(r"c:\shared\profile")),
        );
        assert_eq!(dedup.len(), 1);

        let empty = resolve_user_data_dirs_from(Some(OsStr::new("")), None);
        assert!(empty.is_empty());
    }

    #[test]
    fn purge_user_data_dirs_deletes_omvixhub_tree_and_refuses_non_omvixhub_dir() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("omvix_uninstall_test_{nanos}"));
        let omvix_dir = root.join("Roaming").join("OmvixHub");
        let decoy_dir = root.join("KeepMe");
        fs::create_dir_all(omvix_dir.join("logs")).unwrap();
        fs::write(omvix_dir.join("config.toml"), b"cfg").unwrap();
        fs::write(omvix_dir.join("logs").join("omvix.log"), b"log").unwrap();
        fs::create_dir_all(&decoy_dir).unwrap();
        fs::write(decoy_dir.join("important.txt"), b"keep").unwrap();

        let (removed, warnings) = purge_user_data_dirs(&[omvix_dir.clone(), decoy_dir.clone()]);
        assert!(removed);
        assert!(!omvix_dir.exists());
        assert!(decoy_dir.join("important.txt").is_file());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Refusing to delete"));

        let _ = fs::remove_dir_all(&root);
    }
}
