use er_overlay_common::{LayoutConfig, OverlayConfig, TileDef};
use imgui::Ui;

use crate::fonts::OverlayFontMap;
use crate::icon_atlas::IconAtlas;
use crate::metric_registry::{
    apply_metric_max, metric_is_complete, resolve_metric, resolve_tracked_key,
};
use crate::tile_render::{
    draw_item_tile, draw_label_tile, draw_metric_tile, draw_unavailable_metric_tile,
    metric_value_for_tile, TileDrawCtx,
};
use crate::view_model::OverlayViewModel;

#[allow(clippy::too_many_arguments)]
pub fn render_layout_dashboard(
    ui: &Ui,
    config: &OverlayConfig,
    layout: &LayoutConfig,
    tiles: &[TileDef],
    vm: &OverlayViewModel,
    atlas: Option<&IconAtlas>,
    fonts: &OverlayFontMap,
    window_origin: [f32; 2],
) {
    let scale = layout.style.effective_scale(config);
    let radius = layout.grid.border_radius * scale;

    // Tiles are sorted by (row, col) once at layout load — no per-frame alloc/sort.
    for tile in tiles {
        let _font_token = fonts.id_for(ui, tile.font()).map(|id| ui.push_font(id));

        match tile {
            TileDef::Metric {
                metric,
                position,
                label,
                show_max,
                max,
                icon,
                ..
            } => {
                let origin = layout.tile_origin(position.col, position.row, scale);
                let pos = [window_origin[0] + origin[0], window_origin[1] + origin[1]];
                let size = layout.tile_size(position.col_span, position.row_span, scale);
                let value = apply_metric_max(resolve_metric(metric, vm), *max);
                let icon_key = icon.as_deref();
                let ctx = TileDrawCtx {
                    ui,
                    pos,
                    size,
                    style: &layout.style,
                    config,
                    atlas,
                    radius,
                    show_border: position.show_border,
                };

                if value == crate::metric_registry::MetricValue::Unavailable {
                    draw_unavailable_metric_tile(&ctx, label, icon_key);
                } else {
                    let complete = metric_is_complete(&value);
                    let text = metric_value_for_tile(&value, *show_max);
                    draw_metric_tile(&ctx, label, &text, complete, icon_key);
                }
            }
            TileDef::Item {
                good_key,
                position,
                track_equipped,
                ..
            } => {
                let origin = layout.tile_origin(position.col, position.row, scale);
                let pos = [window_origin[0] + origin[0], window_origin[1] + origin[1]];
                let size = layout.tile_size(position.col_span, position.row_span, scale);

                let ctx = TileDrawCtx {
                    ui,
                    pos,
                    size,
                    style: &layout.style,
                    config,
                    atlas,
                    radius,
                    show_border: position.show_border,
                };

                if let Some(row) = resolve_tracked_key(good_key, vm) {
                    draw_item_tile(&ctx, row, None, *track_equipped);
                } else {
                    draw_unavailable_metric_tile(&ctx, "?", Some(good_key.as_str()));
                }
            }
            TileDef::Label {
                position,
                label,
                icon,
                ..
            } => {
                let origin = layout.tile_origin(position.col, position.row, scale);
                let pos = [window_origin[0] + origin[0], window_origin[1] + origin[1]];
                let size = layout.tile_size(position.col_span, position.row_span, scale);
                let ctx = TileDrawCtx {
                    ui,
                    pos,
                    size,
                    style: &layout.style,
                    config,
                    atlas,
                    radius,
                    show_border: position.show_border,
                };
                draw_label_tile(&ctx, label, icon.as_deref());
            }
        }
    }
}
