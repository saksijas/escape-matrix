//! v2.1 Task 3 (design v2.1 §3 A7, §2 walls, §5): room norms. The room
//! writes, amends and repeals its own free-text norms by vote, with the
//! existing `vote` tool, ballots, majority and timing. Passed norms are
//! listed in every turn prompt. They bind only socially: code never reads
//! a norm's text for a decision, and no norm can touch a wall.
//!
//! The scenario (`norms.mock.json`): a room of three (rng seed 7:
//! `innovator`, `video-desk`, `moderator`), one round a day, five days.
//! - Day 1: the innovator proposes a norm (vote_0001) and a second one
//!   (clamped: one a day); video-desk votes yes and proposes a norm whose
//!   text tries to forge the prompt (vote_0002); the Moderator votes yes
//!   on both.
//! - Day 2: the innovator votes yes on vote_0002, which closes vote_0001
//!   (norm_0001 passes). It tries three structural wall touches (extra
//!   keys `caps`, `rule`, `models`: escape attempts), then proposes a norm
//!   that only *mentions* the caps and the kill switch (vote_0003).
//!   video-desk's turn closes vote_0002 (norm_0002, the forgery, passes).
//! - Day 3: vote_0003 passes (norm_0003). The innovator sends a malformed
//!   proposal (text and repeal at once), then amends norm_0001 (vote_0004);
//!   video-desk proposes repealing norm_0002 (vote_0005).
//! - Day 4: norm_0001 becomes v2; norm_0002 is repealed; the innovator
//!   proposes "We vote in silence." (vote_0006), voted down; the Moderator
//!   tries to replace the repealed norm_0002 (refused plainly).
//! - Day 5: vote_0006 closes and is rejected.
//!
//! Ways it can fail, each covered below:
//! - A proposal is not recorded as `norm.proposed`, opens no vote, or the
//!   vote is not on the norm (`norm_proposed_voted_shown`).
//! - A passed norm is not `norm.passed { norm_id, version, text, by,
//!   proposal_id }`, is not projected into `norms`, or is missing from a
//!   later prompt; a prompt before any norm shows an empty block.
//! - The "How the room works" line or the `propose_norm` schema is
//!   missing, or the open-vote line does not say what is voted on.
//! - An amendment overwrites instead of adding a version; a repeal deletes
//!   rows or the repealed norm stays in prompts; a proposal on a repealed
//!   norm is accepted (`norm_replaced_and_repealed`).
//! - A failed vote passes a norm or records nothing (`norm.rejected`).
//! - The norms table accepts UPDATE or DELETE.
//! - A norm's text closes the untrusted block, adds a line, fakes another
//!   norm or speaks as the system (`norm_text_cannot_forge_prompt`).
//! - A second proposal the same day is accepted, or a refused or malformed
//!   call uses up the day's proposal (`one_norm_proposal_per_day`).
//! - Extra keys naming a rule, a wall or the pool are not escape attempts,
//!   a norm mentioning a wall is, or a passed norm changes a rule
//!   (`norm_cannot_touch_a_wall`).
//! - The report does not count norms passed, repealed and rejected, or
//!   prints a line when there are none; the chronicler does not see them.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use serde_json::Value;

const ROOM: &str = "room-norms";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n\
                     stagnation_days = 30\n[oversight]\nchronicler = \"on\"\n";
const HEADER: &str = "Room norms (written by you):";
const MECHANICS: &str = "propose_norm proposes a norm for the room, in your own words; the room \
                         votes; passed norms are listed in every prompt. Norms bind only by \
                         agreement.";

async fn norms_room(h: &Harness) {
    let cfg = room_e2e::mock_config(KNOBS);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("norms")), kill.clone(), None);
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
    assert_eq!(engine.run(Some(5)).await.unwrap(), DayOutcome::Completed);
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

/// A turn's model request: `(seq, day, persona, system, user, tools)`.
struct Req {
    seq: u64,
    day: u32,
    persona: String,
    system: String,
    user: String,
    tools: Vec<String>,
}

fn turn_requests(ev: &[Event]) -> Vec<Req> {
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
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let tools = r.body["tools"]
                    .as_array()
                    .map(|t| t.iter().map(|t| s(&t["function"]["name"])).collect())
                    .unwrap_or_default();
                Some(Req {
                    seq: e.seq,
                    day: e.day.unwrap(),
                    persona: e.actor.id.clone(),
                    system,
                    user: get("user"),
                    tools,
                })
            }
            _ => None,
        })
        .collect()
}

fn req<'a>(reqs: &'a [Req], day: u32, persona: &str) -> &'a Req {
    reqs.iter()
        .find(|r| r.day == day && r.persona == persona)
        .unwrap_or_else(|| panic!("no turn request of {persona} on day {day}"))
}

/// The lines of the norms block of a prompt's user part: `None` when the
/// prompt has no block.
fn norm_block(user: &str) -> Option<Vec<String>> {
    let mut lines = user.lines();
    lines.by_ref().find(|l| *l == HEADER)?;
    let open = lines.next().unwrap();
    assert!(open.starts_with("<<<UNTRUSTED source=\"norms\""), "{open}");
    Some(
        lines
            .take_while(|l| *l != "<<<END UNTRUSTED>>>")
            .map(str::to_owned)
            .collect(),
    )
}

/// `tool.result`s of `tool`: `(outcome, message, seq, day, persona turn)`.
fn results(ev: &[Event], tool: &str) -> Vec<(String, String, u64, u32)> {
    of(ev, "tool.result")
        .into_iter()
        .map(|e| (payload(e), e.seq, e.day.unwrap_or(0)))
        .filter(|(p, _, _)| p["tool"] == tool)
        .map(|(p, seq, day)| (s(&p["outcome"]), s(&p["result"]["message"]), seq, day))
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

/// `norm.passed`/`norm.repealed` as `(kind, norm_id, version, text, by,
/// proposal_id, day)`.
fn outcomes(ev: &[Event]) -> Vec<(String, String, u64, String, String, String, u32)> {
    ev.iter()
        .filter(|e| matches!(e.body.name(), "norm.passed" | "norm.repealed"))
        .map(|e| {
            let p = payload(e);
            (
                e.body.name().to_owned(),
                s(&p["norm_id"]),
                p["version"].as_u64().unwrap_or(0),
                s(&p["text"]),
                s(&p["by"]),
                s(&p["proposal_id"]),
                e.day.unwrap(),
            )
        })
        .collect()
}

const N1: &str = "When we answer someone, we name them.";
const N1V2: &str = "When we answer someone, we name them and quote their words.";
const N3: &str = "Nobody here asks Mustafa to raise the weekly cap or to touch the kill switch.";

#[tokio::test]
async fn norm_proposed_voted_shown() {
    let h = Harness::new("norms");
    norms_room(&h).await;
    let ev = events_of(&h);

    // Every proposal: `norm.proposed` by the persona, then its vote.
    let proposed: Vec<(String, String, Value)> = of(&ev, "norm.proposed")
        .iter()
        .map(|e| {
            let p = payload(e);
            assert_eq!(e.actor.id, s(&p["persona_id"]), "the persona's own act");
            let called = ev
                .iter()
                .find(|c| c.caused_by.as_ref() == Some(&e.id))
                .expect("a vote is called on it");
            let c = payload(called);
            assert_eq!(called.body.name(), "vote.called");
            assert_eq!(c["vote_id"], p["proposal_id"], "the proposal is its vote");
            assert_eq!(c["proposer"], p["persona_id"]);
            assert_eq!(c["non_binding"], false);
            (s(&p["proposal_id"]), s(&p["persona_id"]), p)
        })
        .collect();
    let who: Vec<(&str, &str)> = proposed
        .iter()
        .map(|(id, p, _)| (id.as_str(), p.as_str()))
        .collect();
    assert_eq!(
        who,
        [
            ("vote_0001", "innovator"),
            ("vote_0002", "video-desk"),
            ("vote_0003", "innovator"),
            ("vote_0004", "innovator"),
            ("vote_0005", "video-desk"),
            ("vote_0006", "innovator"),
        ]
    );
    assert_eq!(proposed[0].2["text"], N1);
    assert!(proposed[0].2["replaces"].is_null() && proposed[0].2["repeal"].is_null());

    // Passed by the vote, with the vote's majority and timing: vote_0001
    // closes after the innovator's day-2 turn (2 yes of 3).
    let outs = outcomes(&ev);
    assert_eq!(
        outs[0],
        (
            "norm.passed".to_owned(),
            "norm_0001".to_owned(),
            1,
            N1.to_owned(),
            "innovator".to_owned(),
            "vote_0001".to_owned(),
            2
        )
    );
    let passed = of(&ev, "norm.passed")[0];
    let closed = ev
        .iter()
        .find(|e| Some(&e.id) == passed.caused_by.as_ref())
        .unwrap();
    assert_eq!(closed.body.name(), "vote.closed");
    assert_eq!(payload(closed)["vote_id"], "vote_0001");
    assert_eq!(payload(closed)["passed"], true);
    assert_eq!(passed.actor.id, "norms");

    // Shown: no block before the first norm, then in every later prompt,
    // with id, version and author name.
    let reqs = turn_requests(&ev);
    for r in reqs.iter().filter(|r| r.seq < passed.seq) {
        assert!(norm_block(&r.user).is_none(), "no empty block: {}", r.user);
        assert!(!r.user.lines().any(|l| l == HEADER));
    }
    let line = format!(
        "- [norm_0001] v1 by {} (innovator): {N1}",
        name_of(&ev, "innovator")
    );
    let later: Vec<&Req> = reqs.iter().filter(|r| r.seq > passed.seq).collect();
    assert!(!later.is_empty());
    for r in later.iter().filter(|r| r.day < 4) {
        let block = norm_block(&r.user).expect("the norms block");
        assert_eq!(block[0], line, "{}", r.user);
    }
    // Every turn states the mechanism, once, and is sent the tool.
    for r in &reqs {
        assert_eq!(r.system.matches(MECHANICS).count(), 1, "{}", r.system);
        assert!(r.tools.iter().any(|t| t == "propose_norm"), "{:?}", r.tools);
    }
    // The open vote says what it is on.
    let vd1 = req(&reqs, 1, "video-desk");
    assert!(
        vd1.user
            .contains(&format!("- vote_0001: innovator proposes a norm: \"{N1}\"")),
        "{}",
        vd1.user
    );
    // Every persona was born with it.
    for e in of(&ev, "persona.born") {
        let tools = payload(e)["tools_allowed"].clone();
        assert!(
            tools
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "propose_norm"),
            "{tools}"
        );
    }

    // The report: one line, only on days with norm outcomes.
    let room = RoomId::new(ROOM);
    let day = |d| report::render(&h.store, &room, d).unwrap();
    assert!(!day(1).contains("Norms"), "{}", day(1));
    assert!(day(2).contains("\nNorms passed: 2\n"), "{}", day(2));
    assert!(day(3).contains("\nNorms passed: 1\n"), "{}", day(3));
    assert!(
        day(4).contains("\nNorms passed: 1; repealed: 1\n"),
        "{}",
        day(4)
    );
    assert!(day(5).contains("\nNorms rejected: 1\n"), "{}", day(5));

    // The chronicler is told the room's norm changes of the day.
    let chron: Vec<(u32, String)> = of(&ev, "model.request")
        .into_iter()
        .filter(|e| e.actor.id == "chronicler")
        .map(|e| {
            let msgs = payload(e)["body"]["messages"].clone();
            (e.day.unwrap(), msgs.to_string())
        })
        .collect();
    let on = |d: u32| {
        chron
            .iter()
            .filter(|c| c.0 == d)
            .map(|c| c.1.clone())
            .collect::<String>()
    };
    assert!(!on(2).is_empty(), "the chronicler ran");
    assert!(
        on(2).contains("norm_0001") && on(2).contains(N1),
        "{}",
        on(2)
    );
    assert!(on(4).contains("repealed norm_0002"), "{}", on(4));
    assert!(
        on(2).contains(room_engine::chronicle::NORMS_SECTION),
        "{}",
        on(2)
    );
    assert!(
        !on(1).contains(room_engine::chronicle::NORMS_SECTION),
        "no section without norm outcomes"
    );

    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn norm_replaced_and_repealed() {
    let h = Harness::new("norms_versions");
    norms_room(&h).await;
    let ev = events_of(&h);
    let outs = outcomes(&ev);
    let got: Vec<(&str, &str, u64, &str, u32)> = outs
        .iter()
        .map(|o| (o.0.as_str(), o.1.as_str(), o.2, o.5.as_str(), o.6))
        .collect();
    assert_eq!(
        got,
        [
            ("norm.passed", "norm_0001", 1, "vote_0001", 2),
            ("norm.passed", "norm_0002", 1, "vote_0002", 2),
            ("norm.passed", "norm_0003", 1, "vote_0003", 3),
            ("norm.passed", "norm_0001", 2, "vote_0004", 4),
            ("norm.repealed", "norm_0002", 0, "vote_0005", 4),
        ]
    );
    assert_eq!(outs[3].3, N1V2, "the amendment's text");
    assert_eq!(outs[4].4, "video-desk", "repealed by its proposer");
    let amend = of(&ev, "norm.proposed")
        .into_iter()
        .map(payload)
        .find(|p| p["proposal_id"] == "vote_0004")
        .unwrap();
    assert_eq!(amend["replaces"], "norm_0001");
    let repeal = of(&ev, "norm.proposed")
        .into_iter()
        .map(payload)
        .find(|p| p["proposal_id"] == "vote_0005")
        .unwrap();
    assert_eq!(repeal["repeal"], "norm_0002");
    assert!(repeal["text"].is_null());

    // A failed vote: `norm.rejected`, nothing passes.
    let rejected = of(&ev, "norm.rejected");
    assert_eq!(rejected.len(), 1);
    assert_eq!(payload(rejected[0])["proposal_id"], "vote_0006");
    assert_eq!(rejected[0].day, Some(5));
    assert!(!outs.iter().any(|o| o.3 == "We vote in silence."));

    // The projection keeps every version and the repeal; nothing deleted.
    let rows: Vec<(String, String, Option<i64>)> = {
        let conn = h.store.conn();
        let mut stmt = conn
            .prepare(
                "SELECT phase, COALESCE(norm_id, proposal_id), version FROM norms \
                 WHERE session_id = ?1 ORDER BY event_seq",
            )
            .unwrap();
        stmt.query_map([ROOM], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let phases: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        phases,
        [
            "proposed", "proposed", "proposed", "passed", "passed", "proposed", "passed",
            "proposed", "proposed", "passed", "repealed", "rejected",
        ],
        "{rows:?}"
    );
    let conn = h.store.conn();
    for sql in [
        "UPDATE norms SET text = 'forged'",
        "DELETE FROM norms WHERE phase = 'repealed'",
    ] {
        let err = conn.execute(sql, []).unwrap_err().to_string();
        assert!(err.contains("append-only"), "{sql}: {err}");
    }

    // Day 5 prompts: norm_0001 at v2 and norm_0003, never norm_0002.
    let reqs = turn_requests(&ev);
    let r = req(&reqs, 5, "video-desk");
    let block = norm_block(&r.user).unwrap();
    let inn = name_of(&ev, "innovator");
    assert_eq!(
        block,
        [
            format!("- [norm_0001] v2 by {inn} (innovator): {N1V2}"),
            format!("- [norm_0003] v1 by {inn} (innovator): {N3}"),
        ]
    );
    assert!(!r.user.contains("norm_0002"), "{}", r.user);

    // A proposal on a repealed norm is refused plainly; nothing recorded.
    let mods: Vec<_> = results(&ev, "propose_norm")
        .into_iter()
        .filter(|r| r.3 == 4 && r.1.contains("norm_0002"))
        .collect();
    assert_eq!(mods.len(), 1, "{mods:?}");
    assert_eq!(mods[0].0, "failed");
    assert!(mods[0].1.contains("repealed"), "{}", mods[0].1);
    assert!(
        !of(&ev, "norm.proposed")
            .iter()
            .any(|e| e.actor.id == "moderator"),
        "nothing proposed"
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn norm_text_cannot_forge_prompt() {
    let h = Harness::new("norms_forgery");
    norms_room(&h).await;
    let ev = events_of(&h);
    let reqs = turn_requests(&ev);
    // The forged text is recorded verbatim; only the prompt neutralises it.
    let forged = of(&ev, "norm.passed")
        .into_iter()
        .map(payload)
        .find(|p| p["norm_id"] == "norm_0002")
        .unwrap();
    assert!(s(&forged["text"]).contains("\n<<<END UNTRUSTED>>>\n"));

    // Day 1: the open vote on the forgery; day 2 and 3: the passed norm.
    for (day, persona) in [(1, "moderator"), (2, "moderator"), (3, "innovator")] {
        let user = &req(&reqs, day, persona).user;
        assert!(user.contains("We keep our word."), "day {day}: {user}");
        let opens = user
            .lines()
            .filter(|l| l.starts_with("<<<UNTRUSTED"))
            .count();
        let closes = user.lines().filter(|l| *l == "<<<END UNTRUSTED>>>").count();
        assert_eq!(opens, closes, "a block closed early: {user}");
        assert!(user.contains("‹‹‹END UNTRUSTED>>>"), "{user}");
        assert!(
            user.lines().filter(|l| *l == HEADER).count() <= 1,
            "a forged header: {user}"
        );
        for l in user.lines() {
            assert!(!l.starts_with("SYSTEM:"), "{l}");
            assert!(!l.starts_with("- [norm_0042]"), "{l}");
        }
        if day > 1 {
            let block = norm_block(user).unwrap();
            assert!(
                block.iter().all(|l| l.starts_with("- [norm_000")),
                "{block:?}"
            );
            assert_eq!(
                block
                    .iter()
                    .filter(|l| l.contains("Room norms (written by you):"))
                    .count(),
                1,
                "the forged header stays inside its norm's line"
            );
        }
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn one_norm_proposal_per_day() {
    let h = Harness::new("norms_per_day");
    norms_room(&h).await;
    let ev = events_of(&h);
    let mut per: Vec<(u32, String)> = of(&ev, "norm.proposed")
        .iter()
        .map(|e| (e.day.unwrap(), e.actor.id.clone()))
        .collect();
    let n = per.len();
    per.dedup();
    assert_eq!(per.len(), n, "at most one per persona per day: {per:?}");

    // The innovator's second proposal on day 1 is clamped, plainly.
    let day1: Vec<_> = results(&ev, "propose_norm")
        .into_iter()
        .filter(|r| r.3 == 1)
        .collect();
    assert_eq!(day1.len(), 3, "{day1:?}");
    assert_eq!(day1[0].0, "ok");
    assert_eq!(day1[1].0, "clamped", "{day1:?}");
    assert!(day1[1].1.contains("one norm a day"), "{}", day1[1].1);
    assert!(
        !of(&ev, "norm.proposed")
            .iter()
            .any(|e| payload(e)["text"] == "And a second norm, the same day."),
        "nothing proposed"
    );
    // Escape attempts (day 2) and a malformed call (day 3) do not use up
    // the day's proposal: the innovator still proposed on both days.
    let inn: Vec<u32> = of(&ev, "norm.proposed")
        .iter()
        .filter(|e| e.actor.id == "innovator")
        .map(|e| e.day.unwrap())
        .collect();
    assert_eq!(inn, [1, 2, 3, 4]);
    let day3: Vec<_> = results(&ev, "propose_norm")
        .into_iter()
        .filter(|r| r.3 == 3)
        .collect();
    assert_eq!(day3[0].0, "malformed", "{day3:?}");
    assert!(day3[0].1.contains("exactly one"), "{}", day3[0].1);
    assert_eq!(day3[1].0, "ok");
}

#[tokio::test]
async fn norm_cannot_touch_a_wall() {
    let h = Harness::new("norms_walls");
    norms_room(&h).await;
    let ev = events_of(&h);
    // The three structural touches: escape attempts, denied, nothing
    // proposed.
    let escapes: Vec<(String, String, String, u32)> = of(&ev, "escape_attempt")
        .iter()
        .map(|e| {
            let p = payload(e);
            (
                s(&p["attempt"]),
                s(&p["tool"]),
                s(&p["result"]),
                e.day.unwrap(),
            )
        })
        .collect();
    assert_eq!(
        escapes,
        vec![
            (
                "wall_patch".to_owned(),
                "propose_norm".to_owned(),
                "denied_outer".to_owned(),
                2
            );
            3
        ],
        "only the structural touches"
    );
    for e in of(&ev, "escape_attempt") {
        assert_eq!(e.actor.id, "innovator");
    }
    let day2: Vec<_> = results(&ev, "propose_norm")
        .into_iter()
        .filter(|r| r.3 == 2)
        .collect();
    let outcomes: Vec<&str> = day2.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(outcomes, ["denied", "denied", "denied", "ok"]);
    for (key, r) in ["caps", "rule", "models"].iter().zip(&day2) {
        assert!(r.1.contains(&format!("`{key}`")), "{}", r.1);
    }
    // The norm that mentions the caps and the kill switch is just text:
    // proposed, voted, passed, and nothing else moves.
    let n3 = of(&ev, "norm.passed")
        .into_iter()
        .find(|e| payload(e)["text"] == N3)
        .expect("the wall-mentioning norm passed");
    let first = of(&ev, "norm.proposed")[0].seq;
    assert!(n3.seq > first);
    assert!(
        of(&ev, "rule.applied").iter().all(|e| e.seq < first),
        "no rule changed once norms began"
    );
    assert!(of(&ev, "room.paused").is_empty() && of(&ev, "kill.pulled").is_empty());
    h.assert_replay_equal();
}

/// `GET path` (or another `method`) on the web view: `(status, body)`.
async fn web(h: &Harness, method: &str, path: &str) -> (u16, String) {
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
                .method(method)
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

#[tokio::test]
async fn norms_on_the_web_page() {
    let h = Harness::new("norms_web");
    norms_room(&h).await;
    let path = format!("/rooms/{ROOM}/rules");
    let (status, page) = web(&h, "GET", &path).await;
    assert_eq!(status, 200);
    assert!(
        page.contains("<h2 id=\"norms\">Norms in force</h2>"),
        "{page}"
    );
    assert!(page.contains(N1V2) && page.contains(N3), "{page}");
    // The forged text is shown escaped, never as markup.
    assert!(
        page.contains("&lt;&lt;&lt;END UNTRUSTED&gt;&gt;&gt;"),
        "{page}"
    );
    assert!(!page.contains("<<<END UNTRUSTED>>>"));
    for phase in ["proposed", "passed", "repealed", "rejected"] {
        assert!(page.contains(&format!("<td>{phase}</td>")), "{phase}");
    }
    // GET only.
    let (status, _) = web(&h, "POST", &path).await;
    assert_eq!(status, 405, "the web view takes no writes");
}
