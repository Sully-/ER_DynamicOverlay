use er_overlay_common::{
    layout::LayoutStyle, parse_panel_layout, resolve_panel_rect, OverlayConfig, PanelRect,
};
use imgui::{Condition, StyleColor, Ui, WindowFlags};

use crate::fonts::overlay_font_scale;
use crate::hud_window::{draw_window_border, suppress_imgui_window_border, HudBounds};
use crate::view_model::{OverlayViewModel, RealBossRow};

const KILLED_COLOR: [f32; 4] = [0.5, 0.5, 0.5, 0.7];
/// Slightly tinted label for bosses the randomizer moved out of their own arena.
const SWAPPED_COLOR: [f32; 4] = [0.72, 0.82, 1.0, 1.0];
const GAP_BELOW_HUD: f32 = 8.0;
/// Default auto layout: `-5, 10, 25%, 92%` (same placement as the boss / checks panels).
const DEFAULT_PANEL_LAYOUT: [f32; 4] = [-5.0, 10.0, 0.25, 0.92];

/// Drag position for the real-boss panel window.
#[derive(Debug, Clone, Default)]
pub struct RealBossPanelState {
    pub pos: Option<[f32; 2]>,
}

struct RealBossPanelGeometry {
    pos: [f32; 2],
    pivot: [f32; 2],
    width: f32,
    window_height: f32,
}

pub fn render_real_boss_panel(
    ui: &Ui,
    config: &OverlayConfig,
    style: &LayoutStyle,
    vm: &OverlayViewModel,
    state: &mut RealBossPanelState,
    hud_anchor: Option<HudBounds>,
    border_radius: f32,
) {
    let text_scale = overlay_font_scale(config, style);
    let scale = style.effective_scale(config);
    let viewport = ui.io().display_size;
    let geometry = real_boss_panel_geometry(config, state, hud_anchor, viewport, scale);

    let mut window = ui
        .window("##er_real_boss_panel")
        .flags(
            WindowFlags::NO_COLLAPSE
                | WindowFlags::NO_FOCUS_ON_APPEARING
                | WindowFlags::NO_NAV
                | WindowFlags::NO_SCROLLBAR
                | WindowFlags::NO_RESIZE,
        )
        .position(geometry.pos, Condition::Always)
        .size([geometry.width, geometry.window_height], Condition::Always)
        .bg_alpha(style.window_bg_alpha());

    if geometry.pivot != [0.0, 0.0] {
        window = window.position_pivot(geometry.pivot);
    }

    let _no_native_border = suppress_imgui_window_border(ui);
    window.build(|| {
        let _bg = style
            .has_window_background()
            .then(|| ui.push_style_color(StyleColor::WindowBg, style.window_bg_rgba_f32()));
        ui.set_window_font_scale(text_scale);

        if ui.is_window_hovered() && ui.is_mouse_dragging(imgui::MouseButton::Left) {
            state.pos = Some(ui.window_pos());
        }

        render_header(ui, vm);
        ui.separator();

        if vm.real_boss_rows.is_empty() {
            ui.text("(data unavailable)");
        } else {
            ui.child_window("##real_boss_list")
                .size(ui.content_region_avail())
                .build(|| {
                    let (killed, remaining): (Vec<&RealBossRow>, Vec<&RealBossRow>) = vm
                        .real_boss_rows
                        .iter()
                        .partition(|r| r.killed == Some(true));

                    render_group(ui, "Remaining", "remaining", &remaining, true);
                    render_group(ui, "Killed", "killed", &killed, false);
                });
        }

        draw_window_border(ui, style, border_radius * scale, scale);
    });
}

fn render_header(ui: &Ui, vm: &OverlayViewModel) {
    let seed = if vm.real_boss_seed_active {
        " [rando]"
    } else {
        " [vanilla]"
    };
    ui.text(format!(
        "Real bosses {}/{}{seed}",
        vm.real_boss_killed, vm.real_boss_total
    ));
}

/// Renders one collapsible section ("Remaining" / "Killed"). The `###id` keeps the node identity
/// stable while the count in the label changes, so it doesn't collapse when a boss flips state.
fn render_group(ui: &Ui, title: &str, id: &str, rows: &[&RealBossRow], default_open: bool) {
    let label = format!("{title} ({})###real_boss_group_{id}", rows.len());
    let node = ui
        .tree_node_config(&label)
        .opened(default_open, Condition::FirstUseEver);
    node.build(|| {
        if rows.is_empty() {
            let _dim = ui.push_style_color(StyleColor::Text, KILLED_COLOR);
            ui.text("(none)");
        } else {
            for row in rows {
                render_real_boss_row(ui, row);
            }
        }
    });
}

fn render_real_boss_row(ui: &Ui, row: &RealBossRow) {
    let killed = row.killed.unwrap_or(false);
    let mut checked = killed;

    // Colour priority: killed rows dim out; otherwise swapped rows stand out.
    let _token = if killed {
        Some(ui.push_style_color(StyleColor::Text, KILLED_COLOR))
    } else if row.swapped {
        Some(ui.push_style_color(StyleColor::Text, SWAPPED_COLOR))
    } else {
        None
    };
    ui.checkbox(&row.real_name, &mut checked);
}

fn real_boss_panel_geometry(
    config: &OverlayConfig,
    state: &RealBossPanelState,
    hud_anchor: Option<HudBounds>,
    viewport: [f32; 2],
    scale: f32,
) -> RealBossPanelGeometry {
    let default_geom = default_real_boss_panel_geometry(viewport, hud_anchor, scale);

    if let Some(pos) = state.pos {
        return RealBossPanelGeometry {
            pos,
            pivot: [0.0, 0.0],
            width: default_geom.width,
            window_height: default_geom.window_height,
        };
    }

    if let Some(raw) = config
        .real_boss_panel_layout
        .as_deref()
        .and_then(parse_panel_layout)
    {
        let PanelRect { pos, size, pivot } = resolve_panel_rect(viewport, raw);
        let mut geom = RealBossPanelGeometry {
            pos,
            pivot,
            width: size[0].max(120.0),
            window_height: size[1].max(80.0),
        };
        if let Some(hud) = hud_anchor {
            geom = adjust_below_hud(geom, hud, GAP_BELOW_HUD * scale);
        }
        return geom;
    }

    default_geom
}

fn default_real_boss_panel_geometry(
    viewport: [f32; 2],
    hud_anchor: Option<HudBounds>,
    scale: f32,
) -> RealBossPanelGeometry {
    let PanelRect { pos, size, pivot } = resolve_panel_rect(viewport, DEFAULT_PANEL_LAYOUT);
    let mut geom = RealBossPanelGeometry {
        pos,
        pivot,
        width: size[0].max(120.0),
        window_height: size[1].max(80.0),
    };
    if let Some(hud) = hud_anchor {
        geom = adjust_below_hud(geom, hud, GAP_BELOW_HUD * scale);
    }
    geom
}

fn panel_top_y(geom: &RealBossPanelGeometry) -> f32 {
    geom.pos[1] - geom.pivot[1] * geom.window_height
}

/// Shifts a panel down so it sits below the HUD when they would overlap (keeps the bottom edge).
fn adjust_below_hud(
    mut geom: RealBossPanelGeometry,
    hud: HudBounds,
    gap: f32,
) -> RealBossPanelGeometry {
    let panel_left = geom.pos[0] - geom.pivot[0] * geom.width;
    let panel_right = panel_left + geom.width;
    let hud_left = hud.pos[0];
    let hud_right = hud.pos[0] + hud.size[0];
    let horizontally_overlaps = panel_left < hud_right && panel_right > hud_left;
    if !horizontally_overlaps {
        return geom;
    }
    let min_top = hud.pos[1] + hud.size[1] + gap;
    let top = panel_top_y(&geom);
    if top < min_top {
        let shift = min_top - top;
        geom.pos[1] += shift;
        geom.window_height = (geom.window_height - shift).max(80.0);
    }
    geom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_panel_matches_layout_on_1080p() {
        let geom = default_real_boss_panel_geometry([1920.0, 1080.0], None, 1.0);
        assert_eq!(geom.pivot, [1.0, 0.0]);
        assert!((geom.pos[0] - 1915.0).abs() < 0.01);
        assert!((geom.width - 480.0).abs() < 0.01);
    }
}
