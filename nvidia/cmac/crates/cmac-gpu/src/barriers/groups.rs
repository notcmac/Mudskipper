//! Barriers put together in one `Barrier` call, and one wait made narrower. Both are on unless `0`.
//!
//! That closes the buffer for the rest of the `ExecuteCommandLists` call, and a list behind the
//! copies that reads or writes it without a barrier of its own would then read a closed buffer.
//! Here they go back to any access, as the buffers of a copy on the card do
//! ([`super::card_copy_after`]).

use std::sync::OnceLock;

use super::*;

/// Each of these switches is on; `0|off|false|no` turn it off and leave the path of before.
fn on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether the copy-back list waits in two calls instead of three (`CMAC_COPYBACK_GROUPS`).
fn copyback_grouped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on(std::env::var("CMAC_COPYBACK_GROUPS").ok().as_deref()))
}

/// Whether the wait behind an indirect clamp names its scratch buffer alone (`CMAC_CLAMP_SCOPED`).
fn clamp_scoped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on(std::env::var("CMAC_CLAMP_SCOPED").ok().as_deref()))
}

/// The list to record a grouped copy-back into; none with the switch off.
pub(crate) fn copyback(list: &ID3D12GraphicsCommandList) -> Option<ID3D12GraphicsCommandList7> {
    if !copyback_grouped() {
        return None;
    }
    list.cast().ok()
}

/// One `Barrier` call with the buffer barriers `buffers` and the texture barriers `textures`; no
/// call where both are empty. The barriers of one call have no order among themselves.
pub(crate) fn record_buffers_and_textures(list7: &ID3D12GraphicsCommandList7, buffers: &[Buffer], textures: &[Texture]) {
    // (The buffers' sides here name copies and everything: a compute list takes them as they are.)
    let fitting = compute::call(list7, &[], textures);
    let textures = fitting.as_ref().map_or(textures, |(_, t)| t);
    let mut groups = [D3D12_BARRIER_GROUP::default(), D3D12_BARRIER_GROUP::default()];
    let mut count = 0;
    if !buffers.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_BUFFER,
            NumBarriers: buffers.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: buffers.as_ptr().cast() },
        };
        count += 1;
    }
    if !textures.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: textures.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: textures.as_ptr().cast() },
        };
        count += 1;
    }
    if count == 0 {
        return;
    }
    // SAFETY: an open list; `Buffer` and `Texture` have the layouts of D3D12's own barriers, both
    // slices outlive the call, and the caller holds the resources they name.
    unsafe { list7.Barrier(&groups[..count]) };
}

/// The barriers around copies that read `buffers` (each named once, whatever the number of its
/// copies): whatever wrote them before the copies, and the copies before whatever comes next.
pub(crate) fn around_reads<'a>(buffers: impl Iterator<Item = &'a ID3D12Resource>) -> (Vec<Buffer>, Vec<Buffer>) {
    around_reads_of(buffers.map(|b| b.as_raw()))
}

fn around_reads_of(buffers: impl Iterator<Item = *mut core::ffi::c_void>) -> (Vec<Buffer>, Vec<Buffer>) {
    let mut before: Vec<Buffer> = Vec::new();
    for resource in buffers {
        if !before.iter().any(|b| b.resource == resource) {
            before.push(Buffer {
                sync: [SYNC_ALL, SYNC_COPY],
                access: [ACCESS_COMMON, ACCESS_COPY_SOURCE],
                resource,
                offset: 0,
                size: u64::MAX,
            });
        }
    }
    let after = before.iter().map(|b| Buffer { sync: [SYNC_COPY, SYNC_ALL], access: [ACCESS_COPY_SOURCE, ACCESS_COMMON], ..*b });
    let after = after.collect();
    (before, after)
}

/// The barrier behind a clamp on its scratch buffer alone: the same two sides as
/// [`Wait::ClampAfter`], which is for every buffer.
fn clamp_barrier(dst: *mut core::ffi::c_void) -> Buffer {
    let wait = Wait::ClampAfter.global();
    Buffer { sync: wait.sync, access: wait.access, resource: dst, offset: 0, size: u64::MAX }
}

/// The wait behind an indirect clamp that wrote `dst`: for that buffer alone, so that other work of
/// the card can go on beside it, or with `CMAC_CLAMP_SCOPED=0` for everything
/// ([`Wait::ClampAfter`], as it was before).
pub(crate) fn clamp_after(list: &HostList, dst: &ID3D12Resource) {
    // (Waste hunt 4, `CMAC_AMD_CLAMP_AHEAD` on an AMD card: a clamp's own wait does not end the
    // title's group. Off: `None`, nothing read or kept.)
    let ahead = crate::amd_speed::draw_indirect::clamp_ahead::ours_begin(list);
    clamp_after_wait(list, dst);
    crate::amd_speed::draw_indirect::clamp_ahead::ours_end(list, ahead);
}

fn clamp_after_wait(list: &HostList, dst: &ID3D12Resource) {
    if !clamp_scoped() {
        return wait(list, Wait::ClampAfter);
    }
    list.noted_barrier();
    #[cfg(feature = "diagnostics")]
    {
        list.note_op(|| format!("wait (ours, after a clamp): its scratch buffer {:#x} alone", dst.as_raw() as usize));
        recorded(list, stats::SITE_CLAMP_AFTER);
        crate::passes::by(stats::SITE_CLAMP_AFTER);
    }
    record_buffers(list, &[clamp_barrier(dst.as_raw())]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(n: usize) -> *mut core::ffi::c_void {
        std::ptr::without_provenance_mut(n)
    }

    #[test]
    fn the_switches_are_on_unless_turned_off() {
        for value in [None, Some(""), Some("1"), Some("on"), Some("yes"), Some("maybe")] {
            assert!(on(value), "{value:?}");
        }
        for value in ["0", " off ", "FALSE", "no"] {
            assert!(!on(Some(value)), "{value}");
        }
    }

    #[test]
    fn a_grouped_copy_back_names_each_buffer_once_and_opens_it_again() {
        let (before, after) = around_reads_of([at(0x1000), at(0x2000), at(0x1000)].into_iter());
        assert_eq!(before.iter().map(|b| b.resource).collect::<Vec<_>>(), [at(0x1000), at(0x2000)]);
        assert_eq!(after.iter().map(|b| b.resource).collect::<Vec<_>>(), [at(0x1000), at(0x2000)]);
        for (b, a) in before.iter().zip(&after) {
            // The copy waits for every write there was, as behind the old kind of barrier.
            assert_eq!((b.sync, b.access), ([SYNC_ALL, SYNC_COPY], [ACCESS_COMMON, ACCESS_COPY_SOURCE]));
            // What it leaves is what the next list finds: open to everything, never closed.
            assert_eq!((a.sync, a.access), ([SYNC_COPY, SYNC_ALL], [ACCESS_COPY_SOURCE, ACCESS_COMMON]));
            assert_eq!((b.sync[1], b.access[1]), (a.sync[0], a.access[0]));
            assert!((b.offset, b.size) == (0, u64::MAX) && (a.offset, a.size) == (0, u64::MAX));
        }
        let (before, after) = around_reads_of(std::iter::empty());
        assert!(before.is_empty() && after.is_empty());
    }

    #[test]
    fn the_narrow_wait_behind_a_clamp_has_the_wide_ones_two_sides() {
        let wide = Wait::ClampAfter.global();
        let narrow = clamp_barrier(at(0x3000));
        assert_eq!((narrow.sync, narrow.access), (wide.sync, wide.access));
        assert_eq!((narrow.resource, narrow.offset, narrow.size), (at(0x3000), 0, u64::MAX));
    }
}