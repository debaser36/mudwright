//! Pipeline creation and the pipeline cache (ENG-REN, Shaders and pipelines).
//!
//! Every pipeline render creates goes through [`Device`], which counts it (ENG-REN-030),
//! times it with its shader modules, and hands the driver the pipeline cache, so Boot after
//! the first launch reads compiled pipelines instead of compiling them (ENG-REN-031).
//!
//! The cache file holds a header of five text lines, then wgpu's cache data:
//!
//! ```text
//! mudwright pipeline cache 1
//! <the GPU: wgpu's cache key, from the vendor and device IDs>
//! <the driver and its version>
//! <the build: the engine's version and profile>
//! <the data's xxHash3 checksum, in hex>
//! ```
//!
//! A file whose header doesn't match the running GPU, driver, and build, or that fails to
//! read or check, is discarded, and the cache is rebuilt from empty.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use twox_hash::XxHash3_64;

/// The first header line, naming the file's format and its version.
const MAGIC: &str = "mudwright pipeline cache 1";

/// What became of the pipeline cache file when the device was created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineCacheState {
    /// No cache: no cache directory was given, or the driver has no pipeline cache.
    Off,
    /// There was no cache file yet; the cache starts empty.
    Empty,
    /// The cache file matched the GPU, driver, and build, and was handed to the driver.
    Loaded,
    /// The cache file didn't match or failed to load; the cache starts empty.
    Discarded,
}

/// The cache's file and the header that a file must carry to be used.
#[derive(Debug)]
struct CacheFile {
    path: PathBuf,
    /// The first four header lines, each ended by a line feed.
    header: String,
}

/// The GPU device, through which render creates every pipeline.
///
/// It dereferences to wgpu's device for everything else; its own pipeline-creating methods
/// shadow wgpu's, so no pipeline is created around the count, the timer, and the cache.
#[derive(Debug)]
pub(crate) struct Device {
    device: wgpu::Device,
    cache: Option<(wgpu::PipelineCache, CacheFile)>,
    state: PipelineCacheState,
    created: AtomicU64,
    /// Nanoseconds spent creating pipelines and shader modules.
    nanos: AtomicU64,
}

impl Deref for Device {
    type Target = wgpu::Device;

    fn deref(&self) -> &wgpu::Device {
        &self.device
    }
}

impl Device {
    /// Wraps `device`, with a pipeline cache file in `dir` if one is given and the device
    /// has the pipeline cache feature.
    pub(super) fn new(device: wgpu::Device, info: &wgpu::AdapterInfo, dir: Option<&Path>) -> Self {
        let key = wgpu::util::pipeline_cache_key(info);
        let supported = device.features().contains(wgpu::Features::PIPELINE_CACHE);
        let (cache, state) = match (dir, key) {
            (Some(dir), Some(key)) if supported => {
                let file = CacheFile {
                    path: dir.join(format!("{key}.bin")),
                    header: header(&key, info),
                };
                let (data, state) = file.read();
                // SAFETY: `data` is only ever bytes that `PipelineCache::get_data` returned
                // on an adapter with the same cache key, driver, and build: `read` returns
                // nothing for a file whose header names another, or whose bytes changed
                // since `save` wrote them (the checksum). wgpu validates its own header in
                // the data again, and `fallback` gives an empty cache if it rejects them.
                let cache = unsafe {
                    device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                        label: Some("render"),
                        data: data.as_deref(),
                        fallback: true,
                    })
                };
                (Some((cache, file)), state)
            }
            _ => (None, PipelineCacheState::Off),
        };
        Self {
            device,
            cache,
            state,
            created: AtomicU64::new(0),
            nanos: AtomicU64::new(0),
        }
    }

    /// Creates a render pipeline with the pipeline cache, counting and timing it.
    pub(crate) fn create_render_pipeline(
        &self,
        desc: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let mut desc = desc.clone();
        desc.cache = self.cache.as_ref().map(|(c, _)| c);
        self.timed(|| self.device.create_render_pipeline(&desc))
    }

    /// Creates a compute pipeline with the pipeline cache, counting and timing it.
    pub(crate) fn create_compute_pipeline(
        &self,
        desc: &wgpu::ComputePipelineDescriptor<'_>,
    ) -> wgpu::ComputePipeline {
        let mut desc = desc.clone();
        desc.cache = self.cache.as_ref().map(|(c, _)| c);
        self.timed(|| self.device.create_compute_pipeline(&desc))
    }

    /// Creates a shader module, timing it with pipeline creation: compiling the shader is
    /// most of what a pipeline costs without the cache.
    pub(crate) fn create_shader_module(
        &self,
        desc: wgpu::ShaderModuleDescriptor<'_>,
    ) -> wgpu::ShaderModule {
        let start = Instant::now();
        let module = self.device.create_shader_module(desc);
        self.add_time(start);
        module
    }

    fn timed<T>(&self, create: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let pipeline = create();
        self.add_time(start);
        self.created.fetch_add(1, Ordering::Relaxed);
        pipeline
    }

    fn add_time(&self, start: Instant) {
        let nanos = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.nanos.fetch_add(nanos, Ordering::Relaxed);
    }

    /// The pipelines created so far.
    pub(super) fn pipelines_created(&self) -> u64 {
        self.created.load(Ordering::Relaxed)
    }

    /// The time spent creating pipelines and their shader modules so far.
    pub(super) fn pipeline_time(&self) -> Duration {
        Duration::from_nanos(self.nanos.load(Ordering::Relaxed))
    }

    /// What became of the cache file when the device was created.
    pub(super) fn cache_state(&self) -> PipelineCacheState {
        self.state
    }

    /// Writes the cache's data to its file, replacing the old one. False, with a warning
    /// logged, if there is no cache or writing failed.
    pub(super) fn save_cache(&self) -> bool {
        let Some((cache, file)) = &self.cache else {
            return false;
        };
        let Some(data) = cache.get_data() else {
            return false;
        };
        match file.write(&data) {
            Ok(()) => true,
            Err(e) => {
                log::warn!(
                    "can't write the pipeline cache {}: {e}",
                    file.path.display()
                );
                false
            }
        }
    }
}

/// The header lines a cache file must start with on this GPU, driver, and build.
fn header(key: &str, info: &wgpu::AdapterInfo) -> String {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let line = |s: &str| s.replace(['\n', '\r'], " ");
    format!(
        "{MAGIC}\n{}\n{}\n{} {profile}\n",
        line(key),
        line(&format!("{} {}", info.driver, info.driver_info)),
        env!("CARGO_PKG_VERSION"),
    )
}

impl CacheFile {
    /// The file's data if its header and checksum match, and what became of it.
    fn read(&self) -> (Option<Vec<u8>>, PipelineCacheState) {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (None, PipelineCacheState::Empty);
            }
            Err(e) => {
                log::warn!("pipeline cache {} discarded: {e}", self.path.display());
                return (None, PipelineCacheState::Discarded);
            }
        };
        match self.check(&bytes) {
            Ok(data) => (Some(data.to_vec()), PipelineCacheState::Loaded),
            Err(why) => {
                log::info!("pipeline cache {} discarded: {why}", self.path.display());
                (None, PipelineCacheState::Discarded)
            }
        }
    }

    /// The data after the header, if the header matches and the data passes its checksum.
    fn check<'a>(&self, bytes: &'a [u8]) -> Result<&'a [u8], &'static str> {
        let rest = bytes
            .strip_prefix(self.header.as_bytes())
            .ok_or("made for another GPU, driver, or build")?;
        let end = rest
            .iter()
            .position(|&b| b == b'\n')
            .ok_or("its header is cut off")?;
        let (sum, data) = (&rest[..end], &rest[end + 1..]);
        let sum = std::str::from_utf8(sum)
            .ok()
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or("its checksum is unreadable")?;
        if XxHash3_64::oneshot(data) != sum {
            return Err("its data fails the checksum");
        }
        Ok(data)
    }

    /// Writes the header and `data` to a temporary file, then renames it over the cache file,
    /// so a crash mid-write never leaves a half-written cache.
    fn write(&self, data: &[u8]) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut bytes = Vec::with_capacity(self.header.len() + 17 + data.len());
        bytes.extend_from_slice(self.header.as_bytes());
        bytes.extend_from_slice(format!("{:016x}\n", XxHash3_64::oneshot(data)).as_bytes());
        bytes.extend_from_slice(data);
        let temp = self.path.with_extension("tmp");
        std::fs::write(&temp, &bytes)?;
        std::fs::rename(&temp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, build: &str) -> CacheFile {
        CacheFile {
            path: dir.join("cache.bin"),
            header: format!("{MAGIC}\ngpu\ndriver 1\n{build}\n"),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mudwright-render-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    // req: ENG-REN-031
    #[test]
    fn a_cache_file_is_used_only_by_its_gpu_driver_and_build_and_only_unchanged() {
        let dir = temp_dir("cache-file");
        let ours = file(&dir, "1.0 debug");
        assert_eq!(ours.read(), (None, PipelineCacheState::Empty));

        ours.write(b"compiled pipelines").unwrap();
        assert_eq!(
            ours.read(),
            (
                Some(b"compiled pipelines".to_vec()),
                PipelineCacheState::Loaded
            )
        );

        // Another build, driver, or GPU discards it.
        assert_eq!(
            file(&dir, "1.1 debug").read(),
            (None, PipelineCacheState::Discarded)
        );
        let other_driver = CacheFile {
            path: dir.join("cache.bin"),
            header: format!("{MAGIC}\ngpu\ndriver 2\n1.0 debug\n"),
        };
        assert_eq!(other_driver.read().1, PipelineCacheState::Discarded);

        // A changed byte in the data, or a cut-off file, fails to load.
        let mut bytes = std::fs::read(&ours.path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&ours.path, &bytes).unwrap();
        assert_eq!(ours.read(), (None, PipelineCacheState::Discarded));
        std::fs::write(&ours.path, &ours.header.as_bytes()[..10]).unwrap();
        assert_eq!(ours.read(), (None, PipelineCacheState::Discarded));

        // Rebuilt: the next write replaces it, and it loads again.
        ours.write(b"rebuilt").unwrap();
        assert_eq!(ours.read().0.as_deref(), Some(&b"rebuilt"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_header_names_the_driver_and_build_on_one_line_each() {
        let info = wgpu::AdapterInfo {
            driver: "drv\n2".into(),
            driver_info: "x".into(),
            ..wgpu::AdapterInfo::new(wgpu::DeviceType::Cpu, wgpu::Backend::Vulkan)
        };
        let header = header("key", &info);
        let lines: Vec<&str> = header.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], MAGIC);
        assert_eq!(lines[2], "drv 2 x");
        assert!(lines[3].starts_with(env!("CARGO_PKG_VERSION")));
    }
}
