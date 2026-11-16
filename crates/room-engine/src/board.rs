//! v4 Task 3 (v4 design §1 "The board", §12): the board two tied rooms
//! share.
//!
//! - `write_board {room, text}` ([`write`]) is a resident's tool while
//!   `[society] neighbours` is on (not a guest's): `room` must be tied to
//!   this room and living; `text` 1 to [`BOARD_TEXT_MAX`] characters on
//!   one line (control characters refused), neutralised as room names are
//!   (`<<<` → `‹‹‹`); one post per persona per beat. It records
//!   `board.posted {post_id, tie_id, room, text}` in the writer's log
//!   (`room` is the other room).
//! - Each seat's prompt ([`with_posts`]) shows, per open tie with a living
//!   room, the posts of both logs since its previous completed turn (the
//!   v3.1 coin trail's window), its own left out, at most
//!   [`BOARD_POSTS_SHOWN`], then `and N more`. A guest reads its host's
//!   boards; its window counts its turns at home too.
//!
//! Closing a tie leaves its posts in the logs; they are no longer shown.

use room_core::id::{PersonaId, RoomId, prefix};
use room_core::kinds::{BOARD_POSTS_SHOWN, BOARD_TEXT_MAX, BoardPosted, EventKind, ToolOutcome};
use serde_json::{Value, json};

use crate::between::{Party, not_tied, tie_with};
use crate::engine::{Engine, EngineError};
use crate::envoys::Seat;
use crate::prompt::{cap, clean, one_line};
use crate::votes::CallSite;

/// What `write_board` answers in a room with neighbours off.
pub const NOTHING_POSTED_OFF: &str = "There are no other rooms here; nothing was posted.";

fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, json!({ "message": text })))
}

/// A control character, or a line or paragraph separator (as for a
/// founded room's name, v3 I1).
fn is_control(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// A deferred `write_board`: the `tool.result` outcome and value.
pub(crate) fn write(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if !engine.society.neighbours {
        return failed(NOTHING_POSTED_OFF.to_owned());
    }
    let done = "nothing was posted";
    if crate::envoys::guest_seat(engine, site.persona)?.is_some() {
        return failed(format!("A guest cannot write on a board; {done}."));
    }
    let arg = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let room = RoomId::new(arg("room"));
    let Some(tie_id) = tie_with(engine, &room)? else {
        return failed(format!("{}; {done}.", not_tied(&room)));
    };
    let text = arg("text");
    if text.chars().any(is_control) {
        return failed(format!(
            "The text must be one line with no control characters; {done}."
        ));
    }
    let chars = text.chars().count();
    if !(1..=BOARD_TEXT_MAX).contains(&chars) {
        return failed(format!(
            "The text must be 1 to {BOARD_TEXT_MAX} characters, not {chars}; {done}."
        ));
    }
    let posted_this_beat = engine
        .store
        .lock()
        .events_on_day(&engine.room_id, &["board.posted"], engine.day)?
        .iter()
        .any(|e| e.actor.id == site.persona.as_str() && e.round == Some(engine.round));
    if posted_this_beat {
        return Ok((
            ToolOutcome::Clamped,
            json!({ "message": "You can write one post a beat and have written this beat's, so \
                                this one was not posted. You can write again next beat." }),
        ));
    }
    let post_id = engine.ids().next_id(prefix::POST);
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::BoardPosted(BoardPosted {
                    post_id: post_id.clone(),
                    tie_id,
                    room: room.clone(),
                    text: clean(&text),
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({ "message": format!(
            "Posted {post_id} on the board with {room}. Residents of both rooms read it."
        ) }),
    ))
}

/// `block` (the neighbours block) with one line per board that has posts
/// for `seat` since its previous completed turn: `Board with room_2 since
/// your last turn: Ada (ada@room_2): "…"; …; and N more.` `requested` is
/// the `seq` of this turn's `turn.requested`.
pub fn with_posts(
    engine: &Engine,
    seat: &Seat,
    requested: i64,
    block: Option<String>,
) -> Result<Option<String>, EngineError> {
    if !engine.society.neighbours {
        return Ok(block);
    }
    let here = &engine.room_id;
    let store = engine.store.lock();
    let ties = crate::ties::ties_of(&store, here)?;
    if ties.is_empty() {
        return Ok(block);
    }
    let living = store.living_room_ids()?;
    let mut seats: Vec<(&RoomId, &PersonaId)> = vec![(here, &seat.id)];
    if seat.is_guest() {
        seats.push((&seat.home, &seat.home_id));
    }
    let prev = store.prev_turn_requested(&seats, requested)?;
    let (after, since) = match prev {
        Some(seq) => (seq, "since your last turn"),
        None => (
            store.persona_row_seq(here, &seat.id)?.unwrap_or(requested),
            "since you arrived",
        ),
    };
    let posts = store.society_events(&["board.posted"], None)?;
    let mut names: std::collections::BTreeMap<
        RoomId,
        std::collections::BTreeMap<PersonaId, String>,
    > = std::collections::BTreeMap::new();
    let mut lines: Vec<String> = vec![];
    for tie in ties.iter().filter(|t| living.contains(&t.other)) {
        let mut items: Vec<String> = vec![];
        for e in &posts {
            let EventKind::BoardPosted(p) = &e.body else {
                continue;
            };
            let seq = i64::try_from(e.seq).unwrap_or(i64::MAX);
            let Some(log) = e.session_id.as_ref().map(|s| RoomId::new(s.as_str())) else {
                continue;
            };
            if p.tie_id != tie.tie_id
                || seq <= after
                || seq >= requested
                || (log == *here && e.actor.id == seat.id.as_str())
            {
                continue;
            }
            let writer = PersonaId::new(e.actor.id.as_str());
            if !names.contains_key(&log) {
                names.insert(log.clone(), store.persona_names(&log)?);
            }
            let name = names
                .get(&log)
                .and_then(|m| m.get(&writer))
                .map_or_else(|| writer.to_string(), String::clone);
            items.push(format!(
                "{} ({}): \"{}\"",
                crate::wealth::short_name(&clean(&name)),
                clean(&one_line(&cap(Party::named(&log, &writer)
                    .in_log(here)
                    .as_str()))),
                clean(&one_line(&cap(&p.text)))
            ));
        }
        if items.is_empty() {
            continue;
        }
        let more = items.len().saturating_sub(BOARD_POSTS_SHOWN);
        items.truncate(BOARD_POSTS_SHOWN);
        let mut line = format!(
            "Board with {} {since}: {}",
            one_line(&cap(tie.other.as_str())),
            items.join("; ")
        );
        if more > 0 {
            line.push_str(&format!("; and {more} more."));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return Ok(block);
    }
    let mut out = block.unwrap_or_default();
    for l in lines {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&l);
    }
    Ok(Some(out))
}
