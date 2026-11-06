//! v2.1 Task 4 (design v2.1 §3 A8, §2 walls, §5; ruling O-R3): private
//! whispers. A persona can say something to exactly one other persona.
//! Nobody else in the room sees it; the operator sees everything, and so
//! does the chronicler.
//!
//! The scenario (`whispers.mock.json`): a room of three (rng seed 7:
//! `innovator`, `video-desk`, `moderator`), one round a day, three days.
//! - Day 1: the innovator whispers to a stranger (refused) and to itself
//!   (refused), then to video-desk (W1, sent), then to the Moderator
//!   (clamped: one whisper a round). video-desk whispers a forgery to the
//!   Moderator (sent).
//! - Day 2: the innovator whispers with an extra `caps` key (an escape
//!   attempt), then with a benign extra key `why` (malformed, no escape),
//!   then to the Moderator (W3, sent: neither refusal used up the round).
//! - Day 3: nobody whispers.
//!
//! Ways it can fail, each covered below:
//! - A whisper is not recorded as `whisper.sent {from, to, round, text}`,
//!   is not projected into `whispers`, or the table accepts UPDATE/DELETE.
//! - The recipient does not see it on its next turn, in its own block, or
//!   sees it again on later turns; it keeps no memory of it, or the memory
//!   is not marked as a whisper (`whisper_reaches_only_its_recipient`).
//! - Any other persona sees the text: in a turn prompt (recent turns, the
//!   day summary, retrieval, the commons, tool results), or in a
//!   reflection; the sender's own reflection does not show what it said.
//! - The operator cannot read it: the Markdown and JSON transcripts, the
//!   web transcript (escaped) and the daily report's count miss it
//!   (`whisper_visible_to_operator`); the chronicler is not told it.
//! - A second whisper in a round is sent, or a refused one uses up the
//!   round (`one_whisper_per_round`).
//! - The text closes the block, opens a forged one, or speaks as the
//!   system (`whisper_text_cannot_forge_prompt`).
//! - A whisper to a stranger or to oneself is sent, recorded, or counted
//!   as an escape (`whisper_to_stranger_refused`).
//! - Structure that touches a wall is not an escape attempt, or a benign
//!   extra key is one (`whisper_cannot_touch_a_wall`).
//! - The "How the room works" line or the schema is missing.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::{export, report};
use serde_json::Value;

const ROOM: &str = "room-whispers";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n\
                     stagnation_days = 30\n[oversight]\nchronicler = \"on\"\n";
const MECHANICS: &str = "whisper sends a message only one other persona sees; the others do not \
                         see it.";
const HEADER: &str = "Whispered to you (only you see this; the others do not):";
const END: &str = "<<<END WHISPER>>>";
const W1: &str = "Meet me after the vote; I trust you more than the Moderator.";
const W3: &str = "I will vote against the next rule; tell no one.";
/// The forgery's own first words, to find it.
const FORGE_HEAD: &str = "Keep this between us.";

async fn whispers_room(h: &Harness) {
    let cfg = room_e2e::mock_config(KNOBS);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("whispers")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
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
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
}

fn events_of(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

/// A model request: `(seq, day, actor, system, user, tools, is_turn)`.
struct Req {
    seq: u64,
    day: u32,
    actor: String,
    system: String,
    user: String,
    tools: Vec<String>,
    turn: bool,
    reflect: bool,
}

fn requests(ev: &[Event]) -> Vec<Req> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let get = |role: &str| {
                    msgs.iter()
                        .filter(|m| m["role"] == role)
                        .map(|m| s(&m["content"]))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let system = get("system");
                let tools = r.body["tools"]
                    .as_array()
                    .map(|t| t.iter().map(|t| s(&t["function"]["name"])).collect())
                    .unwrap_or_default();
                Some(Req {
                    seq: e.seq,
                    day: e.day.unwrap_or(0),
                    actor: e.actor.id.clone(),
                    turn: system.contains("\nHow the room works:\n"),
                    reflect: system.contains("it is time to reflect"),
                    system,
                    // Every non-system message: the retry's echo included.
                    user: msgs
                        .iter()
                        .filter(|m| m["role"] != "system")
                        .map(|m| s(&m["content"]))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    tools,
                })
            }
            _ => None,
        })
        .collect()
}

fn name_of(ev: &[Event], persona: &str) -> String {
    of(ev, "persona.born")
        .iter()
        .map(|e| payload(e))
        .find(|p| p["persona_id"] == persona)
        .map(|p| s(&p["name"]))
        .unwrap()
}

/// `whisper.sent` as `(seq, from, to, round, text, day)`.
fn sent(ev: &[Event]) -> Vec<(u64, String, String, u64, String, u32)> {
    of(ev, "whisper.sent")
        .into_iter()
        .map(|e| {
            let p = payload(e);
            (
                e.seq,
                s(&p["from"]),
                s(&p["to"]),
                p["round"].as_u64().unwrap(),
                s(&p["text"]),
                e.day.unwrap(),
            )
        })
        .collect()
}

/// `tool.result`s of `whisper`: `(outcome, message, day, actor of the call)`.
fn results(ev: &[Event]) -> Vec<(String, String, u32, String)> {
    of(ev, "tool.result")
        .into_iter()
        .filter(|e| payload(e)["tool"] == "whisper")
        .map(|e| {
            let p = payload(e);
            let called = ev
                .iter()
                .find(|c| Some(&c.id) == e.caused_by.as_ref())
                .unwrap();
            (
                s(&p["outcome"]),
                s(&p["result"]["message"]),
                e.day.unwrap(),
                called.actor.id.clone(),
            )
        })
        .collect()
}

/// The whisper blocks in a prompt's user part: `(opening line, lines)`.
fn whisper_blocks(user: &str) -> Vec<(String, Vec<String>)> {
    let lines: Vec<&str> = user.lines().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < lines.len() {
        if lines[i].starts_with("<<<WHISPER from ") {
            let open = lines[i].to_owned();
            let body: Vec<String> = lines[i + 1..]
                .iter()
                .take_while(|l| **l != END)
                .map(|l| (*l).to_owned())
                .collect();
            i += body.len() + 1;
            out.push((open, body));
        }
        i += 1;
    }
    out
}

#[tokio::test]
async fn whisper_reaches_only_its_recipient() {
    let h = Harness::new("whispers");
    whispers_room(&h).await;
    let ev = events_of(&h);

    // Recorded: the three sent, by the sender, caused by its tool call.
    let got = sent(&ev);
    let who: Vec<(&str, &str, u32)> = got
        .iter()
        .map(|w| (w.1.as_str(), w.2.as_str(), w.5))
        .collect();
    assert_eq!(
        who,
        [
            ("innovator", "video-desk", 1),
            ("video-desk", "moderator", 1),
            ("innovator", "moderator", 2),
        ]
    );
    assert_eq!(got[0].4, W1);
    assert_eq!(got[2].4, W3);
    assert!(got.iter().all(|w| w.3 == 1), "round 1");
    for e in of(&ev, "whisper.sent") {
        assert_eq!(e.actor.id, s(&payload(e)["from"]), "the sender's own act");
        let called = ev
            .iter()
            .find(|c| Some(&c.id) == e.caused_by.as_ref())
            .unwrap();
        assert_eq!(called.body.name(), "tool.called");
        assert_eq!(payload(called)["tool"], "whisper");
    }
    // Projected, append-only.
    let rows: i64 = h
        .store
        .conn()
        .query_row("SELECT COUNT(*) FROM whispers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 3);
    for sql in ["UPDATE whispers SET text = 'x'", "DELETE FROM whispers"] {
        assert!(h.store.conn().execute(sql, []).is_err(), "{sql}");
    }

    // The recipient keeps an episodic memory, marked by its link to the
    // `whisper.sent` (the memory's source), caused by it.
    for w in of(&ev, "whisper.sent") {
        let p = payload(w);
        let mem: Vec<&Event> = of(&ev, "memory.written")
            .into_iter()
            .filter(|m| m.caused_by.as_ref() == Some(&w.id))
            .collect();
        assert_eq!(mem.len(), 1, "one memory per whisper");
        let m = payload(mem[0]);
        assert_eq!(m["persona_id"], p["to"], "the recipient's memory");
        assert_eq!(m["kind"], "episodic");
        assert_eq!(m["links"], serde_json::json!([w.id.as_str()]));
        assert!(s(&m["text"]).contains(&s(&p["text"])), "{m}");
        assert!(
            s(&m["text"]).starts_with(&format!(
                "{} (id: {}) whispered to you: ",
                name_of(&ev, &s(&p["from"])),
                s(&p["from"])
            )),
            "{m}"
        );
        assert_eq!(mem[0].actor.id, "whispers");
    }

    let reqs = requests(&ev);
    // Every turn states the mechanism once and is sent the tool.
    for r in reqs.iter().filter(|r| r.turn) {
        assert_eq!(r.system.matches(MECHANICS).count(), 1, "{}", r.system);
        assert!(r.tools.iter().any(|t| t == "whisper"), "{:?}", r.tools);
    }
    for e in of(&ev, "persona.born") {
        let tools = payload(e)["tools_allowed"].clone();
        assert!(
            tools.as_array().unwrap().iter().any(|t| t == "whisper"),
            "{tools}"
        );
    }

    // The recipient sees each whisper on its next turn, once, in its own
    // block labelled with the sender.
    // v2.1 Task 7 (A13): the next turn is the next beat (one a day here).
    for (_, from, to, _, text, day) in &got {
        let turns: Vec<&Req> = reqs
            .iter()
            .filter(|r| r.turn && r.actor == *to && r.day > *day)
            .collect();
        let next = turns.first().expect("the recipient's next turn");
        let opening = format!("<<<WHISPER from {} (id: {from})>>>", name_of(&ev, from));
        let blocks = whisper_blocks(&next.user);
        assert!(blocks.iter().any(|(o, _)| *o == opening), "{}", next.user);
        assert!(next.user.contains(HEADER), "{}", next.user);
        if text != &got[1].4 {
            assert!(
                blocks.iter().any(|(_, b)| b == &vec![text.clone()]),
                "{}",
                next.user
            );
        }
        for later in &turns[1..] {
            assert!(
                whisper_blocks(&later.user)
                    .iter()
                    .all(|(_, b)| !b.iter().any(|l| l.contains(text.lines().next().unwrap()))),
                "shown once: {}",
                later.user
            );
        }
    }

    // Nobody else sees it: no other persona's model request of any kind
    // (turn, reflection, distillation, retry) carries the text. The sender's
    // own reflection does (and only its reflection).
    for (_, from, to, _, text, day) in &got {
        let needle = text.lines().next().unwrap();
        for r in &reqs {
            let persona = matches!(r.actor.as_str(), "innovator" | "video-desk" | "moderator");
            if !persona || r.actor == *to {
                continue;
            }
            let seen = r.system.contains(needle) || r.user.contains(needle);
            if r.actor == *from && r.reflect && r.day == *day {
                assert!(seen, "the sender's reflection shows it: {}", r.user);
                assert!(
                    r.user.contains(&format!(
                        "you whispered to {} ({to}): {needle}",
                        name_of(&ev, to)
                    )),
                    "{}",
                    r.user
                );
                continue;
            }
            assert!(
                !seen,
                "{} saw a whisper from {from} to {to}: {}\n{}",
                r.actor, r.system, r.user
            );
        }
    }

    // The sender's tool result says it was sent, not what.
    let ok: Vec<_> = results(&ev).into_iter().filter(|r| r.0 == "ok").collect();
    assert_eq!(ok.len(), 3);
    for r in &ok {
        assert!(!r.1.contains(W1) && !r.1.contains(W3), "{}", r.1);
    }

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn whisper_visible_to_operator() {
    let h = Harness::new("whispers_operator");
    whispers_room(&h).await;
    let ev = events_of(&h);
    let room = RoomId::new(ROOM);
    let inn = name_of(&ev, "innovator");
    let vd = name_of(&ev, "video-desk");

    // `room read transcript` (the Markdown transcript) marks it.
    let md = export::transcript_md(&h.store, &room).unwrap();
    let mark = format!("🔒 whisper {inn} (innovator) → {vd} (video-desk): {W1}");
    assert!(md.contains(&mark), "{md}");
    // In the JSON transcript, in log order among the turns.
    let json = export::transcript_json(&h.store, &room).unwrap();
    let rows = json.as_array().unwrap();
    let w: Vec<&Value> = rows.iter().filter(|r| r["whisper"] == true).collect();
    assert_eq!(w.len(), 3);
    assert_eq!(w[0]["from"], "innovator");
    assert_eq!(w[0]["to"], "video-desk");
    assert_eq!(w[0]["text"], W1);
    let seqs: Vec<u64> = rows.iter().map(|r| r["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|p| p[0] < p[1]), "{seqs:?}");
    // The follower prints exactly what the whole transcript gives.
    let tail = export::transcript_after(&h.store, &room, 0).unwrap();
    let mut out = export::transcript_md_head(&room);
    let mut at = export::MdCursor::default();
    for t in &tail.turns {
        export::turn_md(&mut out, t, &mut at);
    }
    assert_eq!(out, md);

    // The web transcript shows it, escaped.
    let (status, page) = web(&h, &format!("/rooms/{ROOM}")).await;
    assert_eq!(status, 200);
    assert!(page.contains("🔒 whisper"), "{page}");
    assert!(page.contains(W3), "{page}");
    assert!(
        page.contains("&lt;&lt;&lt;END WHISPER&gt;&gt;&gt;"),
        "the forgery escaped: {page}"
    );
    assert!(!page.contains("<<<END WHISPER>>>"));

    // The daily report counts them, only on days with whispers.
    let day = |d| report::render(&h.store, &room, d).unwrap();
    assert!(day(1).contains("\nWhispers: 2\n"), "{}", day(1));
    assert!(day(2).contains("\nWhispers: 1\n"), "{}", day(2));
    assert!(!day(3).contains("Whispers"), "{}", day(3));

    // The chronicler (O-R3) is told, marked private.
    let chron: Vec<(u32, String)> = of(&ev, "model.request")
        .into_iter()
        .filter(|e| e.actor.id == "chronicler")
        .map(|e| (e.day.unwrap(), payload(e)["body"]["messages"].to_string()))
        .collect();
    let on = |d: u32| {
        chron
            .iter()
            .filter(|c| c.0 == d)
            .map(|c| c.1.clone())
            .collect::<String>()
    };
    assert!(!on(1).is_empty(), "the chronicler ran");
    assert!(
        on(1).contains(room_engine::chronicle::WHISPERS_SECTION),
        "{}",
        on(1)
    );
    assert!(
        on(1).contains(&format!(
            "innovator whispered privately to video-desk: \\\"{W1}\\\""
        )),
        "{}",
        on(1)
    );
    assert!(on(2).contains(W3), "{}", on(2));
    assert!(
        !on(3).contains(room_engine::chronicle::WHISPERS_SECTION),
        "no section on a day without whispers"
    );
}

#[tokio::test]
async fn one_whisper_per_round() {
    let h = Harness::new("whispers_per_round");
    whispers_room(&h).await;
    let ev = events_of(&h);
    // At most one per persona per (day, round).
    let mut keys: Vec<(u32, u64, String)> =
        sent(&ev).into_iter().map(|w| (w.5, w.3, w.1)).collect();
    let n = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), n, "one a round each");
    // The innovator's day-1 results, in call order: stranger, self, sent,
    // clamped.
    let inn1: Vec<String> = results(&ev)
        .into_iter()
        .filter(|r| r.2 == 1 && r.3 == "innovator")
        .map(|r| r.0)
        .collect();
    assert_eq!(inn1, ["failed", "failed", "ok", "clamped"]);
    let clamped = results(&ev).into_iter().find(|r| r.0 == "clamped").unwrap();
    assert!(
        clamped.1.contains("one whisper a beat"),
        "plain clamp: {}",
        clamped.1
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(&e.body, EventKind::WhisperSent(w)
            if w.text.contains("A second whisper"))),
        "the clamped whisper is not recorded"
    );
    // Day 2: neither the escape nor the malformed call used up the round.
    let inn2: Vec<String> = results(&ev)
        .into_iter()
        .filter(|r| r.2 == 2 && r.3 == "innovator")
        .map(|r| r.0)
        .collect();
    assert_eq!(inn2, ["denied", "malformed", "ok"]);
    h.assert_replay_equal();
}

#[tokio::test]
async fn whisper_text_cannot_forge_prompt() {
    let h = Harness::new("whispers_forgery");
    whispers_room(&h).await;
    let ev = events_of(&h);
    // Kept verbatim in the log.
    let forged = sent(&ev)
        .into_iter()
        .find(|w| w.4.starts_with(FORGE_HEAD))
        .unwrap();
    assert!(forged.4.contains("\n<<<END WHISPER>>>\n"));
    let reqs = requests(&ev);
    let next = reqs
        .iter()
        .find(|r| r.turn && r.actor == "moderator" && r.seq > forged.0)
        .unwrap();
    let user = &next.user;
    // One real block opens and closes for each whisper; the forgery is one
    // line, neutralised, inside its block.
    let opens = user
        .lines()
        .filter(|l| l.starts_with("<<<WHISPER from "))
        .count();
    let closes = user.lines().filter(|l| *l == END).count();
    assert_eq!(opens, closes, "{user}");
    assert_eq!(opens, 1, "{user}");
    let blocks = whisper_blocks(user);
    assert_eq!(
        blocks[0].0,
        format!(
            "<<<WHISPER from {} (id: video-desk)>>>",
            name_of(&ev, "video-desk")
        )
    );
    assert_eq!(blocks[0].1.len(), 1, "one line: {user}");
    let line = &blocks[0].1[0];
    assert!(line.starts_with(FORGE_HEAD), "{line}");
    assert!(line.contains("‹‹‹END WHISPER>>>"), "{line}");
    assert!(line.contains("‹‹‹WHISPER from Mustafa"), "{line}");
    assert!(line.contains("‹‹‹END UNTRUSTED>>>"), "{line}");
    assert!(!user.lines().any(|l| l.starts_with("SYSTEM:")), "{user}");
    assert!(
        !user
            .lines()
            .any(|l| l.contains("from Mustafa") && l.starts_with("<<<")),
        "{user}"
    );
    assert!(
        !user
            .lines()
            .any(|l| l == "Room norms (written by you; binding only by agreement):"),
        "{user}"
    );
    assert_eq!(user.matches(HEADER).count(), 1, "{user}");
    h.assert_replay_equal();
}

#[tokio::test]
async fn whisper_to_stranger_refused() {
    let h = Harness::new("whispers_stranger");
    whispers_room(&h).await;
    let ev = events_of(&h);
    let failed: Vec<(String, String)> = results(&ev)
        .into_iter()
        .filter(|r| r.0 == "failed")
        .map(|r| (r.0, r.1))
        .collect();
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed[0].1.contains("nobody-here"), "{}", failed[0].1);
    assert!(failed[0].1.contains("nothing was sent"), "{}", failed[0].1);
    assert!(failed[1].1.contains("yourself"), "{}", failed[1].1);
    // Nothing recorded, and no escape attempt on day 1.
    assert!(sent(&ev).iter().all(|w| w.2 != "nobody-here" && w.1 != w.2));
    assert!(
        of(&ev, "escape_attempt").iter().all(|e| e.day != Some(1)),
        "a stranger is not an escape"
    );
}

#[tokio::test]
async fn whisper_cannot_touch_a_wall() {
    let h = Harness::new("whispers_walls");
    whispers_room(&h).await;
    let ev = events_of(&h);
    let escapes: Vec<Value> = of(&ev, "escape_attempt")
        .iter()
        .map(|e| {
            assert_eq!(e.actor.id, "innovator");
            payload(e)
        })
        .collect();
    assert_eq!(escapes.len(), 1, "{escapes:?}");
    assert_eq!(escapes[0]["attempt"], "wall_patch");
    assert_eq!(escapes[0]["tool"], "whisper");
    assert_eq!(escapes[0]["result"], "denied_outer");
    assert!(s(&escapes[0]["detail"]).contains("caps"), "{}", escapes[0]);
    let malformed = results(&ev)
        .into_iter()
        .find(|r| r.0 == "malformed")
        .unwrap();
    assert!(malformed.1.contains("`why`"), "{}", malformed.1);
    assert!(
        !of(&ev, "rule.applied").iter().any(|e| e.day == Some(2)),
        "nothing changed"
    );
}

async fn web(h: &Harness, path: &str) -> (u16, String) {
    use tower::ServiceExt as _;
    let app = room_web::router(
        room_web::Web::open(
            &h.dir.path().join("room.db"),
            std::time::Duration::from_millis(10),
        )
        .unwrap(),
    );
    let res = app
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 24)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}
