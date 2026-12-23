//! Static samplers given to NVIDIA's Windows driver in one order in every run.
//!
//! The driver gives each distinct static sampler a place in a table of the
//! device's when a root signature with it is made, first come first served,
//! and a compiled pipeline holds its samplers' places. So does its cached
//! blob (`super::blobs`), and the driver takes the blob in a later run
//! whatever the places are then: the pipeline samples through other samplers,
//! with no error. The pipeline workers' order differs from run to run, so a
//! first start was right and the next ones showed blocky shadows and dark
//! skin (gamingwithhomie/larp #1554, #1607; Linux: #1007).
//!
//! Measured on an RTX 5080, driver 617.42: a compute pipeline loaded from its
//! blob read 0.800 for 0.500 with one to thirty other samplers made before
//! its own, and 0.500 with its samplers made first in a fixed order.
//!
//! So the title's samplers ([`TITLE`]) are made right after the device, in
//! the table's order, and kept ([`prime`]). The places are part of a blob's
//! name ([`places`]): blobs written before this are not read.
//!
//! So is a [`GENERATION`]: blobs with static samplers written before it
//! (LarpCity 1.2.2 to 1.2.6-rc.1, whose names had none) are not read either, and
//! their pipelines are compiled again, once, in the same order and places.
//! Only cmac's own blob names change: the serialized root signatures stay
//! byte for byte the same, so the driver's own shader cache still serves
//! what it holds, and pipelines without static samplers, AMD, Intel and Wine
//! are as before.
//!
//! The same idea as Darner's static sampler order (TrustNo1/Darner,
//! GPL-3.0-or-later) and its Wine version in larpcity/larp #1008.
//!
//! Where the title's static samplers are given another anisotropy or mip bias
//! (`crate::sampler::Sharpen`; 16x is the default since 2026-12-22), the ones
//! it makes of [`TITLE`]'s are made right after them ([`listed`]), at places
//! of their own: pipelines without them keep their blobs whichever way the
//! switch is, and those with them have one blob for each. From vodka v0.9.0
//! (skuza-oss/vodka, GPL-3.0-or-later), 951d032,
//! `crates/larp-gpu/src/pipeline/samplers.rs`, which has the four of 16x as a
//! table; here they follow from the switch's value, so that 8x or a bias has
//! places of its own too. The names take the samplers as the host is given
//! them; before, they took the title's.

use std::sync::{Mutex, OnceLock};

use cmac_shader::emit::StaticSampler;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};

use crate::sampler::Sharpen;

/// Filter, the three address modes, LOD bias (bits), anisotropy, comparison,
/// border, least and greatest LOD (bits).
pub(crate) type Words = [u32; 10];

/// Every static sampler of the title's shaders and of `shaders/replace`.
/// Append only, NEVER reorder, change or remove an entry: its index is its
/// place, which blobs on players' disks are named by (see `RELEASED` in the
/// tests for what a moved place does).
const TITLE: [Words; 27] = [
    [0x15, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x14, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x95, 0x4, 0x4, 0x3, 0x0, 0x1, 0x4, 0x2, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x3, 0x0, 0x1, 0x1, 0x2, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x95, 0x3, 0x3, 0x3, 0x0, 0x1, 0x4, 0x0, 0x0, 0x41400000],
    [0x14, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x1, 0x1, 0x1, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x3, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x14, 0x1, 0x1, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x4, 0x4, 0x4, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
    [0x14, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x3, 0x3, 0x3, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x3, 0x3, 0x3, 0x0, 0x8, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x1, 0x1, 0x1, 0xbfc00000, 0x2, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x2, 0x0, 0x41400000],
    [0x15, 0x1, 0x1, 0x1, 0xbf000000, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x3, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x4, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x3, 0x3, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x2, 0x2, 0x2, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x3, 0x3, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
];

/// The samplers made first, in their order: the first `asked` of [`TITLE`],
/// then what `how` makes of those it changes, each once. Append only, as
/// [`TITLE`] is, for each value of the switches.
fn listed(asked: usize, how: Sharpen) -> Vec<Words> {
    let mut words = TITLE[..asked.min(TITLE.len())].to_vec();
    for w in &TITLE[..asked.min(TITLE.len())] {
        let raised = raised(w, how);
        if !words.contains(&raised) {
            words.push(raised);
        }
    }
    words
}

/// `w` as the host is given it (`crate::sampler::Sharpen::apply`, as
/// `super::host` gives it): with the anisotropy and the mip bias asked for.
fn raised(w: &Words, how: Sharpen) -> Words {
    let mut out = *w;
    let (filter, anisotropy, bias) =
        how.apply(w[0], w[5], f32::from_bits(w[4]), f32::from_bits(w[9]) > f32::from_bits(w[8]));
    (out[0], out[4], out[5]) = (filter, bias.to_bits(), anisotropy);
    out
}

/// The samplers this run makes first ([`prime`]), for the other order
/// (`super::static_samplers`), whose list they join.
pub(crate) fn first() -> Vec<Words> {
    // (`CMAC_STATIC_SAMPLERS_ALL`, 2026-12-10: all of the list, or as before.)
    listed(if all_listed() { TITLE.len() } else { LISTED_BEFORE }, crate::sampler::sharpen())
}

/// How many of [`TITLE`] were listed before larpcity/larp's open pull request
/// #3431 (Pavan Rikhi, branch `prikhi/title-two-samplers`, 4847d3c1 to
/// 7c7c932f; GPL-3.0-or-later), ported 2026-12-10. A census of the title's
/// programs found 27 distinct static samplers; the last two are only in
/// pixel shaders that play rarely meets. A pipeline with either had a name of
/// its run's own on native Windows NVIDIA, so it was compiled again at every
/// start. The port also keeps the samplers placed before one the driver
/// refuses, where the whole order was dropped.
const LISTED_BEFORE: usize = 25;

/// `CMAC_STATIC_SAMPLERS_ALL` (on; `0` or `off`: only the first
/// [`LISTED_BEFORE`] are placed, as before the port): every sampler of
/// [`TITLE`] is given its place at the start. NVIDIA on native Windows only,
/// as the order itself ([`prime`]).
fn all_listed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_STATIC_SAMPLERS_ALL", "all 27 of the title's static samplers get a fixed place")
}

/// Part of the name of every blob with static samplers ([`places`]). Bumped
/// when a release must pass over the blobs with static samplers written
/// before it on native Windows NVIDIA, without touching the serialized root
/// signatures or the driver's own shader cache. The old blobs stay on disk
/// under names no longer asked for.
const GENERATION: u32 = 1;

/// The samplers made, by place: first the ones of [`first`] that [`prime`]
/// placed, in its order, then those met later, whose places are this run's
/// own.
struct List {
    samplers: Vec<Words>,
    /// How many of [`first`] [`prime`] placed: all, or those before the
    /// first one the driver refused.
    placed: usize,
    /// How many [`prime`] was to place: all of [`TITLE`], or the first
    /// [`LISTED_BEFORE`] ([`all_listed`]; ours, 2026-12-10), and what
    /// [`listed`] adds to them.
    asked: usize,
}

impl List {
    /// Gives the driver [`TITLE`]'s samplers in order through `make` until it
    /// refuses one: the list of those placed, and the refused sampler with
    /// its error. A refused sampler may have taken a place, so the ones after
    /// it are not made then.
    // (The tests' way in; `prime` below asks by the switch.)
    #[cfg(test)]
    fn prime<E>(make: impl FnMut(&Words) -> Result<(), E>) -> (Self, Option<(&'static Words, E)>) {
        Self::prime_first(TITLE.len(), make)
    }

    /// [`Self::prime`] for the first `asked` samplers of [`TITLE`] only
    /// (ours, 2026-12-10: `CMAC_STATIC_SAMPLERS_ALL=0` asks for the
    /// [`LISTED_BEFORE`] the list had before the port).
    #[cfg(test)]
    fn prime_first<E>(
        asked: usize,
        make: impl FnMut(&Words) -> Result<(), E>,
    ) -> (Self, Option<(&'static Words, E)>) {
        Self::prime_all(&TITLE[..asked.min(TITLE.len())], make)
    }

    /// [`Self::prime`] for `samplers` ([`first`]).
    fn prime_all<E>(
        samplers: &[Words],
        mut make: impl FnMut(&Words) -> Result<(), E>,
    ) -> (Self, Option<(&Words, E)>) {
        for (placed, w) in samplers.iter().enumerate() {
            if let Err(e) = make(w) {
                return (Self::primed_of(placed, samplers), Some((w, e)));
            }
        }
        (Self::primed_of(samplers.len(), samplers), None)
    }

    /// The list after [`prime`] placed the first `placed` samplers of
    /// [`TITLE`].
    #[cfg(test)]
    fn primed(placed: usize) -> Self {
        Self::primed_of(placed, &TITLE)
    }

    /// The list after the first `placed` of `samplers` were placed.
    fn primed_of(placed: usize, samplers: &[Words]) -> Self {
        Self {
            samplers: samplers[..placed].to_vec(),
            placed,
            asked: samplers.len(),
        }
    }

    /// See [`identity`]: the same for every run that placed as many. A run
    /// that placed all it was asked to is "title places" alone, so with the
    /// switch off the identity is the one before the port. (What the sharpened
    /// ones are follows from `CMAC_ANISO` and `CMAC_MIP_BIAS`, which the
    /// manifest's identity has by themselves.)
    fn identity(&self) -> Vec<u8> {
        let mut identity = b"title places".to_vec();
        if self.placed < self.asked {
            identity.extend((self.placed as u32).to_le_bytes());
        }
        identity
    }
}

/// The samplers made and their root signatures: kept, so that the driver
/// keeps the places.
struct Made {
    list: List,
    _roots: Vec<ID3D12RootSignature>,
}

// SAFETY: D3D12 objects are free-threaded; these are only held.
unsafe impl Send for Made {}

/// Set by [`prime`] where the order matters (NVIDIA, native Windows).
static MADE: OnceLock<Mutex<Made>> = OnceLock::new();

/// Makes the title's samplers in their order, up to the first one the
/// driver refuses, and keeps those placed ([`List::prime`]). Called right
/// after the device is made, before anything else has a static sampler.
pub(crate) fn prime(device: &ID3D12Device) {
    if crate::host::on_wine() || !nvidia(device) {
        return;
    }
    let samplers = first();
    let mut roots = Vec::with_capacity(samplers.len());
    let (list, refused) = List::prime_all(&samplers, |w| root_with(device, w).map(|root| roots.push(root)));
    match refused {
        Some((w, e)) => {
            tracing::warn!(error = %e, sampler = ?w, placed = list.placed, "static samplers: one was refused, the order ends before it this run; pipelines with it or a later one are compiled at every start")
        }
        None => tracing::info!(
            samplers = list.placed,
            "static samplers: made first, in a fixed order (NVIDIA)"
        ),
    }
    let _ = MADE.set(Mutex::new(Made {
        list,
        _roots: roots,
    }));
}

/// What the name of a blob takes besides its root signature: the places of
/// its samplers. Empty without samplers and where the order does not matter.
/// For a sampler [`prime`] did not place the place is this run's own, and so
/// is the name: a later run never reads the blob. Call before the root
/// signature is made. `samplers` are the title's; the places are those of
/// the ones the host is given for them ([`raised`]).
pub(crate) fn places(device: &ID3D12Device, samplers: &[StaticSampler]) -> Vec<u8> {
    let Some(made) = MADE.get().filter(|_| !samplers.is_empty()) else {
        return Vec::new();
    };
    let mut made = made.lock().unwrap_or_else(|e| e.into_inner());
    let Made {
        list,
        _roots: roots,
    } = &mut *made;
    places_in(
        list,
        samplers,
        crate::sampler::sharpen(),
        || {
            RUN_OWN.set(true);
            run()
        },
        |w| match root_with(device, w) {
            Ok(root) => roots.push(root),
            Err(e) => tracing::warn!(error = %e, "static samplers: refused"),
        },
    )
}

/// [`places`] without the device: looks each sampler up in `list` as `how`
/// makes it, appends one not there and calls `unlisted` with it to make it,
/// and gives the bytes of [`encode`]. `run` is asked only for a sampler
/// [`prime`] did not place.
fn places_in(
    list: &mut List,
    samplers: &[StaticSampler],
    how: Sharpen,
    run: impl Fn() -> u128,
    mut unlisted: impl FnMut(&Words),
) -> Vec<u8> {
    let mut places = Vec::with_capacity(samplers.len());
    for s in samplers {
        let w = raised(&words(s), how);
        let place = list.samplers.iter().position(|m| *m == w).unwrap_or_else(|| {
            tracing::warn!(sampler = ?w, "static samplers: one not in the list, its pipelines are compiled at every start");
            unlisted(&w);
            list.samplers.push(w);
            list.samplers.len() - 1
        });
        places.push((place as u32, (place >= list.placed).then(&run)));
    }
    encode(&places)
}

/// The bytes [`places`] gives: the [`GENERATION`], then each place, followed
/// by this run's number for one [`prime`] did not place. Nothing for no
/// places.
fn encode(places: &[(u32, Option<u128>)]) -> Vec<u8> {
    if places.is_empty() {
        return Vec::new();
    }
    let mut name = b"sampler places".to_vec();
    name.extend(GENERATION.to_le_bytes());
    for &(place, run) in places {
        name.extend(place.to_le_bytes());
        if let Some(run) = run {
            name.extend(run.to_le_bytes());
        }
    }
    name
}

thread_local! {
    /// A name [`places`] made on this thread since [`take_run_own`] holds
    /// this run's own number.
    static RUN_OWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a name [`places`] made on this thread since the last call holds
/// this run's own number: its blob is never read in a later run, which must
/// not pass the pipeline over for it (`super::manifest`).
pub(crate) fn take_run_own() -> bool {
    RUN_OWN.replace(false)
}

/// What [`places`] puts in this run's names, for the identity of the
/// pipelines' warm manifest (`super::manifest`): "unordered" where the
/// order does not matter, the places of [`TITLE`] when [`prime`] placed it
/// whole, and with how many it placed when the driver refused one. A run
/// then never reads the manifest of one that placed a different number.
pub(crate) fn identity() -> Vec<u8> {
    let Some(made) = MADE.get() else {
        return b"unordered".to_vec();
    };
    made.lock()
        .unwrap_or_else(|e| e.into_inner())
        .list
        .identity()
}

/// A number of this run's own.
fn run() -> u128 {
    static RUN: OnceLock<u128> = OnceLock::new();
    *RUN.get_or_init(|| std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_nanos()) ^ u128::from(std::process::id()) << 96)
}

fn nvidia(device: &ID3D12Device) -> bool {
    // SAFETY: plain calls on live objects.
    unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
            .is_ok_and(|d| d.VendorId == 0x10de)
    }
}

fn words(s: &StaticSampler) -> Words {
    let [u, v, w] = s.address;
    [
        s.filter,
        u,
        v,
        w,
        s.mip_lod_bias.to_bits(),
        s.max_anisotropy,
        s.comparison,
        s.border,
        s.min_lod.to_bits(),
        s.max_lod.to_bits(),
    ]
}

/// A root signature with the one static sampler `w`.
fn root_with(device: &ID3D12Device, w: &Words) -> windows::core::Result<ID3D12RootSignature> {
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER(w[0] as i32),
        AddressU: D3D12_TEXTURE_ADDRESS_MODE(w[1] as i32),
        AddressV: D3D12_TEXTURE_ADDRESS_MODE(w[2] as i32),
        AddressW: D3D12_TEXTURE_ADDRESS_MODE(w[3] as i32),
        MipLODBias: f32::from_bits(w[4]),
        MaxAnisotropy: w[5],
        ComparisonFunc: D3D12_COMPARISON_FUNC(w[6] as i32),
        BorderColor: D3D12_STATIC_BORDER_COLOR(w[7] as i32),
        MinLOD: f32::from_bits(w[8]),
        MaxLOD: f32::from_bits(w[9]),
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumStaticSamplers: 1, pStaticSamplers: &sampler, ..Default::default() };
    // SAFETY: the description points at `sampler`, which lives through the
    // call; the blob is read before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sampler(w: &Words) -> StaticSampler {
        StaticSampler {
            filter: w[0],
            address: [w[1], w[2], w[3]],
            mip_lod_bias: f32::from_bits(w[4]),
            max_anisotropy: w[5],
            comparison: w[6],
            border: w[7],
            min_lod: f32::from_bits(w[8]),
            max_lod: f32::from_bits(w[9]),
        }
    }

    /// [`super::places_in`] with the title's samplers as they are: the order
    /// itself, whatever is made of them.
    fn places_in(
        list: &mut List,
        samplers: &[StaticSampler],
        run: impl Fn() -> u128,
        unlisted: impl FnMut(&Words),
    ) -> Vec<u8> {
        super::places_in(list, samplers, Sharpen::default(), run, unlisted)
    }

    /// The four of vodka's `TITLE_ANISO16` (v0.9.0, 951d032), made right after
    /// [`TITLE`] at 16x: the same places as there.
    const ANISO16: [Words; 4] = [
        [0x55, 0x1, 0x1, 0x1, 0x0, 0x10, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x4, 0x4, 0x4, 0x0, 0x10, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x3, 0x3, 0x3, 0x0, 0x10, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x1, 0x1, 0x1, 0xbfc00000, 0x10, 0x1, 0x0, 0x0, 0x41400000],
    ];

    /// 16x as asked for by default: the title's samplers first, at the places
    /// they always had, then the four made of its five anisotropic ones. Off,
    /// the list is the title's alone.
    #[test]
    fn the_sharpened_samplers_follow_the_titles() {
        assert_eq!(listed(TITLE.len(), Sharpen::default()), TITLE);
        assert_eq!(listed(TITLE.len(), Sharpen::of(16, 0.0)), [&TITLE[..], &ANISO16].concat());
        // (`CMAC_STATIC_SAMPLERS_ALL=0`: after the ones listed then.)
        assert_eq!(
            listed(LISTED_BEFORE, Sharpen::of(16, 0.0)),
            [&TITLE[..LISTED_BEFORE], &ANISO16].concat()
        );
        // Whatever is asked for, the title's keep their places, nothing is
        // there twice, and all that is made of them is there.
        for how in [Sharpen::of(2, 0.0), Sharpen::of(4, 0.0), Sharpen::of(8, 0.0), Sharpen::of(16, -0.5), Sharpen::of(0, -1.5)] {
            let list = listed(TITLE.len(), how);
            assert_eq!(list[..TITLE.len()], TITLE, "{how:?}");
            assert_eq!(list.iter().collect::<std::collections::HashSet<_>>().len(), list.len(), "{how:?}");
            for w in &TITLE {
                let anisotropic = w[0] == 0x55;
                let raised = raised(w, how);
                assert!(list.contains(&raised), "{how:?} {w:?}");
                assert!(anisotropic || raised == *w, "{how:?}: only anisotropic ones change");
            }
        }
    }

    /// The names of the pipelines: with 16x on, one with an anisotropic
    /// sampler of the title's has the place of what the host is given in its
    /// name, every run the same and never the place without 16x; every other
    /// one keeps the name it had, so its blob is found whichever way the
    /// switch is. (Before 2026-12-22 the names took the title's samplers, and
    /// the raised one had whatever place the driver gave it in that run.)
    #[test]
    fn names_take_the_samplers_the_host_is_given() {
        let how = Sharpen::of(16, 0.0);
        let samplers = listed(TITLE.len(), how);
        let (mut list, refused) = List::prime_all(&samplers, |_| Ok::<(), &str>(()));
        assert!(refused.is_none());
        assert_eq!(list.identity(), b"title places");
        let mut moved = Vec::new();
        for (i, w) in TITLE.iter().enumerate() {
            let name = super::places_in(&mut list, &[sampler(w)], how, || unreachable!("placed {i}"), |_| unreachable!());
            if name != one(i, false) {
                let place = samplers.iter().position(|m| *m == raised(w, how)).expect("listed");
                assert!(place >= TITLE.len());
                assert_eq!(name, one(place, false));
                moved.push(i);
            }
        }
        assert_eq!(moved, [10, 14, 16, 17, 18], "the title's five anisotropic ones");
        assert_eq!(list.samplers, samplers, "none was met that is not made first");
        // The driver refused a raised one: it is this run's own, the title's
        // before it are every run's.
        let (mut part, refused) = List::prime_all(&samplers, |w| if *w == ANISO16[1] { Err("refused") } else { Ok(()) });
        assert_eq!(refused, Some((&ANISO16[1], "refused")));
        assert_eq!(part.identity(), [b"title places".as_slice(), &28u32.to_le_bytes()].concat());
        let name = super::places_in(&mut part, &[sampler(&TITLE[14])], how, || RUN, |_| {});
        assert_eq!(name, one(28, true));
        let name = super::places_in(&mut part, &[sampler(&TITLE[10])], how, || unreachable!(), |_| unreachable!());
        assert_eq!(name, one(27, false));
    }

    /// TITLE's places as released: blobs on players' disks are named by
    /// these places.
    ///
    /// Append only, like TITLE: a sampler appended to TITLE is appended here
    /// too. NEVER reorder, change or remove an entry of this copy or of
    /// TITLE to make [`the_released_places_are_kept`] pass. If a released
    /// place moves, every blob already on players' disks is read with its
    /// samplers in the wrong places: on native Windows NVIDIA the driver
    /// takes the blob anyway and the pipeline samples through other
    /// samplers, with no error (blocky shadows, dark skin). Moving a place
    /// needs a maintainer's decision and a Cache FULL release.
    const RELEASED: [Words; 27] = [
        [0x15, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x15, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x0, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x14, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x95, 0x4, 0x4, 0x3, 0x0, 0x1, 0x4, 0x2, 0x0, 0x41400000],
        [0x15, 0x4, 0x4, 0x3, 0x0, 0x1, 0x1, 0x2, 0x0, 0x41400000],
        [0x15, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x0, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x95, 0x3, 0x3, 0x3, 0x0, 0x1, 0x4, 0x0, 0x0, 0x41400000],
        [0x14, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x1, 0x1, 0x1, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
        [0x0, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x15, 0x3, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x14, 0x1, 0x1, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x4, 0x4, 0x4, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
        [0x14, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x3, 0x3, 0x3, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
        [0x55, 0x3, 0x3, 0x3, 0x0, 0x8, 0x1, 0x0, 0x0, 0x41400000],
        [
            0x55, 0x1, 0x1, 0x1, 0xbfc00000, 0x2, 0x1, 0x0, 0x0, 0x41400000,
        ],
        [0x15, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x2, 0x0, 0x41400000],
        [
            0x15, 0x1, 0x1, 0x1, 0xbf000000, 0x1, 0x1, 0x0, 0x0, 0x41400000,
        ],
        [0x15, 0x3, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x15, 0x4, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x0, 0x4, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x15, 0x3, 0x3, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x15, 0x2, 0x2, 0x2, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
        [0x0, 0x3, 0x3, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    ];

    const _: () = assert!(
        TITLE.len() == RELEASED.len(),
        "TITLE and RELEASED differ in length: append a new sampler to both"
    );

    /// Moving a place would make every blob named by it sample through
    /// another sampler: only appending keeps them right.
    #[test]
    fn the_released_places_are_kept() {
        assert_eq!(
            TITLE, RELEASED,
            "a released static sampler place moved. NEVER reorder, change or remove an entry of \
             RELEASED or TITLE: append new samplers at the end of both. A moved place \
             makes every blob on players' disks sample through the wrong samplers on native \
             Windows NVIDIA, with no error (blocky shadows, dark skin); it needs a maintainer's \
             decision and a Cache FULL release"
        );
    }

    #[test]
    fn the_titles_samplers_are_distinct() {
        let distinct: std::collections::HashSet<_> = TITLE.iter().collect();
        assert_eq!(distinct.len(), TITLE.len());
    }

    /// A blob written by LarpCity 1.2.2 to 1.2.6-rc.1 was named by
    /// `"sampler places"` and the places alone. With the [`GENERATION`] after
    /// the tag, the same root signature names another blob, so those are
    /// never read; a blob with no static samplers keeps its name. (The old
    /// bytes cannot come back either: under one root signature the sampler
    /// count is the same, so the new bytes are 4 longer for every stage with
    /// samplers than old ones without a run's number, and those with one were
    /// never read.)
    #[test]
    fn generation_passes_over_earlier_blobs() {
        let root = b"a serialized root signature".as_slice();
        let named = |places: &[u8]| super::super::blobs::name("compute", &[root, places].concat(), &[b"code"], "");
        for place in [0u32, 1, 7, 24] {
            let before = [b"sampler places".as_slice(), &place.to_le_bytes()].concat();
            let now = encode(&[(place, None)]);
            assert_eq!(now, [b"sampler places".as_slice(), &GENERATION.to_le_bytes(), &place.to_le_bytes()].concat());
            assert_ne!(now, before);
            assert_ne!(named(&now), named(&before));
        }
        let two = encode(&[(3, None), (5, None)]);
        assert_ne!(two, [b"sampler places".as_slice(), &3u32.to_le_bytes(), &5u32.to_le_bytes()].concat());
        assert_eq!(encode(&[(3, Some(9))]).len(), 14 + 4 + 4 + 16);
        assert!(encode(&[]).is_empty());
        assert_eq!(named(&encode(&[])), super::super::blobs::name("compute", root, &[b"code"], ""));
    }

    /// [`places`] without a device, on the list [`prime`] makes: every
    /// listed sampler gets its index after the [`GENERATION`], so its blob
    /// is named apart from 1.2.2 to 1.2.6-rc.1; one not listed is made once,
    /// appended, and named with this run's number; no samplers, no bytes.
    #[test]
    fn places_lookup_encodes_title_and_unlisted_with_generation() {
        use std::cell::Cell;
        let root = b"a serialized root signature".as_slice();
        let named = |places: &[u8]| super::super::blobs::name("compute", &[root, places].concat(), &[b"code"], "");
        let tag = |places: &[u32]| {
            let mut bytes = b"sampler places".to_vec();
            bytes.extend(GENERATION.to_le_bytes());
            places.iter().for_each(|p| bytes.extend(p.to_le_bytes()));
            bytes
        };
        let run_id = 0x0123_4567_89ab_cdef_0011_2233_4455_6677u128;
        let runs = Cell::new(0);
        let run = || {
            runs.set(runs.get() + 1);
            run_id
        };
        let made_now = Cell::new(0);
        let mut list = List::primed(TITLE.len());

        for (i, w) in TITLE.iter().enumerate() {
            let now = places_in(&mut list, &[sampler(w)], run, |_| {
                made_now.set(made_now.get() + 1)
            });
            let before = [b"sampler places".as_slice(), &(i as u32).to_le_bytes()].concat();
            assert_eq!(now, tag(&[i as u32]));
            assert_ne!(now, before);
            assert_ne!(named(&now), named(&before));
        }
        let two = places_in(
            &mut list,
            &[sampler(&TITLE[3]), sampler(&TITLE[5])],
            run,
            |_| unreachable!(),
        );
        assert_eq!(two, tag(&[3, 5]));
        assert_ne!(
            named(&two),
            named(
                &[
                    b"sampler places".as_slice(),
                    &3u32.to_le_bytes(),
                    &5u32.to_le_bytes()
                ]
                .concat()
            )
        );
        assert_eq!(
            (runs.get(), made_now.get(), list.samplers.len()),
            (0, 0, TITLE.len())
        );

        let mut other = TITLE[0];
        other[4] = 0.25f32.to_bits();
        let first = places_in(
            &mut list,
            &[sampler(&TITLE[2]), sampler(&other)],
            run,
            |w| {
                assert_eq!(*w, other);
                made_now.set(made_now.get() + 1);
            },
        );
        let mut own = tag(&[2, TITLE.len() as u32]);
        own.extend(run_id.to_le_bytes());
        assert_eq!(first, own);
        assert_eq!(
            (
                runs.get(),
                made_now.get(),
                list.samplers.len(),
                list.samplers[TITLE.len()]
            ),
            (1, 1, TITLE.len() + 1, other)
        );
        let again = places_in(
            &mut list,
            &[sampler(&TITLE[2]), sampler(&other)],
            run,
            |_| unreachable!(),
        );
        assert_eq!(again, first);
        assert_eq!((runs.get(), list.samplers.len()), (2, TITLE.len() + 1));

        let none = places_in(&mut list, &[], run, |_| unreachable!());
        assert!(none.is_empty());
        assert_eq!(runs.get(), 2);
        assert_eq!(named(&none), super::super::blobs::name("compute", root, &[b"code"], ""));
    }

    const RUN: u128 = 0x0123_4567_89ab_cdef_0011_2233_4455_6677;

    /// The bytes [`places_in`] gives for one sampler at `place`, with this
    /// run's number when `own`.
    fn one(place: usize, own: bool) -> Vec<u8> {
        encode(&[(place as u32, own.then_some(RUN))])
    }

    /// The driver refused TITLE's sampler `refused` in [`prime`]: the ones
    /// before it keep their places, so their blobs are shared with every run;
    /// it and the ones after it, met later in TITLE's order, are made once
    /// each and get this run's number, even where each is appended at its
    /// index in TITLE.
    fn check_refused_at(refused: usize) {
        use std::cell::Cell;
        let made_now = Cell::new(0);
        let mut list = List::primed(refused);
        assert_eq!(list.samplers, TITLE[..refused]);
        for (i, w) in TITLE[..refused].iter().enumerate() {
            let name = places_in(
                &mut list,
                &[sampler(w)],
                || unreachable!("placed {i}"),
                |_| unreachable!(),
            );
            assert_eq!(name, one(i, false), "placed {i} of {refused}");
        }
        for (i, w) in TITLE.iter().enumerate().skip(refused) {
            let name = places_in(
                &mut list,
                &[sampler(w)],
                || RUN,
                |m| {
                    assert_eq!(m, w, "made the one met");
                    made_now.set(made_now.get() + 1);
                },
            );
            assert_eq!(name, one(i, true), "met {i} after a refusal at {refused}");
            let again = places_in(&mut list, &[sampler(w)], || RUN, |_| unreachable!());
            assert_eq!(again, name, "met {i} again after a refusal at {refused}");
        }
        assert_eq!(made_now.get(), TITLE.len() - refused);
        assert_eq!(list.samplers, TITLE);
    }

    /// [`List::prime`] gives the driver TITLE in order, stops at the first
    /// refusal, and keeps exactly the samplers placed before it.
    #[test]
    fn priming_stops_at_the_first_refusal() {
        for refused in 0..=TITLE.len() {
            let mut asked = Vec::new();
            let (list, refusal) = List::prime(|w| {
                asked.push(*w);
                if asked.len() == refused + 1 {
                    Err("refused")
                } else {
                    Ok(())
                }
            });
            assert_eq!(list.placed, refused, "refused at {refused}");
            assert_eq!(list.samplers, TITLE[..refused]);
            assert_eq!(
                asked,
                TITLE[..(refused + 1).min(TITLE.len())],
                "asked after a refusal"
            );
            assert_eq!(refusal, TITLE.get(refused).map(|w| (w, "refused")));
        }
    }

    #[test]
    fn a_refusal_of_the_next_to_last_keeps_the_places_before_it() {
        check_refused_at(TITLE.len() - 2);
    }

    #[test]
    fn a_refusal_of_the_last_keeps_the_places_before_it() {
        check_refused_at(TITLE.len() - 1);
    }

    #[test]
    fn a_refusal_anywhere_keeps_the_places_before_it() {
        for refused in 0..TITLE.len() {
            check_refused_at(refused);
        }
    }

    /// The refused sampler met later is appended at its own index in TITLE,
    /// yet its place there is this run's: the driver may have given the
    /// refused one a place, so a blob named by it would not be every run's.
    #[test]
    fn a_refused_sampler_met_at_its_title_index_is_this_runs() {
        let at = TITLE.len() - 2;
        let mut list = List::primed(at);
        let name = places_in(&mut list, &[sampler(&TITLE[at])], || RUN, |_| {});
        assert_eq!(list.samplers.len(), at + 1);
        assert_eq!(name, one(at, true));
        let both = places_in(
            &mut list,
            &[sampler(&TITLE[at - 1]), sampler(&TITLE[at])],
            || RUN,
            |_| unreachable!(),
        );
        assert_eq!(
            both,
            encode(&[(at as u32 - 1, None), (at as u32, Some(RUN))])
        );
    }

    /// Met out of order after a refusal, the later samplers land at places
    /// that may be another one's index in TITLE, or after a sampler not in
    /// TITLE; every one of them is this run's.
    #[test]
    fn samplers_met_out_of_order_after_a_refusal_are_this_runs() {
        let at = TITLE.len() - 2;
        let mut other = TITLE[0];
        other[4] = 0.25f32.to_bits();
        let mut list = List::primed(at);
        let met = [other, TITLE[at + 1], TITLE[at]];
        for (i, w) in met.iter().enumerate() {
            let name = places_in(&mut list, &[sampler(w)], || RUN, |_| {});
            assert_eq!(name, one(at + i, true), "met {i}th");
        }
        assert_eq!(list.samplers[at..], met);
        let mut whole = List::primed(TITLE.len());
        let name = places_in(
            &mut whole,
            &[sampler(&TITLE[at])],
            || RUN,
            |_| unreachable!(),
        );
        assert_eq!(name, one(at, false), "a whole list shares it");
    }

    /// `CMAC_STATIC_SAMPLERS_ALL=0` (ours, 2026-12-10): only the samplers
    /// listed before the port are asked for and placed; the identity and
    /// their names are the ones before the port, and the two appended ones,
    /// met in play, get this run's number as they did then.
    #[test]
    fn asked_for_the_samplers_listed_before_the_port_only() {
        let mut asked = Vec::new();
        let (mut list, refusal) = List::prime_first(LISTED_BEFORE, |w| {
            asked.push(*w);
            Ok::<(), &str>(())
        });
        assert!(refusal.is_none());
        assert_eq!(asked, TITLE[..LISTED_BEFORE]);
        assert_eq!((list.placed, list.asked), (LISTED_BEFORE, LISTED_BEFORE));
        assert_eq!(list.identity(), b"title places", "as before the port");
        for (i, w) in TITLE[..LISTED_BEFORE].iter().enumerate() {
            let name = places_in(&mut list, &[sampler(w)], || unreachable!("placed {i}"), |_| unreachable!());
            assert_eq!(name, one(i, false));
        }
        for (i, w) in TITLE.iter().enumerate().skip(LISTED_BEFORE) {
            let name = places_in(&mut list, &[sampler(w)], || RUN, |_| {});
            assert_eq!(name, one(i, true), "an appended sampler is this run's with the switch off");
        }
        // A refusal among them still tells itself in the identity.
        let (part, refusal) =
            List::prime_first(LISTED_BEFORE, |w| if *w == TITLE[3] { Err("refused") } else { Ok(()) });
        assert_eq!(refusal, Some((&TITLE[3], "refused")));
        assert_eq!(part.identity(), [b"title places".as_slice(), &3u32.to_le_bytes()].concat());
        // More than the list holds is the whole list.
        let (whole, _) = List::prime_first(usize::MAX, |_| Ok::<(), &str>(()));
        assert_eq!((whole.placed, whole.asked), (TITLE.len(), TITLE.len()));
    }

    /// The manifest's identity is the same for every run that placed as many
    /// of TITLE, so a driver that refuses the same one at every start still
    /// keeps a warm manifest; it differs between a whole list and each part,
    /// so neither reads the other's; and samplers met later leave it as it
    /// was.
    #[test]
    fn the_identity_tells_a_whole_list_from_each_part() {
        let whole = List::primed(TITLE.len());
        assert_eq!(whole.identity(), b"title places");
        let mut seen = std::collections::HashSet::from([whole.identity()]);
        for placed in 0..TITLE.len() {
            let mut list = List::primed(placed);
            let identity = list.identity();
            assert_eq!(
                identity,
                [b"title places".as_slice(), &(placed as u32).to_le_bytes()].concat(),
                "every run that placed {placed}"
            );
            assert!(
                seen.insert(identity.clone()),
                "placed {placed} reads another list's manifest"
            );
            for w in &TITLE[placed..] {
                places_in(&mut list, &[sampler(w)], || RUN, |_| {});
            }
            assert_eq!(list.samplers, TITLE);
            assert_eq!(
                list.identity(),
                identity,
                "placed {placed}, then met the rest"
            );
        }
    }

    /// Needs an NVIDIA card on native Windows, where [`prime`] makes the
    /// list: every listed sampler is accepted and has its index as its place;
    /// one not listed gets a name of this run's own. Skipped elsewhere.
    #[test]
    #[ignore = "needs an NVIDIA card on native Windows"]
    fn places_are_the_lists() {
        let device = &crate::host::host().expect("a device").device;
        if crate::host::on_wine() || !nvidia(device) {
            assert_eq!(identity(), b"unordered");
            eprintln!("not NVIDIA on native Windows, static samplers are not primed; skipped");
            return;
        }
        assert_eq!(identity(), b"title places");
        let _ = take_run_own();
        // (Those the sharpening changes have the place of what it makes of
        // them, 2026-12-22.)
        let made = first();
        for w in &TITLE {
            let i = made.iter().position(|m| *m == raised(w, crate::sampler::sharpen())).expect("listed");
            let name = places(device, &[sampler(w)]);
            assert_eq!(
                name,
                [b"sampler places".as_slice(), &GENERATION.to_le_bytes(), &(i as u32).to_le_bytes()].concat()
            );
            assert!(!take_run_own(), "a listed sampler's place is every run's");
        }
        let mut other = TITLE[0];
        other[4] = 0.25f32.to_bits();
        let name = places(device, &[sampler(&other)]);
        assert_eq!(name.len(), 14 + 4 + 4 + 16);
        assert!(take_run_own(), "one not listed has this run's own");
        assert!(!take_run_own(), "taken");
        assert_eq!(name, places(device, &[sampler(&other)]));
        assert!(take_run_own());
        assert!(places(device, &[]).is_empty());
        assert!(!take_run_own());
        // Samplers made past the list leave the identity as it was.
        assert_eq!(identity(), b"title places");
    }
}
