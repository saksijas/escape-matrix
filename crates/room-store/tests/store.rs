//! SQLite store: append, projections, append-only triggers, actions, replay.
//!
//! Ways it can fail, each covered below:
//! - A history table accepts UPDATE or DELETE, or `INSERT OR REPLACE`
//!   silently deletes a row.
//! - A new table is added without its triggers.
//! - The event is written but its projection is not (or vice versa); a
//!   failed projection leaves a half-written event behind.
//! - `seq` is not monotonic, or an import goes backwards.
//! - A persona or rule version skips or repeats; an idea status change
//!   starts from the wrong status; a persona is spawned twice.
//! - An action is approved twice, approved after a denial, approved when it
//!   was never requested, or approved by a non-operator.
//! - `last_accessed_at` is UPDATEd instead of derived from retrievals.
//! - Replay rebuilds projections that differ from the live ones, or the dump
//!   is not deterministic.
//! - WAL or foreign keys are not on; reopening re-runs migrations.

mod support;

use room_core::event::{Actor, Event};
use room_core::id::{ActionId, MemoryId};
use room_core::kinds::{EventKind, IdeaStatus};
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
        put_system(&mut store, spawn("skeptic"));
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
    assert!(tables.len() >= 25, "{tables:?}");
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
    let a = put_system(&mut store, spawn("skeptic"));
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
    let new = store.new_event(persona_actor(), body);
    assert!(store.append(new).is_err());
    assert_eq!(events(store), before, "a refused append wrote an event");
}

#[test]
fn identity_and_version_checks_write_nothing_on_refusal() {
    let mut store = fresh();
    put_system(&mut store, spawn("skeptic"));
    put_system(&mut store, versioned("skeptic", 1, None));
    assert_refused(&mut store, spawn("skeptic"));
    assert_refused(&mut store, versioned("skeptic", 3, Some(2)));
    assert_refused(&mut store, versioned("skeptic", 1, None));
    assert_refused(&mut store, versioned("ghost", 1, None));
    put_system(&mut store, rule_patch("w", None, 1, serde_json::json!(1)));
    assert_refused(&mut store, rule_patch("w", None, 1, serde_json::json!(1)));
    assert_refused(
        &mut store,
        rule_patch("w", Some(2), 3, serde_json::json!(1)),
    );
    put_system(&mut store, proposed("idea_0001", "x"));
    assert_refused(
        &mut store,
        status("idea_0001", IdeaStatus::Shortlisted, IdeaStatus::Killed),
    );
    assert_refused(
        &mut store,
        status("idea_0404", IdeaStatus::Proposed, IdeaStatus::Killed),
    );
    assert_refused(&mut store, retrieved("skeptic", &["mem_0404"]));
}

#[test]
fn idea_reproposal_is_a_new_version() {
    let mut store = fresh();
    put_system(&mut store, proposed("idea_0001", "v1"));
    put_system(
        &mut store,
        status("idea_0001", IdeaStatus::Proposed, IdeaStatus::Debating),
    );
    put_system(&mut store, proposed("idea_0001", "v2"));
    let (version, title, state): (i64, String, String) = store
        .conn()
        .query_row(
            "SELECT version, title, status FROM current_ideas WHERE idea_id = 'idea_0001'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (version, title.as_str(), state.as_str()),
        (3, "v2", "debating")
    );
    assert_eq!(count(&store, "SELECT COUNT(*) FROM ideas"), 1);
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
fn memory_recency_is_derived_from_retrievals() {
    let mut store = fresh();
    put_system(&mut store, spawn("skeptic"));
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
    let r1 = put(
        &mut store,
        persona_actor(),
        retrieved("skeptic", &["mem_0001"]),
    );
    put(
        &mut store,
        persona_actor(),
        retrieved("skeptic", &["mem_0001"]),
    );
    assert!(recency(&store) > r1.ts.to_rfc3339());
    let blob: Vec<u8> = store
        .conn()
        .query_row(
            "SELECT embedding FROM memories WHERE memory_id = 'mem_0001'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let emb = room_core::json::Embedding::from_le_bytes("mock-embed", &blob).unwrap();
    assert_eq!(emb.vector(), &[0.25, -0.5, 1.0]);
    let _ = MemoryId::new("mem_0001");
}

#[test]
fn persona_status_follows_retire_and_unretire() {
    let mut store = fresh();
    full_session(&mut store);
    let status: String = store
        .conn()
        .query_row(
            "SELECT status FROM current_persona_status WHERE persona_id = 'revenue'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "active");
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
