//! Tests of the ray-query lifting (`super::lift`, `super::sites`, the
//! `rayquery` part of the lowering): the table, the new DXIL ray-query ops
//! and the ray-tracing structure binding, and that an ordinary translation
//! never meets any of it.

use super::bitcode::{Attr, Term};
use super::lift::{RTAS_VIEWS, SLOT_RTAS, USER_RT_STRUCTURE, hashes, listed, translate_lifted};
use super::shader::{Shader, flags};
use super::sites;

/// The table is larp's: 7 programs, 31 sites, each program once, every
/// structure view within the host's slots.
#[test]
fn the_table_holds_the_seven_programs() {
    let all = hashes();
    assert_eq!(all.len(), 7);
    let mut unique = all.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 7, "a program listed twice");
    assert!(all.iter().all(|&h| listed(h)));
    assert!(!listed(0) && !listed(u64::MAX));
    assert_eq!(sites::sites_listed(), 31);
    for n in 0..sites::sites_listed() as u32 {
        let k = sites::view_slot(n).expect("a site's view");
        assert!(k < u32::from(RTAS_VIEWS), "site {n}: view slot {k}");
    }
}

/// The host's codes and slots: those `mudskipper-gpu`'s `rt::contract` and
/// `rt::replace` give the replacements' structures.
#[test]
fn the_host_codes_are_mudskippers() {
    assert_eq!(USER_RT_STRUCTURE, 0x110);
    assert_eq!(SLOT_RTAS, 248);
    assert_eq!(RTAS_VIEWS, 4);
    // (below every other user-data code of the translator's)
    for code in [
        super::USER_MEMORY_BASE,
        super::USER_VIEW_ADDRESS,
        super::USER_VIEW_ADDRESS + 1,
        super::USER_VIEW_BIAS,
        super::USER_ROOT_ADDRESS,
        super::USER_DISPATCH_THREADS_X,
        super::USER_MESH_SPLIT,
    ] {
        assert!(!(USER_RT_STRUCTURE..USER_RT_STRUCTURE + u32::from(RTAS_VIEWS)).contains(&code));
    }
    assert!(!(SLOT_RTAS..SLOT_RTAS + RTAS_VIEWS).contains(&super::SLOT_STRIDES));
    assert!(!(SLOT_RTAS..SLOT_RTAS + RTAS_VIEWS).contains(&super::SLOT_MEMORY));
    assert!(!(SLOT_RTAS..SLOT_RTAS + RTAS_VIEWS).contains(&super::SLOT_FAULTS));
}

/// A program not in the table is never lifted, whatever its bytes.
#[test]
fn a_program_not_listed_is_refused() {
    assert_eq!(translate_lifted(b"not a container", 0).unwrap_err(), "not in the table");
    assert_eq!(translate_lifted(&[], 0x1234_5678_9abc_def0).unwrap_err(), "not in the table");
    // A listed hash with bytes that are no container: refused, not lifted.
    let listed = hashes()[0];
    assert!(translate_lifted(b"not a container", listed).is_err());
}

/// A shader without a ray-tracing structure has no trace of one: no
/// structure list, no tier 1.1 flag; the same shader's container is the same
/// bytes made twice.
#[test]
fn a_shader_without_structures_is_as_before() {
    let made = || {
        let mut s = Shader::new(false);
        s.threads = Some([32, 1, 1]);
        let h = s.root_uav_handle(0);
        let (zero, one) = (s.m.i32(0), s.m.i32(1));
        let iu = s.m.undef(s.t.i32);
        let (mask, align) = (s.m.i8(1), s.m.i32(4));
        let b = s.entry;
        s.op(b, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140, &[h, zero, iu, one, iu, iu, iu, mask, align]);
        s.m.terminate(b, Term::Ret);
        assert!(s.rtas.is_empty());
        assert_eq!(s.flags & flags::RAYTRACING_TIER_1_1, 0);
        s.finish()
    };
    assert_eq!(made(), made());
}

/// The new ops and the structure binding, as the lowering of a lifted site
/// without a candidate body makes them: a structure at `t248 space1`, a
/// query traced with a ray, stepped until done, its committed status, t and
/// fields, and a commit; stored to a root UAV. `dxil.dll`'s validator (where
/// it is found) accepts the container.
#[test]
fn ray_query_ops_make_a_valid_shader() {
    let mut s = Shader::new(false);
    s.threads = Some([32, 1, 1]);
    let (i1, i32t, f32t, void) = (s.t.i1, s.t.i32, s.t.f32, s.t.void);
    let rtas = s.rtas_handle(SLOT_RTAS);
    assert_eq!(s.rtas_handle(SLOT_RTAS), rtas, "one handle per structure");
    let out = s.root_uav_handle(0);
    let entry = s.entry;
    let (walk, step, done) = (s.m.new_block(), s.m.new_block(), s.m.new_block());
    let flags = s.m.i32(0x5);
    let rq = s.op(entry, "allocateRayQuery", Attr::NoUnwind, i32t, 178, &[flags]);
    let mask = s.m.i32(0xFF);
    let (zero, one) = (s.m.f32(0), s.m.f32(1.0f32.to_bits()));
    let far = s.m.f32(1000.0f32.to_bits());
    let args = vec![rq, rtas, flags, mask, zero, zero, zero, zero, zero, zero, one, far];
    s.op(entry, "rayQuery_TraceRayInline", Attr::NoUnwind, void, 179, &args);
    s.m.terminate(entry, Term::Br(walk));
    let more = s.op(walk, "rayQuery_Proceed.i1", Attr::NoUnwind, i1, 180, &[rq]);
    s.m.terminate(walk, Term::CondBr(more, step, done));
    // A candidate: its t, front face and barycentrics read, then committed.
    s.op(step, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 199, &[rq]);
    s.op(step, "rayQuery_StateScalar.i1", Attr::ReadOnly, i1, 191, &[rq]);
    let c0 = s.m.i8(0);
    s.op(step, "rayQuery_StateVector.f32", Attr::ReadOnly, f32t, 193, &[rq, c0]);
    s.op(step, "rayQuery_CommitNonOpaqueTriangleHit", Attr::NoUnwind, void, 182, &[rq]);
    s.m.terminate(step, Term::Br(walk));
    let status = s.op(done, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, 184, &[rq]);
    let t = s.op(done, "rayQuery_StateScalar.f32", Attr::ReadOnly, f32t, 200, &[rq]);
    let mut values = vec![status];
    for op in [207, 208, 209, 210, 215] {
        values.push(s.op(done, "rayQuery_StateScalar.i32", Attr::ReadOnly, i32t, op, &[rq]));
    }
    let t_bits = s.m.cast(done, super::bitcode::Cast::Bitcast, t, i32t);
    values.push(t_bits);
    let iu = s.m.undef(i32t);
    let (m1, align) = (s.m.i8(1), s.m.i32(4));
    for (k, v) in values.into_iter().enumerate() {
        let at = s.m.i32(4 * k as u32);
        s.op(done, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &[out, at, iu, v, iu, iu, iu, m1, align]);
    }
    s.m.terminate(done, Term::Ret);
    assert_eq!(s.rtas.iter().map(|r| r.0).collect::<Vec<_>>(), vec![SLOT_RTAS]);
    assert!(s.root_srvs.is_empty(), "a structure is not a root SRV of the translation's");
    assert_ne!(s.flags & flags::RAYTRACING_TIER_1_1, 0);
    let mut dxil = s.finish();
    #[cfg(windows)]
    if let Ok(mut v) = super::validator::Validator::load(super::validator::Validator::default_path().as_deref()) {
        v.validate(&mut dxil).expect("the validator accepts the ray queries");
    } else {
        eprintln!("skipped the validator: no dxil.dll");
    }
    let _ = &mut dxil;
}
