use super::{Touch, fold_touches, front_spans, join_keys};

/// Random submissions of lists (refreshes and shaders' writes of a few
/// copies, new parts now and then): each list folded on its own and the
/// folds joined in order give what the whole submission's touches give,
/// span for span, in the same order (renderer port #6's planning).
#[test]
fn lists_folded_apart_and_joined_give_the_submissions_spans() {
    let mut seed = 0x9e37_79b9_u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for _ in 0..3000 {
        let lists = 1 + next(8);
        let copies = 1 + next(6);
        let mut parts = Vec::new();
        let mut whole: Vec<Touch> = Vec::new();
        let mut folds = Vec::new();
        for n in 0..lists {
            if n > 0 && next(4) == 0 {
                parts.push(n);
                whole.push(Touch::Part);
            }
            let mut mine: Vec<Touch> = Vec::new();
            for _ in 0..next(12) {
                let key = 0x1000 * (1 + next(copies));
                if next(5) == 0 {
                    mine.push(Touch::Write(key));
                    whole.push(Touch::Write(key));
                } else {
                    let from = next(100);
                    let to = from + 1 + next(50);
                    mine.push(Touch::Refresh(key, from, to));
                    whole.push(Touch::Refresh(key, from, to));
                }
            }
            folds.push(fold_touches(mine.into_iter()));
        }
        let want = front_spans(whole.into_iter());
        let got = join_keys(folds.iter().map(|f| f.as_slice()), &parts);
        assert_eq!(got, want, "parts {parts:?}");
    }
}
