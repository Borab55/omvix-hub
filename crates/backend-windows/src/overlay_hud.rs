use crate::notifications::rgb_to_colorref;
use omvix_core::{CustomThemeConfig, FpsSource, OverlayConfig, OverlayLayout, OverlayPosition};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    FrameRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow, Polyline,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY,
    TRANSPARENT as GDI_TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, GetSystemMetrics, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, HMENU,
    HWND_TOPMOST, LWA_ALPHA, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const OVERLAY_CLASS_NAME: &str = "OmvixHubFpsOverlayClass";
const OVERLAY_TIMER_ID: usize = 1;
const WM_APP_SYNC_HUD: u32 = WM_APP + 11;
const WM_APP_CLOSE_HUD: u32 = WM_APP + 12;

static OVERLAY_CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

/// Theme palette passed to the Win32 overlay renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayThemeColors {
    pub bg: [u8; 3],
    pub well: [u8; 3],
    pub border: [u8; 3],
    pub accent: [u8; 3],
    pub text: [u8; 3],
    pub muted: [u8; 3],
    pub ok: [u8; 3],
    pub warn: [u8; 3],
    pub err: [u8; 3],
}

impl From<&CustomThemeConfig> for OverlayThemeColors {
    fn from(t: &CustomThemeConfig) -> Self {
        Self {
            bg: t.card_bg,
            well: if t.dark_base {
                [
                    t.card_bg[0].saturating_sub(8),
                    t.card_bg[1].saturating_sub(8),
                    t.card_bg[2].saturating_sub(8),
                ]
            } else {
                [232, 236, 242]
            },
            border: t.card_border,
            accent: t.accent,
            text: t.text_primary,
            muted: t.text_muted,
            ok: t.status_ok,
            warn: t.status_warn,
            err: t.status_err,
        }
    }
}

/// Complete frame payload rendered onto the on-screen Win32 HUD.
#[derive(Debug, Clone)]
pub struct OverlayFrameData {
    pub config: OverlayConfig,
    pub theme: OverlayThemeColors,
    pub fps: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub one_pct_low_fps: Option<f32>,
    pub fps_source: FpsSource,
    pub cpu_temp_c: Option<f32>,
    pub cpu_usage_pct: Option<f32>,
    pub cpu_power_w: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub gpu_usage_pct: Option<f32>,
    pub gpu_power_w: Option<f32>,
    pub gpu_sleeping: bool,
    pub ram_used_gb: Option<f32>,
    pub ram_total_gb: Option<f32>,
    pub fan_rpms: Vec<u32>,
    pub perf_mode_label: String,
    pub fan_mode_label: String,

    pub fps_series: Vec<f32>,
    pub frametime_series: Vec<f32>,
    pub cpu_temp_series: Vec<f32>,
    pub cpu_usage_series: Vec<f32>,
    pub gpu_temp_series: Vec<f32>,
    pub gpu_usage_series: Vec<f32>,
    pub ram_series: Vec<f32>,
}

/// Converts overlay opacity `[25..=100]` to Win32 `LWA_ALPHA` byte `[64..=255]`.
pub fn alpha_from_opacity_pct(opacity_pct: u8) -> u8 {
    let clamped = opacity_pct.clamp(25, 100) as u32;
    ((clamped * 255) / 100).clamp(64, 255) as u8
}

/// Computes `(x, y)` coordinates anchored inside `monitor_rect` `(left, top, right, bottom)`.
pub fn compute_overlay_rect(
    position: OverlayPosition,
    margin_x: u16,
    margin_y: u16,
    width: i32,
    height: i32,
    monitor_rect: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (left, top, right, bottom) = monitor_rect;
    let mon_w = (right - left).max(width + 8);
    let mon_h = (bottom - top).max(height + 8);
    let mx = (margin_x as i32).min((mon_w - width).max(0));
    let my = (margin_y as i32).min((mon_h - height).max(0));

    let raw_x = match position {
        OverlayPosition::TopLeft | OverlayPosition::BottomLeft => left + mx,
        OverlayPosition::TopCenter | OverlayPosition::BottomCenter => left + (mon_w - width) / 2,
        OverlayPosition::TopRight | OverlayPosition::BottomRight => right - width - mx,
    };
    let raw_y = match position {
        OverlayPosition::TopLeft | OverlayPosition::TopCenter | OverlayPosition::TopRight => {
            top + my
        }
        OverlayPosition::BottomLeft
        | OverlayPosition::BottomCenter
        | OverlayPosition::BottomRight => bottom - height - my,
    };

    let x = raw_x.clamp(left, (right - width).max(left));
    let y = raw_y.clamp(top, (bottom - height).max(top));
    (x, y)
}

/// Scales numeric series values into pixel `POINT` coordinates inside `rect`.
pub fn build_sparkline_points(
    values: &[f32],
    rect: (i32, i32, i32, i32),
    fixed_min: Option<f32>,
    fixed_max: Option<f32>,
) -> Vec<POINT> {
    if values.len() < 2 {
        return Vec::new();
    }
    let (left, top, right, bottom) = rect;
    let w = (right - left).max(2);
    let h = (bottom - top).max(2);
    let (lo, hi) = omvix_core::SparklineRing::compute_bounds(values, fixed_min, fixed_max);
    let span = (hi - lo).max(0.001);
    let count = values.len();

    values
        .iter()
        .enumerate()
        .map(|(idx, &v)| {
            let norm_x = idx as f32 / (count - 1) as f32;
            let norm_y = ((v - lo) / span).clamp(0.0, 1.0);
            let px = left + (norm_x * w as f32).round() as i32;
            let py = bottom - (norm_y * h as f32).round() as i32;
            POINT {
                x: px.clamp(left, right),
                y: py.clamp(top, bottom),
            }
        })
        .collect()
}

type HudSparklineSpec = (Vec<f32>, Option<f32>, Option<f32>, [u8; 3]);

struct HudRow {
    label: String,
    value: String,
    value_rgb: [u8; 3],
    series: Option<HudSparklineSpec>,
}

fn temp_rgb(temp: Option<f32>, theme: &OverlayThemeColors) -> [u8; 3] {
    match temp {
        Some(t) if t >= 90.0 => theme.err,
        Some(t) if t >= 78.0 => theme.warn,
        _ => theme.text,
    }
}

fn build_hud_rows(data: &OverlayFrameData) -> Vec<HudRow> {
    let c = &data.config;
    let th = &data.theme;
    let mut rows = Vec::new();

    if c.show_fps || c.graph_fps {
        let val = match (data.fps, data.fps_source) {
            (Some(fps), _) => format!("{fps:.0} FPS"),
            (None, FpsSource::RequiresAdmin) => "Admin req.".to_string(),
            (None, FpsSource::Unavailable) => "N/A".to_string(),
            (None, _) => "— FPS".to_string(),
        };
        rows.push(HudRow {
            label: "FPS".to_string(),
            value: val,
            value_rgb: if data.fps.is_some() { th.ok } else { th.muted },
            series: c
                .graph_fps
                .then(|| (data.fps_series.clone(), Some(0.0), None, th.ok)),
        });
    }

    if c.show_frametime || c.graph_frametime {
        let val = match (data.frametime_ms, data.one_pct_low_fps) {
            (Some(ft), Some(low)) => format!("{ft:.1}ms · 1% {low:.0}"),
            (Some(ft), None) => format!("{ft:.1}ms"),
            _ => "— ms".to_string(),
        };
        rows.push(HudRow {
            label: "FRAME".to_string(),
            value: val,
            value_rgb: th.text,
            series: c
                .graph_frametime
                .then(|| (data.frametime_series.clone(), Some(0.0), None, th.accent)),
        });
    }

    if c.show_cpu_temp
        || c.show_cpu_usage
        || c.show_cpu_power
        || c.graph_cpu_temp
        || c.graph_cpu_usage
    {
        let mut parts = Vec::new();
        if c.show_cpu_temp {
            parts.push(
                data.cpu_temp_c
                    .map(|t| format!("{t:.0}°C"))
                    .unwrap_or_else(|| "—°C".to_string()),
            );
        }
        if c.show_cpu_usage {
            parts.push(
                data.cpu_usage_pct
                    .map(|u| format!("{u:.0}%"))
                    .unwrap_or_else(|| "—%".to_string()),
            );
        }
        if c.show_cpu_power {
            parts.push(
                data.cpu_power_w
                    .map(|w| format!("{w:.0}W"))
                    .unwrap_or_else(|| "—W".to_string()),
            );
        }
        if parts.is_empty() {
            parts.push(
                data.cpu_temp_c
                    .map(|t| format!("{t:.0}°C"))
                    .unwrap_or_else(|| "—".to_string()),
            );
        }
        let series = if c.graph_cpu_temp {
            Some((
                data.cpu_temp_series.clone(),
                Some(30.0),
                Some(105.0),
                temp_rgb(data.cpu_temp_c, th),
            ))
        } else if c.graph_cpu_usage {
            Some((
                data.cpu_usage_series.clone(),
                Some(0.0),
                Some(100.0),
                th.accent,
            ))
        } else {
            None
        };
        rows.push(HudRow {
            label: "CPU".to_string(),
            value: parts.join(" · "),
            value_rgb: temp_rgb(data.cpu_temp_c, th),
            series,
        });
    }

    if c.show_gpu_temp
        || c.show_gpu_usage
        || c.show_gpu_power
        || c.graph_gpu_temp
        || c.graph_gpu_usage
    {
        let val_str = if data.gpu_sleeping {
            "Sleep".to_string()
        } else {
            let mut parts = Vec::new();
            if c.show_gpu_temp {
                parts.push(
                    data.gpu_temp_c
                        .map(|t| format!("{t:.0}°C"))
                        .unwrap_or_else(|| "—°C".to_string()),
                );
            }
            if c.show_gpu_usage {
                parts.push(
                    data.gpu_usage_pct
                        .map(|u| format!("{u:.0}%"))
                        .unwrap_or_else(|| "—%".to_string()),
                );
            }
            if c.show_gpu_power {
                parts.push(
                    data.gpu_power_w
                        .map(|w| format!("{w:.0}W"))
                        .unwrap_or_else(|| "—W".to_string()),
                );
            }
            if parts.is_empty() {
                parts.push(
                    data.gpu_temp_c
                        .map(|t| format!("{t:.0}°C"))
                        .unwrap_or_else(|| "—".to_string()),
                );
            }
            parts.join(" · ")
        };
        let series = if c.graph_gpu_temp {
            Some((
                data.gpu_temp_series.clone(),
                Some(30.0),
                Some(95.0),
                temp_rgb(data.gpu_temp_c, th),
            ))
        } else if c.graph_gpu_usage {
            Some((
                data.gpu_usage_series.clone(),
                Some(0.0),
                Some(100.0),
                th.accent,
            ))
        } else {
            None
        };
        rows.push(HudRow {
            label: "GPU".to_string(),
            value: val_str,
            value_rgb: if data.gpu_sleeping {
                th.muted
            } else {
                temp_rgb(data.gpu_temp_c, th)
            },
            series,
        });
    }

    if c.show_ram || c.graph_ram {
        let val = match (data.ram_used_gb, data.ram_total_gb) {
            (Some(u), Some(tot)) => format!("{u:.1}/{tot:.0} GB"),
            _ => "— GB".to_string(),
        };
        rows.push(HudRow {
            label: "RAM".to_string(),
            value: val,
            value_rgb: th.text,
            series: c.graph_ram.then(|| {
                (
                    data.ram_series.clone(),
                    Some(0.0),
                    data.ram_total_gb,
                    th.accent,
                )
            }),
        });
    }

    if c.show_fans {
        let val = if data.fan_rpms.is_empty() {
            "— RPM".to_string()
        } else {
            data.fan_rpms
                .iter()
                .map(|r| format!("{r}"))
                .collect::<Vec<_>>()
                .join("/")
                + " RPM"
        };
        rows.push(HudRow {
            label: "FAN".to_string(),
            value: val,
            value_rgb: th.text,
            series: None,
        });
    }

    if c.show_perf_mode {
        rows.push(HudRow {
            label: "MODE".to_string(),
            value: format!("{} · {}", data.perf_mode_label, data.fan_mode_label),
            value_rgb: th.accent,
            series: None,
        });
    }

    if rows.is_empty() {
        rows.push(HudRow {
            label: "OMVIX".to_string(),
            value: "HUD Ready".to_string(),
            value_rgb: th.accent,
            series: None,
        });
    }

    rows
}

fn scaled(px: i32, scale_pct: u8) -> i32 {
    ((px as f32 * (scale_pct.clamp(80, 150) as f32 / 100.0)).round() as i32).max(1)
}

fn measure_hud_size(rows: &[HudRow], config: &OverlayConfig) -> (i32, i32) {
    let s = config.scale_pct;
    match config.layout {
        OverlayLayout::CompactVertical => {
            let has_wide_val = rows.iter().any(|r| r.value.len() > 14);
            let w = scaled(if has_wide_val { 244 } else { 216 }, s);
            let pad_y = scaled(8, s);
            let row_h = scaled(20, s);
            let graph_h = scaled(26, s);
            let gap = scaled(3, s);
            let mut h = pad_y * 2;
            for (idx, r) in rows.iter().enumerate() {
                h += row_h;
                if r.series.is_some() {
                    h += scaled(2, s) + graph_h;
                }
                if idx + 1 < rows.len() {
                    h += gap;
                }
            }
            (w, h.max(scaled(36, s)))
        }
        OverlayLayout::HorizontalBar => {
            let pad_x = scaled(10, s);
            let pad_y = scaled(7, s);
            let chip_gap = scaled(10, s);
            let mut total_w = pad_x * 2;
            let mut any_graph = false;
            for (idx, r) in rows.iter().enumerate() {
                let text_chars = (r.label.len() + r.value.len() + 2) as i32;
                let mut chip_w = scaled(text_chars * 8 + 10, s).max(scaled(74, s));
                if r.series.is_some() {
                    any_graph = true;
                    chip_w += scaled(52, s);
                }
                total_w += chip_w;
                if idx + 1 < rows.len() {
                    total_w += chip_gap;
                }
            }
            let h = pad_y * 2 + scaled(if any_graph { 28 } else { 20 }, s);
            (total_w.clamp(scaled(140, s), 1600), h)
        }
    }
}

fn active_monitor_work_rect() -> (i32, i32, i32, i32) {
    let fg = unsafe { GetForegroundWindow() };
    let hmon = if !fg.is_invalid() && !fg.0.is_null() {
        unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) }
    } else {
        unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
    };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        (
            info.rcMonitor.left,
            info.rcMonitor.top,
            info.rcMonitor.right,
            info.rcMonitor.bottom,
        )
    } else {
        let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(640);
        let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(480);
        (0, 0, sw, sh)
    }
}

struct HudSharedState {
    data: Option<OverlayFrameData>,
    hwnd_raw: isize,
    last_geometry: Option<(i32, i32, i32, i32, u8)>,
}

struct WindowUserData {
    shared: Arc<Mutex<HudSharedState>>,
}

fn draw_hud(hdc: HDC, client_w: i32, client_h: i32, data: &OverlayFrameData) {
    let rows = build_hud_rows(data);
    let th = &data.theme;
    let s = data.config.scale_pct;

    unsafe {
        let bg_brush = CreateSolidBrush(COLORREF(rgb_to_colorref(th.bg)));
        let border_brush = CreateSolidBrush(COLORREF(rgb_to_colorref(th.border)));
        let well_brush = CreateSolidBrush(COLORREF(rgb_to_colorref(th.well)));
        let accent_brush = CreateSolidBrush(COLORREF(rgb_to_colorref(th.accent)));

        let full = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        FillRect(hdc, &full, bg_brush);
        FrameRect(hdc, &full, border_brush);

        // Subtle left/top accent stripe matching Omvix HUD aesthetic
        let stripe = RECT {
            left: 1,
            top: 1,
            right: 4,
            bottom: client_h - 1,
        };
        FillRect(hdc, &stripe, accent_brush);

        let face = HSTRING::from("Segoe UI");
        let label_font = CreateFontW(
            -scaled(12, s),
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        );
        let val_font = CreateFontW(
            -scaled(13, s),
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        );
        let _ = SetBkMode(hdc, GDI_TRANSPARENT);

        match data.config.layout {
            OverlayLayout::CompactVertical => {
                let pad_x = scaled(10, s);
                let mut y = scaled(8, s);
                let row_h = scaled(20, s);
                let graph_h = scaled(26, s);
                let gap = scaled(3, s);

                for row in &rows {
                    let old_f = SelectObject(hdc, HGDIOBJ(label_font.0));
                    SetTextColor(hdc, COLORREF(rgb_to_colorref(th.muted)));
                    let mut lbl_rect = RECT {
                        left: pad_x,
                        top: y,
                        right: pad_x + scaled(56, s),
                        bottom: y + row_h,
                    };
                    let mut lbl_u16: Vec<u16> = row.label.encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut lbl_u16,
                        &mut lbl_rect,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );

                    SelectObject(hdc, HGDIOBJ(val_font.0));
                    SetTextColor(hdc, COLORREF(rgb_to_colorref(row.value_rgb)));
                    let mut val_rect = RECT {
                        left: pad_x + scaled(48, s),
                        top: y,
                        right: client_w - pad_x,
                        bottom: y + row_h,
                    };
                    let mut val_u16: Vec<u16> = row.value.encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut val_u16,
                        &mut val_rect,
                        DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
                    );
                    SelectObject(hdc, old_f);
                    y += row_h;

                    if let Some((ref series, fmin, fmax, line_rgb)) = row.series {
                        y += scaled(2, s);
                        let plot_rect = RECT {
                            left: pad_x,
                            top: y,
                            right: client_w - pad_x,
                            bottom: y + graph_h,
                        };
                        FillRect(hdc, &plot_rect, well_brush);
                        FrameRect(hdc, &plot_rect, border_brush);

                        let pts = build_sparkline_points(
                            series,
                            (
                                plot_rect.left + 2,
                                plot_rect.top + 2,
                                plot_rect.right - 2,
                                plot_rect.bottom - 2,
                            ),
                            fmin,
                            fmax,
                        );
                        if pts.len() >= 2 {
                            let pen = CreatePen(PS_SOLID, 1, COLORREF(rgb_to_colorref(line_rgb)));
                            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                            let _ = Polyline(hdc, &pts);
                            SelectObject(hdc, old_pen);
                            let _ = DeleteObject(pen);
                        }
                        y += graph_h;
                    }
                    y += gap;
                }
            }
            OverlayLayout::HorizontalBar => {
                let pad_x = scaled(10, s);
                let mut x = pad_x;
                let top_y = scaled(5, s);
                let bot_y = client_h - scaled(5, s);

                for row in &rows {
                    let old_f = SelectObject(hdc, HGDIOBJ(label_font.0));
                    SetTextColor(hdc, COLORREF(rgb_to_colorref(th.muted)));
                    let lbl_w = scaled((row.label.len() as i32 * 7).max(28), s);
                    let mut lbl_rect = RECT {
                        left: x,
                        top: top_y,
                        right: x + lbl_w,
                        bottom: bot_y,
                    };
                    let mut lbl_u16: Vec<u16> = row.label.encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut lbl_u16,
                        &mut lbl_rect,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );
                    x += lbl_w + scaled(4, s);

                    SelectObject(hdc, HGDIOBJ(val_font.0));
                    SetTextColor(hdc, COLORREF(rgb_to_colorref(row.value_rgb)));
                    let val_w = scaled((row.value.len() as i32 * 8).max(42), s);
                    let mut val_rect = RECT {
                        left: x,
                        top: top_y,
                        right: x + val_w,
                        bottom: bot_y,
                    };
                    let mut val_u16: Vec<u16> = row.value.encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut val_u16,
                        &mut val_rect,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );
                    SelectObject(hdc, old_f);
                    x += val_w + scaled(4, s);

                    if let Some((ref series, fmin, fmax, line_rgb)) = row.series {
                        let gw = scaled(46, s);
                        let plot_rect = RECT {
                            left: x,
                            top: top_y + scaled(2, s),
                            right: x + gw,
                            bottom: bot_y - scaled(2, s),
                        };
                        FillRect(hdc, &plot_rect, well_brush);
                        FrameRect(hdc, &plot_rect, border_brush);
                        let pts = build_sparkline_points(
                            series,
                            (
                                plot_rect.left + 2,
                                plot_rect.top + 2,
                                plot_rect.right - 2,
                                plot_rect.bottom - 2,
                            ),
                            fmin,
                            fmax,
                        );
                        if pts.len() >= 2 {
                            let pen = CreatePen(PS_SOLID, 1, COLORREF(rgb_to_colorref(line_rgb)));
                            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                            let _ = Polyline(hdc, &pts);
                            SelectObject(hdc, old_pen);
                            let _ = DeleteObject(pen);
                        }
                        x += gw + scaled(4, s);
                    }
                    x += scaled(8, s);
                }
            }
        }

        let _ = DeleteObject(HGDIOBJ(label_font.0));
        let _ = DeleteObject(HGDIOBJ(val_font.0));
        let _ = DeleteObject(HGDIOBJ(bg_brush.0));
        let _ = DeleteObject(HGDIOBJ(border_brush.0));
        let _ = DeleteObject(HGDIOBJ(well_brush.0));
        let _ = DeleteObject(HGDIOBJ(accent_brush.0));
        let _ = HFONT::default();
        let _ = FW_NORMAL;
    }
}

fn sync_window_geometry_and_alpha(hwnd: HWND, shared: &Arc<Mutex<HudSharedState>>) {
    let snapshot = {
        let Ok(guard) = shared.lock() else {
            return;
        };
        guard.data.clone()
    };
    let Some(data) = snapshot else {
        return;
    };

    let rows = build_hud_rows(&data);
    let (w, h) = measure_hud_size(&rows, &data.config);
    let mon_rect = active_monitor_work_rect();
    let (x, y) = compute_overlay_rect(
        data.config.position,
        data.config.margin_x,
        data.config.margin_y,
        w,
        h,
        mon_rect,
    );
    let alpha = alpha_from_opacity_pct(data.config.opacity_pct);
    let next_geom = (x, y, w, h, alpha);

    let prev_geom = shared.lock().ok().and_then(|g| g.last_geometry);
    if prev_geom != Some(next_geom) {
        if let Ok(mut g) = shared.lock() {
            g.last_geometry = Some(next_geom);
        }
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, 14, 14);
            if !rgn.is_invalid() && SetWindowRgn(hwnd, rgn, true) == 0 {
                let _ = DeleteObject(rgn);
            }
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_SYNC_HUD => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
            ) as *const WindowUserData;
            if !ptr.is_null() {
                sync_window_geometry_and_alpha(hwnd, &(*ptr).shared);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == OVERLAY_TIMER_ID {
                let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                ) as *const WindowUserData;
                if !ptr.is_null() {
                    sync_window_geometry_and_alpha(hwnd, &(*ptr).shared);
                }
            }
            LRESULT(0)
        }
        WM_APP_CLOSE_HUD => {
            let _ = KillTimer(hwnd, OVERLAY_TIMER_ID);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_invalid() {
                let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                ) as *const WindowUserData;
                let data_opt = if !ptr.is_null() {
                    (*ptr).shared.lock().ok().and_then(|g| g.data.clone())
                } else {
                    None
                };
                if let Some(data) = data_opt {
                    let mut rc = RECT::default();
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                    let cw = (rc.right - rc.left).max(1);
                    let ch = (rc.bottom - rc.top).max(1);

                    let mem_dc = CreateCompatibleDC(hdc);
                    let mem_bmp = CreateCompatibleBitmap(hdc, cw, ch);
                    if !mem_dc.is_invalid() && !mem_bmp.is_invalid() {
                        let old_bmp = SelectObject(mem_dc, HGDIOBJ(mem_bmp.0));
                        draw_hud(mem_dc, cw, ch, &data);
                        let _ = BitBlt(hdc, 0, 0, cw, ch, mem_dc, 0, 0, SRCCOPY);
                        SelectObject(mem_dc, old_bmp);
                        let _ = DeleteObject(mem_bmp);
                        let _ = DeleteDC(mem_dc);
                    } else {
                        if !mem_bmp.is_invalid() {
                            let _ = DeleteObject(mem_bmp);
                        }
                        if !mem_dc.is_invalid() {
                            let _ = DeleteDC(mem_dc);
                        }
                        draw_hud(hdc, cw, ch, &data);
                    }
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, OVERLAY_TIMER_ID);
            let ptr = windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                0,
            ) as *mut WindowUserData;
            if !ptr.is_null() {
                let user_data = Box::from_raw(ptr);
                let shared = Arc::clone(&user_data.shared);
                drop(user_data);
                if let Ok(mut g) = shared.lock() {
                    g.hwnd_raw = 0;
                    g.last_geometry = None;
                };
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Manages the lifecycle of the native Win32 click-through on-screen HUD window.
pub struct OverlayHudController {
    shared: Arc<Mutex<HudSharedState>>,
    join: Option<JoinHandle<()>>,
}

impl Default for OverlayHudController {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayHudController {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Mutex::new(HudSharedState {
                data: None,
                hwnd_raw: 0,
                last_geometry: None,
            })),
            join: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.join.is_some()
    }

    /// Shows/updates the HUD when `data.config.enabled` is true, or tears it down immediately when false.
    pub fn set_enabled_and_update(&mut self, data: OverlayFrameData) {
        if !data.config.enabled {
            self.stop();
            return;
        }

        let hwnd_raw = if let Ok(mut g) = self.shared.lock() {
            g.data = Some(data);
            g.hwnd_raw
        } else {
            return;
        };

        if self.join.is_none() {
            self.spawn_hud_thread();
        } else if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
            unsafe {
                let _ = PostMessageW(hwnd, WM_APP_SYNC_HUD, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn stop(&mut self) {
        let hwnd_raw = if let Ok(mut g) = self.shared.lock() {
            g.data = None;
            g.last_geometry = None;
            g.hwnd_raw
        } else {
            0
        };
        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
            unsafe {
                let _ = PostMessageW(hwnd, WM_APP_CLOSE_HUD, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    fn spawn_hud_thread(&mut self) {
        let shared = Arc::clone(&self.shared);
        let handle = thread::Builder::new()
            .name("omvix-overlay-hud".to_string())
            .spawn(move || {
                let class_name = HSTRING::from(OVERLAY_CLASS_NAME);
                let empty = HSTRING::from("");
                OVERLAY_CLASS_REGISTERED.get_or_init(|| {
                    let wc = WNDCLASSW {
                        lpfnWndProc: Some(overlay_wnd_proc),
                        hInstance: HINSTANCE::default(),
                        lpszClassName: PCWSTR(class_name.as_ptr()),
                        ..Default::default()
                    };
                    unsafe {
                        let _ = RegisterClassW(&wc);
                    }
                });

                let initial = shared.lock().ok().and_then(|g| g.data.clone());
                let Some(init_data) = initial else {
                    return;
                };
                let rows = build_hud_rows(&init_data);
                let (w, h) = measure_hud_size(&rows, &init_data.config);
                let (x, y) = compute_overlay_rect(
                    init_data.config.position,
                    init_data.config.margin_x,
                    init_data.config.margin_y,
                    w,
                    h,
                    active_monitor_work_rect(),
                );
                let alpha = alpha_from_opacity_pct(init_data.config.opacity_pct);

                let ex_style = WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED;
                let Ok(hwnd) = (unsafe {
                    CreateWindowExW(
                        ex_style,
                        PCWSTR(class_name.as_ptr()),
                        PCWSTR(empty.as_ptr()),
                        WS_POPUP,
                        x,
                        y,
                        w,
                        h,
                        HWND::default(),
                        HMENU::default(),
                        HINSTANCE::default(),
                        None,
                    )
                }) else {
                    return;
                };

                let user_data = Box::new(WindowUserData {
                    shared: Arc::clone(&shared),
                });
                let user_ptr = Box::into_raw(user_data);

                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                        user_ptr as isize,
                    );
                    let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, 14, 14);
                    if !rgn.is_invalid() && SetWindowRgn(hwnd, rgn, true) == 0 {
                        let _ = DeleteObject(rgn);
                    }
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }

                let still_enabled = {
                    if let Ok(mut g) = shared.lock() {
                        if g.data.is_none() {
                            false
                        } else {
                            g.hwnd_raw = hwnd.0 as isize;
                            g.last_geometry = Some((x, y, w, h, alpha));
                            true
                        }
                    } else {
                        false
                    }
                };
                if !still_enabled {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return;
                }

                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = SetTimer(hwnd, OVERLAY_TIMER_ID, 400, None);
                }

                let mut msg = MSG::default();
                while unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) }.0 > 0 {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .ok();

        self.join = handle;
    }
}

impl Drop for OverlayHudController {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_overlay_rect_places_all_six_positions_and_clamps() {
        let mon = (0, 0, 1920, 1080);
        assert_eq!(
            compute_overlay_rect(OverlayPosition::TopLeft, 16, 20, 200, 100, mon),
            (16, 20)
        );
        assert_eq!(
            compute_overlay_rect(OverlayPosition::TopCenter, 16, 20, 200, 100, mon),
            (860, 20)
        );
        assert_eq!(
            compute_overlay_rect(OverlayPosition::TopRight, 16, 20, 200, 100, mon),
            (1704, 20)
        );
        assert_eq!(
            compute_overlay_rect(OverlayPosition::BottomLeft, 16, 20, 200, 100, mon),
            (16, 960)
        );
        assert_eq!(
            compute_overlay_rect(OverlayPosition::BottomCenter, 16, 20, 200, 100, mon),
            (860, 960)
        );
        assert_eq!(
            compute_overlay_rect(OverlayPosition::BottomRight, 16, 20, 200, 100, mon),
            (1704, 960)
        );

        // Large margins clamp inside screen boundaries cleanly
        assert_eq!(
            compute_overlay_rect(OverlayPosition::TopLeft, 2500, 1500, 200, 100, mon),
            (1720, 980)
        );
    }

    #[test]
    fn alpha_and_sparkline_scaling_map_valid_ranges() {
        assert_eq!(alpha_from_opacity_pct(25), 64);
        assert_eq!(alpha_from_opacity_pct(100), 255);
        assert_eq!(alpha_from_opacity_pct(10), 64);

        let pts = build_sparkline_points(
            &[0.0, 50.0, 100.0],
            (10, 10, 110, 60),
            Some(0.0),
            Some(100.0),
        );
        assert_eq!(pts.len(), 3);
        assert_eq!((pts[0].x, pts[0].y), (10, 60));
        assert_eq!((pts[1].x, pts[1].y), (60, 35));
        assert_eq!((pts[2].x, pts[2].y), (110, 10));

        assert!(build_sparkline_points(&[42.0], (0, 0, 100, 50), None, None).is_empty());
    }
}
