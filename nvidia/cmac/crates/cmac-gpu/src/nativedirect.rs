//! A stage's views go from what was told of its tables to its root arguments, with no list between
//! (`CMAC_NATIVE_DIRECT`; 2026-12-28): the fourth part of the native path (`crate::nativefill`).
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
//!   kept from frame to frame sends the whole bind the other way, before any argument is set.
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
    /// A table that is kept from frame to frame.
    Kept,
    /// Another table nothing was told of.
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

const WHYS: usize = 7;

/// Stages laid out for it, and those that have a list made at every bind.
static LAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Lays out which stages of a pipeline that is made can be bound with no list.
pub(crate) fn lay(stages: &mut [Stage]) {
    if mode() == Mode::Off {
        return;
    }
    for stage in stages.iter_mut().filter(|s| s.plan.lists) {
        stage.direct = laid(stage).ok();
        LAID[usize::from(stage.direct.is_none())].fetch_add(1, Relaxed);
    }
}

/// `check`: a bind of `stage`, which has lists made at every bind, is counted by what in its
/// program asks for that. (Worked out again each time: for finding out, not for playing.)
pub(crate) fn why_never(stage: &Stage) {
    static BY: std::sync::Mutex<std::collections::BTreeMap<&'static str, u64>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    static ALL: AtomicU64 = AtomicU64::new(0);
    let Err(why) = laid(stage) else { return };
    let mut by = BY.lock().unwrap_or_else(|e| e.into_inner());
    *by.entry(why).or_default() += 1;
    let n = ALL.fetch_add(1, Relaxed) + 1;
    if n >= 1 << 12 && n.is_power_of_two() {
        tracing::info!(binds = n, ?by, "native direct: what in a program asks for lists, by binds");
    }
}

fn laid(stage: &Stage) -> Result<Direct, &'static str> {
    let plan = &stage.plan;
    let user = &stage.translated().host.user_data;
    let given_otherwise = [
        (stage.root_srvs.iter().any(|&(slot, _)| slot == SLOT_TABLES), "reads a list"),
        (plan.memory, "memory by address"),
        (plan.structures || stage.heap_structures, "ray tracing"),
        (stage.gi.is_some() || user.iter().any(|u| u.root == RootType::Other(USER_TABLE_WORD)), "words of a list"),
        (stage.native.is_some(), "a native form"),
        (stage.inline.plan.is_some(), "an inline form"),
        (stage.promoted_uav_bundle.is_some(), "written views together"),
        (!stage.flat_tables.is_empty(), "lists as constants"),
    ];
    if let Some((_, why)) = given_otherwise.into_iter().find(|(is, _)| *is) {
        return Err(why);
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
        if samplers != 0 {
            return Err("samplers among views");
        }
        if table.least != 0 || !table.indexed.is_empty() {
            return Err("an entry picked by a number");
        }
        if !(table.halves.is_empty() && table.half_dwords.is_empty()) {
            return Err("halves");
        }
        each_has_its_own(&table.named, table.slot, &bound)?;
        views.push(table.slot);
    }
    // (A view bound as a table of its own is one of a list's; one bound by its address need not be:
    // a table all of whose views are bound so has no list, `Plan::tables` leaves it out.)
    let of_lists = stage.promoted_tables.len() + stage.promoted_bundle.as_ref().map_or(0, |b| b.views.len());
    if !bound[..of_lists].iter().all(|(slot, _)| views.contains(slot)) {
        return Err("a slot of no list");
    }
    for &(slot, _) in &bound[of_lists..] {
        if !views.contains(&slot) {
            views.push(slot);
        }
    }
    if views.is_empty() {
        return Err("no view table");
    }
    Ok(Direct { views: views.into() })
}

/// Whether each of the entries `named` of the table at root parameter `slot` is a view that is only
/// read, with a root argument of its own among those `bound`; else what is not so.
fn each_has_its_own(named: &[Option<ResourceType>], slot: u8, bound: &[(u8, u32)]) -> Result<(), &'static str> {
    for (k, kind) in named.iter().enumerate().filter_map(|(k, kind)| Some((k as u32, (*kind)?))) {
        let own = bound.contains(&(slot, k));
        match (kind, own) {
            (ResourceType::Srv | ResourceType::Cbv, true) => {}
            (ResourceType::Uav, _) => return Err("a view that is written"),
            (ResourceType::Srv, false) => return Err("a view with no argument"),
            (ResourceType::Cbv, false) => return Err("constants with no argument"),
            _ => return Err("an entry of another kind"),
        }
    }
    Ok(())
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
    let [direct, heap, kept, not_told, no_line, listed, typed, no_room] = now;
    let [stages, others] = [0, 1].map(|k| LAID[k].load(Relaxed));
    tracing::info!(
        direct, heap, kept, not_told, no_line, listed, typed, no_room, stages, others,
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
        let own = |named: &[_], bound: &[_]| each_has_its_own(named, 3, bound);
        assert_eq!(own(&named, &[(3, 0), (3, 2)]), Ok(()));
        assert_eq!(own(&named, &[(3, 0)]), Err("constants with no argument"), "entry 2 only a list names");
        assert_eq!(own(&named, &[(3, 0), (4, 2)]), Err("constants with no argument"), "another table's entry");
        assert_eq!(own(&named, &[(3, 2)]), Err("a view with no argument"));
        assert_eq!(own(&[Some(Uav)], &[(3, 0)]), Err("a view that is written"));
        assert_eq!(own(&[], &[]), Ok(()));
    }

    /// Each reason has a place of its own among the counts.
    #[test]
    fn each_reason_has_its_count() {
        let whys = [Why::Heap, Why::Kept, Why::NotTold, Why::NoLine, Why::Listed, Why::Typed, Why::NoRoom];
        assert_eq!(whys.map(|w| w as usize), std::array::from_fn::<_, WHYS, _>(|k| k));
    }
}
