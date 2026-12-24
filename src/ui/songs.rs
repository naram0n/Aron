//! The song list and everything that can be done with songs in it.

use std::rc::Rc;

use eframe::egui::{
    self, Align, Align2, Color32, Key, Modifiers, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo,
    pos2, vec2,
};

use super::{covers, icons, theme::*, widgets::*};
use crate::{
    app::{Action, App, Dialog, Page},
    library,
    model::*,
    system,
    tags::CoverEdit,
};

pub const ROW: f32 = 54.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Library,
    Playlist(u32),
    Queue,
    Album,
}

pub const SONG_SORTS: [(Sort, &str); 16] = [
    (Sort::AToZ, "A to Z"),
    (Sort::ZToA, "Z to A"),
    (Sort::NewestAdded, "Newest first"),
    (Sort::OldestAdded, "Oldest first"),
    (Sort::MostListened, "Most played"),
    (Sort::LeastListened, "Least played"),
    (Sort::MostListenedMonth, "Most played this month"),
    (Sort::LeastListenedMonth, "Least played this month"),
    (Sort::ArtistAToZ, "Artist, A to Z"),
    (Sort::ArtistZToA, "Artist, Z to A"),
    (Sort::ArtistAlbum, "Artist, then album"),
    (Sort::AlbumAToZ, "Album, A to Z"),
    (Sort::AlbumZToA, "Album, Z to A"),
    (Sort::TrackUp, "Track number, up"),
    (Sort::TrackDown, "Track number, down"),
    (Sort::Custom, "Playlist order"),
];
pub const FILTERS: [(Filter, &str); 3] = [
    (Filter::All, "All songs"),
    (Filter::Blacklisted, "Blacklisted"),
    (Filter::Whitelisted, "Not blacklisted"),
];

impl App {
    /// A song's cover, or the default picture.
    pub fn cover(&mut self, ui: &Ui, rect: Rect, cover: u64, radius: f32, tint: Color32) {
        let key = if rect.width() * ui.pixels_per_point() > 110.0 {
            covers::Key::Large(cover)
        } else {
            covers::Key::Small(cover)
        };
        match self.textures.get(key) {
            Some(texture) => picture(ui, rect, radius, texture.id(), tint),
            None => {
                let default = super::defaults(ui.ctx()).song.id();
                picture(
                    ui,
                    rect,
                    radius,
                    default,
                    tint.gamma_multiply(if cover == 0 { 1.0 } else { 0.4 }),
                );
            }
        }
    }

    /// Only the rows that are visible get drawn, so the length of the list doesn't matter.
    pub fn song_list(
        &mut self,
        ui: &mut Ui,
        ids: &Rc<Vec<SongId>>,
        kind: Kind,
        header: impl FnOnce(&mut App, &mut Ui),
    ) {
        self.list_keys(ui, ids);
        let area = ScrollArea::vertical()
            .id_salt(("songs", self.page().clone()))
            .auto_shrink(false)
            .wheel_scroll_multiplier(vec2(1.0, 1.5))
            .scroll_source(egui::containers::scroll_area::ScrollSource {
                drag: egui::containers::scroll_area::DragScroll::Never,
                ..Default::default()
            });
        area.show(ui, |ui| {
            header(self, ui);
            let size = vec2(ui.available_width(), ids.len() as f32 * ROW + 8.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let clip = ui.clip_rect();
            let row_rect = |i: usize| {
                let top = rect.top() + i as f32 * ROW;
                Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width() - 8.0, ROW - 3.0))
            };
            if kind == Kind::Queue
                && std::mem::take(&mut self.view.scroll_to_current)
                && !ids.is_empty()
            {
                ui.scroll_to_rect(row_rect(self.queue.at), Some(Align::Center));
            }
            let first = ((clip.top() - rect.top()) / ROW).floor().max(0.0) as usize;
            let last =
                (((clip.bottom() - rect.top()) / ROW).ceil().max(0.0) as usize).min(ids.len());
            for i in first..last {
                self.song_row(ui, row_rect(i), ids, i, kind);
            }
            if kind == Kind::Queue {
                self.queue_drag(ui, rect, ids.len());
            }
        });
    }

    fn list_keys(&mut self, ui: &Ui, ids: &[SongId]) {
        if ui.ctx().text_edit_focused() || self.dialog.is_some() {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            self.view.selected = ids.iter().copied().collect();
            self.view.selecting = !ids.is_empty();
        }
        if (self.view.selecting || !self.view.selected.is_empty())
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.view.selected.clear();
            self.view.selecting = false;
        }
    }

    fn song_row(&mut self, ui: &mut Ui, rect: Rect, ids: &Rc<Vec<SongId>>, i: usize, kind: Kind) {
        let id = ids[i];
        let Some(song) = self.lib.song(id).cloned() else { return };
        let row_id = ui.scope_id().with(("row", i, id));
        let sense = if kind == Kind::Queue { Sense::click_and_drag() } else { Sense::click() };
        let r = ui.interact(rect, row_id, sense);
        r.widget_info(|| {
            let name = format!("{} by {}", song.title, song.artist_line());
            WidgetInfo::selected(Role::ListBoxOption, true, self.view.selected.contains(&id), name)
        });
        let colors = c(ui);
        let current = if kind == Kind::Queue { self.queue.at == i } else { self.now == Some(id) };
        let selected = self.view.selected.contains(&id);
        let bright = current || selected;
        let fill = if bright {
            colors.bg3
        } else if r.hovered() || self.view.dragging == Some(i) {
            colors.hover
        } else if i.is_multiple_of(2) {
            colors.bg2.gamma_multiply(0.55)
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 9.0, fill);
        if r.has_focus() {
            let stroke = (2.0, colors.accent);
            ui.painter().rect_stroke(rect, 9.0, stroke, egui::StrokeKind::Inside);
        }
        let blocked = self.lib.blocked.contains(&id);
        let fade = if blocked { 0.45 } else { 1.0 };
        let main = if bright { colors.on_bg3 } else { colors.text }.gamma_multiply(fade);
        let soft = if bright { colors.on_bg3.gamma_multiply(0.75) } else { colors.dim }
            .gamma_multiply(fade);

        let selecting = self.view.selecting;
        let mut inner = rect.shrink2(vec2(10.0, 6.0));
        if selecting {
            let center = pos2(inner.left() + 10.0, inner.center().y);
            let mark = Rect::from_center_size(center, vec2(18.0, 18.0));
            if selected {
                ui.painter().rect_filled(mark, 4.0, main);
                let (at, font) = (mark.center(), icon(16.0));
                ui.painter().text(at, Align2::CENTER_CENTER, icons::CHECK, font, fill);
            } else {
                ui.painter().rect_stroke(mark, 4.0, (2.0, soft), egui::StrokeKind::Inside);
            }
            inner.min.x += 32.0;
        }
        if kind == Kind::Queue {
            let handle = Rect::from_min_size(inner.min, vec2(18.0, inner.height()));
            ui.painter().text(
                handle.center(),
                Align2::CENTER_CENTER,
                icons::DRAG_INDICATOR,
                icon(18.0),
                soft,
            );
            inner.min.x += 24.0;
        }
        if kind == Kind::Album && self.settings.track_numbers {
            let number = Rect::from_min_size(inner.min, vec2(26.0, inner.height()));
            let label = if song.track > 0 { song.track.to_string() } else { "–".into() };
            text(ui, number, Align2::CENTER_CENTER, &label, regular(13.0), soft);
            inner.min.x += 32.0;
        }
        let album = if inner.width() > 640.0 && kind != Kind::Album { -20.0 } else { 0.01 };
        let year = if inner.width() > 520.0 { 44.0 } else { 0.01 };
        let [art, title_at, artist_at, album_at, year_at, time_at] =
            columns(inner, [39.0, -36.0, -26.0, album, year, 58.0], 12.0);

        // Cover with the play button on top.
        let art = Rect::from_center_size(art.center(), vec2(39.0, 39.0));
        self.cover(ui, art, song.cover, 6.0, Color32::WHITE.gamma_multiply(fade));
        let play = ui.interact(art, row_id.with("play"), Sense::click());
        let playing = current && self.playing;
        let name = match (selecting, playing) {
            (true, _) => "Select",
            (_, true) => "Pause",
            _ => "Play",
        };
        play.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, format!("{name} {}", song.title))
        });
        if !selecting && (r.hovered() || play.hovered() || play.has_focus() || current) {
            ui.painter().rect_filled(art, 6.0, Color32::from_black_alpha(130));
            let glyph = if playing { icons::PAUSE } else { icons::PLAY_ARROW };
            ui.painter().text(
                art.center(),
                Align2::CENTER_CENTER,
                glyph,
                icon(26.0),
                Color32::WHITE,
            );
        }

        let mut toggle = false;
        text(ui, title_at, Align2::LEFT_CENTER, &song.title, medium(14.0), main);
        if song.artists.is_empty() {
            text(ui, artist_at, Align2::LEFT_CENTER, "Unknown Artist", regular(13.0), soft);
        } else if let Some(name) =
            names(ui, artist_at, row_id.with("artist"), &song.artists, &regular(13.0), soft)
        {
            if selecting {
                toggle = true;
            } else {
                self.go(Page::Artist(name));
            }
        }
        if album < 0.0 && !song.album.is_empty() {
            let (clicked, _) =
                link(ui, album_at, row_id.with("album"), &song.album, regular(13.0), soft);
            if clicked && selecting {
                toggle = true;
            } else if clicked {
                self.go(Page::Album(song.album.clone()));
            }
        }
        if year > 1.0 && song.year > 0 {
            text(ui, year_at, Align2::CENTER_CENTER, &song.year.to_string(), regular(13.0), soft);
        }
        let time = format_time(f64::from(song.duration));
        text(ui, time_at, Align2::RIGHT_CENTER, &time, regular(13.0), soft);
        if blocked {
            let at = art.right_bottom() - vec2(6.0, 6.0);
            ui.painter().text(at, Align2::CENTER_CENTER, icons::BLOCK, icon(16.0), colors.red);
        }

        let enter = r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let shift = ui.input(|i| i.modifiers.shift);
        toggle |= selecting && (play.clicked() || enter || (r.clicked() && !shift));
        if toggle {
            if !self.view.selected.remove(&id) {
                self.view.selected.insert(id);
            }
            self.view.anchor = i;
        } else if !selecting && (play.clicked() || r.double_clicked() || enter) {
            if current && play.clicked() {
                self.toggle_play();
            } else if kind == Kind::Queue {
                self.play_at(i);
            } else {
                self.play_list(ids, Some(id), false);
            }
            self.view.selected.clear();
        } else if r.clicked() {
            let keys = ui.input(|i| i.modifiers);
            if keys.shift {
                let (from, to) =
                    (self.view.anchor.min(i), self.view.anchor.max(i).min(ids.len() - 1));
                self.view.selected.extend(&ids[from..=to]);
            } else if keys.command {
                if !self.view.selected.remove(&id) {
                    self.view.selected.insert(id);
                }
                self.view.anchor = i;
            } else {
                self.view.selected.clear();
                self.view.anchor = i;
            }
        }
        let menu = |ui: &mut Ui| {
            // The whole selection when the click was on a part of it, in list order.
            let targets: Vec<SongId> = if self.view.selected.contains(&id) {
                ids.iter().copied().filter(|x| self.view.selected.contains(x)).collect()
            } else {
                vec![id]
            };
            self.song_menu(ui, &targets, kind, Some(i));
        };
        r.context_menu(menu);
        if kind == Kind::Queue && r.drag_started() {
            self.view.dragging = Some(i);
        }
    }

    fn queue_drag(&mut self, ui: &mut Ui, list: Rect, len: usize) {
        let Some(from) = self.view.dragging else { return };
        let Some(at) = ui.input(|i| i.pointer.interact_pos()) else { return };
        let to = (((at.y - list.top()) / ROW).max(0.0) as usize).min(len.saturating_sub(1));
        let clip = ui.clip_rect();
        let y = list.top() + (if to > from { to + 1 } else { to }) as f32 * ROW - 1.5;
        ui.painter().hline(list.x_range(), y, (3.0, c(ui).accent));
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        // Scrolls on near the edges.
        let push = if at.y < clip.top() + 50.0 {
            clip.top() + 50.0 - at.y
        } else if at.y > clip.bottom() - 50.0 {
            clip.bottom() - 50.0 - at.y
        } else {
            0.0
        };
        if push != 0.0 {
            ui.scroll_with_delta(vec2(0.0, push * 0.25));
            ui.ctx().request_repaint();
        }
        if ui.input(|i| i.pointer.any_released()) {
            self.view.dragging = None;
            self.queue.move_song(from, to);
            self.queue_changed();
        }
    }

    pub fn song_menu(&mut self, ui: &mut Ui, ids: &[SongId], kind: Kind, row: Option<usize>) {
        let one = if let [one] = ids { self.lib.song(*one).cloned() } else { None };
        ui.set_min_width(210.0);
        if ids.len() > 1 {
            dim(ui, format!("{} selected", count(ids.len(), "song")));
        }
        if item(ui, icons::PLAY_ARROW, "Play") {
            if let (Kind::Queue, Some(row), 1) = (kind, row, ids.len()) {
                self.play_at(row);
            } else {
                self.play_list(ids, (ids.len() == 1).then(|| ids[0]), false);
            }
        }
        if item(ui, icons::SKIP_NEXT, "Play next") {
            self.play_next(ids);
        }
        if item(ui, icons::QUEUE_MUSIC, "Add to queue") {
            self.add_to_queue(ids);
        }
        self.playlist_submenu(ui, ids);
        match kind {
            Kind::Playlist(playlist) if playlist != UNORGANIZED => {
                if item(ui, icons::REMOVE, "Remove from this playlist") {
                    self.change_playlist(playlist, |p| p.songs.retain(|id| !ids.contains(id)));
                    self.view.selected.clear();
                }
            }
            Kind::Queue if item(ui, icons::REMOVE, "Remove from the queue") => {
                match (row, ids.len()) {
                    (Some(row), 1) => self.queue.remove_at(row),
                    _ => self.queue.retain(|id| !ids.contains(&id)),
                }
                self.queue_changed();
                self.view.selected.clear();
            }
            _ => {}
        }
        ui.separator();
        if let Some(song) = &one {
            if !song.album.is_empty() && item(ui, icons::ALBUM, "Go to album") {
                self.go(Page::Album(song.album.clone()));
            }
            if item(ui, icons::INFO, "Song details") {
                self.go(Page::SongInfo(song.id));
            }
            if item(ui, icons::EDIT, "Edit tags") {
                self.open_editor(song.id);
            }
            if item(ui, icons::FOLDER_OPEN, "Show in File Explorer") {
                system::show_in_explorer(&song.path);
            }
        }
        if ids.iter().any(|id| *id >= EXTERNAL) {
            return;
        }
        if item(ui, icons::REFRESH, "Read the file again") {
            self.edit_tags(ids, CoverEdit::Keep, |_| {});
        }
        ui.separator();
        if ids.iter().all(|id| self.settings.blocked_songs.contains(id)) {
            if item(ui, icons::VISIBILITY, "Remove from blacklist") {
                self.set_blocked(ids, false);
            }
        } else if item(ui, icons::BLOCK, "Blacklist") {
            self.ask(Action::Blacklist(ids.to_vec()));
        }
        if item(ui, icons::DELETE, "Delete from computer") {
            self.ask(Action::DeleteFiles(ids.to_vec()));
        }
    }

    pub fn playlist_submenu(&mut self, ui: &mut Ui, ids: &[SongId]) {
        use egui::containers::menu::{MenuButton, MenuConfig, SubMenuButton, is_in_menu};
        let label = format!("{}   Add to playlist", icons::PLAYLIST_ADD);
        // A click in the search box mustn't close the menu; the entries close it themselves.
        let config =
            MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let content = |ui: &mut Ui| {
            ui.set_min_width(250.0);
            if item(ui, icons::ADD, "New playlist") {
                self.dialog = Some(Dialog::NewPlaylist {
                    name: String::new(),
                    songs: ids.to_vec(),
                    cover: None,
                });
            }
            let pass = ui.ctx().cumulative_pass_nr();
            let (query, shown) = &mut self.view.menu_filter;
            let opened = *shown + 1 < pass;
            // A menu is first drawn unseen to measure it, where nothing can get the keyboard.
            if !ui.is_sizing_pass() {
                *shown = pass;
            }
            if opened {
                query.clear();
            }
            let r = filter_box(ui, query, "Search playlists", 200.0);
            // Hovering opens the menu; a click on its name then takes the keyboard away again.
            if opened || ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            let query = query.clone();
            let lists: Vec<(u32, String)> = self
                .lib
                .playlists
                .values()
                .filter(|p| p.id != UNORGANIZED && library::matches(&p.name, &query))
                .map(|p| (p.id, p.name.clone()))
                .collect();
            if lists.is_empty() && !query.is_empty() {
                dim(ui, "No playlists match");
            }
            ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                for (id, name) in lists {
                    if item(ui, icons::QUEUE_MUSIC, &name) {
                        self.add_to_playlist(id, ids);
                        // The songs just left this page, so they can't stay selected.
                        if *self.page() == Page::Playlist(UNORGANIZED) {
                            self.view.selected.clear();
                        }
                    }
                }
            });
        };
        if is_in_menu(ui) {
            SubMenuButton::new(label).config(config).ui(ui, content);
        } else {
            MenuButton::new(label).config(config).ui(ui, content);
        }
    }

    /// "Play all", "Shuffle and play" and "Add to queue".
    pub fn play_buttons(&mut self, ui: &mut Ui, ids: &[SongId]) {
        ui.add_enabled_ui(!ids.is_empty(), |ui| {
            if main_button(ui, icons::PLAY_ARROW, "Play all").clicked() {
                self.play_list(ids, None, false);
            }
            if button(ui, icons::SHUFFLE, "Shuffle and play").clicked() {
                self.play_list(ids, None, true);
            }
        });
    }

    /// "Select" puts a check box next to every song, to do something with several of them.
    pub fn select_buttons(&mut self, ui: &mut Ui, ids: &[SongId]) {
        if ids.is_empty() {
            return;
        }
        let chosen: Vec<SongId> =
            ids.iter().copied().filter(|id| self.view.selected.contains(id)).collect();
        if !self.view.selecting && chosen.is_empty() {
            if button(ui, icons::CHECK_CIRCLE, "Select").clicked() {
                self.view.selecting = true;
            }
            return;
        }
        if button(ui, icons::CLOSE, "Unselect all").clicked() {
            self.view.selected.clear();
            self.view.selecting = false;
        }
        if chosen.len() < ids.len() && button(ui, icons::CHECK, "Select all").clicked() {
            self.view.selected = ids.iter().copied().collect();
            self.view.selecting = true;
        }
        if !chosen.is_empty() {
            self.playlist_submenu(ui, &chosen);
        }
        dim(ui, format!("{} selected", count(chosen.len(), "song")));
    }

    /// Menu for a whole album, artist, playlist or folder.
    pub fn group_menu(&mut self, ui: &mut Ui, ids: &[SongId]) {
        ui.set_min_width(210.0);
        if item(ui, icons::PLAY_ARROW, "Play all") {
            self.play_list(ids, None, false);
        }
        if item(ui, icons::SHUFFLE, "Shuffle and play") {
            self.play_list(ids, None, true);
        }
        if item(ui, icons::SKIP_NEXT, "Play next") {
            self.play_next(ids);
        }
        if item(ui, icons::QUEUE_MUSIC, "Add to queue") {
            self.add_to_queue(ids);
        }
        self.playlist_submenu(ui, ids);
    }

    pub fn song_ids(
        &mut self,
        key: impl std::hash::Hash,
        sort: Sort,
        make: impl FnOnce(&App) -> Vec<SongId>,
    ) -> Rc<Vec<SongId>> {
        let mut memo = std::mem::take(&mut self.view.list);
        let list = memo.get((self.lib.version, sort, key), || {
            let mut ids = make(self);
            self.lib.sort(&mut ids, sort);
            ids
        });
        self.view.list = memo;
        list
    }
}
