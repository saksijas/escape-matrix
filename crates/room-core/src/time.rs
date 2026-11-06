//! Timestamps and the injected clock (plan Decision 3).

use std::fmt;
use std::sync::Mutex;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A UTC instant with millisecond precision, written as RFC 3339 with a `Z`
/// suffix and exactly three fraction digits (`2026-11-05T19:41:07.218Z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(DateTime<Utc>);

#[derive(Debug, thiserror::Error)]
#[error("not an RFC 3339 timestamp: {0}")]
pub struct TimestampError(String);

impl Timestamp {
    pub fn from_unix_millis(ms: i64) -> Option<Self> {
        DateTime::from_timestamp_millis(ms).map(Self)
    }

    pub fn unix_millis(&self) -> i64 {
        self.0.timestamp_millis()
    }

    /// Parses any RFC 3339 offset, converts to UTC and drops digits below a
    /// millisecond.
    pub fn parse_rfc3339(s: &str) -> Result<Self, TimestampError> {
        let t = DateTime::parse_from_rfc3339(s).map_err(|_| TimestampError(s.to_owned()))?;
        Self::from_unix_millis(t.timestamp_millis()).ok_or_else(|| TimestampError(s.to_owned()))
    }

    pub fn to_rfc3339(&self) -> String {
        self.0.to_rfc3339_opts(SecondsFormat::Millis, true)
    }

    pub fn checked_add_millis(self, ms: i64) -> Option<Self> {
        Self::from_unix_millis(self.unix_millis().checked_add(ms)?)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_rfc3339())
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_rfc3339())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse_rfc3339(&s).map_err(serde::de::Error::custom)
    }
}

/// The only source of "now". Stores, router, tools and engine take it by
/// injection; nothing else reads the system time.
pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;

    // v0 Task 6
    /// Whether this clock follows real time. A day loop waits out
    /// `min_day_seconds` only on a real clock; a fake one skips waiting.
    fn is_real_time(&self) -> bool {
        true
    }

    // Final review I1 (D39)
    /// A wait of `ms` on this clock. A real clock does nothing here (the
    /// caller sleeps in real time); a fake clock moves forward by `ms`, so
    /// a test sees the wait in the timestamps without sleeping.
    fn skip_millis(&self, _ms: i64) {}
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_millis(Utc::now().timestamp_millis())
            .expect("system time within chrono's range")
    }
}

/// Deterministic clock for tests: each `now()` returns the current instant,
/// then moves it forward by `step_ms`.
pub struct FakeClock {
    next: Mutex<Timestamp>,
    step_ms: i64,
}

impl FakeClock {
    pub fn new(start: Timestamp, step_ms: i64) -> Self {
        Self {
            next: Mutex::new(start),
            step_ms,
        }
    }

    pub fn advance_millis(&self, ms: i64) {
        let mut next = self.next.lock().expect("fake clock poisoned");
        *next = next.checked_add_millis(ms).expect("fake clock overflow");
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        let mut next = self.next.lock().expect("fake clock poisoned");
        let now = *next;
        *next = now
            .checked_add_millis(self.step_ms)
            .expect("fake clock overflow");
        now
    }

    // v0 Task 6
    fn is_real_time(&self) -> bool {
        false
    }

    // Final review I1
    fn skip_millis(&self, ms: i64) {
        self.advance_millis(ms);
    }
}

impl<C: Clock + ?Sized> Clock for &C {
    fn now(&self) -> Timestamp {
        (**self).now()
    }

    fn is_real_time(&self) -> bool {
        (**self).is_real_time()
    }

    fn skip_millis(&self, ms: i64) {
        (**self).skip_millis(ms)
    }
}

impl<C: Clock + ?Sized> Clock for std::sync::Arc<C> {
    fn now(&self) -> Timestamp {
        (**self).now()
    }

    fn is_real_time(&self) -> bool {
        (**self).is_real_time()
    }

    fn skip_millis(&self, ms: i64) {
        (**self).skip_millis(ms)
    }
}

// v1 Task 7 (design v1 §9 D35)
/// The real Europe/Sarajevo week `ts` falls in, named by its Monday's
/// local date (`2026-11-09`). A week starts at Monday 00:00 local time.
///
/// Sarajevo keeps the EU rule (in force since 1996): CET (UTC+1), and
/// CEST (UTC+2) from the last Sunday of March 01:00 UTC to the last Sunday
/// of October 01:00 UTC. `chrono-tz` is not in the offline crate cache, so
/// the rule is coded here; it is the whole of the zone's rule for any
/// instant this program can see.
pub fn sarajevo_week(ts: Timestamp) -> String {
    use chrono::{Datelike, Duration};
    let utc = ts.0;
    let offset_hours = if in_eu_summer_time(utc) { 2 } else { 1 };
    let local = (utc + Duration::hours(offset_hours)).date_naive();
    let monday = local - Duration::days(i64::from(local.weekday().num_days_from_monday()));
    monday.format("%Y-%m-%d").to_string()
}

// v1 Task 7
/// Whether EU summer time is in force at `utc`.
fn in_eu_summer_time(utc: DateTime<Utc>) -> bool {
    use chrono::Datelike;
    let year = utc.year();
    match (last_sunday_1am_utc(year, 3), last_sunday_1am_utc(year, 10)) {
        (Some(start), Some(end)) => utc >= start && utc < end,
        _ => false,
    }
}

// v1 Task 7
/// 01:00 UTC on the last Sunday of `month` in `year`.
fn last_sunday_1am_utc(year: i32, month: u32) -> Option<DateTime<Utc>> {
    use chrono::{Datelike, Duration, NaiveDate};
    let first_next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)?
    };
    let last = first_next - Duration::days(1);
    let sunday = last - Duration::days(i64::from(last.weekday().num_days_from_sunday()));
    Some(sunday.and_hms_opt(1, 0, 0)?.and_utc())
}
