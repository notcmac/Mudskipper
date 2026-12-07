//! Readback objects' copies behind their submissions
//! (`MUD_READBACK_EVENTS`, `crate::readbacks`): the ranges the lists of a
//! submission declared written in them, one copy per object from the lowest
//! to the highest byte declared, into a read-back buffer of the object's, in
//! a list of ours after the submission's lists (after the compare of the card
//! copies, so a probe before that compare stays where it is). The copies land
//! with the last list's read-backs ([`land`]). Ported from larp (cnf-amd
//! 2026.12.05-amd-4.2, `larp-gpu/src/copyback.rs` `behind`,
//! GPL-3.0-or-later). Plain D3D12 (a barrier, buffer copies, a read-back
//! heap): the same on every card.

use super::*;
use std::sync::Arc;

use crate::readbacks::Back;
use crate::shadow::Shadow;

/// A list's readback objects: the ranges its shaders were declared to write
/// since its reset (host copy, from, to), and the copies to land after its
/// submission has run.
#[derive(Default)]
pub(super) struct Readbacks {
    writes: Vec<(Arc<Shadow>, usize, usize)>,
    backs: Vec<Back>,
}

/// Our lists of the copies, each with the submission that last used it.
static LISTS: Mutex<Vec<(u64, Prelude)>> = Mutex::new(Vec::new());
/// Lists kept once their submissions have finished.
const KEEP: usize = 8;

impl HostList {
    /// Shaders of the list may write `[address, address + len)` of the
    /// readback object's copy `shadow` (`crate::shadow::Shadow::gpu_writes`):
    /// merged with what the list declared of it before.
    pub(crate) fn readback_written(&self, shadow: &Arc<Shadow>, address: usize, len: usize) {
        let end = address.saturating_add(len);
        let mut d = self.deferred();
        match d.readbacks.writes.iter_mut().find(|(s, _, _)| Arc::ptr_eq(s, shadow)) {
            Some(w) => {
                w.1 = w.1.min(address);
                w.2 = w.2.max(end);
            }
            None => d.readbacks.writes.push((shadow.clone(), address, end)),
        }
    }
}

/// The ranges `writes` declare, one per object from its lowest to its
/// highest byte declared, as offsets in it.
fn spans<'a>(writes: impl Iterator<Item = &'a (Arc<Shadow>, usize, usize)>) -> Vec<(Arc<Shadow>, usize, usize)> {
    let mut spans: Vec<(Arc<Shadow>, usize, usize)> = Vec::new();
    for (shadow, a, b) in writes {
        let Some(rb) = shadow.readback() else { continue };
        let (from, to) = ((*a).max(rb.start) - rb.start, (*b).min(rb.start + rb.len).saturating_sub(rb.start));
        if from >= to {
            continue;
        }
        match spans.iter_mut().find(|s| Arc::ptr_eq(&s.0, shadow)) {
            Some(s) => {
                s.1 = s.1.min(from);
                s.2 = s.2.max(to);
            }
            None => spans.push((shadow.clone(), from, to)),
        }
    }
    spans
}

impl Host {
    /// Behind the lists of submission `number` (`runs`): the list of ours
    /// that copies what they wrote in readback objects back, closed, to go
    /// last; its copies land with the last run's read-backs. `compute`: the
    /// submission ends on the compute queue (as its compare would). None if
    /// nothing is to be copied (always without `MUD_READBACK_EVENTS`).
    pub(super) fn readbacks_behind(&self, runs: &[&HostList], number: u64, compute: bool) -> Option<ID3D12CommandList> {
        if !crate::readbacks::any() {
            return None;
        }
        let last = runs.last()?;
        let mut writes = Vec::new();
        for run in runs {
            writes.extend(run.deferred().readbacks.writes.iter().cloned());
        }
        let spans = spans(writes.iter());
        if spans.is_empty() {
            return None;
        }
        let finished = finished();
        let mut backs: Vec<Back> = Vec::with_capacity(spans.len());
        for (shadow, from, to) in spans {
            let Some(rb) = shadow.readback().cloned().filter(|rb| rb.alive()) else { continue };
            let Some(buffer) = rb.buffer(number, finished, |size| self.read_back_buffer(size)) else {
                crate::readbacks::no_buffer();
                continue;
            };
            backs.push(Back { rb, shadow, buffer, from, to });
        }
        if backs.is_empty() {
            return None;
        }
        let kind = if compute && cq::stage() >= 2 { D3D12_COMMAND_LIST_TYPE_COMPUTE } else { cq::DRAWING };
        let prelude = {
            let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: a plain query.
            match lists.iter().position(|(used, (_, l))| *used <= finished && unsafe { l.GetType() } == kind) {
                Some(i) => Some(lists.swap_remove(i).1),
                None => cq::making_as(kind, || self.make_prelude()),
            }
        };
        let Some(prelude) = prelude else {
            crate::readbacks::no_list(backs.len() as u64);
            return None;
        };
        let (allocator, list) = &prelude;
        // SAFETY: the list's last run finished (taken only once its
        // submission is), or it is new; the card buffers and read-back
        // buffers are live (the copies hold them); each range lies inside
        // both (the read-back buffer has the object's size, the copy at
        // least that, and a copy is not in place: its offsets are the
        // object's).
        let recorded = unsafe {
            (|| -> windows::core::Result<ID3D12CommandList> {
                allocator.Reset()?;
                list.Reset(allocator, None)?;
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
                    },
                }]);
                for b in &backs {
                    list.CopyBufferRegion(&b.buffer, b.from as u64, &b.shadow.buffer, b.from as u64, (b.to - b.from) as u64);
                }
                list.Close()?;
                list.cast()
            })()
        };
        let closed = match recorded {
            Ok(closed) => closed,
            Err(e) => {
                tracing::warn!(error = %e, "readback objects: the list of their copies back could not be recorded; not copied");
                crate::readbacks::no_list(backs.len() as u64);
                return None;
            }
        };
        {
            // Kept until its submission has finished, whatever the count;
            // past [`KEEP`] a finished one goes.
            let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
            lists.push((number, prelude));
            if lists.len() > KEEP
                && let Some(i) = lists.iter().position(|(used, _)| *used <= finished)
            {
                lists.swap_remove(i);
            }
        }
        crate::readbacks::sent(backs.len() as u64, backs.iter().map(|b| (b.to - b.from) as u64).sum());
        for b in &backs {
            b.sent();
        }
        last.deferred().readbacks.backs.extend(backs);
        Some(closed)
    }
}

/// After `list` has run: the readback objects' copies recorded behind its
/// submission land at the title's addresses (before its bottom-of-pipe
/// writes, as every read-back).
pub(super) fn land(list: &HostList) {
    let backs = std::mem::take(&mut list.deferred().readbacks.backs);
    if !backs.is_empty() {
        crate::readbacks::land(backs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing is done unless a readback object was ever made.
    #[test]
    fn spans_without_readback_objects_are_none() {
        assert!(spans(std::iter::empty()).is_empty());
    }
}
