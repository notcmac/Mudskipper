//! sc-barriers-16 (`CMAC_AMD_SAVE_UNLOCKED`): the unlocked shader-catalog append writes the same
//! bytes as today's, holds no container lock over the write, and is not taken off AMD.

use super::registration_tests::TestDir;
use super::*;
use std::fs;

fn batch(tag: u8) -> Vec<Arc<Shader>> {
    vec![
        super::super::shader("compute", &[tag; 300]),
        super::super::shader("pixel", &vec![tag.wrapping_add(1); 70 * 1024]),
        super::super::shader("vertex", format!("unlocked save {tag}").as_bytes()),
    ]
}

#[test]
fn unlocked_append_writes_the_same_bytes() {
    let (a, b) = (TestDir::new(), TestDir::new());
    let (pa, pb) = (a.0.join(SHADERS_FILE), b.0.join(SHADERS_FILE));
    let first = batch(0x41);
    let second = batch(0x5a);
    let wa = append_shaders_locked(&pa, 0, &first).unwrap();
    let wb = append_shaders_unlocked(&pb, 0, &first).unwrap();
    assert_eq!(wa, wb);
    let wa = append_shaders_locked(&pa, wa, &second).unwrap();
    let wb = append_shaders_unlocked(&pb, wb, &second).unwrap();
    assert_eq!(wa, wb);
    let (ba, bb) = (fs::read(&pa).unwrap(), fs::read(&pb).unwrap());
    assert_eq!(ba, bb);
    assert_eq!(ba.len() as u64, wa);
}

#[test]
fn unlocked_append_holds_no_lock_after_the_copy() {
    let shaders = batch(0x13);
    let (bodies, _held) = owned_containers(&shaders).unwrap();
    for (s, body) in shaders.iter().zip(&bodies) {
        // Free for a pipeline worker while the file is written and synced.
        let guard = s.container.try_lock().expect("container lock free after the copy");
        assert_eq!(guard.as_deref(), Some(body.as_slice()));
    }
}

#[test]
fn off_amd_append_is_todays() {
    let (a, b) = (TestDir::new(), TestDir::new());
    let (pa, pb) = (a.0.join(SHADERS_FILE), b.0.join(SHADERS_FILE));
    let shaders = batch(0x77);
    let today = append_shaders_locked(&pa, 0, &shaders).unwrap();
    let off = crate::amd_speed::test_card(false, || append_shaders(&pb, 0, &shaders)).unwrap();
    assert_eq!(today, off);
    assert_eq!(fs::read(&pa).unwrap(), fs::read(&pb).unwrap());
    assert!(!crate::amd_speed::test_card(false, crate::amd_speed::cache_async::save_unlocked));
}
