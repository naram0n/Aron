//! Colors and the small controls everything is made of.
use crate::ui::theme::{self, medium, regular};
use eframe::egui::{self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

#[derive(Clone, Copy)]
pub struct Colors {
    pub fg1: Color32,
    pub fg2: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub bar: Color32,
    pub panel: Color32,
    pub field: Color32,
    pub raised: Color32,
    pub page: Color32,
    pub deep: Color32,
    pub line: Color32,
    pub hover: Color32,
    pub accent: Color32,
    pub accent_dark: Color32,
    pub on_accent: Color32,
}

impl Colors {
    /// Bassed's colors in the roles of Cone's design.
    pub fn new(ctx: &egui::Context) -> Self {
        let c = theme::colors(ctx);
        let dark = ctx.theme() == egui::Theme::Dark;
        Self {
            fg1: c.text,
            fg2: c.text,
            text: mix(c.text, c.dim, 0.4),
            dim: c.dim,
            faint: mix(c.dim, c.side, 0.6),
            bar: c.side,
            panel: c.side,
            field: c.bg2,
            raised: c.hover,
            page: c.bg,
            deep: if dark { c.bg } else { c.track },
            line: c.hover,
            hover: if dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(18) },
            accent: c.accent,
            accent_dark: mix(c.side, c.accent, 0.35),
            on_accent: c.on_accent,
        }
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

pub fn icon(ui: &Ui, center: Pos2, size: f32, glyph: &str, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, glyph, theme::icon(size), color);
}

/// One line that ends in "…" when it is too long. Returns the drawn area.
pub fn label(ui: &Ui, at: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32, width: f32) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text.replace('\n', " "), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = ui.painter().layout_job(job);
    let rect = anchor.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, color);
    rect
}

pub fn icon_button(ui: &Ui, c: &Colors, rect: Rect, name: &str, tip: &str, on: bool) -> Response {
    let r = ui.interact(rect, Id::unique(("icon", tip, rect.min.x as i32, rect.min.y as i32)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, tip));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 4.0, c.hover);
    }
    let color = if on { c.accent } else if r.hovered() { c.fg2 } else { c.text };
    icon(ui, rect.center(), 24.0, name, color);
    r.on_hover_text(tip)
}

pub fn button(ui: &mut Ui, c: &Colors, text: &str, primary: bool) -> Response {
    let width = ui.fonts_mut(|f| f.layout_no_wrap(text.into(), medium(14.0), c.text).size().x) + 32.0;
    let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let (back, front) = if primary { (c.accent, c.on_accent) } else { (c.raised, c.fg2) };
    ui.painter().rect_filled(rect, 6.0, back);
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 6.0, c.hover);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, medium(14.0), front);
    r
}

/// A bar with a handle, as in the design. Double click goes back to `normal`.
pub fn slider(ui: &mut Ui, c: &Colors, name: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, normal: f32, shown: String) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    ui.painter().text(rect.left_top(), Align2::LEFT_TOP, name, regular(14.0), c.text);
    ui.painter().text(rect.right_top(), Align2::RIGHT_TOP, &shown, regular(14.0), c.dim);
    let bar = Rect::from_min_size(rect.min + vec2(0.0, 26.0), vec2(rect.width(), 16.0));
    let r = ui.interact(bar.expand2(vec2(0.0, 5.0)), ui.scope_id().with(name), Sense::click_and_drag());
    let (low, high) = (*range.start(), *range.end());
    let before = *value;
    if r.double_clicked() {
        *value = normal;
    } else if (r.dragged() || r.clicked()) && let Some(p) = r.interact_pointer_pos() {
        *value = (low + (p.x - bar.left() - 4.0) / (bar.width() - 8.0) * (high - low)).clamp(low, high);
        if (*value - normal).abs() < (high - low) * 0.015 {
            *value = normal;
        }
    }
    r.widget_info(|| egui::WidgetInfo::slider(true, *value as f64, name));
    let x = bar.left() + 4.0 + (*value - low) / (high - low) * (bar.width() - 8.0);
    ui.painter().rect_filled(bar, 4.0, c.deep);
    ui.painter().rect_filled(Rect::from_min_max(bar.min + Vec2::splat(2.0), pos2(x.max(bar.left() + 2.0), bar.bottom() - 2.0)), 3.0, c.accent_dark);
    ui.painter().rect_filled(Rect::from_center_size(pos2(x, bar.center().y), vec2(8.0, 24.0)), 4.0, if r.hovered() || r.dragged() { c.accent } else { mix(c.accent, Color32::BLACK, 0.15) });
    before != *value
}

fn row(ui: &mut Ui, c: &Colors, name: &str) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    label(ui, rect.left_center(), Align2::LEFT_CENTER, name, regular(14.0), c.text, rect.width() - 80.0);
    rect
}

pub fn toggle(ui: &mut Ui, c: &Colors, name: &str, on: &mut bool) -> bool {
    let rect = row(ui, c, name);
    let r = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    if r.clicked() {
        *on = !*on;
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
    let all = Rect::from_min_size(pos2(rect.right() - 64.0, rect.center().y - 14.0), vec2(64.0, 28.0));
    ui.painter().rect_filled(all, 6.0, c.deep);
    let inner = all.shrink(2.0);
    let (word, knob) = if *on { inner.split_left_right_at_x(inner.right() - 26.0) } else { let (k, w) = inner.split_left_right_at_x(inner.left() + 26.0); (w, k) };
    ui.painter().rect_filled(word, 4.0, if *on { c.accent_dark } else { c.panel });
    ui.painter().rect_filled(knob.shrink2(vec2(1.0, 0.0)), 4.0, if *on { c.accent } else { c.faint });
    ui.painter().text(word.center(), Align2::CENTER_CENTER, if *on { "ON" } else { "OFF" }, regular(12.0), if *on { c.accent } else { c.dim });
    if r.has_focus() {
        ui.painter().rect_stroke(all, 6.0, Stroke::new(1.0, c.accent), StrokeKind::Outside);
    }
    r.clicked()
}

/// Side by side choices. Returns the one just clicked.
pub fn choices(ui: &mut Ui, c: &Colors, name: &str, options: &[&str], chosen: usize) -> Option<usize> {
    if !name.is_empty() {
        ui.label(egui::RichText::new(name).font(regular(14.0)).color(c.text));
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(rect, 6.0, c.deep);
    let width = (rect.width() - 4.0) / options.len() as f32;
    let mut picked = None;
    for (i, option) in options.iter().enumerate() {
        let cell = Rect::from_min_size(rect.min + vec2(2.0 + width * i as f32, 2.0), vec2(width, 30.0)).shrink2(vec2(1.0, 0.0));
        let r = ui.interact(cell, ui.scope_id().with((name, option)), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, i == chosen, *option));
        let on = i == chosen;
        ui.painter().rect_filled(cell, 4.0, if on { c.accent_dark } else { c.panel });
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(cell, 4.0, c.hover);
        }
        label(ui, cell.center(), Align2::CENTER_CENTER, option, regular(13.0), if on { c.accent } else { c.dim }, cell.width() - 6.0);
        if r.clicked() {
            picked = Some(i);
        }
    }
    ui.add_space(8.0);
    picked
}

pub fn heading(ui: &mut Ui, c: &Colors, text: &str) {
    ui.add_space(16.0);
    ui.label(egui::RichText::new(text).font(medium(16.0)).color(c.fg1));
    ui.add_space(8.0);
}

/// A row in a menu or list.
pub fn menu_row(ui: &mut Ui, c: &Colors, picture: &str, text: &str, right: &str, on: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 6.0, c.hover);
    }
    let color = if on { c.accent } else if r.hovered() { c.fg1 } else { c.text };
    let mut left = rect.left() + 12.0;
    if !picture.is_empty() {
        icon(ui, pos2(left + 10.0, rect.center().y), 20.0, picture, color);
        left += 34.0;
    }
    let end = label(ui, rect.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, right, regular(13.0), c.dim, 140.0);
    label(ui, pos2(left, rect.center().y), Align2::LEFT_CENTER, text, regular(14.0), color, end.left() - left - 10.0);
    r
}
