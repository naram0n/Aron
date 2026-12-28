//! Playback through Windows' own media engine (Media Foundation).
use super::audio::{Effects, Transform};
use super::gfx::{Adjust, Gfx, Texture};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{RECT, S_OK};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::{BSTR, HSTRING, Interface, Result, implement};

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    File(PathBuf),
    Url(String),
}

impl Source {
    pub fn title(&self) -> String {
        match self {
            Source::File(path) => path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
            Source::Url(url) => url.clone(),
        }
    }
    pub fn path(&self) -> Option<&Path> {
        if let Source::File(path) = self { Some(path) } else { None }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Track {
    pub stream: u32,
    pub name: String,
    pub on: bool,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Loaded,
    Ended,
    Failed(String),
}

#[implement(IMFMediaEngineNotify)]
struct Notify {
    events: Sender<(u32, usize)>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, param: usize, _: u32) -> Result<()> {
        // the time goes by without telling: the window asks for it when it draws
        if event != MF_MEDIA_ENGINE_EVENT_TIMEUPDATE.0 as u32 {
            let _ = self.events.send((event, param));
            (self.wake)();
        }
        Ok(())
    }
}

/// Asks for new pictures on a thread of its own, so the window is drawn when there is one and not at every
/// refresh of the screen.
#[derive(Default)]
struct Watch {
    on: AtomicBool,
    end: AtomicBool,
    fresh: AtomicBool,
}

struct Shared(IMFMediaEngineEx);
// Windows' media engine may be called from any thread
unsafe impl Send for Shared {}

impl Watch {
    fn run(&self, engine: Shared, wake: Arc<dyn Fn() + Send + Sync>) {
        let engine = engine;
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        while !self.end.load(Relaxed) {
            if !self.on.load(Relaxed) {
                std::thread::park();
                continue;
            }
            let mut time = 0;
            // the raw call: only S_OK means a new picture, S_FALSE looks like success otherwise
            if unsafe { (Interface::vtable(&engine.0).base__.OnVideoStreamTick)(engine.0.as_raw(), &mut time) } == S_OK {
                self.fresh.store(true, Relaxed);
                wake();
            }
            if unsafe { engine.0.IsPaused().as_bool() || DwmFlush().is_err() } {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

pub struct Player {
    watch: Arc<Watch>,
    watcher: Option<std::thread::JoinHandle<()>>,
    engine: IMFMediaEngineEx,
    events: Receiver<(u32, usize)>,
    effects: Arc<Mutex<Effects>>,
    _manager: IMFDXGIDeviceManager,
    frame: Option<Texture>,
    adjusted: Option<Texture>,
    pub adjust: Adjust,
    last_adjust: Adjust,
    pub source: Option<Source>,
    pub loaded: bool,
    pub buffering: bool,
    pub rate: f64,
    start_at: f64,
    /// A new picture size: the texture the window knows is gone.
    pub picture_changed: bool,
}

impl Player {
    pub fn new(device: &ID3D11Device, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            // without it only this one kind of sound is missing
            let _ = crate::cone::audio::register_dolby();
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;
            let (send, events) = channel();
            let notify: IMFMediaEngineNotify = Notify { events: send, wake: wake.clone() }.into();
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 4)?;
            let attributes = attributes.unwrap();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &attributes)?.cast()?;
            engine.EnableTimeUpdateTimer(false)?;
            engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
            let watch = Arc::<Watch>::default();
            let watcher = std::thread::spawn({
                let (watch, engine) = (watch.clone(), Shared(engine.clone()));
                move || watch.run(engine, wake)
            });
            Ok(Self {
                watch,
                watcher: Some(watcher),
                engine,
                events,
                effects: Default::default(),
                _manager: manager,
                frame: None,
                adjusted: None,
                adjust: Adjust::default(),
                last_adjust: Adjust::default(),
                source: None,
                loaded: false,
                buffering: false,
                rate: 1.0,
                start_at: 0.0,
                picture_changed: false,
            })
        }
    }

    pub fn open(&mut self, source: Source, start_at: f64) -> Result<()> {
        (self.loaded, self.buffering, self.start_at) = (false, true, start_at);
        (self.frame, self.adjusted, self.picture_changed) = (None, None, true);
        self.source = Some(source.clone());
        while self.events.try_recv().is_ok() {}
        unsafe {
            self.engine.RemoveAllEffects()?;
            // optional: without it only the equalizer, the delay and volume over 100 % are missing
            self.engine.InsertAudioEffect(&Transform::effects(self.effects.clone()), true)?;
            match &source {
                Source::File(path) => {
                    // as a stream: a name with # or % is no web address
                    let name = HSTRING::from(path.as_path());
                    let stream = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &name)?;
                    self.engine.SetSourceFromByteStream(&stream, &BSTR::from_wide(&name))?;
                }
                Source::Url(url) => self.engine.SetSource(&BSTR::from(url.as_str()))?,
            }
            self.engine.SetDefaultPlaybackRate(self.rate)?;
            self.engine.Play()?;
        }
        self.watch.fresh.store(false, Relaxed);
        self.watch.on.store(true, Relaxed);
        self.watcher.as_ref().unwrap().thread().unpark();
        Ok(())
    }

    pub fn close(&mut self) {
        self.watch.on.store(false, Relaxed);
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.SetSource(&BSTR::new());
        }
        while self.events.try_recv().is_ok() {}
        (self.source, self.loaded, self.buffering, self.frame, self.adjusted, self.picture_changed) = (None, false, false, None, None, true);
    }

    /// What happened since the last call.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        while let Ok((event, param)) = self.events.try_recv() {
            if self.source.is_none() {
                continue;
            }
            match MF_MEDIA_ENGINE_EVENT(event as i32) {
                MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => {
                    self.loaded = true;
                    if self.start_at > 0.0 {
                        self.seek(self.start_at);
                    }
                    self.set_rate(self.rate);
                    out.push(Event::Loaded);
                }
                MF_MEDIA_ENGINE_EVENT_FORMATCHANGE => (self.frame, self.adjusted, self.picture_changed) = (None, None, true),
                MF_MEDIA_ENGINE_EVENT_ENDED => out.push(Event::Ended),
                MF_MEDIA_ENGINE_EVENT_WAITING | MF_MEDIA_ENGINE_EVENT_BUFFERINGSTARTED => self.buffering = true,
                MF_MEDIA_ENGINE_EVENT_PLAYING | MF_MEDIA_ENGINE_EVENT_CANPLAY | MF_MEDIA_ENGINE_EVENT_BUFFERINGENDED | MF_MEDIA_ENGINE_EVENT_SEEKED => self.buffering = false,
                MF_MEDIA_ENGINE_EVENT_ERROR => {
                    self.buffering = false;
                    out.push(Event::Failed(
                        match MF_MEDIA_ENGINE_ERR(param as i32) {
                            // Windows gives the same number for a wrong address, no connection and a web page
                            MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED if matches!(self.source, Some(Source::Url(_))) => {
                                "There is no stream at this address that Windows can play. It has to lead straight to a video or radio stream, not to a web page."
                            }
                            MF_MEDIA_ENGINE_ERR_NETWORK => "The network stream can't be reached.",
                            MF_MEDIA_ENGINE_ERR_DECODE => "The file is damaged, or Windows can't decode it.",
                            MF_MEDIA_ENGINE_ERR_ENCRYPTED => "The file is copy-protected.",
                            _ => "Windows has no decoder for this file.",
                        }
                        .to_owned(),
                    ));
                }
                _ => {}
            }
        }
        out
    }

    /// Fetches the picture for now. True when there is a new one.
    pub fn update(&mut self, gfx: &mut Gfx) -> Result<bool> {
        if !self.loaded || !self.has_video() {
            return Ok(false);
        }
        let mut fresh = false;
        unsafe {
            if self.watch.fresh.swap(false, Relaxed) {
                if self.frame.is_none() {
                    let (mut w, mut h) = (0, 0);
                    self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
                    if w == 0 || h == 0 {
                        return Ok(false);
                    }
                    self.frame = Some(gfx.texture([w, h])?);
                    self.adjusted = None;
                    self.picture_changed = true;
                }
                let frame = self.frame.as_ref().unwrap();
                let all = RECT { left: 0, top: 0, right: frame.size[0] as i32, bottom: frame.size[1] as i32 };
                self.engine.TransferVideoFrame(&frame.texture, None, &all, None)?;
                fresh = true;
            }
        }
        let Some(frame) = &self.frame else { return Ok(false) };
        if self.adjust == Adjust::default() {
            self.picture_changed |= self.adjusted.take().is_some();
        } else {
            if self.adjusted.is_none() {
                self.adjusted = Some(gfx.texture(frame.size)?);
                self.picture_changed = true;
            }
            if fresh || self.picture_changed || self.last_adjust != self.adjust {
                gfx.adjust(frame, self.adjusted.as_ref().unwrap(), self.adjust)?;
                fresh = true;
            }
        }
        self.last_adjust = self.adjust;
        Ok(fresh)
    }

    pub fn picture(&self) -> Option<&Texture> {
        self.adjusted.as_ref().or(self.frame.as_ref())
    }

    /// Width divided by height, as the video wants to be shown.
    pub fn aspect(&self) -> f32 {
        let (mut w, mut h) = (0, 0);
        unsafe {
            let known = self.engine.GetVideoAspectRatio(Some(&mut w), Some(&mut h)).is_ok() && w > 0 && h > 0;
            if !known {
                let _ = self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
            }
        }
        if w > 0 && h > 0 { w as f32 / h as f32 } else { 16.0 / 9.0 }
    }

    pub fn native_size(&self) -> [u32; 2] {
        let (mut w, mut h) = (0, 0);
        unsafe { let _ = self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)); }
        [w, h]
    }

    pub fn has_video(&self) -> bool {
        unsafe { self.engine.HasVideo().as_bool() }
    }
    pub fn paused(&self) -> bool {
        unsafe { self.engine.IsPaused().as_bool() }
    }
    pub fn ended(&self) -> bool {
        unsafe { self.engine.IsEnded().as_bool() }
    }
    pub fn play(&self) {
        unsafe { let _ = self.engine.Play(); }
    }
    pub fn pause(&self) {
        unsafe { let _ = self.engine.Pause(); }
    }
    pub fn position(&self) -> f64 {
        if self.loaded { unsafe { self.engine.GetCurrentTime() } } else { self.start_at }
    }
    /// 0 for live streams and unknown lengths.
    pub fn duration(&self) -> f64 {
        let length = unsafe { self.engine.GetDuration() };
        if self.loaded && length.is_finite() { length.max(0.0) } else { 0.0 }
    }
    pub fn seek(&self, to: f64) {
        let end = self.duration();
        let to = if end > 0.0 { to.clamp(0.0, (end - 0.05).max(0.0)) } else { to.max(0.0) };
        unsafe { let _ = self.engine.SetCurrentTimeEx(to, MF_MEDIA_ENGINE_SEEK_MODE_NORMAL); }
    }
    pub fn step(&self, forward: bool) {
        self.pause();
        unsafe { let _ = self.engine.FrameStep(forward); }
    }
    pub fn set_rate(&mut self, rate: f64) {
        self.rate = rate;
        unsafe { let _ = self.engine.SetPlaybackRate(rate); }
    }
    pub fn set_sound(&self, volume: f32, muted: bool, eq: Option<[f32; 10]>, delay: f32) {
        // the engine goes up to 100 %, the effect does the rest
        *self.effects.lock().unwrap() = Effects { gain: volume.max(1.0), eq, delay };
        unsafe {
            let _ = self.engine.SetMuted(muted);
            let _ = self.engine.SetVolume(volume.min(1.0) as f64);
        }
    }

    pub fn audio_tracks(&self) -> Vec<Track> {
        let mut tracks = Vec::new();
        unsafe {
            for stream in 0..self.engine.GetNumberOfStreams().unwrap_or(0) {
                let text = |key| self.engine.GetStreamAttribute(stream, key).ok().map(|v| v.to_string()).filter(|t| !t.is_empty());
                let Ok(kind) = self.engine.GetStreamAttribute(stream, &MF_MT_MAJOR_TYPE) else { continue };
                if PropVariantToGUID(&kind).ok() != Some(MFMediaType_Audio) {
                    continue;
                }
                let name = match (text(&MF_SD_STREAM_NAME), text(&MF_SD_LANGUAGE).filter(|l| l != "und")) {
                    (Some(name), Some(language)) => format!("{name} ({language})"),
                    (Some(name), None) | (None, Some(name)) => name,
                    _ => format!("Track {}", tracks.len() + 1),
                };
                tracks.push(Track { stream, name, on: self.engine.GetStreamSelection(stream).is_ok_and(|b| b.as_bool()) });
            }
        }
        tracks
    }

    pub fn select_audio(&self, stream: u32) {
        unsafe {
            for track in self.audio_tracks() {
                let _ = self.engine.SetStreamSelection(track.stream, track.stream == stream);
            }
            let _ = self.engine.ApplyStreamSelections();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.watch.end.store(true, Relaxed);
        if let Some(watcher) = self.watcher.take() {
            watcher.thread().unpark();
            let _ = watcher.join();
        }
        unsafe { let _ = self.engine.Shutdown(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Plays every file in the folder CONE_MEDIA for a moment:
    /// `CONE_MEDIA=C:/videos cargo test formats -- --ignored --nocapture`
    #[test]
    #[ignore = "needs media files"]
    fn formats() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut gfx = Gfx::new().unwrap();
            let mut bad = Vec::new();
            // CONE_PART=0/4 is the first quarter, to run several at once; CONE_MP4S=20 takes only every 20th of the usual files
            let number = |key, normal: &str| std::env::var(key).unwrap_or(normal.into());
            let part: Vec<usize> = number("CONE_PART", "0/1").split('/').map(|n| n.parse().unwrap()).collect();
            let every: usize = number("CONE_MP4S", "1").parse().unwrap();
            let mut files: Vec<_> = crate::cone::library::scan(&[number("CONE_MEDIA", ".").into()]).into_iter().map(|i| i.path).collect();
            files.sort();
            let (usual, rare): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")));
            let files = rare.into_iter().chain(usual.into_iter().step_by(every));
            for file in files.skip(part[0]).step_by(part[1]) {
                let mut player = Player::new(&gfx.device, Arc::new(|| {})).unwrap();
                player.set_sound(0.0, true, None, 0.0);
                let opened = player.open(Source::File(file.clone()), 0.0);
                let (start, mut frames, mut failed, mut loaded) = (Instant::now(), 0, None, 0);
                while opened.is_ok() && start.elapsed() < Duration::from_millis(2000) && failed.is_none() {
                    for event in player.poll() {
                        match event {
                            Event::Failed(why) => failed = Some(why),
                            Event::Loaded => loaded = start.elapsed().as_millis(),
                            _ => {}
                        }
                    }
                    frames += player.update(&mut gfx).unwrap() as u32;
                    std::thread::sleep(Duration::from_millis(4));
                }
                let bright = player.picture().map(|p| gfx.read(p).unwrap().iter().map(|b| *b as u64).sum::<u64>() / (p.size[0] * p.size[1] * 4) as u64);
                println!(
                    "{:<24} opened {loaded:>4} ms, at {:.1} of {:.1} s, {frames:>3} pictures {:?}, brightness {bright:?}, sound {:?} {:?}",
                    file.file_name().unwrap().to_string_lossy(), player.position(), player.duration(), player.native_size(),
                    player.engine.HasAudio().as_bool(), failed.clone().or(opened.err().map(|e| e.message()))
                );
                for track in player.audio_tracks() { println!("    {track:?}"); }
                // a clip can be one second long, a camera can have lost pictures
                let works = (player.position() > 1.0 || player.ended()) && (!player.has_video() || frames > 0);
                if works == file.file_name().unwrap().to_string_lossy().starts_with("broken") {
                    bad.push(file);
                }
            }
            assert!(bad.is_empty(), "wrong: {bad:?}");
        }
    }

    /// Plays web addresses for a moment: CONE_STREAMS holds them, with spaces between.
    #[test]
    #[ignore = "needs the internet"]
    fn streams() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut gfx = Gfx::new().unwrap();
        let mut bad = Vec::new();
        let streams = std::env::var("CONE_STREAMS").unwrap();
        for url in streams.split_whitespace() {
            let mut player = Player::new(&gfx.device, Arc::new(|| {})).unwrap();
            player.set_sound(0.0, true, None, 0.0);
            player.open(Source::Url(url.into()), 0.0).unwrap();
            let (start, mut failed, mut frames) = (Instant::now(), None, 0);
            while failed.is_none() && player.position() < 1.0 && start.elapsed() < Duration::from_secs(12) {
                failed = player.poll().into_iter().find_map(|e| if let Event::Failed(why) = e { Some(why) } else { None });
                frames += player.update(&mut gfx).unwrap() as u32;
                std::thread::sleep(Duration::from_millis(4));
            }
            println!("{url}: {:.1} s after {} ms, length {:.1}, {frames} pictures, {failed:?}", player.position(), start.elapsed().as_millis(), player.duration());
            if player.position() < 1.0 {
                bad.push(url);
            }
        }
        assert!(bad.is_empty(), "don't play: {bad:?}");
    }
}
