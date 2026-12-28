//! Timezone-aware recurrence calculations for scheduled tasks.

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc, Weekday,
};
use chrono_tz::Tz;

/// Supported schedule recurrence kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleKind {
    /// Execute once at an absolute instant.
    Once,
    /// Execute every fixed number of minutes.
    Interval,
    /// Execute every local day at a wall-clock time.
    Daily,
    /// Execute Monday through Friday at a wall-clock time.
    Weekdays,
    /// Execute on selected ISO weekdays at a wall-clock time.
    Weekly,
    /// Execute monthly on a selected day, clamped to the month's final day.
    Monthly,
    /// Execute only when an authenticated webhook call arrives.
    Webhook,
}

impl ScheduleKind {
    /// Parses the stable API/database name.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "once" => Some(Self::Once),
            "interval" => Some(Self::Interval),
            "daily" => Some(Self::Daily),
            "weekdays" => Some(Self::Weekdays),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            "webhook" => Some(Self::Webhook),
            _ => None,
        }
    }

    /// Stable API/database name.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Interval => "interval",
            Self::Daily => "daily",
            Self::Weekdays => "weekdays",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Webhook => "webhook",
        }
    }
}

/// Fully validated schedule fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleSpec {
    /// Recurrence kind.
    pub kind: ScheduleKind,
    /// IANA timezone name.
    pub timezone: String,
    /// Fixed interval for [`ScheduleKind::Interval`].
    pub interval_minutes: Option<i32>,
    /// Local wall-clock time for recurring schedules.
    pub run_time: Option<NaiveTime>,
    /// ISO weekdays (1=Monday, 7=Sunday) for weekly schedules.
    pub weekdays: Vec<u8>,
    /// Day of month for monthly schedules.
    pub day_of_month: Option<u8>,
    /// Absolute instant for one-time schedules.
    pub run_at: Option<DateTime<Utc>>,
}

/// Parses and validates an IANA timezone name.
pub fn parse_timezone(name: &str) -> Result<Tz, String> {
    name.trim()
        .parse::<Tz>()
        .map_err(|_| format!("unknown IANA timezone `{name}`"))
}

/// Validates a schedule and returns normalized ISO weekdays.
pub fn validate_schedule(spec: &ScheduleSpec) -> Result<(), String> {
    parse_timezone(&spec.timezone)?;
    match spec.kind {
        ScheduleKind::Once => {
            if spec.run_at.is_none() {
                return Err("one-time tasks require run_at".to_owned());
            }
        }
        ScheduleKind::Interval => {
            if !spec
                .interval_minutes
                .is_some_and(|minutes| (5..=525_600).contains(&minutes))
            {
                return Err("interval_minutes must be between 5 and 525600".to_owned());
            }
        }
        ScheduleKind::Daily | ScheduleKind::Weekdays => {
            if spec.run_time.is_none() {
                return Err("recurring tasks require run_time in HH:MM format".to_owned());
            }
        }
        ScheduleKind::Weekly => {
            if spec.run_time.is_none() {
                return Err("weekly tasks require run_time in HH:MM format".to_owned());
            }
            if spec.weekdays.is_empty() || spec.weekdays.iter().any(|day| !(1..=7).contains(day)) {
                return Err("weekly tasks require weekdays between 1 and 7".to_owned());
            }
        }
        ScheduleKind::Monthly => {
            if spec.run_time.is_none() {
                return Err("monthly tasks require run_time in HH:MM format".to_owned());
            }
            if !spec.day_of_month.is_some_and(|day| (1..=31).contains(&day)) {
                return Err("monthly tasks require day_of_month between 1 and 31".to_owned());
            }
        }
        ScheduleKind::Webhook => {
            if spec.interval_minutes.is_some()
                || spec.run_time.is_some()
                || !spec.weekdays.is_empty()
                || spec.day_of_month.is_some()
                || spec.run_at.is_some()
            {
                return Err("webhook tasks do not accept schedule fields".to_owned());
            }
        }
    }
    Ok(())
}

/// Computes the first run strictly after `after`.
pub fn next_run_after(
    spec: &ScheduleSpec,
    after: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, String> {
    validate_schedule(spec)?;
    match spec.kind {
        ScheduleKind::Once => Ok(spec.run_at.filter(|run_at| *run_at > after)),
        ScheduleKind::Interval => Ok(Some(
            after + Duration::minutes(i64::from(spec.interval_minutes.unwrap_or(5))),
        )),
        ScheduleKind::Daily => Ok(next_daily(spec, after, |_| true)),
        ScheduleKind::Weekdays => Ok(next_daily(spec, after, |weekday| {
            matches!(
                weekday,
                Weekday::Mon | Weekday::Tue | Weekday::Wed | Weekday::Thu | Weekday::Fri
            )
        })),
        ScheduleKind::Weekly => {
            let selected = spec.weekdays.clone();
            Ok(next_daily(spec, after, |weekday| {
                selected
                    .iter()
                    .any(|day| u32::from(*day) == weekday.number_from_monday())
            }))
        }
        ScheduleKind::Monthly => Ok(next_monthly(spec, after)),
        ScheduleKind::Webhook => Ok(None),
    }
}

fn next_daily<F>(spec: &ScheduleSpec, after: DateTime<Utc>, matches_day: F) -> Option<DateTime<Utc>>
where
    F: Fn(Weekday) -> bool,
{
    let tz = parse_timezone(&spec.timezone).ok()?;
    let run_time = spec.run_time?;
    let mut date = after.with_timezone(&tz).date_naive();
    for _ in 0..370 {
        if matches_day(date.weekday())
            && let Some(candidate) = resolve_local(tz, date, run_time)
            && candidate > after
        {
            return Some(candidate);
        }
        date = date.succ_opt()?;
    }
    None
}

fn next_monthly(spec: &ScheduleSpec, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let tz = parse_timezone(&spec.timezone).ok()?;
    let run_time = spec.run_time?;
    let day = u32::from(spec.day_of_month?);
    let local = after.with_timezone(&tz);
    let start_month = local.year() * 12 + i32::try_from(local.month0()).ok()?;
    for offset in 0..24 {
        let total = start_month + offset;
        let year = total.div_euclid(12);
        let month = u32::try_from(total.rem_euclid(12) + 1).ok()?;
        let date = NaiveDate::from_ymd_opt(year, month, day.min(days_in_month(year, month)))?;
        if let Some(candidate) = resolve_local(tz, date, run_time)
            && candidate > after
        {
            return Some(candidate);
        }
    }
    None
}

fn resolve_local(tz: Tz, date: NaiveDate, time: NaiveTime) -> Option<DateTime<Utc>> {
    match tz.from_local_datetime(&date.and_time(time)) {
        LocalResult::Single(value) => Some(value.with_timezone(&Utc)),
        LocalResult::Ambiguous(first, second) => Some(first.min(second).with_timezone(&Utc)),
        LocalResult::None => None,
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let first_next =
        NaiveDate::from_ymd_opt(next_year, next_month, 1).expect("valid calendar month");
    (first_next - NaiveDate::from_ymd_opt(year, month, 1).expect("valid calendar month")).num_days()
        as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: ScheduleKind, timezone: &str) -> ScheduleSpec {
        ScheduleSpec {
            kind,
            timezone: timezone.to_owned(),
            interval_minutes: None,
            run_time: None,
            weekdays: Vec::new(),
            day_of_month: None,
            run_at: None,
        }
    }

    #[test]
    fn daily_schedule_rolls_to_the_next_local_day() {
        let mut daily = spec(ScheduleKind::Daily, "Asia/Shanghai");
        daily.run_time = NaiveTime::from_hms_opt(9, 0, 0);
        let after = DateTime::parse_from_rfc3339("2026-01-01T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next = next_run_after(&daily, after).unwrap().unwrap();
        assert_eq!(next.to_rfc3339(), "2026-01-02T01:00:00+00:00");
    }

    #[test]
    fn weekly_schedule_skips_unselected_days() {
        let mut weekly = spec(ScheduleKind::Weekly, "UTC");
        weekly.run_time = NaiveTime::from_hms_opt(10, 30, 0);
        weekly.weekdays = vec![1, 5];
        let after = DateTime::parse_from_rfc3339("2026-01-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next = next_run_after(&weekly, after).unwrap().unwrap();
        assert_eq!(next.to_rfc3339(), "2026-01-02T10:30:00+00:00");
    }

    #[test]
    fn monthly_schedule_clamps_to_the_last_day() {
        let mut monthly = spec(ScheduleKind::Monthly, "UTC");
        monthly.run_time = NaiveTime::from_hms_opt(8, 0, 0);
        monthly.day_of_month = Some(31);
        let after = DateTime::parse_from_rfc3339("2026-02-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next = next_run_after(&monthly, after).unwrap().unwrap();
        assert_eq!(next.to_rfc3339(), "2026-02-28T08:00:00+00:00");
    }

    #[test]
    fn webhook_tasks_have_no_next_run_and_reject_schedule_fields() {
        let webhook = spec(ScheduleKind::Webhook, "UTC");
        validate_schedule(&webhook).unwrap();
        assert!(next_run_after(&webhook, Utc::now()).unwrap().is_none());

        let mut invalid = webhook;
        invalid.interval_minutes = Some(60);
        assert!(validate_schedule(&invalid).is_err());
    }
}
