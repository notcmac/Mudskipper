//! `CMAC_ASYNC_COMPUTE=1` (off by default, 2026-12-30): the title's async
//! compute on a true compute queue, beside the graphics queue, with the eight
//! recording threads kept.
//!
//! Two sides have to agree:
//!
//! - the title's (the app's `subrender`): three of the eight recording
//!   threads are given the title's second, compute context, and the phases
//!   that use it stay on those three. It asks [`wanted`] first and says
//!   [`title_ready`] once all of it is in place;
//! - the layer's: host queue `crate::queues::COMPUTE` is a compute queue, and
//!   the host lists of the title's compute lists, their allocators, preludes
//!   and lists behind are of that type ([`on`]). Barriers recorded on them
//!   name nothing of the graphics stages (`crate::barriers::compute`).
//!
//! [`on`] is settled once, when the first of the layer's objects asks (the
//! host device is made after the title's code is changed). If either side
//! says no, both queues stay direct queues and the title's second contexts
//! stay off, as without the switch, and one line in the log says why.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12CommandList,
};

/// The bits of the title's own mask of async passes that are let on
/// (`CMAC_ASYNC_COMPUTE=1`). The title's own value is 0xDE4F; the bits left
/// out are passes that would start from a phase this scheduler does not keep
/// on the three threads, or that join the graphics side in the same phase.
pub const PASSES: u32 = 0x1843;

/// The passes `CMAC_ASYNC_COMPUTE` asks for: `1`, `on`, `true` and `yes` all of
/// [`PASSES`], a number written `0x...` those of its bits that are among them
/// (to fly one pass at a time). `None`: not asked for.
fn passes(value: Option<&str>) -> Option<u32> {
    let value = value?.trim().to_ascii_lowercase();
    match value.as_str() {
        "1" | "on" | "true" | "yes" => Some(PASSES),
        text => {
            let bits = u32::from_str_radix(text.strip_prefix("0x")?, 16).ok()? & PASSES;
            (bits != 0).then_some(bits)
        }
    }
}

/// Why the layer's side says no.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum No {
    /// `CMAC_ONE_QUEUE=1`: there is no second queue to use.
    OneQueue,
    /// `CMAC_AMD_RT_BUILD_QUEUE` puts direct lists on the second queue.
    BuildQueue,
    /// `CMAC_GPU_TIMING` sends every submission to the graphics queue and waits
    /// for it.
    Timing,
    /// A card of 10 GB or less (its memory in MB).
    SmallCard(u64),
    /// The card's memory could not be read.
    UnknownCard,
}

impl No {
    fn why(self) -> String {
        match self {
            No::OneQueue => "CMAC_ONE_QUEUE=1 leaves no second queue".to_owned(),
            No::BuildQueue => "CMAC_AMD_RT_BUILD_QUEUE uses the second queue for direct lists".to_owned(),
            No::Timing => "CMAC_GPU_TIMING sends every submission to the graphics queue".to_owned(),
            No::SmallCard(mb) => format!(
                "a card of {mb} MB, under {} MB: what three more contexts take of its memory is not measured",
                crate::smallcard::SMALL_CARD >> 20
            ),
            No::UnknownCard => "the card's memory could not be read".to_owned(),
        }
    }
}

/// Whether the layer can do its side, on a card of `card` bytes.
fn fits(one_queue: bool, build_queue: bool, timing: bool, card: Option<u64>) -> Result<(), No> {
    match card {
        _ if one_queue => Err(No::OneQueue),
        _ if build_queue => Err(No::BuildQueue),
        _ if timing => Err(No::Timing),
        None => Err(No::UnknownCard),
        Some(bytes) if bytes < crate::smallcard::SMALL_CARD => Err(No::SmallCard(bytes >> 20)),
        Some(_) => Ok(()),
    }
}

/// The passes to let on, if the switch asks for them and the layer can do its
/// side; for the title's side, before the title runs. A refusal is said once.
pub fn wanted() -> Option<u32> {
    static WANTED: OnceLock<Option<u32>> = OnceLock::new();
    *WANTED.get_or_init(|| {
        let bits = passes(std::env::var("CMAC_ASYNC_COMPUTE").ok().as_deref())?;
        match fits(crate::queues::one_queue(), crate::rtq::on(), !crate::host::late(), crate::smallcard::card()) {
            Ok(()) => Some(bits),
            Err(no) => {
                refused(&no.why());
                None
            }
        }
    })
}

/// Says that the switch was asked for and is off, and why (the title's side
/// says its own reasons here too).
pub fn refused(why: &str) {
    tracing::warn!("async compute (CMAC_ASYNC_COMPUTE): off, {why}; the title's compute stays on the graphics queue, as without the switch");
}

/// The title's side is in place.
static TITLE: AtomicBool = AtomicBool::new(false);
static ON: OnceLock<bool> = OnceLock::new();

/// The title's three threads have their second context: the layer's compute
/// queue may be one. Before the title runs.
pub fn title_ready() {
    TITLE.store(true, Relaxed);
    if ON.get() == Some(&false) {
        // (The device was made first: a second direct queue runs the title's
        // compute lists too, only not beside the draws.)
        tracing::warn!("async compute (CMAC_ASYNC_COMPUTE): the device was made before the title's side was ready; the second queue stays a direct queue");
    }
}

/// Whether host queue `crate::queues::COMPUTE` is a compute queue and the
/// host lists of the title's compute lists are of that type.
#[inline]
pub(crate) fn on() -> bool {
    *ON.get_or_init(|| {
        let on = TITLE.load(Relaxed);
        if on {
            tracing::info!("async compute (CMAC_ASYNC_COMPUTE): the title's compute lists run on a compute queue");
        }
        on
    })
}

/// The legacy resource states a compute list may name: vertex and constant
/// buffer, unordered access, non-pixel shader resource, indirect argument,
/// copy destination and source, acceleration structure.
const STATES: u32 = 0x1 | 0x8 | 0x40 | 0x200 | 0x400 | 0x800 | 0x40_0000;

/// State `state` as a list may name it: on a compute list (`compute`) without
/// the bits of the graphics stages (a pixel shader's read, a target, an index
/// buffer); any other list's as it is.
pub(crate) fn state(compute: bool, state: u32) -> u32 {
    if compute { state & STATES } else { state }
}

/// The calls a title submission's lists went to each host queue in, and the
/// host lists in them, since the last line.
static SENT: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];
/// Lists left out of a submission as they were not of their queue's type.
static MISTYPED: AtomicU64 = AtomicU64::new(0);
/// Texture layouts a title barrier named on a compute list that such a list may
/// not name (`crate::barriers::compute`).
static LAYOUTS: AtomicU64 = AtomicU64::new(0);
/// Copies the layer does not record on a compute list: depth twins drawn into
/// their planes, and textures read back out of a graphics-only layout.
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// `lists` host lists go to host queue `queue` in one call (counted with the
/// switch on alone: the caller asks).
pub(crate) fn sent(queue: usize, lists: usize) {
    SENT[queue][0].fetch_add(1, Relaxed);
    SENT[queue][1].fetch_add(lists as u64, Relaxed);
}

/// Whether a list of type `list` may go to a queue of compute lists
/// (`compute`), or to a direct one: only one of the queue's own type may.
fn right_type(compute: bool, list: D3D12_COMMAND_LIST_TYPE) -> bool {
    list == if compute { D3D12_COMMAND_LIST_TYPE_COMPUTE } else { D3D12_COMMAND_LIST_TYPE_DIRECT }
}

/// `lists` without those of another type than host queue `queue`'s, counted
/// and said; `None` where all are of its type.
pub(crate) fn typed(queue: usize, lists: &[Option<ID3D12CommandList>]) -> Option<Vec<Option<ID3D12CommandList>>> {
    let compute = crate::queues::compute_lists(queue);
    // SAFETY: a plain query of a live list.
    let right = |list: &Option<ID3D12CommandList>| list.as_ref().is_none_or(|l| right_type(compute, unsafe { l.GetType() }));
    if lists.iter().all(right) {
        return None;
    }
    let kept: Vec<_> = lists.iter().filter(|l| right(l)).cloned().collect();
    MISTYPED.fetch_add((lists.len() - kept.len()) as u64, Relaxed);
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::error!(
            "async compute: a list of another type than the {} queue's was left out of a submission (said once)",
            crate::queues::name(queue)
        )
    });
    Some(kept)
}

/// A title barrier on a compute list named `layout`, which such a list may not.
pub(crate) fn layout_changed(layout: u32) {
    LAYOUTS.fetch_add(1, Relaxed);
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!("async compute: a barrier on a compute list named layout {layout}, which is the graphics queue's alone (said once)")
    });
}

/// A copy of the layer's own that a compute list cannot hold is left out.
pub(crate) fn skipped(what: &str) {
    SKIPPED.fetch_add(1, Relaxed);
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| tracing::warn!("async compute: {what} is left out on a compute list (said once)"));
}

/// Since the last line, in us, by the card's clock (`crate::host`): both queues
/// had something to run and neither stood at a wait for the other; the graphics
/// queue stood at such a wait; the compute queue did.
static CLOCK: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The card's clock over the last second: the three figures of [`CLOCK`] in ms
/// a frame, over `frames` frames.
pub(crate) fn clock(figures: [f64; 3], frames: f64) {
    if on() {
        for (sum, ms) in CLOCK.iter().zip(figures) {
            sum.fetch_add((ms * frames * 1000.0) as u64, Relaxed);
        }
    }
}

/// The counts since the last line, over `frames` frames, with the periodic lines.
pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let sent = [0, 1].map(|q: usize| [0, 1].map(|i: usize| SENT[q][i].swap(0, Relaxed)));
    let frames = frames.max(1.0);
    let [both, graphics, compute] = CLOCK.each_ref().map(|us| us.swap(0, Relaxed) as f64 / 1000.0 / frames);
    tracing::info!(
        "async compute, a frame: to the graphics queue {:.1} calls with {:.1} lists, to the compute queue {:.1} calls with \
         {:.1} lists; both queues at work {both:.2} ms, waiting for the other queue: graphics {graphics:.2} ms, compute \
         {compute:.2} ms. Since the start: lists left out {}, layouts changed {}, copies left out {}",
        sent[0][0] as f64 / frames,
        sent[0][1] as f64 / frames,
        sent[1][0] as f64 / frames,
        sent[1][1] as f64 / frames,
        MISTYPED.load(Relaxed),
        LAYOUTS.load(Relaxed),
        SKIPPED.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12 as d3d;

    #[test]
    fn the_switch_names_the_passes() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("report"), Some("2"), Some("0x"), Some("0xzz")] {
            assert_eq!(passes(off), None, "{off:?}");
        }
        for on in ["1", "on", " True ", "yes"] {
            assert_eq!(passes(Some(on)), Some(PASSES), "{on:?}");
        }
        // One pass at a time, and none that is not among ours.
        assert_eq!(passes(Some("0x40")), Some(0x40));
        assert_eq!(passes(Some("0xDE4F")), Some(PASSES));
        assert_eq!(passes(Some("0x400")), None);
    }

    #[test]
    fn small_and_unread_cards_and_the_one_queue_say_no() {
        const MB: u64 = 1 << 20;
        let on_a_card = |bytes| fits(false, false, false, bytes);
        assert_eq!(on_a_card(Some(12_282 * MB)), Ok(()));
        assert_eq!(on_a_card(Some(10_752 * MB)), Ok(()));
        assert_eq!(on_a_card(Some(8_017 * MB)), Err(No::SmallCard(8_017)));
        assert_eq!(on_a_card(Some(10_240 * MB)), Err(No::SmallCard(10_240)));
        assert_eq!(on_a_card(None), Err(No::UnknownCard));
        assert_eq!(fits(true, false, false, Some(16_376 * MB)), Err(No::OneQueue));
        assert_eq!(fits(false, true, false, Some(16_376 * MB)), Err(No::BuildQueue));
        assert_eq!(fits(false, false, true, Some(16_376 * MB)), Err(No::Timing));
        assert!(No::SmallCard(8_017).why().contains("8017 MB, under 10752 MB"));
    }

    #[test]
    fn nothing_is_on_until_the_titles_side_is_ready() {
        // (The tests never say the title's side is ready.)
        assert!(!on());
        // So the second queue is a direct one, and every list the layer makes too.
        assert!(!crate::queues::compute_lists(crate::queues::COMPUTE));
        assert!(!crate::queues::compute_kind(2));
        assert_eq!(crate::queues::compute_type(), D3D12_COMMAND_LIST_TYPE_DIRECT);
    }

    #[test]
    fn a_list_goes_to_a_queue_of_its_own_type_alone() {
        assert!(right_type(false, D3D12_COMMAND_LIST_TYPE_DIRECT));
        assert!(right_type(true, D3D12_COMMAND_LIST_TYPE_COMPUTE));
        assert!(!right_type(false, D3D12_COMMAND_LIST_TYPE_COMPUTE));
        assert!(!right_type(true, D3D12_COMMAND_LIST_TYPE_DIRECT));
        assert!(!right_type(true, d3d::D3D12_COMMAND_LIST_TYPE_COPY));
        // An empty call, and one of no list, hold nothing of another type.
        assert!(typed(crate::queues::COMPUTE, &[]).is_none());
        assert!(typed(crate::queues::GRAPHICS, &[None]).is_none());
    }

    #[test]
    fn a_compute_list_names_no_state_of_the_graphics_stages() {
        let read = d3d::D3D12_RESOURCE_STATE_GENERIC_READ.0 as u32;
        assert_eq!(state(false, read), read);
        let kept = d3d::D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER
            | d3d::D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
            | d3d::D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT
            | d3d::D3D12_RESOURCE_STATE_COPY_SOURCE;
        assert_eq!(state(true, read), kept.0 as u32);
        for whole in [
            d3d::D3D12_RESOURCE_STATE_COMMON,
            d3d::D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            d3d::D3D12_RESOURCE_STATE_COPY_DEST,
            d3d::D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        ] {
            assert_eq!(state(true, whole.0 as u32), whole.0 as u32, "{whole:?}");
        }
        for none in [
            d3d::D3D12_RESOURCE_STATE_RENDER_TARGET,
            d3d::D3D12_RESOURCE_STATE_DEPTH_WRITE,
            d3d::D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            d3d::D3D12_RESOURCE_STATE_INDEX_BUFFER,
        ] {
            assert_eq!(state(true, none.0 as u32), 0, "{none:?}");
        }
    }
}
