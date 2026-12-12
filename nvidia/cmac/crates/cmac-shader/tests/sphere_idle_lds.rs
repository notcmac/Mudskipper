// From LarpCity (larpcity/larp, GPL-3.0-or-later) #5329 (94d17b14, Yaroslav Gontovoy): idle LDS reads guarded in the static sphere emitter (2026-12-11, round 5 upstream sync).
const IDLE_LDS_READS: &[u64] = include!("../src/emit/by_hash/idle_lds_reads.rs");

#[test]
fn static_sphere_guards_lds_reads_in_inactive_lanes() {
    assert!(IDLE_LDS_READS.contains(&0x06cf47dbd76827cd));
}
