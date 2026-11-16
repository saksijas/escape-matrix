//! v4 Task 1: the kinds of rooms dealing with rooms, the `{"room": …}`
//! account, and the merged room that frees its slot.
//!
//! Ways it can fail, each covered below:
//! - A `{"room": …}` half moves more than its own log's treasury row (it
//!   makes an account of its own, or touches the persona on the other side).
//! - A cross-room loan half moves the other side's persona.
//! - A new kind is not replayed byte-equal, whole or one room alone.
//! - A merged room keeps its `room_cap` slot; a collapsed one loses it.
//! - A persona that left with `reason: merged` is rejected by the table or
//!   still counted as living.
//! - A pre-v4 loan event gains `transfer_id`/`side` on re-serialising.

mod support;

use std::collections::BTreeMap;

use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId, SessionId, VoteId};
use room_core::kinds::*;
use room_store::{Store, rebuild};
use support::*;

const A: &str = "room_1";
const B: &str = "room_2";

fn put_in(s: &mut Store, room: &str, day: u32, body: EventKind) {
    let new = s
        .new_event(Actor::system("society"), body)
        .session(SessionId::new(room))
        .day(day);
    s.append(new).unwrap();
}

/// Both halves of one fact, one `append_all` transaction.
fn put_both(s: &mut Store, a: EventKind, b: EventKind) {
    let ea = s
        .new_event(Actor::system("society"), a)
        .session(SessionId::new(A))
        .day(3);
    let eb = s
        .new_event(Actor::system("society"), b)
        .session(SessionId::new(B))
        .day(3);
    s.append_all(vec![ea, eb]).unwrap();
}

fn started(s: &mut Store, room: &str) {
    put_in(
        s,
        room,
        1,
        EventKind::RoomStarted(RoomStarted {
            rng_seed: 1,
            seating: vec![],
            rules: vec![],
            config: serde_json::json!({}),
            founding: None,
        }),
    );
}

fn ended(s: &mut Store, room: &str, reason: StopReason) {
    put_in(
        s,
        room,
        4,
        EventKind::RoomEnded(RoomEnded {
            reason,
            days: 4,
            note: None,
        }),
    );
}

fn bal(s: &Store, room: &str) -> BTreeMap<String, i64> {
    s.balances(&RoomId::new(room)).unwrap()
}

fn mint(to: Account, amount: u32) -> EventKind {
    EventKind::WealthMinted(WealthMinted {
        to,
        amount,
        why: MintWhy::Seed,
        note_id: None,
        cited_by: None,
    })
}

fn paid(from: Account, to: Account, amount: u32, side: PaySide) -> EventKind {
    EventKind::WealthPaid(WealthPaid {
        transfer_id: "xfer_0001".into(),
        from,
        to,
        amount,
        memo: "m".into(),
        side,
    })
}

fn loan(side: Option<PaySide>) -> EventKind {
    EventKind::LoanMade(LoanMade {
        loan_id: "loan_0001".into(),
        lender: p("a"),
        borrower: p("x"),
        amount: 3,
        due_day: 9,
        terms: "t".into(),
        interest: 0,
        transfer_id: Some("xfer_0002".into()),
        side,
    })
}

fn r(id: &str) -> RoomId {
    RoomId::new(id)
}

fn vote() -> VoteId {
    VoteId::new("vote_0001")
}

/// Two rooms, each with a persona, a treasury and every v4 kind.
fn world() -> Store {
    let mut s = fresh();
    started(&mut s, A);
    started(&mut s, B);
    for (room, id) in [(A, "a"), (B, "x")] {
        put_in(&mut s, room, 1, born(id));
        put_in(&mut s, room, 1, versioned(id, 1, None));
        put_in(&mut s, room, 2, mint(Account::Persona(p(id)), 10));
        put_in(&mut s, room, 2, mint(Account::Treasury, 20));
    }
    put_in(
        &mut s,
        A,
        3,
        EventKind::TiesOffered(TiesOffered {
            offer_id: "offer_0001".into(),
            vote_id: vote(),
            room: r(A),
            day: 3,
        }),
    );
    let opened = EventKind::TiesOpened(TiesOpened {
        tie_id: "tie_0001".into(),
        rooms: vec![r(A), r(B)],
        offers: vec!["offer_0001".into(), "offer_0002".into()],
    });
    put_both(&mut s, opened.clone(), opened);
    put_in(
        &mut s,
        B,
        3,
        EventKind::BoardPosted(BoardPosted {
            post_id: "post_0001".into(),
            tie_id: "tie_0001".into(),
            room: r(B),
            text: "hello".into(),
        }),
    );
    // Treasury A pays treasury B: two halves, each naming the other room.
    put_both(
        &mut s,
        paid(Account::Treasury, Account::Room(r(B)), 5, PaySide::Debit),
        paid(Account::Room(r(A)), Account::Treasury, 5, PaySide::Credit),
    );
    // A cross-room loan: a lends to x.
    put_both(
        &mut s,
        loan(Some(PaySide::Debit)),
        loan(Some(PaySide::Credit)),
    );
    put_in(
        &mut s,
        A,
        3,
        EventKind::LoanRepaid(LoanRepaid {
            loan_id: "loan_0001".into(),
            principal: Some(3),
            interest: Some(0),
            transfer_id: Some("xfer_0003".into()),
            side: Some(PaySide::Credit),
        }),
    );
    put_in(
        &mut s,
        A,
        3,
        EventKind::MergeOffered(MergeOffered {
            offer_id: "offer_0003".into(),
            vote_id: vote(),
            room: r(A),
            day: 3,
        }),
    );
    put_in(
        &mut s,
        B,
        3,
        EventKind::MergeLapsed(MergeLapsed {
            offer_id: "offer_0009".into(),
            reason: "no answer".into(),
            merge_id: None, // v4 final review
        }),
    );
    put_in(
        &mut s,
        B,
        3,
        EventKind::TiesLapsed(TiesLapsed {
            offer_id: "offer_0008".into(),
            reason: "ended".into(),
        }),
    );
    let agreed = EventKind::MergeAgreed(MergeAgreed {
        merge_id: "merge_0001".into(),
        host: r(A),
        absorbed: r(B),
        offers: vec!["offer_0003".into(), "offer_0004".into()],
    });
    put_both(&mut s, agreed.clone(), agreed);
    put_in(
        &mut s,
        B,
        3,
        EventKind::FoundingEndowed(FoundingEndowed {
            founding_id: "found_0001".into(),
            vote_id: vote(),
            amount: 2,
        }),
    );
    // B merges into A: its resident leaves, the treasury is paid over.
    put_in(
        &mut s,
        B,
        4,
        EventKind::PersonaDeparted(PersonaDeparted {
            persona_id: p("x"),
            to: r(A),
            reason: DepartReason::Merged,
            move_id: "move_0001".into(),
            coins: 7,
            day: 4,
        }),
    );
    put_both(
        &mut s,
        paid(Account::Room(r(B)), Account::Treasury, 15, PaySide::Credit),
        paid(Account::Treasury, Account::Room(r(A)), 15, PaySide::Debit),
    );
    put_in(
        &mut s,
        B,
        4,
        EventKind::TiesClosed(TiesClosed {
            tie_id: "tie_0001".into(),
            vote_id: None,
            by_room: r(B),
            reason: "merged".into(),
        }),
    );
    put_in(
        &mut s,
        B,
        4,
        EventKind::RoomMerged(RoomMerged {
            merge_id: "merge_0001".into(),
            into: r(A),
            residents: vec![p("x")],
            treasury: 15,
        }),
    );
    ended(&mut s, B, StopReason::Merged);
    put_in(
        &mut s,
        A,
        4,
        EventKind::MergeReceived(MergeReceived {
            merge_id: "merge_0001".into(),
            from: r(B),
            arrived: vec![p("x.2")],
        }),
    );
    s
}

#[test]
fn a_room_half_moves_only_its_own_treasury() {
    let mut s = fresh();
    started(&mut s, A);
    put_in(&mut s, A, 1, born("a"));
    put_in(&mut s, A, 1, versioned("a", 1, None));
    put_in(&mut s, A, 2, mint(Account::Treasury, 20));
    put_in(&mut s, A, 2, mint(Account::Persona(p("a")), 4));
    let before = bal(&s, A);
    put_in(
        &mut s,
        A,
        3,
        paid(Account::Treasury, Account::Room(r(B)), 5, PaySide::Debit),
    );
    let after = bal(&s, A);
    assert_eq!(after["treasury"], before["treasury"] - 5);
    assert_eq!(after["p:a"], before["p:a"]);
    assert_eq!(after.len(), before.len(), "a room half made an account");
    assert!(after.keys().all(|k| !k.contains("room")));
    // The credit half names the sender as a room and moves only A's treasury.
    put_in(
        &mut s,
        A,
        3,
        paid(Account::Room(r(B)), Account::Treasury, 2, PaySide::Credit),
    );
    let last = bal(&s, A);
    assert_eq!(last["treasury"], after["treasury"] + 2);
    assert_eq!(last.len(), after.len());
    // The account serialises as {"room": id}.
    assert_eq!(
        serde_json::to_value(Account::Room(r(B))).unwrap(),
        serde_json::json!({"room": "room_2"})
    );
}

#[test]
fn a_loan_half_moves_only_its_own_side() {
    let mut s = fresh();
    for (room, id) in [(A, "a"), (B, "x")] {
        started(&mut s, room);
        put_in(&mut s, room, 1, born(id));
        put_in(&mut s, room, 1, versioned(id, 1, None));
        put_in(&mut s, room, 2, mint(Account::Persona(p(id)), 10));
    }
    put_in(&mut s, A, 3, loan(Some(PaySide::Debit)));
    put_in(&mut s, B, 3, loan(Some(PaySide::Credit)));
    assert_eq!(bal(&s, A)["p:a"], 7);
    assert!(!bal(&s, A).contains_key("p:x"));
    assert_eq!(bal(&s, B)["p:x"], 13);
    assert!(!bal(&s, B).contains_key("p:a"));
    // Without a side the loan is whole, as before v4.
    let mut t = fresh();
    started(&mut t, A);
    for id in ["a", "x"] {
        put_in(&mut t, A, 1, born(id));
        put_in(&mut t, A, 1, versioned(id, 1, None));
        put_in(&mut t, A, 2, mint(Account::Persona(p(id)), 10));
    }
    put_in(&mut t, A, 3, loan(None));
    assert_eq!((bal(&t, A)["p:a"], bal(&t, A)["p:x"]), (7, 13));
}

#[test]
fn old_loan_events_reserialise_identically() {
    let old = serde_json::json!({"kind": "loan.made", "payload": {
        "loan_id": "loan_0001", "lender": "a", "borrower": "b",
        "amount": 3, "due_day": 9, "terms": "t"}});
    let k: EventKind = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&k).unwrap(), old);
    let old = serde_json::json!({"kind": "loan.repaid", "payload": {"loan_id": "loan_0001"}});
    let k: EventKind = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&k).unwrap(), old);
}

#[test]
fn every_v4_kind_replays_whole_and_per_room() {
    let live = world();
    let all = live.events(None).unwrap();
    let names: std::collections::BTreeSet<&str> = all.iter().map(|e| e.body.name()).collect();
    for kind in [
        "ties.offered",
        "ties.opened",
        "ties.lapsed",
        "ties.closed",
        "board.posted",
        "merge.offered",
        "merge.lapsed",
        "merge.agreed",
        "room.merged",
        "merge.received",
        "founding.endowed",
    ] {
        assert!(names.contains(kind), "{kind} is not in the replayed store");
    }
    let rebuilt = rebuild(&all, None).unwrap();
    assert!(
        live.dump().unwrap() == rebuilt.dump().unwrap(),
        "whole replay differs"
    );
    for id in [A, B] {
        let room = r(id);
        let events = live.session_events(&SessionId::new(id)).unwrap();
        let alone = rebuild(&events, None).unwrap();
        assert_eq!(
            alone.balances(&room).unwrap(),
            live.balances(&room).unwrap(),
            "{id}"
        );
        assert_eq!(
            alone.ledger_rows(&room, None).unwrap(),
            live.ledger_rows(&room, None).unwrap(),
            "{id}"
        );
        // Each room's log re-serialises through serde unchanged.
        for e in &events {
            let j = serde_json::to_value(&e.body).unwrap();
            let back: EventKind = serde_json::from_value(j.clone()).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), j);
        }
    }
    // The merged room is whole without the host's log.
    let b = r(B);
    assert_eq!(live.balances(&b).unwrap()["treasury"], 20 + 5 - 15);
    assert!(live.living_personas(&b).unwrap().is_empty());
}

#[test]
fn a_merged_room_frees_its_slot() {
    let mut s = fresh();
    started(&mut s, A);
    started(&mut s, B);
    started(&mut s, "room_3");
    assert_eq!(s.slot_rooms().unwrap(), 3);
    ended(&mut s, B, StopReason::Merged);
    assert_eq!(s.slot_rooms().unwrap(), 2, "a merged room frees its slot");
    ended(&mut s, A, StopReason::Collapsed);
    assert_eq!(
        s.slot_rooms().unwrap(),
        2,
        "a collapsed room keeps its slot"
    );
    let living: Vec<String> = s
        .living_room_ids()
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(living, ["room_3"]);
}

#[test]
fn a_persona_that_left_in_a_merge_is_not_living() {
    let mut s = fresh();
    started(&mut s, B);
    for id in ["x", "y"] {
        put_in(&mut s, B, 1, born(id));
        put_in(&mut s, B, 1, versioned(id, 1, None));
    }
    put_in(
        &mut s,
        B,
        4,
        EventKind::PersonaDeparted(PersonaDeparted {
            persona_id: PersonaId::new("x"),
            to: r(A),
            reason: DepartReason::Merged,
            move_id: "move_0001".into(),
            coins: 0,
            day: 4,
        }),
    );
    let living: Vec<PersonaId> = s
        .living_personas(&r(B))
        .unwrap()
        .into_iter()
        .map(|l| l.persona_id)
        .collect();
    assert_eq!(living, [p("y")]);
    let reason: String = s
        .conn()
        .query_row(
            "SELECT reason FROM persona_departures WHERE persona_id = 'x'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reason, "merged");
}

/// Migration 17 runs in place on a populated v16 database: the departure
/// rows survive, `merged` is now accepted, the append-only triggers are
/// back and the `living_personas` view still reads the same.
#[test]
fn v16_database_with_departures_migrates_to_v17() {
    let dir = std::env::temp_dir().join(format!("room-store-v17-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("room.db");
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
    }
    let open = || {
        let clock: std::sync::Arc<dyn room_core::time::Clock> =
            std::sync::Arc::new(room_core::time::FakeClock::new(start(), 1));
        Store::open(
            &path,
            clock.clone(),
            std::sync::Arc::new(room_core::id::UlidGen::new(clock)),
        )
        .unwrap()
    };
    let rows = |s: &Store| -> Vec<String> {
        s.conn()
            .prepare(
                "SELECT event_seq || '|' || persona_id || '|' || to_room || '|' || reason \
                 || '|' || move_id || '|' || coins || '|' || day \
                 FROM persona_departures ORDER BY event_seq",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let living = |s: &Store| -> Vec<String> {
        s.conn()
            .prepare("SELECT persona_id FROM living_personas ORDER BY persona_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let depart = |id: &str, reason, n: u32| {
        EventKind::PersonaDeparted(PersonaDeparted {
            persona_id: p(id),
            to: r(A),
            reason,
            move_id: format!("move_{n:04}"),
            coins: n,
            day: 2,
        })
    };
    let (before_rows, before_living) = {
        let mut s = open();
        started(&mut s, B);
        for id in ["m", "f", "stay"] {
            put_in(&mut s, B, 1, born(id));
            put_in(&mut s, B, 1, versioned(id, 1, None));
        }
        put_in(&mut s, B, 2, depart("m", DepartReason::Moved, 1));
        put_in(&mut s, B, 2, depart("f", DepartReason::Founded, 2));
        (rows(&s), living(&s))
    };
    assert_eq!(before_rows.len(), 2);
    assert_eq!(before_living, ["stay"]);

    // Take the file back to schema 16: the old CHECK, no `merged`.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE pd_old AS SELECT * FROM persona_departures;
             DROP TABLE persona_departures;
             CREATE TABLE persona_departures (
                 event_seq INTEGER PRIMARY KEY REFERENCES events(seq),
                 ts TEXT NOT NULL,
                 session_id TEXT NOT NULL,
                 persona_id TEXT NOT NULL,
                 to_room TEXT NOT NULL,
                 reason TEXT NOT NULL CHECK (reason IN ('moved', 'founded')),
                 move_id TEXT NOT NULL UNIQUE,
                 coins INTEGER NOT NULL,
                 day INTEGER NOT NULL,
                 UNIQUE (session_id, persona_id),
                 FOREIGN KEY (session_id, persona_id) REFERENCES personas(session_id, persona_id)
             );
             INSERT INTO persona_departures SELECT * FROM pd_old ORDER BY event_seq;
             DROP TABLE pd_old;
             CREATE TRIGGER persona_departures_no_update BEFORE UPDATE ON persona_departures
             BEGIN SELECT RAISE(ABORT, 'append-only table persona_departures: UPDATE rejected'); END;
             CREATE TRIGGER persona_departures_no_delete BEFORE DELETE ON persona_departures
             BEGIN SELECT RAISE(ABORT, 'append-only table persona_departures: DELETE rejected'); END;
             PRAGMA user_version = 16;",
        )
        .unwrap();
    }
    assert_eq!(room_store::pending_migration(&path).unwrap(), Some(16));

    let mut s = open();
    let version: i64 = s
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 17);
    assert_eq!(rows(&s), before_rows, "departure rows changed");
    assert_eq!(living(&s), before_living, "the view reads differently");

    // `merged` now inserts (through the projection), and replays.
    put_in(&mut s, B, 3, depart("stay", DepartReason::Merged, 3));
    assert_eq!(rows(&s).len(), 3);
    assert!(rows(&s)[2].contains("|merged|"));
    assert!(living(&s).is_empty());

    // The append-only triggers are back.
    for sql in [
        "UPDATE persona_departures SET coins = coins + 1",
        "DELETE FROM persona_departures",
    ] {
        assert!(s.conn().execute(sql, []).is_err(), "{sql} was accepted");
    }
    assert_eq!(rows(&s).len(), 3);
}
