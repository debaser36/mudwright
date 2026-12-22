//! A Tracy capture of a profiled run holds a span for each engine system and worker job kind
//! that ran, and a GPU span for each render pass (ENG-DIAG-024). The run is a child process with
//! a port of its own, captured by the dev shell's tracy-capture and read by tracy-csvexport.
#![cfg(all(feature = "profiler", target_os = "linux"))]

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use mudwright_core::{JobClass, WorkerPool, profiler};
use mudwright_ecs::{Phase, ScheduleBuilder, World};
use mudwright_render::GpuPass;

/// Set in the child process: the port its profiler listens on.
const CHILD: &str = "MUDWRIGHT_PROFILER_CHILD";
/// The frames the child runs, as many as the benchmark scene's capture.
const FRAMES: u64 = 600;
const SYSTEMS: [(Phase, &str); 3] = [
    (Phase::PreTick, "profiled_input"),
    (Phase::Tick, "profiled_movement"),
    (Phase::RenderExtract, "profiled_extract"),
];

fn stream_job(pool: &mut WorkerPool<u64>) {
    pool.submit(JobClass::Background, || 1_u64, |n, total| *total += n);
}

fn cook_job(pool: &mut WorkerPool<u64>) {
    pool.submit(JobClass::Urgent, || 2_u64, |n, total| *total += n);
}

/// The child: waits for the capture, then runs the frames.
#[test]
fn profiled_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    profiler::start();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !profiler::connected() {
        assert!(Instant::now() < deadline, "no capture connected");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut world = World::new();
    let mut builder = ScheduleBuilder::default();
    for (phase, name) in SYSTEMS {
        builder.add(phase, name, |_: &mut World, _: &mut _| {
            std::hint::black_box(0);
        });
    }
    let mut schedule = builder.build(&mut world);
    let mut pool = WorkerPool::<u64>::with_logical_cores(4);
    let mut timeline = profiler::GpuTimeline::new();
    let mut total = 0;
    for frame in 0..FRAMES {
        for (phase, _) in SYSTEMS {
            schedule.run_phase(&mut world, phase);
        }
        stream_job(&mut pool);
        cook_job(&mut pool);
        pool.wait_for_results(2);
        pool.apply_results(&mut total, || true);
        let mut tick = 1_000_000 + frame * 20_000;
        for pass in GpuPass::ALL {
            timeline.span(pass.column(), tick, tick + 1_000, 1.0);
            tick += 1_000;
        }
        profiler::frame_mark();
    }
    assert_eq!(total, 3 * FRAMES);
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn wait(mut child: Child, what: &str, limit: Duration) {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{what} failed: {status}");
            return;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("{what} didn't finish within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn export(trace: &Path, gpu: bool) -> String {
    let mut command = Command::new("tracy-csvexport");
    if gpu {
        command.arg("-g");
    }
    let out = command
        .arg(trace)
        .output()
        .expect("tracy-csvexport, from the dev shell");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

// A viewer on the same machine connects through the loopback address (ENG-DIAG-023); core's
// profiler test checks the listener is bound to loopback only, so another machine finds none.
// req: ENG-DIAG-023, ENG-DIAG-024
#[test]
fn a_capture_has_a_span_for_each_system_and_job_kind_and_a_gpu_span_for_each_pass() {
    let dir = std::env::temp_dir().join(format!("mudwright-profiler-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let trace = dir.join("capture.tracy");
    let port = free_port().to_string();
    let capture = Command::new("tracy-capture")
        .args(["-a", "127.0.0.1", "-p", &port, "-f", "-o"])
        .arg(&trace)
        .stdout(Stdio::null())
        .spawn()
        .expect("tracy-capture, from the dev shell");
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "profiler::profiled_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, &port)
        .env("TRACY_PORT", &port)
        .spawn()
        .unwrap();
    wait(child, "the profiled child", Duration::from_secs(120));
    wait(capture, "tracy-capture", Duration::from_secs(60));

    let zones = export(&trace, false);
    let names: Vec<&str> = zones
        .lines()
        .skip(1)
        .filter_map(|l| l.split(',').next())
        .collect();
    for (_, system) in SYSTEMS {
        assert!(
            names.contains(&system),
            "no span of system {system}: {names:?}"
        );
    }
    for job in ["stream_job", "cook_job"] {
        let kind = format!("profiler::{job}");
        assert!(
            names.iter().any(|n| n.ends_with(&kind)),
            "no span of job kind {kind}: {names:?}"
        );
    }
    let gpu = export(&trace, true);
    for pass in GpuPass::ALL {
        assert!(
            gpu.lines()
                .any(|l| l.split(',').next() == Some(pass.column())),
            "no GPU span of {}",
            pass.column()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
