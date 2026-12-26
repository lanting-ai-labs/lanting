//! Daily run quota (`LANTING_QUOTA_MAX_RUNS_PER_DAY`).
//!
//! The quota is a plain per-space limit on the number of runs recorded in
//! `usage_records` during one UTC day. `0` (the default) means unlimited, so a
//! deployment that does not set the variable behaves exactly like M0.
//!
//! The check happens in two places:
//!
//! * the gateway, before a run is created (`POST /sessions/{id}/runs` answers
//!   `429 quota_exceeded` when the space is already at its limit);
//! * the worker, before it claims the next queued run, so a run that slipped
//!   in through a race is not executed either.
//!
//! Both use [`Quota::day_window`] to agree on what "today" means: the UTC day
//! that contains `now`.

use chrono::{DateTime, Duration, Utc};

/// Environment variable holding the daily run limit.
pub const ENV_QUOTA_MAX_RUNS_PER_DAY: &str = "LANTING_QUOTA_MAX_RUNS_PER_DAY";

/// The daily run limit of one space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quota {
    max_runs_per_day: u64,
}

impl Quota {
    /// No limit (`LANTING_QUOTA_MAX_RUNS_PER_DAY` unset or `0`).
    pub const fn unlimited() -> Self {
        Self {
            max_runs_per_day: 0,
        }
    }

    /// A limit of `max_runs_per_day` runs per UTC day; `0` is unlimited.
    pub const fn new(max_runs_per_day: u64) -> Self {
        Self { max_runs_per_day }
    }

    /// Reads `LANTING_QUOTA_MAX_RUNS_PER_DAY` from the process environment.
    ///
    /// A missing, empty or unparsable value means unlimited (with a warning
    /// for the unparsable case), never a startup failure.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Same as [`from_env`](Self::from_env), with an injectable lookup so the
    /// parsing can be tested without touching the process environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        Self::from_raw(lookup(ENV_QUOTA_MAX_RUNS_PER_DAY).as_deref())
    }

    /// Parses a raw value; see [`from_env`](Self::from_env).
    pub fn from_raw(raw: Option<&str>) -> Self {
        match raw.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => match value.parse::<u64>() {
                Ok(limit) => Self::new(limit),
                Err(_) => {
                    tracing::warn!(
                        value = %value,
                        "ignoring an invalid {ENV_QUOTA_MAX_RUNS_PER_DAY}; the daily quota stays unlimited"
                    );
                    Self::unlimited()
                }
            },
            None => Self::unlimited(),
        }
    }

    /// The configured limit; `0` means unlimited.
    pub const fn max_runs_per_day(&self) -> u64 {
        self.max_runs_per_day
    }

    /// Whether the quota is disabled.
    pub const fn is_unlimited(&self) -> bool {
        self.max_runs_per_day == 0
    }

    /// Whether `runs_today` runs already exhaust the quota.
    pub const fn exceeded(&self, runs_today: i64) -> bool {
        !self.is_unlimited() && runs_today >= self.max_runs_per_day as i64
    }

    /// The `[from, to)` window of the current UTC day.
    pub fn today() -> (DateTime<Utc>, DateTime<Utc>) {
        Self::day_window(Utc::now())
    }

    /// The `[from, to)` window of the UTC day containing `now`.
    ///
    /// The gateway and the worker both derive their count from this window, so
    /// they always agree on which runs count as "today".
    pub fn day_window(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
        let start = now
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .expect("midnight is a valid time")
            .and_utc();

        (start, start + Duration::days(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timestamp(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(seconds, 0).unwrap()
    }

    #[test]
    fn the_default_is_unlimited() {
        let quota = Quota::from_lookup(|_| None);
        assert_eq!(quota, Quota::unlimited());
        assert!(quota.is_unlimited());
        assert_eq!(quota.max_runs_per_day(), 0);
        assert!(!quota.exceeded(1_000_000));
    }

    #[test]
    fn zero_and_empty_mean_unlimited() {
        assert!(Quota::from_raw(Some("0")).is_unlimited());
        assert!(Quota::from_raw(Some("  ")).is_unlimited());
        assert!(Quota::from_raw(None).is_unlimited());
    }

    #[test]
    fn a_positive_value_limits_the_day() {
        let quota =
            Quota::from_lookup(|key| (key == ENV_QUOTA_MAX_RUNS_PER_DAY).then(|| " 3 ".to_owned()));

        assert_eq!(quota.max_runs_per_day(), 3);
        assert!(!quota.is_unlimited());
        assert!(!quota.exceeded(0));
        assert!(!quota.exceeded(2));
        assert!(quota.exceeded(3));
        assert!(quota.exceeded(4));
    }

    #[test]
    fn an_unparsable_value_falls_back_to_unlimited() {
        assert!(Quota::from_raw(Some("many")).is_unlimited());
        assert!(Quota::from_raw(Some("-1")).is_unlimited());
    }

    #[test]
    fn the_day_window_covers_one_utc_day() {
        // 2023-11-14T22:13:20Z
        let now = timestamp(1_700_000_000);
        let (from, to) = Quota::day_window(now);

        assert_eq!(from.to_string(), "2023-11-14 00:00:00 UTC");
        assert_eq!(to.to_string(), "2023-11-15 00:00:00 UTC");
        assert!(from <= now && now < to);
        assert_eq!(to - from, Duration::days(1));

        // Midnight belongs to the new day.
        let (from, to) = Quota::day_window(from);
        assert_eq!(to - from, Duration::days(1));
        assert_eq!(from.to_string(), "2023-11-14 00:00:00 UTC");
    }
}
