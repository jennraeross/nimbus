//! The theme bridge: craft-theme tokens to egui colours and styles.

use craft_theme::{ColorToken, Tokens};
use egui::{Color32, Stroke, Visuals};

/// Optional syntax colours read from a Strata theme's `syntax_*` keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyntaxColors {
    /// Keywords and storage words.
    pub keyword: Option<Color32>,
    /// Strings and characters.
    pub string: Option<Color32>,
    /// Numbers and constants.
    pub constant: Option<Color32>,
    /// Type and class names.
    pub type_name: Option<Color32>,
    /// Macros and preprocessor lines.
    pub preprocessor: Option<Color32>,
}

impl SyntaxColors {
    /// Reads the optional `syntax_*` keys from a parsed Strata TOML theme.
    pub fn from_toml(value: &toml::Value) -> Self {
        let get = |key: &str| value.get(key).and_then(|v| v.as_str()).and_then(parse_hex);
        SyntaxColors {
            keyword: get("syntax_keyword"),
            string: get("syntax_string"),
            constant: get("syntax_constant"),
            type_name: get("syntax_type"),
            preprocessor: get("syntax_preprocessor"),
        }
    }

    /// Whether no syntax colour was set.
    pub fn is_empty(&self) -> bool {
        self.keyword.is_none()
            && self.string.is_none()
            && self.constant.is_none()
            && self.type_name.is_none()
            && self.preprocessor.is_none()
    }
}

/// Parses `#rrggbb` or `#rrggbbaa` into a colour.
pub fn parse_hex(text: &str) -> Option<Color32> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(hex.get(range)?, 16).ok();
    let r = channel(0..2)?;
    let g = channel(2..4)?;
    let b = channel(4..6)?;
    let a = if hex.len() == 8 { channel(6..8)? } else { 255 };
    Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

/// The colours the file manager draws with, taken from the active theme's tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Window background.
    pub bg: Color32,
    /// Panels and sidebars.
    pub panel: Color32,
    /// Title and status bars.
    pub chrome: Color32,
    /// Menus and popups.
    pub raised: Color32,
    /// Fields and wells.
    pub sunken: Color32,
    /// Body text.
    pub text: Color32,
    /// Secondary text.
    pub muted: Color32,
    /// Hints.
    pub faint: Color32,
    /// Accent fill.
    pub accent: Color32,
    /// Accent as text.
    pub accent_text: Color32,
    /// Text on the accent fill.
    pub on_accent: Color32,
    /// Errors and destructive actions.
    pub danger: Color32,
    /// Lines between areas.
    pub border: Color32,
    /// Thin separators.
    pub divider: Color32,
    /// The focus ring.
    pub focus: Color32,
    /// The selected row fill.
    pub selected: Color32,
    /// Text on a selected row.
    pub on_selected: Color32,
    /// Hover fill.
    pub hover: Color32,
    /// Pressed fill.
    pub pressed: Color32,
    /// Window shadows.
    pub shadow: Color32,
    /// Sidebar and top bar surface.
    pub sidebar: Color32,
    /// Miller column and toolbar surface.
    pub column: Color32,
    /// Preview pane surface.
    pub preview: Color32,
    /// Soft accent fill for active controls.
    pub accent_soft: Color32,
    /// Soft accent border for active controls.
    pub accent_border: Color32,
    /// The active selected row fill.
    pub fill_strong: Color32,
    /// Quiet fill for hovered and open parent rows.
    pub fill_quiet: Color32,
    /// Icon accent: amber.
    pub amber: Color32,
    /// Icon accent: green.
    pub green: Color32,
    /// Icon accent: pink.
    pub pink: Color32,
    /// Icon accent: blue.
    pub blue: Color32,
    /// Icon accent: violet.
    pub violet: Color32,
    /// Muted folder and ignored entry color.
    pub icon_muted: Color32,
    /// File page fill.
    pub icon_paper: Color32,
    /// File page edge.
    pub icon_edge: Color32,
    /// Syntax colours from the active Strata theme, when it has them.
    pub syntax: Option<SyntaxColors>,
}

/// Mixes two colours: `t` 0 keeps `a`, `t` 1 gives `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        lerp(a.a(), b.a()),
    )
}

/// The same colour with a new alpha.
pub fn alpha(color: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

fn c32(tokens: &Tokens, token: ColorToken) -> Color32 {
    let [r, g, b, a] = tokens.color(token).0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

impl Palette {
    /// Reads every colour a file manager needs from resolved tokens.
    pub fn from_tokens(tokens: &Tokens) -> Self {
        let bg = c32(tokens, ColorToken::SurfaceBackground);
        let panel = c32(tokens, ColorToken::SurfacePanel);
        let raised = c32(tokens, ColorToken::SurfaceRaised);
        let accent = c32(tokens, ColorToken::AccentSolid);
        let light = is_light(bg);
        let mut palette = Palette {
            bg,
            panel,
            chrome: c32(tokens, ColorToken::SurfaceChrome),
            raised,
            sunken: c32(tokens, ColorToken::SurfaceSunken),
            text: c32(tokens, ColorToken::TextNormal),
            muted: c32(tokens, ColorToken::TextMuted),
            faint: c32(tokens, ColorToken::TextFaint),
            accent,
            accent_text: c32(tokens, ColorToken::AccentText),
            on_accent: c32(tokens, ColorToken::TextOnAccent),
            danger: c32(tokens, ColorToken::StatusBadSolid),
            border: c32(tokens, ColorToken::LineBorder),
            divider: c32(tokens, ColorToken::LineDivider),
            focus: c32(tokens, ColorToken::LineFocus),
            selected: c32(tokens, ColorToken::StateSelected),
            on_selected: c32(tokens, ColorToken::TextOnSelected),
            hover: c32(tokens, ColorToken::StateHover),
            pressed: c32(tokens, ColorToken::StatePressed),
            shadow: c32(tokens, ColorToken::SurfaceShadow),
            sidebar: panel,
            column: mix(bg, raised, 0.5),
            preview: mix(bg, panel, 0.45),
            accent_soft: mix(panel, accent, 0.16),
            accent_border: alpha(accent, 90),
            fill_strong: mix(bg, accent, 0.16),
            fill_quiet: mix(bg, accent, 0.07),
            amber: Color32::from_rgb(0xF0, 0xB9, 0x79),
            green: Color32::from_rgb(0x6F, 0xD3, 0xA8),
            pink: Color32::from_rgb(0xF0, 0x8F, 0xA8),
            blue: Color32::from_rgb(0x78, 0xB8, 0xF5),
            violet: Color32::from_rgb(0xB4, 0x9C, 0xF7),
            icon_muted: Color32::from_rgb(0x4A, 0x55, 0x6B),
            icon_paper: Color32::from_rgb(0x24, 0x30, 0x47),
            icon_edge: Color32::from_rgb(0x40, 0x50, 0x6B),
            syntax: None,
        };
        if light {
            palette.amber = Color32::from_rgb(0xC4, 0x82, 0x2E);
            palette.green = Color32::from_rgb(0x2E, 0x9B, 0x6F);
            palette.pink = Color32::from_rgb(0xD1, 0x5A, 0x7A);
            palette.blue = Color32::from_rgb(0x3B, 0x7D, 0xCF);
            palette.violet = Color32::from_rgb(0x7C, 0x5F, 0xD3);
            palette.icon_muted = Color32::from_rgb(0x9A, 0xA4, 0xB8);
            palette.icon_paper = Color32::from_rgb(0xFF, 0xFF, 0xFF);
            palette.icon_edge = Color32::from_rgb(0xB9, 0xC2, 0xD4);
            palette.fill_strong = mix(bg, accent, 0.22);
            palette.fill_quiet = mix(bg, accent, 0.09);
        }
        palette
    }

    /// A stand-in palette for a theme that has not been resolved yet.
    pub fn placeholder(dark: bool) -> Self {
        let bg = if dark {
            Color32::from_rgb(24, 24, 30)
        } else {
            Color32::from_rgb(245, 245, 248)
        };
        let text = if dark {
            Color32::from_rgb(226, 226, 234)
        } else {
            Color32::from_rgb(26, 26, 32)
        };
        Palette {
            bg,
            panel: bg,
            chrome: bg,
            raised: bg,
            sunken: bg,
            text,
            muted: text.gamma_multiply(0.7),
            faint: text.gamma_multiply(0.5),
            accent: Color32::from_rgb(122, 162, 247),
            accent_text: Color32::from_rgb(122, 162, 247),
            on_accent: Color32::from_rgb(16, 16, 20),
            danger: Color32::from_rgb(247, 118, 142),
            border: text.gamma_multiply(0.2),
            divider: text.gamma_multiply(0.12),
            focus: Color32::from_rgb(122, 162, 247),
            selected: Color32::from_rgb(45, 58, 92),
            on_selected: text,
            hover: text.gamma_multiply(0.08),
            pressed: text.gamma_multiply(0.14),
            shadow: Color32::from_black_alpha(90),
            sidebar: bg,
            column: bg,
            preview: bg,
            accent_soft: Color32::from_rgb(38, 43, 70),
            accent_border: Color32::from_rgba_unmultiplied(0x93, 0xAD, 0xFF, 90),
            fill_strong: Color32::from_rgb(38, 52, 82),
            fill_quiet: Color32::from_rgb(30, 39, 57),
            amber: Color32::from_rgb(0xF0, 0xB9, 0x79),
            green: Color32::from_rgb(0x6F, 0xD3, 0xA8),
            pink: Color32::from_rgb(0xF0, 0x8F, 0xA8),
            blue: Color32::from_rgb(0x78, 0xB8, 0xF5),
            violet: Color32::from_rgb(0xB4, 0x9C, 0xF7),
            icon_muted: Color32::from_rgb(0x4A, 0x55, 0x6B),
            icon_paper: Color32::from_rgb(0x24, 0x30, 0x47),
            icon_edge: Color32::from_rgb(0x40, 0x50, 0x6B),
            syntax: None,
        }
    }

    /// A colour with a selected/hover mix, for list rows.
    pub fn row_fill(&self, selected: bool, hovered: bool) -> Color32 {
        if selected {
            self.selected
        } else if hovered {
            self.hover
        } else {
            Color32::TRANSPARENT
        }
    }

    /// Whether the theme is a dark one, from its background.
    pub fn is_dark(&self) -> bool {
        !is_light(self.bg)
    }
}

fn is_light(bg: Color32) -> bool {
    let [r, g, b, _] = bg.to_array();
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) >= 128.0
}

/// Applies the palette to a context. The only place that writes an egui style.
pub fn apply(ctx: &egui::Context, palette: &Palette, text_scale: f32, density: f32) {
    let dark = palette.is_dark();
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = palette.bg;
    visuals.window_fill = palette.panel;
    visuals.extreme_bg_color = palette.sunken;
    visuals.faint_bg_color = palette.chrome;
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.hyperlink_color = palette.accent_text;
    visuals.selection.bg_fill = palette.selected;
    visuals.selection.stroke = Stroke::new(1.0, palette.on_selected);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: palette.shadow,
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: palette.shadow,
    };

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = palette.panel;
    widgets.noninteractive.weak_bg_fill = palette.panel;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.divider);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    widgets.inactive.bg_fill = palette.raised;
    widgets.inactive.weak_bg_fill = palette.raised;
    widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);
    widgets.hovered.bg_fill = palette.hover;
    widgets.hovered.weak_bg_fill = palette.hover;
    widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border);
    widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text);
    widgets.active.bg_fill = palette.pressed;
    widgets.active.weak_bg_fill = palette.pressed;
    widgets.active.bg_stroke = Stroke::new(1.0, palette.focus);
    widgets.active.fg_stroke = Stroke::new(1.0, palette.text);
    widgets.open.bg_fill = palette.raised;
    widgets.open.weak_bg_fill = palette.raised;
    widgets.open.bg_stroke = Stroke::new(1.0, palette.border);
    widgets.open.fg_stroke = Stroke::new(1.0, palette.text);

    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    let mut style = (*ctx.style_of(theme)).clone();
    style.visuals = visuals;
    let body = 13.5 * text_scale;
    use egui::{FontFamily::Proportional, FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Heading, FontId::new(body * 1.45, Proportional)),
        (TextStyle::Body, FontId::new(body, Proportional)),
        (
            TextStyle::Monospace,
            FontId::new(body * 0.95, egui::FontFamily::Monospace),
        ),
        (TextStyle::Button, FontId::new(body, Proportional)),
        (TextStyle::Small, FontId::new(body * 0.85, Proportional)),
    ]
    .into();
    // Stop rubber-band overscroll, so scroll areas do not bounce past their edges.
    style.spacing.scroll.kinetic.rubber_band = false;
    style.spacing.item_spacing = egui::vec2(8.0 * density, 6.0 * density);
    style.spacing.button_padding = egui::vec2(12.0 * density, 6.0 * density);
    style.spacing.interact_size.y = 24.0 * density;
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(6);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(6);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(6);
    style.visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(6);
    ctx.set_style_of(theme, style);
}
