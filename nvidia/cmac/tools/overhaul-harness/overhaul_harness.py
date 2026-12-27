"""overhaul_harness.py: the whole-save off/on harness for a translator-wide change (the next plan's
wave N1, research/next-plan/PLAN.md 4a/4b/4c: scale-1 with scale-9, scale-5 and scale-8).

Offline only: it never starts the game. Every heavy step (a translate arm, the opdiff pass, the
driver sweep) waits while a flight runs (cmac.exe or mudskipper.exe in the task list), holds the
shared lock (a file made with O_EXCL, the same form as the RGA runners; never broken, removed after
the step) and runs at Idle priority with no window.

Subcommands (`py -I overhaul_harness.py <cmd> -h` for the options):

  input    A folder of hard links to a shader save's containers (`<hash>.<stage>.cdxil`), all or only
           the programs a list names: `cmac translate` reads every container in the folders it is
           given, and a save's own `.dxil` outputs are containers too, so it is never given the save.
  arms     scale-1 + scale-9: `cmac translate --host H --save` with the change off at --jobs J and
           at --jobs 1, and on (--on KEY=VALUE, unset in the off arms) at both. Then:
             G0 off vs --ref (the reference save): every reference `.dxil` the same;
             G1 off vs off and on vs on (the two job counts): identical, tuned siblings included;
             G2 off vs on: the changed set C (programs), by stage and kind, against --expect.
           --off-from DIR reuses an earlier run's off arms (the same exe), as the plan allows.
  compare  The byte compare of two save folders alone (compare.tsv, changed.txt, summary.json).
  opdiff   G3: opdiff.py on every changed program's `.dxil` (off vs on), in --procs processes,
           against a per-change contract (JSON: classes, allow, verdicts, expect, args).
  sweep    scale-5 (G6): `cmac translate --pipelines --pipeline-report` on C's containers (or a
           --sample), with the change on; a refused pipeline fails, a start with no end (the
           driver hung or ended the process) fails and is named, as does running past --timeout.
  rung     scale-8: the rollout lists from the gates' tables: rung 1 the target alone, rung 2 the
           hot programs that passed G3-G7, rung 3 every program of C that passed G3-G6, rung 4 the
           rung-3 list as a Rust table for the AMD default list, only programs found in every
           --refs save (the second reference save from the full track before rung 4). Writes
           `rungN.txt` (for CMAC_AMD_OVERHAUL=@<file>) and `rungs.json`.

Outputs are game-derived (shader bytes and names): keep --out outside every repository and delete
it after the gate. Exit codes: 0 pass, 1 a gate failed, 2 an error.
"""
import argparse
import hashlib
import json
import os
import random
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

IDLE, NOWIN = 0x40, 0x08000000
GAME_EXES = ("cmac.exe", "mudskipper.exe")
SWITCH = "CMAC_AMD_OVERHAUL"
HASH = re.compile(r"^[0-9a-f]{16}$")

# ---------------------------------------------------------------- names and lists (pure)


def parse_name(name):
    """A save file's parts: (program hash, stage, kind) or None. Kinds: plain, quad, replaced,
    tuned (a `tuned-<knobs>[-r<chain>]` sibling)."""
    if not name.endswith(".dxil"):
        return None
    parts = name[: -len(".dxil")].split(".")
    if len(parts) < 2 or not HASH.match(parts[0]):
        return None
    if len(parts) == 2:
        return parts[0], parts[1], "plain"
    form = parts[2]
    if form in ("quad", "replaced"):
        return parts[0], parts[1], form
    if form.startswith("tuned-"):
        return parts[0], parts[1], "tuned"
    return parts[0], parts[1], "other"


def read_list(text):
    """The program hashes a list names (lower case, `0x` dropped, `#` comments, any separator)."""
    out = []
    for line in text.splitlines():
        for w in re.split(r"[,;\s]+", line.split("#", 1)[0]):
            w = w.strip().lower()
            if w.startswith("0x"):
                w = w[2:]
            if HASH.match(w) and w not in out:
                out.append(w)
    return out


def list_file(path):
    if not path:
        return []
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            return read_list(f.read())
    return read_list(path)


def env_pairs(pairs):
    """KEY=VALUE words as a dict (a word without `=` is an error)."""
    out = {}
    for p in pairs or []:
        if "=" not in p:
            raise ValueError("--on takes KEY=VALUE, not %r" % p)
        k, v = p.split("=", 1)
        out[k.strip()] = v
    return out


def arm_env(base, on, armed, off_keys=()):
    """The environment of an arm: the base without the change's keys, the overhaul's switch
    (SWITCH: a value left in the caller's environment never arms an arm by accident) and
    `off_keys`, and with the change's keys when armed."""
    drop = set(on) | {SWITCH} | set(off_keys)
    env = {k: v for k, v in base.items() if k not in drop}
    if armed:
        env.update(on)
    return env


# ---------------------------------------------------------------- the byte compare (pure but for reading files)


def digest(path):
    h = hashlib.blake2b(digest_size=16)
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def dxil_files(d):
    return {n: os.path.join(d, n) for n in os.listdir(d) if parse_name(n)}


def compare_maps(a, b, same):
    """Rows (name, hash, stage, kind, verdict) for two {name: path} maps; `same(pa, pb)` says
    whether two files hold the same bytes. Verdicts: same, changed, only_a, only_b."""
    rows = []
    for name in sorted(set(a) | set(b)):
        h, stage, kind = parse_name(name)
        if name not in b:
            v = "only_a"
        elif name not in a:
            v = "only_b"
        else:
            v = "same" if same(a[name], b[name]) else "changed"
        rows.append((name, h, stage, kind, v))
    return rows


def same_bytes(pa, pb):
    return os.path.getsize(pa) == os.path.getsize(pb) and digest(pa) == digest(pb)


def summarize(rows):
    """Counts by verdict, and by kind and stage for every verdict but `same`; C = the programs
    with any changed or one-sided file (sorted); the tuned siblings' counts on their own."""
    by = {}
    for _, h, stage, kind, v in rows:
        by.setdefault(v, 0)
        by[v] += 1
    changed = sorted({h for _, h, _, _, v in rows if v != "same"})
    detail = {}
    for _, _, stage, kind, v in rows:
        if v != "same":
            key = "%s %s %s" % (v, stage, kind)
            detail[key] = detail.get(key, 0) + 1
    tuned = {}
    for _, _, _, kind, v in rows:
        if kind == "tuned":
            tuned[v] = tuned.get(v, 0) + 1
    return {"files": len(rows), "verdicts": by, "changed_programs": changed, "detail": detail, "tuned": tuned}


def identical(summary):
    return set(summary["verdicts"]) <= {"same"}


G0_KINDS = ("plain", "quad")


def g0_maps(run, ref, size):
    """The files G0 judges (PLAN.md 4b, F16: the stock outputs, plain and `pixel.quad`): both maps
    cut to those kinds, and the reference's empty files left out (`size(path)` 0). Also the counts
    set aside: every other kind (hand replacements, tuned siblings, lean forms a play save holds)
    by kind and side, and the empty reference files. Pure but for `size`."""
    def kind(n):
        return parse_name(n)[2]

    set_aside = {}
    for side, m in (("run", run), ("ref", ref)):
        for n in m:
            if kind(n) not in G0_KINDS:
                k = "%s %s" % (side, kind(n))
                set_aside[k] = set_aside.get(k, 0) + 1
    empty = sorted(n for n, p in ref.items() if kind(n) in G0_KINDS and size(p) == 0)
    keep_ref = {n: p for n, p in ref.items() if kind(n) in G0_KINDS and n not in empty}
    keep_run = {n: p for n, p in run.items() if kind(n) in G0_KINDS and n not in empty}
    return keep_run, keep_ref, {"set_aside": set_aside, "empty_in_ref": len(empty), "stock_in_ref": len(keep_ref)}


def g0_verdict(rows, counts=None):
    """G0 against the reference save: every reference file the run made is the same, and none is
    missing; files the reference does not hold (quads the game never drew, tuned siblings) are
    counted, not failed. Rows are (run=a, ref=b), cut by `g0_maps` (whose `counts` are carried:
    `stock_in_ref` is the count to set against the plan's 24,063)."""
    differ = sum(1 for r in rows if r[4] == "changed")
    missing = sum(1 for r in rows if r[4] == "only_b")
    extra = sum(1 for r in rows if r[4] == "only_a")
    same = sum(1 for r in rows if r[4] == "same")
    out = {"pass": differ == 0 and missing == 0, "same": same, "differ": differ, "missing_from_run": missing, "not_in_ref": extra}
    out.update(counts or {})
    return out


def g2_verdict(changed, expect):
    """G2: C against the design's prediction (None: any C passes; reported only)."""
    if expect is None:
        return {"pass": True, "changed": len(changed), "unexpected": [], "expected_unchanged": []}
    exp = set(expect)
    unexpected = sorted(set(changed) - exp)
    return {"pass": not unexpected, "changed": len(changed), "unexpected": unexpected, "expected_unchanged": sorted(exp - set(changed))}


def write_compare(out, rows, summary):
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "compare.tsv"), "w", encoding="utf-8", newline="\n") as f:
        f.write("file\tprogram\tstage\tkind\tverdict\n")
        for r in rows:
            if r[4] != "same":
                f.write("\t".join(r) + "\n")
    with open(os.path.join(out, "changed.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write("# changed set C: programs with a changed or one-sided file\n")
        f.writelines(h + "\n" for h in summary["changed_programs"])
    with open(os.path.join(out, "summary.json"), "w", encoding="utf-8") as f:
        json.dump(summary, f, indent=1)


# ---------------------------------------------------------------- opdiff contract (pure)


def load_contract(text):
    """A per-change contract: classes (opdiff --classes), allow (opdiff --allow words), verdicts
    passed (default IDENTICAL), expect (the programs the design predicts in C, optional), args
    (more opdiff words)."""
    c = json.loads(text)
    out = {
        "name": c.get("name", "change"),
        "classes": c.get("classes", "float,math,wave,mem,sync"),
        "allow": list(c.get("allow", [])),
        "verdicts": list(c.get("verdicts", ["IDENTICAL"])),
        "expect": [h.lower() for h in c["expect"]] if c.get("expect") is not None else None,
        "args": list(c.get("args", [])),
    }
    unknown = set(c) - {"name", "classes", "allow", "verdicts", "expect", "args"}
    if unknown:
        raise ValueError("contract: unknown keys %s" % sorted(unknown))
    return out


def opdiff_args(contract, a, b, json_out):
    args = [a, b, "--classes", contract["classes"], "--json", json_out]
    for w in contract["allow"]:
        args += ["--allow", w]
    return args + contract["args"]


def opdiff_pass(contract, verdict, code):
    """A program passes G3 when opdiff ran (exit 0 or 1) and its verdict is one the contract lists."""
    return code in (0, 1) and verdict in contract["verdicts"]


# ---------------------------------------------------------------- the pipeline report (pure)


def read_pipeline_report(text):
    """`cmac translate --pipeline-report` rows: made, refused [(hash, stage, error)], open (a start
    with no end: the driver hung or ended the process there) [(hash, stage)], slowest [(ms, hash)]."""
    started = {}
    made, refused, times = 0, [], []
    for line in text.splitlines():
        if not line or line.startswith("#"):
            continue
        f = line.split("\t")
        key = (f[1], f[2]) if len(f) > 2 else None
        if key is None:
            continue
        if f[0] == "start":
            started[key] = started.get(key, 0) + 1
            continue
        if started.get(key):
            started[key] -= 1
        ms = float(f[3]) if len(f) > 3 else 0.0
        times.append((ms, f[1]))
        if f[0] == "made":
            made += 1
        elif f[0] == "refused":
            refused.append((f[1], f[2], f[4] if len(f) > 4 else ""))
    still = sorted(k for k, n in started.items() if n > 0)
    return {"made": made, "refused": refused, "open": still, "slowest": sorted(times, reverse=True)[:10]}


def sweep_verdict(report, exit_code, timed_out):
    ok = not report["refused"] and not report["open"] and not timed_out and exit_code == 0
    return {"pass": ok, "made": report["made"], "refused": len(report["refused"]), "open": len(report["open"]), "timed_out": timed_out, "exit": exit_code}


# ---------------------------------------------------------------- rungs (pure)


def read_tsv(path):
    with open(path, encoding="utf-8") as f:
        lines = [l.rstrip("\n").split("\t") for l in f if l.strip() and not l.startswith("#")]
    if not lines:
        return []
    head = lines[0]
    return [dict(zip(head, row)) for row in lines[1:]]


def passed_set(rows, key, ok):
    """The programs (`key` column, a hash or a pipeline name holding hashes) whose rows all pass."""
    seen, bad = set(), set()
    for r in rows:
        hs = [h for h in re.split(r"[+\s]", r.get(key, "")) if HASH.match(h)]
        for h in hs:
            seen.add(h)
            if not ok(r):
                bad.add(h)
    return seen - bad


def rungs(target, changed, g3, g5, g6, g7, hot, refs):
    """The rollout lists (PLAN.md 4c). g3, g6, g7: the sets that passed each gate (None: not run,
    so nothing passes it). g5: (passed, failed) of the RGA gate, which runs on hot and C plus a
    sample: rungs 1-2 need a pass, rung 3 needs no failure (and the gate run). refs: one set of
    programs per reference save (rung 4 needs all of them)."""
    c = set(changed)
    g5_pass, g5_fail = g5 if g5 is not None else (None, set())
    def need(*gates):
        out = set(c)
        for g in gates:
            out &= g if g is not None else set()
        return out
    r1 = [target] if target and target in need(g3, g5_pass, g6, g7) else []
    r2 = sorted(need(g3, g5_pass, g6, g7) & set(hot))
    r3 = sorted(need(g3, g6) - g5_fail) if g5 is not None else []
    in_refs = set.intersection(*refs) if refs else set()
    r4 = sorted(set(r3) & in_refs)
    return {"1": r1, "2": r2, "3": r3, "4": r4, "4_left_out_not_in_every_ref": sorted(set(r3) - in_refs)}


def g6_passed(sweep):
    """G6's passed programs from a sweep.json: the programs it swept (`swept`) less the refused
    and the open ones; nothing after a timeout, and nothing from a sweep.json without `swept`
    (made before it was written: a program never swept never passes)."""
    if sweep.get("timed_out"):
        return set()
    bad = {h for h, _, _ in sweep.get("refused_list", [])} | {h for h, _ in sweep.get("open_list", [])}
    return set(sweep.get("swept", [])) - bad


def rust_table(programs):
    body = "".join("    0x%s,\n" % h for h in programs)
    return "pub const DEFAULT_ARMED: &[u64] = &[\n%s];\n" % body


# ---------------------------------------------------------------- waiting, the lock and processes


def game_running():
    try:
        r = subprocess.run(["tasklist", "/NH", "/FO", "CSV"], capture_output=True, text=True, creationflags=NOWIN)
        names = {l.split('","')[0].strip('"').lower() for l in r.stdout.splitlines() if l}
        return [g for g in GAME_EXES if g in names]
    except OSError:
        return []


def log(msg):
    print(time.strftime("%H:%M:%S"), msg, flush=True)


def wait_game():
    said = False
    while True:
        g = game_running()
        if not g:
            return
        if not said:
            log("waiting: %s is running (a flight)" % ", ".join(g))
            said = True
        time.sleep(15)


class Lock:
    """The shared lock (O_EXCL); never broken; `None` path: no lock (asked with --no-lock)."""

    def __init__(self, path, timeout):
        self.path, self.timeout, self.fd = path, timeout, None

    def __enter__(self):
        if not self.path:
            return self
        start, said = time.time(), False
        while True:
            wait_game()
            try:
                self.fd = os.open(self.path, os.O_CREAT | os.O_EXCL | os.O_WRONLY)
                os.write(self.fd, ("overhaul_harness pid %d\n" % os.getpid()).encode())
                return self
            except FileExistsError:
                if time.time() - start > self.timeout:
                    raise SystemExit("the lock %s was held for over %d s: stopped (never broken)" % (self.path, self.timeout))
                if not said:
                    log("waiting for the lock " + self.path)
                    said = True
                time.sleep(10)

    def __exit__(self, *exc):
        if self.fd is not None:
            os.close(self.fd)
            os.remove(self.path)
            self.fd = None


def run_idle(cmd, env, log_path, timeout=None):
    """Runs `cmd` at Idle priority with no window, its output to `log_path`. (exit code, timed out)."""
    with open(log_path, "w", encoding="utf-8") as out:
        p = subprocess.Popen(cmd, env=env, stdout=out, stderr=subprocess.STDOUT, creationflags=IDLE | NOWIN)
        try:
            return p.wait(timeout=timeout), False
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
            return -1, True


# ---------------------------------------------------------------- commands


def cmd_input(a):
    keep = set(list_file(a.list)) if a.list else None
    os.makedirs(a.out, exist_ok=True)
    n = 0
    for name in sorted(os.listdir(a.save)):
        if not name.endswith(".cdxil"):
            continue
        if keep is not None and name.split(".")[0] not in keep:
            continue
        dst = os.path.join(a.out, name)
        if not os.path.exists(dst):
            try:
                os.link(os.path.join(a.save, name), dst)
            except OSError:
                with open(os.path.join(a.save, name), "rb") as s, open(dst, "wb") as d:
                    d.write(s.read())
        n += 1
    log("input: %d containers in %s" % (n, a.out))
    return 0


def translate_arm(a, name, armed, jobs, on):
    d = os.path.join(a.out, name)
    if os.path.isdir(d) and os.listdir(d):
        raise SystemExit("%s is not empty: give a new --out" % d)
    os.makedirs(d, exist_ok=True)
    cmd = [a.cmac, "translate", a.input, "--host", a.host, "--save", d, "--jobs", str(jobs), "--load-report", d + ".load.tsv"]
    env = arm_env(dict(os.environ), on, armed)
    if a.dry_run:
        log("dry run: %s (%s)" % (" ".join(cmd), "on: " + ", ".join("%s=%s" % kv for kv in on.items()) if armed else "off"))
        return d
    with Lock(a.lock, a.lock_timeout):
        t0 = time.time()
        code, _ = run_idle(cmd, env, d + ".log")
        log("arm %s: exit %d in %.0f s" % (name, code, time.time() - t0))
    if code != 0:
        raise SystemExit("arm %s failed (exit %d): read %s.log" % (name, code, d))
    return d


def compare_dirs(da, db, out):
    rows = compare_maps(dxil_files(da), dxil_files(db), same_bytes)
    s = summarize(rows)
    write_compare(out, rows, s)
    return rows, s


def cmd_arms(a):
    on = env_pairs(a.on)
    if not on:
        raise SystemExit("--on KEY=VALUE: the change's switch (for example %s=<hash>)" % SWITCH)
    serial = [] if a.no_determinism else [1]
    if a.off_from:
        off = [os.path.join(a.off_from, "off-j%d" % j) for j in [a.jobs] + serial]
    else:
        off = [translate_arm(a, "off-j%d" % j, False, j, on) for j in [a.jobs] + serial]
    on_dirs = [translate_arm(a, "on-j%d" % j, True, j, on) for j in [a.jobs] + serial]
    if a.dry_run:
        return 0
    result = {"switch": on, "host": a.host, "jobs": a.jobs}
    ok = True
    if a.ref:
        # (Only the reference's files of the programs the input holds: a sample is judged on itself.)
        held = {n.split(".")[0] for n in os.listdir(a.input) if n.endswith(".cdxil")}
        run, ref, counts = g0_maps(dxil_files(off[0]), {n: p for n, p in dxil_files(a.ref).items() if n.split(".")[0] in held}, os.path.getsize)
        rows = compare_maps(run, ref, same_bytes)
        result["G0"] = g0_verdict(rows, counts)
        write_compare(os.path.join(a.out, "g0"), rows, summarize(rows))
        ok &= result["G0"]["pass"]
    if serial:
        _, s_off = compare_dirs(off[0], off[1], os.path.join(a.out, "g1-off"))
        _, s_on = compare_dirs(on_dirs[0], on_dirs[1], os.path.join(a.out, "g1-on"))
        result["G1"] = {"pass": identical(s_off) and identical(s_on), "off": s_off["verdicts"], "on": s_on["verdicts"], "tuned_off": s_off["tuned"], "tuned_on": s_on["tuned"]}
        ok &= result["G1"]["pass"]
    _, s = compare_dirs(off[0], on_dirs[0], os.path.join(a.out, "g2"))
    expect = list_file(a.expect) if a.expect else None
    result["G2"] = dict(g2_verdict(s["changed_programs"], expect), detail=s["detail"], tuned=s["tuned"])
    ok &= result["G2"]["pass"]
    result["pass"] = ok
    with open(os.path.join(a.out, "arms.json"), "w", encoding="utf-8") as f:
        json.dump(result, f, indent=1)
    log("G0 %s, G1 %s, G2 %s: C = %d programs (%s)" % (
        result.get("G0", {}).get("pass", "not run"), result.get("G1", {}).get("pass", "not run"), result["G2"]["pass"],
        result["G2"]["changed"], os.path.join(a.out, "g2", "changed.txt")))
    return 0 if ok else 1


def cmd_compare(a):
    _, s = compare_dirs(a.a, a.b, a.out)
    log("compare: %s; C = %d programs" % (s["verdicts"], len(s["changed_programs"])))
    return 0 if identical(s) else 1


def cmd_opdiff(a):
    with open(a.contract, encoding="utf-8") as f:
        contract = load_contract(f.read())
    changed = list_file(a.changed)
    off, on = dxil_files(a.off), dxil_files(a.on)
    pairs = [(n, off[n], on[n]) for n in sorted(set(off) & set(on)) if parse_name(n)[0] in changed and parse_name(n)[2] != "tuned"]
    os.makedirs(os.path.join(a.out, "json"), exist_ok=True)

    def one(pair):
        name, pa, pb = pair
        j = os.path.join(a.out, "json", name + ".json")
        code, timed_out = run_idle([sys.executable, "-I", a.opdiff] + opdiff_args(contract, pa, pb, j), None, j + ".log", a.timeout)
        verdict = "TIMEOUT" if timed_out else "ERROR"
        if not timed_out and os.path.exists(j):
            with open(j, encoding="utf-8") as f:
                verdict = json.load(f).get("verdict", "ERROR")
        return name, parse_name(name)[0], verdict, code, opdiff_pass(contract, verdict, code)

    with Lock(a.lock, a.lock_timeout):
        wait_game()
        with ThreadPoolExecutor(max_workers=a.procs) as pool:
            rows = list(pool.map(one, pairs))
    with open(os.path.join(a.out, "opdiff.tsv"), "w", encoding="utf-8", newline="\n") as f:
        f.write("file\tprogram\tverdict\texit\tpass\n")
        for r in rows:
            f.write("%s\t%s\t%s\t%d\t%s\n" % (r[0], r[1], r[2], r[3], "PASS" if r[4] else "FAIL"))
    passed = passed_set([{"program": r[1], "pass": "PASS" if r[4] else "FAIL"} for r in rows], "program", lambda r: r["pass"] == "PASS")
    g2 = g2_verdict(changed, contract["expect"])
    summary = {"contract": contract["name"], "pairs": len(rows), "passed_programs": len(passed), "failed": [r[0] for r in rows if not r[4]], "G2": g2}
    with open(os.path.join(a.out, "opdiff.json"), "w", encoding="utf-8") as f:
        json.dump(summary, f, indent=1)
    log("G3 %s: %d pairs, %d failed" % (contract["name"], len(rows), len(summary["failed"])))
    return 0 if not summary["failed"] and g2["pass"] else 1


def cmd_sweep(a):
    on = env_pairs(a.on)
    progs = list_file(a.changed) if a.changed else None
    if a.sample:
        names = sorted({n.split(".")[0] for n in os.listdir(a.save) if n.endswith(".cdxil")})
        if progs:
            names = sorted(set(names) & set(progs))
        progs = sorted(random.Random(a.seed).sample(names, min(a.sample, len(names))))
    if not progs:
        raise SystemExit("sweep: give --changed (C) and/or --sample N")
    inp = os.path.join(a.out, "input")
    cmd_input(argparse.Namespace(save=a.save, out=inp, list=",".join(progs)))
    report = os.path.join(a.out, "pipelines.tsv")
    cmd = [a.cmac, "translate", inp, "--host", a.host, "--pipelines", "--pipeline-report", report, "--jobs", str(a.jobs), "--load-report", os.path.join(a.out, "load.tsv")]
    if a.dry_run:
        log("dry run: " + " ".join(cmd))
        return 0
    with Lock(a.lock, a.lock_timeout):
        t0 = time.time()
        env = arm_env(dict(os.environ), on, bool(on), a.off_key or ())
        code, timed_out = run_idle(cmd, env, os.path.join(a.out, "sweep.log"), a.timeout)
        wall = time.time() - t0
    with open(report, encoding="utf-8") as f:
        r = read_pipeline_report(f.read())
    v = dict(sweep_verdict(r, code, timed_out), wall_s=round(wall, 1), programs=len(progs), refused_list=r["refused"], open_list=r["open"], slowest=r["slowest"],
             swept=progs, switch=env.get(SWITCH))
    with open(os.path.join(a.out, "sweep.json"), "w", encoding="utf-8") as f:
        json.dump(v, f, indent=1)
    log("G6 %s: %d made, %d refused, %d left open, %.0f s" % ("PASS" if v["pass"] else "FAIL", v["made"], v["refused"], v["open"], wall))
    return 0 if v["pass"] else 1


def cmd_rung(a):
    changed = list_file(a.changed)
    g3 = passed_set(read_tsv(a.opdiff), "program", lambda r: r.get("pass") == "PASS") if a.opdiff else None
    g5 = None
    if a.rga:
        rows = read_tsv(a.rga)
        g5 = (passed_set(rows, "program", lambda r: r.get("verdict", "").startswith("PASS")),
              {h for r in rows if r.get("verdict", "") == "FAIL" for h in re.split(r"[+\s]", r.get("program", "")) if HASH.match(h)})
    g6 = None
    if a.sweep:
        with open(a.sweep, encoding="utf-8") as f:
            s = json.load(f)
        g6 = g6_passed(s)
    g7 = set(list_file(a.twin)) if a.twin else None
    refs = [{n.split(".")[0] for n in os.listdir(d) if n.endswith(".cdxil")} for d in (a.refs or [])]
    r = rungs(a.target.lower() if a.target else None, changed, g3, g5, g6, g7, list_file(a.hot), refs)
    os.makedirs(a.out, exist_ok=True)
    for k in ("1", "2", "3", "4"):
        with open(os.path.join(a.out, "rung%s.txt" % k), "w", encoding="utf-8", newline="\n") as f:
            f.write("# rung %s: %d programs (CMAC_AMD_OVERHAUL=@<this file>)\n" % (k, len(r[k])))
            f.writelines(h + "\n" for h in r[k])
    with open(os.path.join(a.out, "rung4.rs"), "w", encoding="utf-8", newline="\n") as f:
        f.write(rust_table(r["4"]))
    with open(os.path.join(a.out, "rungs.json"), "w", encoding="utf-8") as f:
        json.dump(r, f, indent=1)
    log("rungs: 1 %d, 2 %d, 3 %d, 4 %d (%d left out: not in every reference save)" % (len(r["1"]), len(r["2"]), len(r["3"]), len(r["4"]), len(r["4_left_out_not_in_every_ref"])))
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)

    def common(s, lock=True):
        s.add_argument("--out", required=True)
        if lock:
            s.add_argument("--lock", help="the shared lock file (required unless --no-lock)")
            s.add_argument("--no-lock", action="store_true")
            s.add_argument("--lock-timeout", type=int, default=3600)

    s = sub.add_parser("input")
    s.add_argument("--save", required=True)
    s.add_argument("--list")
    common(s, lock=False)
    s.set_defaults(fn=cmd_input)

    s = sub.add_parser("arms")
    s.add_argument("--cmac", required=True)
    s.add_argument("--input", required=True, help="a folder of containers alone (see `input`)")
    s.add_argument("--host", default="amd-rdna3")
    s.add_argument("--on", action="append", help="KEY=VALUE set in the on arms only")
    s.add_argument("--jobs", type=int, default=4)
    s.add_argument("--no-determinism", action="store_true", help="skip the --jobs 1 arms (G1)")
    s.add_argument("--off-from", help="an earlier run's out folder: its off arms are reused")
    s.add_argument("--ref", help="the reference save (G0)")
    s.add_argument("--expect", help="the programs the design predicts in C (G2)")
    s.add_argument("--dry-run", action="store_true")
    common(s)
    s.set_defaults(fn=cmd_arms)

    s = sub.add_parser("compare")
    s.add_argument("a")
    s.add_argument("b")
    common(s, lock=False)
    s.set_defaults(fn=cmd_compare)

    s = sub.add_parser("opdiff")
    s.add_argument("--off", required=True)
    s.add_argument("--on", required=True)
    s.add_argument("--changed", required=True)
    s.add_argument("--contract", required=True)
    s.add_argument("--opdiff", required=True, help="opdiff.py")
    s.add_argument("--procs", type=int, default=3)
    s.add_argument("--timeout", type=int, default=600, help="seconds per pair")
    common(s)
    s.set_defaults(fn=cmd_opdiff)

    s = sub.add_parser("sweep")
    s.add_argument("--cmac", required=True)
    s.add_argument("--save", required=True, help="the shader save holding the containers")
    s.add_argument("--changed")
    s.add_argument("--sample", type=int)
    s.add_argument("--seed", type=int, default=1)
    s.add_argument("--host", default="amd-rdna3")
    s.add_argument("--on", action="append")
    s.add_argument("--off-key", action="append", help="a key removed from the environment too (%s always is)" % SWITCH)
    s.add_argument("--jobs", type=int, default=4)
    s.add_argument("--timeout", type=int, default=3600, help="seconds for the whole sweep (a hang)")
    s.add_argument("--dry-run", action="store_true")
    common(s)
    s.set_defaults(fn=cmd_sweep)

    s = sub.add_parser("rung")
    s.add_argument("--changed", required=True)
    s.add_argument("--target")
    s.add_argument("--opdiff", help="opdiff.tsv (G3)")
    s.add_argument("--rga", help="rga_notworse rows.tsv (G5)")
    s.add_argument("--sweep", help="sweep.json (G6)")
    s.add_argument("--twin", help="the programs the on-card twin passed (G7)")
    s.add_argument("--hot", help="the hot programs")
    s.add_argument("--refs", nargs="*", help="every reference save (rung 4)")
    s.add_argument("--out", required=True)
    s.set_defaults(fn=cmd_rung)

    a = p.parse_args(argv)
    if hasattr(a, "lock") and not a.lock and not a.no_lock and not getattr(a, "dry_run", False):
        p.error("--lock FILE (the shared lock) or --no-lock")
    if getattr(a, "no_lock", False):
        a.lock = None
    try:
        return a.fn(a)
    except (OSError, ValueError) as e:
        print("error:", e, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
