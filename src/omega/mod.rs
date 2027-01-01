//! Omega Downloader: one queue page for YouTube, SoundCloud, Bandcamp and Spotify.
mod engine;
pub mod tools;

use crate::app::{Msg, Post};
use crate::ui::{covers, icons};
use crate::{online, tags};
use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, TextureHandle, UiBuilder, Vec2};
use engine::{Control, Event, Info, Job, Site};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, atomic::AtomicU64, atomic::Ordering};

// Open Video Downloader's dark palette
const BG: Color32 = Color32::from_rgb(0x21, 0x21, 0x21);
const BG_QUEUE: Color32 = Color32::from_rgb(0x29, 0x29, 0x29);
const BG_CONTROL: Color32 = Color32::from_rgb(0x36, 0x36, 0x36);
const GREEN: Color32 = Color32::from_rgb(0x3d, 0x8b, 0x3d);
const RED: Color32 = Color32::from_rgb(0xf0, 0x7a, 0x7a);

enum State {
    Loading,
    Ready,
    Active(f32, String),
    Done(usize),
    Failed(String),
}

struct Item {
    id: u64,
    site: Site,
    url: String,
    playlist: bool,
    format: &'static str,
    info: Info,
    picture: Option<TextureHandle>,
    state: State,
    file: Option<PathBuf>,
    log: Vec<String>,
}

enum Message {
    Info(u64, Result<Info, String>),
    Picture(u64, TextureHandle),
    Event(u64, Event),
    Finished(u64, Result<usize, String>),
}

pub struct Omega {
    site: Site,
    url: String,
    notice: String,
    pub folder: PathBuf,
    /// Format for new cards, one per site in the order of Site::ALL.
    formats: [&'static str; 4],
    playlist: bool,
    subs: bool,
    tags: bool,
    cover: bool,
    items: Vec<Item>,
    /// The download in progress, if any.
    running: Option<Arc<Control>>,
    /// Keep starting cards as they become ready.
    auto: bool,
    log_of: Option<u64>,
    /// Links waiting for their details: card id, site, link, whole playlist.
    lookups: Sender<(u64, Site, String, bool)>,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
    post: Post,
}

impl Omega {
    pub fn new(ctx: &egui::Context, post: Post) -> Self {
        let (sender, receiver) = channel();
        let (lookups, waiting) = channel::<(u64, Site, String, bool)>();
        let waiting = Arc::new(Mutex::new(waiting));
        // Four at a time: each lookup is a yt-dlp process of about 90 MB.
        for _ in 0..4 {
            let (waiting, sender, ctx) = (waiting.clone(), sender.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let next = waiting.lock().unwrap().recv();
                    let Ok((id, site, link, playlist)) = next else { return };
                    let info = engine::fetch_info(site, &link, playlist);
                    let url = info.as_ref().ok().and_then(|i| i.thumbnail.clone());
                    let _ = sender.send(Message::Info(id, info));
                    ctx.request_repaint();
                    let picture = url.map(|u| tags::decode_image(&online::download(&u)?));
                    match picture {
                        Some(Ok(p)) => {
                            let _ = sender.send(Message::Picture(id, covers::upload(&ctx, p.thumbnail(384, 216))));
                            ctx.request_repaint();
                        }
                        Some(Err(e)) => log::info!("No picture for {link}: {e:#}"),
                        None => {}
                    }
                }
            });
        }
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Omega {
            site: Site::YouTube,
            url: String::new(),
            notice: String::new(),
            folder: home.join("Downloads").join("Omega"),
            formats: Site::ALL.map(|s| s.formats()[0]),
            playlist: false,
            subs: false,
            tags: true,
            cover: false,
            items: vec![],
            running: None,
            auto: false,
            log_of: None,
            lookups,
            sender,
            receiver,
            post,
        }
    }

    fn add(&mut self) {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let links: Vec<String> = self.url.split_whitespace().map(str::to_string).collect();
        if let Some(problem) = links.iter().find_map(|l| engine::check_url(self.site, l).err()) {
            self.notice = problem;
            return;
        }
        self.notice.clear();
        self.url.clear();
        for url in links {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let (site, playlist) = (self.site, self.playlist);
            let _ = self.lookups.send((id, site, url.clone(), playlist));
            self.items.push(Item {
                id,
                site,
                playlist,
                format: self.formats[site as usize],
                info: Info { title: url.clone(), ..Default::default() },
                picture: None,
                url,
                state: State::Loading,
                file: None,
                log: vec![],
            });
        }
    }

    /// The Download button: retry failed cards too, then work through the queue one card at a time.
    fn start(&mut self, ctx: &egui::Context) {
        if !tools::ready() {
            self.notice = "The download programs aren't here yet. Try again when they are.".into();
            return;
        }
        self.notice.clear();
        for item in self.items.iter_mut().filter(|i| i.site == self.site) {
            if matches!(item.state, State::Failed(_)) {
                item.state = State::Ready;
            }
        }
        self.auto = true;
        self.start_next(ctx);
    }

    fn start_next(&mut self, ctx: &egui::Context) {
        let Some(item) = self.items.iter_mut().find(|i| i.site == self.site && matches!(i.state, State::Ready)) else {
            self.auto = self.items.iter().any(|i| i.site == self.site && matches!(i.state, State::Loading));
            return;
        };
        item.state = State::Active(0.0, "Starting…".into());
        item.log.clear();
        let job = Job {
            site: item.site,
            url: item.url.clone(),
            format: item.format,
            folder: self.folder.clone(),
            playlist: item.playlist,
            subs: self.subs,
            tags: self.tags,
            cover: self.cover,
        };
        let control = Arc::new(Control::default());
        self.running = Some(control.clone());
        let (id, sender, ctx) = (item.id, self.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = engine::download(&job, &control, &|event| {
                let _ = sender.send(Message::Event(id, event));
                ctx.request_repaint();
            });
            let _ = sender.send(Message::Finished(id, result));
            ctx.request_repaint();
        });
    }

    /// Bassed calls this on every page, so that the queue goes on.
    pub fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.receiver.try_recv() {
            let id = match &message {
                Message::Info(id, _) | Message::Picture(id, _) | Message::Event(id, _) | Message::Finished(id, _) => *id,
            };
            // The card may have been removed while its details were loading.
            let Some(item) = self.items.iter_mut().find(|i| i.id == id) else { continue };
            match message {
                Message::Info(_, Ok(info)) => {
                    item.info = info;
                    item.state = State::Ready;
                }
                Message::Info(_, Err(e)) => {
                    item.log.push(e.clone());
                    item.state = State::Failed(e);
                }
                Message::Picture(_, picture) => item.picture = Some(picture),
                Message::Event(_, Event::Log(line)) => item.log.push(line),
                Message::Event(_, Event::Progress(fraction, text)) => item.state = State::Active(fraction, text),
                Message::Event(_, Event::Saved(path)) => item.file = Some(path),
                Message::Finished(_, result) => {
                    let cancelled = self.running.take().is_some_and(|c| c.is_cancelled());
                    item.state = match result {
                        Ok(saved) => State::Done(saved), // even if Cancel came just too late
                        Err(_) if cancelled => State::Failed("Cancelled".into()),
                        Err(e) => {
                            item.log.push(e.clone());
                            State::Failed(e)
                        }
                    };
                    self.auto &= !cancelled;
                }
            }
        }
        if self.auto && self.running.is_none() {
            self.start_next(ctx);
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let button = Vec2::new(44.0, 36.0);
            let field = egui::TextEdit::singleline(&mut self.url)
                .hint_text(self.site.hint())
                .margin(egui::Margin::symmetric(10, 9))
                .desired_width(ui.available_width() - button.x - 8.0);
            let field = ui.add(field);
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let plus = ui.add(egui::Button::new(RichText::new("+").size(22.0)).min_size(button));
            if plus.on_hover_text("Add to queue").clicked() || entered {
                self.add();
                field.request_focus();
            }
        });
        if !self.notice.is_empty() {
            ui.colored_label(RED, &self.notice);
        }
        let status = tools::status();
        if !status.is_empty() {
            ui.label(status);
        }
    }

    fn side_bar(&mut self, ui: &mut egui::Ui) {
        ui.strong("Website");
        ui.add_enabled_ui(self.running.is_none(), |ui| {
            for site in Site::ALL {
                if ui.radio_value(&mut self.site, site, site.name()).changed() {
                    self.notice.clear();
                    self.auto = false;
                }
            }
        });
        ui.add_space(16.0);
        ui.strong("Options");
        ui.checkbox(&mut self.tags, "Tags and artwork").on_hover_text("Embed them in the file");
        if self.site == Site::YouTube {
            ui.checkbox(&mut self.playlist, "Whole playlist")
                .on_hover_text("When a video link is part of a playlist, add the whole playlist.\nSet this before adding the link.");
            ui.checkbox(&mut self.subs, "English subtitles");
        }
        if self.site == Site::Bandcamp {
            ui.checkbox(&mut self.cover, "Save cover.jpg");
        }
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let mine = || self.items.iter().filter(|i| i.site == self.site);
        let total = mine().count();
        let finished = mine().filter(|i| matches!(i.state, State::Done(_) | State::Failed(_))).count();
        let failed = mine().filter(|i| matches!(i.state, State::Failed(_))).count();
        let active: f32 = mine().map(|i| if let State::Active(f, _) = i.state { f } else { 0.0 }).sum();
        let can_start = mine().any(|i| matches!(i.state, State::Ready | State::Failed(_)));
        let text = match (total, finished) {
            (0, _) => "Ready to download!".to_string(),
            _ if self.running.is_some() => format!("Downloading: {finished} of {total} done"),
            _ if failed > 0 => format!("{} of {total} done, {failed} not completed", finished - failed),
            (_, 0) => format!("{total} in queue"),
            _ => format!("{finished} of {total} done"),
        };
        progress(ui, ((finished - failed) as f32 + active) / total.max(1) as f32, &text, ui.available_width());

        ui.horizontal(|ui| {
            if ui.button(format!("{}  Save to…", icons::FOLDER)).clicked()
                && let Some(folder) = rfd::FileDialog::new().set_directory(&self.folder).pick_folder()
            {
                self.folder = folder;
            }
            let format = &mut self.formats[self.site as usize];
            if format_box(ui, "queue-format", self.site, format).on_hover_text("Format for the whole queue").changed() {
                let waiting = |i: &&mut Item| i.site == self.site && !matches!(i.state, State::Active(..) | State::Done(_));
                self.items.iter_mut().filter(waiting).for_each(|i| i.format = *format);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(control) = &self.running {
                    let label = if control.is_cancelled() { "Cancelling…" } else { "Cancel" };
                    if ui.add_enabled(!control.is_cancelled(), egui::Button::new(label)).clicked() {
                        control.cancel();
                    }
                } else if ui.add_enabled(can_start, egui::Button::new(RichText::new("Download").strong()).fill(GREEN)).clicked() {
                    self.start(ui.ctx());
                }
                if ui.add_enabled(self.running.is_none() && total > 0, egui::Button::new(format!("{}  Clear", icons::DELETE))).clicked() {
                    self.items.retain(|i| i.site != self.site);
                }
            });
        });
        let path = self.folder.join(self.site.name());
        if ui.link(RichText::new(path.display().to_string()).small()).on_hover_text("Open this folder").clicked() {
            match std::fs::create_dir_all(&path) {
                Ok(()) => explorer(&format!("\"{}\"", path.display())),
                Err(e) => self.notice = format!("Can't open that folder: {e}"),
            }
        }
    }

    fn queue(&mut self, ui: &mut egui::Ui) {
        if !self.items.iter().any(|i| i.site == self.site) {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 110.0).max(0.0));
                ui.label(RichText::new(icons::DOWNLOAD).size(90.0));
                ui.label(RichText::new("Your queue is empty").size(28.0).strong());
                ui.label(format!("Add some {} links to get started.", self.site.name()));
            });
            return;
        }
        let mut remove = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for item in self.items.iter_mut().filter(|i| i.site == self.site) {
                ui.push_id(item.id, |ui| {
                    egui::Frame::new().fill(BG).corner_radius(3).inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width().min(700.0));
                        ui.horizontal_top(|ui| {
                            thumbnail(ui, item);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let width = ui.available_width() - 40.0;
                                    ui.scope(|ui| {
                                        ui.set_width(width);
                                        ui.add(egui::Label::new(RichText::new(&item.info.title).strong()).truncate());
                                    });
                                    let idle = !matches!(item.state, State::Active(..));
                                    if ui.add_enabled(idle, egui::Button::new(icons::CLOSE).frame(false)).on_hover_text("Remove").clicked() {
                                        remove = Some(item.id);
                                    }
                                });
                                if card_body(ui, item, &self.post) {
                                    self.log_of = Some(item.id);
                                }
                            });
                        });
                    });
                });
            }
        });
        if let Some(id) = remove {
            self.items.retain(|i| i.id != id);
        }
    }

    fn log_window(&mut self, ctx: &egui::Context) {
        let Some(item) = self.items.iter().find(|i| Some(i.id) == self.log_of) else { return };
        let mut open = true;
        egui::Window::new("Download log").open(&mut open).default_size([620.0, 360.0]).show(ctx, |ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(item.log.join("\n"));
            }
            egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                for line in &item.log {
                    ui.label(RichText::new(line).monospace().small());
                }
            });
        });
        if !open {
            self.log_of = None;
        }
    }
}

/// The part of a card below its title. Returns true when the log was asked for.
fn card_body(ui: &mut egui::Ui, item: &mut Item, post: &Post) -> bool {
    let mut show_log = false;
    match &item.state {
        State::Loading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading details…");
            });
        }
        State::Ready => {
            ui.add(egui::Label::new(&item.info.detail).truncate());
            format_box(ui, "format", item.site, &mut item.format);
        }
        State::Active(fraction, text) => {
            progress(ui, *fraction, text, ui.available_width());
            show_log = ui.button("Show log").clicked();
        }
        State::Done(saved) => {
            ui.label(format!("Done  •  {saved} file{} saved as {}", if *saved == 1 { "" } else { "s" }, item.format));
            ui.horizontal(|ui| {
                if let Some(file) = &item.file {
                    if ui.button("Show in folder").clicked() {
                        explorer(&format!("/select,\"{}\"", file.display()));
                    }
                    if ui.button("Open file").clicked() {
                        post.send(Msg::Open(vec![file.clone()]));
                    }
                }
                show_log = ui.button("Show log").clicked();
            });
        }
        State::Failed(error) => {
            ui.add(egui::Label::new(RichText::new(error).color(RED)).truncate());
            ui.horizontal(|ui| {
                format_box(ui, "format", item.site, &mut item.format);
                show_log = ui.button("Show log").clicked();
            });
        }
    }
    show_log
}

fn thumbnail(ui: &mut egui::Ui, item: &Item) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(192.0, 108.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 3.0, BG_QUEUE);
    match &item.picture {
        Some(picture) => {
            // Fit inside 16:9, so square album art is not stretched or cropped.
            let image = egui::Image::new(picture).fit_to_exact_size(rect.size());
            let size = image.load_and_calc_size(ui, rect.size()).unwrap_or(rect.size());
            image.corner_radius(3).paint_at(ui, Rect::from_center_size(rect.center(), size));
        }
        None => {
            let font = egui::FontId::proportional(18.0);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, item.site.name(), font, Color32::GRAY);
        }
    }
}

fn format_box(ui: &mut egui::Ui, id: &str, site: Site, format: &mut &'static str) -> egui::Response {
    let before = *format;
    let mut response = egui::ComboBox::from_id_salt(id)
        .selected_text(*format)
        .width(140.0)
        .show_ui(ui, |ui| {
            for choice in site.formats() {
                ui.selectable_value(format, choice, choice);
            }
        })
        .response;
    if *format != before {
        response.mark_changed();
    }
    response
}

fn progress(ui: &mut egui::Ui, fraction: f32, text: &str, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 30.0), egui::Sense::hover());
    let mut filled = rect;
    filled.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(rect, 3.0, BG_CONTROL);
    ui.painter().rect_filled(filled, 3.0, GREEN);
    ui.put(rect, egui::Label::new(RichText::new(text).size(13.0)).truncate());
}

fn explorer(argument: &str) {
    // raw_arg: Explorer does not understand the usual quoting of /select,"path"
    let _ = Command::new("explorer").raw_arg(argument).spawn();
}

impl Omega {
    pub fn ui(&mut self, ui: &mut egui::Ui, rect: Rect) {
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            style(ui.style_mut());
            let frame = |fill| egui::Frame::new().fill(fill).inner_margin(14);
            egui::Panel::top("url").frame(frame(BG)).show(ui, |ui| self.top_bar(ui));
            egui::Panel::bottom("controls").frame(frame(BG)).show(ui, |ui| self.bottom_bar(ui));
            egui::Panel::left("sites").frame(frame(BG)).resizable(false).exact_size(180.0).show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side_bar(ui));
            });
            egui::CentralPanel::default().frame(frame(BG_QUEUE)).show(ui, |ui| self.queue(ui));
        });
        self.log_window(ui.ctx());
    }

    /// Asks before a download is lost. False means Bassed should stay open.
    pub fn may_quit(&self) -> bool {
        self.running.is_none()
            || rfd::MessageDialog::new()
                .set_title("Bassed")
                .set_description("Stop the current download and quit?")
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show()
                == rfd::MessageDialogResult::Ok
    }

    pub fn cancel(&self) {
        if let Some(control) = &self.running {
            control.cancel();
        }
    }
}

/// Omega's own look, in Bassed's light theme too.
fn style(style: &mut egui::Style) {
    style.spacing.button_padding = Vec2::new(10.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.visuals = egui::Visuals::dark();
    let v = &mut style.visuals;
    v.panel_fill = BG;
    v.window_fill = BG;
    v.extreme_bg_color = BG_CONTROL;
    v.override_text_color = Some(Color32::WHITE);
    v.selection.bg_fill = GREEN;
    v.widgets.inactive.weak_bg_fill = BG_CONTROL;
    v.widgets.inactive.bg_fill = Color32::from_rgb(0x50, 0x50, 0x50);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link the engine refuses at once, so these tests need no network.
    fn item(id: u64, state: State) -> Item {
        let url = "https://open.spotify.com/nothing".to_string();
        let info = Info::default();
        Item { id, site: Site::Spotify, url, playlist: false, format: "Opus", info, picture: None, state, file: None, log: vec![] }
    }

    fn app(ctx: &egui::Context, items: Vec<Item>) -> Omega {
        Omega { site: Site::Spotify, items, ..Omega::new(ctx, Post::nowhere(ctx)) }
    }

    fn wait(app: &mut Omega, ctx: &egui::Context) {
        for _ in 0..500 {
            app.receive(ctx);
            if app.running.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the download never finished");
    }

    #[test]
    fn queue_continues_after_a_failure_and_waits_for_late_details() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx, vec![item(1, State::Ready), item(2, State::Ready), item(3, State::Loading)]);
        app.auto = true;
        app.start_next(&ctx);
        wait(&mut app, &ctx);
        assert!(app.items[..2].iter().all(|i| matches!(i.state, State::Failed(_))));
        assert!(app.auto && matches!(app.items[2].state, State::Loading));

        app.sender.send(Message::Info(3, Ok(Info::default()))).unwrap();
        app.receive(&ctx);
        assert!(app.running.is_some());
        wait(&mut app, &ctx);
        assert!(!app.auto && matches!(app.items[2].state, State::Failed(_)));
    }

    #[test]
    fn cancel_stops_the_queue_but_keeps_a_finished_file() {
        let ctx = egui::Context::default();
        for (result, done) in [(Err("killed".to_string()), false), (Ok(1), true)] {
            let mut app = app(&ctx, vec![item(1, State::Active(0.5, String::new())), item(2, State::Ready)]);
            let control = Arc::new(Control::default());
            control.cancel();
            (app.auto, app.running) = (true, Some(control));
            app.sender.send(Message::Finished(1, result)).unwrap();
            app.receive(&ctx);
            assert!(app.running.is_none() && matches!(app.items[1].state, State::Ready));
            match &app.items[0].state {
                State::Done(1) => assert!(done),
                State::Failed(text) => assert!(!done && text == "Cancelled"),
                _ => panic!("still active"),
            }
        }
    }
}
