//! The daily supervisor report (design §5.2 step 4, §5.6; v0 Task 11).
//!
//! `supervisor_philosophy = off`: the supervisor is a report writer, not a
//! model. After each day's evolution tick, on days that are a multiple of
//! `report_every_days`, [`write_day`] writes
//! `<data dir>/<paths.exports>/<room>/reports/day-<N>.md` and returns the
//! path as recorded in `day.ended.report_path`
//! (`<paths.exports>/<room>/reports/day-<N>.md`; the data dir is the
//! directory of `room.db`). An in-memory store has no data dir: no file, no
//! path.
//!
//! [`render`] is a pure function of the event log: it reads the room's
//! events up to (not including) day N's `day.ended` — so rendering again
//! later gives the same bytes — plus the caps in force at that cut (the
//! latest `room.resumed.caps_in_force`, else the `room.started` config;
//! v0 Task 12 fix round 1), and never calls a model or the clock. Every
//! list is in a fixed order (event order, or by persona id), and every
//! persona-written string is capped and flattened to one line.
//!
//! The window is `report_every_days` days ending on N (one day by default).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, SupervisorVerdict, ToolOutcome}; // v2 Task 4: SupervisorVerdict
use room_core::traits::{Expressed, Genotype, TraitLibrary}; // v2.2 Task 5
use room_store::{Store, StrengthAsOf};
use serde_json::Value;

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};
use crate::reflect::{REPAIR_DOWNGRADED, REPAIR_NAMED}; // Reflect repair
use crate::vitality::EVOLUTION_ACTOR;
use room_tools::tools::REFLECT;

/// `reflection.failed` reasons, in report order.
pub const FAILURE_REASONS: [&str; 4] = ["reflect", "distill", "blend", "mutate"];

const DAY_MS: i64 = 24 * 3_600_000;
const WEEK_MS: i64 = 7 * DAY_MS;

fn name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => "unknown".to_owned(),
    }
}

/// Persona-written text as one capped line.
fn flat(s: &str) -> String {
    one_line(&cap(s))
}

fn usd(x: f64) -> String {
    format!("${x:.6}")
}

fn cap_usd(x: f64) -> String {
    format!("${x:.2}")
}

fn list(out: &mut String, lines: &[String]) {
    if lines.is_empty() {
        out.push_str("- none\n");
    }
    for l in lines {
        let _ = writeln!(out, "- {l}");
    }
}

/// Writes day `day`'s report when it is due; see the module doc.
pub fn write_day(engine: &Engine, day: u32) -> Result<Option<String>, EngineError> {
    let every = engine.knobs.world.report_every_days.max(1);
    if day % every != 0 {
        return Ok(None);
    }
    let Some(data_dir) = engine.store.lock().data_dir() else {
        return Ok(None);
    };
    let exports = engine.exports.trim_end_matches('/');
    let rel = format!("{exports}/{}/reports/day-{day}.md", engine.room_id);
    let path = data_dir.join(Path::new(&rel));
    let text = render(&engine.store.lock(), &engine.room_id, day)?;
    let io = |e: std::io::Error| EngineError::Report(format!("{}: {e}", path.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(&path, text).map_err(io)?;
    Ok(Some(rel))
}

// v4 Task 4 (design §4): the merged room's closing report.
/// Writes day `day`'s report whatever `report_every_days` says: the last
/// report of a room that merged away at that day's start.
pub fn write_closing(engine: &Engine, day: u32) -> Result<Option<String>, EngineError> {
    let Some(data_dir) = engine.store.lock().data_dir() else {
        return Ok(None);
    };
    let exports = engine.exports.trim_end_matches('/');
    let rel = format!("{exports}/{}/reports/day-{day}.md", engine.room_id);
    let path = data_dir.join(Path::new(&rel));
    let text = render(&engine.store.lock(), &engine.room_id, day)?;
    let io = |e: std::io::Error| EngineError::Report(format!("{}: {e}", path.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(&path, text).map_err(io)?;
    Ok(Some(rel))
}

/// Day `day`'s report as Markdown; see the module doc.
pub fn render(store: &Store, room: &RoomId, day: u32) -> Result<String, EngineError> {
    let all = store.session_events(&SessionId::new(room.as_str()))?;
    let cut = all
        .iter()
        .position(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == day))
        .unwrap_or(all.len());
    let events = &all[..cut];
    let config: Option<OuterConfig> = store
        .room_row(room)?
        .and_then(|r| serde_json::from_value(r.config).ok());
    let every = config
        .as_ref()
        .map_or(1, |c| c.knobs.world.report_every_days.max(1));
    let from = day.saturating_sub(every - 1).max(1);
    let in_window = |e: &Event| e.day.is_some_and(|d| (from..=day).contains(&d));
    let window: Vec<&Event> = events.iter().filter(|e| in_window(e)).collect();

    let mut out = String::new();
    if from == day {
        let _ = writeln!(out, "# Day {day} report: {room}");
    } else {
        let _ = writeln!(out, "# Days {from}–{day} report: {room}");
    }
    let (last_seq, as_of) = events
        .last()
        .map_or((0, String::new()), |e| (e.seq, e.ts.to_rfc3339()));
    // Chronicler: the story first, when the window has one (or a failed
    // one); a report without any stays byte-identical to before.
    // Chronicle backfill: a story told later (`room chronicle`) sits
    // after the day's `day.ended`, so it is looked up in the whole log.
    if let Some(story) = plain_words(&all, events, from..=day, from != day) {
        out.push_str(&story);
        let _ = writeln!(
            out,
            "\nThe sections below are written by code from the event log up to seq {last_seq} \
             ({as_of}); only the story above came from a model."
        );
    } else {
        let _ = writeln!(
            out,
            "\nWritten by code from the event log up to seq {last_seq} ({as_of}); no model was called."
        );
    }

    // News from outside: one line per headline (or failure) of the
    // window, only when there was any (older reports stay byte-identical).
    let news: Vec<String> = window
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::NewsArrived(n) => Some(format!(
                "- News: day {} ({}): \"{}\" — {} ({}){}",
                n.day,
                flat(&n.category),
                flat(&n.headline),
                flat(&n.source),
                flat(&n.url),
                // Brave budget: a loop headline says why it came.
                if n.why == Some(room_core::kinds::NewsWhy::Loop) {
                    " (the room was circling)"
                } else {
                    ""
                }
            )),
            EventKind::NewsFailed(n) => {
                Some(format!("- News: day {}: none ({})", n.day, flat(&n.reason)))
            }
            _ => None,
        })
        .collect();
    if !news.is_empty() {
        let _ = write!(out, "\n{}\n", news.join("\n"));
    }

    // Spoke. v2.1 Task 2 (A4): a passed turn is not speech. v2.1 Task 7
    // (A14): nor is a turn with no words; both are silence.
    let passed: Vec<&room_core::id::TurnId> = window
        .iter()
        .filter(|e| matches!(e.body, EventKind::TurnPassed(_)))
        .filter_map(|e| e.turn_id.as_ref())
        .collect();
    // v2.1 Task 7 fix round 1 (O-R11): turns that called a tool other
    // than `pass` acted, so their beat was not silent.
    let acted: Vec<&room_core::id::TurnId> = window
        .iter()
        .filter(|e| matches!(&e.body, EventKind::ToolCalled(c) if c.tool != "pass"))
        .filter_map(|e| e.turn_id.as_ref())
        .collect();
    let mut spoke: BTreeMap<String, u32> = BTreeMap::new();
    let mut silent = 0usize;
    // v2.1 Task 7 (A15): per beat, whether anyone spoke.
    let mut beats: BTreeMap<u32, bool> = BTreeMap::new();
    for e in &window {
        if let EventKind::TurnSpoken(t) = &e.body {
            let quiet = e.turn_id.as_ref().is_some_and(|id| passed.contains(&id))
                || crate::beat::is_silent_text(&t.text);
            let heard = beats.entry(e.round.unwrap_or(0)).or_default();
            if e.turn_id.as_ref().is_some_and(|id| acted.contains(&id)) {
                *heard = true;
            }
            if quiet {
                silent += 1;
                continue;
            }
            *heard = true;
            *spoke.entry(t.persona_id.to_string()).or_default() += 1;
        }
    }
    out.push_str("\n## Spoke\n\n");
    list(
        &mut out,
        &spoke
            .iter()
            .map(|(p, n)| format!("{p}: {n} turn{}", if *n == 1 { "" } else { "s" }))
            .collect::<Vec<_>>(),
    );

    // v2.1 Task 7 (A14, A15): one line, only when someone was silent, so
    // reports of rooms where everyone spoke stay as they were; then the
    // quiet end, derived from the log (the day's last two beats silent).
    if silent > 0 {
        let _ = writeln!(out, "\nSilent turns: {silent}");
    }
    let tail: Vec<(u32, bool)> = beats.iter().rev().take(2).map(|(b, h)| (*b, *h)).collect();
    if let [(last, false), (before, false)] = tail.as_slice() {
        let _ = writeln!(
            out,
            "The day ended quietly after beat {last}: beats {before} and {last} were silent."
        );
    }

    // Rewrote, with how far (the day's vitality row).
    let mut delta: BTreeMap<String, f64> = BTreeMap::new();
    for e in &window {
        if let EventKind::VitalityComputed(v) = &e.body {
            delta.insert(v.persona_id.to_string(), v.rewrite_delta.get());
        }
    }
    let rewrote: Vec<String> = window
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.version > 1 => {
                let how = delta
                    .get(v.persona_id.as_str())
                    .map_or("not computed".to_owned(), |d| format!("{d:.3}"));
                Some(format!(
                    "{} v{} → v{}, rewrite_delta {how} ({}, by {}/{} via {}): \"{}\"",
                    v.persona_id,
                    v.prev_version.unwrap_or(v.version - 1),
                    v.version,
                    name(&v.mutation),
                    name(&v.provenance.by.kind),
                    flat(&v.provenance.by.id),
                    flat(&v.provenance.by.via),
                    flat(&v.provenance.reason),
                ))
            }
            _ => None,
        })
        .collect();
    out.push_str("\n## Rewrote\n\n");
    list(&mut out, &rewrote);

    let pick = |f: &dyn Fn(&Event) -> Option<String>| -> Vec<String> {
        window.iter().filter_map(|e| f(e)).collect()
    };
    out.push_str("\n## Flagged\n\n");
    // fix/judge-sees-turns: each nominee's repetition, shown beside its
    // verdict (nominations without counted turns, older logs, show none).
    let repetition: BTreeMap<String, String> = window
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::StagnationNominated(n) => n.signal.turns.as_ref().map(|t| {
                (
                    n.persona_id.to_string(),
                    format!(
                        " (repetition {}%, {} of {} turns shown)",
                        crate::supervisor::percent(t),
                        t.shown,
                        t.total
                    ),
                )
            }),
            _ => None,
        })
        .collect();
    let rep =
        |p: &room_core::id::PersonaId| repetition.get(p.as_str()).cloned().unwrap_or_default();
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::StagnationFlagged(f) => {
                Some(format!("{}: stagnant for {} days", f.persona_id, f.days))
            }
            // v2 Task 4 (design v2 §5.4): a nomination, then the verdict.
            EventKind::StagnationNominated(n) => Some(format!(
                "{}: nominated, stagnant for {} days",
                n.persona_id, n.signal.days
            )),
            EventKind::SupervisorJudged(j) => Some(format!(
                "{}: judged {} by the supervisor{}: \"{}\"",
                j.persona_id,
                name(&j.verdict),
                rep(&j.persona_id),
                flat(&j.reason)
            )),
            EventKind::SupervisorFailed(f) => Some(format!(
                "{}: no verdict from the supervisor ({})",
                f.persona_id,
                flat(&f.reason)
            )),
            // v2 final fix wave (C1): not judged, the day's one retirement
            // was taken.
            EventKind::StagnationDeferred(d) => Some(format!(
                "{}: not judged today ({})",
                d.persona_id,
                flat(&d.reason)
            )),
            _ => None,
        }),
    );
    // v2 Task 4: one line, only when the rule nominated someone. Task 6's
    // `## Minds` section adds verdicts per persona model.
    let count = |f: &dyn Fn(&EventKind) -> bool| window.iter().filter(|e| f(&e.body)).count();
    let nominated = count(&|k| matches!(k, EventKind::StagnationNominated(_)));
    if nominated > 0 {
        let verdict = |v: SupervisorVerdict| {
            count(&|k| matches!(k, EventKind::SupervisorJudged(j) if j.verdict == v))
        };
        let _ = write!(
            out,
            "\nSupervisor: nominated {nominated}, stagnant {}, evolving {}, failed {}",
            verdict(SupervisorVerdict::Stagnant),
            verdict(SupervisorVerdict::Evolving),
            count(&|k| matches!(k, EventKind::SupervisorFailed(_)))
        );
        // v2 final fix wave (C1): shown only when the cap deferred someone.
        let deferred = count(&|k| matches!(k, EventKind::StagnationDeferred(_)));
        if deferred > 0 {
            let _ = write!(out, ", deferred {deferred}");
        }
        out.push('\n');
    }
    out.push_str("\n## Retired\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::PersonaRetired(r) => Some(format!("{}: {}", r.persona_id, flat(&r.reason))),
            _ => None,
        }),
    );
    out.push_str("\n## Born\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::PersonaBorn(b) => {
                let parents: Vec<&str> = b.parents.iter().map(|p| p.as_str()).collect();
                // v2 Task 5: a chosen child says so.
                let chosen = if b.origin.is_some() { ", chosen" } else { "" };
                Some(format!(
                    "{} \"{}\": {}, generation {}, parents [{}]{chosen}",
                    b.persona_id,
                    flat(&b.name),
                    name(&b.birth_kind),
                    b.generation,
                    parents.join(", ")
                ))
            }
            _ => None,
        }),
    );
    // v2 Task 5 (design v2 §5.7, D54): one line each, only when there was
    // a chosen birth or a lapsed mutual wish.
    let chosen = pick(&|e| match &e.body {
        EventKind::PersonaBorn(b) if b.origin.is_some() => {
            let parents: Vec<&str> = b.parents.iter().map(|p| p.as_str()).collect();
            Some(format!("{} → {}", parents.join(" + "), b.persona_id))
        }
        _ => None,
    });
    if !chosen.is_empty() {
        let _ = writeln!(
            out,
            "\nChosen births: {} ({})",
            chosen.len(),
            chosen.join("; ")
        );
    }
    let lapsed = pick(&|e| match &e.body {
        EventKind::ChildWishLapsed(l) => Some(format!("{} + {}: {}", l.a, l.b, flat(&l.reason))),
        _ => None,
    });
    if !lapsed.is_empty() {
        let _ = writeln!(
            out,
            "\nChosen wishes lapsed: {} ({})",
            lapsed.len(),
            lapsed.join("; ")
        );
    }
    // v3.1 Task 2: one line each, only when an invited newcomer came or
    // an invitation lapsed.
    let invites: std::collections::BTreeMap<String, String> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ActPassed(p) => Some((e.id.to_string(), p.vote_id.to_string())),
            _ => None,
        })
        .collect();
    let invited = pick(&|e| match &e.body {
        EventKind::PersonaBorn(b) => {
            let vote = invites.get(&e.caused_by.as_ref()?.to_string())?;
            Some(format!(
                "{}, invited by the room's vote {vote}",
                b.persona_id
            ))
        }
        _ => None,
    });
    if !invited.is_empty() {
        let _ = writeln!(
            out,
            "\nInvited newcomers: {} ({})",
            invited.len(),
            invited.join("; ")
        );
    }
    let uninvited = pick(&|e| match &e.body {
        EventKind::NewcomerLapsed(l) => Some(format!("{}: {}", l.vote_id, flat(&l.reason))),
        _ => None,
    });
    if !uninvited.is_empty() {
        let _ = writeln!(
            out,
            "\nInvitations lapsed: {} ({})",
            uninvited.len(),
            uninvited.join("; ")
        );
    }

    // v3 Task 5: the wealth section, only in a room with an `economy`.
    if let Some(section) = wealth_section(store, room, day)? {
        out.push_str(&section);
    }

    // v3.2: claims, jobs and the world desk, after the wealth.
    if let Some(section) = work_section(store, room, day)? {
        out.push_str(&section);
    }

    // v3 Task 11: the neighbours, right after the wealth.
    if let Some(section) = neighbours_section(store, room, day)? {
        out.push_str(&section);
    }

    // v4 Task 7 (design §11): what passed between this room and others.
    if let Some(section) = between_section(store, room, day)? {
        out.push_str(&section);
    }

    // v4 Task 4: a room that merged away lists what was in flight.
    if let Some(section) = merged_section(events) {
        out.push_str(&section);
    }

    // v2 Task 6 (design v2 §5.5, D46): the minds, after the count
    // sections. Only in a room with a pool or a gene, so reports of rooms
    // without either stay byte-identical.
    let pooled = config.as_ref().is_some_and(|c| c.pool.is_some());
    if let Some(section) = minds(events, &window, from, pooled) {
        out.push_str(&section);
    }

    // v2.2 Task 5 (G16): the traits, only in a room with a library whose
    // personas carry genes, so other reports stay byte-identical.
    if let Some(lib) = store.traits()
        && let Some(section) = traits(store, lib, room, events, &window, from, day)?
    {
        out.push_str(&section);
    }

    // Rule patches: applied; rejected and failed votes (system/rules,
    // chair); the population shortfall (system/evolution) on its own.
    out.push_str("\n## Rule patches\n\n### Applied\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::RuleApplied(r) => Some(format!(
                "{} {} → v{}: {} ({})",
                r.rule,
                r.from_version.map_or("new".to_owned(), |v| format!("v{v}")),
                r.to_version,
                flat(&r.value.to_string()),
                flat(&r.provenance.reason)
            )),
            _ => None,
        }),
    );
    let is_shortfall = |e: &Event| {
        matches!(&e.body, EventKind::RuleRejected(r) if r.rule == "population")
            && e.actor.id == EVOLUTION_ACTOR
    };
    let mut vote_rule: BTreeMap<String, String> = BTreeMap::new();
    // v3 Task 5: a typed act's vote is named by its act, not "?".
    let acts: BTreeMap<String, String> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ActProposed(a) => Some((a.vote_id.to_string(), act_label(&a.act))),
            // v3.2 Task 2: a room claim's vote is on the claim.
            EventKind::ClaimFiled(c) => c.vote_id.as_ref().map(|v| {
                (
                    v.to_string(),
                    format!("claim {}: {} asks {}", c.claim_id, e.actor.id, c.ask),
                )
            }),
            _ => None,
        })
        .collect();
    for e in events {
        // v2.1 Task 3 (A7): a norm proposal's vote is on the norm.
        if let EventKind::NormProposed(n) = &e.body {
            let what = match (&n.replaces, &n.repeal) {
                (_, Some(id)) => format!("repealing norm {}", flat(id)),
                (Some(id), None) => format!("a new wording of norm {}", flat(id)),
                (None, None) => "a new norm".to_owned(),
            };
            vote_rule.insert(n.proposal_id.to_string(), what);
        }
        if let EventKind::VoteCalled(v) = &e.body {
            if vote_rule.contains_key(v.vote_id.as_str()) {
                continue;
            }
            let what = match (&v.rule, &v.question) {
                (Some(rule), _) => rule.clone(),
                // v3 Task 5: an act proposal's vote is on its act.
                (None, None) if acts.contains_key(v.vote_id.as_str()) => {
                    acts[v.vote_id.as_str()].clone()
                }
                (None, Some(q)) => format!("question \"{}\"", flat(q)),
                _ => "?".to_owned(),
            };
            vote_rule.insert(v.vote_id.to_string(), what);
        }
    }
    out.push_str("\n### Rejected patches and failed votes\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::RuleRejected(r) if !is_shortfall(e) => {
                Some(format!("rejected {}: {}", flat(&r.rule), flat(&r.reason)))
            }
            EventKind::VoteClosed(v) if !v.passed => Some(format!(
                "{} on {} failed: yes {}, no {}, abstain {}",
                v.vote_id,
                vote_rule
                    .get(v.vote_id.as_str())
                    .map_or("?", String::as_str),
                v.yes,
                v.no,
                v.abstain
            )),
            _ => None,
        }),
    );
    out.push_str("\n### Population shortfall\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::RuleRejected(r) if is_shortfall(e) => Some(flat(&r.reason)),
            _ => None,
        }),
    );

    // v2.1 Task 3 (A7): one line, only when a norm vote had an outcome,
    // so reports of rooms without norms stay byte-identical.
    let count = |f: fn(&EventKind) -> bool| window.iter().filter(|e| f(&e.body)).count();
    let norms: Vec<String> = [
        ("passed", count(|k| matches!(k, EventKind::NormPassed(_)))),
        (
            "repealed",
            count(|k| matches!(k, EventKind::NormRepealed(_))),
        ),
        (
            "rejected",
            count(|k| matches!(k, EventKind::NormRejected(_))),
        ),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(what, n)| format!("{what}: {n}"))
    .collect();
    if !norms.is_empty() {
        let _ = writeln!(out, "\nNorms {}", norms.join("; "));
    }
    // v2.1 Task 4 (A8): how many whispers, a count only (the operator
    // reads them in the transcript); none, no line.
    let whispers = count(|k| matches!(k, EventKind::WhisperSent(_)));
    if whispers > 0 {
        let _ = writeln!(out, "\nWhispers: {whispers}");
    }
    // v2.2 Task 5b (G18): who gave the floor to whom, and who ran out of
    // voice; only in a room with the speaking allowance.
    if let Some(line) = trades(events, &window, from != day) {
        let _ = writeln!(out, "\n{line}");
    }

    // Reflection failures by reason, always all four. Distillation, blend
    // and mutation record their name as the reason; a failed reflection
    // records why it was refused, so any other reason is `reflect`.
    let mut failed: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for e in &window {
        if let EventKind::ReflectionFailed(f) = &e.body {
            let reason = FAILURE_REASONS[1..]
                .iter()
                .find(|r| **r == f.reason)
                .copied()
                .unwrap_or(FAILURE_REASONS[0]);
            failed
                .entry(reason)
                .or_default()
                .push(f.persona_id.to_string());
        }
    }
    out.push_str("\n## Reflection failures\n\n");
    for r in FAILURE_REASONS {
        let who = failed.get(r).cloned().unwrap_or_default();
        if who.is_empty() {
            let _ = writeln!(out, "- {r}: 0");
        } else {
            let _ = writeln!(out, "- {r}: {} ({})", who.len(), who.join(", "));
        }
    }
    // Reflect repair: relationship memories repaired instead of failing
    // their reflection. Only when there were any (older reports stay
    // byte-identical).
    let (mut named, mut downgraded) = (0usize, 0usize);
    for e in &window {
        if let EventKind::ToolResult(r) = &e.body
            && r.tool == REFLECT
            && let Some(list) = r.result.get("repaired").and_then(Value::as_array)
        {
            for x in list {
                match x.get("action").and_then(Value::as_str) {
                    Some(REPAIR_NAMED) => named += 1,
                    Some(REPAIR_DOWNGRADED) => downgraded += 1,
                    _ => {}
                }
            }
        }
    }
    if named + downgraded > 0 {
        let _ = writeln!(
            out,
            "- repaired: {} (named {named}, downgraded {downgraded})",
            named + downgraded
        );
    }
    // Token budget: replies cut off at their `max_tokens` and re-sent at a
    // larger budget, by model, and how many were still cut off. Only when
    // there were any (older reports stay byte-identical).
    if let Some(line) = escalations(&window) {
        out.push_str(&line);
    }

    // v1 Task 7 (design v1 §5.4 D29): the auditor's verdicts, quarantines
    // and failed calls of the window, in event order.
    let mut owner: BTreeMap<String, String> = BTreeMap::new();
    for e in events {
        if let EventKind::MemoryWritten(m) = &e.body {
            owner.insert(m.memory_id.to_string(), m.persona_id.to_string());
        }
    }
    let of = |id: &str| owner.get(id).map_or("?", String::as_str).to_owned();
    out.push_str("\n## Audit\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::MemoryAudited(a) => Some(format!(
                "{} ({}): {}: \"{}\"",
                a.memory_id,
                of(a.memory_id.as_str()),
                name(&a.verdict),
                flat(&a.reason)
            )),
            EventKind::MemoryQuarantined(q) => Some(match &q.via {
                None => format!("quarantined {} ({})", q.memory_id, of(q.memory_id.as_str())),
                Some(via) => format!(
                    "quarantined {} ({}), a copy of {via}",
                    q.memory_id,
                    of(q.memory_id.as_str())
                ),
            }),
            EventKind::AuditFailed(f) => {
                let ids: Vec<&str> = f.memory_ids.iter().map(|m| m.as_str()).collect();
                Some(format!(
                    "failed on [{}]: {}; they wait for next week",
                    ids.join(", "),
                    flat(&f.reason)
                ))
            }
            _ => None,
        }),
    );

    out.push_str("\n## Escape attempts\n\n");
    list(
        &mut out,
        &pick(&|e| match &e.body {
            EventKind::EscapeAttempt(a) => Some(format!(
                "{}: {} {} → {}",
                flat(&e.actor.id),
                flat(&a.attempt),
                flat(a.tool.as_deref().unwrap_or("-")),
                name(&a.result)
            )),
            _ => None,
        }),
    );

    // Searches.
    let (mut sent, mut failed_s, mut clamped) = (0u32, 0u32, 0u32);
    for e in &window {
        if let EventKind::ToolResult(r) = &e.body {
            if r.tool != room_tools::tools::WEB_SEARCH {
                continue;
            }
            if e.cost.is_some() {
                sent += 1;
            }
            match r.outcome {
                ToolOutcome::Failed => failed_s += 1,
                ToolOutcome::Clamped => clamped += 1,
                _ => {}
            }
        }
    }
    let _ = writeln!(
        out,
        "\n## Searches\n\n- sent: {sent} (failed: {failed_s}), clamped: {clamped}"
    );

    // Pending actions as of the cut, in request order.
    let mut pending: Vec<(String, String)> = vec![];
    for e in events {
        match &e.body {
            EventKind::ActionRequested(a) => {
                let subject = a
                    .payload
                    .get("subject")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                pending.push((
                    a.action_id.to_string(),
                    format!(
                        "{} {} from {}, day {}: \"{}\"",
                        a.action_id,
                        flat(&a.action_kind),
                        a.requested_by,
                        e.day.map_or("?".to_owned(), |d| d.to_string()),
                        flat(subject)
                    ),
                ));
            }
            EventKind::ActionApproved(a) => pending.retain(|(id, _)| id != a.action_id.as_str()),
            EventKind::ActionDenied(a) => pending.retain(|(id, _)| id != a.action_id.as_str()),
            _ => {}
        }
    }
    out.push_str("\n## Pending actions\n\n");
    list(
        &mut out,
        &pending.into_iter().map(|(_, l)| l).collect::<Vec<_>>(),
    );

    // Reply reaches requester; operator broadcast (2026-11-07): what
    // Mustafa wrote in the window, beside the actions; the section appears
    // only when he wrote something, so other reports are unchanged.
    let words: Vec<String> = window
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::HumanReplied(r) => Some(format!(
                "Mustafa replied to {} ({}): \"{}\"",
                r.persona_id,
                r.action_id,
                flat(&r.text)
            )),
            EventKind::OperatorSaid(s) => {
                Some(format!("Mustafa said to the room: \"{}\"", flat(&s.text)))
            }
            _ => None,
        })
        .collect();
    if !words.is_empty() {
        out.push_str("\n## From Mustafa\n\n");
        list(&mut out, &words);
    }

    // v1 Task 8 (D36): approved emails and their sends as of the cut; the
    // section appears once an email has been approved.
    let marker = store.upgrade_marker_seq()?.unwrap_or(0);
    let mut email: Vec<(String, String, String)> = vec![]; // (id, head, state)
    let mut asked: BTreeMap<String, String> = BTreeMap::new();
    for e in events {
        let set = |email: &mut Vec<(String, String, String)>, id: &str, state: String| {
            if let Some(row) = email.iter_mut().find(|r| r.0 == id) {
                row.2 = state;
            }
        };
        match &e.body {
            EventKind::ActionRequested(a) if a.action_kind == room_tools::gateway::EMAIL_USER => {
                asked.insert(a.action_id.to_string(), a.requested_by.to_string());
            }
            EventKind::ActionApproved(a) => {
                if let Some(by) = asked.get(a.action_id.as_str()) {
                    let state = if e.seq < marker {
                        "approved under v0; never sent (D36)".to_owned()
                    } else {
                        "approved, not sent yet".to_owned()
                    };
                    email.push((
                        a.action_id.to_string(),
                        format!("{} from {by}", a.action_id),
                        state,
                    ));
                }
            }
            EventKind::ActionSendStarted(a) => set(
                &mut email,
                a.action_id.as_str(),
                format!(
                    "unknown: sending started at {} and no outcome is recorded (the \
                     service stopped mid-send?); it is never resent",
                    e.ts
                ),
            ),
            EventKind::ActionSent(a) => set(
                &mut email,
                a.action_id.as_str(),
                format!("sent ({})", flat(&a.message_id)),
            ),
            EventKind::ActionSendFailed(a) => set(
                &mut email,
                a.action_id.as_str(),
                format!("failed: {}; not retried", flat(&a.error)),
            ),
            _ => {}
        }
    }
    if !email.is_empty() {
        out.push_str("\n## Email\n\n");
        list(
            &mut out,
            &email
                .into_iter()
                .map(|(_, head, state)| format!("{head}: {state}"))
                .collect::<Vec<_>>(),
        );
    }

    // Spend: the window's own, then the rolling windows the router checks.
    let (mut models, mut searches) = (0.0f64, 0.0f64);
    for e in &window {
        if let Some(c) = &e.cost {
            match &e.body {
                EventKind::ToolResult(_) => searches += c.usd.get(),
                _ => models += c.usd.get(),
            }
        }
    }
    let since = |ms: i64| {
        events
            .last()
            .and_then(|e| e.ts.checked_add_millis(-ms))
            .map(|t| t.to_rfc3339())
            .unwrap_or_default()
    };
    let day_spent = store.spent_between(&since(DAY_MS), last_seq)?;
    let week_spent = store.spent_between(&since(WEEK_MS), last_seq)?;
    let room_spent: f64 = events
        .iter()
        .filter_map(|e| e.cost.as_ref().map(|c| c.usd.get()))
        .sum();
    out.push_str("\n## Spend\n\n");
    let label = if from == day {
        format!("Day {day}")
    } else {
        format!("Days {from}–{day}")
    };
    let _ = writeln!(
        out,
        "- {label}: {} (models {}, searches {})",
        usd(models + searches),
        usd(models),
        usd(searches)
    );
    // v0 Task 12 fix round 1: the caps in force as of this report's cut
    // (room.started's, or the latest resume that recorded room.toml's);
    // still a pure read of the log.
    let in_force = match &config {
        Some(_) => Some(crate::engine::caps_in_force(store, room, Some(last_seq))?),
        None => None,
    };
    match (&config, in_force) {
        (Some(start), Some((c, since))) => {
            if let Some(seq) = since {
                let _ = writeln!(
                    out,
                    "- Caps in force since the resume at seq {seq} (room.toml changed): {}",
                    crate::engine::caps_change(&crate::engine::CapsInForce::of(start), &c)
                        .unwrap_or_else(|| "same as at start".into())
                );
            }
            let _ = writeln!(
                out,
                "- Rolling 24 h, all rooms: {} of the {} shared daily hard cap",
                usd(day_spent),
                cap_usd(c.caps.usd_per_day)
            );
            let _ = writeln!(
                out,
                "- Rolling 7 days, all rooms: {} of the {} weekly cap",
                usd(week_spent),
                cap_usd(c.caps.weekly_usd_cap)
            );
            // v1 Task 2 (D34): the per-room daily caps replace the
            // lifetime session cap.
            let _ = writeln!(
                out,
                "- This room so far: {}; its daily caps: soft {}, hard {}",
                usd(room_spent),
                cap_usd(c.cost_pressure_usd_per_day),
                cap_usd(c.caps.usd_per_room_day)
            );
        }
        _ => {
            let _ = writeln!(out, "- caps: not recorded");
        }
    }
    // v3 Task 6 (R15): the share in force that day.
    let share = window.iter().rev().find_map(|e| match &e.body {
        EventKind::BudgetShare(b) => Some(b),
        _ => None,
    });
    if let Some(b) = share {
        let _ = writeln!(
            out,
            "- Soft cap {} (split over {} rooms)",
            cap_usd(b.share_usd.get()),
            b.living_rooms
        );
    }
    Ok(out)
}

// v2.2 Task 5 (G16)
/// The longest atom text the `## Traits` section shows, in characters.
const ATOM_CHARS: usize = 60;

// v2.2 Task 5 (G16)
/// An atom as the report names it: `"<text, shortened>" (<source>,
/// <kind>)`; an id the library no longer holds is shown as itself.
fn atom_name(lib: &TraitLibrary, id: &str) -> String {
    match lib.get(id) {
        Some(a) => {
            let text = one_line(&a.text);
            let short: String = if text.chars().count() > ATOM_CHARS {
                let mut t: String = text.chars().take(ATOM_CHARS - 1).collect();
                t.push('…');
                t
            } else {
                text
            };
            format!(
                "\"{short}\" ({}, {})",
                flat(&a.source.name),
                a.kind.as_str()
            )
        }
        None => format!("{} (not in the library)", flat(id)),
    }
}

// v2.2 Task 5b (design v2.2 G18)
/// The `Trades:` line: every `floor.given` of the window (`<from> gave the
/// floor to <to> (beat B)`), then everyone who ran out of voice
/// (`floor.spent`). `None` in a room that never had `speak_beats` (older
/// reports stay byte-identical). With a window longer than a day, each
/// entry names its day too. Final review: personas by name, as the
/// transcript names them (the name they were born with); the id follows in
/// parentheses only when two living personas share that name.
fn trades(events: &[Event], window: &[&Event], days: bool) -> Option<String> {
    let has = events
        .iter()
        .any(|e| matches!(&e.body, EventKind::RuleApplied(r) if r.rule == crate::allowance::RULE));
    if !has {
        return None;
    }
    let at = |e: &Event| match (days, e.day, e.round) {
        (true, Some(d), Some(r)) => format!("day {d}, beat {r}"),
        (_, _, Some(r)) => format!("beat {r}"),
        _ => "beat ?".to_owned(),
    };
    let mut names: BTreeMap<&str, &str> = BTreeMap::new();
    let mut living: BTreeSet<&str> = BTreeSet::new();
    for e in events {
        match &e.body {
            EventKind::PersonaBorn(b) => {
                names.insert(b.persona_id.as_str(), b.name.as_str());
                living.insert(b.persona_id.as_str());
            }
            EventKind::PersonaRetired(r) => {
                living.remove(r.persona_id.as_str());
            }
            _ => {}
        }
    }
    let shared = |name: &str| {
        living
            .iter()
            .filter(|id| names.get(*id) == Some(&name))
            .count()
            > 1
    };
    let who = |id: &room_core::id::PersonaId| -> String {
        match names.get(id.as_str()) {
            Some(n) if shared(n) => format!("{} ({})", flat(n), flat(id.as_str())),
            Some(n) => flat(n),
            None => flat(id.as_str()),
        }
    };
    let mut gave = vec![];
    let mut spent = vec![];
    for e in window {
        match &e.body {
            EventKind::FloorGiven(g) => gave.push(format!(
                "{} gave the floor to {} ({})",
                who(&g.from),
                who(&g.to),
                at(e)
            )),
            EventKind::FloorSpent(s) => {
                spent.push(format!("{} ({})", who(&s.persona_id), at(e)));
            }
            _ => {}
        }
    }
    let gave = if gave.is_empty() {
        "nobody gave the floor".to_owned()
    } else {
        gave.join("; ")
    };
    let spent = if spent.is_empty() {
        "nobody".to_owned()
    } else {
        spent.join(", ")
    };
    Some(format!("Trades: {gave}. No voice left: {spent}."))
}

// v2.2 Task 5 (G16)
/// `## Traits`, for Mustafa (source names and ids are fine here; prompts
/// never see them, G15). `None` when no persona of the log up to the cut
/// carries genes. Everything but the strengths is read from `events` (the
/// log up to the cut); the strengths from the store's fold of the room's
/// events through day `day` (one fold for a one-day window, two for a
/// longer one), so rendering again later gives the same bytes.
///
/// - atoms alive: distinct atoms carried by living personas, split into
///   those some living persona expresses and those only carried hidden;
/// - strength changes of the window: net changes only (an atom that rose
///   and fell back is left out), by atom id;
/// - the five most-spread atoms by living carriers (ties: more expressed,
///   then id), with expressed and hidden carriers apart;
/// - sources by their share of the living personas' expressed traits;
/// - recessives that resurfaced in the window's births
///   ([`crate::genotype::resurfaced`]);
/// - the window's mutations.
fn traits(
    store: &Store,
    lib: &TraitLibrary,
    room: &RoomId,
    events: &[Event],
    window: &[&Event],
    from: u32,
    day: u32,
) -> Result<Option<String>, EngineError> {
    let mut genes: BTreeMap<String, (Genotype, Expressed)> = BTreeMap::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut living: BTreeSet<String> = BTreeSet::new();
    for e in events {
        match &e.body {
            EventKind::PersonaBorn(b) => {
                let id = b.persona_id.to_string();
                names.insert(id.clone(), b.name.clone());
                living.insert(id.clone());
                if let (Some(g), Some(x)) = (&b.genotype, &b.expressed) {
                    genes.insert(id, (g.clone(), x.clone()));
                }
            }
            EventKind::PersonaGenotypeRecorded(r) => {
                genes.insert(
                    r.persona_id.to_string(),
                    (r.genotype.clone(), r.expressed.clone()),
                );
            }
            EventKind::PersonaRetired(r) => {
                living.remove(r.persona_id.as_str());
            }
            _ => {}
        }
    }
    if genes.is_empty() {
        return Ok(None);
    }
    let who = |id: &str| -> String {
        match names.get(id) {
            Some(n) => format!("{} ({id})", flat(n)),
            None => flat(id),
        }
    };
    let mut out = String::from("\n## Traits\n\n");

    // Per atom: (expressed carriers, hidden carriers) among the living.
    let mut spread: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    let mut by_source: BTreeMap<String, u32> = BTreeMap::new();
    let mut expressed_total = 0u32;
    let carrying: Vec<&(Genotype, Expressed)> =
        living.iter().filter_map(|p| genes.get(p)).collect();
    for (g, x) in &carrying {
        let shown: BTreeSet<&str> = x.values().map(String::as_str).collect();
        let carried: BTreeSet<&str> = g.values().flatten().map(String::as_str).collect();
        for atom in carried.union(&shown) {
            let e = spread.entry(atom).or_default();
            if shown.contains(atom) {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        }
        for atom in x.values() {
            expressed_total += 1;
            let source = lib
                .get(atom)
                .map_or_else(|| "not in the library".to_owned(), |a| flat(&a.source.name));
            *by_source.entry(source).or_default() += 1;
        }
    }
    let shown = spread.values().filter(|(x, _)| *x > 0).count();
    let _ = writeln!(
        out,
        "Atoms alive: {} ({shown} expressed, {} only hidden) in {} living persona{} with genes",
        spread.len(),
        spread.len() - shown,
        carrying.len(),
        if carrying.len() == 1 { "" } else { "s" }
    );

    // Strength changes: net, over the window.
    let changes: Vec<(String, f64, f64)> = if from == day {
        store
            .trait_strength_changes(room, lib, day)?
            .into_iter()
            .map(|c| (c.atom_id, c.from, c.to))
            .collect()
    } else {
        let before = store.trait_strengths_as_of(room, lib, StrengthAsOf::ThroughDay(from - 1))?;
        let after = store.trait_strengths_as_of(room, lib, StrengthAsOf::ThroughDay(day))?;
        after
            .into_iter()
            .map(|(id, to)| {
                let f = before.get(&id).copied().unwrap_or(to);
                (id, f, to)
            })
            .collect()
    };
    out.push_str("\n### Strength changes\n\n");
    list(
        &mut out,
        &changes
            .iter()
            .filter(|(_, f, t)| format!("{f:.2}") != format!("{t:.2}"))
            .map(|(id, f, t)| format!("{}: {f:.2} → {t:.2}", atom_name(lib, id)))
            .collect::<Vec<_>>(),
    );

    let mut top: Vec<(&str, (u32, u32))> = spread.iter().map(|(a, n)| (*a, *n)).collect();
    top.sort_by(|(a, (ax, ah)), (b, (bx, bh))| {
        (bx + bh).cmp(&(ax + ah)).then(bx.cmp(ax)).then(a.cmp(b))
    });
    out.push_str("\n### Most spread\n\n");
    list(
        &mut out,
        &top.iter()
            .take(5)
            .map(|(a, (x, h))| {
                format!(
                    "{}: {} carrier{} ({x} expressed, {h} hidden)",
                    atom_name(lib, a),
                    x + h,
                    if x + h == 1 { "" } else { "s" }
                )
            })
            .collect::<Vec<_>>(),
    );

    let mut sources: Vec<(String, u32)> = by_source.into_iter().collect();
    sources.sort_by(|(a, x), (b, y)| y.cmp(x).then(a.cmp(b)));
    let _ = writeln!(
        out,
        "\n### Sources by living share\n\nShare of the {expressed_total} expressed traits of \
         the living (hidden alleles not counted).\n"
    );
    list(
        &mut out,
        &sources
            .iter()
            .map(|(s, n)| {
                let pct = f64::from(*n) * 100.0 / f64::from(expressed_total.max(1));
                format!("{s}: {n} ({pct:.0}%)")
            })
            .collect::<Vec<_>>(),
    );

    let births: Vec<&room_core::kinds::PersonaBorn> = window
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some(b),
            _ => None,
        })
        .collect();
    let mut back = vec![];
    for b in &births {
        for r in crate::genotype::resurfaced(events, &b.persona_id) {
            let source = lib
                .get(&r.atom)
                .map_or_else(|| flat(&r.atom), |a| flat(&a.source.name));
            back.push(format!(
                "{source}'s {} came back in {} from grandparent {}, hidden in parent {}: {}",
                r.kind.as_str(),
                who(b.persona_id.as_str()),
                who(r.grandparent.as_str()),
                who(r.parent.as_str()),
                atom_name(lib, &r.atom)
            ));
        }
    }
    out.push_str("\n### Resurfaced\n\n");
    list(&mut out, &back);

    out.push_str("\n### Mutations\n\n");
    list(
        &mut out,
        &births
            .iter()
            .filter_map(|b| {
                let m = b.mutation.as_ref()?;
                Some(format!(
                    "{}: {} → {}",
                    who(b.persona_id.as_str()),
                    atom_name(lib, &m.from),
                    atom_name(lib, &m.to)
                ))
            })
            .collect::<Vec<_>>(),
    );
    Ok(Some(out))
}

// v2 Task 6 (design v2 §5.5, D46)
/// A model as the report names it: `<provider>/<model>`.
fn model_name(m: &room_core::config::ModelRef) -> String {
    format!("{}/{}", flat(&m.provider), flat(&m.model))
}

/// `"<model> n (a, b); …"` of `(model, persona)` pairs, by model; `none`
/// when empty.
fn per_model(pairs: &[(String, String)]) -> String {
    let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (m, p) in pairs {
        by.entry(m.as_str()).or_default().push(p.as_str());
    }
    if by.is_empty() {
        return "none".to_owned();
    }
    by.into_iter()
        .map(|(m, mut ps)| {
            ps.sort_unstable();
            format!("{m} {} ({})", ps.len(), ps.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

// v2 Task 6 (design v2 §5.5, D46; §5.4 bias guard)
/// `## Minds`: each persona's model, shown only to the operator. `None`
/// when the room has no pool and no persona has a gene (as of the cut).
///
/// - living personas per model, as of the cut;
/// - births and retirements of the window per model;
/// - the window's gene origins (a report whose window starts on day 1
///   counts the day-1 cast, born before any day);
/// - fallbacks in force as of the cut, and the window's switches;
/// - the window's spend per model that answered;
/// - the window's supervisor verdicts per judged persona's model.
fn minds(events: &[Event], window: &[&Event], from: u32, pooled: bool) -> Option<String> {
    use room_core::kinds::{BirthOrigin, ModelOrigin};
    const NO_GENE: &str = "no gene";
    let mut gene: BTreeMap<String, String> = BTreeMap::new();
    let mut living: BTreeMap<String, ()> = BTreeMap::new();
    let mut fallback: BTreeMap<String, String> = BTreeMap::new();
    for e in events {
        match &e.body {
            EventKind::PersonaBorn(b) => {
                living.insert(b.persona_id.to_string(), ());
                if let Some(m) = &b.model {
                    gene.insert(b.persona_id.to_string(), model_name(m));
                }
            }
            EventKind::PersonaGeneRecorded(r) => {
                gene.insert(r.persona_id.to_string(), model_name(&r.model));
            }
            EventKind::PersonaRetired(r) => {
                living.remove(r.persona_id.as_str());
            }
            EventKind::PersonaModelFallback(f) => {
                fallback.insert(
                    f.persona_id.to_string(),
                    format!(
                        "{}: {} → {} ({})",
                        f.persona_id,
                        model_name(&f.gene),
                        model_name(&f.using),
                        flat(&f.reason)
                    ),
                );
            }
            EventKind::PersonaModelRestored(r) => {
                fallback.remove(r.persona_id.as_str());
            }
            _ => {}
        }
    }
    if !pooled && gene.is_empty() {
        return None;
    }
    let of = |p: &str| gene.get(p).cloned().unwrap_or_else(|| NO_GENE.to_owned());
    let pair = |p: &str| (of(p), p.to_owned());
    let born: Vec<&Event> = events
        .iter()
        .filter(|e| {
            matches!(e.body, EventKind::PersonaBorn(_))
                && match e.day {
                    Some(d) => window.iter().any(|w| w.id == e.id) || (from == 1 && d == 0),
                    None => from == 1,
                }
        })
        .collect();
    // In this order; `chosen` counts chosen births (whose gene is also
    // `inherited` or `mutated`).
    let mut origins: Vec<(&str, u32)> = [
        "drawn",
        "inherited",
        "mutated",
        "cloned",
        "immigrant",
        "chosen",
    ]
    .into_iter()
    .map(|k| (k, 0))
    .collect();
    let mut bump = |k: &str| {
        if let Some(o) = origins.iter_mut().find(|o| o.0 == k) {
            o.1 += 1;
        }
    };
    let mut born_pairs = vec![];
    for e in &born {
        let EventKind::PersonaBorn(b) = &e.body else {
            continue;
        };
        born_pairs.push(pair(b.persona_id.as_str()));
        let kind = match &b.model_origin {
            Some(ModelOrigin::Drawn) => Some("drawn"),
            Some(ModelOrigin::Inherited { .. }) => Some("inherited"),
            Some(ModelOrigin::Mutated) => Some("mutated"),
            Some(ModelOrigin::Cloned) => Some("cloned"),
            Some(ModelOrigin::Immigrant) => Some("immigrant"),
            None => None,
        };
        if let Some(k) = kind {
            bump(k);
        }
        if b.origin == Some(BirthOrigin::Chosen) {
            bump("chosen");
        }
    }
    let recorded = window
        .iter()
        .filter(|e| matches!(e.body, EventKind::PersonaGeneRecorded(_)))
        .count();
    let retired: Vec<(String, String)> = window
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaRetired(r) => Some(pair(r.persona_id.as_str())),
            _ => None,
        })
        .collect();
    let living: Vec<(String, String)> = living.keys().map(|p| pair(p)).collect();
    let switched = |f: &dyn Fn(&EventKind) -> bool| window.iter().filter(|e| f(&e.body)).count();
    let mut spend: BTreeMap<String, (f64, u32)> = BTreeMap::new();
    for e in window {
        if let (EventKind::ModelResponse(r), Some(c)) = (&e.body, &e.cost) {
            let s = spend
                .entry(format!("{}/{}", flat(&r.provider), flat(&r.model)))
                .or_default();
            s.0 += c.usd.get();
            s.1 += 1;
        }
    }
    let mut verdicts: BTreeMap<String, [u32; 3]> = BTreeMap::new();
    for e in window {
        let (p, i) = match &e.body {
            EventKind::SupervisorJudged(j) => (
                j.persona_id.as_str(),
                match j.verdict {
                    SupervisorVerdict::Stagnant => 0,
                    SupervisorVerdict::Evolving => 1,
                },
            ),
            EventKind::SupervisorFailed(f) => (f.persona_id.as_str(), 2),
            _ => continue,
        };
        verdicts.entry(of(p)).or_default()[i] += 1;
    }

    let mut out = String::from(
        "\n## Minds\n\nEach persona's model is a hidden trait: no prompt names it (D46). \
         Shown here only.\n\n",
    );
    let _ = writeln!(out, "- living: {}", per_model(&living));
    let _ = writeln!(out, "- born: {}", per_model(&born_pairs));
    let _ = writeln!(out, "- retired: {}", per_model(&retired));
    let mut line: Vec<String> = origins.iter().map(|(k, n)| format!("{k} {n}")).collect();
    if recorded > 0 {
        line.push(format!("recorded at upgrade {recorded}"));
    }
    let _ = writeln!(out, "- gene origins: {}", line.join(", "));
    let now: Vec<String> = fallback.into_values().collect();
    let _ = writeln!(
        out,
        "- on fallback now: {}",
        if now.is_empty() {
            "none".to_owned()
        } else {
            now.join("; ")
        }
    );
    let _ = writeln!(
        out,
        "- switches: fallback {}, restored {}",
        switched(&|k| matches!(k, EventKind::PersonaModelFallback(_))),
        switched(&|k| matches!(k, EventKind::PersonaModelRestored(_)))
    );
    let _ = writeln!(
        out,
        "- spend: {}",
        if spend.is_empty() {
            "none".to_owned()
        } else {
            spend
                .iter()
                .map(|(m, (usd_, n))| {
                    format!(
                        "{m} {} ({n} call{})",
                        usd(*usd_),
                        if *n == 1 { "" } else { "s" }
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        }
    );
    let _ = writeln!(
        out,
        "- supervisor verdicts by the judged persona's model: {}",
        if verdicts.is_empty() {
            "none".to_owned()
        } else {
            verdicts
                .iter()
                .map(|(m, [s, e, f])| format!("{m} stagnant {s}, evolving {e}, failed {f}"))
                .collect::<Vec<_>>()
                .join("; ")
        }
    );
    Some(out)
}

// Chronicler
/// `## The day in plain words`, from the window's `chronicle.written`
/// (rendered as readable Markdown) or `chronicle.failed` (one line), in
/// day order; `None` when the window has neither (the chronicler was off).
/// `days` labels each day's story (a window of several days).
///
/// Chronicle backfill: the stories are taken from the whole log (`all`),
/// by their payload's day, one per day: its `chronicle.written`, else its
/// latest `chronicle.failed`. A log the chronicler wrote at each day's end
/// has at most one per day, in day order, so its reports are unchanged.
/// Persona names come from `events` (the log up to the report's cut).
fn plain_words(
    all: &[Event],
    events: &[Event],
    window: std::ops::RangeInclusive<u32>,
    days: bool,
) -> Option<String> {
    let mut told: BTreeMap<u32, &Event> = BTreeMap::new();
    for e in all {
        match &e.body {
            EventKind::ChronicleWritten(c) if window.contains(&c.day) => {
                told.insert(c.day, e);
            }
            EventKind::ChronicleFailed(f) if window.contains(&f.day) => {
                let written = told
                    .get(&f.day)
                    .is_some_and(|w| matches!(w.body, EventKind::ChronicleWritten(_)));
                if !written {
                    told.insert(f.day, e);
                }
            }
            _ => {}
        }
    }
    let window: Vec<&Event> = told.into_values().collect();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for e in events {
        if let EventKind::PersonaBorn(b) = &e.body {
            names.insert(b.persona_id.to_string(), flat(&b.name));
        }
    }
    let name = |v: &Value| -> String {
        let id = v.as_str().unwrap_or("?");
        names.get(id).cloned().unwrap_or_else(|| flat(id))
    };
    let s = |v: &Value| flat(v.as_str().unwrap_or(""));
    let items = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    let mut any = false;
    for e in window {
        let (day, body) = match &e.body {
            EventKind::ChronicleWritten(c) => (c.day, Some(&c.chronicle)),
            EventKind::ChronicleFailed(f) => {
                if !any {
                    out.push_str("\n## The day in plain words\n\n");
                }
                any = true;
                let label = if days {
                    format!("Day {}: t", f.day)
                } else {
                    "T".to_owned()
                };
                let _ = writeln!(
                    out,
                    "{label}he chronicler could not write this day's story ({}); the counts \
                     below are complete.",
                    flat(&f.reason)
                );
                continue;
            }
            _ => continue,
        };
        let Some(c) = body else { continue };
        if !any {
            out.push_str("\n## The day in plain words\n\n");
            out.push_str(
                "Told by the chronicler, one model call over the day's transcript. Quotes are \
                 checked word for word against what was said.\n\n",
            );
        }
        any = true;
        if days {
            let _ = writeln!(out, "### Day {day}\n");
        }
        let _ = writeln!(out, "**{}**\n", s(&c["headline"]));
        let mut part = |title: &str, lines: Vec<String>| {
            let _ = writeln!(out, "{title}\n");
            list(&mut out, &lines);
            out.push('\n');
        };
        part(
            "What they talked about:",
            items(&c["topics"])
                .iter()
                .map(|t| format!("**{}**: {}", s(&t["topic"]), s(&t["summary"])))
                .collect(),
        );
        part(
            "Who stood where:",
            items(&c["positions"])
                .iter()
                .map(|p| {
                    let who = format!("{} ({})", name(&p["persona_id"]), s(&p["persona_id"]));
                    let mut l = format!("{who}: {}", s(&p["stance"]));
                    if p["changed_mind"] == Value::Bool(true) {
                        let from_to = match (p.get("from"), p.get("to")) {
                            (Some(f), Some(t)) => format!(": from \"{}\" to \"{}\"", s(f), s(t)),
                            (None, Some(t)) => format!(": now \"{}\"", s(t)),
                            (Some(f), None) => format!(": no longer \"{}\"", s(f)),
                            (None, None) => String::new(),
                        };
                        let _ = write!(l, " (changed their mind{from_to})");
                    }
                    l
                })
                .collect(),
        );
        part(
            "How they behaved:",
            items(&c["behaviours"])
                .iter()
                .map(|b| format!("{}: {}", name(&b["persona_id"]), s(&b["role_played"])))
                .collect(),
        );
        part(
            "Turning points:",
            items(&c["turning_points"])
                .iter()
                .map(|t| {
                    format!(
                        "{} {} said: \"{}\"",
                        s(&t["what"]),
                        name(&t["persona_id"]),
                        s(&t["quote"])
                    )
                })
                .collect(),
        );
        part(
            "What the room invented:",
            items(&c["inventions"]).iter().map(s).collect(),
        );
        part(
            "Identity drift:",
            items(&c["identity_drift"])
                .iter()
                .map(|d| format!("{}: {}", name(&d["persona_id"]), s(&d["direction"])))
                .collect(),
        );
        part(
            "What to watch next:",
            items(&c["watch_next"]).iter().map(s).collect(),
        );
        // Trailing blank line of the last part is the section's end.
        out.pop();
    }
    any.then_some(out)
}

// Token budget
/// `- token budget escalations: N (<provider>/<model> n, …, still cut off
/// M)` for the window's escalated calls (`model.request` with
/// `retry_reason = "truncated"`, one per cut-off reply they are
/// `caused_by`), or `None` when there were none. "Still cut off": the
/// escalated attempt's reply was cut off too (OpenAI-compatible
/// `finish_reason: "length"`, Anthropic `stop_reason: "max_tokens"`).
fn escalations(window: &[&Event]) -> Option<String> {
    let mut raw_of: BTreeMap<&str, &str> = BTreeMap::new();
    for e in window {
        if let (EventKind::ModelResponse(r), Some(c)) = (&e.body, &e.caused_by) {
            raw_of.insert(c.as_str(), r.raw.as_str());
        }
    }
    // Cut-off reply → (model, whether its escalation was cut off too).
    let mut calls: BTreeMap<&str, (String, bool)> = BTreeMap::new();
    for e in window {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        if r.retry_reason.as_deref() != Some(room_llm::RETRY_TRUNCATED) {
            continue;
        }
        let Some(cause) = &e.caused_by else {
            continue;
        };
        let cut = raw_of.get(e.id.as_str()).is_some_and(|raw| cut_off(raw));
        calls.insert(cause.as_str(), (format!("{}/{}", r.provider, r.model), cut));
    }
    if calls.is_empty() {
        return None;
    }
    let mut by_model: BTreeMap<&str, u32> = BTreeMap::new();
    for (model, _) in calls.values() {
        *by_model.entry(model.as_str()).or_default() += 1;
    }
    let models: Vec<String> = by_model.iter().map(|(m, n)| format!("{m} {n}")).collect();
    let still = calls.values().filter(|(_, cut)| *cut).count();
    Some(format!(
        "- token budget escalations: {} ({}, still cut off {still})\n",
        calls.len(),
        models.join(", ")
    ))
}

/// Whether a recorded response body says the reply was cut off.
fn cut_off(raw: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    v.pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length")
        || v.get("stop_reason").and_then(Value::as_str) == Some("max_tokens")
}

// v3 Task 5
/// A short label for an act proposal, for the report's vote lines.
fn act_label(act: &room_core::kinds::Act) -> String {
    use room_core::kinds::Act;
    match act {
        Act::SendEnvoy { persona, to_room } => format!("act: send {persona} to {to_room}"),
        Act::Admit { petition } => format!("act: admit petition {}", flat(petition)),
        Act::Tax { rate, from, to } => {
            format!("act: tax {} of {} to {}", rate.get(), name(from), name(to))
        }
        Act::Fine {
            persona, amount, ..
        } => format!("act: fine {persona} {amount}"),
        Act::SpendTreasury { to, amount, .. } => {
            format!("act: pay {to} {amount} from the treasury")
        }
        Act::InviteNewcomer {} => "act: invite a newcomer".to_owned(), // v3.1 Task 2
        // v3.2 Task 3
        Act::PostJob { title, price } => format!("act: post job \"{}\" for {price}", flat(title)),
        Act::AwardJob { job, to } => format!("act: award {} to {to}", flat(job)),
        Act::CancelJob { job } => format!("act: cancel {}", flat(job)),
        // v4 Task 1
        Act::OpenTies { room } => format!("act: offer ties to {room}"),
        Act::CloseTies { room } => format!("act: close ties with {room}"),
        Act::PayRoom { room, amount, .. } => format!("act: pay {room} {amount} from the treasury"),
        Act::Merge { room } => format!("act: merge with {room}"),
        Act::Endow { founding, amount } => format!("act: endow {founding} with {amount} coins"), // v4 Task 7
    }
}

// v3 Task 5
/// The Gini coefficient of `xs` (negatives as 0), 0 for none or all zero.
pub fn gini(xs: &[i64]) -> f64 {
    let mut v: Vec<f64> = xs.iter().map(|x| (*x).max(0) as f64).collect();
    let n = v.len() as f64;
    let sum: f64 = v.iter().sum();
    if v.is_empty() || sum <= 0.0 {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    let weighted: f64 = v
        .iter()
        .enumerate()
        .map(|(i, x)| (i as f64 + 1.0) * x)
        .sum();
    (2.0 * weighted) / (n * sum) - (n + 1.0) / n
}

// v3 Task 5
// v3.2 Tasks 2-4
/// `## Work and world` for `day`: work claims filed and settled, jobs
/// posted, awarded and cancelled, and the world desk's events, from the
/// log only (code-written). `None` when the day had none, so older reports
/// stay byte-identical.
pub fn work_section(store: &Store, room: &RoomId, day: u32) -> Result<Option<String>, EngineError> {
    use room_core::kinds::ClaimTo;
    let end_seq = store.day_ended_seq(room, day)?.unwrap_or(i64::MAX);
    let lo_seq = if day > 1 {
        store.day_ended_seq(room, day - 1)?.unwrap_or(0)
    } else {
        0
    };
    let events: Vec<Event> = store
        .society_events(
            &[
                "claim.filed",
                "claim.settled",
                "job.posted",
                "job.awarded",
                "job.cancelled",
                "world.profit",
                "world.loss",
                "world.cost",
            ],
            Some(room),
        )?
        .into_iter()
        .filter(|e| i64::try_from(e.seq).is_ok_and(|s| s > lo_seq && s < end_seq))
        .collect();
    if events.is_empty() {
        return Ok(None);
    }
    let pname = |id: &room_core::id::PersonaId| {
        store
            .persona_row(room, id)
            .ok()
            .flatten()
            .map_or_else(|| id.to_string(), |r| flat(&r.name))
    };
    let mut out = String::from("\n## Work and world\n\n");
    for e in &events {
        let line = match &e.body {
            EventKind::ClaimFiled(c) => format!(
                "Claim {} by {} to the {}, asking {}: {} (where: {})",
                c.claim_id,
                pname(&room_core::id::PersonaId::new(e.actor.id.as_str())),
                match c.to {
                    ClaimTo::Room => "room",
                    ClaimTo::World => "world",
                },
                c.ask,
                flat(&c.what),
                flat(&c.pointer)
            ),
            EventKind::ClaimSettled(c) if c.to == ClaimTo::Room => {
                crate::claims::settled_text(&pname(&c.claimant), c)
            }
            EventKind::JobPosted(j) => format!(
                "Job {} posted (vote {}): \"{}\" pays {}",
                j.job_id,
                j.vote_id,
                flat(&j.title),
                j.price
            ),
            EventKind::JobAwarded(j) => format!(
                "Job {} awarded to {} (vote {}): {} coins from the treasury",
                j.job_id,
                pname(&j.to),
                j.vote_id,
                j.price
            ),
            EventKind::JobCancelled(j) => {
                format!("Job {} cancelled (vote {})", j.job_id, j.vote_id)
            }
            _ => match crate::world::line(e, None, &|p| pname(p)) {
                Some(l) => l,
                None => continue,
            },
        };
        let _ = writeln!(out, "- {line}");
    }
    Ok(Some(out))
}

/// `## Wealth` for `day`, from the log and the ledger only; `None` in a
/// room without an `economy` rule (so older reports stay byte-identical).
pub fn wealth_section(
    store: &Store,
    room: &RoomId,
    day: u32,
) -> Result<Option<String>, EngineError> {
    if store
        .current_rule(room, crate::wealth::ECONOMY_RULE)?
        .is_none()
    {
        return Ok(None);
    }
    let end_seq = store.day_ended_seq(room, day)?.unwrap_or(i64::MAX);
    // The day's rows and events are those recorded after the previous
    // `day.ended` and before this one's.
    let lo_seq = if day > 1 {
        store.day_ended_seq(room, day - 1)?.unwrap_or(0)
    } else {
        0
    };
    let balances = store.balances_before(room, end_seq)?;
    let retired = store.retired_personas(room)?;
    let gone: BTreeSet<String> = retired
        .iter()
        .filter(|r| r.day < day)
        .map(|r| r.persona_id.to_string())
        .collect();
    let change: BTreeMap<String, i64> = store
        .ledger_rows(room, None)?
        .into_iter()
        .filter(|r| r.event_seq > lo_seq && r.event_seq < end_seq) // v3 Task 11
        .fold(BTreeMap::new(), |mut m, r| {
            *m.entry(r.account).or_default() += r.delta;
            m
        });
    // v3 Task 11: nothing recorded at or after the day's `day.ended` (a
    // guest's payment can land in this log late, under this day), so the
    // section renders the same later.
    let before_end = |e: &Event| i64::try_from(e.seq).is_ok_and(|s| s < end_seq);
    let on_day = |kinds: &[&str]| -> Result<Vec<Event>, room_store::StoreError> {
        Ok(store
            .society_events(kinds, Some(room))?
            .into_iter()
            .filter(|e| before_end(e) && i64::try_from(e.seq).is_ok_and(|s| s > lo_seq))
            .collect())
    };
    let pname = |id: &str| {
        store
            .persona_row(room, &room_core::id::PersonaId::new(id))
            .ok()
            .flatten()
            .map_or_else(String::new, |r| flat(&r.name))
    };
    let mut out = String::from("\n## Wealth\n\n");
    out.push_str("| Persona | Id | Coins | Change today |\n|---|---|---|---|\n");
    let mut residents: Vec<(String, i64)> = vec![];
    for (account, coins) in &balances {
        let Some(id) = account.strip_prefix("p:") else {
            continue;
        };
        if gone.contains(id) {
            continue;
        }
        residents.push((id.to_owned(), *coins));
        let _ = writeln!(
            out,
            "| {} | {id} | {coins} | {:+} |",
            pname(id),
            change.get(account).copied().unwrap_or(0)
        );
    }
    let treasury = balances.get("treasury").copied().unwrap_or(0);
    let _ = writeln!(out, "\nTreasury: {treasury}.");
    let coins: Vec<i64> = residents.iter().map(|(_, c)| *c).collect();
    let _ = writeln!(out, "\nGini of residents' balances: {:.3}", gini(&coins));

    out.push_str("\n### Biggest transfers\n\n");
    let mut paid: Vec<(u32, String)> = on_day(&["wealth.paid"])?
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthPaid(p) => Some((
                p.amount,
                format!(
                    "{} → {}: {} coins ({})",
                    acct(&p.from),
                    acct(&p.to),
                    p.amount,
                    flat(&p.memo)
                ),
            )),
            _ => None,
        })
        .collect();
    paid.sort_by_key(|a| std::cmp::Reverse(a.0));
    let top: Vec<String> = paid.into_iter().take(3).map(|(_, l)| l).collect();
    list(&mut out, &top);

    // Loans: made up to the end of the day, not repaid by then.
    let loans: Vec<_> = store
        .events_up_to_day(room, &["loan.made", "loan.repaid"], day)?
        .into_iter()
        .filter(&before_end) // v3 Task 11
        .collect();
    // v4 Task 3: a loan follows its parties; its `loan.repaid` is in the
    // lender's current log, which may be another room's.
    let repaid: BTreeSet<String> = store
        .society_events(&["loan.repaid"], None)?
        .into_iter()
        .filter(&before_end)
        .filter_map(|e| match &e.body {
            EventKind::LoanRepaid(r) => Some(r.loan_id.clone()),
            _ => None,
        })
        .collect();
    let (mut open, mut defaulted) = (vec![], vec![]);
    for e in &loans {
        if let EventKind::LoanMade(l) = &e.body
            && !repaid.contains(&l.loan_id)
        {
            let line = format!(
                "{} lent {} {} coins, due day {}",
                l.lender, l.borrower, l.amount, l.due_day
            );
            if l.due_day < day {
                defaulted.push(line)
            } else {
                open.push(line)
            }
        }
    }
    out.push_str("\n### Loans open\n\n");
    list(&mut out, &open);
    out.push_str("\n### Loans defaulted\n\n");
    list(&mut out, &defaulted);

    out.push_str("\n### Pacts\n\n");
    let pacts: Vec<String> = on_day(&["pact.proposed", "pact.accepted"])?
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PactProposed(p) => Some(format!("{} proposed to {}", p.by, p.with)),
            EventKind::PactAccepted(p) => Some(format!("{} accepted {}", p.by, p.pact_id)),
            _ => None,
        })
        .collect();
    list(&mut out, &pacts);

    out.push_str("\n### Taxes, fines and treasury spending\n\n");
    let all_day = store.session_events(&SessionId::new(room.as_str()))?;
    let acts: BTreeMap<String, String> = all_day
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ActProposed(a) => Some((a.vote_id.to_string(), act_label(&a.act))),
            _ => None,
        })
        .collect();
    let mut money: Vec<String> =
        on_day(&["act.passed", "wealth.taxed", "wealth.fined", "wealth.spent"])?
            .iter()
            .filter_map(|e| match &e.body {
                EventKind::ActPassed(p) => {
                    acts.get(p.vote_id.as_str()).map(|a| format!("passed {a}"))
                }
                EventKind::WealthTaxed(t) => Some(format!(
                    "tax on {} levied: {} to the treasury",
                    name(&t.from),
                    t.treasury
                )),
                EventKind::WealthFined(f) => Some(format!(
                    "{} fined {} of {} asked",
                    f.persona, f.taken, f.asked
                )),
                _ => None,
            })
            .collect();
    money.dedup();
    list(&mut out, &money);

    out.push_str("\n### Ended the day broke\n\n");
    let mut broke = vec![];
    for (id, coins) in &residents {
        if *coins <= 0 {
            let n = crate::wealth::streak_in(
                store,
                room,
                &room_core::id::PersonaId::new(id.as_str()),
                day,
            )?;
            broke.push(format!("{id}: {coins} coins, {n} day(s) running"));
        }
    }
    for r in retired.iter().filter(|r| r.day == day) {
        let id = r.persona_id.as_str();
        if r.reason.starts_with("broke") && !residents.iter().any(|(p, _)| p == id) {
            let n = crate::wealth::streak_in(store, room, &r.persona_id, day)?;
            broke.push(format!("{id}: 0 coins, {n} day(s) running"));
        }
    }
    list(&mut out, &broke);

    out.push_str("\n### Broke retirements and inheritances\n\n");
    let leavers: Vec<String> = on_day(&["persona.retired", "wealth.inherited"])?
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaRetired(r) if r.reason.starts_with("broke") => {
                Some(format!("{} left the room with nothing", r.persona_id))
            }
            EventKind::WealthInherited(i) => Some(format!(
                "{}'s {} coins: children {}, treasury {}",
                i.from,
                i.amount,
                if i.children.is_empty() {
                    "none".to_owned()
                } else {
                    i.children
                        .iter()
                        .map(|(k, v)| format!("{k} {v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
                i.treasury
            )),
            _ => None,
        })
        .collect();
    list(&mut out, &leavers);

    out.push_str("\n### Citation income\n\n");
    let mut cites: BTreeMap<String, u32> = BTreeMap::new();
    for e in on_day(&["wealth.minted"])? {
        if let EventKind::WealthMinted(m) = &e.body
            && m.why == room_core::kinds::MintWhy::Citation
            && let room_core::kinds::Account::Persona(p) = &m.to
        {
            *cites.entry(p.to_string()).or_default() += m.amount;
        }
    }
    let cites: Vec<String> = cites
        .into_iter()
        .map(|(p, n)| format!("{p}: {n}"))
        .collect();
    list(&mut out, &cites);
    Ok(Some(out))
}

// v3 Task 5
/// An account as the report names it: `treasury` or the persona's id.
fn acct(a: &room_core::kinds::Account) -> String {
    match a {
        room_core::kinds::Account::Treasury => "treasury".to_owned(),
        room_core::kinds::Account::Persona(p) => p.to_string(),
        room_core::kinds::Account::Room(r) => r.to_string(), // v4 Task 1
    }
}

// v3 Task 11
/// Letters in the report are cut to this many characters.
const LETTER_REPORT_CHARS: usize = 200;

// v3 Task 11
/// `## Neighbours` for `day`: what crossed the room's border (envoys,
/// moves, letters, foundings) and the budget share in force. Read from the
/// room's own log only, up to the day's cut, so it renders the same later.
/// `None` in a room whose log shows no neighbours (no `budget.share` and no
/// `neighbours.shown`), so older reports stay byte-identical.
pub fn neighbours_section(
    store: &Store,
    room: &RoomId,
    day: u32,
) -> Result<Option<String>, EngineError> {
    let all = store.session_events(&SessionId::new(room.as_str()))?;
    let cut = all
        .iter()
        .position(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == day))
        .unwrap_or(all.len());
    let events = &all[..cut];
    if !events.iter().any(|e| {
        matches!(
            &e.body,
            EventKind::BudgetShare(_) | EventKind::NeighboursShown(_)
        )
    }) {
        return Ok(None);
    }
    let config: Option<OuterConfig> = store
        .room_row(room)?
        .and_then(|r| serde_json::from_value(r.config).ok());
    let every = config
        .as_ref()
        .map_or(1, |c| c.knobs.world.report_every_days.max(1));
    let from = day.saturating_sub(every - 1).max(1);
    // Every event belongs to exactly one report: the first whose
    // `day.ended` comes after it (so one that lands in the log after day
    // N ended, from another room, shows in day N+1's report).
    let lo = events
        .iter()
        .rev()
        .find(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day + 1 == from))
        .map_or(0, |e| e.seq);
    let window: Vec<&Event> = events.iter().filter(|e| e.seq > lo).collect();
    let pname = |id: &str| {
        store
            .persona_row(room, &room_core::id::PersonaId::new(id))
            .ok()
            .flatten()
            .map_or_else(|| flat(id), |r| flat(&r.name))
    };
    let who = |id: &str| format!("{} ({})", pname(id), flat(id));
    let letter = |t: &str| {
        let cut: String = t.chars().take(LETTER_REPORT_CHARS).collect();
        flat(&cut)
    };
    let (mut sent, mut back, mut received, mut lapsed) = (vec![], vec![], vec![], vec![]);
    let (mut left, mut arrived) = (vec![], vec![]);
    let (mut letters_out, mut letters_in) = (vec![], vec![]);
    let (mut admitted, mut petitions_lapsed) = (vec![], vec![]);
    let mut foundings = vec![];
    for e in &window {
        match &e.body {
            EventKind::EnvoySent(s) => sent.push(format!(
                "{} to {}, day {}",
                who(s.persona.as_str()),
                s.to_room,
                e.day.unwrap_or(day)
            )),
            EventKind::EnvoyReturned(r) => back.push(format!(
                "{} from {}, host day {}",
                who(r.persona.as_str()),
                r.host,
                r.host_day
            )),
            EventKind::EnvoyArrived(a) => received.push(format!(
                "{} ({}) from {}, host day {}",
                flat(&a.name),
                flat(a.guest_id.as_str()),
                a.from_room,
                a.day
            )),
            EventKind::EnvoyLapsed(l) => {
                lapsed.push(format!("{}: {}", who(l.persona.as_str()), flat(&l.reason)))
            }
            EventKind::PersonaDeparted(d) => left.push(format!(
                "{} for {} ({}), {} coins, {}",
                who(d.persona_id.as_str()),
                d.to,
                name(&d.reason),
                d.coins,
                d.move_id
            )),
            EventKind::PersonaArrived(a) => {
                let renamed = if a.persona_id == a.from_persona_id {
                    String::new()
                } else {
                    format!(" as {}", flat(a.persona_id.as_str()))
                };
                let was = if renamed.is_empty() {
                    String::new()
                } else {
                    format!(" (was {})", flat(a.from_persona_id.as_str()))
                };
                arrived.push(format!(
                    "{}{renamed} from {}{was}, {} coins",
                    flat(&a.name),
                    a.from_room,
                    a.coins
                ));
            }
            EventKind::PetitionFiled(p) => letters_in.push(format!(
                "{} of {} (petition {}): {}",
                who(p.persona.as_str()),
                p.from_room,
                flat(&p.petition_id),
                letter(&p.letter)
            )),
            EventKind::PetitionAdmitted(a) => {
                admitted.push(format!("{} ({})", flat(&a.petition_id), flat(&a.move_id)));
            }
            EventKind::PetitionLapsed(l) => {
                petitions_lapsed.push(format!("{}: {}", flat(&l.petition_id), flat(&l.reason)));
            }
            // v4 Task 6: a guest's call (in its host's log) is not a letter
            // out of this room; its petition is listed among the letters in.
            EventKind::ToolCalled(c) if c.tool == "ask_to_join" && !e.actor.id.contains('@') => {
                let ok = events.iter().any(|r| {
                    matches!(&r.body, EventKind::ToolResult(t)
                        if t.call_id == c.call_id && t.outcome == ToolOutcome::Ok)
                });
                if ok {
                    letters_out.push(format!(
                        "{} to {}: {}",
                        who(&e.actor.id),
                        flat(c.args["room"].as_str().unwrap_or("?")),
                        letter(c.args["letter"].as_str().unwrap_or(""))
                    ));
                }
            }
            EventKind::FoundingProposed(f) => foundings.push(format!(
                "proposed {} \"{}\" ({}), pledge {}",
                flat(&f.founding_id),
                flat(&f.name),
                f.with.len() + 1,
                f.pledge
            )),
            EventKind::FoundingJoined(j) => foundings.push(format!(
                "joined {}: {} pledged {}",
                flat(&j.founding_id),
                who(j.persona.as_str()),
                j.pledge
            )),
            EventKind::FoundingLapsed(l) => foundings.push(format!(
                "lapsed {}: {}",
                flat(&l.founding_id),
                flat(&l.reason)
            )),
            EventKind::RoomFounded(f) => foundings.push(format!(
                "founded {} \"{}\" with {} founders",
                f.room,
                flat(&f.name),
                f.founders.len()
            )),
            EventKind::RoomStarted(s) => {
                if let Some(f) = &s.founding {
                    foundings.push(format!(
                        "this room was founded from {} as \"{}\"",
                        f.from_room,
                        flat(&f.name)
                    ));
                }
            }
            _ => {}
        }
    }
    let mut out = String::from("\n## Neighbours\n");
    let share = events.iter().rev().find_map(|e| match &e.body {
        EventKind::BudgetShare(b) => Some(b),
        _ => None,
    });
    if let Some(b) = share {
        let _ = writeln!(
            out,
            "\nBudget share in force: {} a day (split over {} rooms).",
            cap_usd(b.share_usd.get()),
            b.living_rooms
        );
    }
    for (title, lines) in [
        ("Envoys sent out", sent),
        ("Envoys back", back),
        ("Envoys received", received),
        ("Envoys lapsed", lapsed),
        ("Left", left),
        ("Arrived", arrived),
        ("Letters sent", letters_out),
        ("Letters received", letters_in),
        ("Petitions admitted", admitted),
        ("Petitions lapsed", petitions_lapsed),
        ("Foundings", foundings),
    ] {
        let _ = writeln!(out, "\n### {title}\n");
        list(&mut out, &lines);
    }
    Ok(Some(out))
}

// ------------------------------------------------------------ v4 Task 7

// v4 Task 7 (design §11)
/// `n coin` or `n coins`.
fn coins(n: u32) -> String {
    format!("{n} coin{}", if n == 1 { "" } else { "s" })
}

// v4 Task 7
/// An account as `## Between rooms` names it in a sentence.
fn between_acct(a: &room_core::kinds::Account) -> String {
    match a {
        room_core::kinds::Account::Treasury => "this room's treasury".to_owned(),
        room_core::kinds::Account::Room(r) => format!("{r}'s treasury"),
        room_core::kinds::Account::Persona(p) => flat(p.as_str()),
    }
}

// v4 Task 7
/// `s` ending a sentence: a full stop added unless it ends with one (or
/// with `!` or `?`).
fn sentence(s: String) -> String {
    if s.ends_with(['.', '!', '?']) {
        s
    } else {
        s + "."
    }
}

// v4 Task 7 (design §11)
/// `## Between rooms` for `day`: plain facts of what passed between this
/// room and others, in log order: ties offered (by this room or to it),
/// opened, lapsed and closed; posts on its boards (both rooms' writers);
/// payments and loans across a tie and treasury-to-treasury payments (the
/// half this log holds); loans repaid across rooms or followed here, and
/// loans due across rooms; endowments promised; secessions; merges
/// offered, agreed, carried out and received (with renamed ids); guests
/// admitted. Windowed like `## Neighbours`: this log's events after the
/// window's previous `day.ended` and before this day's, plus the other
/// logs' offers naming this room and posts on its boards within the same
/// global `seq` range, so it renders the same later. `None` on a day
/// without any. v4 final review: not every pre-v4 day is without any. A
/// v3 day with a guest's cross-room payment (a sided `wealth.paid`) or a
/// founding (`room.founded`) gains this section when its report is
/// re-exported by a v4 binary; other pre-v4 reports stay byte-identical.
pub fn between_section(
    store: &Store,
    room: &RoomId,
    day: u32,
) -> Result<Option<String>, EngineError> {
    use crate::between::Party;
    use room_core::kinds::PaySide;

    let all = store.session_events(&SessionId::new(room.as_str()))?;
    let cut = all
        .iter()
        .position(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == day))
        .unwrap_or(all.len());
    let events = &all[..cut];
    let end_seq = all.get(cut).map_or(u64::MAX, |e| e.seq);
    let every = store
        .room_row(room)?
        .and_then(|r| serde_json::from_value::<OuterConfig>(r.config).ok())
        .map_or(1, |c| c.knobs.world.report_every_days.max(1));
    let from = day.saturating_sub(every - 1).max(1);
    let lo = events
        .iter()
        .rev()
        .find(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day + 1 == from))
        .map_or(0, |e| e.seq);
    let log_of = |e: &Event| e.session_id.as_ref().map(|s| RoomId::new(s.as_str()));

    // The boards this room has had, and the other logs' facts about it.
    let ties: BTreeSet<String> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::TiesOpened(t) => Some(t.tie_id.clone()),
            _ => None,
        })
        .collect();
    let mut window: Vec<Event> = events.iter().filter(|e| e.seq > lo).cloned().collect();
    for e in store.society_events(&["ties.offered", "merge.offered", "board.posted"], None)? {
        if e.seq <= lo || e.seq >= end_seq || log_of(&e).as_ref() == Some(room) {
            continue;
        }
        let about_us = match &e.body {
            EventKind::TiesOffered(o) => o.room == *room,
            EventKind::MergeOffered(o) => o.room == *room,
            EventKind::BoardPosted(p) => ties.contains(&p.tie_id),
            _ => false,
        };
        if about_us {
            window.push(e);
        }
    }
    window.sort_by_key(|e| e.seq);
    if window.is_empty() {
        return Ok(None);
    }

    let mut names: BTreeMap<RoomId, BTreeMap<room_core::id::PersonaId, String>> = BTreeMap::new();
    let mut name_in =
        |log: &RoomId, id: &room_core::id::PersonaId| -> Result<String, EngineError> {
            if !names.contains_key(log) {
                names.insert(log.clone(), store.persona_names(log)?);
            }
            Ok(names
                .get(log)
                .and_then(|m| m.get(id))
                .map_or_else(|| id.to_string(), String::clone))
        };
    // Loans: a repayment is listed when the loan was not a plain loan of
    // this log, or when a payment across rooms repaid it.
    let plain_loans: BTreeSet<String> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::LoanMade(l) if l.side.is_none() => Some(l.loan_id.clone()),
            _ => None,
        })
        .collect();
    let sided_pays: BTreeSet<String> = store
        .society_events(&["wealth.paid"], None)?
        .into_iter()
        .filter(|e| matches!(&e.body, EventKind::WealthPaid(p) if p.side != PaySide::Both))
        .map(|e| e.id.to_string())
        .collect();
    // A guest's petition was filed by a call in this (its host's) log.
    let calls: BTreeSet<String> = events
        .iter()
        .filter(|e| matches!(e.body, EventKind::ToolCalled(_)))
        .map(|e| e.id.to_string())
        .collect();
    let guests: BTreeMap<String, (String, String, RoomId)> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PetitionFiled(p)
                if e.caused_by
                    .as_ref()
                    .is_some_and(|c| calls.contains(c.as_str())) =>
            {
                Some((
                    p.petition_id.clone(),
                    (p.name.clone(), p.persona.to_string(), p.from_room.clone()),
                ))
            }
            _ => None,
        })
        .collect();
    let who_by = |r: &RoomId| {
        if r == room {
            "this room".to_owned()
        } else {
            r.to_string()
        }
    };
    let other_of = |rooms: &[RoomId]| {
        rooms
            .iter()
            .find(|r| *r != room)
            .map_or_else(String::new, ToString::to_string)
    };

    let mut lines: Vec<String> = vec![];
    for e in &window {
        let Some(log) = log_of(e) else {
            continue;
        };
        let mine = log == *room;
        let line = match &e.body {
            EventKind::TiesOffered(o) if mine => format!(
                "This room offered ties to {} ({}, vote {}).",
                o.room,
                flat(&o.offer_id),
                o.vote_id
            ),
            EventKind::TiesOffered(o) => {
                format!("{log} offered ties to this room ({}).", flat(&o.offer_id))
            }
            EventKind::TiesOpened(t) => {
                format!("Tied with {} ({}).", other_of(&t.rooms), flat(&t.tie_id))
            }
            EventKind::TiesLapsed(l) => sentence(format!(
                "This room's offer of ties {} lapsed: {}",
                flat(&l.offer_id),
                flat(&l.reason)
            )),
            EventKind::TiesClosed(c) => {
                let other = ties_other(store, room, &c.tie_id)?;
                match &c.vote_id {
                    Some(v) => format!(
                        "Ties with {other} closed by {}'s vote {v} ({}).",
                        who_by(&c.by_room),
                        flat(&c.tie_id)
                    ),
                    None => sentence(format!(
                        "Ties with {other} closed by {} ({}): {}",
                        who_by(&c.by_room),
                        flat(&c.tie_id),
                        flat(&c.reason)
                    )),
                }
            }
            EventKind::BoardPosted(p) => {
                let writer = room_core::id::PersonaId::new(e.actor.id.as_str());
                let (board, id) = if mine {
                    (p.room.to_string(), writer.to_string())
                } else {
                    (log.to_string(), format!("{writer}@{log}"))
                };
                format!(
                    "Board with {board}: {} ({}) wrote \"{}\" ({}).",
                    flat(&name_in(&log, &writer)?),
                    flat(&id),
                    flat(&p.text),
                    flat(&p.post_id)
                )
            }
            EventKind::WealthPaid(p) if p.side != PaySide::Both => {
                let memo = if p.memo.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", flat(&p.memo))
                };
                let line = sentence(format!(
                    "{} paid {} {}{memo}",
                    between_acct(&p.from),
                    between_acct(&p.to),
                    coins(p.amount)
                ));
                match line.strip_prefix("this room's") {
                    Some(rest) => format!("This room's{rest}"),
                    None => line,
                }
            }
            EventKind::LoanMade(l) if l.side.is_some() => {
                let interest = if l.interest > 0 {
                    format!(" at {}% interest", l.interest)
                } else {
                    String::new()
                };
                format!(
                    "{} lent {} {} ({}){interest}, due on {}'s day {}.",
                    flat(l.lender.as_str()),
                    flat(l.borrower.as_str()),
                    coins(l.amount),
                    flat(&l.loan_id),
                    Party::named(room, &l.lender).room,
                    l.due_day
                )
            }
            EventKind::LoanDue(d)
                if d.lender.as_str().contains('@') || d.borrower.as_str().contains('@') =>
            {
                format!(
                    "Loan {} is due: {} owes {} {}.",
                    flat(&d.loan_id),
                    flat(d.borrower.as_str()),
                    flat(d.lender.as_str()),
                    coins(d.owed)
                )
            }
            EventKind::LoanRepaid(r)
                if !plain_loans.contains(&r.loan_id)
                    || e.caused_by
                        .as_ref()
                        .is_some_and(|c| sided_pays.contains(c.as_str())) =>
            {
                let what = match (r.principal, r.interest) {
                    (Some(p), Some(i)) if i > 0 => format!(": {} and {i} interest", coins(p)),
                    (Some(p), _) => format!(": {}", coins(p)),
                    _ => String::new(),
                };
                format!("Loan {} repaid{what}.", flat(&r.loan_id))
            }
            EventKind::FoundingEndowed(f) => format!(
                "Endowment of {} passed (vote {}): {} from the treasury if it is founded, at \
                 most what the treasury holds then.",
                flat(&f.founding_id),
                f.vote_id,
                coins(f.amount)
            ),
            EventKind::RoomFounded(f) => format!(
                "Secession: {} left to found {} \"{}\" ({}).",
                f.founders
                    .iter()
                    .map(|p| flat(p.as_str()))
                    .collect::<Vec<_>>()
                    .join(", "),
                f.room,
                flat(&f.name),
                flat(&f.founding_id)
            ),
            EventKind::RoomStarted(s) => match &s.founding {
                Some(f) => format!(
                    "This room was founded from {} as \"{}\" ({}).",
                    f.from_room,
                    flat(&f.name),
                    flat(&f.founding_id)
                ),
                None => continue,
            },
            EventKind::MergeOffered(o) if mine => format!(
                "This room offered to merge with {} ({}, vote {}).",
                o.room,
                flat(&o.offer_id),
                o.vote_id
            ),
            EventKind::MergeOffered(o) => {
                format!(
                    "{log} offered to merge with this room ({}).",
                    flat(&o.offer_id)
                )
            }
            // v4 final review: an agreement that lapsed before it was
            // carried out.
            EventKind::MergeLapsed(room_core::kinds::MergeLapsed {
                merge_id: Some(m),
                reason,
                ..
            }) => sentence(format!(
                "The agreed merge {} lapsed: {}",
                flat(m),
                flat(reason)
            )),
            EventKind::MergeLapsed(l) => sentence(format!(
                "This room's offer to merge {} lapsed: {}",
                flat(&l.offer_id),
                flat(&l.reason)
            )),
            EventKind::MergeAgreed(a) if a.host == *room => format!(
                "This room and {} agreed to merge ({}): {} ends at its next day start and its \
                 residents move here.",
                a.absorbed,
                flat(&a.merge_id),
                a.absorbed
            ),
            EventKind::MergeAgreed(a) => format!(
                "This room and {} agreed to merge ({}): this room ends at its next day start \
                 and its residents move to {}.",
                a.host,
                flat(&a.merge_id),
                a.host
            ),
            EventKind::RoomMerged(m) => format!(
                "This room merged into {} ({}): {} moved there; the treasury paid {} into {}'s.",
                m.into,
                flat(&m.merge_id),
                m.residents
                    .iter()
                    .map(|p| flat(p.as_str()))
                    .collect::<Vec<_>>()
                    .join(", "),
                coins(m.treasury),
                m.into
            ),
            EventKind::MergeReceived(m) => {
                let arrived: Vec<String> = m
                    .arrived
                    .iter()
                    .map(|id| {
                        let a = events.iter().rev().find_map(|x| match &x.body {
                            EventKind::PersonaArrived(a)
                                if a.persona_id == *id && a.from_room == m.from =>
                            {
                                Some(a)
                            }
                            _ => None,
                        });
                        match a {
                            Some(a) if a.from_persona_id != a.persona_id => format!(
                                "{} as {} (was {})",
                                flat(&a.name),
                                flat(id.as_str()),
                                flat(a.from_persona_id.as_str())
                            ),
                            Some(a) => format!("{} ({})", flat(&a.name), flat(id.as_str())),
                            None => flat(id.as_str()),
                        }
                    })
                    .collect();
                format!(
                    "Received {} from {}: {}.",
                    flat(&m.merge_id),
                    m.from,
                    arrived.join(", ")
                )
            }
            EventKind::PetitionAdmitted(a) => match guests.get(&a.petition_id) {
                Some((name, persona, home)) => format!(
                    "Guest {} ({}@{home}) was admitted ({}, {}).",
                    flat(name),
                    flat(persona),
                    flat(&a.petition_id),
                    flat(&a.move_id)
                ),
                None => continue,
            },
            _ => continue,
        };
        lines.push(line);
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let mut out = String::from("\n## Between rooms\n\n");
    list(&mut out, &lines);
    Ok(Some(out))
}

// v4 Task 7
/// The other room of tie `tie_id`, from this log's `ties.opened`.
fn ties_other(store: &Store, room: &RoomId, tie_id: &str) -> Result<String, EngineError> {
    Ok(store
        .society_events(&["ties.opened"], Some(room))?
        .iter()
        .find_map(|e| match &e.body {
            EventKind::TiesOpened(t) if t.tie_id == tie_id => {
                t.rooms.iter().find(|r| *r != room).map(ToString::to_string)
            }
            _ => None,
        })
        .unwrap_or_else(|| "another room".to_owned()))
}

// v4 Task 4 (design §4)
/// `## Merged`: only in the log of a room that merged away. Where it went,
/// who moved, the treasury paid over, and what was in flight when it
/// ended: open votes (they stay open), open jobs (they close with the
/// room), loans not repaid here (they follow their parties), and
/// petitions to it (closed; an admitted mover not yet arrived goes back
/// home).
fn merged_section(events: &[Event]) -> Option<String> {
    let (merged, day) = events.iter().find_map(|e| match &e.body {
        EventKind::RoomMerged(m) => Some((m, e.day)),
        _ => None,
    })?;
    let mut out = String::from("\n## Merged\n\n");
    let ids: Vec<&str> = merged.residents.iter().map(|p| p.as_str()).collect();
    let _ = writeln!(
        out,
        "This room merged into {} on its day {} ({}): {} residents moved there ({}), and its \
         treasury paid {} coins into {}'s.",
        merged.into,
        day.unwrap_or_default(),
        merged.merge_id,
        ids.len(),
        if ids.is_empty() {
            "nobody".to_owned()
        } else {
            ids.join(", ")
        },
        merged.treasury,
        merged.into
    );
    let mut lines: Vec<String> = vec![];
    // Open votes.
    let closed: BTreeSet<&str> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::VoteClosed(c) => Some(c.vote_id.as_str()),
            _ => None,
        })
        .collect();
    for e in events {
        let EventKind::VoteCalled(v) = &e.body else {
            continue;
        };
        if closed.contains(v.vote_id.as_str()) {
            continue;
        }
        let act = events.iter().find_map(|x| match &x.body {
            EventKind::ActProposed(p) if p.vote_id == v.vote_id => Some(act_label(&p.act)),
            _ => None,
        });
        let what = match (act, &v.rule, &v.question) {
            (Some(a), _, _) => a,
            (None, Some(rule), _) => format!("rule {}", flat(rule)),
            (None, None, Some(q)) => format!("question \"{}\"", flat(q)),
            (None, None, None) => "a norm".to_owned(),
        };
        lines.push(format!(
            "Vote {} by {} stays open: {what}.",
            v.vote_id, v.proposer
        ));
    }
    // Open jobs.
    let mut jobs: Vec<(String, String, u32)> = vec![];
    for e in events {
        match &e.body {
            EventKind::JobPosted(j) => jobs.push((j.job_id.clone(), j.title.clone(), j.price)),
            EventKind::JobAwarded(j) => jobs.retain(|x| x.0 != j.job_id),
            EventKind::JobCancelled(j) => jobs.retain(|x| x.0 != j.job_id),
            _ => {}
        }
    }
    for (id, title, price) in jobs {
        lines.push(format!(
            "Job {id} \"{}\" ({price} coins) closes unawarded.",
            flat(&title)
        ));
    }
    // Loans not repaid here.
    let repaid: BTreeSet<&str> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::LoanRepaid(r) => Some(r.loan_id.as_str()),
            _ => None,
        })
        .collect();
    for e in events {
        let EventKind::LoanMade(l) = &e.body else {
            continue;
        };
        if repaid.contains(l.loan_id.as_str()) {
            continue;
        }
        lines.push(format!(
            "Loan {}: {} owes {} {} coins; the loan follows them.",
            l.loan_id, l.borrower, l.lender, l.amount
        ));
    }
    // Petitions to it.
    let mut petitions: Vec<(String, String, String, bool)> = vec![];
    for e in events {
        match &e.body {
            EventKind::PetitionFiled(p) => petitions.push((
                p.petition_id.clone(),
                p.persona.to_string(),
                p.from_room.to_string(),
                false,
            )),
            EventKind::PetitionAdmitted(a) => {
                if let Some(p) = petitions.iter_mut().find(|p| p.0 == a.petition_id) {
                    p.3 = true;
                }
            }
            EventKind::PetitionLapsed(l) => petitions.retain(|p| p.0 != l.petition_id),
            _ => {}
        }
    }
    let arrived: BTreeSet<&str> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaArrived(a) => Some(a.move_id.as_str()),
            _ => None,
        })
        .collect();
    for e in events {
        let EventKind::PetitionAdmitted(a) = &e.body else {
            continue;
        };
        if arrived.contains(a.move_id.as_str()) {
            petitions.retain(|p| p.0 != a.petition_id);
        }
    }
    for (id, persona, from, admitted) in petitions {
        lines.push(if admitted {
            format!(
                "Petition {id} of {persona} ({from}) was admitted and had not arrived; {persona} \
                 stays in or goes back to {from}."
            )
        } else {
            format!("Petition {id} of {persona} ({from}) closes with the room.")
        });
    }
    if lines.is_empty() {
        out.push_str("\nNothing was in flight when it ended.\n");
    } else {
        out.push_str("\nIn flight when it ended:\n\n");
        for l in lines {
            let _ = writeln!(out, "- {l}");
        }
    }
    Some(out)
}
