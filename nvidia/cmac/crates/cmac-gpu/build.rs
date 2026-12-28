//! Compiles D3D12 Memory Allocator and the layer's two C functions over it (`d3d12ma/`), for
//! `src/texheap.rs`. Only a Windows target has D3D12.

fn main() {
    // (`cmac_counting`: the build that counts which code runs hot, `cmac-gpu`'s `counting.rs`,
    // 2026-12-26. Said here: the workspace's own file is part of every kept translation's key.)
    println!("cargo:rustc-check-cfg=cfg(cmac_counting)");
    println!("cargo:rerun-if-changed=d3d12ma");
    // The directory line covers files added or removed; these name the files
    // compiled below and the header both of them include, so an edit of one
    // reruns the build even where a directory timestamp would not.
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.cpp");
    println!("cargo:rerun-if-changed=d3d12ma/D3D12MemAlloc.h");
    println!("cargo:rerun-if-changed=d3d12ma/shim.cpp");
    println!("cargo:rerun-if-changed=d3d12ma/seh_guard.c");
    // The tests' virtual heaps (LarpCity #3700, 2026-12-12, round 8).
    println!("cargo:rerun-if-changed=d3d12ma/test_shim.cpp");
    println!("cargo:rerun-if-changed=../cmac-hle/src/weather/varied/guard.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // `test_shim.cpp`: the helpers of `texheap`'s allocator tests, on virtual blocks (no device). From
    // LarpCity (larpcity/larp, GPL-3.0) #3700 1b7272e6 (2026-12-12, round 8), which compiles it only
    // under a test-only feature of the crate; here it is always compiled, as an object of its own in
    // the static library, which a linker takes only where a symbol of it is named: by the tests alone.
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include("d3d12ma")
        .file("d3d12ma/D3D12MemAlloc.cpp")
        .file("d3d12ma/shim.cpp")
        .file("d3d12ma/test_shim.cpp")
        .warnings(false)
        // `shim.cpp` catches what its counts of the pieces may throw (2026-12-25).
        .flag_if_supported("/EHsc")
        .compile("cmac_d3d12ma");
    // The guard around the driver's compiler (`src/pipeline/seh.rs`, `CMAC_COMPILER_SEH`): plain
    // C, for MSVC's `__try`/`__except`. From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later)
    // fdfe2bd, by Gabriel (2026-12-10).
    cc::Build::new().file("d3d12ma/seh_guard.c").warnings(false).compile("cmac_seh_guard");
    // 2026-12-22. The varied weather's guarded calls into the title (`cmac-hle`'s `weather::varied`). Compiled here
    // because this crate under it compiles C already: a build step of its own would change `Cargo.lock`.
    cc::Build::new().file("../cmac-hle/src/weather/varied/guard.c").warnings(false).compile("cmac_weather_guard");
}
