//! The title's texture level mover, told of before it moves
//! (`MUD_LEVEL_MOVE_KEEP`; off unless `1`, 2026-12-11).
//!
//! At its end of frame the title retires the job lists whose DirectStorage
//! batch it found done (image +0x121f20). Each entry of a list whose texture
//! keeps some levels goes to the level mover (+0x43c4bf0, `FUN_1443c4bf0`,
//! "ApplyMove" in the decompile plan's chapter 10): it points the texture
//! (+0x18) at its new memory, which the batch filled, and writes the
//! texture's slot again for it (`FUN_14555eb70`, through the device's
//! +0x230). On the console the old level stays visible until then and the
//! new one shows from that write on. Here the new memory's host copy is
//! made and uploaded only after that write, and the slot showed the stand-in
//! (or a null view) meanwhile.
//!
//! With the switch the mover's entry is hooked (its first 8 bytes, whole
//! instructions, compared with a longer window first): before it runs, the
//! routine the runtime gave is called with its two arguments, the job
//! (`*(u16*)(job + 6)`: the texture's stream index) and the list entry
//! (`entry[0]`: the levels before and after, `entry[1]`: the new memory),
//! and tells the GPU side, which keeps the slot on the old level's copy
//! until the new one is on the card (`mudskipper_gpu`'s `level_move`).
//! Another build of the title, and nothing is hooked, and it says so.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::frame_rate::Patched;
use crate::resolution::Site;

/// The mover's first instructions (the title's executable 1.0.2.1):
/// `push rsi; push rdi; push rbp; push rbx; movzx eax, word [rcx+6]` (the
/// stream index), `mov r10, [rip+d]` (the stream table, +0x9c3e108),
/// `shl eax, 4; mov r8, [r10+rax]; test r8, r8; je`.
pub const MOVER: Site = Site {
    at: 0x43c_4bf0,
    what: "the texture level mover's entry (+0x43c4bf0)",
    bytes: &[
        0x56, 0x57, 0x55, 0x53, 0x0f, 0xb7, 0x41, 0x06, 0x4c, 0x8b, 0x15, 0x09, 0x95, 0x87, 0x05, 0xc1, 0xe0, 0x04, 0x4d, 0x8b,
        0x04, 0x02, 0x4d, 0x85, 0xc0, 0x0f, 0x84, 0x30, 0x01, 0x00, 0x00,
    ],
};

/// The bytes the hook moves into its thunk: the four pushes and the
/// `movzx` (the next instruction addresses the table relative to itself).
pub const PROLOGUE: usize = 8;

/// The stream table the mover reads (image offset): 16 bytes a streamed
/// texture, the texture at +0.
pub const STREAM_TABLE: usize = 0x9c3_e108;

/// The routine the runtime gave: `extern "system" fn(job, entry)`.
static ROUTINE: AtomicUsize = AtomicUsize::new(0);

/// The hook's routine, on the title's thread at the mover's entry.
unsafe extern "C" fn entered(regs: *mut crate::callhook::Regs) {
    let routine = ROUTINE.load(Relaxed);
    if routine == 0 {
        return;
    }
    // SAFETY: the thunk's saved registers: the mover's two arguments.
    let (job, entry) = unsafe { ((*regs).rcx, (*regs).rdx) };
    // SAFETY: `apply_asked`'s caller gave a routine of this signature that
    // lives as long as the image and does not unwind.
    let routine: extern "system" fn(u64, u64) = unsafe { std::mem::transmute(routine) };
    routine(job, entry);
}

/// Hooks the mover's entry if `MUD_LEVEL_MOVE_KEEP` is `1` (or `MUD_AB`
/// names it, for an A/B: the GPU side keeps nothing in its off phase), with
/// `routine` called first.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet; `routine` is an `extern "system" fn(u64, u64)` that lives as
/// long as the image and does not unwind.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize, routine: usize) {
    let ab = std::env::var("MUD_AB").is_ok_and(|v| v.split(',').any(|s| s.trim() == "MUD_LEVEL_MOVE_KEEP"));
    // (`2`: the moves' uploads sent ahead too, the GPU side's `level_pre`.)
    let asked = crate::cube_gate::asked("MUD_LEVEL_MOVE_KEEP")
        || std::env::var("MUD_LEVEL_MOVE_KEEP").is_ok_and(|v| v.trim() == "2");
    if !asked && !ab {
        return;
    }
    ROUTINE.store(routine, Relaxed);
    // SAFETY: the caller's promise.
    let mut done = unsafe { crate::resolution::matches(base, size, &MOVER) };
    if done == Patched::Done {
        // SAFETY: compared just now; nothing runs the image yet, and no code
        // jumps into its first instructions (the function's entry).
        if let Err(e) = unsafe { crate::callhook::hook_entry(base + MOVER.at, &MOVER.bytes[..PROLOGUE], entered) } {
            tracing::warn!(%e, "level mover: hook not made (MUD_LEVEL_MOVE_KEEP)");
            done = Patched::Failed("hook not made");
        }
    }
    match done {
        Patched::Done => tracing::info!("level mover: hooked at title+0x43c4bf0; moves are told before the slot is written (MUD_LEVEL_MOVE_KEEP)"),
        Patched::Differs => {
            // SAFETY: inside the mapped image (`matches` checked the extent).
            let found = unsafe { std::slice::from_raw_parts((base + MOVER.at) as *const u8, MOVER.bytes.len()) };
            let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
            if pager_jump(found) {
                tracing::info!(
                    found = hex(&found[..5]).as_str(),
                    "level mover: its entry is a jump of ours already (MUD_PAGER's replacement of it, which tells the moves itself); not hooked here (MUD_LEVEL_MOVE_KEEP)"
                );
            } else {
                tracing::warn!(
                    found = hex(found).as_str(),
                    expected = hex(MOVER.bytes).as_str(),
                    "level mover: not hooked, the title's bytes there are not the ones expected (another build, or another patch there?) (MUD_LEVEL_MOVE_KEEP)"
                );
            }
        }
        Patched::Failed(why) => tracing::warn!(why, "level mover: not hooked (MUD_LEVEL_MOVE_KEEP)"),
    }
    println!("level mover (MUD_LEVEL_MOVE_KEEP): hooked at title+0x43c4bf0: {done:?}");
}

/// Whether the mover's entry, `found`, is a `jmp rel32` with the title's own
/// bytes after its five (`MUD_PAGER`'s replacement, `crate::replace`, which
/// writes only the jump). Pure.
fn pager_jump(found: &[u8]) -> bool {
    found.first() == Some(&0xe9) && found.len() == MOVER.bytes.len() && found[PROLOGUE..] == MOVER.bytes[PROLOGUE..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_names_the_stream_table_and_the_prologue_is_whole() {
        // `mov r10, [rip+d]` follows the prologue: its displacement counts
        // from its own end.
        let mov = PROLOGUE;
        assert_eq!(&MOVER.bytes[mov..mov + 3], &[0x4c, 0x8b, 0x15]);
        let d = i32::from_le_bytes(MOVER.bytes[mov + 3..mov + 7].try_into().unwrap());
        assert_eq!((MOVER.at as i64 + (mov + 7) as i64 + i64::from(d)) as usize, STREAM_TABLE);
        // Four pushes and `movzx eax, word [rcx+6]`: nothing relative to
        // where it lies, and room for the jump.
        assert_eq!(&MOVER.bytes[..PROLOGUE], &[0x56, 0x57, 0x55, 0x53, 0x0f, 0xb7, 0x41, 0x06]);
        const { assert!(PROLOGUE >= 5) };
    }

    #[test]
    fn the_pagers_replacement_is_told_from_another_patch() {
        // `crate::replace` over the 8-byte entry: the jump, then 0xCC.
        let mut found = MOVER.bytes.to_vec();
        found[..PROLOGUE].copy_from_slice(&[0xe9, 0x10, 0x20, 0x30, 0x40, 0xcc, 0xcc, 0xcc]);
        assert!(pager_jump(&found));
        // Anything else changed past the entry: not that.
        found[PROLOGUE + 3] ^= 1;
        assert!(!pager_jump(&found));
        assert!(!pager_jump(MOVER.bytes));
    }
}
