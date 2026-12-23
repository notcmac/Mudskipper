//! Yellow-cast reduction (off unless asked for): the picture's surplus of red
//! and green over blue taken back a little, before frame generation, frame
//! warp and separate interface planes take the picture.
//!
//! From vodka v0.9.0's `color_filter.rs` (skuza-oss/vodka, e71f45a, its
//! ce38f2d, a port of somacoder's larpcity/larp pull request 3069;
//! GPL-3.0-or-later), 2026-12-22. Ours are the switch read here
//! (`CMAC_COLOR_FILTER`, 0 to 100, the menu's row calls [`ask`]), lists of its
//! own as DLSS 5's ([`crate::dlss::nr`]), and the pipeline made with the swap
//! chain ([`warm`]): none is made once the world shows.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Once};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::dlss::nr;
use crate::host::{Host, transition};
use crate::resource::HostTexture;

static REDUCTION: AtomicU32 = AtomicU32::new(0);
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);
static ENV: Once = Once::new();

/// What `CMAC_COLOR_FILTER` holds, in percent: 0 to 100, a `%` allowed.
fn parse(text: &str) -> Option<f64> {
    let text = text.trim();
    let percent = text.strip_suffix('%').unwrap_or(text).trim().parse::<f64>().ok()?;
    (percent.is_finite() && (0.0..=100.0).contains(&percent)).then_some(percent)
}

fn store(value: Option<f64>) {
    REDUCTION.store(value.unwrap_or(0.0).clamp(0.0, 100.0).round() as u32, Ordering::Relaxed);
}

/// The switch, before anything else sets or reads the strength.
fn env() {
    ENV.call_once(|| {
        let Ok(text) = std::env::var("CMAC_COLOR_FILTER") else { return };
        match parse(&text) {
            Some(percent) => {
                store(Some(percent));
                if percent > 0.0 {
                    tracing::info!(percent, "colour filter: yellow-cast reduction (CMAC_COLOR_FILTER)");
                }
            }
            None if text.trim().is_empty() => {}
            None => tracing::warn!(value = text, "colour filter: CMAC_COLOR_FILTER is not 0 to 100; off"),
        }
    });
}

/// The menu's row: percent, at once; none is off.
pub fn ask(value: Option<f64>) {
    env();
    store(value);
}

pub fn reduction_percent() -> u32 {
    env();
    REDUCTION.load(Ordering::Relaxed)
}

/// A word for the menu where it is asked for and cannot be done.
pub fn status() -> String {
    if reduction_percent() != 0 && UNAVAILABLE.load(Ordering::Relaxed) {
        "Colour filter unavailable for this picture.".into()
    } else {
        String::new()
    }
}

fn unavailable(reason: impl std::fmt::Display) {
    if !UNAVAILABLE.swap(true, Ordering::Relaxed) {
        tracing::warn!(%reason, "colour filter: showing the unmodified picture");
    }
}

/// The pass's pipeline for a swap chain of `format`, where that is made.
pub(crate) fn warm(host: &Host, format: DXGI_FORMAT) {
    if !crate::planes::warm_corrected(host, format) {
        tracing::debug!(format = format.0, "colour filter: no pipeline for this swap chain's format");
    }
}

/// A list of ours, our fence's value behind its last run, and the pictures it
/// reads and writes until then.
struct Work {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    sent: u64,
    held: Option<(nr::Held, Arc<HostTexture>)>,
}

/// Owned by the presenter. Each list keeps both pictures until its fence passes.
#[derive(Default)]
pub(crate) struct Filter {
    output: Option<Arc<HostTexture>>,
    fence: Option<ID3D12Fence>,
    sent: u64,
    lists: Vec<Work>,
}

impl Filter {
    pub(crate) fn resize(&mut self) {
        self.output = None;
    }

    /// The corrected picture, or none: off, or not possible for this one (the
    /// title's is then shown as it is).
    pub(crate) fn present(
        &mut self,
        host: &Host,
        scene: &HostTexture,
        size: [u32; 2],
        format: DXGI_FORMAT,
    ) -> Option<Arc<HostTexture>> {
        let percent = reduction_percent();
        if self.fence.is_none() {
            if percent == 0 {
                return None;
            }
            // SAFETY: a fence for our own lists on the graphics queue.
            match unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) } {
                Ok(fence) => self.fence = Some(fence),
                Err(error) => {
                    unavailable(error);
                    return None;
                }
            }
        }
        let fence = self.fence.as_ref()?;
        // SAFETY: our fence, signalled only after each draw.
        let finished = unsafe { fence.GetCompletedValue() };
        if finished == u64::MAX {
            crate::host::fail(format_args!("colour filter: device removed while checking the submission fence"));
        }
        if percent == 0 {
            if finished >= self.sent {
                *self = Self::default();
            }
            return None;
        }
        // Let go of what every finished list held, also where a shallower
        // queue means some are never chosen again.
        for work in &mut self.lists {
            if work.sent <= finished {
                work.held = None;
            }
        }
        // SAFETY: the scene belongs to this present. Refused before a list or
        // a view is made.
        let desc = unsafe { scene.texture.GetDesc() };
        let Some(kind) =
            nr::picture(desc.Format, crate::hdr::hdr_active()).filter(|p| nr::valid_surface(&desc, size, format, *p))
        else {
            self.output = None;
            unavailable("unsupported scene format or dimensions");
            return None;
        };
        let index = match self.lists.iter().position(|work| work.sent <= finished) {
            Some(index) => index,
            None => match new_work(host) {
                Ok(work) => {
                    self.lists.push(work);
                    self.lists.len() - 1
                }
                Err(error) => {
                    unavailable(error);
                    return None;
                }
            },
        };
        if self.output.is_none() {
            match nr::texture(host, size, format, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_STATE_COMMON) {
                Ok(target) => {
                    self.output = Some(Arc::new(HostTexture::own(target, D3D12_RESOURCE_STATE_COMMON.0 as u32)));
                }
                Err(error) => {
                    unavailable(error);
                    return None;
                }
            }
        }
        let target = self.output.clone()?;
        let work = &mut self.lists[index];
        match record(host, work, scene, &target, size, format, kind.view, percent) {
            Ok(true) => {}
            Ok(false) => {
                unavailable("scene draw could not be recorded");
                return None;
            }
            Err(error) => {
                unavailable(error);
                return None;
            }
        }
        work.held = Some((nr::Held(Some(scene.texture.clone())), target.clone()));
        // Read after the title's compute work and before it uses the picture
        // again, as DLSS 5's.
        if let Err(error) = host.run_own_over_picture(&work.list, fence, self.sent + 1) {
            crate::host::fail(format_args!("colour filter: a submitted list could not be tracked ({error})"));
        }
        self.sent += 1;
        work.sent = self.sent;
        UNAVAILABLE.store(false, Ordering::Relaxed);
        Some(target)
    }
}

fn new_work(host: &Host) -> windows::core::Result<Work> {
    // SAFETY: plain object creation.
    unsafe {
        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList =
            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
        crate::host::name(&list, || "colour filter".to_owned());
        list.Close()?;
        Ok(Work { allocator, list, sent: 0, held: None })
    }
}

// Eight parts, each its own thing, as the planes' pass.
#[allow(clippy::too_many_arguments)]
fn record(
    host: &Host,
    work: &Work,
    scene: &HostTexture,
    target: &HostTexture,
    size: [u32; 2],
    format: DXGI_FORMAT,
    view: DXGI_FORMAT,
    percent: u32,
) -> windows::core::Result<bool> {
    let list = &work.list;
    let (read, unread) = crate::barriers::bracket(scene, crate::barriers::ACCESS_SHADER_RESOURCE);
    let common = D3D12_RESOURCE_STATE_COMMON;
    let render = D3D12_RESOURCE_STATE_RENDER_TARGET;
    // SAFETY: the list's last run has finished. Our private render target
    // rests in COMMON between uses, and the presenter submits all its readers
    // before the next draw on this queue.
    unsafe {
        work.allocator.Reset()?;
        list.Reset(&work.allocator, None)?;
        crate::barriers::record_textures(list, &read);
        list.ResourceBarrier(&[transition(&target.texture, common, render)]);
        let drawn = crate::planes::record_corrected(
            host,
            list,
            &target.texture,
            size,
            format,
            &scene.texture,
            view,
            percent as f32 / 100.0,
        );
        list.ResourceBarrier(&[transition(&target.texture, render, common)]);
        crate::barriers::record_textures(list, &unread);
        list.Close()?;
        Ok(drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn the_switch_takes_percent_values_only_within_range() {
        for (text, value) in [("0", 0.0), ("50%", 50.0), (" 100 ", 100.0), ("12.5", 12.5)] {
            assert_eq!(parse(text), Some(value), "{text}");
        }
        for text in ["", "-1", "100.1", "NaN", "inf", "bad"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
