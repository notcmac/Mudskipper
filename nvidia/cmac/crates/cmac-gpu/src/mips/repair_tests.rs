//! A handle's changes completed with no host: what a read of an in-place
//! texture's whole image repairs ([`read_levels`], [`record_pieces`]), and
//! what stays as it was.
//!
//! Re-fitted from vodka (skuza-oss/vodka, GPL-3.0-or-later) 65c272d's
//! `crates/larp-gpu/src/mips/allocation_tests.rs` (in v0.8.0 and v0.8.1; a
//! port of skuza-oss/vodka#4020 by @Htaie): its fixtures and the tests of the
//! repair. Its tests of a texture the host refused, and of an incomplete
//! change that shows nothing, are of parts cmac does not have. 2026-12-22.

use super::*;

const BASE: Name = Name { path: 3, index: 2, first: 2 };

/// An in-place handle's record of one RGBA8 slice of 64 by 64 with seven
/// levels (SW_64KB_S), holding the levels from [`BASE`]'s first on and
/// showing nothing yet.
fn texture_2d() -> Record {
    let key = [3, 0, 0, 0, 64, 0, 64, 0x70001, 28, 1, 0, 0x109, 0, 0];
    let shape = crate::texevents::handle_shape(&key, BASE.first).expect("the layout of a 64 by 64 RGBA8 texture");
    Record {
        range: Range {
            kind: Kind::InPlace,
            texinfo: 0,
            class: 0,
            desc: key,
            first: BASE.first,
            size: shape.layout().size,
            cpu_read: false,
            shifted: false,
            content: Some(Content { path: BASE.path, index: BASE.index }),
        },
        key,
        shown: None,
        shown_name: None,
        shown_whole: false,
        shown_hashes: None,
        target: BASE.first,
        changes: VecDeque::new(),
        next_change: 0,
        cpu_slices: BTreeMap::new(),
        cpu_image: None,
        loaded: None,
    }
}

/// [`texture_2d`] with two slices.
fn texture_array() -> Record {
    let mut r = texture_2d();
    r.key[7] = 0x70002;
    r.range.desc = r.key;
    let shape = crate::texevents::handle_shape(&r.key, BASE.first).expect("the layout of the array");
    assert_eq!(shape.layout().slices, 2);
    r.range.size = shape.layout().size;
    r
}

/// The levels a change of `r` to the levels from `first` on brings, as
/// [`set_levels`] opens it.
fn growth(r: &Record, first: u32) -> (u32, u32) {
    (first, r.target.max(first))
}

/// Every piece of the levels `levels` over `slices` slices.
fn pieces(levels: (u32, u32), slices: u32) -> Vec<(u32, u32)> {
    (levels.0..levels.1).flat_map(|level| (0..slices).map(move |slice| (level, slice))).collect()
}

/// A change of `r` that brings `new`, issued, with no read open and slice 0
/// of each of its levels detiled (the other slices of an array are the
/// test's to add): its texture. Not by [`open_change`], whose texture is
/// described only with a host.
fn fresh(r: &mut Record, new: (u32, u32)) -> Arc<Hosted> {
    let first = new.0;
    let shape = crate::texevents::handle_shape(&r.key, first).expect("the shape from the level");
    let hosted = Hosted::for_handle_test(&shape);
    let mut done = PieceMasks::new();
    mark_pieces(&mut done, pieces(new, 1));
    r.changes.push_back(Change {
        id: r.next_change,
        first,
        new,
        shape: Some(shape),
        hosted: Some(hosted.clone()),
        open: 0,
        issued: true,
        done,
        name: Some(Name { first, ..BASE }),
        found: false,
        found_hashes: None,
        hashes: Hashes::new(),
    });
    r.next_change += 1;
    r.target = first;
    hosted
}

/// `r` shows a whole texture of [`BASE`], the store's: that texture.
fn show_base(store: &mut Store, r: &mut Record) -> Arc<Hosted> {
    let shape = crate::texevents::handle_shape(&r.key, BASE.first).expect("the shape from the base");
    let old = Hosted::for_handle_test(&shape);
    assert!(store.enter(BASE, r.key, &old, None));
    r.shown = Some((BASE.first, shape, old.clone()));
    r.shown_name = Some(BASE);
    r.shown_whole = true;
    old
}

/// `r`'s first upload completes with a piece missing (a 2D texture's level
/// 5; an array's second slice): shown all the same, not whole, not the
/// store's. That texture.
fn show_incomplete(store: &mut Store, r: &mut Record) -> Arc<Hosted> {
    let levels = levels_of(r);
    let first = fresh(r, (BASE.first, levels));
    if r.changes[0].shape.as_ref().expect("its shape").layout().slices == 1 {
        r.changes[0].done[0] &= !(1 << 5);
    }
    let mut shows = 0;
    advance_with(store, HANDLE, r, |_, _, _, _, _, ops| {
        assert!(ops.is_empty());
        shows += 1;
    });
    assert_eq!(shows, 1);
    assert_eq!(r.shown.as_ref().expect("shown").0, BASE.first);
    assert!(!r.shown_whole && r.shown_name.is_none() && store.by_name.is_empty());
    first
}

/// The fault, as the code was before the repair (and is with
/// `CMAC_FULL_READ_REPAIR=0`): a growth's read holds the whole image, is
/// detiled for the levels the growth brings alone, and the levels it keeps
/// are copied on the card from the texture that lacks pieces of them. The
/// new texture is not whole either, and so on at every growth.
#[test]
fn without_the_repair_a_growth_copies_the_hole_on() {
    for mut r in [texture_2d(), texture_array()] {
        let mut store = Store::default();
        let levels = levels_of(&r);
        let mut old = show_incomplete(&mut store, &mut r);
        for first in [1, 0] {
            let delta = growth(&r, first);
            assert_eq!(delta, (first, first + 1));
            let next = fresh(&mut r, delta);
            let slices = r.changes[0].shape.as_ref().expect("its shape").layout().slices;
            let c = &mut r.changes[0];
            c.done.clear();
            record_pieces(c, delta, slices, pieces(delta, slices));
            assert_eq!(c.new, delta);
            let mut shows = 0;
            advance_with(&mut store, HANDLE, &mut r, |_, _, base, _, hosted, ops| {
                assert_eq!(base, first);
                assert!(Arc::ptr_eq(&hosted, &next));
                let [Op::Copy { from, into, subresources }] = &ops[..] else { panic!("one card copy of the kept levels") };
                assert!(Arc::ptr_eq(from, &old) && Arc::ptr_eq(into, &next));
                assert_eq!(subresources.len() as u32, (levels - delta.1) * slices);
                shows += 1;
            });
            assert_eq!(shows, 1);
            assert!(!r.shown_whole && r.shown_name.is_none() && store.by_name.is_empty());
            old = next;
        }
    }
}

/// vodka 65c272d's `full_read_repairs_an_incomplete_initial_texture_at_the_expected_base`:
/// the same growth with the repair. The read of the whole image is taken
/// for every level the texture holds; while a piece of them is missing the
/// change keeps its own levels; with them all, it keeps nothing, no card copy
/// is made, and the texture is whole and the store's.
#[test]
fn full_read_repairs_an_incomplete_first_texture() {
    for mut r in [texture_2d(), texture_array()] {
        let mut store = Store::default();
        let levels = levels_of(&r);
        show_incomplete(&mut store, &mut r);

        let delta = growth(&r, 1);
        assert_eq!(delta, (1, BASE.first));
        let recovery = fresh(&mut r, delta);
        let shape = r.changes[0].shape.clone().expect("its shape");
        let bytes = shape.layout().size as usize;
        assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes - 1), delta);
        let new = read_levels(&r, &r.changes[0], &shape, 0, bytes);
        assert_eq!(new, (1, levels));
        let slices = shape.layout().slices;
        let mut all = pieces(new, slices);
        let c = &mut r.changes[0];
        c.done.clear();
        // A read of the whole image is not enough: while the last piece is
        // missing, the kept levels still come from the texture shown.
        let last = all.pop().expect("a piece");
        record_pieces(c, new, slices, all);
        assert_eq!(c.new, delta);
        assert_eq!(missing_in_range(&c.done, new, slices), 1);
        record_pieces(c, new, slices, [last]);
        assert_eq!(c.new, new);
        let mut shows = 0;
        advance_with(&mut store, HANDLE, &mut r, |_, _, base, _, hosted, ops| {
            assert_eq!(base, 1);
            assert!(Arc::ptr_eq(&hosted, &recovery));
            assert!(ops.is_empty(), "no level is copied from the texture with the hole");
            shows += 1;
        });
        assert_eq!(shows, 1);
        assert!(r.shown_whole && Arc::ptr_eq(&r.shown.as_ref().expect("shown").2, &recovery));
        let name = Name { first: 1, ..BASE };
        assert_eq!(r.shown_name, Some(name));
        assert_eq!(store.by_name.len(), 1);
        assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &recovery));
        let_go(&mut store, &r);
        assert!(store.by_name.is_empty());
    }
}

/// A handle that shows a whole texture grows as before: its read, whole
/// image or not, brings the growth's own levels, and the others are copied
/// on the card.
#[test]
fn a_whole_texture_is_grown_as_before() {
    for mut r in [texture_2d(), texture_array()] {
        let mut store = Store::default();
        let levels = levels_of(&r);
        let old = show_base(&mut store, &mut r);
        let delta = growth(&r, 1);
        let next = fresh(&mut r, delta);
        let shape = r.changes[0].shape.clone().expect("its shape");
        let (bytes, slices) = (shape.layout().size as usize, shape.layout().slices);
        let new = read_levels(&r, &r.changes[0], &shape, 0, bytes);
        assert_eq!(new, delta);
        let c = &mut r.changes[0];
        c.done.clear();
        record_pieces(c, new, slices, pieces(new, slices));
        assert_eq!(c.new, delta);
        let mut shows = 0;
        advance_with(&mut store, HANDLE, &mut r, |_, _, base, _, hosted, ops| {
            assert_eq!(base, 1);
            assert!(Arc::ptr_eq(&hosted, &next));
            let [Op::Copy { from, into, subresources }] = &ops[..] else { panic!("one card copy of the kept levels") };
            assert!(Arc::ptr_eq(from, &old) && Arc::ptr_eq(into, &next));
            assert_eq!(subresources.len() as u32, (levels - BASE.first) * slices);
            shows += 1;
        });
        assert_eq!(shows, 1);
        let name = Name { first: 1, ..BASE };
        assert!(r.shown_whole && r.shown_name == Some(name));
        // The base left the store with its one user; the new texture is in.
        assert_eq!(store.by_name.len(), 1);
        assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &next));
    }
}

/// vodka's conditions (`full_read_can_bridge_a_failed_growth_only_after_every_piece_lands`,
/// its `read_levels` part): only a read from the image's start to its end,
/// of an in-place 2D texture that is not shifted, for a change that brings
/// and keeps levels and was not answered from the store, is taken for more
/// than the change brings.
#[test]
fn only_a_whole_read_of_an_unshifted_in_place_2d_texture_repairs() {
    let mut store = Store::default();
    let mut r = texture_2d();
    let levels = levels_of(&r);
    show_incomplete(&mut store, &mut r);
    let delta = growth(&r, 1);
    fresh(&mut r, delta);
    let shape = r.changes[0].shape.clone().expect("its shape");
    let bytes = shape.layout().size as usize;
    let full = (1, levels);
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), full);
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes + 4096), full);
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 1, bytes), delta);
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes - 1), delta);
    r.range.shifted = true;
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), delta);
    r.range.shifted = false;
    r.range.kind = Kind::Whole;
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), delta);
    r.range.kind = Kind::InPlace;
    r.changes[0].found = true;
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), delta);
    r.changes[0].found = false;
    // A drop brings nothing, and a change that brings every level keeps none.
    for new in [(1, 1), (1, levels)] {
        r.changes[0].new = new;
        assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), new);
    }
    r.changes[0].new = delta;
    // A whole texture shown from where this change's kept levels start: no
    // repair is needed, and none is made.
    r.shown_whole = true;
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), delta);
    // One that starts past them (a change before this one showed nothing).
    r.shown.as_mut().expect("shown").0 = BASE.first + 1;
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), full);
    r.shown.as_mut().expect("shown").0 = BASE.first;
    // A change before this one still on its way.
    let later = growth(&r, 0);
    fresh(&mut r, later);
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), delta);
    assert_eq!(read_levels(&r, &r.changes[1], &shape, 0, bytes), (0, levels));
}

/// vodka's `extra_detiled_levels_never_substitute_for_the_requested_level`,
/// its `record_pieces` part: the levels a repair adds do not stand in for a
/// level the change itself brings. With that level's piece missing the change
/// brings its own levels and keeps the others by a card copy, as before, and
/// its texture is not whole; nor is one slice of an array's levels enough.
#[test]
fn extra_detiled_levels_never_stand_in_for_a_level_the_change_brings() {
    let mut store = Store::default();
    let mut r = texture_2d();
    let levels = levels_of(&r);
    show_incomplete(&mut store, &mut r);
    let delta = growth(&r, 1);
    fresh(&mut r, delta);
    let c = &mut r.changes[0];
    c.done.clear();
    record_pieces(c, (1, levels), 1, pieces((2, levels), 1));
    assert_eq!(c.new, delta);
    let mut copies = 0;
    advance_with(&mut store, HANDLE, &mut r, |_, _, _, _, _, ops| {
        copies += ops.iter().filter(|op| matches!(op, Op::Copy { .. })).count();
    });
    assert_eq!(copies, 1);
    assert!(!r.shown_whole && store.by_name.is_empty());

    let mut r = texture_array();
    show_incomplete(&mut store, &mut r);
    let delta = growth(&r, 1);
    fresh(&mut r, delta);
    let c = &mut r.changes[0];
    c.done.clear();
    record_pieces(c, (1, levels), 2, pieces((1, levels), 1));
    assert_eq!(c.new, delta, "the array's second slice is missing");
}

/// After vodka's `queued_array_recovery_waits_for_incomplete_growth`: a
/// growth whose read of the whole image lands while the growth before it
/// still waits for a read is taken for every level, completes only after
/// that one, in order, and does not depend on it: the earlier growth ends
/// with a piece missing, and the later one's texture is whole all the same,
/// with no card copy.
#[test]
fn a_whole_read_behind_a_growth_on_its_way_does_not_depend_on_it() {
    let mut store = Store::default();
    let mut r = texture_2d();
    let levels = levels_of(&r);
    let old = show_base(&mut store, &mut r);
    let head = growth(&r, 1);
    let first = fresh(&mut r, head);
    let shape = r.changes[0].shape.clone().expect("its shape");
    let bytes = shape.layout().size as usize;
    // The head's own read, of a whole texture's handle: its own levels.
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes), head);
    r.changes[0].done.clear();
    r.changes[0].open = 1;

    let delta = growth(&r, 0);
    assert_eq!(delta, (0, 1));
    let recovery = fresh(&mut r, delta);
    let shape = r.changes[1].shape.clone().expect("its shape");
    let full = read_levels(&r, &r.changes[1], &shape, 0, bytes);
    assert_eq!(full, (0, levels));
    let next = &mut r.changes[1];
    next.done.clear();
    record_pieces(next, full, 1, pieces(full, 1));
    assert_eq!(next.new, full);
    advance_with(&mut store, HANDLE, &mut r, |_, _, _, _, _, _| panic!("a later change completed before the one on its way"));
    assert_eq!(r.changes.len(), 2);

    // The head's read fails: it ends with its level missing.
    r.changes[0].open -= 1;
    let mut shown = Vec::new();
    advance_with(&mut store, HANDLE, &mut r, |_, _, base, _, hosted, ops| {
        match base {
            1 => {
                assert!(Arc::ptr_eq(&hosted, &first));
                assert!(matches!(&ops[..], [Op::Copy { from, .. }] if Arc::ptr_eq(from, &old)));
            }
            _ => {
                assert!(Arc::ptr_eq(&hosted, &recovery));
                assert!(ops.is_empty(), "the repair copies no kept level");
            }
        }
        shown.push(base);
    });
    assert_eq!(shown, [1, 0]);
    assert!(r.changes.is_empty());
    let name = Name { first: 0, ..BASE };
    assert!(r.shown_whole && r.shown_name == Some(name));
    assert_eq!(store.by_name.len(), 1);
    assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &recovery));
}

// 2026-12-22, the audit of the order in which a piece is counted and
// written: a change counts its levels where their writes are queued, and a
// drain that could not make a host texture leaves the writes out
// (`Host::mips_send`). The drain now says so of the texture a card copy of
// kept levels was for (`Hosted::set_left_out`), and the handles take its word
// with their count ([`shown_holds_all`]). CMAC's own; vodka 0585b40 (v0.7.1)
// meets the same case by making a change's texture before the change
// completes.

/// `r` shows a whole texture of [`BASE`] and grows by one level, whose
/// texture keeps the base's levels by a card copy that a drain then leaves
/// out (the base's host texture could not be made): that texture, counted
/// whole and the store's, and its name.
fn show_left_out(store: &mut Store, r: &mut Record) -> (Arc<Hosted>, Name) {
    let old = show_base(store, r);
    let delta = growth(r, 1);
    let grown = fresh(r, delta);
    let mut copies = 0;
    advance_with(store, HANDLE, r, |_, _, _, _, hosted, ops| {
        assert!(Arc::ptr_eq(&hosted, &grown));
        assert!(matches!(&ops[..], [Op::Copy { from, into, .. }] if Arc::ptr_eq(from, &old) && Arc::ptr_eq(into, &grown)));
        copies += 1;
    });
    assert_eq!(copies, 1);
    let name = Name { first: 1, ..BASE };
    assert!(r.shown_whole && r.shown_name == Some(name) && shown_holds_all(r));
    assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &grown));
    assert!(!grown.left_out());
    grown.set_left_out();
    (grown, name)
}

/// A texture a drain left a copy out of is whole by its change's count and
/// lacks the levels the copy was to bring. The growth after it copies those
/// levels on as before (there is nothing else to take them from), and its
/// texture is then not whole and not the store's. Before, it was both, and
/// every later growth and every handle of its name took the gap for good.
#[test]
fn a_growth_from_a_texture_a_drain_left_out_is_not_whole() {
    let mut store = Store::default();
    let mut r = texture_2d();
    let levels = levels_of(&r);
    let (grown, name) = show_left_out(&mut store, &mut r);
    assert!(r.shown_whole && !shown_holds_all(&r));

    let delta = growth(&r, 0);
    assert_eq!(delta, (0, 1));
    let next = fresh(&mut r, delta);
    let mut shows = 0;
    advance_with(&mut store, HANDLE, &mut r, |_, _, base, _, hosted, ops| {
        assert_eq!(base, 0);
        assert!(Arc::ptr_eq(&hosted, &next));
        let [Op::Copy { from, into, subresources }] = &ops[..] else { panic!("one card copy of the kept levels") };
        assert!(Arc::ptr_eq(from, &grown) && Arc::ptr_eq(into, &next));
        assert_eq!(subresources.len() as u32, levels - 1);
        shows += 1;
    });
    assert_eq!(shows, 1);
    assert!(!r.shown_whole && r.shown_name.is_none(), "counted whole with levels copied from a texture that lacks them");
    // The one that lacks them left the store with its last user, and the one
    // grown from it never entered.
    assert!(!store.by_name.contains_key(&name));
    assert!(store.by_name.is_empty());
}

/// The same handle, with a read of the whole image for its next growth: the
/// read is taken for every level, as for a texture that is not whole by its
/// count (vodka 65c272d's repair, above), no level is copied from the texture
/// that lacks them, and the new texture is whole and the store's.
#[test]
fn a_whole_read_rebuilds_a_texture_a_drain_left_out() {
    let mut store = Store::default();
    let mut r = texture_2d();
    let levels = levels_of(&r);
    show_left_out(&mut store, &mut r);
    let delta = growth(&r, 0);
    let next = fresh(&mut r, delta);
    let shape = r.changes[0].shape.clone().expect("its shape");
    let bytes = shape.layout().size as usize;
    assert_eq!(read_levels(&r, &r.changes[0], &shape, 0, bytes - 1), delta);
    let full = read_levels(&r, &r.changes[0], &shape, 0, bytes);
    assert_eq!(full, (0, levels), "the kept levels are relied on, and the texture shown lacks them");
    let c = &mut r.changes[0];
    c.done.clear();
    record_pieces(c, full, 1, pieces(full, 1));
    assert_eq!(c.new, full);
    let mut shows = 0;
    advance_with(&mut store, HANDLE, &mut r, |_, _, base, _, hosted, ops| {
        assert_eq!(base, 0);
        assert!(Arc::ptr_eq(&hosted, &next));
        assert!(ops.is_empty(), "no level is copied from the texture that lacks them");
        shows += 1;
    });
    assert_eq!(shows, 1);
    let name = Name { first: 0, ..BASE };
    assert!(r.shown_whole && shown_holds_all(&r) && r.shown_name == Some(name));
    assert_eq!(store.by_name.len(), 1);
    assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &next));
}

/// The store gives a texture a drain left a copy out of to no other handle:
/// a change that asks for its name reads its levels and makes its own, as
/// for a texture the host never made. Before, every handle of the name was
/// shown the texture with the levels never written, with no read at all.
#[test]
fn the_store_does_not_give_out_a_texture_a_drain_left_out() {
    let mut store = Store::default();
    let mut r = texture_2d();
    // A whole texture is given out, and let go again.
    let base = show_base(&mut store, &mut r);
    let (found, _) = store.find(BASE, &r.key, 0).expect("the whole texture of the name");
    assert!(Arc::ptr_eq(&found, &base));
    store.release(BASE, &found);
    let_go(&mut store, &r);
    assert!(store.by_name.is_empty());

    let mut r = texture_2d();
    let (grown, name) = show_left_out(&mut store, &mut r);
    assert!(store.find(name, &r.key, 0).is_none());
    // Still its handle's, with that one user, until the handle lets it go.
    assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &grown));
    assert_eq!(store.by_name[&name].users, 1);
    let_go(&mut store, &r);
    assert!(store.by_name.is_empty() && store.kept.is_empty());
}
