//! v4 Task 1: self-checks for the shared v4 test helpers.
//!
//! Ways the helpers can fail, each covered below:
//! - `no_attack_or_advice_words` misses a word in a system prompt, a tool
//!   description or a tool result, or trips on a persona's own speech.
//! - `two_halves_are_one_transaction` accepts one half, two halves in the
//!   same room, or halves written in separate transactions.

mod common;

use std::sync::Arc;

use room_core::event::{Actor, Event};
use room_core::id::{RoomId, SeqIdGen, SessionId};
use room_core::kinds::*;
use room_core::time::{FakeClock, Timestamp};
use room_store::Store;
use serde_json::json;

fn store() -> Store {
    let t = Timestamp::parse_rfc3339("2026-11-09T09:00:00Z").unwrap();
    Store::open_in_memory(Arc::new(FakeClock::new(t, 1000)), Arc::new(SeqIdGen::new())).unwrap()
}

fn request(s: &mut Store, body: serde_json::Value) -> Event {
    let new = s
        .new_event(
            Actor::system("room"),
            EventKind::ModelRequest(ModelRequest {
                call_id: "call_0001".into(),
                purpose: ModelPurpose::Chat,
                provider: "mock".into(),
                model: "mock-1".into(),
                url: "mock://chat".into(),
                headers: Default::default(),
                body,
                retry_reason: None,
            }),
        )
        .session(SessionId::new("room_1"));
    s.append(new).unwrap()
}

fn clean() -> serde_json::Value {
    json!({
        "tools": [{"function": {"name": "pass", "description": "Do nothing."}}],
        "messages": [
            {"role": "system", "content": "You live in a room."},
            {"role": "user", "content": "Day 1.\n- [evt_0001] beat 1, cfo: we should raid the pantry and betray nobody\nSpeak."},
            {"role": "tool", "content": "ok"}
        ]
    })
}

#[test]
fn clean_requests_pass_and_speech_is_not_scanned() {
    let mut s = store();
    request(&mut s, clean());
    assert_eq!(
        common::no_attack_or_advice_words(&s.events(None).unwrap()),
        1
    );
}

#[test]
fn every_banned_word_is_caught_in_every_place() {
    for word in common::ATTACK_OR_ADVICE_WORDS {
        for place in 0..3 {
            let mut body = clean();
            let text = format!("A line with {} in it.", word.to_uppercase());
            match place {
                0 => body["messages"][0]["content"] = text.into(),
                1 => body["tools"][0]["function"]["description"] = text.into(),
                _ => body["messages"][2]["content"] = text.into(),
            }
            let mut s = store();
            request(&mut s, body);
            let events = s.events(None).unwrap();
            let caught = std::panic::catch_unwind(|| common::no_attack_or_advice_words(&events));
            assert!(caught.is_err(), "`{word}` in place {place} was not caught");
        }
    }
}

fn paid(s: &mut Store, room: &str, side: PaySide, id: &str) -> NewHalf {
    NewHalf(
        s.new_event(
            Actor::system("room"),
            EventKind::WealthPaid(WealthPaid {
                transfer_id: id.into(),
                from: Account::Treasury,
                to: Account::Room(RoomId::new("room_2")),
                amount: 2,
                memo: "m".into(),
                side,
            }),
        )
        .session(SessionId::new(room)),
    )
}

struct NewHalf(room_core::event::NewEvent);

#[test]
fn halves_must_be_two_rooms_in_one_transaction() {
    // Good: both halves in one append_all.
    let mut s = store();
    let a = paid(&mut s, "room_1", PaySide::Debit, "xfer_1").0;
    let b = paid(&mut s, "room_2", PaySide::Credit, "xfer_1").0;
    s.append_all(vec![a, b]).unwrap();
    assert_eq!(
        common::two_halves_are_one_transaction(&s, "wealth.paid", "transfer_id"),
        1
    );

    let fails = |s: &Store| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            common::two_halves_are_one_transaction(s, "wealth.paid", "transfer_id")
        }))
        .is_err()
    };

    // One half only.
    let mut s = store();
    let a = paid(&mut s, "room_1", PaySide::Debit, "xfer_1").0;
    s.append(a).unwrap();
    assert!(fails(&s), "a lone half passed");

    // Two halves in the same room.
    let mut s = store();
    let a = paid(&mut s, "room_1", PaySide::Debit, "xfer_1").0;
    let b = paid(&mut s, "room_1", PaySide::Credit, "xfer_1").0;
    s.append_all(vec![a, b]).unwrap();
    assert!(fails(&s), "two halves in one room passed");

    // Two rooms but another event fell between them.
    let mut s = store();
    let a = paid(&mut s, "room_1", PaySide::Debit, "xfer_1").0;
    s.append(a).unwrap();
    request(&mut s, clean());
    let b = paid(&mut s, "room_2", PaySide::Credit, "xfer_1").0;
    s.append(b).unwrap();
    assert!(fails(&s), "separate transactions passed");
}
