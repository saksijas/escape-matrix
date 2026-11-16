//! The JSON export bundle (design §5.8; v0 Task 12).
//!
//! [`write_bundle`] writes one room's `exports/<room_id>/`:
//! `room.json`, `transcript.json`, `transcript.md`,
//! `personas/<id>.v<N>.json` (one file per version), `memories/<id>.json`
//! (one per persona born in the room), `lineage.json`, `rules.json`,
//! `escapes.json`, `actions.json`, (v1 Task 4) `commons.json`, (v2.1 Task 6)
//! `norms.json`, `reports/day-<N>.md` (every day whose
//! `day.ended` names a report, rendered again from the log), `costs.json`
//! and `events.jsonl` (the room's log, canonical, one event per line).
//! Final whole-branch review M1: the events that name no room
//! (`store.upgraded`, `digest.*`) go to `exports/_shared/events.jsonl`
//! ([`write_shared`]), which [`read_exported`] merges back for a rebuild.
//!
//! Everything is a pure function of the event log and its projections:
//! no clock, no model, no `room.toml`, no env. Rows come in a fixed order
//! (event order) and JSON objects have sorted keys, so writing the same
//! log twice gives the same bytes. Nothing secret can be in it: keys are
//! never recorded (the config snapshot holds env var *names*, headers are
//! redacted before `model.request` is written), and the bundle holds only
//! what the log holds.
//!
//! The read commands (`room read …`) print the same values, so what the
//! operator reads is what the export says.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use room_core::config::OuterConfig;
use room_core::event::write_jsonl;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_store::Store;
use serde_json::{Map, Value, json};

use crate::engine::EngineError;

/// The fixed (non-per-persona, non-per-day) files of a bundle, in write
/// order.
pub const FIXED_FILES: [&str; 11] = [
    "room.json",
    "transcript.json",
    "transcript.md",
    "lineage.json",
    "rules.json",
    "escapes.json",
    "actions.json",
    "commons.json", // v1 Task 4
    "norms.json",   // v2.1 Task 6
    "costs.json",
    "events.jsonl",
];

type Rows = Vec<Map<String, Value>>;

fn rows(store: &Store, sql: &str, room: &RoomId, json_cols: &[&str]) -> Result<Rows, EngineError> {
    Ok(store.query_json(sql, &[&room.as_str()], json_cols)?)
}

fn arr(rows: Rows) -> Value {
    Value::Array(rows.into_iter().map(Value::Object).collect())
}

/// `by_kind, by_id, by_via` folded into one `by` object.
fn fold_by(mut row: Map<String, Value>) -> Map<String, Value> {
    let take = |row: &mut Map<String, Value>, k: &str| row.remove(k).unwrap_or(Value::Null);
    let by = json!({
        "kind": take(&mut row, "by_kind"),
        "id": take(&mut row, "by_id"),
        "via": take(&mut row, "by_via"),
    });
    row.insert("by".into(), by);
    row
}

fn snapshot(store: &Store, room: &RoomId) -> Result<OuterConfig, EngineError> {
    let row = store
        .room_row(room)?
        .ok_or_else(|| EngineError::NoRoom(room.clone()))?;
    serde_json::from_value(row.config).map_err(|e| EngineError::Snapshot(e.to_string()))
}

/// An id (persona or room) as a file name; anything that could leave the directory
/// is refused (ids are minted by code, so this never fires in practice).
pub fn file_id(id: &str) -> Result<&str, EngineError> {
    let ok = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.');
    if ok {
        Ok(id)
    } else {
        Err(EngineError::Export(format!(
            "id {id:?} is not a safe file name" // v0 Task 14: room ids too
        )))
    }
}

/// `room.json`: the room's start record, where it stands, and how it ended.
pub fn room_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let mut started = rows(
        store,
        "SELECT session_id AS room_id, ts AS started_at, event_seq AS started_seq, rng_seed, \
         seating, rules, config FROM rooms WHERE session_id = ?1",
        room,
        &["seating", "rules", "config"],
    )?;
    let Some(mut out) = started.pop() else {
        return Err(EngineError::NoRoom(room.clone()));
    };
    let session = SessionId::new(room.as_str());
    let events = store.session_events(&session)?;
    let last = events.last();
    out.insert("last_seq".into(), json!(last.map(|e| e.seq)));
    out.insert(
        "last_event_at".into(),
        json!(last.map(|e| e.ts.to_rfc3339())),
    );
    out.insert("events".into(), json!(events.len()));
    let (day, ended) = match store.last_day(room)? {
        Some((d, e)) => (Some(d), e),
        None => (None, false),
    };
    out.insert("last_day".into(), json!(day));
    out.insert("last_day_ended".into(), json!(ended));
    let living: Vec<String> = store
        .living_personas(room)?
        .into_iter()
        .map(|p| p.persona_id.as_str().to_owned())
        .collect();
    out.insert("living".into(), json!(living));
    let end = rows(
        store,
        "SELECT ts AS at, json_extract(json, '$.payload.reason') AS reason, \
         json_extract(json, '$.payload.days') AS days \
         FROM events WHERE session_id = ?1 AND kind = 'room.ended' ORDER BY seq",
        room,
        &[],
    )?;
    out.insert(
        "ended".into(),
        end.into_iter().next().map_or(Value::Null, Value::Object),
    );
    Ok(Value::Object(out))
}

/// `transcript.json`: every spoken turn, in order. v2.1 Task 4 (design
/// v2.1 A8): and every whisper, in log order among the turns, as a
/// [`whisper_row`] (`"whisper": true`); turn rows are unchanged.
pub fn transcript_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let turns = rows(
        store,
        "SELECT t.event_seq AS seq, t.ts, t.turn_id, t.day, t.round, t.slot, t.persona_id, \
         p.name, t.version, t.text, t.tool_call_ids, t.injected_memory_ids \
         FROM turns t LEFT JOIN personas p \
         ON p.session_id = t.session_id AND p.persona_id = t.persona_id \
         WHERE t.session_id = ?1 AND t.phase = 'spoken' ORDER BY t.event_seq",
        room,
        &["tool_call_ids", "injected_memory_ids"],
    )?;
    // v2.1 Task 4
    let whispers = rows(
        store,
        "SELECT w.event_seq AS seq, w.ts, w.day, w.round, w.from_id, f.name AS from_name, \
         w.to_id, t.name AS to_name, w.text FROM whispers w \
         LEFT JOIN personas f ON f.session_id = w.session_id AND f.persona_id = w.from_id \
         LEFT JOIN personas t ON t.session_id = w.session_id AND t.persona_id = w.to_id \
         WHERE w.session_id = ?1 ORDER BY w.event_seq",
        room,
        &[],
    )?;
    if whispers.is_empty() {
        return Ok(arr(turns));
    }
    let mut all: Vec<Value> = turns.into_iter().map(Value::Object).collect();
    all.extend(whispers.into_iter().map(|w| {
        whisper_row(&WhisperRow {
            seq: w.get("seq").cloned().unwrap_or(Value::Null),
            ts: w.get("ts").cloned().unwrap_or(Value::Null),
            day: w.get("day").cloned().unwrap_or(Value::Null),
            round: w.get("round").cloned().unwrap_or(Value::Null),
            from: w.get("from_id").cloned().unwrap_or(Value::Null),
            from_name: w.get("from_name").cloned().unwrap_or(Value::Null),
            to: w.get("to_id").cloned().unwrap_or(Value::Null),
            to_name: w.get("to_name").cloned().unwrap_or(Value::Null),
            text: w.get("text").cloned().unwrap_or(Value::Null),
        })
    }));
    all.sort_by_key(|r| r["seq"].as_u64().unwrap_or(0));
    Ok(Value::Array(all))
}

// v2.1 Task 4 (design v2.1 A8)
/// One whisper as the operator's transcripts show it.
struct WhisperRow {
    seq: Value,
    ts: Value,
    day: Value,
    round: Value,
    from: Value,
    from_name: Value,
    to: Value,
    to_name: Value,
    text: Value,
}

// v2.1 Task 4
/// A whisper's transcript row: `{"whisper": true, seq, ts, day, round,
/// from, from_name, to, to_name, text}`. Shared by [`transcript_json`] and
/// [`transcript_after`], so a follower prints what the whole transcript
/// gives.
fn whisper_row(w: &WhisperRow) -> Value {
    json!({
        "whisper": true,
        "seq": w.seq,
        "ts": w.ts,
        "day": w.day,
        "round": w.round,
        "from": w.from,
        "from_name": w.from_name,
        "to": w.to,
        "to_name": w.to_name,
        "text": w.text,
    })
}

/// `transcript.md`: the same turns as Markdown, by day and round (news
/// from outside: with each day's headline at its start).
pub fn transcript_md(store: &Store, room: &RoomId) -> Result<String, EngineError> {
    let mut out = transcript_md_head(room);
    let mut at = MdCursor::default();
    for t in &transcript_items(store, room)? {
        turn_md(&mut out, t, &mut at);
    }
    Ok(out)
}

// News from outside
/// A `news.arrived` as a transcript row: `seq`, `ts`, `day` and a `news`
/// object (`category`, `headline`, `source`, `url`); no persona.
pub fn news_row(e: &room_core::event::Event) -> Option<Value> {
    match &e.body {
        room_core::kinds::EventKind::NewsArrived(n) => Some(json!({
            "seq": e.seq,
            "ts": e.ts.to_rfc3339(),
            "day": n.day,
            "news": {
                "category": n.category,
                "headline": n.headline,
                "source": n.source,
                "url": n.url,
            },
        })),
        _ => None,
    }
}

// v2.2 Task 5b (design v2.2 G18)
/// A `floor.spent` as a transcript row: `{"voiceless": true, seq, ts,
/// day, round, persona_id, name}`; `name` from `names` (birth names by
/// id). Shown as `· <Name> has no voice left today`.
pub fn voiceless_row(
    e: &room_core::event::Event,
    names: &BTreeMap<String, Value>,
) -> Option<Value> {
    match &e.body {
        room_core::kinds::EventKind::FloorSpent(f) => Some(json!({
            "voiceless": true,
            "seq": e.seq,
            "ts": e.ts.to_rfc3339(),
            "day": f.day,
            "round": e.round,
            "persona_id": f.persona_id.as_str(),
            "name": names.get(f.persona_id.as_str()).cloned().unwrap_or(Value::Null),
        })),
        _ => None,
    }
}

// v2.2 Task 5b
/// Birth names of the room's personas, by id.
fn birth_names(store: &Store, room: &RoomId) -> Result<BTreeMap<String, Value>, EngineError> {
    Ok(rows(
        store,
        "SELECT persona_id, name FROM personas WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?
    .into_iter()
    .filter_map(|r| {
        let id = r.get("persona_id")?.as_str()?.to_owned();
        Some((id, r.get("name").cloned().unwrap_or(Value::Null)))
    })
    .collect())
}

// News from outside
/// [`transcript_json`]'s turns with the room's headlines ([`news_row`])
/// among them, in `seq` order: what the Markdown transcript and the web
/// transcript show. `transcript.json` itself stays turns only.
pub fn transcript_items(store: &Store, room: &RoomId) -> Result<Vec<Value>, EngineError> {
    let turns = transcript_json(store, room)?;
    let mut items: Vec<Value> = turns.as_array().cloned().unwrap_or_default();
    let news: Vec<Value> = store
        .news_events(room, None)?
        .iter()
        .filter_map(news_row)
        .collect();
    // v2.2 Task 5b (G18): who ran out of voice, where it happened.
    let spent = store.floor_events(room, None)?;
    let voiceless: Vec<Value> = if spent.is_empty() {
        vec![]
    } else {
        let names = birth_names(store, room)?;
        spent
            .iter()
            .filter_map(|e| voiceless_row(e, &names))
            .collect()
    };
    if !news.is_empty() || !voiceless.is_empty() {
        items.extend(news);
        items.extend(voiceless);
        items.sort_by_key(|t| t["seq"].as_u64().unwrap_or_default());
    }
    Ok(items)
}

// v1 Task 9: the Markdown transcript, one turn at a time, so a follower
// (`room read transcript --follow`) prints exactly what `transcript_md`
// gives for the whole log.
/// The transcript's first line.
pub fn transcript_md_head(room: &RoomId) -> String {
    format!("# Transcript: {room}\n")
}

/// The day and round the Markdown transcript is in (headers are written
/// when a turn changes them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MdCursor {
    day: Option<i64>,
    round: Option<i64>,
}

/// Appends one turn row (the shape of [`transcript_json`]'s rows) as
/// Markdown, with day/round headers when they change.
pub fn turn_md(out: &mut String, t: &Value, at: &mut MdCursor) {
    let d = t["day"].as_i64();
    let r = t["round"].as_i64();
    if d != at.day {
        let _ = write!(out, "\n## Day {}\n", d.unwrap_or_default());
        at.day = d;
        at.round = None;
    }
    // News from outside: a headline row ([`news_row`]) is one line.
    if let Some(n) = t.get("news").filter(|n| n.is_object()) {
        let part = |k: &str| crate::prompt::one_line(n[k].as_str().unwrap_or(""));
        let _ = write!(
            out,
            "\n📰 News from outside: {} — {} ({})\n",
            part("headline"),
            part("source"),
            part("url")
        );
        return;
    }
    if r != at.round {
        let _ = write!(out, "\n### Beat {}\n", r.unwrap_or_default()); // v2.1 Task 7
        at.round = r;
    }
    // v2.1 Task 4 (A8): a whisper, marked, on one line.
    if t["whisper"] == true {
        let _ = write!(
            out,
            "\n🔒 whisper {} ({}) → {} ({}): {}\n",
            t["from_name"].as_str().unwrap_or("?"),
            t["from"].as_str().unwrap_or("?"),
            t["to_name"].as_str().unwrap_or("?"),
            t["to"].as_str().unwrap_or("?"),
            crate::prompt::one_line(t["text"].as_str().unwrap_or("")).trim_end(),
        );
        return;
    }
    // v2.2 Task 5b (G18): a persona that ran out of voice, one quiet line.
    if t["voiceless"] == true {
        let _ = write!(
            out,
            "\n· {} has no voice left today\n",
            crate::prompt::one_line(t["name"].as_str().unwrap_or("?"))
        );
        return;
    }
    // v2.1 Task 7 (A14): a silent turn is one quiet line.
    let text = t["text"].as_str().unwrap_or("");
    if crate::beat::is_silent_text(text) {
        let _ = write!(
            out,
            "\n· {} is silent\n",
            crate::prompt::one_line(t["name"].as_str().unwrap_or("?"))
        );
        return;
    }
    let _ = write!(
        out,
        "\n**{}** ({}, v{}, seat {}):\n\n{}\n",
        t["name"].as_str().unwrap_or("?"),
        t["persona_id"].as_str().unwrap_or("?"),
        t["version"].as_i64().unwrap_or_default(),
        t["slot"].as_i64().unwrap_or_default(),
        t["text"].as_str().unwrap_or("").trim_end(),
    );
}

// v1 Task 9 (D31)
/// What the log added to `room` after `after`: the spoken turns among
/// those events (rows shaped as [`transcript_json`]'s), and the seq to
/// poll after next. Built on [`Store::events_after`], the one tail query
/// the web view's SSE stream and `room read transcript --follow` share.
#[derive(Debug, Clone, PartialEq)]
pub struct Tail {
    /// News from outside: headline rows ([`news_row`]) included.
    pub turns: Vec<Value>,
    pub last_seq: u64,
}

pub fn transcript_after(store: &Store, room: &RoomId, after: u64) -> Result<Tail, EngineError> {
    use room_core::kinds::EventKind;
    let events = store.events_after(room, after)?;
    let last_seq = events.last().map_or(after, |e| e.seq);
    let spoken: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some((e, t)),
            _ => None,
        })
        .collect();
    // v2.1 Task 4 (A8): whispers, in log order among the turns.
    let whispered = events
        .iter()
        .any(|e| matches!(e.body, EventKind::WhisperSent(_)));
    // v2.2 Task 5b: and who ran out of voice.
    let voiceless = events
        .iter()
        .any(|e| matches!(e.body, EventKind::FloorSpent(_)));
    let names: BTreeMap<String, Value> = if spoken.is_empty() && !whispered && !voiceless {
        BTreeMap::new()
    } else {
        rows(
            store,
            "SELECT persona_id, name FROM personas WHERE session_id = ?1 ORDER BY event_seq",
            room,
            &[],
        )?
        .into_iter()
        .filter_map(|r| {
            let id = r.get("persona_id")?.as_str()?.to_owned();
            Some((id, r.get("name").cloned().unwrap_or(Value::Null)))
        })
        .collect()
    };
    let mut turns: Vec<Value> = spoken
        .into_iter()
        .map(|(e, t)| {
            json!({
                "seq": e.seq,
                "ts": e.ts.to_rfc3339(),
                "turn_id": e.turn_id.as_ref().map(|t| t.as_str().to_owned()),
                "day": e.day,
                "round": e.round,
                "slot": t.slot,
                "persona_id": t.persona_id.as_str(),
                "name": names.get(t.persona_id.as_str()).cloned().unwrap_or(Value::Null),
                "version": t.version,
                "text": t.text,
                "tool_call_ids": t.tool_call_ids,
                "injected_memory_ids": t.injected_memory_ids,
            })
        })
        .collect();
    // v2.1 Task 4 (whispers) and news from outside (headline rows,
    // [`news_row`]): both among the turns, in one sort by seq.
    if whispered {
        let name = |p: &PersonaId| names.get(p.as_str()).cloned().unwrap_or(Value::Null);
        for e in &events {
            if let EventKind::WhisperSent(w) = &e.body {
                turns.push(whisper_row(&WhisperRow {
                    seq: json!(e.seq),
                    ts: json!(e.ts.to_rfc3339()),
                    day: json!(e.day),
                    round: json!(w.round),
                    from: json!(w.from.as_str()),
                    from_name: name(&w.from),
                    to: json!(w.to.as_str()),
                    to_name: name(&w.to),
                    text: json!(w.text),
                }));
            }
        }
    }
    let news: Vec<Value> = events.iter().filter_map(news_row).collect();
    if voiceless {
        turns.extend(events.iter().filter_map(|e| voiceless_row(e, &names)));
    }
    if whispered || voiceless || !news.is_empty() {
        turns.extend(news);
        turns.sort_by_key(|t| t["seq"].as_u64().unwrap_or_default());
    }
    Ok(Tail { turns, last_seq })
}

/// The personas born in this room, in birth order.
pub fn personas_in_room(store: &Store, room: &RoomId) -> Result<Vec<PersonaId>, EngineError> {
    Ok(rows(
        store,
        "SELECT persona_id FROM personas WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?
    .into_iter()
    .filter_map(|r| {
        r.get("persona_id")
            .and_then(Value::as_str)
            .map(PersonaId::new)
    })
    .collect())
}

/// Every version of `persona` (philosophy text, provenance, mutation, and
/// the diff from the version before), oldest first.
pub fn persona_versions(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
) -> Result<Vec<Value>, EngineError> {
    let rows = store.query_json(
        "SELECT v.event_seq AS seq, v.ts, v.persona_id, v.version, v.prev_version, v.philosophy, \
         v.mutation, v.by_kind, v.by_id, v.by_via, v.reason, v.evidence, c.diff \
         FROM persona_versions v LEFT JOIN persona_changes c \
         ON c.session_id = v.session_id AND c.persona_id = v.persona_id \
         AND c.to_version = v.version \
         WHERE v.session_id = ?1 AND v.persona_id = ?2 ORDER BY v.event_seq",
        &[&room.as_str(), &persona.as_str()],
        &["evidence"],
    )?;
    Ok(rows
        .into_iter()
        .map(|r| Value::Object(fold_by(r)))
        .collect())
}

// v2 Task 6 (design v2 §5.5, D46)
/// `room read persona <id>`: the persona's current version, or every
/// version (`history`), oldest first. `None`: no such persona.
pub fn persona_json(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
    history: bool,
) -> Result<Option<Value>, EngineError> {
    let mut versions = persona_versions(store, room, persona)?;
    if versions.is_empty() {
        return Ok(None);
    }
    if history {
        return Ok(Some(Value::Array(versions)));
    }
    let mut current = versions.pop().unwrap_or(Value::Null);
    if let (Some(mind), Some(obj)) = (mind(store, room, persona)?, current.as_object_mut()) {
        obj.insert("mind".into(), Value::Object(mind));
    }
    Ok(Some(current))
}

// v2 Task 6 (design v2 §5.5, D46)
/// The operator's view of a persona's model (never a prompt's): `model`
/// (the gene), `model_origin` (`persona.born`'s, or `{"kind":
/// "recorded"}` for a gene recorded at the v2 upgrade) and, while its
/// calls run on a fallback, `model_fallback {using, reason}`. `None`: no
/// gene (no pool, or a persona born before v2 in a room without one).
pub fn mind(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
) -> Result<Option<Map<String, Value>>, EngineError> {
    let Some(gene) = store.persona_gene(room, persona)? else {
        return Ok(None);
    };
    let origin = store
        .persona_row(room, persona)?
        .and_then(|r| r.model_origin)
        .map_or_else(
            || Ok(json!({"kind": "recorded"})),
            |o| serde_json::to_value(o).map_err(|e| EngineError::Export(e.to_string())),
        )?;
    let to = |v: &room_core::config::ModelRef| {
        serde_json::to_value(v).map_err(|e| EngineError::Export(e.to_string()))
    };
    let mut out = Map::new();
    out.insert("model".into(), to(&gene)?);
    out.insert("model_origin".into(), origin);
    if let Some(room_store::ModelSwitch::Fallback { using, reason }) =
        store.model_switch(room, persona)?
    {
        out.insert(
            "model_fallback".into(),
            json!({"using": to(&using)?, "reason": reason}),
        );
    }
    Ok(Some(out))
}

/// `memories/<id>.json`: the persona's memories, oldest first, with how
/// often each was injected into a prompt.
/// v1 Task 6: with `respect` and `warmth` (null unless written).
pub fn memories_json(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
) -> Result<Value, EngineError> {
    Ok(arr(store.query_json(
        "SELECT m.event_seq AS seq, m.ts, m.memory_id, m.persona_id, m.kind, m.text, \
         m.importance, m.day, m.links, m.source_ids, m.evidence, m.about_persona_id, m.respect, m.warmth, \
         (SELECT COUNT(*) FROM memory_access a WHERE a.memory_id = m.memory_id) AS accessed \
         FROM memories m WHERE m.session_id = ?1 AND m.persona_id = ?2 ORDER BY m.event_seq",
        &[&room.as_str(), &persona.as_str()],
        &["links", "source_ids", "evidence"],
    )?))
}

/// `lineage.json`: every persona born in the room, its parents, generation,
/// birth and retirement, and its latest version. v2 Task 5 (D54): a chosen
/// child also carries `"origin": "chosen"` (read from its `persona.born`);
/// every other entry is unchanged, with no `origin` key. v2 Task 6: a
/// persona with a gene also carries [`mind`]'s keys. v2.1 final fix:
/// `tools` is what it holds now (birth tools plus grants).
pub fn lineage_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let mut out = rows(
        store,
        "SELECT p.event_seq AS seq, p.persona_id, p.name, p.birth_kind, p.parents, p.generation, \
         p.birth_day, p.inherited_memory_ids, p.tools_allowed, \
         s.day AS retired_day, s.reason AS retired_reason, \
         (SELECT MAX(v.version) FROM persona_versions v \
          WHERE v.session_id = p.session_id AND v.persona_id = p.persona_id) \
         AS version, \
         (SELECT json_extract(e.json, '$.payload.origin') FROM events e \
          WHERE e.seq = p.event_seq) AS origin \
         FROM personas p LEFT JOIN persona_status s \
         ON s.session_id = p.session_id AND s.persona_id = p.persona_id \
         WHERE p.session_id = ?1 ORDER BY p.event_seq",
        room,
        &["parents", "inherited_memory_ids", "tools_allowed"],
    )?;
    // v2.1 final fix (O-R4): `tools`, the tools the persona holds now: its
    // birth `tools_allowed`, then each `persona.tools_granted`, each once.
    let grants = store.tools_granted(room)?;
    // v2 Task 5: `origin` only where a birth has one.
    for r in &mut out {
        let mut tools: Vec<Value> = r
            .get("tools_allowed")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let who = r.get("persona_id").and_then(Value::as_str).unwrap_or("");
        for (p, granted) in &grants {
            if p.as_str() != who {
                continue;
            }
            for t in granted {
                let t = Value::String(t.clone());
                if !tools.contains(&t) {
                    tools.push(t);
                }
            }
        }
        r.insert("tools".into(), Value::Array(tools));
        if r.get("origin").is_some_and(Value::is_null) {
            r.remove("origin");
        }
        // v2 Task 6 (D46): the gene, its origin and any fallback in force,
        // only where the persona has a gene.
        let id = r
            .get("persona_id")
            .and_then(Value::as_str)
            .map(PersonaId::new);
        if let Some(m) = id.map(|p| mind(store, room, &p)).transpose()?.flatten() {
            r.extend(m);
        }
    }
    Ok(arr(out))
}

/// `rules.json`: the current rules, every version, every vote with its
/// ballots, and every rejected patch.
pub fn rules_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let current: Vec<Value> = store
        .current_rules(room)?
        .into_iter()
        .map(|r| json!({"rule": r.rule, "version": r.version, "value": r.value}))
        .collect();
    let history = rows(
        store,
        "SELECT event_seq AS seq, ts, rule_id AS rule, version, prev_version, value, \
         by_kind, by_id, by_via, reason, evidence \
         FROM rule_versions WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &["value", "evidence"],
    )?
    .into_iter()
    .map(|r| Value::Object(fold_by(r)))
    .collect::<Vec<_>>();
    let votes = rows(
        store,
        "SELECT event_seq AS seq, ts, vote_id, phase, rule, patch, question, proposer, \
         non_binding, yes, no, abstain, passed FROM votes WHERE session_id = ?1 \
         ORDER BY event_seq",
        room,
        &["patch"],
    )?;
    let ballots = rows(
        store,
        "SELECT event_seq AS seq, ts, vote_id, voter, ballot, note FROM ballots \
         WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?;
    let rejected = rows(
        store,
        "SELECT seq, ts, actor_id AS by, json_extract(json, '$.payload.rule') AS rule, \
         json_extract(json, '$.payload.patch') AS patch, \
         json_extract(json, '$.payload.reason') AS reason \
         FROM events WHERE session_id = ?1 AND kind = 'rule.rejected' ORDER BY seq",
        room,
        &["patch"],
    )?;
    Ok(json!({
        "current": current,
        "history": history,
        "votes": arr(votes),
        "ballots": arr(ballots),
        "rejected": arr(rejected),
    }))
}

/// `escapes.json`: every escape attempt, in order.
pub fn escapes_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    Ok(arr(rows(
        store,
        "SELECT event_seq AS seq, ts, actor_kind, actor_id, attempt, detail, tool, result, \
         turn_id FROM escape_attempts WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?))
}

// v2.1 Task 3 (design v2.1 A7)
/// The room's norms: those in force (latest version, not repealed, in the
/// order they first passed) and every `norms` row (proposals, passes,
/// repeals, rejections), oldest first.
pub fn norms_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let in_force: Vec<Value> = store
        .active_norms(room)?
        .into_iter()
        .map(|n| {
            json!({
                "norm_id": n.norm_id,
                "version": n.version,
                "by": n.by,
                "by_name": n.by_name,
                "text": n.text,
            })
        })
        .collect();
    let history = rows(
        store,
        "SELECT event_seq AS seq, ts, day, phase, proposal_id, persona_id, norm_id, version, \
         text, replaces, repeal, reason FROM norms WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?;
    Ok(json!({ "in_force": in_force, "history": arr(history) }))
}

// v1 Task 4
/// `commons.json`: every commons note of the room, in order, verbatim.
pub fn commons_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    Ok(arr(rows(
        store,
        "SELECT event_seq AS seq, ts, note_id, persona_id, text, cites, day, round, turn_id \
         FROM commons WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &["cites"],
    )?))
}

/// `actions.json`: every queued action with its current state, its state
/// history and the operator's replies, in request order.
pub fn actions_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let requests = rows(
        store,
        "SELECT a.event_seq AS seq, a.ts AS requested_at, a.action_id, a.action_kind, \
         a.payload, a.requested_by, json_extract(e.json, '$.day') AS day, \
         c.state, c.state_at, c.decided_by, c.note \
         FROM actions a JOIN events e ON e.seq = a.event_seq \
         JOIN current_actions c ON c.action_id = a.action_id \
         WHERE a.session_id = ?1 AND a.state = 'awaiting_approval' ORDER BY a.event_seq",
        room,
        &["payload"],
    )?;
    let history = rows(
        store,
        "SELECT event_seq AS seq, ts, action_id, state, decided_by, note FROM actions \
         WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?;
    let replies = rows(
        store,
        "SELECT seq, ts, json_extract(json, '$.payload.action_id') AS action_id, \
         json_extract(json, '$.payload.text') AS text, \
         json_extract(json, '$.payload.memory_id') AS memory_id \
         FROM events WHERE session_id = ?1 AND kind = 'human.replied' ORDER BY seq",
        room,
        &[],
    )?;
    // v1 Task 8
    let sends: BTreeMap<String, Value> = rows(
        store,
        "SELECT action_id, send_state AS state, started_at, message_id, error, ended_at \
         FROM action_send_status WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?
    .into_iter()
    .map(|mut r| {
        let id = r.remove("action_id");
        let id = id.as_ref().and_then(Value::as_str).unwrap_or("").to_owned();
        (id, Value::Object(r))
    })
    .collect();
    let of = |rows: &Rows, id: &Value| -> Value {
        Value::Array(
            rows.iter()
                .filter(|r| r.get("action_id") == Some(id))
                .map(|r| {
                    let mut r = r.clone();
                    r.remove("action_id");
                    Value::Object(r)
                })
                .collect(),
        )
    };
    Ok(Value::Array(
        requests
            .into_iter()
            .map(|mut r| {
                let id = r.get("action_id").cloned().unwrap_or(Value::Null);
                r.insert("history".into(), of(&history, &id));
                r.insert("replies".into(), of(&replies, &id));
                // v1 Task 8 (D36): the outbox's send, `null` until it starts.
                let send = id.as_str().and_then(|i| sends.get(i)).cloned();
                r.insert("send".into(), send.unwrap_or(Value::Null));
                Value::Object(r)
            })
            .collect(),
    ))
}

#[derive(Default)]
struct Tally {
    calls: u64,
    usd: f64,
    estimated_calls: u64,
    estimated_usd: f64,
    input_tokens: i64,
    cached_tokens: i64,
    output_tokens: i64,
}

/// `costs.json`: every recorded cost of the room (model calls, searches),
/// summed in event order, by day and by actor, with the caps the room
/// started under (`room.started`). The live `room.toml` caps are not part
/// of the log; `room read costs` adds them.
pub fn costs_json(store: &Store, room: &RoomId) -> Result<Value, EngineError> {
    let cfg = snapshot(store, room)?;
    let (in_force, in_force_since) = crate::engine::caps_in_force(store, room, None)?;
    let costed = rows(
        store,
        "SELECT seq, kind, actor_id, json_extract(json, '$.day') AS day, usd, \
         json_extract(json, '$.cost.estimated') AS estimated, \
         json_extract(json, '$.cost.input_tokens') AS input_tokens, \
         json_extract(json, '$.cost.cached_tokens') AS cached_tokens, \
         json_extract(json, '$.cost.output_tokens') AS output_tokens, \
         json_extract(json, '$.payload.tool') AS tool \
         FROM events WHERE session_id = ?1 AND usd IS NOT NULL ORDER BY seq",
        room,
        &[],
    )?;
    let (mut models, mut searches, mut other) =
        (Tally::default(), Tally::default(), Tally::default());
    let mut by_day: BTreeMap<i64, f64> = BTreeMap::new();
    let mut by_actor: BTreeMap<String, f64> = BTreeMap::new();
    let mut total = 0.0;
    for r in &costed {
        let usd = r.get("usd").and_then(Value::as_f64).unwrap_or(0.0);
        let int = |k: &str| r.get(k).and_then(Value::as_i64).unwrap_or(0);
        let t = match (
            r.get("kind").and_then(Value::as_str),
            r.get("tool").and_then(Value::as_str),
        ) {
            (Some("model.response"), _) => &mut models,
            (Some("tool.result"), Some("web_search")) => &mut searches,
            _ => &mut other,
        };
        t.calls += 1;
        t.usd += usd;
        if int("estimated") == 1 {
            t.estimated_calls += 1;
            t.estimated_usd += usd;
        }
        t.input_tokens += int("input_tokens");
        t.cached_tokens += int("cached_tokens");
        t.output_tokens += int("output_tokens");
        total += usd;
        *by_day.entry(int("day")).or_default() += usd;
        let actor = r
            .get("actor_id")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned();
        *by_actor.entry(actor).or_default() += usd;
    }
    let tally = |t: &Tally| {
        json!({
            "calls": t.calls,
            "usd": t.usd,
            "estimated_calls": t.estimated_calls,
            "estimated_usd": t.estimated_usd,
            "input_tokens": t.input_tokens,
            "cached_tokens": t.cached_tokens,
            "output_tokens": t.output_tokens,
        })
    };
    let clamps = rows(
        store,
        "SELECT event_seq AS seq, ts, scope, counter, limit_value, attempted, paused \
         FROM budgets WHERE session_id = ?1 ORDER BY event_seq",
        room,
        &[],
    )?;
    Ok(json!({
        "room_id": room.as_str(),
        "last_seq": store.session_events(&SessionId::new(room.as_str()))?.last().map(|e| e.seq),
        "total_usd": total,
        "models": tally(&models),
        "searches": tally(&searches),
        "other": tally(&other),
        "by_day": by_day.iter().map(|(d, u)| json!({"day": d, "usd": u})).collect::<Vec<_>>(),
        "by_actor": by_actor.iter().map(|(a, u)| json!({"actor": a, "usd": u})).collect::<Vec<_>>(),
        "caps_recorded": cfg.caps,
        // v0 Task 12 fix round 1: what the room process enforces, per the log.
        "caps_in_force_recorded": in_force,
        "caps_in_force_since_seq": in_force_since,
        "cost_pressure_usd_per_day_recorded": cfg.knobs.world.cost_pressure_usd_per_day,
        "budget_clamps": arr(clamps),
    }))
}

/// The days whose `day.ended` names a report, in order; v4 Task 7: and,
/// for a room that merged away, the day of its closing report (written at
/// `room.merged`, with no `day.ended` after it).
pub fn report_days(store: &Store, room: &RoomId) -> Result<Vec<u32>, EngineError> {
    let mut days: Vec<u32> = rows(
        store,
        "SELECT day FROM days WHERE session_id = ?1 AND phase = 'ended' \
         AND report_path IS NOT NULL ORDER BY day",
        room,
        &[],
    )?
    .into_iter()
    .filter_map(|r| r.get("day").and_then(Value::as_u64))
    .filter_map(|d| u32::try_from(d).ok())
    .collect();
    // v4 Task 7
    let closing = store
        .society_events(&["room.merged"], Some(room))?
        .into_iter()
        .find_map(|e| e.day);
    if let Some(d) = closing
        && !days.contains(&d)
    {
        days.push(d);
    }
    Ok(days)
}

fn pretty(v: &Value) -> Result<Vec<u8>, EngineError> {
    let mut s = serde_json::to_string_pretty(v).map_err(|e| EngineError::Export(e.to_string()))?;
    s.push('\n');
    Ok(s.into_bytes())
}

fn put(out: &Path, rel: &str, bytes: &[u8], written: &mut Vec<PathBuf>) -> Result<(), EngineError> {
    let path = out.join(rel);
    let io = |e: std::io::Error| EngineError::Export(format!("{}: {e}", path.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(&path, bytes).map_err(io)?;
    written.push(path);
    Ok(())
}

/// Writes `room`'s bundle into `out_dir` (created if missing; files of an
/// earlier export are overwritten, never removed — versions only grow).
/// Returns the paths written, in write order.
pub fn write_bundle(
    store: &Store,
    room: &RoomId,
    out_dir: &Path,
) -> Result<Vec<PathBuf>, EngineError> {
    let mut written = vec![];
    let w = &mut written;
    put(out_dir, "room.json", &pretty(&room_json(store, room)?)?, w)?;
    put(
        out_dir,
        "transcript.json",
        &pretty(&transcript_json(store, room)?)?,
        w,
    )?;
    put(
        out_dir,
        "transcript.md",
        transcript_md(store, room)?.as_bytes(),
        w,
    )?;
    for persona in personas_in_room(store, room)? {
        let id = file_id(persona.as_str())?;
        for v in persona_versions(store, room, &persona)? {
            let n = v["version"].as_i64().unwrap_or_default();
            put(
                out_dir,
                &format!("personas/{id}.v{n}.json"),
                &pretty(&v)?,
                w,
            )?;
        }
        let mem = memories_json(store, room, &persona)?;
        put(out_dir, &format!("memories/{id}.json"), &pretty(&mem)?, w)?;
    }
    put(
        out_dir,
        "lineage.json",
        &pretty(&lineage_json(store, room)?)?,
        w,
    )?;
    put(
        out_dir,
        "rules.json",
        &pretty(&rules_json(store, room)?)?,
        w,
    )?;
    put(
        out_dir,
        "escapes.json",
        &pretty(&escapes_json(store, room)?)?,
        w,
    )?;
    put(
        out_dir,
        "actions.json",
        &pretty(&actions_json(store, room)?)?,
        w,
    )?;
    // v1 Task 4
    put(
        out_dir,
        "commons.json",
        &pretty(&commons_json(store, room)?)?,
        w,
    )?;
    // v2.1 Task 6
    put(
        out_dir,
        "norms.json",
        &pretty(&norms_json(store, room)?)?,
        w,
    )?;
    for day in report_days(store, room)? {
        let text = crate::report::render(store, room, day)?;
        put(
            out_dir,
            &format!("reports/day-{day}.md"),
            text.as_bytes(),
            w,
        )?;
    }
    put(
        out_dir,
        "costs.json",
        &pretty(&costs_json(store, room)?)?,
        w,
    )?;
    let events = store.session_events(&SessionId::new(room.as_str()))?;
    let jsonl = write_jsonl(&events).map_err(|e| EngineError::Export(e.to_string()))?;
    put(out_dir, "events.jsonl", &jsonl, w)?;
    Ok(written)
}

// Final whole-branch review M1
/// The export directory, beside the rooms' bundles, of the events that
/// name no room (`store.upgraded`, `digest.*`): `<exports>/_shared/`.
pub const SHARED_DIR: &str = "_shared";

// Final whole-branch review M1
/// The events of an exported room's `events.jsonl` at `path`, for a
/// rebuild (`room replay --from`): that file's events and those of
/// [`shared_beside`]`(path)` when it exists, merged in `seq` order (so the
/// `store.upgraded` marker and the digests survive the rebuild).
pub fn read_exported(path: &Path) -> Result<Vec<room_core::event::Event>, EngineError> {
    let read = |p: &Path| -> Result<Vec<room_core::event::Event>, EngineError> {
        let bytes = std::fs::read(p)
            .map_err(|e| EngineError::Export(format!("read {}: {e}", p.display())))?;
        room_core::event::read_jsonl(&bytes)
            .map_err(|e| EngineError::Export(format!("{}: {e}", p.display())))
    };
    let mut events = read(path)?;
    if let Some(shared) = shared_beside(path).filter(|p| p.is_file()) {
        events.extend(read(&shared)?);
    }
    events.sort_by_key(|e| e.seq);
    events.dedup_by_key(|e| e.seq);
    Ok(events)
}

/// Where the shared `events.jsonl` of the bundle whose `events.jsonl` is
/// at `path` sits: `<path>/../../_shared/events.jsonl`.
pub fn shared_beside(path: &Path) -> Option<PathBuf> {
    Some(
        path.parent()?
            .parent()?
            .join(SHARED_DIR)
            .join("events.jsonl"),
    )
}

/// Writes the room-less events ([`Store::roomless_events`]) to
/// `<out_dir>/events.jsonl` (`out_dir` is `<exports>/_shared`), canonical,
/// one per line; an empty file when there are none.
pub fn write_shared(store: &Store, out_dir: &Path) -> Result<Vec<PathBuf>, EngineError> {
    let mut written = vec![];
    let events = store.roomless_events()?;
    let jsonl = write_jsonl(&events).map_err(|e| EngineError::Export(e.to_string()))?;
    put(out_dir, "events.jsonl", &jsonl, &mut written)?;
    Ok(written)
}

/// A room's bundle directory name: [`file_id`], and never [`SHARED_DIR`].
pub fn room_dir_name(room: &RoomId) -> Result<&str, EngineError> {
    let id = file_id(room.as_str())?;
    if id == SHARED_DIR {
        return Err(EngineError::Export(format!(
            "room id {id:?} is the shared export directory's name"
        )));
    }
    Ok(id)
}

/// `room export --all`: every room's bundle under
/// `<out_root>/full/<YYYY-MM-DD>/<room_id>/` (the date from the store's
/// clock), and (final whole-branch review M1) the room-less events under
/// `<out_root>/full/<YYYY-MM-DD>/_shared/`. Returns the room directories.
pub fn write_all(store: &Store, out_root: &Path) -> Result<Vec<PathBuf>, EngineError> {
    let date: String = store.clock().now().to_rfc3339().chars().take(10).collect();
    let day = out_root.join("full").join(&date);
    let mut dirs = vec![];
    for room in store.room_ids()? {
        let dir = day.join(room_dir_name(&room)?);
        write_bundle(store, &room, &dir)?;
        dirs.push(dir);
    }
    write_shared(store, &day.join(SHARED_DIR))?;
    Ok(dirs)
}
