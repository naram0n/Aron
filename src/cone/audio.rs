//! Sound effects between the decoder and the speakers: volume over 100 %, equalizer, delay.
use std::sync::{Arc, Mutex};
use std::ffi::c_void;
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::core::{BOOL, GUID, IUnknown, Interface, Ref, Result, implement, w};

/// The middle frequency of each equalizer band, in Hz.
pub const BANDS: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

pub const PRESETS: [(&str, [f32; 10]); 7] = [
    ("Flat", [0.0; 10]),
    ("Bass", [7.0, 6.0, 5.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Treble", [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 3.0, 5.0, 6.0, 7.0]),
    ("Voice", [-4.0, -3.0, -1.0, 1.0, 3.0, 4.0, 4.0, 3.0, 0.0, -2.0]),
    ("Movie", [4.0, 4.0, 2.0, 0.0, 1.0, 2.0, 2.0, 2.0, 3.0, 3.0]),
    ("Night", [-6.0, -5.0, -3.0, 0.0, 2.0, 3.0, 3.0, 2.0, 0.0, -2.0]),
    ("Headphones", [3.0, 4.0, 2.0, -1.0, -1.0, 0.0, 1.0, 2.0, 4.0, 5.0]),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Effects {
    pub gain: f32,
    /// Decibels per band; `None` is off.
    pub eq: Option<[f32; 10]>,
    /// Seconds the sound comes later.
    pub delay: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self { gain: 1.0, eq: None, delay: 0.0 }
    }
}

#[derive(Clone, Copy, Default)]
struct Filter {
    b: [f32; 3],
    a: [f32; 2],
}

impl Filter {
    /// A bell around `freq` (Audio EQ Cookbook, one octave wide).
    fn bell(freq: f32, db: f32, rate: f32) -> Self {
        if db == 0.0 || freq >= rate * 0.45 {
            return Self { b: [1.0, 0.0, 0.0], a: [0.0, 0.0] };
        }
        let amp = 10f32.powf(db / 40.0);
        let w = std::f32::consts::TAU * freq / rate;
        let alpha = w.sin() / (2.0 * 1.414);
        let a0 = 1.0 + alpha / amp;
        Self {
            b: [(1.0 + alpha * amp) / a0, -2.0 * w.cos() / a0, (1.0 - alpha * amp) / a0],
            a: [-2.0 * w.cos() / a0, (1.0 - alpha / amp) / a0],
        }
    }
}

struct Processor {
    rate: f32,
    channels: usize,
    set: Effects,
    filters: [Filter; 10],
    /// Two values per channel and band.
    memory: Vec<[f32; 2]>,
    line: Vec<f32>,
    at: usize,
}

impl Processor {
    fn new(rate: u32, channels: usize) -> Self {
        Self {
            rate: rate as f32,
            channels,
            set: Effects::default(),
            filters: [Filter { b: [1.0, 0.0, 0.0], a: [0.0; 2] }; 10],
            memory: vec![[0.0; 2]; channels * 10],
            line: Vec::new(),
            at: 0,
        }
    }

    fn update(&mut self, set: Effects) {
        if set == self.set {
            return;
        }
        if let Some(eq) = set.eq {
            for (i, filter) in self.filters.iter_mut().enumerate() {
                *filter = Filter::bell(BANDS[i], eq[i], self.rate);
            }
        }
        if set.delay != self.set.delay {
            let frames = (set.delay.clamp(0.0, 10.0) * self.rate) as usize;
            self.line = vec![0.0; frames * self.channels];
            self.at = 0;
        }
        self.set = set;
    }

    fn flush(&mut self) {
        self.memory.fill([0.0; 2]);
        self.line.fill(0.0);
    }

    fn run(&mut self, samples: &mut [f32]) {
        if self.set.eq.is_some() {
            for frame in samples.chunks_exact_mut(self.channels) {
                for (channel, sample) in frame.iter_mut().enumerate() {
                    let mut x = *sample;
                    for (filter, memory) in self.filters.iter().zip(&mut self.memory[channel * 10..]) {
                        let y = filter.b[0] * x + memory[0];
                        memory[0] = filter.b[1] * x - filter.a[0] * y + memory[1];
                        memory[1] = filter.b[2] * x - filter.a[1] * y;
                        x = y;
                    }
                    *sample = x;
                }
            }
        }
        if self.set.gain != 1.0 || self.set.eq.is_some() {
            for sample in samples.iter_mut() {
                *sample = limit(*sample * self.set.gain);
            }
        }
        if !self.line.is_empty() {
            for sample in samples.iter_mut() {
                std::mem::swap(sample, &mut self.line[self.at]);
                self.at = (self.at + 1) % self.line.len();
            }
        }
    }
}

/// Loud peaks bend softly instead of crackling.
fn limit(x: f32) -> f32 {
    let size = x.abs();
    if size <= 0.8 { x } else { x.signum() * (0.8 + 0.2 * ((size - 0.8) / 0.2).tanh()) }
}

/// What one step in the sound's way does; `Transform` is the part Windows talks to.
trait Stage {
    /// Can it work with this sound? Gets ready for it unless `test`.
    fn input(&mut self, kind: &IMFMediaType, test: bool) -> Result<()>;
    /// Rate and channels that come out.
    fn format(&self) -> Option<(u32, usize)>;
    fn put(&mut self, sample: IMFSample) -> Result<()>;
    fn take(&mut self) -> Result<IMFSample>;
    fn full(&self) -> bool;
    fn flush(&mut self);
}

struct EffectStage {
    effects: Arc<Mutex<Effects>>,
    format: Option<(u32, usize)>,
    processor: Option<Processor>,
    sample: Option<IMFSample>,
}

impl Stage for EffectStage {
    fn input(&mut self, kind: &IMFMediaType, test: bool) -> Result<()> {
        let (rate, channels) = check(kind)?;
        if !test {
            self.format = Some((rate, channels));
            self.processor = Some(Processor::new(rate, channels));
        }
        Ok(())
    }
    fn format(&self) -> Option<(u32, usize)> {
        self.format
    }
    fn put(&mut self, sample: IMFSample) -> Result<()> {
        self.sample = Some(sample);
        Ok(())
    }
    fn take(&mut self) -> Result<IMFSample> {
        let sample = self.sample.take().ok_or(MF_E_TRANSFORM_NEED_MORE_INPUT)?;
        let processor = self.processor.as_mut().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET)?;
        processor.update(*self.effects.lock().unwrap());
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            if data as usize % 4 == 0 {
                processor.run(std::slice::from_raw_parts_mut(data as *mut f32, length as usize / 4));
            }
            buffer.Unlock()?;
        }
        Ok(sample)
    }
    fn full(&self) -> bool {
        self.sample.is_some()
    }
    fn flush(&mut self) {
        self.sample = None;
        if let Some(processor) = &mut self.processor {
            processor.flush();
        }
    }
}

/// Dolby Digital, the sound of camcorders and DVDs. Windows 11 no longer brings a decoder for it.
#[derive(Default)]
struct DolbyStage {
    format: Option<(u32, usize)>,
    decoder: filmcraft_ac3::Decoder,
    waiting: Vec<u8>,
    /// The time of the next sound, in 100 ns.
    time: i64,
}

impl DolbyStage {
    /// The next piece of sound, interleaved.
    fn next(&mut self) -> Option<Vec<f32>> {
        let (_, channels) = self.format?;
        loop {
            let start = self.waiting.windows(2).position(|w| w == [0x0B, 0x77]);
            self.waiting.drain(..start.unwrap_or(self.waiting.len().saturating_sub(1)));
            if self.waiting.len() < 7 {
                return None;
            }
            let Ok(header) = filmcraft_ac3::parse_header(&self.waiting) else {
                self.waiting.drain(..1);
                continue;
            };
            if self.waiting.len() < header.frame_bytes {
                return None;
            }
            let frame: Vec<u8> = self.waiting.drain(..header.frame_bytes).collect();
            if header.is_primary() {
                let sound = self.decoder.decode(&frame).map(|d| d.channels).unwrap_or_default();
                // a damaged piece becomes silence, so the picture stays in step
                return Some(mix(&sound, channels, header.samples()));
            }
        }
    }
}

/// Front left, front right, center, bass, back left, back right into as many channels as wanted.
fn mix(from: &[Vec<f32>], channels: usize, length: usize) -> Vec<f32> {
    let mut out = vec![0.0; length * channels];
    for (i, frame) in out.chunks_exact_mut(channels).enumerate() {
        let at = |c: usize| from.get(c).and_then(|c| c.get(i)).copied().unwrap_or(0.0);
        match (from.len(), channels) {
            (1, _) => frame.iter_mut().take(2).for_each(|f| *f = at(0)),
            (3, 2) => frame.copy_from_slice(&[at(0) + at(2) * 0.707, at(1) + at(2) * 0.707]),
            (5.., 2) => {
                let back = from.len() - 2;
                frame.copy_from_slice(&[limit(at(0) + (at(2) + at(back)) * 0.707), limit(at(1) + (at(2) + at(back + 1)) * 0.707)])
            }
            _ => frame.iter_mut().enumerate().for_each(|(c, f)| *f = at(c)),
        }
    }
    out
}

impl Stage for DolbyStage {
    fn input(&mut self, kind: &IMFMediaType, test: bool) -> Result<()> {
        unsafe {
            let sort = kind.GetGUID(&MF_MT_SUBTYPE)?;
            if kind.GetGUID(&MF_MT_MAJOR_TYPE)? != MFMediaType_Audio || !DOLBY.contains(&sort) {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            if !test {
                let get = |key, normal| kind.GetUINT32(key).ok().filter(|v| *v > 0).unwrap_or(normal);
                self.format = Some((get(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000), get(&MF_MT_AUDIO_NUM_CHANNELS, 2).min(6) as usize));
            }
        }
        Ok(())
    }
    fn format(&self) -> Option<(u32, usize)> {
        self.format
    }
    fn put(&mut self, sample: IMFSample) -> Result<()> {
        unsafe {
            if self.waiting.len() < 2 && let Ok(time) = sample.GetSampleTime() {
                self.time = time;
            }
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            self.waiting.extend_from_slice(std::slice::from_raw_parts(data, length as usize));
            buffer.Unlock()
        }
    }
    fn take(&mut self) -> Result<IMFSample> {
        let sound = self.next().ok_or(MF_E_TRANSFORM_NEED_MORE_INPUT)?;
        let (rate, channels) = self.format.ok_or(MF_E_TRANSFORM_TYPE_NOT_SET)?;
        let long = (sound.len() / channels) as i64 * 10_000_000 / rate as i64;
        unsafe {
            let size = sound.len() * 4;
            let buffer = MFCreateMemoryBuffer(size as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(sound.as_ptr() as *const u8, data, size);
            buffer.Unlock()?;
            buffer.SetCurrentLength(size as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.time)?;
            sample.SetSampleDuration(long)?;
            self.time += long;
            Ok(sample)
        }
    }
    fn full(&self) -> bool {
        self.waiting.len() > 64 * 1024
    }
    fn flush(&mut self) {
        self.waiting.clear();
        self.decoder.reset();
    }
}

const DOLBY: [GUID; 2] = [MFAudioFormat_Dolby_AC3, MFAudioFormat_Dolby_DDPlus];

#[implement(IClassFactory)]
struct DolbyFactory;

impl IClassFactory_Impl for DolbyFactory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, id: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        unsafe { Transform::with(Box::new(DolbyStage::default())).query(id, out).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Makes the Dolby decoder known to Windows' player, inside Cone only.
pub fn register_dolby() -> Result<()> {
    let kind = |sort| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Audio, guidSubtype: sort };
    let factory: IClassFactory = DolbyFactory.into();
    unsafe { MFTRegisterLocal(&factory, &MFT_CATEGORY_AUDIO_DECODER, w!("Cone Dolby Digital"), 0, Some(&DOLBY.map(kind)), Some(&[kind(MFAudioFormat_Float)])) }
}

struct State {
    input: Option<IMFMediaType>,
    output: Option<IMFMediaType>,
    stage: Box<dyn Stage>,
}

// Windows' media objects may move between threads; the mutex keeps calls apart
unsafe impl Send for State {}

#[implement(IMFTransform)]
pub struct Transform(Mutex<State>);

impl Transform {
    fn with(stage: Box<dyn Stage>) -> IMFTransform {
        Self(Mutex::new(State { input: None, output: None, stage })).into()
    }
    pub fn effects(effects: Arc<Mutex<Effects>>) -> IMFTransform {
        Self::with(Box::new(EffectStage { effects, format: None, processor: None, sample: None }))
    }
}

/// Only 32 bit float sound, which is what Windows' player works with.
fn check(kind: &IMFMediaType) -> Result<(u32, usize)> {
    unsafe {
        let float = kind.GetGUID(&MF_MT_MAJOR_TYPE)? == MFMediaType_Audio && kind.GetGUID(&MF_MT_SUBTYPE)? == MFAudioFormat_Float;
        let channels = kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
        if !float || kind.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)? != 32 || channels == 0 {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        Ok((kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, channels))
    }
}

fn float_type(format: Option<(u32, usize)>) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        if let Some((rate, channels)) = format {
            kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
            kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels as u32)?;
            kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels as u32 * 4)?;
            kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels as u32 * 4)?;
            kind.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        }
        Ok(kind)
    }
}

impl IMFTransform_Impl for Transform_Impl {
    fn GetStreamLimits(&self, a: *mut u32, b: *mut u32, c: *mut u32, d: *mut u32) -> Result<()> {
        for p in [a, b, c, d] {
            if p.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { *p = 1 };
        }
        Ok(())
    }
    fn GetStreamCount(&self, a: *mut u32, b: *mut u32) -> Result<()> {
        for p in [a, b] {
            if p.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { *p = 1 };
        }
        Ok(())
    }
    fn GetStreamIDs(&self, _: u32, _: *mut u32, _: u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputStreamInfo(&self, _: u32, info: *mut MFT_INPUT_STREAM_INFO) -> Result<()> {
        if info.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *info = MFT_INPUT_STREAM_INFO { ..Default::default() } };
        Ok(())
    }
    fn GetOutputStreamInfo(&self, _: u32) -> Result<MFT_OUTPUT_STREAM_INFO> {
        Ok(MFT_OUTPUT_STREAM_INFO { dwFlags: MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32, ..Default::default() })
    }
    fn GetAttributes(&self) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn GetOutputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn DeleteInputStream(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn AddInputStreams(&self, _: u32, _: *const u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputAvailableType(&self, _: u32, index: u32) -> Result<IMFMediaType> {
        let state = self.0.lock().unwrap();
        if index > 0 { Err(MF_E_NO_MORE_TYPES.into()) } else { state.output.clone().map_or_else(|| float_type(None), Ok) }
    }
    fn GetOutputAvailableType(&self, _: u32, index: u32) -> Result<IMFMediaType> {
        let state = self.0.lock().unwrap();
        if index > 0 { Err(MF_E_NO_MORE_TYPES.into()) } else { float_type(state.stage.format()) }
    }
    fn SetInputType(&self, _: u32, kind: Ref<IMFMediaType>, flags: u32) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        let Some(kind) = kind.as_ref() else {
            state.input = None;
            return Ok(());
        };
        let test = flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 != 0;
        state.stage.input(kind, test)?;
        if !test {
            state.input = Some(kind.clone());
        }
        Ok(())
    }
    fn SetOutputType(&self, _: u32, kind: Ref<IMFMediaType>, flags: u32) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        let Some(kind) = kind.as_ref() else {
            state.output = None;
            return Ok(());
        };
        let format = check(kind)?;
        if state.stage.format().is_some_and(|f| f != format) {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            state.output = Some(kind.clone());
        }
        Ok(())
    }
    fn GetInputCurrentType(&self, _: u32) -> Result<IMFMediaType> {
        self.0.lock().unwrap().input.clone().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET.into())
    }
    fn GetOutputCurrentType(&self, _: u32) -> Result<IMFMediaType> {
        self.0.lock().unwrap().output.clone().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET.into())
    }
    fn GetInputStatus(&self, _: u32) -> Result<u32> {
        Ok(if !self.0.lock().unwrap().stage.full() { MFT_INPUT_STATUS_ACCEPT_DATA.0 as u32 } else { 0 })
    }
    fn GetOutputStatus(&self) -> Result<u32> {
        Ok(if self.0.lock().unwrap().stage.full() { MFT_OUTPUT_STATUS_SAMPLE_READY.0 as u32 } else { 0 })
    }
    fn SetOutputBounds(&self, _: i64, _: i64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ProcessEvent(&self, _: u32, _: Ref<IMFMediaEvent>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ProcessMessage(&self, message: MFT_MESSAGE_TYPE, _: usize) -> Result<()> {
        if message == MFT_MESSAGE_COMMAND_FLUSH {
            self.0.lock().unwrap().stage.flush();
        }
        Ok(())
    }
    fn ProcessInput(&self, _: u32, sample: Ref<IMFSample>, _: u32) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        if state.stage.full() {
            return Err(MF_E_NOTACCEPTING.into());
        }
        state.stage.put(sample.ok()?.clone())
    }
    fn ProcessOutput(&self, _: u32, count: u32, buffers: *mut MFT_OUTPUT_DATA_BUFFER, status: *mut u32) -> Result<()> {
        if count == 0 || buffers.is_null() {
            return Err(E_POINTER.into());
        }
        let sample = self.0.lock().unwrap().stage.take()?;
        unsafe {
            (*buffers).pSample = std::mem::ManuallyDrop::new(Some(sample));
            (*buffers).dwStatus = 0;
            if !status.is_null() {
                *status = 0;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32) -> Vec<f32> {
        (0..48000).flat_map(|i| [(i as f32 * freq * std::f32::consts::TAU / 48000.0).sin() * 0.1; 2]).collect()
    }
    fn peak(samples: &[f32]) -> f32 {
        samples[samples.len() / 2..].iter().fold(0.0, |a, b| a.max(b.abs()))
    }

    #[test]
    fn equalizer_changes_only_its_band() {
        let mut eq = [0.0; 10];
        eq[5] = 12.0;
        for (freq, low, high) in [(1000.0, 0.38, 0.41), (60.0, 0.095, 0.105)] {
            let mut p = Processor::new(48000, 2);
            p.update(Effects { eq: Some(eq), ..Default::default() });
            let mut sound = tone(freq);
            p.run(&mut sound);
            assert!((low..high).contains(&peak(&sound)), "{freq} Hz: {}", peak(&sound));
        }
    }

    #[test]
    fn off_changes_nothing_and_boost_never_clips() {
        let mut p = Processor::new(48000, 2);
        let mut sound = tone(440.0);
        p.run(&mut sound);
        assert_eq!(sound, tone(440.0));
        p.update(Effects { gain: 50.0, ..Default::default() });
        p.run(&mut sound);
        assert!(peak(&sound) <= 1.0);
    }

    #[test]
    fn dolby_sound() {
        let bytes = include_bytes!("tone-440.ac3");
        let mut stage = DolbyStage { format: Some((48000, 2)), ..Default::default() };
        let mut sound = Vec::new();
        // garbage first, then pieces that end in the middle of a frame
        for piece in std::iter::once(&[0x0B, 0x77, 0xFF, 1, 2, 3, 4, 5][..]).chain(bytes.chunks(700)) {
            stage.waiting.extend_from_slice(piece);
            while let Some(part) = stage.next() {
                sound.extend(part);
            }
        }
        let left: Vec<f32> = sound.iter().step_by(2).copied().skip(4800).take(9600).collect();
        let crossings = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((87..=89).contains(&crossings), "440 Hz for 0.2 s is 88 waves, not {crossings}");
        assert!((0.3..0.7).contains(&peak(&left)), "{}", peak(&left));
    }

    #[test]
    fn surround_fits_two_speakers() {
        let six: Vec<Vec<f32>> = [0.1, 0.2, 0.1, 1.0, 0.0, 0.1].iter().map(|v| vec![*v]).collect();
        let two = mix(&six, 2, 1);
        assert!((two[0] - 0.1707).abs() < 0.001 && (two[1] - 0.3414).abs() < 0.001, "{two:?}");
        assert_eq!(mix(&six, 6, 1), [0.1, 0.2, 0.1, 1.0, 0.0, 0.1]);
        assert_eq!(mix(&[], 2, 2), [0.0; 4]);
    }

    #[test]
    fn delay_moves_the_sound() {
        let mut p = Processor::new(1000, 2);
        p.update(Effects { delay: 0.002, ..Default::default() });
        let mut sound = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        p.run(&mut sound);
        assert_eq!(sound, [0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0]);
    }
}
