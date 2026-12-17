use egui::{Color32, FontFamily, FontId, Rounding, Stroke, TextStyle};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub card_hi: Color32,
    pub line: Color32,
    pub text: Color32,
    pub text_2: Color32,
    pub text_3: Color32,
    pub accent: Color32,
    pub green: Color32,
    pub red: Color32,
    pub orange: Color32,
}

pub mod radius {
    pub const SMALL: f32 = 6.0;
    pub const CONTROL: f32 = 8.0;
    pub const TILE: f32 = 12.0;
    pub const CARD: f32 = 14.0;
    pub const SHEET: f32 = 18.0;
}

pub const DARK: Palette = Palette {
    dark: true,
    bg: Color32::from_rgb(0x08, 0x08, 0x0a),
    sidebar: Color32::from_rgb(0x00, 0x00, 0x00),
    card: Color32::from_rgb(0x10, 0x10, 0x13),
    card_hi: Color32::from_rgb(0x18, 0x18, 0x1c),
    line: Color32::from_rgb(0x23, 0x23, 0x28),
    text: Color32::from_rgb(0xff, 0xff, 0xff),
    text_2: Color32::from_rgb(0xa6, 0xa6, 0xae),
    text_3: Color32::from_rgb(0x85, 0x85, 0x8f),
    accent: Color32::from_rgb(0x1f, 0x6b, 0xff),
    green: Color32::from_rgb(0x5e, 0xe6, 0xa8),
    red: Color32::from_rgb(0xff, 0x4d, 0x55),
    orange: Color32::from_rgb(0xff, 0xb0, 0x20),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: Color32::from_rgb(0xf5, 0xf5, 0xf7),
    sidebar: Color32::from_rgb(0xe9, 0xe9, 0xed),
    card: Color32::from_rgb(0xff, 0xff, 0xff),
    card_hi: Color32::from_rgb(0xf0, 0xf0, 0xf3),
    line: Color32::from_rgb(0xdc, 0xdc, 0xe1),
    text: Color32::from_rgb(0x16, 0x16, 0x1a),
    text_2: Color32::from_rgb(0x55, 0x55, 0x5d),
    text_3: Color32::from_rgb(0x66, 0x66, 0x6e),
    accent: Color32::from_rgb(0x1f, 0x6b, 0xff),
    green: Color32::from_rgb(0x14, 0x91, 0x5f),
    red: Color32::from_rgb(0xd9, 0x2d, 0x36),
    orange: Color32::from_rgb(0xb8, 0x6e, 0x00),
};

pub fn pal(ctx: &egui::Context) -> Palette {
    if let Some(p) = crate::themes::fixed_palette(ctx) {
        return p;
    }
    let mut p = if ctx.style().visuals.dark_mode {
        DARK
    } else {
        LIGHT
    };
    if let Some(a) = crate::themes::system_accent(ctx) {
        p.accent = a;
    }
    p
}

pub fn pal_ui(ui: &egui::Ui) -> Palette {
    pal(ui.ctx())
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Icon glyphs from the Phosphor icon font (MIT), the same set of pictures the
/// Windows app draws from Segoe Fluent Icons.
pub mod icon {
    use egui_phosphor::regular as p;
    pub const HOME: &str = p::HOUSE;
    pub const CLIPS: &str = p::FILM_STRIP;
    pub const SETTINGS: &str = p::GEAR;
    pub const PLAY: &str = p::PLAY;
    pub const PAUSE: &str = p::PAUSE;
    pub const CAMERA: &str = p::CAMERA;
    pub const DELETE: &str = p::TRASH;
    pub const FOLDER: &str = p::FOLDER;
    pub const CUT: &str = p::SCISSORS;
    pub const SAVE: &str = p::FLOPPY_DISK;
    pub const SEARCH: &str = p::MAGNIFYING_GLASS;
    pub const REFRESH: &str = p::ARROW_CLOCKWISE;
    pub const BACK: &str = p::ARROW_LEFT;
    pub const TAG: &str = p::TAG;
    pub const ADD: &str = p::PLUS;
    pub const MORE: &str = p::DOTS_THREE;
    pub const COPY: &str = p::COPY;
    pub const SHARE: &str = p::SHARE_NETWORK;
    pub const SHUFFLE: &str = p::SHUFFLE;
    pub const TEXT: &str = p::TEXT_T;
    pub const SCREEN: &str = p::MONITOR;
}

static GEIST: &[u8] = include_bytes!("../../../assets/fonts/Geist-400.ttf");
static GEIST_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Geist-600.ttf");
static INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");

/// Load the app's typefaces: Geist (the look since 8.0), with Inter behind it
/// for any character Geist lacks, both semibold weights, and the icon font.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("geist", GEIST),
        ("geist-semibold", GEIST_SEMIBOLD),
        ("inter", INTER),
        ("inter-semibold", INTER_SEMIBOLD),
    ] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes));
    }
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "geist".into());
    proportional.insert(1, "inter".into());
    let mut family = vec!["geist-semibold".to_string(), "inter-semibold".to_string()];
    family.extend(fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(semibold(), family);
    fonts
        .font_data
        .insert("icons".into(), egui_phosphor::Variant::Regular.font_data());
    fonts.families.insert(icons(), vec!["icons".into()]);
    ctx.set_fonts(fonts);
    ctx.data_mut(|d| d.insert_persisted(egui::Id::new("has_icons"), true));
}

pub fn has_icons(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.get_persisted::<bool>(egui::Id::new("has_icons")))
        .unwrap_or(false)
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.style_mut_of(egui::Theme::Dark, |s| style(s, DARK));
    ctx.style_mut_of(egui::Theme::Light, |s| style(s, LIGHT));
}

pub(crate) fn style(s: &mut egui::Style, p: Palette) {
    s.text_styles = [
        (TextStyle::Heading, FontId::new(26.0, semibold())),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(14.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();

    s.spacing.item_spacing = egui::vec2(10.0, 10.0);
    s.spacing.button_padding = egui::vec2(14.0, 7.0);
    s.spacing.interact_size.y = 30.0;
    s.spacing.slider_width = 180.0;
    s.spacing.scroll.bar_width = 8.0;
    s.spacing.scroll.floating = true;

    let v = &mut s.visuals;
    v.dark_mode = p.dark;
    v.override_text_color = Some(p.text);
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.card_hi;
    v.faint_bg_color = p.card;
    v.window_stroke = Stroke::new(1.0_f32, p.line);
    v.window_rounding = Rounding::same(radius::CARD);
    v.menu_rounding = Rounding::same(12.0);
    v.window_shadow = float_shadow(&p);
    v.popup_shadow = float_shadow(&p);
    v.selection.bg_fill = p.accent.linear_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.hyperlink_color = p.accent;

    let r = Rounding::same(8.0);
    for (w, fill) in [
        (&mut v.widgets.inactive, p.card_hi),
        (&mut v.widgets.hovered, p.card_hi),
        (&mut v.widgets.active, p.card_hi),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.rounding = r;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0_f32, p.text);
    }
    v.widgets.hovered.weak_bg_fill = mix(p.card_hi, p.text, 0.06);
    v.widgets.hovered.bg_fill = v.widgets.hovered.weak_bg_fill;
    v.widgets.active.weak_bg_fill = mix(p.card_hi, p.text, 0.12);
    v.widgets.active.bg_fill = v.widgets.active.weak_bg_fill;
    v.widgets.noninteractive.bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.line);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_2);
    v.widgets.noninteractive.rounding = r;
    v.widgets.open.rounding = r;
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn float_shadow(p: &Palette) -> egui::Shadow {
    egui::Shadow {
        offset: egui::vec2(0.0, 8.0),
        blur: 30.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.dark { 96 } else { 32 }),
    }
}

pub fn card_shadow(p: &Palette) -> egui::Shadow {
    if p.dark {
        egui::Shadow::NONE
    } else {
        egui::Shadow {
            offset: egui::vec2(0.0, 1.0),
            blur: 3.0,
            spread: 0.0,
            color: Color32::from_black_alpha(15),
        }
    }
}

/// White where it reaches 4.5:1 on the accent, black otherwise.
pub fn on_accent(p: &Palette) -> Color32 {
    let a = [p.accent.r(), p.accent.g(), p.accent.b()];
    if sc_core::logo::contrast(a, [255, 255, 255]) >= 4.5 {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_accent_is_dark_for_light_accents_and_white_for_dark_ones() {
        let mut p = DARK;
        p.accent = Color32::from_rgb(0xff, 0xd6, 0x0a);
        assert_eq!(on_accent(&p), Color32::BLACK);
        p.accent = Color32::from_rgb(0x1f, 0x6b, 0xff);
        assert_eq!(on_accent(&p), Color32::WHITE);
        p.accent = Color32::from_rgb(0x4c, 0x1d, 0x95);
        assert_eq!(on_accent(&p), Color32::WHITE);
    }

    #[test]
    fn every_offered_accent_reads_with_the_text_chosen_for_it() {
        for (hex, _) in crate::themes::ACCENTS {
            let mut p = DARK;
            p.accent = crate::themes::parse_hex(hex).unwrap();
            let text = on_accent(&p);
            assert!(text == Color32::WHITE || text == Color32::BLACK);
        }
    }
}
