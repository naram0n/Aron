//! The library: pages on the left, videos on the right, a small picture of what plays.
use super::{Cone, Dialog, Page, clock, stream_url};
use super::library::{self, Item, stem};
use super::store::Sort;
use super::Pick;
use super::theme::{self, icon, icon_button, label};
use crate::ui::{icons, theme::{medium, regular, semibold}};
use eframe::egui::{self, Align2, Color32, Id, Rect, Sense, Ui, UiBuilder, Vec2, epaint::RectShape, pos2, vec2};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq)]
enum Entry {
    Folder(PathBuf, usize),
    File(PathBuf, String),
    Stream(String),
    Playlist(usize, String, usize),
}

fn videos(count: usize) -> String {
    format!("{count} video{}", if count == 1 { "" } else { "s" })
}

pub fn bytes(size: u64) -> String {
    let mut size = size as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if size < 1000.0 {
            return if unit == "B" { format!("{size} B") } else { format!("{size:.1} {unit}") };
        }
        size /= 1024.0;
    }
    format!("{size:.1} TB")
}

/// What lies directly in a folder: subfolders with videos in them, then videos.
fn inside(items: &[Item], folder: &Path) -> (BTreeMap<PathBuf, usize>, Vec<PathBuf>) {
    let (mut folders, mut files) = (BTreeMap::new(), Vec::new());
    for item in items {
        let Ok(rest) = item.path.strip_prefix(folder) else { continue };
        let mut parts = rest.components();
        match (parts.next(), parts.next()) {
            (Some(first), Some(_)) => *folders.entry(folder.join(first)).or_insert(0) += 1,
            (Some(_), None) => files.push(item.path.clone()),
            _ => {}
        }
    }
    (folders, files)
}

impl Cone {
    fn entries(&self) -> Vec<Entry> {
        let find = self.search.trim().to_lowercase();
        let hit = |name: &str| find.is_empty() || name.to_lowercase().contains(&find);
        let file = |p: &PathBuf| Entry::File(p.clone(), stem(p));
        let folder = |dir: &Path| {
            if !find.is_empty() {
                return self.library.iter().filter(|i| i.path.starts_with(dir) && hit(&i.name)).map(|i| file(&i.path)).collect::<Vec<_>>();
            }
            let (folders, files) = inside(&self.library, dir);
            let mut folders: Vec<_> = folders.into_iter().collect();
            folders.sort_by(|a, b| library::natural(&a.0.to_string_lossy(), &b.0.to_string_lossy()));
            folders.into_iter().map(|(p, n)| Entry::Folder(p, n)).chain(files.iter().map(file)).collect()
        };
        match &self.page {
            Page::Home => self.library.iter().filter(|i| hit(&i.name)).map(|i| file(&i.path)).collect(),
            Page::Videos => match &self.store.data.folders[..] {
                [one] => folder(one),
                many if find.is_empty() => many.iter().map(|f| Entry::Folder(f.clone(), self.library.iter().filter(|i| i.path.starts_with(f)).count())).collect(),
                _ => self.library.iter().filter(|i| hit(&i.name)).map(|i| file(&i.path)).collect(),
            },
            Page::Folder(dir) => folder(dir),
            Page::Network => self.store.data.streams.iter().filter(|s| hit(s)).cloned().map(Entry::Stream).collect(),
            Page::Playlists => self.store.data.playlists.iter().enumerate().filter(|(_, p)| hit(&p.name)).map(|(i, p)| Entry::Playlist(i, p.name.clone(), p.items.len())).collect(),
            Page::Playlist(i) => self.store.data.playlists.get(*i).map(|p| p.items.iter().filter(|p| hit(&stem(p))).map(file).collect()).unwrap_or_default(),
            Page::Recent => self.recent().iter().filter(|p| hit(&stem(p))).map(file).collect(),
        }
    }

    fn page_title(&self) -> String {
        match &self.page {
            Page::Home => "Home".into(),
            Page::Videos => "Videos".into(),
            Page::Folder(dir) => dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned(),
            Page::Network => "Network".into(),
            Page::Playlists => "Playlists".into(),
            Page::Playlist(i) => self.store.data.playlists.get(*i).map_or("Playlist".into(), |p| p.name.clone()),
            Page::Recent => "Recent".into(),
        }
    }

    pub fn library_ui(&mut self, ui: &mut Ui, full: Rect) {
        let c = self.c;
        self.thumbs.collect(ui.ctx());
        ui.painter().rect_filled(full, 0.0, c.page);
        let body = full.shrink2(vec2(24.0, 0.0));
        let network = self.page == Page::Network;
        if !network {
            self.tabs(ui, Rect::from_min_size(body.min + vec2(0.0, 6.0), vec2(body.width(), 44.0)));
        }
        let body = body.with_min_y(full.top() + if network { 0.0 } else { 50.0 });
        let home = self.page == Page::Home && self.search.is_empty();
        let entries = if home { Vec::new() } else { self.entries() };
        self.header(ui, Rect::from_min_size(body.min, vec2(body.width(), 64.0)), if home { self.library.len() } else { entries.len() });
        let list = Rect::from_min_max(body.min + vec2(0.0, 72.0), body.max);
        ui.scope_builder(UiBuilder::new().max_rect(list).id_salt(format!("{:?}", self.page)), |ui| {
            ui.set_clip_rect(list.expand2(vec2(8.0, 0.0)));
            if home {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.home(ui));
            } else {
                self.list(ui, &entries);
            }
        });
        if self.source().is_some() {
            self.mini_card(ui, full);
        }
    }

    fn tabs(&mut self, ui: &mut Ui, bar: Rect) {
        let c = self.c;
        let pages = [(icons::HOME, "Home", Page::Home), (icons::VIDEO_LIBRARY, "Videos", Page::Videos), (icons::QUEUE_MUSIC, "Playlists", Page::Playlists), (icons::HISTORY, "Recent", Page::Recent)];
        let wide = bar.width() >= 700.0;
        let mut x = bar.left();
        let mut tab = |ui: &mut Ui, picture: &str, name: &str, on: bool| {
            let font = medium(14.0);
            let width = if wide { ui.fonts_mut(|f| f.layout_no_wrap(name.into(), font.clone(), c.text).size().x) + 50.0 } else { 44.0 };
            let rect = Rect::from_min_size(pos2(x, bar.top() + 4.0), vec2(width, 36.0));
            x += width + 6.0;
            let r = ui.interact(rect, Id::unique(("cone tab", name)), Sense::click());
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, name));
            if on {
                ui.painter().rect_filled(rect, 10.0, c.accent);
            } else if r.hovered() || r.has_focus() {
                ui.painter().rect_filled(rect, 10.0, c.hover);
            }
            let color = if on { c.on_accent } else { c.text };
            icon(ui, pos2(rect.left() + 22.0, rect.center().y), 21.0, picture, color);
            if wide {
                label(ui, pos2(rect.left() + 37.0, rect.center().y), Align2::LEFT_CENTER, name, font, color, width);
                r
            } else {
                r.on_hover_text(name)
            }
        };
        for (picture, name, page) in pages {
            let on = self.page == page || (page == Page::Videos && matches!(self.page, Page::Folder(_))) || (page == Page::Playlists && matches!(self.page, Page::Playlist(_)));
            if tab(ui, picture, name, on).clicked() {
                self.go(page);
            }
        }
        let add = tab(ui, icons::ADD, "Add", false);
        self.add_menu(&add);
    }

    fn add_menu(&mut self, button: &egui::Response) {
        let c = self.c;
        egui::Popup::menu(button).show(|ui| {
            ui.set_width(240.0);
            if theme::menu_row(ui, &c, icons::FOLDER, "Add a video folder", "", false).clicked() {
                self.pick(Pick::AddFolder);
            }
            if theme::menu_row(ui, &c, icons::CELL_TOWER, "Add a network stream", "", false).clicked() {
                self.go(Page::Network);
            }
            if theme::menu_row(ui, &c, icons::QUEUE_MUSIC, "New playlist", "", false).clicked() {
                self.dialog = Some(Dialog::NewPlaylist(String::new(), Vec::new()));
            }
        });
    }

    fn header(&mut self, ui: &mut Ui, bar: Rect, count: usize) {
        let c = self.c;
        let y = bar.center().y;
        let at = |x: f32| Rect::from_center_size(pos2(x, y), vec2(30.0, 32.0));
        ui.painter().hline(bar.x_range(), bar.bottom(), (1.0, c.line));
        let mut right = bar.right() - 16.0;
        let more = icon_button(ui, &c, at(right), icons::MORE_HORIZ, "More", false);
        self.main_menu(&more);
        let width = (bar.width() * 0.3).clamp(130.0, 260.0);
        let field = Rect::from_min_max(pos2(right - 24.0 - width, y - 16.0), pos2(right - 24.0, y + 16.0));
        ui.painter().rect_filled(field, 6.0, c.field);
        icon(ui, pos2(field.left() + 18.0, y), 20.0, icons::SEARCH, c.dim);
        let text = Rect::from_min_max(pos2(field.left() + 36.0, y - 9.0), pos2(field.right() - 8.0, y + 11.0));
        ui.put(text, egui::TextEdit::singleline(&mut self.search).frame(egui::Frame::NONE).font(regular(14.0)).hint_text("Search").desired_width(text.width()));
        right = field.left() - 28.0;
        // streams are always a list, the newest first
        if self.page != Page::Network {
            let grid = self.store.data.settings.grid;
            if icon_button(ui, &c, at(right), if grid { icons::LIST } else { icons::GRID_VIEW }, if grid { "Show as list" } else { "Show as grid" }, false).clicked() {
                self.set().grid = !grid;
            }
            right -= 38.0;
            let sort = icon_button(ui, &c, at(right), icons::SORT, "Sort", false);
            egui::Popup::menu(&sort).show(|ui| {
                ui.set_width(180.0);
                for (by, name) in [(Sort::Name, "Name"), (Sort::Newest, "Newest first"), (Sort::Largest, "Largest first")] {
                    if theme::menu_row(ui, &c, "", name, "", self.store.data.settings.sort == by).clicked() {
                        self.set().sort = by;
                        self.sort_library();
                    }
                }
            });
            right -= 26.0;
        }
        let text = if self.scanning && self.page != Page::Network { "Looking…".into() } else { format!("{count} item{}", if count == 1 { "" } else { "s" }) };
        let counter = label(ui, pos2(right, y), Align2::RIGHT_CENTER, &text, regular(14.0), c.dim, 120.0);
        label(ui, pos2(bar.left(), y), Align2::LEFT_CENTER, &self.page_title(), medium(16.0), c.fg1, counter.left() - bar.left() - 18.0);
    }

    fn home(&mut self, ui: &mut Ui) {
        let c = self.c;
        self.refresh_home();
        if self.library.is_empty() && self.home.going.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(if self.scanning { "Looking for videos…" } else { "No videos yet" }).font(semibold(20.0)).color(c.fg1));
                ui.label("Add a folder with videos, or drop a file on this window.");
                ui.add_space(8.0);
                if theme::button(ui, &c, "Add a video folder", true).clicked() {
                    self.pick(Pick::AddFolder);
                }
            });
            return;
        }
        // lent out, so the cards can change everything else
        let home = std::mem::take(&mut self.home);
        for (name, files) in [("Continue Watching", &home.going), ("Watch Next", &home.next), ("Favorites", &home.favorites), ("Recently Added", &home.newest)] {
            if files.is_empty() {
                continue;
            }
            ui.add_space(12.0);
            ui.label(egui::RichText::new(name).font(semibold(20.0)).color(c.fg1));
            ui.add_space(6.0);
            let (columns, cell) = columns(ui.available_width());
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), cell.y), Sense::hover());
            for (i, path) in files.iter().take(columns).enumerate() {
                let rect = Rect::from_min_size(area.min + vec2(i as f32 * (cell.x + 20.0), 0.0), cell);
                self.card(ui, rect, &Entry::File(path.clone(), stem(path)), name);
            }
        }
        ui.add_space(24.0);
        self.home = home;
    }

    fn list(&mut self, ui: &mut Ui, entries: &[Entry]) {
        let c = self.c;
        if self.page == Page::Network {
            self.address_bar(ui);
        }
        let add = match self.page {
            Page::Playlists => Some(("Create playlist", Dialog::NewPlaylist(String::new(), Vec::new()))),
            _ => None,
        };
        if let Some((name, dialog)) = add && theme::menu_row(ui, &c, icons::ADD, name, "", false).clicked() {
            self.dialog = Some(dialog);
        }
        if let Page::Playlist(i) = self.page && !entries.is_empty() {
            if theme::button(ui, &c, "Play all", true).clicked() {
                let files = self.store.data.playlists[i].items.clone();
                self.play_files(&files, 0);
            }
            ui.add_space(8.0);
        }
        if entries.is_empty() {
            ui.label(match self.page {
                _ if !self.search.is_empty() => "Nothing found.",
                Page::Playlists => "Create a playlist and it shows up here.",
                Page::Playlist(_) => "Right-click a video to add it to this playlist.",
                Page::Network => "Streams you play are kept here.",
                Page::Recent => "What you play shows up here.",
                _ if self.scanning => "Looking for videos…",
                _ => "No videos here. Add a folder with \"Add\".",
            });
            return;
        }
        let as_grid = self.store.data.settings.grid && !matches!(self.page, Page::Network | Page::Playlists);
        egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, seen| {
            let width = ui.available_width() - 8.0;
            let (columns, cell) = if as_grid { columns(width) } else { (1, vec2(width, 52.0)) };
            let gap = if as_grid { vec2(20.0, 16.0) } else { vec2(0.0, 4.0) };
            let rows = entries.len().div_ceil(columns);
            ui.set_height(rows as f32 * (cell.y + gap.y) + if self.source().is_some() { 220.0 } else { 16.0 });
            let start = ui.min_rect().min;
            let first = (seen.min.y / (cell.y + gap.y)).max(0.0) as usize;
            let last = ((seen.max.y / (cell.y + gap.y)).ceil() as usize).min(rows);
            for i in first * columns..(last * columns).min(entries.len()) {
                let at = start + vec2((i % columns) as f32 * (cell.x + gap.x), (i / columns) as f32 * (cell.y + gap.y));
                let rect = Rect::from_min_size(at, cell);
                if as_grid { self.card(ui, rect, &entries[i], "") } else { self.line(ui, rect, &entries[i]) }
            }
        });
    }

    fn address_bar(&mut self, ui: &mut Ui) {
        let c = self.c;
        let mut play = false;
        ui.label("Web address of a video or radio stream");
        ui.horizontal(|ui| {
            let field = egui::Frame::new().fill(c.field).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 0));
            let width = (ui.available_width() - 180.0).max(80.0);
            let edit = egui::TextEdit::singleline(&mut self.address).frame(egui::Frame::NONE).font(regular(14.0)).hint_text("https://").align(Align2::LEFT_CENTER).desired_width(width);
            let edit = field.show(ui, |ui| ui.add(edit)).inner;
            if std::mem::take(&mut self.focus_address) {
                edit.request_focus();
            }
            play = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            play |= theme::button(ui, &c, "Play", true).clicked();
            if theme::button(ui, &c, "Paste", false).clicked() {
                self.address.clear();
                edit.request_focus();
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
        });
        ui.add_space(10.0);
        if play {
            match stream_url(&self.address) {
                Some(url) => {
                    self.address.clear();
                    self.open_stream(url);
                }
                None => self.say("That isn't a web address"),
            }
        }
    }

    fn thumb(&mut self, ui: &Ui, rect: Rect, corner: u8, path: &Path) {
        let c = self.c;
        ui.painter().rect_filled(rect, corner, c.panel);
        match self.thumbs.get(path) {
            Some(texture) => {
                // cut to 16:9 like the frame around it
                let size = texture.resolution_vec2();
                let scale = (size.x / rect.width()).min(size.y / rect.height());
                let part = vec2(rect.width() * scale / size.x, rect.height() * scale / size.y);
                let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
                ui.painter().add(RectShape::filled(rect, corner, Color32::WHITE).with_texture(texture.id(), uv));
            }
            None => icon(ui, rect.center(), 24.0, icons::MOVIE, c.faint),
        }
        if let Some(done) = self.store.progress(path).map(|p| p.fraction()).filter(|f| *f > 0.01) {
            let bar = Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - 8.0), pos2(rect.right() - 8.0, rect.bottom() - 4.0));
            ui.painter().rect_filled(bar, 2.0, Color32::from_black_alpha(160));
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * done, 4.0)), 2.0, c.accent);
        }
    }

    fn card(&mut self, ui: &mut Ui, rect: Rect, entry: &Entry, part: &str) {
        let c = self.c;
        let picture = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width() * 9.0 / 16.0));
        let r = self.entry_response(ui, rect, entry, part);
        let (name, below) = match entry {
            Entry::File(path, name) => {
                self.thumb(ui, picture, 10, path);
                let p = self.store.progress(path);
                (name.clone(), p.filter(|p| p.duration > 0.0).map(|p| clock(p.duration)).unwrap_or_default())
            }
            Entry::Folder(path, count) => {
                ui.painter().rect_filled(picture, 10.0, c.panel);
                icon(ui, picture.center(), 32.0, icons::FOLDER, c.text);
                (path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(), videos(*count))
            }
            _ => return,
        };
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(picture, 10.0, c.hover);
            ui.painter().rect_stroke(picture, 10.0, (1.0, c.accent), egui::StrokeKind::Inside);
        }
        label(ui, picture.left_bottom() + vec2(0.0, 8.0), Align2::LEFT_TOP, &name, medium(14.0), if r.hovered() { c.fg1 } else { c.fg2 }, rect.width());
        label(ui, picture.left_bottom() + vec2(0.0, 27.0), Align2::LEFT_TOP, &below, regular(12.0), c.dim, rect.width());
    }

    fn line(&mut self, ui: &mut Ui, rect: Rect, entry: &Entry) {
        let c = self.c;
        let r = self.entry_response(ui, rect, entry, "");
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(rect, 6.0, c.hover);
        }
        let small = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(71.0, 40.0));
        let sign = |ui: &Ui, name: &str| icon(ui, small.center() - vec2(12.0, 0.0), 24.0, name, c.text);
        let (name, right) = match entry {
            Entry::File(path, name) => {
                self.thumb(ui, small, 4, path);
                (name.clone(), self.store.progress(path).filter(|p| p.duration > 0.0).map(|p| clock(p.duration)).unwrap_or_default())
            }
            Entry::Folder(path, count) => {
                sign(ui, icons::FOLDER);
                (path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(), videos(*count))
            }
            Entry::Stream(url) => {
                sign(ui, icons::CELL_TOWER);
                (url.clone(), String::new())
            }
            Entry::Playlist(_, name, count) => {
                sign(ui, icons::QUEUE_MUSIC);
                (name.clone(), videos(*count))
            }
        };
        let end = label(ui, rect.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, &right, regular(13.0), c.dim, 120.0);
        let left = small.right() + if matches!(entry, Entry::File(..)) { 14.0 } else { -12.0 };
        label(ui, pos2(left, rect.center().y), Align2::LEFT_CENTER, &name, regular(14.0), if r.hovered() { c.fg1 } else { c.fg2 }, end.left() - left - 12.0);
    }

    fn entry_response(&mut self, ui: &mut Ui, rect: Rect, entry: &Entry, part: &str) -> egui::Response {
        let key = match entry {
            Entry::File(path, _) | Entry::Folder(path, _) => path.to_string_lossy().into_owned(),
            Entry::Stream(url) => url.clone(),
            Entry::Playlist(i, name, _) => format!("{i} {name}"),
        };
        let r = ui.interact(rect, Id::unique((part, &key)), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &key));
        if r.clicked() {
            match entry {
                Entry::File(path, _) => match (&self.page, part) {
                    (Page::Playlist(i), _) => {
                        let files = self.store.data.playlists[*i].items.clone();
                        let at = files.iter().position(|f| f == path).unwrap_or(0);
                        self.play_files(&files, at);
                    }
                    _ => self.play_file(path),
                },
                Entry::Folder(path, _) => self.go(Page::Folder(path.clone())),
                Entry::Stream(url) => self.open_stream(url.clone()),
                Entry::Playlist(i, ..) => self.go(Page::Playlist(*i)),
            }
        }
        self.entry_menu(&r, entry);
        r
    }

    fn entry_menu(&mut self, r: &egui::Response, entry: &Entry) {
        let c = self.c;
        egui::Popup::context_menu(r).show(|ui| {
            ui.set_width(250.0);
            let row = |ui: &mut Ui, picture: &str, text: &str| theme::menu_row(ui, &c, picture, text, "", false).clicked();
            match entry {
                Entry::File(path, _) => {
                    if row(ui, icons::PLAY_ARROW, "Play") {
                        self.play_file(path);
                    }
                    if self.source().is_some() && row(ui, icons::PLAYLIST_ADD, "Add to the queue") {
                        self.queue.push(super::player::Source::File(path.clone()));
                    }
                    let known = self.store.progress(path).cloned().unwrap_or_default();
                    if row(ui, if known.favorite { icons::FAVORITE } else { icons::FAVORITE }, if known.favorite { "Remove from favorites" } else { "Add to favorites" }) {
                        self.store.change_progress(path).favorite = !known.favorite;
                    }
                    if known.position > 0.0 && row(ui, icons::REPLAY, "Forget the position") {
                        self.store.change_progress(path).position = 0.0;
                    }
                    if self.page == Page::Recent && row(ui, icons::DELETE, "Remove from recent") {
                        self.store.change_progress(path).last_played = 0;
                    }
                    if row(ui, icons::FOLDER, "Show in Explorer") {
                        crate::system::show_in_explorer(path);
                    }
                    ui.separator();
                    for i in 0..self.store.data.playlists.len().min(8) {
                        let name = format!("Add to \"{}\"", self.store.data.playlists[i].name);
                        if row(ui, icons::QUEUE_MUSIC, &name) {
                            self.store.data.playlists[i].add(path.clone());
                        }
                    }
                    if row(ui, icons::ADD, "Add to a new playlist") {
                        self.dialog = Some(Dialog::NewPlaylist(String::new(), vec![path.clone()]));
                    }
                    if let Page::Playlist(i) = self.page && row(ui, icons::DELETE, "Remove from this playlist") {
                        let items = &mut self.store.data.playlists[i].items;
                        if let Some(at) = items.iter().position(|p| p == path) {
                            items.remove(at);
                        }
                    }
                }
                Entry::Folder(path, _) => {
                    if row(ui, icons::PLAY_ARROW, "Play all") {
                        self.open_paths(vec![path.clone()]);
                    }
                    if row(ui, icons::FOLDER, "Show in Explorer") {
                        crate::system::show_in_explorer(path);
                    }
                    if self.store.data.folders.contains(path) && row(ui, icons::DELETE, "Remove from the library") {
                        self.store.data.folders.retain(|f| f != path);
                        self.rescan();
                    }
                }
                Entry::Stream(url) => {
                    if row(ui, icons::LINK, "Copy the address") {
                        ui.ctx().copy_text(url.clone());
                    }
                    if row(ui, icons::DELETE, "Remove") {
                        self.store.data.streams.retain(|s| s != url);
                    }
                }
                Entry::Playlist(i, ..) => {
                    if row(ui, icons::DELETE, "Delete this playlist") && *i < self.store.data.playlists.len() {
                        self.store.data.playlists.remove(*i);
                        self.asks.push(super::Ask::ForgetPlaylists);
                    }
                }
            }
        });
    }

    /// What plays while the library is open.
    fn mini_card(&mut self, ui: &mut Ui, full: Rect) {
        let c = self.c;
        let card = Rect::from_min_size(full.max - vec2(340.0, 236.0), vec2(320.0, 216.0));
        let r = ui.interact(card, Id::unique("mini card"), Sense::click()).on_hover_text("Back to the video");
        ui.painter().rect_filled(card, 12.0, c.raised);
        let picture = Rect::from_min_size(card.min + Vec2::splat(4.0), vec2(312.0, 175.0));
        self.picture(ui, picture, 10.0);
        if self.video.is_none() {
            icon(ui, picture.center(), 48.0, icons::MUSIC_NOTE, c.faint);
        }
        if r.clicked() {
            self.in_player = true;
        }
        let y = card.bottom() - 19.0;
        let at = |x: f32| Rect::from_center_size(pos2(x, y), vec2(28.0, 28.0));
        label(ui, pos2(card.left() + 12.0, y), Align2::LEFT_CENTER, &self.title(), regular(13.0), c.fg2, 210.0);
        let on = self.playing();
        if icon_button(ui, &c, at(card.right() - 54.0), if on { icons::PAUSE } else { icons::PLAY_ARROW }, if on { "Pause" } else { "Play" }, false).clicked() {
            self.toggle_play();
        }
        if icon_button(ui, &c, at(card.right() - 22.0), icons::CLOSE, "Stop", false).clicked() {
            self.stop();
        }
        let done = if self.duration() > 0.0 { (self.position() / self.duration()) as f32 } else { 0.0 };
        ui.painter().rect_filled(Rect::from_min_size(pos2(picture.left() + 8.0, picture.bottom() - 7.0), vec2((picture.width() - 16.0) * done, 3.0)), 1.0, c.accent);
    }
}

/// How many cards fit beside each other, and how big they are.
fn columns(width: f32) -> (usize, Vec2) {
    let count = ((width + 20.0) / 250.0).floor().max(1.0);
    let cell = (width - (count - 1.0) * 20.0) / count;
    (count as usize, vec2(cell, cell * 9.0 / 16.0 + 48.0))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_contents() {
        let item = |p: &str| Item { path: p.into(), name: stem(Path::new(p)), size: 0, modified: 0 };
        let items = [item("C:/v/a.mp4"), item("C:/v/show/1.mp4"), item("C:/v/show/s2/2.mp4"), item("C:/other/b.mp4")];
        let (folders, files) = inside(&items, Path::new("C:/v"));
        assert_eq!(folders.into_iter().collect::<Vec<_>>(), [(Path::new("C:/v").join("show"), 2)]);
        assert_eq!(files, [PathBuf::from("C:/v/a.mp4")]);
    }

    #[test]
    fn sizes() {
        assert_eq!((bytes(12).as_str(), bytes(1536).as_str(), bytes(5 << 30).as_str()), ("12 B", "1.5 KB", "5.0 GB"));
    }

    #[test]
    fn cards_fill_the_width() {
        for width in [300.0, 800.0, 1500.0] {
            let (n, cell) = columns(width);
            assert!((n as f32 * cell.x + (n as f32 - 1.0) * 20.0 - width).abs() < 0.1);
        }
    }
}
