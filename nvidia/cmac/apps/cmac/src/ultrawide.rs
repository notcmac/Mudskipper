//! Ultrawide and any-resolution output (`CMAC_ULTRAWIDE=1`, the F1 menu's
//! Ultrawide row; off by default): the title is made to draw at the output
//! size asked for, or at the monitor's own where none is asked for, with its
//! camera, HUD, menus, pause map and loading art fitted to that shape.
//!
//! The edits of the title's code are VI-Ultrawide v0.1.9 by outcome
//! (github.com/outcome/VI-Ultrawide), as vodka built it in (skuza-oss/vodka,
//! GPL-3.0-or-later, 0e0b3ca and e414efc): the `cmac-ultrawide` crate
//! plans them, this module asks for them and writes them. Ported 2026-12-10
//! without vodka's mod loader, its options file and anything that touches
//! the game's files: the options are switches of ours, and the list is
//! written once here, before the title starts.
//!
//! It goes in after every hook of the layer's, so what it finds changed it
//! adapts to or refuses: every byte it would change is compared first, and
//! one difference writes nothing (the log names where). With it on, the
//! layer's own output paths stay out (`hooks::ultrawide_output`, the UI pool
//! of a custom size, the virtual HUD): the edits size those themselves.
//!
//! - `CMAC_ULTRAWIDE=1` (or `on`): on. Only game build 1.0.2.1.
//! - `CMAC_ULTRAWIDE_HUD=<0.8..2>`: the HUD's and menus' size on top of
//!   their 4K proportions (1 unless set; 0.8 is a fifth smaller).
//! - `CMAC_ULTRAWIDE_LOADING=fill`: loading screen art zoomed to fill the
//!   screen, as the title does; unset or `fit`: shown whole, with bars.

use std::cell::RefCell;
use std::ffi::c_void;

use cmac_ultrawide::{Options, Refused};

/// Whether a `CMAC_ULTRAWIDE` value turns it on: `1` or `on`.
fn switch(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("on"))
}

/// Whether ultrawide output is asked for (`CMAC_ULTRAWIDE`).
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| switch(std::env::var("CMAC_ULTRAWIDE").ok().as_deref()))
}

/// The output size the title is edited for when ultrawide output is on:
/// `requested` (the resolution row or `CMAC_RESOLUTION`) where it is one the
/// edits take, else the primary monitor's own size, as VI-Ultrawide's
/// `auto_res` does. `None`: off, or no usable size (said in the log).
pub fn size(requested: Option<(u32, u32)>) -> Option<(u32, u32)> {
    if !on() {
        // A size only these edits can make turns them on by itself (2026-12-22).
        let any = crate::output_budget::needs_edits(requested)?;
        println!("resolution     {}x{} is outside the game's own list: its picture, interface and pools are fitted to it", any.0, any.1);
        return Some(any);
    }
    let chosen = choose(requested, monitor_size());
    match chosen {
        Some((w, h)) if requested == chosen => println!("ultrawide      on, for the output size asked for, {w}x{h}"),
        Some((w, h)) => println!("ultrawide      on, for the monitor's own size, {w}x{h}"),
        None => println!("ultrawide      asked for, but no output size from 640x360 to 7680x4320 is known; left out"),
    }
    chosen
}

/// [`size`]'s choice: the size asked for if it is in range, else the monitor's.
fn choose(requested: Option<(u32, u32)>, monitor: Option<(u32, u32)>) -> Option<(u32, u32)> {
    requested.filter(|&s| cmac_ultrawide::size_in_range(s)).or(monitor.filter(|&s| cmac_ultrawide::size_in_range(s)))
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetSystemMetrics(index: i32) -> i32;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(address: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
}

/// The primary monitor's size in its own pixels. Asked per-monitor DPI
/// aware: a process that declared nothing is told the size divided by the
/// display scale (5120x2160 at 150% came back as 3413x1440; vodka e414efc).
fn monitor_size() -> Option<(u32, u32)> {
    /// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
    const PER_MONITOR: isize = -4;
    // SAFETY: plain queries; the thread's awareness is put back.
    let (w, h) = unsafe {
        let was = SetThreadDpiAwarenessContext(PER_MONITOR);
        let size = (GetSystemMetrics(0), GetSystemMetrics(1)); // SM_CXSCREEN, SM_CYSCREEN
        if was != 0 {
            SetThreadDpiAwarenessContext(was);
        }
        size
    };
    (w > 0 && h > 0).then_some((w as u32, h as u32))
}

/// The options of this run for an output of `res`: the HUD scale and the
/// loading art from their switches; a native render where the layer's
/// upscaler is asked to render well above the title's own two thirds.
fn options(res: (u32, u32), hud: Option<&str>, loading: Option<&str>, render_scale: f32) -> Options {
    let hud_scale = hud.and_then(|text| {
        let scale = cmac_ultrawide::hud_scale_from(text);
        if scale.is_none() {
            println!("ultrawide      CMAC_ULTRAWIDE_HUD={} is no number from 0.8 to 2; ignored", text.trim());
        }
        scale
    });
    Options {
        res: Some(res),
        // (The F1 menu's field of view rows are the layer's own.)
        fov: None,
        hud_scale,
        loading_fill: loading.is_some_and(|v| v.trim().eq_ignore_ascii_case("fill")),
        native_render: render_scale > 0.70,
        hosted: false,
    }
}

/// Fresh, zeroed, executable memory of `bytes` within rel32 reach above
/// the image at `base` of `size` bytes (VI-Ultrawide's `alloc_near`): for
/// the HUD's stub page and the page pool's moved array. Never freed.
fn alloc_near(base: usize, size: usize, bytes: usize) -> Option<usize> {
    const COMMIT_RESERVE: u32 = 0x3000;
    const EXECUTE_READWRITE: u32 = 0x40;
    let start = (base + size + 0xffff) & !0xffff;
    (0..0x4000).map(|i| start + i * 0x10000).find_map(|at| {
        // SAFETY: a new allocation at an address of our asking; null where taken.
        let p = unsafe { VirtualAlloc(at as *mut c_void, bytes, COMMIT_RESERVE, EXECUTE_READWRITE) };
        (!p.is_null()).then_some(p as usize)
    })
}

/// Plans VI-Ultrawide's edits for an output of `res` on the mapped image
/// and writes them. `Ok(true)`: written, the title draws at `res`.
/// `Ok(false)`: nothing was written (another build, or code that differs;
/// said in the log), and the caller falls back on the layer's own sizing.
/// `Err`: a write failed part way, which must not run.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes, after every hook of
/// the layer's; no title thread runs yet.
pub unsafe fn apply(base: usize, size: usize, res: (u32, u32), hash: &str, series_s: bool) -> anyhow::Result<bool> {
    // What `near` handed out, as (offset from the base, length): read too.
    let blocks: RefCell<Vec<(usize, usize)>> = RefCell::new(Vec::new());
    let read = |rva: usize, n: usize| -> Option<Vec<u8>> {
        let end = rva.checked_add(n)?;
        let within = end <= size || blocks.borrow().iter().any(|&(at, len)| rva >= at && end <= at + len);
        // SAFETY: inside the mapped image or a block of ours (checked above).
        within.then(|| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) }.to_vec())
    };
    let mut near = |bytes: usize| -> Option<usize> {
        let at = alloc_near(base, size, bytes)? - base;
        blocks.borrow_mut().push((at, bytes));
        Some(at)
    };
    let o = options(
        res,
        std::env::var("CMAC_ULTRAWIDE_HUD").ok().as_deref(),
        std::env::var("CMAC_ULTRAWIDE_LOADING").ok().as_deref(),
        cmac_gpu::dlss::scale_asked(),
    );
    // A size that turned the edits on by itself: the heap, the page pool and the
    // back buffer pool stay the layer's own where those hold it (vodka v0.9.0's
    // `hosted`, 2026-12-22). The player's own ultrawide switch: as it was.
    let o = Options { hosted: !on() && cmac_ultrawide::host_covers(&o), ..o };
    let plan = match cmac_ultrawide::plan(&o, &read, &mut near) {
        Ok(plan) => plan,
        Err(why @ (Refused::NothingAsked | Refused::NotThisBuild(_) | Refused::Differs(_))) => {
            println!("ultrawide      left out, nothing changed: {why}");
            tracing::warn!("ultrawide: left out, nothing of the title changed: {why}");
            return Ok(false);
        }
    };
    for (at, old, new) in &plan.patches {
        // SAFETY: the caller's image (or a block of ours); `plan` compared
        // these bytes, and `patch` compares them again before it writes.
        unsafe { cmac_loader::patch(base + at, old, new) }
            .map_err(|e| anyhow::anyhow!("ultrawide: the edit at title+{at:#x} was not written ({e}); the title is part edited and is not started"))?;
    }
    if o.hosted {
        let ui = if plan.left_out.is_empty() { cmac_ultrawide::ui_size(&o).unwrap_or(res) } else { (3840, 2160) };
        crate::output_budget::sized(hash, base, series_s, res, ui);
    }
    if plan.left_out.is_empty() {
        if let Some(ui) = cmac_ultrawide::ui_size(&o) {
            let _ = cmac_core::ULTRAWIDE_UI.set(ui);
        }
        println!("ultrawide      game {}: {} edits written for {}x{}", plan.version, plan.patches.len(), res.0, res.1);
    } else {
        println!(
            "ultrawide      game {}: {} edits written for {}x{}; the HUD, menu, pause map and loading art edits were left out, the title's code differs there (first at title+{:#x})",
            plan.version,
            plan.patches.len(),
            res.0,
            res.1,
            plan.left_out[0]
        );
    }
    tracing::info!(
        width = res.0,
        height = res.1,
        edits = plan.patches.len(),
        hud_scale = ?o.hud_scale,
        loading_fill = o.loading_fill,
        native_render = o.native_render,
        left_out = ?plan.left_out,
        "ultrawide: VI-Ultrawide's edits written (CMAC_ULTRAWIDE)"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_unless_asked_for() {
        assert!(!switch(None));
        for off in ["", "0", "off", "yes", "2"] {
            assert!(!switch(Some(off)), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "ON"] {
            assert!(switch(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn the_size_asked_for_goes_before_the_monitors() {
        let monitor = Some((3440, 1440));
        assert_eq!(choose(Some((2560, 1080)), monitor), Some((2560, 1080)));
        assert_eq!(choose(None, monitor), monitor);
        // A size the edits do not take falls back on the monitor's; none known is none.
        assert_eq!(choose(Some((320, 200)), monitor), monitor);
        assert_eq!(choose(None, None), None);
        assert_eq!(choose(None, Some((100, 100))), None);
    }

    #[test]
    fn the_options_come_from_the_switches() {
        let o = options((3440, 1440), None, None, 0.5);
        assert_eq!((o.res, o.fov, o.hud_scale, o.loading_fill, o.native_render), (Some((3440, 1440)), None, None, false, false));
        let o = options((3440, 1440), Some(" 1.2 "), Some("FILL"), 1.0);
        assert_eq!((o.hud_scale, o.loading_fill, o.native_render), (Some(1.2), true, true));
        // Out of range or not a number: as if unset. Quality (0.667) is the title's own two thirds.
        let o = options((3440, 1440), Some("5"), Some("fit"), 2.0 / 3.0);
        assert_eq!((o.hud_scale, o.loading_fill, o.native_render), (None, false, false));
        assert!(options((3440, 1440), None, None, 0.77).native_render, "ultra quality renders past two thirds");
    }

    #[test]
    fn memory_near_the_image_is_within_reach_and_zeroed() {
        // An "image" of ours to be near to.
        let image = vec![0u8; 0x10000];
        let base = image.as_ptr() as usize;
        let at = alloc_near(base, image.len(), 0x2000).expect("room within 1 GiB above");
        assert!(at > base && at - base < 0x4100_0000, "within rel32 reach");
        // SAFETY: the block just made, 0x2000 bytes, readable and writable.
        let block = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, 0x2000) };
        assert!(block.iter().all(|&b| b == 0));
        block[0] = 0xc3;
        assert_eq!(block[0], 0xc3);
    }

    #[test]
    fn another_image_is_left_alone() {
        // Zeroes are no image of the title: refused, nothing written, no error.
        let image = vec![0u8; 0x1000];
        // SAFETY: `image` is live and readable for its length; nothing is written to it.
        let done = unsafe { apply(image.as_ptr() as usize, image.len(), (3440, 1440), "", false) };
        assert!(matches!(done, Ok(false)));
        assert!(image.iter().all(|&b| b == 0));
    }
}
