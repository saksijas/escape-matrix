//! The bond rule (Mustafa, 2026-11-06; decision
//! `docs/decisions/2026-11-06-bond-rule.md`). A mutual `want_child_with`
//! gives a child only when the bond has grown both ways and neither parent
//! had a child in the last `parent_cooldown_days`:
//!
//! - for each direction X → Y, X wrote `relationship` memories about Y with
//!   warmth ≥ `bond_min` AND respect ≥ `bond_min` on at least `bond_days`
//!   different sim days (tonight's count), and X's latest such memory, by
//!   event order, still has warmth ≥ `bond_min`;
//! - neither parent is listed in the `parents` of a birth less than
//!   `parent_cooldown_days` days ago.
//!
//! A refused pair is one `child.wish_lapsed` (reason `bond: …` or
//! `cooldown: …`), shown in the daily report and the chronicle.
//!
//! The room: four personas (innovator, moderator, video-desk, translator;
//! rng seed 7), one round a day, `mutation_rate = 0`.
//!
//! Ways it can fail, each covered below:
//! - Strangers who wish on day 1 still get a child; the refusal is not
//!   recorded, or recorded twice, or hidden from the report or chronicle.
//! - The rule is not stated in the reflection prompt, or its numbers do not
//!   come from the knobs.
//! - A bond grown over three days still gives no child.
//! - A cold latest view, a low respect or a missing number still counts.
//! - A parent has a second child before the cooldown has passed, or never
//!   again after it.
//! - The knobs accept nonsense.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{BirthOrigin, ChildWishLapsed, EventKind, PersonaBorn};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

const ROOM: &str = "room-bond";

fn cfg(persona: &str, extra: &str) -> OuterConfig {
    room_e2e::mock_config(&format!(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 0.0\n{persona}{extra}"
    ))
}

async fn run(h: &Harness, cfg: &OuterConfig, fixture: &str, days: u32) {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(days)).await.unwrap(), DayOutcome::Completed);
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn lapsed(ev: &[Event]) -> Vec<(u32, ChildWishLapsed)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ChildWishLapsed(l) => Some((e.day.unwrap(), l.clone())),
            _ => None,
        })
        .collect()
}

fn chosen(ev: &[Event]) -> Vec<(u32, PersonaBorn)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if b.origin == Some(BirthOrigin::Chosen) => {
                Some((e.day.unwrap(), b.clone()))
            }
            _ => None,
        })
        .collect()
}

fn wishes_on(ev: &[Event], day: u32) -> usize {
    ev.iter()
        .filter(|e| matches!(e.body, EventKind::ChildWished(_)) && e.day == Some(day))
        .count()
}

fn report(h: &Harness, day: u32) -> String {
    std::fs::read_to_string(
        h.dir
            .path()
            .join(format!("exports/{ROOM}/reports/day-{day}.md")),
    )
    .unwrap()
}

/// The system prompt of `persona`'s reflection on `day`.
fn reflect_system(ev: &[Event], persona: &str, day: u32) -> String {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.actor.id == persona
                    && e.day == Some(day)
                    && r.body["tool_choice"]["function"]["name"] == "reflect" =>
            {
                Some(r.body["messages"][0]["content"].as_str()?.to_owned())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no reflect request of {persona} on day {day}"))
}

#[tokio::test]
async fn day_one_mutual_wish_is_refused() {
    let h = Harness::new("bond_day_one");
    run(
        &h,
        &cfg("", "[oversight]\nchronicler = \"on\"\n"),
        "bond_grows",
        1,
    )
    .await;
    let ev = events(&h);
    assert_eq!(wishes_on(&ev, 1), 2, "both wishes are recorded");
    assert!(chosen(&ev).is_empty(), "no child from strangers");
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1, "one refusal: {l:?}");
    let (day, r) = &l[0];
    assert_eq!(*day, 1);
    assert_eq!((r.a.as_str(), r.b.as_str()), ("innovator", "video-desk"));
    assert!(r.reason.starts_with(birth::LAPSE_BOND), "{}", r.reason);
    assert!(
        r.reason.contains("innovator") && r.reason.contains("1 of the 3 days"),
        "{}",
        r.reason
    );
    // The prompt states the rule, with the knobs' numbers.
    let system = reflect_system(&ev, "innovator", 1);
    assert!(
        system.contains(
            "A child needs a bond that has grown: each of you must have written a relationship \
             view of the other with warmth and respect of at least 0.5 on at least 3 different \
             days, and your latest view of them must still be warm (warmth of at least 0.5). \
             A persona who has had a child waits 7 days before another."
        ),
        "{system}"
    );
    // The report and the chronicle say so.
    let day1 = report(&h, 1);
    assert!(
        day1.contains("Chosen wishes lapsed: 1 (innovator + video-desk: bond: "),
        "{day1}"
    );
    let chronicle = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) if e.actor.id == "chronicler" => {
                Some(r.body["messages"].to_string())
            }
            _ => None,
        })
        .expect("the chronicler was asked");
    assert!(
        chronicle.contains("no chosen child: innovator + video-desk (bond: "),
        "{chronicle}"
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn bond_over_three_days_gives_a_child() {
    let h = Harness::new("bond_grows");
    run(&h, &cfg("", ""), "bond_grows", 3).await;
    let ev = events(&h);
    let l = lapsed(&ev);
    let days: Vec<u32> = l.iter().map(|(d, _)| *d).collect();
    assert_eq!(days, [1, 2], "refused while the bond grows: {l:?}");
    assert!(
        l.iter()
            .all(|(_, r)| r.reason.starts_with(birth::LAPSE_BOND))
    );
    assert!(
        l[1].1.reason.contains("2 of the 3 days"),
        "{}",
        l[1].1.reason
    );
    let born = chosen(&ev);
    assert_eq!(born.len(), 1);
    assert_eq!(born[0].0, 3, "born on the third day");
    let parents: Vec<&str> = born[0].1.parents.iter().map(|p| p.as_str()).collect();
    assert_eq!(parents, ["innovator", "video-desk"]);
    h.assert_replay_equal();
}

#[tokio::test]
async fn cold_latest_view_refuses() {
    let h = Harness::new("bond_cold_latest");
    run(&h, &cfg("", ""), "bond_cold_latest", 4).await;
    let ev = events(&h);
    assert_eq!(wishes_on(&ev, 4), 2);
    assert!(chosen(&ev).is_empty());
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1, "{l:?}");
    let r = &l[0].1;
    assert!(r.reason.starts_with(birth::LAPSE_BOND), "{}", r.reason);
    assert!(
        r.reason
            .contains("video-desk's latest view of innovator is no longer warm (warmth 0.20"),
        "{}",
        r.reason
    );
    assert!(
        !r.reason.contains("innovator's latest"),
        "only the cold side is named: {}",
        r.reason
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn low_respect_does_not_count() {
    // video-desk: day 1 warm but respect 0.2, day 2 warm with no respect
    // written, day 3 warm and respectful: one day counts, not three.
    let h = Harness::new("bond_low_respect");
    run(&h, &cfg("", ""), "bond_low_respect", 3).await;
    let ev = events(&h);
    assert_eq!(wishes_on(&ev, 3), 2);
    assert!(chosen(&ev).is_empty());
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1, "{l:?}");
    let r = &l[0].1;
    assert!(r.reason.starts_with(birth::LAPSE_BOND), "{}", r.reason);
    assert!(
        r.reason.contains(
            "video-desk held innovator in warmth and respect of at least 0.5 on 1 of the 3 days"
        ),
        "{}",
        r.reason
    );
    assert!(
        !r.reason.contains("innovator held"),
        "innovator's side is grown: {}",
        r.reason
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn parent_waits_seven_days() {
    // Any bond will do here; only the cooldown is tested. The two wish
    // every night: a child on day 1, refused on days 2–7, a child on day 8.
    let h = Harness::new("bond_cooldown");
    let cfg = cfg("bond_days = 1\nbond_min = -1.0\n", "");
    run(&h, &cfg, "bond_grows", 8).await;
    let ev = events(&h);
    let born: Vec<u32> = chosen(&ev).iter().map(|(d, _)| *d).collect();
    assert_eq!(born, [1, 8]);
    let l = lapsed(&ev);
    let days: Vec<u32> = l.iter().map(|(d, _)| *d).collect();
    assert_eq!(days, [2, 3, 4, 5, 6, 7], "{l:?}");
    for (_, r) in &l {
        assert!(r.reason.starts_with(birth::LAPSE_COOLDOWN), "{}", r.reason);
        assert!(
            r.reason
                .contains("innovator had a child on day 1 and can have another from day 8"),
            "{}",
            r.reason
        );
        assert!(r.reason.contains("video-desk had a child on day 1"));
    }
    assert!(report(&h, 2).contains("Chosen wishes lapsed: 1 (innovator + video-desk: cooldown: "));
    h.assert_replay_equal();
}

#[test]
fn bond_knobs_are_validated() {
    let ok = cfg(
        "bond_days = 2\nbond_min = 0.25\nparent_cooldown_days = 0\n",
        "",
    );
    assert_eq!(ok.knobs.persona.bond_days, 2);
    assert_eq!(ok.knobs.persona.bond_min, 0.25);
    assert_eq!(ok.knobs.persona.parent_cooldown_days, 0);
    let default = cfg("", "");
    assert_eq!(default.knobs.persona.bond_days, 3);
    assert_eq!(default.knobs.persona.bond_min, 0.5);
    assert_eq!(default.knobs.persona.parent_cooldown_days, 7);
    for bad in [
        "bond_days = 400\n",
        "bond_min = 1.5\n",
        "bond_min = -2.0\n",
        "parent_cooldown_days = 400\n",
    ] {
        let toml = format!("[world]\npopulation = 4\n[persona]\n{bad}");
        assert!(
            std::panic::catch_unwind(|| room_e2e::mock_config(&toml)).is_err(),
            "{bad} is refused"
        );
    }
}
