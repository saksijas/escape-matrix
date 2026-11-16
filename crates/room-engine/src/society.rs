//! v3 Task 2: what a society room (`[society]`) adds around the day. Task 2
//! has the id helper and the tool grants; later tasks add the neighbours
//! block, the budget share and the day-start settlement order.

use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId};
use room_core::json::Finite;
use room_core::kinds::{BudgetShare, EventKind, Neighbour, NeighboursShown, PersonaToolsGranted};
use room_tools::tools::{NEIGHBOUR_TOOLS, WEALTH_TOOLS, with_tools, with_wealth_tools};

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, clean, one_line};

/// A persona of another room as the room it is not a resident of writes
/// it: `<persona_id>@<room_id>` (a "qualified id"). The only constructor.
pub fn qualified(room: &RoomId, id: &PersonaId) -> PersonaId {
    PersonaId::new(format!("{id}@{room}"))
}

/// Granted once per living resident at the top of every day: the wealth
/// tools with wealth on (v3 Task 7: and the neighbour tools with
/// neighbours on) (`persona.tools_granted`, `system/tools`). Writes
/// nothing when every resident holds them, or when society is off.
pub fn grant(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    // v3 Task 7: and the neighbour tools with neighbours on.
    let all: Vec<&str> = if engine.society.neighbours {
        WEALTH_TOOLS
            .iter()
            .chain(NEIGHBOUR_TOOLS)
            .copied()
            .collect()
    } else {
        WEALTH_TOOLS.to_vec()
    };
    for p in living {
        let tools: Vec<String> = all
            .iter()
            .filter(|t| !p.tools_allowed.iter().any(|o| o == *t))
            .map(|t| (*t).to_owned())
            .collect();
        if tools.is_empty() {
            continue;
        }
        let body = EventKind::PersonaToolsGranted(PersonaToolsGranted {
            persona_id: p.persona_id,
            tools,
        });
        engine.append(engine.event_now(Actor::system(crate::grants::ACTOR), body))?;
    }
    Ok(())
}

/// `tools` as a new birth records them: with the wealth tools appended
/// while wealth is on, unchanged otherwise.
pub fn born_tools(engine: &Engine, tools: Vec<String>) -> Vec<String> {
    let tools = if engine.society.wealth {
        with_wealth_tools(&tools)
    } else {
        tools
    };
    // v3 Task 7
    if engine.society.neighbours {
        with_tools(&tools, NEIGHBOUR_TOOLS)
    } else {
        tools
    }
}

// v3 Task 6
/// What the day start settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayStart {
    Go,
    /// The room ended at its day start (nothing left to run).
    Emptied,
    // v4 Task 4
    /// The room merged into another at its day start (`room.ended
    /// {reason: merged}` is recorded).
    Merged,
}

// v3 Task 6
/// The one ordered entry point `run_day` calls after `day.started` (and on
/// a resumed day while nobody has spoken): wealth's day start, then the
/// neighbours block, then the budget share. Each step skips what the day
/// already recorded. v3 Task 7: `moves::settle` first; a room it ends
/// (nobody left) records nothing more.
pub fn day_start(
    engine: &mut Engine,
    cause: &room_core::id::EventId,
) -> Result<DayStart, EngineError> {
    // v4 Task 4: or merged away.
    match crate::moves::settle(engine, cause)? {
        DayStart::Go => {}
        ended => return Ok(ended),
    }
    crate::wealth::day_start(engine, cause)?;
    show_neighbours(engine, cause)?;
    record_share(engine, cause)?;
    Ok(DayStart::Go)
}

// v3 Task 6
/// Whether `kind` was already recorded in this room for today.
fn recorded_today(engine: &Engine, kind: &str) -> Result<bool, EngineError> {
    Ok(!engine
        .store
        .lock()
        .events_on_day(&engine.room_id, &[kind], engine.day)?
        .is_empty())
}

// v3 Task 6
/// One `neighbours.shown` per room per day: every other living room in
/// start order with its living residents, last started day and latest
/// chronicle headline (one line, at most 160 characters).
pub fn show_neighbours(
    engine: &mut Engine,
    cause: &room_core::id::EventId,
) -> Result<(), EngineError> {
    if !engine.society.neighbours || recorded_today(engine, "neighbours.shown")? {
        return Ok(());
    }
    let rooms = {
        let store = engine.store.lock();
        let mut rooms = vec![];
        for room in store.living_room_ids()? {
            if room == engine.room_id {
                continue;
            }
            let headline = store.latest_headline(&room)?.map(|h| {
                let flat = h.split_whitespace().collect::<Vec<_>>().join(" ");
                flat.chars().take(160).collect::<String>()
            });
            rooms.push(Neighbour {
                name: store.room_name(&room)?,
                living: u32::try_from(store.living_personas(&room)?.len()).unwrap_or(u32::MAX),
                day: store.last_started_day(&room)?,
                headline: headline.filter(|h| !h.is_empty()),
                room,
            });
        }
        rooms
    };
    let body = EventKind::NeighboursShown(NeighboursShown {
        day: engine.day,
        rooms,
    });
    let mut new = engine.event_now(Actor::system("engine"), body);
    new.caused_by = Some(cause.clone());
    engine.append(new)?;
    Ok(())
}

// v3 Task 6 (R15)
/// One `budget.share` per room per day: `min(soft cap, usd_per_day / living
/// rooms)`, `living_rooms` counting this room.
///
/// v3 Task 9 (Task 6 follow-up): a share is recorded at each room's own day
/// start. A room founded mid-day has its `rooms` row before its day 1, so
/// its first share counts it as living (a fresh share over n + 1 rooms);
/// the other rooms keep the share of their day start (over n) until their
/// next one. So for up to a day the soft caps summed over the rooms can
/// exceed `usd_per_day`; the shared hard daily cap (`caps.usd_per_day`,
/// enforced by the budget gate over every room) still bounds the spend.
pub fn record_share(
    engine: &mut Engine,
    cause: &room_core::id::EventId,
) -> Result<(), EngineError> {
    if !engine.society.neighbours || recorded_today(engine, "budget.share")? {
        return Ok(());
    }
    let mut living = engine.store.lock().living_room_ids()?;
    if !living.contains(&engine.room_id) {
        living.push(engine.room_id.clone());
    }
    let n = u32::try_from(living.len()).unwrap_or(u32::MAX).max(1);
    let share = engine.soft_usd.min(engine.usd_per_day / f64::from(n));
    let fin = |x: f64| Finite::new(x).map_err(|e| EngineError::Cast(format!("share {x}: {e}")));
    let body = EventKind::BudgetShare(BudgetShare {
        day: engine.day,
        living_rooms: n,
        configured_usd: fin(engine.soft_usd)?,
        usd_per_day: fin(engine.usd_per_day)?,
        share_usd: fin(share)?,
    });
    let mut new = engine.event_now(Actor::system("engine"), body);
    new.caused_by = Some(cause.clone());
    engine.append(new)?;
    Ok(())
}

// v3 Task 6
/// The neighbours block a persona's prompt shows: the room's latest
/// `neighbours.shown` of today, as plain facts. `None` with neighbours off
/// or no other living room.
pub fn neighbours_block(engine: &Engine) -> Result<Option<String>, EngineError> {
    if !engine.society.neighbours {
        return Ok(None);
    }
    let Some(shown) = engine.store.lock().latest_neighbours(&engine.room_id)? else {
        return Ok(None);
    };
    if shown.rooms.is_empty() {
        return Ok(None);
    }
    // v3 final fix wave (I1): a founded room's name and a chronicle headline
    // are text another room's personas or chronicler wrote; each is shown
    // on one line, capped and neutralised, the headline quoted.
    let flat = |s: &str| clean(&one_line(&cap(s)));
    let mut out = String::from("Other rooms (all you know of them):");
    // v4 Task 2: tied rooms are marked, live offers to this room listed.
    let (ties, offers) = {
        let store = engine.store.lock();
        (
            crate::ties::ties_of(&store, &engine.room_id)?,
            crate::ties::incoming_offers(&store, &engine.room_id)?,
        )
    };
    for r in &shown.rooms {
        let name = r
            .name
            .as_ref()
            .map(|n| format!(" \"{}\"", flat(n)))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n- {}{name}: {} living, day {}.",
            flat(r.room.as_str()),
            r.living,
            r.day
        ));
        // v4 Task 2
        if let Some(t) = ties.iter().find(|t| t.other == r.room) {
            match t.since_other_day {
                Some(d) => out.push_str(&format!(" Tied with this room since its day {d}.")),
                None => out.push_str(" Tied with this room."),
            }
        }
        if let Some(h) = &r.headline {
            out.push_str(&format!(" Latest: \"{}\"", flat(h)));
        }
    }
    // v4 Task 4 (design §12): an agreed merge, until it is carried out.
    for line in crate::merge::lines(&engine.store.lock(), &engine.room_id)? {
        out.push_str(&format!("\n{line}"));
    }
    // v4 Task 2
    for o in &offers {
        let from = flat(o.from.as_str());
        out.push_str(&format!(
            "\n{from} offered ties to this room (on its day {}); the offer lapses after \
             {from}'s day {}.",
            o.day,
            o.last_day()
        ));
    }
    Ok(Some(out))
}
