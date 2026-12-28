//! Windows inside the window: settings, shortcuts, questions.
use super::{Cone, Dialog, SHORTCUTS, parse_clock, stream_url};
use super::Pick;
use super::theme::{self, icon_button};
use crate::ui::{icons, theme::{medium, regular}};
use eframe::egui::{self, Color32, Id, Rect, Sense, Ui, UiBuilder, pos2, vec2};

const PAGES: [(&str, &str); 6] = [
    (icons::SETTINGS, "General"),
    (icons::PLAY_ARROW, "Playback"),
    (icons::MUSIC_NOTE, "Audio"),
    (icons::SUBTITLES, "Subtitles"),
    (icons::VIDEO_LIBRARY, "Library"),
    (icons::LOCK, "Privacy"),
];

impl Cone {
    pub fn dialogs(&mut self, ui: &mut Ui) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let c = self.c;
        let screen = ui.ctx().content_rect().size();
        let mut open = true;
        let frame = egui::Frame::new().fill(c.panel).corner_radius(14).inner_margin(0);
        let shown = egui::Modal::new(Id::unique("dialog")).frame(frame).backdrop_color(Color32::from_black_alpha(140)).show(ui.ctx(), |ui| {
            let (title, size) = match &dialog {
                Dialog::Settings(_) => ("Settings", vec2(980.0, 760.0)),
                Dialog::Shortcuts => ("Keyboard Shortcuts", vec2(560.0, 700.0)),
                Dialog::Stream(_) => ("Open Network Stream", vec2(520.0, 200.0)),
                Dialog::NewPlaylist(..) => ("New Playlist", vec2(440.0, 180.0)),
                Dialog::GoTo(_) => ("Go to a Time", vec2(400.0, 180.0)),
                Dialog::About => ("About Cone", vec2(480.0, 260.0)),
            };
            let (rect, _) = ui.allocate_exact_size(size.min(screen - vec2(40.0, 40.0)), Sense::hover());
            ui.painter().text(rect.min + vec2(24.0, 25.0), egui::Align2::LEFT_CENTER, title, medium(16.0), c.fg1);
            ui.painter().hline(rect.x_range(), rect.top() + 50.0, (1.0, c.line));
            let close = Rect::from_center_size(pos2(rect.right() - 28.0, rect.top() + 25.0), vec2(30.0, 30.0));
            if icon_button(ui, &c, close, icons::CLOSE, "Close", false).clicked() {
                open = false;
            }
            let body = Rect::from_min_max(rect.min + vec2(0.0, 51.0), rect.max);
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.set_clip_rect(body);
                match &mut dialog {
                    Dialog::Settings(page) => self.settings(ui, body, page),
                    Dialog::Shortcuts => self.shortcuts(ui),
                    Dialog::About => self.about(ui),
                    Dialog::Stream(text) => {
                        if let Some(url) = self.question(ui, "Web address of a video or radio stream", "https://", text, "Play", |t| stream_url(t)) {
                            open = false;
                            self.open_stream(url);
                        }
                    }
                    Dialog::NewPlaylist(text, items) => {
                        let name = |t: &str| (!t.trim().is_empty()).then(|| t.trim().to_owned());
                        if let Some(name) = self.question(ui, "Name", "Movies to watch", text, "Create", name) {
                            open = false;
                            self.new_playlist(&name, std::mem::take(items));
                        }
                    }
                    Dialog::GoTo(text) => {
                        if let Some(time) = self.question(ui, "Time", "1:02:03", text, "Go", parse_clock) {
                            open = false;
                            self.seek_to(time);
                        }
                    }
                }
            });
        });
        // something in the dialog can open another one
        if open && !shown.backdrop_response.clicked() && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    fn question<T>(&mut self, ui: &mut Ui, name: &str, hint: &str, text: &mut String, button: &str, read: impl Fn(&str) -> Option<T>) -> Option<T> {
        let c = self.c;
        let mut answer = None;
        egui::Frame::new().inner_margin(24).show(ui, |ui| {
            ui.label(egui::RichText::new(name).font(regular(14.0)));
            let field = egui::Frame::new().fill(c.deep).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8));
            let edit = field.show(ui, |ui| ui.add(egui::TextEdit::singleline(text).frame(egui::Frame::NONE).font(regular(14.0)).hint_text(hint).desired_width(f32::INFINITY))).inner;
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if !enter && ui.memory(|m| m.focused().is_none()) {
                edit.request_focus();
            }
            ui.add_space(8.0);
            let value = read(text);
            ui.add_enabled_ui(value.is_some(), |ui| {
                if theme::button(ui, &c, button, true).clicked() || enter {
                    answer = value;
                }
            });
        });
        answer
    }

    fn shortcuts(&self, ui: &mut Ui) {
        let c = self.c;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                for (keys, does) in SHORTCUTS {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                    ui.painter().text(rect.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, does, regular(14.0), c.text);
                    ui.painter().text(rect.right_center() - vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, keys, medium(13.0), c.fg2);
                }
            });
        });
    }

    fn about(&self, ui: &mut Ui) {
        let c = self.c;
        egui::Frame::new().inner_margin(24).show(ui, |ui| {
            ui.label(egui::RichText::new("Cone").font(medium(18.0)).color(c.fg1));
            ui.label("Cone Player 2, built into Aron. It plays with the decoders that Windows has.");
            ui.label("Design: \"VLC Redesign\" by Juxtopposed (CC BY 4.0), adapted.");
            ui.label("Free software: GNU General Public License, version 2 or later.");
            ui.label("Not made or approved by VideoLAN.");
            ui.add_space(6.0);
            ui.hyperlink_to("Source code", "https://github.com/naram0n/Cone");
        });
    }

    fn settings(&mut self, ui: &mut Ui, body: Rect, page: &mut usize) {
        let c = self.c;
        let nav = Rect::from_min_max(body.min, pos2(body.left() + 216.0, body.bottom()));
        ui.painter().rect_filled(nav, egui::CornerRadius { sw: 14, ..Default::default() }, c.field);
        ui.scope_builder(UiBuilder::new().max_rect(nav.shrink(8.0)), |ui| {
            for (i, (picture, name)) in PAGES.iter().enumerate() {
                if theme::menu_row(ui, &c, picture, name, "", *page == i).clicked() {
                    *page = i;
                }
            }
        });
        let area = Rect::from_min_max(pos2(nav.right(), body.top()), body.max);
        ui.scope_builder(UiBuilder::new().max_rect(area).id_salt(*page), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 8)).show(ui, |ui| self.settings_page(ui, *page));
            });
        });
    }

    fn settings_page(&mut self, ui: &mut Ui, page: usize) {
        let c = self.c;
        theme::heading(ui, &c, PAGES[page].1);
        match page {
            0 => {
                theme::toggle(ui, &c, "Continue videos where I stopped", &mut self.set().resume);
                theme::toggle(ui, &c, "Play the next file in the folder", &mut self.set().autoplay_next);
                let s = self.set();
                let shown = format!("{:.1} s", s.hide_after);
                theme::slider(ui, &c, "Hide the controls after", &mut s.hide_after, 1.0..=10.0, 3.0, shown);
                if theme::menu_row(ui, &c, icons::KEYBOARD, "Keyboard shortcuts", "", false).clicked() {
                    self.dialog = Some(Dialog::Shortcuts);
                }
            }
            1 => {
                let s = self.set();
                theme::toggle(ui, &c, "Repeat the same file", &mut s.loop_file);
                for (name, value, most, normal) in [("Jump with Left and Right", &mut s.skip_short, 60.0, 10.0), ("Jump with Ctrl + Left and Right", &mut s.skip_long, 600.0, 60.0)] {
                    let mut seconds = *value as f32;
                    if theme::slider(ui, &c, name, &mut seconds, 1.0..=most, normal, format!("{value} s")) {
                        *value = seconds.round() as f64;
                    }
                }
            }
            2 => {
                self.volume_slider(ui);
                self.equalizer(ui);
            }
            3 => {
                theme::toggle(ui, &c, "Show subtitles", &mut self.set().sub_on);
                ui.label("Files beside the video with the same name load by themselves (srt, vtt, ass, ssa).");
                self.subtitle_look(ui);
            }
            4 => {
                ui.label("Cone looks for videos in these folders. Your files are never changed.");
                ui.add_space(8.0);
                for folder in self.store.data.folders.clone() {
                    let r = theme::menu_row(ui, &c, icons::FOLDER, &folder.to_string_lossy(), "      ", false);
                    let bin = Rect::from_center_size(r.rect.right_center() - vec2(20.0, 0.0), vec2(28.0, 28.0));
                    if icon_button(ui, &c, bin, icons::CLOSE, "Remove from the library", false).clicked() {
                        self.store.data.folders.retain(|f| *f != folder);
                        self.rescan();
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if theme::button(ui, &c, "Add a folder", true).clicked() {
                        self.pick(Pick::AddFolder);
                    }
                    if theme::button(ui, &c, "Look for new videos", false).clicked() {
                        self.rescan();
                    }
                });
                ui.add_space(8.0);
                ui.label(if self.scanning { "Looking…".into() } else { format!("{} videos", self.library.len()) });
            }
            _ => {
                theme::toggle(ui, &c, "Remember what I watch and where I stopped", &mut self.set().keep_history);
                ui.label("Everything stays on this PC. Cone sends nothing.");
                ui.add_space(8.0);
                if theme::button(ui, &c, "Clear the history", false).clicked() {
                    self.store.clear_history();
                    self.say("History and stream addresses cleared. Favorites and bookmarks stay.");
                }
            }
        }
    }
}
