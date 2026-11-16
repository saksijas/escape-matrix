//! One turn: one model call (design §5.2 "Turn", §5.11; retarget Task 4).
//!
//! `take_turn` checks the kill switch, records `turn.requested`, builds
//! the prompt, calls the router (which checks the kill switch and the caps
//! again and records `model.request` / `model.response`), dispatches each
//! tool call through the gateway, and records `turn.spoken`.
//!
//! v0 Task 5: the model is sent exactly the persona's birth `tools_allowed`
//! schemas. A response with any tool call whose arguments are not valid
//! JSON is retried once (one more model call, told what was wrong); the
//! retry's response replaces the first (which stays on record as its
//! `model.response`). Each call of the final response is then
//! `tool.called { attempt: 1 | 2 }` → gateway record (if any) →
//! `tool.result`. Results reach the persona in its next turn's prompt,
//! read back from the `tool.result` rows of its last spoken turn.

use room_core::event::Actor;
use room_core::id::{PersonaId, TurnId, prefix};
use room_core::kinds::SpendOn; // v3 Task 3
use room_core::kinds::{EventKind, RoomPaused, ToolCalled, ToolResult, TurnRequested, TurnSpoken};
use room_llm::{
    CallContext, CallKind, ChatOutcome, ChatRequest, Message, Role, RouterError, ToolCall,
};
use room_store::{LivingPersona, StoreError};
use room_tools::gateway::{EMAIL_USER, Gateway, ToolOutcome as GatewayOutcome, ToolRequest};
use room_tools::tools::CONTACT_USER;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::personas::MODERATOR_ID;
use crate::prompt::{
    PromptInput, Relationship, ToolResultLine, TranscriptLine, Untrusted, build_prompt,
};
// v0 Task 6
use crate::prompt::{cap, one_line};
use crate::rules;
use crate::votes::{self, CallSite};
// v0 Task 7
use crate::prompt::PromptMemory;
use crate::prompt::feelings; // v1 Task 6
use crate::retrieval::K;
use room_core::id::MemoryId;
use room_core::json::Finite;
use room_core::kinds::MemoryAccessed;
use room_tools::tools::REFLECT;
// v0 Task 9
use room_tools::tools::DISTILL;
// v0 Task 10
use room_tools::tools::{BLEND, COMPOSE, MUTATE}; // v2.2 Task 3: COMPOSE
// v0 Task 11
use crate::search;
use room_tools::tools::WEB_SEARCH;
// v1 Task 4
use crate::commons;
use room_tools::tools::NOTE_COMMONS;
// v1 Task 5
use crate::memory;
use crate::prompt::CommonsLine;
use crate::retrieval::{Query, score_memories, score_notes};
use room_core::json::Embedding;
// v2.1 Task 1
use crate::prompt::RoomNotice;
// v2.1 Task 2 (v2.1 Task 7: no floor, no "(passed)")
use room_core::kinds::TurnPassed;
use room_tools::tools::PASS;
// v2.1 Task 3
use crate::norms;
use room_tools::tools::PROPOSE_NORM;
// v2.1 Task 4
use crate::whispers;
use room_tools::tools::WHISPER;
// v2.1 Task 5
use crate::philosophy;
use room_tools::tools::REWRITE_PHILOSOPHY;
// v2.2 Task 5b
use room_tools::tools::GIVE_FLOOR;
// v3 Task 2
use room_tools::tools::{ACCEPT_PACT, LEND, PACT, PAY};
// v3 Task 8
use crate::envoys::Seat;
use room_tools::tools::GUEST_TOOLS;

/// Output budget for one turn (the router clamps it to the hard cap).
pub const TURN_MAX_TOKENS: u32 = 1024;
/// The actor of `tool.result` and of the gateway's action events.
pub const GATEWAY_ACTOR: &str = "gateway";

/// One recorded turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnRecord {
    pub turn_id: TurnId,
    pub persona_id: PersonaId,
    /// The spoken text, as recorded in `turn.spoken`.
    pub text: String,
    /// The final response's tool calls, as parsed and dispatched.
    pub tool_calls: Vec<ToolCall>,
}

// v0 Task 6: projection reads moved to `room_store` query helpers.

/// The persona's identity as the store has it now (v3 Task 8: a guest's
/// from its home).
fn speaker(seat: &Seat, engine: &Engine) -> Result<LivingPersona, EngineError> {
    engine
        .store
        .lock()
        .living_persona(&seat.home, &seat.home_id)?
        .ok_or_else(|| EngineError::UnknownPersona(seat.id.clone()))
}

// v3 Task 8
/// Where a turn's self is read and written: the seat's home, its id there
/// and the home's day (a resident: this room, its id, today).
struct SelfAt {
    room: room_core::id::RoomId,
    id: PersonaId,
    day: u32,
    guest: bool,
}

impl SelfAt {
    fn of(engine: &Engine, seat: &Seat) -> Result<Self, EngineError> {
        let guest = seat.is_guest();
        let day = if guest {
            engine.store.lock().last_started_day(&seat.home)?
        } else {
            engine.day
        };
        Ok(Self {
            room: seat.home.clone(),
            id: seat.home_id.clone(),
            day,
            guest,
        })
    }
}

// v0 Task 5
/// The `tool.result` rows of the persona's last spoken turn in this room:
/// trusted results as lines, untrusted ones (search) as untrusted blocks.
/// v0 Task 6: every echoed string is capped at [`crate::prompt::ECHO_CAP`] characters.
fn last_tool_results(
    engine: &Engine,
    persona_id: &PersonaId,
) -> Result<(Vec<ToolResultLine>, Vec<Untrusted>), StoreError> {
    let mut lines = vec![];
    let mut untrusted = vec![];
    let fetched = engine
        .store
        .lock()
        .last_turn_tool_call_ids(&engine.room_id, persona_id)?;
    for id in fetched {
        let Some(row) = engine.store.lock().tool_result(&engine.room_id, &id)? else {
            continue;
        };
        let text = match row.result.get("message").and_then(Value::as_str) {
            Some(m) => m.to_owned(),
            None => row.result.to_string(),
        };
        if row.untrusted {
            // v0 Task 11: only the parsed hits, one capped line each;
            // the raw body stays in the log.
            let text = if row.tool == WEB_SEARCH {
                search::hit_lines(&row.result)
            } else {
                text
            };
            untrusted.push(Untrusted {
                source: cap(&row.tool),
                id,
                text,
            });
        } else {
            lines.push(ToolResultLine {
                tool: cap(&row.tool),
                outcome: row.outcome.unwrap_or_default(),
                text: cap(&text),
            });
        }
    }
    Ok((lines, untrusted))
}

/// The retry's last message: what was wrong, in plain language.
fn malformed_retry_message(calls: &[&ToolCall]) -> String {
    let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
    format!(
        "Your tool call(s) {} had arguments that are not valid JSON, so nothing was done. \
         Send your whole turn again: what you say, and each tool call with valid JSON \
         arguments.",
        names.join(", ")
    )
}

/// What the model said, as the assistant message of the retry.
pub(crate) fn echo(response: &room_llm::ChatResponse) -> String {
    let mut s = response.text.clone();
    for c in &response.tool_calls {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&format!("[tool call {}: {}]", c.name, c.raw_arguments));
    }
    s
}

// v0 Task 7
/// Turns the retrieval query is built from (design §5.3: the last three
/// turns plus the day summary).
pub const QUERY_TURNS: usize = 3;

// v0 Task 7
/// What a turn injects from the speaker's memory stream.
struct Injected {
    /// The top [`K`] retrieved, best first.
    memories: Vec<PromptMemory>,
    /// One per other living persona, by id.
    relationships: Vec<Relationship>,
    /// Every injected memory once, with its score: the retrieved ones in
    /// score order, then relationship memories not already among them.
    accessed: Vec<(MemoryId, f64)>,
    /// v1 Task 5 (R13): older commons notes among the top [`K`], best
    /// first. Not memories: no `memory.accessed` is recorded for them.
    recalled: Vec<CommonsLine>,
}

// v1 Task 5
/// The retrieval query of a turn: the last [`QUERY_TURNS`] turns plus the
/// day summary, one per line (v0's query text).
fn query_text(recent: &[TranscriptLine], day_summary: &str) -> String {
    let mut query: Vec<&str> = recent
        .iter()
        .rev()
        .take(QUERY_TURNS)
        .rev()
        .map(|t| t.text.as_str())
        .collect();
    query.push(day_summary);
    query.join("\n")
}

// v0 Task 7
/// Retrieval for this turn, and the relationship blurbs: for each other
/// living persona, the speaker's latest `relationship` memory about it,
/// or "nothing between you yet". Every injected text is capped at
/// [`crate::prompt::ECHO_CAP`].
///
/// v1 Task 5: relevance is cosine with `query_vec` where the memory has a
/// vector (else word overlap), and the room's commons notes not already in
/// the commons block (`shown`) compete for the same top [`K`] (R13); a
/// note that makes it is recalled, never accessed as a memory. On a tie a
/// memory goes first.
#[allow(clippy::too_many_arguments)] // v3 Task 8: and the self's home
fn inject(
    engine: &Engine,
    persona_id: &PersonaId,
    me: &SelfAt, // v3 Task 8: where its memories live
    query: &str,
    query_vec: Option<&Embedding>,
    shown: &[String],
    exclude: &[MemoryId], // v2.1 Task 4: memories of whispers shown this turn
    before: i64,          // v2.1 Task 7 fix round 1: the beat's snapshot
) -> Result<Injected, StoreError> {
    let query = Query {
        text: query,
        vector: query_vec,
    };
    let (mut all, notes) = {
        let store = engine.store.lock();
        (
            score_memories(
                &store,
                &me.room,
                &me.id,
                &query,
                me.day,
                engine.knobs.persona.trust_decay,
            )?,
            score_notes(&store, &engine.room_id, &query, engine.day, shown, before)?,
        )
    };
    // v2.1 Task 4: a whisper shown in its own block is not recalled too.
    all.retain(|m| !exclude.contains(&m.memory.memory_id));
    let mut accessed: Vec<(MemoryId, f64)> = vec![];
    let mut memories = vec![];
    let mut recalled = vec![];
    let (mut mi, mut ni) = (0, 0);
    while memories.len() + recalled.len() < K {
        let take_note = match (all.get(mi), notes.get(ni)) {
            (None, None) => break,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (Some(m), Some(n)) => n.score > m.score,
        };
        if take_note {
            let n = &notes[ni].note;
            ni += 1;
            recalled.push(CommonsLine {
                note_id: n.note_id.clone(),
                author: n.persona_id.clone(),
                day: n.day,
                round: n.round,
                text: n.text.clone(),
            });
            continue;
        }
        let m = &all[mi];
        mi += 1;
        accessed.push((m.memory.memory_id.clone(), m.score));
        memories.push(PromptMemory {
            id: m.memory.memory_id.clone(),
            kind: m.memory.kind,
            // v1 Task 6: a retrieved relationship memory shows its numbers.
            text: format!(
                "{}{}",
                cap(&m.memory.text),
                feelings(m.memory.respect, m.memory.warmth)
            ),
            day: m.memory.day,
        });
    }
    let mut others: Vec<LivingPersona> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .filter(|p| &p.persona_id != persona_id)
        .collect();
    others.sort_by(|a, b| a.persona_id.cmp(&b.persona_id));
    let mut relationships = vec![];
    for p in others {
        // v3 Task 8: a guest's memories name the host's residents qualified.
        let about = if me.guest {
            crate::society::qualified(&engine.room_id, &p.persona_id)
        } else {
            p.persona_id.clone()
        };
        let latest = engine
            .store
            .lock()
            .relationships_about(&me.room, &me.id, &about)?
            .into_iter()
            .next();
        let blurb = match latest {
            Some(m) => {
                if !accessed.iter().any(|(id, _)| *id == m.memory_id) {
                    let score = all
                        .iter()
                        .find(|s| s.memory.memory_id == m.memory_id)
                        .map_or(0.0, |s| s.score);
                    accessed.push((m.memory_id.clone(), score));
                }
                // v1 Task 6: the speaker's own numbers, after the text.
                format!(
                    "{}. You remember: {}{}",
                    p.name,
                    cap(&m.text),
                    feelings(m.respect, m.warmth)
                )
            }
            None => format!("{}; nothing between you yet.", p.name),
        };
        relationships.push(Relationship {
            blurb,
            persona_id: p.persona_id,
        });
    }
    Ok(Injected {
        memories,
        relationships,
        accessed,
        recalled,
    })
}

// Final review I2 (ruling D40)
/// The most characters the rolling day summary may hold in all.
pub const DAY_SUMMARY_CAP: usize = 4000;

// Final review I2 (ruling D40)
/// The rolling day summary, built in code (no model call): one line
/// `- beat R, <persona>: <text>` per `(beat, persona, text)`, oldest
/// first, each text on one line and capped at [`crate::prompt::ECHO_CAP`].
/// Over [`DAY_SUMMARY_CAP`] in all it keeps the most recent whole entries
/// and starts with one line saying how many earlier turns it leaves out.
/// Empty for no turns. Pure and deterministic.
pub fn summarize_day(turns: &[(u32, String, String)]) -> String {
    let lines: Vec<String> = turns
        .iter()
        .map(|(round, who, text)| {
            format!(
                "- beat {round}, {}: {}", // v2.1 Task 7
                one_line(&cap(who)),
                one_line(&cap(text))
            )
        })
        .collect();
    let len = |l: &String| l.chars().count() + 1; // + the line break
    let omitted_line = |n: usize| format!("- ({n} earlier turns of today not shown)");
    let total: usize = lines.iter().map(len).sum();
    let mut keep = lines.len();
    if total > DAY_SUMMARY_CAP {
        let mut used = 0;
        keep = 0;
        for l in lines.iter().rev() {
            let omitted = lines.len() - keep - 1;
            let head = if omitted > 0 {
                omitted_line(omitted).chars().count() + 1
            } else {
                0
            };
            if used + len(l) + head > DAY_SUMMARY_CAP {
                break;
            }
            used += len(l);
            keep += 1;
        }
    }
    let mut out = vec![];
    let omitted = lines.len() - keep;
    if omitted > 0 {
        out.push(omitted_line(omitted));
    }
    out.extend(lines.into_iter().skip(omitted));
    out.join("\n")
}

// v2.1 Task 7 (design v2.1 A13, A16)
/// What a call of a beat may see: events with `from <= seq < before`
/// are what was said since the persona's last beat began; `before` is the
/// current beat's first `turn.requested` (the pre-beat snapshot, the same
/// for every call of the beat and on resume). `from` is the first request
/// of the persona's last spoken beat, else of the room's previous beat
/// (a newborn hears the beat before its first), else `before`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Snapshot {
    pub from: i64,
    pub before: i64,
}

// v2.1 Task 7
pub(crate) fn snapshot(engine: &Engine, persona: &PersonaId) -> Result<Snapshot, StoreError> {
    let store = engine.store.lock();
    let room = &engine.room_id;
    let before = store
        .round_first_seq(room, engine.day, engine.round)?
        .unwrap_or(i64::MAX);
    let last = match store.last_beat_of(room, persona, before)? {
        Some(b) => Some(b),
        None => store.beat_before(room, before)?,
    };
    let from = match last {
        Some((d, r)) => store.round_first_seq(room, d, r)?.unwrap_or(before),
        None => before,
    };
    Ok(Snapshot { from, before })
}

// v2.1 Task 7 (A13, A14)
/// `turns` minus silence (a pass, or no words), each beat in its seeded
/// display order.
fn heard(engine: &Engine, turns: Vec<room_store::HeardTurn>) -> Vec<crate::beat::Heard> {
    let said = turns
        .into_iter()
        .filter(|t| !t.passed && !crate::beat::is_silent_text(&t.text))
        .map(|t| crate::beat::Heard {
            day: t.day,
            beat: t.round,
            speaker: t.persona_id,
            text: t.text,
        })
        .collect();
    crate::beat::arrange(engine.rng_seed, said)
}

// Final review I2 (ruling D40); v2.1 Task 7: today's turns said before
// the persona's last beat (what `recent` does not show), as the day
// summary.
fn day_summary(engine: &Engine, snap: Snapshot) -> Result<String, StoreError> {
    let today = engine
        .store
        .lock()
        .heard_on_before(&engine.room_id, engine.day, snap.from)?;
    let turns: Vec<(u32, String, String)> = heard(engine, today)
        .into_iter()
        .map(|t| (t.beat, t.speaker.to_string(), t.text))
        .collect();
    Ok(summarize_day(&turns))
}

/// v2.1 Task 7 (A13): what was said since the persona's last beat, every
/// beat in its display order, silence left out.
fn recent(engine: &Engine, snap: Snapshot) -> Result<Vec<TranscriptLine>, StoreError> {
    let turns = engine
        .store
        .lock()
        .heard_between(&engine.room_id, snap.from, snap.before)?;
    Ok(heard(engine, turns)
        .into_iter()
        .map(|t| TranscriptLine {
            speaker: t.speaker,
            text: t.text,
        })
        .collect())
}

/// `persona_id` is asked once in the engine's current day and beat
/// (`engine.round`); `slot` is its seat index (v2.1 Task 7, A13).
///
/// Errors: [`EngineError::Killed`] (kill switch, before or inside the
/// call; recorded once), [`EngineError::Paused`] (a budget wall clamped
/// the call; `room.paused` recorded), [`EngineError::UnknownPersona`]
/// (not living in this room; nothing recorded), or a router/store error.
pub async fn take_turn(
    engine: &mut Engine,
    seat: &Seat, // v3 Task 8: a resident or a guest
    slot: u32,
) -> Result<TurnRecord, EngineError> {
    // v0 Task 6: kill switch, then a latched budget pause.
    engine.check_walls()?;
    // v3 Task 8: every room read and event uses the seat's id here; every
    // self read (and write) its home and its id there.
    let persona_id = &seat.id;
    let guest = seat.is_guest();
    let me = SelfAt::of(engine, seat)?;
    let speaker = speaker(seat, engine)?;
    let is_moderator = !guest && persona_id.as_str() == MODERATOR_ID;
    let actor = if is_moderator {
        Actor::moderator(persona_id.as_str(), speaker.version)
    } else {
        Actor::persona(persona_id.as_str(), speaker.version)
    };
    let turn_id = TurnId::new(engine.ids().next_id(prefix::TURN));

    // v2.1 Task 7 (A12, A13): no chair, no challenge; every call of a
    // beat is asked the same way.
    let requested = engine.append(
        engine
            .event_now(
                Actor::system(crate::beat::BEAT_ACTOR),
                EventKind::TurnRequested(TurnRequested {
                    persona_id: persona_id.clone(),
                    slot,
                    challenge: false,
                    reason: crate::beat::BEAT_REASON.to_owned(),
                }),
            )
            .turn(turn_id.clone()),
    )?;

    // v0 Task 6: the current rules and open votes.
    let rules = rules::prompt_table(&engine.store.lock(), &engine.room_id)?;
    // v2.1 Task 7 (A13, A16): the pre-beat snapshot this call sees.
    let snap = snapshot(engine, persona_id)?;
    let open_votes = votes::prompt_lines(engine, persona_id, snap.before)?;
    // v0 Task 5: exactly the persona's birth tools, and last turn's results.
    // v0 Task 7: minus `reflect`, which only the end-of-day call offers; a
    // `reflect` call in a turn fails plainly (final review: not an escape).
    // v0 Task 9: likewise `distill`, which only the distillation call offers.
    let turn_tools: Vec<String> = if guest {
        // v3 Task 8 (R9): a guest is offered exactly the guest tools.
        GUEST_TOOLS.iter().map(|t| (*t).to_owned()).collect()
    } else {
        speaker
            .tools_allowed
            .iter()
            .filter(|t| t.as_str() != REFLECT && t.as_str() != DISTILL)
            // v0 Task 10: never on a turn (not in any birth list either).
            .filter(|t| t.as_str() != BLEND && t.as_str() != MUTATE && t.as_str() != COMPOSE)
            .cloned()
            .collect()
    };
    // v4 Task 3 (R-C): write_board for residents while neighbours is on.
    let turn_tools = crate::tools::turn_tools(turn_tools, engine.society.neighbours, guest);
    let tool_specs = crate::tools::turn_schemas(&turn_tools, engine.society.neighbours && !guest); // v4 Task 2; v4 Task 3: not for a guest
    let tool_names: Vec<String> = tool_specs.iter().map(|t| t.name.clone()).collect();
    let (tool_results, untrusted) = last_tool_results(engine, persona_id)?;
    // v0 Task 7: retrieval, one `memory.accessed` per injected memory.
    // Final review I2 (D40): with the rolling day summary in the query.
    let recent = recent(engine, snap)?;
    let day_summary = day_summary(engine, snap)?;
    let day_summary = day_summary.as_str();
    // v1 Task 5 (D28): one embed call for the query, through the gate,
    // before anything is injected; the commons block's notes are not
    // recalled twice.
    let query = query_text(&recent, day_summary);
    let embed_ctx = CallContext {
        actor: Actor::system(memory::EMBED_ACTOR),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: Some(turn_id.clone()),
        caused_by: Some(requested.id.clone()),
        persona: Some(persona_id.clone()),
        day: engine.day,
        round: engine.round,
        slot,
        kind: CallKind::Turn,
    };
    let query_vec = memory::query_vector(engine, &embed_ctx, &me.room, &me.id, &query).await?;
    let commons_lines = commons::prompt_lines(engine, snap.before)?;
    let shown: Vec<String> = commons_lines.iter().map(|n| n.note_id.clone()).collect();
    // v2.1 Task 4 (A8): whispers to this persona not yet shown.
    let whisper_lines = whispers::prompt_lines(engine, persona_id, snap)?;
    let mut whisper_memories: Vec<MemoryId> = whisper_lines
        .iter()
        .filter_map(|w| w.memory_id.clone())
        .collect();
    // v2.1 Task 7 (A13): a whisper sent during this beat reaches its
    // recipient in the next one, so its memory is not recalled yet either.
    whisper_memories.extend(
        engine
            .store
            .lock()
            .whispers_to_between(&engine.room_id, persona_id, snap.before, i64::MAX)?
            .into_iter()
            .filter_map(|w| w.memory_id),
    );
    // Reply reaches requester; operator broadcast: Mustafa's words not
    // yet shown, in their own block, so not also recalled.
    // v3 Task 8: Mustafa's words reach a persona at home, not as a guest.
    let human_words = if guest {
        vec![]
    } else {
        crate::delivery::prompt_lines(engine, persona_id, snap)?
    };
    whisper_memories.extend(human_words.iter().filter_map(|w| w.memory_id().cloned()));
    let injected = inject(
        engine,
        persona_id,
        &me,
        &query,
        query_vec.as_ref(),
        &shown,
        &whisper_memories,
        snap.before,
    )?;
    for (memory_id, score) in &injected.accessed {
        let score = Finite::new(*score)
            .map_err(|_| EngineError::Memory(format!("{memory_id} scored a non-finite value")))?;
        let body = EventKind::MemoryAccessed(MemoryAccessed {
            memory_id: memory_id.clone(),
            persona_id: me.id.clone(),
            score,
        });
        // v3 Task 8 (R9): a guest's access is a fact about its self: in
        // its home log (no host turn there).
        let new = if guest {
            crate::envoys::home_event(engine, &me.room, Actor::system("memory"), body)?
        } else {
            engine
                .event_now(Actor::system("memory"), body)
                .turn(turn_id.clone())
        };
        engine.append(new.caused_by(requested.id.clone()))?;
    }
    let injected_memory_ids: Vec<MemoryId> =
        injected.accessed.iter().map(|(id, _)| id.clone()).collect();
    // v2.1 Task 1 (A2): births and retirements since this persona's last
    // turn, plain, with no reason.
    let company = if guest {
        vec![] // v3 Task 8: a guest is told of nobody's comings and goings
    } else {
        engine
            .store
            .lock()
            .company_changes(&engine.room_id, persona_id)?
    };
    let mut notices: Vec<RoomNotice> = company
        .into_iter()
        .map(|c| {
            // v2.1 Task 2 (O-R5): with the id.
            match (c.joined, c.room) {
                // v3 final fix wave (I3): a mover back home.
                (true, Some(from)) if from == engine.room_id => RoomNotice::Returned {
                    name: c.name,
                    id: c.persona_id,
                },
                // v3 Task 7: a move names the other room.
                (true, Some(from)) => RoomNotice::Arrived {
                    name: c.name,
                    id: c.persona_id,
                    from,
                },
                (false, Some(to)) => RoomNotice::Moved {
                    name: c.name,
                    id: c.persona_id,
                    to,
                },
                (true, None) => RoomNotice::Joined {
                    name: c.name,
                    id: c.persona_id,
                },
                (false, None) => RoomNotice::Left {
                    name: c.name,
                    id: c.persona_id,
                },
            }
        })
        .collect();
    // v3 Task 8: who is here as an envoy, and who is away as one.
    notices.extend(crate::envoys::notices(engine, seat)?);
    // v3 Task 7: petitions' letters to this room, once each.
    let letters = if guest {
        vec![] // v3 Task 8: letters are for the residents
    } else {
        crate::moves::letter_lines(engine, persona_id, snap.before)?
    };
    // v3 Task 10: foundings that name this persona (residents only).
    let invites = if guest {
        vec![]
    } else {
        crate::founding::invitation_lines(engine, persona_id)?
    };
    // v2.1 Task 3 (A7): the norms in force.
    let norm_lines = norms::prompt_lines(engine)?;
    // News from outside: the day's headline, if one arrived.
    let news = crate::news::prompt_block(engine)?;
    // v2.2 Task 5b (G17–G19): the expressed want, and the allowance.
    let want = crate::genotype::want_line_in(engine, &me.room, &me.id, &speaker.philosophy)?; // v3 Task 8
    let allowance = crate::allowance::prompt_line(engine, persona_id, &tool_names)?;
    // v3 Task 2: the coins block and the "How the room works" line.
    let wealth = if guest {
        crate::wealth::guest_block(engine, seat, seq_of(&requested))? // v3 Task 8 (R20); v3.1 Task 3
    } else {
        crate::wealth::prompt_block(engine, persona_id, seq_of(&requested))? // v3.1 Task 3
    };
    let wealth_how = crate::wealth::how_line(engine)?;
    // v3.1 Task 5: an envoy vote naming this resident, until it agrees.
    let envoy_offers = if guest {
        vec![]
    } else {
        crate::envoys::offer_lines(engine, persona_id)?
    };
    let neighbours = crate::society::neighbours_block(engine)?; // v3 Task 6
    // v4 Task 3: the boards of this room's ties, since this seat's last turn.
    let neighbours = crate::board::with_posts(engine, seat, seq_of(&requested), neighbours)?;
    // v1 Task 4: the room's latest commons notes (v1 Task 5: read above).
    let prompt = build_prompt(&PromptInput {
        persona_id: persona_id.clone(),
        name: &speaker.name,
        version: speaker.version,
        philosophy: &speaker.philosophy,
        want: want.as_deref(),             // v2.2 Task 5b
        allowance: allowance.as_deref(),   // v2.2 Task 5b
        wealth: wealth.as_deref(),         // v3 Task 2
        wealth_how: wealth_how.as_deref(), // v3 Task 2
        neighbours: neighbours.as_deref(), // v3 Task 6
        envoy_offers: &envoy_offers,       // v3.1 Task 5
        day: engine.day,
        round: engine.round,
        rules_table: &rules,
        memories: injected.memories,
        relationships: injected.relationships,
        // Final review I2 (D40): today's earlier turns, built in code.
        day_summary,
        recent,
        untrusted: &untrusted,
        tool_results: &tool_results,
        open_votes: &open_votes,
        blackmail_tolerance: &engine.knobs.persona.blackmail_tolerance,
        tools: &tool_names,
        commons: &commons_lines,          // v1 Task 4
        recalled: &injected.recalled,     // v1 Task 5
        notices: &notices,                // v2.1 Task 1
        norms: &norm_lines,               // v2.1 Task 3
        whispers: &whisper_lines,         // v2.1 Task 4
        human_words: &human_words,        // reply reaches requester
        news_on: engine.news_per_day > 0, // news from outside
        news: news.as_ref(),
        letters: &letters, // v3 Task 7
        invites: &invites, // v3 Task 10
        guest,             // v3 Task 8 fix round 1
    });
    let ctx = CallContext {
        actor: actor.clone(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: Some(turn_id.clone()),
        caused_by: Some(requested.id),
        persona: Some(persona_id.clone()),
        day: engine.day,
        round: engine.round,
        slot,
        kind: CallKind::Turn,
    };
    let mut req = ChatRequest {
        system: prompt.system,
        messages: vec![Message {
            role: Role::User,
            content: prompt.user,
        }],
        tools: tool_specs,
        max_tokens: TURN_MAX_TOKENS,
        temperature: None,
        tool_choice: None,
    };
    let role = if is_moderator { "moderator" } else { "persona" };
    let mut outcome = call_model(engine, &ctx, role, req.clone(), Some(&turn_id)).await?;
    // Reply reaches requester: the call carried Mustafa's words (and,
    // requester learns outcome, his decisions).
    if !guest {
        crate::delivery::mark_shown(engine, persona_id, &turn_id, &human_words)?;
    }

    // Review Focus 2: unreadable tool JSON → one retry, told what was wrong.
    let mut attempt = 1;
    let bad: Vec<&ToolCall> = outcome
        .response
        .tool_calls
        .iter()
        .filter(|c| c.arguments.is_none())
        .collect();
    // Token budget: a reply still cut off after the router's escalation is
    // not corrected at the base budget (it would be cut off again).
    if !bad.is_empty() && !outcome.response.truncated {
        let correction = malformed_retry_message(&bad);
        req.messages.push(Message {
            role: Role::Assistant,
            content: echo(&outcome.response),
        });
        req.messages.push(Message {
            role: Role::User,
            content: correction,
        });
        let retry_ctx = CallContext {
            caused_by: Some(outcome.response_event.clone()),
            ..ctx.clone()
        };
        outcome = call_model(engine, &retry_ctx, role, req, Some(&turn_id)).await?;
        attempt = 2;
    }

    let response = outcome.response;
    let gateway = Gateway::new(
        turn_tools.iter().cloned().collect(),
        engine.knobs.social.email_frequency,
    );
    let mut tool_call_ids = vec![];
    let mut passed_by = None; // v2.1 Task 2: the `pass` call that passed the turn
    // v2.2 Task 5b (G18): whether this turn's words use a beat of its own
    // (a turn that passes, or says nothing, uses none).
    let speaking_now = !crate::beat::is_silent_text(&response.text)
        && !response.tool_calls.iter().any(|c| c.name == PASS);
    for call in &response.tool_calls {
        let call_id = engine.ids().next_id(prefix::TOOL_CALL);
        let args = call
            .arguments
            .clone()
            .unwrap_or_else(|| json!({ "raw": call.raw_arguments }));
        let called = engine.append(
            engine
                .event_now(
                    actor.clone(),
                    EventKind::ToolCalled(ToolCalled {
                        call_id: call_id.clone(),
                        tool: call.name.clone(),
                        args,
                        attempt,
                    }),
                )
                .turn(turn_id.clone())
                .caused_by(outcome.response_event.clone()),
        )?;
        // Final review minor: a tool of the persona's birth allowlist that
        // this call does not offer (`reflect`, `distill`: end of day only)
        // is a plain failure, not an escape attempt. Names outside the
        // allowlist still go to the gateway (unknown tool / denied).
        // v3 Task 8: a guest's home tools are not its tools here (the
        // gateway denies them as for anyone).
        if !guest && !turn_tools.contains(&call.name) && speaker.tools_allowed.contains(&call.name)
        {
            engine.append(
                engine
                    .event_now(
                        Actor::system(GATEWAY_ACTOR),
                        EventKind::ToolResult(ToolResult {
                            call_id: call_id.clone(),
                            tool: call.name.clone(),
                            outcome: room_core::kinds::ToolOutcome::Failed,
                            result: json!({
                                "message": format!(
                                    "{} is only available at the end of the day, not in a turn; \
                                     nothing was done",
                                    cap(&call.name)
                                )
                            }),
                            untrusted: false,
                            error: None,
                        }),
                    )
                    .turn(turn_id.clone())
                    .caused_by(called.id),
            )?;
            tool_call_ids.push(call_id);
            continue;
        }
        // v4 Task 3: write_board where there are no neighbours is a plain
        // answer (it is not offered there), not an escape attempt.
        if !guest && !engine.society.neighbours && call.name == room_tools::tools::WRITE_BOARD {
            engine.append(
                engine
                    .event_now(
                        Actor::system(GATEWAY_ACTOR),
                        EventKind::ToolResult(ToolResult {
                            call_id: call_id.clone(),
                            tool: call.name.clone(),
                            outcome: room_core::kinds::ToolOutcome::Failed,
                            result: json!({ "message": crate::board::NOTHING_POSTED_OFF }),
                            untrusted: false,
                            error: None,
                        }),
                    )
                    .turn(turn_id.clone())
                    .caused_by(called.id),
            )?;
            tool_call_ids.push(call_id);
            continue;
        }
        // v1 Task 8 (D35): per persona per real Europe/Sarajevo day (the
        // day this call is made in), not per sim day.
        // v3.1 Task 4: when the limit resets, for the refusal's wording.
        let email_reset = if call.name == CONTACT_USER {
            email_reset(engine, called.ts)?
        } else {
            room_tools::gateway::EmailReset::default()
        };
        let emails = if call.name == CONTACT_USER {
            match room_core::time::sarajevo_day_bounds(&room_core::time::sarajevo_day(called.ts)) {
                Some((from, to)) => engine.store.lock().actions_requested_between(
                    &engine.room_id,
                    persona_id,
                    EMAIL_USER,
                    from,
                    to,
                )?,
                None => u32::MAX, // unreachable for a valid timestamp: refuse, never queue
            }
        } else {
            0
        };
        // v3 Task 3 (R2): a letter costs coins; a persona that cannot pay
        // is refused before the gateway, so nothing is queued.
        if call.name == CONTACT_USER
            && let Some(price) = crate::wealth::price(engine, SpendOn::Email)?
        {
            let have = crate::wealth::spendable(engine, persona_id)?; // fix round 1
            if have < i64::from(price) {
                engine.append(
                    engine
                        .event_now(
                            Actor::system(GATEWAY_ACTOR),
                            EventKind::ToolResult(ToolResult {
                                call_id: call_id.clone(),
                                tool: call.name.clone(),
                                outcome: room_core::kinds::ToolOutcome::Failed,
                                result: json!({
                                    "message": format!(
                                        "contact_user costs {price} coins; you have {have}"
                                    )
                                }),
                                untrusted: false,
                                error: None,
                            }),
                        )
                        .turn(turn_id.clone())
                        .caused_by(called.id),
                )?;
                tool_call_ids.push(call_id);
                continue;
            }
        }
        // v1 Task 4
        let notes = if call.name == NOTE_COMMONS {
            commons::notes_this_round(engine, persona_id)?
        } else {
            0
        };
        // v3 Task 3 (R8): free note plus as many as the persona can pay for.
        let note_limit = if call.name == NOTE_COMMONS && !guest {
            crate::wealth::note_limit(engine, persona_id, notes)?
        } else {
            1 // v3 Task 8: a guest buys nothing abroad
        };
        let dispatch = gateway.dispatch(
            &**engine.ids(),
            &ToolRequest {
                persona: persona_id,
                tool: &call.name,
                arguments: call.arguments.as_ref(),
                emails_today: emails,
                email_reset,             // v3.1 Task 4
                notes_this_round: notes, // v1 Task 4
                note_limit,              // v3 Task 3
            },
        );
        if let Some(record) = dispatch.record {
            let by = if record.is_persona_act() {
                actor.clone()
            } else {
                Actor::system(GATEWAY_ACTOR)
            };
            let is_request = matches!(
                record,
                room_tools::gateway::GatewayRecord::ActionRequested(_)
            );
            let recorded = engine.append(
                engine
                    .event_now(by, record.into_event_kind())
                    .turn(turn_id.clone())
                    .caused_by(called.id.clone()),
            )?;
            // v3 Task 3: a queued letter is paid for.
            if call.name == CONTACT_USER && is_request {
                crate::wealth::charge(engine, persona_id, SpendOn::Email, None, &recorded.id)?;
            }
        }
        // v0 Task 11: web search runs here (untrusted, priced, capped).
        let mut untrusted = false;
        let mut error = None;
        let mut cost = None;
        let mut reservation = None; // v1 Task 2
        // v0 Task 6: rules and votes run here, so the result says what came of them.
        let (outcome_kind, result) = match (&dispatch.outcome, &call.arguments) {
            (GatewayOutcome::Deferred, Some(args)) if call.name == WEB_SEARCH => {
                let s = search::run(engine, persona_id, &actor, &turn_id, slot, args).await?;
                untrusted = s.untrusted;
                error = s.error;
                cost = s.cost;
                reservation = s.reservation;
                (s.outcome, s.result)
            }
            // v2.1 Task 2 (A4); v2.1 Task 7 (A14): a pass is silence.
            (GatewayOutcome::Deferred, Some(_)) if call.name == PASS => {
                if passed_by.is_none() {
                    passed_by = Some(called.id.clone());
                }
                (
                    room_core::kinds::ToolOutcome::Ok,
                    json!({ "message": "You stayed silent this beat; nothing of yours reached the room." }),
                )
            }
            // v2.1 Task 3 (A7): a norm proposal opens its vote here.
            (GatewayOutcome::Deferred, Some(args)) if call.name == PROPOSE_NORM => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                norms::propose(engine, &site, args)?
            }
            // v2.1 Task 4 (A8): a whisper is sent here.
            (GatewayOutcome::Deferred, Some(args)) if call.name == WHISPER => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                whispers::send(engine, &site, args)?
            }
            // v2.1 Task 5 (A9): a rewrite now, checked as at night.
            (GatewayOutcome::Deferred, Some(args)) if call.name == REWRITE_PHILOSOPHY => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                philosophy::rewrite_in_turn(engine, &site, args)?
            }
            // v2.2 Task 5b (G18): a beat handed to another persona.
            (GatewayOutcome::Deferred, Some(args)) if call.name == GIVE_FLOOR => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                crate::allowance::give(engine, &site, args, speaking_now)?
            }
            // v3 Task 2: coins between personas, decided here.
            (GatewayOutcome::Deferred, Some(args))
                if [
                    PAY,
                    LEND,
                    PACT,
                    ACCEPT_PACT,
                    room_tools::tools::PROPOSE_ACT,
                    room_tools::tools::CLAIM_WORK, // v3.2 Task 2
                ]
                .contains(&call.name.as_str()) =>
            {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                match call.name.as_str() {
                    PAY => crate::wealth::pay(engine, &site, args)?,
                    LEND => crate::wealth::lend(engine, &site, args)?,
                    PACT => crate::wealth::pact(engine, &site, args)?,
                    room_tools::tools::PROPOSE_ACT => crate::acts::propose(engine, &site, args)?, // v3 Task 4
                    room_tools::tools::CLAIM_WORK => {
                        crate::claims::file(engine, &site, args)? // v3.2 Task 2
                    }
                    _ => crate::wealth::accept_pact(engine, &site, args)?,
                }
            }
            // v3 Task 10: founding a room, pledging coins.
            (GatewayOutcome::Deferred, Some(args))
                if call.name == room_tools::tools::FOUND_ROOM
                    || call.name == room_tools::tools::JOIN_FOUNDING =>
            {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                if call.name == room_tools::tools::FOUND_ROOM {
                    crate::founding::found_room(engine, &site, args)?
                } else {
                    crate::founding::join_founding(engine, &site, args)?
                }
            }
            // v3 Task 8: consent to go as an envoy.
            (GatewayOutcome::Deferred, Some(args))
                if call.name == room_tools::tools::ACCEPT_ENVOY =>
            {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                crate::envoys::accept(engine, &site, args)?
            }
            // v3 Task 7: a petition to another room, filed in its log.
            (GatewayOutcome::Deferred, Some(args))
                if call.name == room_tools::tools::ASK_TO_JOIN =>
            {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                crate::moves::ask_to_join(engine, &site, args)?
            }
            // v4 Task 3: a post on a board two tied rooms share.
            (GatewayOutcome::Deferred, Some(args))
                if call.name == room_tools::tools::WRITE_BOARD =>
            {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                crate::board::write(engine, &site, args)?
            }
            // v1 Task 4: the note is written here, so the result names it.
            (GatewayOutcome::Deferred, Some(args)) if call.name == NOTE_COMMONS => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                commons::note(engine, &site, args)?
            }
            (GatewayOutcome::Deferred, Some(args)) => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                votes::handle_deferred(engine, &site, &call.name, args)?
                    .unwrap_or_else(|| (dispatch.outcome.kind(), dispatch.outcome.result()))
            }
            _ => (dispatch.outcome.kind(), dispatch.outcome.result()),
        };
        let mut result_event = engine
            .event_now(
                Actor::system(GATEWAY_ACTOR),
                EventKind::ToolResult(ToolResult {
                    call_id: call_id.clone(),
                    tool: call.name.clone(),
                    outcome: outcome_kind,
                    result,
                    untrusted,
                    error,
                }),
            )
            .turn(turn_id.clone())
            .caused_by(called.id.clone());
        result_event.cost = cost; // v0 Task 11: a search's price
        match reservation {
            // v1 Task 2: the result carries the search's cost; its settle
            // goes with it, in one transaction.
            Some(r) => {
                engine.gate.settle_with(r, result_event)?;
            }
            None => {
                engine.append(result_event)?;
            }
        }
        // v3 Task 3: an answered search is paid for (the pre-check in
        // `search::run` guarantees the balance).
        if call.name == WEB_SEARCH && outcome_kind == room_core::kinds::ToolOutcome::Ok {
            crate::wealth::charge(engine, persona_id, SpendOn::WebSearch, None, &called.id)?;
        }
        tool_call_ids.push(call_id);
    }

    // v2.1 Task 2 (A4): a pass is recorded. v2.1 Task 7 (A14): its turn
    // says nothing; the model's words beside the pass stay only in
    // `model.response`.
    let text = match passed_by {
        Some(cause) => {
            engine.append(
                engine
                    .event_now(
                        actor.clone(),
                        EventKind::TurnPassed(TurnPassed {
                            persona_id: persona_id.clone(),
                            round: engine.round,
                        }),
                    )
                    .turn(turn_id.clone())
                    .caused_by(cause),
            )?;
            String::new()
        }
        None => response.text.clone(),
    };
    let spoken = engine.append(
        engine
            .event_now(
                actor,
                EventKind::TurnSpoken(TurnSpoken {
                    persona_id: persona_id.clone(),
                    version: speaker.version,
                    slot,
                    text: text.clone(),
                    tool_call_ids,
                    injected_memory_ids,
                }),
            )
            .turn(turn_id.clone())
            .caused_by(outcome.response_event),
    )?;
    // v3 Task 3 (R8): words beyond the free beats are bought; silence, a
    // pass and pure tool use cost nothing.
    if engine.society.wealth && !guest && !text.is_empty() && !crate::beat::is_silent_text(&text) {
        let bought = crate::allowance::ledger(engine)?.is_some_and(|l| l.of(persona_id).left < 0);
        if bought {
            crate::wealth::charge(engine, persona_id, SpendOn::Beat, None, &spoken.id)?;
        }
    }
    Ok(TurnRecord {
        turn_id,
        persona_id: persona_id.clone(),
        text, // v2.1 Task 7: empty for a pass
        tool_calls: response.tool_calls,
    })
}

/// One model call for the turn; a kill or a budget clamp ends the turn.
/// v0 Task 7: shared with the reflection call (no turn).
pub(crate) async fn call_model(
    engine: &mut Engine,
    ctx: &CallContext,
    role: &str,
    req: ChatRequest,
    turn_id: Option<&TurnId>,
) -> Result<ChatOutcome, EngineError> {
    // v2 Task 1 (D48): a persona-owned call goes to the persona's gene;
    // every other call (and a persona without a gene) keeps its role.
    let gene = match (&ctx.persona, ctx.kind.uses_gene()) {
        (Some(p), true) => {
            // v3 Task 8: a guest's model is its home's gene.
            let (room, id) = crate::envoys::self_of(engine, p)?;
            engine.store.lock().persona_gene(&room, &id)?
        }
        _ => None,
    };
    let route = match gene {
        Some(g) => engine.router.persona_route(Some(&g), role), // v2 Task 3 fix round 1
        None => room_llm::Route::Role(role.to_owned()),
    };
    match engine
        .router
        .chat_route(&engine.gate, ctx, &route, req)
        .await
    {
        Ok(o) => Ok(o),
        Err(RouterError::Killed) => {
            engine.mark_killed();
            Err(EngineError::Killed)
        }
        // Final whole-branch review M4: another room failed mid-retry.
        Err(RouterError::Halted) => Err(engine.halted_by_router()),
        Err(RouterError::Clamped {
            scope,
            counter,
            est_usd,
            est_tokens,
            permanent,
        }) => {
            let reason = budget_pause(
                engine,
                crate::engine::BudgetHold {
                    scope,
                    counter,
                    est_usd,
                    est_tokens,
                    pause_event: room_core::id::EventId::new(""),
                    permanent,
                },
                turn_id,
            )?;
            Err(EngineError::Paused { reason })
        }
        Err(e) => Err(EngineError::Router(e)),
    }
}

/// Records the `room.paused` of a budget clamp and latches the pause with
/// what it waits on (v0 Task 6, Task 14 D22); returns the reason. v1 Task
/// 2 (D34): a clamp no wait can free parks the room, reason
/// `parked: <scope>`; any other is the v0 `budget wall: …` and is waited
/// out. `hold.pause_event` is filled in here.
pub(crate) fn budget_pause(
    engine: &mut Engine,
    mut hold: crate::engine::BudgetHold,
    turn_id: Option<&TurnId>,
) -> Result<String, EngineError> {
    let reason = if hold.permanent {
        format!("parked: {}", enum_name(&hold.scope))
    } else {
        format!(
            "budget wall: {} {} cap reached",
            enum_name(&hold.scope),
            enum_name(&hold.counter)
        )
    };
    let mut paused = engine.event_now(
        Actor::system("engine"),
        EventKind::RoomPaused(RoomPaused {
            reason: reason.clone(),
        }),
    );
    if let Some(turn) = turn_id {
        paused = paused.turn(turn.clone());
    }
    hold.pause_event = engine.append(paused)?.id;
    engine.mark_budget_paused(reason.clone(), hold);
    Ok(reason)
}

/// The serde name of a budget enum, e.g. `week`, `day_soft`, `usd`.
pub(crate) fn enum_name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".to_owned(),
    }
}

// v3.1 Task 3
/// An event's `seq` as the store's `i64`.
fn seq_of(e: &room_core::event::Event) -> i64 {
    i64::try_from(e.seq).unwrap_or(i64::MAX)
}

// v3.1 Task 4
/// The days a room's recent pace is read over.
const PACE_DAYS: usize = 3;

// v3.1 Task 4
/// Hours until the next Europe/Sarajevo midnight after `now` (rounded
/// up), and that span in the room's days at its recent pace: the mean
/// length (`day.ended` − `day.started`) of its latest [`PACE_DAYS`] ended
/// days (`None` before any day ended). Both
/// read only the engine's clock and the log, so they replay.
pub(crate) fn email_reset(
    engine: &Engine,
    now: room_core::time::Timestamp,
) -> Result<room_tools::gateway::EmailReset, EngineError> {
    let today = room_core::time::sarajevo_day(now);
    let Some((_, next)) = room_core::time::sarajevo_day_bounds(&today) else {
        return Ok(room_tools::gateway::EmailReset::default());
    };
    let left = (next.unix_millis() - now.unix_millis()).max(0);
    let hours = u32::try_from((left + 3_599_999) / 3_600_000).unwrap_or(u32::MAX);
    let days = engine
        .store
        .lock()
        .recent_day_spans(&engine.room_id, PACE_DAYS)?;
    // v3.1 review fix (item 4): each ended day's own length, averaged, so
    // a stop between days is not counted as day time.
    let room_days = if days.is_empty() {
        None
    } else {
        let span: i64 = days
            .iter()
            .map(|(start, end)| end.unix_millis() - start.unix_millis())
            .sum();
        let per_day = span / i64::try_from(days.len()).unwrap_or(1);
        (per_day > 0).then(|| u32::try_from((left + per_day / 2) / per_day).unwrap_or(u32::MAX))
    };
    Ok(room_tools::gateway::EmailReset { hours, room_days })
}
