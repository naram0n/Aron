//! The settings page.

use std::{path::PathBuf, time::Instant};

use eframe::egui::{self, ScrollArea, Ui};

use super::{icons, widgets::*};
use crate::{
    app::{Action, App, Dialog, Mode},
    model::*,
    system,
};

pub fn nora_folder() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("nora");
    dir.join("songs.json").exists().then_some(dir)
}

fn section(ui: &mut Ui, glyph: &str, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let color = c(ui).accent;
        ui.label(egui::RichText::new(glyph).font(super::theme::icon(20.0)).color(color));
        ui.label(egui::RichText::new(name).font(super::theme::semibold(17.0)).color(color));
    });
    egui::Frame::new().fill(c(ui).bg2.gamma_multiply(0.6)).corner_radius(12).inner_margin(16).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width() - 10.0);
            add(ui);
        },
    );
}

impl App {
    pub fn settings_page(&mut self, ui: &mut Ui) {
        title(ui, "Settings");
        ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| {
            section(ui, icons::PALETTE, "Look", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (theme, glyph, name) in [
                        (ThemeChoice::Light, icons::LIGHT_MODE, "Light"),
                        (ThemeChoice::Dark, icons::DARK_MODE, "Dark"),
                        (ThemeChoice::System, icons::BRIGHTNESS_AUTO, "Same as Windows"),
                    ] {
                        let on = self.settings.theme == theme;
                        let r =
                            if on { main_button(ui, glyph, name) } else { button(ui, glyph, name) };
                        if r.clicked() {
                            self.settings.theme = theme;
                        }
                    }
                });
                let s = &mut self.settings;
                check(ui, &mut s.background_art, "Show pictures in the background of pages");
                check(
                    ui,
                    &mut s.artist_art_in_player,
                    "Show the artist's picture next to the player",
                );
                check(ui, &mut s.track_numbers, "Show track numbers in albums");
                check(ui, &mut s.playlist_collage, "Make playlist pictures from their songs");
                ui.add_enabled_ui(s.playlist_collage, |ui| {
                    check(ui, &mut s.shuffle_collage, "Pick those songs at random");
                });
                check(ui, &mut s.reduced_motion, "Turn off animations");
                check(ui, &mut s.reduced_motion_on_battery, "Turn off animations on battery power");
                ui.horizontal(|ui| {
                    ui.label("Page to start with");
                    choice(
                        ui,
                        "Page to start with",
                        &mut s.start_page,
                        &[
                            (StartPage::Songs, "Songs"),
                            (StartPage::Search, "Search"),
                            (StartPage::Playlists, "Playlists"),
                            (StartPage::Folders, "Folders"),
                            (StartPage::Artists, "Artists"),
                            (StartPage::Albums, "Albums"),
                        ],
                    );
                });
            });

            section(ui, icons::PLAY_ARROW, "Playback", |ui| {
                check(
                    ui,
                    &mut self.settings.show_remaining,
                    "Show the time that's left instead of the length",
                );
                ui.horizontal(|ui| {
                    ui.label("Speed");
                    let mut speed = self.settings.speed;
                    let slider = egui::Slider::new(&mut speed, 0.25..=4.0)
                        .step_by(0.05)
                        .logarithmic(true)
                        .fixed_decimals(2)
                        .suffix("×")
                        .update_while_editing(false);
                    let r = ui.add(slider);
                    // Every change restarts the decoder, so wait for the end of a drag.
                    let id = ui.scope_id().with("speed");
                    if r.dragged() {
                        ui.data_mut(|d| d.insert_temp(id, speed));
                    } else if r.drag_stopped() {
                        self.set_speed(ui.data(|d| d.get_temp(id)).unwrap_or(speed));
                    } else if r.changed() {
                        self.set_speed(speed);
                    }
                    if self.settings.speed != 1.0
                        && button(ui, icons::RESTART_ALT, "Normal").clicked()
                    {
                        self.set_speed(1.0);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Scrolling on the song's bar jumps");
                    choice(
                        ui,
                        "Seconds per scroll",
                        &mut self.settings.seek_step,
                        &[
                            (1.0, "1 second"),
                            (2.5, "2.5 seconds"),
                            (5.0, "5 seconds"),
                            (10.0, "10 seconds"),
                            (15.0, "15 seconds"),
                            (20.0, "20 seconds"),
                        ],
                    );
                });
                check(ui, &mut self.settings.keep_awake, "Keep the screen on while music plays");
            });

            section(ui, icons::OPEN_IN_FULL, "Window", |ui| {
                if check(ui, &mut self.settings.start_with_windows, "Start Bassed with Windows")
                    && let Err(e) = system::start_with_windows(self.settings.start_with_windows)
                {
                    self.settings.start_with_windows = !self.settings.start_with_windows;
                    self.problem(format!("Windows didn't allow that: {e:#}"));
                }
                ui.add_enabled_ui(self.settings.start_with_windows, |ui| {
                    check(ui, &mut self.settings.start_hidden, "Start hidden in the tray");
                });
                check(
                    ui,
                    &mut self.settings.close_to_tray,
                    "Keep playing in the tray when the window is closed",
                );
                if check(
                    ui,
                    &mut self.settings.mini_on_top,
                    "Keep the mini player above other windows",
                ) {
                    self.apply_on_top();
                }
                ui.horizontal(|ui| {
                    if button(ui, icons::PICTURE_IN_PICTURE_ALT, "Open the mini player").clicked() {
                        self.set_mode(Mode::Mini);
                    }
                    if button(ui, icons::KEYBOARD, "Keyboard shortcuts").clicked() {
                        self.dialog = Some(Dialog::Shortcuts);
                    }
                });
            });

            section(ui, icons::STORAGE, "Library and data", |ui| {
                self.storage(ui);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!self.scan.running, |ui| {
                        if button(ui, icons::SYNC, "Look for changes").clicked() {
                            self.rescan(false, true);
                        }
                        if button(ui, icons::REFRESH, "Read every song again").clicked() {
                            self.rescan(true, true);
                        }
                    });
                    if button(ui, icons::UPLOAD, "Export app data").clicked() {
                        self.export_data();
                    }
                    if button(ui, icons::DOWNLOAD, "Import app data").clicked() {
                        let post = self.post();
                        std::thread::spawn(move || {
                            let picked = rfd::FileDialog::new()
                                .add_filter("Bassed data", &["bassed", "aron"])
                                .pick_file();
                            if let Some(path) = picked {
                                let data = crate::import::read_backup(&path);
                                post.send(crate::app::Msg::Imported(data, false));
                            }
                        });
                    }
                    if let Some(nora) = nora_folder()
                        && button(ui, icons::DOWNLOAD, "Import from Nora").clicked()
                    {
                        self.import_from(nora);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if button(ui, icons::HISTORY, "Clear listening history").clicked() {
                        self.ask(Action::ClearHistory);
                    }
                    if danger_button(ui, icons::RESTART_ALT, "Reset Bassed").clicked() {
                        self.ask(Action::Reset);
                    }
                });
            });

            section(ui, icons::INFO, "About", |ui| {
                ui.label(format!("Bassed {}", env!("CARGO_PKG_VERSION")));
                dim(ui, "Media Player");
                dim(ui, "Based on Nora by Sandakan Nipunajith, under the MIT licence.");
                dim(ui, "Uses Futura if installed, the Poppins font (OFL) and Google's Material Symbols (Apache 2.0).");
                if check(ui, &mut self.settings.verbose_logs, "Write detailed logs") {
                    crate::set_log_level(self.settings.verbose_logs);
                }
                ui.horizontal(|ui| {
                    if button(ui, icons::OPEN_IN_NEW, "Open the log file").clicked() {
                        system::open(&self.dir.join("bassed.log"));
                    }
                    if button(ui, icons::FOLDER_OPEN, "Open the data folder").clicked() {
                        system::open(&self.dir);
                    }
                });
                ui.collapsing("Licence", |ui| {
                    ui.add(
                        egui::Label::new(include_str!("../../LICENSE.txt")).wrap().selectable(true),
                    );
                    heading(ui, "MilkDrop");
                    let milkdrop = include_str!("../milkdrop/LICENSE");
                    ui.add(egui::Label::new(milkdrop).wrap().selectable(true));
                });
            });
            ui.add_space(20.0);
        });
    }

    fn storage(&mut self, ui: &mut Ui) {
        if self.view.sizes.is_none_or(|s| s.0.elapsed().as_secs() > 10) {
            let size = |name| std::fs::metadata(self.dir.join(name)).map_or(0, |m| m.len());
            let disk = system::disk_space(&self.dir);
            self.view.sizes = Some((Instant::now(), size("library.db"), size("covers.db"), disk));
        }
        let Some((_, library, covers, disk)) = self.view.sizes else { return };
        ui.label(format!(
            "{}, {}, {}, {}",
            count(self.lib.songs.len(), "song"),
            count(self.lib.artists.len(), "artist"),
            count(self.lib.albums.len(), "album"),
            count(self.lib.playlists.len(), "playlist"),
        ));
        dim(
            ui,
            format!("Library: {} · Small covers: {}", format_size(library), format_size(covers)),
        );
        if let Some((free, total)) = disk {
            dim(ui, format!("{} free of {} on this drive", format_size(free), format_size(total)));
        }
    }
}
