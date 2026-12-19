use std::path::PathBuf;
use std::sync::Arc;

use diskah_core::Kind;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Modal, Painter,
    Pos2, Rect, Stroke, StrokeKind, Style, TextStyle, Theme, Ui, Visuals, pos2,
};

/// Colours for one appearance.
///
/// The three file kind hues stay distinguishable in any pairing for readers
/// with the common forms of colour blindness, on both surfaces. Adding a fourth
/// hue would break that, which is why everything else is grey.
pub struct Palette {
    pub surface: Color32,
    pub plane: Color32,
    pub ink: Color32,
    pub ink_soft: Color32,
    pub line: Color32,
    pub hover: Color32,
    pub accent: Color32,
    pub danger: Color32,
    /// Folder backgrounds in the treemap, alternating by depth.
    pub folder: [Color32; 2],
    media: Color32,
    apps: Color32,
    archives: Color32,
    other: Color32,
}

const LIGHT: Palette = Palette {
    surface: Color32::from_rgb(0xff, 0xff, 0xff),
    plane: Color32::from_rgb(0xf6, 0xf6, 0xf6),
    ink: Color32::from_rgb(0x19, 0x19, 0x19),
    ink_soft: Color32::from_rgb(0x66, 0x66, 0x66),
    line: Color32::from_rgb(0xe0, 0xe0, 0xe0),
    hover: Color32::from_rgb(0xec, 0xec, 0xec),
    accent: Color32::from_rgb(0x25, 0x7d, 0xe0),
    danger: Color32::from_rgb(0xdc, 0x3c, 0x3d),
    folder: [Color32::from_rgb(0xe9, 0xe9, 0xe9), Color32::from_rgb(0xf7, 0xf7, 0xf7)],
    media: Color32::from_rgb(0x25, 0x7d, 0xe0),
    apps: Color32::from_rgb(0xf4, 0x72, 0x30),
    archives: Color32::from_rgb(0x00, 0xb8, 0x94),
    other: Color32::from_rgb(0xb4, 0xb4, 0xb4),
};

const DARK: Palette = Palette {
    surface: Color32::from_rgb(0x19, 0x19, 0x19),
    plane: Color32::from_rgb(0x10, 0x10, 0x10),
    ink: Color32::from_rgb(0xef, 0xef, 0xef),
    ink_soft: Color32::from_rgb(0x9c, 0x9c, 0x9c),
    line: Color32::from_rgb(0x30, 0x30, 0x30),
    hover: Color32::from_rgb(0x2a, 0x2a, 0x2a),
    accent: Color32::from_rgb(0x33, 0x8c, 0xed),
    danger: Color32::from_rgb(0xdc, 0x3c, 0x3d),
    folder: [Color32::from_rgb(0x28, 0x28, 0x28), Color32::from_rgb(0x1e, 0x1e, 0x1e)],
    media: Color32::from_rgb(0x33, 0x8c, 0xed),
    apps: Color32::from_rgb(0xe7, 0x66, 0x24),
    archives: Color32::from_rgb(0x00, 0xa8, 0x88),
    other: Color32::from_rgb(0x5c, 0x5c, 0x5c),
};

impl Palette {
    pub fn kind(&self, kind: Kind) -> Color32 {
        match kind {
            Kind::Media => self.media,
            Kind::Apps => self.apps,
            Kind::Archives => self.archives,
            Kind::Other => self.other,
        }
    }
}

/// Stripes, for space that is in use but holds no file anyone could open.
pub fn fill_hidden(painter: &Painter, palette: &Palette, rect: Rect, rounding: f32, faded: bool) {
    let strength = if faded { 0.2 } else { 0.55 };
    let stripe = palette.surface.lerp_to_gamma(palette.other, strength);
    let gap = if rect.width().min(rect.height()) > 14.0 { 8.0 } else { 4.0 };
    painter.rect_filled(rect, rounding, palette.surface);
    let clipped = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let mut x = rect.left() + gap / 2.0;
    while x < rect.right() + rect.height() {
        let ends = [pos2(x, rect.top()), pos2(x - rect.height(), rect.bottom())];
        clipped.line_segment(ends, Stroke::new(1.0, stripe));
        x += gap;
    }
    painter.rect_stroke(rect, rounding, Stroke::new(1.0, stripe), StrokeKind::Inside);
}

/// A tick in a filled circle.
pub fn tick(painter: &Painter, center: Pos2, radius: f32, fill: Color32) {
    painter.circle_filled(center, radius, fill);
    let points = [(-0.42, 0.04), (-0.1, 0.36), (0.45, -0.3)];
    let points = points.map(|(x, y)| center + egui::vec2(x, y) * radius).to_vec();
    painter.line(points, Stroke::new(radius * 0.23, ink_on(fill)));
}

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

/// White or near-black, whichever can be read on `fill`.
pub fn ink_on(fill: Color32) -> Color32 {
    // White needs 3:1 against the fill, the minimum for large or bold text.
    // It is preferred where possible because mixed ink looks restless.
    if 1.05 / (luminance(fill) + 0.05) >= 3.0 {
        Color32::WHITE
    } else {
        Color32::from_rgb(0x0b, 0x0b, 0x0b)
    }
}

fn luminance(color: Color32) -> f32 {
    let linear = egui::Rgba::from(color);
    0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
}

/// A dialog in front of everything else.
pub fn modal(ctx: &egui::Context, name: &'static str) -> Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(20);
    Modal::new(egui::Id::unique(name)).frame(frame)
}

pub fn install(ctx: &egui::Context) {
    if let Some(fonts) = windows_fonts() {
        ctx.set_fonts(fonts);
    }
    ctx.style_mut_of(Theme::Light, |style| apply(style, &LIGHT));
    ctx.style_mut_of(Theme::Dark, |style| apply(style, &DARK));
}

fn apply(style: &mut Style, palette: &Palette) {
    for (name, size) in [
        (TextStyle::Small, 11.5),
        (TextStyle::Body, 13.5),
        (TextStyle::Button, 13.5),
        (TextStyle::Heading, 20.0),
    ] {
        style.text_styles.insert(name, FontId::new(size, FontFamily::Proportional));
    }
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.interaction.selectable_labels = false;

    let visuals = &mut style.visuals;
    visuals.panel_fill = palette.surface;
    visuals.window_fill = palette.surface;
    visuals.window_stroke = Stroke::new(1.0, palette.line);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = palette.plane;
    visuals.faint_bg_color = palette.plane;
    visuals.weak_text_color = Some(palette.ink_soft);
    visuals.hyperlink_color = palette.accent;
    visuals.selection.bg_fill = palette.accent.gamma_multiply(0.25);
    visuals.selection.stroke = Stroke::new(1.0, palette.ink);
    set_widgets(visuals, palette);
}

fn set_widgets(visuals: &mut Visuals, palette: &Palette) {
    let widgets = &mut visuals.widgets;
    for widget in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(6);
        widget.fg_stroke.color = palette.ink;
        widget.bg_stroke = Stroke::new(1.0, palette.line);
        widget.expansion = 0.0;
    }
    widgets.noninteractive.bg_fill = palette.surface;
    widgets.inactive.weak_bg_fill = palette.surface;
    widgets.inactive.bg_fill = palette.hover;
    for widget in [&mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
        widget.weak_bg_fill = palette.hover;
        widget.bg_fill = palette.hover;
    }
    widgets.active.bg_stroke.color = palette.accent;
}

/// Segoe UI, so text looks like the rest of Windows. egui's own fonts stay
/// behind it for symbols it lacks.
fn windows_fonts() -> Option<FontDefinitions> {
    let windows = PathBuf::from(std::env::var_os("SystemRoot")?);
    let bytes = std::fs::read(windows.join(r"Fonts\segoeui.ttf")).ok()?;
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("Segoe UI".to_owned(), Arc::new(FontData::from_owned(bytes)));
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "Segoe UI".to_owned());
    Some(fonts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_readable_on_every_kind() {
        for palette in [&LIGHT, &DARK] {
            for kind in Kind::ALL {
                let fill = palette.kind(kind);
                let (a, b) = (luminance(fill), luminance(ink_on(fill)));
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 3.0, "{kind:?}: {contrast}");
            }
        }
    }
}
