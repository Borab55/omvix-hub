use crate::boards::lookup_board;
use crate::models::{
    FanCurve, FanMode, PerformanceMode, ThermalProfileScheme, FAN_CURVE_SAFETY_FLOOR_SPEED_PCT,
    FAN_CURVE_SAFETY_FLOOR_TEMP_C,
};

/// Default maximum WMI fan level step when firmware `FanMaxGet` (0x26) is unavailable.
pub const DEFAULT_MAX_FAN_LEVEL: u8 = 55;

/// Minimum safe non-zero WMI fan level (~1800 RPM) enforced when temperatures are elevated.
pub const MIN_SAFE_FAN_LEVEL: u8 = 18;

/// Minimum fan RPM expected under warm load before the thermal guard overrides to Max Fan.
pub const MIN_GUARD_FAN_RPM: u32 = 1800;

/// Seconds without any temperature sensor before forcing BIOS `Auto` fan fallback (R1).
pub const DEFAULT_SENSOR_LOSS_TIMEOUT_SECS: u64 = 6;

/// Configurable thermal guard bounds (R7).
pub const MIN_GUARD_CPU_TEMP_C: u8 = 90;
pub const MAX_GUARD_CPU_TEMP_C: u8 = 98;
pub const DEFAULT_GUARD_CPU_TEMP_C: u8 = 95;
pub const MIN_GUARD_GPU_TEMP_C: u8 = 80;
pub const MAX_GUARD_GPU_TEMP_C: u8 = 92;
pub const DEFAULT_GUARD_GPU_TEMP_C: u8 = 87;
pub const MIN_GUARD_CHASSIS_TEMP_C: u8 = 50;
pub const MAX_GUARD_CHASSIS_TEMP_C: u8 = 65;
pub const DEFAULT_GUARD_CHASSIS_TEMP_C: u8 = 56;
pub const MIN_GUARD_SUSTAIN_SECS: u8 = 10;
pub const MAX_GUARD_SUSTAIN_SECS: u8 = 30;
pub const DEFAULT_GUARD_SUSTAIN_SECS: u8 = 10;
pub const MIN_GUARD_RELEASE_HYSTERESIS_C: u8 = 4;
pub const MAX_GUARD_RELEASE_HYSTERESIS_C: u8 = 15;
pub const DEFAULT_GUARD_RELEASE_HYSTERESIS_C: u8 = 8;

/// Stalled-fan floor in BIOS `Auto` mode (allows quiet ~1300-1700 RPM operation without false trips).
pub const AUTO_MODE_STALLED_FAN_RPM: u32 = 1200;

/// Emergency Max Fan retry & RPM verification constants (R3).
pub const GUARD_MAX_RETRIES: u8 = 3;
pub const GUARD_RETRY_INTERVAL_SECS: f64 = 2.0;
pub const GUARD_RPM_VERIFY_DELAY_SECS: f64 = 4.0;

/// Maps an abstract `PerformanceMode` and board `ThermalProfileScheme` to the HP BIOS WMI byte.
/// Aligned with upstream Linux `hp-wmi.c`:
/// - `VictusS` / `OmenV1`: `Quiet=0x50`, `Balanced=0x30`, `Performance=0x31`
/// - `Victus`: `Balanced=0x00`, `Performance=0x01`, `Quiet=0x03`
/// - `OmenV0` / `Unknown`: `Balanced=0x00`, `Performance=0x01`, `Quiet=0x02`
pub fn thermal_profile_byte(scheme: ThermalProfileScheme, mode: PerformanceMode) -> u8 {
    match scheme {
        ThermalProfileScheme::VictusS | ThermalProfileScheme::OmenV1 => match mode {
            PerformanceMode::Quiet => 0x50,
            PerformanceMode::Balanced => 0x30,
            PerformanceMode::Performance => 0x31,
        },
        ThermalProfileScheme::Victus => match mode {
            PerformanceMode::Balanced => 0x00,
            PerformanceMode::Performance => 0x01,
            PerformanceMode::Quiet => 0x03,
        },
        ThermalProfileScheme::OmenV0 | ThermalProfileScheme::Unknown => match mode {
            PerformanceMode::Balanced => 0x00,
            PerformanceMode::Performance => 0x01,
            PerformanceMode::Quiet => 0x02,
        },
    }
}

/// Converts a 0..=100 percentage into a WMI fan level step (0..=max_level).
pub fn fan_percent_to_wmi_level(speed_pct: u8, max_level: u8) -> u8 {
    let pct = speed_pct.clamp(0, 100) as f32;
    let max_l = max_level.max(1) as f32;
    ((pct / 100.0) * max_l).round().clamp(0.0, max_l) as u8
}

/// Converts a 0..=100 percentage into a safe non-zero WMI fan level (`MIN_SAFE_FAN_LEVEL..=max_level`).
///
/// HP Victus/OMEN firmware treats level `0x00` in `0x2E` as **fan OFF (0 RPM)** rather than BIOS Auto.
pub fn safe_manual_wmi_level(speed_pct: u8, max_level: u8) -> u8 {
    let max_l = max_level.max(1);
    fan_percent_to_wmi_level(speed_pct, max_l).max(MIN_SAFE_FAN_LEVEL.min(max_l))
}

/// Returns `true` when at least one thermal sensor is available and all present sensors are cool
/// enough to safely allow 0 RPM / sub-1800 RPM silent fan curves (`CPU < 65°C`, `GPU < 60°C`, `Chassis < 46°C`).
pub fn is_system_cool_for_zero_rpm(
    cpu_c: Option<f32>,
    gpu_c: Option<f32>,
    chassis_c: Option<f32>,
) -> bool {
    let has_any = cpu_c.is_some() || gpu_c.is_some() || chassis_c.is_some();
    has_any
        && cpu_c.is_none_or(|t| t < 65.0)
        && gpu_c.is_none_or(|t| t < 60.0)
        && chassis_c.is_none_or(|t| t < 46.0)
}

/// Maps a 0..=100 fan speed percentage into a WMI fan level step, allowing 0 RPM / sub-1800 RPM
/// speeds only while the system is cool (`allow_zero_rpm == true`) and enforcing `MIN_SAFE_FAN_LEVEL`
/// otherwise.
pub fn smart_manual_wmi_level(speed_pct: u8, max_level: u8, allow_zero_rpm: bool) -> u8 {
    if allow_zero_rpm {
        fan_percent_to_wmi_level(speed_pct, max_level)
    } else {
        safe_manual_wmi_level(speed_pct, max_level)
    }
}

/// Fan curve smoothing & slew-rate constants.
pub const CURVE_DT_MIN_SECS: f32 = 0.05;
pub const CURVE_DT_MAX_SECS: f32 = 5.0;
pub const CURVE_TAU_DOWN_SECS: f32 = 7.0;
pub const CURVE_CPU_TAU_UP_LOW_POWER_SECS: f32 = 5.5;
pub const CURVE_CPU_TAU_UP_HIGH_LOAD_SECS: f32 = 2.2;
pub const CURVE_CPU_TAU_UP_DEFAULT_SECS: f32 = 3.2;
pub const CURVE_GPU_TAU_UP_SLEEPING_SECS: f32 = 6.0;
pub const CURVE_GPU_TAU_UP_NORMAL_SECS: f32 = 3.0;
pub const CURVE_GPU_TAU_UP_HOT_SECS: f32 = 2.0;
pub const CURVE_MAX_RAMP_UP_PCT_PER_2S: f32 = 7.0;
pub const CURVE_MAX_RAMP_DOWN_PCT_PER_2S: f32 = 3.0;
pub const CURVE_CPU_RAMP_BYPASS_RAW_C: f32 = 85.0;
pub const CURVE_GPU_RAMP_BYPASS_RAW_C: f32 = 82.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveChannel {
    Cpu,
    Gpu,
}

/// Time-step-independent asymmetric EMA + symmetric deadband + asymmetric slew-rate limiter
/// for smooth, acoustic-friendly custom fan curves.
#[derive(Debug, Clone)]
pub struct CurveSmoother {
    channel: CurveChannel,
    ema_temp_c: Option<f32>,
    anchor_temp_c: Option<f32>,
    held_target_pct: Option<f32>,
    current_speed_pct: f32,
    seeded: bool,
}

impl CurveSmoother {
    pub fn new(channel: CurveChannel) -> Self {
        Self {
            channel,
            ema_temp_c: None,
            anchor_temp_c: None,
            held_target_pct: None,
            current_speed_pct: 40.0,
            seeded: false,
        }
    }

    pub fn reset(&mut self) {
        self.ema_temp_c = None;
        self.anchor_temp_c = None;
        self.held_target_pct = None;
        self.current_speed_pct = 40.0;
        self.seeded = false;
    }

    pub fn is_seeded(&self) -> bool {
        self.seeded
    }

    pub fn filtered_temp_c(&self) -> Option<f32> {
        self.ema_temp_c
    }

    pub fn current_speed_pct(&self) -> u8 {
        self.current_speed_pct.round().clamp(0.0, 100.0) as u8
    }

    /// Clears the deadband anchor when the user edits curve points while preserving the thermal EMA
    /// and current physical fan speed baseline for a smooth transition.
    pub fn clear_deadband_anchor(&mut self) {
        self.anchor_temp_c = None;
        self.held_target_pct = None;
    }

    /// Seeds the smoother bumplessly from the current physical fan speed (or initial curve point)
    /// so entering `CustomCurve` / waking from sleep never slams fans from 0%.
    pub fn seed_bumpless(&mut self, temp_c: Option<f32>, speed_pct: u8, reset_ema: bool) {
        if reset_ema || self.ema_temp_c.is_none() {
            self.ema_temp_c = temp_c.filter(|t| t.is_finite());
        }
        self.current_speed_pct = f32::from(speed_pct.clamp(0, 100));
        self.anchor_temp_c = None;
        self.held_target_pct = None;
        self.seeded = true;
    }

    fn select_tau_secs(
        &self,
        raw: f32,
        prev_ema: f32,
        cpu_power_w: Option<f32>,
        chassis_temp_c: Option<f32>,
        gpu_sleeping: bool,
    ) -> f32 {
        if raw < prev_ema {
            return CURVE_TAU_DOWN_SECS;
        }
        match self.channel {
            CurveChannel::Cpu => {
                let pwr = cpu_power_w.filter(|w| w.is_finite());
                let ch = chassis_temp_c.filter(|c| c.is_finite());
                if raw >= 82.0 || pwr.is_some_and(|w| w >= 50.0) {
                    CURVE_CPU_TAU_UP_HIGH_LOAD_SECS
                } else if ch.is_none_or(|c| c < 42.0) {
                    match pwr {
                        Some(w) if w < 28.0 => CURVE_CPU_TAU_UP_LOW_POWER_SECS,
                        Some(w) => {
                            let ratio = ((w - 28.0) / (50.0 - 28.0)).clamp(0.0, 1.0);
                            CURVE_CPU_TAU_UP_LOW_POWER_SECS
                                + ratio
                                    * (CURVE_CPU_TAU_UP_HIGH_LOAD_SECS
                                        - CURVE_CPU_TAU_UP_LOW_POWER_SECS)
                        }
                        None => CURVE_CPU_TAU_UP_DEFAULT_SECS,
                    }
                } else {
                    CURVE_CPU_TAU_UP_DEFAULT_SECS
                }
            }
            CurveChannel::Gpu => {
                if gpu_sleeping {
                    CURVE_GPU_TAU_UP_SLEEPING_SECS
                } else if raw >= 78.0 {
                    CURVE_GPU_TAU_UP_HOT_SECS
                } else {
                    CURVE_GPU_TAU_UP_NORMAL_SECS
                }
            }
        }
    }

    /// Updates the asymmetric time-constant EMA temperature filter and returns the smoothed temp.
    pub fn update_temp(
        &mut self,
        raw_temp_c: Option<f32>,
        cpu_power_w: Option<f32>,
        chassis_temp_c: Option<f32>,
        gpu_sleeping: bool,
        dt_secs: f32,
    ) -> Option<f32> {
        let Some(raw) = raw_temp_c.filter(|t| t.is_finite()) else {
            return self.ema_temp_c;
        };
        let Some(prev_ema) = self.ema_temp_c else {
            self.ema_temp_c = Some(raw);
            return self.ema_temp_c;
        };
        let dt = if dt_secs.is_finite() {
            dt_secs.clamp(CURVE_DT_MIN_SECS, CURVE_DT_MAX_SECS)
        } else {
            CURVE_DT_MIN_SECS
        };
        let tau = self.select_tau_secs(raw, prev_ema, cpu_power_w, chassis_temp_c, gpu_sleeping);
        let alpha = 1.0 - (-dt / tau).exp();
        let next = prev_ema + alpha * (raw - prev_ema);
        self.ema_temp_c = Some(next);
        self.ema_temp_c
    }

    /// Evaluates one fan-curve control step using the smoothed temperature, symmetric deadband
    /// around the last accepted anchor temperature (avoiding peak lock), and asymmetric slew limits.
    pub fn evaluate_step(
        &mut self,
        curve: &FanCurve,
        raw_temp_c: Option<f32>,
        gpu_sleeping: bool,
        step_dt_secs: f32,
    ) -> u8 {
        let raw_finite = raw_temp_c.filter(|t| t.is_finite());
        let Some(filtered) = self.ema_temp_c.or(raw_finite) else {
            return self.current_speed_pct();
        };

        let bypass = match self.channel {
            CurveChannel::Cpu => raw_finite.is_some_and(|t| t >= CURVE_CPU_RAMP_BYPASS_RAW_C),
            CurveChannel::Gpu => {
                !gpu_sleeping && raw_finite.is_some_and(|t| t >= CURVE_GPU_RAMP_BYPASS_RAW_C)
            }
        };
        if bypass {
            let eval_temp = raw_finite.map_or(filtered, |r| r.max(filtered));
            let target = f32::from(curve.interpolate(eval_temp)).max(self.current_speed_pct);
            self.current_speed_pct = target;
            self.anchor_temp_c = Some(filtered);
            self.held_target_pct = Some(target);
            self.seeded = true;
            return self.current_speed_pct();
        }

        let mut curve_target = f32::from(curve.interpolate(filtered));
        let raw_floor_applies = match self.channel {
            CurveChannel::Cpu => {
                raw_finite.is_some_and(|t| t >= FAN_CURVE_SAFETY_FLOOR_TEMP_C as f32)
            }
            CurveChannel::Gpu => {
                !gpu_sleeping
                    && raw_finite.is_some_and(|t| t >= FAN_CURVE_SAFETY_FLOOR_TEMP_C as f32)
            }
        };
        if raw_floor_applies {
            curve_target = curve_target.max(f32::from(FAN_CURVE_SAFETY_FLOOR_SPEED_PCT));
        }

        let half_hyst = (f32::from(curve.hysteresis_c.clamp(1, 10)) * 0.5).max(0.5);
        let desired_target = match (self.anchor_temp_c, self.held_target_pct) {
            (Some(anchor), Some(held))
                if (filtered - anchor).abs() < half_hyst
                    && curve_target > 0.0
                    && curve_target < 100.0 =>
            {
                held
            }
            _ => {
                self.anchor_temp_c = Some(filtered);
                self.held_target_pct = Some(curve_target);
                curve_target
            }
        };

        let step_dt = if step_dt_secs.is_finite() {
            step_dt_secs.clamp(0.5, 5.0)
        } else {
            2.0
        };
        if !self.seeded {
            self.current_speed_pct = desired_target;
            self.seeded = true;
        } else if desired_target > self.current_speed_pct {
            let max_up = (CURVE_MAX_RAMP_UP_PCT_PER_2S * (step_dt / 2.0)).clamp(3.0, 20.0);
            self.current_speed_pct = (self.current_speed_pct + max_up).min(desired_target);
        } else if desired_target < self.current_speed_pct {
            let max_down = (CURVE_MAX_RAMP_DOWN_PCT_PER_2S * (step_dt / 2.0)).clamp(1.0, 10.0);
            self.current_speed_pct = (self.current_speed_pct - max_down).max(desired_target);
        }

        self.current_speed_pct()
    }
}

/// Dual-threshold Schmitt trigger preventing rapid `0 RPM <-> 1800 RPM` toggling near 65°C.
#[derive(Debug, Clone, Default)]
pub struct ZeroRpmCoolLatch {
    initialized: bool,
    allow_zero_rpm: bool,
}

impl ZeroRpmCoolLatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.initialized = false;
        self.allow_zero_rpm = false;
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn allow_zero_rpm(&self) -> bool {
        self.allow_zero_rpm
    }

    pub fn evaluate(
        &mut self,
        filtered_cpu_c: Option<f32>,
        raw_cpu_c: Option<f32>,
        filtered_gpu_c: Option<f32>,
        raw_gpu_c: Option<f32>,
        chassis_c: Option<f32>,
    ) -> bool {
        let f_cpu = filtered_cpu_c.filter(|t| t.is_finite());
        let r_cpu = raw_cpu_c.filter(|t| t.is_finite());
        let f_gpu = filtered_gpu_c.filter(|t| t.is_finite());
        let r_gpu = raw_gpu_c.filter(|t| t.is_finite());
        let ch = chassis_c.filter(|t| t.is_finite());

        if f_cpu.is_none() && r_cpu.is_none() && f_gpu.is_none() && r_gpu.is_none() && ch.is_none()
        {
            self.initialized = true;
            self.allow_zero_rpm = false;
            return false;
        }

        let hot_disable = f_cpu.is_some_and(|t| t >= 68.0)
            || r_cpu.is_some_and(|t| t >= 75.0)
            || f_gpu.is_some_and(|t| t >= 62.0)
            || r_gpu.is_some_and(|t| t >= 68.0)
            || ch.is_some_and(|t| t >= 47.0);

        if !self.initialized {
            self.initialized = true;
            self.allow_zero_rpm =
                !hot_disable && is_system_cool_for_zero_rpm(f_cpu.or(r_cpu), f_gpu.or(r_gpu), ch);
            return self.allow_zero_rpm;
        }

        if hot_disable {
            self.allow_zero_rpm = false;
        } else if !self.allow_zero_rpm {
            let cool_re_enable = f_cpu.is_none_or(|t| t <= 60.0)
                && f_gpu.is_none_or(|t| t <= 56.0)
                && ch.is_none_or(|t| t <= 44.0)
                && r_cpu.is_none_or(|t| t < 75.0)
                && r_gpu.is_none_or(|t| t < 68.0);
            if cool_re_enable {
                self.allow_zero_rpm = true;
            }
        }

        self.allow_zero_rpm
    }
}

/// Estimates current fan duty percentage (`0..=100`) from live RPM & `FanMaxGet` RPM for bumpless seeding.
pub fn estimate_fan_speed_pct_from_rpm(rpm: Option<u32>, max_rpm: Option<u32>) -> Option<u8> {
    let r = rpm?;
    let m = max_rpm.filter(|&m| m >= 1000)?;
    let pct = ((r as f32 / m as f32) * 100.0).round().clamp(0.0, 100.0) as u8;
    Some(pct)
}

/// Returns `true` when writing `next_pct` materially changes the hardware WMI step (`>= 2%` and
/// distinct `0x2E` level), hits an endpoint (`0%` or `100%`), or changes the `allow_zero_rpm` latch.
pub fn fan_channel_exceeds_wmi_deadband(
    last_written_pct: Option<u8>,
    next_pct: u8,
    max_level: u8,
    last_allow_zero_rpm: Option<bool>,
    next_allow_zero_rpm: bool,
) -> bool {
    let Some(prev) = last_written_pct else {
        return true;
    };
    if last_allow_zero_rpm != Some(next_allow_zero_rpm) {
        return true;
    }
    if next_pct == 0 || next_pct == 100 {
        return next_pct != prev;
    }
    smart_manual_wmi_level(prev, max_level, next_allow_zero_rpm)
        != smart_manual_wmi_level(next_pct, max_level, next_allow_zero_rpm)
        && next_pct.abs_diff(prev) >= 2
}

/// Maps HP EC chassis / IR sensor (`0x23`) readings to conservative CPU-curve thermal demand (°C).
pub fn chassis_temp_to_thermal_demand_c(chassis_c: f32) -> f32 {
    if chassis_c <= 38.0 {
        52.0
    } else if chassis_c <= 46.0 {
        52.0 + ((chassis_c - 38.0) / 8.0) * (72.0 - 52.0)
    } else if chassis_c <= 50.0 {
        72.0 + ((chassis_c - 46.0) / 4.0) * (84.0 - 72.0)
    } else if chassis_c < 54.0 {
        84.0 + ((chassis_c - 50.0) / 4.0) * (94.0 - 84.0)
    } else {
        96.0
    }
}

/// Computes the effective driving temperature (°C) for custom fan curves.
///
/// When direct CPU die telemetry (`cpu_temp_c`) is unavailable (e.g. PawnIO not installed under HVCI),
/// conservatively folds in GPU temp, mapped EC chassis demand (`0x23`), and CPU package power floor.
pub fn effective_fan_curve_temp_c(
    cpu_temp_c: Option<f32>,
    gpu_temp_c: Option<f32>,
    chassis_temp_c: Option<f32>,
    cpu_power_w: Option<f32>,
) -> Option<f32> {
    let mut temp = match (cpu_temp_c, gpu_temp_c) {
        (Some(c), Some(g)) => Some(c.max(g)),
        (Some(c), None) => Some(c),
        (None, Some(g)) => Some(g),
        (None, None) => None,
    };

    if cpu_temp_c.is_none() {
        if let Some(ch) = chassis_temp_c {
            let mapped = chassis_temp_to_thermal_demand_c(ch);
            temp = Some(temp.map_or(mapped, |t| t.max(mapped)));
        }
        let power_floor = cpu_power_w.and_then(|w| {
            if w >= 85.0 {
                Some(92.0)
            } else if w >= 65.0 {
                Some(84.0)
            } else if w >= 45.0 {
                Some(72.0)
            } else if w >= 30.0 {
                Some(62.0)
            } else {
                None
            }
        });
        if let Some(pf) = power_floor {
            temp = Some(temp.map_or(pf, |t| t.max(pf)));
        }
    } else if let Some(ch) = chassis_temp_c {
        if ch >= 50.0 {
            let mapped = chassis_temp_to_thermal_demand_c(ch);
            temp = Some(temp.map_or(mapped, |t| t.max(mapped)));
        }
    }

    temp
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorLossDecision {
    NoChange,
    EngageAutoFallback,
    RestoreUserMode,
}

/// Triggers safe BIOS `Auto` fan fallback when all temperature telemetry disappears for
/// `timeout_secs` seconds, then restores user fan control once any thermal sensor returns (R1).
#[derive(Debug, Clone)]
pub struct SensorLossGuard {
    timeout_secs: u64,
    missing_since_secs: Option<f64>,
    active: bool,
}

impl Default for SensorLossGuard {
    fn default() -> Self {
        Self::new(DEFAULT_SENSOR_LOSS_TIMEOUT_SECS)
    }
}

impl SensorLossGuard {
    pub fn new(timeout_secs: u64) -> Self {
        Self {
            timeout_secs: timeout_secs.max(1),
            missing_since_secs: None,
            active: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn reset(&mut self) {
        self.missing_since_secs = None;
        self.active = false;
    }

    pub fn evaluate(&mut self, has_any_temp: bool, now_secs: f64) -> SensorLossDecision {
        if has_any_temp {
            self.missing_since_secs = None;
            if self.active {
                self.active = false;
                return SensorLossDecision::RestoreUserMode;
            }
            return SensorLossDecision::NoChange;
        }

        if self.active {
            return SensorLossDecision::NoChange;
        }

        let start = *self.missing_since_secs.get_or_insert(now_secs);
        if (now_secs - start) >= self.timeout_secs as f64 {
            self.active = true;
            return SensorLossDecision::EngageAutoFallback;
        }

        SensorLossDecision::NoChange
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThermalGuardConfig {
    pub enabled: bool,
    pub cpu_threshold_c: u8,
    pub gpu_threshold_c: u8,
    pub chassis_threshold_c: u8,
    pub sustain_secs: u8,
    pub release_hysteresis_c: u8,
    pub monitor_low_rpm: bool,
}

impl Default for ThermalGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cpu_threshold_c: DEFAULT_GUARD_CPU_TEMP_C,
            gpu_threshold_c: DEFAULT_GUARD_GPU_TEMP_C,
            chassis_threshold_c: DEFAULT_GUARD_CHASSIS_TEMP_C,
            sustain_secs: DEFAULT_GUARD_SUSTAIN_SECS,
            release_hysteresis_c: DEFAULT_GUARD_RELEASE_HYSTERESIS_C,
            monitor_low_rpm: true,
        }
    }
}

impl ThermalGuardConfig {
    /// Returns `(cpu_release_max_c, gpu_release_max_c, chassis_release_max_c)` below which
    /// emergency Max Fan can release once sustained for 5 seconds.
    pub fn release_thresholds_c(self) -> (f32, f32, f32) {
        let cpu = self
            .cpu_threshold_c
            .clamp(MIN_GUARD_CPU_TEMP_C, MAX_GUARD_CPU_TEMP_C) as f32;
        let gpu = self
            .gpu_threshold_c
            .clamp(MIN_GUARD_GPU_TEMP_C, MAX_GUARD_GPU_TEMP_C) as f32;
        let chassis = self
            .chassis_threshold_c
            .clamp(MIN_GUARD_CHASSIS_TEMP_C, MAX_GUARD_CHASSIS_TEMP_C) as f32;
        let hyst = self.release_hysteresis_c.clamp(
            MIN_GUARD_RELEASE_HYSTERESIS_C,
            MAX_GUARD_RELEASE_HYSTERESIS_C,
        ) as f32;
        (
            (cpu - hyst).max(70.0),
            (gpu - hyst).max(68.0),
            (chassis - (hyst * 0.5).max(3.0)).max(42.0),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThermalGuardDecision {
    NoChange,
    EngageEmergencyMax(String),
    ReleaseEmergency,
}

#[derive(Debug, Clone, Default)]
pub struct ThermalSafetyGuard {
    active: bool,
    cpu_hot_since_secs: Option<f64>,
    gpu_hot_since_secs: Option<f64>,
    chassis_hot_since_secs: Option<f64>,
    low_rpm_since_secs: Option<f64>,
    cooled_since_secs: Option<f64>,
}

fn track_sustained(slot: &mut Option<f64>, cond: bool, now_secs: f64, req_secs: f64) -> bool {
    if cond {
        let start = *slot.get_or_insert(now_secs);
        (now_secs - start) >= req_secs
    } else {
        *slot = None;
        false
    }
}

impl ThermalSafetyGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &mut self,
        cfg: ThermalGuardConfig,
        fan_mode: FanMode,
        cpu_c: Option<f32>,
        gpu_c: Option<f32>,
        chassis_c: Option<f32>,
        cpu_power_w: Option<f32>,
        fan_rpms: &[u32],
        now_secs: f64,
    ) -> ThermalGuardDecision {
        if !cfg.enabled {
            self.cpu_hot_since_secs = None;
            self.gpu_hot_since_secs = None;
            self.chassis_hot_since_secs = None;
            self.low_rpm_since_secs = None;
            self.cooled_since_secs = None;
            if self.active {
                self.active = false;
                return ThermalGuardDecision::ReleaseEmergency;
            }
            return ThermalGuardDecision::NoChange;
        }

        let cpu_c = cpu_c.filter(|t| t.is_finite());
        let gpu_c = gpu_c.filter(|t| t.is_finite());
        let chassis_c = chassis_c.filter(|t| t.is_finite());
        let cpu_power_w = cpu_power_w.filter(|w| w.is_finite());

        let cpu_thresh = cfg
            .cpu_threshold_c
            .clamp(MIN_GUARD_CPU_TEMP_C, MAX_GUARD_CPU_TEMP_C) as f32;
        let gpu_thresh = cfg
            .gpu_threshold_c
            .clamp(MIN_GUARD_GPU_TEMP_C, MAX_GUARD_GPU_TEMP_C) as f32;
        let chassis_thresh =
            cfg.chassis_threshold_c
                .clamp(MIN_GUARD_CHASSIS_TEMP_C, MAX_GUARD_CHASSIS_TEMP_C) as f32;
        let sustain = cfg
            .sustain_secs
            .clamp(MIN_GUARD_SUSTAIN_SECS, MAX_GUARD_SUSTAIN_SECS) as f64;

        let cpu_sustained = track_sustained(
            &mut self.cpu_hot_since_secs,
            cpu_c.is_some_and(|t| t >= cpu_thresh),
            now_secs,
            sustain,
        );
        let gpu_sustained = track_sustained(
            &mut self.gpu_hot_since_secs,
            gpu_c.is_some_and(|t| t >= gpu_thresh),
            now_secs,
            5.0,
        );
        let chassis_sustained = track_sustained(
            &mut self.chassis_hot_since_secs,
            chassis_c.is_some_and(|t| t >= chassis_thresh),
            now_secs,
            5.0,
        );

        let (low_rpm_cond, low_rpm_req_secs) = if !cfg.monitor_low_rpm {
            (false, 5.0)
        } else if fan_mode == FanMode::Auto {
            let all_fans_stalled =
                !fan_rpms.is_empty() && fan_rpms.iter().all(|&r| r < AUTO_MODE_STALLED_FAN_RPM);
            let heavy_thermal_load = cpu_c.is_some_and(|t| t >= 90.0)
                || gpu_c.is_some_and(|t| t >= 83.0)
                || chassis_c.is_some_and(|t| t >= 52.0)
                || (cpu_c.is_none() && cpu_power_w.is_some_and(|w| w >= 75.0));
            (all_fans_stalled && heavy_thermal_load, 10.0)
        } else {
            let cpu_warm = cpu_c.is_some_and(|t| t >= 78.0)
                || chassis_c.is_some_and(|t| t >= 48.0)
                || (cpu_c.is_none() && cpu_power_w.is_some_and(|w| w >= 55.0));
            let gpu_warm = gpu_c.is_some_and(|t| t >= 74.0);
            let channel_stalled = match fan_rpms {
                [] => false,
                [only] => *only < MIN_GUARD_FAN_RPM && (cpu_warm || gpu_warm),
                [cpu_rpm, gpu_rpm, extra @ ..] => {
                    (*cpu_rpm < MIN_GUARD_FAN_RPM && cpu_warm)
                        || (*gpu_rpm < MIN_GUARD_FAN_RPM && gpu_warm)
                        || ((cpu_warm || gpu_warm) && extra.iter().any(|&r| r < MIN_GUARD_FAN_RPM))
                }
            };
            (channel_stalled, 3.0)
        };

        let low_rpm_sustained = track_sustained(
            &mut self.low_rpm_since_secs,
            low_rpm_cond,
            now_secs,
            low_rpm_req_secs,
        );

        if cpu_sustained || gpu_sustained || chassis_sustained || low_rpm_sustained {
            self.cooled_since_secs = None;
            if !self.active {
                self.active = true;
                let reason = if cpu_sustained {
                    format!("CPU >= {cpu_thresh:.0}°C for {}s", sustain.round() as u32)
                } else if gpu_sustained {
                    format!("GPU >= {gpu_thresh:.0}°C for 5s")
                } else if chassis_sustained {
                    format!("Chassis >= {chassis_thresh:.0}°C for 5s")
                } else {
                    "Fan < 1800 RPM under thermal load".to_string()
                };
                return ThermalGuardDecision::EngageEmergencyMax(reason);
            }
            return ThermalGuardDecision::NoChange;
        }

        if self.active {
            let (release_cpu_max, release_gpu_max, release_chassis_max) =
                cfg.release_thresholds_c();
            let cpu_needs_airflow = cpu_c.is_some_and(|t| t > 65.0)
                || chassis_c.is_some_and(|t| t > 44.0)
                || (cpu_c.is_none() && cpu_power_w.is_some_and(|w| w >= 45.0));
            let gpu_needs_airflow = gpu_c.is_some_and(|t| t > 60.0);
            let relevant_fan_stalled = match fan_rpms {
                [] => false,
                [only] => *only < MIN_GUARD_FAN_RPM && (cpu_needs_airflow || gpu_needs_airflow),
                [cpu_rpm, gpu_rpm, extra @ ..] => {
                    (*cpu_rpm < MIN_GUARD_FAN_RPM && cpu_needs_airflow)
                        || (*gpu_rpm < MIN_GUARD_FAN_RPM && gpu_needs_airflow)
                        || ((cpu_needs_airflow || gpu_needs_airflow)
                            && extra.iter().any(|&r| r < MIN_GUARD_FAN_RPM))
                }
            };
            let has_any_temp = cpu_c.is_some() || gpu_c.is_some() || chassis_c.is_some();
            let cooled = has_any_temp
                && cpu_c.is_none_or(|t| t <= release_cpu_max)
                && gpu_c.is_none_or(|t| t <= release_gpu_max)
                && chassis_c.is_none_or(|t| t <= release_chassis_max)
                && (fan_mode == FanMode::Auto || !relevant_fan_stalled);

            if track_sustained(&mut self.cooled_since_secs, cooled, now_secs, 5.0) {
                self.active = false;
                self.cooled_since_secs = None;
                return ThermalGuardDecision::ReleaseEmergency;
            }
        }

        ThermalGuardDecision::NoChange
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardMaxAction {
    Wait,
    RetryMax { attempt: u8 },
    Verified,
    FallbackToAuto(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum GuardRetryPhase {
    Idle,
    PendingRetry { next_attempt_at_secs: f64 },
    VerifyingRpm { verify_deadline_secs: f64 },
    Verified,
    FailedFallbackAuto,
}

/// Retries failed `set_fan_mode(Max)` calls up to 3 attempts at 2s intervals, verifies
/// physical RPM spin-up within 4s, and falls back to BIOS `Auto` if Max cannot engage (R3).
#[derive(Debug, Clone)]
pub struct GuardMaxRetryController {
    phase: GuardRetryPhase,
    attempts_done: u8,
    baseline_rpms: Vec<u32>,
}

impl Default for GuardMaxRetryController {
    fn default() -> Self {
        Self::new()
    }
}

impl GuardMaxRetryController {
    pub fn new() -> Self {
        Self {
            phase: GuardRetryPhase::Idle,
            attempts_done: 0,
            baseline_rpms: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn is_fallback_auto(&self) -> bool {
        self.phase == GuardRetryPhase::FailedFallbackAuto
    }

    pub fn begin_engage(&mut self, baseline_rpms: &[u32], _now_secs: f64) {
        self.attempts_done = 0;
        self.baseline_rpms = baseline_rpms.to_vec();
        self.phase = GuardRetryPhase::Idle;
    }

    pub fn record_attempt_result(&mut self, ok: bool, now_secs: f64) -> GuardMaxAction {
        self.attempts_done = self.attempts_done.saturating_add(1);
        if ok {
            self.phase = GuardRetryPhase::VerifyingRpm {
                verify_deadline_secs: now_secs + GUARD_RPM_VERIFY_DELAY_SECS,
            };
            GuardMaxAction::Wait
        } else if self.attempts_done < GUARD_MAX_RETRIES {
            self.phase = GuardRetryPhase::PendingRetry {
                next_attempt_at_secs: now_secs + GUARD_RETRY_INTERVAL_SECS,
            };
            GuardMaxAction::Wait
        } else {
            self.phase = GuardRetryPhase::FailedFallbackAuto;
            GuardMaxAction::FallbackToAuto(format!(
                "Emergency Max Fan failed after {GUARD_MAX_RETRIES} attempts; restored BIOS Auto"
            ))
        }
    }

    pub fn tick(
        &mut self,
        current_rpms: &[u32],
        fan_max_rpms: &[u32],
        now_secs: f64,
    ) -> GuardMaxAction {
        match self.phase {
            GuardRetryPhase::PendingRetry {
                next_attempt_at_secs,
            } => {
                if now_secs >= next_attempt_at_secs {
                    GuardMaxAction::RetryMax {
                        attempt: self.attempts_done + 1,
                    }
                } else {
                    GuardMaxAction::Wait
                }
            }
            GuardRetryPhase::VerifyingRpm {
                verify_deadline_secs,
            } => {
                let has_non_phantom =
                    (0..current_rpms.len()).any(|i| fan_max_rpms.get(i).copied() != Some(0));

                let verify_channel = |i: usize| -> bool {
                    let cur = current_rpms[i];
                    let baseline = self.baseline_rpms.get(i).copied().unwrap_or(0);
                    let target_floor = fan_max_rpms
                        .get(i)
                        .copied()
                        .filter(|&m| m > 0)
                        .map(|m| m.saturating_mul(55) / 100)
                        .unwrap_or(2800)
                        .max(2400);
                    cur >= MIN_GUARD_FAN_RPM
                        && (cur >= baseline.saturating_add(400) || cur >= target_floor)
                };

                let all_channels_verified = !current_rpms.is_empty()
                    && if has_non_phantom {
                        (0..current_rpms.len())
                            .filter(|&i| fan_max_rpms.get(i).copied() != Some(0))
                            .all(verify_channel)
                    } else {
                        verify_channel(0)
                    };

                if all_channels_verified {
                    self.phase = GuardRetryPhase::Verified;
                    return GuardMaxAction::Verified;
                }

                if now_secs >= verify_deadline_secs {
                    if self.attempts_done < GUARD_MAX_RETRIES {
                        return GuardMaxAction::RetryMax {
                            attempt: self.attempts_done + 1,
                        };
                    }
                    self.phase = GuardRetryPhase::FailedFallbackAuto;
                    return GuardMaxAction::FallbackToAuto(
                        "Emergency Max Fan did not spin up fans; restored BIOS Auto".to_string(),
                    );
                }

                GuardMaxAction::Wait
            }
            GuardRetryPhase::Idle
            | GuardRetryPhase::Verified
            | GuardRetryPhase::FailedFallbackAuto => GuardMaxAction::Wait,
        }
    }
}

/// Determines the most likely `ThermalProfileScheme` from board ID and model/family strings.
pub fn resolve_scheme_from_identity(
    board_id: &str,
    model: &str,
    family: &str,
) -> ThermalProfileScheme {
    resolve_scheme_with_capabilities(board_id, model, family, None)
}

/// Resolves the `ThermalProfileScheme` using the board DB first, then runtime `0x28`
/// `ThermalPolicyVersion` capability when the board ID is unknown.
pub fn resolve_scheme_with_capabilities(
    board_id: &str,
    model: &str,
    family: &str,
    thermal_policy_version: Option<u8>,
) -> ThermalProfileScheme {
    if let Some(board) = lookup_board(board_id) {
        return board.thermal_scheme;
    }
    let combined = format!("{model} {family}").to_ascii_lowercase();
    if let Some(ver) = thermal_policy_version {
        if combined.contains("victus") {
            return if ver >= 1 {
                ThermalProfileScheme::VictusS
            } else {
                ThermalProfileScheme::Victus
            };
        }
        if combined.contains("omen") {
            return if ver >= 1 {
                ThermalProfileScheme::OmenV1
            } else {
                ThermalProfileScheme::OmenV0
            };
        }
    }
    if combined.contains("victus") {
        if combined.contains("16-r") || combined.contains("16-s") {
            ThermalProfileScheme::VictusS
        } else {
            ThermalProfileScheme::Victus
        }
    } else if combined.contains("omen") {
        ThermalProfileScheme::OmenV1
    } else {
        ThermalProfileScheme::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thermal_profile_bytes_match_victus_s_and_legacy_schemes() {
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::VictusS, PerformanceMode::Balanced),
            0x30
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::VictusS, PerformanceMode::Performance),
            0x31
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::VictusS, PerformanceMode::Quiet),
            0x50
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::OmenV1, PerformanceMode::Quiet),
            0x50
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::Victus, PerformanceMode::Balanced),
            0x00
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::Victus, PerformanceMode::Performance),
            0x01
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::Victus, PerformanceMode::Quiet),
            0x03
        );
        assert_eq!(
            thermal_profile_byte(ThermalProfileScheme::OmenV0, PerformanceMode::Quiet),
            0x02
        );
    }

    #[test]
    fn resolve_scheme_uses_capabilities_when_board_unknown() {
        assert_eq!(
            resolve_scheme_with_capabilities("ZZZZ", "Victus 15", "HP VICTUS", Some(0)),
            ThermalProfileScheme::Victus
        );
        assert_eq!(
            resolve_scheme_with_capabilities("ZZZZ", "Victus 16", "HP VICTUS", Some(1)),
            ThermalProfileScheme::VictusS
        );
        assert_eq!(
            resolve_scheme_with_capabilities("ZZZZ", "OMEN 16", "HP OMEN", Some(0)),
            ThermalProfileScheme::OmenV0
        );
        assert_eq!(
            resolve_scheme_with_capabilities("ZZZZ", "OMEN 16", "HP OMEN", Some(1)),
            ThermalProfileScheme::OmenV1
        );
    }

    #[test]
    fn fan_percent_maps_cleanly_to_wmi_level() {
        assert_eq!(fan_percent_to_wmi_level(0, 55), 0);
        assert_eq!(fan_percent_to_wmi_level(100, 55), 55);
        assert_eq!(fan_percent_to_wmi_level(50, 55), 28);
        assert_eq!(fan_percent_to_wmi_level(120, 55), 55);
    }

    #[test]
    fn resolves_8c99_and_fallback_models() {
        assert_eq!(
            resolve_scheme_from_identity("8C99", "Victus 16", "HP VICTUS"),
            ThermalProfileScheme::VictusS
        );
        assert_eq!(
            resolve_scheme_from_identity("ZZZZ", "HP OMEN 16", "HP OMEN"),
            ThermalProfileScheme::OmenV1
        );
    }

    #[test]
    fn safe_manual_level_enforces_non_zero_floor() {
        assert_eq!(safe_manual_wmi_level(0, 58), MIN_SAFE_FAN_LEVEL);
        assert_eq!(safe_manual_wmi_level(10, 58), MIN_SAFE_FAN_LEVEL);
        assert_eq!(safe_manual_wmi_level(100, 58), 58);
        assert_eq!(safe_manual_wmi_level(50, 58), 29);
        assert_eq!(safe_manual_wmi_level(0, 12), 12);
    }

    #[test]
    fn cool_check_and_smart_level_allow_zero_rpm_only_when_cool() {
        assert!(is_system_cool_for_zero_rpm(
            Some(50.0),
            Some(45.0),
            Some(38.0)
        ));
        assert!(is_system_cool_for_zero_rpm(None, Some(52.0), None));
        assert!(!is_system_cool_for_zero_rpm(None, None, None));
        assert!(!is_system_cool_for_zero_rpm(
            Some(65.0),
            Some(45.0),
            Some(38.0)
        ));
        assert!(!is_system_cool_for_zero_rpm(
            Some(55.0),
            Some(60.0),
            Some(38.0)
        ));
        assert!(!is_system_cool_for_zero_rpm(
            Some(55.0),
            Some(45.0),
            Some(46.0)
        ));

        assert_eq!(smart_manual_wmi_level(0, 58, true), 0);
        assert_eq!(smart_manual_wmi_level(15, 58, true), 9);
        assert_eq!(smart_manual_wmi_level(0, 58, false), MIN_SAFE_FAN_LEVEL);
        assert_eq!(smart_manual_wmi_level(15, 58, false), MIN_SAFE_FAN_LEVEL);
        assert_eq!(smart_manual_wmi_level(60, 58, false), 35);
    }

    #[test]
    fn effective_curve_temp_bridges_chassis_and_power_when_cpu_missing() {
        let low = effective_fan_curve_temp_c(None, Some(48.0), Some(42.0), Some(18.0));
        assert!((low.unwrap() - 62.0).abs() < 0.01);

        let high_power = effective_fan_curve_temp_c(None, Some(54.0), Some(46.0), Some(90.0));
        assert_eq!(high_power, Some(92.0));

        let with_die = effective_fan_curve_temp_c(Some(68.0), Some(54.0), Some(46.0), Some(34.0));
        assert_eq!(with_die, Some(68.0));
    }

    #[test]
    fn thermal_safety_guard_engages_and_releases_with_hysteresis() {
        let mut g = ThermalSafetyGuard::new();
        let cfg = ThermalGuardConfig {
            cpu_threshold_c: 95,
            sustain_secs: 10,
            ..Default::default()
        };

        // Cool idle or momentary CPU watt spikes on Auto must NOT trip the guard
        for tick in 0..8 {
            let t = tick as f64;
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::Auto,
                    Some(55.0),
                    Some(44.0),
                    Some(39.0),
                    Some(75.0),
                    &[1400, 0],
                    t,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(!g.is_active());

        // Short 2s startup spike at 91-96°C resets when temp drops -> NO emergency override!
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(96.0),
                Some(45.0),
                Some(40.0),
                Some(60.0),
                &[2200, 0],
                10.0
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(96.0),
                Some(45.0),
                Some(40.0),
                Some(60.0),
                &[2400, 0],
                11.5
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(68.0),
                Some(45.0),
                Some(40.0),
                Some(25.0),
                &[2400, 0],
                12.5
            ),
            ThermalGuardDecision::NoChange
        );
        assert!(!g.is_active());

        // Sustained >= 95°C for >= 10s engages emergency Max
        for step in 0..10 {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::CustomCurve,
                    Some(96.0),
                    Some(62.0),
                    Some(47.0),
                    Some(70.0),
                    &[3200, 3200],
                    20.0 + step as f64,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::CustomCurve,
                Some(96.0),
                Some(62.0),
                Some(47.0),
                Some(70.0),
                &[3200, 3200],
                30.0,
            ),
            ThermalGuardDecision::EngageEmergencyMax("CPU >= 95°C for 10s".to_string())
        );
        assert!(g.is_active());

        // Still warm (89°C vs 87°C release cutoff) -> no release even after 6s
        for step in 1..=6 {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::CustomCurve,
                    Some(89.0),
                    Some(60.0),
                    Some(45.0),
                    Some(30.0),
                    &[5800, 5800],
                    30.0 + step as f64,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(g.is_active());

        // Cool <= 78C and fans >= 1800 RPM -> releases after 5 consecutive cool seconds
        for step in 0..5 {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::CustomCurve,
                    Some(72.0),
                    Some(55.0),
                    Some(43.0),
                    Some(20.0),
                    &[5800, 5800],
                    40.0 + step as f64,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::CustomCurve,
                Some(72.0),
                Some(55.0),
                Some(43.0),
                Some(20.0),
                &[5800, 5800],
                45.0,
            ),
            ThermalGuardDecision::ReleaseEmergency
        );
        assert!(!g.is_active());

        // Sub-1800 RPM fan under thermal load on CustomCurve engages after >= 3s
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::CustomCurve,
                Some(80.0),
                Some(54.0),
                Some(46.0),
                Some(60.0),
                &[1400, 1600],
                50.0
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::CustomCurve,
                Some(80.0),
                Some(54.0),
                Some(46.0),
                Some(60.0),
                &[1400, 1600],
                52.0
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::CustomCurve,
                Some(80.0),
                Some(54.0),
                Some(46.0),
                Some(60.0),
                &[1400, 1600],
                53.0
            ),
            ThermalGuardDecision::EngageEmergencyMax(
                "Fan < 1800 RPM under thermal load".to_string()
            )
        );
        assert!(g.is_active());

        // Must NOT release on CustomCurve while a fan is still < 1800 RPM even if cooled
        for step in 0..7 {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::CustomCurve,
                    Some(70.0),
                    Some(50.0),
                    Some(42.0),
                    Some(20.0),
                    &[1500, 2200],
                    60.0 + step as f64,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(g.is_active());
    }

    #[test]
    fn sensor_loss_guard_engages_after_timeout_and_restores_on_recovery() {
        let mut sl = SensorLossGuard::new(6);
        assert_eq!(sl.evaluate(true, 0.0), SensorLossDecision::NoChange);
        assert_eq!(sl.evaluate(false, 1.0), SensorLossDecision::NoChange);
        assert_eq!(sl.evaluate(false, 6.9), SensorLossDecision::NoChange);
        assert!(!sl.is_active());

        assert_eq!(
            sl.evaluate(false, 7.0),
            SensorLossDecision::EngageAutoFallback
        );
        assert!(sl.is_active());
        assert_eq!(sl.evaluate(false, 12.0), SensorLossDecision::NoChange);

        assert_eq!(sl.evaluate(true, 13.0), SensorLossDecision::RestoreUserMode);
        assert!(!sl.is_active());
    }

    #[test]
    fn guard_max_retry_controller_retries_and_verifies_or_falls_back_to_auto() {
        // Path 1: 3 failed attempts at 2s intervals -> FallbackToAuto
        let mut rc = GuardMaxRetryController::new();
        rc.begin_engage(&[1500, 1500], 0.0);
        assert_eq!(rc.record_attempt_result(false, 0.0), GuardMaxAction::Wait);
        assert_eq!(
            rc.tick(&[1500, 1500], &[5800, 6100], 1.5),
            GuardMaxAction::Wait
        );
        assert_eq!(
            rc.tick(&[1500, 1500], &[5800, 6100], 2.0),
            GuardMaxAction::RetryMax { attempt: 2 }
        );
        assert_eq!(rc.record_attempt_result(false, 2.0), GuardMaxAction::Wait);
        assert_eq!(
            rc.tick(&[1500, 1500], &[5800, 6100], 4.0),
            GuardMaxAction::RetryMax { attempt: 3 }
        );
        assert!(matches!(
            rc.record_attempt_result(false, 4.0),
            GuardMaxAction::FallbackToAuto(_)
        ));
        assert!(rc.is_fallback_auto());

        // Path 2: Command succeeds and RPM rises -> Verified
        let mut rc2 = GuardMaxRetryController::new();
        rc2.begin_engage(&[1800, 1800], 10.0);
        assert_eq!(rc2.record_attempt_result(true, 10.0), GuardMaxAction::Wait);
        assert_eq!(
            rc2.tick(&[1900, 1900], &[5800, 6100], 11.0),
            GuardMaxAction::Wait
        );
        assert_eq!(
            rc2.tick(&[3800, 4100], &[5800, 6100], 12.0),
            GuardMaxAction::Verified
        );

        // Path 3: Command succeeds but RPM stays stuck for 4s -> retries then falls back
        let mut rc3 = GuardMaxRetryController::new();
        rc3.begin_engage(&[1200, 1200], 0.0);
        assert_eq!(rc3.record_attempt_result(true, 0.0), GuardMaxAction::Wait);
        assert_eq!(
            rc3.tick(&[1200, 1200], &[5800, 6100], 4.0),
            GuardMaxAction::RetryMax { attempt: 2 }
        );

        // Path 4: Small spin below MIN_GUARD_FAN_RPM (0 -> 400 RPM) must NOT falsely verify
        let mut rc4 = GuardMaxRetryController::new();
        rc4.begin_engage(&[0, 0], 0.0);
        assert_eq!(rc4.record_attempt_result(true, 0.0), GuardMaxAction::Wait);
        assert_eq!(
            rc4.tick(&[400, 400], &[5800, 6100], 1.0),
            GuardMaxAction::Wait
        );
        assert_eq!(
            rc4.tick(&[400, 400], &[5800, 6100], 4.0),
            GuardMaxAction::RetryMax { attempt: 2 }
        );
    }

    #[test]
    fn guard_max_retry_controller_requires_all_physical_channels_and_skips_phantom_slot() {
        // Dual-fan chassis: Fan #0 hits 4600 RPM while Fan #1 stays stalled at 1200 RPM -> must NOT verify.
        let mut dual = GuardMaxRetryController::new();
        dual.begin_engage(&[1200, 1200], 0.0);
        assert_eq!(dual.record_attempt_result(true, 0.0), GuardMaxAction::Wait);
        assert_eq!(
            dual.tick(&[4600, 1200], &[5800, 6100], 1.5),
            GuardMaxAction::Wait
        );
        assert_eq!(
            dual.tick(&[4600, 1200], &[5800, 6100], 4.0),
            GuardMaxAction::RetryMax { attempt: 2 }
        );

        // Single-fan Victus chassis: Fan #0 spins up while phantom Fan #1 reports 0 RPM with max 0.
        let mut single = GuardMaxRetryController::new();
        single.begin_engage(&[1500, 0], 0.0);
        assert_eq!(
            single.record_attempt_result(true, 0.0),
            GuardMaxAction::Wait
        );
        assert_eq!(
            single.tick(&[3800, 0], &[5800, 0], 1.5),
            GuardMaxAction::Verified
        );
    }

    #[test]
    fn thermal_safety_guard_does_not_release_on_total_sensor_loss() {
        let mut g = ThermalSafetyGuard::new();
        let cfg = ThermalGuardConfig::default();

        // Trigger sustained thermal guard
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Manual,
                Some(96.0),
                Some(60.0),
                Some(40.0),
                None,
                &[3000, 3000],
                0.0
            ),
            ThermalGuardDecision::NoChange
        );
        let engage_t = (cfg.sustain_secs as f64).max(15.0) + 1.0;
        let engaged = g.evaluate(
            cfg,
            FanMode::Manual,
            Some(96.0),
            Some(60.0),
            Some(40.0),
            None,
            &[3000, 3000],
            engage_t,
        );
        assert!(matches!(
            engaged,
            ThermalGuardDecision::EngageEmergencyMax(_)
        ));
        assert!(g.is_active());

        // Total sensor loss (all temps None) must NOT be misclassified as cooled
        for dt in [1.0, 6.0, 15.0] {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::Max,
                    None,
                    None,
                    None,
                    None,
                    &[5800, 5800],
                    engage_t + dt
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(g.is_active());
    }

    #[test]
    fn thermal_safety_guard_ignores_idle_gpu_fan_and_nan_temps() {
        let mut g = ThermalSafetyGuard::new();
        let cfg = ThermalGuardConfig::default();

        // CPU is warm (82C) with CPU fan spinning well (4300 RPM), while GPU is cool/sleeping
        // and GPU fan sits at 400 RPM in CustomCurve: must NOT engage emergency Max Fan.
        for t in [0.0, 2.0, 5.0, 10.0] {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::CustomCurve,
                    Some(82.0),
                    None,
                    Some(40.0),
                    Some(65.0),
                    &[4300, 400],
                    t,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(!g.is_active());

        // Non-finite temperatures are ignored safely.
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Manual,
                Some(f32::NAN),
                Some(f32::INFINITY),
                None,
                None,
                &[400, 400],
                20.0,
            ),
            ThermalGuardDecision::NoChange
        );
    }

    #[test]
    fn curve_smoother_suppresses_low_power_turbo_spike_and_recovers() {
        let mut s = CurveSmoother::new(CurveChannel::Cpu);
        let curve = FanCurve::preset_balanced();
        s.seed_bumpless(Some(55.0), curve.interpolate(55.0), true);
        let baseline = s.current_speed_pct();

        // 2-second 18W single-core Turbo spike: 55 -> 78 -> 78 -> 55
        s.update_temp(Some(78.0), Some(18.0), Some(38.0), false, 1.0);
        let s1 = s.evaluate_step(&curve, Some(78.0), false, 2.0);
        assert!(
            s1 <= baseline + 7,
            "2s low-watt spike must stay slew-limited (got {s1}% vs baseline {baseline}%)"
        );

        s.update_temp(Some(78.0), Some(18.0), Some(38.0), false, 1.0);
        s.evaluate_step(&curve, Some(78.0), false, 2.0);
        assert!(
            s.filtered_temp_c().unwrap() < 64.0,
            "EMA at 18W should remain well below raw 78C: {:?}",
            s.filtered_temp_c()
        );

        // Return to 55C: must ramp down smoothly without getting stuck at peak
        for _ in 0..20 {
            s.update_temp(Some(55.0), Some(16.0), Some(37.0), false, 2.0);
            s.evaluate_step(&curve, Some(55.0), false, 2.0);
        }
        assert!(
            s.current_speed_pct() <= baseline + 2,
            "fan speed must return to baseline {baseline}%, got {}%",
            s.current_speed_pct()
        );
    }

    #[test]
    fn curve_smoother_responds_quickly_to_high_watt_load_and_bypasses_above_85c() {
        let mut s = CurveSmoother::new(CurveChannel::Cpu);
        let curve = FanCurve::preset_balanced();
        s.seed_bumpless(Some(55.0), curve.interpolate(55.0), true);

        for _ in 0..8 {
            s.update_temp(Some(80.0), Some(65.0), Some(43.0), false, 2.0);
            s.evaluate_step(&curve, Some(80.0), false, 2.0);
        }
        assert!(
            s.current_speed_pct() >= curve.interpolate(78.0),
            "sustained 65W load should ramp cleanly, got {}%",
            s.current_speed_pct()
        );

        // Raw CPU >= 85C immediately bypasses slew-rate limits
        let emergency_pct = s.evaluate_step(&curve, Some(88.0), false, 2.0);
        assert!(emergency_pct >= curve.interpolate(88.0));

        // Raw GPU >= 82C while awake bypasses GPU slew-rate limits
        let mut gs = CurveSmoother::new(CurveChannel::Gpu);
        gs.seed_bumpless(Some(55.0), curve.interpolate(55.0), true);
        let gpu_emerg = gs.evaluate_step(&curve, Some(83.0), false, 2.0);
        assert_eq!(gpu_emerg, curve.interpolate(83.0));
    }

    #[test]
    fn curve_smoother_deadband_avoids_peak_lock() {
        let mut s = CurveSmoother::new(CurveChannel::Cpu);
        let mut curve = FanCurve::preset_balanced();
        curve.hysteresis_c = 4; // half_hyst = 2.0C
        s.seed_bumpless(Some(60.0), curve.interpolate(60.0), true);
        let speed_60 = curve.interpolate(60.0);
        assert_eq!(s.evaluate_step(&curve, Some(60.0), false, 2.0), speed_60);

        // Rise to 64C -> commits new anchor at 64C
        for _ in 0..10 {
            s.update_temp(Some(64.0), Some(60.0), Some(43.0), false, 2.0);
            s.evaluate_step(&curve, Some(64.0), false, 2.0);
        }
        assert!(s.current_speed_pct() > speed_60);

        // Cool back to 62C (< 64 - 2) and then 60C -> must release back down to 60C target
        for _ in 0..25 {
            s.update_temp(Some(60.0), Some(15.0), Some(38.0), false, 2.0);
            s.evaluate_step(&curve, Some(60.0), false, 2.0);
        }
        assert_eq!(s.current_speed_pct(), speed_60);
    }

    #[test]
    fn gpu_smoother_handles_optimus_sleep_transitions() {
        let mut gs = CurveSmoother::new(CurveChannel::Gpu);
        let curve = FanCurve::preset_aggressive();
        gs.seed_bumpless(Some(68.0), curve.interpolate(68.0), true);
        let start_pct = gs.current_speed_pct();

        // GPU enters sleep and sensor hands off to chassis 38C -> single step drops <= 3%
        gs.update_temp(Some(38.0), None, Some(38.0), true, 1.0);
        let step1 = gs.evaluate_step(&curve, Some(38.0), true, 2.0);
        assert!(start_pct - step1 <= 3);

        // Short wake spike while dGPU waking must not jump abruptly
        gs.update_temp(Some(62.0), None, Some(39.0), false, 1.0);
        let step2 = gs.evaluate_step(&curve, Some(62.0), false, 2.0);
        assert!(step2.abs_diff(step1) <= 7);
    }

    #[test]
    fn zero_rpm_cool_latch_schmitt_trigger_prevents_oscillation() {
        let mut latch = ZeroRpmCoolLatch::new();
        assert!(latch.evaluate(Some(58.0), Some(59.0), Some(45.0), Some(45.0), Some(38.0)));

        // Oscillating between 64C and 66C stays latched cool (no flapping!)
        assert!(latch.evaluate(Some(66.0), Some(66.0), Some(48.0), Some(48.0), Some(40.0)));
        assert!(latch.evaluate(Some(64.0), Some(64.0), Some(48.0), Some(48.0), Some(40.0)));

        // Crossing upper threshold (filtered >= 68C or raw >= 75C) disables 0 RPM
        assert!(!latch.evaluate(Some(68.0), Some(69.0), Some(48.0), Some(48.0), Some(40.0)));
        // Stays disabled inside hysteresis band (62C)
        assert!(!latch.evaluate(Some(62.0), Some(62.0), Some(48.0), Some(48.0), Some(40.0)));
        // Re-enables once all channels cool below lower bounds (<=60 / <=56 / <=44)
        assert!(latch.evaluate(Some(60.0), Some(60.0), Some(56.0), Some(56.0), Some(44.0)));

        // Raw CPU >= 75C even with low filtered temp immediately disables 0 RPM
        assert!(!latch.evaluate(Some(58.0), Some(75.0), Some(45.0), Some(45.0), Some(38.0)));
    }

    #[test]
    fn wmi_deadband_and_rpm_seed_helpers_behave_accurately() {
        assert_eq!(
            estimate_fan_speed_pct_from_rpm(Some(2600), Some(5200)),
            Some(50)
        );
        assert_eq!(
            estimate_fan_speed_pct_from_rpm(Some(0), Some(5200)),
            Some(0)
        );
        assert_eq!(estimate_fan_speed_pct_from_rpm(Some(2000), Some(0)), None);

        assert!(fan_channel_exceeds_wmi_deadband(None, 40, 58, None, false));
        // 1% change stays inside deadband
        assert!(!fan_channel_exceeds_wmi_deadband(
            Some(40),
            41,
            58,
            Some(false),
            false
        ));
        // >= 2% with WMI step delta exceeds deadband
        assert!(fan_channel_exceeds_wmi_deadband(
            Some(40),
            42,
            58,
            Some(false),
            false
        ));
        // Endpoints 0% and 100% always bypass deadband when changing from non-endpoint
        assert!(fan_channel_exceeds_wmi_deadband(
            Some(1),
            0,
            58,
            Some(true),
            true
        ));
        assert!(fan_channel_exceeds_wmi_deadband(
            Some(99),
            100,
            58,
            Some(false),
            false
        ));
        // Latch edge triggers write even at identical speed
        assert!(fan_channel_exceeds_wmi_deadband(
            Some(10),
            10,
            58,
            Some(true),
            false
        ));
    }

    #[test]
    fn guard_disabled_never_engages_and_immediately_releases_active_guard() {
        let mut g = ThermalSafetyGuard::new();
        let disabled = ThermalGuardConfig {
            enabled: false,
            ..Default::default()
        };
        for step in 0..15 {
            assert_eq!(
                g.evaluate(
                    disabled,
                    FanMode::Auto,
                    Some(98.0),
                    Some(90.0),
                    Some(60.0),
                    Some(90.0),
                    &[0, 0],
                    step as f64,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(!g.is_active());

        // Engage under enabled config, then disable -> releases on next tick
        let enabled = ThermalGuardConfig::default();
        assert_eq!(
            g.evaluate(
                enabled,
                FanMode::Manual,
                Some(97.0),
                Some(70.0),
                Some(42.0),
                Some(75.0),
                &[4000, 4000],
                20.0,
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                enabled,
                FanMode::Manual,
                Some(97.0),
                Some(70.0),
                Some(42.0),
                Some(75.0),
                &[4000, 4000],
                30.5,
            ),
            ThermalGuardDecision::EngageEmergencyMax("CPU >= 95°C for 10s".to_string())
        );
        assert!(g.is_active());

        assert_eq!(
            g.evaluate(
                disabled,
                FanMode::Max,
                Some(97.0),
                Some(70.0),
                Some(42.0),
                Some(75.0),
                &[5800, 5800],
                31.0,
            ),
            ThermalGuardDecision::ReleaseEmergency
        );
        assert!(!g.is_active());
    }

    #[test]
    fn guard_auto_mode_ignores_quiet_bios_rpm_and_catches_stalled_fans_after_10s() {
        let mut g = ThermalSafetyGuard::new();
        let cfg = ThermalGuardConfig::default();

        // 1500 RPM at 86C CPU in BIOS Auto (above 1200 RPM stall threshold) must NOT false-trip
        for t in [0.0, 3.0, 6.0, 9.0, 12.0] {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::Auto,
                    Some(86.0),
                    Some(75.0),
                    Some(48.0),
                    Some(45.0),
                    &[1500, 1500],
                    t,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(!g.is_active());

        // Truly stalled fans (< 1200 RPM) under heavy thermal load in Auto engage only after 10s
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(91.0),
                Some(78.0),
                Some(50.0),
                Some(65.0),
                &[800, 800],
                20.0,
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(91.0),
                Some(78.0),
                Some(50.0),
                Some(65.0),
                &[800, 800],
                26.0,
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(91.0),
                Some(78.0),
                Some(50.0),
                Some(65.0),
                &[800, 800],
                30.5,
            ),
            ThermalGuardDecision::EngageEmergencyMax(
                "Fan < 1800 RPM under thermal load".to_string()
            )
        );
    }

    #[test]
    fn guard_custom_gpu_chassis_thresholds_and_hysteresis_release() {
        let mut g = ThermalSafetyGuard::new();
        let cfg = ThermalGuardConfig {
            gpu_threshold_c: 90,
            chassis_threshold_c: 60,
            release_hysteresis_c: 6,
            monitor_low_rpm: false,
            ..Default::default()
        };

        // At GPU 88C and Chassis 57C (below custom 90C / 60C), guard stays idle
        for t in [0.0, 3.0, 6.0, 9.0] {
            assert_eq!(
                g.evaluate(
                    cfg,
                    FanMode::Auto,
                    Some(76.0),
                    Some(88.0),
                    Some(57.0),
                    Some(40.0),
                    &[3800, 3800],
                    t,
                ),
                ThermalGuardDecision::NoChange
            );
        }
        assert!(!g.is_active());

        // Cross custom GPU >= 90C for 5s -> engages
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(76.0),
                Some(90.0),
                Some(55.0),
                Some(40.0),
                &[4200, 4200],
                10.0,
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(76.0),
                Some(90.0),
                Some(55.0),
                Some(40.0),
                &[4200, 4200],
                15.5,
            ),
            ThermalGuardDecision::EngageEmergencyMax("GPU >= 90°C for 5s".to_string())
        );

        // GPU 84C / Chassis 56C (<= 90 - 6 = 84C and <= 60 - 3 = 57C) releases after 5s
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(74.0),
                Some(84.0),
                Some(56.0),
                Some(35.0),
                &[5000, 5000],
                20.0,
            ),
            ThermalGuardDecision::NoChange
        );
        assert_eq!(
            g.evaluate(
                cfg,
                FanMode::Auto,
                Some(74.0),
                Some(84.0),
                Some(56.0),
                Some(35.0),
                &[5000, 5000],
                25.5,
            ),
            ThermalGuardDecision::ReleaseEmergency
        );
    }
}
