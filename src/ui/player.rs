//! The player bar, the mini player and the full-screen player.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, Id, PopupCloseBehavior, Rect, Sense, Ui, ViewportCommand, pos2, vec2,
};

use super::{covers, icons, milkdrop::text_over, songs::Kind, theme::*, widgets::*};
use crate::{
    app::{App, Mode, Page},
    model::*,
};

impl App {
    /// Shuffle, previous, play, next, repeat.
    fn transport(
        &mut self,
        ui: &Ui,
        center: egui::Pos2,
        scale: f32,
        color: Color32,
        accent: Color32,
    ) {
        let id = Id::unique(("transport", self.mode as u8));
        let at = |x: f32, size: f32| {
            Rect::from_center_size(center + vec2(x * scale, 0.0), vec2(size, size) * scale)
        };
        let on = |on: bool| if on { accent } else { color.gamma_multiply(0.75) };
        let shuffle = self.settings.shuffle;
        let label = if shuffle { "Shuffle is on" } else { "Shuffle is off" };
        if icon_at(
            ui,
            at(-104.0, 34.0),
            id.with(0),
            icons::SHUFFLE,
            20.0 * scale,
            label,
            on(shuffle),
        )
        .clicked()
        {
            self.toggle_shuffle();
        }
        if icon_at(
            ui,
            at(-56.0, 38.0),
            id.with(1),
            icons::SKIP_PREVIOUS,
            28.0 * scale,
            "Previous",
            color,
        )
        .clicked()
        {
            self.previous();
        }
        let (glyph, label) =
            if self.playing { (icons::PAUSE, "Pause") } else { (icons::PLAY_ARROW, "Play") };
        ui.painter().circle_filled(center, 21.0 * scale, accent);
        let inside = if accent == Color32::WHITE { Color32::BLACK } else { c(ui).on_accent };
        if icon_at(ui, at(0.0, 42.0), id.with(2), glyph, 30.0 * scale, label, inside).clicked() {
            self.toggle_play();
        }
        if icon_at(ui, at(56.0, 38.0), id.with(3), icons::SKIP_NEXT, 28.0 * scale, "Next", color)
            .clicked()
        {
            self.next(false);
        }
        let (glyph, label) = match self.settings.repeat {
            Repeat::Off => (icons::REPEAT, "Repeat is off"),
            Repeat::All => (icons::REPEAT, "Repeating the queue"),
            Repeat::One => (icons::REPEAT_ONE, "Repeating this song"),
        };
        let repeat = on(self.settings.repeat != Repeat::Off);
        if icon_at(ui, at(104.0, 34.0), id.with(4), glyph, 20.0 * scale, label, repeat).clicked() {
            self.next_repeat();
        }
    }

    /// The song's position; drags only jump when released.
    fn seek_bar(&mut self, ui: &Ui, rect: Rect) -> f64 {
        let length = self.duration().max(0.1);
        let shown = self.view.seek_drag.unwrap_or((self.position() / length) as f32);
        let step = (self.settings.seek_step / length as f32).min(0.5);
        let (r, new) = bar(
            ui,
            rect,
            Id::unique(("seek", self.mode as u8)),
            shown,
            "Position in the song",
            step,
        );
        if r.dragged() || r.is_pointer_button_down_on() {
            self.view.seek_drag = new.or(self.view.seek_drag);
        } else if let Some(to) = new.or(self.view.seek_drag.take()) {
            self.view.seek_drag = None;
            self.seek(f64::from(to) * length);
        }
        if r.hovered() {
            let notch = wheel_steps(ui);
            if notch != 0.0 {
                self.seek(self.position() + f64::from(notch * self.settings.seek_step));
            }
            if let Some(at) = r.hover_pos() {
                let part = ((at.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                r.show_tooltip_text(format_time(f64::from(part) * length));
            }
        }
        f64::from(shown) * length
    }

    fn volume(&mut self, ui: &Ui, rect: Rect, color: Color32) {
        let level = if self.settings.muted { 0.0 } else { self.settings.volume };
        let glyph = match level {
            l if l <= 0.0 => icons::VOLUME_OFF,
            l if l < 0.4 => icons::VOLUME_DOWN,
            _ => icons::VOLUME_UP,
        };
        let id = Id::unique(("volume", self.mode as u8));
        let button = Rect::from_min_size(rect.min, vec2(32.0, rect.height()));
        let label = if self.settings.muted { "Unmute" } else { "Mute" };
        if icon_at(ui, button, id.with("mute"), glyph, 21.0, label, color).clicked() {
            self.toggle_mute();
        }
        let track = Rect::from_min_max(pos2(button.right() + 6.0, rect.top()), rect.max);
        let (r, new) = bar(ui, track, id, level, "Volume", 0.05);
        if let Some(new) = new {
            self.set_volume(new);
        }
        if ui.rect_contains_pointer(rect) {
            let notch = wheel_steps(ui);
            if notch != 0.0 {
                self.set_volume(level + notch * 0.05);
            }
        }
        r.on_hover_text(format!("{:.0}%", level * 100.0));
    }

    pub fn player_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let colors = c(ui);
        ui.painter().rect_filled(rect, 0.0, colors.bg);
        ui.painter().hline(rect.x_range(), rect.top(), (1.0, colors.hover));
        let inner = rect.shrink2(vec2(14.0, 10.0));
        let middle = (rect.width() * 0.42).min(640.0);
        let side = (inner.width() - middle) / 2.0 - 10.0;
        let left = Rect::from_min_size(inner.min, vec2(side, inner.height()));
        let right = Rect::from_min_max(pos2(inner.right() - side, inner.top()), inner.max);

        // The song, on the left.
        if let Some(song) = self.now.and_then(|id| self.lib.song(id)).cloned() {
            let art = Rect::from_min_size(left.min, vec2(left.height(), left.height()));
            self.cover(ui, art, song.cover, 8.0, Color32::WHITE);
            let r = ui.interact(art, Id::unique("now art"), Sense::click());
            if r.on_hover_text("Song details").clicked() {
                self.go(Page::SongInfo(song.id));
            }
            let lines = Rect::from_min_max(pos2(art.right() + 12.0, left.top()), left.max);
            let half = lines.height() / 2.0;
            let top =
                Rect::from_min_size(lines.min + vec2(0.0, 4.0), vec2(lines.width(), half - 2.0));
            let (clicked, _) =
                link(ui, top, Id::unique("now title"), &song.title, semibold(14.5), colors.text);
            if clicked {
                self.go(Page::SongInfo(song.id));
            }
            let mut low = top.translate(vec2(0.0, half - 6.0));
            if self.settings.artist_art_in_player
                && let Some(name) = song.artists.first()
                && self.artist_art.get(name).is_some_and(|a| *a != 0)
            {
                let face =
                    Rect::from_center_size(low.left_center() + vec2(11.0, 0.0), vec2(22.0, 22.0));
                self.artist_picture(ui, face, name);
                low.min.x += 28.0;
            }
            if let Some(name) =
                names(ui, low, Id::unique("now artist"), &song.artists, &regular(13.0), colors.dim)
            {
                self.go(Page::Artist(name));
            }
            let area = ui.interact(left, Id::unique("now area"), Sense::hover());
            area.interact(Sense::hover())
                .context_menu(|ui| self.song_menu(ui, &[song.id], Kind::Library, None));
        }

        // Controls in the middle.
        let center = Rect::from_center_size(inner.center(), vec2(middle, inner.height()));
        let at = pos2(center.center().x, center.top() + 21.0);
        self.transport(ui, at, 1.0, colors.text, colors.accent);
        let line = Rect::from_min_max(pos2(center.left(), center.bottom() - 18.0), center.max);
        let [start, track, end] = columns(line, [52.0, -1.0, 52.0], 8.0);
        let position = self.seek_bar(ui, track);
        text(ui, start, Align2::RIGHT_CENTER, &format_time(position), regular(12.5), colors.dim);
        let left_over = self.duration() - position;
        let label = if self.settings.show_remaining {
            format!("-{}", format_time(left_over))
        } else {
            format_time(self.duration())
        };
        text(ui, end, Align2::LEFT_CENTER, &label, regular(12.5), colors.dim);
        if ui.interact(end, Id::unique("time left"), Sense::click()).clicked() {
            self.settings.show_remaining = !self.settings.show_remaining;
        }

        // Everything else on the right.
        let wide = right.width() > 280.0;
        let mut x = right.right();
        let mut slot = |width: f32| {
            x -= width;
            Rect::from_min_size(pos2(x, right.center().y - 17.0), vec2(width, 34.0))
        };
        let more_at = slot(34.0);
        let more =
            icon_at(ui, more_at, Id::unique("more"), icons::MORE_HORIZ, 21.0, "More", colors.text);
        egui::Popup::menu(&more)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.more_menu(ui));
        let volume = slot(if wide { 140.0 } else { 84.0 });
        self.volume(ui, volume.shrink2(vec2(4.0, 0.0)), colors.text);
        if icon_at(
            ui,
            slot(34.0),
            Id::unique("full"),
            icons::FULLSCREEN,
            21.0,
            "Full screen",
            colors.text,
        )
        .clicked()
        {
            self.set_mode(Mode::Full);
        }
        if wide {
            let mini = icons::PICTURE_IN_PICTURE_ALT;
            if icon_at(ui, slot(34.0), Id::unique("mini"), mini, 20.0, "Mini player", colors.text)
                .clicked()
            {
                self.set_mode(Mode::Mini);
            }
        }
        let queue_open = *self.page() == Page::Queue;
        let tint = if queue_open { colors.accent } else { colors.text };
        if icon_at(ui, slot(34.0), Id::unique("queue"), icons::QUEUE_MUSIC, 21.0, "Queue", tint)
            .clicked()
        {
            self.toggle_queue();
        }
    }

    pub fn toggle_queue(&mut self) {
        if *self.page() == Page::Queue { self.go_back() } else { self.go(Page::Queue) }
    }

    fn more_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(230.0);
        ui.horizontal(|ui| {
            ui.label(format!("Speed {:.2}×", self.settings.speed));
            for (glyph, name, change) in
                [(icons::REMOVE, "Slower", -0.05), (icons::ADD, "Faster", 0.05)]
            {
                if icon_button(ui, glyph, name).clicked() {
                    self.set_speed(self.settings.speed + change);
                }
            }
            if icon_button(ui, icons::RESTART_ALT, "Normal speed").clicked() {
                self.set_speed(1.0);
            }
        });
        if self.mode == Mode::Normal && item(ui, icons::PICTURE_IN_PICTURE_ALT, "Mini player") {
            self.set_mode(Mode::Mini);
        }
        if let Some(id) = self.now {
            ui.separator();
            self.song_menu(ui, &[id], Kind::Library, None);
        }
    }

    // ------------------------------------------------------------ mini player

    pub fn mini_player(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let drag = ui.interact(rect, Id::unique("mini drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(20));
        let song = self.now.and_then(|id| self.lib.song(id)).cloned();
        self.wide_backdrop(ui, rect, song.as_ref().map_or(0, |s| s.cover));
        let side = (rect.height() - 96.0).clamp(60.0, 260.0);
        let art = Rect::from_center_size(
            rect.center_top() + vec2(0.0, 14.0 + side / 2.0),
            vec2(side, side),
        );
        let over = ui.rect_contains_pointer(rect) || ui.memory(|m| m.focused().is_some());
        if let Some(song) = &song {
            self.big_cover(ui, art, song.id, 10.0);
            let line = |y: f32| {
                Rect::from_min_size(
                    pos2(rect.left() + 12.0, art.bottom() + y),
                    vec2(rect.width() - 24.0, 22.0),
                )
            };
            text(ui, line(6.0), Align2::CENTER_CENTER, &song.title, semibold(14.5), Color32::WHITE);
            let soft = Color32::from_white_alpha(190);
            text(ui, line(26.0), Align2::CENTER_CENTER, &song.artist_line(), regular(12.5), soft);
        } else {
            text(
                ui,
                rect,
                Align2::CENTER_CENTER,
                "Nothing is playing",
                medium(14.0),
                Color32::WHITE,
            );
        }
        let track = Rect::from_min_max(
            rect.left_bottom() + vec2(14.0, -20.0),
            rect.right_bottom() - vec2(14.0, 6.0),
        );
        self.seek_bar(ui, track);
        if over {
            let shade = Rect::from_min_max(rect.min, pos2(rect.right(), art.bottom() + 4.0));
            ui.painter().rect_filled(shade, 0.0, Color32::from_black_alpha(140));
            self.transport(ui, art.center(), 0.95, Color32::WHITE, Color32::WHITE);
            let corner = |i: f32| {
                Rect::from_min_size(
                    pos2(rect.right() - 36.0 * (i + 1.0), rect.top() + 4.0),
                    vec2(32.0, 32.0),
                )
            };
            let id = Id::unique("mini buttons");
            if icon_at(ui, corner(0.0), id.with(0), icons::CLOSE, 19.0, "Close", Color32::WHITE)
                .clicked()
            {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            if icon_at(
                ui,
                corner(1.0),
                id.with(1),
                icons::OPEN_IN_FULL,
                18.0,
                "Back to the full window",
                Color32::WHITE,
            )
            .clicked()
            {
                self.set_mode(Mode::Normal);
            }
            let top = self.settings.mini_on_top;
            let (glyph, name) = if top {
                (icons::KEEP, "Always on top")
            } else {
                (icons::KEEP_OFF, "Not always on top")
            };
            if icon_at(ui, corner(2.0), id.with(2), glyph, 18.0, name, Color32::WHITE).clicked() {
                self.settings.mini_on_top = !top;
                self.apply_on_top();
            }
        }
        if drag.double_clicked() {
            self.set_mode(Mode::Normal);
        }
    }

    fn wide_backdrop(&mut self, ui: &Ui, rect: Rect, cover: u64) {
        if self.settings.background_art
            && let Some(texture) = self.textures.get(covers::Key::Blur(cover))
        {
            // Crops the square picture to the window's shape.
            let part = (rect.height() / rect.width()).min(1.0) / 2.0;
            let uv = Rect::from_min_max(pos2(0.0, 0.5 - part), pos2(1.0, 0.5 + part));
            ui.painter().image(texture.id(), rect, uv, Color32::from_gray(120));
        }
    }

    // ------------------------------------------------------------ full screen

    pub fn full_player(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let ctx = ui.ctx().clone();
        if ctx.input(|i| {
            i.pointer.velocity().length() > 1.0 || i.pointer.any_down() || !i.events.is_empty()
        }) || self.view.mouse_moved.is_none()
        {
            self.view.mouse_moved = Some(Instant::now());
        }
        let idle = self.view.mouse_moved.map_or(Duration::ZERO, |t| t.elapsed());
        let moved = idle < Duration::from_secs(3);
        let controls = moved || !self.playing;
        if moved {
            ctx.request_repaint_after(Duration::from_secs(3) - idle);
        }
        if !controls {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        let shown = ctx.animate_bool_responsive(Id::unique("full controls"), controls);

        let background = ui.interact(rect, Id::unique("full background"), Sense::click());
        if background.double_clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.set_mode(Mode::Normal);
        }
        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(18));
        if !self.visuals_picture(ui, rect) {
            let song = self.now.and_then(|id| self.lib.song(id));
            self.wide_backdrop(ui, rect, song.map_or(0, |s| s.cover));
        }
        let Some(song) = self.now.and_then(|id| self.lib.song(id)).cloned() else {
            text(
                ui,
                rect,
                Align2::CENTER_CENTER,
                "Nothing is playing",
                medium(24.0),
                Color32::WHITE,
            );
            self.visuals_controls(ui, rect);
            self.full_exit(ui, rect);
            return;
        };
        let side = (rect.height() * 0.46).min(rect.width() * 0.4).max(120.0);
        let art = Rect::from_center_size(
            rect.center() - vec2(0.0, rect.height() * 0.12),
            vec2(side, side),
        );
        self.big_cover(ui, art, song.id, 18.0);
        let line = |y: f32, h: f32| {
            Rect::from_min_size(
                pos2(rect.left() + 60.0, art.bottom() + y),
                vec2(rect.width() - 120.0, h),
            )
        };
        text_over(
            ui,
            line(20.0, 50.0),
            Align2::CENTER_CENTER,
            &song.title,
            semibold(34.0),
            Color32::WHITE,
        );
        let soft = Color32::from_white_alpha(200);
        text_over(
            ui,
            line(68.0, 30.0),
            Align2::CENTER_CENTER,
            &song.artist_line(),
            regular(19.0),
            soft,
        );
        text_over(
            ui,
            line(98.0, 26.0),
            Align2::CENTER_CENTER,
            &song.album,
            regular(15.0),
            soft.gamma_multiply(0.8),
        );

        if shown > 0.01 {
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
            ui.multiply_opacity(shown);
            let bottom = rect.bottom();
            // MilkDrop can be white everywhere, just like the controls.
            let mut shade = egui::Mesh::default();
            for (i, (y, dark)) in [(250.0, 0), (150.0, 170), (0.0, 210)].into_iter().enumerate() {
                for x in [rect.left(), rect.right()] {
                    shade.colored_vertex(pos2(x, bottom - y), Color32::from_black_alpha(dark));
                }
                if let Some(a) = (i as u32 * 2).checked_sub(2) {
                    shade.add_triangle(a, a + 1, a + 2);
                    shade.add_triangle(a + 1, a + 2, a + 3);
                }
            }
            ui.painter().add(shade);
            self.transport(
                ui,
                pos2(rect.center().x, bottom - 104.0),
                1.35,
                Color32::WHITE,
                Color32::WHITE,
            );
            let width = (rect.width() * 0.6).min(1000.0);
            let track =
                Rect::from_center_size(pos2(rect.center().x, bottom - 44.0), vec2(width, 22.0));
            let position = self.seek_bar(ui, track);
            let time = |x: f32| Rect::from_center_size(pos2(x, track.center().y), vec2(80.0, 22.0));
            let (font, white) = (regular(14.0), Color32::WHITE);
            text(
                ui,
                time(track.left() - 50.0),
                Align2::RIGHT_CENTER,
                &format_time(position),
                font.clone(),
                white,
            );
            let length = format_time(self.duration());
            text(ui, time(track.right() + 50.0), Align2::LEFT_CENTER, &length, font, white);
            let volume =
                Rect::from_min_size(pos2(rect.right() - 220.0, bottom - 121.0), vec2(180.0, 34.0));
            self.volume(ui, volume, Color32::WHITE);
            self.visuals_controls(ui, rect);
            self.full_exit(ui, rect);
        }
    }

    fn full_exit(&mut self, ui: &Ui, rect: Rect) {
        let at =
            Rect::from_min_size(pos2(rect.right() - 60.0, rect.top() + 16.0), vec2(44.0, 44.0));
        ui.painter().circle_filled(at.center(), 22.0, Color32::from_black_alpha(150));
        let name = "Leave full screen";
        let exit = icon_at(
            ui,
            at,
            Id::unique("full exit"),
            icons::FULLSCREEN_EXIT,
            28.0,
            name,
            Color32::WHITE,
        );
        if exit.clicked() {
            self.set_mode(Mode::Normal);
        }
    }
}
