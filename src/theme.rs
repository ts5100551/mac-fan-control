//! Look of the settings window: dark graphite, hairlines and a single orange accent.

use eframe::egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme, vec2,
};

use crate::icon::ORANGE;

pub const ACCENT: Color32 = Color32::from_rgb(ORANGE[0], ORANGE[1], ORANGE[2]);
pub const ON_ACCENT: Color32 = Color32::from_rgb(27, 13, 6);
pub const DANGER: Color32 = Color32::from_rgb(255, 92, 82);
pub const TEXT: Color32 = Color32::from_rgb(244, 244, 242);
pub const DIM: Color32 = Color32::from_rgb(146, 149, 155);
pub const PANEL: Color32 = Color32::from_rgb(23, 24, 26);
/// Side rail and input fields.
pub const SUNKEN: Color32 = Color32::from_rgb(18, 19, 21);
pub const RAISED: Color32 = Color32::from_rgb(31, 33, 36);
pub const LINE: Color32 = Color32::from_rgb(52, 55, 60);

pub fn apply(ctx: &Context) {
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, 12.0, FontFamily::Proportional),
            (TextStyle::Body, 14.0, FontFamily::Proportional),
            (TextStyle::Button, 14.0, FontFamily::Proportional),
            (TextStyle::Heading, 18.0, FontFamily::Proportional),
            (TextStyle::Monospace, 13.0, FontFamily::Monospace),
        ]
        .map(|(name, size, family)| (name, FontId::new(size, family)))
        .into();
        style.spacing.button_padding = vec2(12.0, 5.0);
        style.spacing.interact_size.y = 28.0;

        let visuals = &mut style.visuals;
        visuals.panel_fill = PANEL;
        visuals.window_fill = PANEL;
        visuals.window_stroke = Stroke::new(1.0, LINE);
        visuals.extreme_bg_color = SUNKEN;
        visuals.faint_bg_color = RAISED;
        visuals.weak_text_color = Some(DIM);
        visuals.selection.bg_fill = Color32::from_rgb(42, 44, 48);
        visuals.selection.stroke = Stroke::new(1.0, TEXT);
        visuals.slider_trailing_fill = true;

        let radius = CornerRadius::same(3);
        visuals.window_corner_radius = radius;
        visuals.menu_corner_radius = radius;
        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        widgets.noninteractive.fg_stroke.color = TEXT;
        for (state, fill, border) in [
            (&mut widgets.inactive, SUNKEN, LINE),
            (&mut widgets.open, RAISED, ACCENT),
            (&mut widgets.hovered, RAISED, DIM),
            (&mut widgets.active, RAISED, ACCENT),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, border);
            state.fg_stroke = Stroke::new(1.0, TEXT);
            state.corner_radius = radius;
            state.expansion = 0.0;
        }
    });
}
