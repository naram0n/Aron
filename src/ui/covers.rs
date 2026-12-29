//! Pictures on the graphics card. They're decoded on other threads, only while visible, and
//! dropped again when too many pile up.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, mpsc},
};

use anyhow::Result;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::{DynamicImage, imageops::FilterType};

use crate::{model::SongId, store::Covers, tags};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// For rows.
    Small(u64),
    /// For cards.
    Large(u64),
    /// For backgrounds.
    Blur(u64),
    /// The full picture from the song file.
    Full(SongId),
}

struct Slot {
    texture: Option<TextureHandle>,
    ready: bool,
    used: u64,
}

struct Jobs {
    /// None once the app is closing.
    waiting: Mutex<Option<Vec<(Key, PathBuf)>>>,
    arrived: Condvar,
}

pub struct Textures {
    slots: HashMap<Key, Slot>,
    jobs: Arc<Jobs>,
    results: mpsc::Receiver<(Key, Option<TextureHandle>)>,
    frame: u64,
    /// Bytes of texture memory to stay under.
    budget: usize,
}

impl Textures {
    pub fn new(ctx: Context, covers: Covers) -> Self {
        let jobs =
            Arc::new(Jobs { waiting: Mutex::new(Some(Vec::new())), arrived: Condvar::new() });
        let (tx, results) = mpsc::channel();
        for _ in 0..4 {
            let (jobs, tx, ctx, covers) = (jobs.clone(), tx.clone(), ctx.clone(), covers.clone());
            std::thread::spawn(move || {
                loop {
                    let mut waiting = jobs.waiting.lock().unwrap();
                    // Newest first: that's what is on screen now.
                    let (key, path) = loop {
                        let Some(list) = waiting.as_mut() else { return };
                        match list.pop() {
                            Some(job) => break job,
                            None => waiting = jobs.arrived.wait(waiting).unwrap(),
                        }
                    };
                    drop(waiting);
                    if tx.send((key, load(&ctx, &covers, key, &path))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { slots: HashMap::new(), jobs, results, frame: 0, budget: 96 << 20 }
    }

    /// Call once per frame.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        while let Ok((key, texture)) = self.results.try_recv() {
            // Missing when the picture was replaced meanwhile.
            if let Some(slot) = self.slots.get_mut(&key) {
                (slot.texture, slot.ready) = (texture, true);
            }
        }
        // Scrolled past before they were loaded.
        let (slots, frame) = (&mut self.slots, self.frame);
        if let Some(list) = self.jobs.waiting.lock().unwrap().as_mut() {
            list.retain(|(key, _)| {
                let wanted = slots.get(key).is_some_and(|s| s.used + 2 >= frame);
                if !wanted {
                    slots.remove(key);
                }
                wanted
            });
        }
        let size = |s: &Slot| s.texture.as_ref().map_or(0, |t| t.byte_size());
        let mut total: usize = self.slots.values().map(size).sum();
        if total > self.budget {
            let mut old: Vec<(u64, Key, usize)> = self
                .slots
                .iter()
                .filter(|(_, s)| s.ready && s.used + 2 < self.frame)
                .map(|(k, s)| (s.used, *k, size(s)))
                .collect();
            old.sort_unstable_by_key(|o| o.0);
            for (_, key, bytes) in old {
                if total <= self.budget * 3 / 4 {
                    break;
                }
                total -= bytes;
                self.slots.remove(&key);
            }
        }
    }

    /// None while it loads, or when there is no such picture.
    pub fn get(&mut self, key: Key) -> Option<TextureHandle> {
        self.get_from(key, PathBuf::new)
    }

    pub fn get_from(&mut self, key: Key, path: impl FnOnce() -> PathBuf) -> Option<TextureHandle> {
        if matches!(key, Key::Small(0) | Key::Large(0) | Key::Blur(0)) {
            return None;
        }
        let slot = self.slots.entry(key).or_insert_with(|| {
            if let Some(list) = self.jobs.waiting.lock().unwrap().as_mut() {
                list.push((key, path()));
            }
            self.jobs.arrived.notify_one();
            Slot { texture: None, ready: false, used: 0 }
        });
        slot.used = self.frame;
        slot.texture.clone()
    }

    pub fn forget_song(&mut self, id: SongId) {
        self.slots.remove(&Key::Full(id));
    }
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

impl Drop for Textures {
    fn drop(&mut self) {
        *self.jobs.waiting.lock().unwrap() = None;
        self.jobs.arrived.notify_all();
    }
}

fn load(ctx: &Context, covers: &Covers, key: Key, path: &std::path::Path) -> Option<TextureHandle> {
    let stored = |id| {
        // The scan may have announced the song a moment before its cover was saved.
        covers.get(id).or_else(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            covers.get(id)
        })
    };
    let image = match key {
        Key::Small(id) => tags::decode_image(&stored(id)?).ok()?.thumbnail_exact(96, 96),
        Key::Large(id) => tags::decode_image(&stored(id)?).ok()?,
        Key::Blur(id) => tags::decode_image(&stored(id)?)
            .ok()?
            .thumbnail_exact(24, 24)
            .blur(1.6)
            .resize_exact(96, 96, FilterType::CatmullRom),
        Key::Full(_) => {
            let image = tags::decode_image(&tags::read_cover(path)?).ok()?;
            square(image, 900)
        }
    };
    Some(upload(ctx, image))
}

fn square(image: DynamicImage, max: u32) -> DynamicImage {
    let side = image.width().min(image.height());
    let (x, y) = ((image.width() - side) / 2, (image.height() - side) / 2);
    let image = image.crop_imm(x, y, side, side);
    if side > max { image.resize_exact(max, max, FilterType::CatmullRom) } else { image }
}

pub fn upload(ctx: &Context, image: DynamicImage) -> TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let pixels = ColorImage::from_rgba_unmultiplied(size, &image.into_rgba8());
    let options = TextureOptions {
        mipmap_mode: Some(eframe::egui::TextureFilter::Linear),
        ..TextureOptions::LINEAR
    };
    ctx.load_texture("cover", pixels, options)
}

pub fn to_texture(ctx: &Context, bytes: &[u8], max: u32) -> Result<TextureHandle> {
    Ok(upload(ctx, square(tags::decode_image(bytes)?, max)))
}
