//! The building blocks of every page.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Rect, Response, Role, Sense, StrokeKind,
    TextureId, Ui, WidgetInfo, pos2, text::LayoutJob, vec2,
};

use super::icons;
use super::theme::{Colors, colors, icon, medium, regular, semibold};

pub fn c(ui: &Ui) -> &'static Colors {
    colors(ui.ctx())
}

/// Draws one line of text inside `rect`, shortened with "…" if needed. Returns where it went.
pub fn text(ui: &Ui, rect: Rect, align: Align2, text: &str, font: FontId, color: Color32) -> Rect {
    if rect.width() < 4.0 {
        return Rect::from_min_size(rect.min, egui::Vec2::ZERO);
    }
    let mut job = LayoutJob::simple_singleline(text.replace(['\n', '\r'], " "), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let at = align.align_size_within_rect(galley.size(), rect);
    ui.painter()
        .with_clip_rect(rect.expand(1.0).intersect(ui.clip_rect()))
        .galley(at.min, galley, color);
    at
}

/// Text that opens something. Returns true when clicked.
pub fn link(ui: &Ui, rect: Rect, id: Id, name: &str, font: FontId, color: Color32) -> (bool, Rect) {
    let at = text(ui, rect, Align2::LEFT_CENTER, name, font, color);
    let r = ui.interact(at, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| WidgetInfo::labeled(Role::Link, true, name));
    if r.hovered() || r.has_focus() {
        ui.painter().hline(at.x_range(), at.bottom() - 1.0, (1.0, color));
    }
    (r.clicked(), at)
}

/// Several names separated by commas; returns the clicked one.
pub fn names(
    ui: &Ui,
    rect: Rect,
    id: Id,
    list: &[String],
    font: &FontId,
    color: Color32,
) -> Option<String> {
    let (mut left, mut clicked) = (rect.left(), None);
    for (i, name) in list.iter().enumerate() {
        let part = Rect::from_min_max(pos2(left, rect.top()), rect.max);
        if part.width() < 12.0 {
            break;
        }
        let (hit, at) = link(ui, part, id.with(i), name, font.clone(), color);
        if hit {
            clicked = Some(name.clone());
        }
        left = at.right();
        if i + 1 < list.len() {
            let part = Rect::from_min_max(pos2(left, rect.top()), rect.max);
            left = text(ui, part, Align2::LEFT_CENTER, ", ", font.clone(), color).right();
        }
    }
    clicked
}

pub fn picture(
    ui: &Ui,
    rect: Rect,
    radius: impl Into<CornerRadius>,
    texture: TextureId,
    tint: Color32,
) {
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().add(egui::epaint::RectShape::filled(rect, radius, tint).with_texture(texture, uv));
}

fn focus_ring(ui: &Ui, r: &Response, rect: Rect, radius: f32) {
    if r.has_focus() {
        ui.painter().rect_stroke(rect, radius, (2.0, c(ui).accent), StrokeKind::Inside);
    }
}

/// An icon that can be clicked.
pub fn icon_at(
    ui: &Ui,
    rect: Rect,
    id: Id,
    glyph: &str,
    size: f32,
    name: &str,
    color: Color32,
) -> Response {
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    if r.hovered() {
        let round = rect.height().min(rect.width()) / 2.0;
        ui.painter().rect_filled(
            Rect::from_center_size(rect.center(), egui::Vec2::splat(round * 2.0)),
            round,
            color.gamma_multiply(0.12),
        );
    }
    focus_ring(ui, &r, rect, 8.0);
    let color = if ui.is_enabled() { color } else { color.gamma_multiply(0.4) };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon(size), color);
    r.on_hover_text(name)
}

pub fn icon_button(ui: &mut Ui, glyph: &str, name: &str) -> Response {
    let (id, rect) = ui.allocate_space(vec2(34.0, 34.0));
    let color = c(ui).text;
    icon_at(ui, rect, id, glyph, 21.0, name, color)
}

/// A pill-shaped button with an icon.
pub fn button(ui: &mut Ui, glyph: &str, label: &str) -> Response {
    pill(ui, glyph, label, c(ui).bg2, c(ui).text)
}
pub fn main_button(ui: &mut Ui, glyph: &str, label: &str) -> Response {
    pill(ui, glyph, label, c(ui).accent, c(ui).on_accent)
}
pub fn danger_button(ui: &mut Ui, glyph: &str, label: &str) -> Response {
    pill(
        ui,
        glyph,
        label,
        c(ui).red,
        if ui.visuals().dark_mode { Color32::BLACK } else { Color32::WHITE },
    )
}

fn pill(ui: &mut Ui, glyph: &str, label: &str, fill: Color32, color: Color32) -> Response {
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(label.into(), medium(13.5), color));
    let icon_width = if glyph.is_empty() { 0.0 } else { 26.0 };
    let gap = if label.is_empty() { 0.0 } else { galley.size().x + 4.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(icon_width + gap + 24.0, 34.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    if ui.is_rect_visible(rect) {
        let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
        let fill = if r.hovered() { fill.lerp_to_gamma(color, 0.12) } else { fill };
        ui.painter().rect_filled(rect, 17.0, fill.gamma_multiply(fade));
        focus_ring(ui, &r, rect, 17.0);
        let color = color.gamma_multiply(fade);
        if !glyph.is_empty() {
            let at = pos2(rect.left() + 23.0, rect.center().y);
            ui.painter().text(at, Align2::CENTER_CENTER, glyph, icon(19.0), color);
        }
        let at = pos2(rect.left() + 12.0 + icon_width, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, color);
    }
    r
}

/// A search box for what is on the page or in the menu.
pub fn filter_box(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    ui.horizontal(|ui| {
        let edit = egui::TextEdit::singleline(text)
            .id_salt(hint)
            .hint_text(hint)
            .desired_width(width)
            .margin(vec2(12.0, 7.0));
        let r = ui.add(edit);
        if !text.is_empty() && icon_button(ui, icons::CLOSE, "Clear search").clicked() {
            text.clear();
            r.request_focus();
        }
        r
    })
    .inner
}

/// A menu entry with an icon.
pub fn item(ui: &mut Ui, glyph: &str, label: &str) -> bool {
    // Looked up first: inside `fonts_mut` egui is locked, and asking for the theme would hang.
    let color = c(ui).text;
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(label.into(), regular(13.5), color));
    // While the menu is measured, "available" is as wide as a menu may ever get.
    let available = if ui.is_sizing_pass() { 0.0 } else { ui.available_width() };
    let width = (galley.size().x + 56.0).max(available).max(200.0);
    let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let fade = if ui.is_enabled() { 1.0 } else { 0.45 };
    if (r.hovered() || r.has_focus()) && ui.is_enabled() {
        ui.painter().rect_filled(rect, 6.0, c(ui).hover);
    }
    let color = color.gamma_multiply(fade);
    ui.painter().text(
        rect.left_center() + vec2(18.0, 0.0),
        Align2::CENTER_CENTER,
        glyph,
        icon(18.0),
        color,
    );
    let at = rect.left_center() + vec2(38.0, -galley.size().y / 2.0);
    ui.painter().galley_with_override_text_color(at, galley, color);
    if r.clicked() {
        ui.close();
    }
    r.clicked()
}

/// A drop-down list. Returns true when the choice changed.
pub fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let before = *value;
    let shown = options.iter().find(|o| o.0 == *value).map_or("", |o| o.1);
    let r = egui::ComboBox::from_id_salt(ui.scope_id().with(name))
        .selected_text(shown)
        .width(170.0)
        .height(420.0)
        .show_ui(ui, |ui| {
            for (option, label) in options {
                ui.selectable_value(value, *option, *label);
            }
        });
    r.response.on_hover_text(name);
    *value != before
}

pub fn check(ui: &mut Ui, on: &mut bool, label: &str) -> bool {
    ui.checkbox(on, label).changed()
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(semibold(24.0)).color(c(ui).accent));
}
pub fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(text).font(semibold(18.0)).color(c(ui).accent));
}
pub fn dim(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(egui::RichText::new(text).size(13.0).color(c(ui).dim))
}

/// A message in the middle of an empty page.
pub fn empty(ui: &mut Ui, glyph: &str, text: &str, more: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.25).max(20.0));
        ui.label(egui::RichText::new(glyph).font(icon(72.0)).color(c(ui).dim.gamma_multiply(0.7)));
        ui.label(egui::RichText::new(text).font(medium(17.0)));
        if !more.is_empty() {
            dim(ui, more);
        }
        ui.add_space(8.0);
    });
}

/// A thin bar to drag, for the song position and the volume. `value` is 0 to 1.
/// Returns the response and the value under the pointer while it's dragged or clicked.
pub fn bar(
    ui: &Ui,
    rect: Rect,
    id: Id,
    value: f32,
    name: &str,
    step: f32,
) -> (Response, Option<f32>) {
    let r = ui.interact(rect, id, Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::slider(ui.is_enabled(), f64::from(value * 100.0), name));
    let active = r.hovered() || r.dragged() || r.has_focus();
    let height = if active { 6.0 } else { 4.0 };
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), height));
    let colors = c(ui);
    let value = value.clamp(0.0, 1.0);
    let x = track.left() + track.width() * value;
    ui.painter().rect_filled(track, height / 2.0, colors.track);
    let fill = if active { colors.accent } else { colors.fill };
    ui.painter().rect_filled(track.with_max_x(x), height / 2.0, fill);
    if active {
        ui.painter().circle_filled(pos2(x, track.center().y), 7.0, fill);
    }
    let mut new = None;
    if (r.dragged() || r.clicked() || r.drag_stopped() || r.is_pointer_button_down_on())
        && let Some(at) = r.interact_pointer_pos()
    {
        new = Some(((at.x - track.left()) / track.width()).clamp(0.0, 1.0));
    }
    if r.has_focus() {
        // Keeps the arrow keys here instead of moving to another control.
        let filter = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let key = |k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if key(egui::Key::ArrowLeft) {
            new = Some((value - step).max(0.0));
        }
        if key(egui::Key::ArrowRight) {
            new = Some((value + step).min(1.0));
        }
    }
    (r, new)
}

/// Mouse wheel movement in notches; up is positive.
pub fn wheel_steps(ui: &Ui) -> f32 {
    ui.input(|i| {
        let steps = i.events.iter().map(|e| match e {
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, .. } => {
                delta.y / 50.0
            }
            egui::Event::MouseWheel { delta, .. } => delta.y,
            _ => 0.0,
        });
        steps.sum()
    })
}

/// Splits `rect` into columns; negative widths share what is left in proportion.
pub fn columns<const N: usize>(rect: Rect, widths: [f32; N], gap: f32) -> [Rect; N] {
    let fixed: f32 = widths.iter().filter(|w| **w > 0.0).sum::<f32>() + gap * (N as f32 - 1.0);
    let shares: f32 = -widths.iter().filter(|w| **w < 0.0).sum::<f32>();
    let unit = ((rect.width() - fixed) / shares.max(0.001)).max(0.0);
    let mut x = rect.left();
    widths.map(|w| {
        let w = if w < 0.0 { -w * unit } else { w };
        let column = Rect::from_min_max(pos2(x, rect.top()), pos2(x + w, rect.bottom()));
        x += w + gap;
        column
    })
}
