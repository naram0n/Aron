//! The pages in the sidebar, plus playlists, folders and the queue.

use std::{path::Path, rc::Rc};

use eframe::egui::{
    self, Align2, Color32, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2,
};

use super::{
    covers, icons,
    songs::{FILTERS, Kind, SONG_SORTS},
    theme::*,
    widgets::*,
};
use crate::{
    app::{Action, App, Dialog, Page, PictureFor},
    library::{self, Folder},
    model::*,
    system,
};

const NAME_SORTS: [(Sort, &str); 4] = [
    (Sort::AToZ, "A to Z"),
    (Sort::ZToA, "Z to A"),
    (Sort::MostSongs, "Most songs"),
    (Sort::FewestSongs, "Fewest songs"),
];

/// Cards that fill the width; only visible ones are drawn.
fn grid(
    ui: &mut Ui,
    page: impl std::hash::Hash + std::fmt::Debug,
    n: usize,
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    ScrollArea::vertical().id_salt(("grid", page)).auto_shrink(false).show(ui, |ui| {
        let (width, gap, least) = (ui.available_width() - 8.0, 14.0, 158.0);
        let across = (((width + gap) / (least + gap)) as usize).max(1);
        let card = vec2((width + gap) / across as f32 - gap, 0.0);
        let card = vec2(card.x, card.x + 58.0);
        let rows = n.div_ceil(across);
        let size = vec2(width, rows as f32 * (card.y + gap));
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let clip = ui.clip_rect();
        let first = ((clip.top() - rect.top()) / (card.y + gap)).floor().max(0.0) as usize;
        let last =
            (((clip.bottom() - rect.top()) / (card.y + gap)).ceil().max(0.0) as usize).min(rows);
        for row in first..last {
            for column in 0..across {
                let i = row * across + column;
                if i < n {
                    let at = rect.min + vec2(column as f32, row as f32) * (card + vec2(gap, gap));
                    draw(ui, i, Rect::from_min_size(at, card));
                }
            }
        }
    });
}

impl App {
    /// Title on the left, controls on the right.
    pub fn head(
        &mut self,
        ui: &mut Ui,
        name: &str,
        about: &str,
        controls: impl FnOnce(&mut App, &mut Ui),
    ) {
        ui.horizontal_wrapped(|ui| {
            title(ui, name);
            dim(ui, about);
        });
        ui.horizontal_wrapped(|ui| controls(self, ui));
        ui.add_space(6.0);
    }

    fn card(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        name: &str,
        about: &str,
    ) -> (egui::Response, Rect, bool) {
        let r = ui.interact(rect, ui.scope_id().with(("card", name)), Sense::click());
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let colors = c(ui);
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(rect, 12.0, colors.bg2);
        }
        let art = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width())).shrink(9.0);
        let line = |y: f32| {
            Rect::from_min_size(
                pos2(rect.left() + 9.0, art.bottom() + y),
                vec2(rect.width() - 18.0, 22.0),
            )
        };
        text(ui, line(6.0), Align2::CENTER_CENTER, name, medium(14.0), colors.text);
        text(ui, line(26.0), Align2::CENTER_CENTER, about, regular(12.5), colors.dim);
        let at = Rect::from_center_size(art.right_bottom() - vec2(24.0, 24.0), vec2(38.0, 38.0));
        let over = ui.rect_contains_pointer(rect);
        (
            r,
            art,
            over && ui.interact(at, ui.scope_id().with(("play", name)), Sense::click()).clicked(),
        )
    }

    fn card_play_button(ui: &Ui, rect: Rect, art: Rect) {
        if ui.rect_contains_pointer(rect) {
            let at = art.right_bottom() - vec2(24.0, 24.0);
            ui.painter().circle_filled(at, 19.0, c(ui).accent);
            let color = c(ui).on_accent;
            ui.painter().text(at, Align2::CENTER_CENTER, icons::PLAY_ARROW, icon(26.0), color);
        }
    }

    pub fn album_card(&mut self, ui: &mut Ui, rect: Rect, name: &str) {
        let Some(album) = self.lib.album(name).cloned() else { return };
        let about = if album.artists.is_empty() {
            "Unknown Artist".into()
        } else {
            album.artists.join(", ")
        };
        let (r, art, play) = self.card(ui, rect, name, &about);
        self.cover(ui, art, album.cover, 10.0, Color32::WHITE);
        Self::card_play_button(ui, rect, art);
        r.context_menu(|ui| {
            let ids = self.album_songs(name);
            self.group_menu(ui, &ids);
        });
        if play {
            let ids = self.album_songs(name);
            self.play_list(&ids, None, false);
        } else if r.clicked() {
            self.go(Page::Album(name.into()));
        }
    }

    pub fn album_songs(&self, name: &str) -> Vec<SongId> {
        let mut ids = self.lib.album(name).map_or(Vec::new(), |a| a.songs.clone());
        self.lib.sort(&mut ids, self.settings.album_song_sort);
        ids
    }

    pub fn artist_picture(&mut self, ui: &Ui, art: Rect, name: &str) {
        let radius = art.width() / 2.0;
        let own = self.artist_art.get(name).copied().unwrap_or(0);
        let cover = if own != 0 { own } else { self.lib.artist(name).map_or(0, |a| a.cover) };
        if cover == 0 {
            let default = super::defaults(ui.ctx()).artist.id();
            picture(ui, art, radius, default, Color32::WHITE);
        } else {
            self.cover(ui, art, cover, radius, Color32::WHITE);
        }
    }

    pub fn artist_card(&mut self, ui: &mut Ui, rect: Rect, name: &str) {
        let Some(ids) = self.lib.artist(name).map(|a| a.songs.clone()) else { return };
        let (r, art, play) = self.card(ui, rect, name, &count(ids.len(), "song"));
        self.artist_picture(ui, art, name);
        Self::card_play_button(ui, rect, art);
        r.context_menu(|ui| self.group_menu(ui, &ids));
        if play {
            self.play_list(&ids, None, false);
        } else if r.clicked() {
            self.go(Page::Artist(name.into()));
        }
    }

    pub fn playlist_picture(&mut self, ui: &Ui, art: Rect, id: u32) {
        let Some(playlist) = self.lib.playlists.get(&id) else { return };
        if playlist.cover != 0 {
            return self.cover(ui, art, playlist.cover, 10.0, Color32::WHITE);
        }
        let mut covers: Vec<u64> = Vec::new();
        if self.settings.playlist_collage && !playlist.songs.is_empty() {
            // The same seed picks the same songs until the next start.
            let mut random =
                fastrand::Rng::with_seed(super::defaults(ui.ctx()).seed ^ u64::from(id));
            let n = playlist.songs.len();
            for i in 0..n.min(24) {
                let at = if self.settings.shuffle_collage { random.usize(..n) } else { i };
                let cover = self.lib.song(playlist.songs[at]).map_or(0, |s| s.cover);
                if cover != 0 && !covers.contains(&cover) && covers.len() < 4 {
                    covers.push(cover);
                }
            }
        }
        match covers.as_slice() {
            [] => picture(ui, art, 10.0, super::defaults(ui.ctx()).playlist.id(), Color32::WHITE),
            [a, b, c, d] => {
                let half = art.size() / 2.0;
                for (i, cover) in [a, b, c, d].into_iter().enumerate() {
                    let at = art.min + vec2((i % 2) as f32, (i / 2) as f32) * half;
                    self.cover(ui, Rect::from_min_size(at, half), *cover, 0.0, Color32::WHITE);
                }
            }
            [one, ..] => self.cover(ui, art, *one, 10.0, Color32::WHITE),
        }
    }

    fn playlist_card(&mut self, ui: &mut Ui, rect: Rect, id: u32) {
        let Some(playlist) = self.lib.playlists.get(&id).cloned() else { return };
        // Two playlists can have the same name.
        ui.push_id(id, |ui| {
            let (r, art, play) =
                self.card(ui, rect, &playlist.name, &count(playlist.songs.len(), "song"));
            self.playlist_picture(ui, art, id);
            Self::card_play_button(ui, rect, art);
            r.context_menu(|ui| self.playlist_menu(ui, id));
            if play {
                self.play_list(&playlist.songs, None, false);
            } else if r.clicked() {
                self.go(Page::Playlist(id));
            }
        });
    }

    fn playlist_menu(&mut self, ui: &mut Ui, id: u32) {
        let Some(playlist) = self.lib.playlists.get(&id).cloned() else { return };
        self.group_menu(ui, &playlist.songs);
        ui.separator();
        if item(ui, icons::UPLOAD, "Export as .m3u8") {
            self.export_playlist(id);
        }
        if id == UNORGANIZED {
            return;
        }
        if item(ui, icons::EDIT, "Rename") {
            self.dialog = Some(Dialog::Rename { id, name: playlist.name.clone() });
        }
        if item(ui, icons::IMAGE, "Choose a picture") {
            self.pick_picture(PictureFor::Playlist(id));
        }
        if playlist.cover != 0 && item(ui, icons::UNDO, "Remove the picture") {
            self.change_playlist(id, |p| p.cover = 0);
        }
        if item(ui, icons::DELETE, "Delete playlist") {
            self.ask(Action::DeletePlaylists(vec![id]));
        }
    }

    // ------------------------------------------------------------ pages

    pub fn songs_page(&mut self, ui: &mut Ui) {
        if self.lib.songs.is_empty() {
            return self.welcome(ui);
        }
        let (sort, filter) = (self.settings.song_sort, self.settings.song_filter);
        let ids = self.song_ids(("songs", filter), sort, |app| {
            app.lib.songs.keys().copied().filter(|id| app.lib.is_shown(*id, filter)).collect()
        });
        self.head(ui, "Songs", &count(ids.len(), "song"), |app, ui| {
            app.play_buttons(ui, &ids);
            choice(ui, "Sort songs", &mut app.settings.song_sort, &SONG_SORTS[..13]);
            choice(ui, "Filter songs", &mut app.settings.song_filter, &FILTERS);
            if button(ui, icons::CREATE_NEW_FOLDER, "Add folder").clicked() {
                app.pick_folders();
            }
            app.select_buttons(ui, &ids);
        });
        if ids.is_empty() {
            return empty(ui, icons::FILTER_ALT, "No songs match this filter", "");
        }
        self.song_list(ui, &ids, Kind::Library, |_, _| {});
    }

    fn welcome(&mut self, ui: &mut Ui) {
        if self.scan.running {
            return empty(
                ui,
                icons::SYNC,
                "Reading your music…",
                "This takes a moment the first time.",
            );
        }
        empty(
            ui,
            icons::FOLDER_OPEN,
            "There's no music here yet",
            "Add the folder your songs are in.",
        );
        ui.vertical_centered(|ui| {
            if main_button(ui, icons::CREATE_NEW_FOLDER, "Add folder").clicked() {
                self.pick_folders();
            }
            if let Some(nora) = super::settings::nora_folder()
                && button(ui, icons::DOWNLOAD, "Bring over my Nora library").clicked()
            {
                self.import_from(nora);
            }
        });
    }

    pub fn playlists_page(&mut self, ui: &mut Ui) {
        let mut memo = std::mem::take(&mut self.view.playlists);
        let sort = self.settings.playlist_sort;
        let query = self.view.filter.trim();
        let ids = memo.get((self.lib.version, sort, query), || {
            let lists = self.lib.playlists.values();
            let mut lists: Vec<&Playlist> =
                lists.filter(|p| library::matches(&p.name, query)).collect();
            lists.sort_by(|a, b| {
                library::title_order(&library::fold(&a.name), &library::fold(&b.name))
            });
            match sort {
                Sort::ZToA => lists.reverse(),
                Sort::MostSongs => lists.sort_by_key(|p| std::cmp::Reverse(p.songs.len())),
                Sort::FewestSongs => lists.sort_by_key(|p| p.songs.len()),
                _ => {}
            }
            lists.iter().map(|p| p.id).collect()
        });
        self.view.playlists = memo;
        self.head(ui, "Playlists", &count(ids.len(), "playlist"), |app, ui| {
            if main_button(ui, icons::ADD, "New playlist").clicked() {
                app.dialog =
                    Some(Dialog::NewPlaylist { name: String::new(), songs: vec![], cover: None });
            }
            if button(ui, icons::DOWNLOAD, "Import .m3u8").clicked() {
                app.pick_playlist_file();
            }
            choice(ui, "Sort playlists", &mut app.settings.playlist_sort, &NAME_SORTS);
            filter_box(ui, &mut app.view.filter, "Search playlists", 220.0);
        });
        if ids.is_empty() {
            return empty(ui, icons::SEARCH, "No playlists match", "");
        }
        grid(ui, "playlists", ids.len(), |ui, i, rect| self.playlist_card(ui, rect, ids[i]));
    }

    pub fn playlist_page(&mut self, ui: &mut Ui, id: u32) {
        let Some(playlist) = self.lib.playlists.get(&id).cloned() else {
            return empty(ui, icons::QUEUE_MUSIC, "This playlist no longer exists", "");
        };
        let sort = self.settings.playlist_song_sort;
        let query = self.view.filter.trim().to_owned();
        let ids = self.song_ids(("playlist", id, &query), sort, |app| {
            let mut ids = playlist.songs.clone();
            if !query.is_empty() {
                app.lib.filter(&mut ids, &query);
            }
            ids
        });
        // Not from the found songs, or it would change with every letter.
        let blur = playlist
            .cover
            .max(playlist.songs.first().and_then(|i| self.lib.song(*i)).map_or(0, |s| s.cover));
        self.backdrop(ui, blur);
        let list = ids.clone();
        self.song_list(ui, &list, Kind::Playlist(id), |app, ui| {
            let mut about =
                format!("{} · {}", count(ids.len(), "song"), format_long(app.lib.seconds(&ids)));
            if id != UNORGANIZED {
                about += &format!(" · created {}", format_date(playlist.created));
            }
            app.big_header(
                ui,
                "Playlist",
                &playlist.name,
                &[about],
                &ids,
                |app, ui, art| {
                    app.playlist_picture(ui, art, id);
                },
                |app, ui| {
                    choice(ui, "Sort songs", &mut app.settings.playlist_song_sort, &SONG_SORTS);
                    ui.menu_button(egui::RichText::new(icons::MORE_HORIZ).font(icon(20.0)), |ui| {
                        app.playlist_menu(ui, id);
                    });
                    app.select_buttons(ui, &ids);
                },
            );
            if !playlist.songs.is_empty() {
                filter_box(ui, &mut app.view.filter, "Search this playlist", 320.0);
                ui.add_space(8.0);
                if ids.is_empty() {
                    empty(ui, icons::SEARCH, "No songs match", "");
                }
            } else {
                empty(
                    ui,
                    icons::PLAYLIST_ADD,
                    "This playlist is empty",
                    if id == UNORGANIZED {
                        "Songs that aren't in any other playlist show up here."
                    } else {
                        "Right-click a song to add it."
                    },
                );
            }
        });
    }

    /// The top of the album, artist and playlist pages.
    pub fn big_header(
        &mut self,
        ui: &mut Ui,
        what: &str,
        name: &str,
        about: &[String],
        ids: &[SongId],
        art: impl FnOnce(&mut App, &Ui, Rect),
        more: impl FnOnce(&mut App, &mut Ui),
    ) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let side = if ui.available_width() > 620.0 { 190.0 } else { 120.0 };
            let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
            art(self, ui, rect);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                dim(ui, what);
                let title = egui::RichText::new(name).font(semibold(28.0)).color(c(ui).accent);
                ui.add(egui::Label::new(title).wrap().selectable(true));
                for line in about {
                    dim(ui, line);
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    self.play_buttons(ui, ids);
                    more(self, ui);
                });
            });
        });
        ui.add_space(12.0);
    }

    /// A soft picture behind the top of a page.
    pub fn backdrop(&mut self, ui: &Ui, cover: u64) {
        if !self.settings.background_art {
            return;
        }
        if let Some(texture) = self.textures.get(covers::Key::Blur(cover)) {
            let mut rect = ui.clip_rect();
            rect.max.y = rect.top() + 340.0;
            let top =
                Color32::WHITE.gamma_multiply(if ui.visuals().dark_mode { 0.32 } else { 0.45 });
            let mut mesh = egui::Mesh::with_texture(texture.id());
            for (at, uv, tint) in [
                (rect.left_top(), pos2(0.0, 0.2), top),
                (rect.right_top(), pos2(1.0, 0.2), top),
                (rect.right_bottom(), pos2(1.0, 0.8), Color32::TRANSPARENT),
                (rect.left_bottom(), pos2(0.0, 0.8), Color32::TRANSPARENT),
            ] {
                mesh.vertices.push(egui::epaint::Vertex { pos: at, uv, color: tint });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            ui.painter().add(mesh);
        }
    }

    fn sorted_names(
        &mut self,
        what: &str,
        sort: Sort,
        make: impl FnOnce(&App) -> Vec<(String, usize)>,
    ) -> Rc<Vec<String>> {
        let mut memo = std::mem::take(&mut self.view.names);
        let names = memo.get((self.lib.version, sort, what), || {
            let mut all: Vec<_> =
                make(self).into_iter().map(|(n, songs)| (library::fold(&n), n, songs)).collect();
            all.sort_by(|a, b| library::title_order(&a.0, &b.0));
            match sort {
                Sort::ZToA => all.reverse(),
                Sort::MostSongs => all.sort_by_key(|x| std::cmp::Reverse(x.2)),
                Sort::FewestSongs => all.sort_by_key(|x| x.2),
                _ => {}
            }
            all.into_iter().map(|x| x.1).collect()
        });
        self.view.names = memo;
        names
    }

    pub fn artists_page(&mut self, ui: &mut Ui) {
        let list = self.sorted_names("artists", self.settings.artist_sort, |app| {
            let artists = app.lib.artists.iter().filter(|a| !a.songs.is_empty());
            artists.map(|a| (a.name.clone(), a.songs.len())).collect()
        });
        self.head(ui, "Artists", &count(list.len(), "artist"), |app, ui| {
            choice(ui, "Sort artists", &mut app.settings.artist_sort, &NAME_SORTS);
        });
        if list.is_empty() {
            return empty(ui, icons::ARTIST, "No artists yet", "They appear when you add music.");
        }
        grid(ui, "artists", list.len(), |ui, i, rect| self.artist_card(ui, rect, &list[i]));
    }

    pub fn albums_page(&mut self, ui: &mut Ui) {
        let list = self.sorted_names("albums", self.settings.album_sort, |app| {
            app.lib.albums.iter().map(|a| (a.title.clone(), a.songs.len())).collect()
        });
        self.head(ui, "Albums", &count(list.len(), "album"), |app, ui| {
            choice(ui, "Sort albums", &mut app.settings.album_sort, &NAME_SORTS);
        });
        if list.is_empty() {
            return empty(ui, icons::ALBUM, "No albums yet", "They appear when you add music.");
        }
        grid(ui, "albums", list.len(), |ui, i, rect| self.album_card(ui, rect, &list[i]));
    }

    // ------------------------------------------------------------ folders

    fn folder_tree(&mut self) -> Rc<Vec<Folder>> {
        let mut memo = std::mem::take(&mut self.view.folders);
        let tree = memo.get((self.lib.version, &self.settings.folders), || {
            library::folder_tree(&self.lib, &self.settings.folders)
        });
        self.view.folders = memo;
        tree
    }

    pub fn folders_page(&mut self, ui: &mut Ui) {
        let tree = self.folder_tree();
        self.head(ui, "Folders", &count(tree.len(), "music folder"), |app, ui| {
            if main_button(ui, icons::CREATE_NEW_FOLDER, "Add folder").clicked() {
                app.pick_folders();
            }
            ui.add_enabled_ui(!app.scan.running, |ui| {
                if button(ui, icons::SYNC, "Look for changes").clicked() {
                    app.rescan(false, true);
                }
            });
        });
        if tree.is_empty() {
            return empty(ui, icons::FOLDER_OPEN, "No music folders yet", "");
        }
        ScrollArea::vertical().id_salt("folders").auto_shrink(false).show(ui, |ui| {
            for folder in tree.iter() {
                self.folder_row(ui, folder, 0);
            }
        });
    }

    fn folder_row(&mut self, ui: &mut Ui, folder: &Folder, depth: usize) {
        let colors = c(ui);
        let (outer, r) =
            ui.allocate_exact_size(vec2(ui.available_width() - 8.0, 50.0), Sense::click());
        let mut rect = outer;
        rect.min.x += depth as f32 * 26.0;
        let root = self.settings.folders.contains(&folder.path);
        let name = if root && depth == 0 {
            folder.path.display().to_string()
        } else {
            folder.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
        };
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        ui.painter().rect_filled(
            rect,
            9.0,
            if r.hovered() || r.has_focus() { colors.hover } else { colors.bg2 },
        );
        let open = self.view.open_folders.contains(&folder.path);
        let mut x = rect.left() + 24.0;
        if !folder.children.is_empty() {
            let at = Rect::from_center_size(pos2(x, rect.center().y), vec2(32.0, 32.0));
            let glyph = if open { icons::EXPAND_LESS } else { icons::EXPAND_MORE };
            let label = if open { "Hide subfolders" } else { "Show subfolders" };
            let id = r.id.with("open");
            if icon_at(ui, at, id, glyph, 22.0, label, colors.text).clicked()
                && !self.view.open_folders.remove(&folder.path)
            {
                self.view.open_folders.insert(folder.path.clone());
            }
            x += 32.0;
        }
        let blocked = self
            .settings
            .blocked_folders
            .iter()
            .any(|b| path_key(b) == path_key(&folder.path) || is_inside(&folder.path, b));
        let glyph = if blocked { icons::FOLDER_OFF } else { icons::FOLDER };
        let tint = if blocked { colors.dim } else { colors.accent };
        ui.painter().text(pos2(x, rect.center().y), Align2::CENTER_CENTER, glyph, icon(24.0), tint);
        let songs = folder.all_songs();
        let line = Rect::from_min_max(pos2(x + 24.0, rect.top()), rect.max - vec2(120.0, 0.0));
        text(
            ui,
            line,
            Align2::LEFT_CENTER,
            &name,
            medium(14.0),
            if blocked { colors.dim } else { colors.text },
        );
        let end = rect.right_center() - vec2(14.0, 0.0);
        let about = count(songs.len(), "song");
        ui.painter().text(end, Align2::RIGHT_CENTER, about, regular(13.0), colors.dim);
        r.context_menu(|ui| self.folder_menu(ui, folder));
        if r.clicked() {
            self.go(Page::Folder(folder.path.clone()));
        }
        if open {
            for child in &folder.children {
                self.folder_row(ui, child, depth + 1);
            }
        }
    }

    fn folder_menu(&mut self, ui: &mut Ui, folder: &Folder) {
        self.group_menu(ui, &folder.all_songs());
        ui.separator();
        if item(ui, icons::FOLDER_OPEN, "Open in File Explorer") {
            system::open(&folder.path);
        }
        if self.settings.blocked_folders.contains(&folder.path) {
            if item(ui, icons::VISIBILITY, "Remove from blacklist") {
                self.settings.blocked_folders.remove(&folder.path);
                self.lib.refresh(&self.settings);
            }
        } else if item(ui, icons::BLOCK, "Blacklist folder") {
            self.ask(Action::BlacklistFolder(folder.path.clone()));
        }
        if self.settings.folders.contains(&folder.path)
            && item(ui, icons::DELETE, "Remove from library")
        {
            self.ask(Action::RemoveFolder(folder.path.clone()));
        }
    }

    pub fn folder_page(&mut self, ui: &mut Ui, path: &Path) {
        let tree = self.folder_tree();
        let Some(folder) = tree.iter().find_map(|f| f.find(path)) else {
            return empty(ui, icons::FOLDER_OFF, "This folder is no longer in your library", "");
        };
        let sort = self.settings.folder_sort;
        let ids = self.song_ids(("folder", path), sort, |_| folder.all_songs());
        let name =
            path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into());
        let about =
            format!("{} · {}", count(ids.len(), "song"), format_long(self.lib.seconds(&ids)));
        self.head(ui, &name, &about, |app, ui| {
            app.play_buttons(ui, &ids);
            choice(ui, "Sort songs", &mut app.settings.folder_sort, &SONG_SORTS[..13]);
            ui.menu_button(egui::RichText::new(icons::MORE_HORIZ).font(icon(20.0)), |ui| {
                app.folder_menu(ui, folder);
            });
            app.select_buttons(ui, &ids);
        });
        self.song_list(ui, &ids, Kind::Library, |_, _| {});
    }

    // ------------------------------------------------------------ queue

    pub fn queue_page(&mut self, ui: &mut Ui) {
        let ids = Rc::new(self.queue.ids.clone());
        let left = self.lib.seconds(ids.get(self.queue.at + 1..).unwrap_or_default())
            + (self.duration() - self.position()).max(0.0);
        let about = format!(
            "{} · {} left",
            count(ids.len(), "song"),
            format_long(left / self.settings.speed)
        );
        let about = if ids.is_empty() { String::new() } else { about };
        self.head(ui, "Queue", &about, |app, ui| {
            ui.add_enabled_ui(!ids.is_empty(), |ui| {
                if button(ui, icons::SHUFFLE, "Shuffle").clicked() {
                    app.queue.shuffle();
                    app.settings.shuffle = true;
                    app.queue_changed();
                    app.view.scroll_to_current = true;
                }
                if button(ui, icons::MY_LOCATION, "Go to current song").clicked() {
                    app.view.scroll_to_current = true;
                }
                if button(ui, icons::CLOSE, "Clear").clicked() {
                    app.queue.retain(|_| false);
                    app.queue_changed();
                }
                app.playlist_submenu(ui, &ids);
            });
            check(ui, &mut app.settings.queue_follows, "Follow the current song");
        });
        if ids.is_empty() {
            return empty(
                ui,
                icons::QUEUE_MUSIC,
                "The queue is empty",
                "Play something to fill it.",
            );
        }
        self.song_list(ui, &ids, Kind::Queue, |_, _| {});
    }

    // ------------------------------------------------------------ search

    pub fn search_page(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let edit = egui::TextEdit::singleline(&mut self.view.search)
                .hint_text("Search songs, artists, albums and playlists")
                .desired_width((ui.available_width() - 240.0).max(160.0))
                .margin(vec2(14.0, 9.0));
            let r = ui.add(edit);
            if std::mem::take(&mut self.view.focus_search) {
                r.request_focus();
            }
            if r.lost_focus() {
                self.remember_search();
            }
            if !self.view.search.is_empty()
                && icon_button(ui, icons::CLOSE, "Clear search").clicked()
            {
                self.view.search.clear();
                r.request_focus();
            }
            let fuzzy = check(ui, &mut self.settings.fuzzy_search, "Allow typos");
            if fuzzy {
                self.view.found = Default::default();
            }
        });
        let query = self.view.search.trim().to_owned();
        if query.is_empty() {
            return self.recent_searches(ui);
        }
        let mut memo = std::mem::take(&mut self.view.found);
        let found = memo.get((self.lib.version, &query, self.settings.fuzzy_search), || {
            self.lib.search(&query, self.settings.fuzzy_search)
        });
        self.view.found = memo;
        let counts =
            [0, found.songs.len(), found.albums.len(), found.artists.len(), found.playlists.len()];
        ui.horizontal_wrapped(|ui| {
            for (i, name) in ["All", "Songs", "Albums", "Artists", "Playlists"].iter().enumerate() {
                let label = if i == 0 { (*name).into() } else { format!("{name} ({})", counts[i]) };
                let on = self.view.search_filter == i as u8;
                let r = if on { main_button(ui, "", &label) } else { button(ui, "", &label) };
                if r.clicked() {
                    self.view.search_filter = i as u8;
                }
            }
        });
        ui.add_space(6.0);
        if found.is_empty() {
            let more = "Separate several searches with “;”.";
            return empty(ui, icons::SEARCH, &format!("Nothing found for “{query}”"), more);
        }
        let songs = Rc::new(found.songs.clone());
        if self.view.search_filter < 2 && !songs.is_empty() {
            ui.horizontal_wrapped(|ui| self.select_buttons(ui, &songs));
            ui.add_space(6.0);
        }
        match self.view.search_filter {
            1 => self.song_list(ui, &songs, Kind::Library, |_, _| {}),
            2 => grid(ui, "found albums", found.albums.len(), |ui, i, rect| {
                self.album_card(ui, rect, &found.albums[i]);
            }),
            3 => grid(ui, "found artists", found.artists.len(), |ui, i, rect| {
                self.artist_card(ui, rect, &found.artists[i]);
            }),
            4 => grid(ui, "found playlists", found.playlists.len(), |ui, i, rect| {
                self.playlist_card(ui, rect, found.playlists[i]);
            }),
            _ => self.song_list(ui, &songs, Kind::Library, |app, ui| {
                app.card_strip(ui, "Artists", found.artists.len(), |app, ui, i, rect| {
                    app.artist_card(ui, rect, &found.artists[i]);
                });
                app.card_strip(ui, "Albums", found.albums.len(), |app, ui, i, rect| {
                    app.album_card(ui, rect, &found.albums[i]);
                });
                app.card_strip(ui, "Playlists", found.playlists.len(), |app, ui, i, rect| {
                    app.playlist_card(ui, rect, found.playlists[i]);
                });
                if !found.songs.is_empty() {
                    heading(ui, "Songs");
                }
            }),
        }
    }

    /// One row of cards under a heading, scrolled sideways.
    pub fn card_strip(
        &mut self,
        ui: &mut Ui,
        name: &str,
        n: usize,
        mut draw: impl FnMut(&mut App, &mut Ui, usize, Rect),
    ) {
        if n == 0 {
            return;
        }
        heading(ui, name);
        let card = vec2(150.0, 206.0);
        ScrollArea::horizontal().id_salt(name).auto_shrink([false, true]).show(ui, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(vec2(n as f32 * (card.x + 10.0), card.y), Sense::hover());
            for i in 0..n {
                let at =
                    Rect::from_min_size(rect.min + vec2(i as f32 * (card.x + 10.0), 0.0), card);
                if ui.is_rect_visible(at) {
                    draw(self, ui, i, at);
                }
            }
        });
    }

    fn remember_search(&mut self) {
        let query = self.view.search.trim().to_owned();
        if query.len() > 1 {
            let recent = &mut self.settings.recent_searches;
            recent.retain(|r| *r != query);
            recent.insert(0, query);
            recent.truncate(10);
        }
    }

    fn recent_searches(&mut self, ui: &mut Ui) {
        if self.settings.recent_searches.is_empty() {
            let more = "Separate several searches with “;”.";
            return empty(ui, icons::SEARCH, "Type to search your library", more);
        }
        heading(ui, "Recent searches");
        ui.horizontal_wrapped(|ui| {
            for query in self.settings.recent_searches.clone() {
                let r = button(ui, icons::HISTORY, &query);
                if r.clicked() {
                    self.view.search = query.clone();
                }
                r.context_menu(|ui| {
                    if item(ui, icons::DELETE, "Forget this search") {
                        self.settings.recent_searches.retain(|r| *r != query);
                    }
                });
            }
            if button(ui, icons::CLOSE, "Clear").clicked() {
                self.settings.recent_searches.clear();
            }
        });
    }
}
