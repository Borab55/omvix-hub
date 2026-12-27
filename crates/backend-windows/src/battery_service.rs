use crate::battery::WindowsBatteryBackend;
use crate::paths;
use crate::security_fs::{
    ensure_secure_program_data_dir, has_reparse_ancestor, is_reparse_point, open_log_no_reparse,
    same_file, schedule_delete_on_reboot,
};
use crate::system_info::is_process_elevated;
use crate::wmi_bios::HpWmiBios;
use chrono::Local;
use omvix_core::battery_care::BatteryCareEngine;
use omvix_core::config::BatteryConfig;
use omvix_core::{
    BatteryChargeMode, BatteryLimitBackend, BatteryServiceInfo, BatteryServiceState, OmvixError,
    Result,
};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceConfigW,
    QueryServiceStatus, RegisterServiceCtrlHandlerExW, SetServiceStatus,
    StartServiceCtrlDispatcherW, StartServiceW, QUERY_SERVICE_CONFIGW, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SERVICE_ACCEPT_POWEREVENT,
    SERVICE_ACCEPT_PRESHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_POWEREVENT,
    SERVICE_CONTROL_PRESHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMECRITICAL, PBT_APMRESUMESUSPEND,
    PBT_APMSUSPEND,
};

pub const SERVICE_NAME: &str = "OmvixBatteryService";
const DISPLAY_NAME: &str = "Omvix Hub Battery Care Service";
const DESCRIPTION: &str =
    "Background HP BIOS WMI (0x2B) battery charge limiter with sleep and shutdown Hold protection.";

const SERVICE_CONTROL_DELETE_ACCESS: u32 = 0x0001_0000;
const OS_ERR_ACCESS_DENIED: i32 = 5;
const OS_ERR_SHARING_VIOLATION: i32 = 32;
const WIN32_ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const LOG_MAX_BYTES: u64 = 1024 * 1024;

struct ScHandleGuard(SC_HANDLE);

impl Drop for ScHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }
}

pub fn config_file_path() -> PathBuf {
    paths::omvix_program_data_dir().join("battery-service.toml")
}

pub fn log_file_path() -> PathBuf {
    paths::omvix_program_data_dir().join("battery-service.log")
}

pub fn service_command_line(exe: &Path) -> String {
    format!("\"{}\" --battery-service", exe.display())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BatteryServiceConfig {
    pub enabled: bool,
    pub mode: BatteryChargeMode,
    pub stop_threshold_pct: u8,
    pub start_threshold_pct: u8,
    pub hold_when_shutdown: bool,
    pub off_min_pct: u8,
    pub one_time_full_charge: bool,
    pub travel_charge_until_utc: Option<i64>,
    pub poll_interval_secs: u64,
}

impl Default for BatteryServiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: true,
            off_min_pct: 40,
            one_time_full_charge: false,
            travel_charge_until_utc: None,
            poll_interval_secs: 5,
        }
    }
}

impl From<&BatteryConfig> for BatteryServiceConfig {
    fn from(cfg: &BatteryConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            mode: cfg.mode,
            stop_threshold_pct: cfg.stop_threshold_pct,
            start_threshold_pct: cfg.start_threshold_pct,
            hold_when_shutdown: cfg.hold_when_shutdown,
            off_min_pct: 40,
            one_time_full_charge: cfg.one_time_full_charge,
            travel_charge_until_utc: cfg.travel_charge_until_utc,
            poll_interval_secs: 5,
        }
    }
}

impl BatteryServiceConfig {
    pub fn is_travel_charge_active(&self, now_utc: i64) -> bool {
        match self.travel_charge_until_utc {
            Some(until) => self.one_time_full_charge && now_utc < until,
            None => self.one_time_full_charge,
        }
    }

    pub fn to_battery_config(&self) -> BatteryConfig {
        BatteryConfig {
            enabled: self.enabled,
            mode: self.mode,
            stop_threshold_pct: self.stop_threshold_pct,
            start_threshold_pct: self.start_threshold_pct,
            hold_when_shutdown: self.hold_when_shutdown,
            one_time_full_charge: self.one_time_full_charge,
            travel_charge_until_utc: self.travel_charge_until_utc,
            active_profile_id: None,
            custom_profiles: Vec::new(),
        }
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        if is_reparse_point(path) || has_reparse_ancestor(path) {
            return Err(OmvixError::PermissionDenied(format!(
                "Refusing to read battery service config through reparse point: {}",
                path.display()
            )));
        }
        let raw = omvix_core::read_file_to_string_bounded(path, 256 * 1024)?;
        toml::from_str(&raw).map_err(|e| OmvixError::Config(e.to_string()))
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        let raw = toml::to_string_pretty(self).map_err(|e| OmvixError::Config(e.to_string()))?;
        if is_reparse_point(path) || has_reparse_ancestor(path) {
            return Err(OmvixError::PermissionDenied(format!(
                "Refusing to write battery service config to reparse point: {}",
                path.display()
            )));
        }
        if fs::metadata(path).is_ok_and(|m| m.len() == raw.len() as u64)
            && omvix_core::read_file_to_string_bounded(path, 256 * 1024)
                .ok()
                .as_deref()
                == Some(raw.as_str())
        {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            if is_reparse_point(parent) || has_reparse_ancestor(parent) {
                return Err(OmvixError::PermissionDenied(format!(
                    "Refusing to create battery service config inside reparse point: {}",
                    parent.display()
                )));
            }
        }
        omvix_core::write_bytes_atomically(path, raw.as_bytes())
    }
}

/// Decides which HP BIOS `0x2B` charge mode to leave active when entering Sleep, Hibernate, or Shutdown.
pub fn decide_off_state_mode(cfg: &BatteryServiceConfig, charge_pct: u8) -> BatteryChargeMode {
    decide_off_state_mode_at(cfg, charge_pct, chrono::Utc::now().timestamp())
}

/// Deterministic version of `decide_off_state_mode` using caller-supplied `now_utc` Unix seconds.
pub fn decide_off_state_mode_at(
    cfg: &BatteryServiceConfig,
    charge_pct: u8,
    now_utc: i64,
) -> BatteryChargeMode {
    if !cfg.enabled || !cfg.hold_when_shutdown || cfg.is_travel_charge_active(now_utc) {
        return BatteryChargeMode::Auto;
    }
    let floor = cfg.off_min_pct.max(40).max(cfg.start_threshold_pct);
    if charge_pct >= floor {
        BatteryChargeMode::Hold
    } else {
        BatteryChargeMode::Auto
    }
}

pub(crate) fn decide_off_state_fallback(
    cfg: &BatteryServiceConfig,
    now_utc: i64,
) -> BatteryChargeMode {
    if cfg.enabled && cfg.hold_when_shutdown && !cfg.is_travel_charge_active(now_utc) {
        BatteryChargeMode::Hold
    } else {
        BatteryChargeMode::Auto
    }
}

/// Evaluates one service battery care tick and reports whether persistent travel-charge flags changed.
pub fn evaluate_service_tick(
    engine: &mut BatteryCareEngine,
    svc_cfg: &mut BatteryServiceConfig,
    bat_cfg: &mut BatteryConfig,
    charge_pct: u8,
    ac_connected: bool,
    now_utc: i64,
) -> (BatteryChargeMode, bool) {
    let target = engine.evaluate_at(bat_cfg, charge_pct, ac_connected, now_utc);
    let travel_changed = svc_cfg.one_time_full_charge != bat_cfg.one_time_full_charge
        || svc_cfg.travel_charge_until_utc != bat_cfg.travel_charge_until_utc;
    if travel_changed {
        svc_cfg.one_time_full_charge = bat_cfg.one_time_full_charge;
        svc_cfg.travel_charge_until_utc = bat_cfg.travel_charge_until_utc;
    }
    (target, travel_changed)
}

/// Returns `true` when `OmvixBatteryService` is currently running, using only a fast SCM
/// status query (skips config/path probes for hot worker polling loops).
pub fn is_service_running_fast() -> bool {
    let Ok(scm_raw) =
        (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return false;
    };
    let scm = ScHandleGuard(scm_raw);
    let svc_name = HSTRING::from(SERVICE_NAME);
    let Ok(svc_raw) =
        (unsafe { OpenServiceW(scm.0, PCWSTR(svc_name.as_ptr()), SERVICE_QUERY_STATUS) })
    else {
        return false;
    };
    let svc = ScHandleGuard(svc_raw);
    let mut status = SERVICE_STATUS::default();
    if unsafe { QueryServiceStatus(svc.0, &mut status) }.is_err() {
        return false;
    }
    status.dwCurrentState.0 == SERVICE_RUNNING.0
}

/// Returns the modification timestamp of `battery-service.toml` for mtime-gated polling.
pub fn config_file_mtime() -> Option<std::time::SystemTime> {
    let path = config_file_path();
    if is_reparse_point(&path) {
        return None;
    }
    fs::metadata(&path).and_then(|m| m.modified()).ok()
}

/// Reads the persisted `battery-service.toml` if present and not a reparse point.
pub fn read_service_config() -> Option<BatteryServiceConfig> {
    let path = config_file_path();
    if is_reparse_point(&path) || has_reparse_ancestor(&path) || !path.is_file() {
        return None;
    }
    BatteryServiceConfig::load_from_path(&path).ok()
}

fn map_service_state(raw: u32) -> BatteryServiceState {
    if raw == SERVICE_RUNNING.0 {
        BatteryServiceState::Running
    } else if raw == SERVICE_STOPPED.0 {
        BatteryServiceState::Stopped
    } else if raw == SERVICE_START_PENDING.0 {
        BatteryServiceState::Starting
    } else if raw == SERVICE_STOP_PENDING.0 {
        BatteryServiceState::Stopping
    } else {
        BatteryServiceState::Unknown
    }
}

fn query_binary_path(svc: SC_HANDLE) -> Option<String> {
    let mut needed: u32 = 0;
    let first = unsafe { QueryServiceConfigW(svc, None, 0, &mut needed) };
    let Err(err) = first else {
        return None;
    };
    if needed == 0 || err.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult() {
        return None;
    }

    // Allocate 8-byte aligned backing storage for QUERY_SERVICE_CONFIGW + variable strings
    let u64_len = (needed as usize).div_ceil(8);
    let mut aligned_buf = vec![0u64; u64_len];
    let cfg_ptr = aligned_buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    if unsafe { QueryServiceConfigW(svc, Some(cfg_ptr), needed, &mut needed) }.is_err() {
        return None;
    }

    let bin_pwstr = unsafe { (*cfg_ptr).lpBinaryPathName };
    if bin_pwstr.is_null() {
        return None;
    }
    let s = unsafe { bin_pwstr.to_string() }.ok()?;
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub fn query_service_info() -> BatteryServiceInfo {
    let exe_path = paths::installed_service_exe();
    let d_dir = paths::omvix_program_data_dir();
    let l_path = log_file_path();
    let mut info = BatteryServiceInfo {
        service_name: SERVICE_NAME.to_string(),
        state: BatteryServiceState::NotInstalled,
        installed_exe_path: exe_path.to_string_lossy().to_string(),
        active_binary_path: None,
        data_dir_path: d_dir.to_string_lossy().to_string(),
        log_file_path: l_path.to_string_lossy().to_string(),
        exe_exists: exe_path.exists(),
        data_dir_exists: d_dir.exists(),
    };

    let Ok(scm_raw) =
        (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return info;
    };
    let scm = ScHandleGuard(scm_raw);
    let svc_name = HSTRING::from(SERVICE_NAME);
    let svc_res = unsafe {
        OpenServiceW(
            scm.0,
            PCWSTR(svc_name.as_ptr()),
            SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
        )
    };
    let svc_raw = match svc_res {
        Ok(h) => h,
        Err(err) => {
            if err.code() != ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() {
                tracing::debug!("OpenServiceW query returned: {err}");
            }
            return info;
        }
    };
    let svc = ScHandleGuard(svc_raw);

    let mut st = SERVICE_STATUS::default();
    if unsafe { QueryServiceStatus(svc.0, &mut st) }.is_ok() {
        info.state = map_service_state(st.dwCurrentState.0);
    } else {
        info.state = BatteryServiceState::Unknown;
    }
    info.active_binary_path = query_binary_path(svc.0);
    info
}

pub fn is_service_running() -> bool {
    query_service_info().state == BatteryServiceState::Running
}

pub fn is_service_installed() -> bool {
    query_service_info().state != BatteryServiceState::NotInstalled
}

pub fn has_service_leftovers() -> bool {
    paths::installed_service_exe().exists()
        || paths::install_dir().exists()
        || paths::omvix_program_data_dir().exists()
}

pub fn sync_config_if_installed(cfg: &BatteryConfig) -> Result<()> {
    if !is_service_installed() {
        return Ok(());
    }
    ensure_secure_program_data_dir(&paths::omvix_program_data_dir())?;
    BatteryServiceConfig::from(cfg).save_to_path(&config_file_path())
}

fn require_admin(action: &str) -> Result<()> {
    if is_process_elevated() {
        Ok(())
    } else {
        Err(OmvixError::PermissionDenied(format!(
            "Administrator privileges are required to {action}."
        )))
    }
}

fn while_in_use<F>(mut op: F) -> io::Result<()>
where
    F: FnMut() -> io::Result<()>,
{
    let start = Instant::now();
    loop {
        match op() {
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(OS_ERR_ACCESS_DENIED | OS_ERR_SHARING_VIOLATION)
                ) && start.elapsed() < Duration::from_secs(10) =>
            {
                thread::sleep(Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

fn stop_and_wait(svc: SC_HANDLE) -> Result<()> {
    let mut status = SERVICE_STATUS::default();
    if let Err(err) = unsafe { ControlService(svc, SERVICE_CONTROL_STOP, &mut status) } {
        if err.code() != ERROR_SERVICE_NOT_ACTIVE.to_hresult() {
            return Err(OmvixError::WmiUnavailable(format!(
                "Failed to stop {SERVICE_NAME}: {err}"
            )));
        }
        return Ok(());
    }

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut cur = SERVICE_STATUS::default();
        unsafe { QueryServiceStatus(svc, &mut cur) }.map_err(|e| {
            OmvixError::WmiUnavailable(format!("QueryServiceStatus failed during stop: {e}"))
        })?;
        if cur.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(OmvixError::WmiUnavailable(format!(
                "Service {SERVICE_NAME} did not stop within 15 seconds"
            )));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn wait_until_running(svc: SC_HANDLE) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut cur = SERVICE_STATUS::default();
        unsafe { QueryServiceStatus(svc, &mut cur) }.map_err(|e| {
            OmvixError::WmiUnavailable(format!("QueryServiceStatus failed during start: {e}"))
        })?;
        if cur.dwCurrentState == SERVICE_RUNNING {
            return Ok(());
        }
        if cur.dwCurrentState == SERVICE_STOPPED {
            return Err(OmvixError::WmiUnavailable(format!(
                "Service {SERVICE_NAME} stopped immediately on startup"
            )));
        }
        if Instant::now() >= deadline {
            return Err(OmvixError::WmiUnavailable(format!(
                "Timed out waiting for {SERVICE_NAME} to enter SERVICE_RUNNING"
            )));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

pub fn install_or_update_service(cfg: &BatteryConfig) -> Result<String> {
    require_admin("install or update OmvixBatteryService")?;

    let i_dir = paths::install_dir();
    if is_reparse_point(&i_dir) || has_reparse_ancestor(&i_dir) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to install service into reparse point {}",
            i_dir.display()
        )));
    }
    let d_dir = paths::omvix_program_data_dir();
    let target_exe = paths::installed_service_exe();
    if is_reparse_point(&target_exe) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to overwrite reparse point service binary {}",
            target_exe.display()
        )));
    }
    fs::create_dir_all(&i_dir)?;
    ensure_secure_program_data_dir(&d_dir)?;
    BatteryServiceConfig::from(cfg).save_to_path(&config_file_path())?;

    let current_exe = std::env::current_exe()?;
    if is_reparse_point(&current_exe) || has_reparse_ancestor(&current_exe) {
        return Err(OmvixError::PermissionDenied(format!(
            "Refusing to install service from reparse point path {}",
            current_exe.display()
        )));
    }

    let scm_raw = unsafe {
        OpenSCManagerW(
            PCWSTR::null(),
            PCWSTR::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE,
        )
    }
    .map_err(|e| OmvixError::PermissionDenied(format!("OpenSCManagerW failed: {e}")))?;
    let scm = ScHandleGuard(scm_raw);

    let svc_name = HSTRING::from(SERVICE_NAME);
    let display_name = HSTRING::from(DISPLAY_NAME);
    let bin_cmd = HSTRING::from(service_command_line(&target_exe));
    let deps_utf16: Vec<u16> = "Winmgmt\0\0".encode_utf16().collect();

    let svc = match unsafe { OpenServiceW(scm.0, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) } {
        Ok(existing) => {
            let guard = ScHandleGuard(existing);
            stop_and_wait(guard.0)?;
            if !same_file(&current_exe, &target_exe) {
                while_in_use(|| fs::copy(&current_exe, &target_exe).map(drop))?;
            }
            unsafe {
                ChangeServiceConfigW(
                    guard.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin_cmd.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR(deps_utf16.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR(display_name.as_ptr()),
                )
            }
            .map_err(|e| OmvixError::WmiUnavailable(format!("ChangeServiceConfigW failed: {e}")))?;
            guard
        }
        Err(_) => {
            if !same_file(&current_exe, &target_exe) {
                while_in_use(|| fs::copy(&current_exe, &target_exe).map(drop))?;
            }
            let created = unsafe {
                CreateServiceW(
                    scm.0,
                    PCWSTR(svc_name.as_ptr()),
                    PCWSTR(display_name.as_ptr()),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin_cmd.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR(deps_utf16.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                )
            }
            .map_err(|e| OmvixError::WmiUnavailable(format!("CreateServiceW failed: {e}")))?;
            ScHandleGuard(created)
        }
    };

    let mut desc_utf16: Vec<u16> = DESCRIPTION
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let desc = SERVICE_DESCRIPTIONW {
        lpDescription: PWSTR(desc_utf16.as_mut_ptr()),
    };
    let _ = unsafe {
        ChangeServiceConfig2W(
            svc.0,
            SERVICE_CONFIG_DESCRIPTION,
            Some((&desc as *const SERVICE_DESCRIPTIONW).cast()),
        )
    };

    unsafe { StartServiceW(svc.0, None) }
        .map_err(|e| OmvixError::WmiUnavailable(format!("StartServiceW failed: {e}")))?;
    wait_until_running(svc.0)?;

    tracing::info!(exe = %target_exe.display(), "Installed and started OmvixBatteryService");
    Ok(format!("Service active at {}", target_exe.display()))
}

pub fn start_service() -> Result<String> {
    require_admin("start OmvixBatteryService")?;
    let scm_raw = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|e| OmvixError::PermissionDenied(format!("OpenSCManagerW failed: {e}")))?;
    let scm = ScHandleGuard(scm_raw);
    let svc_name = HSTRING::from(SERVICE_NAME);
    let svc_raw = unsafe {
        OpenServiceW(
            scm.0,
            PCWSTR(svc_name.as_ptr()),
            windows::Win32::System::Services::SERVICE_START | SERVICE_QUERY_STATUS,
        )
    }
    .map_err(|e| OmvixError::WmiUnavailable(format!("OpenServiceW failed: {e}")))?;
    let svc = ScHandleGuard(svc_raw);
    unsafe { StartServiceW(svc.0, None) }
        .map_err(|e| OmvixError::WmiUnavailable(format!("StartServiceW failed: {e}")))?;
    wait_until_running(svc.0)?;
    Ok("OmvixBatteryService started".to_string())
}

pub fn stop_service() -> Result<String> {
    require_admin("stop OmvixBatteryService")?;
    let scm_raw = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|e| OmvixError::PermissionDenied(format!("OpenSCManagerW failed: {e}")))?;
    let scm = ScHandleGuard(scm_raw);
    let svc_name = HSTRING::from(SERVICE_NAME);
    let svc_raw = unsafe {
        OpenServiceW(
            scm.0,
            PCWSTR(svc_name.as_ptr()),
            windows::Win32::System::Services::SERVICE_STOP | SERVICE_QUERY_STATUS,
        )
    }
    .map_err(|e| OmvixError::WmiUnavailable(format!("OpenServiceW failed: {e}")))?;
    let svc = ScHandleGuard(svc_raw);
    stop_and_wait(svc.0)?;
    Ok("OmvixBatteryService stopped (0x2B Auto restored)".to_string())
}

pub fn restart_service() -> Result<String> {
    stop_service()?;
    start_service()?;
    Ok("OmvixBatteryService restarted".to_string())
}

/// Stops and deletes `OmvixBatteryService` from SCM, waiting briefly for SCM purge.
/// Returns `true` if a service handle was opened and deleted (best-effort).
pub(crate) fn stop_and_delete_scm_service() -> bool {
    let mut deleted = false;
    if let Ok(scm_raw) =
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
    {
        let scm = ScHandleGuard(scm_raw);
        let svc_name = HSTRING::from(SERVICE_NAME);
        if let Ok(svc_raw) = unsafe {
            OpenServiceW(
                scm.0,
                PCWSTR(svc_name.as_ptr()),
                SERVICE_QUERY_STATUS
                    | windows::Win32::System::Services::SERVICE_STOP
                    | SERVICE_CONTROL_DELETE_ACCESS,
            )
        } {
            let svc = ScHandleGuard(svc_raw);
            let _ = stop_and_wait(svc.0);
            match unsafe { DeleteService(svc.0) } {
                Ok(()) => deleted = true,
                Err(err) => tracing::warn!("DeleteService warning: {err}"),
            }
            drop(svc);

            // Wait briefly for SCM to purge registry service key once handles close
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let probe =
                    unsafe { OpenServiceW(scm.0, PCWSTR(svc_name.as_ptr()), SERVICE_QUERY_STATUS) };
                match probe {
                    Ok(h) => {
                        let _ = ScHandleGuard(h);
                        thread::sleep(Duration::from_millis(150));
                    }
                    Err(_) => break,
                }
            }
        }
    }
    deleted
}

/// Restores factory `0x2B Auto` charging so the battery is never left locked after service removal.
pub(crate) fn restore_battery_auto_best_effort() {
    if let Err(err) = WindowsBatteryBackend::new().set_charge_mode(BatteryChargeMode::Auto) {
        tracing::warn!("Could not reset 0x2B to Auto during uninstall: {err}");
    }
}

/// Stops and deletes `OmvixBatteryService`, restores `0x2B Auto`, and removes the service binary
/// and `C:\ProgramData\OmvixHub` without deleting the installed Inno Setup GUI application.
pub fn uninstall_service_only() -> Result<String> {
    require_admin("uninstall OmvixBatteryService")?;

    let _ = stop_and_delete_scm_service();
    restore_battery_auto_best_effort();

    let mut deferred_reboot = false;
    let exe_path = paths::installed_service_exe();
    if exe_path.exists() {
        let current = std::env::current_exe().ok();
        let is_self = current
            .as_deref()
            .is_some_and(|cur| same_file(cur, &exe_path));
        if is_self {
            if schedule_delete_on_reboot(&exe_path) {
                deferred_reboot = true;
            }
        } else if !crate::security_fs::is_reparse_point(&exe_path)
            && while_in_use(|| fs::remove_file(&exe_path)).is_err()
            && schedule_delete_on_reboot(&exe_path)
        {
            deferred_reboot = true;
        }
    }

    let d_dir = paths::omvix_program_data_dir();
    if d_dir.exists()
        && while_in_use(|| crate::security_fs::remove_dir_tree_no_reparse(&d_dir)).is_err()
        && schedule_delete_on_reboot(&d_dir)
    {
        deferred_reboot = true;
    }

    let msg = if deferred_reboot {
        "Service removed & 0x2B Auto restored; locked service files scheduled for deletion on reboot"
            .to_string()
    } else {
        "OmvixBatteryService & ProgramData removed (0x2B Auto restored)".to_string()
    };
    tracing::info!(%msg);
    Ok(msg)
}

/// Stops and deletes `OmvixBatteryService` from SCM, restores `0x2B Auto`, and removes all files & folders
/// under `C:\Program Files\OmvixHub` and `C:\ProgramData\OmvixHub` with zero leftover traces.
pub fn uninstall_service_zero_trace() -> Result<String> {
    require_admin("uninstall OmvixBatteryService")?;

    let _ = stop_and_delete_scm_service();
    restore_battery_auto_best_effort();

    let mut deferred_reboot = false;
    crate::autostart::remove_autostart_and_installed_copy();
    let pawnio_dir = paths::pawnio_module_dir();
    if pawnio_dir.exists()
        && crate::security_fs::remove_dir_tree_no_reparse(&pawnio_dir).is_err()
        && schedule_delete_on_reboot(&pawnio_dir)
    {
        deferred_reboot = true;
    }

    let exe_path = paths::installed_service_exe();
    let i_dir = paths::install_dir();
    if exe_path.exists() {
        let current = std::env::current_exe().ok();
        let is_self = current
            .as_deref()
            .is_some_and(|cur| same_file(cur, &exe_path));
        if is_self {
            if schedule_delete_on_reboot(&exe_path) {
                deferred_reboot = true;
            }
        } else if !crate::security_fs::is_reparse_point(&exe_path)
            && while_in_use(|| fs::remove_file(&exe_path)).is_err()
            && schedule_delete_on_reboot(&exe_path)
        {
            deferred_reboot = true;
        }
    }
    if i_dir.exists()
        && crate::security_fs::remove_dir_tree_no_reparse(&i_dir).is_err()
        && schedule_delete_on_reboot(&i_dir)
    {
        deferred_reboot = true;
    }

    let d_dir = paths::omvix_program_data_dir();
    if d_dir.exists()
        && while_in_use(|| crate::security_fs::remove_dir_tree_no_reparse(&d_dir)).is_err()
        && schedule_delete_on_reboot(&d_dir)
    {
        deferred_reboot = true;
    }

    let msg = if deferred_reboot {
        "Service removed & 0x2B Auto restored; locked files scheduled for deletion on reboot"
            .to_string()
    } else {
        "Service, Program Files & ProgramData completely removed (0x2B Auto restored)".to_string()
    };
    tracing::info!(%msg);
    Ok(msg)
}

// ======================= NATIVE WIN32 SERVICE DISPATCHER & DAEMON LOOP =======================

const SUSPEND_AWAKE_FAILSAFE_TICKS: u32 = 30;

#[derive(Debug, Default)]
struct DaemonPowerGate {
    suspended: bool,
    awake_ticks: u32,
}

impl DaemonPowerGate {
    fn enter_suspend(&mut self) {
        self.suspended = true;
        self.awake_ticks = 0;
    }

    fn on_resume(&mut self) -> (bool, u32) {
        let was_suspended = self.suspended;
        let ticks = self.awake_ticks;
        self.suspended = false;
        self.awake_ticks = 0;
        (was_suspended, ticks)
    }

    fn is_suspended(&self) -> bool {
        self.suspended
    }

    /// Counts active 2s loop timeouts while paused in suspend state so an aborted suspend
    /// without a Resume broadcast eventually recovers without relying on wall-clock/QPC jumps.
    fn on_idle_timeout_tick(&mut self) -> bool {
        if !self.suspended {
            return false;
        }
        self.awake_ticks = self.awake_ticks.saturating_add(1);
        if self.awake_ticks >= SUSPEND_AWAKE_FAILSAFE_TICKS {
            self.suspended = false;
            self.awake_ticks = 0;
            return true;
        }
        false
    }
}

fn power_event_name(ev_type: u32) -> &'static str {
    match ev_type {
        PBT_APMSUSPEND => "PBT_APMSUSPEND",
        PBT_APMRESUMEAUTOMATIC => "PBT_APMRESUMEAUTOMATIC",
        PBT_APMRESUMESUSPEND => "PBT_APMRESUMESUSPEND",
        PBT_APMRESUMECRITICAL => "PBT_APMRESUMECRITICAL",
        PBT_APMPOWERSTATUSCHANGE => "PBT_APMPOWERSTATUSCHANGE",
        _ => "UNKNOWN",
    }
}

fn fmt_opt_pct(v: Option<u8>) -> String {
    v.map_or_else(|| "none".to_string(), |p| format!("{p}%"))
}

fn fmt_opt_bool(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "true",
        Some(false) => "false",
        None => "none",
    }
}

#[derive(Debug)]
enum DaemonEvent {
    Stop,
    Shutdown(Sender<()>),
    Suspend(Sender<()>),
    Resume(u32),
    PowerStatusChanged,
}

static DAEMON_TX: OnceLock<Mutex<Option<Sender<DaemonEvent>>>> = OnceLock::new();
static SVC_STATUS_HANDLE: OnceLock<usize> = OnceLock::new();

fn set_scm_state(state: u32, controls: u32, exit_code: u32, wait_hint_ms: u32) {
    let Some(&raw_h) = SVC_STATUS_HANDLE.get() else {
        return;
    };
    let handle = SERVICE_STATUS_HANDLE(raw_h as *mut c_void);
    if handle.is_invalid() {
        return;
    }
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE(state),
        dwControlsAccepted: controls,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint_ms,
    };
    unsafe {
        let _ = SetServiceStatus(handle, &st);
    }
}

fn daemon_log(line: &str) {
    let path = log_file_path();
    let Some(parent) = path.parent() else {
        return;
    };
    if is_reparse_point(parent) || has_reparse_ancestor(parent) {
        return;
    }
    if !parent.exists() && ensure_secure_program_data_dir(parent).is_err() {
        return;
    }
    let Ok(mut file) = open_log_no_reparse(&path) else {
        return;
    };
    if file.metadata().is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        drop(file);
        let backup = path.with_extension("log.old");
        if !is_reparse_point(&backup) {
            let _ = fs::rename(&path, backup);
        }
        let Ok(reopened) = open_log_no_reparse(&path) else {
            return;
        };
        file = reopened;
    }
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let _ = writeln!(file, "{ts} | {line}");
}

fn send_daemon_event(ev: DaemonEvent) {
    if let Some(lock) = DAEMON_TX.get() {
        if let Ok(guard) = lock.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(ev);
            }
        }
    }
}

unsafe extern "system" fn service_ctrl_handler(
    dw_control: u32,
    dw_event_type: u32,
    _lp_event_data: *mut c_void,
    _lp_context: *mut c_void,
) -> u32 {
    match dw_control {
        SERVICE_CONTROL_STOP => {
            set_scm_state(SERVICE_STOP_PENDING.0, 0, 0, 5000);
            send_daemon_event(DaemonEvent::Stop);
            0
        }
        SERVICE_CONTROL_PRESHUTDOWN => {
            set_scm_state(SERVICE_STOP_PENDING.0, 0, 0, 5000);
            let (ack_tx, ack_rx) = mpsc::channel();
            send_daemon_event(DaemonEvent::Shutdown(ack_tx));
            let _ = ack_rx.recv_timeout(Duration::from_secs(5));
            0
        }
        SERVICE_CONTROL_POWEREVENT => {
            match dw_event_type {
                PBT_APMSUSPEND => {
                    let (ack_tx, ack_rx) = mpsc::channel();
                    send_daemon_event(DaemonEvent::Suspend(ack_tx));
                    let _ = ack_rx.recv_timeout(Duration::from_secs(5));
                }
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL => {
                    send_daemon_event(DaemonEvent::Resume(dw_event_type));
                }
                PBT_APMPOWERSTATUSCHANGE => {
                    send_daemon_event(DaemonEvent::PowerStatusChanged);
                }
                _ => {}
            }
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => WIN32_ERROR_CALL_NOT_IMPLEMENTED,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let svc_name = HSTRING::from(SERVICE_NAME);
    let handle = match unsafe {
        RegisterServiceCtrlHandlerExW(PCWSTR(svc_name.as_ptr()), Some(service_ctrl_handler), None)
    } {
        Ok(h) => h,
        Err(_) => {
            daemon_log("RegisterServiceCtrlHandlerExW failed");
            return;
        }
    };

    let _ = SVC_STATUS_HANDLE.set(handle.0 as usize);
    set_scm_state(SERVICE_START_PENDING.0, 0, 0, 3000);

    let (tx, rx) = mpsc::channel::<DaemonEvent>();
    let lock = DAEMON_TX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(tx);
    }

    let accepted = SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN | SERVICE_ACCEPT_POWEREVENT;
    set_scm_state(SERVICE_RUNNING.0, accepted, 0, 0);

    let code = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_daemon_loop(&rx)))
    {
        Ok(c) => c,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                *s
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.as_str()
            } else {
                "non-string panic payload"
            };
            daemon_log(&format!(
                "PANIC: OmvixBatteryService panicked inside run_daemon_loop (version={}, pid={}): {msg}",
                env!("CARGO_PKG_VERSION"),
                std::process::id()
            ));
            1
        }
    };

    if let Ok(mut guard) = lock.lock() {
        *guard = None;
    }
    set_scm_state(SERVICE_STOPPED.0, 0, code, 0);
}

fn run_daemon_loop(rx: &Receiver<DaemonEvent>) -> u32 {
    let _wmi_scope = HpWmiBios::enable_thread_cache();
    let battery_be = WindowsBatteryBackend::new();
    let mut engine = BatteryCareEngine::new();

    if let Err(err) = ensure_secure_program_data_dir(&paths::omvix_program_data_dir()) {
        daemon_log(&format!(
            "FATAL: ProgramData ACL hardening failed ({err}); aborting service startup"
        ));
        return 1;
    }
    let cfg_path = config_file_path();
    let mut svc_cfg = BatteryServiceConfig::load_from_path(&cfg_path).unwrap_or_default();
    let mut bat_cfg = svc_cfg.to_battery_config();
    let mut last_cfg_mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
    let mut last_applied: Option<BatteryChargeMode> = None;
    let mut last_eval: Option<Instant> = None;
    let mut power_gate = DaemonPowerGate::default();
    let mut last_ac: Option<bool> = None;
    let mut last_resume_at: Option<Instant> = None;
    let mut last_resume_bat: Option<(Option<bool>, Option<u8>)> = None;

    let (init_ac, init_pct) = crate::telemetry::read_fast_battery_ac_and_pct();
    let (init_fw, init_raw) = battery_be.read_firmware_charge_mode();
    let init_travel = svc_cfg.is_travel_charge_active(chrono::Utc::now().timestamp());
    let identity = crate::system_info::collect_system_identity().ok();
    let hiberboot_enabled = crate::system_info::read_hiberboot_enabled();
    let exe_str = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    daemon_log(&format!(
        "Startup environment: version={}, pid={}, exe=\"{}\", os=\"{}\", model=\"{}\", board_id=\"{}\", bios=\"{}\", hiberboot_enabled={}, enabled={}, stop={}%, start={}%, mode={:?}, hold_when_shutdown={}, off_min={}%, travel={}, bat={}, ac={}, fw={:?}[{}]",
        env!("CARGO_PKG_VERSION"),
        std::process::id(),
        exe_str,
        identity.as_ref().map_or("unknown", |i| i.os_name.as_str()),
        identity.as_ref().map_or("unknown", |i| i.model.as_str()),
        identity.as_ref().map_or("unknown", |i| i.board_id.as_str()),
        identity.as_ref().map_or("unknown", |i| i.bios_version.as_str()),
        fmt_opt_bool(hiberboot_enabled),
        svc_cfg.enabled,
        svc_cfg.stop_threshold_pct,
        svc_cfg.start_threshold_pct,
        svc_cfg.mode,
        svc_cfg.hold_when_shutdown,
        svc_cfg.off_min_pct,
        init_travel,
        fmt_opt_pct(init_pct),
        fmt_opt_bool(init_ac),
        init_fw,
        init_raw.as_deref().unwrap_or("-"),
    ));

    loop {
        if !power_gate.is_suspended() {
            // Reload config promptly when updated from the Omvix Hub UI
            let cur_mtime = fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
            if cur_mtime.is_some() && cur_mtime != last_cfg_mtime {
                if is_reparse_point(&cfg_path) {
                    last_cfg_mtime = cur_mtime;
                    daemon_log("Refusing config reload: target path is a reparse point");
                } else if let Ok(reloaded) = BatteryServiceConfig::load_from_path(&cfg_path) {
                    last_cfg_mtime = cur_mtime;
                    svc_cfg = reloaded;
                    bat_cfg = svc_cfg.to_battery_config();
                    last_applied = None;
                    last_eval = None;
                    daemon_log(&format!(
                        "Config reloaded (enabled={}, stop={}%, start={}%, mode={:?}, hold_when_shutdown={}, off_min={}%)",
                        svc_cfg.enabled,
                        svc_cfg.stop_threshold_pct,
                        svc_cfg.start_threshold_pct,
                        svc_cfg.mode,
                        svc_cfg.hold_when_shutdown,
                        svc_cfg.off_min_pct,
                    ));
                }
            }

            let poll_secs = svc_cfg.poll_interval_secs.clamp(2, 60);
            if last_eval.is_none_or(|t| t.elapsed() >= Duration::from_secs(poll_secs)) {
                last_eval = Some(Instant::now());
                let fast_bat = match crate::telemetry::read_fast_battery_ac_and_pct() {
                    (Some(ac), Some(pct)) => Ok((ac, pct)),
                    _ => battery_be
                        .get_battery_status()
                        .map(|b| (b.ac_connected, b.charge_percent)),
                };
                match fast_bat {
                    Ok((ac_connected, charge_percent)) => {
                        if let Some(prev_ac) = last_ac {
                            if prev_ac != ac_connected {
                                daemon_log(&format!(
                                    "AC status changed (ac={prev_ac} -> {ac_connected}, bat={charge_percent}%)"
                                ));
                            }
                        }
                        last_ac = Some(ac_connected);

                        let (target, travel_changed) = evaluate_service_tick(
                            &mut engine,
                            &mut svc_cfg,
                            &mut bat_cfg,
                            charge_percent,
                            ac_connected,
                            chrono::Utc::now().timestamp(),
                        );
                        if travel_changed {
                            if let Err(err) = svc_cfg.save_to_path(&cfg_path) {
                                daemon_log(&format!(
                                    "Failed persisting cleared travel charge: {err}"
                                ));
                            } else {
                                last_cfg_mtime =
                                    fs::metadata(&cfg_path).and_then(|m| m.modified()).ok();
                                daemon_log(
                                    "Travel charge completed/expired; cleared flag persisted to battery-service.toml",
                                );
                            }
                        }
                        if last_applied != Some(target) {
                            let ver = battery_be.set_charge_mode_verified(target, 2);
                            last_applied = if ver.write_ok { Some(target) } else { None };
                            daemon_log(&format!(
                                "Applied (bat={charge_percent}%, ac={ac_connected}) | {}",
                                ver.format_log_summary()
                            ));
                        }
                    }
                    Err(err) => {
                        daemon_log(&format!("Battery status read failed: {err}"));
                    }
                }
            }
        }

        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(DaemonEvent::Stop) => {
                let ver = battery_be.set_charge_mode_verified(BatteryChargeMode::Auto, 2);
                daemon_log(&format!("Service stopped -> {}", ver.format_log_summary()));
                return 0;
            }
            Ok(DaemonEvent::Shutdown(ack)) => {
                let now_utc = chrono::Utc::now().timestamp();
                let (ac_opt, pct_opt) = crate::telemetry::read_fast_battery_ac_and_pct();
                let floor = svc_cfg.off_min_pct.max(40).max(svc_cfg.start_threshold_pct);
                let travel = svc_cfg.is_travel_charge_active(now_utc);
                let target = match pct_opt {
                    Some(pct) => decide_off_state_mode_at(&svc_cfg, pct, now_utc),
                    None => decide_off_state_fallback(&svc_cfg, now_utc),
                };
                let ver = battery_be.set_charge_mode_verified(target, 2);
                daemon_log(&format!(
                    "System shutdown/preshutdown (SERVICE_CONTROL_PRESHUTDOWN) -> bat={} ac={} floor={}% hold_cfg={} travel={} | {}",
                    fmt_opt_pct(pct_opt),
                    fmt_opt_bool(ac_opt),
                    floor,
                    svc_cfg.hold_when_shutdown,
                    travel,
                    ver.format_log_summary()
                ));
                let _ = ack.send(());
                return 0;
            }
            Ok(DaemonEvent::Suspend(ack)) => {
                power_gate.enter_suspend();
                let now_utc = chrono::Utc::now().timestamp();
                let (ac_opt, pct_opt) = crate::telemetry::read_fast_battery_ac_and_pct();
                let floor = svc_cfg.off_min_pct.max(40).max(svc_cfg.start_threshold_pct);
                let travel = svc_cfg.is_travel_charge_active(now_utc);
                let target = match pct_opt {
                    Some(pct) => decide_off_state_mode_at(&svc_cfg, pct, now_utc),
                    None => decide_off_state_fallback(&svc_cfg, now_utc),
                };
                let ver = battery_be.set_charge_mode_verified(target, 2);
                last_applied = if ver.write_ok { Some(target) } else { None };
                last_eval = Some(Instant::now());
                daemon_log(&format!(
                    "System suspend/hibernate (PBT_APMSUSPEND) -> bat={} ac={} floor={}% hold_cfg={} travel={} | {}",
                    fmt_opt_pct(pct_opt),
                    fmt_opt_bool(ac_opt),
                    floor,
                    svc_cfg.hold_when_shutdown,
                    travel,
                    ver.format_log_summary()
                ));
                let _ = ack.send(());
            }
            Ok(DaemonEvent::Resume(ev_type)) => {
                HpWmiBios::invalidate_thread_cache();
                let (ac_opt, pct_opt) = crate::telemetry::read_fast_battery_ac_and_pct();
                let (fw_wake, raw_wake) = battery_be.read_firmware_charge_mode();
                let (was_suspended, awake_ticks) = power_gate.on_resume();
                let ev_name = power_event_name(ev_type);
                let cur_bat = (ac_opt, pct_opt);
                let debounced = !was_suspended
                    && last_resume_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2))
                    && last_resume_bat == Some(cur_bat);
                last_resume_at = Some(Instant::now());
                last_resume_bat = Some(cur_bat);
                if ac_opt.is_some() {
                    last_ac = ac_opt;
                }
                daemon_log(&format!(
                    "System resumed (event={ev_name} 0x{ev_type:X}, was_suspended={was_suspended}, awake_ticks={awake_ticks}, bat={}, ac={}, fw_on_wake={fw_wake:?}[{}]{})",
                    fmt_opt_pct(pct_opt),
                    fmt_opt_bool(ac_opt),
                    raw_wake.as_deref().unwrap_or("-"),
                    if debounced { ", debounced=true" } else { "" },
                ));
                if !debounced {
                    last_applied = None;
                    last_eval = None;
                }
            }
            Ok(DaemonEvent::PowerStatusChanged) => {
                if !power_gate.is_suspended() {
                    let (ac_opt, pct_opt) = crate::telemetry::read_fast_battery_ac_and_pct();
                    let (fw, raw) = battery_be.read_firmware_charge_mode();
                    daemon_log(&format!(
                        "Power status change (PBT_APMPOWERSTATUSCHANGE) -> bat={} ac={} fw={:?}[{}]",
                        fmt_opt_pct(pct_opt),
                        fmt_opt_bool(ac_opt),
                        fw,
                        raw.as_deref().unwrap_or("-"),
                    ));
                    last_eval = None;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if power_gate.on_idle_timeout_tick() {
                    daemon_log(
                        "Suspend pause failsafe elapsed (~60s awake without Resume); resuming normal battery polling",
                    );
                    last_eval = None;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return 0,
        }
    }
}

pub fn run_service_dispatcher() -> Result<()> {
    let mut name_utf16: Vec<u16> = SERVICE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name_utf16.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
        .map_err(|e| OmvixError::WmiUnavailable(format!("StartServiceCtrlDispatcherW failed: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_command_line_quotes_path_and_adds_flag() {
        let cmd = service_command_line(Path::new(
            r"C:\Program Files\OmvixHub\omvix-battery-svc.exe",
        ));
        assert_eq!(
            cmd,
            r#""C:\Program Files\OmvixHub\omvix-battery-svc.exe" --battery-service"#
        );
    }

    #[test]
    fn battery_service_config_toml_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_svc_cfg_{nanos}"));
        let path = dir.join("battery-service.toml");

        let cfg = BatteryServiceConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 60,
            start_threshold_pct: 55,
            hold_when_shutdown: true,
            off_min_pct: 40,
            one_time_full_charge: true,
            travel_charge_until_utc: Some(1_900_000_000),
            poll_interval_secs: 5,
        };
        cfg.save_to_path(&path).expect("save service config");
        let loaded = BatteryServiceConfig::load_from_path(&path).expect("load service config");
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_persists_cleared_travel_charge_so_restart_does_not_rearm() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_svc_travel_{nanos}"));
        let path = dir.join("battery-service.toml");

        let t0 = 1_800_000_000i64;
        let mut bat_cfg = BatteryConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: true,
            ..BatteryConfig::default()
        };
        bat_cfg.enable_travel_charge(t0);

        let svc_cfg = BatteryServiceConfig::from(&bat_cfg);
        svc_cfg.save_to_path(&path).unwrap();

        // Simulate daemon reaching 99% on AC -> clears travel mode and saves atomically
        let mut engine1 = BatteryCareEngine::new();
        let mut loaded1 = BatteryServiceConfig::load_from_path(&path).unwrap();
        let mut bat1 = loaded1.to_battery_config();
        let (target1, changed1) =
            evaluate_service_tick(&mut engine1, &mut loaded1, &mut bat1, 99, true, t0 + 120);
        assert!(changed1);
        assert_eq!(target1, BatteryChargeMode::Inhibit);
        assert!(!loaded1.one_time_full_charge);
        assert!(loaded1.travel_charge_until_utc.is_none());
        loaded1.save_to_path(&path).unwrap();

        // Simulate restarting the service from disk while battery sits at 85% on AC
        let mut engine2 = BatteryCareEngine::new();
        let mut loaded2 = BatteryServiceConfig::load_from_path(&path).unwrap();
        let mut bat2 = loaded2.to_battery_config();
        let (target2, changed2) =
            evaluate_service_tick(&mut engine2, &mut loaded2, &mut bat2, 85, true, t0 + 300);
        assert!(!changed2);
        assert!(!loaded2.one_time_full_charge);
        assert_eq!(target2, BatteryChargeMode::Inhibit);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decide_off_state_mode_respects_hold_and_low_battery_floor() {
        let mut cfg = BatteryServiceConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: true,
            off_min_pct: 40,
            one_time_full_charge: false,
            travel_charge_until_utc: None,
            poll_interval_secs: 5,
        };
        // Above start threshold & 40% floor -> Hold
        assert_eq!(decide_off_state_mode(&cfg, 80), BatteryChargeMode::Hold);
        assert_eq!(decide_off_state_mode(&cfg, 76), BatteryChargeMode::Hold);
        // Below start threshold (e.g. 60% < 75%) or low battery -> Auto
        assert_eq!(decide_off_state_mode(&cfg, 60), BatteryChargeMode::Auto);
        assert_eq!(decide_off_state_mode(&cfg, 25), BatteryChargeMode::Auto);

        // Active travel bypass -> Auto, expired travel -> Hold
        cfg.one_time_full_charge = true;
        cfg.travel_charge_until_utc = Some(2_000_000_000);
        assert_eq!(
            decide_off_state_mode_at(&cfg, 85, 1_900_000_000),
            BatteryChargeMode::Auto
        );
        assert_eq!(
            decide_off_state_mode_at(&cfg, 85, 2_000_000_000),
            BatteryChargeMode::Hold
        );

        // hold_when_shutdown disabled -> Auto
        cfg.one_time_full_charge = false;
        cfg.travel_charge_until_utc = None;
        cfg.hold_when_shutdown = false;
        assert_eq!(decide_off_state_mode(&cfg, 85), BatteryChargeMode::Auto);

        // Limiter disabled -> Auto
        cfg.hold_when_shutdown = true;
        cfg.enabled = false;
        assert_eq!(decide_off_state_mode(&cfg, 85), BatteryChargeMode::Auto);

        // Error fallback checks travel charge window cleanly
        cfg.enabled = true;
        assert_eq!(
            decide_off_state_fallback(&cfg, 1_900_000_000),
            BatteryChargeMode::Hold
        );
        cfg.one_time_full_charge = true;
        cfg.travel_charge_until_utc = Some(2_000_000_000);
        assert_eq!(
            decide_off_state_fallback(&cfg, 1_900_000_000),
            BatteryChargeMode::Auto
        );
        assert_eq!(
            decide_off_state_fallback(&cfg, 2_000_000_000),
            BatteryChargeMode::Hold
        );
    }

    #[test]
    fn power_gate_blocks_polling_across_suspend_until_resume_and_has_awake_failsafe() {
        let mut gate = DaemonPowerGate::default();
        assert!(!gate.is_suspended());
        assert!(!gate.on_idle_timeout_tick());

        gate.enter_suspend();
        assert!(gate.is_suspended());
        for _ in 0..(SUSPEND_AWAKE_FAILSAFE_TICKS - 1) {
            assert!(!gate.on_idle_timeout_tick());
            assert!(gate.is_suspended());
        }
        let (was_suspended, awake_ticks) = gate.on_resume();
        assert!(was_suspended);
        assert_eq!(awake_ticks, SUSPEND_AWAKE_FAILSAFE_TICKS - 1);
        assert!(!gate.is_suspended());

        // Aborted suspend without Resume eventually auto-recovers after SUSPEND_AWAKE_FAILSAFE_TICKS.
        gate.enter_suspend();
        for _ in 0..(SUSPEND_AWAKE_FAILSAFE_TICKS - 1) {
            assert!(!gate.on_idle_timeout_tick());
        }
        assert!(gate.on_idle_timeout_tick());
        assert!(!gate.is_suspended());
    }
}
