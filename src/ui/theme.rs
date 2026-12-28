//! Colours, fonts and egui's general look.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Shadow,
    Stroke, Theme,
};

pub const LOGO: &[u8] = include_bytes!("../../assets/logo.png");

pub struct Colors {
    pub bg: Color32,
    /// Cards, buttons and every second row.
    pub bg2: Color32,
    /// The playing or selected row.
    pub bg3: Color32,
    pub on_bg3: Color32,
    pub side: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub hover: Color32,
    pub track: Color32,
    pub fill: Color32,
    pub red: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const DARK: Colors = Colors {
    bg: rgb(0x212226),
    bg2: rgb(0x2F3137),
    bg3: rgb(0xC8DEF9),
    on_bg3: rgb(0x101216),
    side: rgb(0x2F3037),
    text: rgb(0xF2F3F5),
    dim: rgb(0xA0A3AB),
    accent: rgb(0xC8DEF9),
    on_accent: rgb(0x101216),
    hover: rgb(0x42454D),
    track: rgb(0x404040),
    fill: rgb(0xD3D3D4),
    red: rgb(0xFF6B81),
};

const LIGHT: Colors = Colors {
    bg: rgb(0xFFFFFF),
    bg2: rgb(0xE8EFF7),
    bg3: rgb(0xC8DEF9),
    on_bg3: rgb(0x101216),
    side: rgb(0xE8EFF7),
    text: rgb(0x17191C),
    dim: rgb(0x62666D),
    accent: rgb(0x3A7090),
    on_accent: rgb(0xFFFFFF),
    hover: rgb(0xD5E1EC),
    track: rgb(0xCCCCCC),
    fill: rgb(0x333333),
    red: rgb(0xC41236),
};

pub fn colors(ctx: &egui::Context) -> &'static Colors {
    match ctx.theme() {
        Theme::Dark => &DARK,
        Theme::Light => &LIGHT,
    }
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add("regular", include_bytes!("../../assets/Poppins-Regular.ttf"));
    add("medium", include_bytes!("../../assets/Poppins-Medium.ttf"));
    add("semibold", include_bytes!("../../assets/Poppins-SemiBold.ttf"));
    add("icons", include_bytes!("../../assets/icons.ttf"));
    add("milkdrop icon", include_bytes!("../../assets/icon-milkdrop.ttf"));
    // Futura's licence doesn't allow shipping it, so it is read from the user's installed fonts.
    // Poppins stays behind it, for letters Futura lacks and computers without it.
    let installed = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Microsoft/Windows/Fonts");
    for (name, file) in [
        ("futura regular", "FuturaStd-Book.otf"),
        ("futura medium", "FuturaStd-Medium.otf"),
        ("futura semibold", "FuturaStd-Heavy.otf"),
    ] {
        if let Ok(bytes) = std::fs::read(installed.join(file)) {
            // Futura sits too high in its line without this.
            let tweak = FontTweak { y_offset_factor: 0.1, ..Default::default() };
            let font = FontData::from_owned(bytes).tweak(tweak);
            fonts.font_data.insert(name.into(), Arc::new(font));
        }
    }
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, first) in [
        (FontFamily::Proportional, "regular"),
        (FontFamily::Name("medium".into()), "medium"),
        (FontFamily::Name("semibold".into()), "semibold"),
        (FontFamily::Name("icons".into()), "icons"),
    ] {
        // Icons are also reachable from normal text, for menus.
        let list =
            [format!("futura {first}"), first.into(), "icons".into(), "milkdrop icon".into()]
                .into_iter()
                .chain(fallback.iter().cloned())
                .filter(|name| fonts.font_data.contains_key(name))
                .collect();
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);

    for theme in [Theme::Dark, Theme::Light] {
        let c = if theme == Theme::Dark { &DARK } else { &LIGHT };
        ctx.style_mut_of(theme, |style| {
            use egui::TextStyle::*;
            for (kind, size) in [(Small, 12.0), (Body, 14.0), (Button, 14.0), (Heading, 22.0)] {
                style.text_styles.insert(kind, FontId::proportional(size));
            }
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.button_padding = egui::vec2(12.0, 6.0);
            style.spacing.interact_size.y = 32.0;
            style.spacing.menu_margin = 6.into();
            style.spacing.scroll = egui::style::ScrollStyle {
                bar_width: 9.0,
                handle_min_length: 36.0,
                ..egui::style::ScrollStyle::solid()
            };
            style.interaction.selectable_labels = false;
            style.interaction.tooltip_delay = 0.5;
            let v = &mut style.visuals;
            v.panel_fill = c.bg;
            v.window_fill = c.bg;
            v.extreme_bg_color = c.bg;
            v.text_edit_bg_color = Some(c.bg2);
            v.faint_bg_color = c.bg2;
            v.hyperlink_color = c.accent;
            v.override_text_color = None;
            v.window_corner_radius = CornerRadius::same(14);
            v.menu_corner_radius = CornerRadius::same(10);
            v.window_stroke = Stroke::new(1.0, c.hover);
            let shadow = Shadow {
                offset: [0, 4],
                blur: 18,
                spread: 0,
                color: Color32::from_black_alpha(90),
            };
            (v.window_shadow, v.popup_shadow) = (shadow, shadow);
            v.selection.bg_fill = c.accent.gamma_multiply(0.45);
            v.selection.stroke = Stroke::new(1.0, c.text);
            let states = [
                (&mut v.widgets.noninteractive, c.bg, c.text),
                (&mut v.widgets.inactive, c.bg2, c.text),
                (&mut v.widgets.hovered, c.hover, c.text),
                (&mut v.widgets.active, c.hover, c.text),
                (&mut v.widgets.open, c.hover, c.text),
            ];
            for (w, fill, text) in states {
                (w.bg_fill, w.weak_bg_fill) = (fill, fill);
                w.fg_stroke = Stroke::new(1.0, text);
                w.bg_stroke = Stroke::NONE;
                w.corner_radius = CornerRadius::same(8);
                w.expansion = 0.0;
            }
            // Scroll bars, check boxes and slider rails.
            v.widgets.inactive.bg_fill = c.hover;
            v.widgets.hovered.bg_fill = c.dim;
            v.widgets.active.bg_fill = c.dim;
            // Keeps keyboard focus visible.
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, c.dim.gamma_multiply(0.6));
            v.widgets.active.bg_stroke = Stroke::new(1.5, c.accent);
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.hover);
        });
    }
}
