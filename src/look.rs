//! Fonts, colours, icons and the buttons used all over the window.

use eframe::egui::style::WidgetVisuals;
use eframe::egui::{
    Button, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin,
    Pos2, Response, RichText, Role, Stroke, TextStyle, TextWrapMode, Theme, Ui, Visuals,
    WidgetInfo, WidgetText, vec2,
};
use std::path::PathBuf;
use std::sync::Arc;

const HEAVY: &str = "heavy";
const ICONS: &str = "icons";
/// Buttons are at least this high.
pub const HEIGHT: f32 = 32.0;

/// The colours Windows 11 itself uses, in light and dark.
pub struct Colours {
    /// Behind everything.
    pub ground: Color32,
    /// Rows, notices and menus.
    pub surface: Color32,
    pub button: Color32,
    pub button_hovered: Color32,
    pub line: Color32,
    pub text: Color32,
    pub weak: Color32,
    /// The main button, with `on_blue` on it.
    pub blue: Color32,
    pub blue_hovered: Color32,
    pub on_blue: Color32,
    /// Links and focus.
    pub blue_text: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub red: Color32,
}

const LIGHT: Colours = Colours {
    ground: Color32::from_rgb(243, 243, 243),
    surface: Color32::from_rgb(255, 255, 255),
    button: Color32::from_rgb(240, 240, 240),
    button_hovered: Color32::from_rgb(229, 229, 229),
    line: Color32::from_rgb(208, 208, 208),
    text: Color32::from_rgb(27, 27, 27),
    weak: Color32::from_rgb(92, 92, 92),
    blue: Color32::from_rgb(0, 95, 184),
    blue_hovered: Color32::from_rgb(0, 82, 160),
    on_blue: Color32::from_rgb(255, 255, 255),
    blue_text: Color32::from_rgb(0, 62, 146),
    green: Color32::from_rgb(15, 123, 15),
    amber: Color32::from_rgb(157, 93, 0),
    red: Color32::from_rgb(196, 43, 28),
};

const DARK: Colours = Colours {
    ground: Color32::from_rgb(32, 32, 32),
    surface: Color32::from_rgb(43, 43, 43),
    button: Color32::from_rgb(56, 56, 56),
    button_hovered: Color32::from_rgb(68, 68, 68),
    line: Color32::from_rgb(72, 72, 72),
    text: Color32::from_rgb(255, 255, 255),
    weak: Color32::from_rgb(200, 200, 200),
    blue: Color32::from_rgb(96, 205, 255),
    blue_hovered: Color32::from_rgb(130, 216, 255),
    on_blue: Color32::from_rgb(0, 0, 0),
    blue_text: Color32::from_rgb(153, 235, 255),
    green: Color32::from_rgb(108, 203, 95),
    amber: Color32::from_rgb(252, 225, 0),
    red: Color32::from_rgb(255, 153, 164),
};

impl Colours {
    fn visuals(&self, theme: Theme) -> Visuals {
        let mut visuals = theme.default_visuals();
        let widget = |fill, line| WidgetVisuals {
            bg_fill: fill,
            weak_bg_fill: fill,
            bg_stroke: line,
            corner_radius: CornerRadius::same(5),
            fg_stroke: Stroke::new(1.0, self.text),
            expansion: 0.0,
        };
        let line = Stroke::new(1.0, self.line);
        visuals.widgets.noninteractive = widget(self.surface, line);
        visuals.widgets.inactive = widget(self.button, line);
        visuals.widgets.hovered = widget(self.button_hovered, line);
        // Also how a button looks when the keyboard is on it.
        visuals.widgets.active = widget(self.button_hovered, Stroke::new(2.0, self.blue_text));
        visuals.widgets.open = widget(self.button_hovered, line);
        visuals.selection.bg_fill = self.blue;
        visuals.selection.stroke = Stroke::new(1.0, self.on_blue);
        visuals.weak_text_color = Some(self.weak);
        visuals.hyperlink_color = self.blue_text;
        visuals.panel_fill = self.ground;
        visuals.window_fill = self.surface;
        visuals.window_stroke = line;
        visuals.extreme_bg_color = self.line;
        visuals
    }
}

pub fn colours(ui: &Ui) -> &'static Colours {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// Uses the fonts that come with Windows, and the colours above.
pub fn apply(ctx: &Context) {
    let windows = std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into());
    let folder = PathBuf::from(windows).join("Fonts");
    let mut fonts = FontDefinitions::default();
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    for (family, file) in [
        (FontFamily::Proportional, "segoeui.ttf"),
        (FontFamily::Name(HEAVY.into()), "seguisb.ttf"),
        (FontFamily::Name(ICONS.into()), "SegoeIcons.ttf"),
    ] {
        let mut names = fallbacks.clone();
        if let Ok(data) = std::fs::read(folder.join(file)) {
            let data = Arc::new(FontData::from_owned(data));
            fonts.font_data.insert(file.into(), data);
            names.insert(0, file.into());
        }
        fonts.families.insert(family, names);
    }
    ctx.set_fonts(fonts);

    ctx.set_visuals_of(Theme::Light, LIGHT.visuals(Theme::Light));
    ctx.set_visuals_of(Theme::Dark, DARK.visuals(Theme::Dark));
    ctx.all_styles_mut(|style| {
        for (text, size) in [
            (TextStyle::Small, 12.0),
            (TextStyle::Body, 14.0),
            (TextStyle::Button, 14.0),
            (TextStyle::Heading, 20.0),
        ] {
            style.text_styles.insert(text, FontId::proportional(size));
        }
        style.spacing.item_spacing = vec2(8.0, 4.0);
        style.spacing.button_padding = vec2(12.0, 5.0);
        style.spacing.interact_size.y = HEIGHT;
        style.spacing.menu_margin = Margin::same(6);
    });
}

/// Icons from the font that Windows 11 draws its own with.
#[derive(Clone, Copy)]
pub enum Icon {
    Add,
    Closed,
    Done,
    Down,
    Error,
    Open,
    Remove,
    Repair,
    Video,
    Waiting,
    Warning,
}

impl Icon {
    pub fn text(self, size: f32) -> RichText {
        let glyph = match self {
            Icon::Add => "\u{E710}",
            Icon::Closed => "\u{E76C}",
            Icon::Done => "\u{E930}",
            Icon::Down | Icon::Open => "\u{E70D}",
            Icon::Error => "\u{E783}",
            Icon::Remove => "\u{E711}",
            Icon::Repair => "\u{E90F}",
            Icon::Video => "\u{E714}",
            Icon::Waiting => "\u{E823}",
            Icon::Warning => "\u{E7BA}",
        };
        RichText::new(glyph)
            .family(FontFamily::Name(ICONS.into()))
            .size(size)
    }

    pub fn paint(self, ui: &Ui, center: Pos2, colour: Color32) {
        let text = WidgetText::from(self.text(16.0));
        let wrap = Some(TextWrapMode::Extend);
        let icon = text.into_galley(ui, wrap, f32::INFINITY, TextStyle::Body);
        let corner = center - icon.size() / 2.0;
        ui.painter().galley(corner, icon, colour);
    }
}

pub fn heavy(text: impl Into<String>) -> RichText {
    RichText::new(text).family(FontFamily::Name(HEAVY.into()))
}

/// The one coloured button, for the next step.
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let c = colours(ui);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = c.blue;
        widgets.hovered.weak_bg_fill = c.blue_hovered;
        widgets.active.weak_bg_fill = c.blue_hovered;
        widgets.active.bg_stroke.color = c.text;
        let text = heavy(text).color(c.on_blue);
        ui.add(Button::new(text).min_size(vec2(132.0, 36.0)))
    })
    .inner
}

/// A button without words. `name` says what it does, on hover and to screen readers.
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    let button = Button::new(icon.text(12.0))
        .frame_when_inactive(false)
        .min_size(vec2(HEIGHT, HEIGHT));
    let response = ui.scope(|ui| {
        // The usual padding would make it wider than high.
        ui.spacing_mut().button_padding.x = 0.0;
        ui.add(button)
    });
    named(response.inner, name).on_hover_text(name)
}

/// Gives a button that shows an icon a name that can be read aloud.
pub fn named(response: Response, name: &str) -> Response {
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contrast as the accessibility guidelines (WCAG) define it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let part = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn everything_is_readable() {
        for (theme, c) in [("light", LIGHT), ("dark", DARK)] {
            let mut pairs = vec![
                ("text on button", c.text, c.button),
                ("text on hovered button", c.text, c.button_hovered),
                ("main button", c.on_blue, c.blue),
                ("main button, hovered", c.on_blue, c.blue_hovered),
            ];
            for (ground, behind) in [("ground", c.ground), ("surface", c.surface)] {
                pairs.extend([
                    (ground, c.text, behind),
                    (ground, c.weak, behind),
                    (ground, c.blue_text, behind),
                    (ground, c.green, behind),
                    (ground, c.amber, behind),
                    (ground, c.red, behind),
                ]);
            }
            for (name, front, behind) in pairs {
                let contrast = contrast(front, behind);
                assert!(contrast >= 4.5, "{theme}, {name}, {front:?}: {contrast:.1}");
            }
        }
    }
}
