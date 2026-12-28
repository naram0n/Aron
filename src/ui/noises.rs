//! The page of background noises: a tile to switch each one on, and its volume.

use eframe::egui::{
    Align2, Id, Rect, Role, ScrollArea, Sense, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

use super::{icons, theme::*, widgets::*};
use crate::{app::App, noise};

/// In the order of `noise::SOUNDS`.
const GLYPHS: [&str; noise::COUNT] = [
    icons::GRAIN,
    icons::BLUR_ON,
    icons::AIRWAVE,
    icons::RAINY,
    icons::THUNDERSTORM,
    icons::WATER,
    icons::TSUNAMI,
    icons::AIR,
    icons::RAVEN,
    icons::FIREPLACE,
    icons::COFFEE,
    icons::DRAW,
    icons::NIGHTS_STAY,
    icons::BEDTIME,
    icons::PSYCHOLOGY,
    icons::HEARING,
];

impl App {
    pub fn noises_page(&mut self, ui: &mut Ui) {
        let on = self.noises_on.iter().filter(|on| **on).count();
        let about = if on == 0 {
            "Mix as many as you like. Binaural beats need headphones.".into()
        } else {
            format!("{on} on")
        };
        self.head(ui, "Noises", &about, |app, ui| {
            ui.add_enabled_ui(on > 0, |ui| {
                if button(ui, icons::CLOSE, "Turn all off").clicked() {
                    (0..noise::COUNT).for_each(|i| app.set_noise(i, false));
                }
            });
        });
        ScrollArea::vertical().id_salt("noises").auto_shrink(false).show(ui, |ui| {
            let width = ui.available_width() - 8.0;
            let across = ((width / 230.0) as usize).clamp(1, 4);
            let cell = width / across as f32;
            let tile = (cell * 0.3).clamp(76.0, 149.0);
            let row = tile * 1.5;
            let shown: Vec<_> = (0..noise::COUNT).filter(|i| noise::available(*i)).collect();
            let size = vec2(width, shown.len().div_ceil(across) as f32 * row);
            let (all, _) = ui.allocate_exact_size(size, Sense::hover());
            for (n, i) in shown.into_iter().enumerate() {
                let at = vec2((n % across) as f32 * cell, (n / across) as f32 * row);
                let rect = Rect::from_min_size(all.min + at, vec2(cell - 14.0, tile));
                if ui.is_rect_visible(rect) {
                    self.noise_tile(ui, rect, i);
                }
            }
        });
    }

    fn noise_tile(&mut self, ui: &Ui, rect: Rect, i: usize) {
        let ((name, about, _), colors, on) = (noise::SOUNDS[i], c(ui), self.noises_on[i]);
        let id = Id::unique(("noise", i));
        let side = rect.height();
        let art = Rect::from_min_size(rect.min, vec2(side, side));
        let r = ui.interact(art, id, Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
        let (back, front) = match (on, r.hovered()) {
            (true, _) => (colors.accent, colors.on_accent),
            (_, true) => (colors.hover, colors.text),
            _ => (colors.bg2, colors.text),
        };
        ui.painter().rect_filled(art, 12.0, back);
        if r.has_focus() {
            ui.painter().rect_stroke(art, 12.0, (2.0, colors.text), StrokeKind::Inside);
        }
        ui.painter().text(art.center(), Align2::CENTER_CENTER, GLYPHS[i], icon(side * 0.45), front);
        if r.clicked() {
            self.set_noise(i, !on);
        }

        let left = art.right() + 14.0;
        let line = |y: f32, h: f32| {
            let middle = rect.center().y + y;
            Rect::from_min_max(pos2(left, middle - h / 2.0), pos2(rect.right(), middle + h / 2.0))
        };
        let lift = if about.is_empty() { -14.0 } else { -24.0 };
        text(ui, line(lift, 24.0), Align2::LEFT_CENTER, name, medium(16.0), colors.text);
        text(ui, line(-4.0, 18.0), Align2::LEFT_CENTER, about, regular(12.0), colors.dim);

        let low = line(19.0, 28.0);
        let speaker = Rect::from_min_size(low.min - vec2(5.0, 0.0), vec2(28.0, 28.0));
        let glyph = if on { icons::VOLUME_UP } else { icons::VOLUME_OFF };
        let label = format!("Turn {name} {}", if on { "off" } else { "on" });
        if icon_at(ui, speaker, id.with("speaker"), glyph, 19.0, &label, colors.text).clicked() {
            self.set_noise(i, !on);
        }
        let mut track = low.with_min_x(speaker.right() + 6.0);
        track.max.x = track.right().min(track.left() + 222.0);
        let volume = self.noise_volume(i);
        let (r, new) = bar(ui, track, id.with("bar"), volume, &format!("{name} volume"), 0.05);
        if let Some(new) = new {
            // Moving the bar of a silent noise is a way to ask for it.
            self.settings.noise_volumes.insert(name.into(), new);
            self.set_noise(i, true);
        }
        r.on_hover_text(format!("{:.0}%", volume * 100.0));
    }
}
