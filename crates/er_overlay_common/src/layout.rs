use std::collections::HashSet;
use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::challenge::PbDirection;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GridConfig {
    #[serde(default = "default_columns")]
    pub columns: u32,
    /// Size of one unit (standard square for an icon).
    #[serde(default = "default_unit_size")]
    pub unit_size: f32,
    /// Deprecated: use `unit_size`. If present, overrides unit width.
    #[serde(default)]
    pub cell_width: Option<f32>,
    /// Deprecated: use `unit_size`. If present, overrides unit height.
    #[serde(default)]
    pub cell_height: Option<f32>,
    #[serde(default)]
    pub gap: f32,
    #[serde(default = "default_border_radius")]
    pub border_radius: f32,
    /// Inner padding of the overlay window around the grid (px, before scale).
    #[serde(default = "default_window_padding")]
    pub window_padding: f32,
}

fn default_columns() -> u32 {
    8
}

fn default_unit_size() -> f32 {
    48.0
}

fn default_border_radius() -> f32 {
    6.0
}

fn default_window_padding() -> f32 {
    8.0
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            columns: default_columns(),
            unit_size: default_unit_size(),
            cell_width: None,
            cell_height: None,
            gap: 0.0,
            border_radius: default_border_radius(),
            window_padding: default_window_padding(),
        }
    }
}

impl GridConfig {
    pub fn unit_width(&self) -> f32 {
        self.cell_width.unwrap_or(self.unit_size)
    }

    pub fn unit_height(&self) -> f32 {
        self.cell_height.unwrap_or(self.unit_size)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutStyle {
    #[serde(default = "default_border_default")]
    pub border_default: [u8; 4],
    #[serde(default = "default_border_complete")]
    pub border_complete: [u8; 4],
    #[serde(default = "default_tile_bg")]
    pub tile_bg: [u8; 4],
    /// HUD / boss-panel window background `[r, g, b, a]` (alpha 0 = transparent).
    #[serde(default = "default_window_bg")]
    pub window_bg: [u8; 4],
    /// Draw the outer ImGui window border around the HUD and boss panel.
    #[serde(default = "default_window_border")]
    pub window_border: bool,
    /// Base font size in px. When absent, falls back to `er_overlay.toml` `text_size`.
    #[serde(default)]
    pub text_size: Option<f32>,
    /// HUD / typography scale. When absent, falls back to `er_overlay.toml` `scale`.
    #[serde(default)]
    pub scale: Option<f32>,
    /// Optional UI font: Windows family name (e.g. `"Consolas"`) or a `.ttf`/`.otf`/`.ttc`
    /// path absolute or relative to the overlay DLL. When absent, Segoe UI is used.
    #[serde(default)]
    pub font: Option<String>,
    #[serde(default = "default_label_scale")]
    pub label_scale: f32,
    #[serde(default = "default_value_scale")]
    pub value_scale: f32,
}

fn default_border_default() -> [u8; 4] {
    [100, 100, 110, 200]
}

fn default_border_complete() -> [u8; 4] {
    [60, 200, 90, 255]
}

fn default_tile_bg() -> [u8; 4] {
    [12, 12, 18, 180]
}

fn default_window_bg() -> [u8; 4] {
    [12, 12, 18, 166]
}

fn default_window_border() -> bool {
    true
}

fn default_label_scale() -> f32 {
    0.55
}

fn default_value_scale() -> f32 {
    1.0
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            border_default: default_border_default(),
            border_complete: default_border_complete(),
            tile_bg: default_tile_bg(),
            window_bg: default_window_bg(),
            window_border: default_window_border(),
            text_size: None,
            scale: None,
            font: None,
            label_scale: default_label_scale(),
            value_scale: default_value_scale(),
        }
    }
}

impl LayoutStyle {
    /// Layout `text_size`, or `er_overlay.toml` when the layout omits it.
    pub fn effective_text_size(&self, config: &crate::OverlayConfig) -> f32 {
        self.text_size.unwrap_or(config.text_size)
    }

    /// Layout `scale`, or `er_overlay.toml` when the layout omits it.
    pub fn effective_scale(&self, config: &crate::OverlayConfig) -> f32 {
        self.scale.unwrap_or(config.scale)
    }

    /// ImGui `[r, g, b, a]` window background.
    pub fn window_bg_rgba_f32(&self) -> [f32; 4] {
        [
            self.window_bg[0] as f32 / 255.0,
            self.window_bg[1] as f32 / 255.0,
            self.window_bg[2] as f32 / 255.0,
            self.window_bg[3] as f32 / 255.0,
        ]
    }

    pub fn window_bg_alpha(&self) -> f32 {
        self.window_bg[3] as f32 / 255.0
    }

    pub fn has_window_background(&self) -> bool {
        self.window_bg[3] > 0
    }

    pub fn rgba_f32(c: [u8; 4]) -> [f32; 4] {
        [
            c[0] as f32 / 255.0,
            c[1] as f32 / 255.0,
            c[2] as f32 / 255.0,
            c[3] as f32 / 255.0,
        ]
    }

    pub fn border_default_rgba_f32(&self) -> [f32; 4] {
        Self::rgba_f32(self.border_default)
    }
}

/// Position and size in grid units.
/// `w` / `h` are aliases for `col_span` / `row_span`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TilePosition {
    pub col: u32,
    pub row: u32,
    #[serde(default = "default_span", alias = "w")]
    pub col_span: u32,
    #[serde(default = "default_span", alias = "h")]
    pub row_span: u32,
    /// Draw the tile outline. Defaults to true; set `show_border = false` to hide it.
    #[serde(default = "default_show_border", skip_serializing_if = "is_true")]
    pub show_border: bool,
}

fn default_span() -> u32 {
    1
}

fn default_show_border() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

/// Display cap for count metrics. `Auto` uses the value resolved from game data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetricMax {
    #[default]
    Auto,
    Manual(u32),
}

impl MetricMax {
    pub fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }
}

fn metric_max_is_auto(max: &MetricMax) -> bool {
    max.is_auto()
}

fn pb_direction_is_max(mode: &PbDirection) -> bool {
    matches!(mode, PbDirection::Max)
}

impl Serialize for MetricMax {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Manual(n) => serializer.serialize_u32(*n),
        }
    }
}

impl<'de> Deserialize<'de> for MetricMax {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Str(String),
            Num(u32),
        }

        match Raw::deserialize(deserializer)? {
            Raw::Str(s) if s == "auto" => Ok(Self::Auto),
            Raw::Str(s) => Err(serde::de::Error::custom(format!(
                "metric max must be \"auto\" or a positive integer, got \"{s}\""
            ))),
            Raw::Num(0) => Err(serde::de::Error::custom(
                "metric max must be a positive integer",
            )),
            Raw::Num(n) => Ok(Self::Manual(n)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TileDef {
    /// Counter, time, or aggregate. `metric` is a built-in id (`igt`, `deaths`, `ng_cycle`,
    /// `bosses`, `scadutree_blessing`), an aggregate group name from `goods.toml`, or a single good key (quantity).
    Metric {
        #[serde(default)]
        id: Option<String>,
        metric: String,
        #[serde(flatten)]
        position: TilePosition,
        #[serde(default)]
        label: String,
        #[serde(default)]
        show_max: bool,
        /// Cap shown with `show_max`. `Auto` uses game data; `Manual(n)` overrides the resolved max.
        #[serde(default, skip_serializing_if = "metric_max_is_auto")]
        max: MetricMax,
        /// PNG key in `assets/icons` (e.g. `kindling`). If absent, no icon.
        #[serde(default)]
        icon: Option<String>,
        /// For the `pb` metric only: which metric the personal best is computed on
        /// (e.g. `bosses`, `deaths`). `None` falls back to `bosses`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pb_metric: Option<String>,
        /// For the `pb` metric only: whether the PB keeps the highest or lowest value.
        #[serde(default, skip_serializing_if = "pb_direction_is_max")]
        pb_mode: PbDirection,
        /// Optional per-tile font override (same syntax as `[style].font`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
    },
    /// A tracked good or boss — unique key (`goods.toml` or `bosses.toml`).
    Item {
        #[serde(default)]
        id: Option<String>,
        #[serde(rename = "key")]
        good_key: String,
        #[serde(flatten)]
        position: TilePosition,
        /// When true, highlight the tile border while this item is equipped.
        #[serde(default)]
        track_equipped: bool,
        /// When true, track historical acquisition via the good's vanilla item lot metadata.
        #[serde(default)]
        historic: bool,
        /// Optional per-tile font override (same syntax as `[style].font`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
    },
    /// Decorative text (header, separator…) — no game data.
    Label {
        #[serde(default)]
        id: Option<String>,
        #[serde(flatten)]
        position: TilePosition,
        #[serde(default)]
        label: String,
        /// PNG key in `assets/icons` (e.g. `kindling`). If absent, no icon.
        #[serde(default)]
        icon: Option<String>,
        /// Optional per-tile font override (same syntax as `[style].font`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
    },
}

impl TileDef {
    /// Per-tile font override, if any (trimmed; blank counts as unset).
    pub fn font(&self) -> Option<&str> {
        let raw = match self {
            Self::Metric { font, .. } | Self::Item { font, .. } | Self::Label { font, .. } => {
                font.as_deref()
            }
        };
        raw.map(str::trim).filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutSection {
    pub name: String,
    #[serde(rename = "tile", default)]
    pub tiles: Vec<TileDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutConfig {
    #[serde(default)]
    pub grid: GridConfig,
    #[serde(default)]
    pub style: LayoutStyle,
    #[serde(default)]
    pub default_section: Option<String>,
    /// Flat tile list — forms an implicit `"default"` section when `sections` is empty.
    #[serde(rename = "tile", default)]
    pub tiles: Vec<TileDef>,
    #[serde(default, rename = "section")]
    pub sections: Vec<LayoutSection>,
}

impl LayoutConfig {
    /// Sorts every section's tiles by `(row, col)` for stable draw order.
    pub fn sort_tiles_by_position(&mut self) {
        let key = |t: &TileDef| match t {
            TileDef::Metric { position, .. }
            | TileDef::Item { position, .. }
            | TileDef::Label { position, .. } => (position.row, position.col),
        };
        self.tiles.sort_by_key(key);
        for section in &mut self.sections {
            section.tiles.sort_by_key(key);
        }
    }

    pub fn section_count(&self) -> usize {
        if self.sections.is_empty() {
            if self.tiles.is_empty() {
                0
            } else {
                1
            }
        } else {
            self.sections.len()
        }
    }

    pub fn section_name(&self, index: usize) -> Option<&str> {
        if self.sections.is_empty() {
            if index == 0 && !self.tiles.is_empty() {
                Some("default")
            } else {
                None
            }
        } else {
            self.sections.get(index).map(|s| s.name.as_str())
        }
    }

    pub fn section_index(&self, name: &str) -> Option<usize> {
        if self.sections.is_empty() {
            if name == "default" && !self.tiles.is_empty() {
                Some(0)
            } else {
                None
            }
        } else {
            self.sections.iter().position(|s| s.name == name)
        }
    }

    pub fn resolve_default_section_index(&self, config_default: Option<&str>) -> usize {
        if let Some(name) = config_default {
            if let Some(idx) = self.section_index(name) {
                return idx;
            }
        }
        if let Some(name) = &self.default_section {
            if let Some(idx) = self.section_index(name) {
                return idx;
            }
        }
        0
    }

    /// Clamp `index`, fall back to the default section if it has no tiles.
    pub fn resolve_section_tiles(
        &self,
        mut index: usize,
        config_default: Option<&str>,
    ) -> (usize, &[TileDef]) {
        let count = self.section_count();
        if count == 0 {
            return (0, &[]);
        }
        if index >= count {
            index = 0;
        }
        let tiles = self.tiles_for_section(index);
        if tiles.is_empty() {
            index = self
                .resolve_default_section_index(config_default)
                .min(count - 1);
            return (index, self.tiles_for_section(index));
        }
        (index, tiles)
    }

    pub fn tiles_for_section(&self, index: usize) -> &[TileDef] {
        if self.sections.is_empty() {
            if index == 0 {
                &self.tiles
            } else {
                &[]
            }
        } else {
            self.sections
                .get(index)
                .map(|s| s.tiles.as_slice())
                .unwrap_or(&[])
        }
    }

    pub fn section_names(&self) -> Vec<&str> {
        if self.sections.is_empty() {
            if self.tiles.is_empty() {
                vec![]
            } else {
                vec!["default"]
            }
        } else {
            self.sections.iter().map(|s| s.name.as_str()).collect()
        }
    }

    /// Source metric and direction for the challenge personal best, read from the first `pb`
    /// metric tile in the layout. Defaults to `("bosses", Max)` when no PB tile configures it,
    /// preserving the historical behaviour.
    pub fn pb_source(&self) -> (String, PbDirection) {
        let scan = |tiles: &[TileDef]| -> Option<(String, PbDirection)> {
            for tile in tiles {
                if let TileDef::Metric {
                    metric,
                    pb_metric,
                    pb_mode,
                    ..
                } = tile
                {
                    if metric == "pb" {
                        let source = pb_metric
                            .clone()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "bosses".to_string());
                        return Some((source, *pb_mode));
                    }
                }
            }
            None
        };

        let found = if self.sections.is_empty() {
            scan(&self.tiles)
        } else {
            self.sections.iter().find_map(|s| scan(&s.tiles))
        };
        found.unwrap_or_else(|| ("bosses".to_string(), PbDirection::Max))
    }

    /// PNG keys referenced by layout tiles (`item` keys + metric `icon` fields).
    pub fn collect_icon_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let mut push = |key: &str| {
            if !key.is_empty() && !keys.iter().any(|k| k == key) {
                keys.push(key.to_string());
            }
        };

        if self.sections.is_empty() {
            Self::collect_icon_keys_from_tiles(&self.tiles, &mut push);
        } else {
            for section in &self.sections {
                Self::collect_icon_keys_from_tiles(&section.tiles, &mut push);
            }
        }
        keys
    }

    fn collect_icon_keys_from_tiles(tiles: &[TileDef], push: &mut impl FnMut(&str)) {
        for tile in tiles {
            match tile {
                TileDef::Item { good_key, .. } => push(good_key),
                TileDef::Metric { icon, .. } | TileDef::Label { icon, .. } => {
                    if let Some(key) = icon.as_deref() {
                        push(key);
                    }
                }
            }
        }
    }

    /// Data keys referenced by tiles: `item` good keys + `metric` refs (built-ins, group names,
    /// good keys). The view model resolves which are goods vs groups vs built-ins.
    pub fn collect_data_refs(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let mut push = |key: &str| {
            if !key.is_empty() && !keys.iter().any(|k| k == key) {
                keys.push(key.to_string());
            }
        };

        if self.sections.is_empty() {
            Self::collect_data_refs_from_tiles(&self.tiles, &mut push);
        } else {
            for section in &self.sections {
                Self::collect_data_refs_from_tiles(&section.tiles, &mut push);
            }
        }
        keys
    }

    fn collect_data_refs_from_tiles(tiles: &[TileDef], push: &mut impl FnMut(&str)) {
        for tile in tiles {
            match tile {
                TileDef::Item { good_key, .. } => push(good_key),
                TileDef::Metric { metric, .. } => push(metric),
                TileDef::Label { .. } => {}
            }
        }
    }

    /// Good keys for `item` tiles that request equipped-state tracking.
    pub fn collect_equipped_refs(&self) -> HashSet<String> {
        let mut keys = HashSet::new();
        let mut push = |key: &str| {
            if !key.is_empty() {
                keys.insert(key.to_string());
            }
        };

        if self.sections.is_empty() {
            Self::collect_equipped_refs_from_tiles(&self.tiles, &mut push);
        } else {
            for section in &self.sections {
                Self::collect_equipped_refs_from_tiles(&section.tiles, &mut push);
            }
        }
        keys
    }

    fn collect_equipped_refs_from_tiles(tiles: &[TileDef], push: &mut impl FnMut(&str)) {
        for tile in tiles {
            if let TileDef::Item {
                good_key,
                track_equipped: true,
                ..
            } = tile
            {
                push(good_key);
            }
        }
    }

    /// Good keys for `item` tiles that request historical acquisition tracking.
    pub fn collect_historic_refs(&self) -> HashSet<String> {
        let mut keys = HashSet::new();
        let mut push = |key: &str| {
            if !key.is_empty() {
                keys.insert(key.to_string());
            }
        };

        if self.sections.is_empty() {
            Self::collect_historic_refs_from_tiles(&self.tiles, &mut push);
        } else {
            for section in &self.sections {
                Self::collect_historic_refs_from_tiles(&section.tiles, &mut push);
            }
        }
        keys
    }

    fn collect_historic_refs_from_tiles(tiles: &[TileDef], push: &mut impl FnMut(&str)) {
        for tile in tiles {
            if let TileDef::Item {
                good_key,
                historic: true,
                ..
            } = tile
            {
                push(good_key);
            }
        }
    }

    /// Blank `[style].font` / tile `font` values become unset (same as omitting the key).
    fn normalize_style(&mut self) {
        let clear_blank = |font: &mut Option<String>| {
            if font.as_ref().is_some_and(|f| f.trim().is_empty()) {
                *font = None;
            }
        };
        clear_blank(&mut self.style.font);
        let clear_tile = |tile: &mut TileDef| match tile {
            TileDef::Metric { font, .. }
            | TileDef::Item { font, .. }
            | TileDef::Label { font, .. } => clear_blank(font),
        };
        for tile in &mut self.tiles {
            clear_tile(tile);
        }
        for section in &mut self.sections {
            for tile in &mut section.tiles {
                clear_tile(tile);
            }
        }
    }

    /// Unique font specs needed for the atlas: layout `[style].font` first (if any),
    /// then every distinct non-empty per-tile `font`, sorted for a stable hot-reload sig.
    pub fn collect_font_specs(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |spec: &str| {
            let spec = spec.trim();
            if spec.is_empty() {
                return;
            }
            if !out.iter().any(|s: &String| s.eq_ignore_ascii_case(spec)) {
                out.push(spec.to_string());
            }
        };
        if let Some(ref font) = self.style.font {
            push(font);
        }
        let mut tile_specs: Vec<String> = Vec::new();
        let mut collect_tiles = |tiles: &[TileDef]| {
            for tile in tiles {
                if let Some(font) = tile.font() {
                    if !tile_specs
                        .iter()
                        .any(|s: &String| s.eq_ignore_ascii_case(font))
                    {
                        tile_specs.push(font.to_string());
                    }
                }
            }
        };
        collect_tiles(&self.tiles);
        for section in &self.sections {
            collect_tiles(&section.tiles);
        }
        tile_specs.sort_by_key(|a| a.to_ascii_lowercase());
        for spec in tile_specs {
            push(&spec);
        }
        out
    }

    pub fn validate(&self) -> Result<()> {
        if self.grid.columns == 0 {
            bail!("grid.columns must be > 0");
        }
        if self.grid.unit_width() <= 0.0 {
            bail!("grid unit width must be > 0");
        }
        if self.grid.unit_height() <= 0.0 {
            bail!("grid unit height must be > 0");
        }
        if self.grid.gap < 0.0 {
            bail!("grid.gap must be >= 0");
        }
        if self.grid.window_padding < 0.0 {
            bail!("grid.window_padding must be >= 0");
        }
        if let Some(text_size) = self.style.text_size {
            if text_size <= 0.0 || text_size > 72.0 {
                bail!("style.text_size must be in (0, 72], got {text_size}");
            }
        }
        if let Some(scale) = self.style.scale {
            if scale <= 0.0 || scale > 4.0 {
                bail!("style.scale must be in (0, 4], got {scale}");
            }
        }
        if !self.sections.is_empty() && !self.tiles.is_empty() {
            warn!(
                "Layout defines both [[tile]] and [[section]]; flat [[tile]] entries are ignored"
            );
        }

        if self.sections.is_empty() {
            if self.tiles.is_empty() {
                bail!("layout must define at least one tile or section");
            }
            self.validate_tiles(&self.tiles, "default")?;
        } else {
            let mut seen = std::collections::HashSet::new();
            for section in &self.sections {
                if section.name.is_empty() {
                    bail!("section name must not be empty");
                }
                if !seen.insert(section.name.as_str()) {
                    bail!("duplicate section name '{}'", section.name);
                }
                if section.tiles.is_empty() {
                    bail!("section '{}' must define at least one tile", section.name);
                }
                self.validate_tiles(&section.tiles, &section.name)?;
            }
        }

        Ok(())
    }

    fn validate_tiles(&self, tiles: &[TileDef], section_name: &str) -> Result<()> {
        let mut occupied: Vec<(u32, u32, &str)> = Vec::new();

        for tile in tiles {
            let (col, row, col_span, row_span, id) = match tile {
                TileDef::Metric { position, id, .. } => (
                    position.col,
                    position.row,
                    position.col_span,
                    position.row_span,
                    id.as_deref().unwrap_or("metric"),
                ),
                TileDef::Item {
                    position,
                    id,
                    good_key,
                    ..
                } => {
                    if good_key.is_empty() {
                        bail!("item tile '{id:?}' key must not be empty");
                    }
                    (
                        position.col,
                        position.row,
                        position.col_span,
                        position.row_span,
                        id.as_deref().unwrap_or(good_key.as_str()),
                    )
                }
                TileDef::Label { position, id, .. } => (
                    position.col,
                    position.row,
                    position.col_span,
                    position.row_span,
                    id.as_deref().unwrap_or("label"),
                ),
            };

            if col_span == 0 || row_span == 0 {
                bail!("tile '{id}' span must be > 0");
            }
            if col + col_span > self.grid.columns {
                bail!(
                    "section '{section_name}': tile '{id}' exceeds grid width (col={col}, w={col_span}, columns={})",
                    self.grid.columns
                );
            }

            for dr in 0..row_span {
                for dc in 0..col_span {
                    let c = col + dc;
                    let r = row + dr;
                    if let Some((oc, or, oid)) =
                        occupied.iter().find(|(oc, or, _)| *oc == c && *or == r)
                    {
                        bail!(
                            "section '{section_name}': tile '{id}' at ({c},{r}) overlaps tile '{oid}' at ({oc},{or})"
                        );
                    }
                    occupied.push((c, r, id));
                }
            }
        }

        Ok(())
    }

    /// Inset on each side of the tile grid so centered 1.5px tile strokes are not clipped.
    pub fn tile_grid_margin(scale: f32) -> f32 {
        const TILE_BORDER: f32 = 1.5;
        (TILE_BORDER * 0.5 * scale + 1.0 * scale).max(2.0 * scale)
    }

    pub fn grid_pixel_size_for(&self, tiles: &[TileDef], scale: f32) -> [f32; 2] {
        let mut max_row = 1u32;
        let mut max_col = 0u32;
        for tile in tiles {
            let (col, row, col_span, row_span) = match tile {
                TileDef::Metric { position, .. }
                | TileDef::Item { position, .. }
                | TileDef::Label { position, .. } => (
                    position.col,
                    position.row,
                    position.col_span,
                    position.row_span,
                ),
            };
            max_row = max_row.max(row + row_span);
            max_col = max_col.max(col + col_span);
        }

        let unit_w = self.grid.unit_width() * scale;
        let unit_h = self.grid.unit_height() * scale;
        let gap = self.grid.gap * scale;

        // Window size follows the active section's tile bounds (4 cols, 10 cols, etc.).
        // `grid.columns` is only a placement limit at edit/validate time.
        let cols = max_col.max(1);
        let width = cols as f32 * unit_w + cols.saturating_sub(1) as f32 * gap;
        let height = max_row as f32 * unit_h + max_row.saturating_sub(1) as f32 * gap;
        let pad = self.grid.window_padding * scale;
        let margin = Self::tile_grid_margin(scale);
        [
            width + pad * 2.0 + margin * 2.0,
            height + pad * 2.0 + margin * 2.0,
        ]
    }

    pub fn tile_origin(&self, col: u32, row: u32, scale: f32) -> [f32; 2] {
        let unit_w = self.grid.unit_width() * scale;
        let unit_h = self.grid.unit_height() * scale;
        let gap = self.grid.gap * scale;
        [col as f32 * (unit_w + gap), row as f32 * (unit_h + gap)]
    }

    pub fn tile_size(&self, col_span: u32, row_span: u32, scale: f32) -> [f32; 2] {
        let unit_w = self.grid.unit_width() * scale;
        let unit_h = self.grid.unit_height() * scale;
        let gap = self.grid.gap * scale;
        [
            col_span as f32 * unit_w + (col_span.saturating_sub(1)) as f32 * gap,
            row_span as f32 * unit_h + (row_span.saturating_sub(1)) as f32 * gap,
        ]
    }
}

pub fn load_layout(path: &Path) -> Result<LayoutConfig> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read layout at {}", path.display()))?;
    let mut config: LayoutConfig = toml::from_str(&raw)
        .with_context(|| format!("Failed to parse layout at {}", path.display()))?;
    config.normalize_style();
    config.validate()?;
    // Sort once at load so the render path can walk tiles in draw order without
    // allocating/sorting a Vec every Present.
    config.sort_tiles_by_position();
    Ok(config)
}

pub fn resolve_layout_path(
    base_dir: &Path,
    configured: Option<&str>,
) -> Option<std::path::PathBuf> {
    let rel = configured?;
    let path = if Path::new(rel).is_absolute() {
        std::path::PathBuf::from(rel)
    } else {
        base_dir.join(rel)
    };
    if path.exists() {
        Some(path)
    } else {
        warn!("Layout file not found: {}", path.display());
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_layout() -> LayoutConfig {
        LayoutConfig {
            grid: GridConfig::default(),
            style: LayoutStyle::default(),
            default_section: None,
            tiles: vec![
                TileDef::Metric {
                    id: Some("igt".into()),
                    metric: "igt".into(),
                    position: TilePosition {
                        col: 0,
                        row: 0,
                        col_span: 1,
                        row_span: 1,
                        show_border: true,
                    },
                    label: "IGT".into(),
                    show_max: false,
                    max: MetricMax::Auto,
                    icon: None,
                    pb_metric: None,
                    pb_mode: PbDirection::Max,
                    font: None,
                },
                TileDef::Item {
                    id: Some("godrick_rune".into()),
                    good_key: "godrick_rune".into(),
                    position: TilePosition {
                        col: 1,
                        row: 1,
                        col_span: 1,
                        row_span: 1,
                        show_border: true,
                    },
                    track_equipped: false,
                    historic: false,
                    font: None,
                },
            ],
            sections: vec![],
        }
    }

    #[test]
    fn w_h_aliases_parse() {
        let raw = r#"
[[tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
w = 2
h = 1
label = "IGT"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Metric { position, .. } => {
                assert_eq!(position.col_span, 2);
                assert_eq!(position.row_span, 1);
            }
            _ => panic!("expected metric"),
        }
    }

    #[test]
    fn layout_validates_no_overlap() {
        let mut layout = sample_layout();
        layout.tiles.push(TileDef::Metric {
            id: Some("dup".into()),
            metric: "deaths".into(),
            position: TilePosition {
                col: 0,
                row: 0,
                col_span: 1,
                row_span: 1,
                show_border: true,
            },
            label: "DEATHS".into(),
            show_max: false,
            max: MetricMax::Auto,
            icon: None,
            pb_metric: None,
            pb_mode: PbDirection::Max,
            font: None,
        });
        assert!(layout.validate().is_err());
    }

    #[test]
    fn metric_max_parses_auto_and_manual() {
        let auto: LayoutConfig = toml::from_str(
            r#"
[[tile]]
kind = "metric"
metric = "bosses"
max = "auto"
col = 0
row = 0
"#,
        )
        .unwrap();
        match &auto.tiles[0] {
            TileDef::Metric { max, .. } => assert_eq!(*max, MetricMax::Auto),
            _ => panic!("expected metric"),
        }

        let manual: LayoutConfig = toml::from_str(
            r#"
[[tile]]
kind = "metric"
metric = "bosses"
max = 165
col = 0
row = 0
"#,
        )
        .unwrap();
        match &manual.tiles[0] {
            TileDef::Metric { max, .. } => assert_eq!(*max, MetricMax::Manual(165)),
            _ => panic!("expected metric"),
        }
    }

    #[test]
    fn tile_origin_and_size() {
        let layout = sample_layout();
        let origin = layout.tile_origin(2, 1, 1.0);
        assert_eq!(origin[0], 2.0 * 48.0);
        let size = layout.tile_size(2, 1, 1.0);
        assert_eq!(size[0], 96.0);
    }

    #[test]
    fn parse_sections_toml() {
        let raw = r#"
[[section]]
name = "minimalist"

[[section.tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
label = "IGT"

[[section]]
name = "extended"

[[section.tile]]
kind = "metric"
metric = "bosses"
col = 0
row = 0
label = "BOSS"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        assert_eq!(layout.section_count(), 2);
        assert_eq!(layout.section_name(0), Some("minimalist"));
        assert_eq!(layout.section_name(1), Some("extended"));
        assert_eq!(layout.tiles_for_section(0).len(), 1);
        assert_eq!(layout.tiles_for_section(1).len(), 1);
        layout.validate().unwrap();
    }

    #[test]
    fn sections_allow_same_coords_across_sections() {
        let raw = r#"
[[section]]
name = "a"

[[section.tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
label = "IGT"

[[section]]
name = "b"

[[section.tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
label = "IGT"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        layout.validate().unwrap();
    }

    #[test]
    fn parse_metric_without_label() {
        let raw = r#"
[[tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Metric { label, .. } => assert!(label.is_empty()),
            _ => panic!("expected metric"),
        }
        layout.validate().unwrap();
    }

    #[test]
    fn parse_label_tile_empty_label() {
        let raw = r#"
[[tile]]
kind = "label"
col = 0
row = 0
label = ""
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        layout.validate().unwrap();
    }

    #[test]
    fn parse_label_tile() {
        let raw = r#"
[[tile]]
kind = "label"
col = 0
row = 0
w = 3
h = 1
label = "STONES"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Label {
                label, position, ..
            } => {
                assert_eq!(label, "STONES");
                assert_eq!(position.col_span, 3);
            }
            _ => panic!("expected label"),
        }
        layout.validate().unwrap();
    }

    #[test]
    fn parse_label_tile_multiline() {
        let raw = r#"
[[tile]]
kind = "label"
col = 0
row = 0
w = 3
h = 2
label = "A\nB"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Label { label, .. } => assert_eq!(label, "A\nB"),
            _ => panic!("expected label"),
        }
        layout.validate().unwrap();
    }

    #[test]
    fn parse_label_tile_with_icon() {
        let raw = r#"
[[tile]]
kind = "label"
col = 0
row = 0
label = "RUN"
icon = "kindling"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Label { label, icon, .. } => {
                assert_eq!(label, "RUN");
                assert_eq!(icon.as_deref(), Some("kindling"));
            }
            _ => panic!("expected label"),
        }
        assert_eq!(layout.collect_icon_keys(), vec!["kindling".to_string()]);
        layout.validate().unwrap();
    }

    #[test]
    fn parse_show_border_false() {
        let raw = r#"
[[tile]]
kind = "label"
col = 0
row = 0
label = "X"
show_border = false
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Label { position, .. } => {
                assert!(!position.show_border);
            }
            _ => panic!("expected label"),
        }
        layout.validate().unwrap();
    }

    #[test]
    fn show_border_defaults_to_true() {
        let raw = r#"
[[tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Metric { position, .. } => {
                assert!(position.show_border);
            }
            _ => panic!("expected metric"),
        }
    }

    #[test]
    fn parse_window_padding() {
        let raw = r#"
[grid]
window_padding = 0

[[tile]]
kind = "label"
col = 0
row = 0
label = "X"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        assert_eq!(layout.grid.window_padding, 0.0);
        layout.validate().unwrap();
    }

    #[test]
    fn grid_pixel_size_for_subset() {
        let layout = sample_layout();
        let full = layout.grid_pixel_size_for(&layout.tiles, 1.0);
        let subset = layout.grid_pixel_size_for(&layout.tiles[..1], 1.0);
        assert!(subset[0] < full[0], "narrower tile set → narrower window");
        assert!(subset[1] <= full[1]);
    }

    #[test]
    fn grid_pixel_size_with_small_window_padding() {
        let raw = r#"
[grid]
unit_size = 48
gap = 4
window_padding = 2

[[tile]]
kind = "metric"
metric = "igt"
col = 0
row = 0
w = 2
h = 1
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        let [w, _] = layout.grid_pixel_size_for(&layout.tiles, 1.0);
        // 2 cols: 2*48 + gap=4, + padding 2*2 + margin 2*2
        let margin = LayoutConfig::tile_grid_margin(1.0);
        let expected = 100.0 + 4.0 + margin * 2.0;
        assert!(
            (w - expected).abs() < 0.01,
            "expected ~{expected}px, got {w}"
        );
    }

    #[test]
    fn grid_pixel_size_ignores_global_columns_when_tiles_are_narrower() {
        let layout = LayoutConfig {
            grid: GridConfig {
                columns: 10,
                ..GridConfig::default()
            },
            ..sample_layout()
        };
        // One tile at col 0 → window should be 1 column wide, not 10.
        let [w, _] = layout.grid_pixel_size_for(&layout.tiles[..1], 1.0);
        let margin = LayoutConfig::tile_grid_margin(1.0);
        let one_col = 48.0 + margin * 2.0 + 8.0 * 2.0; // unit + margins + padding
        assert!((w - one_col).abs() < 0.01, "expected ~{one_col}px, got {w}");
    }

    #[test]
    fn resolve_section_tiles_clamps_index() {
        let raw = include_str!("../../../layouts/dashboard.toml");
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        let (idx, tiles) = layout.resolve_section_tiles(99, Some("minimalist"));
        assert_eq!(idx, 0);
        assert_eq!(tiles.len(), 7);
    }

    #[test]
    fn dashboard_sections_have_tiles() {
        let raw = include_str!("../../../layouts/dashboard.toml");
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        assert_eq!(layout.section_count(), 2);
        assert_eq!(layout.tiles_for_section(0).len(), 7, "minimalist");
        assert!(layout.tiles_for_section(1).len() > 10, "extended");
    }

    #[test]
    fn parse_dashboard_toml() {
        let raw = include_str!("../../../layouts/dashboard.toml");
        let layout: LayoutConfig = toml::from_str(raw).expect("dashboard.toml should parse");
        layout.validate().expect("dashboard.toml should validate");
    }

    #[test]
    fn track_equipped_parses_and_defaults_false() {
        let with_flag = r#"
[[tile]]
kind = "item"
key = "green_turtle_talisman"
track_equipped = true
col = 0
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(with_flag).unwrap();
        match &layout.tiles[0] {
            TileDef::Item {
                good_key,
                track_equipped,
                ..
            } => {
                assert_eq!(good_key, "green_turtle_talisman");
                assert!(*track_equipped);
            }
            _ => panic!("expected item"),
        }

        let without_flag = r#"
[[tile]]
kind = "item"
key = "godrick_rune"
col = 0
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(without_flag).unwrap();
        match &layout.tiles[0] {
            TileDef::Item { track_equipped, .. } => assert!(!*track_equipped),
            _ => panic!("expected item"),
        }
    }

    #[test]
    fn historic_item_refs_parse_and_collect() {
        let raw = r#"
[[tile]]
kind = "item"
key = "fire_scorpion_charm"
historic = true
col = 0
row = 0

[[tile]]
kind = "item"
key = "godrick_rune"
col = 1
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        match &layout.tiles[0] {
            TileDef::Item {
                good_key, historic, ..
            } => {
                assert_eq!(good_key, "fire_scorpion_charm");
                assert!(*historic);
            }
            _ => panic!("expected item"),
        }
        assert!(layout
            .collect_historic_refs()
            .contains("fire_scorpion_charm"));
        assert!(!layout.collect_historic_refs().contains("godrick_rune"));
    }

    #[test]
    fn collect_equipped_refs_deduplicates() {
        let raw = r#"
[[tile]]
kind = "item"
key = "green_turtle_talisman"
track_equipped = true
col = 0
row = 0

[[tile]]
kind = "item"
key = "green_turtle_talisman"
track_equipped = true
col = 1
row = 0

[[tile]]
kind = "item"
key = "godrick_rune"
col = 2
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        let refs = layout.collect_equipped_refs();
        assert_eq!(refs.len(), 1);
        assert!(refs.contains("green_turtle_talisman"));
    }

    #[test]
    fn window_bg_defaults_and_parses() {
        let style = LayoutStyle::default();
        assert_eq!(style.window_bg, [12, 12, 18, 166]);
        assert!(style.window_border);
        assert!(style.has_window_background());

        let raw = r#"
[style]
window_bg = [0, 0, 0, 0]
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        assert!(!layout.style.has_window_background());
    }

    #[test]
    fn text_size_and_scale_fall_back_to_overlay_config() {
        let config = crate::OverlayConfig {
            text_size: 22.0,
            scale: 1.5,
            ..crate::OverlayConfig::default()
        };
        let missing = LayoutStyle::default();
        assert_eq!(missing.effective_text_size(&config), 22.0);
        assert_eq!(missing.effective_scale(&config), 1.5);

        let raw = r#"
[style]
text_size = 14
scale = 0.8

[[tile]]
kind = "label"
label = "x"
col = 0
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        assert_eq!(layout.style.effective_text_size(&config), 14.0);
        assert_eq!(layout.style.effective_scale(&config), 0.8);
    }

    #[test]
    fn style_font_parses_and_blank_normalizes_to_none() {
        let with_font = r#"
[style]
font = "Consolas"

[[tile]]
kind = "label"
label = "x"
col = 0
row = 0
"#;
        let layout: LayoutConfig = toml::from_str(with_font).unwrap();
        assert_eq!(layout.style.font.as_deref(), Some("Consolas"));

        let blank = r#"
[style]
font = "   "

[[tile]]
kind = "label"
label = "x"
col = 0
row = 0
"#;
        let mut layout: LayoutConfig = toml::from_str(blank).unwrap();
        layout.normalize_style();
        layout.validate().unwrap();
        assert!(layout.style.font.is_none());

        assert!(LayoutStyle::default().font.is_none());
    }

    #[test]
    fn tile_font_parses_and_collect_font_specs_is_stable() {
        let raw = r#"
[style]
font = "Segoe UI"

[[tile]]
kind = "label"
label = "Title"
col = 0
row = 0
font = "Impact"

[[tile]]
kind = "metric"
metric = "igt"
col = 1
row = 0
font = "Consolas"

[[tile]]
kind = "metric"
metric = "deaths"
col = 2
row = 0
font = "impact"
"#;
        let layout: LayoutConfig = toml::from_str(raw).unwrap();
        assert_eq!(layout.tiles[0].font(), Some("Impact"));
        let specs = layout.collect_font_specs();
        assert_eq!(specs[0], "Segoe UI");
        // Tile specs sorted case-insensitively; "Consolas" then "Impact" (dup folded).
        assert_eq!(specs.len(), 3);
        assert!(specs.iter().any(|s| s.eq_ignore_ascii_case("Consolas")));
        assert!(specs.iter().any(|s| s.eq_ignore_ascii_case("Impact")));
    }
}
