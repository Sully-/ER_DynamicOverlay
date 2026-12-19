use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use er_game_state::{
    clear_boss_swaps, clear_checks_seed_flags, reload_boss_slot_names_if_modified,
    reload_boss_swaps_if_modified, reload_boss_table_if_modified, reload_checks_flags_if_modified,
    reload_checks_table_if_modified, resolve_checks_table_path, resolve_locale_id, GameStateReader,
};
use er_overlay_common::{
    default_base_dir, default_challenge_state_path, load_layout, parse_hotkey,
    resolve_configured_path, resolve_layout_path, ChallengeTracker, HotkeyBinding, LayoutConfig,
    OverlayConfig, OverlayKey, PbDirection,
};
use er_overlay_ui::{
    empty_view_model, render_overlay, setup_overlay_fonts, BossPanelState, ChecksPanelState,
    FrameTimingAccum, HudDragState, IconAtlas, OverlayFontMap, RealBossPanelState,
};
use hudhook::{ImguiRenderLoop, MessageFilter, RenderContext};
use imgui::{Context, Key, WindowHoveredFlags};
use tracing::{debug, info, warn};

use crate::poll_worker::{PollInputs, PollWorker};

/// Minimum gap between two accepted activations of the same hotkey.
///
/// Guards against a key that reports several presses for one physical press — traced in the field
/// to a worn key switch chattering at 29–49 ms intervals, but a keyboard macro or turbo mode does
/// the same. Every hotkey here toggles, so an even number of activations cancels itself out and
/// the key looks simply dead; the section cycle is the worst case, because with two sections a
/// double activation is an exact round trip back to where it started, leaving nothing on screen to
/// hint at what happened. The window is far below a deliberate double tap, so it costs nothing.
const HOTKEY_DEBOUNCE: Duration = Duration::from_millis(150);

/// Outcome of the last per-seed extraction, written under `logs/` even when logging is off so a
/// missing `lot_flags.toml` can be diagnosed on any machine.
const EXTRACTOR_REPORT_FILE: &str = "er_checks_extractor.log";

fn write_extractor_report(base: &Path, report: &str) {
    let dir = base.join("logs");
    let written = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(EXTRACTOR_REPORT_FILE), report));
    if let Err(e) = written {
        warn!("could not write {EXTRACTOR_REPORT_FILE}: {e}");
    }
}

/// Rejects hotkey activations that follow the previous one too closely to be a separate press.
#[derive(Debug, Default)]
struct HotkeyDebounce {
    last: Option<Instant>,
}

impl HotkeyDebounce {
    fn accept(&mut self) -> bool {
        self.accept_at(Instant::now())
    }

    fn accept_at(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < HOTKEY_DEBOUNCE)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

struct LayoutSectionState {
    active_index: usize,
    known_sections: Vec<String>,
}

pub struct OverlayApp {
    config: OverlayConfig,
    config_path: PathBuf,
    layout: Option<LayoutConfig>,
    section_state: LayoutSectionState,
    parsed_hotkey: Option<HotkeyBinding>,
    hotkey_raw: Option<String>,
    parsed_boss_hotkey: Option<HotkeyBinding>,
    boss_hotkey_raw: Option<String>,
    parsed_checks_hotkey: Option<HotkeyBinding>,
    checks_hotkey_raw: Option<String>,
    parsed_real_boss_hotkey: Option<HotkeyBinding>,
    real_boss_hotkey_raw: Option<String>,
    parsed_hide_all_hotkey: Option<HotkeyBinding>,
    hide_all_hotkey_raw: Option<String>,
    /// Last reason the section hotkey was inert, so the state is logged once per change instead of
    /// on every frame. Seeded with a placeholder so the first armed frame logs its transition too.
    section_cycle_block: Option<&'static str>,
    section_debounce: HotkeyDebounce,
    boss_debounce: HotkeyDebounce,
    checks_debounce: HotkeyDebounce,
    real_boss_debounce: HotkeyDebounce,
    hide_all_debounce: HotkeyDebounce,
    show_overlay: bool,
    show_boss_panel: bool,
    boss_panel: BossPanelState,
    show_checks_panel: bool,
    checks_panel: ChecksPanelState,
    show_real_boss_panel: bool,
    real_boss_panel: RealBossPanelState,
    last_config_reload: Instant,
    /// Last observed mtime of `er_overlay.toml` — skip parse when unchanged.
    config_mtime: Option<SystemTime>,
    /// Last observed mtime of the active layout TOML — skip parse when unchanged.
    layout_mtime: Option<SystemTime>,
    /// Last value written via `set_menu_cursor_visible` (avoid redundant game-memory writes).
    last_cursor_visible: Option<bool>,
    /// Sliding-window Present-thread phase timings (shown in the debug window).
    frame_timing: FrameTimingAccum,
    font_bytes: Vec<u8>,
    /// Atlas ids for `[style].font` + per-tile `font` overrides (invalidated on rebuild).
    font_map: OverlayFontMap,
    /// `(text_size, scale, font_specs)` the font atlas is currently baked for. When it changes
    /// (config/layout reload), the atlas is re-rasterized and re-uploaded so text stays crisp.
    applied_font_sig: Option<(f32, f32, Vec<String>)>,
    icon_atlas: IconAtlas,
    /// `(use_item_icons, icon_keys)` the atlas was last loaded for. Recomputed on
    /// config/layout reload; a change flips `icons_dirty`.
    icon_signature: (bool, Vec<String>),
    icons_dirty: bool,
    hud_drag: HudDragState,
    view_model: er_overlay_ui::OverlayViewModel,
    /// Owns the game-state reader + challenge tracker on a dedicated thread and publishes freshly
    /// built view models. Keeps all game-memory work off the render (Present) thread.
    poll: PollWorker,
    boss_table_mtime: Option<SystemTime>,
    active_boss_locale: Option<String>,
    boss_slot_names_mtime: Option<SystemTime>,
    active_boss_slot_names_locale: Option<String>,
    checks_table_mtime: Option<SystemTime>,
    active_checks_locale: Option<String>,
    checks_flags_mtime: Option<SystemTime>,
    boss_swaps_mtime: Option<SystemTime>,
    /// `(mtime, len)` of the watched regulation.bin, to detect a new seed.
    regulation_sig: Option<(SystemTime, u64)>,
    /// Whether the "regulation.bin not found" report was already written for the current path.
    regulation_missing_reported: bool,
    /// Guards against spawning the extractor while a previous run is in flight.
    extractor_running: Arc<AtomicBool>,
    /// Set once the render loop draws its first frame, to log that milestone exactly once.
    first_render_logged: bool,
    /// Last logged `(display_size, dpi_framebuffer_scale)`, to log the viewport only on change.
    last_display_metrics: Option<([f32; 2], [f32; 2])>,
}

impl OverlayApp {
    pub fn new(config: OverlayConfig, config_path: PathBuf) -> Self {
        let layout = Self::load_layout_from_config(&config);
        let hotkey_raw = config.layout_section_hotkey.clone();
        let parsed_hotkey = hotkey_raw.as_deref().and_then(parse_hotkey);
        if hotkey_raw.is_some() && parsed_hotkey.is_none() {
            warn!("Invalid layout_section_hotkey: {:?}", hotkey_raw);
        }
        let boss_hotkey_raw = config.boss_panel_hotkey.clone();
        let parsed_boss_hotkey = boss_hotkey_raw.as_deref().and_then(parse_hotkey);
        if boss_hotkey_raw.is_some() && parsed_boss_hotkey.is_none() {
            warn!("Invalid boss_panel_hotkey: {:?}", boss_hotkey_raw);
        }
        let checks_hotkey_raw = config.checks_panel_hotkey.clone();
        let parsed_checks_hotkey = checks_hotkey_raw.as_deref().and_then(parse_hotkey);
        if checks_hotkey_raw.is_some() && parsed_checks_hotkey.is_none() {
            warn!("Invalid checks_panel_hotkey: {:?}", checks_hotkey_raw);
        }
        let real_boss_hotkey_raw = config.real_boss_panel_hotkey.clone();
        let parsed_real_boss_hotkey = real_boss_hotkey_raw.as_deref().and_then(parse_hotkey);
        if real_boss_hotkey_raw.is_some() && parsed_real_boss_hotkey.is_none() {
            warn!("Invalid real_boss_panel_hotkey: {:?}", real_boss_hotkey_raw);
        }
        let hide_all_hotkey_raw = config.hide_all_hotkey.clone();
        let parsed_hide_all_hotkey = hide_all_hotkey_raw.as_deref().and_then(parse_hotkey);
        if hide_all_hotkey_raw.is_some() && parsed_hide_all_hotkey.is_none() {
            warn!("Invalid hide_all_hotkey: {:?}", hide_all_hotkey_raw);
        }
        let reader = GameStateReader::new();
        let boss_panel = BossPanelState::default();
        let show_boss_panel = config.boss_panel_visible;
        let checks_panel = ChecksPanelState::default();
        let real_boss_panel = RealBossPanelState::default();
        // Boss / checks / real-boss / extended are mutually exclusive, including at startup: if
        // several panels are configured visible, the boss panel wins, then checks, then real bosses.
        let show_checks_panel = config.checks_panel_visible && !show_boss_panel;
        let show_real_boss_panel =
            config.real_boss_panel_visible && !show_boss_panel && !show_checks_panel;
        let show_overlay = config.overlay_visible;
        let icon_signature = Self::icon_signature_for(&config, layout.as_ref());
        let challenge =
            ChallengeTracker::new(config.challenge.clone(), default_challenge_state_path());
        let mut boss_table_mtime = None;
        let mut active_boss_locale = None;
        let locale_id = resolve_locale_id(config.boss_locale.as_deref());
        let base = er_overlay_common::default_base_dir();
        reload_boss_table_if_modified(
            &base,
            &locale_id,
            None,
            &mut boss_table_mtime,
            &mut active_boss_locale,
        );
        let mut boss_slot_names_mtime = None;
        let mut active_boss_slot_names_locale = None;
        reload_boss_slot_names_if_modified(
            &base,
            &locale_id,
            &mut boss_slot_names_mtime,
            &mut active_boss_slot_names_locale,
        );
        let mut checks_table_mtime = None;
        let mut active_checks_locale = None;
        reload_checks_table_if_modified(
            &base,
            &locale_id,
            None,
            &mut checks_table_mtime,
            &mut active_checks_locale,
        );
        let view_model = empty_view_model(config.boss_panel_scope, config.checks_panel_scope);
        let plugins = config.plugins.clone();
        let config_mtime = file_mtime(&config_path);
        let layout_mtime = {
            let base_dir = er_overlay_common::default_base_dir();
            resolve_layout_path(&base_dir, config.layout_file.as_deref())
                .and_then(|p| file_mtime(&p))
        };
        // Hand the reader + challenge tracker to a background thread. From here on, all game-memory
        // polling and the view-model build happen off the render thread.
        let mut app = Self {
            config,
            config_path,
            layout,
            section_state: LayoutSectionState {
                active_index: 0,
                known_sections: Vec::new(),
            },
            parsed_hotkey,
            hotkey_raw,
            parsed_boss_hotkey,
            boss_hotkey_raw,
            parsed_checks_hotkey,
            checks_hotkey_raw,
            parsed_real_boss_hotkey,
            real_boss_hotkey_raw,
            parsed_hide_all_hotkey,
            hide_all_hotkey_raw,
            section_cycle_block: Some("startup"),
            section_debounce: HotkeyDebounce::default(),
            boss_debounce: HotkeyDebounce::default(),
            checks_debounce: HotkeyDebounce::default(),
            real_boss_debounce: HotkeyDebounce::default(),
            hide_all_debounce: HotkeyDebounce::default(),
            show_overlay,
            show_boss_panel,
            boss_panel,
            show_checks_panel,
            checks_panel,
            show_real_boss_panel,
            real_boss_panel,
            last_config_reload: Instant::now(),
            config_mtime,
            layout_mtime,
            last_cursor_visible: None,
            frame_timing: FrameTimingAccum::default(),
            font_bytes: Vec::new(),
            font_map: OverlayFontMap::default(),
            applied_font_sig: None,
            icon_atlas: IconAtlas::new(),
            icon_signature,
            icons_dirty: true,
            hud_drag: HudDragState::default(),
            view_model,
            poll: PollWorker::spawn(
                reader,
                challenge,
                // Placeholder — replaced after sync_section_state via push_poll_inputs.
                PollInputs {
                    data_refs: Vec::new(),
                    equipped_refs: Default::default(),
                    historic_refs: Default::default(),
                    boss_panel_scope: er_overlay_common::BossPanelScope::CurrentRegion,
                    checks_panel_scope: er_overlay_common::BossPanelScope::CurrentRegion,
                    challenge_config: Default::default(),
                    pb_source: "bosses".into(),
                    pb_mode: PbDirection::Max,
                    start_flag: 0,
                    boss_panel_visible: false,
                    checks_panel_visible: false,
                    real_boss_panel_visible: false,
                },
                plugins,
            ),
            boss_table_mtime,
            active_boss_locale,
            boss_slot_names_mtime,
            active_boss_slot_names_locale,
            checks_table_mtime,
            active_checks_locale,
            checks_flags_mtime: None,
            boss_swaps_mtime: None,
            regulation_sig: None,
            regulation_missing_reported: false,
            extractor_running: Arc::new(AtomicBool::new(false)),
            first_render_logged: false,
            last_display_metrics: None,
        };
        app.sync_section_state();
        app.maybe_reload_boss_table();
        app.maybe_sync_checks();
        app.push_poll_inputs();
        info!(
            "OverlayApp built: layout={}, overlay_visible={}, boss_panel={}, checks_panel={}, \
             real_boss_panel={}",
            app.layout.as_ref().map(|_| "loaded").unwrap_or("none"),
            app.show_overlay,
            app.show_boss_panel,
            app.show_checks_panel,
            app.show_real_boss_panel
        );
        // A hotkey missing from the config resolves to `None` and is then silently dead, so the
        // resolved set has to be visible in the log to triage "key X does nothing" reports.
        info!(
            "Hotkeys: section={:?}, boss={:?}, checks={:?}, real_boss={:?}, hide_all={:?}",
            app.hotkey_raw,
            app.boss_hotkey_raw,
            app.checks_hotkey_raw,
            app.real_boss_hotkey_raw,
            app.hide_all_hotkey_raw
        );
        app
    }

    /// `(use_item_icons, icon_keys)` referenced by a config + layout pair.
    fn icon_signature_for(
        config: &OverlayConfig,
        layout: Option<&LayoutConfig>,
    ) -> (bool, Vec<String>) {
        let keys = layout.map(|l| l.collect_icon_keys()).unwrap_or_default();
        (config.use_item_icons, keys)
    }

    /// Config/layout-derived inputs the polling worker needs to build the view model.
    fn compute_poll_inputs(&self) -> PollInputs {
        let layout = self.layout.as_ref();
        let (pb_source, pb_mode) = layout
            .map(|l| l.pb_source())
            .unwrap_or_else(|| ("bosses".to_string(), PbDirection::Max));
        let section_allows = self.section_allows_boss_panel(self.section_state.active_index);
        PollInputs {
            data_refs: layout.map(|l| l.collect_data_refs()).unwrap_or_default(),
            equipped_refs: layout
                .map(|l| l.collect_equipped_refs())
                .unwrap_or_default(),
            historic_refs: layout
                .map(|l| l.collect_historic_refs())
                .unwrap_or_default(),
            boss_panel_scope: self.config.boss_panel_scope,
            checks_panel_scope: self.config.checks_panel_scope,
            challenge_config: self.config.challenge.clone(),
            pb_source,
            pb_mode,
            start_flag: self.config.challenge.start_flag,
            boss_panel_visible: self.show_overlay && self.show_boss_panel && section_allows,
            checks_panel_visible: self.show_overlay && self.show_checks_panel && section_allows,
            real_boss_panel_visible: self.show_overlay
                && self.show_real_boss_panel
                && section_allows,
        }
    }

    /// Pushes the current config/layout inputs to the polling worker after a reload.
    fn push_poll_inputs(&self) {
        self.poll.set_inputs(self.compute_poll_inputs());
    }

    /// Writes the game menu-cursor bit only when the desired value changed.
    fn set_menu_cursor_if_changed(&mut self, visible: bool) {
        if self.last_cursor_visible == Some(visible) {
            return;
        }
        if er_game_state::set_menu_cursor_visible(visible).is_some() {
            self.last_cursor_visible = Some(visible);
        }
    }

    /// Applies the most recent view model published by the polling worker. Cheap: a channel drain
    /// plus a move. Called every frame (even while hidden) so the channel never backs up.
    fn drain_view_model(&mut self) {
        self.poll.drain_into(&mut self.view_model);
    }

    fn load_layout_from_config(config: &OverlayConfig) -> Option<LayoutConfig> {
        let base_dir = er_overlay_common::default_base_dir();
        let path = resolve_layout_path(&base_dir, config.layout_file.as_deref())?;
        match load_layout(&path) {
            Ok(layout) => {
                // Per-section tile counts, because a section that parses but ends up empty makes
                // the section hotkey look dead: the renderer silently falls back to the default
                // section instead of showing the empty one.
                let sections = layout
                    .section_names()
                    .iter()
                    .enumerate()
                    .map(|(i, name)| format!("{name}: {} tiles", layout.tiles_for_section(i).len()))
                    .collect::<Vec<_>>()
                    .join(", ");
                debug!(
                    "Loaded layout from {} ({} sections — {})",
                    path.display(),
                    layout.section_count(),
                    sections
                );
                Some(layout)
            }
            Err(e) => {
                warn!("Layout load failed ({}): {e:?}", path.display());
                None
            }
        }
    }

    fn sync_hotkey(&mut self) {
        let raw = self.config.layout_section_hotkey.clone();
        if self.hotkey_raw.as_ref() != raw.as_ref() {
            self.hotkey_raw = raw.clone();
            self.parsed_hotkey = raw.as_deref().and_then(parse_hotkey);
            if raw.is_some() && self.parsed_hotkey.is_none() {
                warn!("Invalid layout_section_hotkey: {:?}", raw);
            }
        }

        let boss_raw = self.config.boss_panel_hotkey.clone();
        if self.boss_hotkey_raw.as_ref() != boss_raw.as_ref() {
            self.boss_hotkey_raw = boss_raw.clone();
            self.parsed_boss_hotkey = boss_raw.as_deref().and_then(parse_hotkey);
            if boss_raw.is_some() && self.parsed_boss_hotkey.is_none() {
                warn!("Invalid boss_panel_hotkey: {:?}", boss_raw);
            }
        }

        let checks_raw = self.config.checks_panel_hotkey.clone();
        if self.checks_hotkey_raw.as_ref() != checks_raw.as_ref() {
            self.checks_hotkey_raw = checks_raw.clone();
            self.parsed_checks_hotkey = checks_raw.as_deref().and_then(parse_hotkey);
            if checks_raw.is_some() && self.parsed_checks_hotkey.is_none() {
                warn!("Invalid checks_panel_hotkey: {:?}", checks_raw);
            }
        }

        let real_boss_raw = self.config.real_boss_panel_hotkey.clone();
        if self.real_boss_hotkey_raw.as_ref() != real_boss_raw.as_ref() {
            self.real_boss_hotkey_raw = real_boss_raw.clone();
            self.parsed_real_boss_hotkey = real_boss_raw.as_deref().and_then(parse_hotkey);
            if real_boss_raw.is_some() && self.parsed_real_boss_hotkey.is_none() {
                warn!("Invalid real_boss_panel_hotkey: {:?}", real_boss_raw);
            }
        }

        let hide_raw = self.config.hide_all_hotkey.clone();
        if self.hide_all_hotkey_raw.as_ref() != hide_raw.as_ref() {
            self.hide_all_hotkey_raw = hide_raw.clone();
            self.parsed_hide_all_hotkey = hide_raw.as_deref().and_then(parse_hotkey);
            if hide_raw.is_some() && self.parsed_hide_all_hotkey.is_none() {
                warn!("Invalid hide_all_hotkey: {:?}", hide_raw);
            }
        }
    }

    fn sync_section_state(&mut self) {
        let Some(layout) = self.layout.as_ref() else {
            self.section_state.active_index = 0;
            self.section_state.known_sections.clear();
            return;
        };

        let names: Vec<String> = layout
            .section_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        if self.section_state.known_sections == names {
            let max = layout.section_count().saturating_sub(1);
            if self.section_state.active_index > max {
                self.section_state.active_index = max;
            }
            if layout
                .tiles_for_section(self.section_state.active_index)
                .is_empty()
                && max > 0
            {
                self.section_state.active_index = layout
                    .resolve_default_section_index(self.config.default_layout_section.as_deref())
                    .min(max);
            }
            return;
        }

        let old_name = self
            .section_state
            .known_sections
            .get(self.section_state.active_index)
            .map(String::as_str);
        let new_index = old_name
            .and_then(|name| layout.section_index(name))
            .unwrap_or_else(|| {
                layout.resolve_default_section_index(self.config.default_layout_section.as_deref())
            });
        let max = layout.section_count().saturating_sub(1);
        self.section_state.active_index = new_index.min(max);
        self.section_state.known_sections = names;

        if layout
            .tiles_for_section(self.section_state.active_index)
            .is_empty()
        {
            self.section_state.active_index = layout
                .resolve_default_section_index(self.config.default_layout_section.as_deref())
                .min(max);
        }
    }

    fn maybe_toggle_boss_panel(&mut self, ui: &imgui::Ui) {
        let Some(hk) = self.parsed_boss_hotkey else {
            return;
        };
        if !modifiers_match(ui, hk) {
            return;
        }
        let key = overlay_key_to_imgui(hk.key);
        if ui.is_key_pressed_no_repeat(key) && self.boss_debounce.accept() {
            let opening = !self.show_boss_panel;
            self.show_boss_panel = !self.show_boss_panel;
            self.show_overlay = true;
            if opening {
                // Boss / checks / real-boss / extended are mutually exclusive: opening boss closes
                // the other panels.
                self.show_checks_panel = false;
                self.show_real_boss_panel = false;
                self.section_state.active_index = self.compact_layout_section_index();
                self.boss_panel.on_reopened();
            }
            debug!("Boss panel toggled: {}", self.show_boss_panel);
        }
    }

    fn maybe_toggle_checks_panel(&mut self, ui: &imgui::Ui) {
        let Some(hk) = self.parsed_checks_hotkey else {
            return;
        };
        if !modifiers_match(ui, hk) {
            return;
        }
        let key = overlay_key_to_imgui(hk.key);
        if ui.is_key_pressed_no_repeat(key) && self.checks_debounce.accept() {
            let opening = !self.show_checks_panel;
            self.show_checks_panel = !self.show_checks_panel;
            self.show_overlay = true;
            if opening {
                // Boss / checks / real-boss / extended are mutually exclusive: opening checks
                // closes the other panels.
                self.show_boss_panel = false;
                self.show_real_boss_panel = false;
                self.section_state.active_index = self.compact_layout_section_index();
                self.checks_panel.on_reopened();
            }
            debug!("Checks panel toggled: {}", self.show_checks_panel);
        }
    }

    fn maybe_toggle_real_boss_panel(&mut self, ui: &imgui::Ui) {
        let Some(hk) = self.parsed_real_boss_hotkey else {
            return;
        };
        if !modifiers_match(ui, hk) {
            return;
        }
        let key = overlay_key_to_imgui(hk.key);
        if ui.is_key_pressed_no_repeat(key) && self.real_boss_debounce.accept() {
            let opening = !self.show_real_boss_panel;
            self.show_real_boss_panel = !self.show_real_boss_panel;
            self.show_overlay = true;
            if opening {
                // Boss / checks / real-boss / extended are mutually exclusive: opening real bosses
                // closes the other panels.
                self.show_boss_panel = false;
                self.show_checks_panel = false;
                self.section_state.active_index = self.compact_layout_section_index();
            }
            debug!("Real boss panel toggled: {}", self.show_real_boss_panel);
        }
    }

    fn maybe_toggle_overlay_visibility(&mut self, ui: &imgui::Ui) {
        let Some(hk) = self.parsed_hide_all_hotkey else {
            return;
        };
        if !modifiers_match(ui, hk) {
            return;
        }
        let key = overlay_key_to_imgui(hk.key);
        if ui.is_key_pressed_no_repeat(key) && self.hide_all_debounce.accept() {
            self.show_overlay = !self.show_overlay;
            debug!("Overlay visibility toggled: {}", self.show_overlay);
        }
    }

    /// Index of the compact HUD section (minimalist tracker); boss panel stays with it only.
    fn compact_layout_section_index(&self) -> usize {
        let Some(layout) = self.layout.as_ref() else {
            return 0;
        };
        if let Some(name) = self.config.default_layout_section.as_deref() {
            if let Some(idx) = layout.section_index(name) {
                return idx;
            }
        }
        layout.resolve_default_section_index(None)
    }

    fn section_allows_boss_panel(&self, section_index: usize) -> bool {
        section_index == self.compact_layout_section_index()
    }

    fn hide_boss_panel_for_layout(&mut self) {
        if self.show_boss_panel {
            self.show_boss_panel = false;
            debug!("Boss panel hidden (extended layout)");
        }
        if self.show_checks_panel {
            self.show_checks_panel = false;
            debug!("Checks panel hidden (extended layout)");
        }
        if self.show_real_boss_panel {
            self.show_real_boss_panel = false;
            debug!("Real boss panel hidden (extended layout)");
        }
    }

    /// Logs why the section hotkey is inert, once per state change. The early returns below are
    /// otherwise silent, which makes a hotkey disabled by a bad layout reload indistinguishable
    /// from one whose keypress never arrives.
    fn set_section_cycle_block(&mut self, reason: Option<&'static str>) {
        if self.section_cycle_block == reason {
            return;
        }
        self.section_cycle_block = reason;
        match reason {
            Some(r) => warn!("Section hotkey inert: {r}"),
            None => info!("Section hotkey armed"),
        }
    }

    fn maybe_cycle_section(&mut self, ui: &imgui::Ui) {
        let Some(hk) = self.parsed_hotkey else {
            self.set_section_cycle_block(Some("no hotkey configured"));
            return;
        };
        let block = match self.layout.as_ref() {
            None => Some("layout not loaded"),
            Some(l) if l.section_count() < 2 => Some("layout has fewer than 2 sections"),
            Some(_) => None,
        };
        self.set_section_cycle_block(block);
        if block.is_some() {
            return;
        }

        if !modifiers_match(ui, hk) {
            return;
        }
        let key = overlay_key_to_imgui(hk.key);
        let Some(layout) = self.layout.as_ref() else {
            return;
        };
        if ui.is_key_pressed_no_repeat(key) && self.section_debounce.accept() {
            self.show_overlay = true;
            let index = (self.section_state.active_index + 1) % layout.section_count();
            self.section_state.active_index = index;
            // The other hotkeys all log their toggle; without the same trace here a "section
            // hotkey does nothing" report cannot be split between the key never arriving and the
            // section switching to something that renders invisibly.
            debug!(
                "Section cycled to {} ({:?}, {} tiles)",
                index,
                layout.section_names().get(index).copied().unwrap_or("?"),
                layout.tiles_for_section(index).len()
            );
            if !self.section_allows_boss_panel(index) {
                self.hide_boss_panel_for_layout();
            }
        }
    }

    fn maybe_reload_boss_table(&mut self) {
        let base = er_overlay_common::default_base_dir();
        let locale_id = resolve_locale_id(self.config.boss_locale.as_deref());
        if reload_boss_table_if_modified(
            &base,
            &locale_id,
            None,
            &mut self.boss_table_mtime,
            &mut self.active_boss_locale,
        ) {
            // Boss table changed: reset the worker's cached kill count. It republishes fresh
            // panel data on its next tick (it reads the reloaded global table directly).
            self.poll.invalidate_boss_cache();
        }
        let _ = reload_boss_slot_names_if_modified(
            &base,
            &locale_id,
            &mut self.boss_slot_names_mtime,
            &mut self.active_boss_slot_names_locale,
        );
    }

    /// Reloads the checks table on locale/file change, drives the per-seed extractor, and
    /// reloads `checks_flags.toml` when a new mapping is produced.
    fn maybe_sync_checks(&mut self) {
        let base = default_base_dir();
        let locale_id = resolve_locale_id(self.config.boss_locale.as_deref());
        // These reloads mutate the shared global check tables/flags. The polling worker reads those
        // globals on every tick, so it republishes updated data on its own — no explicit refresh
        // trigger is needed here.
        let _ = reload_checks_table_if_modified(
            &base,
            &locale_id,
            None,
            &mut self.checks_table_mtime,
            &mut self.active_checks_locale,
        );

        let regulation = self
            .config
            .regulation_path
            .clone()
            .filter(|p| !p.is_empty());
        match regulation {
            Some(reg) => {
                let reg = Path::new(&reg);
                let reg = if reg.is_absolute() {
                    reg.to_path_buf()
                } else {
                    base.join(reg)
                };
                self.maybe_run_extractor(&base, &locale_id, &reg);
                let lot_flags_path = base.join("lot_flags.toml");
                let legacy_flags_path = base.join("checks_flags.toml");
                let flags_path = if lot_flags_path.is_file() {
                    lot_flags_path
                } else {
                    legacy_flags_path
                };
                let _ = reload_checks_flags_if_modified(&flags_path, &mut self.checks_flags_mtime);
                let _ = reload_boss_swaps_if_modified(
                    &base.join("boss_swaps.toml"),
                    &mut self.boss_swaps_mtime,
                );
            }
            None => {
                // No regulation configured: dynamic checks and real-boss rows fall back to vanilla.
                self.regulation_sig = None;
                if clear_checks_seed_flags() {
                    self.checks_flags_mtime = None;
                }
                if clear_boss_swaps() {
                    self.boss_swaps_mtime = None;
                }
            }
        }
    }

    /// Spawns the checks extractor (in a background thread) when the watched regulation.bin
    /// changes, so the modded seed's randomized loot flags get resolved.
    fn maybe_run_extractor(&mut self, base: &Path, locale_id: &str, regulation: &Path) {
        let meta = match std::fs::metadata(regulation) {
            Ok(meta) => meta,
            Err(e) => {
                if !self.regulation_missing_reported {
                    self.regulation_missing_reported = true;
                    let msg = format!(
                        "regulation_path not readable: {} ({e}); dynamic checks use vanilla flags",
                        regulation.display()
                    );
                    warn!("{msg}");
                    write_extractor_report(base, &msg);
                }
                return;
            }
        };
        self.regulation_missing_reported = false;
        let sig = (
            meta.modified().ok().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        if self.regulation_sig == Some(sig) {
            return;
        }
        if self.extractor_running.load(Ordering::Acquire) {
            return;
        }

        let Some(extractor) = self.resolve_extractor_path(base) else {
            let msg = "regulation_path is set but er_checks_extractor was not found; dynamic checks use vanilla flags";
            warn!("{msg}");
            write_extractor_report(base, msg);
            // Mark as handled so we don't warn every tick for the same regulation.
            self.regulation_sig = Some(sig);
            return;
        };

        let checks_toml = {
            let p = resolve_checks_table_path(base, locale_id);
            if p.is_file() {
                p
            } else {
                resolve_checks_table_path(base, er_game_state::DEFAULT_LOCALE_ID)
            }
        };
        let out_path = base.join("lot_flags.toml");
        let boss_swaps_out = base.join("boss_swaps.toml");
        let goods_toml = base.join("tables").join("goods.toml");
        let layout_path = resolve_layout_path(base, self.config.layout_file.as_deref());
        let regulation = regulation.to_path_buf();
        // The game install dir holds oo2core_*.dll, which the extractor needs to decompress the
        // regulation. We run inside the game, so current_exe() is the game executable.
        let game_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let running = Arc::clone(&self.extractor_running);
        running.store(true, Ordering::Release);
        self.regulation_sig = Some(sig);
        let base = base.to_path_buf();

        let spawned = std::thread::Builder::new()
            .name("er_checks_extractor".into())
            .spawn(move || {
                let mut cmd = std::process::Command::new(&extractor);
                cmd.arg(&regulation).arg(&checks_toml).arg(&out_path);
                if let Some(dir) = game_dir.as_deref() {
                    cmd.arg(dir);
                }
                // `goods.toml` is normally embedded in the companion like it is in er_game_state.
                // Only pass a loose file when an explicit runtime override exists.
                if goods_toml.is_file() {
                    cmd.arg("--goods").arg(&goods_toml);
                }
                if let Some(layout) = layout_path.as_deref() {
                    cmd.arg("--layout").arg(layout);
                }
                // Best-effort: the extractor skips this when the mod ships no map/mapstudio folder.
                cmd.arg("--boss-swaps-out").arg(&boss_swaps_out);
                let command = format!("{cmd:?}");
                let report = match cmd.output() {
                    Ok(out) => {
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        if out.status.success() {
                            debug!("checks extractor ok: {}", stdout.trim());
                        } else {
                            warn!(
                                "checks extractor failed ({}): {}",
                                out.status,
                                stderr.trim()
                            );
                        }
                        format!(
                            "command: {command}\nstatus: {}\n\n[stdout]\n{}\n\n[stderr]\n{}\n",
                            out.status,
                            stdout.trim(),
                            stderr.trim()
                        )
                    }
                    Err(e) => {
                        warn!("failed to launch checks extractor: {e}");
                        format!("command: {command}\nfailed to launch: {e}\n")
                    }
                };
                write_extractor_report(&base, &report);
                running.store(false, Ordering::Release);
            });

        if let Err(e) = spawned {
            warn!("could not spawn extractor thread: {e}");
            self.extractor_running.store(false, Ordering::Release);
        }
    }

    /// Configured path, else `companion/er_checks_extractor.exe`, else `er_checks_extractor.exe`.
    fn resolve_extractor_path(&self, base: &Path) -> Option<PathBuf> {
        if let Some(raw) = self
            .config
            .checks_extractor_path
            .as_deref()
            .filter(|p| !p.is_empty())
        {
            let p = Path::new(raw);
            let resolved = if p.is_absolute() {
                p.to_path_buf()
            } else {
                base.join(p)
            };
            return resolved.is_file().then_some(resolved);
        }
        let candidates = [
            base.join("companion").join("er_checks_extractor.exe"),
            base.join("er_checks_extractor.exe"),
        ];
        candidates.into_iter().find(|p| p.is_file())
    }

    fn maybe_reload_config(&mut self) {
        if self.last_config_reload.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_config_reload = Instant::now();

        let config_mtime_now = file_mtime(&self.config_path);
        let config_changed = config_mtime_now != self.config_mtime;

        let base_dir = er_overlay_common::default_base_dir();
        // Resolve layout path from the *current* config first; if config changed we re-resolve
        // after reload. Checking mtime here still covers the common "edit layout only" case.
        let layout_path = resolve_layout_path(&base_dir, self.config.layout_file.as_deref());
        let layout_mtime_now = layout_path.as_ref().and_then(|p| file_mtime(p));
        let layout_changed = layout_mtime_now != self.layout_mtime;

        if !config_changed && !layout_changed {
            // Cheap path: only mtime-gated table/extractor sync — no TOML parse on Present.
            self.maybe_reload_boss_table();
            self.maybe_sync_checks();
            return;
        }

        let cfg = if config_changed {
            match er_overlay_common::load_or_create_config(&self.config_path) {
                Ok(cfg) => {
                    self.config_mtime = config_mtime_now;
                    cfg
                }
                Err(e) => {
                    warn!("Config reload failed: {e:?}");
                    return;
                }
            }
        } else {
            self.config.clone()
        };

        let locale_settings_changed = self.config.boss_locale != cfg.boss_locale;
        let regulation_changed = self.config.regulation_path != cfg.regulation_path;
        // When focus-keeping is turned off at runtime, release the game mouse-cursor
        // bit once. Otherwise it stays stuck at the last "visible" value we forced and
        // the game keeps the focus even though the feature is now disabled.
        let focus_disabled = self.config.keep_overlay_focus && !cfg.keep_overlay_focus;

        let layout_path_after = resolve_layout_path(&base_dir, cfg.layout_file.as_deref());
        let layout_mtime_after = layout_path_after.as_ref().and_then(|p| file_mtime(p));
        let need_layout_reload = self.layout.is_none()
            || layout_mtime_after != self.layout_mtime
            || self.config.layout_file != cfg.layout_file;

        if need_layout_reload {
            self.layout = Self::load_layout_from_config(&cfg);
            self.layout_mtime = layout_mtime_after;
        }
        self.config = cfg;
        if focus_disabled {
            self.set_menu_cursor_if_changed(false);
        }
        if locale_settings_changed {
            self.boss_table_mtime = None;
            self.active_boss_locale = None;
            self.boss_slot_names_mtime = None;
            self.active_boss_slot_names_locale = None;
            self.checks_table_mtime = None;
            self.active_checks_locale = None;
        }
        if regulation_changed {
            self.regulation_sig = None;
            self.regulation_missing_reported = false;
        }
        self.maybe_reload_boss_table();
        self.maybe_sync_checks();
        self.sync_hotkey();
        self.sync_section_state();
        // Reload icons only when the referenced keys (or the toggle)
        // actually changed — avoids reloading textures every reload tick.
        let new_signature = Self::icon_signature_for(&self.config, self.layout.as_ref());
        if new_signature != self.icon_signature {
            self.icon_signature = new_signature;
            self.icons_dirty = true;
        }
        // Hand the refreshed config/layout (scopes, data refs, challenge settings) to the
        // polling worker so its next build reflects the reload.
        self.push_poll_inputs();
    }

    /// Re-rasterizes and re-uploads the font atlas when `text_size`/`scale`/fonts changed.
    ///
    /// hudhook only builds the font texture once (at renderer setup), so a live config
    /// change would otherwise keep the old baked size. We rebuild the atlas here — in
    /// `before_render`, the sanctioned place for texture uploads — and point the font
    /// atlas at a freshly loaded texture so the new size renders crisp immediately.
    fn rebuild_fonts_if_dirty(&mut self, ctx: &mut Context, render_ctx: &mut dyn RenderContext) {
        let style = self
            .layout
            .as_ref()
            .map(|l| l.style.clone())
            .unwrap_or_default();
        let text_size = style.effective_text_size(&self.config);
        let scale = style.effective_scale(&self.config);
        let font_specs = self
            .layout
            .as_ref()
            .map(|l| l.collect_font_specs())
            .unwrap_or_default();
        let sig = (text_size, scale, font_specs.clone());
        if self.applied_font_sig.as_ref() == Some(&sig) {
            return;
        }
        self.font_map =
            setup_overlay_fonts(ctx, &mut self.font_bytes, &self.config, &style, &font_specs);
        let fonts = ctx.fonts();
        let texture = fonts.build_rgba32_texture();
        match render_ctx.load_texture(texture.data, texture.width, texture.height) {
            Ok(id) => {
                fonts.tex_id = id;
                self.applied_font_sig = Some(sig);
                debug!(
                    "Rebuilt font atlas (text_size={text_size}, scale={scale}, fonts={font_specs:?})"
                );
            }
            Err(e) => warn!("Font atlas rebuild failed: {e:?}"),
        }
    }

    /// Loads the icon atlas for the current `icon_signature`. Cheap to call every
    /// frame: it no-ops unless `icons_dirty` is set (initial load or signature
    /// change after a config/layout reload).
    fn load_icons_if_dirty(&mut self, render_ctx: &mut dyn RenderContext) {
        if !self.icons_dirty {
            return;
        }
        let base_dir = er_overlay_common::default_base_dir();
        let icons_dir = resolve_configured_path(
            self.config.icons_dir.as_deref().map(std::path::Path::new),
            &base_dir,
        );
        let plugin_icons = self.config.plugins.directory(&base_dir).join("icons");
        let icon_dirs = [icons_dir, plugin_icons];
        let (enabled, keys) = &self.icon_signature;
        debug!(
            "Loading {} item icon(s) from {}",
            keys.len(),
            icon_dirs
                .iter()
                .map(|dir| dir.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        self.icon_atlas
            .load_keys(render_ctx, &icon_dirs, keys, *enabled);
        self.icons_dirty = false;
    }

    /// Logs the viewport the render hook handed us, plus ImGui's framebuffer scale. Every window
    /// position derives from that viewport, so resolution-specific reports cannot be triaged
    /// without it. A framebuffer scale other than 1.0 means the renderer is magnifying the
    /// overlay past the back buffer, which hides it entirely (hudhook 0.9.2 did that from the
    /// window DPI). Logged on change, so a mid-session resolution switch shows up too.
    fn log_display_metrics_if_changed(&mut self, ui: &imgui::Ui) {
        let io = ui.io();
        let metrics = (io.display_size, io.display_framebuffer_scale);
        if self.last_display_metrics == Some(metrics) {
            return;
        }
        self.last_display_metrics = Some(metrics);
        info!(
            "Viewport {}x{}, framebuffer scale {}x{}",
            metrics.0[0], metrics.0[1], metrics.1[0], metrics.1[1]
        );
    }
}

fn modifiers_match(ui: &imgui::Ui, hk: HotkeyBinding) -> bool {
    let io = ui.io();
    io.key_ctrl == hk.ctrl && io.key_alt == hk.alt && io.key_shift == hk.shift
}

fn overlay_key_to_imgui(key: OverlayKey) -> Key {
    match key {
        OverlayKey::F1 => Key::F1,
        OverlayKey::F2 => Key::F2,
        OverlayKey::F3 => Key::F3,
        OverlayKey::F4 => Key::F4,
        OverlayKey::F5 => Key::F5,
        OverlayKey::F6 => Key::F6,
        OverlayKey::F7 => Key::F7,
        OverlayKey::F8 => Key::F8,
        OverlayKey::F9 => Key::F9,
        OverlayKey::F10 => Key::F10,
        OverlayKey::F11 => Key::F11,
        OverlayKey::F12 => Key::F12,
        OverlayKey::A => Key::A,
        OverlayKey::B => Key::B,
        OverlayKey::C => Key::C,
        OverlayKey::D => Key::D,
        OverlayKey::E => Key::E,
        OverlayKey::F => Key::F,
        OverlayKey::G => Key::G,
        OverlayKey::H => Key::H,
        OverlayKey::I => Key::I,
        OverlayKey::J => Key::J,
        OverlayKey::K => Key::K,
        OverlayKey::L => Key::L,
        OverlayKey::M => Key::M,
        OverlayKey::N => Key::N,
        OverlayKey::O => Key::O,
        OverlayKey::P => Key::P,
        OverlayKey::Q => Key::Q,
        OverlayKey::R => Key::R,
        OverlayKey::S => Key::S,
        OverlayKey::T => Key::T,
        OverlayKey::U => Key::U,
        OverlayKey::V => Key::V,
        OverlayKey::W => Key::W,
        OverlayKey::X => Key::X,
        OverlayKey::Y => Key::Y,
        OverlayKey::Z => Key::Z,
        OverlayKey::Key0 => Key::Alpha0,
        OverlayKey::Key1 => Key::Alpha1,
        OverlayKey::Key2 => Key::Alpha2,
        OverlayKey::Key3 => Key::Alpha3,
        OverlayKey::Key4 => Key::Alpha4,
        OverlayKey::Key5 => Key::Alpha5,
        OverlayKey::Key6 => Key::Alpha6,
        OverlayKey::Key7 => Key::Alpha7,
        OverlayKey::Key8 => Key::Alpha8,
        OverlayKey::Key9 => Key::Alpha9,
        OverlayKey::GraveAccent => Key::GraveAccent,
        OverlayKey::Minus => Key::Minus,
        OverlayKey::Equal => Key::Equal,
        OverlayKey::LeftBracket => Key::LeftBracket,
        OverlayKey::RightBracket => Key::RightBracket,
        OverlayKey::Backslash => Key::Backslash,
        OverlayKey::Semicolon => Key::Semicolon,
        OverlayKey::Apostrophe => Key::Apostrophe,
        OverlayKey::Comma => Key::Comma,
        OverlayKey::Period => Key::Period,
        OverlayKey::Slash => Key::Slash,
    }
}

impl ImguiRenderLoop for OverlayApp {
    fn initialize(&mut self, ctx: &mut Context, render_ctx: &mut dyn RenderContext) {
        // Key milestone: reaching this means hudhook's Present hook fired and ImGui is set up.
        // If "Hudhook applied" is logged but this never is, the hook never triggered (wrong
        // renderer, another overlay taking over Present, etc.).
        info!("ImGui initialize: render hook active, setting up overlay");
        let layout_style = self
            .layout
            .as_ref()
            .map(|l| l.style.clone())
            .unwrap_or_default();
        let font_specs = self
            .layout
            .as_ref()
            .map(|l| l.collect_font_specs())
            .unwrap_or_default();
        self.font_map = setup_overlay_fonts(
            ctx,
            &mut self.font_bytes,
            &self.config,
            &layout_style,
            &font_specs,
        );
        let font_sig = (
            layout_style.effective_text_size(&self.config),
            layout_style.effective_scale(&self.config),
            font_specs,
        );
        let bg = layout_style.window_bg_rgba_f32();
        self.applied_font_sig = Some(font_sig);
        ctx.io_mut().config_windows_move_from_title_bar_only = false;
        self.load_icons_if_dirty(render_ctx);
        let imgui_style = ctx.style_mut();
        imgui_style.window_rounding = 6.0;
        imgui_style.frame_rounding = 4.0;
        imgui_style.colors[imgui::StyleColor::WindowBg as usize] = imgui::ImColor32::from_rgba(
            (bg[0] * 255.0) as u8,
            (bg[1] * 255.0) as u8,
            (bg[2] * 255.0) as u8,
            (bg[3] * 255.0) as u8,
        )
        .into();
        imgui_style.colors[imgui::StyleColor::Text as usize] =
            imgui::ImColor32::from_rgba(245, 245, 250, 255).into();
    }

    fn before_render(&mut self, ctx: &mut Context, render_ctx: &mut dyn RenderContext) {
        // Picks up text_size/scale and icon-key changes produced by `maybe_reload_config`
        // (runs in `render`). `Context`/`RenderContext` are only available here, not in `render`.
        self.rebuild_fonts_if_dirty(ctx, render_ctx);
        self.load_icons_if_dirty(render_ctx);
    }

    fn render(&mut self, ui: &mut imgui::Ui) {
        self.log_display_metrics_if_changed(ui);
        if !self.first_render_logged {
            self.first_render_logged = true;
            info!(
                "First overlay frame rendered (show_overlay={})",
                self.show_overlay
            );
        }
        let frame_start = Instant::now();

        let t0 = Instant::now();
        self.maybe_reload_config();
        let reload_dt = t0.elapsed();

        let visibility_before = (
            self.show_overlay,
            self.show_boss_panel,
            self.show_checks_panel,
            self.show_real_boss_panel,
            self.section_state.active_index,
        );
        self.maybe_toggle_overlay_visibility(ui);
        self.maybe_cycle_section(ui);
        self.maybe_toggle_boss_panel(ui);
        self.maybe_toggle_checks_panel(ui);
        self.maybe_toggle_real_boss_panel(ui);
        let visibility_after = (
            self.show_overlay,
            self.show_boss_panel,
            self.show_checks_panel,
            self.show_real_boss_panel,
            self.section_state.active_index,
        );
        if visibility_before != visibility_after {
            // Panel/overlay visibility affects how much work the poll worker does.
            self.push_poll_inputs();
        }

        // Drain unconditionally (even while hidden) so the worker's channel never backs up.
        let t1 = Instant::now();
        self.drain_view_model();
        let drain_dt = t1.elapsed();

        if !self.show_overlay {
            let t2 = Instant::now();
            if self.config.keep_overlay_focus {
                self.set_menu_cursor_if_changed(false);
            }
            let cursor_dt = t2.elapsed();
            let total = frame_start.elapsed();
            self.frame_timing
                .record(reload_dt, drain_dt, Duration::ZERO, cursor_dt, total);
            if total > Duration::from_millis(2) {
                warn!(
                    "Slow overlay frame (hidden): {:.2} ms (reload {:.2}, drain {:.2})",
                    total.as_secs_f64() * 1000.0,
                    reload_dt.as_secs_f64() * 1000.0,
                    drain_dt.as_secs_f64() * 1000.0,
                );
            }
            return;
        }

        let section_allows = self.section_allows_boss_panel(self.section_state.active_index);
        let show_boss_panel = self.show_boss_panel && section_allows;
        let show_checks_panel = self.show_checks_panel && section_allows;
        let show_real_boss_panel = self.show_real_boss_panel && section_allows;
        let timing_snapshot = self.frame_timing.snapshot();
        let atlas = if self.config.use_item_icons && self.icon_atlas.is_loaded() {
            Some(&self.icon_atlas)
        } else {
            None
        };

        let t2 = Instant::now();
        render_overlay(
            ui,
            &self.config,
            &self.view_model,
            atlas,
            &self.font_map,
            self.layout.as_ref(),
            self.section_state.active_index,
            &mut self.hud_drag,
            show_boss_panel,
            &mut self.boss_panel,
            show_checks_panel,
            &mut self.checks_panel,
            show_real_boss_panel,
            &mut self.real_boss_panel,
            Some(&timing_snapshot),
        );
        let draw_dt = t2.elapsed();

        let t3 = Instant::now();
        if self.config.keep_overlay_focus {
            let imgui_hovered = ui.is_window_hovered_with_flags(
                WindowHoveredFlags::ANY_WINDOW
                    | WindowHoveredFlags::ALLOW_WHEN_BLOCKED_BY_ACTIVE_ITEM,
            );
            let interactive_visible = show_boss_panel
                || show_checks_panel
                || show_real_boss_panel
                || self.config.show_debug;
            self.set_menu_cursor_if_changed(interactive_visible || imgui_hovered);
        }
        let cursor_dt = t3.elapsed();

        let total = frame_start.elapsed();
        self.frame_timing
            .record(reload_dt, drain_dt, draw_dt, cursor_dt, total);
        if total > Duration::from_millis(2) {
            warn!(
                "Slow overlay frame: {:.2} ms (reload {:.2}, drain {:.2}, draw {:.2}, cursor {:.2})",
                total.as_secs_f64() * 1000.0,
                reload_dt.as_secs_f64() * 1000.0,
                drain_dt.as_secs_f64() * 1000.0,
                draw_dt.as_secs_f64() * 1000.0,
                cursor_dt.as_secs_f64() * 1000.0,
            );
        }
    }

    fn message_filter(&self, io: &imgui::Io) -> MessageFilter {
        if !self.config.keep_overlay_focus {
            return MessageFilter::empty();
        }
        if !self.show_overlay {
            // Cannot mutate `self` here (`&self`); the next `render` tick clears the cursor bit.
            return MessageFilter::empty();
        }

        let mut filter = MessageFilter::empty();
        if io.want_capture_mouse {
            filter |= MessageFilter::InputMouse | MessageFilter::InputRaw;
        }
        if io.want_capture_keyboard || io.want_text_input {
            filter |= MessageFilter::InputKeyboard | MessageFilter::InputRaw;
        }
        filter
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounce_accepts_first_activation() {
        let mut d = HotkeyDebounce::default();
        assert!(d.accept_at(Instant::now()));
    }

    #[test]
    fn debounce_rejects_the_duplicate_two_frames_later() {
        // The spacing measured in the field between spurious repeats of one physical press.
        let mut d = HotkeyDebounce::default();
        let t0 = Instant::now();
        assert!(d.accept_at(t0));
        assert!(!d.accept_at(t0 + Duration::from_millis(33)));
        assert!(!d.accept_at(t0 + Duration::from_millis(66)));
    }

    #[test]
    fn debounce_still_allows_a_deliberate_second_press() {
        let mut d = HotkeyDebounce::default();
        let t0 = Instant::now();
        assert!(d.accept_at(t0));
        assert!(d.accept_at(t0 + Duration::from_millis(200)));
    }

    #[test]
    fn debounce_measures_from_the_accepted_activation_not_the_rejected_one() {
        // A rejected repeat must not extend the window, otherwise holding the key through a burst
        // of repeats would keep the hotkey suppressed indefinitely.
        let mut d = HotkeyDebounce::default();
        let t0 = Instant::now();
        assert!(d.accept_at(t0));
        assert!(!d.accept_at(t0 + Duration::from_millis(100)));
        assert!(d.accept_at(t0 + Duration::from_millis(160)));
    }
}
