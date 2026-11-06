//! v1 Task 7 (D35): the real Europe/Sarajevo week an instant falls in.
//!
//! Ways it can fail, each covered below:
//! - The week turns at Monday 00:00 UTC instead of local time.
//! - Local time ignores daylight saving (CEST, UTC+2, from the last Sunday
//!   of March 01:00 UTC to the last Sunday of October 01:00 UTC), so a
//!   summer Monday starts an hour late.
//! - The switch days themselves are off by one hour.

use room_core::time::{Timestamp, sarajevo_week};

fn week(ts: &str) -> String {
    sarajevo_week(Timestamp::parse_rfc3339(ts).unwrap())
}

#[test]
fn winter_monday_starts_at_23_utc() {
    assert_eq!(week("2026-11-05T00:00:00.000Z"), "2026-11-02");
    assert_eq!(week("2026-11-08T22:59:59.999Z"), "2026-11-02");
    assert_eq!(week("2026-11-08T23:00:00.000Z"), "2026-11-09");
    assert_eq!(week("2026-11-09T12:00:00.000Z"), "2026-11-09");
}

#[test]
fn summer_monday_starts_at_22_utc() {
    assert_eq!(week("2026-07-12T21:59:59.999Z"), "2026-07-06");
    assert_eq!(week("2026-07-12T22:00:00.000Z"), "2026-07-13");
}

#[test]
fn dst_switch_sundays() {
    // 2027-03-28 is the last Sunday of March: CEST from 01:00 UTC, so the
    // next Monday starts at 22:00 UTC that evening.
    assert_eq!(week("2027-03-28T00:59:59.999Z"), "2027-03-22");
    assert_eq!(week("2027-03-28T21:59:59.999Z"), "2027-03-22");
    assert_eq!(week("2027-03-28T22:00:00.000Z"), "2027-03-29");
    // 2026-10-25 is the last Sunday of October: CET again from 01:00 UTC,
    // so the next Monday starts at 23:00 UTC.
    assert_eq!(week("2026-10-25T22:30:00.000Z"), "2026-10-19");
    assert_eq!(week("2026-10-25T23:00:00.000Z"), "2026-10-26");
    // A Sunday-to-Monday at the year's turn.
    assert_eq!(week("2026-12-31T23:00:00.000Z"), "2026-12-28");
    assert_eq!(week("2027-01-03T23:00:00.000Z"), "2027-01-04");
}
