use crate::config::BatteryConfig;
use crate::error::Result;
use crate::models::BatteryChargeMode;

/// Forensic outcome of writing a `0x2B` battery charge mode with pre/post firmware readback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeWriteVerification {
    pub target: BatteryChargeMode,
    pub fw_before: BatteryChargeMode,
    pub raw_before: Option<String>,
    pub fw_after: BatteryChargeMode,
    pub raw_after: Option<String>,
    pub attempts: u8,
    pub write_ok: bool,
    pub write_error: Option<String>,
    pub verified: bool,
    pub confirmed_by_readback: bool,
}

impl ChargeWriteVerification {
    pub fn format_log_summary(&self) -> String {
        let before_raw = self.raw_before.as_deref().unwrap_or("-");
        let after_raw = self.raw_after.as_deref().unwrap_or("-");
        let mut s = format!(
            "target={:?} ok={} verified={} confirmed={} attempts={} fw_before={:?}[{}] fw_after={:?}[{}]",
            self.target,
            self.write_ok,
            self.verified,
            self.confirmed_by_readback,
            self.attempts,
            self.fw_before,
            before_raw,
            self.fw_after,
            after_raw
        );
        if let Some(ref err) = self.write_error {
            s.push_str(&format!(" err=\"{err}\""));
        }
        s
    }
}

/// Applies `target` charge mode with pre-write and post-write firmware readback verification.
/// Retries up to `max_attempts` on transient write errors or when readback reports a different
/// *known* firmware mode. When firmware readback is `Unknown` after `Ok(())`, treats the write as
/// accepted without futile retries (`verified = true`, `confirmed_by_readback = false`).
pub fn apply_charge_mode_verified<R, W, B>(
    target: BatteryChargeMode,
    max_attempts: u8,
    mut read_fw_fn: R,
    mut write_fn: W,
    mut on_before_retry: B,
) -> ChargeWriteVerification
where
    R: FnMut() -> (BatteryChargeMode, Option<String>),
    W: FnMut(BatteryChargeMode) -> Result<()>,
    B: FnMut(u8),
{
    let total_attempts = max_attempts.max(1);
    let (fw_before, raw_before) = read_fw_fn();
    let mut last_err: Option<String> = None;
    let mut write_ok = false;
    let mut fw_after = BatteryChargeMode::Unknown;
    let mut raw_after: Option<String> = None;
    let mut attempts_used = 0u8;

    for attempt in 1..=total_attempts {
        attempts_used = attempt;
        if attempt > 1 {
            on_before_retry(attempt);
        }
        match write_fn(target) {
            Ok(()) => {
                write_ok = true;
                last_err = None;
                let (after_mode, after_raw) = read_fw_fn();
                fw_after = after_mode;
                raw_after = after_raw;
                if after_mode == target {
                    return ChargeWriteVerification {
                        target,
                        fw_before,
                        raw_before,
                        fw_after,
                        raw_after,
                        attempts: attempts_used,
                        write_ok: true,
                        write_error: None,
                        verified: true,
                        confirmed_by_readback: true,
                    };
                }
                if after_mode == BatteryChargeMode::Unknown {
                    return ChargeWriteVerification {
                        target,
                        fw_before,
                        raw_before,
                        fw_after,
                        raw_after,
                        attempts: attempts_used,
                        write_ok: true,
                        write_error: None,
                        verified: true,
                        confirmed_by_readback: false,
                    };
                }
                // Known mismatch (e.g. EC remained in Inhibit after requesting Hold): retry.
            }
            Err(err) => {
                write_ok = false;
                last_err = Some(err.to_string());
            }
        }
    }

    if !write_ok {
        let (after_mode, after_raw) = read_fw_fn();
        fw_after = after_mode;
        raw_after = after_raw;
    }

    ChargeWriteVerification {
        target,
        fw_before,
        raw_before,
        fw_after,
        raw_after,
        attempts: attempts_used,
        write_ok,
        write_error: last_err,
        verified: false,
        confirmed_by_readback: false,
    }
}

/// Stateful hysteresis engine for HP battery charge limiting and one-time 100% travel mode.
#[derive(Debug, Clone, Default)]
pub struct BatteryCareEngine {
    last_applied_mode: BatteryChargeMode,
}

impl BatteryCareEngine {
    pub fn new() -> Self {
        Self {
            last_applied_mode: BatteryChargeMode::Auto,
        }
    }

    /// Evaluates the target firmware `BatteryChargeMode` given current charge percentage and AC state.
    /// Automatically clears travel charge once expired, battery reaches >=99%, or AC is unplugged.
    pub fn evaluate(
        &mut self,
        cfg: &mut BatteryConfig,
        charge_pct: u8,
        ac_connected: bool,
    ) -> BatteryChargeMode {
        self.evaluate_at(
            cfg,
            charge_pct,
            ac_connected,
            chrono::Utc::now().timestamp(),
        )
    }

    /// Deterministic version of `evaluate` using caller-supplied `now_utc` Unix seconds.
    pub fn evaluate_at(
        &mut self,
        cfg: &mut BatteryConfig,
        charge_pct: u8,
        ac_connected: bool,
        now_utc: i64,
    ) -> BatteryChargeMode {
        if !cfg.enabled {
            self.last_applied_mode = BatteryChargeMode::Auto;
            return BatteryChargeMode::Auto;
        }

        if cfg.one_time_full_charge || cfg.travel_charge_until_utc.is_some() {
            let expired = cfg
                .travel_charge_until_utc
                .is_some_and(|until| now_utc >= until);
            if expired || charge_pct >= 99 || !ac_connected {
                cfg.clear_travel_charge();
            } else {
                self.last_applied_mode = BatteryChargeMode::Auto;
                return BatteryChargeMode::Auto;
            }
        }

        let stop = cfg.stop_threshold_pct.clamp(50, 100);
        let start = cfg
            .start_threshold_pct
            .clamp(40, stop.saturating_sub(2).max(40));

        let resolve_limit_mode = || match cfg.mode {
            BatteryChargeMode::Hold => BatteryChargeMode::Hold,
            BatteryChargeMode::Inhibit | BatteryChargeMode::Auto | BatteryChargeMode::Unknown => {
                BatteryChargeMode::Inhibit
            }
        };

        let target = if charge_pct >= stop {
            resolve_limit_mode()
        } else if charge_pct <= start {
            BatteryChargeMode::Auto
        } else if self.last_applied_mode != BatteryChargeMode::Auto {
            resolve_limit_mode()
        } else {
            BatteryChargeMode::Auto
        };

        self.last_applied_mode = target;
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_always_returns_auto() {
        let mut engine = BatteryCareEngine::new();
        let mut cfg = BatteryConfig {
            enabled: false,
            ..Default::default()
        };
        assert_eq!(engine.evaluate(&mut cfg, 90, true), BatteryChargeMode::Auto);
    }

    #[test]
    fn threshold_stop_hysteresis_and_resume_work() {
        let mut engine = BatteryCareEngine::new();
        let mut cfg = BatteryConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: false,
            one_time_full_charge: false,
            ..BatteryConfig::default()
        };

        // Below start -> Auto
        assert_eq!(engine.evaluate(&mut cfg, 70, true), BatteryChargeMode::Auto);
        // Between start and stop -> preserves Auto
        assert_eq!(engine.evaluate(&mut cfg, 78, true), BatteryChargeMode::Auto);
        // At stop -> Inhibit
        assert_eq!(
            engine.evaluate(&mut cfg, 80, true),
            BatteryChargeMode::Inhibit
        );
        // Drop to 77 (still above 75) -> preserves Inhibit
        assert_eq!(
            engine.evaluate(&mut cfg, 77, true),
            BatteryChargeMode::Inhibit
        );
        // Drop to 75 -> resumes Auto
        assert_eq!(engine.evaluate(&mut cfg, 75, true), BatteryChargeMode::Auto);
    }

    #[test]
    fn hold_mode_selected_when_configured() {
        let mut engine = BatteryCareEngine::new();
        let mut cfg = BatteryConfig {
            enabled: true,
            mode: BatteryChargeMode::Hold,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: true,
            one_time_full_charge: false,
            ..BatteryConfig::default()
        };
        assert_eq!(engine.evaluate(&mut cfg, 85, true), BatteryChargeMode::Hold);
    }

    #[test]
    fn one_time_travel_charge_reverts_at_full_or_unplug() {
        let mut engine = BatteryCareEngine::new();
        let mut cfg = BatteryConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            hold_when_shutdown: false,
            one_time_full_charge: true,
            ..BatteryConfig::default()
        };

        // Even at 85%, travel mode keeps Auto until 99% or unplug
        assert_eq!(engine.evaluate(&mut cfg, 85, true), BatteryChargeMode::Auto);
        assert!(cfg.one_time_full_charge);

        // At 99%, travel mode finishes and reverts to Inhibit
        assert_eq!(
            engine.evaluate(&mut cfg, 99, true),
            BatteryChargeMode::Inhibit
        );
        assert!(!cfg.one_time_full_charge);

        // Unplugging also cancels travel mode
        cfg.enable_travel_charge(1_800_000_000);
        assert_eq!(
            engine.evaluate_at(&mut cfg, 85, false, 1_800_000_010),
            BatteryChargeMode::Inhibit
        );
        assert!(!cfg.one_time_full_charge);
        assert!(cfg.travel_charge_until_utc.is_none());
    }

    #[test]
    fn travel_charge_expires_after_deadline_and_clears_flag() {
        let mut engine = BatteryCareEngine::new();
        let mut cfg = BatteryConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            ..BatteryConfig::default()
        };
        let t0 = 1_800_000_000i64;
        cfg.enable_travel_charge(t0);
        let until = cfg.travel_charge_until_utc.unwrap();

        // Before expiry -> Auto
        assert_eq!(
            engine.evaluate_at(&mut cfg, 85, true, until - 1),
            BatteryChargeMode::Auto
        );
        assert!(cfg.one_time_full_charge);

        // At/after expiry -> clears travel mode and reverts to Inhibit
        assert_eq!(
            engine.evaluate_at(&mut cfg, 85, true, until),
            BatteryChargeMode::Inhibit
        );
        assert!(!cfg.one_time_full_charge);
        assert!(cfg.travel_charge_until_utc.is_none());
    }

    #[test]
    fn switching_inhibit_and_hold_inside_hysteresis_band_applies_immediately() {
        let mut engine = BatteryCareEngine::new();
        let mut cfg = BatteryConfig {
            enabled: true,
            mode: BatteryChargeMode::Inhibit,
            stop_threshold_pct: 80,
            start_threshold_pct: 75,
            ..BatteryConfig::default()
        };

        assert_eq!(
            engine.evaluate(&mut cfg, 82, true),
            BatteryChargeMode::Inhibit
        );
        cfg.mode = BatteryChargeMode::Hold;
        assert_eq!(engine.evaluate(&mut cfg, 78, true), BatteryChargeMode::Hold);
        cfg.mode = BatteryChargeMode::Inhibit;
        assert_eq!(
            engine.evaluate(&mut cfg, 77, true),
            BatteryChargeMode::Inhibit
        );
    }

    #[test]
    fn apply_charge_mode_verified_confirms_readback_on_first_attempt() {
        let mut reads = vec![
            (BatteryChargeMode::Inhibit, Some("04 FF 01 00".to_string())),
            (BatteryChargeMode::Hold, Some("00 03 00 00".to_string())),
        ]
        .into_iter();
        let mut retries = 0u8;
        let res = apply_charge_mode_verified(
            BatteryChargeMode::Hold,
            3,
            || reads.next().unwrap_or((BatteryChargeMode::Unknown, None)),
            |_| Ok(()),
            |_| retries += 1,
        );
        assert_eq!(res.attempts, 1);
        assert_eq!(retries, 0);
        assert!(res.write_ok);
        assert!(res.verified);
        assert!(res.confirmed_by_readback);
        assert_eq!(res.fw_before, BatteryChargeMode::Inhibit);
        assert_eq!(res.fw_after, BatteryChargeMode::Hold);
        assert!(res.format_log_summary().contains("confirmed=true"));
    }

    #[test]
    fn apply_charge_mode_verified_retries_after_transient_write_error() {
        let mut reads = vec![
            (BatteryChargeMode::Inhibit, Some("04 FF 01 00".to_string())),
            (BatteryChargeMode::Hold, Some("00 03 00 00".to_string())),
        ]
        .into_iter();
        let mut writes = 0u8;
        let mut retry_attempts = Vec::new();
        let res = apply_charge_mode_verified(
            BatteryChargeMode::Hold,
            2,
            || reads.next().unwrap_or((BatteryChargeMode::Unknown, None)),
            |_| {
                writes += 1;
                if writes == 1 {
                    Err(crate::OmvixError::WmiUnavailable("stale proxy".to_string()))
                } else {
                    Ok(())
                }
            },
            |a| retry_attempts.push(a),
        );
        assert_eq!(res.attempts, 2);
        assert_eq!(retry_attempts, vec![2]);
        assert!(res.write_ok);
        assert!(res.verified);
        assert!(res.confirmed_by_readback);
        assert!(res.write_error.is_none());
    }

    #[test]
    fn apply_charge_mode_verified_retries_on_known_readback_mismatch() {
        let mut reads = vec![
            (BatteryChargeMode::Inhibit, Some("04 FF 01 00".to_string())),
            (BatteryChargeMode::Inhibit, Some("04 FF 01 00".to_string())),
            (BatteryChargeMode::Hold, Some("00 03 00 00".to_string())),
        ]
        .into_iter();
        let mut retry_attempts = Vec::new();
        let res = apply_charge_mode_verified(
            BatteryChargeMode::Hold,
            3,
            || reads.next().unwrap_or((BatteryChargeMode::Unknown, None)),
            |_| Ok(()),
            |a| retry_attempts.push(a),
        );
        assert_eq!(res.attempts, 2);
        assert_eq!(retry_attempts, vec![2]);
        assert!(res.write_ok);
        assert!(res.verified);
        assert!(res.confirmed_by_readback);
    }

    #[test]
    fn apply_charge_mode_verified_accepts_unreadable_unknown_without_retry() {
        let mut writes = 0u8;
        let mut retries = 0u8;
        let res = apply_charge_mode_verified(
            BatteryChargeMode::Hold,
            3,
            || (BatteryChargeMode::Unknown, None),
            |_| {
                writes += 1;
                Ok(())
            },
            |_| retries += 1,
        );
        assert_eq!(writes, 1);
        assert_eq!(retries, 0);
        assert!(res.write_ok);
        assert!(res.verified);
        assert!(!res.confirmed_by_readback);
    }

    #[test]
    fn apply_charge_mode_verified_reports_exhausted_write_failure() {
        let res = apply_charge_mode_verified(
            BatteryChargeMode::Hold,
            2,
            || (BatteryChargeMode::Inhibit, Some("04 FF 01 00".to_string())),
            |_| {
                Err(crate::OmvixError::WmiUnavailable(
                    "disconnected".to_string(),
                ))
            },
            |_| {},
        );
        assert_eq!(res.attempts, 2);
        assert!(!res.write_ok);
        assert!(!res.verified);
        assert!(!res.confirmed_by_readback);
        assert!(res
            .write_error
            .as_deref()
            .is_some_and(|e| e.contains("disconnected")));
        assert!(res.format_log_summary().contains("err=\""));
    }
}
