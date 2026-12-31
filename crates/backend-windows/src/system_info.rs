use crate::wmi_com::{get_string, get_u32, get_u32_array, WmiConnection};
use omvix_core::{
    AcpiThermalZoneEntry, ConflictServiceInfo, Result, SecurityStatus, SystemIdentity,
};
use std::sync::OnceLock;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatus,
    QUERY_SERVICE_CONFIGW, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STOPPED,
    SERVICE_STOP_PENDING,
};
use windows::Win32::UI::Shell::IsUserAnAdmin;

static SYSTEM_IDENTITY_CACHE: OnceLock<SystemIdentity> = OnceLock::new();

const MONITORED_SERVICES: &[(&str, &str)] = &[
    ("HPOmenCap", "HP HSA / OGH"),
    ("HPAppHelperCap", "HP HSA"),
    ("HPDiagsCap", "HP HSA"),
    ("HPNetworkCap", "HP HSA"),
    ("HPSysInfoCap", "HP HSA"),
    ("OmenCommandCenterBackground", "HP OGH"),
    ("OMENInstallMonitor", "HP OGH"),
    ("HpTouchpointAnalyticsService", "HP Telemetry"),
    ("XTU3SERVICE", "Intel XTU"),
    ("hp-charge-limit-rs", "Battery Charge Limit"),
];

/// Returns `true` when `service_name` belongs to HP OGH/HSA or Intel XTU that can override
/// fan speed, thermal profiles, or CPU power limits (R10).
pub fn is_fan_thermal_conflict_service(service_name: &str) -> bool {
    let lower = service_name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "hpomencap"
            | "hpapphelpercap"
            | "hpsysinfocap"
            | "omencommandcenterbackground"
            | "omeninstallmonitor"
            | "xtu3service"
    ) || lower.starts_with("omen")
}

pub fn collect_system_identity() -> Result<SystemIdentity> {
    if let Some(cached) = SYSTEM_IDENTITY_CACHE.get() {
        return Ok(cached.clone());
    }
    let cim = WmiConnection::connect(r"root\CIMV2")?;

    let (manufacturer, model, system_family) = cim
        .query("SELECT Manufacturer, Model, SystemFamily FROM Win32_ComputerSystem")?
        .into_iter()
        .next()
        .map(|o| {
            (
                get_string(&o, "Manufacturer").unwrap_or_default(),
                get_string(&o, "Model").unwrap_or_default(),
                get_string(&o, "SystemFamily").unwrap_or_default(),
            )
        })
        .unwrap_or_default();

    let board_id = cim
        .query("SELECT Product FROM Win32_BaseBoard")?
        .into_iter()
        .next()
        .and_then(|o| get_string(&o, "Product"))
        .unwrap_or_default();

    let bios_version = cim
        .query("SELECT SMBIOSBIOSVersion FROM Win32_BIOS")?
        .into_iter()
        .next()
        .and_then(|o| get_string(&o, "SMBIOSBIOSVersion"))
        .unwrap_or_default();

    let (cpu_name, cpu_manufacturer, cpu_caption, cpu_cores) = cim
        .query("SELECT Name, Manufacturer, Caption, NumberOfCores FROM Win32_Processor")?
        .into_iter()
        .next()
        .map(|o| {
            (
                get_string(&o, "Name")
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default(),
                get_string(&o, "Manufacturer")
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default(),
                get_string(&o, "Caption")
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default(),
                get_u32(&o, "NumberOfCores"),
            )
        })
        .unwrap_or_default();

    let gpu_names = cim
        .query("SELECT Name FROM Win32_VideoController")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|o| get_string(&o, "Name"))
        .collect();

    let os_name = cim
        .query("SELECT Caption, Version FROM Win32_OperatingSystem")
        .unwrap_or_default()
        .into_iter()
        .next()
        .map(|o| {
            let cap = get_string(&o, "Caption").unwrap_or_else(|| "Windows".to_string());
            let ver = get_string(&o, "Version").unwrap_or_default();
            if ver.is_empty() {
                cap
            } else {
                format!("{cap} ({ver})")
            }
        })
        .unwrap_or_else(|| "Windows".to_string());

    let identity = SystemIdentity {
        manufacturer,
        model,
        system_family,
        board_id,
        bios_version,
        cpu_name,
        cpu_manufacturer,
        cpu_caption,
        cpu_cores,
        gpu_names,
        os_name,
    };
    let _ = SYSTEM_IDENTITY_CACHE.set(identity.clone());
    Ok(identity)
}

/// Fast synchronous check (< 0.01 ms) of current process elevation.
pub fn is_process_elevated() -> bool {
    unsafe { IsUserAnAdmin().as_bool() }
}

pub(crate) fn decode_hiberboot_dword(value: u32) -> bool {
    value != 0
}

/// Reads Windows Fast Startup (`HiberbootEnabled`) from HKLM power session settings.
pub fn read_hiberboot_enabled() -> Option<bool> {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_DWORD, REG_VALUE_TYPE,
    };

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    let subkey = HSTRING::from(r"SYSTEM\CurrentControlSet\Control\Session Manager\Power");
    let value_name = HSTRING::from("HiberbootEnabled");
    let mut hkey_raw = HKEY::default();
    let open_rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey_raw,
        )
    };
    if open_rc.is_err() {
        return None;
    }
    let hkey = RegKeyGuard(hkey_raw);

    let mut value_type = REG_VALUE_TYPE::default();
    let mut data = 0u32;
    let mut data_len = std::mem::size_of::<u32>() as u32;
    let query_rc = unsafe {
        RegQueryValueExW(
            hkey.0,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some((&mut data as *mut u32).cast::<u8>()),
            Some(&mut data_len),
        )
    };
    if query_rc.is_err() || value_type != REG_DWORD || data_len < 4 {
        return None;
    }
    Some(decode_hiberboot_dword(data))
}

pub fn collect_security_status() -> SecurityStatus {
    let is_admin = is_process_elevated();
    let mut vbs_status = None;
    let mut hvci_running = false;

    if let Ok(dg) = WmiConnection::connect(r"root\Microsoft\Windows\DeviceGuard") {
        if let Ok(rows) = dg.query(
            "SELECT VirtualizationBasedSecurityStatus, SecurityServicesRunning FROM Win32_DeviceGuard",
        ) {
            if let Some(row) = rows.into_iter().next() {
                vbs_status = get_u32(&row, "VirtualizationBasedSecurityStatus");
                if let Some(services) = get_u32_array(&row, "SecurityServicesRunning") {
                    // 2 = Hypervisor-enforced Code Integrity (Memory Integrity / HVCI)
                    hvci_running = services.contains(&2);
                }
            }
        }
    }

    let pawn_io_installed = crate::pawnio::is_pawnio_driver_installed();
    let hiberboot_enabled = read_hiberboot_enabled();

    let undervolt_note = if hvci_running || vbs_status == Some(2) {
        "VBS / Memory Integrity (HVCI) is active: direct ring-0 MSR undervolting (0x150) is blocked by the Windows hypervisor. WMI/Win32 thermal, fan, boost, and battery limit controls remain available.".to_string()
    } else if pawn_io_installed {
        "VBS/HVCI is inactive and PawnIO is installed: MSR undervolt/TCC/PL controls can be enabled.".to_string()
    } else {
        "VBS/HVCI appears inactive; optional PawnIO driver can be used for direct MSR undervolt/TCC/PL tuning.".to_string()
    };

    SecurityStatus {
        is_admin,
        vbs_status,
        hvci_running,
        pawn_io_installed,
        hiberboot_enabled,
        undervolt_note,
    }
}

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

/// Converts ACPI `MSAcpi_ThermalZoneTemperature` deci-Kelvin values to °C within `15..=115°C`.
pub fn decikelvin_to_celsius(raw: u32) -> Option<f32> {
    let c = (raw as f32 / 10.0) - 273.15;
    (c.is_finite() && (15.0..=115.0).contains(&c)).then_some((c * 10.0).round() / 10.0)
}

/// Enumerates all plausible `root\WMI\MSAcpi_ThermalZoneTemperature` entries for diagnostics & fallback.
pub fn query_acpi_thermal_zones() -> Vec<AcpiThermalZoneEntry> {
    let Ok(wmi) = WmiConnection::connect(r"root\WMI") else {
        return Vec::new();
    };
    let Ok(rows) =
        wmi.query("SELECT InstanceName, CurrentTemperature FROM MSAcpi_ThermalZoneTemperature")
    else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| {
            let raw = get_u32(&row, "CurrentTemperature")?;
            let temp_c = decikelvin_to_celsius(raw)?;
            let instance_name = get_string(&row, "InstanceName").unwrap_or_default();
            Some(AcpiThermalZoneEntry {
                instance_name,
                temp_c,
            })
        })
        .collect()
}

pub fn check_hp_wmi_classes() -> (bool, bool) {
    match WmiConnection::connect(r"root\WMI") {
        Ok(wmi) => (wmi.class_exists("hpqBIntM"), wmi.class_exists("hpqBEvnt")),
        Err(err) => {
            tracing::warn!("Could not connect to root\\WMI to inspect HP classes: {err}");
            (false, false)
        }
    }
}

pub fn scan_conflict_services() -> Vec<ConflictServiceInfo> {
    let Ok(scm_raw) =
        (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return Vec::new();
    };
    let scm = ScHandleGuard(scm_raw);
    let mut found = Vec::new();

    for &(name, category) in MONITORED_SERVICES {
        let svc_w = HSTRING::from(name);
        let Ok(svc_raw) = (unsafe {
            OpenServiceW(
                scm.0,
                PCWSTR(svc_w.as_ptr()),
                SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
            )
        }) else {
            continue;
        };
        let svc = ScHandleGuard(svc_raw);
        let mut st = SERVICE_STATUS::default();
        let status = if unsafe { QueryServiceStatus(svc.0, &mut st) }.is_ok() {
            match st.dwCurrentState {
                s if s == SERVICE_RUNNING => "Running".to_string(),
                s if s == SERVICE_STOPPED => "Stopped".to_string(),
                s if s == SERVICE_START_PENDING => "Start Pending".to_string(),
                s if s == SERVICE_STOP_PENDING => "Stop Pending".to_string(),
                other => format!("State({})", other.0),
            }
        } else {
            "Unknown".to_string()
        };

        let mut needed = 0u32;
        let _ = unsafe { QueryServiceConfigW(svc.0, None, 0, &mut needed) };
        let mut display_name = name.to_string();
        if needed >= std::mem::size_of::<QUERY_SERVICE_CONFIGW>() as u32
            && unsafe { windows::Win32::Foundation::GetLastError() } == ERROR_INSUFFICIENT_BUFFER
        {
            let mut buf = vec![0u8; needed as usize];
            let cfg_ptr = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
            if unsafe { QueryServiceConfigW(svc.0, Some(cfg_ptr), needed, &mut needed) }.is_ok() {
                let disp_pwstr = unsafe { (*cfg_ptr).lpDisplayName };
                if !disp_pwstr.is_null() {
                    if let Ok(s) = unsafe { disp_pwstr.to_string() } {
                        if !s.trim().is_empty() {
                            display_name = s;
                        }
                    }
                }
            }
        }

        found.push(ConflictServiceInfo {
            service_name: name.to_string(),
            display_name,
            status,
            category: category.to_string(),
        });
    }

    found.sort_by(|a, b| a.service_name.cmp(&b.service_name));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_fan_and_thermal_conflict_services() {
        assert!(is_fan_thermal_conflict_service("HPOmenCap"));
        assert!(is_fan_thermal_conflict_service(
            "OmenCommandCenterBackground"
        ));
        assert!(is_fan_thermal_conflict_service("OMENCapSvc"));
        assert!(is_fan_thermal_conflict_service("XTU3SERVICE"));
        assert!(!is_fan_thermal_conflict_service("hp-charge-limit-rs"));
        assert!(!is_fan_thermal_conflict_service(
            "HpTouchpointAnalyticsService"
        ));
    }

    #[test]
    fn decodes_hiberboot_dword() {
        assert!(!decode_hiberboot_dword(0));
        assert!(decode_hiberboot_dword(1));
        assert!(decode_hiberboot_dword(2));
    }

    #[test]
    fn converts_acpi_decikelvin_to_celsius_within_bounds() {
        assert_eq!(decikelvin_to_celsius(3232), Some(50.1));
        assert_eq!(decikelvin_to_celsius(0), None);
        assert_eq!(decikelvin_to_celsius(2732), None); // 0°C rejected
        assert_eq!(decikelvin_to_celsius(4500), None); // 176.9°C rejected
    }
}
