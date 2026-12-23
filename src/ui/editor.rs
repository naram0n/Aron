//! The tag editor.

use eframe::egui::{self, Rect, ScrollArea, Sense, Ui, vec2};

use super::{icons, widgets::*};
use crate::{
    app::{App, Editor, Msg, PictureFor},
    model::*,
    online,
    tags::CoverEdit,
};

fn field(ui: &mut Ui, name: &str, value: &mut String, width: f32) {
    ui.vertical(|ui| {
        let label = dim(ui, name);
        ui.add(egui::TextEdit::singleline(value).desired_width(width).margin(vec2(10.0, 7.0)))
            .labelled_by(label.id);
    });
}

fn split_names(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in s.split(',').map(str::trim) {
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.into());
        }
    }
    out
}

impl Editor {
    /// The fields as typed, or what is wrong with them.
    fn result(&self) -> Result<crate::tags::Fields, &'static str> {
        let number = |s: &str| match s.trim() {
            "" => Some(0),
            n => n.parse::<u32>().ok(),
        };
        let mut fields = self.fields.clone();
        fields.title = fields.title.trim().into();
        fields.album = fields.album.trim().into();
        fields.composer = fields.composer.trim().into();
        fields.artists = split_names(&self.artists);
        fields.album_artists = split_names(&self.album_artists);
        fields.year = number(&self.year)
            .filter(|y| *y <= 9999)
            .ok_or("The year must be a number like 2010")? as u16;
        fields.track = number(&self.track).ok_or("The track number must be a number")?;
        if fields.title.is_empty() {
            return Err("The song needs a title");
        }
        Ok(fields)
    }
}

impl App {
    pub fn editor_page(&mut self, ui: &mut Ui, id: SongId) {
        let Some(song) = self.lib.song(id).cloned() else {
            return empty(ui, icons::EDIT, "This song is no longer in your library", "");
        };
        let Some(mut editor) = self.editor.take_if(|e| e.song == id) else {
            // Came back through the history.
            return empty(
                ui,
                icons::EDIT,
                "This editor was closed",
                "Open it again from the song's menu.",
            );
        };
        let mut keep = true;
        ScrollArea::vertical().id_salt(("editor", id)).auto_shrink(false).show(ui, |ui| {
            title(ui, "Edit tags");
            dim(ui, song.path.display().to_string());
            ui.add_space(8.0);
            let width = ((ui.available_width() - 260.0) / 2.0).clamp(180.0, 380.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(210.0);
                    let (art, _) = ui.allocate_exact_size(vec2(200.0, 200.0), Sense::hover());
                    self.editor_cover(ui, art, &editor);
                    if button(ui, icons::IMAGE, "Choose picture").clicked() {
                        self.pick_picture(PictureFor::Editor(id));
                    }
                    let has = match editor.cover {
                        CoverEdit::Keep => song.cover != 0,
                        CoverEdit::Remove => false,
                        CoverEdit::Set(_) => true,
                    };
                    if has && button(ui, icons::DELETE, "Remove picture").clicked() {
                        (editor.cover, editor.cover_texture) = (CoverEdit::Remove, None);
                    }
                    if editor.cover != CoverEdit::Keep && button(ui, icons::UNDO, "Undo").clicked()
                    {
                        (editor.cover, editor.cover_texture) = (CoverEdit::Keep, None);
                    }
                });
                ui.vertical(|ui| {
                    field(ui, "Title", &mut editor.fields.title, width * 2.0 + 8.0);
                    ui.horizontal(|ui| {
                        field(ui, "Artists, separated by commas", &mut editor.artists, width);
                        field(ui, "Album artists", &mut editor.album_artists, width);
                    });
                    ui.horizontal(|ui| {
                        field(ui, "Album", &mut editor.fields.album, width);
                        field(ui, "Composer", &mut editor.fields.composer, width);
                    });
                    ui.horizontal(|ui| {
                        field(ui, "Year", &mut editor.year, 110.0);
                        field(ui, "Track number", &mut editor.track, 110.0);
                    });
                    ui.add_space(8.0);
                    let result = editor.result();
                    let changed = result.as_ref().map_or(true, |f| *f != editor.original)
                        || editor.cover != CoverEdit::Keep;
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(result.is_ok() && changed, |ui| {
                            if main_button(ui, icons::SAVE, "Save").clicked()
                                && let Ok(new) = &result
                            {
                                let (new, cover) = (new.clone(), editor.cover.clone());
                                self.edit_tags(&[id], cover, move |f| *f = new.clone());
                                keep = false;
                            }
                        });
                        if button(ui, icons::CLOSE, "Cancel").clicked() {
                            keep = false;
                        }
                    });
                    if let Err(problem) = result {
                        ui.colored_label(c(ui).red, problem);
                    }
                });
            });
            self.internet_search(ui, &mut editor, id);
            ui.add_space(20.0);
        });
        if keep {
            self.editor = Some(editor);
        } else {
            self.go_back();
        }
    }

    fn editor_cover(&mut self, ui: &Ui, art: Rect, editor: &Editor) {
        let white = egui::Color32::WHITE;
        match (&editor.cover, &editor.cover_texture) {
            (CoverEdit::Set(_), Some(texture)) => picture(ui, art, 12.0, texture.id(), white),
            (CoverEdit::Remove, _) => self.cover(ui, art, 0, 12.0, white),
            _ => self.big_cover(ui, art, editor.song, 12.0),
        }
    }

    fn internet_search(&mut self, ui: &mut Ui, editor: &mut Editor, id: SongId) {
        heading(ui, "Find the details online");
        dim(ui, "Sends the title and artist below to iTunes and Deezer.");
        ui.horizontal(|ui| {
            field(ui, "Title", &mut editor.search.0, 260.0);
            field(ui, "Artist", &mut editor.search.1, 220.0);
            ui.vertical(|ui| {
                dim(ui, "");
                ui.add_enabled_ui(!editor.searching && !editor.search.0.trim().is_empty(), |ui| {
                    if button(ui, icons::SEARCH, "Search").clicked() {
                        (editor.searching, editor.matches, editor.details) = (true, None, None);
                        let (title, artist) = editor.search.clone();
                        self.background(move || Msg::Matches(id, online::search(&title, &artist)));
                    }
                });
            });
        });
        if editor.searching {
            ui.spinner();
        }
        if let Some((found, cover, take)) = &mut editor.details {
            let mut apply = false;
            let mut close = false;
            egui::Frame::new().fill(c(ui).bg2).corner_radius(12).inner_margin(14).show(ui, |ui| {
                ui.label("Choose what to use:");
                let or_none = |n: u32| if n == 0 { "nothing found".into() } else { n.to_string() };
                let lines = [
                    ("Title", found.title.clone()),
                    ("Artists", found.artists.join(", ")),
                    ("Album", found.album.clone()),
                    ("Year", or_none(found.year.into())),
                    ("Track number", or_none(found.track)),
                    ("Picture", if cover.is_some() { "yes" } else { "nothing found" }.into()),
                ];
                for ((name, value), on) in lines.iter().zip(take.iter_mut()) {
                    ui.checkbox(on, format!("{name}: {value}"));
                }
                ui.horizontal(|ui| {
                    apply = main_button(ui, icons::CHECK, "Use these").clicked();
                    close = button(ui, icons::CLOSE, "Close").clicked();
                });
            });
            if apply {
                let [title, artists, album, year, track, art] = *take;
                if title && !found.title.is_empty() {
                    editor.fields.title.clone_from(&found.title);
                }
                if artists && !found.artists.is_empty() {
                    editor.artists = found.artists.join(", ");
                }
                if album && !found.album.is_empty() {
                    editor.fields.album.clone_from(&found.album);
                }
                if year && found.year > 0 {
                    editor.year = found.year.to_string();
                }
                if track && found.track > 0 {
                    editor.track = found.track.to_string();
                }
                if let Some(bytes) = cover.take().filter(|_| art) {
                    match super::covers::to_texture(ui.ctx(), &bytes, 500) {
                        Ok(texture) => {
                            editor.cover_texture = Some(texture);
                            editor.cover = CoverEdit::Set(bytes);
                        }
                        Err(e) => self.problem(format!("The picture can't be used: {e:#}")),
                    }
                }
            }
            if apply || close {
                editor.details = None;
            }
            return;
        }
        match &editor.matches {
            Some(Err(problem)) => {
                ui.colored_label(c(ui).red, problem);
            }
            Some(Ok(matches)) if matches.is_empty() => {
                dim(ui, "Nothing found.");
            }
            Some(Ok(matches)) => {
                let mut chosen = None;
                for m in matches {
                    ui.horizontal(|ui| {
                        if button(ui, icons::CHEVRON_RIGHT, "Look").clicked() {
                            chosen = Some(m.clone());
                        }
                        ui.vertical(|ui| {
                            ui.label(format!("{} – {}", m.title, m.artists.join(", ")));
                            let time = format_time(f64::from(m.duration));
                            dim(ui, format!("{} · {time} · {}", m.album, m.source));
                        });
                    });
                }
                if let Some(m) = chosen {
                    editor.searching = true;
                    self.background(move || Msg::Details(id, online::details(m)));
                }
            }
            None => {}
        }
    }
}
