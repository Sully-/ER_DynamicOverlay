use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use imgui::{Context, FontId, FontSource, Ui};
use tracing::warn;

use er_overlay_common::layout::LayoutStyle;
use er_overlay_common::{default_base_dir, OverlayConfig};

use crate::font_resolve::{is_valid_font_data, resolve_font_path};

/// Bounds for the rasterized atlas size. The atlas is baked once at
/// `text_size * scale`; clamping keeps the font texture a sane size.
const MIN_ATLAS_PX: f32 = 12.0;
const MAX_ATLAS_PX: f32 = 96.0;

/// Fixed pixel size of ImGui's built-in bitmap font (used only when Segoe UI is absent).
const DEFAULT_FONT_PX: f32 = 13.0;

const SEGOE_UI_PATH: &str = r"C:\Windows\Fonts\segoeui.ttf";

/// Pixel size the TTF atlas was actually rasterized at, stored as `f32` bits
/// (`0` = not built yet). Recorded by [`setup_overlay_fonts`] and read back by
/// [`overlay_font_scale`] so the window font scale renders at the desired size
/// regardless of what size the atlas happened to be baked at.
static ATLAS_FONT_PX: AtomicU32 = AtomicU32::new(0);

fn record_atlas_font_px(px: f32) {
    ATLAS_FONT_PX.store(px.to_bits(), Ordering::Relaxed);
}

fn atlas_font_px() -> Option<f32> {
    match ATLAS_FONT_PX.load(Ordering::Relaxed) {
        0 => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// On-screen base font size we want to render at (before per-tile sub-scales).
///
/// Prefers layout `[style].text_size` / `scale`, falling back to `er_overlay.toml`.
fn desired_font_px(config: &OverlayConfig, style: &LayoutStyle) -> f32 {
    style.effective_text_size(config) * style.effective_scale(config).max(0.5)
}

/// Window font-scale multiplier applied on top of the baked atlas.
///
/// Text is baked into the atlas at `text_size * scale` (see [`setup_overlay_fonts`]),
/// so at the configured scale this returns ~1.0 and glyphs render pixel-for-pixel
/// (crisp) instead of upscaling a small bitmap. If `scale` changes at runtime — the
/// atlas can't be rebuilt while injected — this ratio still resizes text correctly
/// (only re-blurring if scaled beyond the baked size).
pub fn overlay_font_scale(config: &OverlayConfig, style: &LayoutStyle) -> f32 {
    let desired = desired_font_px(config, style);
    let atlas = atlas_font_px().unwrap_or_else(|| desired.clamp(MIN_ATLAS_PX, MAX_ATLAS_PX));
    desired / atlas
}

/// Line height at a given window font scale (matches ImGui's single-line layout).
///
/// `font.ascent`/`font.descent` are native-size metrics and are *not* affected by
/// `set_window_font_scale`, whereas rendered text (and `calc_text_size`) scales with it.
/// Multiply by `font_scale` so the height stays consistent with the measured text width;
/// otherwise vertical centering drifts as soon as `scale != 1`.
pub fn line_height_at_scale(ui: &Ui, font_scale: f32) -> f32 {
    ui.set_window_font_scale(font_scale);
    let font = ui.current_font();
    (font.ascent - font.descent) * font_scale
}

/// Vertical offset to top-align single-line text centered in `region_h`.
pub fn centered_text_y(ui: &Ui, region_y: f32, region_h: f32, font_scale: f32) -> f32 {
    let line_h = line_height_at_scale(ui, font_scale);
    region_y + (region_h - line_h) * 0.5
}

/// Atlas slot indices for the layout default font and optional per-tile overrides.
///
/// Indices stay valid across frames until the next atlas rebuild. We store indices
/// (not `FontId`) so `OverlayApp` remains `Send + Sync` for hudhook.
#[derive(Debug, Clone, Default)]
pub struct OverlayFontMap {
    /// Atlas index of the layout default face (usually 0).
    default_index: usize,
    /// Lowercased font spec → atlas index.
    by_spec: HashMap<String, usize>,
}

impl OverlayFontMap {
    /// Resolve a per-tile override (or the layout default when `spec` is `None`/unknown)
    /// to a live `FontId` from the current ImGui atlas.
    pub fn id_for(&self, ui: &Ui, spec: Option<&str>) -> Option<FontId> {
        let idx = if let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) {
            self.by_spec
                .get(&raw.to_ascii_lowercase())
                .copied()
                .unwrap_or(self.default_index)
        } else {
            self.default_index
        };
        ui.fonts().fonts().get(idx).copied()
    }
}

fn try_read_font_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(data) if is_valid_font_data(&data) => Some(data),
        Ok(_) => {
            warn!(
                "Font file {} is not a valid TTF/OTF/TTC; skipping",
                path.display()
            );
            None
        }
        Err(e) => {
            warn!("Failed to read font {}: {e}", path.display());
            None
        }
    }
}

fn load_bytes_for_spec(spec: &str) -> Option<Vec<u8>> {
    let base = default_base_dir();
    match resolve_font_path(spec, &base) {
        Some(path) => try_read_font_bytes(&path),
        None => {
            warn!("Could not resolve font {spec:?}");
            None
        }
    }
}

fn load_fallback_segoe() -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        try_read_font_bytes(std::path::Path::new(SEGOE_UI_PATH))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn add_ttf(fonts: &mut imgui::FontAtlas, data: &[u8], size: f32) -> FontId {
    // imgui-rs copies `data` into the atlas (`FontDataOwnedByAtlas`), so the
    // slice only needs to live for this call.
    fonts.add_font(&[FontSource::TtfData {
        data,
        size_pixels: size,
        config: None,
    }])
}

/// Load the UI fonts: layout `[style].font` (or Segoe UI) as default, plus any
/// additional specs from per-tile `font` overrides.
///
/// The atlas is rasterized at `text_size * scale` (clamped) so text stays crisp at the
/// configured scale. A `.ttc` collection uses only the first face (imgui-rs 0.12 does
/// not expose `font_no`).
///
/// `scratch` is cleared and used as a temporary buffer while registering faces
/// (ImGui copies the bytes into the atlas).
pub fn setup_overlay_fonts(
    ctx: &mut Context,
    scratch: &mut Vec<u8>,
    config: &OverlayConfig,
    style: &LayoutStyle,
    font_specs: &[String],
) -> OverlayFontMap {
    scratch.clear();

    let fonts = ctx.fonts();
    fonts.clear();

    let size = desired_font_px(config, style).clamp(MIN_ATLAS_PX, MAX_ATLAS_PX);
    let mut map = OverlayFontMap {
        default_index: 0,
        by_spec: HashMap::new(),
    };

    let default_spec = style
        .font
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let default_bytes = default_spec
        .as_deref()
        .and_then(load_bytes_for_spec)
        .or_else(load_fallback_segoe);

    if let Some(data) = default_bytes {
        scratch.extend_from_slice(&data);
        let _id = add_ttf(fonts, scratch, size);
        map.default_index = 0;
        if let Some(spec) = default_spec.as_deref() {
            map.by_spec.insert(spec.to_ascii_lowercase(), 0);
        }
        record_atlas_font_px(size);
    } else {
        fonts.add_font(&[FontSource::DefaultFontData { config: None }]);
        record_atlas_font_px(DEFAULT_FONT_PX);
        map.default_index = 0;
    }

    for spec in font_specs {
        let key = spec.trim().to_ascii_lowercase();
        if key.is_empty() || map.by_spec.contains_key(&key) {
            continue;
        }
        let Some(data) = load_bytes_for_spec(spec) else {
            continue;
        };
        scratch.clear();
        scratch.extend_from_slice(&data);
        let _id = add_ttf(fonts, scratch, size);
        let idx = fonts.fonts().len().saturating_sub(1);
        map.by_spec.insert(key, idx);
    }

    map
}
