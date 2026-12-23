export const meta = {
  name: 'option-inventor',
  description: 'One option-inventor round: find waste in the hottest shaders, propose exact rewrites, attack them, build and prove the survivors (AMD or NVIDIA)',
  whenToUse: 'Run from the repo root after playing a session with the black box on. args: {maker: "amd"|"nvidia", programs: 5-10, ideas: about 10, report: "<path to the session black box report>"}',
  phases: [
    { title: 'Find', detail: 'one helper per hot program: where does its time go' },
    { title: 'Propose', detail: 'exact rewrite rules for the waste found' },
    { title: 'Attack', detail: 'try to prove each idea changes an output bit' },
    { title: 'Build', detail: 'each survivor as a new-work translator pass, in its own worktree' },
    { title: 'Prove', detail: 'exact bits offline + better machine code' },
    { title: 'Report', detail: 'ledger rows and the round report' },
  ],
}

// ---- inputs -------------------------------------------------------------
const MAKER = (args && args.maker) === 'amd' ? 'amd' : 'nvidia'
const PROGRAMS = Math.max(1, Math.min(12, (args && args.programs) || 6))
const IDEAS = Math.max(3, Math.min(30, (args && args.ideas) || 10))
const REPORT = (args && args.report) || '(none given: find the newest black-box report under %LOCALAPPDATA%\\mudskipper\\logs)'
const LEDGER = 'docs/option-inventor/ledger.md'

const TOOLS = MAKER === 'amd'
  ? 'Machine-code view: Radeon GPU Analyzer (rga.exe, -s dx12 --dxil, target gfx1100 for RDNA 3 or the card in use): registers (VGPR/SGPR), waves per unit, LDS, instruction counts. Card time per program: the black box "lighting by program" and "by render phase" lines (CMAC_CARD_TIMES=1).'
  : 'Machine-code view: there is no public offline compiler for NVIDIA cards like RGA, so use (1) the DXIL itself (dxc -dumpbin on the saved shaders) for instruction, load and register-pressure estimates, and (2) if installed, NVIDIA Nsight Graphics (GPU Trace and its shader profiler) on a short capture for per-shader stalls, occupancy and register counts. Card time per program: the black box "lighting by program" and "by render phase" lines (CMAC_CARD_TIMES=1), which work on both makers. Mark any number you could not measure as UNVERIFIED.'

const RULES = `
Rules for every helper in this round:
- The repo root is the current directory. The engine is the nvidia/cmac workspace; the translator is nvidia/cmac/crates/cmac-shader.
- Card maker for this round: ${MAKER.toUpperCase()}. ${TOOLS}
- An option must be EXACT: the same output bits as the original for every input, on every card. Never reorder, merge, split or re-associate floating-point operations, never change precision, NaN, denormal, signed-zero or rounding behaviour. Integer, logic, addressing, load sharing, dead code and branch-form rewrites are the usual ground.
- Every option is tagged with the makers it applies to: "both" for exact general rewrites (they are correct everywhere; each PC's tuning decides if it is faster there), "amd" or "nvidia" for hardware knobs.
- New translator code goes in nvidia/cmac/crates/cmac-shader/src/emit/new_work/ inside the cmac-key:new-work markers and is listed in new_work_sources(); it must not move any stock translation key (run the cmac-shader tests rr_raw_stock, key_baseline and nv_new_work_stock).
- Read ${LEDGER} first and never propose an idea already tried in the same way.
- Never name the game, never include shader code from the game in any file you write (program hashes and numbers only), never upload or send anything off this PC, never push.
- Estimates in Claude time (wall-clock time of an AI coding agent).`

const FIND = {
  type: 'object',
  properties: {
    program: { type: 'string' },
    ms: { type: 'number' },
    waste: { type: 'array', items: { type: 'object', properties: {
      kind: { type: 'string' }, evidence: { type: 'string' }, share: { type: 'string' } },
      required: ['kind', 'evidence'] } },
  },
  required: ['program', 'waste'],
}
const IDEA_LIST = {
  type: 'object',
  properties: { ideas: { type: 'array', items: { type: 'object', properties: {
    id: { type: 'string' }, rule: { type: 'string' }, why_exact: { type: 'string' },
    makers: { type: 'string', enum: ['both', 'amd', 'nvidia'] },
    programs: { type: 'array', items: { type: 'string' } }, expected: { type: 'string' } },
    required: ['id', 'rule', 'why_exact', 'makers'] } } },
  required: ['ideas'],
}
const VERDICTS = {
  type: 'object',
  properties: { verdicts: { type: 'array', items: { type: 'object', properties: {
    id: { type: 'string' }, survives: { type: 'boolean' }, reason: { type: 'string' } },
    required: ['id', 'survives', 'reason'] } } },
  required: ['verdicts'],
}

// ---- 1. find ------------------------------------------------------------
phase('Find')
const hot = await agent(`${RULES}
From the session black box report (${REPORT}) and the newest run log, list the ${PROGRAMS} programs with the most card time per frame on this ${MAKER} card (program hash, ms per frame, compute or pixel). If the report has no per-program times, say so and list the best evidence you have. Return JSON only: {"programs":[{"hash":"...","ms":0.0,"kind":"compute|pixel"}]}.`,
  { label: 'find:hot-list', phase: 'Find', schema: { type: 'object', properties: { programs: { type: 'array', items: { type: 'object', properties: { hash: { type: 'string' }, ms: { type: 'number' }, kind: { type: 'string' } }, required: ['hash'] } } }, required: ['programs'] } })

const progs = (hot && hot.programs ? hot.programs : []).slice(0, PROGRAMS)
log(`${progs.length} hot programs on ${MAKER}`)

const finds = (await parallel(progs.map(p => () => agent(`${RULES}
Program ${p.hash} (${p.kind || 'unknown kind'}, ${p.ms || '?'} ms a frame). Get its translated DXIL (the shader cache, or a standing run with CMAC_SHADER_SAVE) and its machine-code view, and name where its time goes: registers, repeated loads, slow addressing, dead or duplicated work, memory waits, divergent branches. Evidence for each item.`,
  { label: 'find:' + p.hash.slice(0, 8), phase: 'Find', schema: FIND })))).filter(Boolean)

// ---- 2. propose ---------------------------------------------------------
phase('Propose')
const proposed = await agent(`${RULES}
The waste found this round: ${JSON.stringify(finds)}.
Propose up to ${IDEAS} rewrite rules that remove it without changing any output bit. Prefer general rules (a translator pass that applies wherever its pattern appears) over one-program patches. For each: id (short kebab name), the rule, why it is exact (a real argument), makers (both/amd/nvidia), the programs it hits, the expected gain.`,
  { label: 'propose', phase: 'Propose', schema: IDEA_LIST })
const ideas = (proposed && proposed.ideas) || []

// ---- 3. attack ----------------------------------------------------------
phase('Attack')
const batches = [ideas.filter((_, i) => i % 2 === 0), ideas.filter((_, i) => i % 2 === 1)].filter(b => b.length)
const attacked = (await parallel(batches.map((b, i) => () => agent(`${RULES}
You are an adversary. For each idea below, try hard to show it changes at least one output bit for some input on some card: float order, NaN/denormal/signed zero, rounding, integer overflow and wrap, out-of-range or negative indices, atomics and races, helper lanes and derivatives in pixel programs, wave size assumptions, memory aliasing (a load moved past a write to the same memory). If there is ANY doubt, it does not survive.
Ideas: ${JSON.stringify(b)}`,
  { label: 'attack:' + i, phase: 'Attack', schema: VERDICTS })))).filter(Boolean)
const verdicts = attacked.flatMap(a => a.verdicts || [])
const alive = ideas.filter(x => verdicts.some(v => v.id === x.id && v.survives))
log(`${alive.length} of ${ideas.length} ideas survived the attack`)

// ---- 4 + 5. build and prove (each survivor in its own worktree) ---------
phase('Build')
const built = await pipeline(alive,
  x => agent(`${RULES}
Build this option as a new-work translator pass with unit tests, in your own worktree, on a branch named inventor/${x.id}:
${JSON.stringify(x)}
Off unless the tuning picks it (a knob bit or a rule id in the new-work tune table), tagged with its makers. Run cargo test -p cmac-shader --locked (including rr_raw_stock, key_baseline, nv_new_work_stock). Commit on the branch (Co-Authored-By line as the repo's CLAUDE.md says). Report the branch, commit and test counts.`,
    { label: 'build:' + x.id, phase: 'Build', isolation: 'worktree' }),
  (b, x) => agent(`${RULES}
Prove the option ${x.id} built on branch inventor/${x.id} (builder's report: ${String(b).slice(0, 3000)}):
1. Exact: the offline GPU harness (cmac-shader/src/emit/host.rs) on the programs it hits, with random inputs plus edge values (0, -1, min, max, NaN bit patterns passed through) - every output bit identical.
2. Better machine code: before and after on the ${MAKER} machine-code view (registers, waves per unit, instruction count).
Verdict: PASS only if both hold. Report numbers.`,
    { label: 'prove:' + x.id, phase: 'Prove' }).then(r => ({ id: x.id, makers: x.makers, proof: r })))

// ---- 6 + 7. report and ledger -------------------------------------------
phase('Report')
const report = await agent(`${RULES}
Write this round into ${LEDGER} (create it if missing; append, never rewrite old rows). One row per idea: date, maker of this round, program(s), waste, rule, makers tag, attack result, proof result (exact? machine code before/after), branch, verdict (shipped-candidate / failed-attack / failed-proof). Ideas that failed are recorded so they are never retried the same way.
Ideas: ${JSON.stringify(ideas)}
Attack verdicts: ${JSON.stringify(verdicts)}
Build and proof results: ${JSON.stringify(built.filter(Boolean)).slice(0, 20000)}
Then return a short report for the person who started the round: what was found, which options passed (branch names), which failed and why, and the next step: a standing off/on run in the game with the option forced on (CMAC_TUNE), then hand the passing branches to the repo owner for the next release. Nothing is pushed.`,
  { label: 'report', phase: 'Report' })

return { maker: MAKER, programs: progs, ideas: ideas.length, survived: alive.length, report }
