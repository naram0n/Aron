//! Finds videos in the library folders and gets their thumbnails from Windows.
use super::store::Sort;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::UNIX_EPOCH;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::*;
use windows::core::HSTRING;

pub const VIDEO: [&str; 24] = [
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "asf", "mts", "m2ts", "ts", "mpg", "mpeg", "m2v", "vob", "3gp", "3g2", "divx", "ogv", "flv", "dv", "mod", "mp4v", "hevc",
];
pub const AUDIO: [&str; 9] = ["mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "wma", "ac3"];

pub fn is_kind(path: &Path, kinds: &[&str]) -> bool {
    path.extension().is_some_and(|e| kinds.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// The file name without its ending.
pub fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub modified: u64,
}

impl Item {
    pub fn new(path: PathBuf) -> Self {
        let meta = path.metadata().ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        Self { name: stem(&path), size: meta.map_or(0, |m| m.len()), modified, path }
    }
}

/// Every video below the folders. A folder inside another one counts once.
pub fn scan(folders: &[PathBuf]) -> Vec<Item> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut open: Vec<PathBuf> = folders.to_vec();
    while let Some(dir) = open.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // links are not followed: they can go in circles
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if kind.is_dir() && !hidden {
                open.push(path);
            } else if kind.is_file() && !hidden && is_kind(&path, &VIDEO) {
                found.push(Item::new(path));
            }
        }
    }
    found
}

/// "Episode 2" before "Episode 10", without looking at upper and lower case.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let (mut i, mut j) = (0, 0);
    let number = |s: &[char], from: usize| {
        let end = s[from..].iter().position(|c| !c.is_ascii_digit()).map_or(s.len(), |n| from + n);
        let start = s[from..end].iter().position(|c| *c != '0').map_or(end, |n| from + n);
        (start, end)
    };
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let ((si, ei), (sj, ej)) = (number(&a, i), number(&b, j));
            let order = (ei - si).cmp(&(ej - sj)).then_with(|| a[si..ei].cmp(&b[sj..ej]));
            if order != Ordering::Equal {
                return order;
            }
            (i, j) = (ei, ej);
        } else if a[i] != b[j] {
            return a[i].cmp(&b[j]);
        } else {
            (i, j) = (i + 1, j + 1);
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

pub fn sort(items: &mut [Item], by: Sort) {
    match by {
        Sort::Name => items.sort_by(|a, b| natural(&a.name, &b.name)),
        Sort::Newest => items.sort_by_key(|i| std::cmp::Reverse(i.modified)),
        Sort::Largest => items.sort_by_key(|i| std::cmp::Reverse(i.size)),
    }
}

/// The videos in the same folder, in order: what comes after this one.
pub fn neighbors(path: &Path) -> Vec<PathBuf> {
    let mut items: Vec<Item> = path
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_kind(p, &VIDEO) || p == path)
        .map(|p| Item { name: stem(&p), size: 0, modified: 0, path: p })
        .collect();
    sort(&mut items, Sort::Name);
    items.into_iter().map(|i| i.path).collect()
}

pub struct Picture {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

type Queue = Arc<(Mutex<Vec<PathBuf>>, Condvar)>;

/// Thumbnails made by Windows on two threads, the ones asked for last come first.
pub struct Thumbs {
    queue: Queue,
    done: Receiver<(PathBuf, Option<Picture>)>,
    asked: HashSet<PathBuf>,
    ready: HashMap<PathBuf, (Option<eframe::egui::TextureHandle>, u64)>,
    clock: u64,
}

impl Thumbs {
    const KEEP: usize = 400;

    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let queue: Queue = Default::default();
        let (send, done) = channel();
        for _ in 0..2 {
            let (queue, send, wake) = (queue.clone(), send.clone(), wake.clone());
            std::thread::spawn(move || worker(queue, send, wake));
        }
        Self { queue, done, asked: HashSet::new(), ready: HashMap::new(), clock: 0 }
    }

    pub fn collect(&mut self, ctx: &eframe::egui::Context) {
        self.clock += 1;
        while let Ok((path, picture)) = self.done.try_recv() {
            let texture = picture.map(|p| {
                let image = eframe::egui::ColorImage::from_rgba_unmultiplied(p.size, &p.rgba);
                ctx.load_texture("thumb", image, eframe::egui::TextureOptions::LINEAR)
            });
            self.asked.remove(&path);
            self.ready.insert(path, (texture, self.clock));
        }
        if self.ready.len() > Self::KEEP {
            let mut ages: Vec<u64> = self.ready.values().map(|v| v.1).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() - Self::KEEP * 3 / 4];
            self.ready.retain(|_, v| v.1 >= limit);
        }
    }

    pub fn get(&mut self, path: &Path) -> Option<eframe::egui::TextureHandle> {
        if let Some((texture, used)) = self.ready.get_mut(path) {
            *used = self.clock;
            return texture.clone();
        }
        if self.asked.insert(path.to_path_buf()) {
            self.queue.0.lock().unwrap().push(path.to_path_buf());
            self.queue.1.notify_one();
        }
        None
    }

    /// Scrolled past: what is still waiting is no longer wanted.
    pub fn forget_waiting(&mut self) {
        for path in self.queue.0.lock().unwrap().drain(..) {
            self.asked.remove(&path);
        }
    }
}

fn worker(queue: Queue, send: Sender<(PathBuf, Option<Picture>)>, wake: Arc<dyn Fn() + Send + Sync>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
    loop {
        let path = {
            let mut waiting = queue.0.lock().unwrap();
            loop {
                match waiting.pop() {
                    Some(path) => break path,
                    None => waiting = queue.1.wait(waiting).unwrap(),
                }
            }
        };
        let picture = thumbnail(&path).or_else(|_| crate::cone::preview::still(&path)).ok();
        if send.send((path, picture)).is_err() {
            return;
        }
        wake();
    }
}

pub fn thumbnail(path: &Path) -> windows::core::Result<Picture> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let bitmap = factory.GetImage(SIZE { cx: 480, cy: 270 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)?;
        let mut info = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _));
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        let mut header = BITMAPINFO::default();
        header.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let screen = GetDC(None);
        let lines = GetDIBits(screen, bitmap, 0, h as u32, Some(rgba.as_mut_ptr() as *mut _), &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        let _ = DeleteObject(bitmap.into());
        if lines == 0 || w == 0 {
            return Err(windows::core::Error::from_thread());
        }
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        Ok(Picture { size: [w as usize, h as usize], rgba })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_sort_like_people_count() {
        let mut names = ["Show 10", "show 2", "Show 1", "Show 002b", "Another"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["Another", "Show 1", "show 2", "Show 002b", "Show 10"]);
        assert_eq!(natural("a", "A"), Ordering::Equal);
        assert_eq!(natural("a99999999999999999999999", "a100000000000000000000000"), Ordering::Less);
    }

    /// See `player::tests::formats`.
    #[test]
    #[ignore = "needs media files"]
    fn thumbnails() {
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        for file in std::fs::read_dir(std::env::var("CONE_MEDIA").unwrap()).unwrap().flatten().map(|e| e.path()).filter(|p| is_kind(p, &VIDEO)) {
            let (windows, own) = (thumbnail(&file), crate::cone::preview::still(&file));
            let average = |p: &Picture, fx: f32, fy: f32| {
                let at = ((p.size[1] as f32 * fy) as usize * p.size[0] + (p.size[0] as f32 * fx) as usize) * 4;
                p.rgba[at..at + 3].iter().map(|v| *v as i32).collect::<Vec<_>>()
            };
            // both ways must show about the same picture, the same way up
            let mut far = 0;
            if let (Ok(a), Ok(b)) = (&windows, &own) {
                for i in 0..81 {
                    let (x, y) = (0.05 + (i % 9) as f32 * 0.11, 0.05 + (i / 9) as f32 * 0.11);
                    far += (average(a, x, y).iter().zip(average(b, x, y)).map(|(a, b)| (a - b).abs()).sum::<i32>() > 120) as i32;
                }
                assert!((a.size[0] > a.size[1]) == (b.size[0] > b.size[1]));
            }
            assert!(far < 30, "{} looks different", file.display());
            println!("{:<20} Windows {:?}, own {:?}, {far} of 81 points differ", file.file_name().unwrap().to_string_lossy(), windows.map(|p| p.size), own.as_ref().map(|p| p.size));
            assert!(own.is_ok() || file.ends_with("broken.mp4"));
        }
    }

    #[test]
    fn scan_finds_each_video_once() {
        let root = std::env::temp_dir().join(format!("cone-scan-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/.hidden")).unwrap();
        for file in ["one.MP4", "a/two.mkv", "a/notes.txt", "a/.hidden/three.mp4"] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        let mut items = scan(&[root.clone(), root.join("a")]);
        sort(&mut items, Sort::Name);
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(neighbors(&root.join("one.MP4")), [root.join("one.MP4")]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
