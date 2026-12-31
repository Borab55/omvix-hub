use super::*;
use chrono::Utc;
use omvix_core::app_profiles::AppProfileRule;
use omvix_core::OmvixError;
use omvix_core::{FanCurvePreset, KeyboardBacklightState, SystemIdentity};
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

#[derive(Debug, Clone)]
struct MockHardwareState {
    diag_report: DiagnosticReport,
    telemetry_snap: TelemetrySnapshot,
    pawnio_active: bool,
    reload_pawnio_result: bool,
    perf_mode: PerformanceMode,
    fan_mode: FanMode,
    fail_max_fan: bool,
    fan_writes: Vec<(FanMode, Option<u8>, bool)>,
    dual_fan_writes: Vec<(FanMode, Option<u8>, Option<u8>, bool)>,
    keep_alive_count: usize,
    battery_status: BatteryStatus,
    battery_mode_writes: Vec<BatteryChargeMode>,
    kbd_backlight: Option<KeyboardBacklightState>,
    lighting_writes: Vec<(bool, u8, [RgbColor; 4])>,
    display_mode: DisplayModeInfo,
    refresh_writes: Vec<u32>,
    gpu_mode: GpuMode,
    gpu_writes: Vec<GpuMode>,
    cpu_boost: CpuBoostMode,
    cpu_boost_writes: Vec<CpuBoostMode>,
    power_limits_writes: Vec<(Option<u16>, Option<u16>)>,
    toasts: Vec<(String, String, WorkerToastSeverity)>,
    osds: Vec<(String, String, PerformanceMode)>,
    win_overlay: Option<WindowsPowerOverlay>,
    win_overlay_writes: Vec<WindowsPowerOverlay>,
    running_exes_lower: HashSet<String>,
    user_running_exes: Vec<String>,
    battery_service_running: bool,
    battery_service_cfg: Option<BatteryConfig>,
    fast_battery_pct: Option<u8>,
    event_log: Vec<String>,
    last_relaxed_ec_poll: Option<bool>,
    fail_battery_writes: bool,
}

impl Default for MockHardwareState {
    fn default() -> Self {
        Self {
            diag_report: DiagnosticReport {
                generated_at: Utc::now(),
                app_version: "0.5.1".to_string(),
                identity: SystemIdentity {
                    manufacturer: "HP".to_string(),
                    model: "Victus by HP 16".to_string(),
                    system_family: "Victus".to_string(),
                    board_id: "8C99".to_string(),
                    bios_version: "F.20".to_string(),
                    cpu_name: "Intel Core i7-14700HX".to_string(),
                    cpu_manufacturer: "GenuineIntel".to_string(),
                    cpu_caption: "Intel64 Family 6".to_string(),
                    cpu_cores: Some(20),
                    gpu_names: vec!["NVIDIA RTX 4060".to_string()],
                    os_name: "Windows 11".to_string(),
                },
                matched_board: None,
                security: SecurityStatus {
                    is_admin: true,
                    vbs_status: Some(0),
                    hvci_running: false,
                    pawn_io_installed: false,
                    hiberboot_enabled: None,
                    undervolt_note: String::new(),
                },
                wmi_hpqbintm_available: true,
                wmi_hpqbevnt_available: true,
                wmi_error: None,
                conflict_services: Vec::new(),
                probes: Vec::new(),
                capabilities: None,
                acpi_thermal_zones: Vec::new(),
                resolved_thermal_scheme: omvix_core::ThermalProfileScheme::VictusS,
            },
            telemetry_snap: TelemetrySnapshot {
                cpu_temp_c: Some(52.0),
                gpu_temp_c: Some(46.0),
                chassis_temp_c: Some(38.0),
                cpu_usage_pct: Some(18.0),
                fan_rpms: vec![2200, 2200],
                fan_max_rpms: vec![5200, 5200],
                ac_connected: Some(true),
                battery_pct: Some(82),
                ..Default::default()
            },
            pawnio_active: false,
            reload_pawnio_result: false,
            perf_mode: PerformanceMode::Balanced,
            fan_mode: FanMode::Auto,
            fail_max_fan: false,
            fan_writes: Vec::new(),
            dual_fan_writes: Vec::new(),
            keep_alive_count: 0,
            battery_status: BatteryStatus {
                present: true,
                ac_connected: true,
                charging: true,
                charge_percent: 82,
                design_capacity_mwh: Some(70_000),
                full_charge_capacity_mwh: Some(66_500),
                wear_percent: Some(5.0),
                current_mode: BatteryChargeMode::Auto,
                ..Default::default()
            },
            battery_mode_writes: Vec::new(),
            kbd_backlight: Some(KeyboardBacklightState {
                enabled: true,
                zones: vec![RgbColor::default(); 4],
            }),
            lighting_writes: Vec::new(),
            display_mode: DisplayModeInfo {
                current_hz: 144,
                supported_hz: vec![60, 144, 165],
                width: 1920,
                height: 1080,
            },
            refresh_writes: Vec::new(),
            gpu_mode: GpuMode::Hybrid,
            gpu_writes: Vec::new(),
            cpu_boost: CpuBoostMode::Aggressive,
            cpu_boost_writes: Vec::new(),
            power_limits_writes: Vec::new(),
            toasts: Vec::new(),
            osds: Vec::new(),
            win_overlay: Some(WindowsPowerOverlay::Balanced),
            win_overlay_writes: Vec::new(),
            running_exes_lower: HashSet::new(),
            user_running_exes: vec!["notepad.exe".to_string()],
            battery_service_running: false,
            battery_service_cfg: None,
            fast_battery_pct: Some(82),
            event_log: Vec::new(),
            last_relaxed_ec_poll: None,
            fail_battery_writes: false,
        }
    }
}

#[derive(Clone)]
struct MockRig {
    inner: Arc<Mutex<MockHardwareState>>,
}

impl MockRig {
    fn new(state: MockHardwareState) -> Self {
        Self {
            inner: Arc::new(Mutex::new(state)),
        }
    }

    fn backends(&self) -> WorkerBackends {
        WorkerBackends {
            diag: Arc::new(self.clone()),
            telemetry: Box::new(self.clone()),
            thermal: Box::new(self.clone()),
            battery: Box::new(self.clone()),
            kbd: Box::new(self.clone()),
            gpu: Box::new(self.clone()),
            display: Box::new(self.clone()),
            tuning: Box::new(self.clone()),
            os: Box::new(self.clone()),
        }
    }
}

impl DiagnosticsBackend for MockRig {
    fn collect_diagnostics(&self) -> Result<DiagnosticReport> {
        Ok(self.inner.lock().unwrap().diag_report.clone())
    }
}

impl TelemetryBackend for MockRig {
    fn read_telemetry(&self) -> Result<TelemetrySnapshot> {
        Ok(self.inner.lock().unwrap().telemetry_snap.clone())
    }
}

impl WorkerTelemetryBackend for MockRig {
    fn read_telemetry_with_options(
        &self,
        _include_io_counters: bool,
        _allow_dgpu_wake: bool,
        relaxed_ec_poll: bool,
    ) -> Result<TelemetrySnapshot> {
        let mut g = self.inner.lock().unwrap();
        g.last_relaxed_ec_poll = Some(relaxed_ec_poll);
        Ok(g.telemetry_snap.clone())
    }

    fn is_pawnio_active(&self) -> bool {
        self.inner.lock().unwrap().pawnio_active
    }

    fn reload_pawnio(&self) -> bool {
        self.inner.lock().unwrap().reload_pawnio_result
    }
}

impl ThermalFanBackend for MockRig {
    fn set_performance_mode(&self, mode: PerformanceMode) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.perf_mode = mode;
        g.event_log.push(format!("perf:{mode:?}"));
        Ok(())
    }

    fn get_performance_mode(&self) -> Result<PerformanceMode> {
        Ok(self.inner.lock().unwrap().perf_mode)
    }

    fn set_fan_mode(&self, mode: FanMode, manual_speed_pct: Option<u8>) -> Result<()> {
        WorkerThermalBackend::set_fan_mode_with_cool_hint(self, mode, manual_speed_pct, false)
    }

    fn keep_alive_tick(&self) -> Result<()> {
        WorkerThermalBackend::keep_alive_tick_with_cool_hint(self, false)
    }
}

impl WorkerThermalBackend for MockRig {
    fn set_fan_mode_with_cool_hint(
        &self,
        mode: FanMode,
        manual_speed_pct: Option<u8>,
        is_cool: bool,
    ) -> Result<()> {
        WorkerThermalBackend::set_dual_fan_mode_with_cool_hint(
            self,
            mode,
            manual_speed_pct,
            manual_speed_pct,
            is_cool,
        )
    }

    fn set_dual_fan_mode_with_cool_hint(
        &self,
        mode: FanMode,
        cpu_speed_pct: Option<u8>,
        gpu_speed_pct: Option<u8>,
        is_cool: bool,
    ) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.fan_writes.push((mode, cpu_speed_pct, is_cool));
        g.dual_fan_writes
            .push((mode, cpu_speed_pct, gpu_speed_pct, is_cool));
        match (cpu_speed_pct, gpu_speed_pct) {
            (Some(c), Some(gp)) if c != gp => g.event_log.push(format!("fan:{mode:?}:{c}/{gp}")),
            (Some(c), _) => g.event_log.push(format!("fan:{mode:?}:{c}")),
            _ => g.event_log.push(format!("fan:{mode:?}")),
        }
        if g.fail_max_fan && mode == FanMode::Max {
            return Err(OmvixError::WmiCallFailed {
                command: 0x20008,
                command_type: 0x27,
                return_code: 5,
                message: "simulated Max fan failure".to_string(),
            });
        }
        g.fan_mode = mode;
        Ok(())
    }

    fn keep_alive_tick_with_cool_hint(&self, _is_cool: bool) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.keep_alive_count += 1;
        g.event_log.push("keepalive".to_string());
        Ok(())
    }
}

impl BatteryLimitBackend for MockRig {
    fn get_battery_status(&self) -> Result<BatteryStatus> {
        Ok(self.inner.lock().unwrap().battery_status.clone())
    }

    fn read_firmware_charge_mode(&self) -> (BatteryChargeMode, Option<String>) {
        let g = self.inner.lock().unwrap();
        (g.battery_status.current_mode, Some("MOCK".to_string()))
    }

    fn set_charge_mode(&self, mode: BatteryChargeMode) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        if g.fail_battery_writes {
            g.battery_mode_writes.push(mode);
            return Err(OmvixError::WmiCallFailed {
                command: 0x00002,
                command_type: 0x2B,
                return_code: 5,
                message: "simulated battery write failure".to_string(),
            });
        }
        g.battery_status.current_mode = mode;
        g.battery_mode_writes.push(mode);
        g.event_log.push(format!("battery:{mode:?}"));
        Ok(())
    }
}

impl KeyboardBackend for MockRig {
    fn detect_keyboard_type(&self) -> Result<KeyboardType> {
        Ok(KeyboardType::FourZoneRgb)
    }

    fn set_backlight(&self, enabled: bool, brightness_pct: u8, zones: &[RgbColor]) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        let mut arr = [RgbColor::default(); 4];
        for (dst, src) in arr.iter_mut().zip(zones.iter()) {
            *dst = *src;
        }
        if let Some(ref mut kbd) = g.kbd_backlight {
            kbd.enabled = enabled;
            if enabled {
                let factor = brightness_pct.min(100) as f32 / 100.0;
                kbd.zones = arr
                    .iter()
                    .map(|c| RgbColor {
                        r: (c.r as f32 * factor).round().clamp(0.0, 255.0) as u8,
                        g: (c.g as f32 * factor).round().clamp(0.0, 255.0) as u8,
                        b: (c.b as f32 * factor).round().clamp(0.0, 255.0) as u8,
                    })
                    .collect();
            }
        }
        g.lighting_writes.push((enabled, brightness_pct, arr));
        g.event_log
            .push(format!("lighting:{enabled}:{brightness_pct}"));
        Ok(())
    }

    fn get_backlight(&self) -> Result<Option<KeyboardBacklightState>> {
        Ok(self.inner.lock().unwrap().kbd_backlight.clone())
    }
}

impl GpuSwitchBackend for MockRig {
    fn get_gpu_mode(&self) -> Result<GpuMode> {
        Ok(self.inner.lock().unwrap().gpu_mode)
    }

    fn set_gpu_mode(&self, mode: GpuMode) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.gpu_mode = mode;
        g.gpu_writes.push(mode);
        g.event_log.push(format!("gpu:{mode:?}"));
        Ok(())
    }
}

impl DisplayBackend for MockRig {
    fn get_display_mode(&self) -> Result<DisplayModeInfo> {
        Ok(self.inner.lock().unwrap().display_mode.clone())
    }

    fn set_refresh_rate(&self, hz: u32) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.display_mode.current_hz = hz;
        g.refresh_writes.push(hz);
        g.event_log.push(format!("refresh:{hz}"));
        Ok(())
    }
}

impl CpuTuningBackend for MockRig {
    fn set_cpu_boost_mode(&self, mode: CpuBoostMode) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.cpu_boost = mode;
        g.cpu_boost_writes.push(mode);
        g.event_log.push(format!("boost:{mode:?}"));
        Ok(())
    }

    fn set_power_limits(&self, pl1_watts: Option<u16>, pl2_watts: Option<u16>) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.power_limits_writes.push((pl1_watts, pl2_watts));
        g.event_log
            .push(format!("limits:{pl1_watts:?}:{pl2_watts:?}"));
        Ok(())
    }

    fn set_tcc_temp_limit(&self, _temp_c: u8) -> Result<()> {
        Ok(())
    }

    fn set_core_undervolt_mv(&self, _offset_mv: i16) -> Result<()> {
        Ok(())
    }
}

impl WorkerTuningBackend for MockRig {
    fn read_cpu_boost_mode(&self) -> Result<CpuBoostMode> {
        Ok(self.inner.lock().unwrap().cpu_boost)
    }
}

impl WorkerOsHooks for MockRig {
    fn send_toast(&self, title: &str, body: &str, severity: WorkerToastSeverity) {
        self.inner
            .lock()
            .unwrap()
            .toasts
            .push((title.to_string(), body.to_string(), severity));
    }

    fn show_osd(&self, title: &str, value: &str, perf_mode: PerformanceMode) {
        self.inner
            .lock()
            .unwrap()
            .osds
            .push((title.to_string(), value.to_string(), perf_mode));
    }

    fn read_win_power_overlay(&self) -> Option<WindowsPowerOverlay> {
        self.inner.lock().unwrap().win_overlay
    }

    fn set_win_power_overlay(&self, overlay: WindowsPowerOverlay) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        g.win_overlay = Some(overlay);
        g.win_overlay_writes.push(overlay);
        g.event_log.push(format!("win_power:{overlay:?}"));
        Ok(())
    }

    fn running_process_names_lower(&self) -> HashSet<String> {
        self.inner.lock().unwrap().running_exes_lower.clone()
    }

    fn list_user_running_exes(&self) -> Vec<String> {
        self.inner.lock().unwrap().user_running_exes.clone()
    }

    fn is_battery_service_running(&self) -> bool {
        self.inner.lock().unwrap().battery_service_running
    }

    fn read_battery_service_config(&self) -> Option<BatteryConfig> {
        self.inner.lock().unwrap().battery_service_cfg.clone()
    }

    fn sync_battery_service_config(&self, cfg: &BatteryConfig) -> Result<()> {
        self.inner.lock().unwrap().battery_service_cfg = Some(cfg.clone());
        Ok(())
    }

    fn read_fast_battery_pct(&self) -> Option<u8> {
        self.inner.lock().unwrap().fast_battery_pct
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "omvix_worker_it_{label}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_test_engine(
    rig: &MockRig,
    cfg: AppConfig,
    board_id: &str,
    check_board_gate: bool,
    safe_mode: Option<SafeModeReason>,
    temp_dir: &Path,
) -> (WorkerEngine, Arc<Mutex<SharedState>>) {
    let crash_guard_path = temp_dir.join("crash_guard.json");
    let battery_history_path = temp_dir.join("battery_history.json");
    let crash_guard = Arc::new(Mutex::new(CrashGuardState::default()));
    let initial_state = SharedState {
        safe_mode,
        board_id: board_id.to_string(),
        board_known: lookup_board(board_id).is_some(),
        bios_writes_allowed: if check_board_gate {
            is_bios_write_allowed(board_id, cfg.general.experimental_board_id.as_deref())
        } else {
            true
        },
        effective_performance_mode: cfg.thermal_fan.performance_mode,
        effective_fan_mode: cfg.thermal_fan.fan_mode,
        effective_gpu_fan_mode: if cfg.thermal_fan.link_cpu_gpu_fans {
            cfg.thermal_fan.fan_mode
        } else {
            cfg.thermal_fan.gpu_fan_mode
        },
        ..SharedState::default()
    };
    let state = Arc::new(Mutex::new(initial_state));
    let engine = WorkerEngine::new(
        rig.backends(),
        cfg,
        Arc::clone(&state),
        board_id.to_string(),
        check_board_gate,
        safe_mode,
        crash_guard,
        crash_guard_path,
        BatteryHealthHistory::default(),
        battery_history_path,
        Arc::new(AtomicBool::new(false)),
    );
    (engine, state)
}

fn wait_until<F>(timeout_ms: u64, mut pred: F)
where
    F: FnMut() -> bool,
{
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(timeout_ms) {
        if pred() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("condition timed out after {timeout_ms}ms");
}

#[test]
fn integration_safe_mode_blocks_all_hw_writes_until_exited() {
    let dir = TempDirGuard::create("safe_mode");
    let rig = MockRig::new(MockHardwareState::default());
    let (engine, state) = make_test_engine(
        &rig,
        AppConfig::default(),
        "8C99",
        true,
        Some(SafeModeReason::CliFlag),
        dir.path(),
    );
    let visible = Arc::new(AtomicBool::new(true));
    let worker = spawn_test_worker(engine, visible);

    worker.send(WorkerCommand::SetPerformanceMode(
        PerformanceMode::Performance,
    ));
    worker.send(WorkerCommand::SetFanMode {
        mode: FanMode::Max,
        gpu_mode: Some(FanMode::Max),
        manual_speed_pct: None,
        gpu_manual_speed_pct: None,
    });
    worker.send(WorkerCommand::ApplyBatteryNow);
    worker.send(WorkerCommand::ApplyLighting);
    worker.send(WorkerCommand::SetGpuMode(GpuMode::Discrete));
    worker.send(WorkerCommand::SetCpuBoost(CpuBoostMode::Disabled));
    worker.send(WorkerCommand::SetPowerLimits {
        pl1: Some(45),
        pl2: Some(90),
    });
    worker.send(WorkerCommand::RefreshRunningProcesses);

    wait_until(2000, || {
        !state.lock().unwrap().running_exes_snapshot.is_empty()
    });
    assert!(rig.inner.lock().unwrap().event_log.is_empty());

    worker.send(WorkerCommand::ExitSafeMode);
    worker.send(WorkerCommand::SetPerformanceMode(
        PerformanceMode::Performance,
    ));
    worker.send(WorkerCommand::SetFanMode {
        mode: FanMode::Manual,
        gpu_mode: Some(FanMode::Manual),
        manual_speed_pct: Some(70),
        gpu_manual_speed_pct: Some(55),
    });

    wait_until(2000, || {
        let g = rig.inner.lock().unwrap();
        g.perf_mode == PerformanceMode::Performance
            && g.fan_mode == FanMode::Manual
            && state.lock().unwrap().safe_mode.is_none()
    });
    worker.shutdown();
}

#[test]
fn integration_unknown_board_blocks_bios_writes_until_experimental_approved() {
    let dir = TempDirGuard::create("unknown_board");
    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) =
        make_test_engine(&rig, AppConfig::default(), "ZZZZ", true, None, dir.path());
    assert!(!state.lock().unwrap().bios_writes_allowed);

    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    engine.handle_command(
        WorkerCommand::SetPerformanceMode(PerformanceMode::Performance),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Max,
            gpu_mode: Some(FanMode::Max),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(WorkerCommand::ApplyBatteryNow, &tx, &None, &visible);
    assert!(rig.inner.lock().unwrap().event_log.is_empty());

    // Non-BIOS control (OS CPU Boost power plan) still executes in read-only BIOS mode
    engine.handle_command(
        WorkerCommand::SetCpuBoost(CpuBoostMode::Enabled),
        &tx,
        &None,
        &visible,
    );
    assert_eq!(rig.inner.lock().unwrap().cpu_boost, CpuBoostMode::Enabled);

    // Approve Experimental Mode for board "ZZZZ"
    let mut cfg = AppConfig::default();
    cfg.general.experimental_board_id = Some("ZZZZ".to_string());
    engine.handle_command(
        WorkerCommand::UpdateConfig(Box::new(cfg)),
        &tx,
        &None,
        &visible,
    );
    assert!(state.lock().unwrap().bios_writes_allowed);

    engine.handle_command(
        WorkerCommand::SetPerformanceMode(PerformanceMode::Quiet),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Max,
            gpu_mode: Some(FanMode::Max),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(WorkerCommand::ApplyBatteryNow, &tx, &None, &visible);

    let g = rig.inner.lock().unwrap();
    assert_eq!(g.perf_mode, PerformanceMode::Quiet);
    assert_eq!(g.fan_mode, FanMode::Max);
    assert_eq!(g.battery_mode_writes.len(), 1);
}

#[test]
fn integration_thermal_guard_sustains_engages_max_retries_and_falls_back_to_auto() {
    let dir = TempDirGuard::create("thermal_guard");
    let hot_state = MockHardwareState {
        fail_max_fan: true,
        telemetry_snap: TelemetrySnapshot {
            cpu_temp_c: Some(96.0),
            gpu_temp_c: Some(72.0),
            chassis_temp_c: Some(42.0),
            fan_rpms: vec![2400, 2400],
            fan_max_rpms: vec![5200, 5200],
            ac_connected: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let rig = MockRig::new(hot_state);
    let (mut engine, state) =
        make_test_engine(&rig, AppConfig::default(), "8C99", true, None, dir.path());

    // Sustain 96C for default 10s -> engages Max attempt 1, then retries at 12.1s & 14.2s -> Auto fallback
    for t in [0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.1, 14.2] {
        engine.poll_telemetry_step(t, true, true, false);
    }

    {
        let g = rig.inner.lock().unwrap();
        let max_attempts = g
            .fan_writes
            .iter()
            .filter(|(m, _, _)| *m == FanMode::Max)
            .count();
        assert_eq!(max_attempts, 3);
        assert!(matches!(
            g.fan_writes.last(),
            Some((FanMode::Auto, None, false))
        ));
        assert!(g
            .toasts
            .iter()
            .any(|(_, _, sev)| *sev == WorkerToastSeverity::Error));
        assert!(state.lock().unwrap().thermal_guard_active);
    }

    // Normal guard engage with physical RPM acceleration, followed by cool release back to CustomCurve
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.gpu_fan_mode = FanMode::CustomCurve;
    let healthy_hot = MockHardwareState {
        fail_max_fan: false,
        telemetry_snap: TelemetrySnapshot {
            cpu_temp_c: Some(96.0),
            gpu_temp_c: Some(70.0),
            chassis_temp_c: Some(41.0),
            fan_rpms: vec![2400, 2400],
            fan_max_rpms: vec![5200, 5200],
            ac_connected: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let rig_ok = MockRig::new(healthy_hot);
    let (mut engine_ok, state_ok) = make_test_engine(&rig_ok, cfg, "8C99", true, None, dir.path());

    for t in [0.0, 3.0, 6.0, 9.0, 10.0] {
        engine_ok.poll_telemetry_step(t, true, true, false);
    }
    assert_eq!(rig_ok.inner.lock().unwrap().fan_mode, FanMode::Max);

    // Simulate Max fan accelerating physically + cooling below release thresholds across 6 polls
    {
        let mut g = rig_ok.inner.lock().unwrap();
        g.telemetry_snap.fan_rpms = vec![4800, 4800];
        g.telemetry_snap.cpu_temp_c = Some(74.0);
        g.telemetry_snap.gpu_temp_c = Some(62.0);
        g.telemetry_snap.chassis_temp_c = Some(38.0);
    }
    for t in [11.0, 12.0, 13.0, 14.0, 15.0, 16.0] {
        engine_ok.poll_telemetry_step(t, true, true, false);
    }
    assert!(!state_ok.lock().unwrap().thermal_guard_active);
    assert_eq!(rig_ok.inner.lock().unwrap().fan_mode, FanMode::CustomCurve);
}

#[test]
fn integration_sensor_loss_engages_auto_pauses_keepalive_and_restores_curve() {
    let dir = TempDirGuard::create("sensor_loss");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.gpu_fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.keep_alive_enabled = true;

    let mut mock = MockHardwareState {
        fan_mode: FanMode::CustomCurve,
        ..Default::default()
    };
    mock.telemetry_snap.cpu_temp_c = None;
    mock.telemetry_snap.gpu_temp_c = None;
    mock.telemetry_snap.chassis_temp_c = None;

    let rig = MockRig::new(mock);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    for t in [0.0, 2.0, 5.0] {
        engine.poll_telemetry_step(t, true, false, false);
    }
    assert!(!state.lock().unwrap().sensor_loss_active);
    assert!(engine.poll_keep_alive_step());
    assert_eq!(rig.inner.lock().unwrap().keep_alive_count, 1);

    // At 6s without any temperature reading -> forces BIOS Auto & pauses keep-alive ticks
    engine.poll_telemetry_step(6.0, true, false, false);
    assert!(state.lock().unwrap().sensor_loss_active);
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::Auto);
    assert!(!engine.poll_keep_alive_step());
    assert_eq!(rig.inner.lock().unwrap().keep_alive_count, 1);
    assert!(rig
        .inner
        .lock()
        .unwrap()
        .toasts
        .iter()
        .any(|(_, _, sev)| *sev == WorkerToastSeverity::Warning));

    // Temperature returns -> restores CustomCurve & resumes keep-alive
    rig.inner.lock().unwrap().telemetry_snap.cpu_temp_c = Some(68.0);
    engine.poll_telemetry_step(8.0, true, false, false);
    assert!(!state.lock().unwrap().sensor_loss_active);
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::CustomCurve);
    assert!(engine.poll_keep_alive_step());
    assert_eq!(rig.inner.lock().unwrap().keep_alive_count, 2);
}

#[test]
fn integration_change_history_and_undo_reverts_hardware_and_syncs_config() {
    let dir = TempDirGuard::create("undo_history");
    let rig = MockRig::new(MockHardwareState::default());
    let mut cfg = AppConfig::default();
    cfg.tuning.cpu_boost_mode = Some(CpuBoostMode::Aggressive);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    engine.handle_command(
        WorkerCommand::SetPerformanceMode(PerformanceMode::Performance),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(75),
            gpu_manual_speed_pct: Some(55),
        },
        &tx,
        &None,
        &visible,
    );

    let mut cfg_bat = engine.cfg.clone();
    cfg_bat.battery.enabled = true;
    cfg_bat.battery.mode = BatteryChargeMode::Inhibit;
    cfg_bat.battery.stop_threshold_pct = 80;
    engine.handle_command(
        WorkerCommand::UpdateConfig(Box::new(cfg_bat)),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(WorkerCommand::ApplyBatteryNow, &tx, &None, &visible);

    engine.handle_command(
        WorkerCommand::SetCpuBoost(CpuBoostMode::Disabled),
        &tx,
        &None,
        &visible,
    );

    let mut cfg_light = engine.cfg.clone();
    cfg_light.lighting.enabled = true;
    cfg_light.lighting.brightness_pct = 40;
    engine.handle_command(
        WorkerCommand::UpdateConfig(Box::new(cfg_light)),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(WorkerCommand::ApplyLighting, &tx, &None, &visible);

    let perf_entry_id = {
        let st = state.lock().unwrap();
        assert_eq!(st.change_history.len(), 5);
        st.change_history
            .iter()
            .find(|e| e.domain == ChangeDomain::PerformanceMode)
            .expect("performance entry")
            .id
    };

    let rev_before_undo = state.lock().unwrap().synced_config_rev;

    // Undo latest (KeyboardLighting -> back to default 100% / enabled)
    engine.handle_command(WorkerCommand::UndoLastChange, &tx, &None, &visible);
    {
        let st = state.lock().unwrap();
        assert_eq!(st.change_history.len(), 4);
        assert_eq!(st.synced_config_rev, rev_before_undo + 1);
        assert_eq!(
            st.synced_config.as_ref().unwrap().lighting.brightness_pct,
            LightingConfig::default().brightness_pct
        );
    }

    // Undo specific PerformanceMode entry by id
    engine.handle_command(
        WorkerCommand::UndoChangeById(perf_entry_id),
        &tx,
        &None,
        &visible,
    );
    {
        let st = state.lock().unwrap();
        assert_eq!(st.change_history.len(), 3);
        assert_eq!(st.synced_config_rev, rev_before_undo + 2);
        assert_eq!(
            st.synced_config
                .as_ref()
                .unwrap()
                .thermal_fan
                .performance_mode,
            PerformanceMode::Balanced
        );
    }
    assert_eq!(
        rig.inner.lock().unwrap().perf_mode,
        PerformanceMode::Balanced
    );
}

#[test]
fn integration_ac_dc_auto_profile_and_app_profile_restore_baseline() {
    let dir = TempDirGuard::create("profiles");
    let mut cfg = AppConfig::default();
    cfg.auto_profile.enabled = true;
    cfg.auto_profile.ac_performance_mode = PerformanceMode::Balanced;
    cfg.auto_profile.dc_performance_mode = PerformanceMode::Quiet;
    cfg.auto_profile.dc_fan_mode = Some(FanMode::Auto);
    cfg.auto_profile.dc_refresh_hz = Some(60);

    cfg.app_profiles.enabled = true;
    cfg.app_profiles.rules.push(AppProfileRule {
        id: "cp2077".to_string(),
        name: "Cyberpunk".to_string(),
        exe_name: "cyberpunk2077.exe".to_string(),
        enabled: true,
        performance_mode: PerformanceMode::Performance,
        fan_mode: Some(FanMode::CustomCurve),
        curve_preset: Some(FanCurvePreset::Aggressive),
        refresh_hz: Some(165),
        cpu_boost_mode: Some(CpuBoostMode::Aggressive),
    });

    let mut mock = MockHardwareState::default();
    mock.telemetry_snap.ac_connected = Some(false);
    let rig = MockRig::new(mock);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Transition to DC triggers AC/DC auto-profile (Quiet + Auto + 60Hz)
    engine.poll_telemetry_step(1.0, true, false, false);
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(g.perf_mode, PerformanceMode::Quiet);
        assert_eq!(g.fan_mode, FanMode::Auto);
        assert_eq!(g.display_mode.current_hz, 60);
        assert_eq!(state.lock().unwrap().auto_applied_revision, 1);
    }

    // Launch matching app -> activates app profile overrides
    rig.inner
        .lock()
        .unwrap()
        .running_exes_lower
        .insert("cyberpunk2077.exe".to_string());
    engine.poll_app_profiles_step();
    {
        let g = rig.inner.lock().unwrap();
        let st = state.lock().unwrap();
        assert_eq!(st.active_app_profile.as_deref(), Some("Cyberpunk"));
        assert_eq!(g.perf_mode, PerformanceMode::Performance);
        assert_eq!(g.fan_mode, FanMode::CustomCurve);
        assert_eq!(g.display_mode.current_hz, 165);
        assert_eq!(g.cpu_boost, CpuBoostMode::Aggressive);
    }

    // App closes -> first miss debounces, second miss restores DC baseline
    rig.inner.lock().unwrap().running_exes_lower.clear();
    engine.poll_app_profiles_step();
    assert_eq!(
        state.lock().unwrap().active_app_profile.as_deref(),
        Some("Cyberpunk")
    );

    engine.poll_app_profiles_step();
    {
        let g = rig.inner.lock().unwrap();
        let st = state.lock().unwrap();
        assert!(st.active_app_profile.is_none());
        assert_eq!(g.perf_mode, PerformanceMode::Quiet);
        assert_eq!(g.fan_mode, FanMode::Auto);
        assert_eq!(g.display_mode.current_hz, 60);
    }
}

#[test]
fn integration_battery_care_threshold_toast_and_off_state_safety_order() {
    let dir = TempDirGuard::create("battery_offstate");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::Manual;
    cfg.battery.enabled = true;
    cfg.battery.mode = BatteryChargeMode::Inhibit;
    cfg.battery.stop_threshold_pct = 80;
    cfg.battery.start_threshold_pct = 75;
    cfg.battery.hold_when_shutdown = true;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, _state) = make_test_engine(&rig, cfg.clone(), "8C99", true, None, dir.path());

    // First poll above stop threshold (82%) engages Inhibit & emits limit toast once
    assert!(engine.poll_battery_step());
    assert!(engine.poll_battery_step());
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(g.battery_mode_writes, vec![BatteryChargeMode::Inhibit]);
        assert_eq!(g.toasts.len(), 1);
        assert_eq!(g.toasts[0].2, WorkerToastSeverity::Info);
    }

    // SystemSuspending must flush Fan Auto strictly before Battery Hold and release ack cleanly
    rig.inner.lock().unwrap().event_log.clear();
    let visible = Arc::new(AtomicBool::new(true));
    let worker = spawn_test_worker(engine, visible);
    let (ack_tx, ack_rx) = mpsc::channel();
    worker.send(WorkerCommand::SystemSuspending(ack_tx));
    ack_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("suspend ack");
    {
        let g = rig.inner.lock().unwrap();
        let fan_idx = g
            .event_log
            .iter()
            .position(|e| e == "fan:Auto")
            .expect("fan:Auto logged");
        let bat_idx = g
            .event_log
            .iter()
            .position(|e| e == "battery:Hold")
            .expect("battery:Hold logged");
        assert!(fan_idx < bat_idx);
    }
    worker.shutdown();

    // Clean Shutdown with hold_when_shutdown=false restores Auto fan before Auto battery
    cfg.battery.hold_when_shutdown = false;
    let rig2 = MockRig::new(MockHardwareState::default());
    let (engine2, _st2) = make_test_engine(&rig2, cfg, "8C99", true, None, dir.path());
    let worker2 = spawn_test_worker(engine2, Arc::new(AtomicBool::new(true)));
    worker2.shutdown();
    let g2 = rig2.inner.lock().unwrap();
    let fan_idx = g2
        .event_log
        .iter()
        .position(|e| e == "fan:Auto")
        .expect("fan:Auto logged");
    let bat_idx = g2
        .event_log
        .iter()
        .position(|e| e == "battery:Auto")
        .expect("battery:Auto logged");
    assert!(fan_idx < bat_idx);
}

#[test]
fn integration_telemetry_csv_export_and_battery_health_history_logging() {
    let dir = TempDirGuard::create("csv_bat_hist");
    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) =
        make_test_engine(&rig, AppConfig::default(), "8C99", true, None, dir.path());

    engine.poll_telemetry_step(1.0, true, false, false);
    rig.inner.lock().unwrap().telemetry_snap.cpu_temp_c = Some(58.0);
    engine.poll_telemetry_step(2.0, true, false, false);

    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));
    let csv_path = dir.path().join("telemetry.csv");

    engine.handle_command(
        WorkerCommand::ExportTelemetryCsv(csv_path.clone()),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(WorkerCommand::RecordBatteryHealthNow, &tx, &None, &visible);

    let csv_text = fs::read_to_string(&csv_path).expect("csv saved");
    assert_eq!(csv_text.lines().count(), 3);
    let st = state.lock().unwrap();
    assert_eq!(st.last_csv_export_path.as_ref(), Some(&csv_path));
    assert_eq!(st.battery_health_history.len(), 1);
    assert!(dir.path().join("battery_history.json").is_file());
}

#[test]
fn integration_service_cleared_travel_charge_syncs_and_stays_cleared() {
    let dir = TempDirGuard::create("svc_travel_sync");
    let mut cfg = AppConfig::default();
    cfg.battery.enabled = true;
    cfg.battery.mode = BatteryChargeMode::Inhibit;
    cfg.battery.enable_travel_charge(Utc::now().timestamp());

    // Simulate background service having completed 1x travel charge and persisted cleared flag
    let mut cleared_svc_bat = cfg.battery.clone();
    cleared_svc_bat.clear_travel_charge();
    let mock = MockHardwareState {
        battery_service_running: true,
        battery_service_cfg: Some(cleared_svc_bat),
        ..Default::default()
    };

    let rig = MockRig::new(mock);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    assert!(engine.poll_battery_step());
    assert!(!engine.cfg.battery.one_time_full_charge);
    assert!(engine.cfg.battery.travel_charge_until_utc.is_none());

    let st = state.lock().unwrap();
    assert_eq!(st.synced_config_rev, 1);
    let synced = st.synced_config.as_ref().expect("synced config published");
    assert!(!synced.battery.one_time_full_charge);
    assert!(synced.battery.travel_charge_until_utc.is_none());
}

#[test]
fn integration_apply_battery_now_never_skips_when_firmware_mode_unknown() {
    let dir = TempDirGuard::create("bat_unknown_mode");
    let mut cfg = AppConfig::default();
    cfg.battery.enabled = true;
    cfg.battery.mode = BatteryChargeMode::Inhibit;
    cfg.battery.stop_threshold_pct = 80;
    cfg.battery.start_threshold_pct = 75;

    let mut mock = MockHardwareState::default();
    mock.battery_status.charge_percent = 85;
    mock.battery_status.ac_connected = true;
    mock.battery_status.current_mode = BatteryChargeMode::Unknown;

    let rig = MockRig::new(mock);
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    engine.last_applied_bat_mode = Some(BatteryChargeMode::Inhibit);

    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));
    assert!(!engine.handle_command(WorkerCommand::ApplyBatteryNow, &tx, &None, &visible));

    let g = rig.inner.lock().unwrap();
    assert_eq!(g.battery_mode_writes, vec![BatteryChargeMode::Inhibit]);
}

#[test]
fn integration_restore_default_power_limits_reapplies_profile_and_keeps_other_channel() {
    let dir = TempDirGuard::create("power_limit_reset");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.performance_mode = PerformanceMode::Performance;
    cfg.tuning.pl1_watts = Some(55);
    cfg.tuning.pl2_watts = Some(115);

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // Clear only PL1 while keeping PL2 -> must re-apply active profile first, then apply (None, Some(95))
    engine.handle_command(
        WorkerCommand::RestoreDefaultPowerLimits {
            keep_pl1: None,
            keep_pl2: Some(95),
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(engine.cfg.tuning.pl1_watts, None);
    assert_eq!(engine.cfg.tuning.pl2_watts, Some(95));
    assert_eq!(engine.last_committed_power_limits, (None, Some(95)));
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(
            g.event_log,
            vec![
                "perf:Performance".to_string(),
                "win_power:BestPerformance".to_string(),
                "limits:None:Some(95)".to_string(),
            ]
        );
    }

    // Clear all power limits -> re-applies active profile ONLY without calling set_power_limits
    rig.inner.lock().unwrap().event_log.clear();
    rig.inner.lock().unwrap().power_limits_writes.clear();
    engine.handle_command(
        WorkerCommand::RestoreDefaultPowerLimits {
            keep_pl1: None,
            keep_pl2: None,
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(engine.cfg.tuning.pl1_watts, None);
    assert_eq!(engine.cfg.tuning.pl2_watts, None);
    assert_eq!(engine.last_committed_power_limits, (None, None));
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(
            g.event_log,
            vec![
                "perf:Performance".to_string(),
                "win_power:BestPerformance".to_string(),
            ]
        );
        assert!(g.power_limits_writes.is_empty());
    }
}

#[test]
fn integration_thermal_guard_release_resolves_custom_curve_target() {
    let dir = TempDirGuard::create("guard_release_curve");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.gpu_fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.manual_speed_pct = 12;
    cfg.thermal_fan.custom_curve = FanCurvePreset::Aggressive.to_curve();
    cfg.thermal_fan.guard_cpu_temp_c = 85;
    cfg.thermal_fan.guard_sustain_secs = 2;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Sustain overheating (>= 85C) so Thermal Guard engages emergency Max Fan
    for t in [1.0, 2.5, 4.0] {
        let mut g = rig.inner.lock().unwrap();
        g.telemetry_snap.cpu_temp_c = Some(92.0);
        g.telemetry_snap.fan_rpms = vec![1400, 1400];
        drop(g);
        engine.poll_telemetry_step(t, true, true, false);
    }
    assert!(state.lock().unwrap().thermal_guard_active);

    // Cool down well below release threshold (with cool ambient <60C? Use 62C so curve speed != manual 12%)
    {
        let mut g = rig.inner.lock().unwrap();
        g.telemetry_snap.cpu_temp_c = Some(62.0);
        g.telemetry_snap.gpu_temp_c = Some(55.0);
        g.telemetry_snap.chassis_temp_c = Some(40.0);
        g.telemetry_snap.fan_rpms = vec![5000, 5000];
        g.fan_writes.clear();
    }
    engine.poll_telemetry_step(15.0, true, true, false);
    engine.poll_telemetry_step(25.0, true, true, false);

    assert!(!state.lock().unwrap().thermal_guard_active);
    let expected_curve_pct = FanCurvePreset::Aggressive.to_curve().interpolate(62.0);
    assert_ne!(expected_curve_pct, 12);
    // Initial release write starts bumplessly from live ~5000 RPM (96% -> 93%) rather than jumping to 12% or 0%
    let writes = rig.inner.lock().unwrap().fan_writes.clone();
    assert!(writes
        .iter()
        .any(|&(mode, pct, _)| mode == FanMode::CustomCurve
            && pct.is_some_and(|p| p > expected_curve_pct)));
    // Subsequent curve steps converge down smoothly to the target for 62C
    for i in 1..=20 {
        engine.poll_telemetry_step(25.0 + (i as f64) * 2.0, true, false, true);
    }
    let last_pct = rig
        .inner
        .lock()
        .unwrap()
        .fan_writes
        .last()
        .and_then(|w| w.1);
    assert_eq!(last_pct, Some(expected_curve_pct));
}

#[test]
fn integration_first_time_power_limits_recorded_and_undoable_to_defaults() {
    let dir = TempDirGuard::create("first_power_limit_undo");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.performance_mode = PerformanceMode::Balanced;
    cfg.tuning.pl1_watts = None;
    cfg.tuning.pl2_watts = None;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    engine.handle_command(
        WorkerCommand::SetPowerLimits {
            pl1: Some(45),
            pl2: Some(90),
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(engine.change_history.entries_vec().len(), 1);
    assert_eq!(engine.last_committed_power_limits, (Some(45), Some(90)));

    rig.inner.lock().unwrap().event_log.clear();
    rig.inner.lock().unwrap().power_limits_writes.clear();

    engine.handle_command(WorkerCommand::UndoLastChange, &tx, &None, &visible);
    assert!(engine.change_history.entries_vec().is_empty());
    assert!(state.lock().unwrap().change_history.is_empty());
    assert_eq!(engine.cfg.tuning.pl1_watts, None);
    assert_eq!(engine.cfg.tuning.pl2_watts, None);
    assert_eq!(engine.last_committed_power_limits, (None, None));
    assert_eq!(
        rig.inner.lock().unwrap().event_log,
        vec![
            "perf:Balanced".to_string(),
            "win_power:Balanced".to_string()
        ]
    );
}

#[test]
fn integration_blocked_and_failed_undo_preserve_config_and_history() {
    let dir = TempDirGuard::create("blocked_failed_undo");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::Max;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Max;
    cfg.thermal_fan.manual_speed_pct = 50;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // Change FanMode: Max -> Manual (65%) so undo wants to revert to Max
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(65),
            gpu_manual_speed_pct: Some(45),
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(engine.change_history.entries_vec().len(), 1);
    let sync_before = state.lock().unwrap().synced_config_rev;

    // 1. Hardware failure while reverting to Max -> cfg & history stay unchanged
    rig.inner.lock().unwrap().fail_max_fan = true;
    engine.handle_command(WorkerCommand::UndoLastChange, &tx, &None, &visible);
    assert_eq!(engine.cfg.thermal_fan.fan_mode, FanMode::Manual);
    assert_eq!(engine.cfg.thermal_fan.manual_speed_pct, 65);
    assert_eq!(engine.change_history.entries_vec().len(), 1);
    assert_eq!(state.lock().unwrap().change_history.len(), 1);
    assert_eq!(state.lock().unwrap().synced_config_rev, sync_before);

    // 2. Guard block (Thermal Guard active) -> cfg & history stay unchanged even without backend error
    rig.inner.lock().unwrap().fail_max_fan = false;
    for t in [1.0, 12.0] {
        let mut g = rig.inner.lock().unwrap();
        g.telemetry_snap.cpu_temp_c = Some(92.0);
        g.telemetry_snap.fan_rpms = vec![1400, 1400];
        drop(g);
        engine.poll_telemetry_step(t, true, true, false);
    }
    assert!(engine.thermal_guard.is_active());

    engine.handle_command(WorkerCommand::UndoLastChange, &tx, &None, &visible);
    assert_eq!(engine.cfg.thermal_fan.fan_mode, FanMode::Manual);
    assert_eq!(engine.cfg.thermal_fan.manual_speed_pct, 65);
    assert_eq!(engine.change_history.entries_vec().len(), 1);
    assert_eq!(state.lock().unwrap().change_history.len(), 1);
    assert_eq!(state.lock().unwrap().synced_config_rev, sync_before);
}

#[test]
fn integration_independent_cpu_and_gpu_fans_manual_and_curves() {
    let dir = TempDirGuard::create("dual_fans");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.link_cpu_gpu_fans = false;
    cfg.thermal_fan.custom_curve = FanCurvePreset::Quiet.to_curve();
    cfg.thermal_fan.gpu_custom_curve = FanCurvePreset::Aggressive.to_curve();

    let mut mock = MockHardwareState::default();
    mock.telemetry_snap.cpu_temp_c = Some(48.0);
    mock.telemetry_snap.gpu_temp_c = Some(72.0);
    mock.telemetry_snap.chassis_temp_c = Some(39.0);
    let rig = MockRig::new(mock);
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // 1. Independent manual speeds write distinct CPU & GPU percentages
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(40),
            gpu_manual_speed_pct: Some(75),
        },
        &tx,
        &None,
        &visible,
    );
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(
            g.dual_fan_writes.last().copied(),
            Some((FanMode::Manual, Some(40), Some(75), false))
        );
    }

    // Populate initial telemetry snapshot in SharedState (like startup phase 1),
    // then switch to CustomCurve -> evaluates CPU curve on 48C Quiet & GPU curve on 72C Aggressive
    engine.poll_telemetry_step(1.0, true, false, false);
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::CustomCurve,
            gpu_mode: Some(FanMode::CustomCurve),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    let expected_cpu = FanCurvePreset::Quiet.to_curve().interpolate(48.0);
    let expected_gpu = FanCurvePreset::Aggressive.to_curve().interpolate(72.0);
    assert_ne!(expected_cpu, expected_gpu);
    {
        // Bumpless transfer ramps from prior Manual (40%, 75%) rather than snapping instantaneously
        let g = rig.inner.lock().unwrap();
        assert_eq!(
            g.dual_fan_writes.last().copied(),
            Some((FanMode::CustomCurve, Some(37), Some(82), false))
        );
    }
    for i in 1..=8 {
        engine.poll_telemetry_step(1.0 + (i as f64) * 2.0, true, false, true);
    }
    assert_eq!(engine.cpu_curve_smoother.current_speed_pct(), expected_cpu);
    assert_eq!(engine.gpu_curve_smoother.current_speed_pct(), expected_gpu);
    {
        let g = rig.inner.lock().unwrap();
        let last = g.dual_fan_writes.last().copied().unwrap();
        assert_eq!(last.0, FanMode::CustomCurve);
        // With GPU at 72C (allow_zero_rpm=false), <=34% maps identically to MIN_SAFE_FAN_LEVEL (18)
        assert_eq!(
            omvix_core::thermal::smart_manual_wmi_level(last.1.unwrap(), 52, last.3),
            omvix_core::thermal::smart_manual_wmi_level(expected_cpu, 52, last.3)
        );
        assert_eq!(last.2, Some(expected_gpu));
    }

    // 3. When GPU enters sleep & temps drop, telemetry curve poll ramps GPU speed down smoothly
    {
        let mut g = rig.inner.lock().unwrap();
        g.telemetry_snap.gpu_sleeping = true;
        g.telemetry_snap.gpu_temp_c = None;
        g.telemetry_snap.chassis_temp_c = Some(36.0);
    }
    for i in 1..=25 {
        engine.poll_telemetry_step(18.0 + (i as f64) * 2.0, true, false, true);
    }
    let expected_gpu_sleep = FanCurvePreset::Aggressive.to_curve().interpolate(36.0);
    let gpu_final = engine.gpu_curve_smoother.current_speed_pct();
    assert!(
        gpu_final <= expected_gpu_sleep + 2,
        "GPU should ramp down smoothly from 86% toward {expected_gpu_sleep}%, got {gpu_final}%"
    );
    let last = rig
        .inner
        .lock()
        .unwrap()
        .dual_fan_writes
        .last()
        .copied()
        .unwrap();
    assert_eq!(last.0, FanMode::CustomCurve);
    assert_eq!(
        omvix_core::thermal::smart_manual_wmi_level(last.1.unwrap(), 52, last.3),
        omvix_core::thermal::smart_manual_wmi_level(expected_cpu, 52, last.3)
    );
    assert!(last.2.is_some_and(|p| p <= expected_gpu_sleep + 2));
}

#[test]
fn integration_independent_cpu_and_gpu_fan_modes_mixed_and_auto() {
    let dir = TempDirGuard::create("mixed_fan_modes");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.link_cpu_gpu_fans = false;
    cfg.thermal_fan.custom_curve = FanCurvePreset::Quiet.to_curve();

    let mut mock = MockHardwareState::default();
    mock.telemetry_snap.cpu_temp_c = Some(46.0);
    mock.telemetry_snap.gpu_temp_c = Some(60.0);
    mock.telemetry_snap.chassis_temp_c = Some(38.0);
    let rig = MockRig::new(mock);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // Populate telemetry first
    engine.poll_telemetry_step(1.0, true, false, false);

    // 1. CPU = Auto, GPU = Manual 75% -> dual write uses smart auto curve for CPU and 75% for GPU
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Auto,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: None,
            gpu_manual_speed_pct: Some(75),
        },
        &tx,
        &None,
        &visible,
    );
    let expected_auto_cpu = FanCurve::preset_ogh_like().interpolate(46.0);
    assert_ne!(expected_auto_cpu, 75);
    {
        let st = state.lock().unwrap();
        assert_eq!(st.effective_fan_mode, FanMode::Auto);
        assert_eq!(st.effective_gpu_fan_mode, FanMode::Manual);
    }
    // Bumpless seed from live 2200/5200 RPM (42%) ramps smoothly toward expected_auto_cpu while GPU=75
    assert_eq!(
        rig.inner.lock().unwrap().dual_fan_writes.last().copied(),
        Some((FanMode::CustomCurve, Some(39), Some(75), false))
    );
    for i in 1..=8 {
        engine.poll_telemetry_step(1.0 + (i as f64) * 2.0, true, false, true);
    }
    assert_eq!(
        engine.cpu_curve_smoother.current_speed_pct(),
        expected_auto_cpu
    );
    {
        let g = rig.inner.lock().unwrap();
        let last = g.dual_fan_writes.last().copied().unwrap();
        assert_eq!(last.0, FanMode::CustomCurve);
        assert_eq!(
            omvix_core::thermal::smart_manual_wmi_level(last.1.unwrap(), 52, last.3),
            omvix_core::thermal::smart_manual_wmi_level(expected_auto_cpu, 52, last.3)
        );
        assert_eq!(last.2, Some(75));
    }

    // 2. CPU = CustomCurve, GPU = Max -> CPU from curve, GPU = 100%
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::CustomCurve,
            gpu_mode: Some(FanMode::Max),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    let expected_curve_cpu = FanCurvePreset::Quiet.to_curve().interpolate(46.0);
    for i in 1..=3 {
        engine.poll_telemetry_step(17.0 + (i as f64) * 2.0, true, false, true);
    }
    assert_eq!(
        engine.cpu_curve_smoother.current_speed_pct(),
        expected_curve_cpu
    );
    let last2 = rig
        .inner
        .lock()
        .unwrap()
        .dual_fan_writes
        .last()
        .copied()
        .unwrap();
    assert_eq!(last2.0, FanMode::CustomCurve);
    assert_eq!(
        omvix_core::thermal::smart_manual_wmi_level(last2.1.unwrap(), 52, last2.3),
        omvix_core::thermal::smart_manual_wmi_level(expected_curve_cpu, 52, last2.3)
    );
    assert_eq!(last2.2, Some(100));

    // 3. Reverting both to Auto restores native BIOS Auto (None, None)
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Auto,
            gpu_mode: Some(FanMode::Auto),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(
        rig.inner.lock().unwrap().dual_fan_writes.last().copied(),
        Some((FanMode::Auto, None, None, false))
    );
}

#[test]
fn integration_set_fan_mode_blocked_while_thermal_guard_active() {
    let dir = TempDirGuard::create("fan_blocked_guard");
    let hot_state = MockHardwareState {
        telemetry_snap: TelemetrySnapshot {
            cpu_temp_c: Some(96.0),
            gpu_temp_c: Some(72.0),
            chassis_temp_c: Some(41.0),
            fan_rpms: vec![2400, 2400],
            fan_max_rpms: vec![5200, 5200],
            ac_connected: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.guard_allow_auto_override = false;
    let rig = MockRig::new(hot_state);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    for t in [0.0, 4.0, 8.0, 10.5] {
        engine.poll_telemetry_step(t, true, true, false);
    }
    assert!(state.lock().unwrap().thermal_guard_active);
    let writes_before = rig.inner.lock().unwrap().dual_fan_writes.len();

    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // Manual is blocked while guard is active
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(45),
            gpu_manual_speed_pct: Some(45),
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(
        rig.inner.lock().unwrap().dual_fan_writes.len(),
        writes_before
    );
    assert!(state.lock().unwrap().thermal_guard_active);

    // Auto is blocked too when guard_allow_auto_override == false
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Auto,
            gpu_mode: Some(FanMode::Auto),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(
        rig.inner.lock().unwrap().dual_fan_writes.len(),
        writes_before
    );
    assert!(state.lock().unwrap().thermal_guard_active);

    // Enabling guard_allow_auto_override allows switching back to BIOS Auto immediately
    engine.cfg.thermal_fan.guard_allow_auto_override = true;
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Auto,
            gpu_mode: Some(FanMode::Auto),
            manual_speed_pct: None,
            gpu_manual_speed_pct: None,
        },
        &tx,
        &None,
        &visible,
    );
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::Auto);
    assert!(!state.lock().unwrap().thermal_guard_active);
}

#[test]
fn integration_disabling_thermal_guard_releases_active_emergency_max() {
    let dir = TempDirGuard::create("disable_guard_release");
    let hot_state = MockHardwareState {
        telemetry_snap: TelemetrySnapshot {
            cpu_temp_c: Some(96.0),
            gpu_temp_c: Some(72.0),
            chassis_temp_c: Some(41.0),
            fan_rpms: vec![2400, 2400],
            fan_max_rpms: vec![5200, 5200],
            ac_connected: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.gpu_fan_mode = FanMode::CustomCurve;
    let rig = MockRig::new(hot_state);
    let (mut engine, state) = make_test_engine(&rig, cfg.clone(), "8C99", true, None, dir.path());

    for t in [0.0, 4.0, 8.0, 10.5] {
        engine.poll_telemetry_step(t, true, true, false);
    }
    assert!(state.lock().unwrap().thermal_guard_active);
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::Max);

    cfg.thermal_fan.guard_enabled = false;
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));
    engine.handle_command(
        WorkerCommand::UpdateConfig(Box::new(cfg)),
        &tx,
        &None,
        &visible,
    );

    assert!(!state.lock().unwrap().thermal_guard_active);
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::CustomCurve);
}

#[test]
fn integration_coalesce_merges_partial_fan_mode_commands() {
    let cmds = vec![
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: None,
            manual_speed_pct: Some(65),
            gpu_manual_speed_pct: None,
        },
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::CustomCurve),
            manual_speed_pct: None,
            gpu_manual_speed_pct: Some(50),
        },
    ];
    let coalesced = coalesce_worker_commands(cmds);
    assert_eq!(coalesced.len(), 1);
    assert!(matches!(
        coalesced[0],
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::CustomCurve),
            manual_speed_pct: Some(65),
            gpu_manual_speed_pct: Some(50),
        }
    ));
}

#[test]
fn integration_app_profile_rule_switch_restores_none_fields_and_gpu_baseline() {
    let dir = TempDirGuard::create("app_profile_switch_none");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.performance_mode = PerformanceMode::Balanced;
    cfg.thermal_fan.fan_mode = FanMode::Auto;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Manual;
    cfg.thermal_fan.gpu_manual_speed_pct = 62;
    cfg.app_profiles.enabled = true;
    cfg.app_profiles.rules = vec![
        AppProfileRule {
            id: "r1".into(),
            name: "Heavy Game".into(),
            exe_name: "heavy.exe".into(),
            enabled: true,
            performance_mode: PerformanceMode::Performance,
            fan_mode: Some(FanMode::Max),
            curve_preset: None,
            refresh_hz: Some(60),
            cpu_boost_mode: Some(CpuBoostMode::Disabled),
        },
        AppProfileRule {
            id: "r2".into(),
            name: "Light App".into(),
            exe_name: "light.exe".into(),
            enabled: true,
            performance_mode: PerformanceMode::Quiet,
            fan_mode: None,
            curve_preset: None,
            refresh_hz: None,
            cpu_boost_mode: None,
        },
    ];

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    {
        let mut st = state.lock().unwrap();
        st.cpu_boost = Some(CpuBoostMode::Aggressive);
        st.display_mode = Some(DisplayModeInfo {
            width: 1920,
            height: 1080,
            current_hz: 165,
            supported_hz: vec![60, 165],
        });
    }
    engine.poll_telemetry_step(1.0, true, false, false);
    let expected_auto_cpu = FanCurve::preset_ogh_like().interpolate(52.0);

    // Enter Rule 1
    rig.inner.lock().unwrap().running_exes_lower = ["heavy.exe".to_string()].into_iter().collect();
    engine.poll_app_profiles_step();
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(g.perf_mode, PerformanceMode::Performance);
        assert_eq!(g.fan_mode, FanMode::Max);
        assert_eq!(g.cpu_boost, CpuBoostMode::Disabled);
        assert_eq!(g.display_mode.current_hz, 60);
    }

    // Switch directly to Rule 2 (None for fan/hz/boost) -> must restore baseline instead of leaking Rule 1
    rig.inner.lock().unwrap().running_exes_lower = ["light.exe".to_string()].into_iter().collect();
    engine.poll_app_profiles_step();
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(g.perf_mode, PerformanceMode::Quiet);
        assert_eq!(g.cpu_boost, CpuBoostMode::Aggressive);
        assert_eq!(g.display_mode.current_hz, 165);
        // Immediate restore preserves GPU Manual 62% and steps CPU bumplessly down from 100% (97%)
        assert_eq!(
            g.dual_fan_writes.last().copied(),
            Some((FanMode::CustomCurve, Some(97), Some(62), true))
        );
    }
    for i in 1..=25 {
        engine.poll_telemetry_step(1.0 + (i as f64) * 2.0, true, false, true);
    }
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(
            g.dual_fan_writes.last().copied(),
            Some((
                FanMode::CustomCurve,
                Some(expected_auto_cpu),
                Some(62),
                true
            ))
        );
    }
    {
        let st = state.lock().unwrap();
        assert_eq!(st.effective_fan_mode, FanMode::Auto);
        assert_eq!(st.effective_gpu_fan_mode, FanMode::Manual);
    }
}

#[test]
fn integration_external_keyboard_off_syncs_state_and_survives_resume() {
    let dir = TempDirGuard::create("ext_kbd_resume");
    let rig = MockRig::new(MockHardwareState::default());
    let cfg = AppConfig::default();
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // External Fn+F4 turn-off: hardware reports OFF
    {
        let mut g = rig.inner.lock().unwrap();
        g.kbd_backlight = Some(KeyboardBacklightState {
            enabled: false,
            zones: Vec::new(),
        });
    }
    engine.handle_command(
        WorkerCommand::PollExternalHardwareState,
        &tx,
        &None,
        &visible,
    );
    assert!(!engine.cfg.lighting.enabled);
    {
        let st = state.lock().unwrap();
        assert_eq!(st.synced_config_rev, 1);
        assert!(!st.synced_config.as_ref().unwrap().lighting.enabled);
    }

    // Resuming from sleep must NOT re-enable keyboard light that user turned off externally
    engine.handle_command(WorkerCommand::SystemResumed, &tx, &None, &visible);
    assert!(rig.inner.lock().unwrap().lighting_writes.is_empty());

    // External Fn key turns keyboard back ON with updated RGB color
    let ext_color = RgbColor {
        r: 255,
        g: 40,
        b: 20,
    };
    {
        let mut g = rig.inner.lock().unwrap();
        g.kbd_backlight = Some(KeyboardBacklightState {
            enabled: true,
            zones: vec![ext_color; 4],
        });
    }
    engine.handle_command(
        WorkerCommand::PollExternalHardwareState,
        &tx,
        &None,
        &visible,
    );
    assert!(engine.cfg.lighting.enabled);
    assert_eq!(engine.cfg.lighting.brightness_pct, 100);
    assert_eq!(engine.cfg.lighting.zones, [ext_color; 4]);
}

#[test]
fn integration_auto_profile_respects_external_keyboard_off_and_restores_own_dim() {
    let dir = TempDirGuard::create("ext_kbd_auto_profile");
    let rig = MockRig::new(MockHardwareState::default());
    let mut cfg = AppConfig::default();
    cfg.auto_profile.enabled = true;
    cfg.auto_profile.dim_keyboard_on_battery = true;
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // Initial AC poll establishes AC baseline without writing lighting
    engine.poll_telemetry_step(0.1, true, false, false);
    assert!(rig.inner.lock().unwrap().lighting_writes.is_empty());

    // Switch to DC -> auto-profile dims keyboard, preserving user's lighting.enabled = true preference
    rig.inner.lock().unwrap().telemetry_snap.ac_connected = Some(false);
    engine.poll_telemetry_step(1.0, true, false, false);
    assert!(!rig.inner.lock().unwrap().lighting_writes.last().unwrap().0);
    assert!(engine.keyboard_dimmed_by_auto_profile);
    assert!(!engine.sync_keyboard_backlight_from_hw(false));
    assert!(engine.cfg.lighting.enabled);

    // Return to AC -> auto-profile restores its own dim back ON
    rig.inner.lock().unwrap().telemetry_snap.ac_connected = Some(true);
    engine.poll_telemetry_step(2.0, true, false, false);
    assert!(rig.inner.lock().unwrap().lighting_writes.last().unwrap().0);
    assert!(!engine.keyboard_dimmed_by_auto_profile);

    // Now user turns off keyboard externally via Fn key
    rig.inner.lock().unwrap().lighting_writes.clear();
    rig.inner.lock().unwrap().kbd_backlight = Some(KeyboardBacklightState {
        enabled: false,
        zones: Vec::new(),
    });
    engine.handle_command(
        WorkerCommand::PollExternalHardwareState,
        &tx,
        &None,
        &visible,
    );
    assert!(!engine.cfg.lighting.enabled);

    // DC -> AC transitions must keep keyboard OFF and not override user's external OFF
    rig.inner.lock().unwrap().telemetry_snap.ac_connected = Some(false);
    engine.poll_telemetry_step(3.0, true, false, false);
    rig.inner.lock().unwrap().telemetry_snap.ac_connected = Some(true);
    engine.poll_telemetry_step(4.0, true, false, false);
    assert!(rig.inner.lock().unwrap().lighting_writes.is_empty());
    assert!(!engine.cfg.lighting.enabled);
}

#[test]
fn integration_external_display_boost_and_power_overlay_sync_on_poll() {
    let dir = TempDirGuard::create("ext_os_poll");
    let rig = MockRig::new(MockHardwareState::default());
    let cfg = AppConfig::default();
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    {
        let mut g = rig.inner.lock().unwrap();
        g.display_mode.current_hz = 60;
        g.cpu_boost = CpuBoostMode::Disabled;
        g.win_overlay = Some(WindowsPowerOverlay::BestPowerEfficiency);
    }

    assert!(engine.poll_external_hw_state_step(true));
    {
        let st = state.lock().unwrap();
        assert_eq!(st.display_mode.as_ref().map(|d| d.current_hz), Some(60));
        assert_eq!(st.cpu_boost, Some(CpuBoostMode::Disabled));
        assert_eq!(
            st.active_win_power_mode,
            Some(WindowsPowerOverlay::BestPowerEfficiency)
        );
    }
    // Second poll with identical hardware values should report no change
    assert!(!engine.poll_external_hw_state_step(true));
}

#[test]
fn integration_startup_restores_saved_settings_and_respects_safe_mode() {
    let dir = TempDirGuard::create("startup_restore");
    let rig = MockRig::new(MockHardwareState::default());
    let mut cfg = AppConfig::default();
    cfg.auto_profile.enabled = false;
    cfg.thermal_fan.performance_mode = PerformanceMode::Quiet;
    cfg.thermal_fan.fan_mode = FanMode::Manual;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Manual;
    cfg.thermal_fan.manual_speed_pct = 55;
    cfg.thermal_fan.gpu_manual_speed_pct = 62;
    cfg.tuning.cpu_boost_mode = Some(CpuBoostMode::Disabled);
    cfg.tuning.pl1_watts = Some(45);
    cfg.tuning.pl2_watts = Some(75);
    cfg.battery.enabled = true;
    cfg.battery.stop_threshold_pct = 60;
    cfg.battery.start_threshold_pct = 55;

    // 1. Normal startup applies all saved hardware settings immediately
    let (mut engine, state) = make_test_engine(&rig, cfg.clone(), "8C99", true, None, dir.path());
    engine.apply_startup_saved_settings();
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(g.perf_mode, PerformanceMode::Quiet);
        assert_eq!(
            g.dual_fan_writes.last().copied(),
            Some((FanMode::Manual, Some(55), Some(62), false))
        );
        assert_eq!(g.cpu_boost, CpuBoostMode::Disabled);
        assert_eq!(g.cpu_boost_writes, vec![CpuBoostMode::Disabled]);
        assert_eq!(g.power_limits_writes, vec![(Some(45), Some(75))]);
        assert!(!g.battery_mode_writes.is_empty());
        assert_eq!(
            g.win_overlay,
            Some(WindowsPowerOverlay::BestPowerEfficiency)
        );
    }
    assert_eq!(
        state.lock().unwrap().cpu_boost,
        Some(CpuBoostMode::Disabled)
    );

    // 2. Safe Mode blocks all startup hardware writes
    let safe_rig = MockRig::new(MockHardwareState::default());
    let (mut safe_engine, _) = make_test_engine(
        &safe_rig,
        cfg,
        "8C99",
        true,
        Some(SafeModeReason::CliFlag),
        dir.path(),
    );
    safe_engine.apply_startup_saved_settings();
    let sg = safe_rig.inner.lock().unwrap();
    assert_eq!(sg.perf_mode, PerformanceMode::Balanced);
    assert!(sg.dual_fan_writes.is_empty());
    assert!(sg.cpu_boost_writes.is_empty());
    assert!(sg.power_limits_writes.is_empty());
    assert!(sg.battery_mode_writes.is_empty());
}

#[test]
fn integration_custom_curve_smoothing_raw_guard_priority_and_wmi_deadband() {
    let dir = TempDirGuard::create("curve_smooth_guard_deadband");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.gpu_fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.custom_curve = FanCurve::preset_balanced();
    cfg.thermal_fan.gpu_custom_curve = FanCurve::preset_balanced();
    cfg.thermal_fan.guard_cpu_temp_c = 95;
    cfg.thermal_fan.guard_sustain_secs = 10;

    let mut mock = MockHardwareState::default();
    mock.telemetry_snap.cpu_temp_c = Some(55.0);
    mock.telemetry_snap.gpu_temp_c = Some(46.0);
    mock.telemetry_snap.chassis_temp_c = Some(37.0);
    mock.telemetry_snap.cpu_power_w = Some(16.0);
    mock.telemetry_snap.fan_rpms = vec![1800, 1800];
    mock.telemetry_snap.fan_max_rpms = vec![5200, 5200];

    let rig = MockRig::new(mock);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Settle baseline at 55C
    for t in [1.0, 3.0, 5.0] {
        engine.poll_telemetry_step(t, true, false, t == 3.0 || t == 5.0);
    }
    let baseline_writes = rig.inner.lock().unwrap().dual_fan_writes.len();
    let baseline_cpu = rig
        .inner
        .lock()
        .unwrap()
        .dual_fan_writes
        .last()
        .and_then(|w| w.1)
        .unwrap();

    // Calling additional curve steps at steady 55C must NOT emit redundant WMI writes (deadband)
    engine.poll_telemetry_step(7.0, true, false, true);
    engine.poll_telemetry_step(9.0, true, false, true);
    assert_eq!(
        rig.inner.lock().unwrap().dual_fan_writes.len(),
        baseline_writes
    );

    // 2-second low-watt 18W Turbo spike to 78C, then back to 55C: must not jump to 78C fan speed
    {
        let mut g = rig.inner.lock().unwrap();
        g.telemetry_snap.cpu_temp_c = Some(78.0);
        g.telemetry_snap.cpu_power_w = Some(18.0);
    }
    engine.poll_telemetry_step(10.0, true, false, false);
    engine.poll_telemetry_step(11.0, true, false, true);
    let spike_cpu = rig
        .inner
        .lock()
        .unwrap()
        .dual_fan_writes
        .last()
        .and_then(|w| w.1)
        .unwrap();
    let unsmoothed_78 = FanCurve::preset_balanced().interpolate(78.0);
    assert!(
        spike_cpu < unsmoothed_78 && spike_cpu <= baseline_cpu + 7,
        "2s Turbo spike wrote {spike_cpu}% (baseline {baseline_cpu}%, unsmoothed {unsmoothed_78}%)"
    );

    // Raw 96C still triggers ThermalSafetyGuard immediately using raw temperature regardless of EMA
    {
        let mut g = rig.inner.lock().unwrap();
        g.telemetry_snap.cpu_temp_c = Some(96.0);
        g.telemetry_snap.cpu_power_w = Some(70.0);
    }
    for t in [12.0, 16.0, 20.0, 22.5] {
        engine.poll_telemetry_step(t, true, true, false);
    }
    assert!(state.lock().unwrap().thermal_guard_active);
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::Max);
}

#[test]
fn integration_manual_override_sticks_during_active_app_profile_and_restores_on_exit() {
    let dir = TempDirGuard::create("manual_override_app_profile");
    let mock = MockHardwareState {
        running_exes_lower: ["game.exe".to_string()].into_iter().collect(),
        ..Default::default()
    };
    let rig = MockRig::new(mock);

    let mut cfg = AppConfig::default();
    cfg.app_profiles.enabled = true;
    cfg.app_profiles.rules = vec![omvix_core::app_profiles::AppProfileRule {
        id: "r_game".into(),
        name: "Game".into(),
        exe_name: "game.exe".into(),
        enabled: true,
        performance_mode: PerformanceMode::Performance,
        fan_mode: Some(FanMode::Max),
        ..Default::default()
    }];

    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    assert!(engine.poll_app_profiles_step());
    {
        let st = state.lock().unwrap();
        assert_eq!(st.active_app_profile_id.as_deref(), Some("r_game"));
        assert!(!st.active_app_profile_overridden);
        assert_eq!(st.effective_performance_mode, PerformanceMode::Performance);
        assert_eq!(st.effective_fan_mode, FanMode::Max);
    }

    // Manual override while app profile is active
    engine.handle_command(
        WorkerCommand::SetPerformanceMode(PerformanceMode::Quiet),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(60),
            gpu_manual_speed_pct: Some(60),
        },
        &tx,
        &None,
        &visible,
    );
    {
        let st = state.lock().unwrap();
        assert!(st.active_app_profile_overridden);
        assert_eq!(st.effective_performance_mode, PerformanceMode::Quiet);
        assert_eq!(st.effective_fan_mode, FanMode::Manual);
    }

    // Subsequent app profile + telemetry polls must keep manual overrides intact
    assert!(!engine.poll_app_profiles_step());
    engine.poll_telemetry_step(2.0, false, false, true);
    {
        let g = rig.inner.lock().unwrap();
        assert_eq!(g.perf_mode, PerformanceMode::Quiet);
        assert_eq!(g.fan_mode, FanMode::Manual);
    }

    // Once app exits (2 debounce misses), baseline is restored and override flag clears
    rig.inner.lock().unwrap().running_exes_lower.clear();
    assert!(!engine.poll_app_profiles_step());
    assert!(engine.poll_app_profiles_step());
    {
        let st = state.lock().unwrap();
        assert!(st.active_app_profile.is_none());
        assert!(!st.active_app_profile_overridden);
        assert_eq!(st.effective_performance_mode, PerformanceMode::Balanced);
        assert_eq!(st.effective_fan_mode, FanMode::Auto);
    }
    let g = rig.inner.lock().unwrap();
    assert_eq!(g.perf_mode, PerformanceMode::Balanced);
    assert_eq!(g.fan_mode, FanMode::Auto);
}

#[test]
fn integration_restore_fan_on_startup_false_leaves_bios_auto_and_keeps_curves() {
    let dir = TempDirGuard::create("startup_fan_restore_false");
    let rig = MockRig::new(MockHardwareState::default());

    let mut cfg = AppConfig::default();
    let custom_curve = FanCurve::preset_aggressive();
    cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Manual;
    cfg.thermal_fan.custom_curve = custom_curve.clone();
    cfg.thermal_fan.restore_fan_on_startup = false;

    let (mut engine, state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    engine.apply_startup_saved_settings();

    assert!(rig.inner.lock().unwrap().dual_fan_writes.is_empty());
    assert_eq!(engine.cfg.thermal_fan.fan_mode, FanMode::Auto);
    assert_eq!(engine.cfg.thermal_fan.gpu_fan_mode, FanMode::Auto);
    assert_eq!(engine.cfg.thermal_fan.custom_curve, custom_curve);

    let st = state.lock().unwrap();
    assert_eq!(st.effective_fan_mode, FanMode::Auto);
    assert_eq!(st.effective_gpu_fan_mode, FanMode::Auto);
    let synced = st.synced_config.as_ref().expect("synced config published");
    assert_eq!(synced.thermal_fan.fan_mode, FanMode::Auto);
    assert!(!synced.thermal_fan.restore_fan_on_startup);
}

#[test]
fn integration_failed_or_blocked_hw_writes_do_not_commit_config_and_publish_revert() {
    let dir = TempDirGuard::create("non_optimistic_safe_block");
    let rig = MockRig::new(MockHardwareState::default());
    let mut cfg = AppConfig::default();
    cfg.battery.enabled = false;
    cfg.battery.stop_threshold_pct = 80;
    cfg.lighting.enabled = true;
    cfg.lighting.brightness_pct = 75;

    let (mut engine, state) = make_test_engine(
        &rig,
        cfg,
        "8C99",
        true,
        Some(SafeModeReason::CliFlag),
        dir.path(),
    );
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    let mut blocked_bat = engine.cfg.battery.clone();
    blocked_bat.enabled = true;
    blocked_bat.stop_threshold_pct = 60;
    blocked_bat.mode = BatteryChargeMode::Inhibit;

    let mut blocked_light = engine.cfg.lighting.clone();
    blocked_light.enabled = false;
    blocked_light.brightness_pct = 10;

    engine.handle_command(
        WorkerCommand::SetPerformanceMode(PerformanceMode::Performance),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(90),
            gpu_manual_speed_pct: Some(90),
        },
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::ApplyBatteryConfig(blocked_bat),
        &tx,
        &None,
        &visible,
    );
    engine.handle_command(
        WorkerCommand::ApplyLightingConfig(blocked_light),
        &tx,
        &None,
        &visible,
    );

    assert_eq!(
        engine.cfg.thermal_fan.performance_mode,
        PerformanceMode::Balanced
    );
    assert_eq!(engine.cfg.thermal_fan.fan_mode, FanMode::Auto);
    assert!(!engine.cfg.battery.enabled);
    assert_eq!(engine.cfg.battery.stop_threshold_pct, 80);
    assert!(engine.cfg.lighting.enabled);
    assert_eq!(engine.cfg.lighting.brightness_pct, 75);

    let st = state.lock().unwrap();
    assert_eq!(st.synced_config_rev, 4);
    let synced = st.synced_config.as_ref().expect("revert config published");
    assert_eq!(
        synced.thermal_fan.performance_mode,
        PerformanceMode::Balanced
    );
    assert!(!synced.battery.enabled);
    assert!(synced.lighting.enabled);
}

#[test]
fn coalesce_worker_commands_handles_poll_external_and_config_payloads_without_oob() {
    let b1 = BatteryConfig {
        stop_threshold_pct: 60,
        ..Default::default()
    };
    let b2 = BatteryConfig {
        stop_threshold_pct: 80,
        ..Default::default()
    };

    let l1 = LightingConfig {
        brightness_pct: 20,
        ..Default::default()
    };
    let l2 = LightingConfig {
        brightness_pct: 90,
        ..Default::default()
    };

    let out = coalesce_worker_commands(vec![
        WorkerCommand::PollExternalHardwareState,
        WorkerCommand::ApplyBatteryConfig(b1),
        WorkerCommand::ApplyLightingConfig(l1),
        WorkerCommand::PollExternalHardwareState,
        WorkerCommand::ApplyBatteryConfig(b2),
        WorkerCommand::ApplyLightingConfig(l2),
    ]);
    assert_eq!(out.len(), 3);
    assert!(matches!(out[0], WorkerCommand::PollExternalHardwareState));
    assert!(matches!(
        &out[1],
        WorkerCommand::ApplyBatteryConfig(b) if b.stop_threshold_pct == 80
    ));
    assert!(matches!(
        &out[2],
        WorkerCommand::ApplyLightingConfig(l) if l.brightness_pct == 90
    ));
}

#[test]
fn integration_toggle_overlay_flips_state_and_publishes_synced_config() {
    let dir = TempDirGuard::create("toggle_overlay");
    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, state) =
        make_test_engine(&rig, AppConfig::default(), "8C99", true, None, dir.path());
    assert!(!engine.cfg.overlay.enabled);

    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(false));

    engine.handle_command(WorkerCommand::ToggleOverlay, &tx, &None, &visible);
    assert!(engine.cfg.overlay.enabled);
    {
        let st = state.lock().unwrap();
        assert_eq!(st.synced_config_rev, 1);
        assert!(st.synced_config.as_ref().unwrap().overlay.enabled);
    }

    engine.handle_command(WorkerCommand::ToggleOverlay, &tx, &None, &visible);
    assert!(!engine.cfg.overlay.enabled);
    {
        let st = state.lock().unwrap();
        assert_eq!(st.synced_config_rev, 2);
        assert!(!st.synced_config.as_ref().unwrap().overlay.enabled);
    }

    // Barrier semantics: rapid ToggleOverlay presses must not be dropped/coalesced away.
    let out = coalesce_worker_commands(vec![
        WorkerCommand::ToggleOverlay,
        WorkerCommand::ToggleOverlay,
    ]);
    assert_eq!(out.len(), 2);
    assert!(matches!(out[0], WorkerCommand::ToggleOverlay));
    assert!(matches!(out[1], WorkerCommand::ToggleOverlay));
}

#[test]
fn integration_suspend_pauses_battery_polling_so_hold_is_not_overwritten_until_resume() {
    let dir = TempDirGuard::create("suspend_hold_race");
    let mut cfg = AppConfig::default();
    cfg.battery.enabled = true;
    cfg.battery.mode = BatteryChargeMode::Inhibit;
    cfg.battery.stop_threshold_pct = 80;
    cfg.battery.start_threshold_pct = 75;
    cfg.battery.hold_when_shutdown = true;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));

    // Normal poll at default 82% applies Inhibit.
    assert!(engine.poll_battery_step());
    assert_eq!(
        rig.inner.lock().unwrap().battery_mode_writes,
        vec![BatteryChargeMode::Inhibit]
    );

    // Entering suspend applies Hold; duplicate suspend broadcast within 2s is debounced.
    let (ack1, rx1) = mpsc::channel();
    engine.handle_command(WorkerCommand::SystemSuspending(ack1), &tx, &None, &visible);
    rx1.recv_timeout(Duration::from_secs(1)).expect("ack1");
    let (ack2, rx2) = mpsc::channel();
    engine.handle_command(WorkerCommand::SystemSuspending(ack2), &tx, &None, &visible);
    rx2.recv_timeout(Duration::from_secs(1)).expect("ack2");
    assert_eq!(
        rig.inner.lock().unwrap().battery_mode_writes,
        vec![BatteryChargeMode::Inhibit, BatteryChargeMode::Hold]
    );

    // Repeated polls while Windows writes hiberfil.sys must NOT overwrite Hold back to Inhibit.
    assert!(engine.poll_battery_step());
    assert!(engine.poll_battery_step());
    assert_eq!(
        rig.inner.lock().unwrap().battery_status.current_mode,
        BatteryChargeMode::Hold
    );
    assert_eq!(
        rig.inner.lock().unwrap().battery_mode_writes,
        vec![BatteryChargeMode::Inhibit, BatteryChargeMode::Hold]
    );

    // After SystemResumed, normal battery polling resumes and re-applies Inhibit cleanly.
    engine.handle_command(WorkerCommand::SystemResumed, &tx, &None, &visible);
    assert!(engine.poll_battery_step());
    assert_eq!(
        rig.inner.lock().unwrap().battery_status.current_mode,
        BatteryChargeMode::Inhibit
    );
    assert_eq!(
        rig.inner.lock().unwrap().battery_mode_writes,
        vec![
            BatteryChargeMode::Inhibit,
            BatteryChargeMode::Hold,
            BatteryChargeMode::Inhibit
        ]
    );
}

#[test]
fn integration_keep_alive_skips_auto_mode_without_crash_guard_write_and_resets_after_fan_write() {
    let dir = TempDirGuard::create("keepalive_auto");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::Auto;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Auto;
    cfg.thermal_fan.keep_alive_enabled = true;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Auto + Auto + guard inactive -> skip without recording crash guard hardware write.
    assert!(!engine.poll_keep_alive_step());
    assert!(!engine.hw_applied_recorded);
    assert_eq!(rig.inner.lock().unwrap().keep_alive_count, 0);

    // Manual fan write marks fan_hw_write_since_keep_alive so run_worker_loop resets timer.
    let (tx, _rx) = mpsc::channel();
    let visible = Arc::new(AtomicBool::new(true));
    engine.handle_command(
        WorkerCommand::SetFanMode {
            mode: FanMode::Manual,
            gpu_mode: Some(FanMode::Manual),
            manual_speed_pct: Some(60),
            gpu_manual_speed_pct: Some(60),
        },
        &tx,
        &None,
        &visible,
    );
    assert!(engine.take_fan_hw_write_happened());
    assert!(!engine.take_fan_hw_write_happened());

    // Manual mode now allows keep-alive tick.
    assert!(engine.poll_keep_alive_step());
    assert_eq!(rig.inner.lock().unwrap().keep_alive_count, 1);
}

#[test]
fn integration_relaxed_ec_poll_toggles_based_on_visibility_overlay_fan_mode_and_temps() {
    let dir = TempDirGuard::create("relaxed_ec");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::Auto;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Auto;
    cfg.overlay.enabled = false;

    let rig = MockRig::new(MockHardwareState::default());
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Unknown initial temps stay at normal EC poll (false) until a cool reading is observed.
    engine.poll_telemetry_step(0.5, false, false, false);
    assert_eq!(rig.inner.lock().unwrap().last_relaxed_ec_poll, Some(false));

    // Hidden + overlay off + Auto + known cool temps -> relaxed EC poll enabled.
    engine.poll_telemetry_step(1.0, false, false, false);
    assert_eq!(rig.inner.lock().unwrap().last_relaxed_ec_poll, Some(true));

    // Visible -> immediate normal EC poll (false).
    engine.poll_telemetry_step(2.0, true, false, false);
    assert_eq!(rig.inner.lock().unwrap().last_relaxed_ec_poll, Some(false));

    // Hidden but hot CPU (78C >= 75C) -> normal EC poll (false).
    rig.inner.lock().unwrap().telemetry_snap.cpu_temp_c = Some(78.0);
    engine.state.lock().unwrap().telemetry.cpu_temp_c = Some(78.0);
    engine.poll_telemetry_step(3.0, false, false, false);
    assert_eq!(rig.inner.lock().unwrap().last_relaxed_ec_poll, Some(false));

    // Cool again but overlay enabled -> normal EC poll (false).
    rig.inner.lock().unwrap().telemetry_snap.cpu_temp_c = Some(50.0);
    engine.state.lock().unwrap().telemetry.cpu_temp_c = Some(50.0);
    engine.cfg.overlay.enabled = true;
    engine.poll_telemetry_step(4.0, false, false, false);
    assert_eq!(rig.inner.lock().unwrap().last_relaxed_ec_poll, Some(false));
}

#[test]
fn integration_lighting_noop_skips_wmi_write_when_hw_matches_but_updates_profile_meta() {
    let dir = TempDirGuard::create("lighting_noop");
    let mut cfg = AppConfig::default();
    cfg.lighting.enabled = true;
    cfg.lighting.brightness_pct = 80;
    cfg.lighting.zones = [RgbColor {
        r: 100,
        g: 150,
        b: 200,
    }; 4];

    let mock = MockHardwareState {
        kbd_backlight: Some(KeyboardBacklightState {
            enabled: true,
            zones: vec![
                RgbColor {
                    r: 80,
                    g: 120,
                    b: 160,
                };
                4
            ],
        }),
        ..Default::default()
    };
    let rig = MockRig::new(mock);
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Only profile metadata changes -> hardware already matches, so 0x20009 write is skipped.
    let mut candidate = engine.cfg.lighting.clone();
    candidate.active_profile_id = Some("profile-rename-only".to_string());
    engine.apply_lighting_candidate(candidate);
    assert!(rig.inner.lock().unwrap().lighting_writes.is_empty());
    assert_eq!(
        engine.cfg.lighting.active_profile_id.as_deref(),
        Some("profile-rename-only")
    );

    // Brightness change -> hardware differs, so write executes.
    let mut changed = engine.cfg.lighting.clone();
    changed.brightness_pct = 50;
    engine.apply_lighting_candidate(changed);
    assert_eq!(rig.inner.lock().unwrap().lighting_writes.len(), 1);
}

#[test]
fn integration_external_hw_poll_interval_stretches_when_hidden() {
    assert_eq!(external_hw_poll_interval(true), Duration::from_secs(3));
    assert_eq!(external_hw_poll_interval(false), Duration::from_secs(60));
}

#[test]
fn integration_gui_battery_poll_uses_verified_write_and_tracks_failure_recovery() {
    let dir = TempDirGuard::create("gui_bat_verified");
    let mut cfg = AppConfig::default();
    cfg.battery.enabled = true;
    cfg.battery.mode = BatteryChargeMode::Inhibit;
    cfg.battery.stop_threshold_pct = 80;
    cfg.battery.start_threshold_pct = 75;

    let mock = MockHardwareState {
        fail_battery_writes: true,
        ..Default::default()
    };
    let rig = MockRig::new(mock);
    let (mut engine, _state) = make_test_engine(&rig, cfg, "8C99", true, None, dir.path());

    // Failure is tracked and does not mark last_applied_bat_mode as applied.
    assert!(engine.poll_battery_step());
    assert!(engine.last_gui_bat_write_error.is_some());
    assert_eq!(engine.last_applied_bat_mode, None);

    // Recovering writes & verifies Inhibit cleanly, clearing the error state.
    rig.inner.lock().unwrap().fail_battery_writes = false;
    assert!(engine.poll_battery_step());
    assert!(engine.last_gui_bat_write_error.is_none());
    assert_eq!(
        engine.last_applied_bat_mode,
        Some(BatteryChargeMode::Inhibit)
    );
    assert_eq!(
        rig.inner.lock().unwrap().battery_status.current_mode,
        BatteryChargeMode::Inhibit
    );
}

#[test]
fn integration_sensor_loss_does_not_spam_or_write_bios_when_already_in_auto_mode() {
    let dir = TempDirGuard::create("sensor_loss_auto_noop");
    let mut cfg = AppConfig::default();
    cfg.thermal_fan.fan_mode = FanMode::Auto;
    cfg.thermal_fan.gpu_fan_mode = FanMode::Auto;

    let mut mock = MockHardwareState::default();
    mock.telemetry_snap.cpu_temp_c = None;
    mock.telemetry_snap.gpu_temp_c = None;
    mock.telemetry_snap.chassis_temp_c = None;
    let rig = MockRig::new(mock);
    let (mut engine, state) = make_test_engine(&rig, cfg, "8A3E", true, None, dir.path());

    // Already in Auto mode: missing sensors must NOT spam warnings or write BIOS 0x1A/0x27.
    for t in [0.0, 2.0, 6.0, 10.0] {
        engine.poll_telemetry_step(t, true, false, false);
    }
    assert!(!state.lock().unwrap().sensor_loss_active);
    assert!(rig.inner.lock().unwrap().dual_fan_writes.is_empty());
    assert!(rig.inner.lock().unwrap().toasts.is_empty());

    // Switching to CustomCurve engages SensorLossGuard after 6s timeout as before.
    engine.cfg.thermal_fan.fan_mode = FanMode::CustomCurve;
    engine.cfg.thermal_fan.gpu_fan_mode = FanMode::CustomCurve;
    engine.poll_telemetry_step(12.0, true, false, false);
    engine.poll_telemetry_step(19.0, true, false, false);
    assert!(state.lock().unwrap().sensor_loss_active);
    assert_eq!(rig.inner.lock().unwrap().fan_mode, FanMode::Auto);
}
