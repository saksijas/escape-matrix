//! A persona's lineage, which `adopt_foreign_value` must never draw its
//! foreign value from (plan Task 10, fix round 1).
//!
//! Ways it can fail, each covered below:
//! - A clone's original seed counts as foreign (the clone would "adopt" its
//!   own value).
//! - A child's grandparents are missed (only direct parents walked).
//! - Unrelated personas, or personas of another room, are counted.

use std::sync::Arc;

use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId, SeqIdGen, SessionId};
use room_core::kinds::{BirthKind, EventKind, PersonaBorn};
use room_core::time::{FakeClock, Timestamp};
use room_engine::mutation::lineage;
use room_store::Store;

const ROOM: &str = "room-lineage";

fn born(s: &mut Store, room: &str, id: &str, kind: BirthKind, parents: &[&str]) {
    let body = EventKind::PersonaBorn(PersonaBorn {
        persona_id: PersonaId::new(id),
        name: id.to_owned(),
        birth_kind: kind,
        parents: parents.iter().map(|p| PersonaId::new(*p)).collect(),
        generation: 0,
        inherited_memory_ids: vec![],
        tools_allowed: vec![],
        model: None, // v2 Task 1
        model_origin: None,
        seeds: vec![], // v2 Task 2
        mix_fallback: None,
        origin: None,   // v2 Task 5
        genotype: None, // v2.2 Task 2
        expressed: None,
        inherited: None, // v2.2 Task 3
        mutation: None,
    });
    let e = s
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(room));
    s.append(e).unwrap();
}

#[test]
fn lineage_walks_every_ancestor() {
    let clock = Arc::new(FakeClock::new(
        Timestamp::parse_rfc3339("2026-11-05T00:00:00.000Z").unwrap(),
        1000,
    ));
    let mut s = Store::open_in_memory(clock, Arc::new(SeqIdGen::new())).unwrap();
    born(&mut s, ROOM, "innovator", BirthKind::Seed, &[]);
    born(&mut s, ROOM, "skeptic", BirthKind::Seed, &[]);
    born(&mut s, ROOM, "translator", BirthKind::Seed, &[]);
    born(&mut s, "room-other", "outsider", BirthKind::Seed, &[]);
    born(
        &mut s,
        ROOM,
        "persona_0001",
        BirthKind::Clone,
        &["innovator"],
    );
    born(
        &mut s,
        ROOM,
        "persona_0002",
        BirthKind::Child,
        &["persona_0001", "skeptic"],
    );
    let room = RoomId::new(ROOM);
    let ids = |v: &[&str]| v.iter().map(|p| PersonaId::new(*p)).collect::<Vec<_>>();
    let got = |p: &str| {
        lineage(&s, &room, &PersonaId::new(p))
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(got("persona_0001"), ids(&["innovator", "persona_0001"]));
    assert_eq!(
        got("persona_0002"),
        ids(&["innovator", "persona_0001", "persona_0002", "skeptic"])
    );
    assert_eq!(got("translator"), ids(&["translator"]));
}
