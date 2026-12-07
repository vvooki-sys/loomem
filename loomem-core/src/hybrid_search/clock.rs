//! Injectable scoring time, isolated from operation reference dates.
use tracing::debug;

use super::HybridSearchEngine;
use crate::decay::DecayConfig;

#[derive(Default)]
pub(super) enum SearchClock {
    #[default]
    System,
    #[cfg(any(test, feature = "evaluation"))]
    /// Unix seconds.
    Fixed(i64),
}

impl SearchClock {
    fn timestamp(&self) -> i64 {
        match self {
            Self::System => crate::timefmt::now().0,
            #[cfg(any(test, feature = "evaluation"))]
            Self::Fixed(time) => *time,
        }
    }
}

impl HybridSearchEngine {
    /// Freeze scoring time (unix seconds) for reproducible evaluation; decay
    /// remains enabled.
    #[cfg(any(test, feature = "evaluation"))]
    pub fn with_fixed_time(config: crate::config::Config, time: i64) -> Self {
        Self {
            config,
            clock: SearchClock::Fixed(time),
        }
    }

    /// Compute time decay factor based on age and level-specific lambda
    pub(super) fn compute_time_decay(
        &self,
        timestamp: i64,
        level: i32,
        decay_config: &DecayConfig,
    ) -> f64 {
        let now = self.clock.timestamp();
        // A future timestamp has age 0, like the recency signal: never a boost.
        let age_seconds = now.saturating_sub(timestamp).max(0) as f64;

        // Select lambda based on level
        let lambda = match level {
            0 => decay_config.l0_lambda,
            _ => decay_config.l1_lambda,
        };

        // Exponential decay: e^(-lambda * age)
        // age is in seconds, so we normalize by dividing by 86400 (seconds per day)
        let age_days = age_seconds / 86400.0;
        let decay = (-lambda * age_days).exp();

        debug!(
            "Time decay: level={}, age_days={:.2}, lambda={}, decay={:.4}",
            level, age_days, lambda, decay
        );

        decay
    }
}

#[cfg(test)]
#[path = "future_decay_tests.rs"]
mod future_decay_tests;

#[cfg(all(test, feature = "evaluation"))]
mod tests {
    use super::*;

    #[test]
    fn fixed_clock_keeps_decay_enabled_and_identical_across_engines() {
        let time = 1_792_430_400;
        let config = crate::hybrid_search::tests::test_config();
        let first = HybridSearchEngine::with_fixed_time(config.clone(), time);
        let second = HybridSearchEngine::with_fixed_time(config.clone(), time);
        let yesterday = time - 86_400;
        let expected = (-config.search.decay.l0_lambda).exp();
        for _ in 0..3 {
            let decay = first.compute_time_decay(yesterday, 0, &config.search.decay);
            assert_eq!(decay, expected);
            assert_eq!(
                decay,
                second.compute_time_decay(yesterday, 0, &config.search.decay)
            );
            assert!(decay < 1.0);
        }
        assert_eq!(first.compute_time_decay(time, 0, &config.search.decay), 1.0);
    }
}
