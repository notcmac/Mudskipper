//! The bind of a stage that reads no list (`crate::nativedirect`, `CMAC_NATIVE_DIRECT`;
//! 2026-12-28): each view it has a root argument for is taken from the line the thread that filled
//! its table told (`crate::tabletold`).
//!
//! All arguments are found first ([`State::bind_direct`]) and set together ([`State::set_direct`]).
//! Where one cannot be had so, none is set and the stage is bound with its lists, as any other.

use super::promoted::PROMOTED_ROWS_WORDS;
use super::replay::Named;
use super::{Arg, Counts, PACKED_SLOT_MASK, Root, State, bytes_word, entries_in, entry_kind, snapped};
use crate::descriptor::host::HostHeap;
use crate::descriptor::{self, Heap, stage as staged};
use crate::host::HostList;
use crate::nativedirect::{Direct, Why};
use crate::object::This;
use crate::pipeline::host::Stage;
use crate::tablefill::{Described, INDEX};
use crate::tabletold::Line;

/// A root argument found: its root parameter, its kind, its address or handle.
pub(super) type Set = (u32, Arg, u64);

/// What the user data of a stage says of the views bound for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) shifts: u32,
    pub(super) rows: [u32; PROMOTED_ROWS_WORDS],
}

/// The view table a stage's views are being looked up in.
#[derive(Clone, Copy)]
struct Open {
    slot: u8,
    /// Its address, its first descriptor in the heap, and how many it can have there.
    table: u64,
    first: u32,
    most: u32,
    /// The slots told are what a look gives now.
    same: bool,
    /// Where the line after the last one found is.
    next: usize,
}

/// The view heap of a bind.
#[derive(Clone, Copy)]
struct Views<'a> {
    list: &'a HostList,
    heap: &'a Heap,
    host: &'a HostHeap,
    key: usize,
    now: Counts,
}

/// The line of `entry` among `lines`, looked for from `next` on and then from the first; `next` is
/// then the one after it. (A stage names its views in the order the table has them.)
#[inline]
fn line_of(lines: &[Line], entry: u32, next: &mut usize) -> Option<Line> {
    let from = (*next).min(lines.len());
    let is = |l: &Line| l.entry() & INDEX == entry;
    let at = match lines[from..].iter().position(is) {
        Some(at) => from + at,
        None => lines[..from].iter().position(is)?,
    };
    *next = at + 1;
    Some(lines[at])
}

impl State {
    /// Finds the root arguments of `stage`'s views (kept for [`Self::set_direct`]) from what was
    /// told of its tables. None if one of them can not be found so.
    pub(super) fn bind_direct(&mut self, list: &HostList, stage: &Stage, of: &Direct, compute: bool) -> Option<Found> {
        let mut sets = std::mem::take(&mut self.scratch.direct);
        sets.clear();
        let found = self.find_direct(list, stage, of, compute, &mut sets);
        self.scratch.direct = sets;
        crate::nativedirect::counted(found.as_ref().err().copied());
        found.ok()
    }

    /// Sets the root arguments [`Self::bind_direct`] found.
    ///
    /// # Safety
    /// An open list, with the root signature of the stage's pipeline and the view heap set, for
    /// which they were found just now.
    pub(super) unsafe fn set_direct(&mut self, list: &HostList, compute: bool) {
        for &(param, kind, value) in &self.scratch.direct {
            // SAFETY: the caller's; each address or slot is one the ways it was found by keep until
            // the list has run.
            unsafe { self.sent.set(list, compute, param, kind, value) };
        }
    }

    /// `CMAC_NATIVE_DIRECT=check`: the root arguments found against those the list has now, which
    /// the other way set, and what the user data says.
    pub(super) fn compare_direct(&mut self, stage: &Stage, compute: bool, found: Found, had: (u32, [u32; PROMOTED_ROWS_WORDS])) {
        let sets = std::mem::take(&mut self.scratch.direct);
        let mut first = None;
        let mut other = 0;
        for &(param, kind, value) in &sets {
            let at = self.sent.at(compute, param);
            if (at.kind, at.value) != (kind as u8, value) {
                other += 1;
                first.get_or_insert((param, kind as u8, value, at.kind, at.value));
            }
        }
        let words = (found.shifts, found.rows) != had;
        crate::nativedirect::compared(&stage.shader.hash, sets.len() + 1, other + usize::from(words), || match first {
            Some((param, kind, value, had_kind, had)) => {
                format!("parameter {param}: kind {kind} {value:#x}, the list has kind {had_kind} {had:#x}")
            }
            None => format!("shifts {:#x} rows {:x?}, not {:#x} {:x?}", found.shifts, found.rows, had.0, had.1),
        });
        self.scratch.direct = sets;
    }

    fn find_direct(&mut self, list: &HostList, stage: &Stage, of: &Direct, compute: bool, sets: &mut Vec<Set>) -> Result<Found, Why> {
        let heap = match self.heaps[0] {
            0 => return Err(Why::Heap),
            h => descriptor::heap(h as This),
        };
        let host = heap.host().ok_or(Why::Heap)?;
        let key = std::ptr::from_ref(heap) as usize;
        // Every table first: nothing is asked for a stage that goes the other way for one of them.
        for &slot in &of.views {
            if self.told_at(compute, slot).is_none() {
                let at = self.table_slots[usize::from(compute)].get(usize::from(slot));
                let kept = at.is_some_and(|at| matches!(at.described, Described::Persistent(_)));
                return Err(if kept { Why::Kept } else { Why::NotTold });
            }
        }
        let (staged_here, now) = self.begin_views(list, host, key);
        if !staged_here {
            return Err(Why::Heap);
        }
        let views = Views { list, heap, host, key, now };
        let null = host.title_null();
        let mut open = None;
        let (mut shifts, mut rows) = (0u32, [0u32; PROMOTED_ROWS_WORDS]);
        let raw_shift = |view: u32, place: u8| {
            // (A typed view read raw is shown so by a slot of its own.)
            if host.typed_at(view) { Err(Why::Typed) } else { Ok(((host.shift_of(view) >> 2) & 3) << (2 * u32::from(place))) }
        };
        for &(slot, entry, param, place) in &stage.promoted_tables {
            let (at, line) = self.line_at(&views, compute, &mut open, slot, entry)?;
            let view = self.slot_told(&views, at, line)?;
            if place != 0xFF {
                shifts |= raw_shift(view, place)?;
            }
            sets.push((param, Arg::Table, host.gpu_handle(view).ptr));
        }
        if let Some(bundle) = &stage.promoted_bundle {
            let mut slots = [null; cmac_shader::emit::BUNDLE_MOST + 16];
            let count = usize::from(bundle.count).min(slots.len());
            for &(slot, entry, place, shift) in &bundle.views {
                let (at, line) = self.line_at(&views, compute, &mut open, slot, entry)?;
                let view = self.slot_told(&views, at, line)?;
                if shift != 0xFF {
                    shifts |= raw_shift(view, shift)?;
                }
                if let Some(at) = slots[..count].get_mut(usize::from(place)) {
                    *at = view;
                }
            }
            let first = self.bundle_run(key, host, &slots[..count]).ok_or(Why::NoRoom)?;
            sets.push((bundle.param, Arg::Table, host.gpu_handle(first).ptr));
        }
        if !(stage.promoted_srvs.is_empty() && stage.promoted_cbvs.is_empty()) {
            self.promoted_kept.scope(list);
        }
        for &view in &stage.promoted_srvs {
            let (at, line) = self.line_at(&views, compute, &mut open, view.0, view.1)?;
            let gpu = self.srv_named(list, view, record_told(at, line), &mut shifts).ok_or(Why::NoRoom)?;
            sets.push((view.2, Arg::Srv, gpu));
        }
        let fed = crate::heapfeed::fed_range();
        for &view in &stage.promoted_cbvs {
            let (slot, entry, param, number, end) = view;
            let (at, line) = self.line_at(&views, compute, &mut open, slot, entry)?;
            // Constants the title wrote for this draw, bound where they lie: their place is told.
            let lies = match fed {
                Some((start, _)) if entry < at.most && line.constants() => {
                    let (address, len) = line.bytes(start);
                    if super::promoted::fixed_cbv_padding(end, len).is_none() {
                        self.cbv_where_it_lies(list, address, u64::from(len), number != 0xFF)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let gpu = match lies {
                Some((gpu, below)) => {
                    if below != 0 {
                        rows[usize::from(number / 8)] |= below << (4 * u32::from(number % 8));
                    }
                    gpu
                }
                None => self.cbv_named(list, view, record_told(at, line), &mut rows).ok_or(Why::NoRoom)?,
            };
            sets.push((param, Arg::Cbv, gpu));
        }
        // The samplers' tables, as with lists.
        for table in stage.plan.tables.iter().filter(|t| !of.views.contains(&t.slot)) {
            let Some(&Root::Table(at)) = self.roots_ref(compute).get(usize::from(table.slot)) else {
                continue;
            };
            if heap.index(at).is_some() {
                return Err(Why::Heap);
            }
            self.other_heaps_table(list, compute, at, &table.used);
        }
        // (No list stands for this bind.)
        self.scratch.starts.clear();
        self.scratch.words.clear();
        Ok(Found { shifts, rows })
    }

    /// The table bound at root parameter `slot`, and what was told of it: a table filled in this
    /// recording, whose lines are at hand.
    #[inline]
    fn told_at(&self, compute: bool, slot: u8) -> Option<(u64, &super::Built)> {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
            return None;
        };
        let at = self.table_slots[usize::from(compute)].get(usize::from(slot))?;
        (at.table == table && matches!(at.described, Described::Transient(_)) && !at.built.told.is_empty())
            .then(|| (table, &*at.built))
    }

    /// The line told of `entry` of the table at root parameter `slot`, and the table, which is
    /// `open` from then on.
    #[inline]
    fn line_at(&self, views: &Views, compute: bool, open: &mut Option<Open>, slot: u8, entry: u32) -> Result<(Open, Line), Why> {
        let (table, built) = self.told_at(compute, slot).ok_or(Why::NotTold)?;
        let at = match open {
            Some(at) if at.slot == slot => at,
            _ => open.insert(Open {
                slot,
                table,
                first: views.heap.index(table).ok_or(Why::Heap)?,
                most: entries_in(views.heap, table),
                same: built.told_under.0 == views.now.moved,
                next: 0,
            }),
        };
        let line = line_of(&built.told, entry, &mut at.next).ok_or(Why::NoLine)?;
        Ok((*at, line))
    }

    /// The slot of the view told by `line` of the table `at`, made ready to be read: by the same
    /// two questions [`State::stand_told`] asks where the list has named it before, else found and
    /// made ready as an entry of a list is ([`State::list_entry`]).
    #[inline]
    fn slot_told(&mut self, views: &Views, at: Open, line: Line) -> Result<u32, Why> {
        let (e, list) = (line.entry(), views.list);
        let k = e & INDEX;
        if k >= at.most {
            return Ok(views.host.title_null());
        }
        if at.same && line.kind() == Line::STAGED {
            let (index, _, texture) = line.slot();
            if let Some(n) = staged::numbered(index)
                && self.seen.named.test(n)
                && self.seen.ready(list, n, entry_kind(e), texture).is_some()
            {
                return Ok(index);
            }
        }
        self.slot_asked(views, at, line)
    }

    #[inline(never)]
    fn slot_asked(&mut self, views: &Views, at: Open, line: Line) -> Result<u32, Why> {
        let &Views { list, host, key, .. } = views;
        let e = line.entry();
        let k = e & INDEX;
        let there = at.table + u64::from(k) * 32;
        let again;
        let alone = line.kind() != Line::RECORD && descriptor::words_alone(line.generation);
        let handle = if alone {
            again = descriptor::record_of(line.i, line.generation);
            snapped(&again)
        } else {
            there
        };
        // A buffer's bytes a list would name by their place: a slot is made that shows them, as for
        // a stage that takes a list's word as a slot alone.
        if line.kind() == Line::BYTES || !alone && bytes_word(list, host, there).is_some() {
            let word = self.view_entry(list, host, key, handle, entry_kind(e), views.now).ok_or(Why::NoRoom)?;
            // (One whose memory changes from draw to draw has a new slot each time it is asked for.
            // `check` asks both ways, and has nothing to compare there.)
            if crate::nativedirect::checking() && self.view_entry(list, host, key, handle, entry_kind(e), views.now) != Some(word) {
                return Err(Why::Listed);
            }
            return if word & cmac_shader::emit::BYTES_IN_HEAP == 0 { Ok(word & PACKED_SLOT_MASK) } else { Err(Why::Listed) };
        }
        let entry = self
            .list_entry(list, Some(at.first + k), host, key, true, handle, entry_kind(e), true, None)
            .ok_or(Why::NoRoom)?;
        if entry.word & cmac_shader::emit::BYTES_IN_HEAP != 0 {
            return Err(Why::Listed);
        }
        Ok(entry.word & PACKED_SLOT_MASK)
    }
}

/// The words that name the view told by `line` of the table `at` (`super::Built::named_at`); zeros,
/// which name none, past the table's heap.
#[inline]
fn record_told(at: Open, line: Line) -> Named {
    let k = line.entry() & INDEX;
    if k >= at.most {
        return [0; 3];
    }
    if line.kind() == Line::RECORD {
        return descriptor::read_record::<3>(at.table + u64::from(k) * 32);
    }
    let [tag, ..] = descriptor::record_of(line.i, line.generation);
    [tag as u32, line.i, line.generation]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line is found wherever it is, and the next look begins after it.
    #[test]
    fn a_line_is_looked_for_from_the_last_one_on() {
        let lines: Vec<Line> = [1, 4, 5, 9].into_iter().map(Line::bare).collect();
        let mut next = 0;
        let mut look = |entry| line_of(&lines, entry, &mut next).map(|l| (l.entry() & INDEX, next));
        assert_eq!(look(4), Some((4, 2)));
        assert_eq!(look(9), Some((9, 4)));
        assert_eq!(look(1), Some((1, 1)), "before it: from the first again");
        assert_eq!(look(1), Some((1, 1)), "the same again");
        assert_eq!(look(2), None);
        assert_eq!(look(5), Some((5, 3)), "one not there leaves the place");
        assert_eq!(line_of(&[], 0, &mut 7), None);
    }
}
