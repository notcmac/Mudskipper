//! What a page of the launcher tells its side bar and its bottom bar: how many
//! of its items want attention (2026-12-10, the launcher rework: the numbers
//! beside PC Checks and Runtimes, and the readiness checks along the bottom).

/// A page's items in short, as its last look found them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Summary {
    /// False until the first look is done: the bar shows "checking" till then.
    pub(super) known: bool,
    /// Items that stop a run or will very likely break it (shown red).
    pub(super) problems: u32,
    /// Items worth fixing that do not stop a run (shown amber).
    pub(super) recommended: u32,
}

impl Summary {
    /// The number shown beside the page's name: everything worth a look.
    pub(super) fn attention(self) -> u32 {
        self.problems + self.recommended
    }
}
