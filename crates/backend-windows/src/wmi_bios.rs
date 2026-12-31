use crate::wmi_com::{
    get_method_in_params, get_object, get_string, get_u32, get_u8_array, invalidate_root_wmi_cache,
    put_variant, set_root_wmi_cache_enabled, variant_from_u32, variant_from_u8_array,
    WmiConnection,
};
use omvix_core::thermal::DEFAULT_MAX_FAN_LEVEL;
use omvix_core::{OmvixError, Result, WmiProbeEntry};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::core::{IUnknown, Interface, BSTR, VARIANT};
use windows::Win32::System::Wmi::IWbemClassObject;

const SIGN_SECU: [u8; 4] = [0x53, 0x45, 0x43, 0x55]; // "SECU"
static LOGGED_CONNECT: AtomicBool = AtomicBool::new(false);

thread_local! {
    static BIOS_CACHE_DEPTH: Cell<usize> = const { Cell::new(0) };
    static BIOS_CACHE: RefCell<Option<HpWmiBios>> = const { RefCell::new(None) };
}

/// Keeps a thread-local persistent `HpWmiBios` + `root\WMI` connection alive for worker loops,
/// dropping all COM objects cleanly before the thread exits.
pub struct ThreadWmiSessionGuard;

impl Drop for ThreadWmiSessionGuard {
    fn drop(&mut self) {
        let next_depth = BIOS_CACHE_DEPTH.with(|c| {
            let next = c.get().saturating_sub(1);
            c.set(next);
            next
        });
        if next_depth == 0 {
            BIOS_CACHE.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() {
                    *slot = None;
                }
            });
        }
        set_root_wmi_cache_enabled(false);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputSize {
    Size0,
    Size4,
    Size128,
    Size1024,
    Size4096,
}

impl OutputSize {
    pub fn method_name(self) -> &'static str {
        match self {
            Self::Size0 => "hpqBIOSInt0",
            Self::Size4 => "hpqBIOSInt4",
            Self::Size128 => "hpqBIOSInt128",
            Self::Size1024 => "hpqBIOSInt1024",
            Self::Size4096 => "hpqBIOSInt4096",
        }
    }

    pub fn byte_len(self) -> u32 {
        match self {
            Self::Size0 => 0,
            Self::Size4 => 4,
            Self::Size128 => 128,
            Self::Size1024 => 1024,
            Self::Size4096 => 4096,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WmiBiosResponse {
    pub return_code: u32,
    pub data: Vec<u8>,
    pub elapsed_ms: u64,
}

/// Native Windows COM/WMI client for HP's `root\WMI\hpqBIntM` BIOS mailbox.
/// Field order matters: COM class objects MUST drop before `conn` uninitializes COM.
pub struct HpWmiBios {
    hpq_bintm_class: IWbemClassObject,
    hpq_bdata_in_class: IWbemClassObject,
    conn: WmiConnection,
    instance_relpath_bstr: BSTR,
}

impl HpWmiBios {
    /// Enables persistent per-thread WMI BIOS & `root\WMI` session caching until the guard drops.
    pub fn enable_thread_cache() -> ThreadWmiSessionGuard {
        BIOS_CACHE_DEPTH.with(|c| c.set(c.get().saturating_add(1)));
        set_root_wmi_cache_enabled(true);
        ThreadWmiSessionGuard
    }

    /// Drops the current thread's cached `HpWmiBios` and `root\WMI` COM proxies so the next call
    /// establishes fresh sessions (e.g. after S4 Hibernate / Resume or transient WMI errors).
    pub fn invalidate_thread_cache() {
        BIOS_CACHE.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = None;
            }
        });
        invalidate_root_wmi_cache();
    }

    /// Runs `f` against the thread's cached `HpWmiBios` session when caching is active,
    /// or connects once for ad-hoc callers. Automatically reconnects and retries once if a
    /// pre-existing cached session fails with `WmiUnavailable`.
    pub fn with_cached<T>(mut f: impl FnMut(&Self) -> Result<T>) -> Result<T> {
        let enabled = BIOS_CACHE_DEPTH.with(|c| c.get() > 0);
        if !enabled {
            let bios = Self::connect()?;
            return f(&bios);
        }

        BIOS_CACHE.with(|cell| {
            let Ok(mut slot) = cell.try_borrow_mut() else {
                let bios = Self::connect()?;
                return f(&bios);
            };
            let had_cached = slot.is_some();
            if slot.is_none() {
                *slot = Some(Self::connect()?);
            }
            let res = f(slot.as_ref().expect("HpWmiBios session populated"));
            if matches!(&res, Err(OmvixError::WmiUnavailable(_))) {
                *slot = None;
                if had_cached {
                    tracing::debug!(
                        "Cached HpWmiBios session failed; reconnecting and retrying once"
                    );
                    let fresh = Self::connect()?;
                    *slot = Some(fresh);
                    let retry_res = f(slot.as_ref().expect("HpWmiBios session reconnected"));
                    if matches!(&retry_res, Err(OmvixError::WmiUnavailable(_))) {
                        *slot = None;
                    }
                    return retry_res;
                }
            }
            res
        })
    }

    pub fn connect() -> Result<Self> {
        let conn = WmiConnection::connect(r"root\WMI")?;
        let instances = conn.query("SELECT * FROM hpqBIntM")?;
        let first = instances.into_iter().next().ok_or_else(|| {
            OmvixError::WmiUnavailable("No instances returned for root\\WMI\\hpqBIntM".to_string())
        })?;

        let instance_relpath = get_string(&first, "__RELPATH").unwrap_or_else(|| {
            let inst_name = get_string(&first, "InstanceName").unwrap_or_default();
            let escaped = inst_name.replace('\\', "\\\\").replace('"', "\\\"");
            format!("hpqBIntM.InstanceName=\"{escaped}\"")
        });

        let hpq_bintm_class = conn.get_object("hpqBIntM")?;
        let hpq_bdata_in_class = conn.get_object("hpqBDataIn")?;

        if !LOGGED_CONNECT.swap(true, Ordering::Relaxed) {
            tracing::info!(
                instance_relpath = %instance_relpath,
                "Connected to HP WMI BIOS mailbox (hpqBIntM)"
            );
        } else {
            tracing::debug!(
                instance_relpath = %instance_relpath,
                "Reconnected to HP WMI BIOS mailbox (hpqBIntM)"
            );
        }

        let instance_relpath_bstr = BSTR::from(instance_relpath.as_str());
        Ok(Self {
            hpq_bintm_class,
            hpq_bdata_in_class,
            conn,
            instance_relpath_bstr,
        })
    }

    /// Parses maximum step levels per fan from `FanTableGet` (`0x20008, 0x2F`, 128B) payload.
    ///
    /// On Victus-S (`8C99`, BIOS `F.19`), byte 0 is fan count (`0x02`), byte 1 is entry count
    /// (`0x2A` = 42), and entries start at offset 5 as `(fan1_level, fan2_level, temp_c)` triplets.
    pub fn parse_max_fan_levels_from_table(table: &[u8]) -> Vec<u8> {
        let fan_count = table.first().copied().unwrap_or(2).clamp(1, 4) as usize;
        if fan_count == 2 && table.len() >= 8 {
            let mut max1 = 0u8;
            let mut max2 = 0u8;
            let entry_count = table[1] as usize;
            let max_chunks = if (1..=41).contains(&entry_count) {
                entry_count
            } else {
                41
            };
            for chunk in table[5..].as_chunks::<3>().0.iter().take(max_chunks) {
                if chunk[0] == 0 && chunk[1] == 0 {
                    break;
                }
                if (10..=100).contains(&chunk[0]) {
                    max1 = max1.max(chunk[0]);
                }
                if (10..=100).contains(&chunk[1]) {
                    max2 = max2.max(chunk[1]);
                }
            }
            if max1 >= 20 && max2 >= 20 {
                return vec![max1, max2];
            }
        }
        vec![DEFAULT_MAX_FAN_LEVEL; fan_count]
    }

    pub fn execute(
        &self,
        command: u32,
        command_type: u32,
        input_data: &[u8],
        out_size: OutputSize,
    ) -> Result<WmiBiosResponse> {
        let start = Instant::now();
        let payload: &[u8] = if input_data.is_empty() {
            &[0u8; 4]
        } else {
            input_data
        };

        let data_in = unsafe {
            self.hpq_bdata_in_class.SpawnInstance(0).map_err(|e| {
                OmvixError::WmiUnavailable(format!("Failed to spawn hpqBDataIn: {e}"))
            })?
        };

        put_variant(&data_in, "Sign", &variant_from_u8_array(&SIGN_SECU)?)?;
        put_variant(&data_in, "Command", &variant_from_u32(command))?;
        put_variant(&data_in, "CommandType", &variant_from_u32(command_type))?;
        put_variant(&data_in, "Size", &variant_from_u32(payload.len() as u32))?;
        put_variant(&data_in, "hpqBData", &variant_from_u8_array(payload)?)?;

        let method_name = out_size.method_name();
        let in_params = get_method_in_params(&self.hpq_bintm_class, method_name)?;
        let data_in_unk: IUnknown = data_in.cast().map_err(|e| {
            OmvixError::WmiUnavailable(format!("Cast hpqBDataIn to IUnknown failed: {e}"))
        })?;
        put_variant(&in_params, "InData", &VARIANT::from(data_in_unk))?;

        let out_params = self
            .conn
            .exec_method_bstr(&self.instance_relpath_bstr, method_name, Some(&in_params))
            .map_err(|err| {
                OmvixError::WmiUnavailable(format!(
                    "HP WMI cmd=0x{command:X} type=0x{command_type:X} in_len={} out={method_name} failed: {err}",
                    payload.len()
                ))
            })?
            .ok_or_else(|| {
                OmvixError::WmiUnavailable(format!(
                    "HP WMI cmd=0x{command:X} type=0x{command_type:X} in_len={} out={method_name} returned no OutParams",
                    payload.len()
                ))
            })?;

        let out_data = get_object(&out_params, "OutData").ok_or_else(|| {
            OmvixError::WmiUnavailable(format!(
                "HP WMI cmd=0x{command:X} type=0x{command_type:X} in_len={} out={method_name} OutParams missing OutData",
                payload.len()
            ))
        })?;

        let return_code = get_u32(&out_data, "rwReturnCode").ok_or_else(|| {
            OmvixError::WmiUnavailable(format!(
                "HP WMI cmd=0x{command:X} type=0x{command_type:X} in_len={} out={method_name} OutData missing rwReturnCode",
                payload.len()
            ))
        })?;
        let data = get_u8_array(&out_data, "Data").unwrap_or_default();
        let elapsed_ms = start.elapsed().as_millis() as u64;

        if tracing::enabled!(tracing::Level::DEBUG) {
            let preview = format_hex_preview(&data, 32);
            tracing::debug!(
                cmd = %format!("0x{command:X}"),
                cmd_type = %format!("0x{command_type:X}"),
                in_len = payload.len(),
                method = method_name,
                rc = return_code,
                elapsed_ms,
                data_preview = %preview,
                "HP WMI BIOS call completed"
            );
        }

        Ok(WmiBiosResponse {
            return_code,
            data,
            elapsed_ms,
        })
    }

    /// Runs a strictly read-only WMI probe suite across known OMEN/Victus endpoints.
    /// Individual unsupported commands (`rc != 0`) are recorded cleanly without aborting.
    pub fn probe_all_readonly(&self) -> Vec<WmiProbeEntry> {
        let probes: &[(&str, u32, u32, OutputSize)] = &[
            ("SystemDesignData", 0x20008, 0x28, OutputSize::Size128),
            ("FanTypeGet", 0x20008, 0x2C, OutputSize::Size128),
            ("FanLevelGet", 0x20008, 0x2D, OutputSize::Size128),
            ("FanTableGet", 0x20008, 0x2F, OutputSize::Size128),
            ("FanMaxGet", 0x20008, 0x26, OutputSize::Size4),
            ("GpuModeGet_New", 0x20008, 0x52, OutputSize::Size4),
            ("GpuModeGet_Legacy", 0x20008, 0x21, OutputSize::Size4),
            ("GpuPowerGet", 0x20008, 0x22, OutputSize::Size4),
            ("ChassisTempGet_23", 0x20008, 0x23, OutputSize::Size4),
            ("ThermalTempGet_01", 0x20008, 0x01, OutputSize::Size4),
            ("ThermalProfileGet_0B", 0x20008, 0x0B, OutputSize::Size4),
            ("KeyboardType", 0x20009, 0x01, OutputSize::Size4),
            ("KeyboardColorTable", 0x20009, 0x02, OutputSize::Size128),
            ("KeyboardBacklightGet", 0x20009, 0x04, OutputSize::Size4),
            (
                "BatteryChargeControlGet_Std",
                0x00001,
                0x2B,
                OutputSize::Size4,
            ),
            (
                "BatteryChargeControlGet_GM",
                0x20008,
                0x2B,
                OutputSize::Size4,
            ),
        ];

        let zero_in = [0u8; 4];
        probes
            .iter()
            .map(|&(name, cmd, cmd_type, out_size)| {
                let t0 = Instant::now();
                match self.execute(cmd, cmd_type, &zero_in, out_size) {
                    Ok(resp) => WmiProbeEntry {
                        name: name.to_string(),
                        command: cmd,
                        command_type: cmd_type,
                        output_size: out_size.byte_len(),
                        success: resp.return_code == 0,
                        return_code: Some(resp.return_code),
                        data_hex: format_hex(&resp.data),
                        error: if resp.return_code == 0 {
                            None
                        } else {
                            Some(describe_wmi_return_code(resp.return_code))
                        },
                        elapsed_ms: resp.elapsed_ms,
                    },
                    Err(err) => WmiProbeEntry {
                        name: name.to_string(),
                        command: cmd,
                        command_type: cmd_type,
                        output_size: out_size.byte_len(),
                        success: false,
                        return_code: None,
                        data_hex: String::new(),
                        error: Some(err.to_string()),
                        elapsed_ms: t0.elapsed().as_millis() as u64,
                    },
                }
            })
            .collect()
    }
}

fn parse_hex_bytes(data_hex: &str) -> Vec<u8> {
    data_hex
        .split_whitespace()
        .filter_map(|h| u8::from_str_radix(h, 16).ok())
        .collect()
}

/// Derives structured [`omvix_core::HardwareCapabilities`] from read-only WMI probes.
pub fn build_capabilities_from_probes(
    probes: &[WmiProbeEntry],
) -> omvix_core::HardwareCapabilities {
    let mut caps = omvix_core::HardwareCapabilities::default();
    for p in probes {
        let bytes = if p.success {
            parse_hex_bytes(&p.data_hex)
        } else {
            Vec::new()
        };
        match (p.command, p.command_type) {
            (0x20008, 0x28) if p.success => {
                let (b0, tpv) = omvix_core::boards::decode_system_design_data(&bytes);
                caps.system_design_byte0 = b0;
                caps.thermal_policy_version = tpv;
            }
            (0x20008, 0x2C) if p.success => {
                if let Some(&b0) = bytes.first() {
                    caps.fan_types = omvix_core::boards::decode_fan_type_byte(b0);
                }
            }
            (0x20008, 0x2F) if p.success && !bytes.is_empty() => {
                caps.fan_count = Some((bytes[0] as usize).clamp(1, 4));
                caps.fan_max_levels = HpWmiBios::parse_max_fan_levels_from_table(&bytes);
            }
            (0x20008, 0x52) => {
                if p.success {
                    caps.mux_supported = Some(true);
                } else if p.return_code == Some(3) {
                    caps.mux_supported = Some(false);
                }
            }
            (0x20008, 0x23) if p.success => {
                caps.chassis_sensor_0x23_valid =
                    bytes.first().copied().map(|t| (15..=115).contains(&t));
            }
            (0x00001, 0x2B) => {
                caps.battery_0x2b_supported = Some(p.success);
            }
            (0x20009, 0x01) if p.success => {
                caps.keyboard_type_raw = bytes.first().copied();
            }
            _ => {}
        }
    }
    caps
}

pub fn describe_wmi_return_code(rc: u32) -> String {
    match rc {
        0 => "OK".to_string(),
        2 => "Wrong signature (0x02)".to_string(),
        3 => "Unknown / unsupported command (0x03)".to_string(),
        4 => "Unsupported command or invalid state (0x04)".to_string(),
        5 => "Invalid parameters / buffer size (0x05)".to_string(),
        other => format!("BIOS return code {other} (0x{other:X})"),
    }
}

pub fn format_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02X}");
    }
    out
}

fn format_hex_preview(bytes: &[u8], limit: usize) -> String {
    if bytes.len() <= limit {
        format_hex(bytes)
    } else {
        format!(
            "{} ... ({} bytes)",
            format_hex(&bytes[..limit]),
            bytes.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_8c99_fan_table_max_levels() {
        let hex = "02 2A 00 00 0F 12 15 19 13 16 1A 14 17 1A 15 18 1B 16 19 1C 17 1A 1E 18 1B 1F 19 1C 20 1A 1D 21 1B 1E 22 1C 1F 23 1D 20 24 1E 21 24 1F 22 25 20 23 26 21 24 27 22 25 28 23 26 29 24 27 29 25 28 29 26 29 29 27 2A 2A 28 2B 2C 29 2C 2D 2A 2D 2E 2B 2E 2E 2C 2F 2F 2D 30 2F 2E 31 30 2F 32 31 30 33 31 31 34 31 32 35 32 33 36 33 34 37 33 35 38 33 36 39 33 37 3A 33 38 3B 33 39 3C 33 3A 3D 34";
        let bytes: Vec<u8> = hex
            .split_whitespace()
            .map(|h| u8::from_str_radix(h, 16).unwrap())
            .collect();
        assert_eq!(bytes.len(), 128);
        assert_eq!(
            HpWmiBios::parse_max_fan_levels_from_table(&bytes),
            vec![0x3A, 0x3D]
        );
    }

    #[test]
    fn builds_capabilities_from_8a3e_probe_snapshot() {
        let mk =
            |name: &str, cmd: u32, ty: u32, ok: bool, rc: Option<u32>, hex: &str| WmiProbeEntry {
                name: name.to_string(),
                command: cmd,
                command_type: ty,
                output_size: 4,
                success: ok,
                return_code: rc,
                data_hex: hex.to_string(),
                error: None,
                elapsed_ms: 10,
            };
        let probes = vec![
            mk("SystemDesignData", 0x20008, 0x28, true, Some(0), "96 00 00 00"),
            mk("FanTypeGet", 0x20008, 0x2C, true, Some(0), "21 00 00 00"),
            mk(
                "FanTableGet",
                0x20008,
                0x2F,
                true,
                Some(0),
                "02 0E 17 00 19 18 16 1A 19 17 1C 1B 19 1E 1D 1A 20 1F 1D 22 21 1E 24 24 22 26 27 25 28 2A 28 2A 2E 2C 2C 31 2E 2E 36 33 30 3A 37 32",
            ),
            mk("GpuModeGet_New", 0x20008, 0x52, false, Some(3), "00 00 00 00"),
            mk("ChassisTempGet_23", 0x20008, 0x23, true, Some(0), "00 00 00 00"),
            mk("KeyboardType", 0x20009, 0x01, true, Some(0), "06 32 00 00"),
            mk("BatteryChargeControlGet_Std", 0x00001, 0x2B, true, Some(0), "02 FF 01 00"),
        ];
        let caps = build_capabilities_from_probes(&probes);
        assert_eq!(caps.system_design_byte0, Some(0x96));
        assert_eq!(caps.thermal_policy_version, Some(0x00));
        assert_eq!(caps.fan_types, vec!["CPU", "GPU"]);
        assert_eq!(caps.fan_count, Some(2));
        assert_eq!(caps.fan_max_levels, vec![0x3A, 0x37]);
        assert_eq!(caps.mux_supported, Some(false));
        assert_eq!(caps.chassis_sensor_0x23_valid, Some(false));
        assert_eq!(caps.keyboard_type_raw, Some(0x06));
        assert_eq!(caps.battery_0x2b_supported, Some(true));
    }
}
