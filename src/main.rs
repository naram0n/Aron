#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
#[rustfmt::skip]
#[allow(clippy::all)] // Close to its own repository.
mod cone;
mod import;
mod library;
#[rustfmt::skip]
#[allow(clippy::all)] // Kept as it is in its own repository.
mod milkdrop;
mod model;
mod noise;
#[rustfmt::skip]
#[allow(clippy::all)] // Close to its own repository.
mod omega;
mod online;
mod queue;
mod scan;
mod store;
mod system;
mod tags;
mod ui;

use std::{fs::File, io::Write, path::PathBuf, sync::Mutex};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct Log(Mutex<File>);

impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata) -> bool {
        // Libraries are only interesting when something is wrong. These two warn about every
        // odd tag and every seek.
        let least = if ["lofty", "symphonia"].iter().any(|l| m.target().starts_with(l)) {
            log::Level::Error
        } else {
            log::Level::Warn
        };
        m.level() <= least || m.target().starts_with("aron")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata())
            && let Ok(mut file) = self.0.lock()
        {
            let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
            let _ = writeln!(file, "{now} {:5} {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

pub fn set_log_level(verbose: bool) {
    log::set_max_level(if verbose { log::LevelFilter::Debug } else { log::LevelFilter::Info });
}

fn start_log(dir: &std::path::Path) {
    let path = dir.join("aron.log");
    // Starts over at 2 MB.
    let fresh = std::fs::metadata(&path).is_ok_and(|m| m.len() > 2_000_000);
    let file = File::options().create(true).write(true).append(!fresh).truncate(fresh).open(path);
    if let Ok(file) = file {
        let _ = log::set_boxed_logger(Box::new(Log(Mutex::new(file))));
        set_log_level(false);
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("{info}");
        before(info);
    }));
}

fn fail(text: &str) -> ! {
    log::error!("{text}");
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Aron")
        .set_description(text)
        .show();
    std::process::exit(1)
}

fn main() {
    // ARON_DATA_DIR keeps test runs away from the real library.
    let dir = std::env::var_os("ARON_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("aron")
    });
    let startup = std::env::args_os().any(|a| a == "--startup");
    let files: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| model::is_audio(p) || cone::is_media(p))
        .filter_map(|p| std::path::absolute(p).ok())
        .collect();
    if system::send_to_running(&dir, &files) {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        fail(&format!("Aron can't use its data folder, {}: {e}", dir.display()));
    }
    start_log(&dir);
    let store = match store::Store::open(&dir) {
        Ok(store) => store,
        Err(e) => fail(&format!("Aron couldn't open your library: {e:#}")),
    };
    let settings: model::Settings = store.meta("settings").unwrap_or_default();
    set_log_level(settings.verbose_logs);
    let hidden = startup && settings.start_hidden;

    let icon = image::load_from_memory(ui::theme::LOGO)
        .map(|i| i.into_rgba8())
        .ok()
        .map(|i| egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Aron")
        .with_inner_size([1280.0, 760.0])
        .with_min_inner_size([720.0, 500.0])
        .with_decorations(false)
        .with_visible(!hidden)
        .with_drag_and_drop(true);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: settings.window.is_none(),
        persist_window: false,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Aron",
        options,
        Box::new(move |cc| {
            ui::theme::install(&cc.egui_ctx);
            let window = match cc.window_handle()?.as_raw() {
                RawWindowHandle::Win32(h) => h.hwnd.get(),
                _ => 0,
            };
            system::round_corners(window);
            if let Some(place) = settings.window {
                system::place_window(window, place);
            }
            if settings.maximized && !hidden {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            let mut app = app::App::new(cc.egui_ctx.clone(), dir, store, window)?;
            app.hidden = hidden;
            app.open_files(files);
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = result {
        fail(&format!("Aron couldn't open its window: {e}"));
    }
}

/// An empty folder for one test.
#[cfg(test)]
fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aron-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
