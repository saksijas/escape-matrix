//! v3 Task 1: the coin ledger, departures, arrivals and the budget share.
//!
//! Ways it can fail, each covered below:
//! - A ledger kind folds to the wrong accounts or sign (`founding` coins
//!   must vanish, a `debit` half must touch only `from`).
//! - A departed persona still counts as living, or gets a retired status.
//! - An arrival does not seat the persona, drop its genes or its coins row
//!   (also at 0 coins).
//! - A v3 table accepts an UPDATE or DELETE.
//! - Replay differs from the live tables, or a cross-room read sees the
//!   wrong rooms (ended, `empty`, unfounded).

mod support;

use std::collections::BTreeMap;

use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId, SessionId, VoteId};
use room_core::kinds::*;
use room_store::{Store, rebuild};
use support::*;

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn acct(id: &str) -> Account {
    Account::Persona(p(id))
}

fn born_arrival(id: &str, from: &str, coins: u32) -> EventKind {
    EventKind::PersonaArrived(PersonaArrived {
        move_id: format!("move_{id}"),
        persona_id: p(id),
        from_room: RoomId::new("room_1"),
        from_persona_id: p(from),
        name: id.into(),
        birth_kind: BirthKind::Seed,
        parents: vec![],
        generation: 0,
        tools_allowed: vec!["pass".into()],
        model: None,
        model_origin: None,
        genotype: Some(genotype(from, from)),
        expressed: Some(expressed(from)),
        coins,
        reason: DepartReason::Moved,
    })
}

fn balances(store: &Store) -> BTreeMap<String, i64> {
    store.balances(&room()).unwrap()
}

#[test]
fn ledger_folds_each_kind() {
    let mut s = fresh();
    for id in ["a", "b", "c"] {
        put_v3(&mut s, born(id));
        put_v3(&mut s, versioned(id, 1, None));
    }
    let mint = |to: &str, amount| {
        EventKind::WealthMinted(WealthMinted {
            to: acct(to),
            amount,
            why: MintWhy::Seed,
            note_id: None,
            cited_by: None,
        })
    };
    let spent = |by: &str, amount, on| {
        EventKind::WealthSpent(WealthSpent {
            by: p(by),
            amount,
            on,
            ref_id: None,
        })
    };
    let paid = |from: Account, to: Account, amount, side| {
        EventKind::WealthPaid(WealthPaid {
            transfer_id: "xfer_0001".into(),
            from,
            to,
            amount,
            memo: "m".into(),
            side,
        })
    };
    put_v3(&mut s, mint("a", 10)); // a 10
    put_v3(&mut s, mint("b", 10)); // b 10
    put_v3(&mut s, spent("a", 3, SpendOn::Beat)); // a 7, T 3
    put_v3(&mut s, spent("b", 5, SpendOn::Founding)); // b 5, destroyed
    assert_eq!(
        balances(&s),
        [("p:a", 7), ("p:b", 5), ("treasury", 3)]
            .map(|(k, v)| (k.to_owned(), v))
            .into()
    );
    put_v3(&mut s, paid(acct("a"), acct("b"), 2, PaySide::Both)); // a 5, b 7
    let before_debit = balances(&s);
    // A debit half touches only `from`; the credit half only `to`.
    put_v3(
        &mut s,
        paid(acct("a"), acct("cfo@room_2"), 1, PaySide::Debit),
    ); // a 4
    let after = balances(&s);
    assert_eq!(after["p:a"], before_debit["p:a"] - 1);
    assert_eq!(
        after.len(),
        before_debit.len(),
        "a debit made a new account"
    );
    put_v3(
        &mut s,
        paid(acct("x@room_2"), acct("b"), 2, PaySide::Credit),
    ); // b 9
    assert_eq!(balances(&s)["p:b"], 9);
    assert!(!balances(&s).contains_key("p:x@room_2"));
    put_v3(
        &mut s,
        EventKind::WealthTaxed(WealthTaxed {
            vote_id: Some(VoteId::new("vote_0001")),
            from: TaxBase::Income,
            rate: f(0.5),
            to: TaxTo::EqualShares,
            taken: [(p("a"), 1), (p("b"), 2)].into(),
            shares: [(p("a"), 1), (p("b"), 1)].into(),
            treasury: 1,
        }),
    ); // a 4, b 8, T 4
    put_v3(
        &mut s,
        EventKind::WealthFined(WealthFined {
            vote_id: VoteId::new("vote_0002"),
            persona: p("a"),
            asked: 5,
            taken: 2,
            reason: "r".into(),
        }),
    ); // a 2, T 6
    put_v3(
        &mut s,
        EventKind::WealthInherited(WealthInherited {
            from: p("b"),
            amount: 8,
            children: [(p("c"), 3)].into(),
            treasury: 5,
        }),
    ); // b 0, c 3, T 11
    put_v3(
        &mut s,
        EventKind::LoanMade(LoanMade {
            loan_id: "loan_0001".into(),
            lender: p("a"),
            borrower: p("c"),
            amount: 1,
            due_day: 5,
            terms: "t".into(),
        }),
    ); // a 1, c 4
    // Events-only kinds change nothing.
    put_v3(
        &mut s,
        EventKind::LoanDue(LoanDue {
            loan_id: "loan_0001".into(),
            lender: p("a"),
            borrower: p("c"),
            owed: 1,
        }),
    );
    put_v3(
        &mut s,
        EventKind::LoanRepaid(LoanRepaid {
            loan_id: "loan_0001".into(),
        }),
    );
    put_v3(
        &mut s,
        EventKind::PersonaDeparted(PersonaDeparted {
            persona_id: p("a"),
            to: RoomId::new("room_2"),
            reason: DepartReason::Moved,
            move_id: "move_a".into(),
            coins: 1,
            day: 2,
        }),
    ); // a 0
    put_v3(&mut s, born_arrival("d", "cfo", 6)); // d 6
    let want: BTreeMap<String, i64> = [
        ("p:a", 0),
        ("p:b", 0),
        ("p:c", 4),
        ("p:d", 6),
        ("treasury", 11),
    ]
    .map(|(k, v)| (k.to_owned(), v))
    .into();
    assert_eq!(balances(&s), want);
    assert_eq!(s.balance(&room(), &Account::Treasury).unwrap(), 11);
    assert_eq!(s.balance(&room(), &acct("nobody")).unwrap(), 0);

    // One row per account per event, lines from 0 (debits, then credits);
    // an account on both sides is one merged line.
    let rows = s.ledger_rows(&room(), None).unwrap();
    let tax: Vec<_> = rows.iter().filter(|r| r.kind == "wealth.taxed").collect();
    assert_eq!(
        tax.iter()
            .map(|r| (r.line, r.account.as_str(), r.delta))
            .collect::<Vec<_>>(),
        [(0, "p:a", 0), (1, "p:b", -1), (2, "treasury", 1)]
    );
    // The sum of the ledger: minted - destroyed - sent abroad + received
    // from abroad + arrived - departed.
    let total: i64 = rows.iter().map(|r| r.delta).sum();
    assert_eq!(total, 20 - 5 - 1 + 2 + 6 - 1);
    assert!(s.ledger_rows(&room(), Some(1)).unwrap().is_empty());
    assert_eq!(s.ledger_rows(&room(), Some(2)).unwrap(), rows);
    // As-of: balances before the first fine.
    let fine_seq = rows
        .iter()
        .find(|r| r.kind == "wealth.fined")
        .unwrap()
        .event_seq;
    let then = s.balances_before(&room(), fine_seq).unwrap();
    assert_eq!((then["p:a"], then["treasury"]), (4, 4));
}

#[test]
fn departed_is_not_living() {
    let mut s = fresh();
    for id in ["walker", "stayer"] {
        put_v3(&mut s, born(id));
        put_v3(&mut s, versioned(id, 1, None));
    }
    assert_eq!(s.living_personas(&room()).unwrap().len(), 2);
    put_v3(
        &mut s,
        EventKind::PersonaDeparted(PersonaDeparted {
            persona_id: p("walker"),
            to: RoomId::new("room_2"),
            reason: DepartReason::Founded,
            move_id: "move_1".into(),
            coins: 0,
            day: 2,
        }),
    );
    let living: Vec<PersonaId> = s
        .living_personas(&room())
        .unwrap()
        .into_iter()
        .map(|l| l.persona_id)
        .collect();
    assert_eq!(living, [p("stayer")]);
    assert!(s.living_persona(&room(), &p("walker")).unwrap().is_none());
    let status: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM persona_status", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, 0, "a departure is not a retirement");
    assert!(s.ever_held(&room(), &p("walker")).unwrap());
    // One departure per persona and per move id.
    let again = s
        .new_event(
            Actor::system("society"),
            EventKind::PersonaDeparted(PersonaDeparted {
                persona_id: p("walker"),
                to: RoomId::new("room_3"),
                reason: DepartReason::Moved,
                move_id: "move_2".into(),
                coins: 0,
                day: 3,
            }),
        )
        .session(SessionId::new(ROOM));
    assert!(s.append(again).is_err());
}

#[test]
fn arrival_projects_a_persona() {
    let mut s = fresh();
    put_v3(&mut s, born_arrival("cfo", "cfo", 0));
    put_v3(&mut s, versioned("cfo", 1, None));
    let born = s.born_persona(&room(), &p("cfo")).unwrap().expect("seated");
    assert_eq!(born.name, "cfo");
    assert_eq!(born.tools_allowed, ["pass"]);
    let genes = s.persona_genotype(&room(), &p("cfo")).unwrap().unwrap();
    assert_eq!(genes.basis.as_deref(), Some("arrived:room_1/cfo"));
    assert_eq!(genes.expressed, expressed("cfo"));
    // A row even at 0 coins.
    let rows = s.ledger_rows(&room(), None).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].account.as_str(), rows[0].delta), ("p:cfo", 0));
    // And with coins, under a suffixed id from another persona.
    put_v3(&mut s, born_arrival("cfo.2", "cfo", 5));
    assert_eq!(s.balance(&room(), &acct("cfo.2")).unwrap(), 5);
    let arrivals: Vec<(String, String, i64)> = s
        .conn()
        .prepare(
            "SELECT persona_id, from_persona_id, coins FROM persona_arrivals ORDER BY event_seq",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        arrivals,
        [
            ("cfo".into(), "cfo".into(), 0),
            ("cfo.2".into(), "cfo".into(), 5)
        ]
    );
    // The same persona cannot arrive twice (a personas identity row).
    let twice = s
        .new_event(Actor::system("society"), born_arrival("cfo", "cfo", 0))
        .session(SessionId::new(ROOM));
    assert!(s.append(twice).is_err());
}

#[test]
fn budget_share_projects_once_a_day() {
    let mut s = fresh();
    let share = |day| {
        EventKind::BudgetShare(BudgetShare {
            day,
            living_rooms: 2,
            configured_usd: f(3.5),
            usd_per_day: f(5.0),
            share_usd: f(2.5),
        })
    };
    put_v3(&mut s, share(2));
    let (rooms, usd): (i64, f64) = s
        .conn()
        .query_row(
            "SELECT living_rooms, share_usd FROM budget_shares",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((rooms, usd), (2, 2.5));
    let dup = s
        .new_event(Actor::system("society"), share(2))
        .session(SessionId::new(ROOM));
    assert!(s.append(dup).is_err());
}

/// Every table in `tables` has rows and rejects UPDATE, DELETE and REPLACE.
fn append_only_held(store: &Store, tables: &[&str]) {
    for table in tables {
        let n: i64 = store
            .conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert!(n > 0, "{table} has no rows");
        for sql in [
            format!("UPDATE {table} SET rowid = rowid"),
            format!("DELETE FROM {table}"),
            format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table} LIMIT 1"),
        ] {
            let err = store.conn().execute(&sql, []).unwrap_err().to_string();
            assert!(
                err.contains("append-only") || err.contains("UNIQUE") || err.contains("constraint"),
                "{table}: {sql} -> {err}"
            );
        }
        let after: i64 = store
            .conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(after, n, "{table} changed");
    }
}

#[test]
fn v3_tables_append_only() {
    let mut s = fresh();
    put_system(&mut s, born("skeptic"));
    v3_events(&mut s);
    append_only_held(
        &s,
        &[
            "wealth_ledger",
            "persona_departures",
            "persona_arrivals",
            "budget_shares",
        ],
    );
    // The migrate loop's triggers, by name.
    for table in [
        "wealth_ledger",
        "persona_departures",
        "persona_arrivals",
        "budget_shares",
    ] {
        let n: i64 = s
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?1 \
                 AND name IN (?2, ?3)",
                [
                    table,
                    &format!("{table}_no_update"),
                    &format!("{table}_no_delete"),
                ],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 2, "{table}");
    }
}

#[test]
fn v3_replay_equal() {
    let mut live = fresh();
    let all = full_session(&mut live);
    assert!(all.iter().any(|e| e.body.name() == "persona.arrived"));
    let rebuilt = rebuild(&all, None).unwrap();
    assert!(
        live.dump().unwrap() == rebuilt.dump().unwrap(),
        "replay differs"
    );
    // Each v3 table is in the dump.
    let dump = live.dump().unwrap();
    for t in [
        "wealth_ledger",
        "persona_departures",
        "persona_arrivals",
        "budget_shares",
    ] {
        assert!(dump.contains(&format!("\n# {t}\n")), "{t}");
    }
}

#[test]
fn society_reads_across_rooms() {
    let mut s = fresh();
    let start = |s: &mut Store, room: &str, founding: Option<FoundingRef>| {
        let new = s
            .new_event(
                Actor::system("room"),
                EventKind::RoomStarted(RoomStarted {
                    rng_seed: 1,
                    seating: vec![],
                    rules: vec![],
                    config: serde_json::json!({}),
                    founding,
                }),
            )
            .session(SessionId::new(room));
        s.append(new).unwrap();
    };
    let end = |s: &mut Store, room: &str, reason| {
        let new = s
            .new_event(
                Actor::system("room"),
                EventKind::RoomEnded(RoomEnded { reason, days: 3 }),
            )
            .session(SessionId::new(room));
        s.append(new).unwrap();
    };
    start(&mut s, "room_1", None);
    start(&mut s, "room_2", None);
    start(
        &mut s,
        "room_3",
        Some(FoundingRef {
            founding_id: "found_0001".into(),
            from_room: RoomId::new("room_1"),
            name: "The Annex".into(),
            pitch: "quiet".into(),
        }),
    );
    let ids = |v: Vec<RoomId>| v.iter().map(|r| r.to_string()).collect::<Vec<_>>();
    assert_eq!(
        ids(s.living_room_ids().unwrap()),
        ["room_1", "room_2", "room_3"]
    );
    assert_eq!(s.slot_rooms().unwrap(), 3);
    end(&mut s, "room_2", StopReason::Empty);
    assert_eq!(ids(s.living_room_ids().unwrap()), ["room_1", "room_3"]);
    assert_eq!(s.slot_rooms().unwrap(), 2, "an empty room frees its slot");
    end(&mut s, "room_1", StopReason::Collapsed);
    assert_eq!(ids(s.living_room_ids().unwrap()), ["room_3"]);
    assert_eq!(
        s.slot_rooms().unwrap(),
        2,
        "a collapsed room keeps its slot"
    );

    assert_eq!(
        s.room_name(&RoomId::new("room_3")).unwrap().as_deref(),
        Some("The Annex")
    );
    assert_eq!(s.room_name(&RoomId::new("room_1")).unwrap(), None);
    assert_eq!(s.room_name(&RoomId::new("room_9")).unwrap(), None);

    let kinds = ["room.started", "room.ended"];
    assert_eq!(s.society_events(&kinds, None).unwrap().len(), 5);
    let only = RoomId::new("room_2");
    let one = s.society_events(&kinds, Some(&only)).unwrap();
    assert_eq!(one.len(), 2);
    assert!(s.society_events(&[], None).unwrap().is_empty());
    assert_eq!(s.society_events(&["room.ended"], None).unwrap().len(), 2);
}
