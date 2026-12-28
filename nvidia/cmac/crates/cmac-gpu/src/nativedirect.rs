//! A stage's views go from what was told of its tables to its root arguments, with no list between
//! (`CMAC_NATIVE_DIRECT`; 2026-12-28): the fifth part of the native path (`crate::nativefill`).
//!
//! A shader finds a view through a list of slots in memory, or by a root argument of its own. Most
//! stages of a city frame have only the second kind: of 36 million binds counted 55 in 100 had no
//! code that reads a list. Yet each of them made one. The table's words were worked out entry by
//! entry, those too that the stage never reads, written to the list's memory for the card, and the
//! views read back out of them one at a time to be bound.
//!
//! The thread that filled the table has told what every entry is (`crate::tabletold`): the place of
//! constants, the slot of a texture. For such a stage the bind takes each view it has an argument
//! for, looks at its line, and has the argument (`crate::draw`'s `State::bind_direct`). No list is
//! made and none is written; the word that says where it lies is read by no code, stays as it is,
//! and is not sent again.
//!
//! What it stands on:
//!
//! - Which stages: worked out once, when the pipeline is made ([`laid`]). Every entry the program
//!   names must have an argument of its own. A program that reads a list, stores through a view,
//!   picks an entry by a number, traces rays or is given anything else by its lists goes the other
//!   way.
//! - Which binds: each of the stage's tables filled and told in this recording. A table that is
//!   kept from frame to frame, and an entry only a list can name (a buffer's bytes by their
//!   place), send the whole bind the other way, before any argument is set.
//! - What each view asks for is asked for as before, by the same functions: that a texture is ready
//!   to be read, that a buffer's bytes are up to date.
//!
//! The switch: `1` does this; `check` finds the arguments so, binds the other way, and compares
//! each; `0` leaves it. Unset, it is on with `CMAC_NATIVE` and off without.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use cmac_shader::emit::{SLOT_TABLES, USER_TABLE_WORD};
use cmac_shader::{ResourceType, RootType};

use crate::nativefill::{Mode, mode_of, native};
use crate::pipeline::host::Stage;

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_NATIVE_DIRECT").ok().as_deref(), native);
        tracing::info!(?mode, "native: a stage that reads no list is bound with none (CMAC_NATIVE_DIRECT)");
        mode
    })
}

/// Whether stages are bound so now. (`CMAC_TURNS=listsmade` takes that away by turns.)
#[inline]
pub(crate) fn on() -> bool {
    mode() != Mode::Off && !crate::turns::on(crate::turns::Way::ListsMade)
}

/// With `check`: what is found is compared, not bound.
#[inline]
pub(crate) fn checking() -> bool {
    mode() == Mode::Check
}

/// The tables of a stage that can be bound with no list.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Direct {
    /// The root parameters of its view tables. (Its other tables are of samplers.)
    pub(crate) views: Box<[u8]>,
}

/// Why a stage, or one bind of it, has a list made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// No view heap, or not the one with the staged views, or a table of another heap than the
    /// program takes it for.
    Heap,
    /// A table nothing was told of: kept from frame to frame, or filled by other means.
    NotTold,
    /// An entry the table's layout does not name.
    NoLine,
    /// A view only a list can name.
    Listed,
    /// A typed view the program reads raw.
    Typed,
    /// No free slots, or no buffer of zeros.
    NoRoom,
}

const WHYS: usize = 6;

/// Stages laid out for it, and those that have a list made at every bind.
static LAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Lays out which stages of a pipeline that is made can be bound with no list.
pub(crate) fn lay(stages: &mut [Stage]) {
    if mode() == Mode::Off {
        return;
    }
    for stage in stages.iter_mut().filter(|s| s.plan.lists) {
        stage.direct = laid(stage);
        LAID[usize::from(stage.direct.is_none())].fetch_add(1, Relaxed);
    }
}

fn laid(stage: &Stage) -> Option<Direct> {
    let plan = &stage.plan;
    let given_otherwise = plan.memory
        || plan.structures
        || stage.heap_structures
        || stage.gi.is_some()
        || stage.native.is_some()
        || stage.inline.plan.is_some()
        || stage.promoted_uav_bundle.is_some()
        || !stage.promoted_samplers.is_empty()
        || !stage.flat_tables.is_empty()
        || stage.root_srvs.iter().any(|&(slot, _)| slot == SLOT_TABLES)
        || stage.translated().host.user_data.iter().any(|u| u.root == RootType::Other(USER_TABLE_WORD));
    if given_otherwise {
        return None;
    }
    let bundled = stage.promoted_bundle.iter().flat_map(|b| b.views.iter().map(|v| (v.0, v.1)));
    let bound: Vec<(u8, u32)> = (stage.promoted_tables.iter().map(|v| (v.0, v.1)))
        .chain(bundled)
        .chain(stage.promoted_srvs.iter().map(|v| (v.0, v.1)))
        .chain(stage.promoted_cbvs.iter().map(|v| (v.0, v.1)))
        .collect();
    let mut views = Vec::new();
    for table in &plan.tables {
        let samplers = table.used.iter().filter(|u| u.kind == ResourceType::Sampler).count();
        if samplers != 0 && samplers == table.used.len() {
            continue;
        }
        if samplers != 0
            || table.least != 0
            || !(table.indexed.is_empty() && table.halves.is_empty() && table.half_dwords.is_empty())
            || !each_has_its_own(&table.named, table.slot, &bound)
        {
            return None;
        }
        views.push(table.slot);
    }
    (!views.is_empty() && bound.iter().all(|(slot, _)| views.contains(slot))).then(|| Direct { views: views.into() })
}

/// Whether each of the entries `named` of the table at root parameter `slot` is a view that is only
/// read, with a root argument of its own among those `bound`.
fn each_has_its_own(named: &[Option<ResourceType>], slot: u8, bound: &[(u8, u32)]) -> bool {
    named.iter().enumerate().filter_map(|(k, kind)| Some((k as u32, (*kind)?))).all(|(k, kind)| {
        matches!(kind, ResourceType::Srv | ResourceType::Cbv) && bound.contains(&(slot, k))
    })
}

/// Binds a thread counts before it adds them to the run's.
const TOLD_EVERY: u32 = 1 << 12;

thread_local! {
    /// Binds of stages laid out for it: made so, and by why not.
    static COUNTS: [Cell<u32>; 1 + WHYS] = const { [const { Cell::new(0) }; 1 + WHYS] };
    static ASKED: Cell<u32> = const { Cell::new(0) };
}
static BINDS: [AtomicU64; 1 + WHYS] = [const { AtomicU64::new(0) }; 1 + WHYS];

/// A stage laid out for it was bound with no list, or not and why.
#[inline]
pub(crate) fn counted(not: Option<Why>) {
    COUNTS.with(|c| {
        let c = &c[not.map_or(0, |why| 1 + why as usize)];
        c.set(c.get() + 1);
    });
    let asked = ASKED.get() + 1;
    ASKED.set(asked % TOLD_EVERY);
    if asked == TOLD_EVERY {
        add_up();
    }
}

#[cold]
fn add_up() {
    let mut now = [0; 1 + WHYS];
    COUNTS.with(|c| {
        for ((c, sum), now) in c.iter().zip(&BINDS).zip(&mut now) {
            let n = u64::from(c.replace(0));
            *now = sum.fetch_add(n, Relaxed) + n;
        }
    });
    let all: u64 = now.iter().sum();
    // (Told as the count doubles.)
    let before = all.saturating_sub(u64::from(TOLD_EVERY));
    if before != 0 && all.leading_zeros() == before.leading_zeros() {
        return;
    }
    let [direct, heap, not_told, no_line, listed, typed, no_room] = now;
    let [stages, others] = [0, 1].map(|k| LAID[k].load(Relaxed));
    tracing::info!(
        direct, heap, not_told, no_line, listed, typed, no_room, stages, others,
        "native direct: binds with no list so far, and why the others had one"
    );
}

/// Of `check`: root arguments compared, and those another than the other way's.
static COMPARED: AtomicU64 = AtomicU64::new(0);
static OTHER: AtomicU64 = AtomicU64::new(0);

/// `check`: a bind of the program `hash` found `arguments` root arguments of which `other` are not
/// what the other way set; `what`: the first of them, said for a few.
pub(crate) fn compared(hash: &str, arguments: usize, other: usize, what: impl FnOnce() -> String) {
    let before = COMPARED.fetch_add(arguments as u64, Relaxed);
    if other != 0 {
        OTHER.fetch_add(other as u64, Relaxed);
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 16 {
            tracing::warn!(hash, arguments, other, first = what(), "native direct: another root argument than the list's (the first 16 are said)");
        }
    }
    let now = before + arguments as u64;
    if before == 0 || now.leading_zeros() != before.leading_zeros() {
        tracing::info!(compared = now, other = OTHER.load(Relaxed), "native direct: root arguments compared so far");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stage goes with no list only if every entry its program names has an argument of its own
    /// and none of them can be written.
    #[test]
    fn every_entry_named_needs_an_argument() {
        use ResourceType::{Cbv, Srv, Uav};
        let named = [Some(Srv), None, Some(Cbv)];
        assert!(each_has_its_own(&named, 3, &[(3, 0), (3, 2)]));
        assert!(!each_has_its_own(&named, 3, &[(3, 0)]), "entry 2 only a list names");
        assert!(!each_has_its_own(&named, 3, &[(3, 0), (4, 2)]), "another table's entry");
        assert!(!each_has_its_own(&[Some(Uav)], 3, &[(3, 0)]), "a view that is written");
        assert!(each_has_its_own(&[], 3, &[]));
    }

    /// Each reason has a place of its own among the counts.
    #[test]
    fn each_reason_has_its_count() {
        let whys = [Why::Heap, Why::NotTold, Why::NoLine, Why::Listed, Why::Typed, Why::NoRoom];
        assert_eq!(whys.map(|w| w as usize), std::array::from_fn::<_, WHYS, _>(|k| k));
    }
}
