//! The slide pass: pipelines, descriptors, record (interfaces §1.10, L12). Skeleton: no slide is made.

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12GraphicsCommandList, ID3D12Resource};

/// The slide shader: one fragment per lane, joined (there is no `#include` handler). Compiled with
/// `crate::host::compile(SOURCE, s!("slide"), s!("cs_5_1"))` the first time `on()` asks for a slide.
pub(crate) const SOURCE: &str = concat!(
    include_str!("common.hlsl"),
    include_str!("shadow.hlsl"),
    include_str!("reflect.hlsl"),
    include_str!("fill.hlsl"),
    include_str!("inputcam.hlsl"),
    include_str!("slide.hlsl")
);

pub(crate) struct SlideInputs<'a> {
    pub list: &'a ID3D12GraphicsCommandList,
    pub n_hudless: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    pub n_final: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    /// Via `gdfg::with_stash(list, game, ..)`.
    pub n_stash: Option<crate::gdfg::StashRead>,
    /// None: mode 1/2.
    pub next: Option<&'a crate::gdfg::mudvision::inputs::NextMotion>,
    /// generated[k], left in its state.
    pub out: (&'a ID3D12Resource, D3D12_RESOURCE_STATES),
    /// 0 < a ≤ 1 + MOST_AHEAD cap.
    pub a: f32,
    pub mode: u32,
    pub cam_override: Option<[[f32; 4]; 4]>,
    /// M3/M4 inputs, all Option.
    pub extra: Extra<'a>,
}

pub(crate) struct Extra<'a> {
    pub shadow: Option<crate::gdfg::mudvision::shadow::Maps<'a>>,
    pub surfaces: Option<[&'a ID3D12Resource; 2]>,
    pub reflect: Option<&'a ID3D12Resource>,
    pub rot: Option<[f32; 2]>,
}

/// Records one slide. False: not made (passes not built, a format the card cannot store, sizes); the
/// caller shows N again instead (counted).
pub(crate) fn record(i: &SlideInputs) -> bool {
    false
}

/// Card time per slide (GDFG's `costs::ring_begin/ring_end` under "mud-vision: slide"), for 1007.
/// p50, p99 µs.
pub(crate) fn cost_window() -> Option<[u32; 2]> {
    None
}

#[cfg(test)]
mod tests {
    use windows::core::s;

    /// The joined source compiles as it is (the skeleton's identity fragments, then each lane's).
    #[test]
    fn source_compiles() {
        let code = crate::host::compile(super::SOURCE, s!("slide"), s!("cs_5_1")).expect("slide shader");
        assert!(!code.is_empty());
    }
}
