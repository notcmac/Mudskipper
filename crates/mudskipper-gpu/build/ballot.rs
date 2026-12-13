//! The second ballot of a wave's slot reservation, taken from the first
//! (`build.rs`, 2026-12-13; ported from vodka, GPL-3.0, which fixed the
//! same pattern in four shadow programs after larpcity/larp #3958).
//!
//! The translations reserve records in a buffer the console's way: every
//! lane ballots (`uint4 _A = WaveActiveBallot(p);`), the wave's first lane
//! adds the count to the buffer's counter in an `if` (`.InterlockedAdd(`),
//! and after the branch each lane ballots again (`uint4 _B =
//! WaveActiveBallot(p);`, or `WaveActiveBallot(p).x` inside an expression)
//! to count the lanes before it and read the first lane's base
//! (`WaveReadLaneAt(base, firstbitlow(mask))`). dxc -O3 may move that second
//! ballot into both arms of the branch, where each arm's lanes ballot
//! alone: the first lane's bit is then missing from the others' count, two
//! lanes write the same record and the wave's last reserved record is
//! never written. The mask of the first ballot is the same value (the same
//! lanes are active again at the join and the predicate is unchanged), so
//! the second is replaced by it: `uint4 _B = _A;`, `_A.x`. The shared
//! sources already carry this in the four programs vodka fixed; [`SITES`]
//! names the programs of ours where it is done here, and how many ballots
//! each has to have replaced, so that a changed source fails the build
//! instead of silently keeping the bug.

/// The programs whose second ballots are taken from the first, and how
/// many each must have: the checkerboard shadow-ray trace (559d: the
/// shadow atlas's reservation, the sample slots and the denoiser records)
/// and the two programs of the same pattern (07c9, 4e81: the latter's
/// second ballot taken twice in one place).
pub const SITES: [(&str, usize); 3] = [
    ("559d9f0184e15fe3", 3),
    ("07c93bfb77fecebb", 2),
    ("4e816e1ef600ddcf", 4),
];

/// The note left on each line changed (on that line, so lines stay where they were).
const NOTE: &str =
    " // (2026-12-13, build.rs: the ballot taken before the branch, larp#3958 as vodka fixed it)";

/// One first ballot: its variable, its predicate, its block's depth, and
/// what has been seen since.
struct First {
    var: String,
    predicate: String,
    names: Vec<String>,
    depth: i32,
    /// 0: before the counter's add; 1: the add seen in a nested block;
    /// 2: at the join after that branch; 3: past it (another branch began).
    phase: u8,
    /// A lane may have left (`return`, `break`, `continue`, `discard`) or
    /// the predicate was assigned again: the mask is not reused.
    spoiled: bool,
}

/// The predicate of `uint4 _N = WaveActiveBallot(p);` and `_N`.
fn ballot_def(body: &str) -> Option<(&str, &str)> {
    let rest = body.strip_prefix("uint4 ")?;
    let (var, rest) = rest.split_once(" = WaveActiveBallot(")?;
    let predicate = rest.strip_suffix(");")?;
    let plain =
        var.starts_with('_') && var.len() > 1 && var[1..].bytes().all(|b| b.is_ascii_digit());
    let balanced = predicate.chars().try_fold(0i32, |d, c| match c {
        '(' => Some(d + 1),
        ')' if d == 0 => None,
        ')' => Some(d - 1),
        _ => Some(d),
    }) == Some(0);
    (plain && balanced).then_some((var, predicate))
}

/// The names a predicate reads (identifiers that are not `true`/`false`).
fn names(predicate: &str) -> Vec<String> {
    predicate
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| {
            !w.is_empty()
                && !w.starts_with(|c: char| c.is_ascii_digit())
                && !matches!(*w, "true" | "false")
        })
        .map(str::to_owned)
        .collect()
}

/// Whether `body` assigns `name` (`name = `, `name += ` and the like).
fn assigns(body: &str, name: &str) -> bool {
    body.strip_prefix(name).is_some_and(|r| {
        let r = r.trim_start();
        [
            "=", "+=", "-=", "*=", "/=", "|=", "&=", "^=", "<<=", ">>=", "%=",
        ]
        .iter()
        .any(|op| r.starts_with(op) && !r.starts_with("=="))
    })
}

/// Whether a lane may leave the block here.
fn exits(body: &str) -> bool {
    body.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| matches!(w, "return" | "break" | "continue" | "discard"))
}

/// Whether `body` begins another branch or loop (or a block).
fn branches(body: &str) -> bool {
    body == "{"
        || [
            "if (",
            "if(",
            "else",
            "for (",
            "for(",
            "while (",
            "while(",
            "do",
            "switch (",
            "switch(",
            "[branch]",
            "[loop]",
            "[unroll]",
            "[flatten]",
        ]
        .iter()
        .any(|k| body.starts_with(k))
}

/// `text` with each second ballot of a reservation (see the module) taken
/// from the first, and how many were.
pub fn ballot_reused(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len() + 1024);
    let mut firsts: Vec<First> = Vec::new();
    let mut depth = 0i32;
    let mut n = 0;
    for line in text.split_inclusive('\n') {
        let body_end = line.trim_end_matches(['\r', '\n']);
        let end = &line[body_end.len()..];
        let body = body_end.trim();
        // Comments say nothing about the program.
        if body.starts_with("//") || body.is_empty() {
            out.push_str(line);
            continue;
        }
        // First ballots whose block has ended.
        while firsts.last().is_some_and(|f| f.depth > depth) {
            firsts.pop();
        }
        for f in firsts.iter_mut() {
            if f.depth < depth {
                if body.contains(".InterlockedAdd(") && f.phase < 2 {
                    f.phase = 1;
                }
                if exits(body) {
                    f.spoiled = true;
                }
            }
            if f.names.iter().any(|name| assigns(body, name)) {
                f.spoiled = true;
            }
        }
        let mut changed: Option<String> = None;
        if let Some(f) = firsts.last_mut().filter(|f| f.depth == depth) {
            if f.phase == 1 && !matches!(body, "{" | "}") && !body.starts_with("else") {
                f.phase = 2;
            } else if f.phase == 2 && branches(body) {
                f.phase = 3;
            }
            let ready = f.phase == 2 && !f.spoiled;
            match ballot_def(body) {
                Some((var, predicate)) if ready && predicate == f.predicate => {
                    let indent = &body_end[..body_end.len() - body_end.trim_start().len()];
                    changed = Some(format!("{indent}uint4 {var} = {};{NOTE}{end}", f.var));
                    n += 1;
                }
                Some(_) => {}
                None if ready => {
                    let inline = format!("WaveActiveBallot({}).x", f.predicate);
                    let k = body_end.matches(&inline).count();
                    if k > 0 {
                        changed = Some(format!(
                            "{}{NOTE}{end}",
                            body_end.replace(&inline, &format!("{}.x", f.var))
                        ));
                        n += k;
                    }
                }
                None => {}
            }
        }
        // A new first ballot (one not taken from another).
        if changed.is_none()
            && let Some((var, predicate)) = ballot_def(body)
        {
            if firsts.last().is_some_and(|f| f.depth == depth) {
                firsts.pop();
            }
            firsts.push(First {
                var: var.to_owned(),
                predicate: predicate.to_owned(),
                names: names(predicate),
                depth,
                phase: 0,
                spoiled: false,
            });
        }
        out.push_str(changed.as_deref().unwrap_or(line));
        depth += body.matches('{').count() as i32 - body.matches('}').count() as i32;
    }
    (out, n)
}

/// How many second ballots the program `name` must have taken from its
/// first ([`SITES`]); `None` for a program not named there.
pub fn expected(name: &str) -> Option<usize> {
    SITES.iter().find(|s| name.starts_with(s.0)).map(|s| s.1)
}
