//! How long it takes until a sample is heard that is handed over now.

/// Until the loudspeaker has said something about itself.
const USUAL: i64 = 60_000;
/// More than that is no loudspeaker, but a mistake.
const MOST: i64 = 1_000_000;

/// This sample was heard at that time, in billionths of a second.
#[derive(Clone, Copy)]
pub struct Heard {
    pub sample: i64,
    pub at: i64,
}

/// In microseconds, for the sample with the number `next`.
pub fn takes(heard: Option<Heard>, next: i64, now: i64) -> u32 {
    let us = heard.filter(|h| h.sample > 0 && h.at > 0).map_or(USUAL, |h| (next - h.sample) * 1_000_000 / i64::from(wunoo_core::Ear::HZ) - (now - h.at) / 1000);
    // After a change of loudspeakers it may count anew, and be wrong for a moment.
    u32::try_from(if (0..=MOST).contains(&us) { us } else { USUAL }).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_counts_from_what_was_heard_last() {
        // 4800 samples wait, and 20 ms ago the last one of them that was heard was heard.
        assert_eq!(takes(Some(Heard { sample: 48_000, at: 1_000_000_000 }), 52_800, 1_020_000_000), 80_000);
        assert_eq!(takes(None, 0, 5), 60_000);
        assert_eq!(takes(Some(Heard { sample: 0, at: 0 }), 960, 5), 60_000);
        assert_eq!(takes(Some(Heard { sample: 90_000, at: 1_000_000_000 }), 960, 1_000_000_000), 60_000);
    }
}
