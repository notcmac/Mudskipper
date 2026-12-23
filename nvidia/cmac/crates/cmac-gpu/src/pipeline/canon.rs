//! A few fixed root signatures for the title's pipelines (`CMAC_CANON_ROOT`, on unless `0`).
//!
//! A pipeline's root signature had the arguments its own shaders read and no others, so two
//! pipelines in a row mostly had two of them, and the second draw set the root signature and sent
//! every argument again. Here a pipeline whose stages fit takes a layout that is the same for all
//! of its kind (vertex, mesh or compute): the root signature stays set from draw to draw, and an
//! argument is sent only where it is another (`crate::draw`'s `Sent`). A stage that reads
//! anything else keeps the root signature of its own.
//!
//! From LARP More Better v0.8.1 (larp-more-better/larp-more-better, 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/pipeline/gfx_canon.rs` and `cs_canon.rs` (`LARP_GFX_UNIFIED_ROOT`,
//! `LARP_CS_CANON_ROOT`); 2026-12-22.
//!
//! Different here:
//! - More Better's second pair of graphics layouts, and most of its compute one, hold bindings only
//!   its own translator gives out. Those parts are not here: a stage with promoted bindings, which
//!   are the nearest this tree has, keeps its own root signature.
//! - A stage's immediate samplers stay its own, as this tree's translators number them by stage and
//!   not by the title's table. So the layout is one, and there is a root signature for each list of
//!   samplers.
//! - A mesh stage has eight words of user data as the others have, not four.
//! - Not on AMD's cards, whose root signatures have an order and a budget of their own
//!   (`super::host`'s `constants_first`).
//!
//! The root signature is part of the name a compiled pipeline is kept under (`super::blobs::name`):
//! those that take a fixed one are compiled once more, before the first start with this.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use cmac_shader::emit::{SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES};
use windows::Win32::Graphics::Direct3D12::*;

use super::host::{self, Stage};

/// The most words of user data a stage may have.
const GRAPHICS_WORDS: u32 = 8;
const COMPUTE_WORDS: u32 = 20;

/// The title's own root views a first stage may read, by its root parameters.
const VERTEX_VIEWS: [u8; 3] = [0, 2, 3];
const MESH_VIEWS: [u8; 2] = [2, 3];

/// The parameters of the graphics layouts, up to the title's views; those come after them.
const FIRST_WORDS: u32 = 0;
const PIXEL_WORDS: u32 = 1;
const FIRST_TABLES: u32 = 2;
const PIXEL_TABLES: u32 = 3;
const SHIFTS: u32 = 4;
const STRIDES: u32 = 5;
const FIRST_VIEWS: u32 = 6;

/// The parameters of the compute layout.
const COMPUTE_TABLES: u32 = 1;
const COMPUTE_SHIFTS: u32 = 2;
const COMPUTE_STRIDES: u32 = 3;

fn on_unless_off(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// `CMAC_CANON_ROOT`: on unless `0`.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = on_unless_off(std::env::var("CMAC_CANON_ROOT").ok().as_deref());
        tracing::info!(on, "CMAC_CANON_ROOT: pipelines whose stages fit share fixed root signatures");
        on
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Vertex,
    Mesh,
    Compute,
}

impl Kind {
    /// The layout for stages of these visibilities, in their order.
    fn of(stages: &[D3D12_SHADER_VISIBILITY]) -> Option<Self> {
        match *stages {
            [D3D12_SHADER_VISIBILITY_ALL] => Some(Self::Compute),
            [D3D12_SHADER_VISIBILITY_VERTEX] | [D3D12_SHADER_VISIBILITY_VERTEX, D3D12_SHADER_VISIBILITY_PIXEL] => {
                Some(Self::Vertex)
            }
            [D3D12_SHADER_VISIBILITY_MESH] | [D3D12_SHADER_VISIBILITY_MESH, D3D12_SHADER_VISIBILITY_PIXEL] => {
                Some(Self::Mesh)
            }
            _ => None,
        }
    }

    fn views(self) -> &'static [u8] {
        match self {
            Self::Vertex => &VERTEX_VIEWS,
            Self::Mesh => &MESH_VIEWS,
            Self::Compute => &[],
        }
    }

    /// Where a stage's words go, and how many there may be.
    fn words(self, pixel: bool) -> (u32, u32) {
        match (self, pixel) {
            (Self::Compute, _) => (0, COMPUTE_WORDS),
            (_, false) => (FIRST_WORDS, GRAPHICS_WORDS),
            (_, true) => (PIXEL_WORDS, GRAPHICS_WORDS),
        }
    }

    /// Where a stage's root view `slot` goes, if the layout has it.
    fn view(self, pixel: bool, slot: u8) -> Option<u32> {
        let ours = match (self, slot) {
            (Self::Compute, SLOT_TABLES) => Some(COMPUTE_TABLES),
            (Self::Compute, SLOT_SHIFTS) => Some(COMPUTE_SHIFTS),
            (Self::Compute, SLOT_STRIDES) => Some(COMPUTE_STRIDES),
            (_, SLOT_TABLES) => Some(if pixel { PIXEL_TABLES } else { FIRST_TABLES }),
            (_, SLOT_SHIFTS) => Some(SHIFTS),
            (_, SLOT_STRIDES) => Some(STRIDES),
            _ => None,
        };
        ours.or_else(|| {
            let n = self.views().iter().position(|&s| s == slot).filter(|_| !pixel)?;
            Some(FIRST_VIEWS + n as u32)
        })
    }
}

/// Where one stage's arguments go in the fixed layout.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Placed {
    words: Option<(u32, u32)>,
    views: Vec<(u8, u32)>,
}

/// A stage with `words` words of user data and the root shader resource views `views`, in the
/// layout `kind`; none where it does not fit.
fn placed(kind: Kind, pixel: bool, words: u32, views: impl Iterator<Item = u8>) -> Option<Placed> {
    let (param, most) = kind.words(pixel);
    if words > most {
        return None;
    }
    Some(Placed {
        words: (words > 0).then_some((param, words)),
        views: views.map(|slot| Some((slot, kind.view(pixel, slot)?))).collect::<Option<_>>()?,
    })
}

/// Whether a stage binds nothing but words, our tables and the title's root shader resource views.
fn plain(stage: &Stage) -> bool {
    // (Nor a table's list read as constants, a root view of More Better's translator, `crate::lmb081`.)
    stage.flat_tables.is_empty()
        && stage.root_cbvs.is_empty()
        && stage.root_uavs.is_empty()
        && stage.promoted_cbvs.is_empty()
        && stage.promoted_tables.is_empty()
        && stage.promoted_bundle.is_none()
        && stage.promoted_uav_bundle.is_none()
        && stage.promoted_samplers.is_empty()
        && stage.promoted_srvs.is_empty()
        && stage.promoted_form.is_none()
}

/// The parameters of a root signature, and the ranges its tables point at.
// (Boxed so that a range keeps its address while the vector grows.)
#[allow(clippy::vec_box)]
type Layout = (Vec<D3D12_ROOT_PARAMETER1>, Vec<Box<D3D12_DESCRIPTOR_RANGE1>>);

fn layout(kind: Kind) -> Layout {
    let (mut params, mut ranges) = (Vec::new(), Vec::new());
    let first = match kind {
        Kind::Vertex => D3D12_SHADER_VISIBILITY_VERTEX,
        Kind::Mesh => D3D12_SHADER_VISIBILITY_MESH,
        Kind::Compute => D3D12_SHADER_VISIBILITY_ALL,
    };
    let stages: &[(D3D12_SHADER_VISIBILITY, bool)] = match kind {
        Kind::Compute => &[(first, false)],
        _ => &[(first, false), (D3D12_SHADER_VISIBILITY_PIXEL, true)],
    };
    for &(visibility, pixel) in stages {
        params.push(host::user_data_param(kind.words(pixel).1, visibility));
    }
    for &(visibility, _) in stages {
        params.push(host::lists_table(&mut ranges, visibility));
    }
    for slot in [SLOT_SHIFTS, SLOT_STRIDES] {
        params.push(host::root_srv_param(slot, D3D12_SHADER_VISIBILITY_ALL));
    }
    for &slot in kind.views() {
        params.push(host::root_srv_param(slot, first));
    }
    (params, ranges)
}

thread_local! {
    /// Whether the pipeline being made on this thread took a fixed layout, and whether it may.
    static TOOK: Cell<bool> = const { Cell::new(false) };
    static BARRED: Cell<bool> = const { Cell::new(false) };
}

/// The fixed layout for the pipeline of `stages`, whose visibilities are `visible`: its parameters
/// and ranges, with every stage told where its arguments are now. None, and nothing changed, where
/// a stage does not fit.
pub(super) fn lay_out(visible: &[D3D12_SHADER_VISIBILITY], stages: &mut [Stage]) -> Option<Layout> {
    static SHARED: AtomicU64 = AtomicU64::new(0);
    static OWN: AtomicU64 = AtomicU64::new(0);
    if !on() || BARRED.get() {
        return None;
    }
    let laid = Kind::of(visible).and_then(|kind| {
        let places = stages
            .iter()
            .zip(visible)
            .map(|(stage, &visibility)| {
                let words = stage.user_data.map_or(0, |(_, words)| words);
                let views = stage.root_srvs.iter().map(|&(slot, _)| slot);
                let pixel = visibility == D3D12_SHADER_VISIBILITY_PIXEL;
                plain(stage).then(|| placed(kind, pixel, words, views)).flatten()
            })
            .collect::<Option<Vec<_>>>()?;
        Some((kind, places))
    });
    let count = if laid.is_some() { &SHARED } else { &OWN };
    if (count.fetch_add(1, Ordering::Relaxed) + 1).is_power_of_two() {
        let [shared, own] = [&SHARED, &OWN].map(|n| n.load(Ordering::Relaxed));
        tracing::debug!(shared, own, "canonical root: pipelines with a shared layout, and with their own");
    }
    let (kind, places) = laid?;
    for (stage, place) in stages.iter_mut().zip(places) {
        stage.user_data = place.words;
        stage.root_srvs = place.views;
    }
    TOOK.set(true);
    Some(layout(kind))
}

/// What `make` makes of a pipeline; where that is nothing and it had a fixed layout, once more
/// with its own. (Not where it was passed over because its blob is on disk:
/// `super::blobs::unless_on_disk`.)
pub(super) fn or_own<T>(make: impl Fn() -> Option<T>) -> Option<T> {
    TOOK.set(false);
    let made = make();
    if made.is_some() || !TOOK.replace(false) || super::blobs::passed_over() {
        return made;
    }
    tracing::warn!("canonical root: a pipeline was not made with the shared layout, trying its own");
    BARRED.set(true);
    let made = make();
    BARRED.set(false);
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    const VS: D3D12_SHADER_VISIBILITY = D3D12_SHADER_VISIBILITY_VERTEX;
    const MS: D3D12_SHADER_VISIBILITY = D3D12_SHADER_VISIBILITY_MESH;
    const PS: D3D12_SHADER_VISIBILITY = D3D12_SHADER_VISIBILITY_PIXEL;

    #[test]
    fn it_is_on_unless_turned_off() {
        assert!(on_unless_off(None) && on_unless_off(Some("1")) && on_unless_off(Some("")));
        assert!(!on_unless_off(Some("0")) && !on_unless_off(Some(" Off ")));
    }

    #[test]
    fn each_kind_of_pipeline_has_its_layout() {
        assert_eq!(Kind::of(&[VS]), Some(Kind::Vertex));
        assert_eq!(Kind::of(&[VS, PS]), Some(Kind::Vertex));
        assert_eq!(Kind::of(&[MS, PS]), Some(Kind::Mesh));
        assert_eq!(Kind::of(&[D3D12_SHADER_VISIBILITY_ALL]), Some(Kind::Compute));
        assert_eq!(Kind::of(&[PS]), None);
        assert_eq!(Kind::of(&[]), None);
    }

    #[test]
    fn a_stage_that_does_not_fit_keeps_its_own() {
        let fits = |kind, pixel, words, views: &[u8]| placed(kind, pixel, words, views.iter().copied());
        let vertex = fits(Kind::Vertex, false, 5, &[0, 3, SLOT_TABLES, SLOT_STRIDES]).unwrap();
        assert_eq!(vertex.words, Some((FIRST_WORDS, 5)));
        assert_eq!(vertex.views, [(0, 6), (3, 8), (SLOT_TABLES, FIRST_TABLES), (SLOT_STRIDES, STRIDES)]);
        let pixel = fits(Kind::Vertex, true, 0, &[SLOT_TABLES, SLOT_SHIFTS]).unwrap();
        assert_eq!((pixel.words, pixel.views), (None, vec![(SLOT_TABLES, PIXEL_TABLES), (SLOT_SHIFTS, SHIFTS)]));
        assert!(fits(Kind::Vertex, false, 9, &[]).is_none());
        assert!(fits(Kind::Vertex, false, 0, &[1]).is_none());
        assert!(fits(Kind::Vertex, true, 0, &[0]).is_none());
        assert!(fits(Kind::Mesh, false, 0, &[0]).is_none());
        assert!(fits(Kind::Compute, false, 20, &[cmac_shader::emit::SLOT_MEMORY]).is_none());
        assert!(fits(Kind::Compute, false, 20, &[SLOT_STRIDES]).is_some());
    }

    /// Every place [`placed`] gives out is the parameter of that register for that stage.
    #[test]
    fn the_places_are_the_layouts_own_parameters() {
        for (kind, first) in [(Kind::Vertex, VS), (Kind::Mesh, MS), (Kind::Compute, D3D12_SHADER_VISIBILITY_ALL)] {
            let (params, _ranges) = layout(kind);
            let sides: &[bool] = if kind == Kind::Compute { &[false] } else { &[false, true] };
            for &pixel in sides {
                let sees = |p: &D3D12_ROOT_PARAMETER1| {
                    let stage = if pixel { PS } else { first };
                    p.ShaderVisibility == stage || p.ShaderVisibility == D3D12_SHADER_VISIBILITY_ALL
                };
                let (param, most) = kind.words(pixel);
                let p = &params[param as usize];
                assert!(sees(p) && p.ParameterType == D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS);
                // SAFETY: the parameter's type names the field.
                assert_eq!(unsafe { p.Anonymous.Constants.Num32BitValues }, most);
                for slot in 0..=u8::MAX {
                    let Some(param) = kind.view(pixel, slot) else { continue };
                    let p = &params[param as usize];
                    assert!(sees(p), "{kind:?} {slot}");
                    // SAFETY: the parameter's type names the field; the ranges are alive.
                    let register = unsafe {
                        match p.ParameterType {
                            D3D12_ROOT_PARAMETER_TYPE_SRV => p.Anonymous.Descriptor.ShaderRegister,
                            _ => (*p.Anonymous.DescriptorTable.pDescriptorRanges).BaseShaderRegister,
                        }
                    };
                    assert_eq!(register, u32::from(slot), "{kind:?}");
                }
            }
            let (dwords, _) = host::root_cost(&params);
            assert_eq!(dwords, match kind { Kind::Vertex => 28, Kind::Mesh => 26, Kind::Compute => 25 });
        }
    }

    #[test]
    fn a_pipeline_refused_with_the_shared_layout_is_tried_with_its_own() {
        let tries = Cell::new(0);
        let made = or_own(|| {
            tries.set(tries.get() + 1);
            if BARRED.get() {
                Some("own")
            } else {
                TOOK.set(true);
                None
            }
        });
        assert_eq!((made, tries.get(), BARRED.get()), (Some("own"), 2, false));
        // Nothing to do with the layout: once.
        tries.set(0);
        assert_eq!(or_own(|| { tries.set(tries.get() + 1); None::<()> }), None);
        assert_eq!(tries.get(), 1);
    }
}