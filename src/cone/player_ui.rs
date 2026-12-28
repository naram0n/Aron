//! The player: picture, bars, side panels.
use super::{ASPECTS, Cone, Dialog, Panel, clock};
use super::audio::{BANDS, PRESETS};
use super::gfx::Adjust;
use super::player::Source;
use super::Pick;
use crate::app::Mode;
use super::theme::{self, icon, icon_button, label};
use crate::ui::{icons, theme::{medium, regular}};
use super::subs;
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, CursorIcon, Id, Mesh, Pos2, Rect, Sense, Shape, Ui, UiBuilder, Vec2, epaint::RectShape, pos2, vec2};
use std::time::{Duration, Instant};

const TOP: f32 = 40.0;
const BOTTOM: f32 = 54.0;
const PANEL: f32 = 400.0;

impl Cone {
    /// Draws everything into `full`: Aron's page, or the whole window.
    pub fn ui(&mut self, ui: &mut Ui, full: Rect) {
        self.c = theme::Colors::new(ui.ctx());
        if ui.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed()) {
            self.last_move = Instant::now();
        }
        match self.mode {
            Mode::Mini => self.small_ui(ui, full),
            _ if self.shows_player() => self.player_ui(ui, full),
            _ => self.library_ui(ui, full),
        }
        self.dialogs(ui);
        self.message(ui, full);
        if let Some(at) = self.sleep_at {
            ui.ctx().request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
    }

    fn message(&mut self, ui: &Ui, full: Rect) {
        let Some((text, since)) = &self.osd else { return };
        let left = Duration::from_millis(1800).saturating_sub(since.elapsed());
        if left.is_zero() {
            self.osd = None;
            return;
        }
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("message")));
        let mut job = egui::text::LayoutJob::simple_singleline(text.clone(), medium(16.0), self.c.fg1);
        job.wrap = egui::text::TextWrapping::truncate_at_width(full.width() - 80.0);
        let galley = painter.layout_job(job);
        let y = if self.mode == Mode::Mini { full.top() + 26.0 } else { full.top() + TOP + 34.0 };
        let rect = Rect::from_center_size(pos2(full.center().x, y), galley.size() + vec2(32.0, 18.0));
        painter.rect_filled(rect, 10.0, self.c.panel);
        painter.galley(rect.min + vec2(16.0, 9.0), galley, self.c.fg1);
        ui.ctx().request_repaint_after(left);
    }

    /// The bar with the way back, the folder, the title and the menu.
    fn top_bar(&mut self, ui: &mut Ui, full: Rect, title: &str) {
        let c = self.c;
        let bar = Rect::from_min_size(full.min, vec2(full.width(), TOP));
        ui.painter().rect_filled(bar, 0.0, c.bar);
        ui.interact(bar, Id::unique("cone top bar"), Sense::click());
        let at = |x: f32| Rect::from_center_size(pos2(x, bar.center().y), vec2(32.0, 30.0));
        let mut left = bar.left() + 48.0;
        {
            if icon_button(ui, &c, at(bar.left() + 24.0), icons::ARROW_BACK, "Back to the videos", false).clicked() {
                self.in_player = false;
                self.panel = None;
                self.set_fullscreen(false);
            }
            let folder = self.source().and_then(|s| s.path()).and_then(|p| p.parent()).map(|p| p.to_path_buf());
            if let Some(folder) = folder {
                let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
                ui.painter().vline(left - 4.0, bar.shrink(11.0).y_range(), (1.0, c.faint));
                icon(ui, pos2(left + 18.0, bar.center().y), 22.0, icons::FOLDER, c.text);
                let text = label(ui, pos2(left + 36.0, bar.center().y), Align2::LEFT_CENTER, &name, regular(14.0), c.text, (bar.center().x - left - 180.0).max(60.0));
                let area = Rect::from_min_max(pos2(left + 4.0, bar.top() + 5.0), pos2(text.right() + 8.0, bar.bottom() - 5.0));
                let r = ui.interact(area, Id::unique("folder chip"), Sense::click()).on_hover_text("Show this folder");
                if r.hovered() {
                    ui.painter().rect_filled(area, 4.0, c.hover);
                }
                if r.clicked() {
                    self.set_fullscreen(false);
                    self.go(super::Page::Folder(folder));
                }
                left = area.right();
            }
        }
        let full_on = self.fullscreen();
        let name = if full_on { icons::FULLSCREEN_EXIT } else { icons::FULLSCREEN };
        if icon_button(ui, &c, at(bar.right() - 24.0), name, "Fullscreen", false).clicked() {
            self.set_fullscreen(!full_on);
        }
        let menu = icon_button(ui, &c, at(bar.right() - 60.0), icons::MORE_HORIZ, "Menu", false);
        self.main_menu(&menu);
        let space = 2.0 * (bar.right() - 80.0 - bar.center().x).min(bar.center().x - left) - 20.0;
        label(ui, bar.center(), Align2::CENTER_CENTER, title, regular(14.0), c.text, space.max(60.0));
    }

    pub fn main_menu(&mut self, button: &egui::Response) {
        let c = self.c;
        egui::Popup::menu(button).show(|ui| {
            ui.set_width(300.0);
            let row = |ui: &mut Ui, picture: &str, text: &str, key: &str| theme::menu_row(ui, &c, picture, text, key, false).clicked();
            if row(ui, icons::FILE_OPEN, "Open File(s)", "Ctrl + O") {
                self.pick(Pick::Open);
            }
            if row(ui, icons::FOLDER, "Open Folder", "") {
                self.pick(Pick::OpenFolder);
            }
            if row(ui, icons::CELL_TOWER, "Open Network Stream", "") {
                self.dialog = Some(Dialog::Stream(String::new()));
            }
            if row(ui, icons::REFRESH, "Look for new videos", "") {
                self.rescan();
            }
            ui.separator();
            if row(ui, icons::KEYBOARD, "Keyboard Shortcuts", "") {
                self.dialog = Some(Dialog::Shortcuts);
            }
            if row(ui, icons::SETTINGS, "Settings", "Ctrl + P") {
                self.dialog = Some(Dialog::Settings(0));
            }
            if row(ui, icons::INFO, "About Cone", "") {
                self.dialog = Some(Dialog::About);
            }
        });
    }

    pub fn picture(&self, ui: &Ui, area: Rect, corner: f32) {
        ui.painter().rect_filled(area, corner, Color32::BLACK);
        let Some(texture) = self.video else { return };
        let rect = self.video_rect(area);
        let painter = ui.painter().with_clip_rect(area);
        let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        if self.shape.turns == 0 && !self.shape.mirror {
            painter.add(RectShape::filled(rect, CornerRadius::same(corner as u8), Color32::WHITE).with_texture(texture, all));
            return;
        }
        let mut uv = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
        if self.shape.mirror {
            uv.swap(0, 1);
            uv.swap(2, 3);
        }
        uv.rotate_right(self.shape.turns);
        let mut mesh = Mesh::with_texture(texture);
        for (at, uv) in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].into_iter().zip(uv) {
            mesh.vertices.push(egui::epaint::Vertex { pos: at, uv, color: Color32::WHITE });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(Shape::mesh(mesh));
    }

    fn small_ui(&mut self, ui: &mut Ui, full: Rect) {
        let c = self.c;
        self.picture(ui, full, 0.0);
        self.subtitles(ui, full);
        let r = ui.interact(full, Id::unique("small video"), Sense::click_and_drag());
        if r.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        } else if r.double_clicked() {
            self.set_mode(Mode::Normal);
        }
        self.wheel(ui, full);
        if ui.input(|i| i.pointer.has_pointer()) && self.last_move.elapsed().as_secs_f32() < self.store.data.settings.hide_after {
            let bar = Rect::from_min_max(pos2(full.left(), full.bottom() - 40.0), full.max);
            ui.painter().rect_filled(bar, 0.0, c.bar);
            let at = |x: f32| Rect::from_center_size(pos2(x, bar.center().y), vec2(32.0, 30.0));
            let on = self.playing();
            if icon_button(ui, &c, at(bar.left() + 22.0), if on { icons::PAUSE } else { icons::PLAY_ARROW }, if on { "Pause" } else { "Play" }, false).clicked() {
                self.toggle_play();
            }
            self.seek_bar(ui, Rect::from_min_max(bar.min + vec2(46.0, 8.0), bar.max - vec2(80.0, 8.0)), false);
            if icon_button(ui, &c, at(bar.right() - 56.0), icons::PICTURE_IN_PICTURE_ALT, "Back to the big window", false).clicked() {
                self.set_mode(Mode::Normal);
            }
            if icon_button(ui, &c, at(bar.right() - 22.0), icons::CLOSE, "Stop", false).clicked() {
                self.stop();
            }
        }
        self.keep_time(ui, true);
    }

    /// Sound without pictures and hiding bars also need new frames.
    fn keep_time(&self, ui: &Ui, bars: bool) {
        if self.playing() {
            let hide = Duration::from_secs_f32(self.store.data.settings.hide_after).saturating_sub(self.last_move.elapsed());
            if bars && !hide.is_zero() {
                ui.ctx().request_repaint_after(hide + Duration::from_millis(10));
            }
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    fn wheel(&mut self, ui: &Ui, area: Rect) {
        let up = ui.input(|i| {
            let over = i.pointer.hover_pos().is_some_and(|p| area.contains(p));
            let turned: f32 = i.events.iter().map(|e| if let egui::Event::MouseWheel { delta, .. } = e { delta.y.signum() * (delta.y != 0.0) as u8 as f32 } else { 0.0 }).sum();
            if over { turned } else { 0.0 }
        });
        if up != 0.0 {
            self.change_volume(up * 0.05);
        }
    }

    fn player_ui(&mut self, ui: &mut Ui, full: Rect) {
        let c = self.c;
        let menu_open = egui::Popup::is_any_open(ui.ctx());
        let bars = self.controls_visible() || menu_open;
        let inside = Rect::from_min_max(full.min + vec2(0.0, TOP), full.max - vec2(0.0, BOTTOM));
        let panel = self.panel.map(|_| Rect::from_min_max(pos2((inside.right() - PANEL).max(inside.left()), inside.top()), inside.max));
        let free = if bars { inside } else { full };
        let free = panel.map_or(free, |p| Rect::from_min_max(free.min, pos2(p.left(), free.bottom())));

        self.picture(ui, full, 0.0);
        let r = ui.interact(full, Id::unique(icons::MOVIE), Sense::click());
        if r.double_clicked() {
            self.set_fullscreen(!self.fullscreen());
        }
        if r.clicked() {
            if self.panel.is_some() { self.panel = None } else { self.toggle_play() }
        }
        self.video_menu(&r);
        if !menu_open && self.dialog.is_none() {
            self.wheel(ui, free);
        }
        self.subtitles(ui, free);
        let audio_only = self.player.as_ref().is_some_and(|p| p.loaded && !p.has_video());
        if audio_only {
            icon(ui, full.center(), 96.0, icons::MUSIC_NOTE, c.faint);
        }
        if let Some(why) = self.failed.clone() {
            ui.painter().text(free.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "This can't be played", medium(20.0), Color32::from_gray(0xEA));
            label(ui, free.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, &why, regular(14.0), Color32::from_gray(0x96), free.width() - 40.0);
        } else if self.player.as_ref().is_some_and(|p| p.buffering && !p.has_video()) {
            ui.painter().text(free.center(), Align2::CENTER_CENTER, "Loading…", regular(16.0), Color32::from_gray(0x96));
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        self.up_next(ui, free);

        if bars {
            let title = self.title();
            self.top_bar(ui, full, &title);
            self.control_bar(ui, Rect::from_min_max(pos2(full.left(), full.bottom() - BOTTOM), full.max));
        } else if self.playing() {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }
        if let (Some(rect), Some(tab)) = (panel, self.panel) {
            self.side_panel(ui, rect, tab);
        }
        self.keep_time(ui, bars);
    }

    fn subtitles(&self, ui: &Ui, area: Rect) {
        let s = &self.store.data.settings;
        if !s.sub_on || self.cues.is_empty() {
            return;
        }
        let text = subs::at(&self.cues, self.position() - self.sub_delay);
        if text.is_empty() {
            return;
        }
        let size = (area.height() * 0.05 * s.sub_size).clamp(12.0, 200.0);
        let [r, g, b] = s.sub_color;
        let mut job = egui::text::LayoutJob::simple(text, medium(size), Color32::PLACEHOLDER, area.width() * 0.9);
        job.halign = Align::Center;
        let galley = ui.painter().layout_job(job);
        let at = pos2(area.center().x, area.bottom() - area.height() * s.sub_bottom - galley.size().y);
        if s.sub_background > 0.0 {
            let back = galley.rect.translate(at.to_vec2()).expand2(vec2(10.0, 4.0));
            ui.painter().rect_filled(back, 4.0, Color32::from_black_alpha((s.sub_background * 255.0) as u8));
        }
        let edge = (size * 0.05).max(1.0);
        for i in 0..12 {
            let way = Vec2::angled(i as f32 * std::f32::consts::TAU / 12.0) * edge;
            ui.painter().galley_with_override_text_color(at + way, galley.clone(), Color32::BLACK);
        }
        ui.painter().galley_with_override_text_color(at, galley, Color32::from_rgb(r, g, b));
    }

    fn up_next(&mut self, ui: &mut Ui, free: Rect) {
        let (at, end) = (self.position(), self.duration());
        let s = &self.store.data.settings;
        let due = end > 60.0 && end - at < 12.0 && self.queue.next().is_some();
        if !due || !s.autoplay_next || s.loop_file || self.sleep_after_file || self.up_next_dismissed || self.panel.is_some() {
            return;
        }
        let c = self.c;
        let Some(next) = self.queue.next().map(Source::title) else { return };
        let card = Rect::from_min_size(free.max - vec2(356.0, 126.0), vec2(340.0, 110.0));
        ui.interact(card, Id::unique("up next"), Sense::click());
        ui.painter().rect_filled(card, 12.0, c.panel);
        ui.painter().text(card.min + vec2(16.0, 12.0), Align2::LEFT_TOP, format!("Up next in {:.0}", (end - at).ceil()), regular(13.0), c.dim);
        label(ui, card.min + vec2(16.0, 34.0), Align2::LEFT_TOP, &next, medium(15.0), c.fg1, card.width() - 32.0);
        let row = Rect::from_min_max(card.min + vec2(16.0, 64.0), card.max - Vec2::splat(12.0));
        ui.scope_builder(UiBuilder::new().max_rect(row), |ui| {
            ui.horizontal(|ui| {
                if theme::button(ui, &c, "Play now", true).clicked() {
                    self.skip(1);
                }
                if theme::button(ui, &c, "Not now", false).clicked() {
                    self.up_next_dismissed = true;
                }
            })
        });
    }

    fn control_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let c = self.c;
        ui.interact(bar, Id::unique("control bar"), Sense::click());
        ui.painter().rect_filled(bar, 0.0, c.bar);
        let y = bar.center().y;
        let at = |x: f32| Rect::from_center_size(pos2(x, y), vec2(30.0, 32.0));
        let mut x = bar.left() + 32.0;
        if icon_button(ui, &c, at(x), icons::SKIP_PREVIOUS, "Previous", false).clicked() {
            self.skip(-1);
        }
        x += 51.0;
        let play = Rect::from_center_size(pos2(x, y), vec2(54.0, 28.0));
        let on = self.playing();
        let r = ui.interact(play, Id::unique(icons::PLAY_ARROW), Sense::click()).on_hover_text(if on { "Pause" } else { "Play" });
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Play or pause"));
        let (back, front) = if on { (c.faint, c.fg1) } else { (c.accent, c.on_accent) };
        ui.painter().rect_filled(play, 6.0, back);
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(play, 6.0, c.hover);
        }
        icon(ui, play.center(), 24.0, if on { icons::PAUSE } else { icons::PLAY_ARROW }, front);
        if r.clicked() {
            self.toggle_play();
        }
        x += 51.0;
        if icon_button(ui, &c, at(x), icons::SKIP_NEXT, "Next", false).clicked() {
            self.skip(1);
        }
        x += 32.0;

        let mut right = bar.right() - 32.0;
        let buttons: [(&str, &str, Option<Panel>); 5] = [
            (icons::LIST, "Queue and bookmarks", Some(Panel::Queue)),
            (icons::PICTURE_IN_PICTURE_ALT, "Small window on top", None),
            (icons::TUNE, "Playback and picture", Some(Panel::Playback)),
            (icons::SUBTITLES, "Subtitles", Some(Panel::Subtitles)),
            (icons::GRAPHIC_EQ, "Sound", Some(Panel::Audio)),
        ];
        for (name, tip, panel) in buttons.into_iter().take(if bar.width() < 820.0 { 4 } else { 5 }) {
            let on = match panel {
                Some(Panel::Queue) => matches!(self.panel, Some(Panel::Queue | Panel::Bookmarks)),
                Some(Panel::Playback) => matches!(self.panel, Some(Panel::Playback | Panel::Video)),
                _ => panel.is_some() && self.panel == panel,
            };
            if icon_button(ui, &c, at(right), name, tip, on).clicked() {
                match panel {
                    Some(_) => self.panel = if on { None } else { panel },
                    None => self.toggle_small(),
                }
            }
            right -= 42.0;
        }
        // a small window has room for the seek bar or for this
        if bar.width() >= 760.0 {
            right -= 62.0;
            self.volume(ui, Rect::from_center_size(pos2(right + 16.0, y), vec2(88.0, 26.0)));
            right -= 48.0;
        }
        let muted = self.store.data.settings.muted;
        if icon_button(ui, &c, at(right), if muted { icons::VOLUME_OFF } else { icons::VOLUME_UP }, if muted { "Sound on" } else { "Mute" }, false).clicked() {
            self.toggle_mute();
        }
        right -= 24.0;
        let end = self.duration();
        let now = self.seeking.unwrap_or_else(|| self.position());
        ui.painter().text(pos2(x, y), Align2::LEFT_CENTER, clock(now), regular(15.0), c.text);
        ui.painter().text(pos2(right, y), Align2::RIGHT_CENTER, if end > 0.0 { clock(end) } else if self.player.as_ref().is_some_and(|p| p.loaded) { "Live".into() } else { String::new() }, regular(15.0), c.text);
        self.seek_bar(ui, Rect::from_min_max(pos2(x + 78.0, y - 14.0), pos2(right - 78.0, y + 14.0)), true);
    }

    fn volume(&mut self, ui: &mut Ui, area: Rect) {
        const MOST: f32 = 1.25;
        let c = self.c;
        let r = ui.interact(area.expand2(vec2(4.0, 6.0)), Id::unique("volume"), Sense::click_and_drag());
        if (r.dragged() || r.clicked()) && let Some(p) = r.interact_pointer_pos() {
            let to = ((p.x - area.left()) / area.width()).clamp(0.0, 1.0) * MOST;
            let s = self.set();
            (s.volume, s.muted) = (if (to - 1.0).abs() < 0.03 { 1.0 } else { to }, false);
            self.apply_sound();
        }
        if r.hovered() {
            self.wheel(ui, area.expand2(vec2(4.0, 6.0)));
        }
        let s = &self.store.data.settings;
        r.widget_info(|| egui::WidgetInfo::slider(true, s.volume as f64, "Volume"));
        // a cone: thin and green to wide and red
        let slice = |from: f32, to: f32, color: Color32| {
            let half = |t: f32| 5.0 + t * (area.height() / 2.0 - 5.0);
            let x = |t: f32| area.left() + t * area.width();
            let y = area.center().y;
            Shape::convex_polygon(vec![pos2(x(from), y - half(from)), pos2(x(to), y - half(to)), pos2(x(to), y + half(to)), pos2(x(from), y + half(from))], color, egui::Stroke::NONE)
        };
        ui.painter().add(slice(0.0, 1.0, c.deep));
        let level = if s.muted { 0.0 } else { (s.volume / MOST).min(1.0) };
        let (green, yellow, red) = (Color32::from_rgb(0x4C, 0xA2, 0x19), Color32::from_rgb(0xD3, 0xB0, 0x18), Color32::from_rgb(0xD3, 0x37, 0x18));
        const STEPS: usize = 44;
        for i in 0..(level * STEPS as f32).round() as usize {
            let t = i as f32 / STEPS as f32;
            let color = if t < 0.6 { theme::mix(green, yellow, t / 0.6) } else { theme::mix(yellow, red, (t - 0.6) / 0.4) };
            ui.painter().add(slice(t, t + 1.0 / STEPS as f32, color));
        }
        r.on_hover_text(format!("{:.0} %", s.volume * 100.0));
    }

    fn seek_bar(&mut self, ui: &mut Ui, bar: Rect, with_preview: bool) {
        if bar.width() < 40.0 {
            return;
        }
        let c = self.c;
        let end = self.duration();
        let r = ui.interact(bar.expand2(vec2(0.0, 6.0)), Id::unique("seek bar"), Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::slider(true, self.position(), "Position"));
        let (left, width) = (bar.left() + 6.0, bar.width() - 12.0);
        let time_at = |x: f32| ((x - left) / width).clamp(0.0, 1.0) as f64 * end;
        let x_at = |t: f64| left + (t / end.max(0.001)).clamp(0.0, 1.0) as f32 * width;
        if end > 0.0 {
            if (r.dragged() || r.clicked() || r.is_pointer_button_down_on()) && let Some(p) = r.interact_pointer_pos() {
                let to = time_at(p.x);
                if self.seeking != Some(to) {
                    // while dragging the picture follows, without a queue of old wishes
                    if self.player.as_ref().is_some_and(|p| !p.buffering) {
                        self.seek_to(to);
                    }
                    self.seeking = Some(to);
                }
            }
            if !r.is_pointer_button_down_on() && let Some(to) = self.seeking.take() {
                self.seek_to(to);
            }
        }
        let now = self.seeking.unwrap_or_else(|| self.position());
        ui.painter().rect_filled(bar, 6.0, c.deep);
        let x = if end > 0.0 { x_at(now) } else { left };
        ui.painter().rect_filled(Rect::from_min_max(bar.min + Vec2::splat(2.0), pos2(x, bar.bottom() - 2.0)), 4.0, c.accent_dark);
        if let Some(from) = self.loop_from {
            let to = self.loop_to.unwrap_or(from);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x_at(from) - 1.0, bar.top() + 2.0), pos2(x_at(to) + 1.0, bar.bottom() - 2.0)), 0.0, c.accent.gamma_multiply(0.4));
        }
        if let Some(p) = self.source().and_then(|s| s.path()).and_then(|p| self.store.progress(p)) {
            for mark in &p.bookmarks {
                ui.painter().rect_filled(Rect::from_center_size(pos2(x_at(*mark), bar.center().y), vec2(2.0, bar.height() - 8.0)), 1.0, c.fg2);
            }
        }
        ui.painter().rect_filled(Rect::from_center_size(pos2(x, bar.center().y), vec2(8.0, bar.height() - 4.0)), 4.0, c.accent);

        if with_preview && end > 0.0 && let Some(p) = r.hover_pos().or(r.dragged().then(|| r.interact_pointer_pos()).flatten()) {
            let time = time_at(p.x);
            let path = self.source().and_then(|s| s.path()).map(|p| p.to_path_buf()).filter(|_| self.player.as_ref().is_some_and(|p| p.has_video()));
            let wake = self.wake.clone();
            let picture = path.and_then(|path| self.preview.get_or_insert_with(|| super::preview::Preview::new(move || wake())).get(ui.ctx(), &path, time));
            let size = picture.as_ref().map(|p| p.resolution_vec2()).map_or(Vec2::ZERO, |s| s * (252.0 / s.x).min(142.0 / s.y));
            let card = vec2(size.x.max(76.0) + 12.0, size.y + if size.y > 0.0 { 38.0 } else { 30.0 });
            let screen = ui.ctx().content_rect();
            let x = p.x.clamp(screen.left() + card.x / 2.0 + 6.0, screen.right() - card.x / 2.0 - 6.0);
            let rect = Rect::from_min_size(pos2(x - card.x / 2.0, bar.top() - card.y - 18.0), card);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("preview")));
            painter.rect_filled(rect, 10.0, c.panel);
            if let Some(picture) = picture {
                let at = Rect::from_min_size(rect.min + vec2((card.x - size.x) / 2.0, 6.0), size);
                painter.add(RectShape::filled(at, 6, Color32::WHITE).with_texture(picture.id(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))));
            }
            painter.text(rect.center_bottom() - vec2(0.0, 15.0), Align2::CENTER_CENTER, clock(time), regular(14.0), c.fg1);
        }
    }

    fn video_menu(&mut self, video: &egui::Response) {
        let c = self.c;
        egui::Popup::context_menu(video).show(|ui| {
            ui.set_width(280.0);
            let row = |ui: &mut Ui, picture: &str, text: &str, key: &str| theme::menu_row(ui, &c, picture, text, key, false).clicked();
            let on = self.playing();
            if row(ui, if on { icons::PAUSE } else { icons::PLAY_ARROW }, if on { "Pause" } else { "Play" }, "Space") {
                self.toggle_play();
            }
            if row(ui, icons::STOP, "Stop", "S") {
                self.stop();
            }
            if row(ui, icons::FULLSCREEN, "Fullscreen", "F") {
                self.set_fullscreen(!self.fullscreen());
            }
            if row(ui, icons::PICTURE_IN_PICTURE_ALT, "Small window on top", "I") {
                self.toggle_small();
            }
            if row(ui, icons::VISIBILITY, "Hide the controls", "Ctrl + \\") {
                self.controls_hidden = !self.controls_hidden;
            }
            ui.separator();
            if row(ui, icons::HISTORY, "Go to a time", "Ctrl + T") {
                self.dialog = Some(Dialog::GoTo(String::new()));
            }
            if row(ui, icons::BOOKMARK, "Add a bookmark", "Ctrl + B") {
                self.add_bookmark();
            }
            if row(ui, icons::FILE_OPEN, "Load subtitles", "") {
                self.pick(Pick::Subtitles);
            }
            if let Some(path) = self.source().and_then(|s| s.path()).map(|p| p.to_path_buf()) && row(ui, icons::FOLDER, "Show in Explorer", "") {
                crate::system::show_in_explorer(&path);
            }
        });
    }

    fn side_panel(&mut self, ui: &mut Ui, rect: Rect, tab: Panel) {
        let c = self.c;
        ui.interact(rect, Id::unique("side panel"), Sense::click());
        ui.painter().rect_filled(rect, 0.0, c.panel);
        let tabs: &[(Panel, &str)] = if matches!(tab, Panel::Queue | Panel::Bookmarks) {
            &[(Panel::Queue, "Queue"), (Panel::Bookmarks, "Bookmarks")]
        } else {
            &[(Panel::Playback, "Playback"), (Panel::Video, "Video"), (Panel::Audio, "Audio"), (Panel::Subtitles, "Subtitles")]
        };
        let width = rect.width() / tabs.len() as f32;
        for (i, (panel, name)) in tabs.iter().enumerate() {
            let cell = Rect::from_min_size(rect.min + vec2(width * i as f32, 0.0), vec2(width, 50.0));
            let r = ui.interact(cell, Id::unique(("tab", name)), Sense::click());
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, *panel == tab, *name));
            let on = *panel == tab;
            ui.painter().text(cell.center(), Align2::CENTER_CENTER, name, medium(14.0), if on { c.fg1 } else if r.hovered() || r.has_focus() { c.fg2 } else { c.dim });
            ui.painter().hline(cell.x_range(), cell.bottom() - 1.0, (if on { 2.0 } else { 1.0 }, if on { c.accent } else { c.line }));
            if r.clicked() {
                self.panel = Some(*panel);
            }
        }
        let body = Rect::from_min_max(rect.min + vec2(0.0, 50.0), rect.max);
        ui.scope_builder(UiBuilder::new().max_rect(body).id_salt(tab as u8), |ui| {
            ui.set_clip_rect(body);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 8)).show(ui, |ui| match tab {
                    Panel::Playback => self.playback_tab(ui),
                    Panel::Video => self.video_tab(ui),
                    Panel::Audio => self.audio_tab(ui),
                    Panel::Subtitles => self.subtitles_tab(ui),
                    Panel::Queue => self.queue_tab(ui),
                    Panel::Bookmarks => self.bookmarks_tab(ui),
                });
            });
        });
    }

    fn playback_tab(&mut self, ui: &mut Ui) {
        let c = self.c;
        theme::heading(ui, &c, "Speed");
        let rate = self.player.as_ref().map_or(1.0, |p| p.rate);
        let mut wish = rate as f32;
        if theme::slider(ui, &c, "Speed", &mut wish, 0.25..=4.0, 1.0, format!("{rate}x")) {
            self.set_rate(wish as f64);
        }
        let speeds = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
        let names: Vec<String> = speeds.iter().map(|s| format!("{s}x")).collect();
        let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        if let Some(i) = theme::choices(ui, &c, "", &names, speeds.iter().position(|s| *s == rate).unwrap_or(99)) {
            self.set_rate(speeds[i]);
        }
        theme::heading(ui, &c, "Repeat");
        theme::toggle(ui, &c, "Repeat this file", &mut self.set().loop_file);
        let text = match (self.loop_from, self.loop_to) {
            (None, _) => "Repeat a part: set the start".to_owned(),
            (Some(from), None) => format!("Starts at {}, now set the end", clock(from)),
            (Some(from), Some(to)) => format!("{} to {}, click to stop", clock(from), clock(to)),
        };
        if theme::button(ui, &c, &text, self.loop_from.is_some()).clicked() {
            self.step_loop();
        }
        theme::heading(ui, &c, "Sleep timer");
        let minutes = [15, 30, 60, 90];
        let chosen = if self.sleep_after_file { 5 } else if self.sleep_at.is_some() { 99 } else { 0 };
        if let Some(i) = theme::choices(ui, &c, "", &["Off", "15 min", "30 min", "60 min", "90 min", "At end"], chosen) {
            (self.sleep_after_file, self.sleep_at) = (i == 5, None);
            if (1..5).contains(&i) {
                self.sleep_at = Some(Instant::now() + Duration::from_secs(minutes[i - 1] * 60));
            }
        }
        if let Some(at) = self.sleep_at {
            ui.label(format!("Stops in {}", clock(at.saturating_duration_since(Instant::now()).as_secs_f64())));
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        theme::heading(ui, &c, "After this file");
        theme::toggle(ui, &c, "Play the next one", &mut self.set().autoplay_next);
        let [w, h] = self.player.as_ref().map_or([0, 0], |p| p.native_size());
        if w > 0 {
            theme::heading(ui, &c, "File");
            ui.label(format!("Picture: {w} x {h}"));
            if let Some(size) = self.source().and_then(|s| s.path()).and_then(|p| p.metadata().ok()).map(|m| m.len()) {
                ui.label(format!("Size: {}", super::library_ui::bytes(size)));
            }
        }
    }

    fn video_tab(&mut self, ui: &mut Ui) {
        let c = self.c;
        theme::heading(ui, &c, "Shape");
        let names: Vec<&str> = ASPECTS.iter().map(|a| a.0).collect();
        if let Some(i) = theme::choices(ui, &c, "Aspect ratio", &names, ASPECTS.iter().position(|a| a.1 == self.shape.aspect).unwrap_or(0)) {
            self.shape.aspect = ASPECTS[i].1;
        }
        if let Some(i) = theme::choices(ui, &c, "Rotate", &["0°", "90°", "180°", "270°"], self.shape.turns) {
            self.shape.turns = i;
        }
        theme::toggle(ui, &c, "Fill the window (cuts the edges)", &mut self.shape.fill);
        theme::toggle(ui, &c, "Mirror", &mut self.shape.mirror);
        let shown = format!("{:.0} %", self.shape.zoom * 100.0);
        theme::slider(ui, &c, "Zoom", &mut self.shape.zoom, 0.5..=3.0, 1.0, shown);
        theme::heading(ui, &c, "Colors");
        let Some(player) = &mut self.player else { return };
        let (now, a) = (player.adjust, &mut player.adjust);
        let percent = |v: f32| format!("{:.0} %", v * 100.0);
        theme::slider(ui, &c, "Brightness", &mut a.brightness, -0.5..=0.5, 0.0, percent(now.brightness * 2.0));
        theme::slider(ui, &c, "Contrast", &mut a.contrast, 0.0..=2.0, 1.0, percent(now.contrast));
        theme::slider(ui, &c, "Saturation", &mut a.saturation, 0.0..=2.0, 1.0, percent(now.saturation));
        theme::slider(ui, &c, "Gamma", &mut a.gamma, 0.3..=3.0, 1.0, format!("{:.2}", now.gamma));
        theme::slider(ui, &c, "Hue", &mut a.hue, -3.1416..=3.1416, 0.0, format!("{:.0}°", now.hue.to_degrees()));
        theme::slider(ui, &c, "Sharpen", &mut a.sharpen, 0.0..=2.0, 0.0, percent(now.sharpen));
        ui.add_space(8.0);
        if theme::button(ui, &c, "Reset the picture", false).clicked() {
            player.adjust = Adjust::default();
            self.shape = Default::default();
        }
    }

    fn audio_tab(&mut self, ui: &mut Ui) {
        let c = self.c;
        let tracks = self.player.as_ref().map(|p| p.audio_tracks()).unwrap_or_default();
        if tracks.len() > 1 {
            theme::heading(ui, &c, "Track");
            for track in &tracks {
                if theme::menu_row(ui, &c, icons::MUSIC_NOTE, &track.name, "", track.on).clicked() {
                    self.player.as_ref().unwrap().select_audio(track.stream);
                }
            }
        }
        theme::heading(ui, &c, "Volume");
        self.volume_slider(ui);
        let shown = format!("{:.0} ms", self.audio_delay * 1000.0);
        if theme::slider(ui, &c, "Delay", &mut self.audio_delay, 0.0..=3.0, 0.0, shown) {
            self.apply_sound();
        }
        self.equalizer(ui);
    }

    pub fn volume_slider(&mut self, ui: &mut Ui) {
        let mut volume = self.store.data.settings.volume;
        let shown = format!("{:.0} %", volume * 100.0);
        if theme::slider(ui, &self.c, "Volume", &mut volume, 0.0..=2.0, 1.0, shown) {
            let s = self.set();
            (s.volume, s.muted) = (volume, false);
            self.apply_sound();
        }
    }

    pub fn equalizer(&mut self, ui: &mut Ui) {
        let c = self.c;
        theme::heading(ui, &c, "Equalizer");
        let mut changed = theme::toggle(ui, &c, "Equalizer", &mut self.set().eq_on);
        let eq = self.store.data.settings.eq;
        let chosen = PRESETS.iter().position(|p| p.1 == eq).unwrap_or(99);
        for part in [0..4, 4..7] {
            let names: Vec<&str> = PRESETS[part.clone()].iter().map(|p| p.0).collect();
            if let Some(i) = theme::choices(ui, &c, "", &names, chosen.wrapping_sub(part.start)) {
                let s = self.set();
                (s.eq, s.eq_on) = (PRESETS[part.start + i].1, true);
                changed = true;
            }
        }
        for (i, freq) in BANDS.iter().enumerate() {
            let name = if *freq < 1000.0 { format!("{freq} Hz") } else { format!("{} kHz", freq / 1000.0) };
            let band = &mut self.set().eq[i];
            let shown = format!("{band:+.1} dB");
            changed |= theme::slider(ui, &c, &name, band, -12.0..=12.0, 0.0, shown);
        }
        if changed {
            self.apply_sound();
        }
    }

    fn subtitles_tab(&mut self, ui: &mut Ui) {
        let c = self.c;
        theme::heading(ui, &c, "File");
        let on = self.store.data.settings.sub_on && self.sub_file.is_some();
        if theme::menu_row(ui, &c, "", "Off", "", !on).clicked() {
            self.set().sub_on = false;
        }
        for file in self.sub_files.clone() {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if theme::menu_row(ui, &c, icons::SUBTITLES, &name, "", on && self.sub_file.as_ref() == Some(&file)).clicked() {
                self.choose_subtitles(&file);
            }
        }
        if theme::menu_row(ui, &c, icons::ADD, "Load a file", "", false).clicked() {
            self.pick(Pick::Subtitles);
        }
        theme::heading(ui, &c, "Timing");
        let mut delay = self.sub_delay as f32;
        if theme::slider(ui, &c, "Delay", &mut delay, -10.0..=10.0, 0.0, format!("{:.0} ms", self.sub_delay * 1000.0)) {
            self.sub_delay = delay as f64;
        }
        self.subtitle_look(ui);
    }

    pub fn subtitle_look(&mut self, ui: &mut Ui) {
        let c = self.c;
        let s = self.set();
        theme::heading(ui, &c, "Look");
        let shown = format!("{:.0} %", s.sub_size * 100.0);
        theme::slider(ui, &c, "Size", &mut s.sub_size, 0.5..=2.5, 1.0, shown);
        let shown = format!("{:.0} %", s.sub_bottom * 100.0);
        theme::slider(ui, &c, "Height above the edge", &mut s.sub_bottom, 0.0..=0.8, 0.06, shown);
        let shown = format!("{:.0} %", s.sub_background * 100.0);
        theme::slider(ui, &c, "Dark box behind the text", &mut s.sub_background, 0.0..=1.0, 0.0, shown);
        let colors = [("White", [255; 3]), ("Yellow", [255, 230, 80]), ("Green", [140, 255, 140]), ("Blue", [140, 210, 255])];
        let names: Vec<&str> = colors.iter().map(|c| c.0).collect();
        if let Some(i) = theme::choices(ui, &c, "Color", &names, colors.iter().position(|c| c.1 == s.sub_color).unwrap_or(99)) {
            s.sub_color = colors[i].1;
        }
    }

    fn queue_tab(&mut self, ui: &mut Ui) {
        let c = self.c;
        ui.add_space(8.0);
        let (mut play, mut remove, mut lift) = (None, None, None);
        // only the rows in sight: a folder can hold thousands of files
        let spacing = ui.spacing().item_spacing.y;
        let row = 38.0;
        let (count, on) = (self.queue.items().len(), self.queue.at());
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), count as f32 * (row + spacing)), Sense::hover());
        let clip = ui.clip_rect();
        for i in 0..count {
            let rect = Rect::from_min_size(area.min + vec2(0.0, i as f32 * (row + spacing)), vec2(area.width(), row));
            if !rect.intersects(clip) {
                continue;
            }
            ui.scope_builder(UiBuilder::new().max_rect(rect).id_salt((icons::PLAYLIST_ADD, i)), |ui| {
                let hovered = ui.rect_contains_pointer(rect);
                let r = theme::menu_row(ui, &c, if i == on { icons::PLAY_ARROW } else { icons::MOVIE }, &self.queue.items()[i].title(), if hovered { "                    " } else { "" }, i == on);
                if r.clicked() {
                    play = Some(i);
                }
                if hovered {
                    let at = |x: f32| Rect::from_center_size(pos2(rect.right() - x, rect.center().y), vec2(28.0, 28.0));
                    if i + 1 < count && icon_button(ui, &c, at(48.0), icons::EXPAND_MORE, "Play later", false).clicked() {
                        lift = Some(i);
                    }
                    if i != on && icon_button(ui, &c, at(18.0), icons::CLOSE, "Remove from the queue", false).clicked() {
                        remove = Some(i);
                    }
                }
            });
        }
        if let Some(i) = remove {
            self.queue.remove(i);
        } else if let Some(i) = lift {
            self.queue.later(i);
        } else if let Some(i) = play && i != on {
            self.skip_to(i);
        }
        ui.add_space(8.0);
        let files: Vec<_> = self.queue.items().iter().filter_map(|s| s.path().map(|p| p.to_path_buf())).collect();
        if !files.is_empty() && theme::button(ui, &c, "Save as playlist", false).clicked() {
            self.dialog = Some(Dialog::NewPlaylist(String::new(), files));
        }
    }

    fn bookmarks_tab(&mut self, ui: &mut Ui) {
        let c = self.c;
        ui.add_space(8.0);
        if theme::menu_row(ui, &c, icons::ADD, "Add a bookmark here", "Ctrl + B", false).clicked() {
            self.add_bookmark();
        }
        let Some(path) = self.source().and_then(|s| s.path()).map(|p| p.to_path_buf()) else { return };
        let marks = self.store.progress(&path).map(|p| p.bookmarks.clone()).unwrap_or_default();
        for (i, mark) in marks.iter().enumerate() {
            let r = theme::menu_row(ui, &c, icons::BOOKMARK, &clock(*mark), "      ", false);
            let bin = Rect::from_center_size(r.rect.right_center() - vec2(18.0, 0.0), vec2(28.0, 28.0));
            if icon_button(ui, &c, bin, icons::CLOSE, "Remove the bookmark", false).clicked() {
                self.store.change_progress(&path).bookmarks.remove(i);
            } else if r.clicked() {
                self.seek_to(*mark);
            }
        }
    }
}
