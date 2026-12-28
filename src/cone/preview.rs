//! The small picture above the seek bar. A second reader on its own thread; only the newest wish counts.
use super::library::Picture;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, Interface, Result};

pub struct Preview {
    wish: Sender<(PathBuf, f64)>,
    done: Receiver<(PathBuf, f64, Picture)>,
    asked: Option<(PathBuf, f64)>,
    pub shown: Option<(PathBuf, f64, eframe::egui::TextureHandle)>,
}

impl Preview {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (wish, wishes) = channel::<(PathBuf, f64)>();
        let (send, done) = channel();
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
                    return;
                }
            }
            let mut open: Option<(PathBuf, Option<Reader>)> = None;
            while let Ok(mut next) = wishes.recv() {
                while let Ok(newer) = wishes.try_recv() {
                    next = newer;
                }
                let (path, time) = next;
                if open.as_ref().is_none_or(|o| o.0 != path) {
                    open = Some((path.clone(), Reader::open(&path).ok()));
                }
                let reader = open.as_ref().and_then(|o| o.1.as_ref());
                if let Some(picture) = reader.and_then(|r| r.picture(time).ok()) {
                    if send.send((path, time, picture)).is_err() {
                        return;
                    }
                    wake();
                }
            }
        });
        Self { wish, done, asked: None, shown: None }
    }

    /// The nearest picture there is; asks for a better one.
    pub fn get(&mut self, ctx: &eframe::egui::Context, path: &Path, time: f64) -> Option<eframe::egui::TextureHandle> {
        while let Ok((path, time, p)) = self.done.try_recv() {
            let image = eframe::egui::ColorImage::from_rgba_unmultiplied(p.size, &p.rgba);
            self.shown = Some((path, time, ctx.load_texture("preview", image, eframe::egui::TextureOptions::LINEAR)));
        }
        // whole seconds: a picture per pixel of mouse movement helps nobody
        let wish = (path.to_path_buf(), time.floor());
        if self.asked.as_ref() != Some(&wish) {
            let _ = self.wish.send(wish.clone());
            self.asked = Some(wish);
        }
        self.shown.as_ref().filter(|s| s.0 == path).map(|s| s.2.clone())
    }
}

/// A picture from a few seconds in, for files Windows has no thumbnail for.
pub fn still(path: &Path) -> Result<Picture> {
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
    let reader = Reader::open(path)?;
    reader.picture(5.0).or_else(|_| reader.picture(0.0))
}

struct Reader {
    reader: IMFSourceReader,
    size: [usize; 2],
    stride: i32,
    /// Quarter turns to the right that phones ask for.
    turns: u32,
}

/// A quarter to the right.
fn turn(from: Picture) -> Picture {
    let [w, h] = from.size;
    let mut rgba = Vec::with_capacity(from.rgba.len());
    for y in 0..w {
        for x in 0..h {
            let at = ((h - 1 - x) * w + y) * 4;
            rgba.extend_from_slice(&from.rgba[at..at + 4]);
        }
    }
    Picture { size: [h, w], rgba }
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Reader {
    fn open(path: &Path) -> Result<Self> {
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.unwrap();
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let stream = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &HSTRING::from(path))?;
            let reader = MFCreateSourceReaderFromByteStream(&stream, &attributes)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let turns = reader.GetNativeMediaType(VIDEO, 0)?.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0) / 90 % 4;
            let kind = MFCreateMediaType()?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &kind)?;
            let kind = reader.GetCurrentMediaType(VIDEO)?;
            let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let size = [(size >> 32) as usize, size as u32 as usize];
            let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(size[0] as i32 * 4, |s| s as i32);
            Ok(Self { reader, size, stride, turns })
        }
    }

    fn picture(&self, time: f64) -> Result<Picture> {
        unsafe {
            self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((time * 1e7) as i64))?;
            // the first picture after the jump is the nearest complete one
            let (mut sample, mut flags) = (None, 0);
            for _ in 0..50 {
                self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                if sample.is_some() {
                    break;
                }
            }
            let sample: IMFSample = sample.ok_or(MF_E_END_OF_STREAM)?;
            let [w, h] = self.size;
            let (mut first, mut pitch) = (std::ptr::null_mut(), self.stride);
            let plain = sample.ConvertToContiguousBuffer()?;
            let flat = plain.cast::<IMF2DBuffer>().ok();
            if let Some(flat) = &flat {
                flat.Lock2D(&mut first, &mut pitch)?;
            } else {
                let mut length = 0;
                plain.Lock(&mut first, None, Some(&mut length))?;
                if (length as usize) < pitch.unsigned_abs() as usize * h {
                    plain.Unlock()?;
                    return Err(MF_E_BUFFERTOOSMALL.into());
                }
                if pitch < 0 {
                    // the last line comes first
                    first = first.offset((h as isize - 1) * -pitch as isize);
                }
            }
            let width = w.min(504);
            let height = (h * width / w).max(1);
            let mut rgba = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                let row = first.offset((y * h / height) as isize * pitch as isize);
                for x in 0..width {
                    let p = row.add(x * w / width * 4);
                    rgba.extend_from_slice(&[*p.add(2), *p.add(1), *p, 255]);
                }
            }
            match &flat {
                Some(flat) => flat.Unlock2D()?,
                None => plain.Unlock()?,
            }
            Ok((0..self.turns).fold(Picture { size: [width, height], rgba }, |p, _| turn(p)))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn turns_right() {
        let pixel = |v: u8| [v; 4];
        // 1 2 3      4 1
        // 4 5 6  ->  5 2
        //            6 3
        let picture = super::turn(super::Picture { size: [3, 2], rgba: [1, 2, 3, 4, 5, 6].map(pixel).concat() });
        assert_eq!((picture.size, picture.rgba), ([2, 3], [4, 1, 5, 2, 6, 3].map(pixel).concat()));
    }
}
