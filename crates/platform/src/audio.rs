//! The audio output: SDL's audio subsystem, wrapped for the audio crate (ADR-0028; ENG-AUD,
//! Output devices). An [`AudioSource`], the audio crate's mixer, fills each buffer on SDL's
//! device thread, or on the silent output's own thread when no device opens; either is the
//! audio thread of ENG-ARCH (Threading). The output plays on the OS default device, which SDL
//! follows when it changes, or on a pinned one while it exists.

use std::ffi::{CStr, c_int, c_void};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sdl3_sys::everything as sdl;

use crate::window::{sdl_error, set_hint};

/// The format of the silent output.
pub const SILENT_FORMAT: OutputFormat = OutputFormat {
    rate: 48_000,
    channels: 2,
};

/// Frames the silent output fills at a time: about 21 ms, as SDL's default device buffer.
const SILENT_FRAMES: usize = 1024;

/// Frames filled per source call at most; a longer request takes several calls.
const CHUNK_FRAMES: usize = 1024;

/// The most channels a source may fill: 7.1.
const MAX_CHANNELS: u16 = 8;

/// Behind real time by more than this, the silent output drops the time instead of catching
/// up, as a device would after a stall.
const SILENT_SLACK: Duration = Duration::from_secs(1);

/// Only one output may be open: SDL's audio driver hint is global.
static OPEN: AtomicBool = AtomicBool::new(false);

/// A sample rate and a channel count, of a device or of what a source fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputFormat {
    /// Frames per second.
    pub rate: u32,
    /// Interleaved channels per frame, in SDL's order (front left, front right, center, LFE,
    /// then the back and side pairs).
    pub channels: u16,
}

/// What fills the output, called on the audio thread: the audio crate's mixer.
pub trait AudioSource: Send {
    /// The format it fills for a device of format `device`; SDL converts between the two.
    fn format(&self, device: OutputFormat) -> OutputFormat;

    /// Fills `out` with interleaved frames of `format`, which `format` returned for the
    /// device's current format.
    fn fill(&mut self, format: OutputFormat, out: &mut [f32]);
}

/// How the output opens.
#[derive(Clone, Debug, Default)]
pub struct OutputConfig {
    /// The player's pinned device, by name; `None` plays on the OS default device.
    pub pinned: Option<String>,
    /// SDL's audio driver, such as `dummy`; `None` lets SDL choose, as games do.
    pub driver: Option<String>,
    /// The file SDL's `disk` driver writes the output to, for output captures in tests.
    pub disk_file: Option<PathBuf>,
}

/// Where the output plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputDevice {
    /// The OS default device, followed when it changes.
    Default,
    /// The pinned device, by name.
    Pinned(String),
    /// No device: the silent output, paced by real time.
    Silent,
}

/// Counts of the source's fill calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputStats {
    /// Calls so far.
    pub calls: u64,
    /// Frames filled so far.
    pub frames: u64,
    /// Calls that took longer than the audio they filled lasts: each would let a device run
    /// out of data (ENG-AUD-004).
    pub missed: u64,
}

/// What the main thread and the audio thread share.
#[derive(Debug, Default)]
struct Shared {
    /// Set by the event watch when a playback device is added, removed, or changes format.
    changed: AtomicBool,
    device_rate: AtomicU32,
    device_channels: AtomicU32,
    calls: AtomicU64,
    frames: AtomicU64,
    missed: AtomicU64,
}

impl Shared {
    fn device(&self) -> OutputFormat {
        OutputFormat {
            rate: self.device_rate.load(Ordering::Acquire),
            channels: u16::try_from(self.device_channels.load(Ordering::Acquire)).unwrap_or(2),
        }
    }

    fn set_device(&self, format: OutputFormat) {
        self.device_rate.store(format.rate, Ordering::Release);
        self.device_channels
            .store(u32::from(format.channels), Ordering::Release);
    }
}

/// The source with its buffer, owned by whichever thread fills the output.
struct Filler {
    source: Box<dyn AudioSource>,
    /// The format the source fills in now.
    format: OutputFormat,
    buffer: Vec<f32>,
    shared: Arc<Shared>,
}

impl Filler {
    fn new(source: Box<dyn AudioSource>, shared: Arc<Shared>) -> Self {
        Self {
            source,
            format: SILENT_FORMAT,
            buffer: vec![0.0; CHUNK_FRAMES * usize::from(MAX_CHANNELS)],
            shared,
        }
    }

    /// The source's format for the device's current one.
    fn wanted(&self) -> OutputFormat {
        let f = self.source.format(self.shared.device());
        OutputFormat {
            rate: f.rate.max(1),
            channels: f.channels.clamp(1, MAX_CHANNELS),
        }
    }

    /// Fills `frames` frames in the current format, handing each chunk to `put`, and counts
    /// the call. Allocates nothing.
    fn fill(&mut self, frames: usize, mut put: impl FnMut(&[f32])) {
        let start = Instant::now();
        let channels = usize::from(self.format.channels);
        let mut left = frames;
        while left > 0 {
            let n = left.min(CHUNK_FRAMES);
            let chunk = &mut self.buffer[..n * channels];
            self.source.fill(self.format, chunk);
            put(chunk);
            left -= n;
        }
        let lasts = frames as f64 / f64::from(self.format.rate);
        let shared = &self.shared;
        shared.calls.fetch_add(1, Ordering::Relaxed);
        shared.frames.fetch_add(frames as u64, Ordering::Relaxed);
        if start.elapsed().as_secs_f64() > lasts {
            shared.missed.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The playback device a pinned name picks among `devices`, if it is there.
fn pick(pinned: Option<&str>, devices: &[(u32, String)]) -> Option<usize> {
    let pinned = pinned?;
    devices.iter().position(|(_, name)| name == pinned)
}

/// The device a stream is bound to: the default, or the pinned one by ID and name.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Default,
    Pinned(u32, String),
}

impl Target {
    fn id(&self) -> sdl::SDL_AudioDeviceID {
        match self {
            Self::Default => sdl::SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK,
            Self::Pinned(id, _) => sdl::SDL_AudioDeviceID(*id),
        }
    }
}

enum Driver {
    /// An SDL stream on a logical device; SDL's device thread calls `feed`.
    Sdl {
        stream: *mut sdl::SDL_AudioStream,
        device: sdl::SDL_AudioDeviceID,
        target: Target,
        filler: *mut Filler,
    },
    /// The silent output's thread, which hands the filler back when stopped.
    Silent {
        stop: Arc<AtomicBool>,
        thread: JoinHandle<Box<Filler>>,
    },
    /// Nothing fills the output: the silent thread couldn't start.
    Stopped,
}

/// The audio output. Open it after the platform and drop it before (ENG-PLAT, Window and
/// display); it shuts SDL's audio subsystem down. Only one may be open at a time.
pub struct AudioOut {
    shared: Arc<Shared>,
    pinned: Option<String>,
    driver: Driver,
    /// Whether SDL's audio subsystem started, so devices can appear later.
    sdl_up: bool,
    /// The event watch's pointer to `shared`, while the watch is installed.
    watch: *const Shared,
}

impl AudioOut {
    /// Opens the output on the pinned device, else on the default device. With no device, or
    /// one that fails to open, it logs one warning and plays on the silent output, which
    /// moves to a device if one appears.
    ///
    /// # Panics
    ///
    /// If an output is already open.
    pub fn open(config: &OutputConfig, source: Box<dyn AudioSource>) -> Self {
        assert!(
            !OPEN.swap(true, Ordering::SeqCst),
            "an audio output is already open"
        );
        let shared = Arc::new(Shared::default());
        let filler = Box::new(Filler::new(source, Arc::clone(&shared)));
        if let Some(driver) = &config.driver {
            set_hint(sdl::SDL_HINT_AUDIO_DRIVER, driver);
        } else {
            // SAFETY: the name is SDL's static hint name; resetting falls back to the
            // environment variable, if set.
            unsafe { sdl::SDL_ResetHint(sdl::SDL_HINT_AUDIO_DRIVER) };
        }
        if let Some(file) = &config.disk_file {
            set_hint(
                sdl::SDL_HINT_AUDIO_DISK_OUTPUT_FILE,
                &file.to_string_lossy(),
            );
        }
        // SAFETY: SDL keeps a count of subsystem starts; the drop stops it again.
        let sdl_up = unsafe { sdl::SDL_InitSubSystem(sdl::SDL_INIT_AUDIO) };
        let mut out = Self {
            shared,
            pinned: config.pinned.clone(),
            driver: Driver::Stopped,
            sdl_up,
            watch: std::ptr::null(),
        };
        if !sdl_up {
            log::warn!(
                "no audio output device, so audio plays silently: {}",
                sdl_error()
            );
            out.start_silent(filler);
            return out;
        }
        out.add_watch();
        let target = out.target();
        match open_device(&target) {
            Ok(device) => out.attach(device, target, filler),
            Err(cause) => {
                log::warn!("no audio output device, so audio plays silently: {cause}");
                out.start_silent(filler);
            }
        }
        out
    }

    /// Where the output plays now.
    pub fn device(&self) -> OutputDevice {
        match &self.driver {
            Driver::Sdl {
                target: Target::Default,
                ..
            } => OutputDevice::Default,
            Driver::Sdl {
                target: Target::Pinned(_, name),
                ..
            } => OutputDevice::Pinned(name.clone()),
            Driver::Silent { .. } | Driver::Stopped => OutputDevice::Silent,
        }
    }

    /// The format of the device played on: the device's own, which changes with it.
    pub fn device_format(&self) -> OutputFormat {
        self.shared.device()
    }

    /// The names of the playback devices, for the settings screen's device choice.
    pub fn devices(&self) -> Vec<String> {
        if !self.sdl_up {
            return Vec::new();
        }
        playback_devices().into_iter().map(|(_, n)| n).collect()
    }

    /// Counts of the fill calls so far.
    pub fn stats(&self) -> OutputStats {
        OutputStats {
            calls: self.shared.calls.load(Ordering::Relaxed),
            frames: self.shared.frames.load(Ordering::Relaxed),
            missed: self.shared.missed.load(Ordering::Relaxed),
        }
    }

    /// Pins a device by name, or unpins with `None`, and moves the output at once.
    pub fn set_pinned(&mut self, pinned: Option<String>) {
        self.pinned = pinned;
        self.reconsider();
    }

    /// Follows device changes SDL reported since the last call: moves to a pinned device that
    /// appeared, or to the default when the pinned one went away, and takes a device's new
    /// format. The main loop calls it once a frame.
    pub fn update(&mut self) {
        if self.shared.changed.swap(false, Ordering::AcqRel) {
            self.reconsider();
        }
    }

    /// The device the output should play on.
    fn target(&self) -> Target {
        let devices = playback_devices();
        match pick(self.pinned.as_deref(), &devices) {
            Some(i) => {
                let (id, name) = devices[i].clone();
                Target::Pinned(id, name)
            }
            None => {
                if let Some(name) = &self.pinned {
                    log::info!(
                        "the pinned audio device {name:?} is missing; playing on the default"
                    );
                }
                Target::Default
            }
        }
    }

    fn reconsider(&mut self) {
        if !self.sdl_up {
            return;
        }
        let target = self.target();
        match &mut self.driver {
            Driver::Sdl {
                stream,
                device,
                target: on,
                ..
            } => {
                if *on != target {
                    match open_device(&target) {
                        Ok(new) => {
                            // SAFETY: the stream and both logical devices are valid; the
                            // stream moves from the old device to the new one, then the old
                            // one closes.
                            unsafe {
                                sdl::SDL_UnbindAudioStream(*stream);
                                sdl::SDL_BindAudioStream(new, *stream);
                                sdl::SDL_CloseAudioDevice(*device);
                            }
                            log::info!("audio output moved to {target:?}");
                            *device = new;
                            *on = target;
                        }
                        Err(cause) => log::warn!("audio output can't move to {target:?}: {cause}"),
                    }
                }
                self.shared.set_device(device_format(*device));
            }
            Driver::Silent { .. } | Driver::Stopped => {
                if let Ok(device) = open_device(&target) {
                    match self.take_filler() {
                        Some(filler) => self.attach(device, target, filler),
                        // SAFETY: the device was just opened and nothing uses it.
                        None => unsafe { sdl::SDL_CloseAudioDevice(device) },
                    }
                }
            }
        }
    }

    /// Plays the filler's source through a new stream bound to `device`, an open logical
    /// device; on failure, closes it and plays silently.
    fn attach(&mut self, device: sdl::SDL_AudioDeviceID, target: Target, mut filler: Box<Filler>) {
        self.shared.set_device(device_format(device));
        filler.format = filler.wanted();
        let s = spec(filler.format);
        // SAFETY: the spec is valid for the call; binding sets the device side.
        let stream = unsafe { sdl::SDL_CreateAudioStream(&s, &s) };
        if stream.is_null() {
            log::warn!(
                "audio stream failed, so audio plays silently: {}",
                sdl_error()
            );
            // SAFETY: the device is open and nothing uses it.
            unsafe { sdl::SDL_CloseAudioDevice(device) };
            self.start_silent(filler);
            return;
        }
        let ptr = Box::into_raw(filler);
        // SAFETY: the stream is valid; `ptr` stays valid until the stream is destroyed, and
        // only the callback uses it meanwhile.
        let bound = unsafe {
            sdl::SDL_SetAudioStreamGetCallback(stream, Some(feed), ptr.cast());
            sdl::SDL_BindAudioStream(device, stream)
        };
        if !bound {
            let cause = sdl_error();
            // SAFETY: the unbound stream calls nothing; destroying it frees it, and `ptr` is
            // owned here again.
            let filler = unsafe {
                sdl::SDL_DestroyAudioStream(stream);
                sdl::SDL_CloseAudioDevice(device);
                Box::from_raw(ptr)
            };
            log::warn!("audio stream failed, so audio plays silently: {cause}");
            self.start_silent(filler);
            return;
        }
        self.driver = Driver::Sdl {
            stream,
            device,
            target,
            filler: ptr,
        };
    }

    /// Starts the silent output: a thread that fills the source at real-time pace.
    fn start_silent(&mut self, mut filler: Box<Filler>) {
        self.shared.set_device(SILENT_FORMAT);
        filler.format = filler.wanted();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("audio".to_owned())
            .spawn(move || run_silent(filler, &flag));
        self.driver = match spawned {
            Ok(thread) => Driver::Silent { stop, thread },
            Err(e) => {
                log::error!("the silent audio output's thread failed to start: {e}");
                Driver::Stopped
            }
        };
    }

    /// Stops whatever fills the output and takes the filler back, if SDL still has it.
    fn take_filler(&mut self) -> Option<Box<Filler>> {
        match std::mem::replace(&mut self.driver, Driver::Stopped) {
            Driver::Sdl {
                stream,
                device,
                filler,
                ..
            } => {
                // SAFETY: SDL_WasInit only reads SDL's state.
                let up = unsafe { sdl::SDL_WasInit(sdl::SDL_INIT_AUDIO) } != 0;
                if up {
                    // SAFETY: destroying the stream unbinds it and waits for its callback,
                    // so nothing uses the filler afterwards.
                    unsafe {
                        sdl::SDL_DestroyAudioStream(stream);
                        sdl::SDL_CloseAudioDevice(device);
                    }
                }
                // SAFETY: with the stream destroyed, or SDL's audio shut down (which closes
                // every device and stream), the filler is owned here again.
                Some(unsafe { Box::from_raw(filler) })
            }
            Driver::Silent { stop, thread } => {
                stop.store(true, Ordering::Release);
                thread.join().ok()
            }
            Driver::Stopped => None,
        }
    }

    fn add_watch(&mut self) {
        let ptr = Arc::into_raw(Arc::clone(&self.shared));
        // SAFETY: `ptr` stays valid until the watch is removed in the drop.
        if unsafe { sdl::SDL_AddEventWatch(Some(watch), ptr.cast_mut().cast()) } {
            self.watch = ptr;
        } else {
            // SAFETY: the watch wasn't added, so `ptr` is only owned here.
            drop(unsafe { Arc::from_raw(ptr) });
            log::warn!("audio device changes won't be followed: {}", sdl_error());
        }
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        drop(self.take_filler());
        if !self.watch.is_null() {
            // SAFETY: removing a watch that SDL_Quit already removed does nothing; then no
            // callback holds the pointer, which is freed once.
            unsafe {
                sdl::SDL_RemoveEventWatch(Some(watch), self.watch.cast_mut().cast());
                drop(Arc::from_raw(self.watch));
            }
        }
        // SAFETY: SDL_WasInit only reads SDL's state.
        if self.sdl_up && unsafe { sdl::SDL_WasInit(sdl::SDL_INIT_AUDIO) } != 0 {
            // SAFETY: this stops the start `open` made; the platform hasn't shut SDL down.
            unsafe { sdl::SDL_QuitSubSystem(sdl::SDL_INIT_AUDIO) };
        }
        OPEN.store(false, Ordering::SeqCst);
    }
}

/// The silent output's thread: fills a buffer each time its audio would have played, and
/// returns the filler when told to stop.
fn run_silent(mut filler: Box<Filler>, stop: &AtomicBool) -> Box<Filler> {
    let mut next = Instant::now();
    while !stop.load(Ordering::Acquire) {
        filler.format = filler.wanted();
        filler.fill(SILENT_FRAMES, |_| {});
        next += Duration::from_secs_f64(SILENT_FRAMES as f64 / f64::from(filler.format.rate));
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > SILENT_SLACK {
            next = now;
        }
    }
    filler
}

fn spec(format: OutputFormat) -> sdl::SDL_AudioSpec {
    sdl::SDL_AudioSpec {
        format: sdl::SDL_AUDIO_F32,
        channels: c_int::from(format.channels),
        freq: c_int::try_from(format.rate).unwrap_or(c_int::MAX),
    }
}

/// Opens a logical device on `target`, playing at once.
fn open_device(target: &Target) -> Result<sdl::SDL_AudioDeviceID, String> {
    // SAFETY: a null spec opens the device in its own format.
    let device = unsafe { sdl::SDL_OpenAudioDevice(target.id(), std::ptr::null()) };
    if device.0 == 0 {
        Err(sdl_error())
    } else {
        Ok(device)
    }
}

/// A device's current format; 48 kHz stereo if SDL can't tell.
fn device_format(device: sdl::SDL_AudioDeviceID) -> OutputFormat {
    let mut s = sdl::SDL_AudioSpec::default();
    let mut frames: c_int = 0;
    // SAFETY: both out pointers are valid for the call.
    let ok = unsafe { sdl::SDL_GetAudioDeviceFormat(device, &mut s, &mut frames) };
    match (ok, u32::try_from(s.freq), u16::try_from(s.channels)) {
        (true, Ok(rate), Ok(channels)) if rate > 0 && channels > 0 => {
            OutputFormat { rate, channels }
        }
        _ => SILENT_FORMAT,
    }
}

/// The playback devices SDL sees, by ID and name.
fn playback_devices() -> Vec<(u32, String)> {
    let mut count: c_int = 0;
    // SAFETY: `count` is a valid out pointer; the array is freed below.
    let ids = unsafe { sdl::SDL_GetAudioPlaybackDevices(&mut count) };
    if ids.is_null() {
        return Vec::new();
    }
    // SAFETY: SDL returned `count` IDs at `ids`.
    let list = unsafe { std::slice::from_raw_parts(ids, usize::try_from(count).unwrap_or(0)) };
    let devices = list
        .iter()
        .map(|&id| {
            // SAFETY: a non-null name is a valid NUL-terminated string owned by SDL.
            let name = unsafe {
                let p = sdl::SDL_GetAudioDeviceName(id);
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            (id.0, name)
        })
        .collect();
    // SAFETY: the array came from SDL and is freed once.
    unsafe { sdl::SDL_free(ids.cast()) };
    devices
}

/// SDL's request for more output: fills it from the source, in the format the source wants
/// for the device's current one.
unsafe extern "C" fn feed(
    userdata: *mut c_void,
    stream: *mut sdl::SDL_AudioStream,
    additional: c_int,
    _total: c_int,
) {
    // SAFETY: `userdata` is the output's filler, which outlives the stream; SDL calls this
    // with the stream locked, so one call at a time uses it.
    let filler = unsafe { &mut *userdata.cast::<Filler>() };
    let wanted = filler.wanted();
    if wanted != filler.format {
        // SAFETY: the stream is valid during its callback, and the lock SDL holds is
        // recursive; data put from now on is in the new format.
        unsafe { sdl::SDL_SetAudioStreamFormat(stream, &spec(wanted), std::ptr::null()) };
        filler.format = wanted;
    }
    let frame_bytes = 4 * usize::from(wanted.channels);
    let frames = usize::try_from(additional)
        .unwrap_or(0)
        .div_ceil(frame_bytes);
    filler.fill(frames, |chunk| {
        let bytes = c_int::try_from(std::mem::size_of_val(chunk)).unwrap_or(c_int::MAX);
        // SAFETY: `chunk` is valid for the call, and SDL copies it.
        unsafe { sdl::SDL_PutAudioStreamData(stream, chunk.as_ptr().cast(), bytes) };
    });
}

/// SDL's event watch: notes that a playback device was added, removed, or changed format.
/// Runs on whichever thread pushes the event.
unsafe extern "C" fn watch(userdata: *mut c_void, event: *mut sdl::SDL_Event) -> bool {
    // SAFETY: `event` is valid for the call, every event starts with its type, and audio
    // device events carry `adevice`; `userdata` is the output's shared state, valid while
    // the watch is installed.
    unsafe {
        let ty = sdl::SDL_EventType((*event).r#type);
        let audio = ty == sdl::SDL_EVENT_AUDIO_DEVICE_ADDED
            || ty == sdl::SDL_EVENT_AUDIO_DEVICE_REMOVED
            || ty == sdl::SDL_EVENT_AUDIO_DEVICE_FORMAT_CHANGED;
        if audio && !(*event).adevice.recording {
            (*userdata.cast::<Shared>())
                .changed
                .store(true, Ordering::Release);
        }
    }
    true
}

#[cfg(test)]
mod tests;
