//! `MUD_DEFAULT_SLOTS=1` (diagnostic; off unless set; release builds too):
//! the decompile plan's R0.7 (chapter 10 P7). The title makes 23 default
//! textures at boot (`FUN_145bfe430`), in a fixed order, each taking the next
//! slot of its free list; four of them are zero on purpose (the 1x1x1 3D
//! volume, the 1x1 cube, the 6-slice 2D array and the 12-face cube array,
//! slots 41, 46, 47 and 51 by the plan's inference), the "real texture
//! missing" fallbacks of the ambient volume and the environment cube array.
//! Once they are all made, each is named with its view heap slot (texture
//! +0x28, its view; view +0x18, its slot's handle), its memory and its
//! header (texture +0x38), with the title's index globals of the defaults
//! (white +0x8770140, expected 31), so that dumps, pixel traces and
//! `MUD_SLOT_CAUSES` lines name them, and the intended zeros are not read
//! as bugs. Looked for once a second; given up after ten minutes. Kept apart
//! from `super` (its file stays under the size the asset policy allows).

/// `MUD_DEFAULT_SLOTS`, read once.
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_DEFAULT_SLOTS"))
}

/// The defaults in the order the title makes them: the image offset of the
/// global that holds each texture, and what it is.
const DEFAULTS: [(usize, &str); 23] = [
    (0x9f3_61d0, "white (FFFFFFFF)"),
    (0x90c_7260, "white, alpha 0 (00FFFFFF)"),
    (0xa95_8670, "black, alpha 1 (FF000000)"),
    (0x90a_2e70, "RGBA8_UINT (FF000000)"),
    (0xa92_da38, "zero (00000000)"),
    (0x877_03c8, "gray (FF808080)"),
    (0x876_a850, "R32_FLOAT 0.0"),
    (0x8fc_fa08, "R32_FLOAT 1.0"),
    (0x9dd_6f30, "3D white"),
    (0x8fc_fc38, "3D black"),
    (
        0x840_6210,
        "3D ZERO (intended: the ambient volume's fallback)",
    ),
    (0xa95_8678, "flat normal (FFFF8080)"),
    (0x8fc_fc40, "R32_FLOAT FFFFFFFF (NaN bits)"),
    (0x75e_ac68, "1x1 render target"),
    (0x75e_ac70, "1x1 D32_S8 depth"),
    (0x861_8328, "cube ZERO (intended: the scattering pass's)"),
    (0x8f0_2a70, "2D array of 6 ZERO (intended)"),
    (0x876_9d40, "cube white"),
    (0x75e_ac58, "2D array of 6 white"),
    (0x75e_ac60, "cube array of 12 faces white"),
    (
        0x855_a518,
        "cube array of 12 faces ZERO (intended: the environment cube array's fallback)",
    ),
    (0x877_03a8, "2D array of 2 flat normal"),
    (0x75e_ac78, "256x1 RGBA8_SRGB palette"),
];

/// The title's index globals of the defaults (u32 heap indices).
const INDICES: [(usize, &str); 6] = [
    (0x877_0140, "white"),
    (0x8d7_ab78, "white, alpha 0"),
    (0x876_e0f0, "black"),
    (0x842_0ab0, "zero"),
    (0x8d7_aa58, "2D array of 6 zero"),
    (0x877_0144, "flat normal"),
];

/// The slot the plan infers for default `order` (1 to 23): 30 + order.
const fn inferred_slot(order: usize) -> u32 {
    30 + order as u32
}

/// The defaults found, by slot: what each is.
static NAMES: std::sync::OnceLock<std::collections::HashMap<u32, &'static str>> =
    std::sync::OnceLock::new();

/// What the title's default texture in view heap slot `slot` is, once found
/// (`MUD_DEFAULT_SLOTS`).
pub(crate) fn name(slot: u32) -> Option<&'static str> {
    NAMES.get()?.get(&slot).copied()
}

/// `n` little-endian bytes of title memory at `at`, if there.
fn read_le(at: u64, n: usize) -> Option<u64> {
    let mut bytes = [0u8; 8];
    (at != 0 && n <= 8 && crate::host::read_there(at as *const u8, &mut bytes[..n]) == n)
        .then(|| u64::from_le_bytes(bytes))
}

/// Once a frame: at most once a second until the defaults are found.
pub(crate) fn tick() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    static LOOKS: AtomicU64 = AtomicU64::new(0);
    if !on() || NAMES.get().is_some() {
        return;
    }
    let now = crate::host::now_ms();
    if now.saturating_sub(LAST.load(Relaxed)) < 1_000 {
        return;
    }
    LAST.store(now, Relaxed);
    let looks = LOOKS.fetch_add(1, Relaxed) + 1;
    if looks > 600 {
        if looks == 601 {
            tracing::warn!(
                "the title's default textures were not found in ten minutes: not looked for any more (MUD_DEFAULT_SLOTS)"
            );
        }
        return;
    }
    let Some(base) = crate::titlecalls::image_base().map(|b| b as u64) else {
        return;
    };
    // (The first and the last made: all are there once both are.)
    if read_le(base + DEFAULTS[0].0 as u64, 8).unwrap_or(0) == 0
        || read_le(base + DEFAULTS[22].0 as u64, 8).unwrap_or(0) == 0
    {
        return;
    }
    let found = crate::descriptor::with_view_heap_of(|title, _| {
        let mut names = std::collections::HashMap::new();
        let mut as_inferred = 0;
        for (k, &(offset, what)) in DEFAULTS.iter().enumerate() {
            let order = k + 1;
            let texture = read_le(base + offset as u64, 8).filter(|&t| t != 0);
            let view = texture
                .and_then(|t| read_le(t + 0x28, 8))
                .filter(|&v| v != 0);
            let handle = view.and_then(|v| read_le(v + 0x18, 8)).filter(|&h| h != 0);
            let slot = handle.and_then(|h| title.index(h));
            let memory = texture.and_then(|t| read_le(t + 0x18, 8));
            // The header: width, height, depth or slices, type, format, mips.
            let header = texture.map(|t| {
                let word = |at: u64, n: usize| read_le(t + 0x38 + at, n).unwrap_or(0);
                format!(
                    "{}x{}x{} type {} format {} mips {}",
                    word(0, 2),
                    word(2, 2),
                    word(4, 2),
                    word(6, 1),
                    word(7, 1),
                    word(0xa, 1)
                )
            });
            if let Some(slot) = slot {
                names.insert(slot, what);
                as_inferred += usize::from(slot == inferred_slot(order));
            }
            tracing::info!(
                order,
                slot = ?slot,
                inferred_slot = inferred_slot(order),
                what,
                texture = ?texture.map(|t| format!("{t:#x}")),
                memory = ?memory.map(|m| format!("{m:#x}")),
                header = ?header,
                "the title's default texture (MUD_DEFAULT_SLOTS)"
            );
        }
        let indices: Vec<String> = INDICES
            .iter()
            .map(|&(offset, what)| format!("{what} {:?}", read_le(base + offset as u64, 4)))
            .collect();
        tracing::info!(
            found = names.len(),
            at_the_inferred_slot = as_inferred,
            index_globals = indices.join(", ").as_str(),
            "the title's 23 default textures and their view heap slots: slot 30 + order where the plan inferred it (MUD_DEFAULT_SLOTS)"
        );
        names
    });
    if let Some(names) = found.filter(|n| !n.is_empty()) {
        let _ = NAMES.set(names);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_intended_zeros_lie_at_the_slots_measured() {
        // Slots 41, 46, 47 and 51 were measured zero (2026-12-11).
        for (order, slot) in [(11, 41), (16, 46), (17, 47), (21, 51)] {
            assert_eq!(inferred_slot(order), slot);
            assert!(DEFAULTS[order - 1].1.contains("ZERO"), "{order}");
        }
        assert_eq!(DEFAULTS.iter().filter(|d| d.1.contains("ZERO")).count(), 4);
    }
}
