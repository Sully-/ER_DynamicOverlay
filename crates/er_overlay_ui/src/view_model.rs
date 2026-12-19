use std::collections::{HashMap, HashSet};

use er_game_state::{
    boss_slot, boss_slot_name, boss_slots, boss_swaps_loaded, bosses_in_region, checks_base_count,
    checks_dlc_count, checks_in_region, checks_region_label_for_subregion, checks_region_names,
    checks_seed_flags_loaded, checks_total_count, effective_flag, english_name_for_model,
    good_by_key, group_names, group_progress, group_size, item_equipped, item_owned,
    item_owned_historic, region_label_for_subregion, region_names, slot_listed, slot_occupant,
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

/// Builds the "real boss" rows: one per boss slot, named after the occupant this seed, killed when
/// the slot's DefeatFlag is set. Without a loaded swap mapping (vanilla / no rando), each slot
/// resolves to its own boss. Multi-boss helpers are included; with a seed mapping they only appear
/// when the companion MSB part still exists (see `boss_swaps.toml` helper presence markers).
fn build_real_boss_rows(source: &dyn GameStateSource) -> (Vec<RealBossRow>, u32, u32, bool) {
    let seed_active = boss_swaps_loaded();
    let mut rows = Vec::with_capacity(boss_slots().len());

    for slot in boss_slots() {
        // User allowlist: delete a [[slot]] from boss_slots.toml to hide this emplacement.
        if !slot_listed(slot.entity_id) {
            continue;
        }
        let occupant = slot_occupant(slot.entity_id);
        // Rando deletes helper MSB parts when a solo boss replaces a multi-boss fight. Presence is
        // recorded in boss_swaps.toml (including boss = self); no entry => hide the helper row.
        if slot.helper && seed_active && occupant.is_none() {
            continue;
        }
        let defeat_flag = occupant
            .as_ref()
            .and_then(|occ| occ.defeat_flag)
            .unwrap_or(slot.defeat_flag);
        let (real_name, swapped) = match occupant {
            Some(occ) => {
                let name = occ
                    .boss_entity
                    .and_then(boss_slot)
                    .map(boss_slot_name)
                    .or_else(|| {
                        occ.model
                            .as_deref()
                            .and_then(english_name_for_model)
                            .map(str::to_string)
                    })
                    .or_else(|| occ.model.clone())
                    .unwrap_or_else(|| boss_slot_name(slot));
                let swapped = match occ.boss_entity {
                    Some(src) => src != slot.entity_id,
                    None => true,
                };
                (name, swapped)
            }
            None => (boss_slot_name(slot), false),
        };

        // First-encounter Adula / Lansseax copies the real fight's replacement, so listing the
        // temp slot would credit the same boss twice. The real encounter still tracks that kill.
        if slot.temp {
            continue;
        }

        rows.push(RealBossRow {
            real_name,
            killed: source.get_flag(defeat_flag),
            swapped,
        });
    }

    rows.sort_by_key(|r| boss_sort_key(&r.real_name));
    let killed = rows.iter().filter(|r| r.killed == Some(true)).count() as u32;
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
    use std::sync::Mutex;

    /// `boss_swaps` / slot names are process-global; serialize tests that mutate them.
    static BOSS_SWAPS_TEST_LOCK: Mutex<()> = Mutex::new(());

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
        let _guard = BOSS_SWAPS_TEST_LOCK.lock().unwrap();
        const MARGIT: u32 = 10000850;
        const RADAGON: u32 = 19000810;
        // Hoarah Loux slot + Godfrey phase slot: Clergyman and Bayle, both die with 11050800.
        const HOARAH: u32 = 11050800;
        const GODFREY_PHASE: u32 = 11050801;
        const CLERGYMAN: u32 = 13000801;
        const BAYLE: u32 = 2054390800;
        const GODRICK: u32 = 10000800;
        const ELDEN_BEAST: u32 = 19000800;
        let path = std::env::temp_dir().join("er_overlay_test_real_boss_swaps.toml");
        std::fs::write(
            &path,
            format!(
                "[slots]\n\
                 {MARGIT} = {{ boss = {RADAGON} }}\n\
                 {HOARAH} = {{ boss = {CLERGYMAN} }}\n\
                 {GODFREY_PHASE} = {{ boss = {BAYLE} }}\n\
                 {GODRICK} = {{ boss = {ELDEN_BEAST} }}\n"
            ),
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&path));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([MARGIT, HOARAH]),
        };
        let (rows, killed, total, seed_active) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        let _ = std::fs::remove_file(&path);

        assert!(seed_active);
        assert_eq!(killed, 3);
        assert_eq!(total as usize, rows.len());
        // First-encounter dragon copies stay hidden: Lansseax is listed once.
        assert_eq!(
            rows.iter()
                .filter(|r| r.real_name.contains("Lansseax"))
                .count(),
            1
        );
        let radagon = rows
            .iter()
            .find(|r| r.real_name == "Radagon of the Golden Order")
            .expect("Radagon row");
        assert_eq!(radagon.killed, Some(true));
        assert!(radagon.swapped);
        assert!(!rows.iter().any(|r| r.real_name.contains("Margit")));

        for name in ["Beast Clergyman", "Bayle"] {
            let row = rows
                .iter()
                .find(|r| r.real_name.contains(name))
                .unwrap_or_else(|| panic!("{name} row"));
            assert_eq!(row.killed, Some(true), "{name}");
        }

        // Elden Beast placed elsewhere is a distinct row, not combined with Radagon.
        let beast = rows
            .iter()
            .find(|r| r.real_name == "Elden Beast")
            .expect("Elden Beast row");
        assert_eq!(beast.killed, Some(false));
        assert!(beast.swapped);

        // Helper companions without a boss_swaps.toml presence marker stay hidden.
        assert!(
            !rows
                .iter()
                .any(|r| r.real_name == "Cleanrot Knight (Sickle)"),
            "absent Cleanrot Sickle helper must not appear"
        );
    }

    #[test]
    fn real_boss_helper_swap_credits_companion_on_owner_flag() {
        let _guard = BOSS_SWAPS_TEST_LOCK.lock().unwrap();
        const CLEANROT_ARENA: u32 = 31200800;
        const CLEANROT_SICKLE: u32 = 31200801;
        const WATCHDOG_SCEPTER: u32 = 30140801;
        let path = std::env::temp_dir().join("er_overlay_test_real_boss_helper_swaps.toml");
        // Sickle slot occupied by Watchdog (swapboss) on another arena; other helpers omitted.
        const HOST_FLAG: u32 = 30010800;
        std::fs::write(
            &path,
            format!(
                "[slots]\n\
                 {CLEANROT_SICKLE} = {{ boss = {WATCHDOG_SCEPTER}, flag = {HOST_FLAG} }}\n\
                 {CLEANROT_ARENA} = {{ boss = {CLEANROT_ARENA} }}\n"
            ),
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&path));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([HOST_FLAG]),
        };
        let (rows, killed, _total, seed_active) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        let _ = std::fs::remove_file(&path);

        assert!(seed_active);
        let watchdog = rows
            .iter()
            .find(|r| r.real_name == "Erdtree Burial Watchdog (Scepter)")
            .expect("swapped Watchdog helper row");
        assert_eq!(watchdog.killed, Some(true));
        assert!(watchdog.swapped);
        let cleanrot = rows
            .iter()
            .find(|r| r.real_name == "Cleanrot Knight (Spear)")
            .expect("Cleanrot owner row");
        assert_eq!(cleanrot.killed, Some(false));
        assert!(
            !rows
                .iter()
                .any(|r| r.real_name == "Putrid Crystalian (Ringblade)"),
            "helper without presence marker must be hidden"
        );
        assert!(
            !rows
                .iter()
                .any(|r| r.real_name == "Cleanrot Knight (Sickle)"),
            "vanilla Sickle name replaced by Watchdog"
        );
        assert!(killed >= 1);
    }

    /// Player report: the Mad Pumpkin Head Duo placed in the Mimic Tear arena, with swapboss giving
    /// it the Omenkiller as companion. Killing the duo must tick both bodies. The two `[slots]`
    /// lines are taken verbatim from a generated seed (v0.12.2, seed 109, duo forced on Mimic Tear).
    #[test]
    fn real_boss_swapped_companion_in_mimic_arena_ticks_with_the_duo() {
        let _guard = BOSS_SWAPS_TEST_LOCK.lock().unwrap();
        er_game_state::reset_boss_slot_names_to_embedded("en");
        const MIMIC_ARENA: u32 = 12020850;
        let path = std::env::temp_dir().join("er_overlay_test_real_boss_mimic_pumpkins.toml");
        std::fs::write(
            &path,
            "[slots]\n\
             12020850 = { boss = 1048400800 }\n\
             1048400801 = { boss = 31180801, flag = 12020850 }\n",
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&path));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([MIMIC_ARENA]),
        };
        let (rows, _killed, _total, _seed_active) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        let _ = std::fs::remove_file(&path);

        let pumpkin = rows
            .iter()
            .find(|r| r.real_name == "Mad Pumpkin Head (Hammer)")
            .expect("Pumpkin Head owner row");
        assert_eq!(pumpkin.killed, Some(true));
        assert!(pumpkin.swapped);
        assert!(
            rows.iter()
                .any(|r| r.real_name == "Omenkiller" && r.swapped && r.killed == Some(true)),
            "swapped Omenkiller companion must tick with the Mimic Tear arena flag"
        );
        assert!(
            !rows
                .iter()
                .any(|r| r.real_name == "Mad Pumpkin Head (Flail)"),
            "the Flail was swapped out, so it must not be listed"
        );
    }

    #[test]
    fn real_boss_omitted_toml_slot_is_not_listed() {
        let _guard = BOSS_SWAPS_TEST_LOCK.lock().unwrap();
        er_game_state::reset_boss_slot_names_to_embedded("en");
        const GODRICK: u32 = 10000800;
        const MARGIT: u32 = 10000850;
        let path = std::env::temp_dir().join("er_overlay_test_f10_allowlist.toml");
        // Full embedded allowlist minus Margit's emplacement.
        let mut body = String::from("# test allowlist\n");
        for slot in er_game_state::boss_slots() {
            if slot.entity_id == MARGIT {
                continue;
            }
            let name = er_game_state::boss_slot_name(slot);
            body.push_str(&format!(
                "[[slot]]\nid = {}\nname = \"\"\"{name}\"\"\"\n\n",
                slot.entity_id
            ));
        }
        std::fs::write(&path, &body).unwrap();
        assert!(er_game_state::load_boss_slot_names_from_path("en", &path));
        assert!(!er_game_state::slot_listed(MARGIT));
        assert!(er_game_state::slot_listed(GODRICK));

        // Margit arena occupied by Radagon — host slot excluded, so no empty row.
        const RADAGON: u32 = 19000810;
        let swaps = std::env::temp_dir().join("er_overlay_test_f10_allowlist_swaps.toml");
        std::fs::write(
            &swaps,
            format!("[slots]\n{MARGIT} = {{ boss = {RADAGON} }}\n"),
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&swaps));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([MARGIT]),
        };
        let (rows, _killed, total, _) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        er_game_state::reset_boss_slot_names_to_embedded("en");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&swaps);

        assert!(!rows.iter().any(|r| r.real_name.contains("Margit")));
        // Excluded host slot: Radagon-in-Margit must not appear as a killed swapped row.
        assert!(!rows
            .iter()
            .any(|r| { r.real_name.contains("Radagon") && r.swapped && r.killed == Some(true) }));
        assert!(total < er_game_state::boss_slots().len() as u32);
    }

    #[test]
    fn real_boss_excluded_source_still_names_swapped_occupant() {
        let _guard = BOSS_SWAPS_TEST_LOCK.lock().unwrap();
        er_game_state::reset_boss_slot_names_to_embedded("en");
        const CLEANROT_ARENA: u32 = 31200800;
        const CLEANROT_SICKLE: u32 = 31200801;
        const WATCHDOG_SCEPTER: u32 = 30140801;
        // List host slots but omit Watchdog's home id from the allowlist.
        let path = std::env::temp_dir().join("er_overlay_test_f10_fallback_names.toml");
        let mut body = String::new();
        for slot in er_game_state::boss_slots() {
            if slot.entity_id == WATCHDOG_SCEPTER {
                continue;
            }
            let name = er_game_state::boss_slot_name(slot);
            body.push_str(&format!(
                "[[slot]]\nid = {}\nname = \"\"\"{name}\"\"\"\n\n",
                slot.entity_id
            ));
        }
        std::fs::write(&path, &body).unwrap();
        assert!(er_game_state::load_boss_slot_names_from_path("en", &path));

        let swaps = std::env::temp_dir().join("er_overlay_test_f10_fallback_swaps.toml");
        std::fs::write(
            &swaps,
            format!(
                "[slots]\n\
                 {CLEANROT_SICKLE} = {{ boss = {WATCHDOG_SCEPTER} }}\n\
                 {CLEANROT_ARENA} = {{ boss = {CLEANROT_ARENA} }}\n"
            ),
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&swaps));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([CLEANROT_ARENA]),
        };
        let (rows, _, _, _) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        er_game_state::reset_boss_slot_names_to_embedded("en");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&swaps);

        let watchdog = rows
            .iter()
            .find(|r| r.real_name == "Erdtree Burial Watchdog (Scepter)")
            .expect("occupant named via embedded fallback");
        assert_eq!(watchdog.killed, Some(true));
        assert!(watchdog.swapped);
    }

    #[test]
    fn swapped_first_encounter_dragon_copies_are_not_listed() {
        let _guard = BOSS_SWAPS_TEST_LOCK.lock().unwrap();
        const ADULA_REAL: u32 = 1034420800;
        const ADULA_TEMP: u32 = 1034500800;
        const LANSSEAX_REAL: u32 = 1041520800;
        const LANSSEAX_TEMP: u32 = 1037510800;
        const EKZYKES: u32 = 1048370800;
        const AGHEEL: u32 = 1043360800;
        const GODRICK: u32 = 10000800;
        const MARGIT: u32 = 10000850;
        let path = std::env::temp_dir().join("er_overlay_test_temp_dragon_copies.toml");
        // The randomizer copies the real Adula / Lansseax replacement onto the first-encounter slot.
        // Move Ekzykes / Agheel out of their home arenas so each name can appear only once.
        std::fs::write(
            &path,
            format!(
                "[slots]\n\
                 {ADULA_REAL} = {{ boss = {EKZYKES} }}\n\
                 {ADULA_TEMP} = {{ boss = {EKZYKES} }}\n\
                 {LANSSEAX_REAL} = {{ boss = {AGHEEL} }}\n\
                 {LANSSEAX_TEMP} = {{ boss = {AGHEEL} }}\n\
                 {EKZYKES} = {{ boss = {GODRICK} }}\n\
                 {AGHEEL} = {{ boss = {MARGIT} }}\n"
            ),
        )
        .unwrap();
        assert!(er_game_state::load_boss_swaps_from_path(&path));

        let source = FlagSource {
            inner: MockGameState::default(),
            set_flags: HashSet::from([ADULA_TEMP, LANSSEAX_TEMP]),
        };
        let (rows, killed, _total, seed_active) = build_real_boss_rows(&source);
        er_game_state::clear_boss_swaps();
        let _ = std::fs::remove_file(&path);

        assert!(seed_active);
        assert_eq!(
            rows.iter()
                .filter(|r| r.real_name.contains("Ekzykes"))
                .count(),
            1
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r.real_name.contains("Agheel"))
                .count(),
            1
        );
        let ekzykes = rows
            .iter()
            .find(|r| r.real_name.contains("Ekzykes"))
            .expect("Ekzykes row");
        let agheel = rows
            .iter()
            .find(|r| r.real_name.contains("Agheel"))
            .expect("Agheel row");
        // Killing only the first-encounter copy must not tick the real encounter.
        assert_eq!(ekzykes.killed, Some(false));
        assert_eq!(agheel.killed, Some(false));
        assert_eq!(killed, 0);
    }
}
