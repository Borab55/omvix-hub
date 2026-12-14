use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// Anchor corner or edge on the active monitor where the overlay HUD is displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum OverlayPosition {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl OverlayPosition {
    pub fn all() -> &'static [OverlayPosition] {
        &[
            Self::TopLeft,
            Self::TopCenter,
            Self::TopRight,
            Self::BottomLeft,
            Self::BottomCenter,
            Self::BottomRight,
        ]
    }
}

/// Visual arrangement of metrics inside the on-screen HUD window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum OverlayLayout {
    #[default]
    CompactVertical,
    HorizontalBar,
}

impl OverlayLayout {
    pub fn all() -> &'static [OverlayLayout] {
        &[Self::CompactVertical, Self::HorizontalBar]
    }
}

fn default_true() -> bool {
    true
}

fn default_overlay_shortcut() -> String {
    "Ctrl+Shift+F".to_string()
}

fn default_margin() -> u16 {
    16
}

fn default_opacity() -> u8 {
    85
}

fn default_scale() -> u8 {
    100
}

fn default_graph_window() -> u8 {
    30
}

/// User configuration for the click-through on-screen FPS & hardware resource overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub enabled: bool,
    #[serde(default = "default_overlay_shortcut")]
    pub toggle_shortcut: String,
    pub position: OverlayPosition,
    pub layout: OverlayLayout,
    #[serde(default = "default_margin")]
    pub margin_x: u16,
    #[serde(default = "default_margin")]
    pub margin_y: u16,
    #[serde(default = "default_opacity")]
    pub opacity_pct: u8,
    #[serde(default = "default_scale")]
    pub scale_pct: u8,
    #[serde(default = "default_graph_window")]
    pub graph_window_secs: u8,

    // Metric visibility
    #[serde(default = "default_true")]
    pub show_fps: bool,
    #[serde(default = "default_true")]
    pub show_frametime: bool,
    #[serde(default = "default_true")]
    pub show_cpu_temp: bool,
    #[serde(default = "default_true")]
    pub show_cpu_usage: bool,
    pub show_cpu_power: bool,
    #[serde(default = "default_true")]
    pub show_gpu_temp: bool,
    #[serde(default = "default_true")]
    pub show_gpu_usage: bool,
    pub show_gpu_power: bool,
    #[serde(default = "default_true")]
    pub show_ram: bool,
    pub show_fans: bool,
    pub show_perf_mode: bool,

    // Short time-series sparklines per metric
    #[serde(default = "default_true")]
    pub graph_fps: bool,
    pub graph_frametime: bool,
    pub graph_cpu_temp: bool,
    pub graph_cpu_usage: bool,
    pub graph_gpu_temp: bool,
    pub graph_gpu_usage: bool,
    pub graph_ram: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            toggle_shortcut: default_overlay_shortcut(),
            position: OverlayPosition::TopLeft,
            layout: OverlayLayout::CompactVertical,
            margin_x: 16,
            margin_y: 16,
            opacity_pct: 85,
            scale_pct: 100,
            graph_window_secs: 30,
            show_fps: true,
            show_frametime: true,
            show_cpu_temp: true,
            show_cpu_usage: true,
            show_cpu_power: false,
            show_gpu_temp: true,
            show_gpu_usage: true,
            show_gpu_power: false,
            show_ram: true,
            show_fans: false,
            show_perf_mode: false,
            graph_fps: true,
            graph_frametime: false,
            graph_cpu_temp: false,
            graph_cpu_usage: false,
            graph_gpu_temp: false,
            graph_gpu_usage: false,
            graph_ram: false,
        }
    }
}

impl OverlayConfig {
    /// Returns `true` when the ETW FPS/frametime session needs to be running.
    pub fn needs_fps_capture(&self) -> bool {
        self.enabled
            && (self.show_fps || self.show_frametime || self.graph_fps || self.graph_frametime)
    }

    pub fn sanitize(&mut self) {
        self.toggle_shortcut = self.toggle_shortcut.trim().to_string();
        self.margin_x = self.margin_x.min(400);
        self.margin_y = self.margin_y.min(400);
        self.opacity_pct = self.opacity_pct.clamp(25, 100);
        self.scale_pct = self.scale_pct.clamp(80, 150);
        self.graph_window_secs = self.graph_window_secs.clamp(10, 60);
    }
}

/// Lifecycle / capability status of the ETW FPS provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FpsSource {
    #[default]
    Inactive,
    EtwWaiting,
    EtwActive,
    RequiresAdmin,
    Unavailable,
}

/// Latest sampled frame-pacing metrics for the active 3D/composited foreground process.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FpsSnapshot {
    pub fps: Option<f32>,
    pub frametime_ms: Option<f32>,
    pub one_pct_low_fps: Option<f32>,
    pub active_pid: Option<u32>,
    pub source: FpsSource,
}

/// Rolling per-PID DXGI/D3D present timestamp aggregator producing FPS, frametime, and 1% low.
#[derive(Debug, Clone)]
pub struct FpsTracker {
    self_pid: u32,
    samples_by_pid: HashMap<u32, VecDeque<f64>>,
    last_selected_pid: Option<u32>,
    deltas_scratch: Vec<f64>,
}

impl FpsTracker {
    const HISTORY_HORIZON_SECS: f64 = 2.5;
    const ACTIVE_WINDOW_SECS: f64 = 1.5;
    const FPS_AVG_WINDOW_SECS: f64 = 1.0;
    const MIN_FRAME_DT_SECS: f64 = 0.0002;
    const MAX_FRAME_DT_SECS: f64 = 1.0;
    const MAX_SAMPLES_PER_PID: usize = 600;
    const MAX_DELTA_SAMPLES: usize = 240;
    const MAX_TRACKED_PIDS: usize = 64;

    pub fn new(self_pid: u32) -> Self {
        Self {
            self_pid,
            samples_by_pid: HashMap::new(),
            last_selected_pid: None,
            deltas_scratch: Vec::with_capacity(Self::MAX_DELTA_SAMPLES),
        }
    }

    pub fn record_present(&mut self, pid: u32, ts_secs: f64) {
        if pid == 0 || pid == self.self_pid || !ts_secs.is_finite() {
            return;
        }
        if !self.samples_by_pid.contains_key(&pid)
            && self.samples_by_pid.len() >= Self::MAX_TRACKED_PIDS
        {
            let cutoff = ts_secs - Self::HISTORY_HORIZON_SECS;
            self.samples_by_pid
                .retain(|_, q| q.back().is_some_and(|&t| t >= cutoff));
            if self.samples_by_pid.len() >= Self::MAX_TRACKED_PIDS {
                if let Some(&oldest_pid) = self
                    .samples_by_pid
                    .iter()
                    .min_by(|(_, a), (_, b)| {
                        let ta = a.back().copied().unwrap_or(f64::NEG_INFINITY);
                        let tb = b.back().copied().unwrap_or(f64::NEG_INFINITY);
                        ta.total_cmp(&tb)
                    })
                    .map(|(k, _)| k)
                {
                    if Some(oldest_pid) != self.last_selected_pid {
                        self.samples_by_pid.remove(&oldest_pid);
                    } else if let Some(&other) =
                        self.samples_by_pid.keys().find(|&&k| k != oldest_pid)
                    {
                        self.samples_by_pid.remove(&other);
                    }
                }
            }
        }
        let q = self.samples_by_pid.entry(pid).or_default();
        if let Some(&last_ts) = q.back() {
            let dt = ts_secs - last_ts;
            if dt < Self::MIN_FRAME_DT_SECS {
                return;
            }
        }
        q.push_back(ts_secs);
        while q.len() > Self::MAX_SAMPLES_PER_PID {
            q.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.samples_by_pid.clear();
        self.last_selected_pid = None;
    }

    pub fn snapshot(
        &mut self,
        now_secs: f64,
        foreground_pid: Option<u32>,
        source: FpsSource,
    ) -> FpsSnapshot {
        let prune_cutoff = now_secs - Self::HISTORY_HORIZON_SECS;
        let active_cutoff = now_secs - Self::ACTIVE_WINDOW_SECS;

        self.samples_by_pid.retain(|_, q| {
            while q.front().is_some_and(|&t| t < prune_cutoff) {
                q.pop_front();
            }
            !q.is_empty()
        });

        let fg_count = foreground_pid
            .filter(|&pid| pid != 0 && pid != self.self_pid)
            .and_then(|pid| {
                self.samples_by_pid
                    .get(&pid)
                    .map(|q| (pid, count_since(q, active_cutoff)))
            })
            .filter(|&(_, cnt)| cnt >= 2);

        let target_pid = if let Some((pid, _)) = fg_count {
            Some(pid)
        } else {
            self.samples_by_pid
                .iter()
                .map(|(&pid, q)| (pid, count_since(q, active_cutoff)))
                .filter(|&(_, cnt)| cnt >= 2)
                .max_by(|(pid_a, cnt_a), (pid_b, cnt_b)| {
                    cnt_a
                        .cmp(cnt_b)
                        .then_with(|| {
                            let a_sticky = self.last_selected_pid == Some(*pid_a);
                            let b_sticky = self.last_selected_pid == Some(*pid_b);
                            a_sticky.cmp(&b_sticky)
                        })
                        .then_with(|| pid_a.cmp(pid_b))
                })
                .map(|(pid, _)| pid)
        };

        self.last_selected_pid = target_pid;

        let Some(pid) = target_pid else {
            return FpsSnapshot {
                fps: None,
                frametime_ms: None,
                one_pct_low_fps: None,
                active_pid: None,
                source,
            };
        };

        let q = match self.samples_by_pid.get(&pid) {
            Some(q) => q,
            None => {
                return FpsSnapshot {
                    fps: None,
                    frametime_ms: None,
                    one_pct_low_fps: None,
                    active_pid: Some(pid),
                    source,
                };
            }
        };

        let avg_cutoff = now_secs - Self::FPS_AVG_WINDOW_SECS;
        self.deltas_scratch.clear();
        let cap = Self::MAX_DELTA_SAMPLES;
        let skip = q.len().saturating_sub(cap + 1);
        let mut iter = q.iter().copied().skip(skip);
        let mut all_sum = 0.0f64;
        let mut recent_sum = 0.0f64;
        let mut recent_cnt = 0usize;
        let mut first_recent_ts: Option<f64> = None;
        let mut last_recent_ts: Option<f64> = None;

        if let Some(mut prev) = iter.next() {
            for cur in iter {
                let dt = cur - prev;
                if (Self::MIN_FRAME_DT_SECS..=Self::MAX_FRAME_DT_SECS).contains(&dt) {
                    self.deltas_scratch.push(dt);
                    all_sum += dt;
                    if prev >= avg_cutoff {
                        if first_recent_ts.is_none() {
                            first_recent_ts = Some(prev);
                        }
                        last_recent_ts = Some(cur);
                        recent_sum += dt;
                        recent_cnt += 1;
                    }
                }
                prev = cur;
            }
        }

        if self.deltas_scratch.is_empty() {
            return FpsSnapshot {
                fps: None,
                frametime_ms: None,
                one_pct_low_fps: None,
                active_pid: Some(pid),
                source,
            };
        }

        let avg_dt = if recent_cnt > 0
            && first_recent_ts
                .zip(last_recent_ts)
                .is_some_and(|(a, b)| (b - a) > 0.05)
        {
            recent_sum / recent_cnt as f64
        } else {
            all_sum / self.deltas_scratch.len() as f64
        };

        let fps = (1.0 / avg_dt).clamp(0.1, 2000.0) as f32;

        let tail_start = self.deltas_scratch.len().saturating_sub(12);
        let smooth_dt = self.deltas_scratch[tail_start..].iter().sum::<f64>()
            / (self.deltas_scratch.len() - tail_start) as f64;
        let frametime_ms = (smooth_dt * 1000.0).clamp(0.1, 1000.0) as f32;

        let p99_idx = ((self.deltas_scratch.len() as f64 * 0.99).ceil() as usize)
            .saturating_sub(1)
            .min(self.deltas_scratch.len() - 1);
        let (_, &mut p99_dt, _) = self
            .deltas_scratch
            .select_nth_unstable_by(p99_idx, |a, b| a.total_cmp(b));
        let one_pct_low_fps = (1.0 / p99_dt).clamp(0.1, fps as f64) as f32;

        FpsSnapshot {
            fps: Some(fps),
            frametime_ms: Some(frametime_ms),
            one_pct_low_fps: Some(one_pct_low_fps),
            active_pid: Some(pid),
            source: if matches!(source, FpsSource::EtwWaiting | FpsSource::Inactive) {
                FpsSource::EtwActive
            } else {
                source
            },
        }
    }
}

fn count_since(q: &VecDeque<f64>, cutoff: f64) -> usize {
    q.len() - q.partition_point(|&t| t < cutoff)
}

/// Bounded time-window ring buffer for overlay metric sparklines.
#[derive(Debug, Clone, Default)]
pub struct SparklineRing {
    samples: VecDeque<(f64, f32)>,
}

impl SparklineRing {
    const MAX_SAMPLES: usize = 300;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, ts_secs: f64, val: f32, window_secs: f64) {
        if !ts_secs.is_finite() || !val.is_finite() {
            return;
        }
        let w = window_secs.clamp(5.0, 120.0);
        let cutoff = ts_secs - w;
        while self.samples.front().is_some_and(|&(t, _)| t < cutoff) {
            self.samples.pop_front();
        }
        self.samples.push_back((ts_secs, val));
        while self.samples.len() > Self::MAX_SAMPLES {
            self.samples.pop_front();
        }
    }

    pub fn prune(&mut self, now_secs: f64, window_secs: f64) {
        let cutoff = now_secs - window_secs.clamp(5.0, 120.0);
        while self.samples.front().is_some_and(|&(t, _)| t < cutoff) {
            self.samples.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn write_values_into(&self, out: &mut Vec<f32>) {
        out.clear();
        out.reserve(self.samples.len());
        out.extend(self.samples.iter().map(|&(_, v)| v));
    }

    pub fn values(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.samples.len());
        self.write_values_into(&mut out);
        out
    }

    /// Returns `(min_val, max_val)` suitable for scaling a sparkline graph cleanly.
    pub fn compute_bounds(
        values: &[f32],
        fixed_min: Option<f32>,
        fixed_max: Option<f32>,
    ) -> (f32, f32) {
        if values.is_empty() {
            return (fixed_min.unwrap_or(0.0), fixed_max.unwrap_or(100.0));
        }
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &v in values {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            return (fixed_min.unwrap_or(0.0), fixed_max.unwrap_or(100.0));
        }
        let lo = fixed_min.unwrap_or_else(|| (lo * 0.9).max(0.0));
        let mut hi = fixed_max.unwrap_or(hi * 1.1);
        if (hi - lo).abs() < 1.0 {
            hi = lo + 1.0;
        }
        (lo, hi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_config_defaults_sanitize_and_needs_fps_capture() {
        let mut cfg = OverlayConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.toggle_shortcut, "Ctrl+Shift+F");
        assert!(!cfg.needs_fps_capture());

        cfg.enabled = true;
        assert!(cfg.needs_fps_capture());

        cfg.show_fps = false;
        cfg.show_frametime = false;
        cfg.graph_fps = false;
        cfg.graph_frametime = false;
        assert!(!cfg.needs_fps_capture());

        cfg.margin_x = 9999;
        cfg.margin_y = 500;
        cfg.opacity_pct = 5;
        cfg.scale_pct = 250;
        cfg.graph_window_secs = 2;
        cfg.toggle_shortcut = "  Alt+F11  ".to_string();
        cfg.sanitize();
        assert_eq!(cfg.margin_x, 400);
        assert_eq!(cfg.margin_y, 400);
        assert_eq!(cfg.opacity_pct, 25);
        assert_eq!(cfg.scale_pct, 150);
        assert_eq!(cfg.graph_window_secs, 10);
        assert_eq!(cfg.toggle_shortcut, "Alt+F11");
    }

    #[test]
    fn fps_tracker_computes_steady_fps_and_one_pct_low_and_filters_self_pid() {
        let mut tracker = FpsTracker::new(100);
        // Self-PID frames must be ignored completely.
        for i in 0..30 {
            tracker.record_present(100, i as f64 * (1.0 / 60.0));
        }
        let idle = tracker.snapshot(1.0, Some(100), FpsSource::EtwWaiting);
        assert!(idle.fps.is_none());
        assert_eq!(idle.source, FpsSource::EtwWaiting);

        // Record 100 frames at 100 FPS (10ms) with one 40ms spike on PID 200.
        tracker.clear();
        let mut ts = 10.0;
        for i in 0..100 {
            tracker.record_present(200, ts);
            ts += if i == 50 { 0.040 } else { 0.010 };
        }
        let snap = tracker.snapshot(ts + 0.005, Some(200), FpsSource::EtwWaiting);
        assert_eq!(snap.active_pid, Some(200));
        assert_eq!(snap.source, FpsSource::EtwActive);
        let fps = snap.fps.expect("fps computed");
        assert!((85.0..=105.0).contains(&fps), "unexpected fps {fps}");
        let ft = snap.frametime_ms.expect("frametime computed");
        assert!((9.5..=11.0).contains(&ft), "unexpected ft {ft}");
        let low = snap.one_pct_low_fps.expect("1% low computed");
        assert!(
            low < 35.0,
            "expected 1% low drop from 40ms spike, got {low}"
        );
    }

    #[test]
    fn fps_tracker_prefers_foreground_pid_and_falls_back_when_idle() {
        let mut tracker = FpsTracker::new(1);
        for i in 0..20 {
            let t = 5.0 + i as f64 * (1.0 / 120.0);
            tracker.record_present(200, t);
            if i % 2 == 0 {
                tracker.record_present(300, t);
            }
        }
        // Foreground PID 300 has >= 2 frames -> selected over higher-rate PID 200.
        let fg_snap = tracker.snapshot(5.2, Some(300), FpsSource::EtwActive);
        assert_eq!(fg_snap.active_pid, Some(300));

        // Wrapper/launcher PID 999 has no frames -> falls back to active render PID 200.
        let fallback_snap = tracker.snapshot(5.2, Some(999), FpsSource::EtwActive);
        assert_eq!(fallback_snap.active_pid, Some(200));

        // After idle window expires (>2.5s), snapshot returns None.
        let expired = tracker.snapshot(10.0, Some(300), FpsSource::EtwWaiting);
        assert!(expired.fps.is_none());
        assert!(expired.active_pid.is_none());
    }

    #[test]
    fn sparkline_ring_prunes_by_window_and_computes_bounds() {
        let mut ring = SparklineRing::new();
        ring.push(1.0, 50.0, 10.0);
        ring.push(5.0, 70.0, 10.0);
        ring.push(12.0, 60.0, 10.0);
        // Sample at t=1.0 is outside [2.0, 12.0] and pruned.
        assert_eq!(ring.values(), vec![70.0, 60.0]);
        let (lo, hi) = SparklineRing::compute_bounds(&ring.values(), Some(0.0), Some(100.0));
        assert_eq!((lo, hi), (0.0, 100.0));
        let (auto_lo, auto_hi) = SparklineRing::compute_bounds(&ring.values(), None, None);
        assert!((auto_lo - 54.0).abs() < 0.01 && (auto_hi - 77.0).abs() < 0.01);
    }
}
