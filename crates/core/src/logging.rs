use crate::error::Result;
use chrono::Local;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::fmt::format::Writer as FmtWriter;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

static PANIC_HOOK_ONCE: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn as_filter_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }

    pub fn all() -> &'static [LogLevel] {
        &[
            Self::Error,
            Self::Warn,
            Self::Info,
            Self::Debug,
            Self::Trace,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub level: LogLevel,
    /// Total maximum disk space across all rotated log files (in MB). Default: 20 MB.
    pub max_total_mb: u64,
    /// Number of rotating log files (`omvix.log` + `omvix.1..N-1.log`). Default: 4 (`4 x 5 MB`).
    pub max_files: usize,
    /// Optional override directory for log files.
    pub log_dir: Option<PathBuf>,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: LogLevel::Info,
            max_total_mb: 20,
            max_files: 4,
            log_dir: None,
        }
    }
}

impl LogConfig {
    pub fn resolved_dir(&self) -> PathBuf {
        self.log_dir.clone().unwrap_or_else(default_log_dir)
    }

    pub fn max_total_bytes(&self) -> u64 {
        self.max_total_mb.clamp(1, 1024).saturating_mul(1024 * 1024)
    }
}

/// Returns the platform-appropriate log directory:
/// - Portable Mode (`portable.flag` beside exe): `<exe_dir>\data\logs`
/// - Windows: `%LOCALAPPDATA%\OmvixHub\logs`
/// - Linux: `~/.local/state/omvix-hub/logs` (or XDG data/cache fallback)
pub fn default_log_dir() -> PathBuf {
    let fallback = {
        #[cfg(target_os = "windows")]
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            PathBuf::from(local_app_data).join("OmvixHub").join("logs")
        } else if let Some(dirs) = ProjectDirs::from("io", "omvix", "OmvixHub") {
            if let Some(state_dir) = dirs.state_dir() {
                state_dir.join("logs")
            } else {
                dirs.data_local_dir().join("logs")
            }
        } else {
            std::env::temp_dir().join("omvix-hub").join("logs")
        }
        #[cfg(not(target_os = "windows"))]
        if let Some(dirs) = ProjectDirs::from("io", "omvix", "OmvixHub") {
            if let Some(state_dir) = dirs.state_dir() {
                state_dir.join("logs")
            } else {
                dirs.data_local_dir().join("logs")
            }
        } else {
            std::env::temp_dir().join("omvix-hub").join("logs")
        }
    };

    crate::portable::resolve_log_dir_for_exe(std::env::current_exe().ok().as_deref(), fallback)
}

const LOG_FLUSH_INTERVAL: Duration = Duration::from_secs(3);
const LOG_FLUSH_BYTES: usize = 4096;
const LOG_ROTATE_BACKOFF: Duration = Duration::from_secs(5);
const MAX_ROTATE_FILES_CAP: usize = 32;

struct InnerWriter {
    dir: PathBuf,
    file: Option<BufWriter<File>>,
    current_bytes: u64,
    buffered_since_flush: usize,
    last_flush: Instant,
    last_rotate_failure: Option<Instant>,
    max_bytes_per_file: u64,
    max_files: usize,
}

impl InnerWriter {
    fn reject_if_reparse(path: &Path) -> io::Result<()> {
        if crate::is_path_reparse_or_symlink(path) || crate::has_reparse_or_symlink_ancestor(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to access symlink or reparse log path {}",
                    path.display()
                ),
            ));
        }
        Ok(())
    }

    fn open_active(dir: &Path) -> io::Result<(BufWriter<File>, u64)> {
        if crate::is_path_reparse_or_symlink(dir) || crate::has_reparse_or_symlink_ancestor(dir) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to initialize logging in symlink or reparse directory {}",
                    dir.display()
                ),
            ));
        }
        fs::create_dir_all(dir)?;
        let active_path = dir.join("omvix.log");
        if crate::is_path_reparse_or_symlink(&active_path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to append to symlink or reparse log file {}",
                    active_path.display()
                ),
            ));
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active_path)?;
        let existing_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok((BufWriter::new(file), existing_len))
    }

    fn ensure_open(&mut self) -> io::Result<&mut BufWriter<File>> {
        if self.file.is_none() {
            let (writer, len) = Self::open_active(&self.dir)?;
            self.file = Some(writer);
            self.current_bytes = len;
            self.buffered_since_flush = 0;
        }
        Ok(self.file.as_mut().expect("log file opened"))
    }

    fn flush_inner(&mut self) -> io::Result<()> {
        if let Some(ref mut writer) = self.file {
            writer.flush()?;
        }
        self.buffered_since_flush = 0;
        self.last_flush = Instant::now();
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        if self
            .last_rotate_failure
            .is_some_and(|at| at.elapsed() < LOG_ROTATE_BACKOFF)
        {
            return Ok(());
        }

        let _ = self.flush_inner();

        if self.max_files <= 1 {
            let active_path = self.dir.join("omvix.log");
            Self::reject_if_reparse(&active_path)?;
            self.file = None;
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&active_path)?;
            self.file = Some(BufWriter::new(file));
            self.current_bytes = 0;
            self.buffered_since_flush = 0;
            self.last_rotate_failure = None;
            return Ok(());
        }

        let active = self.dir.join("omvix.log");
        let stage = self.dir.join("omvix.stage.log");
        Self::reject_if_reparse(&active)?;
        Self::reject_if_reparse(&stage)?;

        // Drop active file handle cleanly so Windows allows renaming without dummy files.
        self.file = None;

        if active.exists() {
            if stage.exists() {
                let _ = fs::remove_file(&stage);
            }
            if let Err(err) = fs::rename(&active, &stage) {
                self.last_rotate_failure = Some(Instant::now());
                let (writer, len) = Self::open_active(&self.dir)?;
                self.file = Some(writer);
                self.current_bytes = len;
                let _ = err;
                return Ok(());
            }
        }

        let oldest = self.dir.join(format!("omvix.{}.log", self.max_files - 1));
        if oldest.exists() && !crate::is_path_reparse_or_symlink(&oldest) {
            let _ = fs::remove_file(&oldest);
        }

        for i in (1..=(self.max_files - 2)).rev() {
            let src = self.dir.join(format!("omvix.{i}.log"));
            let dst = self.dir.join(format!("omvix.{}.log", i + 1));
            if src.exists()
                && !crate::is_path_reparse_or_symlink(&src)
                && !crate::is_path_reparse_or_symlink(&dst)
            {
                let _ = fs::rename(&src, &dst);
            }
        }

        if stage.exists() {
            let first_backup = self.dir.join("omvix.1.log");
            if !crate::is_path_reparse_or_symlink(&first_backup)
                && fs::rename(&stage, &first_backup).is_err()
            {
                let _ = fs::remove_file(&stage);
            }
        }

        let (writer, len) = Self::open_active(&self.dir)?;
        self.file = Some(writer);
        self.current_bytes = len;
        self.buffered_since_flush = 0;
        self.last_rotate_failure = None;
        Ok(())
    }
}

/// Thread-safe size-bounded ring-rotating file writer.
#[derive(Clone)]
pub struct SizeRotatingWriter {
    inner: Arc<Mutex<InnerWriter>>,
}

impl SizeRotatingWriter {
    pub fn from_config(config: &LogConfig) -> Result<Self> {
        let dir = config.resolved_dir();
        Self::with_byte_limit(dir, config.max_total_bytes(), config.max_files)
    }

    pub fn with_byte_limit(
        dir: impl Into<PathBuf>,
        max_total_bytes: u64,
        max_files: usize,
    ) -> Result<Self> {
        let dir = dir.into();
        let max_files = max_files.clamp(1, MAX_ROTATE_FILES_CAP);
        let max_bytes_per_file = (max_total_bytes / max_files as u64).max(1024);
        let (file, current_bytes) = InnerWriter::open_active(&dir)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(InnerWriter {
                dir,
                file: Some(file),
                current_bytes,
                buffered_since_flush: 0,
                last_flush: Instant::now(),
                last_rotate_failure: None,
                max_bytes_per_file,
                max_files,
            })),
        })
    }

    pub fn flush_all(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            let _ = guard.flush_inner();
        }
    }

    fn write_with_flush(&self, buf: &[u8], immediate_flush: bool) -> io::Result<usize> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| io::Error::other("log mutex poisoned"))?;
        if guard.current_bytes > 0
            && guard.current_bytes.saturating_add(buf.len() as u64) > guard.max_bytes_per_file
        {
            guard.rotate()?;
        }
        let written = {
            let writer = guard.ensure_open()?;
            writer.write(buf)?
        };
        guard.current_bytes = guard.current_bytes.saturating_add(written as u64);
        guard.buffered_since_flush = guard.buffered_since_flush.saturating_add(written);
        if immediate_flush
            || guard.buffered_since_flush >= LOG_FLUSH_BYTES
            || guard.last_flush.elapsed() >= LOG_FLUSH_INTERVAL
        {
            let _ = guard.flush_inner();
        }
        Ok(written)
    }

    pub fn update_limits(&self, max_total_mb: u32, max_files: usize) {
        if let Ok(mut guard) = self.inner.lock() {
            let max_files = max_files.clamp(1, MAX_ROTATE_FILES_CAP);
            let max_total_bytes =
                u64::from(max_total_mb.clamp(1, 1024)).saturating_mul(1024 * 1024);
            guard.max_files = max_files;
            guard.max_bytes_per_file = (max_total_bytes / max_files as u64).max(1024);
            for path in list_log_files(&guard.dir) {
                if let Some(idx) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix("omvix."))
                    .and_then(|s| s.strip_suffix(".log"))
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    if idx >= max_files && !crate::is_path_reparse_or_symlink(&path) {
                        let _ = fs::remove_file(path);
                    }
                }
            }
            if guard.current_bytes > guard.max_bytes_per_file {
                let _ = guard.rotate();
            }
        }
    }

    pub fn clear_all(&self) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| crate::OmvixError::Config("log mutex poisoned".to_string()))?;
        InnerWriter::reject_if_reparse(&guard.dir)?;
        let _ = guard.flush_inner();
        guard.file = None;
        for path in list_log_files(&guard.dir) {
            if crate::is_path_reparse_or_symlink(&path) {
                continue;
            }
            if path.file_name().and_then(|n| n.to_str()) != Some("omvix.log") {
                let _ = fs::remove_file(path);
            }
        }
        let active_path = guard.dir.join("omvix.log");
        InnerWriter::reject_if_reparse(&active_path)?;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&active_path)?;
        guard.file = Some(BufWriter::new(file));
        guard.current_bytes = 0;
        guard.buffered_since_flush = 0;
        guard.last_rotate_failure = None;
        guard.last_flush = Instant::now();
        Ok(())
    }
}

pub struct LevelAwareRotatingWriter {
    writer: SizeRotatingWriter,
    immediate_flush: bool,
}

impl Write for LevelAwareRotatingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writer.write_with_flush(buf, self.immediate_flush)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl Write for SizeRotatingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_with_flush(buf, false)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| io::Error::other("log mutex poisoned"))?;
        guard.flush_inner()
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SizeRotatingWriter {
    type Writer = LevelAwareRotatingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LevelAwareRotatingWriter {
            writer: self.clone(),
            immediate_flush: false,
        }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Self::Writer {
        LevelAwareRotatingWriter {
            writer: self.clone(),
            immediate_flush: *meta.level() <= Level::WARN,
        }
    }
}

struct OmvixLogFormatter;

struct StreamingVisitor<'a, 'b> {
    writer: &'a mut FmtWriter<'b>,
    has_written_field: bool,
    fmt_err: Option<std::fmt::Error>,
}

impl Visit for StreamingVisitor<'_, '_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if self.fmt_err.is_some() {
            return;
        }
        let res = if field.name() == "message" {
            if self.has_written_field {
                write!(self.writer, " {value:?}")
            } else {
                write!(self.writer, "{value:?}")
            }
        } else if self.has_written_field {
            write!(self.writer, " {}={value:?}", field.name())
        } else {
            write!(self.writer, "{}={value:?}", field.name())
        };
        if let Err(e) = res {
            self.fmt_err = Some(e);
        } else {
            self.has_written_field = true;
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if self.fmt_err.is_some() {
            return;
        }
        let res = if field.name() == "message" {
            if self.has_written_field {
                write!(self.writer, " {value}")
            } else {
                write!(self.writer, "{value}")
            }
        } else if self.has_written_field {
            write!(self.writer, " {}={value}", field.name())
        } else {
            write!(self.writer, "{}={value}", field.name())
        };
        if let Err(e) = res {
            self.fmt_err = Some(e);
        } else {
            self.has_written_field = true;
        }
    }
}

impl<S, N> FormatEvent<S, N> for OmvixLogFormatter
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        _ctx: &FmtContext<'_, S, N>,
        mut writer: FmtWriter<'_>,
        event: &Event<'_>,
    ) -> std::fmt::Result {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let level = match *event.metadata().level() {
            Level::ERROR => "ERROR",
            Level::WARN => "WARN ",
            Level::INFO => "INFO ",
            Level::DEBUG => "DEBUG",
            Level::TRACE => "TRACE",
        };
        let target = event.metadata().target();
        let pid = std::process::id();
        let cur_thread = std::thread::current();
        let thread_name = cur_thread
            .name()
            .filter(|n| !n.is_empty())
            .unwrap_or("unnamed");

        write!(
            writer,
            "{now} | {level} | p{pid}:{thread_name} | {target} | "
        )?;
        let mut visitor = StreamingVisitor {
            writer: &mut writer,
            has_written_field: false,
            fmt_err: None,
        };
        event.record(&mut visitor);
        if let Some(err) = visitor.fmt_err {
            return Err(err);
        }
        writeln!(writer)
    }
}

/// Returns the default `EnvFilter` directive suppressing verbose graphics/UI dependency spam.
pub fn default_filter_directive(level: LogLevel) -> String {
    format!(
        "{},wgpu=error,wgpu_hal=error,wgpu_core=error,naga=error,eframe=warn,egui=warn",
        level.as_filter_str()
    )
}

pub(crate) fn build_env_filter(level: LogLevel) -> EnvFilter {
    EnvFilter::new(default_filter_directive(level))
}

#[derive(Clone)]
pub struct LogHandle {
    pub log_dir: PathBuf,
    writer: SizeRotatingWriter,
    reload_handle: tracing_subscriber::reload::Handle<EnvFilter, tracing_subscriber::Registry>,
}

impl LogHandle {
    pub fn flush(&self) {
        self.writer.flush_all();
    }

    pub fn set_level(&self, level: LogLevel) {
        let _ = self.reload_handle.reload(build_env_filter(level));
    }

    pub fn update_limits(&self, max_total_mb: u32, max_files: usize) {
        self.writer.update_limits(max_total_mb, max_files);
    }

    pub fn clear(&self) -> Result<()> {
        self.writer.clear_all()
    }
}

/// Initializes structured, timestamped, size-bounded logging and installs a panic hook.
pub fn init_logging(config: &LogConfig, log_to_stderr: bool) -> Result<LogHandle> {
    let dir = config.resolved_dir();
    let writer = SizeRotatingWriter::from_config(config)?;
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| build_env_filter(config.level));
    let (filter_layer, reload_handle) = tracing_subscriber::reload::Layer::new(env_filter);

    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .event_format(OmvixLogFormatter)
        .with_writer(writer.clone());

    if log_to_stderr {
        let stderr_layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .event_format(OmvixLogFormatter)
            .with_writer(std::io::stderr);
        let _ = tracing_subscriber::registry()
            .with(filter_layer)
            .with(file_layer)
            .with(stderr_layer)
            .try_init();
    } else {
        let _ = tracing_subscriber::registry()
            .with(filter_layer)
            .with(file_layer)
            .try_init();
    }

    let panic_writer = writer.clone();
    PANIC_HOOK_ONCE.call_once(|| {
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            let app_version = env!("CARGO_PKG_VERSION");
            let pid = std::process::id();
            let cur_thread = std::thread::current();
            let thread_name = cur_thread
                .name()
                .filter(|n| !n.is_empty())
                .unwrap_or("unnamed");
            let location = panic_info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let backtrace = std::backtrace::Backtrace::force_capture();
            tracing::error!(
                target: "omvix::panic",
                app_version,
                pid,
                thread_name,
                location = %location,
                "PANIC: {payload}\nBacktrace:\n{backtrace}"
            );
            panic_writer.flush_all();
            previous_hook(panic_info);
        }));
    });

    Ok(LogHandle {
        log_dir: dir,
        writer,
        reload_handle,
    })
}

/// Lists Omvix log files in `dir` ordered from active (`omvix.log`) to oldest (`omvix.N.log`).
pub fn list_log_files(dir: &Path) -> Vec<PathBuf> {
    if crate::is_path_reparse_or_symlink(dir) || crate::has_reparse_or_symlink_ancestor(dir) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut active = None;
    let mut rotated: Vec<(usize, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if crate::is_path_reparse_or_symlink(&path) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == "omvix.log" {
            active = Some(path);
        } else if let Some(mid) = name
            .strip_prefix("omvix.")
            .and_then(|s| s.strip_suffix(".log"))
        {
            if let Ok(idx) = mid.parse::<usize>() {
                if (1..=MAX_ROTATE_FILES_CAP).contains(&idx) {
                    rotated.push((idx, path));
                }
            }
        }
    }
    rotated.sort_by_key(|(idx, _)| *idx);
    let mut files = Vec::with_capacity(rotated.len() + usize::from(active.is_some()));
    if let Some(p) = active {
        files.push(p);
    }
    files.extend(rotated.into_iter().map(|(_, p)| p));
    files
}

/// Computes total disk bytes consumed by Omvix log files in `dir`.
pub fn total_log_bytes(dir: &Path) -> u64 {
    list_log_files(dir)
        .into_iter()
        .filter_map(|p| fs::symlink_metadata(p).ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Removes all Omvix log files in `dir` and recreates an empty `omvix.log`.
pub fn clear_logs(dir: &Path) -> Result<()> {
    if crate::is_path_reparse_or_symlink(dir) || crate::has_reparse_or_symlink_ancestor(dir) {
        return Err(crate::OmvixError::PermissionDenied(format!(
            "Refusing to clear logs in symlink or reparse directory {}",
            dir.display()
        )));
    }
    for path in list_log_files(dir) {
        if crate::is_path_reparse_or_symlink(&path) {
            continue;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some("omvix.log") {
            let _ = OpenOptions::new().write(true).truncate(true).open(&path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

/// Reads the last `max_lines` lines from `omvix.log` using bounded tail-seeking.
pub fn tail_logs(dir: &Path, max_lines: usize) -> Vec<String> {
    if max_lines == 0
        || crate::is_path_reparse_or_symlink(dir)
        || crate::has_reparse_or_symlink_ancestor(dir)
    {
        return Vec::new();
    }
    let active = dir.join("omvix.log");
    if crate::is_path_reparse_or_symlink(&active) {
        return Vec::new();
    }
    let Ok(mut file) = File::open(&active) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    const TAIL_WINDOW_BYTES: u64 = 256 * 1024;
    let len = meta.len();
    let offset = len.saturating_sub(TAIL_WINDOW_BYTES);
    if offset > 0 && file.seek(SeekFrom::Start(offset)).is_err() {
        return Vec::new();
    }
    let cap = usize::try_from(len.saturating_sub(offset).min(TAIL_WINDOW_BYTES)).unwrap_or(0);
    let mut raw = Vec::with_capacity(cap);
    if Read::take(&mut file, TAIL_WINDOW_BYTES)
        .read_to_end(&mut raw)
        .is_err()
    {
        return Vec::new();
    }
    let mut start = 0usize;
    if offset > 0 {
        while start < raw.len() && (raw[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
    }
    let text = String::from_utf8_lossy(&raw[start..]);
    let mut ring = std::collections::VecDeque::with_capacity(max_lines.min(1024));
    let mut lines_iter = text.lines();
    if offset > 0 {
        // Discard partial first line after mid-file seek
        let _ = lines_iter.next();
    }
    for line in lines_iter {
        if ring.len() == max_lines {
            ring.pop_front();
        }
        ring.push_back(line);
    }
    ring.into_iter().map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("omvix_test_{label}_{nanos}"))
    }

    #[test]
    fn rotation_caps_total_bytes_and_preserves_latest_entries() {
        let dir = unique_temp_dir("log_rotation");
        let max_total_bytes = 4 * 1024; // 4 x 1024 = 4096 bytes
        let max_files = 4;
        let mut writer = SizeRotatingWriter::with_byte_limit(&dir, max_total_bytes, max_files)
            .expect("writer created");

        for i in 0..160 {
            let line = format!("2026-11-20 18:30:00.000 | INFO  | test | entry #{i:03} padding-data-0123456789abcdef\n");
            writer.write_all(line.as_bytes()).expect("write line");
        }
        writer.flush().expect("flush");

        let total = total_log_bytes(&dir);
        let files = list_log_files(&dir);
        assert!(
            total <= max_total_bytes,
            "total bytes {total} exceeded cap {max_total_bytes}"
        );
        assert_eq!(files.len(), max_files, "expected {max_files} rotated files");
        assert!(!dir.join("omvix.4.log").exists());

        let tail = tail_logs(&dir, 5);
        assert!(
            tail.iter().any(|l| l.contains("entry #159")),
            "latest entry missing from active log: {tail:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wgpu_hal_vulkan_warn_is_filtered_while_error_and_omvix_info_pass() {
        let dir = unique_temp_dir("filter_wgpu");
        let writer = SizeRotatingWriter::with_byte_limit(&dir, 64 * 1024, 2).expect("writer");
        let (filter_layer, _reload) =
            tracing_subscriber::reload::Layer::new(build_env_filter(LogLevel::Info));
        let file_layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .event_format(OmvixLogFormatter)
            .with_writer(writer.clone());
        let subscriber = tracing_subscriber::registry()
            .with(filter_layer)
            .with(file_layer);

        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "wgpu_hal::vulkan", "noisy vulkan warn");
            tracing::warn!(target: "naga::front", "noisy naga warn");
            tracing::error!(target: "wgpu_hal::vulkan", "real vulkan error");
            tracing::info!(target: "omvix_hub", "normal app info");
        });
        writer.flush_all();

        let content = fs::read_to_string(dir.join("omvix.log")).expect("read log");
        assert!(!content.contains("noisy vulkan warn"));
        assert!(!content.contains("noisy naga warn"));
        assert!(content.contains("real vulkan error"));
        assert!(content.contains("normal app info"));
        assert!(content.contains(&format!("p{}:", std::process::id())));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_reload_filter_and_clear_and_update_limits_work() {
        let dir = unique_temp_dir("live_controls");
        let writer = SizeRotatingWriter::with_byte_limit(&dir, 8 * 1024, 4).expect("writer");
        let (filter_layer, reload_handle) =
            tracing_subscriber::reload::Layer::new(build_env_filter(LogLevel::Info));
        let file_layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .event_format(OmvixLogFormatter)
            .with_writer(writer.clone());
        let subscriber = tracing_subscriber::registry()
            .with(filter_layer)
            .with(file_layer);

        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "omvix_hub", "hidden_at_info");
            reload_handle
                .reload(build_env_filter(LogLevel::Debug))
                .expect("reload debug");
            tracing::debug!(target: "omvix_hub", "visible_at_debug");
        });
        writer.flush_all();

        let content = fs::read_to_string(dir.join("omvix.log")).expect("read log");
        assert!(!content.contains("hidden_at_info"));
        assert!(content.contains("visible_at_debug"));

        // Create extra rotated files and verify update_limits prunes excess files.
        fs::write(dir.join("omvix.1.log"), b"old1").unwrap();
        fs::write(dir.join("omvix.2.log"), b"old2").unwrap();
        fs::write(dir.join("omvix.3.log"), b"old3").unwrap();
        writer.update_limits(10, 2);
        assert!(dir.join("omvix.1.log").exists());
        assert!(!dir.join("omvix.2.log").exists());
        assert!(!dir.join("omvix.3.log").exists());

        // Clear all truncates active file and removes rotated files cleanly.
        writer.clear_all().expect("clear_all");
        assert_eq!(total_log_bytes(&dir), 0);
        assert_eq!(list_log_files(&dir).len(), 1);
        assert_eq!(writer.inner.lock().unwrap().current_bytes, 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
