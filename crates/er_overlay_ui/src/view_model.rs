use std::collections::{HashMap, HashSet};

use er_game_state::{
    arena_refs, boss_alias_name, boss_entries_full, boss_swaps_loaded, bosses_in_region,
    checks_base_count, checks_dlc_count, checks_in_region, checks_region_label_for_subregion,
    checks_region_names, checks_seed_flags_loaded, checks_total_count, effective_flag,
    english_boss_for_model, good_by_key, group_names, group_progress, group_size, item_equipped,
    item_owned, item_owned_historic, region_label_for_subregion, region_names, swap_for_flag,
    CheckEntry, GameStateSource,
};
use er_overlay_common::{
    BossPanelScope, ChallengeSnapshot, GameStateDiagnostics, GameTime, TrackKind,
};

use crate::metric_registry::MetricValue;

#[derive(Debug, Clone)]
pub struct TrackedEntryRow {
    pub name: String,
    pub kind: TrackKind,
    pub icon_key: String,
    /// Optional display cap for a countable good (e.g. scadutree → "N/50").
    pub max: Option<u32>,
    /// Present when the layout requests equipped tracking for this good key.
    pub equipped: Option<bool>,
}

/// Owned / total members of an aggregate group (e.g. great runes).
#[derive(Debug, Clone, Copy)]
pub struct GroupValue {
    pub owned: Option<u32>,
    pub total: u32,
}

#[derive(Debug, Clone)]
pub struct BossPanelRow {
    pub name: String,
    pub place: Option<String>,
    pub killed: Option<bool>,
    pub dlc: bool,
    /// Preformatted ImGui checkbox label (`Name` or `Name [DLC]`).
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct BossPanelSection {
    pub region: String,
    pub is_current: bool,
    pub bosses: Vec<BossPanelRow>,
    pub killed: u32,
    pub total: u32,
    /// Preformatted header (`Region (k/t)`).
    pub header: String,
}

/// A row in the "real bosses" panel: a boss actually placed in some arena this seed (enemy
/// randomizer), killed when that arena's defeat flag is set.
#[derive(Debug, Clone)]
pub struct RealBossRow {
    /// Localized name of the boss actually placed in the arena this seed.
    pub real_name: String,
    /// Kill state, read from the hosting arena's defeat flag (same flag the checklist uses).
    pub killed: Option<bool>,
    /// Whether the boss sits in another boss's arena (an actual randomizer swap).
    pub swapped: bool,
}

#[derive(Debug, Clone)]
pub struct CheckPanelRow {
    pub name: String,
    pub place: Option<String>,
    pub done: Option<bool>,
    /// `false` for a dynamic check that is untraceable this seed (its lot holds a flagless item).
    pub traceable: bool,
    pub dlc: bool,
    /// Preformatted ImGui label (`Name` or `Name [DLC]`).
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct CheckPanelSection {
    pub region: String,
    pub is_current: bool,
    pub rows: Vec<CheckPanelRow>,
    /// Validated traceable checks.
    pub done: u32,
    /// Traceable checks (denominator; untraceable rows are listed but excluded).
    pub total: u32,
    /// Preformatted header (`Region (d/t)`).
    pub header: String,
}

/// Controls which expensive panel sections the worker rebuilds each tick.
#[derive(Debug, Clone, Copy)]
pub struct ViewModelBuildOptions {
    pub build_boss_panel: bool,
    pub build_checks_panel: bool,
    pub build_real_boss_panel: bool,
}

impl Default for ViewModelBuildOptions {
    fn default() -> Self {
        Self {
            build_boss_panel: true,
            build_checks_panel: true,
            build_real_boss_panel: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OverlayViewModel {
    pub igt: Option<GameTime>,
    pub bosses_killed: Option<u32>,
    pub bosses_total: u32,
    pub deaths: Option<u32>,
    pub ng_cycle: Option<u32>,
    pub scadutree_blessing: Option<u32>,
    pub groups: HashMap<String, GroupValue>,
    pub tracked_by_key: HashMap<String, TrackedEntryRow>,
    pub diagnostics: GameStateDiagnostics,
    pub current_subregion_id: Option<u32>,
    pub current_region: Option<String>,
    pub boss_panel_scope: BossPanelScope,
    pub boss_panel_sections: Vec<BossPanelSection>,
    pub boss_panel_killed: u32,
    pub boss_panel_total: u32,
    /// Preformatted boss panel title line.
    pub boss_panel_title: String,
    pub checks_panel_scope: BossPanelScope,
    pub checks_panel_sections: Vec<CheckPanelSection>,
    pub checks_panel_done: u32,
    pub checks_panel_total: u32,
    pub checks_done: u32,
    pub checks_total: u32,
    pub checks_base_done: u32,
    pub checks_base_total: u32,
    pub checks_dlc_done: u32,
    pub checks_dlc_total: u32,
    pub checks_current_region: Option<String>,
    /// Preformatted checks panel title line.
    pub checks_panel_title: String,
    /// Whether a per-seed flag mapping is loaded (regulation parsed). Surfaced in the panel.
    pub checks_seed_active: bool,
    /// Real bosses (enemy randomizer), sorted by boss name.
    pub real_boss_rows: Vec<RealBossRow>,
    pub real_boss_killed: u32,
    pub real_boss_total: u32,
    /// Whether a per-seed boss-swap mapping is loaded (rando MSBs parsed).
    pub real_boss_seed_active: bool,
    pub challenge: ChallengeSnapshot,
    /// Latest reading of every accepted plugin metric. Empty when no plugin is loaded.
    /// Built-in metrics, groups and tracked goods always win over a plugin id.
    pub plugin_metrics: HashMap<String, MetricValue>,
}

impl OverlayViewModel {
    pub fn tracked(&self, key: &str) -> Option<&TrackedEntryRow> {
        self.tracked_by_key.get(key)
    }

    pub fn group(&self, name: &str) -> Option<&GroupValue> {
        self.groups.get(name)
    }
}

fn dlc_label(name: &str, dlc: bool) -> String {
    if dlc {
        format!("{name} [DLC]")
    } else {
        name.to_string()
    }
}

fn region_header(region: &str, done: u32, total: u32) -> String {
    format!("{region} ({done}/{total})")
}

fn boss_rows_for_region(
    source: &dyn GameStateSource,
    region: &str,
) -> (Vec<BossPanelRow>, u32, u32) {
    let mut rows = Vec::new();
    let mut killed = 0u32;
    for boss in bosses_in_region(region) {
        let is_killed = source.get_flag(boss.flag_id);
        if is_killed == Some(true) {
            killed += 1;
        }
        rows.push(BossPanelRow {
            label: dlc_label(&boss.name, boss.dlc),
            name: boss.name.clone(),
            place: boss.place.clone(),
            killed: is_killed,
            dlc: boss.dlc,
        });
    }
    let total = rows.len() as u32;
    (rows, killed, total)
}

fn build_boss_panel_sections(
    source: &dyn GameStateSource,
    scope: BossPanelScope,
    current_region: Option<&str>,
) -> (Vec<BossPanelSection>, u32, u32) {
    match scope {
        BossPanelScope::CurrentRegion => {
            if let Some(region) = current_region {
                let (bosses, killed, total) = boss_rows_for_region(source, region);
                let section = BossPanelSection {
                    header: region_header(region, killed, total),
                    region: region.to_string(),
                    is_current: true,
                    bosses,
                    killed,
                    total,
                };
                (vec![section], killed, total)
            } else {
                // Unknown map id — fall back to the full checklist instead of an empty panel.
                build_all_region_sections(source, current_region)
            }
        }
        BossPanelScope::AllRegions => build_all_region_sections(source, current_region),
    }
}

fn build_all_region_sections(
    source: &dyn GameStateSource,
    current_region: Option<&str>,
) -> (Vec<BossPanelSection>, u32, u32) {
    let mut sections = Vec::new();
    let mut killed_total = 0u32;
    let mut boss_total = 0u32;

    for region in region_names() {
        let (bosses, killed, total) = boss_rows_for_region(source, &region);
        if bosses.is_empty() {
            continue;
        }
        killed_total += killed;
        boss_total += total;
        sections.push(BossPanelSection {
            header: region_header(&region, killed, total),
            region: region.clone(),
            is_current: matches!(current_region, Some(r) if r == region),
            bosses,
            killed,
            total,
        });
    }

    (sections, killed_total, boss_total)
}

/// Sort key ignoring the checklist's leading `[n] ` tag, so rows sort by the boss name itself.
fn boss_sort_key(name: &str) -> String {
    let bare = name
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "))
        .map_or(name, |(_, bare)| bare);
    bare.to_lowercase()
}

/// Builds the "real boss" rows: for each checklist arena, the boss actually placed there this seed,
/// killed when the arena's defeat flag is set. Without a loaded swap mapping (vanilla / no rando),
/// each arena resolves to its own boss, so the list is still a useful name-sorted checklist.
fn build_real_boss_rows(source: &dyn GameStateSource) -> (Vec<RealBossRow>, u32, u32, bool) {
    let table = boss_entries_full();
    let name_by_flag: HashMap<u32, &str> = table
        .bosses
        .iter()
        .map(|b| (b.flag_id, b.name.as_str()))
        .collect();
    let seed_active = boss_swaps_loaded();

    let mut rows = Vec::with_capacity(arena_refs().len());
    let mut killed = 0u32;
    for aref in arena_refs() {
        let is_killed = source.get_flag(aref.flag_id);
        if is_killed == Some(true) {
            killed += 1;
        }
        let arena_name = name_by_flag
            .get(&aref.flag_id)
            .map(|s| s.to_string())
            .unwrap_or_else(|| aref.boss_en.clone());

        let (real_name, swapped) = match swap_for_flag(aref.flag_id) {
            Some(entry) => {
                // The companion has already disambiguated humanoids (c0000) via CharaInitID into a
                // source arena flag.
                let name = entry
                    .boss_flag
                    .and_then(|f| {
                        name_by_flag
                            .get(&f)
                            .map(|s| s.to_string())
                            // Source-only aliases (phase/component bosses) aren't in the checklist.
                            .or_else(|| boss_alias_name(f))
                    })
                    .or_else(|| {
                        entry
                            .model
                            .as_deref()
                            .and_then(english_boss_for_model)
                            .map(str::to_string)
                    })
                    .or_else(|| entry.model.clone())
                    .unwrap_or(arena_name);
                (name, entry.swapped)
            }
            None => (arena_name, false),
        };

        rows.push(RealBossRow {
            real_name,
            killed: is_killed,
            swapped,
        });
    }

    rows.sort_by_key(|r| boss_sort_key(&r.real_name));
    let total = rows.len() as u32;
    (rows, killed, total, seed_active)
}

fn check_rows_for_region(
    source: &dyn GameStateSource,
    region: &str,
) -> (Vec<CheckPanelRow>, u32, u32) {
    let mut rows = Vec::new();
    let mut done = 0u32;
    let mut traceable_total = 0u32;
    for check in checks_in_region(region) {
        let (done_state, traceable) = check_done_state(source, &check);
        if traceable {
            traceable_total += 1;
        }
        if done_state == Some(true) {
            done += 1;
        }
        rows.push(CheckPanelRow {
            label: dlc_label(&check.name, check.dlc),
            name: check.name.clone(),
            place: check.place.clone(),
            done: done_state,
            traceable,
            dlc: check.dlc,
        });
    }
    (rows, done, traceable_total)
}

fn check_done_state(source: &dyn GameStateSource, check: &CheckEntry) -> (Option<bool>, bool) {
    match effective_flag(check) {
        Some(flag) => (source.get_flag(flag), true),
        None => (None, false),
    }
}

fn build_all_checks_progress(source: &dyn GameStateSource) -> (u32, u32) {
    let mut done_total = 0u32;
    let mut checks_total = 0u32;

    for region in checks_region_names() {
        for check in checks_in_region(&region) {
            let (done_state, traceable) = check_done_state(source, &check);
            if traceable {
                checks_total += 1;
            }
            if done_state == Some(true) {
                done_total += 1;
            }
        }
    }

    (done_total, checks_total)
}

/// done/total (traceable only) for base-game and DLC checks, in a single walk.
fn build_split_checks_progress(source: &dyn GameStateSource) -> (u32, u32, u32, u32) {
    let (mut base_done, mut base_total, mut dlc_done, mut dlc_total) = (0u32, 0u32, 0u32, 0u32);

    for region in checks_region_names() {
        for check in checks_in_region(&region) {
            let (done_state, traceable) = check_done_state(source, &check);
            let (done, total) = if check.dlc {
                (&mut dlc_done, &mut dlc_total)
            } else {
                (&mut base_done, &mut base_total)
            };
            if traceable {
                *total += 1;
            }
            if done_state == Some(true) {
                *done += 1;
            }
        }
    }

    (base_done, base_total, dlc_done, dlc_total)
}

fn build_checks_panel_sections(
    source: &dyn GameStateSource,
    scope: BossPanelScope,
    current_region: Option<&str>,
) -> (Vec<CheckPanelSection>, u32, u32) {
    match scope {
        BossPanelScope::CurrentRegion => {
            if let Some(region) = current_region {
                let (rows, done, total) = check_rows_for_region(source, region);
                let section = CheckPanelSection {
                    header: region_header(region, done, total),
                    region: region.to_string(),
                    is_current: true,
                    rows,
                    done,
                    total,
                };
                (vec![section], done, total)
            } else {
                build_all_check_sections(source, current_region)
            }
        }
        BossPanelScope::AllRegions => build_all_check_sections(source, current_region),
    }
}

fn build_all_check_sections(
    source: &dyn GameStateSource,
    current_region: Option<&str>,
) -> (Vec<CheckPanelSection>, u32, u32) {
    let mut sections = Vec::new();
    let mut done_total = 0u32;
    let mut checks_total = 0u32;

    for region in checks_region_names() {
        let (rows, done, total) = check_rows_for_region(source, &region);
        if rows.is_empty() {
            continue;
        }
        done_total += done;
        checks_total += total;
        sections.push(CheckPanelSection {
            header: region_header(&region, done, total),
            region: region.clone(),
            is_current: matches!(current_region, Some(r) if r == region),
            rows,
            done,
            total,
        });
    }

    (sections, done_total, checks_total)
}

fn format_boss_panel_title(
    scope: BossPanelScope,
    sections: &[BossPanelSection],
    killed: u32,
    total: u32,
    current_region: Option<&str>,
) -> String {
    match scope {
        BossPanelScope::CurrentRegion => sections
            .first()
            .map(|s| s.header.clone())
            .unwrap_or_else(|| "Bosses".to_string()),
        BossPanelScope::AllRegions => format!(
            "Bosses {killed}/{total} - region: {}",
            current_region.unwrap_or("?")
        ),
    }
}

fn format_checks_panel_title(
    scope: BossPanelScope,
    sections: &[CheckPanelSection],
    done: u32,
    total: u32,
    current_region: Option<&str>,
    seed_active: bool,
) -> String {
    let seed = if seed_active { " [seed]" } else { "" };
    match scope {
        BossPanelScope::CurrentRegion => sections
            .first()
            .map(|s| format!("{}{seed}", s.header))
            .unwrap_or_else(|| format!("Checks{seed}")),
        BossPanelScope::AllRegions => format!(
            "Checks {done}/{total} - region: {}{seed}",
            current_region.unwrap_or("?")
        ),
    }
}

pub fn empty_view_model(
    boss_panel_scope: BossPanelScope,
    checks_panel_scope: BossPanelScope,
) -> OverlayViewModel {
    let bosses_total = er_game_state::bosses_total_count() as u32;
    let checks_total = checks_total_count() as u32;
    OverlayViewModel {
        igt: None,
        bosses_killed: None,
        bosses_total,
        deaths: None,
        ng_cycle: None,
        scadutree_blessing: None,
        groups: HashMap::new(),
        tracked_by_key: HashMap::new(),
        diagnostics: GameStateDiagnostics::default(),
        current_subregion_id: None,
        current_region: None,
        boss_panel_scope,
        boss_panel_sections: Vec::new(),
        boss_panel_killed: 0,
        boss_panel_total: bosses_total,
        boss_panel_title: "Bosses".to_string(),
        checks_panel_scope,
        checks_panel_sections: Vec::new(),
        checks_panel_done: 0,
        checks_panel_total: 0,
        checks_done: 0,
        checks_total,
        checks_base_done: 0,
        checks_base_total: checks_base_count() as u32,
        checks_dlc_done: 0,
        checks_dlc_total: checks_dlc_count() as u32,
        checks_current_region: None,
        checks_panel_title: "Checks".to_string(),
        checks_seed_active: false,
        real_boss_rows: Vec::new(),
        real_boss_killed: 0,
        real_boss_total: bosses_total,
        real_boss_seed_active: false,
        challenge: ChallengeSnapshot::default(),
        plugin_metrics: HashMap::new(),
    }
}

/// Builds the view model. `referenced_keys` are the good keys / metric refs used by the active
/// layout (from `LayoutConfig::collect_data_refs`); only those goods are resolved against the
/// inventory. Aggregate groups are always resolved (there are few, with few members).
#[allow(clippy::too_many_arguments)]
pub fn build_view_model(
    source: &dyn GameStateSource,
    referenced_keys: &[String],
    equipped_keys: &HashSet<String>,
    historic_keys: &HashSet<String>,
    boss_panel_scope: BossPanelScope,
    checks_panel_scope: BossPanelScope,
    challenge: ChallengeSnapshot,
) -> OverlayViewModel {
    build_view_model_with(
        source,
        referenced_keys,
        equipped_keys,
        historic_keys,
        boss_panel_scope,
        checks_panel_scope,
        challenge,
        ViewModelBuildOptions::default(),
    )
}

/// Like [`build_view_model`], but can skip building closed panel section lists.
#[allow(clippy::too_many_arguments)]
pub fn build_view_model_with(
    source: &dyn GameStateSource,
    referenced_keys: &[String],
    equipped_keys: &HashSet<String>,
    historic_keys: &HashSet<String>,
    boss_panel_scope: BossPanelScope,
    checks_panel_scope: BossPanelScope,
    challenge: ChallengeSnapshot,
    options: ViewModelBuildOptions,
) -> OverlayViewModel {
    let mut tracked_by_key = HashMap::new();
    for key in referenced_keys {
        let Some(good) = good_by_key(key) else {
            continue;
        };
        let kind = if good.countable {
            TrackKind::Countable {
                count: source.get_goods_quantity(good.item_id),
            }
        } else {
            let acquired = if historic_keys.contains(key) {
                item_owned_historic(source, &good)
            } else {
                item_owned(source, &good)
            };
            TrackKind::Unique { acquired }
        };
        let equipped = if equipped_keys.contains(key) {
            item_equipped(source, &good)
        } else {
            None
        };
        tracked_by_key.insert(
            good.key.clone(),
            TrackedEntryRow {
                name: good.name,
                kind,
                icon_key: good.key,
                max: good.max,
                equipped,
            },
        );
    }

    let mut groups = HashMap::new();
    for name in group_names() {
        let total = group_size(&name);
        let owned = group_progress(source, &name).map(|(owned, _)| owned);
        groups.insert(name, GroupValue { owned, total });
    }

    let current_subregion_id = source.get_current_subregion_id();
    let current_region = current_subregion_id.and_then(region_label_for_subregion);

    let (boss_panel_sections, boss_panel_killed, boss_panel_total) = if options.build_boss_panel {
        build_boss_panel_sections(source, boss_panel_scope, current_region.as_deref())
    } else {
        (Vec::new(), 0, source.bosses_total())
    };
    let boss_panel_title = format_boss_panel_title(
        boss_panel_scope,
        &boss_panel_sections,
        boss_panel_killed,
        boss_panel_total,
        current_region.as_deref(),
    );

    let checks_current_region = current_subregion_id.and_then(checks_region_label_for_subregion);
    let need_checks_metric = referenced_keys.iter().any(|k| k == "checks");
    let need_checks_split = referenced_keys
        .iter()
        .any(|k| k == "checks_base" || k == "checks_dlc");
    let (checks_panel_sections, checks_panel_done, checks_panel_total) = if options
        .build_checks_panel
    {
        build_checks_panel_sections(source, checks_panel_scope, checks_current_region.as_deref())
    } else {
        (Vec::new(), 0, 0)
    };

    let (checks_done, checks_total) = if options.build_checks_panel {
        match checks_panel_scope {
            // All-regions panel already walked every check — reuse those totals.
            BossPanelScope::AllRegions => (checks_panel_done, checks_panel_total),
            BossPanelScope::CurrentRegion => build_all_checks_progress(source),
        }
    } else if need_checks_metric {
        build_all_checks_progress(source)
    } else {
        (0, checks_total_count() as u32)
    };

    let (checks_base_done, checks_base_total, checks_dlc_done, checks_dlc_total) =
        if need_checks_split {
            build_split_checks_progress(source)
        } else {
            (0, checks_base_count() as u32, 0, checks_dlc_count() as u32)
        };

    let checks_seed_active = checks_seed_flags_loaded();
    let checks_panel_title = format_checks_panel_title(
        checks_panel_scope,
        &checks_panel_sections,
        checks_panel_done,
        checks_panel_total,
        checks_current_region.as_deref(),
        checks_seed_active,
    );

    let (real_boss_rows, real_boss_killed, real_boss_total, real_boss_seed_active) =
        if options.build_real_boss_panel {
            build_real_boss_rows(source)
        } else {
            (Vec::new(), 0, source.bosses_total(), boss_swaps_loaded())
        };

    OverlayViewModel {
        igt: source.get_igt(),
        bosses_killed: source.get_killed_boss_count(),
        bosses_total: source.bosses_total(),
        deaths: source.get_death_count(),
        ng_cycle: source.get_ng_cycle(),
        scadutree_blessing: source.get_scadutree_blessing(),
        groups,
        tracked_by_key,
        diagnostics: source.get_status(),
        current_subregion_id,
        current_region,
        boss_panel_scope,
        boss_panel_sections,
        boss_panel_killed,
        boss_panel_total,
        boss_panel_title,
        checks_panel_scope,
        checks_panel_sections,
        checks_panel_done,
        checks_panel_total,
        checks_done,
        checks_total,
        checks_base_done,
        checks_base_total,
        checks_dlc_done,
        checks_dlc_total,
        checks_current_region,
        checks_panel_title,
        checks_seed_active,
        real_boss_rows,
        real_boss_killed,
        real_boss_total,
        real_boss_seed_active,
        challenge,
        plugin_metrics: HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use er_game_state::mock::MockGameState;

    #[test]
    fn current_region_scope_filters_bosses() {
        let mock = MockGameState::default();
        let vm = build_view_model(
            &mock,
            &[],
            &HashSet::new(),
            &HashSet::new(),
            BossPanelScope::CurrentRegion,
            BossPanelScope::CurrentRegion,
            ChallengeSnapshot::default(),
        );
        assert_eq!(vm.boss_panel_sections.len(), 1);
        assert_eq!(vm.boss_panel_sections[0].region, "Limgrave");
    }

    #[test]
    fn all_regions_scope_lists_every_region() {
        let mock = MockGameState::default();
        let vm = build_view_model(
            &mock,
            &[],
            &HashSet::new(),
            &HashSet::new(),
            BossPanelScope::AllRegions,
            BossPanelScope::AllRegions,
            ChallengeSnapshot::default(),
        );
        assert!(vm.boss_panel_sections.len() > 1);
        assert_eq!(
            vm.boss_panel_total,
            er_game_state::bosses_total_count() as u32
        );
        assert!(vm.boss_panel_sections.iter().any(|s| s.is_current));
    }

    /// Mock whose event flags are driven by a set, everything else delegated to `MockGameState`.
    struct FlagSource {
        inner: MockGameState,
        set_flags: HashSet<u32>,
    }

    impl GameStateSource for FlagSource {
        fn get_igt(&self) -> Option<GameTime> {
            self.inner.get_igt()
        }
        fn get_death_count(&self) -> Option<u32> {
            self.inner.get_death_count()
        }
        fn get_ng_cycle(&self) -> Option<u32> {
            self.inner.get_ng_cycle()
        }
        fn get_scadutree_blessing(&self) -> Option<u32> {
            self.inner.get_scadutree_blessing()
        }
        fn get_killed_boss_count(&self) -> Option<u32> {
            self.inner.get_killed_boss_count()
        }
        fn get_goods_quantity(&self, item_id: u32) -> Option<u32> {
            self.inner.get_goods_quantity(item_id)
        }
        fn has_item(&self, item_id: u32, category: er_game_state::ItemKind) -> Option<bool> {
            self.inner.has_item(item_id, category)
        }
        fn is_item_equipped(
            &self,
            item_id: u32,
            category: er_game_state::ItemKind,
        ) -> Option<bool> {
            self.inner.is_item_equipped(item_id, category)
        }
        fn get_flag(&self, flag_id: u32) -> Option<bool> {
            Some(self.set_flags.contains(&flag_id))
        }
        fn get_current_subregion_id(&self) -> Option<u32> {
            self.inner.get_current_subregion_id()
        }
        fn get_status(&self) -> GameStateDiagnostics {
            self.inner.get_status()
        }
        fn bosses_total(&self) -> u32 {
            self.inner.bosses_total()
        }
    }

    #[test]
    fn real_boss_killed_in_another_arena_is_marked_by_its_own_name() {
        const MARGIT_ARENA: u32 = 10000850;
        const RADAGON_ALIAS: u32 = 19000810;
        let path = std::env::temp_dir().join("er_overlay_test_real_boss_swaps.toml");
        std::fs::write(
            &path,
            format!("[swaps]\n{MARGIT_ARENA} = {{ boss = {RADAGON_ALIAS}, swapped = true }}\n"),
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&path));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([MARGIT_ARENA]),
        };
        let (rows, killed, _, seed_active) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        let _ = std::fs::remove_file(&path);

        assert!(seed_active);
        assert_eq!(killed, 1);
        let radagon = rows
            .iter()
            .find(|r| r.real_name == "Radagon of the Golden Order")
            .expect("Radagon row");
        assert_eq!(radagon.killed, Some(true));
        assert!(radagon.swapped);
        assert!(!rows.iter().any(|r| r.real_name.contains("Margit")));
    }
}
