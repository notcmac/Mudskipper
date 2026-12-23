//! Inline table views for graphics pipelines (`CMAC_INLINE_GRAPHICS_BIND=1`, off when unset: it makes a second pipeline
//! for each graphics pipeline with promoted table views, and so about doubles the preparation, the disk and the memory
//! those take). With it off nothing here runs: no sibling is made and no key is another.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0, commit e71f45ab581e2a6e4562e3dd4413ee72a29add5b, the graphics
//! half of `crates/larp-gpu/src/pipeline/inline_v2.rs` (`LARP_INLINE_GRAPHICS_BIND`), 2026-12-22: the two stages of a
//! pipeline share the root signature's 64 DWORDs, so the forms are chosen together ([`pairs`]), a stage's form is
//! shared by every pipeline that has it, and a form that fails is left out while its partner's stands ([`select`]).
//!
//! CMAC's own: a pipeline's inline form is a sibling beside the stock one (`super`), made after it and only for a stock
//! pipeline that is kept (most are made for their blob alone and released), before the world or never.
use super::super::host::GraphicsState;
use super::*;

/// Whether graphics pipelines get an inline form in this run (`CMAC_INLINE_GRAPHICS_BIND`, off unless `1`, `on`,
/// `true` or `yes`).
pub(super) fn graphics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("CMAC_INLINE_GRAPHICS_BIND").ok().as_deref()) && emit::promote_bindings_switch();
        if on {
            tracing::info!(
                "inline v2: graphics pipelines with promoted table views get a second form (CMAC_INLINE_GRAPHICS_BIND=1); \
                 the start prepares about twice as many of them"
            );
        }
        on
    })
}

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// A kept stock pipeline whose sibling is to be made: what it was made from.
pub(super) struct Job {
    key: PipelineKey,
    shaders: Vec<Arc<Shader>>,
    state: Arc<GraphicsState>,
    rects: bool,
    slots: u32,
}

// SAFETY: as `make::Pending`: the graphics state (whose input elements point into its own names) is only read after
// its creation, and D3D12 objects are free-threaded.
unsafe impl Send for Job {}

/// The siblings, by the stock pipeline's key.
static SIBLINGS: Mutex<Option<HashMap<PipelineKey, &'static HostPipeline>>> = Mutex::new(None);
/// The world comes next and there are siblings: draws ask for theirs.
static READY: AtomicBool = AtomicBool::new(false);
static REFUSED: Counts = [const { AtomicU64::new(0) }; REASONS.len()];

/// Under this much commit headroom no sibling is begun: the stock pipelines go first (the guard that keeps drawn ones
/// back begins at 4 GiB and lets go at 6, `make`).
const ROOM: u64 = 8 << 30;

/// A graphics pipeline was made and is about to be kept, before any draw can find it: marked, and queued for a sibling
/// until the fence. `state` is none for a quad mask variant, which stays as it is.
pub(crate) fn graphics_made(p: &HostPipeline, key: PipelineKey, shaders: &[Arc<Shader>], state: Option<&Arc<GraphicsState>>) {
    if !graphics() {
        return;
    }
    let Some(state) = state else { return };
    // Beer RR's pipelines are that chain's own, and a tile variant draws with the stock pipeline's root signature.
    if p.compute || p.raw.is_some() || p.tile_pso.is_some() || p.quad_stage {
        return;
    }
    let stock = p.stages.iter().all(|s| stock_form(s) && s.inline.plan.is_none() && s.shader.container_len != 0);
    if !stock || !p.stages.iter().any(|s| has_table_views(s.translated())) {
        return;
    }
    let Some(first) = p.stages.first() else { return };
    let _ = first.inline.pair.set(key);
    if CLOSED.load(Ordering::Relaxed) {
        return;
    }
    let mut queue = queue();
    if queue.closed || !queue.seen_pairs.insert(key) {
        return;
    }
    queue.pairs.push_back(Job { key, shaders: shaders.to_vec(), state: state.clone(), rects: p.rects, slots: p.slots });
    queued(queue);
}

/// What the pipelines with a stage have in common of it.
struct Base {
    code: Arc<[u8]>,
    /// Its forms, the best first; the first of all is the stock one, which moves nothing.
    options: Vec<Choice>,
    refusal: Reason,
}

/// One answer for all that ask for it: made once, by the first.
type Answer<T> = Arc<OnceLock<Result<T, Reason>>>;
type Known<K, T> = Mutex<Option<HashMap<K, Answer<T>>>>;
static BASES: Known<usize, Arc<Base>> = Mutex::new(None);
/// The stages' inline forms. A refusal belongs to the one choice.
static FORMS: Known<(usize, Choice), Arc<Shader>> = Mutex::new(None);

fn known<K: Eq + std::hash::Hash, T: Clone>(
    all: &Known<K, T>,
    key: K,
    make: impl FnOnce() -> Result<T, Reason>,
) -> Result<T, Reason> {
    let one = all.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(key).or_default().clone();
    one.get_or_init(make).clone()
}

fn base_of(s: &Arc<Shader>) -> Result<Arc<Base>, Reason> {
    known(&BASES, Arc::as_ptr(s) as usize, || {
        let t = s.translated().ok_or(Reason::Abi)?;
        exclude(&s.hash, s.stage, t)?;
        plain_container(s, t)?;
        let code = s.dxil_bytes_for(false, false).ok_or(Reason::NoCode)?;
        // A mesh stage over the host's output limit is linked anew to its pixel stage at the making.
        if s.stage == "mesh"
            && (t.vodka.as_ref().is_some_and(|more| more.mesh_reduced) || matches!(emit::mesh_within_limit(&code), Ok(false)))
        {
            return Err(Reason::Link);
        }
        let more = t.vodka.as_deref();
        let mut census = Census::default();
        let mut forms = choices(&t.host, more, &mut census);
        let mut refusal = census.refusal();
        // On NVIDIA a graphics stage finds a user-data row by a zero of the host's: without it the row of a slot would
        // be one the driver knows (vodka's `dynamic_graphics_user_rows`).
        let zero = t.host.user_data.iter().any(|u| u.root == RootType::Other(emit::USER_ZERO));
        if emit::host_nvidia() && !zero && !forms.is_empty() {
            forms.clear();
            refusal = Reason::Abi;
        }
        let mut options = vec![Choice { cost: root_dwords(&t.host, more), ..Default::default() }];
        options.append(&mut forms);
        Ok(Arc::new(Base { code, options, refusal }))
    })
}

fn form_of(s: &Arc<Shader>, base: &Base, x: Choice) -> Result<Arc<Shader>, Reason> {
    known(&FORMS, (Arc::as_ptr(s) as usize, x), || {
        let t = s.translated().ok_or(Reason::Abi)?;
        let planned = plan(&t.host, t.vodka.as_deref(), x).ok_or(Reason::Abi)?;
        let code = code_of(&s.hash, &t.host, &base.code, &planned)?;
        Ok(stage_of(s, t, planned, code))
    })
}

/// The forms of the two stages that fit one root signature together, the best first: the most views moved, then the
/// most tables gone, then the smallest, then the fewest moved in the pixel stage.
fn pairs(a: &[Choice], b: &[Choice]) -> Vec<[Choice; 2]> {
    let mut all = Vec::new();
    for &left in a {
        for &right in b {
            if left.cost + right.cost <= emit::ROOT_SIGNATURE_DWORDS && left.count() + right.count() != 0 {
                all.push([left, right]);
            }
        }
    }
    all.sort_by_key(|[a, b]| {
        let ((x, y), (u, v)) = (a.benefit(), b.benefit());
        std::cmp::Reverse((x + u, y + v, std::cmp::Reverse(a.cost + b.cost), b.count()))
    });
    all
}

/// The stages of the best pair whose forms can be made: a stage that moves nothing is its stock one.
fn select<T: Clone>(
    stages: &[T],
    candidates: Vec<[Choice; 2]>,
    mut form: impl FnMut(usize, Choice) -> Result<T, Reason>,
) -> Result<Vec<T>, Reason> {
    let mut failure = Reason::Root;
    'pair: for candidate in candidates {
        let mut selected = Vec::with_capacity(stages.len());
        for (i, stage) in stages.iter().enumerate() {
            let x = candidate[i];
            if x.count() == 0 {
                selected.push(stage.clone());
                continue;
            }
            match form(i, x) {
                Ok(made) => selected.push(made),
                Err(reason) => {
                    failure = reason;
                    continue 'pair;
                }
            }
        }
        return Ok(selected);
    }
    Err(failure)
}

fn sibling(job: &Job) -> Result<HostPipeline, Reason> {
    let first = job.shaders.iter().find(|s| matches!(s.stage, "mesh" | "vertex")).ok_or(Reason::Special)?;
    let pixel = job.shaders.iter().find(|s| s.stage == "pixel");
    let stages: Vec<Arc<Shader>> = std::iter::once(first).chain(pixel).cloned().collect();
    if job.shaders.len() != stages.len() {
        return Err(Reason::Special);
    }
    let bases = stages.iter().map(base_of).collect::<Result<Vec<_>, _>>()?;
    let nothing = [Choice::default()];
    let candidates = pairs(&bases[0].options, bases.get(1).map_or(&nothing[..], |b| &b.options));
    if candidates.is_empty() {
        // Forms there are, but no two fit together; or none, for the first reason that is not the want of a view.
        if bases.iter().any(|b| b.options.len() > 1) {
            return Err(Reason::Root);
        }
        return Err(bases.iter().map(|b| b.refusal).find(|&r| r != Reason::NoTarget).unwrap_or(Reason::NoTarget));
    }
    if super::super::make::commit_headroom_now().is_some_and(|free| free < ROOM) {
        return Err(Reason::Memory);
    }
    let selected = select(&stages, candidates, |i, x| form_of(&stages[i], &bases[i], x))?;
    if CLOSED.load(Ordering::Acquire) {
        return Err(Reason::Late);
    }
    let made = HostPipeline::new(&selected, Some(&*job.state), false).ok_or(Reason::Pipeline)?;
    // (Made again from the unpromoted forms for want of room: that is no inline form.)
    let whole = made.stages.len() == stages.len()
        && made.stages.iter().all(|s| {
            let moved = !stages.iter().any(|stock| Arc::ptr_eq(stock, &s.shader));
            stock_form(s) && s.inline.plan.is_some() == moved
        });
    if !whole {
        return Err(Reason::Root);
    }
    // What a draw decides by the stock pipeline has to be so for its sibling.
    if (made.rects, made.slots) != (job.rects, job.slots) || made.tile_pso.is_some() || made.compute {
        return Err(Reason::Special);
    }
    crate::host::name(&made.pso, || format!("{} inline v2", made.name));
    super::super::prebind::ahead(&made);
    Ok(made)
}

/// Makes the sibling of one pipeline and keeps it for good, as the stock one is.
pub(super) fn run(job: &Job) {
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sibling(job))).unwrap_or(Err(Reason::Panic));
    match made {
        Ok(made) => {
            let made: &'static HostPipeline = Box::leak(Box::new(made));
            SIBLINGS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(job.key, made);
        }
        Err(reason) => {
            REFUSED[reason as usize].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The last thread is done after the fence: no pipeline is made from the stages' code any more. (Their records stay,
/// the siblings bind by them.)
pub(super) fn let_all_go() {
    BASES.lock().unwrap_or_else(|e| e.into_inner()).take();
    let forms = FORMS.lock().unwrap_or_else(|e| e.into_inner()).take();
    for form in forms.iter().flat_map(HashMap::values) {
        if let Some(Ok(stage)) = form.get() {
            let_go(stage);
        }
    }
}

/// The fence before the world, for the graphics pipelines ([`close_preparation`]).
pub(super) fn closed(seen: usize, left: usize) {
    let made = SIBLINGS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, HashMap::len);
    READY.store(made != 0, Ordering::Release);
    tracing::info!(
        pipelines = seen,
        made,
        left_for_the_next_start = left,
        refused = %refusals(&REFUSED),
        "inline v2: the inline forms of the kept graphics pipelines, at the fence before the world \
         (CMAC_INLINE_GRAPHICS_BIND); a pipeline without one draws as it is"
    );
}

/// Whether a draw may have a sibling: false until the fence, and in a run without any.
#[inline]
pub(crate) fn pairs_ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// The inline sibling of the stock graphics pipeline `p`, looked for at its first draw after the fence. Nothing is made.
#[inline]
pub(crate) fn sibling_of_pair(p: &HostPipeline) -> Option<&'static HostPipeline> {
    let inline = &p.stages.first()?.inline;
    let key = inline.pair.get()?;
    *inline.sibling.get_or_init(|| {
        let found = SIBLINGS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|all| all.get(key).copied());
        if found.is_some() {
            static USED: AtomicU64 = AtomicU64::new(0);
            let pipelines = USED.fetch_add(1, Ordering::Relaxed) + 1;
            if pipelines.is_power_of_two() {
                tracing::info!(pipelines, "inline v2: graphics pipelines drawn with their inline form so far");
            }
        }
        found
    })
}

// From vodka v0.9.0's own tests of the pair selection, on this tree's types.
#[cfg(test)]
mod tests {
    use super::*;

    fn choice(own: usize, bundle: usize, cost: u32) -> Choice {
        Choice { own, bundle, writes: 0, cost }
    }

    #[test]
    fn inline_graphics_is_off_unless_asked_for() {
        for off in [None, Some("0"), Some(""), Some("off"), Some("2")] {
            assert!(!asked(off), "{off:?}");
        }
        for on in ["1", " on ", "TRUE", "yes"] {
            assert!(asked(Some(on)), "{on}");
        }
    }

    #[test]
    fn inline_pairs_fit_one_root_signature_and_move_something() {
        let a = [choice(0, 0, 20), choice(1, 0, 24), choice(0, 4, 40)];
        let b = [choice(0, 0, 24), choice(2, 0, 28), choice(0, 8, 44)];
        let all = pairs(&a, &b);
        assert!(all.iter().all(|[l, r]| l.cost + r.cost <= 64 && l.count() + r.count() > 0));
        // (4 + 8 views would be the most, but take 84 DWORDs.)
        assert_eq!(all[0], [a[0], b[2]]);
        assert!(!all.contains(&[a[2], b[2]]));
        assert_eq!(pairs(&a, &[Choice::default()])[0], [a[2], Choice::default()]);
        assert!(pairs(&a[..1], &b[..1]).is_empty());
    }

    #[test]
    fn inline_pairs_leave_out_the_choice_that_fails_and_keep_its_partner() {
        let (big, small, none) = (choice(0, 8, 40), choice(1, 0, 24), choice(0, 0, 20));
        let mut asked = Vec::new();
        let selected = select(&["ms", "ps"], vec![[small, big], [small, none]], |i, x| {
            asked.push((i, x));
            if x == big { Err(Reason::Bitcode) } else { Ok("inline") }
        });
        assert_eq!(selected.unwrap(), ["inline", "ps"]);
        assert_eq!(asked, [(0, small), (1, big), (0, small)]);
        let refused = select(&["ms", "ps"], vec![[small, big]], |_, x| if x == big { Err(Reason::Bitcode) } else { Ok("inline") });
        assert_eq!(refused.unwrap_err(), Reason::Bitcode);
    }
}
