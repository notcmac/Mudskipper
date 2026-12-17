//! 2026-12-17. Use physical high-performance cores for translation sizing.
//! Based on CMAC HLE placement's Windows core records. Do not change process
//! affinity, reserve SMT siblings, or guess topology on a multi-group host.
use std::sync::OnceLock;

pub(super) fn count(logical: usize) -> Option<usize> {
    static TRIAL: OnceLock<Option<usize>> = OnceLock::new();
    *TRIAL.get_or_init(|| {
        if std::env::var("CMAC_TRIAL_CORES").as_deref() != Ok("1") {
            return None;
        }
        let classes = native()?;
        let workers = limit(&classes, logical)?;
        tracing::info!(
            logical,
            physical = classes.len(),
            workers,
            "1.6 translator sizing"
        );
        Some(workers)
    })
}

fn limit(classes: &[u8], logical: usize) -> Option<usize> {
    let fastest = *classes.iter().max()?;
    let fast = classes.iter().filter(|&&c| c == fastest).count();
    // Leave one core of headroom on six-core hosts. Never increase the
    // normal limit when a container exposes only part of the processor.
    let available = if classes.len() <= 6 {
        fast.saturating_sub(1)
    } else {
        fast
    };
    Some(available.min((logical / 2).clamp(2, 8)).max(1))
}

#[cfg(windows)]
fn native() -> Option<Vec<u8>> {
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore,
    };
    let mut len = 0;
    // SAFETY: size query only. The second call receives a suitably aligned
    // buffer and can write no more than the length supplied by the first call.
    unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len)
    };
    if len == 0 || len > 1024 * 1024 {
        return None;
    }
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, words.as_mut_ptr().cast(), &mut len)
    } == 0
    {
        return None;
    }
    let bytes = words
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .take(len as usize)
        .collect::<Vec<_>>();
    parse(&bytes)
}
#[cfg(not(windows))]
fn native() -> Option<Vec<u8>> {
    None
}

#[cfg(any(windows, test))]
fn parse(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let size = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
        if size < 48
            || size > b.len()
            || b[..4] != [0; 4]
            || b[30..32] != [1, 0]
            || b[40..42] != [0, 0]
            || b[32..40] == [0; 8]
        {
            return None;
        }
        out.push(b[9]);
        b = &b[size..];
    }
    Some(out)
}

#[test]
fn no_sibling_double_count_or_multigroup_guess() {
    assert_eq!(limit(&[1; 6], 12), Some(5));
    assert_eq!(limit(&[1; 8], 16), Some(8));
    assert_eq!(limit(&[2, 2, 2, 2, 0, 0, 0, 0], 12), Some(4));
    assert_eq!(limit(&[], 4), None);
    let mut row = [0; 48];
    row[4] = 48;
    row[9] = 2;
    row[30] = 1;
    row[32] = 3;
    assert_eq!(parse(&row), Some(vec![2]));
    assert_eq!(parse(&row[..40]), None);
    row[40] = 1;
    assert_eq!(parse(&row), None);
}
