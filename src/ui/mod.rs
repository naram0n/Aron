//! The window: title bar, sidebar, page, player, dialogs and shortcuts.

pub mod covers;
mod editor;
#[rustfmt::skip]
pub mod icons;
mod info;
mod milkdrop;
mod noises;
mod pages;
mod player;
mod settings;
mod songs;
pub mod theme;
mod widgets;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Id, Key, Modifiers, Rect, ResizeDirection, Role, Sense,
    TextureHandle, Ui, UiBuilder, ViewportCommand, WidgetInfo, pos2, vec2,
};

use crate::{
    app::{Action, App, Dialog, Mode, Page, PictureFor},
    cone,
    model::*,
};
use theme::*;
use widgets::*;

/// Pictures that are always there.
pub struct Defaults {
    pub song: TextureHandle,
    pub album: TextureHandle,
    pub artist: TextureHandle,
    pub playlist: TextureHandle,
    pub logo: TextureHandle,
    pub seed: u64,
}

pub fn defaults(ctx: &egui::Context) -> Arc<Defaults> {
    let id = Id::unique("defaults");
    if let Some(d) = ctx.data(|d| d.get_temp::<Arc<Defaults>>(id)) {
        return d;
    }
    let load =
        |bytes: &[u8]| covers::to_texture(ctx, bytes, 400).expect("built-in pictures are valid");
    let made = Arc::new(Defaults {
        song: load(include_bytes!("../../assets/song_cover_default.webp")),
        album: load(include_bytes!("../../assets/album_cover_default.webp")),
        artist: load(include_bytes!("../../assets/artist_cover_default.webp")),
        playlist: load(include_bytes!("../../assets/playlist_cover_default.webp")),
        logo: load(LOGO),
        seed: fastrand::u64(..),
    });
    ctx.data_mut(|d| d.insert_temp(id, made.clone()));
    made
}

const SHORTCUTS: [(&str, &str); 22] = [
    ("Space", "Play or pause"),
    ("Ctrl + →  /  ←", "Next or previous song"),
    ("Shift + →  /  ←", "10 seconds forward or back"),
    ("Ctrl + ↑  /  ↓", "Volume up or down"),
    ("Ctrl + M", "Mute"),
    ("Ctrl + S", "Shuffle"),
    ("Ctrl + T", "Repeat"),
    ("Ctrl + ]  /  [", "Faster or slower"),
    ("Ctrl + \\", "Normal speed"),
    ("Ctrl + F", "Search"),
    ("Ctrl + Q", "Queue"),
    ("Ctrl + N", "Mini player"),
    ("F11", "Full screen"),
    ("Ctrl + Y", "Light or dark"),
    ("Alt + →  /  ←", "Forward or back a page"),
    ("Alt + Home", "Songs"),
    ("Ctrl + A", "Select every song in the list"),
    ("Ctrl or Shift + click", "Select several songs"),
    ("Esc", "Clear the selection"),
    ("C", "MilkDrop's controls and their keys, while it is shown"),
    ("Ctrl + P", "Cone's settings and keys, on its page"),
    ("Ctrl + /", "This list"),
];

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick();
        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.quitting && self.settings.close_to_tray && self.tray.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.set_hidden(true);
            } else if self.omega.as_ref().is_some_and(|o| !o.may_quit()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.quitting = false;
            } else {
                self.quitting = true;
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if let Some(cone) = &mut self.cone {
            cone.show_picture(frame);
        }
        self.draw(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shut_down();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        colors(&self.ctx).bg.to_normalized_gamma_f32()
    }
}

impl App {
    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.textures.begin_frame();
        ctx.set_theme(match self.settings.theme {
            ThemeChoice::Light => egui::ThemePreference::Light,
            ThemeChoice::Dark => egui::ThemePreference::Dark,
            ThemeChoice::System => egui::ThemePreference::System,
        });
        let still = self.settings.reduced_motion
            || (self.settings.reduced_motion_on_battery && self.on_battery);
        ctx.all_styles_mut(|s| s.animation_time = if still { 0.0 } else { 0.12 });
        if self.dialog.is_none() {
            let mut busy = false;
            if matches!(self.page(), Page::Cone(_))
                && (self.mode == Mode::Normal || self.shows_video())
            {
                let cone = self.cone();
                busy = cone.dialog.is_some();
                cone.keys(ui);
                self.answer_cone();
            }
            if !busy {
                self.shortcuts(&ctx);
            }
        }
        let full = ui.max_rect();
        match self.mode {
            Mode::Mini | Mode::Full if self.shows_video() => self.cone().ui(ui, full),
            Mode::Mini => self.mini_player(ui),
            Mode::Full => self.full_player(ui),
            Mode::Normal => self.normal(ui, full),
        }
        if let Some(visuals) = &mut self.visuals {
            visuals.end_frame();
        }
        self.answer_cone();
        self.dialogs(&ctx);
        self.messages(&ctx);
        self.dropped_files(ui, full);
        if self.mode != Mode::Full {
            resize_edges(ui, full);
        }
    }

    fn normal(&mut self, ui: &mut Ui, full: Rect) {
        let colors = c(ui);
        ui.painter().rect_filled(full, 0.0, colors.bg);
        let top = full.with_max_y(full.top() + 42.0);
        // The video has its own bar, with its own buttons.
        let video = self.shows_video();
        let bottom = full.with_min_y(full.bottom() - if video { 0.0 } else { 88.0 });
        let side_width = if full.width() > 980.0 { 210.0 } else { 64.0 };
        let side = Rect::from_min_max(
            top.left_bottom() + vec2(0.0, 0.0),
            pos2(full.left() + side_width, bottom.top()),
        );
        let page =
            Rect::from_min_max(pos2(side.right(), top.bottom()), pos2(full.right(), bottom.top()));
        let inner = Rect::from_min_max(page.min + vec2(18.0, 6.0), page.max - vec2(6.0, 0.0));
        let current = self.page().clone();
        let builder = UiBuilder::new().max_rect(inner).id_salt(&current);
        ui.scope_builder(builder, |ui| {
            ui.set_clip_rect(page);
            match &current {
                Page::Search => self.search_page(ui),
                Page::Songs => self.songs_page(ui),
                Page::Playlists => self.playlists_page(ui),
                Page::Playlist(id) => self.playlist_page(ui, *id),
                Page::Folders => self.folders_page(ui),
                Page::Folder(path) => self.folder_page(ui, path),
                Page::Artists => self.artists_page(ui),
                Page::Artist(name) => self.artist_page(ui, name),
                Page::Albums => self.albums_page(ui),
                Page::Album(name) => self.album_page(ui, name),
                // Up to the edges, unlike other pages.
                Page::Cone(_) => self.cone().ui(ui, page),
                Page::Omega => self.omega().ui(ui, page),
                Page::MilkDrop => self.milkdrop_page(ui),
                Page::Noises => self.noises_page(ui),
                Page::Queue => self.queue_page(ui),
                Page::SongInfo(id) => self.song_page(ui, *id),
                Page::Editor(id) => self.editor_page(ui, *id),
                Page::Settings => self.settings_page(ui),
            }
        });
        self.sidebar(ui, side, side_width > 100.0);
        self.title_bar(ui, top);
        if !video {
            self.player_bar(ui, bottom);
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let colors = c(ui);
        let drag = ui.interact(rect, Id::unique("title bar"), Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        ui.painter().rect_filled(rect, 0.0, colors.bg);
        let logo = Rect::from_center_size(rect.left_center() + vec2(26.0, 0.0), vec2(24.0, 24.0));
        picture(ui, logo, 0.0, defaults(ui.ctx()).logo.id(), Color32::WHITE);
        let name =
            Rect::from_min_size(pos2(logo.right() + 10.0, rect.top()), vec2(80.0, rect.height()));
        text(ui, name, Align2::LEFT_CENTER, "Bassed", semibold(17.0), colors.text);

        let id = Id::unique("title buttons");
        let mut x = rect.left() + 124.0;
        let mut nav = |ui: &mut Ui, glyph: &str, label: &str, enabled: bool| {
            let at = Rect::from_min_size(pos2(x, rect.top() + 5.0), vec2(32.0, 32.0));
            x += 36.0;
            let mut child = ui.new_child(UiBuilder::new().max_rect(at).id_salt(label));
            if !enabled {
                child.disable();
            }
            icon_at(&child, at, id.with(label), glyph, 20.0, label, colors.text).clicked()
        };
        if nav(ui, icons::ARROW_BACK, "Back", self.history_at > 0) {
            self.go_back();
        }
        if nav(ui, icons::ARROW_FORWARD, "Forward", self.history_at + 1 < self.history.len()) {
            self.go_forward();
        }
        if self.scan.running && self.scan.total > 0 {
            let label = format!(
                "Reading songs: {} of {}",
                thousands(self.scan.done),
                thousands(self.scan.total)
            );
            let at = Rect::from_center_size(rect.center(), vec2(300.0, rect.height()));
            text(ui, at, Align2::CENTER_CENTER, &label, regular(12.5), colors.dim);
        }

        let mut x = rect.right();
        for (glyph, size, label, command) in [
            (icons::CLOSE, 19.0, "Close", ViewportCommand::Close),
            (
                if maximized { icons::FILTER_NONE } else { icons::CHECK_BOX_OUTLINE_BLANK },
                if maximized { 15.0 } else { 17.0 },
                if maximized { "Restore" } else { "Maximize" },
                ViewportCommand::Maximized(!maximized),
            ),
            (icons::REMOVE, 19.0, "Minimize", ViewportCommand::Minimized(true)),
        ] {
            x -= 46.0;
            let at = Rect::from_min_size(pos2(x, rect.top()), vec2(46.0, rect.height()));
            let r = ui.interact(at, id.with(label), Sense::click());
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
            let red = label == "Close";
            let mut color = colors.text;
            if r.hovered() || r.has_focus() {
                ui.painter().rect_filled(
                    at,
                    0.0,
                    if red { Color32::from_rgb(196, 43, 28) } else { colors.hover },
                );
                color = if red { Color32::WHITE } else { color };
            }
            ui.painter().text(at.center(), Align2::CENTER_CENTER, glyph, icon(size), color);
            if r.clicked() {
                ui.ctx().send_viewport_cmd(command);
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, rect: Rect, wide: bool) {
        let colors = c(ui);
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius { ne: 14, ..Default::default() },
            colors.side,
        );
        let top_page = match self.page() {
            Page::Playlist(_) => Page::Playlists,
            Page::Folder(_) => Page::Folders,
            Page::Artist(_) => Page::Artists,
            Page::Album(_) => Page::Albums,
            Page::Cone(page) if *page != cone::Page::Network => Page::Cone(cone::Page::Home),
            other => other.clone(),
        };
        let entries = [
            (Page::Cone(cone::Page::Home), icons::SMART_DISPLAY, "Cone"),
            (Page::Cone(cone::Page::Network), icons::CELL_TOWER, "Network"),
            (Page::Omega, icons::DOWNLOAD, "Omega"),
            (Page::Search, icons::SEARCH, "Search"),
            (Page::Songs, icons::MUSIC_NOTE, "Songs"),
            (Page::Playlists, icons::QUEUE_MUSIC, "Playlists"),
            (Page::Folders, icons::FOLDER, "Folders"),
            (Page::Artists, icons::ARTIST, "Artists"),
            (Page::Albums, icons::ALBUM, "Albums"),
            (Page::MilkDrop, icons::GRAPHIC_EQ, "MilkDrop"),
            (Page::Noises, icons::NOISE_AWARE, "Noises"),
            (Page::Settings, icons::SETTINGS, "Settings"),
        ];
        // Closer together in a low window, so that they stay clear of Settings.
        let step = ((rect.height() - 70.0) / (entries.len() - 1) as f32).min(48.0);
        for (i, (page, glyph, name)) in entries.into_iter().enumerate() {
            let y = if page == Page::Settings {
                rect.bottom() - 54.0
            } else {
                rect.top() + 12.0 + i as f32 * step
            };
            let size = vec2(rect.width() - 16.0, step.min(44.0));
            let at = Rect::from_min_size(pos2(rect.left() + 8.0, y), size);
            let r = ui.interact(at, Id::unique(("side", i)), Sense::click());
            let on = page == top_page;
            r.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, name));
            let color = if on { colors.on_bg3 } else { colors.text };
            if on {
                ui.painter().rect_filled(at, 12.0, colors.bg3);
            } else if r.hovered() || r.has_focus() {
                ui.painter().rect_filled(at, 12.0, colors.hover);
            }
            if on && r.has_focus() {
                ui.painter().rect_stroke(at, 12.0, (2.0, colors.text), egui::StrokeKind::Inside);
            }
            let icon_at = pos2(at.left() + 24.0, at.center().y);
            ui.painter().text(icon_at, Align2::CENTER_CENTER, glyph, icon(23.0), color);
            if wide {
                let line = Rect::from_min_max(pos2(at.left() + 50.0, at.top()), at.max);
                text(ui, line, Align2::LEFT_CENTER, name, medium(14.5), color);
            }
            if r.clicked() {
                match page {
                    Page::Cone(page) => self.go_video(page),
                    page => self.go(page),
                }
            }
            if !wide {
                r.on_hover_text(name);
            }
        }
    }

    // ------------------------------------------------------------ shortcuts

    fn shortcuts(&mut self, ctx: &egui::Context) {
        const CTRL: Modifiers = Modifiers::COMMAND;
        let typing = ctx.text_edit_focused();
        let focused = ctx.memory(|m| m.focused().is_some());
        let hit = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        if hit(CTRL, Key::F) {
            if self.mode != Mode::Normal {
                self.set_mode(Mode::Normal);
            }
            self.go(Page::Search);
            self.view.focus_search = true;
        }
        if typing {
            return;
        }
        // A focused button gets Space itself.
        if !focused && hit(Modifiers::NONE, Key::Space) {
            self.toggle_play();
        }
        if hit(CTRL, Key::ArrowRight) {
            self.next(false);
        }
        if hit(CTRL, Key::ArrowLeft) {
            self.previous();
        }
        if hit(Modifiers::SHIFT, Key::ArrowRight) {
            self.seek(self.position() + 10.0);
        }
        if hit(Modifiers::SHIFT, Key::ArrowLeft) {
            self.seek(self.position() - 10.0);
        }
        if hit(CTRL, Key::ArrowUp) {
            self.set_volume(self.settings.volume + 0.05);
        }
        if hit(CTRL, Key::ArrowDown) {
            self.set_volume(self.settings.volume - 0.05);
        }
        if hit(CTRL, Key::M) {
            self.toggle_mute();
        }
        if hit(CTRL, Key::S) {
            self.toggle_shuffle();
        }
        if hit(CTRL, Key::T) {
            self.next_repeat();
        }
        if hit(CTRL, Key::Y) {
            self.settings.theme = if ctx.theme() == egui::Theme::Dark {
                ThemeChoice::Light
            } else {
                ThemeChoice::Dark
            };
        }
        if hit(CTRL, Key::N) {
            self.set_mode(if self.mode == Mode::Mini { Mode::Normal } else { Mode::Mini });
        }
        if hit(Modifiers::NONE, Key::F11) {
            self.set_mode(if self.mode == Mode::Full { Mode::Normal } else { Mode::Full });
        }
        if hit(CTRL, Key::Q) {
            self.toggle_queue();
        }
        if hit(CTRL, Key::CloseBracket) {
            self.set_speed(self.settings.speed + 0.05);
        }
        if hit(CTRL, Key::OpenBracket) {
            self.set_speed(self.settings.speed - 0.05);
        }
        if hit(CTRL, Key::Backslash) {
            self.set_speed(1.0);
        }
        if hit(CTRL, Key::Slash) {
            self.dialog = Some(Dialog::Shortcuts);
        }
        if hit(Modifiers::ALT, Key::Home) {
            self.go(Page::Songs);
        }
        if !focused
            && self.shows_visuals()
            && let Some(visuals) = &self.visuals
        {
            for (key, theirs) in milkdrop::KEYS {
                if hit(Modifiers::NONE, key) {
                    visuals.press(theirs);
                }
            }
        }
        let (back, forward) = ctx.input(|i| {
            use egui::PointerButton::{Extra1, Extra2};
            (i.pointer.button_pressed(Extra1), i.pointer.button_pressed(Extra2))
        });
        if hit(Modifiers::ALT, Key::ArrowLeft) || back {
            self.go_back();
        }
        if hit(Modifiers::ALT, Key::ArrowRight) || forward {
            self.go_forward();
        }
    }

    // ------------------------------------------------------------ on top of the page

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else { return };
        let frame = egui::Frame::window(&ctx.global_style()).inner_margin(22);
        let mut close = false;
        let modal = egui::Modal::new(Id::unique("dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(430.0);
            match &mut dialog {
                Dialog::Confirm { title: name, text, button: yes, action } => {
                    title(ui, name);
                    ui.label(text.as_str());
                    if matches!(action, Action::Blacklist(_) | Action::BlacklistFolder(_)) {
                        check(ui, &mut self.dont_ask, "Don't ask again");
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if danger_button(ui, "", yes).clicked() {
                            if self.dont_ask {
                                self.settings.confirm_blacklist = false;
                            }
                            self.run(action.clone());
                            close = true;
                        }
                        let cancel = button(ui, "", "Cancel");
                        if ctx.memory(|m| m.focused().is_none()) {
                            cancel.request_focus();
                        }
                        close |= cancel.clicked();
                    });
                }
                Dialog::NewPlaylist { name, songs, cover } => {
                    title(ui, "New playlist");
                    let edit = egui::TextEdit::singleline(name)
                        .hint_text("Name")
                        .desired_width(f32::INFINITY)
                        .margin(vec2(12.0, 8.0));
                    let r = ui.add(edit);
                    if ctx.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let label = if cover.is_some() { "Picture chosen" } else { "Choose a picture" };
                    if button(ui, icons::IMAGE, label).clicked() {
                        self.pick_picture(PictureFor::NewPlaylist);
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let ok = !name.trim().is_empty();
                        ui.add_enabled_ui(ok, |ui| {
                            if main_button(ui, icons::ADD, "Create").clicked() || (enter && ok) {
                                let id =
                                    self.create_playlist(name, std::mem::take(songs), cover.take());
                                self.go(Page::Playlist(id));
                                close = true;
                            }
                        });
                        close |= button(ui, "", "Cancel").clicked();
                    });
                }
                Dialog::Rename { id, name } => {
                    title(ui, "Rename playlist");
                    let edit = egui::TextEdit::singleline(name)
                        .desired_width(f32::INFINITY)
                        .margin(vec2(12.0, 8.0));
                    let r = ui.add(edit);
                    if ctx.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let ok = !name.trim().is_empty();
                        ui.add_enabled_ui(ok, |ui| {
                            if main_button(ui, icons::CHECK, "Rename").clicked() || (enter && ok) {
                                self.change_playlist(*id, |p| p.name = name.trim().into());
                                close = true;
                            }
                        });
                        close |= button(ui, "", "Cancel").clicked();
                    });
                }
                Dialog::Shortcuts => {
                    title(ui, "Keyboard shortcuts");
                    egui::ScrollArea::vertical().max_height(460.0).show(ui, |ui| {
                        egui::Grid::new("shortcuts").num_columns(2).spacing([28.0, 9.0]).show(
                            ui,
                            |ui| {
                                for (keys, what) in SHORTCUTS {
                                    ui.label(egui::RichText::new(keys).font(medium(13.5)));
                                    ui.label(what);
                                    ui.end_row();
                                }
                            },
                        );
                    });
                    ui.add_space(10.0);
                    close |= button(ui, "", "Close").clicked();
                }
            }
        });
        // A picture may have arrived, or an action may have opened another dialog.
        if !(close || modal.should_close()) && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    fn messages(&mut self, ctx: &egui::Context) {
        let mut dismissed = None;
        let lift = if self.mode == Mode::Normal { 100.0 } else { 14.0 };
        egui::Area::new(Id::unique("messages"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -lift))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                self.up_next(ui);
                for (i, toast) in self.toasts.iter().enumerate() {
                    let r = egui::Frame::window(ui.style()).inner_margin(12).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_max_width(360.0);
                            let (glyph, color) = if toast.problem {
                                (icons::ERROR, c(ui).red)
                            } else {
                                (icons::CHECK_CIRCLE, c(ui).accent)
                            };
                            ui.label(egui::RichText::new(glyph).font(icon(20.0)).color(color));
                            ui.add(egui::Label::new(&toast.text).wrap());
                        });
                    });
                    let r = r.response.interact(Sense::click());
                    r.widget_info(|| WidgetInfo::labeled(Role::Label, true, &toast.text));
                    if r.clicked() {
                        dismissed = Some(i);
                    }
                }
            });
        if let Some(i) = dismissed {
            self.toasts.remove(i);
        }
    }

    /// Announces the next song during the last seconds of this one.
    fn up_next(&mut self, ui: &mut Ui) {
        let left = (self.duration() - self.position()) / self.settings.speed;
        if !self.playing || self.mode == Mode::Mini || !(0.0..10.0).contains(&left) {
            return;
        }
        let next =
            self.queue.upcoming(self.settings.repeat).and_then(|id| self.lib.song(id)).cloned();
        let Some(song) = next else { return };
        egui::Frame::window(ui.style()).inner_margin(12).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_max_width(360.0);
                let (art, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                self.cover(ui, art, song.cover, 6.0, Color32::WHITE);
                ui.vertical(|ui| {
                    dim(ui, "Up next");
                    ui.add(
                        egui::Label::new(format!("{} – {}", song.title, song.artist_line()))
                            .truncate(),
                    );
                });
            });
        });
    }

    fn dropped_files(&mut self, ui: &Ui, rect: Rect) {
        let (over, dropped) = ui.input(|i| {
            let paths = i
                .raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| p.is_absolute())
                .collect::<Vec<std::path::PathBuf>>();
            (!i.raw.hovered_files.is_empty(), paths)
        });
        if over {
            let painter = ui
                .ctx()
                .layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(170));
            let text = if matches!(self.page(), Page::Cone(_)) {
                "Drop videos, sound, subtitles or folders to play them"
            } else {
                "Drop songs or videos to play them, or music folders to add them"
            };
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                text,
                semibold(22.0),
                Color32::WHITE,
            );
        }
        if !dropped.is_empty() && matches!(self.page(), Page::Cone(_)) {
            self.open_videos(dropped);
        } else if !dropped.is_empty() {
            let (folders, files): (Vec<_>, Vec<_>) = dropped.into_iter().partition(|p| p.is_dir());
            if !folders.is_empty() {
                self.add_folders(folders);
            }
            self.open_files(files);
        }
    }
}

/// The window has no system frame, so its edges are ours to handle.
fn resize_edges(ui: &Ui, rect: Rect) {
    if ui.input(|i| {
        i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
    }) {
        return;
    }
    const EDGE: f32 = 5.0;
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
    let (west, east) = (at.x < rect.left() + EDGE, at.x > rect.right() - EDGE);
    let (north, south) = (at.y < rect.top() + EDGE, at.y > rect.bottom() - EDGE);
    let (direction, cursor) = match (north, south, west, east) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest),
        (true, _, _, true) => (ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast),
        (_, true, true, _) => (ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast),
        (true, ..) => (ResizeDirection::North, CursorIcon::ResizeNorth),
        (_, true, ..) => (ResizeDirection::South, CursorIcon::ResizeSouth),
        (_, _, true, _) => (ResizeDirection::West, CursorIcon::ResizeWest),
        (_, _, _, true) => (ResizeDirection::East, CursorIcon::ResizeEast),
        _ => return,
    };
    ui.ctx().set_cursor_icon(cursor);
    if ui.input(|i| i.pointer.primary_pressed()) {
        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
