mod boss_panel;
mod checks_panel;
mod font_resolve;
mod fonts;
mod frame_timing;
mod hud_window;
mod icon_atlas;
mod layout_engine;
mod metric_registry;
mod real_boss_panel;
mod render;
mod tile_render;
mod tracked_icon;
mod view_model;

pub use boss_panel::BossPanelState;
pub use checks_panel::ChecksPanelState;
pub use fonts::{setup_overlay_fonts, OverlayFontMap};
pub use frame_timing::{FrameTimingAccum, FrameTimingSnapshot};
pub use hud_window::{HudBounds, HudDragState};
pub use icon_atlas::IconAtlas;
pub use metric_registry::{resolve_metric_count, MetricValue};
pub use real_boss_panel::RealBossPanelState;
pub use render::render_overlay;
pub use view_model::{
    build_view_model, build_view_model_with, empty_view_model, OverlayViewModel,
    ViewModelBuildOptions,
};
