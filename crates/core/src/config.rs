use crate::app_profiles::{normalize_exe_name, AppProfilesConfig};
use crate::error::{OmvixError, Result};
use crate::logging::LogConfig;
use crate::models::{
    BatteryChargeMode, CpuBoostMode, FanCurve, FanCurvePreset, FanMode, GpuMode, PerformanceMode,
    RgbColor,
};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::thermal::{
    DEFAULT_GUARD_CHASSIS_TEMP_C, DEFAULT_GUARD_CPU_TEMP_C, DEFAULT_GUARD_GPU_TEMP_C,
    DEFAULT_GUARD_RELEASE_HYSTERESIS_C, DEFAULT_GUARD_SUSTAIN_SECS, MAX_GUARD_CHASSIS_TEMP_C,
    MAX_GUARD_CPU_TEMP_C, MAX_GUARD_GPU_TEMP_C, MAX_GUARD_RELEASE_HYSTERESIS_C,
    MAX_GUARD_SUSTAIN_SECS, MIN_GUARD_CHASSIS_TEMP_C, MIN_GUARD_CPU_TEMP_C, MIN_GUARD_GPU_TEMP_C,
    MIN_GUARD_RELEASE_HYSTERESIS_C, MIN_GUARD_SUSTAIN_SECS,
};

pub const CURRENT_CONFIG_VERSION: u32 = 9;
pub const DEFAULT_TRAVEL_CHARGE_DURATION_SECS: i64 = 12 * 3600;

const fn default_card_radius() -> u8 {
    6
}

const fn default_control_radius() -> u8 {
    5
}

const fn default_border_width_x10() -> u8 {
    10
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomThemeConfig {
    pub name: String,
    pub dark_base: bool,
    pub accent: [u8; 3],
    pub canvas_bg: [u8; 3],
    pub sidebar_bg: [u8; 3],
    pub card_bg: [u8; 3],
    pub card_border: [u8; 3],
    pub text_primary: [u8; 3],
    pub text_muted: [u8; 3],
    pub control_bg: [u8; 3],
    pub control_hover_bg: [u8; 3],
    pub status_ok: [u8; 3],
    pub status_warn: [u8; 3],
    pub status_err: [u8; 3],
    #[serde(default = "default_card_radius")]
    pub card_radius: u8,
    #[serde(default = "default_control_radius")]
    pub control_radius: u8,
    #[serde(default = "default_border_width_x10")]
    pub border_width_x10: u8,
}

impl Default for CustomThemeConfig {
    fn default() -> Self {
        Self::preset_dark_slate()
    }
}

type ExtendedThemeColors = ([u8; 3], [u8; 3], [u8; 3], [u8; 3], [u8; 3], [u8; 3]);

impl CustomThemeConfig {
    /// Derives cohesive muted text, control surface, and status colors from a core theme palette.
    pub fn derive_extended_colors(
        dark_base: bool,
        card_bg: [u8; 3],
        text_primary: [u8; 3],
    ) -> ExtendedThemeColors {
        let blend = |a: [u8; 3], b: [u8; 3], num: u16, den: u16| -> [u8; 3] {
            [
                ((u16::from(a[0]) * num + u16::from(b[0]) * (den - num)) / den) as u8,
                ((u16::from(a[1]) * num + u16::from(b[1]) * (den - num)) / den) as u8,
                ((u16::from(a[2]) * num + u16::from(b[2]) * (den - num)) / den) as u8,
            ]
        };
        let shift = |c: [u8; 3], delta: i16| -> [u8; 3] {
            [
                (i16::from(c[0]) + delta).clamp(0, 255) as u8,
                (i16::from(c[1]) + delta).clamp(0, 255) as u8,
                (i16::from(c[2]) + delta).clamp(0, 255) as u8,
            ]
        };
        let text_muted = blend(text_primary, card_bg, 65, 100);
        if dark_base {
            (
                text_muted,
                shift(card_bg, 8),
                shift(card_bg, 22),
                [34, 197, 94],
                [245, 158, 11],
                [239, 68, 68],
            )
        } else {
            (
                text_muted,
                shift(card_bg, -14),
                shift(card_bg, -26),
                [22, 163, 74],
                [217, 119, 6],
                [220, 38, 38],
            )
        }
    }

    pub fn preset_dark_slate() -> Self {
        Self {
            name: "Dark Graphite".to_string(),
            dark_base: true,
            accent: [0, 180, 216],
            canvas_bg: [22, 22, 24],
            sidebar_bg: [18, 18, 20],
            card_bg: [31, 31, 34],
            card_border: [52, 52, 57],
            text_primary: [238, 238, 240],
            text_muted: [152, 156, 166],
            control_bg: [39, 39, 43],
            control_hover_bg: [53, 53, 59],
            status_ok: [34, 197, 94],
            status_warn: [245, 158, 11],
            status_err: [239, 68, 68],
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: default_border_width_x10(),
        }
    }

    /// Detects the pre-v0.3 bluish "Dark Slate" default palette for seamless migration
    /// to neutral charcoal without overwriting user-customized themes.
    pub fn is_legacy_bluish_dark_slate(&self) -> bool {
        self.canvas_bg == [15, 20, 27]
            && self.card_bg == [22, 29, 39]
            && self.card_border == [38, 49, 64]
    }

    pub fn preset_clean_light() -> Self {
        Self {
            name: "Clean Light".to_string(),
            dark_base: false,
            accent: [2, 132, 199],
            canvas_bg: [244, 246, 249],
            sidebar_bg: [235, 240, 246],
            card_bg: [255, 255, 255],
            card_border: [216, 223, 232],
            text_primary: [24, 32, 44],
            text_muted: [96, 108, 124],
            control_bg: [241, 245, 249],
            control_hover_bg: [226, 232, 240],
            status_ok: [22, 163, 74],
            status_warn: [217, 119, 6],
            status_err: [220, 38, 38],
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: default_border_width_x10(),
        }
    }

    pub fn preset_omen_crimson() -> Self {
        Self {
            name: "OMEN Crimson".to_string(),
            dark_base: true,
            accent: [230, 57, 70],
            canvas_bg: [16, 14, 18],
            sidebar_bg: [12, 10, 14],
            card_bg: [26, 21, 28],
            card_border: [58, 36, 46],
            text_primary: [244, 238, 242],
            text_muted: [168, 150, 160],
            control_bg: [36, 29, 39],
            control_hover_bg: [50, 39, 53],
            status_ok: [34, 197, 94],
            status_warn: [245, 158, 11],
            status_err: [248, 81, 92],
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: default_border_width_x10(),
        }
    }

    pub fn preset_emerald_matrix() -> Self {
        Self {
            name: "Emerald Matrix".to_string(),
            dark_base: true,
            accent: [16, 185, 129],
            canvas_bg: [11, 18, 16],
            sidebar_bg: [9, 14, 13],
            card_bg: [18, 29, 26],
            card_border: [31, 56, 48],
            text_primary: [228, 244, 238],
            text_muted: [140, 174, 162],
            control_bg: [26, 40, 36],
            control_hover_bg: [38, 56, 50],
            status_ok: [52, 211, 153],
            status_warn: [245, 158, 11],
            status_err: [239, 68, 68],
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: default_border_width_x10(),
        }
    }

    pub fn preset_midnight_violet() -> Self {
        Self {
            name: "Midnight Violet".to_string(),
            dark_base: true,
            accent: [139, 92, 246],
            canvas_bg: [15, 14, 24],
            sidebar_bg: [12, 11, 20],
            card_bg: [24, 22, 38],
            card_border: [48, 42, 74],
            text_primary: [238, 236, 248],
            text_muted: [156, 152, 184],
            control_bg: [34, 31, 52],
            control_hover_bg: [48, 44, 72],
            status_ok: [34, 197, 94],
            status_warn: [245, 158, 11],
            status_err: [244, 63, 94],
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: default_border_width_x10(),
        }
    }

    pub fn preset_high_contrast() -> Self {
        Self {
            name: "High Contrast".to_string(),
            dark_base: true,
            accent: [255, 224, 51],
            canvas_bg: [0, 0, 0],
            sidebar_bg: [0, 0, 0],
            card_bg: [12, 12, 14],
            card_border: [220, 220, 225],
            text_primary: [255, 255, 255],
            text_muted: [204, 204, 212],
            control_bg: [24, 24, 28],
            control_hover_bg: [44, 44, 52],
            status_ok: [74, 222, 128],
            status_warn: [250, 204, 21],
            status_err: [248, 113, 113],
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: 15,
        }
    }

    pub fn is_high_contrast(&self) -> bool {
        self.canvas_bg == [0, 0, 0] && self.text_primary == [255, 255, 255]
    }

    pub fn presets() -> Vec<Self> {
        vec![
            Self::preset_dark_slate(),
            Self::preset_clean_light(),
            Self::preset_omen_crimson(),
            Self::preset_emerald_matrix(),
            Self::preset_midnight_violet(),
            Self::preset_high_contrast(),
        ]
    }

    fn apply_legacy_extended_migration(&mut self) {
        for preset in Self::presets() {
            if self.dark_base == preset.dark_base
                && self.accent == preset.accent
                && self.canvas_bg == preset.canvas_bg
                && self.sidebar_bg == preset.sidebar_bg
                && self.card_bg == preset.card_bg
                && self.card_border == preset.card_border
                && self.text_primary == preset.text_primary
            {
                self.text_muted = preset.text_muted;
                self.control_bg = preset.control_bg;
                self.control_hover_bg = preset.control_hover_bg;
                self.status_ok = preset.status_ok;
                self.status_warn = preset.status_warn;
                self.status_err = preset.status_err;
                return;
            }
        }
        let dflt = Self::preset_dark_slate();
        let has_default_ext = self.text_muted == dflt.text_muted
            && self.control_bg == dflt.control_bg
            && self.control_hover_bg == dflt.control_hover_bg
            && self.status_ok == dflt.status_ok
            && self.status_warn == dflt.status_warn
            && self.status_err == dflt.status_err;
        if has_default_ext
            && (!self.dark_base
                || self.card_bg != dflt.card_bg
                || self.text_primary != dflt.text_primary)
        {
            let (muted, ctrl, hover, ok, warn, err) =
                Self::derive_extended_colors(self.dark_base, self.card_bg, self.text_primary);
            self.text_muted = muted;
            self.control_bg = ctrl;
            self.control_hover_bg = hover;
            self.status_ok = ok;
            self.status_warn = warn;
            self.status_err = err;
        }
    }

    /// Encodes this theme into a compact shareable ASCII code (`OMVIX2|...`).
    pub fn encode_share_code(&self) -> String {
        let mode = if self.dark_base { "D" } else { "L" };
        let clean_name = self.name.replace(['|', '\r', '\n'], " ").trim().to_string();
        let display_name = if clean_name.is_empty() {
            "Custom".to_string()
        } else {
            clean_name
        };
        let card_r = self.card_radius.clamp(0, 14);
        let ctrl_r = self.control_radius.clamp(0, 12);
        let border_w = self.border_width_x10.clamp(5, 25);
        let has_custom_shape = card_r != default_card_radius()
            || ctrl_r != default_control_radius()
            || border_w != default_border_width_x10();
        if has_custom_shape {
            format!(
                "OMVIX2|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|shape={},{},{}|{}",
                mode,
                rgb_to_hex(self.accent),
                rgb_to_hex(self.canvas_bg),
                rgb_to_hex(self.sidebar_bg),
                rgb_to_hex(self.card_bg),
                rgb_to_hex(self.card_border),
                rgb_to_hex(self.text_primary),
                rgb_to_hex(self.text_muted),
                rgb_to_hex(self.control_bg),
                rgb_to_hex(self.control_hover_bg),
                rgb_to_hex(self.status_ok),
                rgb_to_hex(self.status_warn),
                rgb_to_hex(self.status_err),
                card_r,
                ctrl_r,
                border_w,
                display_name
            )
        } else {
            format!(
                "OMVIX2|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                mode,
                rgb_to_hex(self.accent),
                rgb_to_hex(self.canvas_bg),
                rgb_to_hex(self.sidebar_bg),
                rgb_to_hex(self.card_bg),
                rgb_to_hex(self.card_border),
                rgb_to_hex(self.text_primary),
                rgb_to_hex(self.text_muted),
                rgb_to_hex(self.control_bg),
                rgb_to_hex(self.control_hover_bg),
                rgb_to_hex(self.status_ok),
                rgb_to_hex(self.status_warn),
                rgb_to_hex(self.status_err),
                display_name
            )
        }
    }

    /// Decodes an `OMVIX2|...`, legacy `OMVIX1|...`, or raw JSON `CustomThemeConfig`.
    pub fn decode_share_code(raw: &str) -> Result<Self> {
        const MAX_THEME_SHARE_CODE_BYTES: usize = 16 * 1024;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(OmvixError::Config("Theme share code is empty".to_string()));
        }
        if trimmed.len() > MAX_THEME_SHARE_CODE_BYTES {
            return Err(OmvixError::Config(
                "Theme share code exceeds maximum allowed length".to_string(),
            ));
        }

        if trimmed.starts_with('{') {
            let val: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|e| OmvixError::Config(format!("Invalid theme JSON: {e}")))?;
            let has_control_bg = val.get("control_bg").is_some();
            let mut decoded: CustomThemeConfig = serde_json::from_value(val)
                .map_err(|e| OmvixError::Config(format!("Invalid theme JSON: {e}")))?;
            if !has_control_bg {
                decoded.apply_legacy_extended_migration();
            }
            let trimmed_name = decoded.name.trim();
            decoded.name = if trimmed_name.is_empty() {
                "Imported Theme".to_string()
            } else {
                trimmed_name.to_string()
            };
            decoded.card_radius = decoded.card_radius.clamp(0, 14);
            decoded.control_radius = decoded.control_radius.clamp(0, 12);
            decoded.border_width_x10 = decoded.border_width_x10.clamp(5, 25);
            return Ok(decoded);
        }

        let parts: Vec<&str> = trimmed.split('|').collect();
        let version_tag = parts.first().copied().unwrap_or("");
        if version_tag != "OMVIX1" && version_tag != "OMVIX2" {
            return Err(OmvixError::Config(
                "Invalid theme code format (expected OMVIX2|..., OMVIX1|..., or JSON)".to_string(),
            ));
        }

        let dark_base = match parts.get(1).copied().unwrap_or("") {
            "D" | "d" | "dark" | "1" | "true" => true,
            "L" | "l" | "light" | "0" | "false" => false,
            other => {
                return Err(OmvixError::Config(format!(
                    "Invalid theme base flag `{other}` (expected D or L)"
                )));
            }
        };

        if version_tag == "OMVIX2" {
            if parts.len() < 15 {
                return Err(OmvixError::Config(
                    "Invalid OMVIX2 theme code format (expected 15 fields)".to_string(),
                ));
            }
            let accent = hex_to_rgb(parts[2])?;
            let canvas_bg = hex_to_rgb(parts[3])?;
            let sidebar_bg = hex_to_rgb(parts[4])?;
            let card_bg = hex_to_rgb(parts[5])?;
            let card_border = hex_to_rgb(parts[6])?;
            let text_primary = hex_to_rgb(parts[7])?;
            let text_muted = hex_to_rgb(parts[8])?;
            let control_bg = hex_to_rgb(parts[9])?;
            let control_hover_bg = hex_to_rgb(parts[10])?;
            let status_ok = hex_to_rgb(parts[11])?;
            let status_warn = hex_to_rgb(parts[12])?;
            let status_err = hex_to_rgb(parts[13])?;
            let (card_radius, control_radius, border_width_x10, name_start) =
                if parts.len() >= 16 && parts[14].starts_with("shape=") {
                    let mut nums = parts[14].trim_start_matches("shape=").split(',');
                    let parse_u8 = |s: Option<&str>, dflt: u8, lo: u8, hi: u8| -> u8 {
                        s.and_then(|v| v.parse::<u8>().ok())
                            .unwrap_or(dflt)
                            .clamp(lo, hi)
                    };
                    (
                        parse_u8(nums.next(), default_card_radius(), 0, 14),
                        parse_u8(nums.next(), default_control_radius(), 0, 12),
                        parse_u8(nums.next(), default_border_width_x10(), 5, 25),
                        15usize,
                    )
                } else {
                    (
                        default_card_radius(),
                        default_control_radius(),
                        default_border_width_x10(),
                        14usize,
                    )
                };
            let name = parts[name_start..].join("|").trim().to_string();
            let final_name = if name.is_empty() {
                "Imported Theme".to_string()
            } else {
                name
            };
            return Ok(Self {
                name: final_name,
                dark_base,
                accent,
                canvas_bg,
                sidebar_bg,
                card_bg,
                card_border,
                text_primary,
                text_muted,
                control_bg,
                control_hover_bg,
                status_ok,
                status_warn,
                status_err,
                card_radius,
                control_radius,
                border_width_x10,
            });
        }

        if parts.len() < 8 {
            return Err(OmvixError::Config(
                "Invalid OMVIX1 theme code format (expected 8+ fields)".to_string(),
            ));
        }

        let accent = hex_to_rgb(parts[2])?;
        let canvas_bg = hex_to_rgb(parts[3])?;
        let sidebar_bg = hex_to_rgb(parts[4])?;
        let card_bg = hex_to_rgb(parts[5])?;
        let card_border = hex_to_rgb(parts[6])?;
        let text_primary = hex_to_rgb(parts[7])?;
        let name = parts
            .get(8)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Imported Theme")
            .to_string();
        let (text_muted, control_bg, control_hover_bg, status_ok, status_warn, status_err) =
            Self::derive_extended_colors(dark_base, card_bg, text_primary);

        let mut theme = Self {
            name,
            dark_base,
            accent,
            canvas_bg,
            sidebar_bg,
            card_bg,
            card_border,
            text_primary,
            text_muted,
            control_bg,
            control_hover_bg,
            status_ok,
            status_warn,
            status_err,
            card_radius: default_card_radius(),
            control_radius: default_control_radius(),
            border_width_x10: default_border_width_x10(),
        };
        theme.apply_legacy_extended_migration();
        Ok(theme)
    }
}

fn rgb_to_hex(rgb: [u8; 3]) -> String {
    format!("{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn hex_to_rgb(s: &str) -> Result<[u8; 3]> {
    let hex = s.trim().trim_start_matches('#');
    if !hex.is_ascii() || hex.len() != 6 {
        return Err(OmvixError::Config(format!(
            "Invalid RGB hex color `{s}` (expected 6 hex chars)"
        )));
    }
    let r = u8::from_str_radix(&hex[0..2], 16)
        .map_err(|e| OmvixError::Config(format!("Invalid red hex in `{s}`: {e}")))?;
    let g = u8::from_str_radix(&hex[2..4], 16)
        .map_err(|e| OmvixError::Config(format!("Invalid green hex in `{s}`: {e}")))?;
    let b = u8::from_str_radix(&hex[4..6], 16)
        .map_err(|e| OmvixError::Config(format!("Invalid blue hex in `{s}`: {e}")))?;
    Ok([r, g, b])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BatteryProfile {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub stop_threshold_pct: u8,
    pub start_threshold_pct: u8,
    pub mode: BatteryChargeMode,
    pub builtin: bool,
}

impl Default for BatteryProfile {
    fn default() -> Self {
        Self {
            id: "balanced".to_string(),
            name: "Balanced".to_string(),
            enabled: true,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            mode: BatteryChargeMode::Inhibit,
            builtin: false,
        }
    }
}

impl BatteryProfile {
    pub fn builtins() -> Vec<Self> {
        vec![
            Self {
                id: "desktop".to_string(),
                name: "Desktop (60%)".to_string(),
                enabled: true,
                stop_threshold_pct: 60,
                start_threshold_pct: 55,
                mode: BatteryChargeMode::Inhibit,
                builtin: true,
            },
            Self {
                id: "balanced".to_string(),
                name: "Balanced (80%)".to_string(),
                enabled: true,
                stop_threshold_pct: 80,
                start_threshold_pct: 75,
                mode: BatteryChargeMode::Inhibit,
                builtin: true,
            },
            Self {
                id: "travel".to_string(),
                name: "Travel (90%)".to_string(),
                enabled: true,
                stop_threshold_pct: 90,
                start_threshold_pct: 85,
                mode: BatteryChargeMode::Inhibit,
                builtin: true,
            },
            Self {
                id: "full".to_string(),
                name: "Full Charge (100%)".to_string(),
                enabled: false,
                stop_threshold_pct: 100,
                start_threshold_pct: 95,
                mode: BatteryChargeMode::Auto,
                builtin: true,
            },
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub language: String,
    pub minimize_to_tray_on_close: bool,
    pub start_minimized: bool,
    pub start_with_windows: bool,
    pub show_tray_notice_on_close: bool,
    pub dock_bottom_right: bool,
    pub hide_on_focus_loss: bool,
    pub experimental_board_id: Option<String>,
    pub first_run_completed: bool,
    pub theme: String,
    pub font_scale_pct: u8,
    pub telemetry_interval_ms: u64,
    pub auto_check_updates: bool,
    pub allow_unsigned_sha256_updates: bool,
    pub custom_theme: CustomThemeConfig,
    pub custom_themes: Vec<CustomThemeConfig>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "tr".to_string(),
            minimize_to_tray_on_close: true,
            start_minimized: false,
            start_with_windows: false,
            show_tray_notice_on_close: true,
            dock_bottom_right: true,
            hide_on_focus_loss: false,
            experimental_board_id: None,
            first_run_completed: false,
            theme: "dark".to_string(),
            font_scale_pct: 100,
            telemetry_interval_ms: 1000,
            auto_check_updates: true,
            allow_unsigned_sha256_updates: false,
            custom_theme: CustomThemeConfig::preset_dark_slate(),
            custom_themes: Vec::new(),
        }
    }
}

fn default_restore_fan_on_startup() -> bool {
    true
}

fn default_guard_enabled() -> bool {
    true
}

fn default_guard_gpu_temp_c() -> u8 {
    DEFAULT_GUARD_GPU_TEMP_C
}

fn default_guard_chassis_temp_c() -> u8 {
    DEFAULT_GUARD_CHASSIS_TEMP_C
}

fn default_guard_release_hysteresis_c() -> u8 {
    DEFAULT_GUARD_RELEASE_HYSTERESIS_C
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThermalFanConfig {
    pub performance_mode: PerformanceMode,
    pub fan_mode: FanMode,
    pub gpu_fan_mode: FanMode,
    pub manual_speed_pct: u8,
    pub gpu_manual_speed_pct: u8,
    pub custom_curve: FanCurve,
    pub gpu_custom_curve: FanCurve,
    pub link_cpu_gpu_fans: bool,
    pub keep_alive_enabled: bool,
    pub keep_alive_interval_secs: u64,
    #[serde(default = "default_guard_enabled")]
    pub guard_enabled: bool,
    pub guard_cpu_temp_c: u8,
    #[serde(default = "default_guard_gpu_temp_c")]
    pub guard_gpu_temp_c: u8,
    #[serde(default = "default_guard_chassis_temp_c")]
    pub guard_chassis_temp_c: u8,
    pub guard_sustain_secs: u8,
    #[serde(default = "default_guard_release_hysteresis_c")]
    pub guard_release_hysteresis_c: u8,
    #[serde(default = "default_guard_enabled")]
    pub guard_monitor_low_rpm: bool,
    #[serde(default = "default_guard_enabled")]
    pub guard_allow_auto_override: bool,
    pub sync_windows_power_mode: bool,
    #[serde(default = "default_restore_fan_on_startup")]
    pub restore_fan_on_startup: bool,
}

impl Default for ThermalFanConfig {
    fn default() -> Self {
        Self {
            performance_mode: PerformanceMode::Balanced,
            fan_mode: FanMode::Auto,
            gpu_fan_mode: FanMode::Auto,
            manual_speed_pct: 50,
            gpu_manual_speed_pct: 50,
            custom_curve: FanCurve::default(),
            gpu_custom_curve: FanCurve::default(),
            link_cpu_gpu_fans: false,
            keep_alive_enabled: true,
            keep_alive_interval_secs: 45,
            guard_enabled: true,
            guard_cpu_temp_c: DEFAULT_GUARD_CPU_TEMP_C,
            guard_gpu_temp_c: DEFAULT_GUARD_GPU_TEMP_C,
            guard_chassis_temp_c: DEFAULT_GUARD_CHASSIS_TEMP_C,
            guard_sustain_secs: DEFAULT_GUARD_SUSTAIN_SECS,
            guard_release_hysteresis_c: DEFAULT_GUARD_RELEASE_HYSTERESIS_C,
            guard_monitor_low_rpm: true,
            guard_allow_auto_override: true,
            sync_windows_power_mode: true,
            restore_fan_on_startup: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BatteryConfig {
    pub enabled: bool,
    pub mode: BatteryChargeMode,
    pub stop_threshold_pct: u8,
    pub start_threshold_pct: u8,
    pub hold_when_shutdown: bool,
    pub one_time_full_charge: bool,
    pub travel_charge_until_utc: Option<i64>,
    pub active_profile_id: Option<String>,
    pub custom_profiles: Vec<BatteryProfile>,
}

impl Default for BatteryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: true,
            one_time_full_charge: false,
            travel_charge_until_utc: None,
            active_profile_id: None,
            custom_profiles: Vec::new(),
        }
    }
}

impl BatteryConfig {
    pub fn enable_travel_charge(&mut self, now_utc: i64) {
        self.one_time_full_charge = true;
        self.travel_charge_until_utc =
            Some(now_utc.saturating_add(DEFAULT_TRAVEL_CHARGE_DURATION_SECS));
    }

    pub fn clear_travel_charge(&mut self) {
        self.one_time_full_charge = false;
        self.travel_charge_until_utc = None;
    }

    pub fn is_travel_charge_active(&self, now_utc: i64) -> bool {
        match self.travel_charge_until_utc {
            Some(until) => self.one_time_full_charge && now_utc < until,
            None => self.one_time_full_charge,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingProfile {
    pub id: String,
    pub name: String,
    pub brightness_pct: u8,
    pub zones: [RgbColor; 4],
    #[serde(default)]
    pub builtin: bool,
}

impl LightingProfile {
    pub fn builtins() -> Vec<LightingProfile> {
        let solid = |id: &str, name: &str, r: u8, g: u8, b: u8| LightingProfile {
            id: id.to_string(),
            name: name.to_string(),
            brightness_pct: 100,
            zones: [RgbColor { r, g, b }; 4],
            builtin: true,
        };
        vec![
            solid("cyan", "Cyan", 0, 180, 216),
            solid("white", "White", 245, 245, 255),
            solid("crimson", "Crimson", 220, 38, 38),
            solid("emerald", "Emerald", 34, 197, 94),
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LightingConfig {
    pub enabled: bool,
    pub brightness_pct: u8,
    pub zones: [RgbColor; 4],
    pub active_profile_id: Option<String>,
    pub custom_profiles: Vec<LightingProfile>,
}

impl Default for LightingConfig {
    fn default() -> Self {
        let default_color = RgbColor::default();
        Self {
            enabled: true,
            brightness_pct: 100,
            zones: [default_color; 4],
            active_profile_id: None,
            custom_profiles: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoProfileConfig {
    pub enabled: bool,
    pub ac_performance_mode: PerformanceMode,
    pub dc_performance_mode: PerformanceMode,
    pub ac_fan_mode: Option<FanMode>,
    pub dc_fan_mode: Option<FanMode>,
    pub ac_curve_preset: Option<FanCurvePreset>,
    pub dc_curve_preset: Option<FanCurvePreset>,
    pub ac_refresh_hz: Option<u32>,
    pub dc_refresh_hz: Option<u32>,
    pub dim_keyboard_on_battery: bool,
}

impl Default for AutoProfileConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ac_performance_mode: PerformanceMode::Balanced,
            dc_performance_mode: PerformanceMode::Quiet,
            ac_fan_mode: None,
            dc_fan_mode: None,
            ac_curve_preset: None,
            dc_curve_preset: None,
            ac_refresh_hz: None,
            dc_refresh_hz: Some(60),
            dim_keyboard_on_battery: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum OmenKeyAction {
    #[default]
    ToggleWindow,
    CyclePerformanceMode,
    LaunchCustomCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub capture_omen_key: bool,
    pub omen_key_action: OmenKeyAction,
    pub custom_command: String,
    pub custom_args: String,
    pub global_toggle_shortcut: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            capture_omen_key: true,
            omen_key_action: OmenKeyAction::ToggleWindow,
            custom_command: String::new(),
            custom_args: String::new(),
            global_toggle_shortcut: "Ctrl+Shift+O".to_string(),
        }
    }
}

/// Splits a legacy combined `custom_command` string into `(executable_or_lnk_path, args)`.
pub fn split_legacy_command(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }

    if let Some(after_quote) = trimmed.strip_prefix('"') {
        if let Some(end_quote) = after_quote.find('"') {
            let path = after_quote[..end_quote].trim().to_string();
            let args = after_quote[end_quote + 1..].trim().to_string();
            return (path, args);
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    for ext in [".exe", ".lnk"] {
        let mut search_from = 0usize;
        while let Some(rel) = lower[search_from..].find(ext) {
            let idx = search_from + rel + ext.len();
            if idx == trimmed.len() {
                return (trimmed.to_string(), String::new());
            }
            if trimmed[idx..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_whitespace())
            {
                return (
                    trimmed[..idx].trim().to_string(),
                    trimmed[idx..].trim().to_string(),
                );
            }
            search_from = idx;
        }
    }

    match trimmed.split_once(|c: char| c.is_ascii_whitespace()) {
        Some((head, tail)) => (head.trim().to_string(), tail.trim().to_string()),
        None => (trimmed.to_string(), String::new()),
    }
}

/// Validates syntactic safety of a custom command target path: non-empty, `.exe` or `.lnk`,
/// non-interpreter, without control characters, quotes, or shell chaining operators.
pub fn is_valid_custom_command_syntax(path: &str) -> bool {
    const DISALLOWED_INTERPRETERS: &[&str] = &[
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "wscript.exe",
        "cscript.exe",
        "mshta.exe",
        "rundll32.exe",
        "regsvr32.exe",
    ];
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '&' | '|' | ';' | '<' | '>' | '`'))
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let valid_ext = (lower.ends_with(".exe") && lower.len() > 4)
        || (lower.ends_with(".lnk") && lower.len() > 4);
    if !valid_ext {
        return false;
    }
    let base = lower.rsplit(['\\', '/']).next().unwrap_or(&lower);
    !DISALLOWED_INTERPRETERS.contains(&base)
}

fn has_shell_chaining_operator(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '&' | '|' | ';' | '<' | '>' | '`'))
}

fn is_safe_custom_log_dir(dir: &Path) -> bool {
    use std::path::Component;

    let raw = dir.as_os_str().to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    if trimmed.starts_with(r"\\") || !dir.is_absolute() {
        return false;
    }
    if dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let lower = trimmed.replace('/', "\\").to_ascii_lowercase();
    let without_drive = lower
        .strip_prefix(|c: char| c.is_ascii_alphabetic())
        .and_then(|s| s.strip_prefix(':'))
        .unwrap_or(&lower);
    for forbidden in [
        r"\windows",
        r"\program files",
        r"\program files (x86)",
        r"\programdata",
        r"\users\public",
    ] {
        if without_drive == forbidden || without_drive.starts_with(&format!("{forbidden}\\")) {
            return false;
        }
    }
    !crate::is_path_reparse_or_symlink(dir) && !crate::has_reparse_or_symlink_ancestor(dir)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TuningConfig {
    pub preferred_gpu_mode: Option<GpuMode>,
    pub cpu_boost_mode: Option<CpuBoostMode>,
    pub pl1_watts: Option<u16>,
    pub pl2_watts: Option<u16>,
    pub tcc_temp_limit_c: Option<u8>,
    pub core_undervolt_mv: Option<i16>,
    pub use_pawn_io_if_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default)]
    pub config_version: u32,
    pub general: GeneralConfig,
    pub logging: LogConfig,
    pub thermal_fan: ThermalFanConfig,
    pub battery: BatteryConfig,
    pub lighting: LightingConfig,
    pub auto_profile: AutoProfileConfig,
    pub app_profiles: AppProfilesConfig,
    pub hotkeys: HotkeyConfig,
    pub tuning: TuningConfig,
    pub overlay: crate::overlay::OverlayConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            general: GeneralConfig::default(),
            logging: LogConfig::default(),
            thermal_fan: ThermalFanConfig::default(),
            battery: BatteryConfig::default(),
            lighting: LightingConfig::default(),
            auto_profile: AutoProfileConfig::default(),
            app_profiles: AppProfilesConfig::default(),
            hotkeys: HotkeyConfig::default(),
            tuning: TuningConfig::default(),
            overlay: crate::overlay::OverlayConfig::default(),
        }
    }
}

/// Outcome of loading `config.toml`, preserving unreadable corrupt files under `.bad-<stamp>`.
#[derive(Debug, Clone)]
pub struct ConfigLoadOutcome {
    pub config: AppConfig,
    pub warnings: Vec<String>,
    pub corrupt_backup: Option<PathBuf>,
    pub load_failed: bool,
    pub load_error: Option<String>,
}

/// Builds `<file>.bad-<stamp>` in the same directory as `path`, sanitizing `stamp`.
pub fn corrupt_backup_path(path: &Path, stamp: &str) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".to_string());
    let clean_stamp: String = stamp
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    let safe_stamp = if clean_stamp.is_empty() {
        "corrupt"
    } else {
        clean_stamp.as_str()
    };
    let candidate = format!("{file_name}.bad-{safe_stamp}");
    match path.parent() {
        Some(parent) => parent.join(candidate),
        None => PathBuf::from(candidate),
    }
}

fn allocate_corrupt_backup_path(path: &Path, stamp: &str) -> PathBuf {
    let primary = corrupt_backup_path(path, stamp);
    if !primary.exists() {
        return primary;
    }
    for idx in 1..=99u32 {
        let candidate = corrupt_backup_path(path, &format!("{stamp}-{idx}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    primary
}

impl AppConfig {
    pub fn default_config_path() -> PathBuf {
        let fallback = {
            #[cfg(target_os = "windows")]
            if let Some(app_data) = std::env::var_os("APPDATA") {
                PathBuf::from(app_data).join("OmvixHub").join("config.toml")
            } else if let Some(dirs) = ProjectDirs::from("io", "omvix", "OmvixHub") {
                dirs.config_dir().join("config.toml")
            } else {
                PathBuf::from("omvix-config.toml")
            }
            #[cfg(not(target_os = "windows"))]
            if let Some(dirs) = ProjectDirs::from("io", "omvix", "OmvixHub") {
                dirs.config_dir().join("config.toml")
            } else {
                PathBuf::from("omvix-config.toml")
            }
        };

        crate::portable::resolve_config_path_for_exe(
            std::env::current_exe().ok().as_deref(),
            fallback,
        )
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let (cfg, _warnings) = Self::load_from_path_with_warnings(path)?;
        Ok(cfg)
    }

    /// Loads `config.toml`, quarantining unreadable corrupt files to `config.toml.bad-<YYYYMMDD-HHMMSS>`
    /// so user edits are never silently wiped.
    pub fn load_or_quarantine_corrupt(path: &Path) -> ConfigLoadOutcome {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        Self::load_or_quarantine_corrupt_with_stamp(path, &stamp)
    }

    pub fn load_or_quarantine_corrupt_with_stamp(path: &Path, stamp: &str) -> ConfigLoadOutcome {
        match Self::load_from_path_with_warnings(path) {
            Ok((config, warnings)) => ConfigLoadOutcome {
                config,
                warnings,
                corrupt_backup: None,
                load_failed: false,
                load_error: None,
            },
            Err(err @ (OmvixError::Io(_) | OmvixError::PermissionDenied(_))) => {
                let err_msg = err.to_string();
                ConfigLoadOutcome {
                    config: Self::default(),
                    warnings: vec![format!(
                        "Could not read config.toml due to I/O error ({err_msg}); keeping file untouched and using defaults."
                    )],
                    corrupt_backup: None,
                    load_failed: true,
                    load_error: Some(err_msg),
                }
            }
            Err(err) => {
                let err_msg = err.to_string();
                if path.exists() {
                    let backup = allocate_corrupt_backup_path(path, stamp);
                    match fs::rename(path, &backup) {
                        Ok(()) => ConfigLoadOutcome {
                            config: Self::default(),
                            warnings: vec![format!(
                                "Corrupt config.toml was backed up to {} and defaults were loaded ({err_msg}).",
                                backup.display()
                            )],
                            corrupt_backup: Some(backup),
                            load_failed: true,
                            load_error: Some(err_msg),
                        },
                        Err(rename_err) => ConfigLoadOutcome {
                            config: Self::default(),
                            warnings: vec![format!(
                                "Failed reading config.toml ({err_msg}); backup rename failed ({rename_err}), leaving original untouched."
                            )],
                            corrupt_backup: None,
                            load_failed: true,
                            load_error: Some(format!("{err_msg}; rename error: {rename_err}")),
                        },
                    }
                } else {
                    ConfigLoadOutcome {
                        config: Self::default(),
                        warnings: vec![format!(
                            "Failed reading config, restored defaults: {err_msg}"
                        )],
                        corrupt_backup: None,
                        load_failed: true,
                        load_error: Some(err_msg),
                    }
                }
            }
        }
    }

    pub fn load_from_path_with_warnings(path: &Path) -> Result<(Self, Vec<String>)> {
        const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024;
        if !path.exists() && !crate::is_path_reparse_or_symlink(path) {
            return Ok((Self::default(), Vec::new()));
        }
        let raw = crate::read_file_to_string_bounded(path, MAX_CONFIG_FILE_BYTES)?;
        let mut cfg: Self = toml::from_str(&raw).map_err(|e| OmvixError::Config(e.to_string()))?;
        if cfg.config_version < 2 {
            // Migrate pre-v0.4.2 configs once to enable safe shutdown Hold by default.
            cfg.battery.hold_when_shutdown = true;
        }
        if cfg.config_version < 3 {
            // Migrate pre-v0.4.5 configs to configurable sustained thermal guard defaults.
            cfg.thermal_fan.guard_cpu_temp_c = DEFAULT_GUARD_CPU_TEMP_C;
            cfg.thermal_fan.guard_sustain_secs = DEFAULT_GUARD_SUSTAIN_SECS;
        }
        if cfg.config_version < 4 {
            // Existing pre-v0.5 users already configured Omvix Hub; keep wizard accessible from Settings.
            cfg.general.first_run_completed = true;
        }
        if cfg.config_version < 5
            && cfg.battery.one_time_full_charge
            && cfg.battery.travel_charge_until_utc.is_none()
        {
            // Migrate legacy unbounded `one_time_full_charge = true` so restarts never re-arm 100% travel charge.
            cfg.battery.clear_travel_charge();
        }
        if cfg.config_version < 7 {
            cfg.general.custom_theme.apply_legacy_extended_migration();
            for theme in &mut cfg.general.custom_themes {
                theme.apply_legacy_extended_migration();
            }
        }
        if cfg.config_version < 8 {
            cfg.thermal_fan.gpu_manual_speed_pct = cfg.thermal_fan.manual_speed_pct;
            cfg.thermal_fan.gpu_custom_curve = cfg.thermal_fan.custom_curve.clone();
            cfg.thermal_fan.link_cpu_gpu_fans = false;
        }
        if cfg.config_version < 9 {
            cfg.thermal_fan.gpu_fan_mode = cfg.thermal_fan.fan_mode;
        }
        cfg.config_version = CURRENT_CONFIG_VERSION;
        let warnings = cfg.sanitize();
        Ok((cfg, warnings))
    }

    /// Validates, clamps, and migrates untrusted configuration values loaded from disk.
    /// Returns human-readable warnings/migration notes to log and surface in the UI.
    pub fn sanitize(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();

        self.general.telemetry_interval_ms = self.general.telemetry_interval_ms.clamp(100, 10_000);
        self.general.font_scale_pct = self.general.font_scale_pct.clamp(85, 130);
        self.overlay.sanitize();
        self.logging.max_total_mb = self.logging.max_total_mb.clamp(5, 100);
        self.logging.max_files = self.logging.max_files.clamp(1, 16);
        if let Some(ref custom_log_dir) = self.logging.log_dir {
            if !is_safe_custom_log_dir(custom_log_dir) {
                self.logging.log_dir = None;
                warnings.push(
                    "Cleared unsafe or relative logging.log_dir override; using default log folder."
                        .to_string(),
                );
            }
        }

        self.thermal_fan.manual_speed_pct = self.thermal_fan.manual_speed_pct.clamp(0, 100);
        self.thermal_fan.gpu_manual_speed_pct = self.thermal_fan.gpu_manual_speed_pct.clamp(0, 100);
        self.thermal_fan.keep_alive_interval_secs =
            self.thermal_fan.keep_alive_interval_secs.clamp(15, 110);
        self.thermal_fan.guard_cpu_temp_c = self
            .thermal_fan
            .guard_cpu_temp_c
            .clamp(MIN_GUARD_CPU_TEMP_C, MAX_GUARD_CPU_TEMP_C);
        self.thermal_fan.guard_gpu_temp_c = self
            .thermal_fan
            .guard_gpu_temp_c
            .clamp(MIN_GUARD_GPU_TEMP_C, MAX_GUARD_GPU_TEMP_C);
        self.thermal_fan.guard_chassis_temp_c = self
            .thermal_fan
            .guard_chassis_temp_c
            .clamp(MIN_GUARD_CHASSIS_TEMP_C, MAX_GUARD_CHASSIS_TEMP_C);
        self.thermal_fan.guard_sustain_secs = self
            .thermal_fan
            .guard_sustain_secs
            .clamp(MIN_GUARD_SUSTAIN_SECS, MAX_GUARD_SUSTAIN_SECS);
        self.thermal_fan.guard_release_hysteresis_c =
            self.thermal_fan.guard_release_hysteresis_c.clamp(
                MIN_GUARD_RELEASE_HYSTERESIS_C,
                MAX_GUARD_RELEASE_HYSTERESIS_C,
            );

        let had_too_few = self.thermal_fan.custom_curve.points.len() < 2;
        if self.thermal_fan.custom_curve.normalize() {
            if had_too_few {
                warnings.push(
                    "Custom fan curve had fewer than 2 points; restored default curve points."
                        .to_string(),
                );
            } else {
                warnings.push(
                    "Normalized custom fan curve (monotonic non-decreasing & >= 50% at >= 80°C)."
                        .to_string(),
                );
            }
        }
        let gpu_had_too_few = self.thermal_fan.gpu_custom_curve.points.len() < 2;
        if self.thermal_fan.gpu_custom_curve.normalize() {
            if gpu_had_too_few {
                warnings.push(
                    "GPU custom fan curve had fewer than 2 points; restored default curve points."
                        .to_string(),
                );
            } else {
                warnings.push(
                    "Normalized GPU custom fan curve (monotonic non-decreasing & >= 50% at >= 80°C)."
                        .to_string(),
                );
            }
        }

        self.battery.stop_threshold_pct = self.battery.stop_threshold_pct.clamp(50, 100);
        let max_start = self.battery.stop_threshold_pct.saturating_sub(2).max(40);
        self.battery.start_threshold_pct = self.battery.start_threshold_pct.clamp(40, max_start);
        if self.battery.mode == BatteryChargeMode::Unknown {
            self.battery.mode = if self.battery.enabled {
                BatteryChargeMode::Inhibit
            } else {
                BatteryChargeMode::Auto
            };
            warnings.push(
                "Reset invalid battery.mode = Unknown in config to safe charge mode.".to_string(),
            );
        }
        if !self.battery.one_time_full_charge
            || self
                .battery
                .travel_charge_until_utc
                .is_some_and(|ts| ts <= 0)
        {
            self.battery.clear_travel_charge();
        }
        self.battery
            .custom_profiles
            .retain(|p| !p.id.trim().is_empty() && !p.name.trim().is_empty());
        let mut seen_bat_ids = std::collections::HashSet::new();
        self.battery.custom_profiles.retain(|p| {
            let key = p.id.trim().to_ascii_lowercase();
            seen_bat_ids.insert(key)
        });
        for prof in &mut self.battery.custom_profiles {
            prof.id = prof.id.trim().to_string();
            prof.name = prof.name.trim().to_string();
            prof.builtin = false;
            if prof.mode == BatteryChargeMode::Unknown {
                prof.mode = BatteryChargeMode::Inhibit;
            }
            prof.stop_threshold_pct = prof.stop_threshold_pct.clamp(50, 100);
            let p_max_start = prof.stop_threshold_pct.saturating_sub(2).max(40);
            prof.start_threshold_pct = prof.start_threshold_pct.clamp(40, p_max_start);
        }
        self.battery.custom_profiles.truncate(24);

        self.lighting.brightness_pct = self.lighting.brightness_pct.clamp(0, 100);
        fn sanitize_theme_geometry(theme: &mut CustomThemeConfig) {
            let trimmed = theme.name.trim();
            theme.name = if trimmed.is_empty() {
                "Custom Theme".to_string()
            } else {
                trimmed.to_string()
            };
            theme.card_radius = theme.card_radius.clamp(0, 14);
            theme.control_radius = theme.control_radius.clamp(0, 12);
            theme.border_width_x10 = theme.border_width_x10.clamp(5, 25);
        }
        sanitize_theme_geometry(&mut self.general.custom_theme);
        for theme in &mut self.general.custom_themes {
            sanitize_theme_geometry(theme);
        }
        let mut seen_theme_names = std::collections::HashSet::new();
        self.general
            .custom_themes
            .retain(|t| seen_theme_names.insert(t.name.to_ascii_lowercase()));
        self.general.custom_themes.truncate(24);

        self.lighting
            .custom_profiles
            .retain(|p| !p.id.trim().is_empty());
        for prof in &mut self.lighting.custom_profiles {
            prof.id = prof.id.trim().to_string();
            let name_trimmed = prof.name.trim();
            prof.name = if name_trimmed.is_empty() {
                prof.id.clone()
            } else {
                name_trimmed.to_string()
            };
            prof.brightness_pct = prof.brightness_pct.clamp(0, 100);
            prof.builtin = false;
        }
        self.lighting.custom_profiles.truncate(24);

        if let Some(ref mut pl1) = self.tuning.pl1_watts {
            *pl1 = (*pl1).clamp(15, 200);
        }
        if let Some(ref mut pl2) = self.tuning.pl2_watts {
            *pl2 = (*pl2).clamp(15, 200);
        }
        if let (Some(pl1), Some(pl2)) = (self.tuning.pl1_watts, self.tuning.pl2_watts) {
            if pl1 > pl2 {
                self.tuning.pl2_watts = Some(pl1);
                warnings.push(format!(
                    "Raised tuning.pl2_watts from {pl2}W to {pl1}W to stay >= pl1_watts."
                ));
            }
        }
        if let Some(ref mut tcc) = self.tuning.tcc_temp_limit_c {
            *tcc = (*tcc).clamp(70, 100);
        }
        if let Some(ref mut uv) = self.tuning.core_undervolt_mv {
            *uv = (*uv).clamp(-150, 0);
        }

        if self.auto_profile.ac_refresh_hz == Some(0) {
            self.auto_profile.ac_refresh_hz = None;
        }
        if self.auto_profile.dc_refresh_hz == Some(0) {
            self.auto_profile.dc_refresh_hz = None;
        }

        if self.hotkeys.custom_command.trim().is_empty() {
            self.hotkeys.custom_command.clear();
        } else {
            let original = self.hotkeys.custom_command.trim().to_string();
            let (exe_part, split_args) = split_legacy_command(&original);
            let args_safe = split_args.is_empty() || !has_shell_chaining_operator(&split_args);
            if is_valid_custom_command_syntax(&exe_part) && args_safe {
                self.hotkeys.custom_command = exe_part;
                if !split_args.is_empty() {
                    if self.hotkeys.custom_args.trim().is_empty() {
                        self.hotkeys.custom_args = split_args;
                    } else {
                        self.hotkeys.custom_args =
                            format!("{split_args} {}", self.hotkeys.custom_args.trim());
                    }
                    warnings.push(format!(
                        "Migrated legacy custom_command arguments into custom_args ({}).",
                        self.hotkeys.custom_command
                    ));
                }
            } else {
                self.hotkeys.custom_command.clear();
                self.hotkeys.custom_args.clear();
                warnings.push(
                    "Cleared invalid custom_command for security (only non-shell .exe/.lnk targets without shell operators are allowed)."
                        .to_string(),
                );
            }
        }

        let cleaned_args: String = self
            .hotkeys
            .custom_args
            .chars()
            .filter(|c| !matches!(c, '\0' | '\r' | '\n'))
            .collect();
        self.hotkeys.custom_args = cleaned_args.trim().to_string();

        self.app_profiles.poll_interval_secs = self.app_profiles.poll_interval_secs.clamp(2, 15);
        let mut sanitized_rules = Vec::with_capacity(self.app_profiles.rules.len());
        for (idx, mut rule) in self.app_profiles.rules.drain(..).enumerate() {
            match normalize_exe_name(&rule.exe_name) {
                Some(norm) => {
                    rule.exe_name = norm;
                    if rule.refresh_hz == Some(0) {
                        rule.refresh_hz = None;
                    }
                    if rule.id.trim().is_empty() {
                        rule.id = format!("rule-{}", idx + 1);
                    }
                    sanitized_rules.push(rule);
                }
                None => {
                    warnings.push(format!(
                        "Removed invalid app profile rule with executable '{}'",
                        rule.exe_name
                    ));
                }
            }
        }
        sanitized_rules.truncate(128);
        self.app_profiles.rules = sanitized_rules;

        warnings
    }

    /// Saves configuration atomically via a temporary file + rename.
    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        let serialized =
            toml::to_string_pretty(self).map_err(|e| OmvixError::Config(e.to_string()))?;
        if fs::symlink_metadata(path)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() == serialized.len() as u64)
            && crate::read_file_to_string_bounded(path, 1024 * 1024)
                .ok()
                .as_deref()
                == Some(serialized.as_str())
        {
            return Ok(());
        }
        crate::write_bytes_atomically(path, serialized.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_toml_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_cfg_test_{nanos}"));
        let path = dir.join("config.toml");

        let mut cfg = AppConfig::default();
        cfg.general.language = "en".to_string();
        cfg.general.telemetry_interval_ms = 100;
        cfg.general.dock_bottom_right = false;
        cfg.general.hide_on_focus_loss = true;
        cfg.general.custom_theme = CustomThemeConfig::preset_omen_crimson();
        cfg.battery.enabled = true;
        cfg.battery.stop_threshold_pct = 80;
        cfg.battery.start_threshold_pct = 75;
        cfg.battery.active_profile_id = Some("balanced".to_string());
        cfg.battery.custom_profiles.push(BatteryProfile {
            id: "gaming-cap".to_string(),
            name: "Gaming Cap".to_string(),
            enabled: true,
            stop_threshold_pct: 70,
            start_threshold_pct: 65,
            mode: BatteryChargeMode::Hold,
            builtin: false,
        });
        cfg.logging.max_total_mb = 20;

        cfg.save_to_path(&path).expect("save config");
        let loaded = AppConfig::load_from_path(&path).expect("load config");

        assert_eq!(loaded.general.language, "en");
        assert_eq!(loaded.general.telemetry_interval_ms, 100);
        assert!(!loaded.general.dock_bottom_right);
        assert!(loaded.general.hide_on_focus_loss);
        assert_eq!(
            loaded.general.custom_theme,
            CustomThemeConfig::preset_omen_crimson()
        );
        assert!(loaded.battery.enabled);
        assert_eq!(loaded.battery.stop_threshold_pct, 80);
        assert_eq!(loaded.battery.start_threshold_pct, 75);
        assert_eq!(
            loaded.battery.active_profile_id.as_deref(),
            Some("balanced")
        );
        assert_eq!(loaded.battery.custom_profiles.len(), 1);
        assert_eq!(loaded.battery.custom_profiles[0].name, "Gaming Cap");
        assert_eq!(loaded.logging.max_total_mb, 20);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_share_code_and_json_roundtrip() {
        for preset in CustomThemeConfig::presets() {
            let code = preset.encode_share_code();
            let decoded = CustomThemeConfig::decode_share_code(&code).expect("decode compact code");
            assert_eq!(decoded, preset);

            let json = serde_json::to_string(&preset).expect("serialize theme json");
            let from_json = CustomThemeConfig::decode_share_code(&json).expect("decode json code");
            assert_eq!(from_json, preset);
        }

        assert!(CustomThemeConfig::decode_share_code("").is_err());
        assert!(CustomThemeConfig::decode_share_code("INVALID|D|000000").is_err());
        assert!(CustomThemeConfig::decode_share_code(
            "OMVIX1|D|zzzzzz|000000|000000|000000|000000|ffffff|Bad"
        )
        .is_err());
    }

    #[test]
    fn detects_legacy_bluish_dark_slate() {
        let old = CustomThemeConfig::decode_share_code(
            "OMVIX1|D|00b4d8|0f141b|0c1118|161d27|263140|e6edf3|Dark Slate",
        )
        .unwrap();
        assert!(old.is_legacy_bluish_dark_slate());
        assert!(!CustomThemeConfig::preset_dark_slate().is_legacy_bluish_dark_slate());
        assert!(!CustomThemeConfig::preset_omen_crimson().is_legacy_bluish_dark_slate());
    }

    #[test]
    fn battery_hold_default_is_true_and_legacy_config_migrates_once() {
        assert!(BatteryConfig::default().hold_when_shutdown);
        let fresh = AppConfig::default();
        assert_eq!(fresh.config_version, CURRENT_CONFIG_VERSION);
        assert!(!fresh.general.first_run_completed);

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_migrate_test_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        // Pre-v0.4.2 config had no `config_version` and `hold_when_shutdown = false` -> migrates to true + first_run_completed = true
        let legacy_toml = "[battery]\nenabled = true\nhold_when_shutdown = false\n";
        fs::write(&path, legacy_toml).unwrap();
        let migrated = AppConfig::load_from_path(&path).expect("load legacy");
        assert_eq!(migrated.config_version, CURRENT_CONFIG_VERSION);
        assert!(migrated.battery.hold_when_shutdown);
        assert!(migrated.general.first_run_completed);

        // v2 config where user explicitly chose false -> preserves false, migrates thermal guard + first_run_completed
        let v2_toml = "config_version = 2\n[battery]\nenabled = true\nhold_when_shutdown = false\n";
        fs::write(&path, v2_toml).unwrap();
        let explicit = AppConfig::load_from_path(&path).expect("load v2");
        assert_eq!(explicit.config_version, CURRENT_CONFIG_VERSION);
        assert!(!explicit.battery.hold_when_shutdown);
        assert_eq!(
            explicit.thermal_fan.guard_cpu_temp_c,
            DEFAULT_GUARD_CPU_TEMP_C
        );
        assert_eq!(
            explicit.thermal_fan.guard_sustain_secs,
            DEFAULT_GUARD_SUSTAIN_SECS
        );
        assert!(explicit.general.first_run_completed);

        // v3 config preserves explicit guard overrides and marks first_run_completed for existing users
        let v3_toml =
            "config_version = 3\n[thermal_fan]\nguard_cpu_temp_c = 92\nguard_sustain_secs = 15\n";
        fs::write(&path, v3_toml).unwrap();
        let v3_loaded = AppConfig::load_from_path(&path).expect("load v3");
        assert_eq!(v3_loaded.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(v3_loaded.thermal_fan.guard_cpu_temp_c, 92);
        assert_eq!(v3_loaded.thermal_fan.guard_sustain_secs, 15);
        assert!(v3_loaded.general.first_run_completed);

        // Explicit v4 config preserves first_run_completed = false and explicit guard overrides
        let v4_toml = format!(
            "config_version = {CURRENT_CONFIG_VERSION}\n[general]\nfirst_run_completed = false\n[thermal_fan]\nguard_cpu_temp_c = 92\nguard_sustain_secs = 15\n"
        );
        fs::write(&path, v4_toml).unwrap();
        let v4_loaded = AppConfig::load_from_path(&path).expect("load v4");
        assert!(!v4_loaded.general.first_run_completed);
        assert_eq!(v4_loaded.thermal_fan.guard_cpu_temp_c, 92);
        assert_eq!(v4_loaded.thermal_fan.guard_sustain_secs, 15);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_enforces_monotonic_curve_and_high_temp_floor_with_warning() {
        let mut cfg = AppConfig::default();
        cfg.thermal_fan.guard_cpu_temp_c = 80;
        cfg.thermal_fan.guard_sustain_secs = 2;
        cfg.thermal_fan.custom_curve.points = vec![
            crate::models::FanCurvePoint {
                temp_c: 40,
                speed_pct: 35,
            },
            crate::models::FanCurvePoint {
                temp_c: 65,
                speed_pct: 20,
            },
            crate::models::FanCurvePoint {
                temp_c: 85,
                speed_pct: 10,
            },
        ];
        let warnings = cfg.sanitize();
        assert!(!warnings.is_empty());
        assert_eq!(cfg.thermal_fan.guard_cpu_temp_c, 90);
        assert_eq!(cfg.thermal_fan.guard_sustain_secs, 10);
        assert_eq!(cfg.thermal_fan.custom_curve.points[1].speed_pct, 35);
        assert_eq!(cfg.thermal_fan.custom_curve.points[2].speed_pct, 50);
    }

    #[test]
    fn save_to_path_skips_redundant_identical_write() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_noop_save_test_{nanos}"));
        let path = dir.join("config.toml");

        let cfg = AppConfig::default();
        cfg.save_to_path(&path).expect("initial save");
        let first_mtime = fs::metadata(&path).unwrap().modified().unwrap();

        std::thread::sleep(std::time::Duration::from_millis(25));
        cfg.save_to_path(&path)
            .expect("identical save should succeed");
        let second_mtime = fs::metadata(&path).unwrap().modified().unwrap();

        assert_eq!(first_mtime, second_mtime);
        assert!(!path.with_extension("toml.tmp").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_to_path_overwrites_atomically_without_leaving_tmp() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_atomic_save_test_{nanos}"));
        let path = dir.join("config.toml");

        let mut cfg = AppConfig::default();
        cfg.thermal_fan.manual_speed_pct = 45;
        cfg.save_to_path(&path).expect("first save");

        cfg.thermal_fan.manual_speed_pct = 75;
        cfg.save_to_path(&path).expect("atomic overwrite");

        assert!(!path.with_extension("toml.tmp").exists());
        let reloaded = AppConfig::load_from_path(&path).expect("reload");
        assert_eq!(reloaded.thermal_fan.manual_speed_pct, 75);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_migrates_legacy_custom_command_and_warns_on_invalid() {
        let mut cfg = AppConfig::default();
        cfg.hotkeys.custom_command = r#""C:\Program Files\MyApp\tool.exe" --tray --fast"#.into();
        let w1 = cfg.sanitize();
        assert_eq!(
            cfg.hotkeys.custom_command,
            r"C:\Program Files\MyApp\tool.exe"
        );
        assert_eq!(cfg.hotkeys.custom_args, "--tray --fast");
        assert_eq!(w1.len(), 1);

        cfg.hotkeys.custom_command = "cmd /C calc && whoami".into();
        cfg.hotkeys.custom_args = "--old".into();
        let w2 = cfg.sanitize();
        assert!(cfg.hotkeys.custom_command.is_empty());
        assert!(cfg.hotkeys.custom_args.is_empty());
        assert!(!w2.is_empty());

        cfg.hotkeys.custom_command = "cmd.exe /C calc && whoami".into();
        let _ = cfg.sanitize();
        assert!(cfg.hotkeys.custom_command.is_empty());

        cfg.hotkeys.custom_command = "powershell.exe -NoProfile".into();
        let _ = cfg.sanitize();
        assert!(cfg.hotkeys.custom_command.is_empty());

        cfg.hotkeys.custom_command = r"C:\Tools\tool.exe --ok && calc".into();
        let _ = cfg.sanitize();
        assert!(cfg.hotkeys.custom_command.is_empty());

        cfg.hotkeys.custom_command = r"C:\Users\Public\Shortcuts\Game.lnk".into();
        let w3 = cfg.sanitize();
        assert!(w3.is_empty());
        assert_eq!(
            cfg.hotkeys.custom_command,
            r"C:\Users\Public\Shortcuts\Game.lnk"
        );
    }

    #[test]
    fn sanitize_clamps_out_of_range_curve_thresholds_and_intervals() {
        let mut cfg = AppConfig::default();
        cfg.general.telemetry_interval_ms = 5;
        cfg.logging.max_total_mb = 500;
        cfg.battery.stop_threshold_pct = 42;
        cfg.battery.start_threshold_pct = 90;
        cfg.thermal_fan.manual_speed_pct = 200;
        cfg.thermal_fan.custom_curve.hysteresis_c = 99;
        cfg.thermal_fan.custom_curve.points = vec![crate::models::FanCurvePoint {
            temp_c: 95,
            speed_pct: 50,
        }];
        cfg.tuning.pl1_watts = Some(1);
        cfg.tuning.core_undervolt_mv = Some(-500);

        let warnings = cfg.sanitize();
        assert!(!warnings.is_empty());
        assert_eq!(cfg.general.telemetry_interval_ms, 100);
        assert_eq!(cfg.logging.max_total_mb, 100);
        assert_eq!(cfg.battery.stop_threshold_pct, 50);
        assert_eq!(cfg.battery.start_threshold_pct, 48);
        assert_eq!(cfg.thermal_fan.manual_speed_pct, 100);
        assert_eq!(cfg.thermal_fan.custom_curve.hysteresis_c, 10);
        assert_eq!(cfg.thermal_fan.custom_curve.points.len(), 8);
        assert_eq!(cfg.tuning.pl1_watts, Some(15));
        assert_eq!(cfg.tuning.core_undervolt_mv, Some(-150));
    }

    #[test]
    fn app_profiles_and_enhanced_auto_profile_roundtrip_and_sanitize() {
        use crate::app_profiles::AppProfileRule;

        let mut cfg = AppConfig::default();
        assert!(cfg.thermal_fan.sync_windows_power_mode);

        cfg.thermal_fan.sync_windows_power_mode = false;
        cfg.auto_profile.enabled = true;
        cfg.auto_profile.ac_fan_mode = Some(FanMode::CustomCurve);
        cfg.auto_profile.ac_curve_preset = Some(FanCurvePreset::Aggressive);
        cfg.auto_profile.dc_fan_mode = Some(FanMode::Auto);
        cfg.app_profiles.enabled = true;
        cfg.app_profiles.poll_interval_secs = 99;
        cfg.app_profiles.rules.push(AppProfileRule {
            id: String::new(),
            name: "Blender".into(),
            exe_name: r#""C:\Program Files\Blender\Blender.EXE""#.into(),
            enabled: true,
            performance_mode: PerformanceMode::Performance,
            fan_mode: Some(FanMode::CustomCurve),
            curve_preset: Some(FanCurvePreset::OghLike),
            refresh_hz: Some(165),
            cpu_boost_mode: Some(CpuBoostMode::Aggressive),
        });
        cfg.app_profiles.rules.push(AppProfileRule {
            id: "bad".into(),
            name: "Invalid".into(),
            exe_name: "..".into(),
            ..Default::default()
        });

        let warnings = cfg.sanitize();
        assert_eq!(cfg.app_profiles.poll_interval_secs, 15);
        assert_eq!(cfg.app_profiles.rules.len(), 1);
        assert_eq!(cfg.app_profiles.rules[0].exe_name, "blender.exe");
        assert_eq!(cfg.app_profiles.rules[0].id, "rule-1");
        assert_eq!(warnings.len(), 1);

        let serialized = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: AppConfig = toml::from_str(&serialized).expect("deserialize");
        assert!(!parsed.thermal_fan.sync_windows_power_mode);
        assert_eq!(parsed.auto_profile.ac_fan_mode, Some(FanMode::CustomCurve));
        assert_eq!(
            parsed.auto_profile.ac_curve_preset,
            Some(FanCurvePreset::Aggressive)
        );
        assert_eq!(parsed.app_profiles, cfg.app_profiles);

        // Older TOML lacking new fields deserializes cleanly with defaults
        let older: AppConfig =
            toml::from_str("[thermal_fan]\nperformance_mode = \"Eco\"\n").unwrap();
        assert!(older.thermal_fan.sync_windows_power_mode);
        assert!(!older.app_profiles.enabled);
        assert_eq!(older.app_profiles.poll_interval_secs, 3);
        assert_eq!(older.general.font_scale_pct, 100);
    }

    #[test]
    fn accessibility_font_scale_clamps_and_high_contrast_preset_detected() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.general.font_scale_pct, 100);
        cfg.general.font_scale_pct = 50;
        let _ = cfg.sanitize();
        assert_eq!(cfg.general.font_scale_pct, 85);
        cfg.general.font_scale_pct = 220;
        let _ = cfg.sanitize();
        assert_eq!(cfg.general.font_scale_pct, 130);

        let hc = CustomThemeConfig::preset_high_contrast();
        assert!(hc.is_high_contrast());
        assert!(!CustomThemeConfig::preset_dark_slate().is_high_contrast());
        assert!(CustomThemeConfig::presets().contains(&hc));
    }

    #[test]
    fn updater_config_defaults_fail_closed_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert!(cfg.general.auto_check_updates);
        assert!(!cfg.general.allow_unsigned_sha256_updates);

        cfg.general.auto_check_updates = false;
        cfg.general.allow_unsigned_sha256_updates = true;
        let toml_text = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: AppConfig = toml::from_str(&toml_text).expect("deserialize");
        assert!(!parsed.general.auto_check_updates);
        assert!(parsed.general.allow_unsigned_sha256_updates);
    }

    #[test]
    fn corrupt_config_is_preserved_in_bad_backup_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_corrupt_cfg_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let corrupt_payload = "[general\nlanguage = \"broken_toml_missing_bracket\"\n";
        fs::write(&path, corrupt_payload).unwrap();

        let outcome = AppConfig::load_or_quarantine_corrupt_with_stamp(&path, "20261122-151500");
        assert!(outcome.load_failed);
        assert!(outcome.load_error.is_some());
        let expected_backup = dir.join("config.toml.bad-20261122-151500");
        assert_eq!(outcome.corrupt_backup.as_ref(), Some(&expected_backup));
        assert!(expected_backup.is_file());
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(&expected_backup).unwrap(),
            corrupt_payload
        );
        assert!(!outcome.warnings.is_empty());
        assert!(outcome.warnings[0].contains("config.toml.bad-20261122-151500"));
        assert_eq!(
            outcome.config.general.language,
            AppConfig::default().general.language
        );

        // Collision on the same stamp allocates `-1` without clobbering existing backup
        fs::write(&path, "not = [valid").unwrap();
        let outcome2 = AppConfig::load_or_quarantine_corrupt_with_stamp(&path, "20261122-151500");
        let expected_backup_2 = dir.join("config.toml.bad-20261122-151500-1");
        assert_eq!(outcome2.corrupt_backup.as_ref(), Some(&expected_backup_2));
        assert_eq!(
            fs::read_to_string(&expected_backup).unwrap(),
            corrupt_payload
        );
        assert_eq!(
            fs::read_to_string(&expected_backup_2).unwrap(),
            "not = [valid"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn valid_config_with_sanitize_warning_does_not_create_bad_backup() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_valid_warn_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let mut cfg = AppConfig::default();
        cfg.hotkeys.custom_command = "cmd.exe /c whoami".to_string();
        cfg.save_to_path(&path).unwrap();

        let outcome = AppConfig::load_or_quarantine_corrupt_with_stamp(&path, "20261122-151500");
        assert!(!outcome.load_failed);
        assert!(outcome.corrupt_backup.is_none());
        assert!(!outcome.warnings.is_empty());
        assert!(!dir.join("config.toml.bad-20261122-151500").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v4_migration_clears_legacy_unbounded_one_time_full_charge() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_v4_mig_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let legacy =
            "config_version = 4\n\n[battery]\nenabled = true\none_time_full_charge = true\n";
        fs::write(&path, legacy).unwrap();

        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.config_version, CURRENT_CONFIG_VERSION);
        assert!(!loaded.battery.one_time_full_charge);
        assert!(loaded.battery.travel_charge_until_utc.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn travel_charge_until_utc_roundtrip() {
        let mut cfg = AppConfig::default();
        let now = 1_800_000_000i64;
        cfg.battery.enable_travel_charge(now);
        assert!(cfg.battery.is_travel_charge_active(now + 60));
        assert!(!cfg
            .battery
            .is_travel_charge_active(now + DEFAULT_TRAVEL_CHARGE_DURATION_SECS));

        let serialized = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&serialized).unwrap();
        assert!(parsed.battery.one_time_full_charge);
        assert_eq!(
            parsed.battery.travel_charge_until_utc,
            Some(now + DEFAULT_TRAVEL_CHARGE_DURATION_SECS)
        );
    }

    #[test]
    fn sanitize_resets_unknown_battery_mode_with_warning() {
        let mut cfg = AppConfig::default();
        cfg.battery.enabled = true;
        cfg.battery.mode = BatteryChargeMode::Unknown;
        let warnings = cfg.sanitize();
        assert_eq!(cfg.battery.mode, BatteryChargeMode::Inhibit);
        assert!(warnings.iter().any(|w| w.contains("battery.mode")));

        let mut cfg_off = AppConfig::default();
        cfg_off.battery.enabled = false;
        cfg_off.battery.mode = BatteryChargeMode::Unknown;
        let warnings_off = cfg_off.sanitize();
        assert_eq!(cfg_off.battery.mode, BatteryChargeMode::Auto);
        assert!(!warnings_off.is_empty());
    }

    #[test]
    fn v5_to_v6_migration_preserves_settings_and_defaults_custom_lists() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_v5_mig_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let v5 = "config_version = 5\n\n[general]\nlanguage = \"en\"\n\n[lighting]\nenabled = true\nbrightness_pct = 80\n";
        fs::write(&path, v5).unwrap();

        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(loaded.general.language, "en");
        assert!(loaded.general.custom_themes.is_empty());
        assert_eq!(loaded.lighting.brightness_pct, 80);
        assert!(loaded.lighting.custom_profiles.is_empty());
        assert!(loaded.lighting.active_profile_id.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_themes_and_lighting_profiles_roundtrip_and_sanitize() {
        let mut cfg = AppConfig::default();
        let mut theme = CustomThemeConfig::preset_omen_crimson();
        theme.name = "   ".to_string();
        cfg.general.custom_themes.push(theme);

        cfg.lighting.custom_profiles.push(LightingProfile {
            id: "".to_string(),
            name: "InvalidEmptyId".to_string(),
            brightness_pct: 50,
            zones: [RgbColor {
                r: 10,
                g: 20,
                b: 30,
            }; 4],
            builtin: false,
        });
        cfg.lighting.custom_profiles.push(LightingProfile {
            id: " gaming-cyan ".to_string(),
            name: "  Gaming Cyan ".to_string(),
            brightness_pct: 150,
            zones: [
                RgbColor {
                    r: 0,
                    g: 180,
                    b: 216,
                },
                RgbColor {
                    r: 255,
                    g: 0,
                    b: 120,
                },
                RgbColor {
                    r: 0,
                    g: 180,
                    b: 216,
                },
                RgbColor {
                    r: 255,
                    g: 0,
                    b: 120,
                },
            ],
            builtin: true,
        });
        cfg.lighting.active_profile_id = Some("gaming-cyan".to_string());

        let _ = cfg.sanitize();
        assert_eq!(cfg.general.custom_themes.len(), 1);
        assert_eq!(cfg.general.custom_themes[0].name, "Custom Theme");
        assert_eq!(cfg.lighting.custom_profiles.len(), 1);
        assert_eq!(cfg.lighting.custom_profiles[0].id, "gaming-cyan");
        assert_eq!(cfg.lighting.custom_profiles[0].name, "Gaming Cyan");
        assert_eq!(cfg.lighting.custom_profiles[0].brightness_pct, 100);
        assert!(!cfg.lighting.custom_profiles[0].builtin);

        let serialized = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(parsed.general.custom_themes, cfg.general.custom_themes);
        assert_eq!(
            parsed.lighting.custom_profiles,
            cfg.lighting.custom_profiles
        );
        assert_eq!(
            parsed.lighting.active_profile_id.as_deref(),
            Some("gaming-cyan")
        );
        assert_eq!(LightingProfile::builtins().len(), 4);
    }

    #[test]
    fn v6_to_v7_migration_populates_detailed_theme_colors() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_v6_mig_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let v6 = r#"
config_version = 6

[general]
language = "tr"

[general.custom_theme]
name = "Clean Light"
dark_base = false
accent = [2, 132, 199]
canvas_bg = [244, 246, 249]
sidebar_bg = [235, 240, 246]
card_bg = [255, 255, 255]
card_border = [216, 223, 232]
text_primary = [24, 32, 44]

[[general.custom_themes]]
name = "Warm Custom"
dark_base = false
accent = [10, 100, 200]
canvas_bg = [240, 240, 240]
sidebar_bg = [230, 230, 230]
card_bg = [250, 250, 250]
card_border = [200, 200, 200]
text_primary = [20, 20, 20]
"#;
        fs::write(&path, v6).unwrap();

        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(
            loaded.general.custom_theme,
            CustomThemeConfig::preset_clean_light()
        );
        assert_eq!(loaded.general.custom_themes.len(), 1);
        assert!(loaded.general.custom_themes[0].control_bg[0] > 200);
        assert_eq!(loaded.general.custom_themes[0].status_ok, [22, 163, 74]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn omvix1_legacy_share_code_still_decodes() {
        let light = CustomThemeConfig::decode_share_code(
            "OMVIX1|L|0284c7|f4f6f9|ebf0f6|ffffff|d8dfe8|18202c|Clean Light",
        )
        .unwrap();
        assert_eq!(light, CustomThemeConfig::preset_clean_light());

        let code_v2 = light.encode_share_code();
        assert!(code_v2.starts_with("OMVIX2|"));
        let decoded_v2 = CustomThemeConfig::decode_share_code(&code_v2).unwrap();
        assert_eq!(decoded_v2, light);
    }

    #[test]
    fn hex_to_rgb_rejects_non_ascii_six_byte_strings_without_panic() {
        assert!(hex_to_rgb("😀ab").is_err());
        assert!(hex_to_rgb("a😀b").is_err());
        assert!(hex_to_rgb("şıkx").is_err());
    }

    #[test]
    fn sanitize_strips_control_chars_from_migrated_custom_args_and_sanitizes_battery_profiles() {
        let mut cfg = AppConfig::default();
        cfg.hotkeys.custom_command = "C:\\Tools\\app.exe --ok\r\n--bad\0arg".to_string();
        cfg.hotkeys.custom_args = "   ".to_string();
        cfg.battery.custom_profiles = vec![
            BatteryProfile {
                id: "   ".into(),
                name: "Missing Id".into(),
                builtin: true,
                mode: BatteryChargeMode::Unknown,
                ..BatteryProfile::default()
            },
            BatteryProfile {
                id: " p1 ".into(),
                name: " Custom Hold ".into(),
                enabled: true,
                stop_threshold_pct: 80,
                start_threshold_pct: 75,
                mode: BatteryChargeMode::Unknown,
                builtin: true,
            },
            BatteryProfile {
                id: "P1".into(),
                name: "Duplicate Id".into(),
                ..BatteryProfile::default()
            },
        ];

        cfg.sanitize();
        assert_eq!(cfg.hotkeys.custom_command, "C:\\Tools\\app.exe");
        assert!(!cfg.hotkeys.custom_args.contains(['\0', '\r', '\n']));
        assert_eq!(cfg.hotkeys.custom_args, "--ok--badarg");
        assert_eq!(cfg.battery.custom_profiles.len(), 1);
        assert_eq!(cfg.battery.custom_profiles[0].id, "p1");
        assert_eq!(cfg.battery.custom_profiles[0].name, "Custom Hold");
        assert!(!cfg.battery.custom_profiles[0].builtin);
        assert_eq!(
            cfg.battery.custom_profiles[0].mode,
            BatteryChargeMode::Inhibit
        );
    }

    #[test]
    fn v7_to_v8_migration_copies_gpu_fan_settings_and_sanitizes_gpu_curve() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_v7_mig_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let v7 = r#"
config_version = 7

[thermal_fan]
fan_mode = "Manual"
manual_speed_pct = 68

[thermal_fan.custom_curve]
hysteresis_c = 4
points = [
  { temp_c = 40, speed_pct = 30 },
  { temp_c = 85, speed_pct = 20 }
]
"#;
        fs::write(&path, v7).unwrap();

        let (loaded, warnings) = AppConfig::load_from_path_with_warnings(&path).unwrap();
        assert_eq!(loaded.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(loaded.thermal_fan.manual_speed_pct, 68);
        assert_eq!(loaded.thermal_fan.gpu_manual_speed_pct, 68);
        assert!(!loaded.thermal_fan.link_cpu_gpu_fans);
        assert_eq!(loaded.thermal_fan.custom_curve.points[1].speed_pct, 50);
        assert_eq!(loaded.thermal_fan.gpu_custom_curve.points[1].speed_pct, 50);
        assert_eq!(loaded.thermal_fan.gpu_custom_curve.hysteresis_c, 4);
        assert!(!warnings.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v8_to_v9_migration_copies_gpu_fan_mode_and_clamps_theme_shape() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_v8_mig_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let v8 = r#"
config_version = 8

[thermal_fan]
fan_mode = "CustomCurve"

[general.custom_theme]
name = "Wide Shape"
card_radius = 99
control_radius = 88
border_width_x10 = 1
"#;
        fs::write(&path, v8).unwrap();

        let (loaded, _warnings) = AppConfig::load_from_path_with_warnings(&path).unwrap();
        assert_eq!(loaded.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(loaded.thermal_fan.fan_mode, FanMode::CustomCurve);
        assert_eq!(loaded.thermal_fan.gpu_fan_mode, FanMode::CustomCurve);
        assert_eq!(loaded.general.custom_theme.card_radius, 14);
        assert_eq!(loaded.general.custom_theme.control_radius, 12);
        assert_eq!(loaded.general.custom_theme.border_width_x10, 5);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_share_code_roundtrips_custom_radius_and_border() {
        let mut t = CustomThemeConfig::preset_dark_slate();
        t.name = "Sharp Neon".to_string();
        t.card_radius = 2;
        t.control_radius = 0;
        t.border_width_x10 = 18;
        let code = t.encode_share_code();
        assert!(code.starts_with("OMVIX2|"));
        let decoded = CustomThemeConfig::decode_share_code(&code).unwrap();
        assert_eq!(decoded, t);
    }

    #[test]
    fn sanitize_enforces_pl1_le_pl2_clears_zero_hz_and_dedups_themes() {
        let mut cfg = AppConfig::default();
        cfg.general.custom_theme.name = "   ".to_string();
        let mut t1 = CustomThemeConfig::preset_dark_slate();
        t1.name = "  Neon ".to_string();
        let mut t2 = CustomThemeConfig::preset_omen_crimson();
        t2.name = "neon".to_string();
        cfg.general.custom_themes = vec![t1, t2];
        cfg.tuning.pl1_watts = Some(90);
        cfg.tuning.pl2_watts = Some(60);
        cfg.auto_profile.ac_refresh_hz = Some(0);
        cfg.auto_profile.dc_refresh_hz = Some(0);

        let warnings = cfg.sanitize();
        assert_eq!(cfg.general.custom_theme.name, "Custom Theme");
        assert_eq!(cfg.general.custom_themes.len(), 1);
        assert_eq!(cfg.general.custom_themes[0].name, "Neon");
        assert_eq!(cfg.tuning.pl2_watts, Some(90));
        assert_eq!(cfg.auto_profile.ac_refresh_hz, None);
        assert_eq!(cfg.auto_profile.dc_refresh_hz, None);
        assert!(!warnings.is_empty());
    }

    #[test]
    fn quarantine_does_not_rename_on_io_error_directory() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("omvix_io_err_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        // Passing a directory path causes fs::read_to_string to return OmvixError::Io.
        let outcome = AppConfig::load_or_quarantine_corrupt_with_stamp(&dir, "test");
        assert!(outcome.load_failed);
        assert!(outcome.corrupt_backup.is_none());
        assert!(dir.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_eco_performance_mode_deserializes_to_quiet_without_quarantine() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("omvix_legacy_eco_{nanos}.toml"));
        let toml = r#"
[thermal_fan]
performance_mode = "Eco"

[auto_profile]
ac_performance_mode = "Eco"
dc_performance_mode = "Eco"

[[app_profiles.rules]]
id = "r1"
name = "Browser"
exe_name = "msedge.exe"
enabled = true
performance_mode = "Eco"
"#;
        fs::write(&path, toml).unwrap();

        let outcome = AppConfig::load_or_quarantine_corrupt_with_stamp(&path, "legacy");
        assert!(!outcome.load_failed);
        assert!(outcome.corrupt_backup.is_none());
        assert_eq!(
            outcome.config.thermal_fan.performance_mode,
            PerformanceMode::Quiet
        );
        assert_eq!(
            outcome.config.auto_profile.ac_performance_mode,
            PerformanceMode::Quiet
        );
        assert_eq!(
            outcome.config.auto_profile.dc_performance_mode,
            PerformanceMode::Quiet
        );
        assert_eq!(
            outcome.config.app_profiles.rules[0].performance_mode,
            PerformanceMode::Quiet
        );
        assert!(path.exists());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn restore_fan_on_startup_defaults_true_and_respects_false() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let legacy_path = std::env::temp_dir().join(format!("omvix_fan_restore_def_{nanos}.toml"));
        fs::write(&legacy_path, "[thermal_fan]\nfan_mode = \"Manual\"\n").unwrap();
        let legacy = AppConfig::load_or_quarantine_corrupt_with_stamp(&legacy_path, "legacy");
        assert!(!legacy.load_failed);
        assert!(legacy.config.thermal_fan.restore_fan_on_startup);
        let _ = fs::remove_file(&legacy_path);

        let false_path = std::env::temp_dir().join(format!("omvix_fan_restore_false_{nanos}.toml"));
        fs::write(
            &false_path,
            "[thermal_fan]\nrestore_fan_on_startup = false\n",
        )
        .unwrap();
        let disabled = AppConfig::load_or_quarantine_corrupt_with_stamp(&false_path, "false");
        assert!(!disabled.load_failed);
        assert!(!disabled.config.thermal_fan.restore_fan_on_startup);
        let _ = fs::remove_file(&false_path);
    }

    #[test]
    fn overlay_config_roundtrip_and_legacy_default() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let legacy_path = std::env::temp_dir().join(format!("omvix_overlay_legacy_{nanos}.toml"));
        fs::write(&legacy_path, "[general]\nlanguage = \"tr\"\n").unwrap();
        let legacy = AppConfig::load_or_quarantine_corrupt_with_stamp(&legacy_path, "legacy");
        assert!(!legacy.load_failed);
        assert!(!legacy.config.overlay.enabled);
        assert_eq!(legacy.config.overlay.toggle_shortcut, "Ctrl+Shift+F");
        assert!(legacy.config.overlay.show_fps);
        assert!(legacy.config.overlay.graph_fps);
        let _ = fs::remove_file(&legacy_path);

        let rt_path = std::env::temp_dir().join(format!("omvix_overlay_rt_{nanos}.toml"));
        let mut cfg = AppConfig::default();
        cfg.overlay.enabled = true;
        cfg.overlay.position = crate::overlay::OverlayPosition::TopRight;
        cfg.overlay.layout = crate::overlay::OverlayLayout::HorizontalBar;
        cfg.overlay.opacity_pct = 120; // should clamp to 100 on save/load sanitize
        cfg.overlay.graph_cpu_temp = true;
        cfg.save_to_path(&rt_path).unwrap();
        let loaded = AppConfig::load_from_path(&rt_path).unwrap();
        assert!(loaded.overlay.enabled);
        assert_eq!(
            loaded.overlay.position,
            crate::overlay::OverlayPosition::TopRight
        );
        assert_eq!(
            loaded.overlay.layout,
            crate::overlay::OverlayLayout::HorizontalBar
        );
        assert_eq!(loaded.overlay.opacity_pct, 100);
        assert!(loaded.overlay.graph_cpu_temp);
        let _ = fs::remove_file(&rt_path);
    }

    #[test]
    fn advanced_guard_fields_default_for_legacy_toml_and_clamp_on_sanitize() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let legacy_path = std::env::temp_dir().join(format!("omvix_guard_legacy_{nanos}.toml"));
        fs::write(
            &legacy_path,
            format!(
                "config_version = {CURRENT_CONFIG_VERSION}\n[thermal_fan]\nguard_cpu_temp_c = 93\n"
            ),
        )
        .unwrap();
        let loaded = AppConfig::load_or_quarantine_corrupt_with_stamp(&legacy_path, "legacy");
        assert!(!loaded.load_failed);
        assert!(loaded.config.thermal_fan.guard_enabled);
        assert_eq!(loaded.config.thermal_fan.guard_cpu_temp_c, 93);
        assert_eq!(
            loaded.config.thermal_fan.guard_gpu_temp_c,
            DEFAULT_GUARD_GPU_TEMP_C
        );
        assert_eq!(
            loaded.config.thermal_fan.guard_chassis_temp_c,
            DEFAULT_GUARD_CHASSIS_TEMP_C
        );
        assert_eq!(
            loaded.config.thermal_fan.guard_release_hysteresis_c,
            DEFAULT_GUARD_RELEASE_HYSTERESIS_C
        );
        assert!(loaded.config.thermal_fan.guard_monitor_low_rpm);
        assert!(loaded.config.thermal_fan.guard_allow_auto_override);
        let _ = fs::remove_file(&legacy_path);

        let mut cfg = AppConfig::default();
        cfg.thermal_fan.guard_gpu_temp_c = 70;
        cfg.thermal_fan.guard_chassis_temp_c = 80;
        cfg.thermal_fan.guard_release_hysteresis_c = 1;
        let _ = cfg.sanitize();
        assert_eq!(cfg.thermal_fan.guard_gpu_temp_c, MIN_GUARD_GPU_TEMP_C);
        assert_eq!(
            cfg.thermal_fan.guard_chassis_temp_c,
            MAX_GUARD_CHASSIS_TEMP_C
        );
        assert_eq!(
            cfg.thermal_fan.guard_release_hysteresis_c,
            MIN_GUARD_RELEASE_HYSTERESIS_C
        );
    }
}
