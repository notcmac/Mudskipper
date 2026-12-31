//! The words the overlay's corner panels share (plan UI-8b, made 2026-12-07).

/// The recording's mark: "REC 01:23" after `seconds`.
pub fn rec_text(seconds: u64) -> String {
    format!("REC {:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_reads_minutes_and_seconds() {
        assert_eq!(rec_text(83), "REC 01:23");
        assert_eq!(rec_text(0), "REC 00:00");
    }
}
