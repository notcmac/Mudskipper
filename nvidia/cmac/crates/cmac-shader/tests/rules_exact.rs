//! 2026-12-23 (plan §6c, "Tests"). Every rewrite rule of the search keeps a program's bits: each
//! rule is run in the rules' laboratory (`cmac_shader::emit::rewrite_lab`) on hand-made integer
//! programs that hold its pattern, and the rewritten program is held to the original's outputs
//! for every pair of edge values (0, 1, -1, the signed extremes, powers of two, NaN, infinity and
//! denormal bit patterns passed through as integers) and thousands of random inputs. Each rule
//! also has shapes where its proof fails and it must not fire.

use cmac_shader::emit::rewrite_lab::{EDGES, Expr, LabRun, Pred, run, run_chain};
use cmac_shader::emit::{RewriteChain, RewriteRefusal, RewriteRule as Rule, translate_amd_rewritten};

/// Edge values for every input pair (the third input, if any, through a short list), then
/// random inputs.
fn inputs(n: usize) -> Vec<Vec<u32>> {
    let mut out = Vec::new();
    let third = [0u32, 1, 0xffff_ffff, 0x8000_0000, 0x1234];
    for &a in &EDGES {
        for &b in &EDGES {
            if n == 3 {
                for &c in &third {
                    out.push(vec![a, b, c]);
                }
            } else {
                out.push(vec![a, b, 0]);
            }
        }
    }
    let mut s = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s as u32
    };
    for _ in 0..4000 {
        out.push(vec![next(), next(), next()]);
    }
    out
}

fn check(run: &LabRun, inputs: &[Vec<u32>], what: &str) {
    if let Some((i, a, b)) = run.first_difference(inputs) {
        panic!("{what}: inputs {i:?} gave {a:?}, rewritten {b:?}\n{}", run.listing);
    }
}

/// `rule` fires on `outputs` and keeps every output.
fn exact(rule: Rule, outputs: &[Expr]) -> LabRun {
    let ins = inputs(3);
    let r = run(rule, outputs, &ins);
    assert!(r.sites() > 0, "{}: no site in\n{}", rule.name(), r.listing);
    check(&r, &ins, rule.name());
    r
}

/// `rule` finds no site in `outputs` (and keeps them).
fn untouched(rule: Rule, outputs: &[Expr]) {
    let ins = inputs(2);
    let r = run(rule, outputs, &ins);
    assert_eq!(r.sites(), 0, "{}: fired where its proof fails\n{}", rule.name(), r.listing);
    check(&r, &ins, rule.name());
}

fn x() -> Expr {
    Expr::input(0)
}
fn y() -> Expr {
    Expr::input(1)
}
fn z() -> Expr {
    Expr::input(2)
}
fn k(v: u32) -> Expr {
    Expr::k(v)
}

#[test]
fn shift_pair() {
    let r = exact(
        Rule::ShiftPair,
        &[x().shl(k(3)).shl(k(4)), y().lshr(k(5)).lshr(k(7)), x().ashr(k(20)).ashr(k(20)), y().ashr(k(1)).ashr(k(30))],
    );
    assert_eq!(r.sites(), 4);
    untouched(Rule::ShiftPair, &[x().shl(k(20)).shl(k(12)), x().lshr(k(16)).lshr(k(16)), x().shl(k(3)).lshr(k(4))]);
}

#[test]
fn shift_mask() {
    exact(Rule::ShiftMask, &[x().shl(k(8)).lshr(k(8)), y().lshr(k(3)).shl(k(3)), x().shl(k(31)).lshr(k(31))]);
    untouched(Rule::ShiftMask, &[x().shl(k(8)).lshr(k(7)), x().shl(k(8)).ashr(k(8))]);
}

#[test]
fn mask_merge() {
    let r = exact(
        Rule::MaskMerge,
        &[x().and(k(0xff0)).and(k(0x0ff)), y().or(k(1)).or(k(0x80)), x().xor(k(5)).xor(k(3)), k(0xf0f0).and(y().and(k(0xff00)))],
    );
    assert_eq!(r.sites(), 4);
    untouched(Rule::MaskMerge, &[x().and(k(0xff)).or(k(0x100)), x().and(y()).and(k(3))]);
}

#[test]
fn mask_elide() {
    let r = exact(
        Rule::MaskElide,
        &[x().and(k(0xff)).add(k(0)).and(k(0x3ff)), y().lshr(k(24)).and(k(0xff)), x().lshr(k(28)).and(k(0xf))],
    );
    assert_eq!(r.sites(), 3);
    assert!(r.cost_after.alu < r.cost_before.alu);
    untouched(Rule::MaskElide, &[x().and(k(0x1ff)).xor(k(1)).and(k(0xff)), y().lshr(k(23)).and(k(0xff)), x().and(k(0xfffe))]);
}

#[test]
fn add_chain() {
    let r = exact(
        Rule::AddChain,
        &[x().add(k(5)).add(k(7)), y().sub(k(5)).add(k(5)), x().add(k(3)).sub(k(10)), k(5).add(y()).sub(k(1)), x().sub(k(0x8000_0000)).sub(k(0x8000_0000))],
    );
    assert_eq!(r.sites(), 5);
    untouched(Rule::AddChain, &[k(5).sub(x()).add(k(1)), x().add(y()).add(k(1))]);
}

#[test]
fn mul_chain() {
    let r = exact(Rule::MulChain, &[x().mul(k(3)).mul(k(5)), y().shl(k(2)).mul(k(7)), x().mul(k(6)).shl(k(3)), k(0x10001).mul(y().mul(k(0xffff)))]);
    assert_eq!(r.sites(), 4);
    untouched(Rule::MulChain, &[x().shl(k(2)).shl(k(3)), x().mul(y()).mul(k(3))]);
}

#[test]
fn cmp_offset() {
    let c1 = x().add(k(5)).cmp(Pred::Eq, k(9));
    let c2 = y().sub(k(7)).cmp(Pred::Ne, k(0));
    let c3 = k(0x0f).cmp(Pred::Eq, x().xor(k(0xff)));
    let c4 = y().add(k(0xffff_ffff)).cmp(Pred::Eq, k(0xffff_fffe));
    let r = exact(Rule::CmpOffset, &[c1.clone(), c2, c3, Expr::select(c1, y(), z()), c4]);
    assert_eq!(r.sites(), 4);
    untouched(Rule::CmpOffset, &[x().add(k(5)).cmp(Pred::Ult, k(9)), x().add(y()).cmp(Pred::Eq, k(1))]);
}

/// `UMin(select(off + s <u t, off, off + s), C)`, the lowering's clamped raw access.
fn clamped(off: Expr, shift: Expr, test_against_off: bool, c: Expr) -> Expr {
    let sum = off.clone().add(shift.clone());
    let t = if test_against_off { off.clone() } else { shift };
    Expr::select(sum.clone().cmp(Pred::Ult, t), off, sum).umin(c)
}

#[test]
fn addr_wrap_as_umin() {
    let shift = y().and(k(0x7fff_0000));
    let r = exact(
        Rule::AddrWrapAsUmin,
        &[
            clamped(x(), shift.clone(), false, k(0x8000)),
            clamped(z(), shift.clone(), true, k(0x0000_fffc)),
            clamped(x(), y().and(k(0xfff0)), false, z().and(k(0xffff))),
            k(0x8000_ffff).umin(clamped(z(), shift.clone(), false, k(0x8000_ffff))),
        ],
    );
    assert_eq!(r.sites(), 4);
    assert!(r.cost_after.alu < r.cost_before.alu, "{:?} -> {:?}", r.cost_before, r.cost_after);
    untouched(
        Rule::AddrWrapAsUmin,
        &[
            // `max C + max s` passes 2^32 - 1.
            clamped(x(), shift.clone(), false, k(0x8001_0000)),
            clamped(x(), y(), false, k(0x10)),
            // Not the wrap test.
            Expr::select(x().add(shift.clone()).cmp(Pred::Ule, shift.clone()), x(), x().add(shift.clone())).umin(k(0x10)),
        ],
    );
}

#[test]
fn lds_index_split() {
    let a = x().and(k(0xfff));
    let r = exact(
        Rule::LdsIndexSplit,
        &[a.clone().add(k(16)).lshr(k(2)), a.clone().add(k(20)).lshr(k(2)), y().and(k(0xffff)).add(k(0x40)).lshr(k(4))],
    );
    assert_eq!(r.sites(), 3);
    untouched(
        Rule::LdsIndexSplit,
        &[
            // `a + c` may wrap.
            x().add(k(16)).lshr(k(2)),
            y().and(k(0x7fff_ffff)).add(k(0x8000_0004)).lshr(k(2)),
            // `c`'s low bits are not zero.
            x().and(k(0xffff)).add(k(18)).lshr(k(2)),
        ],
    );
}

/// 2026-12-25 (the cut plan's PO-K7, rule set 2): a counted loop's counter is bounded (e622's
/// histogram loop: `i` from 0 by 64, out at 256, the group-memory index `((i << 2) + c) >> 2`),
/// and `x << s` is its own base; a loop whose bound does not hold leaves the sites alone.
#[test]
fn lds_index_split_counted_loop() {
    let a = || Expr::Counter.shl(k(2));
    let body = a()
        .add(k(16))
        .lshr(k(2))
        .xor(a().add(k(20)).lshr(k(2)).mul(x()))
        .add(a().add(k(1024)).lshr(k(2)))
        .add(Expr::Counter.add(k(64)).lshr(k(6)).mul(y()));
    let r = exact(Rule::LdsIndexSplit, &[Expr::counted(0, 64, 256, body.clone()), Expr::counted(8, 8, 64, body)]);
    assert_eq!(r.sites(), 8, "{}", r.listing);
    // e622's histogram loop as it is (no latch block, 16 a pass, out at 256) and its index pairs
    // `((i << 2) + c) + 4`: add-chain first makes each pair's second index `(i << 2) + (c + 4)`.
    let pairs = |c: u32| {
        let p = a().add(k(c));
        p.clone().lshr(k(2)).add(p.add(k(4)).lshr(k(2)).mul(x()))
    };
    let e622 = Expr::counted_tight(0, 16, 256, pairs(7168).xor(pairs(6152)).add(pairs(5120)));
    let ins = inputs(3);
    let chain = RewriteChain::new(&[Rule::AddChain, Rule::LdsIndexSplit]).unwrap();
    let r = run_chain(chain, std::slice::from_ref(&e622), &ins);
    assert_eq!(r.outcome.sites_of(Rule::LdsIndexSplit), 6, "{}", r.listing);
    check(&r, &ins, "add-chain, lds-index-split");
    let r = exact(Rule::LdsIndexSplit, &[e622]);
    assert_eq!(r.sites(), 3, "without add-chain only the pairs' first indices: {}", r.listing);
    let b = || Expr::Counter.shl(k(4));
    untouched(
        Rule::LdsIndexSplit,
        &[
            // The counter's bound shifted left by 4 passes 2^32: `known_u32_max`'s bound only.
            Expr::counted(0, 0x1000_0000, 0x4000_0000, b().add(k(16)).lshr(k(4)).xor(x())),
            // `c`'s low bits are not zero.
            Expr::counted(0, 64, 256, a().add(k(18)).lshr(k(2)).xor(x())),
        ],
    );
}

#[test]
fn sel_same_cond() {
    let c = x().cmp(Pred::Ult, y());
    let r = exact(
        Rule::SelSameCond,
        &[Expr::select(c.clone(), Expr::select(c.clone(), x(), k(7)), y()), Expr::select(c.clone(), k(3), Expr::select(c.clone(), x(), z()))],
    );
    assert_eq!(r.sites(), 2);
    let d = x().cmp(Pred::Slt, z());
    untouched(Rule::SelSameCond, &[Expr::select(c, Expr::select(d, x(), k(7)), y())]);
}

#[test]
fn sel_trees() {
    let c1 = x().cmp(Pred::Ult, y());
    let c2 = z().cmp(Pred::Eq, k(0));
    exact(Rule::SelTrees, &[Expr::select(c1.clone(), Expr::select(c2.clone(), x(), y()), y())]);
    exact(Rule::SelTrees, &[Expr::select(c1, x(), Expr::select(c2, x(), z()))]);
}

#[test]
fn flatten_arms() {
    let r = exact(Rule::FlattenArms, &[Expr::branch(x().cmp(Pred::Slt, k(0)), x().add(k(1)), x().xor(k(3)))]);
    assert_eq!((r.cost_before.branches, r.cost_after.branches), (1, 0));
    assert!(RewriteChain::new(&[Rule::FlattenArms]).unwrap().needs_guarded_compile());
    // Not a heap index's test: the pass leaves it.
    untouched(Rule::FlattenArms, &[Expr::branch(x().cmp(Pred::Ult, y()), x().add(k(1)), x().xor(k(3)))]);
}

/// Every rule in one chain over one program that holds every pattern, and the chain in reverse.
#[test]
fn a_chain_of_every_rule_keeps_the_bits() {
    let c = x().cmp(Pred::Ult, y());
    let outputs = [
        x().shl(k(3)).shl(k(4)).add(k(5)).add(k(7)),
        y().and(k(0xff)).and(k(0x3ff)).mul(k(3)).mul(k(5)),
        clamped(x(), y().and(k(0x7fff_0000)), false, k(0x8000)),
        z().and(k(0xfff)).add(k(16)).lshr(k(2)),
        Expr::select(c.clone(), Expr::select(c, x().xor(k(5)).xor(k(3)), k(7)), y()),
        Expr::branch(z().cmp(Pred::Slt, k(0)), z().add(k(1)), z().xor(k(3))),
        x().add(k(5)).cmp(Pred::Eq, k(9)),
    ];
    let ins = inputs(3);
    let all: Vec<Rule> = Rule::ALL.to_vec();
    for rules in [all[..8].to_vec(), all[4..].to_vec(), all.iter().rev().take(8).copied().collect()] {
        let chain = RewriteChain::new(&rules).unwrap();
        let r = run_chain(chain, &outputs, &ins);
        assert!(r.sites() > 0);
        check(&r, &ins, &format!("{rules:?}"));
        assert!(r.cost_after.score() <= r.cost_before.score(), "{rules:?}: {:?} -> {:?}", r.cost_before, r.cost_after);
        assert_eq!(r.outcome.score_before, r.cost_before.score());
        assert_eq!(r.outcome.score_after, r.cost_after.score());
    }
}

/// A rewritten translation is refused before anything is translated where it cannot be made.
#[test]
fn a_rewritten_translation_is_refused_without_a_chain_or_with_the_part_off() {
    let none = translate_amd_rewritten(&[], RewriteChain::EMPTY).unwrap_err();
    assert_eq!(none.refusal, RewriteRefusal::Empty);
    let chain = RewriteChain::new(&[Rule::AddChain]).unwrap();
    let off = cmac_shader::emit::with_new_work(0, || translate_amd_rewritten(&[], chain)).unwrap_err();
    assert_eq!(off.refusal, RewriteRefusal::PartOff);
    assert!(off.error.is_none());
}

/// The search's making over a base's knobs refuses as the rewritten translation does, and its
/// cost estimate has nothing to say where a chain cannot take effect (lane w6-search-wire).
#[test]
fn the_search_making_and_estimate_refuse_where_a_chain_cannot_take_effect() {
    use cmac_shader::emit::{AmdKnobs, DeclaredWave, rewrite_score, translate_amd_searched};
    let knobs = AmdKnobs { declared_wave: Some(DeclaredWave::W32), ..AmdKnobs::default() };
    let none = translate_amd_searched(&[], knobs, RewriteChain::EMPTY).unwrap_err();
    assert_eq!(none.refusal, RewriteRefusal::Empty);
    let chain = RewriteChain::new(&[Rule::AddChain]).unwrap();
    let off = cmac_shader::emit::with_new_work(0, || translate_amd_searched(&[], knobs, chain)).unwrap_err();
    assert_eq!(off.refusal, RewriteRefusal::PartOff);
    let plain = cmac_shader::emit::with_new_work(0, || translate_amd_searched(&[], AmdKnobs::default(), chain)).unwrap_err();
    assert_eq!(plain.refusal, RewriteRefusal::PartOff);
    assert_eq!(rewrite_score(&[], Some(knobs), RewriteChain::EMPTY), None);
    assert_eq!(cmac_shader::emit::with_new_work(0, || rewrite_score(&[], Some(knobs), chain)), None);
    assert_eq!(cmac_shader::emit::with_new_work(0, || rewrite_score(&[], None, chain)), None);
}
