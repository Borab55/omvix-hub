use crate::theme::{
    accent_color, card_frame, pill_button, section_title, section_toggle_button, status_badge,
    status_err, status_ok, status_warn,
};
use crate::ui::control_committed;
use crate::ui::hotkeys::{evaluate_shortcut_capture, HotkeyBindStatus, ShortcutCaptureResult};
use crate::worker::{SharedState, WorkerCommand};
use egui::{Color32, CornerRadius, RichText, Stroke, Ui};
use omvix_core::{AppConfig, FpsSource, I18n, OverlayLayout, OverlayPosition};

#[cfg(windows)]
use omvix_windows::hotkeys::parse_shortcut;

#[derive(Debug, Default, Clone)]
pub struct OverlayDraftState {
    pub capturing_shortcut: bool,
    pub capture_error: Option<String>,
}

fn position_label(i18n: &I18n, pos: OverlayPosition) -> &str {
    match pos {
        OverlayPosition::TopLeft => i18n.t("overlay.pos_top_left"),
        OverlayPosition::TopCenter => i18n.t("overlay.pos_top_center"),
        OverlayPosition::TopRight => i18n.t("overlay.pos_top_right"),
        OverlayPosition::BottomLeft => i18n.t("overlay.pos_bottom_left"),
        OverlayPosition::BottomCenter => i18n.t("overlay.pos_bottom_center"),
        OverlayPosition::BottomRight => i18n.t("overlay.pos_bottom_right"),
    }
}

fn handle_overlay_slider_commit(
    ui: &egui::Ui,
    id_salt: &str,
    resp: &egui::Response,
    cfg: &AppConfig,
    on_save: &mut dyn FnMut(),
    on_cmd: &mut dyn FnMut(WorkerCommand),
) {
    if resp.changed() {
        let ts_id = ui.make_persistent_id(id_salt).with("ov_slider_ts");
        let now = std::time::Instant::now();
        let due = ui.ctx().data_mut(|d| {
            let allow = d.get_temp::<std::time::Instant>(ts_id).is_none_or(|prev| {
                now.duration_since(prev) >= std::time::Duration::from_millis(60)
            });
            if allow {
                d.insert_temp(ts_id, now);
            }
            allow
        });
        if due {
            on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
        }
    }
    if control_committed(ui, id_salt, resp) {
        on_save();
        on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    state: &SharedState,
    i18n: &I18n,
    bind_status: &HotkeyBindStatus,
    draft: &mut OverlayDraftState,
    on_cmd: &mut dyn FnMut(WorkerCommand),
    on_save: &mut dyn FnMut(),
    on_rebind_hotkeys: &mut dyn FnMut(),
) {
    let t = &cfg.general.custom_theme.clone();
    let accent = accent_color(t);
    let ok_c = status_ok(t);
    let warn_c = status_warn(t);
    let err_c = status_err(t);

    ui.heading(i18n.t("overlay.title"));
    ui.weak(RichText::new(i18n.t("overlay.desc")).size(12.0));
    ui.add_space(6.0);

    // Master toggle + live ETW status
    card_frame(t).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if section_toggle_button(
                ui,
                i18n.t("overlay.enable"),
                &mut cfg.overlay.enabled,
                i18n.t("common.enabled"),
                t,
            )
            .changed()
            {
                on_save();
                on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
            }

            let (badge_text, badge_color) = if !cfg.overlay.enabled {
                (
                    i18n.t("overlay.status_inactive").to_string(),
                    ui.visuals().weak_text_color(),
                )
            } else {
                match state.fps.source {
                    FpsSource::EtwActive => (
                        i18n.t("overlay.status_active")
                            .replace("{fps}", &format!("{:.0}", state.fps.fps.unwrap_or(0.0))),
                        ok_c,
                    ),
                    FpsSource::RequiresAdmin => {
                        (i18n.t("overlay.status_admin").to_string(), warn_c)
                    }
                    FpsSource::Unavailable => {
                        (i18n.t("overlay.status_unavailable").to_string(), err_c)
                    }
                    FpsSource::EtwWaiting | FpsSource::Inactive => {
                        (i18n.t("overlay.status_waiting").to_string(), accent)
                    }
                }
            };
            let badge_text = if !cfg.overlay.enabled {
                std::borrow::Cow::Borrowed(i18n.t("overlay.status_inactive"))
            } else {
                std::borrow::Cow::Owned(badge_text)
            };
            status_badge(ui, &badge_text, badge_color);
        });
        ui.add_space(4.0);
        ui.weak(RichText::new(i18n.t("overlay.etw_note")).size(11.0));
    });

    ui.add_space(8.0);

    // Global Toggle Shortcut Card
    card_frame(t).show(ui, |ui| {
        section_title(ui, i18n.t("overlay.shortcut_title"), t);
        ui.horizontal_wrapped(|ui| {
            let (badge_text, badge_color) = match bind_status {
                HotkeyBindStatus::Disabled => {
                    (i18n.t("common.disabled"), ui.visuals().weak_text_color())
                }
                HotkeyBindStatus::Bound(_) => (i18n.t("hotkeys.status_active"), ok_c),
                HotkeyBindStatus::Conflict(_) => (i18n.t("hotkeys.status_conflict"), warn_c),
                HotkeyBindStatus::Invalid(_) | HotkeyBindStatus::Error(_) => {
                    (i18n.t("common.status_error"), err_c)
                }
            };
            status_badge(ui, badge_text, badge_color);
            if let HotkeyBindStatus::Bound(combo) = bind_status {
                ui.weak(combo);
            }
        });
        ui.add_space(6.0);

        let mut live_preview: Option<String> = None;
        if draft.capturing_shortcut {
            let cap_res = ui.input(|i| evaluate_shortcut_capture(&i.events, i.modifiers));
            match cap_res {
                ShortcutCaptureResult::Captured(combo) => {
                    cfg.overlay.toggle_shortcut = combo;
                    draft.capturing_shortcut = false;
                    draft.capture_error = None;
                    on_save();
                    on_rebind_hotkeys();
                }
                ShortcutCaptureResult::RejectedNeedsModifier(_) => {
                    draft.capture_error =
                        Some(i18n.t("hotkeys.modifier_required_hint").to_string());
                }
                ShortcutCaptureResult::Cancelled => {
                    draft.capturing_shortcut = false;
                    draft.capture_error = None;
                }
                ShortcutCaptureResult::Preview(prev) => {
                    live_preview = Some(prev);
                }
                ShortcutCaptureResult::None => {}
            }
        }

        ui.horizontal_wrapped(|ui| {
            let display_text = if draft.capturing_shortcut {
                live_preview
                    .as_deref()
                    .unwrap_or_else(|| i18n.t("hotkeys.recording_prompt"))
                    .to_string()
            } else if cfg.overlay.toggle_shortcut.trim().is_empty() {
                i18n.t("hotkeys.not_set").to_string()
            } else {
                cfg.overlay.toggle_shortcut.trim().to_string()
            };

            let box_fill = if draft.capturing_shortcut {
                Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    if t.dark_base { 44 } else { 28 },
                )
            } else {
                ui.visuals().extreme_bg_color
            };
            let box_stroke = if draft.capturing_shortcut {
                Stroke::new(1.4_f32, accent)
            } else {
                Stroke::new(1.0_f32, crate::theme::rgb(t.card_border))
            };
            let box_resp = egui::Frame::NONE
                .fill(box_fill)
                .stroke(box_stroke)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_min_width(180.0);
                    let mut text = RichText::new(&display_text).monospace().size(13.0);
                    if draft.capturing_shortcut {
                        text =
                            text.strong()
                                .color(if t.dark_base { Color32::WHITE } else { accent });
                    }
                    ui.label(text);
                })
                .response
                .interact(egui::Sense::click());
            if box_resp.clicked() {
                draft.capturing_shortcut = !draft.capturing_shortcut;
                draft.capture_error = None;
            }

            let record_label = if draft.capturing_shortcut {
                i18n.t("common.cancel")
            } else {
                i18n.t("hotkeys.record_btn")
            };
            if pill_button(ui, record_label, draft.capturing_shortcut, t).clicked() {
                draft.capturing_shortcut = !draft.capturing_shortcut;
                draft.capture_error = None;
            }

            if !cfg.overlay.toggle_shortcut.trim().is_empty()
                && ui.button(i18n.t("hotkeys.clear_btn")).clicked()
            {
                draft.capturing_shortcut = false;
                draft.capture_error = None;
                cfg.overlay.toggle_shortcut.clear();
                on_save();
                on_rebind_hotkeys();
            }

            #[cfg(windows)]
            if !cfg.overlay.toggle_shortcut.trim().is_empty() {
                if parse_shortcut(&cfg.overlay.toggle_shortcut).is_ok() {
                    status_badge(ui, i18n.t("common.status_ok"), ok_c);
                } else {
                    status_badge(ui, i18n.t("common.status_error"), err_c);
                }
            }
        });

        match bind_status {
            HotkeyBindStatus::Conflict(combo) => {
                ui.add_space(4.0);
                ui.colored_label(
                    warn_c,
                    RichText::new(
                        i18n.t("hotkeys.conflict_detail")
                            .replace("{shortcut}", combo),
                    )
                    .size(12.0),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.weak(i18n.t("hotkeys.conflict_alternatives"));
                    for alt in ["Ctrl+Shift+F", "Alt+F11", "Ctrl+Alt+F"] {
                        if ui.small_button(alt).clicked() {
                            draft.capturing_shortcut = false;
                            draft.capture_error = None;
                            cfg.overlay.toggle_shortcut = alt.to_string();
                            on_save();
                            on_rebind_hotkeys();
                        }
                    }
                });
            }
            HotkeyBindStatus::Invalid(msg) | HotkeyBindStatus::Error(msg) => {
                ui.add_space(4.0);
                ui.colored_label(err_c, RichText::new(msg).size(12.0));
            }
            HotkeyBindStatus::Disabled | HotkeyBindStatus::Bound(_) => {}
        }
        if let Some(ref err_msg) = draft.capture_error {
            ui.add_space(4.0);
            ui.colored_label(err_c, RichText::new(err_msg).size(12.0));
        }
        ui.add_space(4.0);
        ui.weak(RichText::new(i18n.t("hotkeys.capture_hint")).size(11.0));
    });

    ui.add_space(8.0);

    // Position & Margins Card
    card_frame(t).show(ui, |ui| {
        section_title(ui, i18n.t("overlay.position_title"), t);
        let row_top = [
            OverlayPosition::TopLeft,
            OverlayPosition::TopCenter,
            OverlayPosition::TopRight,
        ];
        let row_bot = [
            OverlayPosition::BottomLeft,
            OverlayPosition::BottomCenter,
            OverlayPosition::BottomRight,
        ];
        for row in [row_top, row_bot] {
            ui.horizontal_wrapped(|ui| {
                for pos in row {
                    if pill_button(
                        ui,
                        position_label(i18n, pos),
                        cfg.overlay.position == pos,
                        t,
                    )
                    .clicked()
                        && cfg.overlay.position != pos
                    {
                        cfg.overlay.position = pos;
                        on_save();
                        on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
                    }
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(i18n.t("overlay.margin_x"));
            let mut mx = cfg.overlay.margin_x;
            let resp_x = ui.add(egui::Slider::new(&mut mx, 0..=400).suffix(" px"));
            if resp_x.changed() {
                cfg.overlay.margin_x = mx;
            }
            handle_overlay_slider_commit(ui, "ov_margin_x", &resp_x, cfg, on_save, on_cmd);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(i18n.t("overlay.margin_y"));
            let mut my = cfg.overlay.margin_y;
            let resp_y = ui.add(egui::Slider::new(&mut my, 0..=400).suffix(" px"));
            if resp_y.changed() {
                cfg.overlay.margin_y = my;
            }
            handle_overlay_slider_commit(ui, "ov_margin_y", &resp_y, cfg, on_save, on_cmd);
        });
    });

    ui.add_space(8.0);

    // Layout, Opacity, Scale & Short Graph Window Card
    card_frame(t).show(ui, |ui| {
        section_title(ui, i18n.t("overlay.layout_title"), t);
        ui.horizontal_wrapped(|ui| {
            for (layout, key) in [
                (OverlayLayout::CompactVertical, "overlay.layout_vertical"),
                (OverlayLayout::HorizontalBar, "overlay.layout_horizontal"),
            ] {
                if pill_button(ui, i18n.t(key), cfg.overlay.layout == layout, t).clicked()
                    && cfg.overlay.layout != layout
                {
                    cfg.overlay.layout = layout;
                    on_save();
                    on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
                }
            }
        });
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(i18n.t("overlay.opacity"));
            let mut op = cfg.overlay.opacity_pct;
            let resp_op = ui.add(egui::Slider::new(&mut op, 25..=100).suffix("%"));
            if resp_op.changed() {
                cfg.overlay.opacity_pct = op;
            }
            handle_overlay_slider_commit(ui, "ov_opacity", &resp_op, cfg, on_save, on_cmd);
        });

        ui.horizontal_wrapped(|ui| {
            ui.label(i18n.t("overlay.scale"));
            let mut sc = cfg.overlay.scale_pct;
            let resp_sc = ui.add(egui::Slider::new(&mut sc, 80..=150).suffix("%"));
            if resp_sc.changed() {
                cfg.overlay.scale_pct = sc;
            }
            handle_overlay_slider_commit(ui, "ov_scale", &resp_sc, cfg, on_save, on_cmd);
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(i18n.t("overlay.graph_window"));
            for secs in [10u8, 20, 30, 45, 60] {
                if pill_button(
                    ui,
                    &format!("{secs}s"),
                    cfg.overlay.graph_window_secs == secs,
                    t,
                )
                .clicked()
                    && cfg.overlay.graph_window_secs != secs
                {
                    cfg.overlay.graph_window_secs = secs;
                    on_save();
                    on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
                }
            }
        });
    });

    ui.add_space(8.0);

    // Displayed Metrics & Per-Metric Mini Graphs
    card_frame(t).show(ui, |ui| {
        section_title(ui, i18n.t("overlay.metrics_title"), t);
        let ov = &mut cfg.overlay;
        let mut metrics_changed = false;

        egui::Grid::new("overlay_metrics_grid")
            .num_columns(3)
            .spacing([18.0, 6.0])
            .striped(true)
            .show(ui, |ui| {
                ui.strong(i18n.t("overlay.col_metric"));
                ui.strong(i18n.t("overlay.col_show"));
                ui.strong(i18n.t("overlay.col_graph"));
                ui.end_row();

                let mut row =
                    |label_key: &str, show_flag: &mut bool, graph_flag: Option<&mut bool>| {
                        ui.label(i18n.t(label_key));
                        if ui.checkbox(show_flag, "").changed() {
                            metrics_changed = true;
                        }
                        if let Some(gf) = graph_flag {
                            if ui.checkbox(gf, "").changed() {
                                metrics_changed = true;
                            }
                        } else {
                            ui.weak("—");
                        }
                        ui.end_row();
                    };

                row(
                    "overlay.metric_fps",
                    &mut ov.show_fps,
                    Some(&mut ov.graph_fps),
                );
                row(
                    "overlay.metric_frametime",
                    &mut ov.show_frametime,
                    Some(&mut ov.graph_frametime),
                );
                row(
                    "overlay.metric_cpu_temp",
                    &mut ov.show_cpu_temp,
                    Some(&mut ov.graph_cpu_temp),
                );
                row(
                    "overlay.metric_cpu_usage",
                    &mut ov.show_cpu_usage,
                    Some(&mut ov.graph_cpu_usage),
                );
                row("overlay.metric_cpu_power", &mut ov.show_cpu_power, None);
                row(
                    "overlay.metric_gpu_temp",
                    &mut ov.show_gpu_temp,
                    Some(&mut ov.graph_gpu_temp),
                );
                row(
                    "overlay.metric_gpu_usage",
                    &mut ov.show_gpu_usage,
                    Some(&mut ov.graph_gpu_usage),
                );
                row("overlay.metric_gpu_power", &mut ov.show_gpu_power, None);
                row(
                    "overlay.metric_ram",
                    &mut ov.show_ram,
                    Some(&mut ov.graph_ram),
                );
                row("overlay.metric_fans", &mut ov.show_fans, None);
                row("overlay.metric_perf_mode", &mut ov.show_perf_mode, None);
            });

        if metrics_changed {
            on_save();
            on_cmd(WorkerCommand::UpdateConfig(Box::new(cfg.clone())));
        }
    });
}
