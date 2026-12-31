#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod theme;
mod tray;
mod ui;
mod worker;

use crate::tray::{build_tray_icon_rgba, TrayAction, TrayController};
use crate::ui::{Drawer, ExtraSubTab, FansPowerSubTab, MonitorSubTab};
use crate::worker::{BackgroundWorker, SharedState, WorkerCommand};
use egui::Margin;
use omvix_core::config::OmenKeyAction;
use omvix_core::crash_guard::{
    crash_guard_path_for, current_unix_secs, resolve_startup_safe_mode, CrashGuardState,
    SafeModeReason,
};
use omvix_core::{init_logging, AppConfig, CustomThemeConfig, I18n, LogHandle, PerformanceMode};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const COMPACT_SIZE: [f32; 2] = [458.0, 668.0];
const DRAWER_SIZE: [f32; 2] = [632.0, 668.0];
const MAX_TRAY_RETRY_ATTEMPTS: u8 = 45;
const TRAY_RETRY_INTERVAL: Duration = Duration::from_secs(2);

#[cfg(windows)]
use omvix_windows::hotkeys::{
    spawn_global_hotkey_listener, spawn_hp_wmi_event_listener, HotkeyBindError, ListenerHandle,
};
#[cfg(windows)]
use omvix_windows::power_events::{spawn_power_event_listener, PowerEventHandle, SystemPowerEvent};

#[derive(Debug, Clone)]
enum AppSignal {
    SyncVisibility(bool),
    ShowAndFocus,
    RequestHide,
    TrayPerfChanged(PerformanceMode),
    TrayFanChanged(omvix_core::FanMode),
    TrayBatteryPreset {
        enabled: bool,
        stop_pct: u8,
        start_pct: u8,
    },
    OmenKeyNonToggle,
    QuitRequested,
}

fn perf_mode_label(i18n: &I18n, mode: PerformanceMode) -> &str {
    match mode {
        PerformanceMode::Quiet => i18n.t("thermal.mode_quiet"),
        PerformanceMode::Balanced => i18n.t("thermal.mode_balanced"),
        PerformanceMode::Performance => i18n.t("thermal.mode_performance"),
    }
}

fn fan_mode_label(i18n: &I18n, mode: omvix_core::FanMode) -> &str {
    match mode {
        omvix_core::FanMode::Auto => i18n.t("fan.mode_auto"),
        omvix_core::FanMode::Max => i18n.t("fan.mode_max"),
        omvix_core::FanMode::Manual => i18n.t("fan.mode_manual"),
        omvix_core::FanMode::CustomCurve => i18n.t("fan.mode_curve"),
    }
}

fn show_mode_change_osd(title: &str, subtitle: &str, mode: PerformanceMode) {
    #[cfg(windows)]
    {
        let rgb = tray::performance_mode_ring_rgb(mode).0;
        omvix_windows::notifications::show_mode_osd(title, subtitle, rgb);
    }
    #[cfg(not(windows))]
    let _ = (title, subtitle, mode);
}

fn omen_action_to_code(action: &OmenKeyAction) -> u8 {
    match action {
        OmenKeyAction::ToggleWindow => 0,
        OmenKeyAction::CyclePerformanceMode => 1,
        OmenKeyAction::LaunchCustomCommand => 2,
    }
}

#[cfg(windows)]
struct SingleInstanceGuard(Option<isize>);

#[cfg(windows)]
impl SingleInstanceGuard {
    fn acquire() -> std::result::Result<Self, ()> {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;

        let name = HSTRING::from("Local\\OmvixHubSingleInstance");
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.map_err(|_| ())?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            return Err(());
        }
        Ok(Self(Some(handle.0 as isize)))
    }

    fn acquire_with_retry(attempts: usize, delay: Duration) -> std::result::Result<Self, ()> {
        let tries = attempts.max(1);
        for idx in 0..tries {
            if let Ok(guard) = Self::acquire() {
                return Ok(guard);
            }
            if idx + 1 < tries {
                thread::sleep(delay);
            }
        }
        Err(())
    }

    fn release(&mut self) {
        if let Some(raw) = self.0.take() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(raw as *mut std::ffi::c_void),
                );
            }
        }
    }
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(windows)]
fn restore_existing_instance_window() {
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, SetForegroundWindow, ShowWindow,
        SW_RESTORE, SW_SHOW,
    };

    unsafe extern "system" fn enum_proc(
        hwnd: HWND,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        let self_pid = std::process::id();
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || pid == self_pid {
            return windows::Win32::Foundation::BOOL(1);
        }

        let mut title_buf = [0u16; 128];
        let tlen = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
        if tlen <= 0 {
            return windows::Win32::Foundation::BOOL(1);
        }
        let title = String::from_utf16_lossy(&title_buf[..tlen as usize]);
        if !title.starts_with("Omvix Hub") {
            return windows::Win32::Foundation::BOOL(1);
        }

        let Ok(proc_handle) =
            (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return windows::Win32::Foundation::BOOL(1);
        };
        let mut path_buf = [0u16; 512];
        let mut path_len = path_buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_FORMAT(0),
                windows::core::PWSTR(path_buf.as_mut_ptr()),
                &mut path_len,
            )
        }
        .is_ok();
        unsafe {
            let _ = CloseHandle(proc_handle);
        }
        if !ok || path_len == 0 {
            return windows::Win32::Foundation::BOOL(1);
        }
        let exe_path = String::from_utf16_lossy(&path_buf[..path_len as usize]);
        let is_omvix_exe = std::path::Path::new(&exe_path)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("omvix-hub.exe"));
        if !is_omvix_exe {
            return windows::Win32::Foundation::BOOL(1);
        }

        let out_ptr = lparam.0 as *mut isize;
        if !out_ptr.is_null() {
            unsafe { *out_ptr = hwnd.0 as isize };
        }
        windows::Win32::Foundation::BOOL(0)
    }

    let mut found_raw: isize = 0;
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut found_raw as *mut isize) as isize),
        );
    }
    if found_raw != 0 {
        let hwnd = HWND(found_raw as *mut std::ffi::c_void);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(windows))]
fn restore_existing_instance_window() {}

#[cfg(windows)]
fn win32_show_async(hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_SHOW};

    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let _ = ShowWindowAsync(HWND(hwnd_raw as *mut std::ffi::c_void), SW_SHOW);
    }
}

#[cfg(not(windows))]
fn win32_show_async(_hwnd_raw: isize) {}

#[cfg(windows)]
fn win32_set_visible(hwnd_raw: isize, visible: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
    };

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        if visible {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(not(windows))]
fn win32_set_visible(_hwnd_raw: isize, _visible: bool) {}

#[cfg(windows)]
fn win32_post_close(hwnd_raw: isize) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

#[cfg(not(windows))]
fn win32_post_close(_hwnd_raw: isize) {}

#[cfg(windows)]
fn win32_visible_bounds(
    hwnd: windows::Win32::Foundation::HWND,
) -> Option<(
    windows::Win32::Foundation::RECT,
    windows::Win32::Foundation::RECT,
)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let mut wr = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut wr) }.is_err() {
        return None;
    }
    let mut vis = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut vis as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !dwm_ok || (vis.right - vis.left) <= 0 || (vis.bottom - vis.top) <= 0 {
        vis = wr;
    }
    Some((wr, vis))
}

#[cfg(windows)]
fn win32_dock_bottom_right(hwnd_raw: isize) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SystemParametersInfoW, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    let mut work = RECT::default();
    unsafe {
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_err()
        {
            return;
        }
        let Some((wr, vis)) = win32_visible_bounds(hwnd) else {
            return;
        };
        let vis_w = vis.right - vis.left;
        let vis_h = vis.bottom - vis.top;
        if vis_w <= 0 || vis_h <= 0 {
            return;
        }
        // Compensate for invisible DWM shadow margin so visible frame aligns cleanly at bottom-right.
        let shadow_left = vis.left - wr.left;
        let shadow_top = vis.top - wr.top;
        let target_vis_x = (work.right - vis_w - 10).max(work.left + 8);
        let target_vis_y = (work.bottom - vis_h - 10).max(work.top + 8);
        let target_x = target_vis_x - shadow_left;
        let target_y = target_vis_y - shadow_top;
        if (wr.left - target_x).abs() <= 1 && (wr.top - target_y).abs() <= 1 {
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            target_x,
            target_y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
fn win32_dock_bottom_right(_hwnd_raw: isize) {}

#[cfg(windows)]
fn win32_drawer_anchor_pos(
    hwnd_raw: isize,
    drawer_w: f32,
    drawer_h: f32,
    ppp: f32,
) -> Option<egui::Pos2> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    if hwnd_raw == 0 || !ppp.is_finite() || ppp <= 0.0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    let mut work = RECT::default();
    let mut cr = RECT::default();
    unsafe {
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_err()
        {
            return None;
        }
        let (wr, vis) = win32_visible_bounds(hwnd)?;
        if GetClientRect(hwnd, &mut cr).is_err() {
            return None;
        }
        let nc_w = ((wr.right - wr.left) - (cr.right - cr.left)).max(0);
        let nc_h = ((wr.bottom - wr.top) - (cr.bottom - cr.top)).max(0);
        let outer_w = (drawer_w * ppp).round() as i32 + nc_w;
        let outer_h = (drawer_h * ppp).round() as i32 + nc_h;
        let px_x = (vis.left - outer_w + (vis.left - wr.left) - 8).max(work.left + 8);
        let px_y = vis
            .top
            .clamp(work.top + 8, (work.bottom - outer_h - 8).max(work.top + 8));
        Some(egui::pos2(px_x as f32 / ppp, px_y as f32 / ppp))
    }
}

#[cfg(windows)]
fn win32_find_drawer_hwnd(main_hwnd_raw: isize, drawer_title: &str) -> isize {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    let cur_pid = std::process::id();
    let title_w = HSTRING::from(drawer_title);
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title_w.as_ptr())) } {
        if !hwnd.is_invalid() && (hwnd.0 as isize) != main_hwnd_raw {
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid == cur_pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return hwnd.0 as isize;
            }
        }
    }

    struct SearchCtx {
        cur_pid: u32,
        main_hwnd: isize,
        found: isize,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut SearchCtx) };
        if (hwnd.0 as isize) == ctx.main_hwnd || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != ctx.cur_pid {
            return BOOL(1);
        }
        let mut buf = [0u16; 128];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len > 0 {
            let text = String::from_utf16_lossy(&buf[..len as usize]);
            if text.starts_with("Omvix Hub — ") {
                ctx.found = hwnd.0 as isize;
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    let mut ctx = SearchCtx {
        cur_pid,
        main_hwnd: main_hwnd_raw,
        found: 0,
    };
    let _ = unsafe {
        EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut SearchCtx) as isize),
        )
    };
    ctx.found
}

#[cfg(windows)]
fn win32_link_drawer_owner(drawer_hwnd_raw: isize, main_hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWLP_HWNDPARENT,
    };

    if drawer_hwnd_raw == 0 || main_hwnd_raw == 0 || drawer_hwnd_raw == main_hwnd_raw {
        return;
    }
    let drawer = HWND(drawer_hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        if GetWindowLongPtrW(drawer, GWLP_HWNDPARENT) != main_hwnd_raw {
            let _ = SetWindowLongPtrW(drawer, GWLP_HWNDPARENT, main_hwnd_raw);
        }
    }
}

#[cfg(windows)]
fn win32_set_window_movable(hwnd_raw: isize, movable: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnableMenuItem, GetSystemMenu, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED, SC_MOVE,
    };

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        let menu = GetSystemMenu(hwnd, false);
        if !menu.is_invalid() {
            let flags = MF_BYCOMMAND | if movable { MF_ENABLED } else { MF_GRAYED };
            let _ = EnableMenuItem(menu, SC_MOVE, flags);
        }
    }
}

#[cfg(windows)]
fn win32_sync_drawer_pos(main_hwnd_raw: isize, drawer_hwnd_raw: isize) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SystemParametersInfoW, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    if main_hwnd_raw == 0 || drawer_hwnd_raw == 0 {
        return;
    }
    let main_hwnd = HWND(main_hwnd_raw as *mut std::ffi::c_void);
    let drawer_hwnd = HWND(drawer_hwnd_raw as *mut std::ffi::c_void);
    let mut work = RECT::default();
    unsafe {
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_err()
        {
            return;
        }
        let Some((_m_wr, m_vis)) = win32_visible_bounds(main_hwnd) else {
            return;
        };
        let Some((d_wr, d_vis)) = win32_visible_bounds(drawer_hwnd) else {
            return;
        };
        let d_vis_w = d_vis.right - d_vis.left;
        let d_vis_h = d_vis.bottom - d_vis.top;
        if d_vis_w <= 0 || d_vis_h <= 0 {
            return;
        }
        let d_shadow_left = d_vis.left - d_wr.left;
        let d_shadow_top = d_vis.top - d_wr.top;
        let target_vis_x = (m_vis.left - d_vis_w - 8).max(work.left + 8);
        let target_vis_y = m_vis
            .top
            .clamp(work.top + 8, (work.bottom - d_vis_h - 8).max(work.top + 8));
        let target_x = target_vis_x - d_shadow_left;
        let target_y = target_vis_y - d_shadow_top;
        if (d_wr.left - target_x).abs() <= 1 && (d_wr.top - target_y).abs() <= 1 {
            return;
        }
        let _ = SetWindowPos(
            drawer_hwnd,
            HWND::default(),
            target_x,
            target_y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[cfg(windows)]
fn win32_is_window(hwnd_raw: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    if !unsafe { IsWindow(hwnd) }.as_bool() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
}

#[cfg(windows)]
fn win32_raise_window_pair(main_hwnd_raw: isize, drawer_hwnd_raw: isize, drawer_is_active: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };

    if main_hwnd_raw == 0 || drawer_hwnd_raw == 0 {
        return;
    }
    let main_hwnd = HWND(main_hwnd_raw as *mut std::ffi::c_void);
    let drawer_hwnd = HWND(drawer_hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        if drawer_is_active {
            // Drawer is already focused/on top; bring owned main cockpit right beneath it.
            let _ = SetWindowPos(
                main_hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                main_hwnd,
                drawer_hwnd,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        } else {
            // Main cockpit gained focus (e.g. via Alt+Tab); raise the owned drawer right above it.
            let _ = SetWindowPos(
                drawer_hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(windows)]
fn win32_show_and_focus_pair(main_hwnd_raw: isize, drawer_hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOP,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE, SW_SHOW, SW_SHOWNA,
    };

    if main_hwnd_raw == 0 {
        return;
    }
    let main_hwnd = HWND(main_hwnd_raw as *mut std::ffi::c_void);
    unsafe {
        let _ = ShowWindow(main_hwnd, SW_SHOW);
        if IsIconic(main_hwnd).as_bool() {
            let _ = ShowWindow(main_hwnd, SW_RESTORE);
        }
        let _ = BringWindowToTop(main_hwnd);
        let _ = SetForegroundWindow(main_hwnd);
        if win32_is_window(drawer_hwnd_raw) {
            let dh = HWND(drawer_hwnd_raw as *mut std::ffi::c_void);
            let _ = ShowWindow(dh, SW_SHOWNA);
            let _ = SetWindowPos(
                dh,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(not(windows))]
fn win32_drawer_anchor_pos(
    _hwnd_raw: isize,
    _drawer_w: f32,
    _drawer_h: f32,
    _ppp: f32,
) -> Option<egui::Pos2> {
    None
}

#[cfg(not(windows))]
fn win32_find_drawer_hwnd(_main_hwnd_raw: isize, _drawer_title: &str) -> isize {
    0
}

#[cfg(not(windows))]
fn win32_link_drawer_owner(_drawer_hwnd_raw: isize, _main_hwnd_raw: isize) {}

#[cfg(not(windows))]
fn win32_set_window_movable(_hwnd_raw: isize, _movable: bool) {}

#[cfg(not(windows))]
fn win32_sync_drawer_pos(_main_hwnd_raw: isize, _drawer_hwnd_raw: isize) {}

#[cfg(not(windows))]
fn win32_is_window(_hwnd_raw: isize) -> bool {
    false
}

#[cfg(not(windows))]
fn win32_raise_window_pair(
    _main_hwnd_raw: isize,
    _drawer_hwnd_raw: isize,
    _drawer_is_active: bool,
) {
}

#[cfg(not(windows))]
fn win32_show_and_focus_pair(_main_hwnd_raw: isize, _drawer_hwnd_raw: isize) {}

#[cfg(windows)]
fn is_shift_held_at_startup() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    let state = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) };
    ((state as u16) & 0x8000) != 0
}

#[cfg(not(windows))]
fn is_shift_held_at_startup() -> bool {
    false
}

#[cfg(windows)]
fn parse_wait_pid_arg(args: &[String]) -> Option<u32> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--wait-pid" {
            if let Some(val) = iter.next() {
                if let Ok(pid) = val.parse::<u32>() {
                    if pid > 0 {
                        return Some(pid);
                    }
                }
            }
        } else if let Some(val) = arg.strip_prefix("--wait-pid=") {
            if let Ok(pid) = val.parse::<u32>() {
                if pid > 0 {
                    return Some(pid);
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn wait_for_parent_pid_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    if pid == 0 || pid == std::process::id() {
        return;
    }
    if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        if !handle.is_invalid() {
            unsafe {
                let _ = WaitForSingleObject(handle, 8000);
                let _ = CloseHandle(handle);
            }
        }
    }
}

#[cfg(windows)]
fn try_shell_elevate_self(forward_safe: bool) -> std::result::Result<(), ()> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let Ok(exe) = std::env::current_exe() else {
        return Err(());
    };
    let verb = HSTRING::from("runas");
    let file = HSTRING::from(exe.as_os_str());
    let dir_hstring = exe.parent().map(|p| HSTRING::from(p.as_os_str()));
    let dir_pcwstr = dir_hstring
        .as_ref()
        .map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr()));
    let mut param_str = format!("--no-elevate --wait-pid {}", std::process::id());
    if forward_safe {
        param_str.push_str(" --safe");
    }
    let params = HSTRING::from(param_str);
    let res = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            dir_pcwstr,
            SW_SHOWNORMAL,
        )
    };
    if res.0 as isize > 32 {
        Ok(())
    } else {
        tracing::warn!("ShellExecuteW(runas) declined or failed: {:?}", res.0);
        Err(())
    }
}

#[cfg(windows)]
fn install_fan_safety_panic_hook(
    log_handle: Option<LogHandle>,
    hw_fan_override_active: Arc<AtomicBool>,
) {
    use std::sync::Once;
    static HOOK_ONCE: Once = Once::new();
    static PANIC_RECOVERY_RUNNING: AtomicBool = AtomicBool::new(false);

    HOOK_ONCE.call_once(|| {
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            previous_hook(panic_info);

            if hw_fan_override_active.load(Ordering::Acquire)
                && !PANIC_RECOVERY_RUNNING.swap(true, Ordering::SeqCst)
            {
                let (tx, rx) = mpsc::channel();
                let _ = thread::Builder::new()
                    .name("panic-fan-restore".to_string())
                    .spawn(move || {
                        let res = omvix_windows::thermal_fan::restore_fan_auto_fresh_wmi();
                        let _ = tx.send(res);
                    });
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(Ok(())) => {
                        tracing::warn!("Panic safety hook restored BIOS Auto fan control");
                    }
                    Ok(Err(err)) => {
                        tracing::error!("Panic safety hook failed to restore Auto fan: {err}");
                    }
                    Err(_) => {
                        tracing::error!(
                            "Panic safety hook timed out after 2s restoring BIOS Auto fan"
                        );
                    }
                }
                if let Some(ref h) = log_handle {
                    h.flush();
                }
                PANIC_RECOVERY_RUNNING.store(false, Ordering::SeqCst);
            }
        }));
    });
}

fn main() {
    #[cfg(windows)]
    omvix_windows::paths::harden_dll_search_path();

    let args: Vec<String> = std::env::args().collect();

    #[cfg(windows)]
    if args.iter().any(|a| a == "--battery-service") {
        if let Err(err) = omvix_windows::battery_service::run_service_dispatcher() {
            eprintln!("OmvixBatteryService error: {err}");
        }
        return;
    }

    #[cfg(windows)]
    if args.iter().any(|a| a == "--uninstall-cleanup") {
        let purge_user_data = args.iter().any(|a| a == "--purge-user-data");
        match omvix_windows::uninstall::run_uninstall_cleanup(
            omvix_windows::uninstall::UninstallCleanupOptions { purge_user_data },
        ) {
            Ok(report) => {
                println!(
                    "Omvix Hub uninstall cleanup complete (service_removed={}, autostart_removed={}, program_data_removed={}, user_data_removed={}, deferred_reboot={})",
                    report.service_removed,
                    report.autostart_removed,
                    report.program_data_removed,
                    report.user_data_removed,
                    report.deferred_reboot
                );
                for warn in &report.warnings {
                    eprintln!("Warning: {warn}");
                }
                return;
            }
            Err(err) => {
                eprintln!("Omvix Hub uninstall cleanup failed: {err}");
                std::process::exit(1);
            }
        }
    }

    #[cfg(windows)]
    if args.iter().any(|a| a == "--register-autostart") {
        let res = std::env::current_exe()
            .map_err(omvix_core::OmvixError::from)
            .and_then(|exe| omvix_windows::autostart::register_installed_autostart_task(&exe));
        match res {
            Ok(()) => {
                println!("Registered Omvix Hub elevated autostart task");
                return;
            }
            Err(err) => {
                eprintln!("Failed registering Omvix Hub autostart task: {err}");
                std::process::exit(1);
            }
        }
    }

    let smoke_test = args.iter().any(|a| a == "--smoke-test");
    let cli_safe = args.iter().any(|a| a == "--safe");
    let shift_held = !smoke_test && is_shift_held_at_startup();
    #[cfg(windows)]
    let no_elevate = args.iter().any(|a| a == "--no-elevate");

    if smoke_test {
        let cfg_path = AppConfig::default_config_path();
        let outcome = AppConfig::load_or_quarantine_corrupt(&cfg_path);
        let i18n = I18n::new(&outcome.config.general.language);
        let log_handle = init_logging(&outcome.config.logging, true).ok();
        let (rgba, w, h) = build_tray_icon_rgba();
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        tracing::info!(
            title = %i18n.t("app.title"),
            lang = %i18n.active_language(),
            "Omvix Hub smoke test passed"
        );
        if let Some(h) = log_handle {
            h.flush();
        }
        println!("{} smoke test OK", i18n.t("app.title"));
        return;
    }

    #[cfg(windows)]
    let wait_pid = parse_wait_pid_arg(&args);

    #[cfg(windows)]
    let single_instance = {
        if let Some(parent_pid) = wait_pid {
            wait_for_parent_pid_exit(parent_pid);
        }
        let mut guard = match SingleInstanceGuard::acquire_with_retry(
            if wait_pid.is_some() { 20 } else { 1 },
            Duration::from_millis(150),
        ) {
            Ok(g) => g,
            Err(()) => {
                restore_existing_instance_window();
                return;
            }
        };

        if !no_elevate && !omvix_windows::system_info::is_process_elevated() {
            if try_shell_elevate_self(cli_safe || shift_held).is_ok() {
                guard.release();
                return;
            }
            Some(guard)
        } else {
            Some(guard)
        }
    };

    let cfg_path = AppConfig::default_config_path();
    let cfg_existed = cfg_path.exists();
    let outcome = AppConfig::load_or_quarantine_corrupt(&cfg_path);
    let mut cfg = outcome.config;
    let mut cfg_warnings = outcome.warnings;
    if cfg.general.theme == "light"
        && cfg.general.custom_theme == CustomThemeConfig::preset_dark_slate()
    {
        cfg.general.custom_theme = CustomThemeConfig::preset_clean_light();
    } else if cfg.general.custom_theme.is_legacy_bluish_dark_slate() {
        cfg.general.custom_theme = CustomThemeConfig::preset_dark_slate();
    }
    let log_handle = init_logging(&cfg.logging, false).ok();
    if omvix_core::is_portable_mode() {
        tracing::info!(
            config = %cfg_path.display(),
            logs = %cfg.logging.resolved_dir().display(),
            "Portable mode active (portable.flag detected)"
        );
    }
    let hw_fan_override_active = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    install_fan_safety_panic_hook(log_handle.clone(), Arc::clone(&hw_fan_override_active));
    for warning in &cfg_warnings {
        tracing::warn!("Config validation notice: {warning}");
    }
    let i18n = I18n::new(&cfg.general.language);
    if outcome.load_failed {
        let err_detail = outcome.load_error.as_deref().unwrap_or("parse error");
        if let Some(ref backup_path) = outcome.corrupt_backup {
            let backup_str = backup_path.display().to_string();
            cfg_warnings = vec![i18n.t_fmt(
                "config.corrupt_backup_notice",
                &[("path", &backup_str), ("error", err_detail)],
            )];
            let _ = cfg.save_to_path(&cfg_path);
        } else if cfg_existed {
            cfg_warnings =
                vec![i18n.t_fmt("config.corrupt_rename_failed", &[("error", err_detail)])];
        }
    } else if cfg_existed && !cfg_warnings.is_empty() {
        let _ = cfg.save_to_path(&cfg_path);
    }
    #[cfg(windows)]
    omvix_windows::updater::cleanup_stale_update_artifacts();

    let crash_guard_path = crash_guard_path_for(&cfg_path);
    let mut crash_guard_state = CrashGuardState::load_from_path(&crash_guard_path);
    let safe_mode_reason = resolve_startup_safe_mode(cli_safe, shift_held, &crash_guard_state);
    crash_guard_state.record_launch_start(current_unix_secs());
    if let Err(err) = crash_guard_state.save_to_path(&crash_guard_path) {
        tracing::warn!("Failed saving startup crash guard state: {err}");
    }
    if let Some(reason) = safe_mode_reason {
        tracing::warn!(
            ?reason,
            "Starting Omvix Hub in Safe Mode (all hardware writes disabled)"
        );
    }
    let crash_guard = Arc::new(Mutex::new(crash_guard_state));

    tracing::info!(lang = %i18n.active_language(), "Launching Omvix Hub desktop GUI");

    let start_visible = !cfg.general.start_minimized
        || safe_mode_reason.is_some()
        || !cfg.general.first_run_completed;
    let (rgba, icon_w, icon_h) = build_tray_icon_rgba();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Omvix Hub")
        .with_inner_size(COMPACT_SIZE)
        .with_min_inner_size([440.0, 580.0])
        .with_resizable(false)
        .with_maximize_button(false)
        .with_visible(start_visible)
        .with_icon(Arc::new(egui::IconData {
            rgba,
            width: icon_w,
            height: icon_h,
        }));

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(
                eframe::egui_wgpu::WgpuSetupCreateNew {
                    power_preference: eframe::wgpu::PowerPreference::LowPower,
                    ..Default::default()
                },
            ),
            ..Default::default()
        },
        ..Default::default()
    };

    let tray_ctrl = if tray::is_shell_tray_ready() {
        match TrayController::new(&i18n) {
            Ok(t) => Some(t),
            Err(err) => {
                tracing::warn!("Could not initialize system tray icon: {err}");
                None
            }
        }
    } else {
        tracing::info!(
            "Windows shell tray not ready yet at startup; deferring tray icon initialization"
        );
        None
    };

    let hwnd_atomic = Arc::new(AtomicIsize::new(0));
    let hwnd_setup = Arc::clone(&hwnd_atomic);

    if let Err(err) = eframe::run_native(
        "Omvix Hub",
        options,
        Box::new(move |cc| {
            let wgpu_adapter_summary = cc.wgpu_render_state.as_ref().map(|rs| {
                let info = rs.adapter.get_info();
                tracing::info!(
                    adapter = %info.name,
                    backend = ?info.backend,
                    device_type = ?info.device_type,
                    "Initialized wgpu graphics adapter"
                );
                format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
            });

            #[cfg(windows)]
            if let Ok(wh) = cc.window_handle() {
                if let RawWindowHandle::Win32(h) = wh.as_raw() {
                    hwnd_setup.store(h.hwnd.get(), Ordering::SeqCst);
                    tracing::debug!(hwnd = h.hwnd.get(), "Captured native Win32 HWND");
                }
            }

            theme::configure_fonts(&cc.egui_ctx);
            theme::apply_theme(
                &cc.egui_ctx,
                &cfg.general.custom_theme,
                cfg.general.font_scale_pct,
            );
            let app = OmvixApp::new(
                cc.egui_ctx.clone(),
                cfg,
                cfg_path,
                cfg_warnings,
                i18n,
                tray_ctrl,
                log_handle,
                hwnd_atomic,
                safe_mode_reason,
                crash_guard,
                crash_guard_path,
                hw_fan_override_active,
                #[cfg(windows)]
                single_instance,
            );
            if let Some(summary) = wgpu_adapter_summary {
                if let Ok(mut st) = app.state.lock() {
                    st.wgpu_adapter_summary = Some(summary);
                }
            }
            Ok(Box::new(app))
        }),
    ) {
        tracing::error!("eframe exited with error: {err}");
    }
}

enum PendingOsd {
    Perf(PerformanceMode, Instant),
    Fan(omvix_core::FanMode, Instant),
    Battery(String, Instant),
}

struct OmvixApp {
    cfg: AppConfig,
    cfg_path: PathBuf,
    config_warnings: Vec<String>,
    i18n: I18n,
    show_wizard: bool,
    wizard: ui::wizard::WizardState,
    open_drawer: Option<Drawer>,
    monitor_tab: MonitorSubTab,
    fans_power_tab: FansPowerSubTab,
    extra_tab: ExtraSubTab,
    drawer_hwnd: isize,
    drawer_hwnd_atomic: Arc<AtomicIsize>,
    prev_dock_locked: Option<bool>,
    drawer_dock_locked: Option<bool>,
    pending_dock_frames: u8,
    pending_hide_frames: u8,
    last_applied_main_theme: Option<(CustomThemeConfig, u8)>,
    last_applied_drawer_theme: Option<(CustomThemeConfig, u8)>,
    last_shown_at: Instant,
    prev_focused: bool,
    drawer_prev_focused: bool,
    config_dirty_since: Option<Instant>,
    worker_dead: bool,
    worker_dead_recovery_attempted: bool,
    performance_draft: ui::performance::PerformanceDraftState,
    profiles_draft: ui::profiles::ProfilesDraftState,
    battery_draft: ui::battery::BatteryDraftState,
    lighting_draft: ui::lighting_display::LightingDisplayDraftState,
    appearance_draft: ui::appearance::AppearanceDraftState,
    hotkeys_draft: ui::hotkeys::HotkeysDraftState,
    overlay_draft: ui::overlay::OverlayDraftState,
    settings_draft: ui::settings::SettingsThemeDraft,
    hotkey_bind_status: ui::hotkeys::HotkeyBindStatus,
    overlay_hotkey_bind_status: ui::hotkeys::HotkeyBindStatus,
    hotkey_capture_active: Arc<AtomicBool>,
    last_seen_auto_revision: u64,
    last_seen_config_sync_rev: u64,
    last_seen_autostart_sync_rev: u64,
    pending_osd: Option<PendingOsd>,
    window_visible: Arc<AtomicBool>,
    prev_ui_visible: bool,
    hwnd_atomic: Arc<AtomicIsize>,
    force_quit: Arc<AtomicBool>,
    clean_quit_started: Arc<AtomicBool>,
    omen_action_code: Arc<AtomicU8>,
    quitting: bool,
    tray: Option<TrayController>,
    tray_initialized: Arc<AtomicBool>,
    tray_retry_last: Option<Instant>,
    tray_retry_attempts: u8,
    worker: Option<BackgroundWorker>,
    state: Arc<Mutex<SharedState>>,
    signal_tx: Sender<AppSignal>,
    signal_rx: Receiver<AppSignal>,
    #[cfg(windows)]
    omen_listener: Option<ListenerHandle>,
    #[cfg(windows)]
    hotkey_listener: Option<ListenerHandle>,
    #[cfg(windows)]
    overlay_hotkey_listener: Option<ListenerHandle>,
    #[cfg(windows)]
    power_listener: Option<PowerEventHandle>,
    #[cfg(windows)]
    single_instance: Option<SingleInstanceGuard>,
    crash_guard: Arc<Mutex<CrashGuardState>>,
    crash_guard_path: PathBuf,
    log_handle: Option<LogHandle>,
    hw_fan_override_active: Arc<AtomicBool>,
    cached_snapshot: Arc<SharedState>,
    last_snapshot_rev: u64,
    last_dock_sync_at: Option<Instant>,
    last_dock_outer_rect: Option<egui::Rect>,
    last_dock_ppp: f32,
    last_drawer_sync_at: Option<Instant>,
    last_drawer_outer_rect: Option<egui::Rect>,
}

impl OmvixApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        ctx: egui::Context,
        cfg: AppConfig,
        cfg_path: PathBuf,
        config_warnings: Vec<String>,
        i18n: I18n,
        tray: Option<TrayController>,
        log_handle: Option<LogHandle>,
        hwnd_atomic: Arc<AtomicIsize>,
        initial_safe_mode: Option<SafeModeReason>,
        crash_guard: Arc<Mutex<CrashGuardState>>,
        crash_guard_path: PathBuf,
        hw_fan_override_active: Arc<AtomicBool>,
        #[cfg(windows)] single_instance: Option<SingleInstanceGuard>,
    ) -> Self {
        let initial_visible = !cfg.general.start_minimized
            || initial_safe_mode.is_some()
            || !cfg.general.first_run_completed;
        let show_wizard = !cfg.general.first_run_completed && initial_safe_mode.is_none();
        let window_visible = Arc::new(AtomicBool::new(initial_visible));
        let force_quit = Arc::new(AtomicBool::new(false));
        let clean_quit_started = Arc::new(AtomicBool::new(false));
        let omen_action_code = Arc::new(AtomicU8::new(omen_action_to_code(
            &cfg.hotkeys.omen_key_action,
        )));

        let worker = BackgroundWorker::spawn(
            cfg.clone(),
            Some(ctx.clone()),
            Arc::clone(&window_visible),
            initial_safe_mode,
            Arc::clone(&crash_guard),
            crash_guard_path.clone(),
            Arc::clone(&hw_fan_override_active),
        );
        let state = worker.state();
        if !config_warnings.is_empty() {
            let joined = config_warnings.join(" | ");
            if let Ok(mut st) = state.lock() {
                st.set_toast(joined, true);
            }
        }
        let (signal_tx, signal_rx) = mpsc::channel::<AppSignal>();

        // Event-driven tray dispatcher (0 Hz idle CPU); routes window ops to the UI thread safely.
        let tray_tx = signal_tx.clone();
        let wake_ctx = ctx.clone();
        let tray_vis = Arc::clone(&window_visible);
        let tray_hwnd = Arc::clone(&hwnd_atomic);
        let _tray_drawer_hwnd = Arc::new(AtomicIsize::new(0));
        let drawer_hwnd_atomic = Arc::clone(&_tray_drawer_hwnd);
        let tray_force_quit = Arc::clone(&force_quit);
        let tray_quit_started = Arc::clone(&clean_quit_started);
        let _worker_clone_for_tray = worker_command_proxy(&worker);
        let (tray_action_tx, tray_action_rx) = mpsc::channel::<TrayAction>();
        TrayController::install_event_handlers(tray_action_tx);
        let _ = thread::Builder::new()
            .name("tray-dispatch".to_string())
            .spawn(move || {
                while let Ok(action) = tray_action_rx.recv() {
                    match action {
                        TrayAction::ShowAndFocus => {
                            tray_vis.store(true, Ordering::SeqCst);
                            win32_show_async(tray_hwnd.load(Ordering::SeqCst));
                            let _ = tray_tx.send(AppSignal::ShowAndFocus);
                            wake_ctx.request_repaint();
                        }
                        TrayAction::ToggleWindow => {
                            if tray_vis.load(Ordering::SeqCst) {
                                tray_vis.store(false, Ordering::SeqCst);
                                let _ = tray_tx.send(AppSignal::RequestHide);
                            } else {
                                tray_vis.store(true, Ordering::SeqCst);
                                win32_show_async(tray_hwnd.load(Ordering::SeqCst));
                                let _ = tray_tx.send(AppSignal::SyncVisibility(true));
                            }
                            wake_ctx.request_repaint();
                        }
                        TrayAction::ToggleOverlay => {
                            let _ = _worker_clone_for_tray.send(WorkerCommand::ToggleOverlay);
                            wake_ctx.request_repaint();
                        }
                        TrayAction::SetPerformance(mode) => {
                            let _ = _worker_clone_for_tray
                                .send(WorkerCommand::SetPerformanceMode(mode));
                            let _ = tray_tx.send(AppSignal::TrayPerfChanged(mode));
                            wake_ctx.request_repaint();
                        }
                        TrayAction::SetFan(mode) => {
                            let _ = _worker_clone_for_tray.send(WorkerCommand::SetFanMode {
                                mode,
                                gpu_mode: Some(mode),
                                manual_speed_pct: None,
                                gpu_manual_speed_pct: None,
                            });
                            let _ = tray_tx.send(AppSignal::TrayFanChanged(mode));
                            wake_ctx.request_repaint();
                        }
                        TrayAction::ApplyBatteryPreset {
                            enabled,
                            stop_pct,
                            start_pct,
                        } => {
                            let _ = tray_tx.send(AppSignal::TrayBatteryPreset {
                                enabled,
                                stop_pct,
                                start_pct,
                            });
                            wake_ctx.request_repaint();
                        }
                        TrayAction::Quit => {
                            tracing::info!("Tray Quit action triggered");
                            tray_force_quit.store(true, Ordering::SeqCst);
                            let hwnd_raw = tray_hwnd.load(Ordering::SeqCst);
                            let _ = tray_tx.send(AppSignal::QuitRequested);
                            win32_post_close(hwnd_raw);
                            wake_ctx.request_repaint();

                            let quit_started_chk = Arc::clone(&tray_quit_started);
                            let wake_again = wake_ctx.clone();
                            let _ = thread::Builder::new()
                                .name("quit-watchdog".to_string())
                                .spawn(move || {
                                    thread::sleep(Duration::from_millis(250));
                                    if !quit_started_chk.load(Ordering::SeqCst) {
                                        // Nudge hidden winit event loop async to process WM_CLOSE cleanly
                                        win32_show_async(hwnd_raw);
                                        win32_post_close(hwnd_raw);
                                        wake_again.request_repaint();
                                        thread::sleep(Duration::from_millis(4500));
                                    } else {
                                        thread::sleep(Duration::from_millis(4500));
                                    }
                                    tracing::warn!(
                                        "Tray quit watchdog forcing clean process termination"
                                    );
                                    std::process::exit(0);
                                });
                            return;
                        }
                    }
                }
            });

        let dock_initial = if cfg.general.dock_bottom_right && initial_visible {
            2
        } else {
            0
        };
        let initial_main_theme = (cfg.general.custom_theme.clone(), cfg.general.font_scale_pct);
        let tray_initialized = Arc::new(AtomicBool::new(tray.is_some()));
        let mut app = Self {
            cfg,
            cfg_path,
            config_warnings,
            i18n,
            show_wizard,
            wizard: ui::wizard::WizardState::default(),
            open_drawer: None,
            monitor_tab: MonitorSubTab::default(),
            fans_power_tab: FansPowerSubTab::default(),
            extra_tab: ExtraSubTab::default(),
            drawer_hwnd: 0,
            drawer_hwnd_atomic,
            prev_dock_locked: None,
            drawer_dock_locked: None,
            pending_dock_frames: dock_initial,
            pending_hide_frames: 0,
            last_applied_main_theme: Some(initial_main_theme),
            last_applied_drawer_theme: None,
            last_shown_at: Instant::now(),
            prev_focused: true,
            drawer_prev_focused: false,
            config_dirty_since: None,
            worker_dead: false,
            worker_dead_recovery_attempted: false,
            performance_draft: ui::performance::PerformanceDraftState::default(),
            profiles_draft: ui::profiles::ProfilesDraftState::default(),
            battery_draft: ui::battery::BatteryDraftState::default(),
            lighting_draft: ui::lighting_display::LightingDisplayDraftState::default(),
            appearance_draft: ui::appearance::AppearanceDraftState::default(),
            hotkeys_draft: ui::hotkeys::HotkeysDraftState::default(),
            overlay_draft: ui::overlay::OverlayDraftState::default(),
            settings_draft: ui::settings::SettingsThemeDraft::default(),
            hotkey_bind_status: ui::hotkeys::HotkeyBindStatus::Disabled,
            overlay_hotkey_bind_status: ui::hotkeys::HotkeyBindStatus::Disabled,
            hotkey_capture_active: Arc::new(AtomicBool::new(false)),
            last_seen_auto_revision: 0,
            last_seen_config_sync_rev: 0,
            last_seen_autostart_sync_rev: 0,
            pending_osd: None,
            window_visible,
            prev_ui_visible: initial_visible,
            hwnd_atomic,
            force_quit,
            clean_quit_started,
            omen_action_code,
            quitting: false,
            tray,
            tray_initialized: Arc::clone(&tray_initialized),
            tray_retry_last: None,
            tray_retry_attempts: 0,
            worker: Some(worker),
            state,
            signal_tx,
            signal_rx,
            #[cfg(windows)]
            omen_listener: None,
            #[cfg(windows)]
            hotkey_listener: None,
            #[cfg(windows)]
            overlay_hotkey_listener: None,
            #[cfg(windows)]
            power_listener: None,
            #[cfg(windows)]
            single_instance,
            crash_guard,
            crash_guard_path,
            log_handle,
            hw_fan_override_active,
            cached_snapshot: Arc::new(SharedState::default()),
            last_snapshot_rev: 0,
            last_dock_sync_at: None,
            last_dock_outer_rect: None,
            last_dock_ppp: 0.0,
            last_drawer_sync_at: None,
            last_drawer_outer_rect: None,
        };
        if let Some(tray) = &mut app.tray {
            tray.update_labels(&app.i18n, initial_visible);
        }
        #[cfg(windows)]
        {
            if let Some(w) = &app.worker {
                let pwr_tx = worker_command_proxy(w);
                app.power_listener = Some(spawn_power_event_listener(move |ev| match ev {
                    SystemPowerEvent::Suspending => {
                        let (ack_tx, ack_rx) = mpsc::channel();
                        if pwr_tx.send(WorkerCommand::SystemSuspending(ack_tx)).is_ok()
                            && ack_rx.recv_timeout(Duration::from_secs(3)).is_err()
                        {
                            tracing::warn!("SystemSuspending safety hook timed out after 3s");
                        }
                    }
                    SystemPowerEvent::ShuttingDown => {
                        let (ack_tx, ack_rx) = mpsc::channel();
                        if pwr_tx
                            .send(WorkerCommand::SystemShuttingDown(ack_tx))
                            .is_ok()
                            && ack_rx.recv_timeout(Duration::from_secs(3)).is_err()
                        {
                            tracing::warn!("SystemShuttingDown safety hook timed out after 3s");
                        }
                    }
                    SystemPowerEvent::Resumed => {
                        let _ = pwr_tx.send(WorkerCommand::SystemResumed);
                    }
                }));
            }
        }
        app.rebind_hotkeys(&ctx);
        if !tray_initialized.load(Ordering::Relaxed) {
            ctx.request_repaint_after(TRAY_RETRY_INTERVAL);
            let wake_tray = ctx.clone();
            let init_flag = Arc::clone(&tray_initialized);
            let quit_flag = Arc::clone(&app.force_quit);
            let _ = thread::Builder::new()
                .name("omvix-tray-shell-wait".to_string())
                .spawn(move || {
                    for _ in 0..180 {
                        if init_flag.load(Ordering::Relaxed) || quit_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        if tray::is_shell_tray_ready() {
                            wake_tray.request_repaint();
                            thread::sleep(TRAY_RETRY_INTERVAL);
                        } else {
                            thread::sleep(Duration::from_millis(500));
                        }
                    }
                });
        }
        app
    }

    fn save_config(&mut self) {
        self.config_dirty_since = None;
        if let Err(err) = self.cfg.save_to_path(&self.cfg_path) {
            tracing::warn!("Failed to save config: {err}");
        }
    }

    fn flush_config_if_dirty(&mut self) {
        if self.config_dirty_since.is_some() {
            self.save_config();
        }
    }

    fn send_cmd(&self, cmd: WorkerCommand) {
        if let Some(w) = &self.worker {
            w.send(cmd);
        }
    }

    fn stop_hotkeys(&mut self) {
        #[cfg(windows)]
        {
            if let Some(old) = self.omen_listener.take() {
                old.stop();
            }
            if let Some(old) = self.hotkey_listener.take() {
                old.stop();
            }
            if let Some(old) = self.overlay_hotkey_listener.take() {
                old.stop();
            }
        }
    }

    /// Processes keyboard-only accessibility navigation (`Ctrl+1..4`, `Ctrl+Tab`, `Alt+Left/Right`, `Esc`).
    /// Returns `true` when `Esc` closed the open drawer viewport.
    fn process_keyboard_nav(
        &mut self,
        ctx: &egui::Context,
        running_exes_empty: bool,
        pending_cmds: &mut Vec<WorkerCommand>,
    ) -> bool {
        if self.hotkeys_draft.capturing_shortcut
            || self.overlay_draft.capturing_shortcut
            || ctx.wants_keyboard_input()
            || ctx.memory(|m| m.any_popup_open())
        {
            return false;
        }
        let (num1, num2, num3, num4, tab_next, tab_prev, alt_left, alt_right, esc) =
            ctx.input(|i| {
                let ctrl_only = i.modifiers.ctrl && !i.modifiers.alt;
                let alt_only = i.modifiers.alt && !i.modifiers.ctrl && !i.modifiers.shift;
                (
                    ctrl_only && i.key_pressed(egui::Key::Num1),
                    ctrl_only && i.key_pressed(egui::Key::Num2),
                    ctrl_only && i.key_pressed(egui::Key::Num3),
                    ctrl_only && i.key_pressed(egui::Key::Num4),
                    ctrl_only && !i.modifiers.shift && i.key_pressed(egui::Key::Tab),
                    ctrl_only && i.modifiers.shift && i.key_pressed(egui::Key::Tab),
                    alt_only && i.key_pressed(egui::Key::ArrowLeft),
                    alt_only && i.key_pressed(egui::Key::ArrowRight),
                    !i.modifiers.ctrl && !i.modifiers.alt && i.key_pressed(egui::Key::Escape),
                )
            });

        let mut changed = false;
        if num1 {
            self.open_drawer = Some(Drawer::Monitor);
            changed = true;
        } else if num2 {
            self.open_drawer = Some(Drawer::FansPower);
            changed = true;
        } else if num3 {
            self.open_drawer = Some(Drawer::Battery);
            changed = true;
        } else if num4 {
            self.open_drawer = Some(Drawer::Extra);
            changed = true;
        } else if tab_next {
            self.open_drawer = Some(
                self.open_drawer
                    .map(|d| d.next())
                    .unwrap_or(Drawer::Monitor),
            );
            changed = true;
        } else if tab_prev {
            self.open_drawer = Some(self.open_drawer.map(|d| d.prev()).unwrap_or(Drawer::Extra));
            changed = true;
        } else if alt_left || alt_right {
            match self.open_drawer {
                Some(Drawer::Monitor) => {
                    self.monitor_tab = if alt_right {
                        self.monitor_tab.next()
                    } else {
                        self.monitor_tab.prev()
                    };
                    changed = true;
                }
                Some(Drawer::FansPower) => {
                    self.fans_power_tab = if alt_right {
                        self.fans_power_tab.next()
                    } else {
                        self.fans_power_tab.prev()
                    };
                    changed = true;
                }
                Some(Drawer::Extra) => {
                    self.extra_tab = if alt_right {
                        self.extra_tab.next()
                    } else {
                        self.extra_tab.prev()
                    };
                    changed = true;
                }
                _ => {}
            }
        } else if esc && self.open_drawer.is_some() {
            self.open_drawer = None;
            ctx.request_repaint();
            return true;
        }

        if changed {
            if self.open_drawer == Some(Drawer::FansPower)
                && self.fans_power_tab == FansPowerSubTab::Profiles
                && running_exes_empty
            {
                pending_cmds.push(WorkerCommand::RefreshRunningProcesses);
            }
            ctx.request_repaint();
        }
        false
    }

    fn rebind_hotkeys(&mut self, ctx: &egui::Context) {
        self.omen_action_code.store(
            omen_action_to_code(&self.cfg.hotkeys.omen_key_action),
            Ordering::SeqCst,
        );
        #[cfg(windows)]
        {
            self.stop_hotkeys();

            let capture_omen = self.cfg.hotkeys.capture_omen_key;
            let tx = self.signal_tx.clone();
            let c = ctx.clone();
            let vis = Arc::clone(&self.window_visible);
            let hwnd = Arc::clone(&self.hwnd_atomic);
            let action_code = Arc::clone(&self.omen_action_code);
            let worker_tx = self.worker.as_ref().map(|w| w.sender_clone());
            self.omen_listener = Some(spawn_hp_wmi_event_listener(
                move || {
                    if !capture_omen {
                        return;
                    }
                    if action_code.load(Ordering::Relaxed) == 0 {
                        if vis.load(Ordering::SeqCst) {
                            vis.store(false, Ordering::SeqCst);
                            let _ = tx.send(AppSignal::RequestHide);
                        } else {
                            vis.store(true, Ordering::SeqCst);
                            win32_show_async(hwnd.load(Ordering::SeqCst));
                            let _ = tx.send(AppSignal::SyncVisibility(true));
                        }
                    } else {
                        let _ = tx.send(AppSignal::OmenKeyNonToggle);
                    }
                    c.request_repaint();
                },
                move |_event_id, _event_data| {
                    if let Some(ref wtx) = worker_tx {
                        let _ = wtx.send(WorkerCommand::PollExternalHardwareState);
                    }
                },
            ));

            if !self.hotkey_capture_active.load(Ordering::Relaxed)
                && !self.cfg.hotkeys.global_toggle_shortcut.trim().is_empty()
            {
                let combo = self.cfg.hotkeys.global_toggle_shortcut.trim().to_string();
                let tx = self.signal_tx.clone();
                let c = ctx.clone();
                let vis = Arc::clone(&self.window_visible);
                let hwnd = Arc::clone(&self.hwnd_atomic);
                let cap_active = Arc::clone(&self.hotkey_capture_active);
                match spawn_global_hotkey_listener(&combo, move || {
                    if cap_active.load(Ordering::Relaxed) {
                        return;
                    }
                    if vis.load(Ordering::SeqCst) {
                        vis.store(false, Ordering::SeqCst);
                        let _ = tx.send(AppSignal::RequestHide);
                    } else {
                        vis.store(true, Ordering::SeqCst);
                        win32_show_async(hwnd.load(Ordering::SeqCst));
                        let _ = tx.send(AppSignal::SyncVisibility(true));
                    }
                    c.request_repaint();
                }) {
                    Ok(handle) => {
                        self.hotkey_listener = Some(handle);
                        self.hotkey_bind_status = ui::hotkeys::HotkeyBindStatus::Bound(combo);
                    }
                    Err(err) => {
                        tracing::warn!("Global hotkey bind failed: {err}");
                        match &err {
                            HotkeyBindError::Conflict { shortcut, .. } => {
                                self.hotkey_bind_status =
                                    ui::hotkeys::HotkeyBindStatus::Conflict(shortcut.clone());
                                if let Ok(mut st) = self.state.lock() {
                                    st.set_toast(
                                        self.i18n
                                            .t("hotkeys.conflict_toast")
                                            .replace("{shortcut}", shortcut),
                                        true,
                                    );
                                }
                            }
                            HotkeyBindError::InvalidSyntax(msg) => {
                                self.hotkey_bind_status =
                                    ui::hotkeys::HotkeyBindStatus::Invalid(msg.clone());
                            }
                            HotkeyBindError::OsError { message, .. } => {
                                self.hotkey_bind_status =
                                    ui::hotkeys::HotkeyBindStatus::Error(message.clone());
                            }
                        }
                    }
                }
            } else {
                self.hotkey_bind_status = ui::hotkeys::HotkeyBindStatus::Disabled;
            }

            if !self.hotkey_capture_active.load(Ordering::Relaxed)
                && !self.cfg.overlay.toggle_shortcut.trim().is_empty()
            {
                let ov_combo = self.cfg.overlay.toggle_shortcut.trim().to_string();
                let ov_c = ctx.clone();
                let ov_cap_active = Arc::clone(&self.hotkey_capture_active);
                let ov_worker_tx = self.worker.as_ref().map(|w| w.sender_clone());
                match spawn_global_hotkey_listener(&ov_combo, move || {
                    if ov_cap_active.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(ref wtx) = ov_worker_tx {
                        let _ = wtx.send(WorkerCommand::ToggleOverlay);
                    }
                    ov_c.request_repaint();
                }) {
                    Ok(handle) => {
                        self.overlay_hotkey_listener = Some(handle);
                        self.overlay_hotkey_bind_status =
                            ui::hotkeys::HotkeyBindStatus::Bound(ov_combo);
                    }
                    Err(err) => {
                        tracing::warn!("Overlay global hotkey bind failed: {err}");
                        match &err {
                            HotkeyBindError::Conflict { shortcut, .. } => {
                                self.overlay_hotkey_bind_status =
                                    ui::hotkeys::HotkeyBindStatus::Conflict(shortcut.clone());
                                if let Ok(mut st) = self.state.lock() {
                                    st.set_toast(
                                        self.i18n
                                            .t("hotkeys.conflict_toast")
                                            .replace("{shortcut}", shortcut),
                                        true,
                                    );
                                }
                            }
                            HotkeyBindError::InvalidSyntax(msg) => {
                                self.overlay_hotkey_bind_status =
                                    ui::hotkeys::HotkeyBindStatus::Invalid(msg.clone());
                            }
                            HotkeyBindError::OsError { message, .. } => {
                                self.overlay_hotkey_bind_status =
                                    ui::hotkeys::HotkeyBindStatus::Error(message.clone());
                            }
                        }
                    }
                }
            } else {
                self.overlay_hotkey_bind_status = ui::hotkeys::HotkeyBindStatus::Disabled;
            }
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    fn reset_drawer_handles(&mut self) {
        self.drawer_hwnd = 0;
        self.drawer_hwnd_atomic.store(0, Ordering::SeqCst);
        self.drawer_dock_locked = None;
        self.drawer_prev_focused = false;
        self.last_applied_drawer_theme = None;
    }

    fn finish_hide_main_window(&mut self, ctx: &egui::Context) {
        self.pending_hide_frames = 0;
        self.prev_ui_visible = false;
        self.window_visible.store(false, Ordering::SeqCst);
        win32_set_visible(self.hwnd_atomic.load(Ordering::SeqCst), false);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        self.flush_config_if_dirty();
        if let Some(tray) = &mut self.tray {
            tray.update_visibility_label(&self.i18n, false);
        }
    }

    fn request_hide(&mut self, ctx: &egui::Context) {
        self.prev_ui_visible = false;
        self.hotkeys_draft.capturing_shortcut = false;
        self.overlay_draft.capturing_shortcut = false;
        self.overlay_draft.capture_error = None;
        let prev_dh = self.drawer_hwnd;
        let had_drawer = self.open_drawer.is_some() || win32_is_window(prev_dh);
        self.open_drawer = None;
        if prev_dh != 0 {
            win32_set_visible(prev_dh, false);
        }
        ctx.send_viewport_cmd_to(
            egui::ViewportId::from_hash_of("omvix_drawer_viewport"),
            egui::ViewportCommand::Close,
        );
        self.reset_drawer_handles();

        if had_drawer {
            // Keep main window alive through one full eframe pass so `remove_viewports_not_in`
            // cleanly destroys the secondary drawer viewport before hiding the main window.
            self.pending_hide_frames = 2;
            ctx.request_repaint();
        } else {
            self.finish_hide_main_window(ctx);
        }
    }

    fn show_and_focus_window(&mut self, ctx: &egui::Context) {
        self.pending_hide_frames = 0;
        let became_visible = !self.prev_ui_visible;
        self.prev_ui_visible = true;
        self.window_visible.store(true, Ordering::SeqCst);
        if became_visible {
            self.send_cmd(WorkerCommand::PollExternalHardwareState);
        }
        let hwnd = self.hwnd_atomic.load(Ordering::SeqCst);
        if self.cfg.general.dock_bottom_right {
            win32_dock_bottom_right(hwnd);
        }
        win32_show_and_focus_pair(hwnd, self.drawer_hwnd);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.last_shown_at = Instant::now();
        self.prev_focused = true;
        if self.cfg.general.dock_bottom_right {
            self.pending_dock_frames = 2;
            ctx.request_repaint();
        }
        if let Some(tray) = &mut self.tray {
            tray.update_visibility_label(&self.i18n, true);
        }
    }

    fn sync_window_visibility(&mut self, ctx: &egui::Context, visible: bool) {
        if visible {
            self.show_and_focus_window(ctx);
        } else {
            self.request_hide(ctx);
        }
    }

    fn cycle_performance_mode(&mut self) {
        if self.state.lock().ok().and_then(|s| s.safe_mode).is_some() {
            self.send_cmd(WorkerCommand::SetPerformanceMode(
                self.cfg.thermal_fan.performance_mode,
            ));
            return;
        }
        let current = self
            .state
            .lock()
            .ok()
            .map(|s| s.effective_performance_mode)
            .unwrap_or(self.cfg.thermal_fan.performance_mode);
        let next = match current {
            PerformanceMode::Quiet => PerformanceMode::Balanced,
            PerformanceMode::Balanced => PerformanceMode::Performance,
            PerformanceMode::Performance => PerformanceMode::Quiet,
        };
        self.pending_osd = Some(PendingOsd::Perf(next, Instant::now()));
        self.send_cmd(WorkerCommand::SetPerformanceMode(next));
    }

    fn launch_custom_omen_command(&self) {
        let cmd = self.cfg.hotkeys.custom_command.trim().to_string();
        let args = self.cfg.hotkeys.custom_args.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        self.send_cmd(WorkerCommand::LaunchCustomCommand { command: cmd, args });
    }

    fn teardown_on_exit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.pending_hide_frames = 0;
        self.tray_initialized.store(true, Ordering::Relaxed);
        let _ = self.tray.take();
        self.open_drawer = None;
        self.reset_drawer_handles();
        self.force_quit.store(true, Ordering::SeqCst);
        self.clean_quit_started.store(true, Ordering::SeqCst);
        self.save_config();
        self.stop_hotkeys();
        #[cfg(windows)]
        if let Some(pwr) = self.power_listener.take() {
            pwr.stop();
        }
        if let Some(w) = self.worker.take() {
            w.shutdown();
        }
        if let Ok(mut cg) = self.crash_guard.lock() {
            cg.mark_clean_exit(current_unix_secs());
            let _ = cg.save_to_path(&self.crash_guard_path);
        }
        #[cfg(windows)]
        if let Some(mut guard) = self.single_instance.take() {
            guard.release();
        }
        if let Some(h) = &self.log_handle {
            h.flush();
        }
    }

    fn begin_quit(&mut self, ctx: &egui::Context) {
        if self.quitting {
            return;
        }
        if self.open_drawer.is_some() || win32_is_window(self.drawer_hwnd) {
            if self.drawer_hwnd != 0 {
                win32_set_visible(self.drawer_hwnd, false);
            }
            ctx.send_viewport_cmd_to(
                egui::ViewportId::from_hash_of("omvix_drawer_viewport"),
                egui::ViewportCommand::Close,
            );
        }
        self.teardown_on_exit();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn process_signals(&mut self, ctx: &egui::Context) {
        while let Ok(sig) = self.signal_rx.try_recv() {
            match sig {
                AppSignal::SyncVisibility(visible) => {
                    self.sync_window_visibility(ctx, visible);
                }
                AppSignal::ShowAndFocus => {
                    self.show_and_focus_window(ctx);
                }
                AppSignal::RequestHide => {
                    self.request_hide(ctx);
                }
                AppSignal::TrayPerfChanged(mode) => {
                    self.pending_osd = Some(PendingOsd::Perf(mode, Instant::now()));
                }
                AppSignal::TrayFanChanged(mode) => {
                    self.pending_osd = Some(PendingOsd::Fan(mode, Instant::now()));
                }
                AppSignal::TrayBatteryPreset {
                    enabled,
                    stop_pct,
                    start_pct,
                } => {
                    let mut next_bat = self.cfg.battery.clone();
                    next_bat.enabled = enabled;
                    next_bat.stop_threshold_pct = stop_pct;
                    next_bat.start_threshold_pct = start_pct;
                    next_bat.clear_travel_charge();
                    next_bat.mode = if enabled {
                        omvix_core::BatteryChargeMode::Inhibit
                    } else {
                        omvix_core::BatteryChargeMode::Auto
                    };
                    next_bat.active_profile_id = Some(
                        match stop_pct {
                            60 => "desktop",
                            80 => "balanced",
                            90 => "travel",
                            _ => "full",
                        }
                        .to_string(),
                    );
                    let sub = if enabled {
                        format!("{stop_pct}%")
                    } else {
                        self.i18n.t("battery.preset_full").to_string()
                    };
                    self.pending_osd = Some(PendingOsd::Battery(sub, Instant::now()));
                    self.send_cmd(WorkerCommand::ApplyBatteryConfig(next_bat));
                }
                AppSignal::OmenKeyNonToggle => match self.cfg.hotkeys.omen_key_action {
                    OmenKeyAction::ToggleWindow => {}
                    OmenKeyAction::CyclePerformanceMode => self.cycle_performance_mode(),
                    OmenKeyAction::LaunchCustomCommand => self.launch_custom_omen_command(),
                },
                AppSignal::QuitRequested => self.begin_quit(ctx),
            }
        }
    }

    fn restart_as_admin(&mut self, ctx: &egui::Context) {
        self.flush_config_if_dirty();
        #[cfg(windows)]
        {
            // Stop hotkeys so elevated child can bind them, while keeping single-instance mutex
            // held until `begin_quit` completes saving & worker shutdown (`--wait-pid`).
            self.stop_hotkeys();

            let in_safe_mode = self.state.lock().ok().and_then(|st| st.safe_mode).is_some();
            if try_shell_elevate_self(in_safe_mode).is_ok() {
                self.begin_quit(ctx);
                return;
            }

            // User cancelled UAC or launch failed -> restore hotkeys.
            self.rebind_hotkeys(ctx);
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    fn relaunch_updated_exe(&mut self, ctx: &egui::Context, exe_path: &std::path::Path) {
        self.flush_config_if_dirty();
        self.stop_hotkeys();
        match std::process::Command::new(exe_path)
            .arg("--wait-pid")
            .arg(std::process::id().to_string())
            .spawn()
        {
            Ok(_) => {
                // Keep single_instance mutex held until `begin_quit` finishes worker shutdown & clean exit save.
                self.begin_quit(ctx);
            }
            Err(err) => {
                tracing::error!(path = %exe_path.display(), "Failed to relaunch updated binary: {err}");
                if let Ok(mut st) = self.state.lock() {
                    st.set_toast(format!("Failed to relaunch updated binary: {err}"), true);
                }
                self.rebind_hotkeys(ctx);
            }
        }
    }
}

/// Lightweight proxy sender so tray background actions execute immediately even while window is hidden.
fn worker_command_proxy(worker: &BackgroundWorker) -> Sender<WorkerCommand> {
    worker.sender_clone()
}

fn merge_worker_synced_config(dst: &mut AppConfig, synced: &AppConfig) {
    dst.thermal_fan.performance_mode = synced.thermal_fan.performance_mode;
    dst.thermal_fan.fan_mode = synced.thermal_fan.fan_mode;
    dst.thermal_fan.gpu_fan_mode = synced.thermal_fan.gpu_fan_mode;
    dst.thermal_fan.manual_speed_pct = synced.thermal_fan.manual_speed_pct;
    dst.thermal_fan.gpu_manual_speed_pct = synced.thermal_fan.gpu_manual_speed_pct;
    dst.thermal_fan.custom_curve = synced.thermal_fan.custom_curve.clone();
    dst.thermal_fan.gpu_custom_curve = synced.thermal_fan.gpu_custom_curve.clone();
    dst.thermal_fan.link_cpu_gpu_fans = synced.thermal_fan.link_cpu_gpu_fans;

    dst.battery.enabled = synced.battery.enabled;
    dst.battery.mode = synced.battery.mode;
    dst.battery.stop_threshold_pct = synced.battery.stop_threshold_pct;
    dst.battery.start_threshold_pct = synced.battery.start_threshold_pct;
    dst.battery.hold_when_shutdown = synced.battery.hold_when_shutdown;
    dst.battery.one_time_full_charge = synced.battery.one_time_full_charge;
    dst.battery.travel_charge_until_utc = synced.battery.travel_charge_until_utc;
    dst.battery.active_profile_id = synced.battery.active_profile_id.clone();

    dst.lighting.enabled = synced.lighting.enabled;
    dst.lighting.brightness_pct = synced.lighting.brightness_pct;
    dst.lighting.zones = synced.lighting.zones;
    dst.lighting.active_profile_id = synced.lighting.active_profile_id.clone();

    dst.tuning.cpu_boost_mode = synced.tuning.cpu_boost_mode;
    dst.tuning.pl1_watts = synced.tuning.pl1_watts;
    dst.tuning.pl2_watts = synced.tuning.pl2_watts;
    dst.tuning.preferred_gpu_mode = synced.tuning.preferred_gpu_mode;
    dst.overlay.enabled = synced.overlay.enabled;
}

#[cfg(windows)]
fn win32_is_window_visible(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(windows::Win32::Foundation::HWND(
            hwnd_raw as *mut std::ffi::c_void,
        ))
        .as_bool()
    }
}

struct BackgroundTickSync {
    pending_update_relaunch: Option<PathBuf>,
    synced_config_rev: u64,
    synced_config: Option<AppConfig>,
    auto_applied_revision: u64,
    active_app_profile_some: bool,
    effective_performance_mode: PerformanceMode,
    effective_fan_mode: omvix_core::FanMode,
    effective_gpu_fan_mode: omvix_core::FanMode,
    autostart_sync: Option<(bool, u64)>,
    bat_mode: omvix_core::BatteryChargeMode,
    has_error_toast: bool,
}

impl BackgroundTickSync {
    fn from_state(
        st: &mut SharedState,
        take_relaunch: bool,
        last_seen_config_sync_rev: u64,
    ) -> Self {
        Self {
            pending_update_relaunch: if take_relaunch {
                st.pending_update_relaunch.take()
            } else {
                None
            },
            synced_config_rev: st.synced_config_rev,
            synced_config: if st.synced_config_rev != last_seen_config_sync_rev {
                st.synced_config.clone()
            } else {
                None
            },
            auto_applied_revision: st.auto_applied_revision,
            active_app_profile_some: st.active_app_profile.is_some(),
            effective_performance_mode: st.effective_performance_mode,
            effective_fan_mode: st.effective_fan_mode,
            effective_gpu_fan_mode: st.effective_gpu_fan_mode,
            autostart_sync: st.autostart_sync,
            bat_mode: st
                .battery_status
                .as_ref()
                .map(|b| b.current_mode)
                .unwrap_or(omvix_core::BatteryChargeMode::Unknown),
            has_error_toast: st.last_toast.as_ref().is_some_and(|(_, is_err, _)| *is_err),
        }
    }

    fn from_snapshot(
        st: &Arc<Mutex<SharedState>>,
        snap: &SharedState,
        last_seen_config_sync_rev: u64,
    ) -> Self {
        let pending_update_relaunch = if snap.pending_update_relaunch.is_some() {
            st.lock()
                .ok()
                .and_then(|mut s| s.pending_update_relaunch.take())
        } else {
            None
        };
        Self {
            pending_update_relaunch,
            synced_config_rev: snap.synced_config_rev,
            synced_config: if snap.synced_config_rev != last_seen_config_sync_rev {
                snap.synced_config.clone()
            } else {
                None
            },
            auto_applied_revision: snap.auto_applied_revision,
            active_app_profile_some: snap.active_app_profile.is_some(),
            effective_performance_mode: snap.effective_performance_mode,
            effective_fan_mode: snap.effective_fan_mode,
            effective_gpu_fan_mode: snap.effective_gpu_fan_mode,
            autostart_sync: snap.autostart_sync,
            bat_mode: snap
                .battery_status
                .as_ref()
                .map(|b| b.current_mode)
                .unwrap_or(omvix_core::BatteryChargeMode::Unknown),
            has_error_toast: snap
                .last_toast
                .as_ref()
                .is_some_and(|(_, is_err, _)| *is_err),
        }
    }
}

impl OmvixApp {
    /// Applies worker config sync, pending OSDs, tray initialization retries, tray icon updates,
    /// and dead-worker recovery. Returns `(relaunching_exit, should_save)`.
    fn apply_background_tick_sync(
        &mut self,
        ctx: &egui::Context,
        tick: BackgroundTickSync,
    ) -> (bool, bool) {
        if let Some(path) = tick.pending_update_relaunch {
            self.relaunch_updated_exe(ctx, &path);
            return (true, false);
        }

        let mut should_save = false;
        if tick.synced_config_rev != self.last_seen_config_sync_rev {
            self.last_seen_config_sync_rev = tick.synced_config_rev;
            self.last_seen_auto_revision = tick.auto_applied_revision;
            if let Some(ref synced) = tick.synced_config {
                merge_worker_synced_config(&mut self.cfg, synced);
                self.performance_draft
                    .sync_power_limits_from(&self.cfg.tuning);
                self.config_dirty_since = None;
                should_save = true;
            }
            if let Some(pending) = self.pending_osd.take() {
                match pending {
                    PendingOsd::Perf(mode, ts)
                        if ts.elapsed() <= Duration::from_secs(3)
                            && self.cfg.thermal_fan.performance_mode == mode =>
                    {
                        show_mode_change_osd(
                            self.i18n.t("osd.perf_mode_title"),
                            perf_mode_label(&self.i18n, mode),
                            mode,
                        );
                    }
                    PendingOsd::Fan(mode, ts)
                        if ts.elapsed() <= Duration::from_secs(3)
                            && self.cfg.thermal_fan.fan_mode == mode =>
                    {
                        show_mode_change_osd(
                            self.i18n.t("osd.fan_mode_title"),
                            fan_mode_label(&self.i18n, mode),
                            self.cfg.thermal_fan.performance_mode,
                        );
                    }
                    PendingOsd::Battery(sub, ts)
                        if ts.elapsed() <= Duration::from_secs(3) && !tick.has_error_toast =>
                    {
                        show_mode_change_osd(
                            self.i18n.t("osd.battery_profile_title"),
                            &sub,
                            self.cfg.thermal_fan.performance_mode,
                        );
                    }
                    _ => {}
                }
            }
            if let Some(tray) = &mut self.tray {
                tray.invalidate_checked_cache();
            }
        } else if tick.auto_applied_revision != self.last_seen_auto_revision {
            self.last_seen_auto_revision = tick.auto_applied_revision;
            if !tick.active_app_profile_some {
                self.cfg.thermal_fan.performance_mode = tick.effective_performance_mode;
                self.cfg.thermal_fan.fan_mode = tick.effective_fan_mode;
                self.cfg.thermal_fan.gpu_fan_mode = tick.effective_gpu_fan_mode;
                should_save = true;
            }
        }
        if let Some((enabled, rev)) = tick.autostart_sync {
            if rev != self.last_seen_autostart_sync_rev {
                self.last_seen_autostart_sync_rev = rev;
                self.cfg.general.start_with_windows = enabled;
                should_save = true;
            }
        }

        if self.tray.is_none() && self.tray_retry_attempts < MAX_TRAY_RETRY_ATTEMPTS {
            let retry_due = self
                .tray_retry_last
                .is_none_or(|t| t.elapsed() >= TRAY_RETRY_INTERVAL);
            if retry_due {
                self.tray_retry_last = Some(Instant::now());
                self.tray_retry_attempts = self.tray_retry_attempts.saturating_add(1);
                if tray::is_shell_tray_ready() || self.tray_retry_attempts > 10 {
                    match TrayController::new(&self.i18n) {
                        Ok(mut t) => {
                            t.update_labels(
                                &self.i18n,
                                self.window_visible.load(Ordering::Relaxed),
                            );
                            self.tray = Some(t);
                            self.tray_initialized.store(true, Ordering::Relaxed);
                            tracing::info!(
                                attempt = self.tray_retry_attempts,
                                "Initialized system tray icon on startup retry"
                            );
                        }
                        Err(err) if self.tray_retry_attempts == MAX_TRAY_RETRY_ATTEMPTS => {
                            self.tray_initialized.store(true, Ordering::Relaxed);
                            tracing::warn!(
                                "System tray retry exhausted after {MAX_TRAY_RETRY_ATTEMPTS} attempts: {err}"
                            );
                        }
                        Err(_) => {}
                    }
                } else if self.tray_retry_attempts == MAX_TRAY_RETRY_ATTEMPTS {
                    self.tray_initialized.store(true, Ordering::Relaxed);
                    tracing::warn!(
                        "System tray retry exhausted after {MAX_TRAY_RETRY_ATTEMPTS} attempts: shell tray not ready"
                    );
                }
            }
            if self.tray.is_none() && self.tray_retry_attempts < MAX_TRAY_RETRY_ATTEMPTS {
                ctx.request_repaint_after(TRAY_RETRY_INTERVAL);
            }
        }

        if let Some(tray) = &mut self.tray {
            let (tray_perf, tray_cpu_fan, tray_gpu_fan) = if tick.active_app_profile_some {
                (
                    tick.effective_performance_mode,
                    tick.effective_fan_mode,
                    tick.effective_gpu_fan_mode,
                )
            } else {
                let gpu_eff = if self.cfg.thermal_fan.link_cpu_gpu_fans {
                    self.cfg.thermal_fan.fan_mode
                } else {
                    self.cfg.thermal_fan.gpu_fan_mode
                };
                (
                    self.cfg.thermal_fan.performance_mode,
                    self.cfg.thermal_fan.fan_mode,
                    gpu_eff,
                )
            };
            let tray_fan = if tray_cpu_fan == tray_gpu_fan {
                Some(tray_cpu_fan)
            } else {
                None
            };
            tray.update_visual_state(
                tray_perf,
                tray_fan,
                self.cfg.battery.enabled,
                self.cfg.battery.stop_threshold_pct,
                tick.bat_mode,
                self.cfg.overlay.enabled,
                &self.i18n,
            );
        }

        if !self.quitting && self.worker.as_ref().is_some_and(|w| !w.is_alive()) {
            self.worker_dead = true;
            if !self.worker_dead_recovery_attempted {
                self.worker_dead_recovery_attempted = true;
                if self.hw_fan_override_active.load(Ordering::Acquire) {
                    tracing::error!(
                        "Background worker thread exited unexpectedly; attempting BIOS Auto fan restore"
                    );
                    #[cfg(windows)]
                    thread::spawn(
                        || match omvix_windows::thermal_fan::restore_fan_auto_fresh_wmi() {
                            Ok(()) => {
                                tracing::warn!(
                                    "Dead-worker recovery restored BIOS Auto fan control"
                                );
                            }
                            Err(err) => {
                                tracing::error!("Dead-worker Auto fan recovery failed: {err}");
                            }
                        },
                    );
                } else {
                    tracing::error!(
                        "Background worker thread exited unexpectedly (no active fan override; skipping BIOS Auto write)"
                    );
                }
            }
        }

        (false, should_save)
    }
}

impl eframe::App for OmvixApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_signals(ctx);

        if self.pending_hide_frames > 0 && self.open_drawer.is_none() {
            self.pending_hide_frames -= 1;
            if self.pending_hide_frames == 0 {
                self.finish_hide_main_window(ctx);
                return;
            }
            ctx.request_repaint();
        }

        let main_hwnd = self.hwnd_atomic.load(Ordering::SeqCst);
        #[cfg(windows)]
        if self.pending_hide_frames == 0
            && !self.window_visible.load(Ordering::Relaxed)
            && main_hwnd != 0
            && win32_is_window_visible(main_hwnd)
        {
            self.show_and_focus_window(ctx);
        }
        let dock_locked = self.cfg.general.dock_bottom_right;
        if main_hwnd != 0 && self.prev_dock_locked != Some(dock_locked) {
            self.prev_dock_locked = Some(dock_locked);
            win32_set_window_movable(main_hwnd, !dock_locked);
        }

        let outer_rect = ctx.input(|i| i.viewport().outer_rect);
        let ppp = ctx.pixels_per_point();
        let dock_geom_changed =
            self.last_dock_outer_rect != outer_rect || (self.last_dock_ppp - ppp).abs() > 0.001;
        let dock_timer_due = self
            .last_dock_sync_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(500));

        if self.pending_dock_frames > 0 && self.pending_hide_frames == 0 {
            self.pending_dock_frames -= 1;
            if self.cfg.general.dock_bottom_right {
                win32_dock_bottom_right(main_hwnd);
                self.last_dock_sync_at = Some(Instant::now());
                self.last_dock_outer_rect = outer_rect;
                self.last_dock_ppp = ppp;
            }
            if self.pending_dock_frames > 0 {
                ctx.request_repaint();
            }
        } else if self.cfg.general.dock_bottom_right
            && self.window_visible.load(Ordering::Relaxed)
            && self.pending_hide_frames == 0
            && (dock_geom_changed || dock_timer_due)
        {
            win32_dock_bottom_right(main_hwnd);
            self.last_dock_sync_at = Some(Instant::now());
            self.last_dock_outer_rect = outer_rect;
            self.last_dock_ppp = ppp;
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            let forced = self.force_quit.load(Ordering::SeqCst);
            if !forced && self.cfg.general.minimize_to_tray_on_close && !self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.sync_window_visibility(ctx, false);
                tracing::info!("{}", self.i18n.t("app.close_to_tray_notice"));
            } else {
                self.begin_quit(ctx);
            }
        }

        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let main_gained_focus = focused && !self.prev_focused;
        if self.cfg.general.hide_on_focus_loss
            && !self.show_wizard
            && self.open_drawer.is_none()
            && self.pending_hide_frames == 0
            && self.window_visible.load(Ordering::Relaxed)
            && !self.quitting
            && self.pending_dock_frames == 0
            && self.last_shown_at.elapsed() > Duration::from_millis(450)
            && self.prev_focused
            && !focused
            && !ctx.is_using_pointer()
        {
            self.sync_window_visibility(ctx, false);
        }
        self.prev_focused = focused;

        // Zero-clone hidden fast path: skip SharedState deep clone and egui layout while in tray.
        let is_hidden_idle = !self.window_visible.load(Ordering::Relaxed)
            && self.pending_hide_frames == 0
            && !self.quitting;
        if is_hidden_idle {
            if self.hotkey_capture_active.swap(false, Ordering::Relaxed) {
                self.rebind_hotkeys(ctx);
            }
            let tick = self
                .state
                .lock()
                .map(|mut s| {
                    BackgroundTickSync::from_state(&mut s, true, self.last_seen_config_sync_rev)
                })
                .unwrap_or_else(|_| BackgroundTickSync {
                    pending_update_relaunch: None,
                    synced_config_rev: 0,
                    synced_config: None,
                    auto_applied_revision: 0,
                    active_app_profile_some: false,
                    effective_performance_mode: self.cfg.thermal_fan.performance_mode,
                    effective_fan_mode: self.cfg.thermal_fan.fan_mode,
                    effective_gpu_fan_mode: self.cfg.thermal_fan.gpu_fan_mode,
                    autostart_sync: None,
                    bat_mode: omvix_core::BatteryChargeMode::Unknown,
                    has_error_toast: false,
                });
            let (relaunching, should_save) = self.apply_background_tick_sync(ctx, tick);
            if relaunching {
                return;
            }
            if should_save || self.config_dirty_since.is_some() {
                self.omen_action_code.store(
                    omen_action_to_code(&self.cfg.hotkeys.omen_key_action),
                    Ordering::SeqCst,
                );
                self.save_config();
            }
            return;
        }

        let snapshot_state: Arc<SharedState> = {
            if let Ok(st) = self.state.lock() {
                if st.state_rev != self.last_snapshot_rev {
                    self.cached_snapshot = Arc::new(st.clone());
                    self.last_snapshot_rev = st.state_rev;
                }
            }
            Arc::clone(&self.cached_snapshot)
        };
        let tick = BackgroundTickSync::from_snapshot(
            &self.state,
            &snapshot_state,
            self.last_seen_config_sync_rev,
        );

        let main_theme_key = (
            self.cfg.general.custom_theme.clone(),
            self.cfg.general.font_scale_pct,
        );
        if self.last_applied_main_theme.as_ref() != Some(&main_theme_key) {
            theme::apply_theme(ctx, &main_theme_key.0, main_theme_key.1);
            self.last_applied_main_theme = Some(main_theme_key);
        }

        let mut pending_cmds: Vec<WorkerCommand> = Vec::new();
        let (relaunching, mut should_save) = self.apply_background_tick_sync(ctx, tick);
        if relaunching {
            return;
        }

        let current_theme = self.cfg.general.custom_theme.clone();
        let cockpit_frame = egui::Frame::central_panel(&ctx.style())
            .fill(theme::sidebar_fill(&current_theme))
            .inner_margin(Margin::symmetric(12, 8));
        let detail_frame = egui::Frame::central_panel(&ctx.style())
            .fill(theme::rgb(current_theme.canvas_bg))
            .inner_margin(Margin::same(14));

        let mut should_restart_admin = false;
        let mut should_rebind_hotkeys = false;
        let mut should_restore_defaults = false;
        let mut should_hide_to_tray = false;
        let mut should_quit = false;
        let mut toggle_drawer: Option<Drawer> = None;
        let mut open_drawer_exact: Option<Drawer> = None;
        let mut open_fans_power: Option<FansPowerSubTab> = None;
        let mut open_extra: Option<ExtraSubTab> = None;
        let mut open_profiles = false;

        // Main window ALWAYS renders fixed-size compact cockpit or onboarding wizard (zero resize/flicker)
        egui::CentralPanel::default()
            .frame(cockpit_frame)
            .show(ctx, |ui| {
                let mut push_cmd = |c: WorkerCommand| pending_cmds.push(c);
                let mut mark_save = || should_save = true;
                if self.show_wizard {
                    self.open_drawer = None;
                    let res = ui::wizard::render(
                        ui,
                        &mut self.cfg,
                        &snapshot_state,
                        &mut self.i18n,
                        &mut self.wizard,
                        COMPACT_SIZE[0],
                        &mut push_cmd,
                        &mut mark_save,
                    );
                    if res.language_changed {
                        if let Some(tray) = &mut self.tray {
                            tray.update_labels(
                                &self.i18n,
                                self.window_visible.load(Ordering::Relaxed),
                            );
                        }
                    }
                    if res.restart_admin {
                        should_restart_admin = true;
                    }
                    if res.skipped {
                        self.cfg.general.first_run_completed = true;
                        self.show_wizard = false;
                        should_save = true;
                        pending_cmds.push(WorkerCommand::UpdateConfig(Box::new(self.cfg.clone())));
                    } else if res.finished {
                        self.cfg.general.first_run_completed = true;
                        self.show_wizard = false;
                        should_save = true;
                        pending_cmds.push(WorkerCommand::UpdateConfig(Box::new(self.cfg.clone())));
                        if snapshot_state.safe_mode.is_none() {
                            pending_cmds.push(WorkerCommand::ApplyBatteryNow);
                        }
                    }
                } else {
                    let res = ui::cockpit::render(
                        ui,
                        &mut self.cfg,
                        &snapshot_state,
                        &self.i18n,
                        self.open_drawer,
                        self.fans_power_tab,
                        self.extra_tab,
                        COMPACT_SIZE[0],
                        self.worker_dead,
                        &mut self.config_warnings,
                        &mut push_cmd,
                        &mut mark_save,
                    );
                    toggle_drawer = res.toggle_drawer;
                    open_drawer_exact = res.open_drawer_exact;
                    open_fans_power = res.open_fans_power_subtab;
                    open_extra = res.open_extra_subtab;
                    if res.open_profiles {
                        open_profiles = true;
                    }
                    if res.open_updates {
                        open_extra = Some(ExtraSubTab::Settings);
                        self.settings_draft.scroll_to_updates = true;
                        if matches!(
                            snapshot_state.update_status,
                            omvix_core::UpdateUiStatus::Idle
                        ) {
                            pending_cmds.push(WorkerCommand::CheckForUpdates { silent: false });
                        }
                    }
                    if res.restart_admin {
                        should_restart_admin = true;
                    }
                    if res.hide_to_tray {
                        should_hide_to_tray = true;
                    }
                    if res.quit_app {
                        should_quit = true;
                    }
                }
            });

        if open_profiles {
            self.fans_power_tab = FansPowerSubTab::Profiles;
            self.open_drawer = Some(Drawer::FansPower);
            if snapshot_state.running_exes_snapshot.is_empty() {
                pending_cmds.push(WorkerCommand::RefreshRunningProcesses);
            }
        } else if let Some(sub) = open_fans_power {
            self.fans_power_tab = sub;
            self.open_drawer = Some(Drawer::FansPower);
            if sub == FansPowerSubTab::Profiles && snapshot_state.running_exes_snapshot.is_empty() {
                pending_cmds.push(WorkerCommand::RefreshRunningProcesses);
            }
        } else if let Some(sub) = open_extra {
            self.extra_tab = sub;
            self.open_drawer = Some(Drawer::Extra);
        } else if let Some(d) = open_drawer_exact {
            self.open_drawer = Some(d);
        } else if let Some(d) = toggle_drawer {
            self.open_drawer = if self.open_drawer == Some(d) {
                None
            } else {
                Some(d)
            };
        }

        if self.open_drawer != Some(Drawer::Extra)
            || self.extra_tab != ExtraSubTab::Hotkeys
            || self.show_wizard
            || !self.window_visible.load(Ordering::Relaxed)
        {
            self.hotkeys_draft.capturing_shortcut = false;
        }

        self.process_keyboard_nav(
            ctx,
            snapshot_state.running_exes_snapshot.is_empty(),
            &mut pending_cmds,
        );

        // Secondary flicker-free detail viewport opens to the LEFT of the docked cockpit
        if let Some(drawer) = self.open_drawer {
            if self.window_visible.load(Ordering::Relaxed)
                && !self.quitting
                && !should_hide_to_tray
                && !should_quit
            {
                let drawer_title = match drawer {
                    Drawer::Monitor => self.i18n.t("monitor.title"),
                    Drawer::FansPower => self.i18n.t("drawer.fans_power"),
                    Drawer::Battery => self.i18n.t("nav.battery"),
                    Drawer::Extra => self.i18n.t("drawer.extra"),
                };
                let drawer_title_full = format!("Omvix Hub — {drawer_title}");
                let mut builder = egui::ViewportBuilder::default()
                    .with_title(&drawer_title_full)
                    .with_inner_size(DRAWER_SIZE)
                    .with_resizable(false)
                    .with_maximize_button(false)
                    .with_minimize_button(false)
                    .with_taskbar(false);
                if let Some(pos) = win32_drawer_anchor_pos(
                    self.hwnd_atomic.load(Ordering::SeqCst),
                    DRAWER_SIZE[0],
                    DRAWER_SIZE[1],
                    ctx.pixels_per_point(),
                ) {
                    builder = builder.with_position(pos);
                }

                let mut close_drawer = false;
                let mut drawer_gained_focus = false;
                let drawer_id = egui::ViewportId::from_hash_of("omvix_drawer_viewport");
                ctx.show_viewport_immediate(drawer_id, builder, |drawer_ctx, _class| {
                    if drawer_ctx.input(|i| i.viewport().close_requested()) {
                        close_drawer = true;
                        return;
                    }
                    let drawer_focused =
                        drawer_ctx.input(|i| i.viewport().focused.unwrap_or(false));
                    if drawer_focused && !self.drawer_prev_focused {
                        drawer_gained_focus = true;
                    }
                    self.drawer_prev_focused = drawer_focused;
                    if self.process_keyboard_nav(
                        drawer_ctx,
                        snapshot_state.running_exes_snapshot.is_empty(),
                        &mut pending_cmds,
                    ) {
                        close_drawer = true;
                        return;
                    }
                    let theme_key = (
                        self.cfg.general.custom_theme.clone(),
                        self.cfg.general.font_scale_pct,
                    );
                    if self.last_applied_drawer_theme.as_ref() != Some(&theme_key) {
                        theme::apply_theme(drawer_ctx, &theme_key.0, theme_key.1);
                        self.last_applied_drawer_theme = Some(theme_key);
                    }

                    egui::CentralPanel::default()
                        .frame(detail_frame)
                        .show(drawer_ctx, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                match drawer {
                                    Drawer::Monitor => {
                                        for (sub, key) in [
                                            (MonitorSubTab::LiveCharts, "monitor.sub_charts"),
                                            (MonitorSubTab::Overlay, "monitor.sub_overlay"),
                                        ] {
                                            if theme::pill_button(
                                                ui,
                                                self.i18n.t(key),
                                                self.monitor_tab == sub,
                                                &current_theme,
                                            )
                                            .clicked()
                                            {
                                                self.monitor_tab = sub;
                                            }
                                        }
                                    }
                                    Drawer::FansPower => {
                                        for (sub, key) in [
                                            (FansPowerSubTab::Cpu, "drawer.sub_cpu"),
                                            (FansPowerSubTab::Gpu, "drawer.sub_gpu"),
                                            (FansPowerSubTab::Profiles, "drawer.sub_profiles"),
                                        ] {
                                            if theme::pill_button(
                                                ui,
                                                self.i18n.t(key),
                                                self.fans_power_tab == sub,
                                                &current_theme,
                                            )
                                            .clicked()
                                            {
                                                self.fans_power_tab = sub;
                                                if sub == FansPowerSubTab::Profiles
                                                    && snapshot_state
                                                        .running_exes_snapshot
                                                        .is_empty()
                                                {
                                                    pending_cmds.push(
                                                        WorkerCommand::RefreshRunningProcesses,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    Drawer::Battery => {
                                        ui.heading(self.i18n.t("nav.battery"));
                                    }
                                    Drawer::Extra => {
                                        for (sub, key) in [
                                            (
                                                ExtraSubTab::LightingDisplay,
                                                "drawer.sub_lighting_display",
                                            ),
                                            (ExtraSubTab::Appearance, "drawer.sub_appearance"),
                                            (ExtraSubTab::Hotkeys, "drawer.sub_hotkeys"),
                                            (ExtraSubTab::Diagnostics, "drawer.sub_diagnostics"),
                                            (ExtraSubTab::Settings, "drawer.sub_settings"),
                                        ] {
                                            if theme::pill_button(
                                                ui,
                                                self.i18n.t(key),
                                                self.extra_tab == sub,
                                                &current_theme,
                                            )
                                            .clicked()
                                            {
                                                self.extra_tab = sub;
                                            }
                                        }
                                    }
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::pill_button(
                                            ui,
                                            self.i18n.t("drawer.collapse"),
                                            false,
                                            &current_theme,
                                        )
                                        .clicked()
                                        {
                                            close_drawer = true;
                                        }
                                    },
                                );
                            });

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(6.0);

                            let drawer_body_w = (ui.available_width() - 14.0).max(360.0);
                            egui::ScrollArea::vertical()
                                .id_salt((
                                    "drawer_body_scroll",
                                    drawer,
                                    self.monitor_tab,
                                    self.fans_power_tab,
                                    self.extra_tab,
                                ))
                                .max_width(ui.available_width())
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width(drawer_body_w);
                                    ui.set_max_width(drawer_body_w);
                                    let mut push_cmd = |c: WorkerCommand| pending_cmds.push(c);
                                    let mut mark_save = || should_save = true;

                                    match drawer {
                                        Drawer::Monitor => match self.monitor_tab {
                                            MonitorSubTab::LiveCharts => ui::monitor::render(
                                                ui,
                                                &mut self.cfg,
                                                &snapshot_state,
                                                &self.i18n,
                                                &mut push_cmd,
                                                &mut mark_save,
                                            ),
                                            MonitorSubTab::Overlay => ui::overlay::render(
                                                ui,
                                                &mut self.cfg,
                                                &snapshot_state,
                                                &self.i18n,
                                                &self.overlay_hotkey_bind_status,
                                                &mut self.overlay_draft,
                                                &mut push_cmd,
                                                &mut mark_save,
                                                &mut || should_rebind_hotkeys = true,
                                            ),
                                        },
                                        Drawer::FansPower => match self.fans_power_tab {
                                            FansPowerSubTab::Cpu => ui::performance::render(
                                                ui,
                                                &mut self.cfg,
                                                &snapshot_state,
                                                &self.i18n,
                                                &mut self.performance_draft,
                                                &mut push_cmd,
                                                &mut mark_save,
                                            ),
                                            FansPowerSubTab::Gpu => ui::tuning::render(
                                                ui,
                                                &mut self.cfg,
                                                &snapshot_state,
                                                &self.i18n,
                                                &mut self.performance_draft,
                                                &mut push_cmd,
                                                &mut mark_save,
                                            ),
                                            FansPowerSubTab::Profiles => ui::profiles::render(
                                                ui,
                                                &mut self.cfg,
                                                &snapshot_state,
                                                &self.i18n,
                                                &mut self.profiles_draft,
                                                &mut push_cmd,
                                                &mut mark_save,
                                            ),
                                        },
                                        Drawer::Battery => ui::battery::render(
                                            ui,
                                            &mut self.cfg,
                                            &snapshot_state,
                                            &self.i18n,
                                            &mut self.battery_draft,
                                            &mut push_cmd,
                                            &mut mark_save,
                                        ),
                                        Drawer::Extra => match self.extra_tab {
                                            ExtraSubTab::LightingDisplay => {
                                                ui::lighting_display::render(
                                                    ui,
                                                    &mut self.cfg,
                                                    &snapshot_state,
                                                    &self.i18n,
                                                    &mut self.lighting_draft,
                                                    &mut push_cmd,
                                                    &mut mark_save,
                                                )
                                            }
                                            ExtraSubTab::Appearance => {
                                                let res = ui::appearance::render(
                                                    ui,
                                                    &mut self.cfg,
                                                    &self.i18n,
                                                    &mut self.appearance_draft,
                                                    &mut mark_save,
                                                );
                                                if res.theme_changed {
                                                    theme::apply_theme(
                                                        drawer_ctx,
                                                        &self.cfg.general.custom_theme,
                                                        self.cfg.general.font_scale_pct,
                                                    );
                                                    self.last_applied_drawer_theme = Some((
                                                        self.cfg.general.custom_theme.clone(),
                                                        self.cfg.general.font_scale_pct,
                                                    ));
                                                    theme::apply_theme(
                                                        ctx,
                                                        &self.cfg.general.custom_theme,
                                                        self.cfg.general.font_scale_pct,
                                                    );
                                                    self.last_applied_main_theme = Some((
                                                        self.cfg.general.custom_theme.clone(),
                                                        self.cfg.general.font_scale_pct,
                                                    ));
                                                }
                                            }
                                            ExtraSubTab::Hotkeys => ui::hotkeys::render(
                                                ui,
                                                &mut self.cfg,
                                                &self.i18n,
                                                &self.hotkey_bind_status,
                                                &self.config_warnings,
                                                &mut self.hotkeys_draft,
                                                &mut push_cmd,
                                                &mut mark_save,
                                                &mut || should_rebind_hotkeys = true,
                                            ),
                                            ExtraSubTab::Diagnostics => ui::diagnostics::render(
                                                ui,
                                                &snapshot_state,
                                                &self.i18n,
                                                &current_theme,
                                                &mut push_cmd,
                                            ),
                                            ExtraSubTab::Settings => {
                                                let res = ui::settings::render(
                                                    ui,
                                                    &mut self.cfg,
                                                    &snapshot_state,
                                                    &mut self.i18n,
                                                    &mut self.settings_draft,
                                                    &mut push_cmd,
                                                    &mut mark_save,
                                                );
                                                if res.language_changed {
                                                    if let Some(tray) = &mut self.tray {
                                                        tray.update_labels(
                                                            &self.i18n,
                                                            self.window_visible
                                                                .load(Ordering::Relaxed),
                                                        );
                                                    }
                                                }
                                                if res.dock_changed
                                                    && self.cfg.general.dock_bottom_right
                                                {
                                                    self.pending_dock_frames = 2;
                                                    ctx.request_repaint();
                                                }
                                                if res.open_wizard {
                                                    self.open_drawer = None;
                                                    self.wizard.step = 0;
                                                    self.show_wizard = true;
                                                }
                                                if res.restore_defaults {
                                                    should_restore_defaults = true;
                                                }
                                                if let Some(level) = res.log_level_changed {
                                                    if let Some(ref handle) = self.log_handle {
                                                        handle.set_level(level);
                                                    }
                                                }
                                                if let Some((max_mb, max_files)) =
                                                    res.log_limits_changed
                                                {
                                                    if let Some(ref handle) = self.log_handle {
                                                        handle.update_limits(max_mb, max_files);
                                                    }
                                                }
                                                if res.clear_logs_requested {
                                                    let clear_res =
                                                        if let Some(ref handle) = self.log_handle {
                                                            handle.clear()
                                                        } else {
                                                            omvix_core::clear_logs(
                                                                &self.cfg.logging.resolved_dir(),
                                                            )
                                                        };
                                                    if let Err(err) = clear_res {
                                                        tracing::warn!(
                                                            "Failed clearing logs: {err}"
                                                        );
                                                    }
                                                }
                                            }
                                        },
                                    }
                                });
                        });
                });

                if close_drawer || self.open_drawer.is_none() {
                    self.open_drawer = None;
                    ctx.send_viewport_cmd_to(drawer_id, egui::ViewportCommand::Close);
                    self.reset_drawer_handles();
                } else if main_hwnd != 0 {
                    let dh = if win32_is_window(self.drawer_hwnd) {
                        self.drawer_hwnd
                    } else {
                        self.drawer_dock_locked = None;
                        let found = win32_find_drawer_hwnd(main_hwnd, &drawer_title_full);
                        if found != 0 {
                            self.drawer_hwnd = found;
                            self.drawer_hwnd_atomic.store(found, Ordering::SeqCst);
                            win32_link_drawer_owner(found, main_hwnd);
                        } else {
                            self.drawer_hwnd = 0;
                            self.drawer_hwnd_atomic.store(0, Ordering::SeqCst);
                        }
                        found
                    };
                    if dh != 0 {
                        let just_linked = self.drawer_dock_locked != Some(dock_locked);
                        if just_linked {
                            self.drawer_dock_locked = Some(dock_locked);
                            win32_set_window_movable(dh, !dock_locked);
                        }
                        if dock_locked {
                            let drawer_due = just_linked
                                || self.last_drawer_outer_rect != outer_rect
                                || self
                                    .last_drawer_sync_at
                                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
                            if drawer_due {
                                win32_sync_drawer_pos(main_hwnd, dh);
                                self.last_drawer_outer_rect = outer_rect;
                                self.last_drawer_sync_at = Some(Instant::now());
                            }
                        }
                        if main_gained_focus {
                            win32_raise_window_pair(main_hwnd, dh, false);
                        } else if drawer_gained_focus {
                            win32_raise_window_pair(main_hwnd, dh, true);
                        }
                    }
                }
            } else if !should_hide_to_tray && !should_quit {
                self.reset_drawer_handles();
            }
        } else {
            self.reset_drawer_handles();
        }

        let main_hotkey_cap = self.hotkeys_draft.capturing_shortcut
            && self.open_drawer == Some(Drawer::Extra)
            && self.extra_tab == ExtraSubTab::Hotkeys;
        let overlay_hotkey_cap = self.overlay_draft.capturing_shortcut
            && self.open_drawer == Some(Drawer::Monitor)
            && self.monitor_tab == MonitorSubTab::Overlay;
        let capture_now = (main_hotkey_cap || overlay_hotkey_cap)
            && !self.show_wizard
            && self.window_visible.load(Ordering::Relaxed);
        let prev_capture = self
            .hotkey_capture_active
            .swap(capture_now, Ordering::Relaxed);
        if capture_now && !prev_capture {
            #[cfg(windows)]
            {
                if let Some(old) = self.hotkey_listener.take() {
                    old.stop();
                }
                if let Some(old) = self.overlay_hotkey_listener.take() {
                    old.stop();
                }
            }
        } else if !capture_now && prev_capture {
            should_rebind_hotkeys = true;
        }

        if should_restore_defaults {
            let keep_lang = self.cfg.general.language.clone();
            self.cfg = AppConfig::default();
            self.cfg.general.language = keep_lang;
            self.cfg.general.start_minimized = false;
            self.cfg.general.first_run_completed = true;
            self.config_warnings.clear();
            self.performance_draft = ui::performance::PerformanceDraftState::default();
            self.profiles_draft = ui::profiles::ProfilesDraftState::default();
            self.battery_draft = ui::battery::BatteryDraftState::default();
            self.lighting_draft = ui::lighting_display::LightingDisplayDraftState::default();
            self.appearance_draft = ui::appearance::AppearanceDraftState::default();
            self.hotkeys_draft = ui::hotkeys::HotkeysDraftState::default();
            self.overlay_draft = ui::overlay::OverlayDraftState::default();
            self.settings_draft = ui::settings::SettingsThemeDraft::default();
            self.last_seen_config_sync_rev = snapshot_state.synced_config_rev;
            self.last_seen_auto_revision = snapshot_state.auto_applied_revision;
            theme::apply_theme(
                ctx,
                &self.cfg.general.custom_theme,
                self.cfg.general.font_scale_pct,
            );
            if let Some(tray) = &mut self.tray {
                tray.update_labels(&self.i18n, self.window_visible.load(Ordering::Relaxed));
            }
            should_save = true;
            should_rebind_hotkeys = true;
            if self.cfg.general.dock_bottom_right {
                self.pending_dock_frames = 2;
            }
            pending_cmds.push(WorkerCommand::RestoreAllDefaults);
            pending_cmds.push(WorkerCommand::UpdateConfig(Box::new(self.cfg.clone())));
            ctx.request_repaint();
        }

        if should_save {
            self.omen_action_code.store(
                omen_action_to_code(&self.cfg.hotkeys.omen_key_action),
                Ordering::SeqCst,
            );
            if should_restore_defaults || !self.window_visible.load(Ordering::Relaxed) {
                self.save_config();
            } else {
                self.config_dirty_since = Some(Instant::now());
                ctx.request_repaint_after(Duration::from_millis(450));
            }
        }
        for cmd in pending_cmds {
            self.send_cmd(cmd);
        }
        if should_rebind_hotkeys {
            self.rebind_hotkeys(ctx);
        }
        if should_restart_admin {
            self.restart_as_admin(ctx);
        }
        if should_hide_to_tray {
            self.sync_window_visibility(ctx, false);
        }
        if should_quit {
            self.begin_quit(ctx);
        } else if self
            .config_dirty_since
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(400))
        {
            self.save_config();
        }
    }

    fn on_exit(&mut self) {
        if !self.quitting {
            self.teardown_on_exit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::merge_worker_synced_config;
    use omvix_core::{
        AppConfig, BatteryChargeMode, CpuBoostMode, FanMode, PerformanceMode, RgbColor,
    };

    #[test]
    fn merge_worker_synced_config_preserves_ui_only_settings() {
        let mut dst = AppConfig::default();
        dst.general.language = "tr".to_string();
        dst.general.theme = "light".to_string();
        dst.general.font_scale_pct = 115;
        dst.general.hide_on_focus_loss = true;
        dst.hotkeys.global_toggle_shortcut = "Ctrl+Alt+O".to_string();
        dst.overlay.opacity_pct = 70;
        dst.overlay.enabled = false;

        let mut synced = AppConfig::default();
        synced.general.language = "en".to_string();
        synced.general.theme = "dark".to_string();
        synced.general.font_scale_pct = 100;
        synced.general.hide_on_focus_loss = false;
        synced.hotkeys.global_toggle_shortcut = String::new();
        synced.overlay.opacity_pct = 100;
        synced.overlay.enabled = true;
        synced.thermal_fan.performance_mode = PerformanceMode::Performance;
        synced.thermal_fan.fan_mode = FanMode::Manual;
        synced.thermal_fan.manual_speed_pct = 75;
        synced.battery.enabled = true;
        synced.battery.mode = BatteryChargeMode::Hold;
        synced.battery.stop_threshold_pct = 80;
        synced.lighting.enabled = false;
        synced.lighting.brightness_pct = 40;
        synced.lighting.zones = [RgbColor { r: 1, g: 2, b: 3 }; 4];
        synced.tuning.cpu_boost_mode = Some(CpuBoostMode::Disabled);
        synced.tuning.pl1_watts = Some(45);
        synced.tuning.pl2_watts = Some(90);

        merge_worker_synced_config(&mut dst, &synced);

        // UI-only settings preserved
        assert_eq!(dst.general.language, "tr");
        assert_eq!(dst.general.theme, "light");
        assert_eq!(dst.general.font_scale_pct, 115);
        assert!(dst.general.hide_on_focus_loss);
        assert_eq!(dst.hotkeys.global_toggle_shortcut, "Ctrl+Alt+O");
        assert_eq!(dst.overlay.opacity_pct, 70);

        // Worker-owned hardware fields synced
        assert!(dst.overlay.enabled);
        assert_eq!(
            dst.thermal_fan.performance_mode,
            PerformanceMode::Performance
        );
        assert_eq!(dst.thermal_fan.fan_mode, FanMode::Manual);
        assert_eq!(dst.thermal_fan.manual_speed_pct, 75);
        assert!(dst.battery.enabled);
        assert_eq!(dst.battery.mode, BatteryChargeMode::Hold);
        assert_eq!(dst.battery.stop_threshold_pct, 80);
        assert!(!dst.lighting.enabled);
        assert_eq!(dst.lighting.brightness_pct, 40);
        assert_eq!(dst.lighting.zones, [RgbColor { r: 1, g: 2, b: 3 }; 4]);
        assert_eq!(dst.tuning.cpu_boost_mode, Some(CpuBoostMode::Disabled));
        assert_eq!(dst.tuning.pl1_watts, Some(45));
        assert_eq!(dst.tuning.pl2_watts, Some(90));
    }

    #[cfg(windows)]
    #[test]
    fn parse_wait_pid_arg_extracts_positive_pids() {
        let s = |vals: &[&str]| vals.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();
        assert_eq!(
            super::parse_wait_pid_arg(&s(&["omvix-hub.exe", "--wait-pid", "4321"])),
            Some(4321)
        );
        assert_eq!(
            super::parse_wait_pid_arg(&s(&["omvix-hub.exe", "--no-elevate", "--wait-pid=9876"])),
            Some(9876)
        );
        assert_eq!(
            super::parse_wait_pid_arg(&s(&["omvix-hub.exe", "--wait-pid", "0"])),
            None
        );
        assert_eq!(super::parse_wait_pid_arg(&s(&["omvix-hub.exe"])), None);
    }
}
