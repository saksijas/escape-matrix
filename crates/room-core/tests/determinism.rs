//! Clock, ids, timestamps and canonical JSON (plan Decision 3).
//!
//! Ways they can fail, each covered below:
//! - Timestamps keep sub-millisecond digits or a local offset, so two
//!   writers format the same instant differently.
//! - The fake clock does not advance predictably, so goldens drift.
//! - Fake ids share one counter across prefixes, or wrap at 9999.
//! - Real ids are not time-ordered, or collide within one millisecond.
//! - Map keys come out in insertion order (serde_json `preserve_order`
//!   enabled by some dependency), so output depends on build order.
//! - A NaN or infinity slips into JSON (serde_json silently writes `null`).
//! - f32 embeddings change by one ulp through a JSON round trip.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread;

use room_core::id::{IdGen, SeqIdGen, UlidGen, prefix};
use room_core::json::{Embedding, Finite, to_canonical_string};
use room_core::time::{Clock, FakeClock, SystemClock, Timestamp};
use serde::Serialize;

fn ts(s: &str) -> Timestamp {
    Timestamp::parse_rfc3339(s).unwrap()
}

#[test]
fn timestamp_is_utc_millis_with_z() {
    let t = ts("2026-11-05T20:41:07.218+01:00");
    assert_eq!(t.to_rfc3339(), "2026-11-05T19:41:07.218Z");
    assert_eq!(
        ts("2026-11-05T19:41:07.2189Z").to_rfc3339(),
        "2026-11-05T19:41:07.218Z"
    );
    assert_eq!(
        ts("2026-11-05T19:41:07Z").to_rfc3339(),
        "2026-11-05T19:41:07.000Z"
    );
    assert!(Timestamp::parse_rfc3339("yesterday").is_err());
}

#[test]
fn timestamp_serde_round_trip_and_order() {
    let a = ts("2026-11-05T19:41:07.218Z");
    let b = a.checked_add_millis(1).unwrap();
    assert!(a < b);
    assert_eq!(b.unix_millis() - a.unix_millis(), 1);
    let json = serde_json::to_string(&a).unwrap();
    assert_eq!(json, "\"2026-11-05T19:41:07.218Z\"");
    assert_eq!(serde_json::from_str::<Timestamp>(&json).unwrap(), a);
    assert_eq!(Timestamp::from_unix_millis(a.unix_millis()), Some(a));
}

#[test]
fn system_clock_has_millisecond_precision() {
    let now = SystemClock.now();
    let s = now.to_rfc3339();
    assert_eq!(s.len(), "2026-11-05T19:41:07.218Z".len(), "{s}");
    assert!(s.ends_with('Z'));
    assert_eq!(Timestamp::from_unix_millis(now.unix_millis()), Some(now));
}

#[test]
fn fake_clock_steps_by_fixed_amount() {
    let start = ts("2026-11-05T19:00:00.000Z");
    let clock = FakeClock::new(start, 1000);
    assert_eq!(clock.now(), start);
    assert_eq!(clock.now().to_rfc3339(), "2026-11-05T19:00:01.000Z");
    clock.advance_millis(60_000);
    assert_eq!(clock.now().to_rfc3339(), "2026-11-05T19:01:02.000Z");
    let frozen = FakeClock::new(start, 0);
    assert_eq!(frozen.now(), frozen.now());
}

#[test]
fn clock_and_idgen_are_shareable_across_threads() {
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(ts("2026-11-05T19:00:00Z"), 1));
    let ids: Arc<dyn IdGen> = Arc::new(SeqIdGen::new());
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let (clock, ids) = (clock.clone(), ids.clone());
            thread::spawn(move || {
                (0..25)
                    .map(|_| (clock.now(), ids.next_id(prefix::EVENT)))
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut all: Vec<_> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    all.sort();
    all.dedup_by(|a, b| a.1 == b.1);
    assert_eq!(all.len(), 100, "ids collided across threads");
}

#[test]
fn seq_ids_count_per_prefix_without_wrapping() {
    let ids = SeqIdGen::new();
    assert_eq!(ids.next_id(prefix::EVENT), "evt_0001");
    assert_eq!(ids.next_id(prefix::EVENT), "evt_0002");
    assert_eq!(ids.next_id(prefix::MEMORY), "mem_0001");
    for _ in 3..10_000 {
        ids.next_id(prefix::EVENT);
    }
    assert_eq!(ids.next_id(prefix::EVENT), "evt_10000");
}

#[test]
fn ulid_ids_are_prefixed_and_time_ordered() {
    let clock = Arc::new(FakeClock::new(ts("2026-11-05T19:00:00Z"), 0));
    let ids = UlidGen::new(clock.clone());
    let a = ids.next_id(prefix::EVENT);
    let b = ids.next_id(prefix::EVENT); // same millisecond
    clock.advance_millis(5);
    let c = ids.next_id(prefix::EVENT);
    for id in [&a, &b, &c] {
        let ulid = id.strip_prefix("evt_").unwrap();
        assert_eq!(ulid.len(), 26, "{id}");
        assert!(
            ulid.chars()
                .all(|ch| ch.is_ascii_digit() || ch.is_ascii_uppercase())
        );
    }
    assert!(a < b && b < c, "{a} {b} {c}");
}

#[derive(Serialize)]
struct Ordered {
    zeta: u32,
    alpha: u32,
    map: BTreeMap<String, u32>,
    value: serde_json::Value,
}

#[test]
fn canonical_json_is_compact_with_stable_key_order() {
    let mut value = serde_json::Map::new();
    value.insert("b".into(), 1.into());
    value.insert("a".into(), 2.into());
    let v = Ordered {
        zeta: 1,
        alpha: 2,
        map: [("y".to_owned(), 1), ("x".to_owned(), 2)].into(),
        value: value.into(),
    };
    let s = to_canonical_string(&v).unwrap();
    // Struct fields in declaration order; map keys sorted.
    assert_eq!(
        s,
        r#"{"zeta":1,"alpha":2,"map":{"x":2,"y":1},"value":{"a":2,"b":1}}"#
    );
    assert_eq!(s, to_canonical_string(&v).unwrap());
}

#[test]
fn finite_rejects_nan_and_infinity_and_formats_shortest() {
    assert!(Finite::new(f64::NAN).is_err());
    assert!(Finite::new(f64::INFINITY).is_err());
    assert!(Finite::new(f64::NEG_INFINITY).is_err());
    let cases = [
        (0.1, "0.1"),
        (1.0, "1.0"),
        (0.0019, "0.0019"),
        (1e-7, "1e-7"),
    ];
    for (x, want) in cases {
        assert_eq!(to_canonical_string(&Finite::new(x).unwrap()).unwrap(), want);
    }
    let from_int: Finite = serde_json::from_str("7").unwrap();
    assert_eq!(from_int.get(), 7.0);
}

#[test]
fn embedding_round_trips_bit_exact() {
    let values = [
        0.1f32,
        -0.333_333_34,
        f32::MIN_POSITIVE,
        1e-45, // smallest subnormal
        f32::MAX,
        -0.0,
        16_777_217.0,
    ];
    let e = Embedding::new("mock-embed", values.to_vec()).unwrap();
    let json = to_canonical_string(&e).unwrap();
    let back: Embedding = serde_json::from_str(&json).unwrap();
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(back.vector()), bits(&values));
    assert_eq!(back.model(), "mock-embed");
    assert_eq!(to_canonical_string(&back).unwrap(), json);
    let le = e.to_le_bytes();
    assert_eq!(le.len(), values.len() * 4);
    assert_eq!(Embedding::from_le_bytes("mock-embed", &le).unwrap(), e);
}

#[test]
fn embedding_rejects_non_finite_and_non_f32_values() {
    assert!(Embedding::new("m", vec![1.0, f32::NAN]).is_err());
    assert!(Embedding::new("m", vec![]).is_err());
    // 0.1 as f64 is not exactly representable as f32.
    let err = serde_json::from_str::<Embedding>(r#"{"model":"m","vector":[0.1]}"#);
    assert!(err.is_err());
    assert!(Embedding::from_le_bytes("m", &[0, 0, 0]).is_err());
}

#[test]
fn finite_round_trips_bit_exact() {
    let values = [
        0.1,
        1.0 / 3.0,
        f64::MAX,
        f64::MIN_POSITIVE,
        5e-324, // smallest subnormal
        3.402_823_466_385_288_6e38,
        -0.0,
        123_456_789.123_456_79,
    ];
    for x in values {
        let json = to_canonical_string(&Finite::new(x).unwrap()).unwrap();
        let back: Finite = serde_json::from_str(&json).unwrap();
        assert_eq!(back.get().to_bits(), x.to_bits(), "{json}");
        assert_eq!(to_canonical_string(&back).unwrap(), json);
    }
}

// v1 Task 5: the payload vector of `memory.embedded` / `commons.embedded`.
#[test]
fn payload_vector_round_trips_bit_exact_and_refuses_non_f32() {
    use room_core::json::Vector;
    let v = Vector::new(vec![0.1, -0.333_333_34, f32::MIN_POSITIVE, 3.0e38]).unwrap();
    let line = to_canonical_string(&v).unwrap();
    let back: Vector = serde_json::from_str(&line).unwrap();
    assert_eq!(back, v);
    let bits = |v: &Vector| v.as_slice().iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&back), bits(&v));
    assert_eq!(back.to_le_bytes(), v.to_le_bytes());
    // 0.1 as an f64 is not an exact f32: refused, not rounded.
    assert!(serde_json::from_str::<Vector>("[0.1]").is_err());
    assert!(serde_json::from_str::<Vector>("[]").is_err());
    assert!(Vector::new(vec![f32::NAN]).is_err());
}
