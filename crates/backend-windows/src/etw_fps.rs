use omvix_core::{FpsSnapshot, FpsSource, FpsTracker};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, POINT};
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_FILTER_DESCRIPTOR, EVENT_FILTER_TYPE_EVENT_ID,
    EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, WNODE_FLAG_TRACED_GUID,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

const SESSION_NAME: &str = "OmvixHubFpsTrace";

/// Unique trace session GUID for Omvix Hub's real-time Present consumer.
const SESSION_GUID: GUID = GUID::from_u128(0x9a2e_4f10_8c7b_41d2_b9a3_7f4e_0c12_88a1);

/// `Microsoft-Windows-DXGI` ETW provider (`{CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}`).
pub const DXGI_PROVIDER_GUID: GUID = GUID::from_u128(0xca11_c036_0102_4a2d_a6ad_f03c_fed5_d3c9);
/// `Microsoft-Windows-D3D9` ETW provider (`{783ACA0A-790E-4D7F-8451-AA850511C6B9}`).
pub const D3D9_PROVIDER_GUID: GUID = GUID::from_u128(0x783a_ca0a_790e_4d7f_8451_aa85_0511_c6b9);

/// DXGI `Present_Start` (ID 42) and `PresentMultiplaneOverlay_Start` / swapchain start (ID 55).
const DXGI_EVENT_PRESENT_START: u16 = 42;
const DXGI_EVENT_PRESENT_MPO_START: u16 = 55;
/// D3D9 `Present_Start` (ID 1).
const D3D9_EVENT_PRESENT_START: u16 = 1;

const TRACE_LEVEL_INFORMATION: u8 = 4;

/// Filters ETW records down to swapchain Present_Start events so frames are counted once per present.
pub fn is_tracked_present_event(provider_id: &GUID, event_id: u16) -> bool {
    if *provider_id == DXGI_PROVIDER_GUID {
        event_id == DXGI_EVENT_PRESENT_START || event_id == DXGI_EVENT_PRESENT_MPO_START
    } else if *provider_id == D3D9_PROVIDER_GUID {
        event_id == D3D9_EVENT_PRESENT_START
    } else {
        false
    }
}

/// Converts raw Win32 QPC ticks to seconds given a non-zero QPC frequency.
pub fn qpc_to_secs(ticks: i64, freq: i64) -> f64 {
    if freq <= 0 || ticks <= 0 {
        return 0.0;
    }
    ticks as f64 / freq as f64
}

fn current_qpc_secs(freq: i64) -> f64 {
    let mut counter = 0i64;
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    qpc_to_secs(counter, freq)
}

fn query_qpc_frequency() -> i64 {
    let mut freq = 0i64;
    let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
    freq.max(1)
}

fn encode_source(s: FpsSource) -> u8 {
    match s {
        FpsSource::Inactive => 0,
        FpsSource::EtwWaiting => 1,
        FpsSource::EtwActive => 2,
        FpsSource::RequiresAdmin => 3,
        FpsSource::Unavailable => 4,
    }
}

fn decode_source(v: u8) -> FpsSource {
    match v {
        1 => FpsSource::EtwWaiting,
        2 => FpsSource::EtwActive,
        3 => FpsSource::RequiresAdmin,
        4 => FpsSource::Unavailable,
        _ => FpsSource::Inactive,
    }
}

struct EtwSharedContext {
    tracker: Mutex<FpsTracker>,
    qpc_freq: i64,
    stop: AtomicBool,
    source_code: AtomicU8,
}

unsafe extern "system" fn on_etw_event_record(record: *mut EVENT_RECORD) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if record.is_null() {
            return;
        }
        let rec = unsafe { &*record };
        if rec.UserContext.is_null() {
            return;
        }
        let ctx = unsafe { &*(rec.UserContext as *const EtwSharedContext) };
        if ctx.stop.load(Ordering::Relaxed) {
            return;
        }
        if !is_tracked_present_event(
            &rec.EventHeader.ProviderId,
            rec.EventHeader.EventDescriptor.Id,
        ) {
            return;
        }
        let pid = rec.EventHeader.ProcessId;
        let ts_secs = qpc_to_secs(rec.EventHeader.TimeStamp, ctx.qpc_freq);
        if let Ok(mut guard) = ctx.tracker.lock() {
            guard.record_present(pid, ts_secs);
        }
    }));
}

#[repr(C)]
struct EventIdFilterPayload<const N: usize> {
    filter_in: u8,
    reserved: u8,
    count: u16,
    events: [u16; N],
}

fn enable_filtered_provider<const N: usize>(
    session_handle: CONTROLTRACE_HANDLE,
    provider_id: &GUID,
    event_ids: [u16; N],
) -> windows::Win32::Foundation::WIN32_ERROR {
    let payload = EventIdFilterPayload {
        filter_in: 1,
        reserved: 0,
        count: N as u16,
        events: event_ids,
    };
    let mut filter_desc = EVENT_FILTER_DESCRIPTOR {
        Ptr: (&payload as *const EventIdFilterPayload<N>) as u64,
        Size: std::mem::size_of::<EventIdFilterPayload<N>>() as u32,
        Type: EVENT_FILTER_TYPE_EVENT_ID,
    };
    let params = ENABLE_TRACE_PARAMETERS {
        Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
        EnableProperty: 0,
        ControlFlags: 0,
        SourceId: GUID::zeroed(),
        EnableFilterDesc: &mut filter_desc,
        FilterDescCount: 1,
    };
    let err = unsafe {
        EnableTraceEx2(
            session_handle,
            provider_id,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
            TRACE_LEVEL_INFORMATION,
            u64::MAX,
            0,
            0,
            Some(&params),
        )
    };
    if err == ERROR_SUCCESS {
        return err;
    }
    unsafe {
        EnableTraceEx2(
            session_handle,
            provider_id,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
            TRACE_LEVEL_INFORMATION,
            u64::MAX,
            0,
            0,
            None,
        )
    }
}

fn build_trace_properties_buffer() -> (Vec<u64>, *mut EVENT_TRACE_PROPERTIES) {
    let session_u16: Vec<u16> = SESSION_NAME.encode_utf16().chain(Some(0)).collect();
    let header_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total_size = header_size + session_u16.len() * std::mem::size_of::<u16>() + 32;
    let qwords = total_size.div_ceil(std::mem::size_of::<u64>());
    let mut buf = vec![0u64; qwords];
    let props_ptr = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    unsafe {
        let props = &mut *props_ptr;
        props.Wnode.BufferSize = total_size as u32;
        props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        props.Wnode.ClientContext = 1; // QPC high-resolution timestamps
        props.Wnode.Guid = SESSION_GUID;
        props.BufferSize = 64;
        props.MinimumBuffers = 4;
        props.MaximumBuffers = 16;
        props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        props.FlushTimer = 1;
        props.LoggerNameOffset = header_size as u32;

        let name_dst = (buf.as_mut_ptr() as *mut u8).add(header_size) as *mut u16;
        std::ptr::copy_nonoverlapping(session_u16.as_ptr(), name_dst, session_u16.len());
    }
    (buf, props_ptr)
}

fn stop_existing_trace_session() {
    let (_buf, props_ptr) = build_trace_properties_buffer();
    let name = HSTRING::from(SESSION_NAME);
    unsafe {
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(name.as_ptr()),
            props_ptr,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

/// Anti-cheat-safe real-time ETW present monitor for foreground DXGI/D3D9 applications.
pub struct EtwFpsMonitor {
    shared: Arc<EtwSharedContext>,
    consumer_handle_raw: u64,
    join: Option<JoinHandle<()>>,
}

impl EtwFpsMonitor {
    /// Starts an exclusive real-time ETW session capturing swapchain Present events without
    /// injecting any DLLs or hooking game processes.
    pub fn start() -> Self {
        let qpc_freq = query_qpc_frequency();
        let shared = Arc::new(EtwSharedContext {
            tracker: Mutex::new(FpsTracker::new(std::process::id())),
            qpc_freq,
            stop: AtomicBool::new(false),
            source_code: AtomicU8::new(encode_source(FpsSource::EtwWaiting)),
        });

        stop_existing_trace_session();

        let (_props_buf, props_ptr) = build_trace_properties_buffer();
        let session_w = HSTRING::from(SESSION_NAME);
        let mut session_handle = CONTROLTRACE_HANDLE::default();

        let mut start_err =
            unsafe { StartTraceW(&mut session_handle, PCWSTR(session_w.as_ptr()), props_ptr) };
        if start_err == ERROR_ALREADY_EXISTS {
            stop_existing_trace_session();
            let (_retry_buf, retry_props_ptr) = build_trace_properties_buffer();
            start_err = unsafe {
                StartTraceW(
                    &mut session_handle,
                    PCWSTR(session_w.as_ptr()),
                    retry_props_ptr,
                )
            };
        }

        if start_err != ERROR_SUCCESS {
            let source = if start_err == ERROR_ACCESS_DENIED {
                tracing::info!(
                    "ETW FPS monitor requires Administrator / Performance Log Users permission"
                );
                FpsSource::RequiresAdmin
            } else {
                tracing::warn!(code = start_err.0, "StartTraceW failed for ETW FPS session");
                FpsSource::Unavailable
            };
            shared
                .source_code
                .store(encode_source(source), Ordering::Relaxed);
            return Self {
                shared,
                consumer_handle_raw: u64::MAX,
                join: None,
            };
        }

        let err_dxgi = enable_filtered_provider(
            session_handle,
            &DXGI_PROVIDER_GUID,
            [DXGI_EVENT_PRESENT_START, DXGI_EVENT_PRESENT_MPO_START],
        );
        let err_d3d9 = enable_filtered_provider(
            session_handle,
            &D3D9_PROVIDER_GUID,
            [D3D9_EVENT_PRESENT_START],
        );
        if err_dxgi != ERROR_SUCCESS && err_d3d9 != ERROR_SUCCESS {
            tracing::warn!(
                dxgi = err_dxgi.0,
                d3d9 = err_d3d9.0,
                "Failed enabling DXGI/D3D9 ETW providers"
            );
            stop_existing_trace_session();
            shared
                .source_code
                .store(encode_source(FpsSource::Unavailable), Ordering::Relaxed);
            return Self {
                shared,
                consumer_handle_raw: u64::MAX,
                join: None,
            };
        }

        let mut logger_w: Vec<u16> = SESSION_NAME.encode_utf16().chain(Some(0)).collect();
        let ctx_ptr = Arc::as_ptr(&shared) as *mut c_void;
        let mut logfile = EVENT_TRACE_LOGFILEW {
            LoggerName: PWSTR(logger_w.as_mut_ptr()),
            Context: ctx_ptr,
            ..Default::default()
        };
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(on_etw_event_record);

        let consumer_handle = unsafe { OpenTraceW(&mut logfile) };
        if consumer_handle.Value == u64::MAX {
            tracing::warn!("OpenTraceW failed for OmvixHubFpsTrace");
            stop_existing_trace_session();
            shared
                .source_code
                .store(encode_source(FpsSource::Unavailable), Ordering::Relaxed);
            return Self {
                shared,
                consumer_handle_raw: u64::MAX,
                join: None,
            };
        }

        let handle_raw = consumer_handle.Value;
        let shared_bg = Arc::clone(&shared);
        let join = thread::Builder::new()
            .name("omvix-etw-fps".to_string())
            .spawn(move || {
                let handles = [PROCESSTRACE_HANDLE { Value: handle_raw }];
                let res = unsafe { ProcessTrace(&handles, None, None) };
                if res != ERROR_SUCCESS && !shared_bg.stop.load(Ordering::Relaxed) {
                    tracing::debug!(code = res.0, "ETW ProcessTrace loop exited");
                }
            })
            .ok();

        tracing::info!("Started real-time ETW FPS monitor (DXGI/D3D9 Present)");
        Self {
            shared,
            consumer_handle_raw: handle_raw,
            join,
        }
    }

    pub fn snapshot(&self) -> FpsSnapshot {
        let now_secs = current_qpc_secs(self.shared.qpc_freq);
        let fg_pid = foreground_window_pid();
        let base_source = decode_source(self.shared.source_code.load(Ordering::Relaxed));
        let Ok(mut guard) = self.shared.tracker.lock() else {
            return FpsSnapshot {
                source: base_source,
                ..Default::default()
            };
        };
        guard.snapshot(now_secs, fg_pid, base_source)
    }
}

impl Drop for EtwFpsMonitor {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        stop_existing_trace_session();
        if self.consumer_handle_raw != u64::MAX {
            unsafe {
                let _ = CloseTrace(PROCESSTRACE_HANDLE {
                    Value: self.consumer_handle_raw,
                });
            }
            self.consumer_handle_raw = u64::MAX;
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        tracing::info!("Stopped real-time ETW FPS monitor");
    }
}

fn foreground_window_pid() -> Option<u32> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() || hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid > 0).then_some(pid)
}

#[allow(dead_code)]
fn _point_unused(_p: POINT) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_only_present_start_events_to_avoid_double_counting() {
        assert!(is_tracked_present_event(&DXGI_PROVIDER_GUID, 42));
        assert!(is_tracked_present_event(&DXGI_PROVIDER_GUID, 55));
        assert!(!is_tracked_present_event(&DXGI_PROVIDER_GUID, 43)); // Present_Stop must not double count
        assert!(is_tracked_present_event(&D3D9_PROVIDER_GUID, 1));
        assert!(!is_tracked_present_event(&D3D9_PROVIDER_GUID, 2));
        assert!(!is_tracked_present_event(&SESSION_GUID, 42));
    }

    #[test]
    fn qpc_conversion_handles_valid_and_zero_inputs() {
        assert_eq!(qpc_to_secs(10_000_000, 10_000_000), 1.0);
        assert_eq!(qpc_to_secs(0, 10_000_000), 0.0);
        assert_eq!(qpc_to_secs(500, 0), 0.0);
    }

    #[test]
    fn trace_properties_buffer_matches_alignment_of_event_trace_properties() {
        let (buf, ptr) = build_trace_properties_buffer();
        let align = std::mem::align_of::<EVENT_TRACE_PROPERTIES>();
        assert_eq!((ptr as usize) % align, 0);
        assert!(
            buf.len() * std::mem::size_of::<u64>() >= std::mem::size_of::<EVENT_TRACE_PROPERTIES>()
        );
    }
}
