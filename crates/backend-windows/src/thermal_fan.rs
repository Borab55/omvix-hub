use crate::system_info::collect_system_identity;
use crate::wmi_bios::{describe_wmi_return_code, HpWmiBios, OutputSize};
use omvix_core::boards::preferred_0x1a_payload_format;
use omvix_core::thermal::{
    resolve_scheme_from_identity, smart_manual_wmi_level, thermal_profile_byte,
    DEFAULT_MAX_FAN_LEVEL,
};
use omvix_core::{
    FanMode, OmvixError, PerformanceMode, Result, ThermalFanBackend, ThermalProfilePayloadFormat,
    ThermalProfileScheme,
};
use std::sync::Mutex;

struct ThermalFanState {
    board_id: String,
    scheme: Option<ThermalProfileScheme>,
    working_0x1a_variant: Option<ThermalProfilePayloadFormat>,
    performance_mode: PerformanceMode,
    fan_mode: FanMode,
    manual_speed_pct: u8,
    gpu_manual_speed_pct: u8,
    allow_zero_rpm: bool,
    max_fan_levels: (u8, u8),
    max_fan_levels_loaded: bool,
}

/// Builds ordered HP WMI `0x20008 / 0x1A` payload candidates for maximum cross-board compatibility.
/// `VictusS` / `OmenV1` (`8C99`) always try the verified 4-byte `[0xFF, mode, by_bios, 0x00]` first;
/// classic `Victus` / `OmenV0` (`8A3E`) try the upstream `hp-wmi.c` 2-byte `[0xFF, mode]` first.
pub(crate) fn build_0x1a_payload_attempts(
    preferred: ThermalProfilePayloadFormat,
    mode_byte: u8,
    by_bios: u8,
) -> Vec<(ThermalProfilePayloadFormat, Vec<u8>)> {
    match preferred {
        ThermalProfilePayloadFormat::TwoByte => vec![
            (ThermalProfilePayloadFormat::TwoByte, vec![0xFF, mode_byte]),
            (
                ThermalProfilePayloadFormat::FourByteWithByBios,
                vec![0xFF, mode_byte, 0x00, 0x00],
            ),
            (
                ThermalProfilePayloadFormat::FourByteWithByBios,
                vec![0xFF, mode_byte, by_bios, 0x00],
            ),
        ],
        ThermalProfilePayloadFormat::FourByteWithByBios | ThermalProfilePayloadFormat::Auto => {
            vec![
                (
                    ThermalProfilePayloadFormat::FourByteWithByBios,
                    vec![0xFF, mode_byte, by_bios, 0x00],
                ),
                (ThermalProfilePayloadFormat::TwoByte, vec![0xFF, mode_byte]),
                (
                    ThermalProfilePayloadFormat::FourByteWithByBios,
                    vec![0xFF, mode_byte, 0x00, 0x00],
                ),
            ]
        }
    }
}

fn apply_thermal_profile_0x1a(
    bios: &HpWmiBios,
    board_id: &str,
    scheme: ThermalProfileScheme,
    cached_variant: Option<ThermalProfilePayloadFormat>,
    mode_byte: u8,
    by_bios: u8,
) -> Result<ThermalProfilePayloadFormat> {
    let preferred =
        cached_variant.unwrap_or_else(|| preferred_0x1a_payload_format(board_id, scheme));
    let attempts = build_0x1a_payload_attempts(preferred, mode_byte, by_bios);
    let mut last_err = None;
    for (variant, payload) in attempts {
        match WindowsThermalFanBackend::write_bios_checked(bios, 0x20008, 0x1A, &payload) {
            Ok(()) => {
                if cached_variant != Some(variant) {
                    tracing::debug!(
                        board_id,
                        ?scheme,
                        ?variant,
                        in_len = payload.len(),
                        mode_byte = %format!("0x{mode_byte:02X}"),
                        "Selected working HP WMI 0x1A payload format"
                    );
                }
                return Ok(variant);
            }
            Err(err) => {
                tracing::debug!(
                    board_id,
                    ?scheme,
                    ?variant,
                    in_len = payload.len(),
                    error = %err,
                    "HP WMI 0x1A payload attempt rejected; trying fallback"
                );
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        OmvixError::WmiUnavailable("No HP WMI 0x1A payload attempts configured".to_string())
    }))
}

/// Restores BIOS automatic fan control over a brand-new WMI connection without acquiring any cached
/// WMI slot or `WindowsThermalFanBackend` mutex (safe from panic recovery / watchdog threads).
pub fn restore_fan_auto_fresh_wmi() -> Result<()> {
    let (board_id, scheme) = collect_system_identity()
        .map(|id| {
            let s = resolve_scheme_from_identity(&id.board_id, &id.model, &id.system_family);
            (id.board_id, s)
        })
        .unwrap_or_else(|_| (String::new(), ThermalProfileScheme::VictusS));
    let bios = HpWmiBios::connect()?;
    let clear_max = bios.execute(0x20008, 0x27, &[0x00, 0x00, 0x00, 0x00], OutputSize::Size0)?;
    if clear_max.return_code != 0 {
        return Err(OmvixError::WmiCallFailed {
            command: 0x20008,
            command_type: 0x27,
            return_code: clear_max.return_code,
            message: describe_wmi_return_code(clear_max.return_code),
        });
    }
    let mode_byte = thermal_profile_byte(scheme, PerformanceMode::Balanced);
    if let Err(err) = apply_thermal_profile_0x1a(&bios, &board_id, scheme, None, mode_byte, 0x01) {
        tracing::warn!(
            %board_id,
            ?scheme,
            "Fresh WMI Auto restore cleared Max Fan (0x27=0) but 0x1A failed: {err}"
        );
    }
    Ok(())
}

/// Windows HP WMI BIOS thermal profile and fan controller.
pub struct WindowsThermalFanBackend {
    state: Mutex<ThermalFanState>,
    wmi_op_lock: Mutex<()>,
}

impl Default for WindowsThermalFanBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsThermalFanBackend {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(ThermalFanState {
                board_id: String::new(),
                scheme: None,
                working_0x1a_variant: None,
                performance_mode: PerformanceMode::Balanced,
                fan_mode: FanMode::Auto,
                manual_speed_pct: 50,
                gpu_manual_speed_pct: 50,
                allow_zero_rpm: false,
                max_fan_levels: (DEFAULT_MAX_FAN_LEVEL, DEFAULT_MAX_FAN_LEVEL),
                max_fan_levels_loaded: false,
            }),
            wmi_op_lock: Mutex::new(()),
        }
    }

    /// Sets the fan mode using identical target speeds for CPU and GPU fans.
    pub fn set_fan_mode_with_cool_hint(
        &self,
        mode: FanMode,
        manual_speed_pct: Option<u8>,
        allow_zero_rpm: bool,
    ) -> Result<()> {
        self.set_dual_fan_mode_with_cool_hint(
            mode,
            manual_speed_pct,
            manual_speed_pct,
            allow_zero_rpm,
        )
    }

    /// Sets the fan mode with independent CPU (`0x2E[0]`) and GPU (`0x2E[1]`) fan speed targets
    /// while passing whether current thermal conditions are cool enough for sub-1800 / 0 RPM speeds.
    pub fn set_dual_fan_mode_with_cool_hint(
        &self,
        mode: FanMode,
        cpu_speed_pct: Option<u8>,
        gpu_speed_pct: Option<u8>,
        allow_zero_rpm: bool,
    ) -> Result<()> {
        let _wmi_op = self
            .wmi_op_lock
            .lock()
            .map_err(|_| OmvixError::Config("Thermal WMI operation mutex poisoned".to_string()))?;
        let (board_id, scheme) = self.detect_board_and_scheme();
        let (
            prev_mode,
            perf_mode,
            fallback_cpu,
            fallback_gpu,
            cached_max_levels,
            max_loaded,
            cached_0x1a,
        ) = self
            .state
            .lock()
            .map(|g| {
                (
                    g.fan_mode,
                    g.performance_mode,
                    g.manual_speed_pct,
                    g.gpu_manual_speed_pct,
                    g.max_fan_levels,
                    g.max_fan_levels_loaded,
                    g.working_0x1a_variant,
                )
            })
            .unwrap_or((
                FanMode::Auto,
                PerformanceMode::Balanced,
                50,
                50,
                (DEFAULT_MAX_FAN_LEVEL, DEFAULT_MAX_FAN_LEVEL),
                false,
                None,
            ));
        let eff_cpu = cpu_speed_pct.or(Some(fallback_cpu));
        let eff_gpu = gpu_speed_pct.or(Some(fallback_gpu));

        let (max_levels, loaded_now, used_0x1a) = HpWmiBios::with_cached(|bios| {
            let (max_levels, loaded_now) = if max_loaded {
                (cached_max_levels, true)
            } else {
                Self::query_max_fan_levels(bios)
            };
            let used_0x1a = Self::apply_fan_commands(
                bios,
                mode,
                eff_cpu,
                eff_gpu,
                allow_zero_rpm,
                max_levels,
                &board_id,
                scheme,
                cached_0x1a,
                perf_mode,
            )?;
            Ok((max_levels, loaded_now, used_0x1a))
        })?;

        if let Ok(mut guard) = self.state.lock() {
            guard.fan_mode = mode;
            guard.max_fan_levels = max_levels;
            guard.max_fan_levels_loaded = loaded_now;
            guard.allow_zero_rpm = allow_zero_rpm;
            if let Some(v) = used_0x1a {
                guard.working_0x1a_variant = Some(v);
            }
            if let Some(pct) = cpu_speed_pct {
                guard.manual_speed_pct = pct.clamp(0, 100);
            }
            if let Some(pct) = gpu_speed_pct {
                guard.gpu_manual_speed_pct = pct.clamp(0, 100);
            }
        }
        if prev_mode == FanMode::CustomCurve && mode == FanMode::CustomCurve {
            tracing::debug!(
                ?mode,
                ?cpu_speed_pct,
                ?gpu_speed_pct,
                allow_zero_rpm,
                ?max_levels,
                "Applied custom curve fan step"
            );
        } else {
            tracing::info!(
                ?prev_mode,
                ?mode,
                ?cpu_speed_pct,
                ?gpu_speed_pct,
                allow_zero_rpm,
                ?max_levels,
                "Applied fan mode"
            );
        }
        Ok(())
    }

    /// Refreshes the HP BIOS 120-second user-defined fan state timer with the latest cool hint.
    pub fn keep_alive_tick_with_cool_hint(&self, allow_zero_rpm: bool) -> Result<()> {
        let _wmi_op = self
            .wmi_op_lock
            .lock()
            .map_err(|_| OmvixError::Config("Thermal WMI operation mutex poisoned".to_string()))?;
        let (board_id, scheme) = self.detect_board_and_scheme();
        let (fan_mode, manual_speed_pct, gpu_manual_speed_pct, max_levels, perf_mode, cached_0x1a) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| OmvixError::Config("Thermal mutex poisoned".to_string()))?;
            guard.allow_zero_rpm = allow_zero_rpm;
            (
                guard.fan_mode,
                guard.manual_speed_pct,
                guard.gpu_manual_speed_pct,
                guard.max_fan_levels,
                guard.performance_mode,
                guard.working_0x1a_variant,
            )
        };

        if matches!(
            fan_mode,
            FanMode::Manual | FanMode::CustomCurve | FanMode::Max
        ) {
            HpWmiBios::with_cached(|bios| {
                let _ = Self::apply_fan_commands(
                    bios,
                    fan_mode,
                    Some(manual_speed_pct),
                    Some(gpu_manual_speed_pct),
                    allow_zero_rpm,
                    max_levels,
                    &board_id,
                    scheme,
                    cached_0x1a,
                    perf_mode,
                )?;
                Ok(())
            })?;
            tracing::debug!(
                ?fan_mode,
                manual_speed_pct,
                gpu_manual_speed_pct,
                allow_zero_rpm,
                "Executed BIOS fan keep-alive tick"
            );
        }
        Ok(())
    }

    fn detect_board_and_scheme(&self) -> (String, ThermalProfileScheme) {
        if let Ok(guard) = self.state.lock() {
            if let Some(s) = guard.scheme {
                return (guard.board_id.clone(), s);
            }
        }
        let (board_id, detected) = collect_system_identity()
            .map(|id| {
                let s = resolve_scheme_from_identity(&id.board_id, &id.model, &id.system_family);
                (id.board_id, s)
            })
            .unwrap_or_else(|_| (String::new(), ThermalProfileScheme::VictusS));
        if let Ok(mut guard) = self.state.lock() {
            guard.board_id = board_id.clone();
            guard.scheme = Some(detected);
        }
        (board_id, detected)
    }

    fn query_max_fan_levels(bios: &HpWmiBios) -> ((u8, u8), bool) {
        if let Ok(resp) = bios.execute(0x20008, 0x2F, &[0u8; 4], OutputSize::Size128) {
            if resp.return_code == 0 {
                let parsed = HpWmiBios::parse_max_fan_levels_from_table(&resp.data);
                let f1 = parsed.first().copied().unwrap_or(DEFAULT_MAX_FAN_LEVEL);
                let f2 = parsed.get(1).copied().unwrap_or(f1);
                return ((f1, f2), !parsed.is_empty());
            }
        }
        ((DEFAULT_MAX_FAN_LEVEL, DEFAULT_MAX_FAN_LEVEL), false)
    }

    fn write_bios_checked(
        bios: &HpWmiBios,
        command: u32,
        command_type: u32,
        payload: &[u8],
    ) -> Result<()> {
        let resp = bios.execute(command, command_type, payload, OutputSize::Size0)?;
        if resp.return_code == 0 {
            Ok(())
        } else {
            Err(OmvixError::WmiCallFailed {
                command,
                command_type,
                return_code: resp.return_code,
                message: describe_wmi_return_code(resp.return_code),
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_fan_commands(
        bios: &HpWmiBios,
        mode: FanMode,
        cpu_speed_pct: Option<u8>,
        gpu_speed_pct: Option<u8>,
        allow_zero_rpm: bool,
        max_levels: (u8, u8),
        board_id: &str,
        scheme: ThermalProfileScheme,
        cached_0x1a: Option<ThermalProfilePayloadFormat>,
        performance_mode: PerformanceMode,
    ) -> Result<Option<ThermalProfilePayloadFormat>> {
        match mode {
            FanMode::Auto => {
                // CRITICAL: NEVER write `0x2E [0, 0]` for Auto mode! On Victus 8C99 / OMEN firmware,
                // level 0 means "fans OFF (0 RPM)" until user-defined state expires (~120s).
                // Clear Max Fan (0x27 [0]) first, then re-apply 0x1A to hand fan control back to BIOS.
                Self::write_bios_checked(bios, 0x20008, 0x27, &[0x00, 0x00, 0x00, 0x00])?;
                let mode_byte = thermal_profile_byte(scheme, performance_mode);
                match apply_thermal_profile_0x1a(
                    bios,
                    board_id,
                    scheme,
                    cached_0x1a,
                    mode_byte,
                    0x01,
                ) {
                    Ok(used) => Ok(Some(used)),
                    Err(err) => {
                        tracing::warn!(
                            board_id,
                            ?scheme,
                            ?performance_mode,
                            "0x1A BIOS Auto handoff failed after clearing Max Fan (0x27=0); continuing in Auto mode: {err}"
                        );
                        Ok(None)
                    }
                }
            }
            FanMode::Max => {
                let _ = bios.execute(0x20008, 0x10, &[0u8; 4], OutputSize::Size4);
                Self::write_bios_checked(bios, 0x20008, 0x27, &[0x01, 0x00, 0x00, 0x00])?;
                Ok(None)
            }
            FanMode::Manual | FanMode::CustomCurve => {
                let cpu_pct = cpu_speed_pct.unwrap_or(50);
                let gpu_pct = gpu_speed_pct.unwrap_or(cpu_pct);
                let l1 = smart_manual_wmi_level(cpu_pct, max_levels.0, allow_zero_rpm);
                let l2 = smart_manual_wmi_level(gpu_pct, max_levels.1, allow_zero_rpm);
                let _ = bios.execute(0x20008, 0x10, &[0u8; 4], OutputSize::Size4);
                Self::write_bios_checked(bios, 0x20008, 0x27, &[0x00, 0x00, 0x00, 0x00])?;
                Self::write_bios_checked(bios, 0x20008, 0x2E, &[l1, l2, 0x00, 0x00])?;
                Ok(None)
            }
        }
    }
}

impl ThermalFanBackend for WindowsThermalFanBackend {
    fn set_performance_mode(&self, mode: PerformanceMode) -> Result<()> {
        let _wmi_op = self
            .wmi_op_lock
            .lock()
            .map_err(|_| OmvixError::Config("Thermal WMI operation mutex poisoned".to_string()))?;
        let (board_id, scheme) = self.detect_board_and_scheme();
        let mode_byte = thermal_profile_byte(scheme, mode);
        let (fan_mode, cached_0x1a) = self
            .state
            .lock()
            .map(|g| (g.fan_mode, g.working_0x1a_variant))
            .unwrap_or((FanMode::Auto, None));
        let by_bios = if fan_mode == FanMode::Auto {
            0x01
        } else {
            0x00
        };

        let used_variant = HpWmiBios::with_cached(|bios| {
            apply_thermal_profile_0x1a(bios, &board_id, scheme, cached_0x1a, mode_byte, by_bios)
        })?;

        if let Ok(mut guard) = self.state.lock() {
            guard.performance_mode = mode;
            guard.working_0x1a_variant = Some(used_variant);
        }
        tracing::info!(
            ?mode,
            ?scheme,
            ?used_variant,
            by_bios,
            byte = %format!("0x{mode_byte:02X}"),
            "Applied performance mode"
        );
        Ok(())
    }

    fn get_performance_mode(&self) -> Result<PerformanceMode> {
        let guard = self
            .state
            .lock()
            .map_err(|_| OmvixError::Config("Thermal mutex poisoned".to_string()))?;
        Ok(guard.performance_mode)
    }

    fn set_fan_mode(&self, mode: FanMode, manual_speed_pct: Option<u8>) -> Result<()> {
        self.set_fan_mode_with_cool_hint(mode, manual_speed_pct, false)
    }

    fn keep_alive_tick(&self) -> Result<()> {
        let allow_zero = self.state.lock().map(|g| g.allow_zero_rpm).unwrap_or(false);
        self.keep_alive_tick_with_cool_hint(allow_zero)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_0x1a_payload_attempts_for_victus_and_victus_s() {
        let v_attempts = build_0x1a_payload_attempts(ThermalProfilePayloadFormat::TwoByte, 0x03, 1);
        assert_eq!(v_attempts[0].0, ThermalProfilePayloadFormat::TwoByte);
        assert_eq!(v_attempts[0].1, vec![0xFF, 0x03]);
        assert_eq!(v_attempts[1].1, vec![0xFF, 0x03, 0x00, 0x00]);
        assert_eq!(v_attempts[2].1, vec![0xFF, 0x03, 0x01, 0x00]);

        let vs_attempts = build_0x1a_payload_attempts(
            ThermalProfilePayloadFormat::FourByteWithByBios,
            0x30,
            0x01,
        );
        assert_eq!(
            vs_attempts[0].0,
            ThermalProfilePayloadFormat::FourByteWithByBios
        );
        assert_eq!(vs_attempts[0].1, vec![0xFF, 0x30, 0x01, 0x00]);
        assert_eq!(vs_attempts[1].1, vec![0xFF, 0x30]);
    }
}
