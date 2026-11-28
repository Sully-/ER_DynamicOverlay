use er_overlay_common::layout::LayoutStyle;
use er_overlay_common::{OverlayConfig, TrackKind};
use imgui::{ImColor32, Ui};

use crate::fonts::{centered_text_y, line_height_at_scale, overlay_font_scale};

use crate::icon_atlas::IconAtlas;
use crate::metric_registry::MetricValue;
use crate::tracked_icon::{draw_icon_key_at, draw_status_icon_at};
use crate::view_model::TrackedEntryRow;

pub(crate) fn rgba(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    [
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    ]
}

fn color_from_rgba(c: [u8; 4]) -> ImColor32 {
    ImColor32::from_rgba(c[0], c[1], c[2], c[3])
}

pub struct TileDrawCtx<'a> {
    pub ui: &'a Ui,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub style: &'a LayoutStyle,
    pub config: &'a OverlayConfig,
    pub atlas: Option<&'a IconAtlas>,
    pub radius: f32,
    pub show_border: bool,
}

const MIN_FONT_SCALE: f32 = 0.32;

/// Max line width and total height (`n_lines * line_h`) at `scale`.
fn text_block_size(ui: &Ui, text: &str, scale: f32) -> [f32; 2] {
    if text.is_empty() {
        return [0.0, 0.0];
    }
    ui.set_window_font_scale(scale);
    let line_h = line_height_at_scale(ui, scale);
    let mut max_w = 0.0_f32;
    let mut n_lines = 0usize;
    for line in text.lines() {
        max_w = max_w.max(ui.calc_text_size(line)[0]);
        n_lines += 1;
    }
    let n = n_lines.max(1) as f32;
    [max_w, line_h * n]
}

/// Draw each line centered on `center_x`, starting at `top_y`.
fn draw_centered_lines(
    ui: &Ui,
    text: &str,
    center_x: f32,
    top_y: f32,
    scale: f32,
    color: [f32; 4],
) {
    if text.is_empty() {
        return;
    }
    ui.set_window_font_scale(scale);
    let line_h = line_height_at_scale(ui, scale);
    let mut y = top_y;
    for line in text.lines() {
        let w = ui.calc_text_size(line)[0];
        ui.set_cursor_screen_pos([center_x - w * 0.5, y]);
        ui.text_colored(color, line);
        y += line_h;
    }
}

/// Largest font scale (≤ `scale`) at which `text` fits in `max_width`.
///
/// ImGui text width is linear in the window font scale, so a single measurement
/// is enough to solve for the fitting scale directly — no iterative shrink loop.
/// Width is the widest line (multi-line labels supported).
fn fit_font_scale(ui: &Ui, text: &str, max_width: f32, scale: f32) -> f32 {
    if text.is_empty() || max_width <= 0.0 {
        return scale;
    }
    let width = text_block_size(ui, text, scale)[0];
    if width <= max_width || width <= 0.0 {
        return scale;
    }
    (scale * max_width / width).max(MIN_FONT_SCALE)
}

pub fn draw_tile_frame(
    ui: &Ui,
    pos: [f32; 2],
    size: [f32; 2],
    border: [u8; 4],
    bg: [u8; 4],
    radius: f32,
    show_border: bool,
) {
    let draw = ui.get_window_draw_list();
    let p0 = pos;
    let p1 = [pos[0] + size[0], pos[1] + size[1]];
    draw.add_rect(p0, p1, color_from_rgba(bg))
        .filled(true)
        .rounding(radius)
        .build();
    if show_border {
        draw.add_rect(p0, p1, color_from_rgba(border))
            .filled(false)
            .thickness(1.5)
            .rounding(radius)
            .build();
    }
}

const OVERLAY_COUNTER_SCALE: f32 = 0.85;

fn tile_inset_pad(w: f32, h: f32) -> f32 {
    (w.min(h) * 0.1).max(4.0)
}

/// Matches layout editor `iconTileSize`: fill square tiles; on wide tiles, ~one cell wide.
fn icon_tile_size(w: f32, h: f32) -> f32 {
    let min_dim = w.min(h);
    if w > h * 1.15 {
        (min_dim * 0.92).min(w * 0.48)
    } else {
        min_dim * 0.88
    }
}

fn draw_label_overlay(
    ui: &Ui,
    pos: [f32; 2],
    size: [f32; 2],
    label: &str,
    style: &LayoutStyle,
    config: &OverlayConfig,
) {
    let base_scale = overlay_font_scale(config, style);
    let label_scale = base_scale * style.label_scale;
    let pad = tile_inset_pad(size[0], size[1]);
    // Follow `text_size` directly; the label may overflow the tile width if needed.
    draw_centered_lines(
        ui,
        label,
        pos[0] + size[0] * 0.5,
        pos[1] + pad,
        label_scale,
        rgba(170, 170, 180, 255),
    );
    ui.set_window_font_scale(base_scale);
}

fn counter_font_scale_for_tile(config: &OverlayConfig, style: &LayoutStyle) -> f32 {
    // Follow `text_size` directly (via the base scale) instead of shrinking to fit the
    // tile. The counter may overflow / overlap the icon on small tiles — this is intended
    // so that increasing `text_size` actually enlarges the text on icon tiles.
    let base_scale = overlay_font_scale(config, style);
    base_scale * style.value_scale * OVERLAY_COUNTER_SCALE
}

fn draw_counter_bottom_right(
    ui: &Ui,
    pos: [f32; 2],
    size: [f32; 2],
    text: &str,
    style: &LayoutStyle,
    config: &OverlayConfig,
) {
    let base_scale = overlay_font_scale(config, style);
    let pad = tile_inset_pad(size[0], size[1]);
    let fitted = counter_font_scale_for_tile(config, style);
    ui.set_window_font_scale(fitted);
    let text_w = ui.calc_text_size(text)[0];
    let line_h = line_height_at_scale(ui, fitted);
    ui.set_cursor_screen_pos([
        pos[0] + size[0] - text_w - pad,
        pos[1] + size[1] - line_h - pad,
    ]);
    ui.text_colored(rgba(245, 245, 250, 255), text);
    ui.set_window_font_scale(base_scale);
}

fn draw_icon_tile_with_counter(
    ctx: &TileDrawCtx<'_>,
    icon_key: &str,
    counter_text: &str,
    label: &str,
) {
    let TileDrawCtx {
        ui,
        pos,
        size,
        style,
        config,
        atlas,
        ..
    } = ctx;
    let icon_size = icon_tile_size(size[0], size[1]);
    let ix = pos[0] + (size[0] - icon_size) * 0.5;
    let iy = pos[1] + (size[1] - icon_size) * 0.5;
    draw_icon_key_at(ui, icon_key, [ix, iy], icon_size, 1.0, *atlas, config);
    if !label.is_empty() {
        draw_label_overlay(ui, *pos, *size, label, style, config);
    }
    draw_counter_bottom_right(ui, *pos, *size, counter_text, style, config);
}

pub fn draw_metric_tile(
    ctx: &TileDrawCtx<'_>,
    label: &str,
    value_text: &str,
    complete: bool,
    icon_key: Option<&str>,
) {
    let TileDrawCtx {
        ui,
        pos,
        size,
        style,
        config,
        radius,
        show_border,
        ..
    } = ctx;
    let border = if complete {
        style.border_complete
    } else {
        style.border_default
    };
    draw_tile_frame(
        ui,
        *pos,
        *size,
        border,
        style.tile_bg,
        *radius,
        *show_border,
    );

    let has_icon = icon_key.is_some() && config.use_item_icons;
    if has_icon {
        draw_icon_tile_with_counter(ctx, icon_key.unwrap(), value_text, label);
        return;
    }

    let base_scale = overlay_font_scale(config, style);
    let label_scale = base_scale * style.label_scale;
    let value_scale = base_scale * style.value_scale;

    let label_color = rgba(170, 170, 180, 255);
    let value_color = rgba(245, 245, 250, 255);

    let pad_x = size[0] * 0.1;
    let max_text_w = (size[0] - pad_x * 2.0).max(8.0);

    let has_label = !label.is_empty();
    let fitted_value_scale = fit_font_scale(ui, value_text, max_text_w, value_scale);
    ui.set_window_font_scale(fitted_value_scale);
    let value_w = ui.calc_text_size(value_text)[0].min(max_text_w);
    let value_text_h = line_height_at_scale(ui, fitted_value_scale);

    let label_text_h = if has_label {
        text_block_size(ui, label, label_scale)[1]
    } else {
        0.0
    };

    let block_h = if has_label {
        label_text_h + value_text_h * 1.1
    } else {
        value_text_h
    };

    let block_top = pos[1] + (size[1] - block_h) * 0.5;
    let mut y = block_top;

    if !has_label {
        y = centered_text_y(ui, pos[1], size[1], fitted_value_scale);
    }

    if has_label {
        draw_centered_lines(
            ui,
            label,
            pos[0] + size[0] * 0.5,
            y,
            label_scale,
            label_color,
        );
        y += label_text_h;
    }

    ui.set_window_font_scale(fitted_value_scale);
    ui.set_cursor_screen_pos([pos[0] + (size[0] - value_w) * 0.5, y]);
    ui.text_colored(value_color, value_text);

    ui.set_window_font_scale(base_scale);
}

pub fn draw_label_tile(ctx: &TileDrawCtx<'_>, label: &str, icon_key: Option<&str>) {
    let TileDrawCtx {
        ui,
        pos,
        size,
        style,
        config,
        atlas,
        radius,
        show_border,
    } = ctx;
    draw_tile_frame(
        ui,
        *pos,
        *size,
        style.border_default,
        style.tile_bg,
        *radius,
        *show_border,
    );

    if let Some(key) = icon_key.filter(|_| config.use_item_icons) {
        let icon_size = icon_tile_size(size[0], size[1]);
        let ix = pos[0] + (size[0] - icon_size) * 0.5;
        let iy = pos[1] + (size[1] - icon_size) * 0.5;
        draw_icon_key_at(ui, key, [ix, iy], icon_size, 1.0, *atlas, config);
        if !label.is_empty() {
            draw_label_overlay(ui, *pos, *size, label, style, config);
        }
        return;
    }

    if label.is_empty() {
        return;
    }

    let base_scale = overlay_font_scale(config, style);
    let text_scale = base_scale * style.value_scale;
    let text_color = rgba(245, 245, 250, 255);

    let pad = tile_inset_pad(size[0], size[1]);
    let pad_x = size[0] * 0.1;
    let max_text_w = (size[0] - pad_x * 2.0).max(8.0);
    let max_text_h = (size[1] - pad * 2.0).max(1.0);
    let width_scale = fit_font_scale(ui, label, max_text_w, text_scale);
    let block_at_full = text_block_size(ui, label, text_scale);
    let height_scale = if block_at_full[1] > max_text_h && block_at_full[1] > 0.0 {
        (text_scale * max_text_h / block_at_full[1]).max(MIN_FONT_SCALE)
    } else {
        text_scale
    };
    let fitted_scale = width_scale.min(height_scale);
    let block = text_block_size(ui, label, fitted_scale);
    let y = pos[1] + (size[1] - block[1]) * 0.5;

    draw_centered_lines(
        ui,
        label,
        pos[0] + size[0] * 0.5,
        y,
        fitted_scale,
        text_color,
    );
    ui.set_window_font_scale(base_scale);
}

pub fn draw_unavailable_metric_tile(ctx: &TileDrawCtx<'_>, label: &str, icon_key: Option<&str>) {
    draw_metric_tile(ctx, label, "---", false, icon_key);
}

/// One box per yes/no item: centered icon, colored when owned, grayed out otherwise.
pub fn draw_item_tile(
    ctx: &TileDrawCtx<'_>,
    row: &TrackedEntryRow,
    icon_override: Option<&str>,
    track_equipped: bool,
) {
    let TileDrawCtx {
        ui,
        pos,
        size,
        style,
        config,
        atlas,
        radius,
        show_border,
    } = ctx;
    let (acquired, unknown) = crate::tracked_icon::track_status(&row.kind);
    let border = if track_equipped && row.equipped == Some(true) {
        style.border_complete
    } else {
        style.border_default
    };
    let mut bg = style.tile_bg;
    if !acquired || unknown {
        bg[3] = (f32::from(bg[3]) * 0.55) as u8;
    }
    draw_tile_frame(ui, *pos, *size, border, bg, *radius, *show_border);

    let icon_size = icon_tile_size(size[0], size[1]);
    let ix = pos[0] + (size[0] - icon_size) * 0.5;
    let iy = pos[1] + (size[1] - icon_size) * 0.5;

    draw_status_icon_at(ui, [ix, iy], row, icon_override, icon_size, *atlas, config);

    if let TrackKind::Countable { count } = row.kind {
        // Format into a stack buffer to avoid a heap String every Present.
        let mut buf = [0u8; 16];
        let count_text = match count {
            Some(n) => format_u32_into(n, &mut buf),
            None => "---",
        };
        draw_counter_bottom_right(ui, *pos, *size, count_text, style, config);
    }
}

fn format_u32_into(mut n: u32, buf: &mut [u8; 16]) -> &str {
    if n == 0 {
        buf[0] = b'0';
        return std::str::from_utf8(&buf[..1]).unwrap_or("0");
    }
    let mut i = buf.len();
    while n > 0 && i > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    std::str::from_utf8(&buf[i..]).unwrap_or("0")
}

pub fn metric_value_for_tile(value: &MetricValue, show_max: bool) -> String {
    crate::metric_registry::format_metric_value(value, show_max)
}
