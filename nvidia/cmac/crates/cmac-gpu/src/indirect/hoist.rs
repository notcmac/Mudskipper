//! `CMAC_CLAMP_HOIST` (on unless `0`): indirect dispatches that follow
//! each other and are executed in parts from the very same record share one clamp pass.
//!
//! Ported from vodka (skuza-oss/vodka), v0.9.0 (e71f45a), commits 8ad9591 and 5da65a1,
//! `crates/larp-gpu/src/indirect.rs` (`RUN`, `REPEAT_RECORD`, `hoist_setting`,
//! `hoist_enabled`, `RunKey`, `ClampRun`, `bound_run`, the clamp shader's bit 7) with its
//! tests. GPL-3.0-or-later. 2026-12-22. Vodka has it off unless `LARP_CLAMP_HOIST=1`; on
//! here by the owner's word of the same day.
//!
//! What: the first such dispatch records the clamp with bit 7 set and a count word of
//! its own in the list's scratch memory. The pass then writes the clamped record up to
//! [`RUN`] times, one lane after another, as often as the count word says when the list
//! runs. Each next dispatch of the same record, with nothing between that can have
//! written it, takes the next lane and raises the count word: no clamp pass, no wait
//! after it, and the title's own compute pipeline and root signature stay set.
//! Why: each clamp binds a pipeline and a root signature of ours, so the dispatch after
//! it binds the title's again; vodka's telemetry called that "PSO thrashing".
//! Case: with `0` the clamp is compiled from the stock source, byte for byte, and no clamp
//! is shared. The same if the hoist's source does not compile ([`given_up`]).
//!
//! Here against vodka:
//! - vodka's key holds its list's `indirect_epoch`; CMAC has no such count, so the hoist
//!   keeps one of its own ([`wrote`]), moved at every buffer or global barrier recorded
//!   (`HostList::noted_barrier`, through `crate::draw::data_written`). A dispatch that
//!   stores into buffers keeps no run at all, and any other bind drops it
//!   (`crate::draw` `State::bind`), as in vodka.
//! - CMAC's wait after a clamp is a global barrier, which moves that count; vodka's is
//!   scoped to the scratch buffer and leaves its epoch alone. So the run is stamped with
//!   the count as it stands after its own clamp.
//! - CMAC has no guarded programs (`LARP_GUARD_RT_DISPATCH`), so every run here is of a
//!   dispatch in parts.
//! - The clamp's shader: the stock [`SOURCE`] is not edited. [`hoist_source`] makes the
//!   hoist's from it by four exact replacements, and the clamp is compiled from that
//!   at the same moment as today (`super::clamp`).

use std::borrow::Cow;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::{IN_PARTS, PART_BYTES, SOURCE, SPLIT, clamp, clamp_into_at, validate_layout};
use crate::host::HostList;

/// The lanes of a run: a small bounded reservation in the list's indirect scratch.
/// No additional shader permutations, command signatures or title ABI.
pub(super) const RUN: u32 = 4;
/// Bit 7 of the clamp's `has_count`: one record, written as often as the count word says.
pub(super) const REPEAT_RECORD: u32 = 128;
const _: () = assert!(RUN <= 64);
/// The bytes of one lane of a dispatch in parts.
const SPLIT_BYTES: u64 = SPLIT as u64 * PART_BYTES;

fn hoist_setting(value: Option<&str>) -> bool {
    !value.is_some_and(|s| matches!(s.trim(), "0" | "off"))
}

/// The hoist's shader did not compile: the clamp is the stock one.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// The clamp could not be made from the hoist's source: it is made from the stock one, which
/// writes each record once, so no clamp is shared from here on (`super::make_for`).
pub(super) fn given_up() {
    GIVEN_UP.store(true, Relaxed);
    tracing::warn!("argument clamp: no clamp is shared (CMAC_CLAMP_HOIST), its shader could not be made");
}

/// `CMAC_CLAMP_HOIST` (read once; on unless `0` or `off`), and the hoist's shader source
/// could be made and compiled.
pub(crate) fn hoist_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = hoist_setting(std::env::var("CMAC_CLAMP_HOIST").ok().as_deref()) && hoist_source().is_some();
        tracing::info!(
            "argument clamp: dispatches of one record that follow each other {} (CMAC_CLAMP_HOIST)",
            if on { "share one clamp pass" } else { "have a clamp pass each" }
        );
        on
    }) && !GIVEN_UP.load(Relaxed)
}

/// The stock source with the hoist's bit 7: [`RUN`], the repeated record's count, its one
/// source place and its lanes' places. `None` if a line to replace is not there exactly
/// once (a test holds that it is).
fn hoist_source() -> Option<String> {
    let run = format!("static const uint SPLIT = 4;\nstatic const uint RUN = {RUN}u;");
    let edits: [(&str, &str); 4] = [
        ("static const uint SPLIT = 4;", run.as_str()),
        (
            "    bool split = (has_count & 4u) != 0;\n    if ((has_count & 1u) != 0) {\n        eff_count = min(eff_count, count_buf[count_offset / 4u]);\n    }",
            "    bool split = (has_count & 4u) != 0;\n    // Bit 7: one record, written RUN times at most, as often as the count word says.\n    bool repeat_record = (has_count & 128u) != 0;\n    if (repeat_record) {\n        eff_count = min(RUN, count_buf[count_offset / 4u]);\n    } else if ((has_count & 1u) != 0) {\n        eff_count = min(eff_count, count_buf[count_offset / 4u]);\n    }",
        ),
        (
            "    uint src_at = (args_offset / 4u) + id.x * stride_words;",
            "    uint src_at = (args_offset / 4u) + (repeat_record ? 0u : id.x * stride_words);",
        ),
        (
            "    uint dst_at = id.x * stride_words;",
            "    uint dst_at = id.x * (repeat_record && split ? SPLIT * 3u : stride_words);",
        ),
    ];
    let mut source = SOURCE.to_owned();
    for (from, to) in edits {
        if source.matches(from).count() != 1 {
            return None;
        }
        source = source.replacen(from, to, 1);
    }
    Some(source)
}

/// The source the clamp is compiled from: the stock one unless `hoist`.
fn source_for(hoist: bool) -> Cow<'static, str> {
    match hoist.then(hoist_source).flatten() {
        Some(source) => Cow::Owned(source),
        None => Cow::Borrowed(SOURCE),
    }
}

/// The source the clamp is compiled from in this run (`super::make_for`).
pub(super) fn clamp_source() -> Cow<'static, str> {
    source_for(hoist_enabled())
}

/// How often something that may write buffer memory was recorded into a host list, by the
/// list's number, counted with the switch on only. Lists whose numbers share a counter
/// only lose a run more often: the count never goes back, so it is never the same again
/// after a write.
static WRITES: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// Something that may write buffer memory is recorded into `list`
/// (`crate::draw::data_written`). Nothing with the switch off.
pub(crate) fn wrote(list: &HostList) {
    if hoist_enabled() {
        WRITES[(list.id() % 64) as usize].fetch_add(1, Relaxed);
    }
}

fn writes(list: &HostList) -> u64 {
    WRITES[(list.id() % 64) as usize].load(Relaxed)
}

/// Only the exact same resolved source may be read at the earlier point.
/// A new shadow can cover the same guest address, even on the same list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct RunKey {
    /// The recording (the list's number since its reset) and its refreshes.
    refresh: (u64, u64),
    /// [`writes`] of the list.
    epoch: u64,
    shadow: u64,
    resource: usize,
    offset: u64,
    flags: u32,
}

impl RunKey {
    /// The bytes from the run's start to the lane a next dispatch with `key` takes, after
    /// `used` lanes: none for another key or a full run.
    fn next(self, key: Self, used: u32) -> Option<u64> {
        if self != key || used >= RUN {
            return None;
        }
        let stride = if self.flags & IN_PARTS != 0 { SPLIT_BYTES } else { PART_BYTES };
        Some(u64::from(used) * stride)
    }
}

/// The first clamp has already been recorded, but this recording's
/// private upload word is finalized before the list can be submitted.
pub(crate) struct ClampRun {
    key: RunKey,
    /// The count word, in the list's scratch memory (mapped).
    count: usize,
    used: u32,
    dst: ID3D12Resource,
    at: u64,
}

// SAFETY: free-threaded D3D12 resource. Only the recording owner writes
// the mapped word, after verifying the list's unique reset generation
// (`RunKey::refresh` holds the list's number, new at every reset).
unsafe impl Send for ClampRun {}

/// A single dispatch in parts with no title count. On a miss, reserve a short
/// run only if the first consumer cannot write the next call's arguments
/// (`can_extend`). Return None *before* recording on failure so the caller can use
/// the original one-record allocation ([`super::bound_split`]). The scratch buffer, where
/// in it the dispatch's parts are, and whether a clamp pass was recorded (which set a
/// compute pipeline and root signature of ours).
pub(crate) fn bound_run(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    shadow: u64,
    can_extend: bool,
    run: &mut Option<ClampRun>,
) -> Option<(ID3D12Resource, u64, bool)> {
    let key = RunKey {
        refresh: list.refresh_key(),
        epoch: writes(list),
        shadow,
        resource: src.0.as_raw() as usize,
        offset: src.1,
        flags: IN_PARTS,
    };
    if let Some(previous) = run.as_mut()
        && let Some(delta) = previous.key.next(key, previous.used)
    {
        previous.used += 1;
        // SAFETY: the reset generation still owns this aligned scratch word.
        // This is an open, exclusively recorded list, never in flight.
        unsafe { (previous.count as *mut u32).write(previous.used) };
        HITS.fetch_add(1, Relaxed);
        return Some((previous.dst.clone(), previous.at + delta, false));
    }
    *run = None;
    if !can_extend {
        return None;
    }
    let spec = (2, PART_BYTES as u32, 1);
    validate_layout(spec, src.1, None)?;
    let (c, budget) = (clamp()?, list.budget()?);
    // (The clamp's first use makes it, perhaps from the stock source.)
    if !hoist_enabled() {
        return None;
    }
    // (The word's buffer is lent by the list for this recording call, `HostList::scratch_view`.)
    let (count, offset, mapped) = list.scratch_words(1)?;
    let (dst, at) = list.indirect_slot(u64::from(RUN) * SPLIT_BYTES)?;
    // SAFETY: a fresh, 4-byte aligned list-owned upload allocation.
    unsafe { mapped.write(1) };
    if !clamp_into_at(list, c, (&dst, at), budget, src, Some((&*count, offset)), spec, key.flags | REPEAT_RECORD) {
        return None;
    }
    RUNS.fetch_add(1, Relaxed);
    // (CMAC: the wait after the clamp just recorded moved the count; the run is as of it.)
    let key = RunKey { epoch: writes(list), ..key };
    *run = Some(ClampRun { key, used: 1, count: mapped as usize, dst: dst.clone(), at });
    Some((dst, at, true))
}

/// Since the last line: runs begun (each a clamp pass) and dispatches that took a lane of
/// an earlier run (each a clamp pass less).
static RUNS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);

/// Once a second, with the switch on: what the hoist did per frame.
pub(crate) fn line(frames: f64) {
    if !hoist_enabled() {
        return;
    }
    let [runs, hits] = [&RUNS, &HITS].map(|c| c.swap(0, Relaxed) as f64 / frames.max(1.0));
    tracing::debug!(
        "argument clamp hoist per frame: {runs:.1} runs begun, {hits:.1} dispatches without a clamp pass of their own \
         (CMAC_CLAMP_HOIST)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    // vodka v0.9.0 `clamp_hoist_off_keeps_legacy_recording`.
    #[test]
    fn clamp_hoist_off_keeps_legacy_recording() {
        assert!(hoist_setting(None));
        assert!(hoist_setting(Some("1")));
        assert!(!hoist_setting(Some(" 0 ")));
        assert!(!hoist_setting(Some("off")));
        // Off: the clamp is compiled from the stock source itself, not a copy of it.
        assert!(matches!(source_for(false), Cow::Borrowed(s) if std::ptr::eq(s, SOURCE)));
        // And the stock source knows nothing of the hoist's bit.
        assert!(!SOURCE.contains("repeat_record") && !SOURCE.contains("128u) != 0") && !SOURCE.contains("RUN"));
    }

    // vodka v0.9.0 `clamp_hoist_separates_budgeted_outputs_and_rejects_stale_sources`.
    #[test]
    fn clamp_hoist_separates_budgeted_outputs_and_rejects_stale_sources() {
        let key = RunKey { refresh: (1, 2), epoch: 3, shadow: 4, resource: 5, offset: 8, flags: IN_PARTS };
        for i in 1..RUN {
            assert_eq!(key.next(key, i), Some(u64::from(i) * SPLIT_BYTES));
            let guard = RunKey { flags: 0, ..key };
            assert_eq!(guard.next(guard, i), Some(u64::from(i) * PART_BYTES));
        }
        assert_eq!(key.next(key, RUN), None);
        for changed in [
            RunKey { refresh: (2, 2), ..key },
            RunKey { refresh: (1, 3), ..key },
            RunKey { epoch: 4, ..key },
            RunKey { shadow: 6, ..key },
            RunKey { resource: 7, ..key },
            RunKey { offset: 12, ..key },
            RunKey { flags: 0, ..key },
        ] {
            assert_eq!(key.next(changed, 1), None);
        }
    }

    #[test]
    fn the_hoists_source_is_the_stock_one_with_four_places_changed() {
        let hoist = hoist_source().expect("every line to replace stands once in the stock source");
        assert!(matches!(source_for(true), Cow::Owned(s) if s == hoist));
        assert!(hoist.contains(&format!("static const uint RUN = {RUN}u;")));
        assert!(hoist.contains("bool repeat_record = (has_count & 128u) != 0;"));
        assert!(hoist.contains("(repeat_record ? 0u : id.x * stride_words)"));
        assert!(hoist.contains("(repeat_record && split ? SPLIT * 3u : stride_words)"));
        assert_eq!(REPEAT_RECORD, 128);
        assert_eq!(u64::from(SPLIT) * 3 * 4, SPLIT_BYTES);
        // Nothing else differs: taking the hoist's additions out gives the stock source.
        let lines = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
        let (stock, hoist) = (lines(SOURCE), lines(&hoist));
        let same = stock.iter().filter(|l| hoist.contains(l)).count();
        // Three stock lines are rewritten (the count's `if`, `src_at`, `dst_at`).
        assert_eq!(stock.len() - same, 3);
        assert_eq!(hoist.len(), stock.len() + 5);
    }

    #[test]
    fn the_hoists_source_compiles() {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        use windows::Win32::Graphics::Direct3D::ID3DBlob;
        use windows::core::{PCSTR, s};
        let source = hoist_source().unwrap();
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: the source and the literals live for the call.
        let res = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        let said = errors.map(|e| {
            // SAFETY: the blob's own bytes.
            let text = unsafe { std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()) };
            String::from_utf8_lossy(text).into_owned()
        });
        assert!(res.is_ok(), "the hoist's clamp shader failed to compile: {res:?} {said:?}");
        // SAFETY: a valid blob returned by D3DCompile.
        assert!(unsafe { code.expect("compiled blob").GetBufferSize() } > 0);
    }

    /// vodka v0.9.0 `repeat_record_d3d12_readback`, for CMAC's four parts: the pass writes
    /// as many lanes as the count word says and no more, each the record in parts, each
    /// charged to the budget; and without bit 7 the hoist's shader does what the stock
    /// one does.
    #[test]
    #[ignore = "requires a D3D12 device"]
    fn a_repeated_record_is_written_once_a_lane_on_hardware() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

        use super::super::{make_from, record_clamp_at};

        const UNTOUCHED: u32 = 0xdead_beef;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device");
        let clamp = make_from(&device, &hoist_source().unwrap()).expect("compile the hoist's clamp pipeline");
        // A mapped shared UAV buffer (CPU write-back, GPU read and write), filled with `fill`.
        let make_shared = |bytes: u64, fill: u32| -> (ID3D12Resource, *mut u32) {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut buf: Option<ID3D12Resource> = None;
            let mut ptr = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a CPU-accessible UAV buffer.
            unsafe {
                device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buf)
                    .expect("CreateCommittedResource failed");
                let b = buf.unwrap();
                b.Map(0, None, Some(&mut ptr)).expect("Map failed");
                let words = std::slice::from_raw_parts_mut(ptr.cast::<u32>(), bytes as usize / 4);
                words.fill(fill);
                (b, ptr.cast::<u32>())
            }
        };
        const GIVEN: u32 = 115_200;
        let (src, src_p) = make_shared(256, 0);
        // SAFETY: three words of the 256-byte buffer, at byte 16.
        unsafe {
            *src_p.add(4) = GIVEN;
            *src_p.add(5) = 1;
            *src_p.add(6) = 1;
        }
        // One case a count: lanes 1..=RUN, one more than RUN (capped), and the stock path.
        let cases: Vec<(u32, u32)> =
            (1..=RUN + 1).map(|lanes| (lanes, IN_PARTS | REPEAT_RECORD)).chain([(0, IN_PARTS)]).collect();
        let made: Vec<_> = cases
            .iter()
            .map(|&(lanes, _)| {
                let count = make_shared(256, 0);
                // SAFETY: word 3 of the 256-byte buffer.
                unsafe { *count.1.add(3) = lanes };
                (count, make_shared(1024, UNTOUCHED), make_shared(256, 0))
            })
            .collect();
        // SAFETY: plain D3D12 command queue and list execution and fence sync; every buffer lives to the end.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("CreateCommandQueue");
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("CreateCommandAllocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("CreateCommandList");
            for (&(_, how), (count, dst, budget)) in cases.iter().zip(&made) {
                let counted = (how & REPEAT_RECORD != 0).then_some((&count.0, 12));
                assert!(record_clamp_at(
                    &clamp,
                    &list,
                    (&dst.0, 0),
                    budget.0.GetGPUVirtualAddress(),
                    (&src, 16),
                    counted,
                    (2, 12, 1),
                    how,
                ));
            }
            list.Close().expect("Close");
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("CreateFence");
            let event = CreateEventW(None, false, false, None).expect("CreateEventW");
            queue.Signal(&fence, 1).expect("Signal");
            fence.SetEventOnCompletion(1, event).expect("SetEventOnCompletion");
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);
            for (&(lanes, how), (_, dst, budget)) in cases.iter().zip(&made) {
                let written = if how & REPEAT_RECORD != 0 { lanes.min(RUN) } else { 1 };
                let words = std::slice::from_raw_parts(dst.1, 256);
                for lane in 0..written {
                    for part in 0..SPLIT {
                        let at = ((lane * SPLIT + part) * 3) as usize;
                        let x = GIVEN.saturating_sub(part * super::super::PART).min(super::super::PART);
                        assert_eq!(words[at..at + 3], [x, 1, 1], "lanes {lanes}, lane {lane}, part {part}");
                    }
                }
                let end = (written * SPLIT * 3) as usize;
                assert!(words[end..].iter().all(|&w| w == UNTOUCHED), "lanes {lanes}: written past lane {written}");
                assert_eq!(*budget.1, written * GIVEN * 64, "lanes {lanes}: every lane charges the budget");
                assert_eq!(*budget.1.add(6), written, "lanes {lanes}: records counted");
                assert_eq!(*budget.1.add(5), 0, "lanes {lanes}: no record changed");
            }
        }
    }
}
