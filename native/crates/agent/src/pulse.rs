const PERIOD_MS: u64 = 1200;
const MIN_ALPHA: f32 = 0.25;
const MAX_ALPHA: f32 = 1.0;

pub fn alpha(ms: u64) -> f32 {
    let phase = (ms % PERIOD_MS) as f64 / PERIOD_MS as f64;
    let wave = (phase * std::f64::consts::TAU).cos();
    let lo = MIN_ALPHA as f64;
    let hi = MAX_ALPHA as f64;
    let mid = (lo + hi) * 0.5;
    let amp = (hi - lo) * 0.5;
    (mid + amp * wave).clamp(lo, hi) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_MS: usize = 80;

    #[test]
    fn sampled_bounds() {
        for ms in (0..=PERIOD_MS * 2).step_by(SAMPLE_MS) {
            let a = alpha(ms);
            assert!(a.is_finite(), "{ms}: {a}");
            assert!((MIN_ALPHA..=MAX_ALPHA).contains(&a), "{ms}: {a}");
        }
        for ms in [0, 1, 79, 80, 599, 600, 601, 1199, 1200, 1201] {
            let a = alpha(ms);
            assert!(a.is_finite());
            assert!((MIN_ALPHA..=MAX_ALPHA).contains(&a));
        }
        assert!((alpha(0) - MAX_ALPHA).abs() < 1e-6);
        assert!((alpha(600) - MIN_ALPHA).abs() < 1e-6);
    }

    #[test]
    fn periodic() {
        for ms in (0..120_000u64).step_by(SAMPLE_MS) {
            assert_eq!(alpha(ms), alpha(ms + PERIOD_MS));
        }
        for ms in (0..PERIOD_MS).step_by(37) {
            assert_eq!(alpha(ms), alpha(ms + PERIOD_MS));
        }
        assert_eq!(
            alpha(u64::MAX - PERIOD_MS),
            alpha(u64::MAX)
        );
    }

    #[test]
    fn max_input() {
        let a = alpha(u64::MAX);
        assert!(a.is_finite());
        assert!((MIN_ALPHA..=MAX_ALPHA).contains(&a));
        assert_eq!(a, alpha(u64::MAX % PERIOD_MS));

        let aligned = u64::MAX - (u64::MAX % PERIOD_MS);
        assert_eq!(alpha(aligned), alpha(0));
    }
}
