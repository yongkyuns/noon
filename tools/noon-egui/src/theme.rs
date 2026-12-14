use eframe::egui::{
    self, Button, Color32, FontData, FontDefinitions, FontFamily, FontId, Response, RichText, Role,
    Stroke, Theme, Visuals, WidgetInfo,
};

const SYMBOLS: &str = "Material Symbols Rounded";
const CODE_FONT: &str = "Google Sans Code";
pub const SELECT: char = '\u{f82f}';
pub const RECTANGLE: char = '\u{eb54}';
pub const CIRCLE: char = '\u{e836}';
pub const HAND: char = '\u{e925}';
pub const PANELS: char = '\u{f114}';
pub const FOLDER: char = '\u{e2c8}';
pub const ANIMATE: char = '\u{e71c}';
pub const PLAY: char = '\u{e037}';
pub const PAUSE: char = '\u{e034}';
pub const EDIT: char = '\u{f097}';
pub const GROUP: char = '\u{e886}';
pub const FREEHAND: char = '\u{e155}';
pub const PATH: char = '\u{ebbb}';
pub const TEXT: char = '\u{e264}';
pub const START: char = '\u{e045}';
pub const END: char = '\u{e044}';
pub const TIMELINE: char = '\u{e922}';
pub const CLOSE: char = '\u{e5cd}';
pub const CONFIRM: char = '\u{e668}';
pub const UP: char = '\u{e5d8}';
pub const DOWN: char = '\u{e5db}';
pub const UNDO: char = '\u{e166}';
pub const REDO: char = '\u{e15a}';
pub const FIT: char = '\u{ea10}';
pub const COPY: char = '\u{e14d}';
pub const SAVE: char = '\u{e161}';
pub const DOWNLOAD: char = '\u{f090}';
pub const DELETE: char = '\u{e92e}';

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

struct Palette {
    surface: Color32,
    container: Color32,
    container_high: Color32,
    container_highest: Color32,
    ink: Color32,
    muted: Color32,
    outline: Color32,
    primary: Color32,
    primary_container: Color32,
}

const LIGHT: Palette = Palette {
    surface: rgb(0xfef7ff),
    container: rgb(0xf3edf7),
    container_high: rgb(0xece6f0),
    container_highest: rgb(0xe6e0e9),
    ink: rgb(0x1d1b20),
    muted: rgb(0x49454f),
    outline: rgb(0xcac4d0),
    primary: rgb(0x6750a4),
    primary_container: rgb(0xeaddff),
};
const DARK: Palette = Palette {
    surface: rgb(0x141218),
    container: rgb(0x211f26),
    container_high: rgb(0x2b2930),
    container_highest: rgb(0x36343b),
    ink: rgb(0xe6e0e9),
    muted: rgb(0xcac4d0),
    outline: rgb(0x49454f),
    primary: rgb(0xd0bcff),
    primary_container: rgb(0x4f378b),
};

impl Palette {
    fn visuals(&self, mut visuals: Visuals) -> Visuals {
        visuals.panel_fill = self.surface;
        visuals.window_fill = self.container;
        visuals.window_stroke = Stroke::new(1.0, self.outline);
        visuals.window_corner_radius = 16.0.into();
        visuals.menu_corner_radius = 12.0.into();
        visuals.faint_bg_color = self.container;
        visuals.extreme_bg_color = self.container_highest;
        visuals.weak_text_color = Some(self.muted);
        visuals.selection.bg_fill = self.primary_container;
        visuals.selection.stroke = Stroke::new(1.5, self.primary);
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.bg_fill = self.container_high;
            widget.weak_bg_fill = self.container_high;
            widget.corner_radius = 12.0.into();
            widget.fg_stroke.color = self.ink;
        }
        visuals.widgets.noninteractive.bg_stroke.color = self.outline;
        visuals.widgets.inactive.bg_stroke.color = self.outline;
        visuals.widgets.hovered.weak_bg_fill = self.container_highest;
        visuals.widgets.active.weak_bg_fill = self.primary_container;
        visuals.widgets.active.bg_stroke.color = self.primary;
        visuals
    }
}

pub fn configure(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        SYMBOLS.to_owned(),
        FontData::from_static(include_bytes!("../assets/material-symbols-rounded.ttf")).into(),
    );
    fonts.families.insert(family(), vec![SYMBOLS.to_owned()]);
    fonts.font_data.insert(
        CODE_FONT.to_owned(),
        FontData::from_static(include_bytes!("../assets/GoogleSansCode-Regular.ttf")).into(),
    );
    let mut code_fonts = vec![CODE_FONT.to_owned()];
    code_fonts.extend(fonts.families[&FontFamily::Monospace].iter().cloned());
    let code_family = FontFamily::Name(CODE_FONT.into());
    fonts.families.insert(code_family.clone(), code_fonts);
    ctx.set_fonts(fonts);
    ctx.set_visuals_of(Theme::Light, LIGHT.visuals(Visuals::light()));
    ctx.set_visuals_of(Theme::Dark, DARK.visuals(Visuals::dark()));
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            style
                .text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(13.0));
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                FontId::new(14.0, code_family.clone()),
            );
            style.spacing.window_margin = egui::Margin::same(11);
            style.spacing.button_padding = egui::vec2(10.0, 6.0);
            style.spacing.item_spacing = egui::vec2(6.0, 7.0);
            style.spacing.interact_size.y = 36.0;
        });
    }
}

pub(super) struct CodeColors {
    pub text: Color32,
    pub keyword: Color32,
    pub string: Color32,
    pub number: Color32,
    pub call: Color32,
    pub builtin: Color32,
    pub declaration: Color32,
    pub ty: Color32,
    pub comment: Color32,
    pub parameter: Color32,
    pub operator: Color32,
    pub punctuation: Color32,
    pub format: Color32,
    pub constant: Color32,
    pub invalid: Color32,
}

pub(super) fn code_colors(visuals: &Visuals) -> CodeColors {
    if visuals.dark_mode {
        CodeColors {
            text: DARK.ink,
            keyword: rgb(0xe4c6ff),
            string: rgb(0xa9e4b6),
            number: rgb(0xffc299),
            call: rgb(0xbbcdff),
            builtin: rgb(0xeab7e5),
            declaration: rgb(0xc1afff),
            ty: rgb(0xa1deec),
            comment: rgb(0xa3abbe),
            parameter: rgb(0xd1c9dd),
            operator: rgb(0xc1cfea),
            punctuation: DARK.muted,
            format: rgb(0xafd9d0),
            constant: rgb(0xf5b0ce),
            invalid: rgb(0xffb4ab),
        }
    } else {
        CodeColors {
            text: LIGHT.ink,
            keyword: rgb(0x7026a2),
            string: rgb(0x1c6545),
            number: rgb(0x943b16),
            call: rgb(0x2856a1),
            builtin: rgb(0x843569),
            declaration: rgb(0x51408d),
            ty: rgb(0x0d6276),
            comment: rgb(0x536479),
            parameter: rgb(0x4b4258),
            operator: rgb(0x435572),
            punctuation: LIGHT.muted,
            format: rgb(0x1a695b),
            constant: rgb(0x963255),
            invalid: rgb(0x9f2420),
        }
    }
}

fn family() -> FontFamily {
    FontFamily::Name(SYMBOLS.into())
}

pub fn icon(glyph: char) -> Button<'static> {
    Button::new(RichText::new(glyph.to_string()).font(FontId::new(24.0, family())))
        .min_size(egui::vec2(44.0, 44.0))
        .corner_radius(22.0)
        .frame_when_inactive(false)
}

pub fn primary_icon(glyph: char, visuals: &Visuals) -> Button<'static> {
    icon(glyph)
        .frame_when_inactive(true)
        .fill(visuals.selection.bg_fill)
}

pub fn describe(response: Response, label: &str, selected: Option<bool>) -> Response {
    named(response, label, selected).on_hover_text(label)
}

pub fn describe_shortcut(
    response: Response,
    label: &str,
    selected: Option<bool>,
    shortcut: egui::KeyboardShortcut,
) -> Response {
    let ctx = &response.ctx;
    let modifiers = shortcut.modifiers;
    let command = if modifiers.command {
        if ctx.os().is_mac() {
            "Meta+"
        } else {
            "Control+"
        }
    } else {
        ""
    };
    let shift = if modifiers.shift { "Shift+" } else { "" };
    let key = shortcut.logical_key.name();
    let tooltip = format!("{label} ({})", ctx.format_shortcut(&shortcut));
    let response = named(response, label, selected);
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_keyboard_shortcut(format!("{command}{shift}{key}"));
    });
    response.on_hover_text(tooltip)
}

fn named(response: Response, label: &str, selected: Option<bool>) -> Response {
    response.widget_info(|| match selected {
        Some(selected) => WidgetInfo::selected(Role::Button, response.enabled(), selected, label),
        None => WidgetInfo::labeled(Role::Button, response.enabled(), label),
    });
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_buttons_expose_their_name_and_toggle_state() {
        let ctx = egui::Context::default();
        configure(&ctx);
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = ui.add(icon(RECTANGLE).selected(true).frame_when_inactive(true));
            describe_shortcut(
                response,
                "Rectangle",
                Some(true),
                egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::R),
            );
        });
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.unwrap();
        let node = update
            .nodes
            .iter()
            .find_map(|(_, node)| (node.label() == Some("Rectangle")).then_some(node))
            .expect("the icon button has a human-readable name");
        assert_eq!(node.role(), Role::Button);
        assert!(node.toggled().is_some());
        assert_eq!(node.keyboard_shortcut(), Some("R"));
    }
}
