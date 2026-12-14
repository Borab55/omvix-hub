use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const PORTABLE_FLAG_FILE: &str = "portable.flag";
pub const PORTABLE_DATA_DIR_NAME: &str = "data";

static PORTABLE_DATA_DIR_CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Returns `true` when a regular, non-reparse `portable.flag` file exists beside `exe_path`
/// and neither the executable directory nor `data` / `data/logs` is a symlink/reparse point.
pub fn is_portable_mode_for_exe(exe_path: &Path) -> bool {
    let Some(dir) = exe_path.parent() else {
        return false;
    };
    let flag = dir.join(PORTABLE_FLAG_FILE);
    if !flag.is_file()
        || crate::is_path_reparse_or_symlink(dir)
        || crate::is_path_reparse_or_symlink(&flag)
    {
        return false;
    }
    let data_dir = dir.join(PORTABLE_DATA_DIR_NAME);
    !(crate::is_path_reparse_or_symlink(&data_dir)
        || crate::is_path_reparse_or_symlink(&data_dir.join("logs")))
}

/// Returns `<exe_dir>/data` when Portable Mode is active beside `exe_path`.
pub fn portable_data_dir_for_exe(exe_path: &Path) -> Option<PathBuf> {
    if is_portable_mode_for_exe(exe_path) {
        exe_path
            .parent()
            .map(|dir| dir.join(PORTABLE_DATA_DIR_NAME))
    } else {
        None
    }
}

/// Returns `true` when the currently running executable sits next to a `portable.flag` file (cached).
pub fn is_portable_mode() -> bool {
    portable_data_dir().is_some()
}

/// Returns `<exe_dir>/data` for the running executable when Portable Mode is active (cached).
pub fn portable_data_dir() -> Option<PathBuf> {
    PORTABLE_DATA_DIR_CACHE
        .get_or_init(|| {
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(portable_data_dir_for_exe)
        })
        .clone()
}

/// Resolves `config.toml` into `<exe_dir>/data/config.toml` when portable mode is enabled,
/// otherwise returning `fallback`.
pub fn resolve_config_path_for_exe(exe_path: Option<&Path>, fallback: PathBuf) -> PathBuf {
    exe_path
        .and_then(portable_data_dir_for_exe)
        .map(|data_dir| data_dir.join("config.toml"))
        .unwrap_or(fallback)
}

/// Resolves the log folder into `<exe_dir>/data/logs` when portable mode is enabled,
/// otherwise returning `fallback`.
pub fn resolve_log_dir_for_exe(exe_path: Option<&Path>, fallback: PathBuf) -> PathBuf {
    exe_path
        .and_then(portable_data_dir_for_exe)
        .map(|data_dir| data_dir.join("logs"))
        .unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::battery_history::battery_history_path_for;
    use crate::crash_guard_path_for;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}_{nanos}"))
    }

    #[test]
    fn absent_portable_flag_uses_fallback_paths() {
        let root = unique_temp_dir("omvix_portable_absent");
        fs::create_dir_all(&root).unwrap();
        let exe = root.join("omvix-hub.exe");
        fs::write(&exe, b"stub").unwrap();

        let fallback_cfg = PathBuf::from(r"C:\Fallback\AppData\OmvixHub\config.toml");
        let fallback_logs = PathBuf::from(r"C:\Fallback\LocalAppData\OmvixHub\logs");

        assert!(!is_portable_mode_for_exe(&exe));
        assert!(portable_data_dir_for_exe(&exe).is_none());
        assert_eq!(
            resolve_config_path_for_exe(Some(&exe), fallback_cfg.clone()),
            fallback_cfg
        );
        assert_eq!(
            resolve_log_dir_for_exe(Some(&exe), fallback_logs.clone()),
            fallback_logs
        );
        assert_eq!(
            resolve_config_path_for_exe(None, fallback_cfg.clone()),
            fallback_cfg
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn present_portable_flag_redirects_config_crash_guard_battery_history_and_logs() {
        let root = unique_temp_dir("omvix_portable_present");
        fs::create_dir_all(&root).unwrap();
        let exe = root.join("omvix-hub.exe");
        fs::write(&exe, b"stub").unwrap();
        fs::write(root.join(PORTABLE_FLAG_FILE), b"").unwrap();

        assert!(is_portable_mode_for_exe(&exe));
        let data_dir = portable_data_dir_for_exe(&exe).expect("portable data dir");
        assert_eq!(data_dir, root.join("data"));

        let cfg_path =
            resolve_config_path_for_exe(Some(&exe), PathBuf::from("ignored/config.toml"));
        let crash_path = crash_guard_path_for(&cfg_path);
        let history_path = battery_history_path_for(&crash_path);
        let log_dir = resolve_log_dir_for_exe(Some(&exe), PathBuf::from("ignored/logs"));

        assert_eq!(cfg_path, data_dir.join("config.toml"));
        assert_eq!(crash_path, data_dir.join("crash_guard.json"));
        assert_eq!(history_path, data_dir.join("battery_health_history.json"));
        assert_eq!(log_dir, data_dir.join("logs"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn directory_named_portable_flag_does_not_trigger_portable_mode() {
        let root = unique_temp_dir("omvix_portable_dir_not_file");
        fs::create_dir_all(root.join(PORTABLE_FLAG_FILE)).unwrap();
        let exe = root.join("omvix-hub.exe");
        fs::write(&exe, b"stub").unwrap();

        assert!(!is_portable_mode_for_exe(&exe));
        assert!(portable_data_dir_for_exe(&exe).is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
