//! The full profiler (ENG-DIAG, Full profiler; ADR-0033): span macros that wrap the
//! `profiling` crate, and Tracy behind the `profiler` feature. Without the feature every macro
//! and function here compiles to nothing, and no Tracy code is linked (ENG-DIAG-022).
//!
//! With it, Tracy starts at the first span or at [`start`], in on-demand mode, listening on
//! localhost only and without broadcast (ENG-DIAG-023); the workspace manifest picks those
//! features. A viewer of the Tracy version named there connects to it.

#[doc(hidden)]
pub use profiling;

/// Whether this build has the full profiler.
pub const ENABLED: bool = cfg!(feature = "profiler");

/// Opens a span named `$name` that lasts until the end of the enclosing block. A literal name
/// costs nothing per call beyond Tracy's own span; any other `&str` is copied into each span.
#[cfg(feature = "profiler")]
#[macro_export]
macro_rules! span {
    ($name:literal) => {
        $crate::profiler::profiling::scope!($name);
    };
    ($name:expr) => {
        $crate::profiler::profiling::scope!($name);
    };
}

/// Opens a span named `$name` that lasts until the end of the enclosing block. A literal name
/// costs nothing per call beyond Tracy's own span; any other `&str` is copied into each span.
#[cfg(not(feature = "profiler"))]
#[macro_export]
macro_rules! span {
    ($name:literal) => {};
    ($name:expr) => {
        let _ = &$name;
    };
}

/// Starts the profiler now, so a viewer can connect before the first span; spans start it too.
pub fn start() {
    // With delayed init, Tracy starts at its first event, not at `Client::start`.
    #[cfg(feature = "profiler")]
    tracy_client::Client::start().message("profiler started", 0);
}

/// Marks the end of a frame on the profiler's timeline.
pub fn frame_mark() {
    profiling::finish_frame!();
}

/// Names the calling thread on the profiler's timeline.
pub fn register_thread(name: &str) {
    let _ = name;
    profiling::register_thread!(name);
}

/// Whether a viewer or capture is connected: always false without the profiler feature.
pub fn connected() -> bool {
    #[cfg(feature = "profiler")]
    return tracy_client::Client::is_connected();
    #[cfg(not(feature = "profiler"))]
    false
}

/// The job kind of a worker job whose work is `W`: the path of the function that submitted it,
/// which is how Rust names its closure, without the closure suffixes. Worker spans carry it
/// (ENG-DIAG, Full profiler).
pub fn job_kind<W>() -> &'static str {
    let mut name = std::any::type_name::<W>();
    while let Some(rest) = name.strip_suffix("::{{closure}}") {
        name = rest;
    }
    name
}

/// One GPU timeline on the profiler, fed with timestamps read back from the GPU (ENG-REN): a
/// Tracy GPU context. Without the profiler feature it keeps nothing.
#[derive(Default)]
pub struct GpuTimeline {
    #[cfg(feature = "profiler")]
    context: Option<tracy_client::GpuContext>,
    #[cfg(feature = "profiler")]
    failed: bool,
}

impl std::fmt::Debug for GpuTimeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuTimeline").finish_non_exhaustive()
    }
}

impl GpuTimeline {
    /// A timeline whose Tracy context is made at its first span.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a span named `name` from GPU tick `start` to `end`, `period` nanoseconds per tick.
    /// The first span calibrates the timeline: its start is taken as the GPU time when it is
    /// added, so the timeline sits a few frames late against the CPU's, by the readback's lag.
    pub fn span(&mut self, name: &str, start: u64, end: u64, period: f32) {
        #[cfg(feature = "profiler")]
        {
            let ticks = |t: u64| i64::try_from(t).unwrap_or(i64::MAX);
            if self.context.is_none() && !self.failed {
                let made = tracy_client::Client::start().new_gpu_context(
                    Some("GPU"),
                    tracy_client::GpuContextType::Vulkan,
                    ticks(start),
                    period,
                );
                match made {
                    Ok(context) => self.context = Some(context),
                    Err(e) => {
                        self.failed = true;
                        log::warn!("the profiler's GPU timeline is off: {e:?}");
                    }
                }
            }
            let Some(context) = &self.context else { return };
            // A span is ended on the CPU at once: its place on the timeline is the ticks'.
            if let Ok(mut span) = context.span_alloc(name, "", file!(), line!()) {
                span.end_zone();
                span.upload_timestamp_start(ticks(start));
                span.upload_timestamp_end(ticks(end));
            }
        }
        #[cfg(not(feature = "profiler"))]
        let _ = (name, start, end, period);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit<W: FnOnce()>(_work: W) -> &'static str {
        job_kind::<W>()
    }

    // req: ENG-DIAG-024
    #[test]
    fn a_job_kind_is_the_function_that_submitted_the_job() {
        let kind = submit(|| ());
        assert!(
            kind.ends_with("profiler::tests::a_job_kind_is_the_function_that_submitted_the_job"),
            "{kind}"
        );
        let outer = || submit(|| ());
        let nested = outer();
        assert_eq!(nested, kind);
    }

    #[test]
    fn spans_compile_with_literal_and_other_names() {
        let name = String::from("dynamic");
        span!("literal");
        span!(name.as_str());
        frame_mark();
        assert_eq!(ENABLED, cfg!(feature = "profiler"));
    }
}
