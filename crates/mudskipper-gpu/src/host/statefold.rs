//! Texture uploads taken out of the state lists ahead of the title's lists
//! (`MUD_STATE_FOLD`; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good); `0` or `off` turns it off; A/B-able in
//! every build with `MUD_AB=<s>,MUD_STATE_FOLD`; 2026-12-14).
//!
//! Each title list has a state list of ours ahead of it (its prelude) when
//! it has anything to do: textures moved to the states the list starts
//! with, colour twins synced, textures the submission refreshed uploaded.
//! About 96-99 a frame in heavy traffic, 0.5-0.7 ms of the card's time in
//! the changes between lists; nearly every one carries uploads (why
//! `MUD_PRELUDE_FOLD` dropped none). With the switch an upload whose
//! texture no earlier list of the submission named (in its states, its
//! uploads, its twins' copies, the copies it takes levels from) goes into
//! one list of ours at the front of its list's part of the submission
//! instead ([`fronts`]): there it is moved from its state then (the one the
//! host knows: nothing of the submission moved it before) to the copy
//! destination, uploaded and moved back; the list's own state list moves it
//! on as before. A state list left with nothing else to do is not made. The
//! texture holds the same bytes when every list that names it runs, and the
//! lists before it in its part never named it.
//!
//! Left in the state list, as before: an upload that takes levels kept on
//! the card ([`crate::texture::PreludeUpload::hoistable`]) or waits for
//! memory on demand, the first upload into a texture cut from a block
//! (aliased: its barrier belongs right before the list), one into a texture
//! the state list copies for a twin; all of them while the title's compute
//! runs on a compute queue (`MUD_COMPUTE_QUEUE`) or the state lists are
//! not pooled (`MUD_PRELUDE_POOL=0`, whose allocators the front lists use).
//! With `MUD_UP_COPY_QUEUE` the front lists read from the copy queue's
//! buffer like the state lists.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use super::HostList;
use crate::texture::PreludeUpload;

/// Whether it is on now (`MUD_STATE_FOLD`, on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off; or its phase of `MUD_AB`).
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_STATE_FOLD") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("MUD_STATE_FOLD").ok().as_deref()))
}

/// `MUD_STATE_FOLD`'s text: on unset, off for `0` or `off`
/// ([`crate::switch::on_unless_off`]; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)). Pure.
fn wanted(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// The submission being prepared (on the thread that prepares it).
#[derive(Default)]
struct Submission {
    number: u64,
    /// Whether uploads are taken out in it (decided at its first list).
    taking: bool,
    /// The list now (its place among the runs) and its part's first.
    run: usize,
    part: usize,
    /// Textures named by its lists so far (host copies' addresses).
    named: HashSet<usize>,
    /// Uploads taken out: run, place among its uploads, the texture's
    /// state then.
    taken: Vec<(usize, usize, u32)>,
    /// Each run's uploads, kept for the front lists.
    kept: Vec<(usize, Vec<(PreludeUpload, bool)>)>,
}

thread_local! {
    static NOW: RefCell<Submission> = RefCell::default();
}

/// Since the last line: uploads taken out, front lists made, state lists
/// not made for it.
static STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The part (its first run) run `run` is in, of a submission whose parts
/// begin at `parts`. Pure.
fn part_of(run: usize, parts: &[usize]) -> usize {
    parts.iter().copied().filter(|&p| p <= run).max().unwrap_or(0)
}

/// Run `run` of submission `submission` is about to have its state list made.
pub(super) fn run(submission: u64, run: usize, parts: &[usize]) {
    NOW.with_borrow_mut(|s| {
        if s.number != submission {
            *s = Submission {
                number: submission,
                taking: on() && super::preludes::on() && super::cq::stage() == 0,
                ..Submission::default()
            };
        }
        s.run = run;
        s.part = part_of(run, parts);
    });
}

/// Of a state list's `uploads`, those taken out (`true`): their textures
/// named by no earlier list of the submission, [`PreludeUpload::hoistable`],
/// not a first upload into a block's texture, not among `busy` (the
/// textures the state list copies for twins). Every texture the state list
/// names (`named`, `busy`, the uploads') counts as named from here on.
pub(super) fn take(uploads: &[(PreludeUpload, bool)], named: impl Iterator<Item = usize>, busy: &[usize]) -> Vec<bool> {
    NOW.with_borrow_mut(|s| {
        let mut out = vec![false; uploads.len()];
        if !s.taking {
            return out;
        }
        for (i, (upload, first)) in uploads.iter().enumerate() {
            let key = std::sync::Arc::as_ptr(&upload.copy) as usize;
            // (Named from here on: a second upload of it stays behind.)
            if !s.named.insert(key)
                || busy.contains(&key)
                || !upload.hoistable()
                || (*first && crate::pool::block_of(&upload.copy.texture).is_some())
            {
                continue;
            }
            s.taken.push((s.run, i, upload.copy.state.load(Relaxed)));
            out[i] = true;
        }
        s.named.extend(named);
        s.named.extend(busy);
        s.named.extend(uploads.iter().map(|(u, _)| std::sync::Arc::as_ptr(&u.copy) as usize));
        out
    })
}

/// A texture the state list names besides (a copy it takes levels from).
pub(super) fn named(key: usize) {
    NOW.with_borrow_mut(|s| {
        if s.taking {
            s.named.insert(key);
        }
    });
}

/// A state list with uploads taken out was not made: it had nothing else.
pub(super) fn not_made() {
    STATS[2].fetch_add(1, Relaxed);
}

/// The run's uploads (dropped here unless some were taken out).
pub(super) fn keep(uploads: Vec<(PreludeUpload, bool)>) {
    NOW.with_borrow_mut(|s| {
        if s.taken.iter().any(|t| t.0 == s.run) {
            let run = s.run;
            s.kept.push((run, uploads));
        }
    });
}

/// Where front lists go: for each part with uploads taken out, its first
/// run and those uploads (run, place, state). Pure.
fn by_part(taken: &[(usize, usize, u32)], parts: &[usize]) -> Vec<(usize, Vec<(usize, usize, u32)>)> {
    let mut out: Vec<(usize, Vec<(usize, usize, u32)>)> = Vec::new();
    for &t in taken {
        let part = part_of(t.0, parts);
        match out.iter_mut().find(|(p, _)| *p == part) {
            Some((_, v)) => v.push(t),
            None => out.push((part, vec![t])),
        }
    }
    out.sort_by_key(|(p, _)| *p);
    out
}

/// After the submission's state lists: the front lists of the uploads
/// taken out, put at the front of their parts in `lists` (`firsts`: each
/// run's first list there, moved on for the runs after; a part's first run
/// keeps pointing at its part's front, where its part begins). The places
/// they went, last first (for the diagnostics' marks).
pub(super) fn fronts(
    submission: u64,
    runs: &[&HostList],
    parts: &[usize],
    lists: &mut Vec<Option<ID3D12CommandList>>,
    firsts: &mut [usize],
) -> Vec<usize> {
    let (taken, kept) = NOW.with_borrow_mut(|s| {
        if s.number != submission || s.taken.is_empty() {
            return (Vec::new(), Vec::new());
        }
        (std::mem::take(&mut s.taken), std::mem::take(&mut s.kept))
    });
    let mut placed = Vec::new();
    let Some(host) = super::host() else { return placed };
    let upload_of = |run: usize, i: usize| kept.iter().find(|(r, _)| *r == run).and_then(|(_, u)| u.get(i));
    let mut made: Vec<(usize, ID3D12CommandList)> = Vec::new();
    for (part, uploads) in by_part(&taken, parts) {
        let finished = super::FINISHED.load(std::sync::atomic::Ordering::Acquire);
        let (allocator, list) = match super::preludes::take(&host.device, submission, finished) {
            Ok(pair) => pair,
            Err(e) => super::fail(format_args!("no host list for texture uploads ahead of a part ({e})")),
        };
        let _ = allocator;
        let state = |s: u32| D3D12_RESOURCE_STATES(s as i32);
        let copy_dest = D3D12_RESOURCE_STATE_COPY_DEST.0 as u32;
        let mut to_copy = Vec::new();
        let mut back = Vec::new();
        for &(run, i, real) in &uploads {
            let Some((upload, _)) = upload_of(run, i) else { continue };
            if real != copy_dest {
                to_copy.push(super::transition(&upload.copy.texture, state(real), state(copy_dest)));
                back.push(super::transition(&upload.copy.texture, state(copy_dest), state(real)));
            }
        }
        // SAFETY: an open list of this submission's allocator (the state
        // lists are all closed); live textures and staging buffers, which
        // their lists' steps hold until those have run, after this one.
        let recorded = unsafe {
            if !to_copy.is_empty() {
                list.ResourceBarrier(&to_copy);
            }
            for &(run, i, _) in &uploads {
                if let (Some((upload, _)), Some(owner)) = (upload_of(run, i), runs.get(run)) {
                    super::upcopy::record_uploads(owner, &list, [(upload, None)], submission);
                }
            }
            if !back.is_empty() {
                list.ResourceBarrier(&back);
            }
            list.Close()
        };
        if let Err(e) = recorded {
            super::fail(format_args!("texture uploads ahead of a part did not record ({e})"));
        }
        super::preludes::recorded(submission, list.clone());
        if let Ok(list) = windows::core::Interface::cast(&list) {
            made.push((part, list));
        }
        STATS[0].fetch_add(uploads.len() as u64, Relaxed);
        STATS[1].fetch_add(1, Relaxed);
    }
    for (part, list) in made.into_iter().rev() {
        let Some(&at) = firsts.get(part) else { continue };
        let at = at.min(lists.len());
        lists.insert(at, Some(list));
        for first in firsts.iter_mut().skip(part + 1) {
            *first += 1;
        }
        placed.push(at);
    }
    placed
}

/// For the frame-rate line.
pub(super) fn line(frames: f64) {
    let [taken, fronts, not_made] = STATS.each_ref().map(|a| a.swap(0, Relaxed) as f64 / frames);
    if taken + fronts > 0.0 {
        tracing::info!(
            "texture uploads ahead of their parts per frame (MUD_STATE_FOLD): {taken:.0} uploads in {fronts:.1} lists; {not_made:.0} state lists not made for it"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_STATE_FOLD` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good).
    #[test]
    fn uploads_leave_the_state_lists_by_default() {
        assert!(wanted(None), "unset: on");
        assert!(wanted(Some("")) && wanted(Some("1")) && wanted(Some(" on ")));
        assert!(!wanted(Some("0")) && !wanted(Some(" off ")));
    }

    #[test]
    fn a_run_is_in_the_last_part_begun_before_it() {
        assert_eq!(part_of(0, &[]), 0);
        assert_eq!(part_of(5, &[]), 0);
        assert_eq!(part_of(5, &[3, 7]), 3);
        assert_eq!(part_of(7, &[3, 7]), 7);
        assert_eq!(part_of(2, &[3, 7]), 0);
    }

    #[test]
    fn uploads_go_to_their_parts_fronts_in_order() {
        let taken = [(4, 0, 0x80), (1, 2, 0), (8, 1, 0x400), (5, 0, 0)];
        let parts = by_part(&taken, &[3, 7]);
        assert_eq!(parts, vec![(0, vec![(1, 2, 0)]), (3, vec![(4, 0, 0x80), (5, 0, 0)]), (7, vec![(8, 1, 0x400)])]);
        assert!(by_part(&[], &[3]).is_empty());
    }
}
