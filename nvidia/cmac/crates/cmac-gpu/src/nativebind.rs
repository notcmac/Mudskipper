//! What a bind asks of a stage's program, laid out side by side when its pipeline is made
//! (`CMAC_NATIVE_BINDS`; 2026-12-28): the third part of the native path (`crate::nativefill`).
//!
//! A bind of a draw asked each stage's program for a few yes and no answers and walked the list of
//! its user data, entry by entry, to find out what kind each one is. The answers lie in the
//! program's translation, five places in memory behind one another, and a city frame binds some ten
//! thousand stages. None of it ever changes once the pipeline is made.
//!
//! Here it is worked out once ([`Block`]): the answers ([`Known`]), and the user data as a short
//! list of what to write ([`Word`]), eight bytes each. Root constants that follow one another are
//! one entry, copied together. What a bind must work out for itself, such as where a table's list
//! lies, is asked as before. What a pipeline's stages say together is with the pipeline ([`Facts`]).
//!
//! The switch: `1` binds by the blocks; `check` works every stage out both ways, compares, and binds
//! the old way's; `0` is as before. Unset, it is on with `CMAC_NATIVE` and off without.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use cmac_shader::RootType;
use cmac_shader::emit::{USER_PROMOTED_ROWS, USER_PROMOTED_SHIFTS, UserData};

use crate::nativefill::{Mode, mode_of, native};
use crate::pipeline::Translated;
use crate::pipeline::host::{HostPipeline, Stage};

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_NATIVE_BINDS").ok().as_deref(), native);
        tracing::info!(?mode, "native: what a bind asks of a program is laid out once (CMAC_NATIVE_BINDS)");
        mode
    })
}

/// Whether binds go by the blocks now. (`CMAC_TURNS=bindsasked` takes that away by turns.)
#[inline]
fn on() -> bool {
    mode() != Mode::Off && !crate::turns::on(crate::turns::Way::BindsAsked)
}

/// Whether both ways are worked out and compared ([`compared`]).
#[inline]
pub(crate) fn checking() -> bool {
    mode() == Mode::Check
}

/// The yes and no answers of a program that a bind needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Known {
    /// It can store to buffer memory.
    pub(crate) stores: bool,
    /// It can, or its code is a replacement's, which is taken to.
    pub(crate) writes: bool,
    /// It can store through raw addresses.
    pub(crate) by_address: bool,
    /// It stores, and through a view that no table entry it names shows.
    pub(crate) picks: bool,
    /// It moves halves through views (`crate::halves`).
    pub(crate) halves: bool,
    /// It takes a table's word as a slot alone.
    pub(crate) plain_words: bool,
}

impl Known {
    pub(crate) fn of(t: &Translated) -> Known {
        let writes = t.stores || t.replaced;
        Known {
            stores: t.stores,
            writes,
            by_address: t.stores_by_address,
            picks: writes && t.picks_views.is_some(),
            halves: !t.host.half_views.is_empty(),
            plain_words: crate::draw::takes_plain_words(t),
        }
    }
}

/// One thing a bind writes into a stage's user data, from word `at` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Word {
    /// `count` words of the root constants `slot`, from their word `from` on.
    Constants { slot: u8, count: u8, at: u16, from: u16 },
    /// Where the list of the table at `slot` lies.
    Table { slot: u8, at: u16 },
    /// The shifts of the stage's raw views, and a word of its constant views' rows.
    Shifts { at: u16 },
    Rows { at: u16, word: u16 },
    /// Entry `entry` of the program's user data, asked for as without a block.
    Other { entry: u16 },
}

const _: () = assert!(size_of::<Word>() == 8);

/// What a bind of a stage asks of its program, in one place.
pub(crate) struct Block {
    pub(crate) known: Known,
    pub(crate) words: Box<[Word]>,
}

/// The entries of `user` in their order as a bind writes them into `dwords` words; None where one
/// lies past them or past what an entry can say.
fn laid(user: &[UserData], dwords: u32) -> Option<Box<[Word]>> {
    let mut words: Vec<Word> = Vec::with_capacity(user.len());
    for (entry, u) in user.iter().enumerate() {
        if u.index >= dwords {
            return None;
        }
        let at = u16::try_from(u.index).ok()?;
        let word = match u.root {
            RootType::Constants => {
                let dword = u16::try_from(u.dword).ok()?;
                if let Some(Word::Constants { slot, count, at: first, from }) = words.last_mut()
                    && *slot == u.slot
                    && *count < u8::MAX
                    && u32::from(*first) + u32::from(*count) == u.index
                    && u32::from(*from) + u32::from(*count) == u.dword
                {
                    *count += 1;
                    continue;
                }
                Word::Constants { slot: u.slot, count: 1, at, from: dword }
            }
            RootType::Table => Word::Table { slot: u.slot, at },
            RootType::Other(USER_PROMOTED_SHIFTS) => Word::Shifts { at },
            RootType::Other(USER_PROMOTED_ROWS) => Word::Rows { at, word: u16::try_from(u.dword).ok()? },
            _ => Word::Other { entry: u16::try_from(entry).ok()? },
        };
        words.push(word);
    }
    Some(words.into())
}

/// What the stages of a pipeline say together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// One of them does ([`Known::stores`], [`Known::writes`]).
    pub(crate) stores: bool,
    pub(crate) writes: bool,
}

impl Facts {
    pub(crate) fn of(stages: &[Stage]) -> Facts {
        stages.iter().map(|s| Known::of(s.translated())).fold(Facts::default(), |all, k| Facts {
            stores: all.stores || k.stores,
            writes: all.writes || k.writes,
        })
    }
}

/// Lays out what binds ask of the stages of a pipeline that is made and changes no more.
pub(crate) fn lay(stages: &mut [Stage]) -> Facts {
    if mode() != Mode::Off {
        for stage in stages.iter_mut() {
            let dwords = stage.user_data.map_or(0, |(_, dwords)| dwords);
            let t = stage.translated();
            let words = if stage.user_data.is_some() { laid(&t.host.user_data, dwords) } else { Some(Box::default()) };
            let block = words.map(|words| Block { known: Known::of(t), words });
            LAID[usize::from(block.is_none())].fetch_add(1, Relaxed);
            stage.block = block;
        }
    }
    crate::nativedirect::lay(stages);
    crate::nativekeep::lay(stages);
    Facts::of(stages)
}

/// The block a bind of `stage` goes by now, if it goes by one.
#[inline]
pub(crate) fn block(stage: &Stage) -> Option<&Block> {
    if on() { stage.block.as_ref() } else { None }
}

/// What the stages of `p` say together, where a bind goes by it now.
#[inline]
pub(crate) fn facts(p: &HostPipeline) -> Option<Facts> {
    on().then_some(p.facts)
}

/// Stages with a block, and those that could have none.
static LAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Of `check`: stages compared, and those whose two ways differed.
static COMPARED: AtomicU64 = AtomicU64::new(0);
static OTHER: AtomicU64 = AtomicU64::new(0);

/// `check`: the program `hash` was bound by its block, which gave `by_block`, and asked, which gave
/// `asked`; `known`: the block's answers are the program's.
pub(crate) fn compared(hash: &str, by_block: &[u32], asked: &[u32], known: bool) {
    let before = COMPARED.fetch_add(1, Relaxed);
    if by_block != asked || !known {
        OTHER.fetch_add(1, Relaxed);
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 20 {
            tracing::warn!(hash, ?by_block, ?asked, known, "native binds: a block says other words than its program (the first 20 are said)");
        }
    }
    if (before + 1).is_power_of_two() && before >= 0xFFFF {
        let [laid, without] = [0, 1].map(|k| LAID[k].load(Relaxed));
        tracing::info!(compared = before + 1, other = OTHER.load(Relaxed), laid, without, "native binds: so far");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(index: u32, slot: u8, root: RootType, dword: u32) -> UserData {
        UserData { index, slot, root, dword }
    }

    #[test]
    fn constants_that_follow_one_another_are_one_entry() {
        use RootType::{Constants, Table};
        let of = |list: &[UserData]| laid(list, 32).unwrap().to_vec();
        let run = [user(0, 2, Constants, 4), user(1, 2, Constants, 5), user(2, 2, Constants, 6)];
        assert_eq!(of(&run), [Word::Constants { slot: 2, count: 3, at: 0, from: 4 }]);
        // Another parameter, a gap in the words, a gap in the constants, a table between two.
        for (second, count) in [
            (user(1, 3, Constants, 5), 2),
            (user(2, 2, Constants, 5), 2),
            (user(1, 2, Constants, 6), 2),
            (user(1, 2, Table, 0), 2),
        ] {
            assert_eq!(of(&[run[0], second]).len(), count, "{second:?}");
        }
        assert_eq!(
            of(&[run[0], user(8, 1, Table, 0), run[1]]),
            [
                Word::Constants { slot: 2, count: 1, at: 0, from: 4 },
                Word::Table { slot: 1, at: 8 },
                Word::Constants { slot: 2, count: 1, at: 1, from: 5 },
            ]
        );
    }

    #[test]
    fn a_long_run_is_cut_where_its_count_ends() {
        let many: Vec<UserData> = (0..300).map(|n| user(n, 0, RootType::Constants, n)).collect();
        assert_eq!(
            laid(&many, 300).unwrap().to_vec(),
            [Word::Constants { slot: 0, count: 255, at: 0, from: 0 }, Word::Constants { slot: 0, count: 45, at: 255, from: 255 }]
        );
    }

    #[test]
    fn what_a_bind_works_out_itself_is_asked_for_by_its_entry() {
        use cmac_shader::emit::{USER_MEMORY_BASE, USER_VIEW_BIAS};
        let list = [
            user(0, 0, RootType::Other(USER_PROMOTED_SHIFTS), 0),
            user(1, 0, RootType::Other(USER_PROMOTED_ROWS), 1),
            user(2, 4, RootType::Other(USER_VIEW_BIAS), 0),
            user(3, 0, RootType::Other(USER_MEMORY_BASE), 0),
        ];
        assert_eq!(
            laid(&list, 4).unwrap().to_vec(),
            [Word::Shifts { at: 0 }, Word::Rows { at: 1, word: 1 }, Word::Other { entry: 2 }, Word::Other { entry: 3 }]
        );
    }

    #[test]
    fn a_word_past_the_user_data_leaves_the_stage_without_a_block() {
        assert!(laid(&[user(4, 0, RootType::Table, 0)], 4).is_none());
        assert!(laid(&[user(3, 0, RootType::Table, 0)], 4).is_some());
        assert_eq!(laid(&[], 0).unwrap().len(), 0);
    }
}
