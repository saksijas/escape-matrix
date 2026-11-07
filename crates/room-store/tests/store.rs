//! SQLite store: append, projections, append-only triggers, actions, replay.
//!
//! Ways it can fail, each covered below:
//! - A history table accepts UPDATE or DELETE, or `INSERT OR REPLACE`
//!   silently deletes a row.
//! - A new table is added without its triggers.
//! - The event is written but its projection is not (or vice versa); a
//!   failed projection leaves a half-written event behind.
//! - `seq` is not monotonic, or an import goes backwards.
//! - A persona or rule version skips or repeats; a persona is born twice.
//! - An action is approved twice, approved after a denial, approved when it
//!   was never requested, or approved by a non-operator.
//! - `last_accessed_at` is UPDATEd instead of derived from access rows.
//! - A retired persona is retired again, un-retired, or still counted as
//!   living.
//! - A born persona's columns hold something other than what the birth
//!   said (retarget Task 1's name-in-`reason` mapping).
//! - A rewrite's diff and provenance are lost, or a v1 gets a change row.
//! - An event that cannot be read back (`random:` with no operator) is
//!   written.
//! - Replay rebuilds projections that differ from the live ones, or the dump
//!   is not deterministic.
//! - WAL or foreign keys are not on; reopening re-runs migrations.
//! - v1 Task 4: a commons note lands in another room than its event's, by
//!   a persona not born in the room, twice under one id, or without its
//!   day and round.
//! - v2.1 Task 3: a norm outcome is written without its proposal, a norm
//!   version skips or repeats, a repealed norm takes another version or a
//!   second repeal, the norms in force list a repealed norm or an old
//!   version, or a proposal is counted on the wrong day.

mod support;

use room_core::event::{Actor, Event};
use room_core::id::{ActionId, MemoryId, SessionId}; // v1 Task 5: SessionId
use room_core::kinds::EventKind;
use room_store::{Decision, Store, StoreError, rebuild};
use support::*;

fn count(store: &Store, sql: &str) -> i64 {
    store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

fn events(store: &Store) -> i64 {
    count(store, "SELECT COUNT(*) FROM events")
}

#[test]
fn file_store_uses_wal_and_foreign_keys_and_reopens() {
    let dir = std::env::temp_dir().join(format!("room-store-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("room.db");
    let _ = std::fs::remove_file(&path);
    let open = || {
        Store::open(
            &path,
            std::sync::Arc::new(room_core::time::FakeClock::new(start(), 1)),
            std::sync::Arc::new(room_core::id::SeqIdGen::new()),
        )
        .unwrap()
    };
    {
        let mut store = open();
        let mode: String = store
            .conn()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(count(&store, "PRAGMA foreign_keys"), 1);
        put_system(&mut store, born("skeptic"));
    }
    let store = open();
    assert_eq!(events(&store), 1);
    assert!(count(&store, "PRAGMA user_version") >= 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_table_rejects_update_delete_and_replace() {
    let mut store = fresh();
    full_session(&mut store);
    let tables = store.table_names().unwrap();
    assert_eq!(tables, TABLES, "migration 1 tables differ from design §5.8");
    for table in &tables {
        let n = count(&store, &format!("SELECT COUNT(*) FROM {table}"));
        assert!(n > 0, "{table} has no rows; the scenario must cover it");
        for sql in [
            format!("UPDATE {table} SET rowid = rowid"),
            format!("DELETE FROM {table}"),
        ] {
            let err = store.conn().execute(&sql, []).unwrap_err().to_string();
            assert!(err.contains("append-only"), "{table}: {sql} -> {err}");
        }
        // REPLACE deletes the old row first; recursive triggers catch it
        // (or an insert check fires first). Either way nothing changes.
        let replace = format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table} LIMIT 1");
        assert!(
            store.conn().execute(&replace, []).is_err(),
            "{table}: {replace}"
        );
        assert_eq!(count(&store, &format!("SELECT COUNT(*) FROM {table}")), n);
    }
}

#[test]
fn append_assigns_monotonic_seq_and_stores_canonical_event() {
    let mut store = fresh();
    let a = put_system(&mut store, born("skeptic"));
    let b = put_system(&mut store, versioned("skeptic", 1, None));
    assert_eq!((a.seq, b.seq), (1, 2));
    assert_eq!(a.id.as_str(), "evt_0001");
    let stored: String = store
        .conn()
        .query_row("SELECT json FROM events WHERE seq = 2", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, room_core::json::to_canonical_string(&b).unwrap());
    assert_eq!(store.events(None).unwrap(), vec![a, b]);
}

fn assert_refused(store: &mut Store, body: EventKind) {
    let before = events(store);
    // v1 Task 1: in the room the identities live in, so the refusal is the
    // check under test, not a missing room.
    let new = store
        .new_event(persona_actor(), body)
        .session(room_core::id::SessionId::new(ROOM));
    assert!(store.append(new).is_err());
    assert_eq!(events(store), before, "a refused append wrote an event");
}

#[test]
fn identity_and_version_checks_write_nothing_on_refusal() {
    let mut store = fresh();
    put_system(&mut store, born("skeptic"));
    put_system(&mut store, versioned("skeptic", 1, None));
    assert_refused(&mut store, born("skeptic"));
    assert_refused(&mut store, versioned("skeptic", 3, Some(2)));
    assert_refused(&mut store, versioned("skeptic", 1, None));
    assert_refused(&mut store, versioned("ghost", 1, None));
    put_system(&mut store, rule_applied("w", None, 1, serde_json::json!(1)));
    assert_refused(&mut store, rule_applied("w", None, 1, serde_json::json!(1)));
    assert_refused(
        &mut store,
        rule_applied("w", Some(2), 3, serde_json::json!(1)),
    );
    assert_refused(&mut store, accessed("skeptic", "mem_0404"));
    // `turn.spoken` without an envelope round has no `turns` row to write.
    assert_refused(
        &mut store,
        EventKind::TurnSpoken(room_core::kinds::TurnSpoken {
            persona_id: p("skeptic"),
            version: 1,
            slot: 1,
            text: "x".into(),
            tool_call_ids: vec![],
            injected_memory_ids: vec![],
        }),
    );
}

#[test]
fn actions_are_decided_once_by_the_operator() {
    let mut store = fresh();
    let act = ActionId::new("act_0001");
    let none = ActionId::new("act_0404");
    put(&mut store, persona_actor(), action_requested("act_0001"));

    // An agent cannot append its own approval.
    let forged = store.new_event(
        persona_actor(),
        EventKind::ActionApproved(room_core::kinds::ActionApproved {
            action_id: act.clone(),
            note: None,
        }),
    );
    let before = events(&store);
    assert!(matches!(store.append(forged), Err(StoreError::Refused(_))));
    assert_eq!(events(&store), before);

    // Re-requesting the same action id is refused.
    assert_refused(&mut store, action_requested("act_0001"));

    let approved = store.decide_action(&act, Decision::Approve, None).unwrap();
    assert_eq!(approved.actor, Actor::operator());
    let before = events(&store);
    for decision in [Decision::Approve, Decision::Deny] {
        assert!(matches!(
            store.decide_action(&act, decision, None),
            Err(StoreError::Refused(_))
        ));
        assert!(matches!(
            store.decide_action(&none, decision, None),
            Err(StoreError::Refused(_))
        ));
    }
    assert_eq!(events(&store), before);
    let (state, by): (String, String) = store
        .conn()
        .query_row(
            "SELECT state, decided_by FROM current_actions WHERE action_id = 'act_0001'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((state.as_str(), by.as_str()), ("approved", "operator"));
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM actions WHERE action_id = 'act_0001'"
        ),
        2
    );
}

#[test]
fn memory_recency_is_derived_from_access_rows() {
    let mut store = fresh();
    put_system(&mut store, born("skeptic"));
    let written = put(&mut store, persona_actor(), memory("mem_0001", "skeptic"));
    let recency = |store: &Store| -> String {
        store
            .conn()
            .query_row(
                "SELECT last_accessed_at FROM memory_recency WHERE memory_id = 'mem_0001'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(recency(&store), written.ts.to_rfc3339());
    let r1 = put(&mut store, persona_actor(), accessed("skeptic", "mem_0001"));
    let r2 = put(&mut store, persona_actor(), accessed("skeptic", "mem_0001"));
    assert!(r2.ts > r1.ts);
    assert_eq!(recency(&store), r2.ts.to_rfc3339());
    let _ = MemoryId::new("mem_0001");
}

#[test]
fn living_personas_excludes_retired() {
    let mut store = fresh();
    full_session(&mut store);
    let mut stmt = store
        .conn()
        .prepare("SELECT persona_id FROM living_personas ORDER BY persona_id")
        .unwrap();
    let living: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    // v3 Task 1: "walker" departed; "cfo" arrived.
    assert_eq!(living, ["cfo", "skeptic", "skeptic-ii"]);
    let version: i64 = store
        .conn()
        .query_row(
            "SELECT version FROM current_persona_versions WHERE persona_id = 'skeptic'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 2);
}

#[test]
fn retired_persona_cannot_be_retired_again_or_unretired() {
    let mut store = fresh();
    put_system(&mut store, born("revenue"));
    put(&mut store, persona_actor(), retired("revenue"));
    // A second retirement is refused and writes nothing.
    assert_refused(&mut store, retired("revenue"));
    assert_refused(&mut store, retired("ghost"));
    // No event kind un-retires; the table itself refuses every way back.
    assert!(
        !room_core::kinds::EventKind::NAMES
            .iter()
            .any(|k| k.contains("unretire") || k.contains("revert"))
    );
    for sql in [
        "DELETE FROM persona_status WHERE persona_id = 'revenue'",
        "UPDATE persona_status SET status = 'active'",
        "INSERT INTO persona_status (event_seq, ts, persona_id, status, reason, day) \
         VALUES (1, 'x', 'revenue', 'active', 'back', 1)",
    ] {
        assert!(store.conn().execute(sql, []).is_err(), "{sql}");
    }
    assert_eq!(count(&store, "SELECT COUNT(*) FROM persona_status"), 1);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM living_personas"), 0);
}

#[test]
fn persona_changes_row_from_versioned_diff() {
    let mut store = fresh();
    put_system(&mut store, born("skeptic"));
    put_system(&mut store, versioned("skeptic", 1, None));
    assert_eq!(count(&store, "SELECT COUNT(*) FROM persona_changes"), 0);
    let e = put(&mut store, persona_actor(), rewritten("skeptic", 2));
    let row: (
        i64,
        String,
        i64,
        i64,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    ) = store
        .conn()
        .query_row(
            "SELECT event_seq, ts, from_version, to_version, diff, mutation, by_kind, \
                 by_id, by_via, reason, evidence FROM persona_changes",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        row,
        (
            e.seq as i64,
            e.ts.to_rfc3339(),
            1,
            2,
            "-I am skeptic, version 1.\n+I am skeptic, rewritten.\n".into(),
            "self_rewrite".into(),
            "persona".into(),
            "skeptic".into(),
            "reflection".into(),
            "because".into(),
            "[\"mem_0001\"]".into(),
        )
    );
    let philosophy: String = store
        .conn()
        .query_row(
            "SELECT philosophy FROM current_persona_versions WHERE persona_id = 'skeptic'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(philosophy, "I am skeptic, rewritten.");
}

#[test]
fn born_persona_row_has_honest_columns() {
    let mut store = fresh();
    full_session(&mut store);
    let row: (String, String, String, i64, Option<i64>, String, String) = store
        .conn()
        .query_row(
            "SELECT name, birth_kind, parents, generation, birth_day, inherited_memory_ids, \
             tools_allowed FROM personas WHERE persona_id = 'skeptic-ii'",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "Skeptic II".into(),
            "child".into(),
            "[\"skeptic\",\"revenue\"]".into(),
            1,
            Some(1),
            "[\"mem_0001\"]".into(),
            "[\"web_search\",\"vote\"]".into(),
        )
    );
    // A seed born at first boot has no day.
    let day: Option<i64> = store
        .conn()
        .query_row(
            "SELECT birth_day FROM personas WHERE persona_id = 'skeptic'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(day, None);
    let room: (String, String) = store
        .conn()
        .query_row("SELECT session_id, rng_seed FROM rooms", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(room, (ROOM.into(), "7".into()));
}

#[test]
fn unreadable_mutation_is_never_written() {
    let mut store = fresh();
    put_system(&mut store, born("skeptic"));
    put_system(&mut store, versioned("skeptic", 1, None));
    let mut body = rewritten("skeptic", 2);
    if let EventKind::PersonaVersioned(v) = &mut body {
        v.mutation = room_core::kinds::Mutation::Random(String::new());
    }
    assert_refused(&mut store, body);
    let jsonl = room_core::event::write_jsonl(&store.events(None).unwrap()).unwrap();
    assert_eq!(room_core::event::read_jsonl(&jsonl).unwrap().len(), 2);
}

#[test]
fn replay_rebuilds_identical_projections() {
    let mut live = fresh();
    let all = full_session(&mut live);
    let rebuilt = rebuild(&all, None).unwrap();
    let (a, b) = (live.dump().unwrap(), rebuilt.dump().unwrap());
    assert!(a == b, "replay differs from live projections");
    assert_eq!(a, live.dump().unwrap(), "dump is not deterministic");
    assert!(a.contains("\n# memories\n"), "dump lacks table headers");
}

#[test]
fn replay_until_matches_live_state_at_that_seq() {
    let mut live = fresh();
    let mut all: Vec<Event> = vec![];
    let mut checkpoint = None;
    for (i, event) in full_session(&mut fresh()).into_iter().enumerate() {
        let new = room_core::event::NewEvent {
            id: event.id.clone(),
            ts: event.ts,
            session_id: event.session_id.clone(),
            group_id: event.group_id.clone(),
            turn_id: event.turn_id.clone(),
            day: event.day,
            round: event.round,
            actor: event.actor.clone(),
            body: event.body.clone(),
            caused_by: event.caused_by.clone(),
            cost: event.cost.clone(),
        };
        all.push(live.append(new).unwrap());
        if i == 15 {
            checkpoint = Some((event.seq, live.dump().unwrap()));
        }
    }
    let (seq, dump_at) = checkpoint.unwrap();
    assert_eq!(rebuild(&all, Some(seq)).unwrap().dump().unwrap(), dump_at);
}

#[test]
fn import_rejects_out_of_order_seq() {
    let mut live = fresh();
    let all = full_session(&mut live);
    let mut target = fresh();
    target.import(&all[0]).unwrap();
    target.import(&all[1]).unwrap();
    assert!(target.import(&all[1]).is_err(), "same seq twice");
    assert!(target.import(&all[0]).is_err(), "seq went backwards");
    // Gaps are fine: a session slice skips other sessions' events.
    assert_eq!(all[4].seq, 5);
    target.import(&all[4]).unwrap();
    assert_eq!(events(&target), 3);
}

// v0 Task 10 fix round 1 (ruling D15)
#[test]
fn append_all_is_one_transaction() {
    let mut store = fresh();
    put_system(&mut store, born("revenue"));
    let before = (events(&store), store.dump().unwrap());
    // A batch whose last event is refused (a second birth of the same id)
    // writes nothing at all, not even its valid first events.
    let a = in_room(&store, born("skeptic"));
    let b = in_room(&store, versioned("skeptic", 1, None)).caused_by(a.id.clone());
    let bad = in_room(&store, born("revenue"));
    assert!(store.append_all(vec![a, b, bad]).is_err());
    assert_eq!((events(&store), store.dump().unwrap()), before);
    // The same batch without the bad event lands whole, in order, with
    // its caused_by chain intact.
    let a = in_room(&store, born("skeptic"));
    let b = in_room(&store, versioned("skeptic", 1, None)).caused_by(a.id.clone());
    let out = store.append_all(vec![a, b]).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[1].seq, out[0].seq + 1);
    assert_eq!(out[1].caused_by.as_ref(), Some(&out[0].id));
    assert_eq!(events(&store), before.0 + 2);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM living_personas"), 2);
    assert_eq!(
        rebuild(&store.events(None).unwrap(), None)
            .unwrap()
            .dump()
            .unwrap(),
        store.dump().unwrap()
    );
}

// v0 Task 12 fix round 1: a guarded batch is checked and written in one
// IMMEDIATE transaction; a false guard writes nothing.
#[test]
fn append_all_if_writes_only_when_the_guard_holds() {
    let mut store = fresh();
    put_system(&mut store, born("revenue"));
    let before = (events(&store), store.dump().unwrap());
    let a = in_room(&store, born("skeptic"));
    let none = store
        .append_all_if(
            |c| {
                let n: i64 = c.query_row("SELECT COUNT(*) FROM personas", [], |r| r.get(0))?;
                Ok(n == 0)
            },
            vec![a],
        )
        .unwrap();
    assert!(none.is_none());
    assert_eq!((events(&store), store.dump().unwrap()), before);
    let a = in_room(&store, born("skeptic"));
    let some = store
        .append_all_if(
            |c| {
                let n: i64 = c.query_row("SELECT COUNT(*) FROM personas", [], |r| r.get(0))?;
                Ok(n == 1)
            },
            vec![a],
        )
        .unwrap();
    assert_eq!(some.map(|v| v.len()), Some(1));
    assert_eq!(events(&store), before.0 + 1);
}

// v1 Task 1
/// A new event in room `ROOM` (an identity needs a room).
fn in_room(store: &Store, body: EventKind) -> room_core::event::NewEvent {
    store
        .new_event(Actor::system("test"), body)
        .session(room_core::id::SessionId::new(ROOM))
}

// v1 Task 1
/// Appends `body` in room `room`, day 1, round 1.
fn put_in(store: &mut Store, room: &str, body: EventKind) -> Event {
    let new = store
        .new_event(Actor::system("seed"), body)
        .session(room_core::id::SessionId::new(room))
        .day(1)
        .round(1);
    store.append(new).unwrap()
}

// v1 Task 1 (migration 2): identities are keyed by room. Ways it can fail:
// the second birth of a seed id is refused as a duplicate; a version in one
// room advances (or is checked against) the other room's lineage; a
// retirement in one room retires the other copy; a query reads the other
// room's row.
#[test]
fn same_seed_lives_in_two_rooms() {
    use room_core::id::{PersonaId, RoomId};
    let mut store = fresh();
    let (a, b) = (RoomId::new("room-a"), RoomId::new("room-b"));
    for room in ["room-a", "room-b"] {
        put_in(&mut store, room, born("skeptic"));
        put_in(&mut store, room, versioned("skeptic", 1, None));
        put_in(
            &mut store,
            room,
            rule_applied("w", None, 1, serde_json::json!(1)),
        );
    }
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM personas WHERE persona_id = 'skeptic'"
        ),
        2
    );
    // Room A's lineage moves on; room B's does not.
    put_in(&mut store, "room-a", rewritten("skeptic", 2));
    put_in(
        &mut store,
        "room-a",
        rule_applied("w", Some(1), 2, serde_json::json!(2)),
    );
    let skeptic = PersonaId::new("skeptic");
    let version = |room: &RoomId| {
        store
            .current_version(room, &skeptic)
            .unwrap()
            .unwrap()
            .version
    };
    assert_eq!((version(&a), version(&b)), (2, 1));
    assert_eq!(store.current_rule(&a, "w").unwrap().unwrap().0, 2);
    assert_eq!(store.current_rule(&b, "w").unwrap().unwrap().0, 1);
    // Each room checks its own sequence: B's next is 2, never 3.
    let jump = store
        .new_event(Actor::system("seed"), versioned("skeptic", 3, Some(2)))
        .session(room_core::id::SessionId::new("room-b"));
    assert!(store.append(jump).is_err());
    put_in(&mut store, "room-b", rewritten("skeptic", 2));
    assert_eq!(store.versions_by_day(&a, &skeptic).unwrap().len(), 2);
    assert_eq!(store.versions_by_day(&b, &skeptic).unwrap().len(), 2);
    // Retiring A's copy leaves B's alive.
    put_in(&mut store, "room-a", retired("skeptic"));
    assert!(store.living_persona(&a, &skeptic).unwrap().is_none());
    assert!(store.living_persona(&b, &skeptic).unwrap().is_some());
    // Memories are the room's own.
    put_in(&mut store, "room-b", memory("mem_0001", "skeptic"));
    assert!(store.memories_for(&a, &skeptic).unwrap().is_empty());
    assert_eq!(store.memories_for(&b, &skeptic).unwrap().len(), 1);
    // An identity needs a room: no `persona.born` without one.
    let roomless = store.new_event(Actor::system("seed"), born("drifter"));
    assert!(matches!(
        store.append(roomless),
        Err(StoreError::Refused(_))
    ));
    let replayed = rebuild(&store.events(None).unwrap(), None).unwrap();
    assert_eq!(replayed.dump().unwrap(), store.dump().unwrap());
}

// v1 Task 2 fix round 1: the report's rolling sums (`spent_between`) count
// open reservations as spent, cut at a seq like everything else.
#[test]
fn spent_between_counts_open_reservations() {
    use room_core::kinds::{BudgetReserved, BudgetSettled};
    let mut store = fresh();
    let since = "2000-01-01T00:00:00.000Z";
    let cost = |store: &mut Store, body: EventKind, usd: Option<f64>| {
        let mut new = store
            .new_event(Actor::system("router"), body)
            .session(room_core::id::SessionId::new(ROOM));
        new.cost = usd.map(|u| room_core::event::Cost {
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
            usd: f(u),
            estimated: false,
        });
        store.append(new).unwrap()
    };
    let reserve = |id: &str, usd: f64| {
        EventKind::BudgetReserved(BudgetReserved {
            reservation_id: id.into(),
            room: room_core::id::RoomId::new(ROOM),
            usd: f(usd),
        })
    };
    let a = cost(&mut store, reserve("rsv_a", 0.5), None);
    assert_eq!(store.spent_between(since, a.seq).unwrap(), 0.5);
    let settled = cost(
        &mut store,
        EventKind::BudgetSettled(BudgetSettled {
            reservation_id: "rsv_a".into(),
            usd: f(0.25),
            estimated: false,
        }),
        Some(0.25),
    );
    // Settled: its cost, not the estimate. Cut before the settle: open.
    assert_eq!(store.spent_between(since, settled.seq).unwrap(), 0.25);
    assert_eq!(store.spent_between(since, a.seq).unwrap(), 0.5);
    let b = cost(&mut store, reserve("rsv_b", 0.125), None);
    assert_eq!(store.spent_between(since, b.seq).unwrap(), 0.375);
    assert_eq!(store.spent_between(since, b.seq - 1).unwrap(), 0.25);
}

// v1 Task 4
#[test]
fn commons_note_is_checked_against_its_room() {
    let mut store = fresh();
    put_system(&mut store, born("skeptic"));
    put_system(&mut store, versioned("skeptic", 1, None));
    let ok = put(
        &mut store,
        persona_actor(),
        commons_noted("skeptic", "note_0001", ROOM),
    );
    let latest = store
        .commons_latest(&room_core::id::RoomId::new(ROOM), 10)
        .unwrap();
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0].note_id, "note_0001");
    assert_eq!((latest[0].day, latest[0].round), (1, 1));
    assert_eq!(
        store
            .commons_notes_by(
                &room_core::id::RoomId::new(ROOM),
                &room_core::id::PersonaId::new("skeptic"),
                1,
                1
            )
            .unwrap(),
        1
    );
    let before = events(&store);
    for body in [
        commons_noted("skeptic", "note_0002", "room-elsewhere"), // payload room ≠ envelope
        commons_noted("ghost", "note_0003", ROOM),               // not born here
        commons_noted("skeptic", "note_0001", ROOM),             // same id twice
    ] {
        let new = store
            .new_event(persona_actor(), body)
            .session(room_core::id::SessionId::new(ROOM))
            .day(1)
            .round(1);
        assert!(store.append(new).is_err());
    }
    // No day/round: refused too.
    assert_refused(&mut store, commons_noted("skeptic", "note_0004", ROOM));
    assert_eq!(events(&store), before);
    let rebuilt = rebuild(&store.events(None).unwrap(), None).unwrap();
    assert_eq!(rebuilt.dump().unwrap(), store.dump().unwrap());
    drop(ok);
}

// v1 Task 5 (design v1 §5.3, D28): embeddings. Ways it can fail:
// - The stored BLOB is not the vector's exact little-endian f32 bytes, or
//   reads back as a different vector.
// - A memory or note gets a second vector of the same model, or a vector
//   for a memory or note of another room.
// - Unembedded lists include embedded items, retired personas' memories,
//   or another model's vectors count.
#[test]
fn embeddings_are_exact_and_stay_in_their_room() {
    let mut store = fresh();
    full_session(&mut store);
    let room = room_core::id::RoomId::new(ROOM);
    let v = store
        .memory_vectors(&room, &p("skeptic"), "mock-embed")
        .unwrap();
    let got = &v[&MemoryId::new("mem_0001")];
    assert_eq!(got.vector(), &[0.1f32, -0.5]);
    let blob: Vec<u8> = store
        .conn()
        .query_row(
            "SELECT vector FROM memory_embeddings WHERE memory_id = 'mem_0001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let want: Vec<u8> = [0.1f32, -0.5]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    assert_eq!(blob, want);
    assert!(
        store
            .memory_vectors(&room, &p("skeptic"), "other")
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.note_vectors(&room, "mock-embed").unwrap().len(), 1);
    assert!(
        store
            .unembedded_memories(&room, "mock-embed")
            .unwrap()
            .iter()
            .all(|m| m.memory_id.as_str() != "mem_0001")
    );
    assert!(
        store
            .unembedded_notes(&room, "mock-embed")
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.unembedded_notes(&room, "other").unwrap().len(), 1);

    // A second vector of the same model is refused; nothing is written.
    let before = store.last_seq().unwrap();
    let again = store
        .new_event(
            Actor::system("memory"),
            memory_embedded("mem_0001", &[1.0, 0.0]),
        )
        .session(SessionId::new(ROOM));
    assert!(store.append(again).is_err());
    // Another room's memory or note is refused.
    let other = store
        .new_event(
            Actor::system("memory"),
            memory_embedded("mem_0001", &[1.0, 0.0]),
        )
        .session(SessionId::new("room-other"));
    assert!(store.append(other).is_err());
    let other = store
        .new_event(
            Actor::system("memory"),
            commons_embedded("note_0001", &[1.0, 0.0]),
        )
        .session(SessionId::new("room-other"));
    assert!(store.append(other).is_err());
    assert_eq!(store.last_seq().unwrap(), before);
}

// v2.1 Task 3 (design v2.1 A7)
#[test]
fn norms_keep_their_order() {
    use room_core::id::{PersonaId, RoomId, VoteId};
    use room_core::kinds::{NormPassed, NormProposed, NormRepealed};
    let mut store = fresh();
    put_system(&mut store, born("skeptic"));
    let proposed = |id: &str, text: Option<&str>, replaces: Option<&str>, repeal: Option<&str>| {
        EventKind::NormProposed(NormProposed {
            proposal_id: VoteId::new(id),
            persona_id: p("skeptic"),
            text: text.map(str::to_owned),
            replaces: replaces.map(str::to_owned),
            repeal: repeal.map(str::to_owned),
        })
    };
    let passed = |proposal: &str, norm: &str, version: u32, text: &str| {
        EventKind::NormPassed(NormPassed {
            norm_id: norm.into(),
            version,
            text: text.into(),
            by: p("skeptic"),
            proposal_id: VoteId::new(proposal),
        })
    };
    let try_put = |store: &mut Store, body: EventKind| {
        let new = store
            .new_event(Actor::system("norms"), body)
            .session(SessionId::new(ROOM))
            .day(1);
        store.append(new)
    };
    // An outcome without its proposal is refused.
    assert!(try_put(&mut store, passed("vote_0001", "norm_0001", 1, "a")).is_err());
    put(
        &mut store,
        persona_actor(),
        proposed("vote_0001", Some("a"), None, None),
    );
    // A first version must be 1.
    assert!(try_put(&mut store, passed("vote_0001", "norm_0001", 2, "a")).is_err());
    try_put(&mut store, passed("vote_0001", "norm_0001", 1, "a")).unwrap();
    put(
        &mut store,
        persona_actor(),
        proposed("vote_0002", Some("b"), Some("norm_0001"), None),
    );
    // A version may not repeat.
    assert!(try_put(&mut store, passed("vote_0002", "norm_0001", 1, "b")).is_err());
    try_put(&mut store, passed("vote_0002", "norm_0001", 2, "b")).unwrap();
    let room = RoomId::new(ROOM);
    let active = store.active_norms(&room).unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!((active[0].version, active[0].text.as_str()), (2, "b"));
    assert_eq!(active[0].by, PersonaId::new("skeptic"));
    assert_eq!(store.norm_proposals_by(&room, &p("skeptic"), 1).unwrap(), 2);
    assert_eq!(store.norm_proposals_by(&room, &p("skeptic"), 2).unwrap(), 0);
    put(
        &mut store,
        persona_actor(),
        proposed("vote_0003", None, None, Some("norm_0001")),
    );
    try_put(
        &mut store,
        EventKind::NormRepealed(NormRepealed {
            norm_id: "norm_0001".into(),
            by: p("skeptic"),
            proposal_id: VoteId::new("vote_0003"),
        }),
    )
    .unwrap();
    assert!(store.active_norms(&room).unwrap().is_empty());
    let state = store.norm_state(&room, "norm_0001").unwrap().unwrap();
    assert!(state.repealed);
    assert_eq!(state.version, 2);
    assert!(store.norm_state(&room, "norm_0404").unwrap().is_none());
    // A repealed norm takes nothing more.
    put(
        &mut store,
        persona_actor(),
        proposed("vote_0004", Some("c"), Some("norm_0001"), None),
    );
    assert!(try_put(&mut store, passed("vote_0004", "norm_0001", 3, "c")).is_err());
    let rows = count(&store, "SELECT COUNT(*) FROM norms");
    assert_eq!(rows, 7, "four proposals, two passes, one repeal");
}
