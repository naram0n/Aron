//! The MilkDrop page. The full-screen player shows the same picture behind the song.

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Key, Rect, Role, Sense, Ui, WidgetInfo, pos2, vec2,
};

use super::{icons, theme::*, widgets::*};
use crate::{
    app::{App, Mode, Msg, Page},
    milkdrop::{self as md, VIRTUAL_KEY, Visuals, panel::ROWS},
};

/// MilkDrop's own keys, except Space, which plays and pauses everywhere in Bassed.
pub const KEYS: [(Key, VIRTUAL_KEY); 13] = [
    (Key::ArrowRight, md::VK_RIGHT),
    (Key::H, md::VK_H),
    (Key::Backspace, md::VK_BACK),
    (Key::L, md::VK_L),
    (Key::Backtick, md::VK_L),
    (Key::R, md::VK_R),
    (Key::M, md::VK_M),
    (Key::F, md::VK_F),
    (Key::F4, md::VK_F4),
    (Key::F5, md::VK_F5),
    (Key::T, md::VK_T),
    (Key::C, md::VK_C),
    (Key::P, md::VK_P),
];

/// White text that stays readable on any picture.
pub fn text_over(ui: &Ui, rect: Rect, align: Align2, line: &str, font: FontId, color: Color32) {
    let shadow = Color32::from_black_alpha(150);
    for by in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(1.0, 2.0)] {
        text(ui, rect.translate(by), align, line, font.clone(), shadow);
    }
    text(ui, rect, align, line, font, color);
}

impl App {
    /// The visuals are on screen in Bassed, or would be if they weren't in their own window.
    pub fn shows_visuals(&self) -> bool {
        self.mode == Mode::Full || (self.mode == Mode::Normal && *self.page() == Page::MilkDrop)
    }

    /// Draws the newest picture, and starts MilkDrop the first time. False if there is none.
    pub fn visuals_picture(&mut self, ui: &Ui, rect: Rect) -> bool {
        // Tests have no window, and shouldn't start the real thing.
        if self.window == 0 {
            return false;
        }
        let (post, ctx, window) = (self.post(), self.ctx.clone(), self.window);
        let visuals = self.visuals.get_or_insert_with(|| {
            Visuals::start(ctx, window, move |ask| post.send(Msg::Visuals(ask)))
        });
        let size = rect.size() * ui.pixels_per_point();
        let Some(texture) = visuals.picture(ui.ctx(), size) else { return false };
        picture(ui, rect, 0.0, texture, Color32::WHITE);
        true
    }

    pub fn milkdrop_page(&mut self, ui: &mut Ui) {
        // Up to the edges, unlike other pages.
        let rect = ui.clip_rect();
        ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
        if ui.interact(rect, Id::unique("visuals"), Sense::click()).double_clicked() {
            self.set_mode(Mode::Full);
        }
        let drawn = self.visuals_picture(ui, rect);
        let status = self.visuals.as_ref().map(Visuals::status).unwrap_or_default();
        if !drawn {
            let line = match &status.problem {
                Some(problem) => problem,
                None if status.popped => "MilkDrop is in its own window",
                None => "Starting MilkDrop",
            };
            let middle = Rect::from_center_size(rect.center(), vec2(rect.width() - 40.0, 30.0));
            text(ui, middle, Align2::CENTER_CENTER, line, medium(16.0), Color32::WHITE);
        }
        if status.problem.is_some() {
            let at = Rect::from_center_size(rect.center() + vec2(0.0, 44.0), vec2(120.0, 36.0));
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(at));
            if button(ui, icons::REFRESH, "Try again").clicked() {
                self.visuals = None;
            }
            return;
        }
        self.visuals_controls(ui, rect);
    }

    /// MilkDrop's controls in the top left corner, and its line of text in the right one.
    pub fn visuals_controls(&mut self, ui: &Ui, rect: Rect) {
        let Some(visuals) = &self.visuals else { return };
        let status = visuals.status();
        if status.problem.is_some() {
            return;
        }
        let full = self.mode == Mode::Full;
        // The button that leaves full screen is in this corner.
        let right = rect.right() - if full { 76.0 } else { 14.0 };
        let info = Rect::from_min_max(
            pos2(rect.left() + 340.0, rect.top() + 14.0),
            pos2(right, rect.top() + 44.0),
        );
        text_over(ui, info, Align2::RIGHT_CENTER, &status.info, regular(13.5), Color32::WHITE);

        let rows: Vec<(&str, &str, VIRTUAL_KEY)> = ROWS
            .into_iter()
            .filter_map(|(label, keys, key)| match key {
                // Bassed has these already, or they are about the other window.
                md::PLAY | md::NEXT_SONG | md::PREVIOUS_SONG | md::VK_F7 | md::VK_ESCAPE => None,
                md::VK_SPACE => Some((label, "→", key)),
                md::VK_P if !status.popped => Some(("Open in its own window", keys, key)),
                _ => Some((label, keys, key)),
            })
            .collect();
        let height = ((rect.height() - 24.0) / rows.len() as f32).min(30.0);
        let place = Rect::from_min_size(
            rect.min + vec2(12.0, 12.0),
            vec2(310.0, height * rows.len() as f32),
        );
        let one = [("Show controls", "C", md::VK_C)];
        let (rows, width) = if status.controls {
            (&rows[..], place.width())
        } else if ui.rect_contains_pointer(place) {
            (&one[..], 170.0)
        } else {
            return;
        };
        for (i, (label, keys, key)) in rows.iter().enumerate() {
            let at = Rect::from_min_size(
                place.min + vec2(0.0, i as f32 * height),
                vec2(width, height - 1.0),
            );
            let r = ui.interact(at, Id::unique(("visuals row", key.0)), Sense::click());
            let on = if *key == md::VK_F { full } else { status.on.contains(key) };
            r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, *label));
            let back = if r.hovered() || r.has_focus() {
                Color32::from_rgba_unmultiplied(70, 80, 96, 235)
            } else if on {
                Color32::from_rgba_unmultiplied(28, 60, 90, 215)
            } else {
                Color32::from_black_alpha(165)
            };
            ui.painter().rect_filled(at, 4.0, back);
            let line = at.shrink2(vec2(10.0, 0.0));
            let label = if on { format!("✓ {label}") } else { (*label).to_owned() };
            text(ui, line, Align2::LEFT_CENTER, &label, regular(13.5), Color32::WHITE);
            let soft = Color32::from_white_alpha(170);
            text(ui, line, Align2::RIGHT_CENTER, keys, regular(12.5), soft);
            if r.clicked() {
                visuals.press(*key);
            }
        }
    }
}
