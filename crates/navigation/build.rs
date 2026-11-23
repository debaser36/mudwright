//! Builds the vendored Recast, Detour, and DetourCrowd sources and the C shim with `cc`, with
//! no CMake (ADR-0020).

use std::path::Path;

fn main() {
    let vendor = Path::new("vendor/recastnavigation");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++14")
        .warnings(false)
        // 64-bit polygon references: room for every tile and polygon a region needs.
        .define("DT_POLYREF64", None)
        .file("shim/mudwright_recast.cpp");
    for lib in ["Recast", "Detour", "DetourCrowd"] {
        let dir = vendor.join(lib);
        build.include(dir.join("Include"));
        let mut sources: Vec<_> = std::fs::read_dir(dir.join("Source"))
            .expect("the vendored sources are in the crate")
            .map(|e| e.expect("a readable directory entry").path())
            .filter(|p| p.extension().is_some_and(|e| e == "cpp"))
            .collect();
        sources.sort();
        build.files(sources);
    }
    build.compile("mudwright_recast");
    println!("cargo::rerun-if-changed=shim");
    println!("cargo::rerun-if-changed=vendor");
}
