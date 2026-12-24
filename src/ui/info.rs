//! Details of a song, artist or album.

use std::rc::Rc;

use chrono::{Datelike, Local, Months};
use eframe::egui::{self, Align2, Rect, ScrollArea, Sense, Ui, pos2, vec2};

use super::{
    covers, icons,
    songs::{Kind, SONG_SORTS},
    theme::*,
    widgets::*,
};
use crate::{
    app::{App, Page},
    library::{featured_in_title, split_artists},
    model::*,
    system,
    tags::CoverEdit,
};

impl App {
    /// The full picture from the file, with the small one until it's loaded.
    pub fn big_cover(&mut self, ui: &Ui, art: Rect, id: SongId, radius: f32) {
        let Some(song) = self.lib.song(id) else { return };
        let (cover, path) = (song.cover, song.path.clone());
        match self.textures.get_from(covers::Key::Full(id), || path) {
            Some(texture) if cover != 0 => {
                picture(ui, art, radius, texture.id(), egui::Color32::WHITE);
            }
            _ => self.cover(ui, art, cover, radius, egui::Color32::WHITE),
        }
    }

    pub fn song_page(&mut self, ui: &mut Ui, id: SongId) {
        let Some(song) = self.lib.song(id).cloned() else {
            return empty(ui, icons::MUSIC_NOTE, "This song is no longer in your library", "");
        };
        let stats = self.lib.stats.get(&id).cloned().unwrap_or_default();
        self.backdrop(ui, song.cover);
        ScrollArea::vertical().id_salt(("song", id)).auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 8.0);
            let mut about = vec![];
            if !song.album.is_empty() {
                about.push(song.album.clone());
            }
            about.push(format!(
                "{}{}",
                format_time(f64::from(song.duration)),
                match song.year {
                    0 => String::new(),
                    y => format!(" · {y}"),
                }
            ));
            self.big_header(
                ui,
                "Song",
                &song.title,
                &about,
                &[id],
                |app, ui, art| {
                    app.big_cover(ui, art, id, 12.0);
                },
                |app, ui| {
                    if button(ui, icons::EDIT, "Edit tags").clicked() {
                        app.open_editor(id);
                    }
                    if button(ui, icons::FOLDER_OPEN, "Show in File Explorer").clicked() {
                        system::show_in_explorer(&song.path);
                    }
                },
            );
            ui.horizontal_wrapped(|ui| {
                for name in &song.artists {
                    if button(ui, icons::PERSON, name).clicked() {
                        self.go(Page::Artist(name.clone()));
                    }
                }
                if !song.album.is_empty() && button(ui, icons::ALBUM, &song.album).clicked() {
                    self.go(Page::Album(song.album.clone()));
                }
            });
            self.featured_suggestion(ui, &song);

            heading(ui, "Listening");
            let now = Local::now();
            let sought = stats.seeks.iter().max_by_key(|s| s.1);
            let tiles = [
                ("All time", stats.total().to_string()),
                ("This month", stats.in_month((now.year(), now.month())).to_string()),
                ("This year", stats.in_year(now.year()).to_string()),
                ("Heard in full", stats.full_listens.to_string()),
                ("Skipped", stats.skips.to_string()),
                (
                    "Most sought",
                    sought.map_or("–".into(), |s| {
                        format!("{} ({}×)", format_time(s.0.into()), s.1)
                    }),
                ),
            ];
            ui.horizontal_wrapped(|ui| {
                for (name, value) in &tiles {
                    let (rect, _) = ui.allocate_exact_size(vec2(132.0, 74.0), Sense::hover());
                    ui.painter().rect_filled(rect, 12.0, c(ui).bg2);
                    let half = rect.height() / 2.0;
                    let top = Rect::from_min_size(rect.min + vec2(8.0, 6.0), vec2(116.0, half));
                    text(ui, top, Align2::CENTER_CENTER, value, semibold(20.0), c(ui).accent);
                    let low = top.translate(vec2(0.0, half - 8.0));
                    text(ui, low, Align2::CENTER_CENTER, name, regular(12.5), c(ui).dim);
                }
            });
            activity(ui, &stats);

            heading(ui, "Details");
            let or_unknown = |s: String| if s.is_empty() { "Unknown".into() } else { s };
            let mut rows = vec![
                ("Title", song.title.clone()),
                ("Artists", song.artist_line()),
                ("Album", or_unknown(song.album.clone())),
                ("Album artists", or_unknown(song.album_artists.join(", "))),
                ("Track", if song.track > 0 { song.track.to_string() } else { "Unknown".into() }),
                ("Released", if song.year > 0 { song.year.to_string() } else { "Unknown".into() }),
                ("Bit rate", format!("{} kbit/s", song.bitrate)),
                ("Sample rate", format!("{:.1} kHz", f64::from(song.sample_rate) / 1000.0)),
                ("Channels", song.channels.to_string()),
                ("Changed", format_date(song.modified)),
                ("File", song.path.display().to_string()),
            ];
            if id < EXTERNAL {
                rows.insert(10, ("Added", format_date(song.added)));
            }
            egui::Grid::new("details").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                for (name, value) in rows {
                    dim(ui, name);
                    ui.add(egui::Label::new(value).wrap().selectable(true));
                    ui.end_row();
                }
            });
            ui.add_space(20.0);
        });
    }

    /// Offers to add artists that are only named in the title.
    fn featured_suggestion(&mut self, ui: &mut Ui, song: &Song) {
        let Some((names, title)) = featured_in_title(&song.title) else { return };
        let missing: Vec<String> =
            names.into_iter().filter(|n| !song.artists.contains(n)).collect();
        let key = format!("feat {}", song.path.display());
        if missing.is_empty() || self.settings.ignored.contains(&key) || song.id >= EXTERNAL {
            return;
        }
        let list = missing.join(", ");
        suggestion(
            ui,
            &format!("{list} is named in the title but isn't one of the artists."),
            |ui| {
                let mut save = |new_title: Option<String>| {
                    let missing = missing.clone();
                    self.edit_tags(&[song.id], CoverEdit::Keep, move |f| {
                        f.artists.extend(
                            missing
                                .iter()
                                .filter(|n| !f.artists.contains(n))
                                .cloned()
                                .collect::<Vec<_>>(),
                        );
                        if let Some(title) = &new_title {
                            f.title.clone_from(title);
                        }
                    });
                };
                if button(ui, icons::ADD, "Add to artists").clicked() {
                    save(None);
                }
                if button(ui, icons::EDIT, "Add, and shorten the title").clicked() {
                    save(Some(title.clone()));
                }
                if button(ui, icons::CLOSE, "Ignore").clicked() {
                    self.settings.ignored.insert(key.clone());
                }
            },
        );
    }

    pub fn artist_page(&mut self, ui: &mut Ui, name: &str) {
        let Some(artist) = self.lib.artist(name).cloned() else {
            return empty(ui, icons::ARTIST, "This artist is no longer in your library", "");
        };
        self.want_artist_picture(name);
        let sort = self.settings.artist_song_sort;
        let ids = self.song_ids(("artist", name), sort, |_| artist.songs.clone());
        self.backdrop(ui, artist.cover);
        let list = ids.clone();
        self.song_list(ui, &list, Kind::Library, |app, ui| {
            let about = format!(
                "{} · {} · {}",
                count(ids.len(), "song"),
                count(artist.albums.len(), "album"),
                format_long(app.lib.seconds(&ids))
            );
            app.big_header(
                ui,
                "Artist",
                name,
                &[about],
                &ids,
                |app, ui, art| {
                    app.artist_picture(ui, art, name);
                },
                |app, ui| {
                    choice(ui, "Sort songs", &mut app.settings.artist_song_sort, &SONG_SORTS[..13]);
                    app.select_buttons(ui, &ids);
                },
            );
            app.same_artist_suggestion(ui, name, &ids);
            app.separate_suggestion(ui, name, &ids);
            app.card_strip(ui, "Albums", artist.albums.len(), |app, ui, i, rect| {
                app.album_card(ui, rect, &artist.albums[i]);
            });
            if !ids.is_empty() {
                heading(ui, "Songs");
            }
        });
    }

    fn same_artist_suggestion(&mut self, ui: &mut Ui, name: &str, ids: &Rc<Vec<SongId>>) {
        let key = format!("same {name}");
        if self.settings.ignored.contains(&key) {
            return;
        }
        for other in self.same_artist(name) {
            suggestion(ui, &format!("“{other}” looks like the same artist."), |ui| {
                let theirs = self.lib.artist(&other).map_or(Vec::new(), |a| a.songs.clone());
                for (keep, change, songs) in
                    [(name, other.as_str(), &theirs), (other.as_str(), name, &**ids)]
                {
                    if button(ui, icons::CHECK, &format!("Call both “{keep}”")).clicked() {
                        let (from, to) = (change.to_owned(), keep.to_owned());
                        self.edit_tags(songs, CoverEdit::Keep, move |f| {
                            for list in [&mut f.artists, &mut f.album_artists] {
                                replace_name(list, &from, std::slice::from_ref(&to));
                            }
                        });
                    }
                }
                if button(ui, icons::CLOSE, "Ignore").clicked() {
                    self.settings.ignored.insert(key.clone());
                }
            });
        }
    }

    fn separate_suggestion(&mut self, ui: &mut Ui, name: &str, ids: &Rc<Vec<SongId>>) {
        let parts = split_artists(name);
        let key = format!("split {name}");
        if parts.len() < 2 || self.settings.ignored.contains(&key) {
            return;
        }
        suggestion(ui, &format!("Are these separate artists? {}", parts.join(", ")), |ui| {
            if button(ui, icons::CHECK, "Separate them").clicked() {
                let (from, to) = (name.to_owned(), parts.clone());
                self.edit_tags(ids, CoverEdit::Keep, move |f| {
                    for list in [&mut f.artists, &mut f.album_artists] {
                        replace_name(list, &from, &to);
                    }
                });
            }
            if button(ui, icons::CLOSE, "Ignore").clicked() {
                self.settings.ignored.insert(key.clone());
            }
        });
    }

    pub fn album_page(&mut self, ui: &mut Ui, name: &str) {
        let Some(album) = self.lib.album(name).cloned() else {
            return empty(ui, icons::ALBUM, "This album is no longer in your library", "");
        };
        let sort = self.settings.album_song_sort;
        let ids = self.song_ids(("album", name), sort, |_| album.songs.clone());
        self.backdrop(ui, album.cover);
        let list = ids.clone();
        self.song_list(ui, &list, Kind::Album, |app, ui| {
            let mut about =
                format!("{} · {}", count(ids.len(), "song"), format_long(app.lib.seconds(&ids)));
            if album.year > 0 {
                about += &format!(" · {}", album.year);
            }
            let cover_song =
                ids.iter().copied().find(|id| app.lib.song(*id).is_some_and(|s| s.cover != 0));
            app.big_header(
                ui,
                "Album",
                name,
                &[about],
                &ids,
                |app, ui, art| match cover_song {
                    Some(id) => app.big_cover(ui, art, id, 12.0),
                    None => {
                        let default = super::defaults(ui.ctx()).album.id();
                        picture(ui, art, 12.0, default, egui::Color32::WHITE);
                    }
                },
                |app, ui| {
                    choice(ui, "Sort songs", &mut app.settings.album_song_sort, &SONG_SORTS[..15]);
                    app.select_buttons(ui, &ids);
                },
            );
            ui.horizontal_wrapped(|ui| {
                for name in &album.artists {
                    if button(ui, icons::PERSON, name).clicked() {
                        app.go(Page::Artist(name.clone()));
                    }
                }
            });
            ui.add_space(8.0);
        });
    }
}

fn replace_name(list: &mut Vec<String>, from: &str, to: &[String]) {
    if let Some(i) = list.iter().position(|n| n == from) {
        list.splice(i..=i, to.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        list.retain(|n| seen.insert(n.clone()));
    }
}

fn suggestion(ui: &mut Ui, message: &str, buttons: impl FnOnce(&mut Ui)) {
    ui.add_space(6.0);
    egui::Frame::new().fill(c(ui).bg2).corner_radius(12).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width() - 8.0);
        ui.label(message);
        ui.horizontal_wrapped(buttons);
    });
}

/// Bars for the listens in each of the last seven months.
fn activity(ui: &mut Ui, stats: &Stats) {
    ui.add_space(8.0);
    let today = Local::now().date_naive();
    let months: Vec<(String, u32)> = (0..7)
        .rev()
        .filter_map(|back| today.checked_sub_months(Months::new(back)))
        .map(|d| (d.format("%b").to_string(), stats.in_month((d.year(), d.month()))))
        .collect();
    let most = months.iter().map(|m| m.1).max().unwrap_or(0).max(1);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width().min(560.0), 170.0), Sense::hover());
    let colors = c(ui);
    ui.painter().rect_filled(rect, 12.0, colors.bg2);
    let area = rect.shrink2(vec2(20.0, 14.0));
    let step = area.width() / months.len() as f32;
    let floor = area.bottom() - 22.0;
    for (i, (name, n)) in months.iter().enumerate() {
        let x = area.left() + step * (i as f32 + 0.5);
        let height = (floor - area.top() - 20.0) * *n as f32 / most as f32;
        let bar =
            Rect::from_min_max(pos2(x - 16.0, floor - height.max(2.0)), pos2(x + 16.0, floor));
        ui.painter().rect_filled(bar, 4.0, if *n > 0 { colors.accent } else { colors.hover });
        ui.painter().text(
            pos2(x, area.bottom()),
            Align2::CENTER_BOTTOM,
            name,
            regular(12.0),
            colors.dim,
        );
        if *n > 0 {
            let at = bar.center_top() - vec2(0.0, 3.0);
            ui.painter().text(at, Align2::CENTER_BOTTOM, n.to_string(), medium(12.0), colors.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_names_in_place_without_repeating() {
        let mut list = vec!["A".to_owned(), "B & C".into(), "C".into()];
        replace_name(&mut list, "B & C", &["B".into(), "C".into()]);
        assert_eq!(list, ["A", "B", "C"]);
    }
}
