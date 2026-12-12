//! Compiles D3D12 Memory Allocator and the layer's two C functions over it (`d3d12ma/`), for
//! `src/texheap.rs`. Only a Windows target has D3D12.

fn main() {
    println!("cargo:rerun-if-changed=d3d12ma");
    // The directory line covers files added or removed; these name the files
    // compiled below and the header both of them include, so an edit of one
    // reruns the build even where a directory timestamp would not.
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.cpp");
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.h");
    println!("cargo:rerun-if-changed=d3d12ma/shim.cpp");
    println!("cargo:rerun-if-changed=d3d12ma/seh_guard.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include("d3d12ma")
        .file("d3d12ma/D3D12MemAlloc.cpp")
        .file("d3d12ma/shim.cpp")
        .warnings(false)
        .compile("cmac_d3d12ma");
    // The guard around the driver's compiler (`src/pipeline/seh.rs`, `CMAC_COMPILER_SEH`): plain
    // C, for MSVC's `__try`/`__except`. From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later)
    // fdfe2bd, by Gabriel (2026-12-10).
    cc::Build::new().file("d3d12ma/seh_guard.c").warnings(false).compile("cmac_seh_guard");
}
