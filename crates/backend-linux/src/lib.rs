//! Linux backend scaffold for Omvix Hub.
//!
//! Planned sysfs / kernel / ACPI mappings:
//! - Thermal profile: `/sys/firmware/acpi/platform_profile` & `/sys/firmware/acpi/platform_profile_choices` (`hp-wmi`)
//! - Fan RPM & PWM: `/sys/class/hwmon/hwmon*/fan*_input`, `pwm1`, `pwm1_enable` (`hp-wmi`)
//! - Battery charge limit: `\_SB.WMID.SBCC` via `/proc/acpi/call` (or kernel charge threshold sysfs where supported)
//! - Keyboard RGB: `/sys/class/leds/hp::kbd_backlight` and `/sys/devices/platform/hp-wmi/rgb_zones/*`
//! - Telemetry: `/sys/class/thermal`, `/sys/class/power_supply/BAT*`, NVML

use chrono::Utc;
use omvix_core::boards::lookup_board;
use omvix_core::{
    DiagnosticReport, DiagnosticsBackend, OmvixError, Result, SecurityStatus, SystemIdentity,
};
use std::fs::File;
use std::io::Read;
use std::path::Path;

const DMI_READ_CAP_BYTES: u64 = 512;
const PROC_STATUS_READ_CAP_BYTES: u64 = 16 * 1024;

#[derive(Debug, Default)]
pub struct LinuxDiagnosticsBackend;

impl LinuxDiagnosticsBackend {
    pub fn new() -> Self {
        Self
    }

    fn is_valid_dmi_field(field: &str) -> bool {
        !field.is_empty()
            && field.len() <= 64
            && field
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    }

    fn read_capped_string(path: &Path, max_bytes: u64) -> Option<String> {
        let file = File::open(path).ok()?;
        let mut buf = Vec::new();
        file.take(max_bytes).read_to_end(&mut buf).ok()?;
        Some(String::from_utf8_lossy(&buf).into_owned())
    }

    fn read_dmi(field: &str) -> String {
        if !Self::is_valid_dmi_field(field) {
            return String::new();
        }
        let path = Path::new("/sys/class/dmi/id").join(field);
        Self::read_capped_string(&path, DMI_READ_CAP_BYTES)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    fn parse_uid_is_root(status_text: &str) -> bool {
        for line in status_text.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                // Fields on Uid line: Real, Effective, Saved, Filesystem.
                let mut fields = rest.split_whitespace();
                let _real = fields.next();
                if let Some(effective) = fields.next() {
                    return effective == "0";
                }
            }
        }
        false
    }

    fn detect_is_admin() -> bool {
        if let Some(content) =
            Self::read_capped_string(Path::new("/proc/self/status"), PROC_STATUS_READ_CAP_BYTES)
        {
            return Self::parse_uid_is_root(&content);
        }
        // Avoid raw libc calls; /proc/self/status fallback returns false if unavailable.
        false
    }
}

impl DiagnosticsBackend for LinuxDiagnosticsBackend {
    fn collect_diagnostics(&self) -> Result<DiagnosticReport> {
        if !cfg!(target_os = "linux") {
            return Err(OmvixError::UnsupportedHardware(
                "LinuxDiagnosticsBackend is only active on Linux hosts".to_string(),
            ));
        }

        let board_id = Self::read_dmi("board_name");
        let matched_board = lookup_board(&board_id);

        let identity = SystemIdentity {
            manufacturer: Self::read_dmi("sys_vendor"),
            model: Self::read_dmi("product_name"),
            system_family: Self::read_dmi("product_family"),
            board_id: board_id.clone(),
            bios_version: Self::read_dmi("bios_version"),
            cpu_name: String::new(),
            cpu_manufacturer: String::new(),
            cpu_caption: String::new(),
            cpu_cores: None,
            gpu_names: Vec::new(),
            os_name: std::env::consts::OS.to_string(),
        };
        let resolved_thermal_scheme = omvix_core::thermal::resolve_scheme_from_identity(
            &board_id,
            &identity.model,
            &identity.system_family,
        );

        let hp_wmi_loaded = Path::new("/sys/devices/platform/hp-wmi").exists();
        let acpi_call_present = Path::new("/proc/acpi/call").exists();
        let is_admin = Self::detect_is_admin();

        Ok(DiagnosticReport {
            generated_at: Utc::now(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            identity,
            matched_board,
            security: SecurityStatus {
                is_admin,
                vbs_status: None,
                hvci_running: false,
                pawn_io_installed: false,
                hiberboot_enabled: None,
                undervolt_note: format!(
                    "Linux scaffold: hp-wmi={hp_wmi_loaded}, acpi_call={acpi_call_present}"
                ),
            },
            wmi_hpqbintm_available: hp_wmi_loaded,
            wmi_hpqbevnt_available: false,
            wmi_error: None,
            conflict_services: Vec::new(),
            probes: Vec::new(),
            capabilities: None,
            acpi_thermal_zones: Vec::new(),
            resolved_thermal_scheme,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn validates_dmi_field_names_strictly() {
        assert!(LinuxDiagnosticsBackend::is_valid_dmi_field("board_name"));
        assert!(LinuxDiagnosticsBackend::is_valid_dmi_field("sys_vendor"));
        assert!(!LinuxDiagnosticsBackend::is_valid_dmi_field(""));
        assert!(!LinuxDiagnosticsBackend::is_valid_dmi_field(
            "../etc/passwd"
        ));
        assert!(!LinuxDiagnosticsBackend::is_valid_dmi_field("board/name"));
        assert!(!LinuxDiagnosticsBackend::is_valid_dmi_field("board\\name"));
        assert!(!LinuxDiagnosticsBackend::is_valid_dmi_field("BOARD_NAME"));
    }

    #[test]
    fn capped_reader_truncates_oversized_files() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("omvix_linux_cap_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let file_path = dir.join("oversized.txt");
        {
            let mut f = File::create(&file_path).unwrap();
            f.write_all(&vec![b'A'; 1024]).unwrap();
        }
        let read_back = LinuxDiagnosticsBackend::read_capped_string(&file_path, DMI_READ_CAP_BYTES)
            .expect("capped read");
        assert_eq!(read_back.len(), DMI_READ_CAP_BYTES as usize);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_uid_is_root_checks_effective_uid() {
        let root_status = "Name:\tomvix-cli\nUid:\t1000\t0\t0\t0\nGid:\t1000\t0\t0\t0\n";
        assert!(LinuxDiagnosticsBackend::parse_uid_is_root(root_status));

        let user_status = "Name:\tomvix-cli\nUid:\t1000\t1000\t1000\t1000\n";
        assert!(!LinuxDiagnosticsBackend::parse_uid_is_root(user_status));
        assert!(!LinuxDiagnosticsBackend::parse_uid_is_root(""));
    }
}
