//! `CMAC_BLANK_UNFILLED=1` (off unless set, NVIDIA cards only): indirect commands the title has
//! not filled in yet are blanked before the card runs them, and counted.
//!
//! GPL-3.0-or-later. 2026-12-30.
//!
//! Why: the title leaves all ones in a slot of its indirect draws until it writes the slot. Run as
//! it stands, that is a draw of four billion vertices or a mesh dispatch past every limit, and an
//! NVIDIA card was reported to stop at one (0x887A0006). What a dispatch in parts asks goes
//! through the clamp (`super::SOURCE`) and never had this; every other indirect execution runs in
//! the title's own buffer.
//!
//! What: before such an execution a small pass of ours copies its commands into the list's scratch
//! memory, as they are but for the unfilled ones, which become zeros (nothing drawn), and so do
//! the slots past the title's count. The title's buffer is not written. The clamp's budget does
//! not apply: no command the title filled in is cut. A single dispatch without a count stays where
//! it is, for the card skips an unfilled one by itself (seen 2026-12-25, `super::SOURCE`).
//!
//! What it costs, on alone: a pass, a wait and the title's pipeline set again for each such
//! execution. Off: one look at a kept answer.
//!
//! An earlier test of ours ran the clamp over every record and it changed none (`crate::draw`
//! `execute_indirect`). So this helps only where such slots are met at all, and the count says
//! whether they are: [`say`].

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource};

use super::{Clamp, PART, clamp_into_at, make_from, validate_layout};
use crate::host::{HostList, host};

const SWITCH: &str = "CMAC_BLANK_UNFILLED";

/// The pass, for the clamp's root signature and constants ([`super::record_clamp_at`]). What makes
/// a slot unfilled is what the clamp takes for one: 2^23 vertices or indices an instance, a mesh
/// dispatch over 65,535 groups, a dispatch over 2^20 (or over 65,535 in y or z); and a draw of all
/// ones instances. (`super::cap` puts a rule of its own in place of the line for dispatches.)
pub(super) const BLANK: &str = r#"
cbuffer Commands : register(b0) {
    uint kind;
    uint stride;
    uint slots;
    uint source_at;
    // Bit 0: the title gives a count.
    uint counted;
    uint count_at;
};
StructuredBuffer<uint> title : register(t0);
StructuredBuffer<uint> title_count : register(t1);
RWStructuredBuffer<uint> scratch : register(u0);
// Unfilled slots met since the start: draws, indexed draws, mesh dispatches, dispatches.
RWStructuredBuffer<uint> met : register(u1);
groupshared uint blanks;
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint lane : SV_GroupIndex) {
    if (lane == 0u) {
        blanks = 0u;
    }
    GroupMemoryBarrierWithGroupSync();
    uint words = stride / 4u;
    uint source = source_at / 4u + id.x * words;
    uint asked = slots;
    if ((counted & 1u) != 0u) {
        asked = min(slots, title_count[count_at / 4u]);
    }
    bool copied = false;
    [branch] if (id.x < asked) {
        uint x = title[source];
        uint y = title[source + 1u];
        uint z = title[source + 2u];
        if (kind <= 1u) {
            copied = x < (1u << 23) && y != 0xffffffffu;
        } else {
            copied = x <= (kind == 2u ? (1u << 20) : 65535u) && y <= 65535u && z <= 65535u;
        }
        if (!copied) {
            uint was;
            InterlockedAdd(blanks, 1u, was);
        }
    }
    [branch] if (id.x < slots) {
        for (uint w = 0u; w < words; w++) {
            uint word = 0u;
            [branch] if (copied) {
                word = title[source + w];
            }
            scratch[id.x * words + w] = word;
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane == 0u && blanks != 0u) {
        uint was;
        InterlockedAdd(met[kind <= 1u ? kind : (kind == 2u ? 3u : 2u)], blanks, was);
    }
}
"#;

/// `CMAC_BLANK_UNFILLED` (read once), on an NVIDIA card.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !cmac_core::switch::on(SWITCH) {
            return false;
        }
        let nvidia = host().is_some_and(|h| h.is_discrete_nvidia());
        tracing::info!(
            "unfilled indirect commands: {} ({SWITCH})",
            if nvidia { "blanked before the card runs them" } else { "left as they are, this is no NVIDIA card" }
        );
        nvidia
    })
}

/// Whether an execution of `max` commands of `kind` is looked through: all but a single dispatch
/// without a count.
fn looks_through(kind: u32, max: u32, counted: bool) -> bool {
    max != 0 && max.div_ceil(64) <= PART && (kind != 2 || max > 1 || counted)
}

/// With the switch on: the title's commands at `src` (`spec`: kind, stride, how many; `count`: the
/// title's count, if it gives one), copied into the list's scratch memory with the unfilled ones
/// blank. The buffer and where in it they are; a compute pipeline and root signature of ours are
/// set then. `None`, with nothing recorded: the title's own are to run.
pub(crate) fn blanked(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
) -> Option<(ID3D12Resource, u64)> {
    if !on() || !looks_through(spec.0, spec.2, count.is_some()) {
        return None;
    }
    let bytes = validate_layout(spec, src.1, count.map(|(_, at)| at))?;
    let (pass, met) = (pass()?, met()?);
    let (dst, at) = list.indirect_slot(bytes)?;
    if !clamp_into_at(list, pass, (&dst, at), met.gpu, src, count, spec, 0) {
        return None;
    }
    let runs = RUNS.fetch_add(1, Relaxed) + 1;
    if runs.is_multiple_of(512) {
        say(met, runs);
    }
    Some((dst, at))
}

fn make(device: &ID3D12Device) -> windows::core::Result<Clamp> {
    make_from(device, BLANK)
}

fn pass() -> Option<&'static Clamp> {
    static PASS: OnceLock<Option<Clamp>> = OnceLock::new();
    PASS.get_or_init(|| {
        make(&host()?.device)
            .inspect_err(|e| tracing::warn!(error = %e, "unfilled indirect commands: not blanked, the pass could not be made ({SWITCH})"))
            .ok()
    })
    .as_ref()
}

/// The four counts of the pass, in memory the processor reads too: the card adds to them only
/// where it met an unfilled slot.
pub(super) struct Met {
    /// Kept for the run: `gpu` and `words` are in it.
    _buffer: ID3D12Resource,
    pub(super) gpu: u64,
    words: usize,
}

impl Met {
    pub(super) fn new() -> Option<Self> {
        let (buffer, data) = host()?.shared_buffer(crate::hostmem::Pool::Bind, 256)?;
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        Some(Met { _buffer: buffer, gpu, words: data as usize })
    }

    /// Draws, indexed draws, mesh dispatches, dispatches.
    pub(super) fn counts(&self) -> [u64; 4] {
        // SAFETY: the first four words of the 256 mapped bytes of a buffer kept for the run; the card
        // adds to them whole.
        std::array::from_fn(|k| u64::from(unsafe { (self.words as *const u32).add(k).read_volatile() }))
    }
}

fn met() -> Option<&'static Met> {
    static MET: OnceLock<Option<Met>> = OnceLock::new();
    MET.get_or_init(Met::new).as_ref()
}

/// The executions looked through since the start.
static RUNS: AtomicU64 = AtomicU64::new(0);

/// What the log heard last: when (the first look counts as one), and how many unfilled commands.
static HEARD: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// Whether the count is said now: the first unfilled command at once, more of them every ten
/// seconds, and every minute whatever it is, so that a run that met none says so too.
fn due(since: Duration, before: u64, now: u64) -> bool {
    (now > before && (before == 0 || since >= Duration::from_secs(10))) || since >= Duration::from_secs(60)
}

fn say(met: &Met, runs: u64) {
    let [draws, indexed, mesh, dispatches] = met.counts();
    let now = draws + indexed + mesh + dispatches;
    let Ok(mut heard) = HEARD.try_lock() else { return };
    let (at, before) = *heard.get_or_insert_with(|| (Instant::now(), 0));
    if !due(at.elapsed(), before, now) {
        return;
    }
    *heard = Some((Instant::now(), now));
    drop(heard);
    tracing::info!(
        draws,
        indexed,
        mesh,
        dispatches,
        looked_through = runs,
        "unfilled indirect commands: {now} met and blanked since the start ({SWITCH})"
    );
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
    use windows::core::Interface as _;

    use super::super::record_clamp_at;
    use super::*;

    #[test]
    fn every_execution_but_a_lone_dispatch_is_looked_through() {
        for kind in [0, 1, 10] {
            assert!(looks_through(kind, 1, false), "{kind}");
        }
        assert!(!looks_through(2, 1, false));
        assert!(looks_through(2, 1, true) && looks_through(2, 2, false));
        // Nothing to copy, and more than one pass of ours holds: the title's own runs.
        assert!(!looks_through(0, 0, true));
        assert!(looks_through(0, 64 * PART, false) && !looks_through(0, 64 * PART + 1, false));
    }

    #[test]
    fn the_count_is_said_at_the_first_find_then_seldom() {
        let s = Duration::from_secs;
        assert!(due(s(0), 0, 1));
        assert!(!due(s(9), 1, 5) && due(s(10), 1, 5));
        assert!(!due(s(59), 0, 0) && due(s(60), 0, 0));
        assert!(!due(s(30), 5, 5));
    }

    /// On Windows' software device: filled commands come out as they went in, unfilled ones and
    /// the slots past the count as zeros, and the counts say how many were met. The title's
    /// commands stay as they were.
    #[test]
    fn unfilled_commands_come_out_blank_and_the_others_untouched() -> windows::core::Result<()> {
        let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
        const ONES: u32 = u32::MAX;
        const STALE: u32 = 0xdead_beef;
        // SAFETY: every buffer lives through the blocking fence wait, and each is written and read
        // inside its 4,096 mapped bytes.
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
            let device = device.unwrap();
            let pass = make(&device)?;
            const WORDS: usize = 1024;
            let buffer = |fill: u32, from: usize, given: &[u32]| -> windows::core::Result<(ID3D12Resource, *const u32)> {
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_CUSTOM,
                        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                        MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..crate::poolheap::buffer_desc(4096) },
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut made,
                )?;
                let made = made.unwrap();
                let mut data = std::ptr::null_mut();
                made.Map(0, None, Some(&mut data))?;
                let words = std::slice::from_raw_parts_mut(data.cast::<u32>(), WORDS);
                words.fill(fill);
                words[from..from + given.len()].copy_from_slice(given);
                Ok((made, data.cast::<u32>().cast_const()))
            };
            let (met, met_words) = buffer(0, 0, &[])?;
            // The count of the mesh dispatches, and one the title has not filled in either.
            let (count, _) = buffer(0, 3, &[4, ONES])?;

            // Draws: 70 in two groups of ours, one slot never filled, one with its instances
            // missing; the largest draw that counts as one, over the clamp's budget, stays.
            let mut draws = [100u32, 3, 7, 11].repeat(70);
            draws[5 * 4..6 * 4].fill(ONES);
            draws[66 * 4 + 1] = ONES;
            draws[69 * 4..].copy_from_slice(&[(1 << 23) - 1, 1 << 20, 0, 0]);
            // Indexed draws, 24 bytes apart (the word between them comes along).
            let indexed = [[36u32, 1, 0, 9, 2, 77], [ONES; 6], [1 << 23, 1, 0, 0, 0, 77]].concat();
            // Mesh dispatches: four by the count, of six slots.
            let mesh = [[10u32, 1, 1], [65_535, 1, 1], [65_536, 1, 1], [ONES; 3], [50, 1, 1], [ONES; 3]].concat();
            // Dispatches with a count that is not filled in: all slots are asked.
            let groups = [[70_000u32, 1, 1], [(1 << 20) + 1, 1, 1], [8, 8, 65_536]].concat();
            // (kind, stride, commands, the count's place, the slots that come out blank)
            let cases: [(u32, u32, Vec<u32>, Option<u64>, &[usize]); 4] = [
                (0, 16, draws, None, &[5, 66]),
                (1, 24, indexed, None, &[1, 2]),
                (10, 12, mesh, Some(12), &[2, 3, 4, 5]),
                (2, 12, groups, Some(16), &[1, 2]),
            ];

            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
            let mut placed = Vec::new();
            for (kind, stride, commands, count_at, _) in &cases {
                // Four words in, as the title's records seldom begin a buffer.
                let (title, title_words) = buffer(0, 4, commands)?;
                let (scratch, scratch_words) = buffer(STALE, 0, &[])?;
                assert!(record_clamp_at(
                    &pass,
                    &list,
                    (&scratch, 32),
                    met.GetGPUVirtualAddress(),
                    (&title, 16),
                    count_at.map(|at| (&count, at)),
                    (*kind, *stride, commands.len() as u32 * 4 / stride),
                    0,
                ));
                placed.push((title, title_words, scratch, scratch_words));
            }
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            queue.Signal(&fence, 1)?;
            fence.SetEventOnCompletion(1, Default::default())?;

            for ((kind, stride, commands, _, blank), (_, title, _, scratch)) in cases.iter().zip(&placed) {
                let [title, scratch] = [title, scratch].map(|p| std::slice::from_raw_parts(*p, WORDS));
                let (n, words) = (commands.len(), *stride as usize / 4);
                let mut wanted = commands.clone();
                for slot in *blank {
                    wanted[slot * words..(slot + 1) * words].fill(0);
                }
                assert_eq!(scratch[8..8 + n], wanted, "kind {kind}");
                assert!(scratch[..8].iter().chain(&scratch[8 + n..]).all(|&w| w == STALE), "kind {kind}: outside its place");
                assert_eq!(title[4..4 + n], commands[..], "kind {kind}: the title's own");
            }
            // Draws, indexed draws, mesh dispatches (two within the count), dispatches.
            assert_eq!(std::slice::from_raw_parts(met_words, 5), [2, 2, 2, 2, 0]);
        }
        Ok(())
    }
}
