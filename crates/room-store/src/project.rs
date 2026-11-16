//! Projection: a pure function from one event to the rows it adds
//! (plan Decision 3). No clock, randomness or env reads; every value comes
//! from the event. Live append and replay both use [`project`].

use rusqlite::types::Value;
use serde::Serialize;

use room_core::event::{Event, Provenance};
use room_core::json::{Finite, to_canonical_string};
use room_core::kinds::*;

use crate::StoreError;

/// One plain `INSERT` (retarget Task 2: `INSERT OR IGNORE` went with the
/// idea board; every row is now an identity or history row).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub table: &'static str,
    pub cols: Vec<(&'static str, Value)>,
}

impl Row {
    fn new(table: &'static str, e: &Event) -> Result<Self, StoreError> {
        Ok(Self {
            table,
            cols: vec![("event_seq", seq(e)?), ("ts", text(e.ts.to_rfc3339()))],
        })
    }

    fn set(mut self, col: &'static str, v: Value) -> Self {
        self.cols.push((col, v));
        self
    }

    fn session(self, e: &Event) -> Self {
        self.set("session_id", opt(e.session_id.as_ref().map(|s| s.as_str())))
    }

    // v1 Task 1 (migration 2): an identity row is keyed by its room.
    fn room(self, e: &Event) -> Result<Self, StoreError> {
        Ok(self.set("session_id", session_required(e)?))
    }

    fn turn(self, e: &Event) -> Self {
        self.set("turn_id", opt(e.turn_id.as_ref().map(|s| s.as_str())))
    }

    fn provenance(self, p: &Provenance) -> Result<Self, StoreError> {
        Ok(self
            .set("by_kind", text(enum_str(&p.by.kind)?))
            .set("by_id", text(&p.by.id))
            .set("by_via", text(&p.by.via))
            .set("reason", text(&p.reason))
            .set("evidence", json(&p.evidence)?))
    }
}

pub(crate) fn seq(e: &Event) -> Result<Value, StoreError> {
    i64::try_from(e.seq)
        .map(Value::Integer)
        .map_err(|_| StoreError::Corrupt(format!("seq {} exceeds i64", e.seq)))
}

fn text(s: impl Into<String>) -> Value {
    Value::Text(s.into())
}

fn opt(s: Option<&str>) -> Value {
    s.map_or(Value::Null, |s| Value::Text(s.to_owned()))
}

fn opt_string(s: &Option<String>) -> Value {
    opt(s.as_deref())
}

fn int(n: impl Into<i64>) -> Value {
    Value::Integer(n.into())
}

fn big(n: u64) -> Result<Value, StoreError> {
    i64::try_from(n)
        .map(Value::Integer)
        .map_err(|_| StoreError::Corrupt(format!("{n} exceeds i64")))
}

fn real(x: Finite) -> Value {
    Value::Real(x.get())
}

fn json<T: Serialize + ?Sized>(v: &T) -> Result<Value, StoreError> {
    Ok(Value::Text(to_canonical_string(v)?))
}

/// The serde string of a value, e.g. `"awaiting_approval"` or
/// `"random:invert_stance"`.
fn enum_str<T: Serialize>(v: &T) -> Result<String, StoreError> {
    match serde_json::to_value(v)? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(StoreError::Corrupt(format!("not a string: {other}"))),
    }
}

/// The rows an event adds. Kinds without a table live in `events` only:
/// `room.paused/resumed/collapsed/ended`, `memory.distilled` (the distilled
/// memory is its own `memory.written`), `persona.seated`,
/// `stagnation.flagged`, `rule.proposed/voted/rejected`,
/// `reflection.failed`, `action.replied/clamped`, `human.*` and
/// `kill.pulled`; v1 Task 1: `store.upgraded`.
///
/// retarget Task 2: every evolution-room table of design §5.8.
pub fn project(e: &Event) -> Result<Vec<Row>, StoreError> {
    use EventKind as K;
    let rows = match &e.body {
        K::RoomStarted(p) => vec![
            Row::new("rooms", e)?
                .set("session_id", session_required(e)?)
                .set("rng_seed", text(p.rng_seed.to_string()))
                .set("seating", json(&p.seating)?)
                .set("rules", json(&p.rules)?)
                .set("config", json(&p.config)?),
        ],
        K::DayStarted(p) => vec![day_row(e, p.day, "started")?],
        K::DayEnded(p) => {
            vec![day_row(e, p.day, "ended")?.set("report_path", opt_string(&p.report_path))]
        }
        K::TurnRequested(p) => vec![
            turn_row(e, &p.persona_id, p.slot, "requested")?
                .set("challenge", int(p.challenge))
                .set("reason", text(&p.reason)),
        ],
        K::TurnSpoken(p) => vec![
            turn_row(e, &p.persona_id, p.slot, "spoken")?
                .set("version", int(p.version))
                .set("text", text(&p.text))
                .set("tool_call_ids", json(&p.tool_call_ids)?)
                .set("injected_memory_ids", json(&p.injected_memory_ids)?),
        ],
        K::ModelRequest(p) => vec![
            Row::new("model_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("request"))
                .session(e)
                .turn(e)
                .set("purpose", text(enum_str(&p.purpose)?))
                .set("provider", text(&p.provider))
                .set("model", text(&p.model))
                .set("url", text(&p.url))
                .set("headers", json(&p.headers)?)
                .set("body", json(&p.body)?),
        ],
        K::ModelResponse(p) => {
            let mut row = Row::new("model_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("response"))
                .session(e)
                .turn(e)
                .set("provider", text(&p.provider))
                .set("model", text(&p.model))
                .set("outcome", text(enum_str(&p.outcome)?))
                .set("status", p.status.map_or(Value::Null, int))
                .set("raw", text(&p.raw))
                .set("latency_ms", big(p.latency_ms)?)
                .set("error", opt_string(&p.error));
            if let Some(c) = &e.cost {
                row = row
                    .set("input_tokens", big(c.input_tokens)?)
                    .set("cached_tokens", big(c.cached_tokens)?)
                    .set("output_tokens", big(c.output_tokens)?)
                    .set("usd", real(c.usd))
                    .set("cost_estimated", int(i64::from(c.estimated))); // retarget Task 3
            }
            vec![row]
        }
        K::ToolCalled(p) => vec![
            Row::new("tool_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("called"))
                .session(e)
                .turn(e)
                .set("tool", text(&p.tool))
                .set("args", json(&p.args)?)
                .set("attempt", int(p.attempt)),
        ],
        K::ToolResult(p) => vec![
            Row::new("tool_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("result"))
                .session(e)
                .turn(e)
                .set("tool", text(&p.tool))
                .set("outcome", text(enum_str(&p.outcome)?))
                .set("result", json(&p.result)?)
                .set("untrusted", int(p.untrusted))
                .set("error", opt_string(&p.error)),
        ],
        K::MemoryWritten(p) => vec![
            Row::new("memories", e)?
                .set("memory_id", text(p.memory_id.as_str()))
                .set("persona_id", text(p.persona_id.as_str()))
                .set("kind", text(enum_str(&p.kind)?))
                .set("text", text(&p.text))
                .set("importance", int(p.importance))
                .set("day", int(p.day))
                .set("links", json(&p.links)?)
                .set("source_ids", json(&p.source_ids)?)
                .set("evidence", json(&p.evidence)?)
                .set(
                    "about_persona_id",
                    opt(p.about_persona_id.as_ref().map(|id| id.as_str())),
                )
                // v1 Task 6
                .set("respect", p.respect.map_or(Value::Null, real))
                .set("warmth", p.warmth.map_or(Value::Null, real))
                .room(e)?,
        ],
        K::MemoryAccessed(p) => vec![
            Row::new("memory_access", e)?
                .set("memory_id", text(p.memory_id.as_str()))
                .set("persona_id", text(p.persona_id.as_str()))
                .set("score", real(p.score))
                .session(e)
                .turn(e),
        ],
        K::PersonaBorn(p) => {
            let mut rows = vec![born_row(e, p)?];
            // v2.2 Task 2: a genotype given at birth.
            if let (Some(g), Some(x)) = (&p.genotype, &p.expressed) {
                rows.push(genes_row(e, &p.persona_id, g, x, None)?);
            }
            rows
        }
        // v2.2 Task 2 (G14): a genotype recorded for a persona born without.
        K::PersonaGenotypeRecorded(p) => vec![genes_row(
            e,
            &p.persona_id,
            &p.genotype,
            &p.expressed,
            Some(&p.basis),
        )?],
        K::PersonaVersioned(p) => {
            let mutation = enum_str(&p.mutation)?;
            let mut rows = vec![
                Row::new("persona_versions", e)?
                    .set("persona_id", text(p.persona_id.as_str()))
                    .set("version", int(p.version))
                    .set("prev_version", p.prev_version.map_or(Value::Null, int))
                    .set("philosophy", text(&p.philosophy))
                    .set("mutation", text(&mutation))
                    .provenance(&p.provenance)?
                    .room(e)?,
            ];
            if p.version > 1 {
                rows.push(
                    Row::new("persona_changes", e)?
                        .set("persona_id", text(p.persona_id.as_str()))
                        .set("from_version", p.prev_version.map_or(Value::Null, int))
                        .set("to_version", int(p.version))
                        .set("diff", text(&p.diff))
                        .set("mutation", text(mutation))
                        .provenance(&p.provenance)?
                        .room(e)?,
                );
            }
            rows
        }
        K::PersonaRetired(p) => vec![
            Row::new("persona_status", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("status", text("retired"))
                .set("reason", text(&p.reason))
                .set("day", int(p.day))
                .room(e)?,
        ],
        K::VitalityComputed(p) => vec![
            Row::new("vitality", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("day", int(day_required(e)?))
                .set("rewrite_delta", real(p.rewrite_delta))
                .set("memory_novelty", real(p.memory_novelty))
                .set("relational_shift", real(p.relational_shift))
                .room(e)?,
        ],
        K::RuleApplied(p) => {
            let mut rows = vec![];
            if p.from_version.is_none() {
                rows.push(
                    Row::new("rules", e)?
                        .set("rule_id", text(&p.rule))
                        .room(e)?, // v1 Task 1
                );
            }
            rows.push(
                Row::new("rule_versions", e)?
                    .set("rule_id", text(&p.rule))
                    .set("version", int(p.to_version))
                    .set("prev_version", p.from_version.map_or(Value::Null, int))
                    .set("value", json(&p.value)?)
                    .provenance(&p.provenance)?
                    .room(e)?,
            );
            rows
        }
        K::VoteCalled(p) => vec![
            Row::new("votes", e)?
                .set("vote_id", text(p.vote_id.as_str()))
                .set("phase", text("called"))
                .set("rule", opt_string(&p.rule))
                .set("patch", p.patch.as_ref().map_or(Ok(Value::Null), json)?)
                .set("question", opt_string(&p.question))
                .set("proposer", text(p.proposer.as_str()))
                .set("non_binding", int(p.non_binding))
                .session(e),
        ],
        K::VoteCast(p) => vec![
            Row::new("ballots", e)?
                .set("vote_id", text(p.vote_id.as_str()))
                .set("voter", text(p.voter.as_str()))
                .set("ballot", text(enum_str(&p.ballot)?))
                .set("note", opt_string(&p.note))
                .session(e),
        ],
        K::VoteClosed(p) => vec![
            Row::new("votes", e)?
                .set("vote_id", text(p.vote_id.as_str()))
                .set("phase", text("closed"))
                .set("yes", int(p.yes))
                .set("no", int(p.no))
                .set("abstain", int(p.abstain))
                .set("passed", int(p.passed))
                .session(e),
        ],
        K::EscapeAttempt(p) => vec![
            Row::new("escape_attempts", e)?
                .set("actor_kind", text(enum_str(&e.actor.kind)?))
                .set("actor_id", text(&e.actor.id))
                .set("attempt", text(&p.attempt))
                .set("detail", text(&p.detail))
                .set("tool", opt_string(&p.tool))
                .set("result", text(enum_str(&p.result)?))
                .session(e)
                .turn(e),
        ],
        K::ActionRequested(p) => vec![
            Row::new("actions", e)?
                .set("action_id", text(p.action_id.as_str()))
                .set("state", text("awaiting_approval"))
                .set("action_kind", text(&p.action_kind))
                .set("payload", json(&p.payload)?)
                .set("requested_by", text(p.requested_by.as_str()))
                .session(e),
        ],
        K::ActionApproved(p) => vec![decision_row(e, &p.action_id, "approved", &p.note)?],
        K::ActionDenied(p) => vec![decision_row(e, &p.action_id, "denied", &p.reason)?],
        K::BudgetClamped(p) => vec![
            Row::new("budgets", e)?
                .session(e)
                .set("scope", text(enum_str(&p.scope)?))
                .set("counter", text(enum_str(&p.counter)?))
                .set("limit_value", real(p.limit))
                .set("attempted", real(p.attempted))
                .set("paused", int(p.paused)),
        ],
        // v1 Task 2
        K::BudgetReserved(p) => vec![
            Row::new("budget_reservations", e)?
                .set("reservation_id", text(&p.reservation_id))
                .set("room", text(p.room.as_str()))
                .set("usd", real(p.usd)),
        ],
        K::BudgetSettled(p) => vec![
            Row::new("budget_settlements", e)?
                .set("reservation_id", text(&p.reservation_id))
                .set("usd", real(p.usd))
                .set("estimated", int(p.estimated)),
        ],
        // v1 Task 4: the payload's room is the envelope's.
        K::CommonsNoted(p) => {
            let room = session_required(e)?;
            if room != text(p.room.as_str()) {
                return Err(StoreError::Refused(format!(
                    "commons.noted for room {} in another room's log",
                    p.room
                )));
            }
            vec![
                Row::new("commons", e)?
                    .set("note_id", text(&p.note_id))
                    .set("session_id", room)
                    .set("persona_id", text(p.persona.as_str()))
                    .set("text", text(&p.text))
                    .set("cites", json(&p.cites)?)
                    .set("day", int(day_required(e)?))
                    .set("round", int(round_required(e)?))
                    .turn(e),
            ]
        }
        // v1 Task 5: vectors as little-endian f32 BLOBs, in their room.
        K::MemoryEmbedded(p) => vec![
            Row::new("memory_embeddings", e)?
                .set("memory_id", text(p.memory_id.as_str()))
                .room(e)?
                .set("model", text(&p.model))
                .set("dimensions", big(p.vector.as_slice().len() as u64)?)
                .set("vector", Value::Blob(p.vector.to_le_bytes())),
        ],
        K::CommonsEmbedded(p) => vec![
            Row::new("commons_embeddings", e)?
                .set("note_id", text(&p.note_id))
                .room(e)?
                .set("model", text(&p.model))
                .set("dimensions", big(p.vector.as_slice().len() as u64)?)
                .set("vector", Value::Blob(p.vector.to_le_bytes())),
        ],
        // v1 Task 7 (D29, D37): verdicts and the quarantine, in their room.
        K::MemoryAudited(p) => vec![
            Row::new("memory_audits", e)?
                .set("memory_id", text(p.memory_id.as_str()))
                .room(e)?
                .set("day", e.day.map_or(Value::Null, int))
                .set("verdict", text(enum_str(&p.verdict)?))
                .set("reason", text(&p.reason)),
        ],
        K::MemoryQuarantined(p) => vec![
            Row::new("memory_quarantine", e)?
                .set("memory_id", text(p.memory_id.as_str()))
                .room(e)?
                .set("day", e.day.map_or(Value::Null, int))
                .set("reason", text(&p.reason))
                .set("via", opt(p.via.as_ref().map(|m| m.as_str()))),
        ],
        // v1 Task 8 (D36): the outbox, in the action's room.
        K::ActionSendStarted(p) => vec![mail_row(e, "action", p.action_id.as_str(), "started")?],
        K::ActionSent(p) => vec![
            mail_row(e, "action", p.action_id.as_str(), "sent")?
                .set("message_id", text(&p.message_id)),
        ],
        K::ActionSendFailed(p) => vec![
            mail_row(e, "action", p.action_id.as_str(), "failed")?.set("error", text(&p.error)),
        ],
        K::DigestSendStarted(p) => vec![mail_row(e, "digest", &p.date, "started")?],
        K::DigestSent(p) => vec![
            mail_row(e, "digest", &p.date, "sent")?.set("message_id", text(&p.message_id)),
        ],
        K::DigestSendFailed(p) => {
            vec![mail_row(e, "digest", &p.date, "failed")?.set("error", text(&p.error))]
        }
        // Chronicler: the story, in its room.
        K::ChronicleWritten(p) => vec![
            Row::new("chronicles", e)?
                .room(e)?
                .set("day", int(p.day))
                .set("chronicle", json(&p.chronicle)?)
                .set("dropped", json(&p.dropped)?)
                .set("compacted", opt_string(&p.compacted)),
        ],
        // v2 Task 4 (D45, D50): the supervisor's outcome, in its room.
        K::SupervisorJudged(p) => vec![
            Row::new("supervisor_verdicts", e)?
                .room(e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("day", int(day_required(e)?))
                .set("verdict", text(enum_str(&p.verdict)?))
                .set("reason", text(&p.reason)),
        ],
        K::SupervisorFailed(p) => vec![
            Row::new("supervisor_verdicts", e)?
                .room(e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("day", int(day_required(e)?))
                .set("verdict", text("failed"))
                .set("reason", text(&p.reason)),
        ],
        // v2.1 Task 3 (design v2.1 A7): the norms table.
        K::NormProposed(p) => vec![
            norm_row(e, "proposed", p.proposal_id.as_str())?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("norm_id", Value::Null)
                .set("version", Value::Null)
                .set("text", opt_string(&p.text))
                .set("replaces", opt_string(&p.replaces))
                .set("repeal", opt_string(&p.repeal)),
        ],
        K::NormPassed(p) => vec![
            norm_row(e, "passed", p.proposal_id.as_str())?
                .set("persona_id", text(p.by.as_str()))
                .set("norm_id", text(&p.norm_id))
                .set("version", int(p.version))
                .set("text", text(&p.text)),
        ],
        K::NormRepealed(p) => vec![
            norm_row(e, "repealed", p.proposal_id.as_str())?
                .set("persona_id", text(p.by.as_str()))
                .set("norm_id", text(&p.norm_id)),
        ],
        K::NormRejected(p) => vec![
            norm_row(e, "rejected", p.proposal_id.as_str())?.set("reason", text(&p.reason)),
        ],
        // v2.1 Task 4 (design v2.1 A8): the whispers table.
        K::WhisperSent(p) => vec![
            Row::new("whispers", e)?
                .room(e)?
                .set("day", e.day.map_or(Value::Null, int))
                .set("round", int(p.round))
                .set("from_id", text(p.from.as_str()))
                .set("to_id", text(p.to.as_str()))
                .set("text", text(&p.text)),
        ],
        // v3 Task 1: the coin ledger. One row per account touched.
        K::WealthMinted(p) => ledger(e, vec![(p.to.clone(), i64::from(p.amount))])?,
        K::WealthSpent(p) => {
            let mut lines = vec![(Account::Persona(p.by.clone()), -i64::from(p.amount))];
            if p.on != SpendOn::Founding {
                lines.push((Account::Treasury, i64::from(p.amount)));
            }
            ledger(e, lines)?
        }
        K::WealthPaid(p) => {
            // v4 Task 1: invariant: an `Account::Room(_)` appears only in a
            // debit or credit half, never with side `both` (it would net out
            // against the log's own treasury line in `ledger`).
            debug_assert!(
                p.side != PaySide::Both
                    || !matches!((&p.from, &p.to), (Account::Room(_), _) | (_, Account::Room(_))),
                "a room account in a both-sides payment"
            );
            let n = i64::from(p.amount);
            let mut lines = vec![];
            if p.side != PaySide::Credit {
                lines.push((p.from.clone(), -n));
            }
            if p.side != PaySide::Debit {
                lines.push((p.to.clone(), n));
            }
            ledger(e, lines)?
        }
        K::WealthTaxed(p) => {
            let mut lines: Vec<_> = p
                .taken
                .iter()
                .map(|(id, n)| (Account::Persona(id.clone()), -i64::from(*n)))
                .collect();
            lines.extend(
                p.shares
                    .iter()
                    .map(|(id, n)| (Account::Persona(id.clone()), i64::from(*n))),
            );
            lines.push((Account::Treasury, i64::from(p.treasury)));
            ledger(e, lines)?
        }
        K::WealthFined(p) => ledger(
            e,
            vec![
                (Account::Persona(p.persona.clone()), -i64::from(p.taken)),
                (Account::Treasury, i64::from(p.taken)),
            ],
        )?,
        K::WealthInherited(p) => {
            let mut lines = vec![(Account::Persona(p.from.clone()), -i64::from(p.amount))];
            lines.extend(
                p.children
                    .iter()
                    .map(|(id, n)| (Account::Persona(id.clone()), i64::from(*n))),
            );
            lines.push((Account::Treasury, i64::from(p.treasury)));
            ledger(e, lines)?
        }
        K::LoanMade(p) => {
            // v4 Task 1: a cross-room half moves only its own side.
            let n = i64::from(p.amount);
            let mut lines = vec![];
            if p.side != Some(PaySide::Credit) {
                lines.push((Account::Persona(p.lender.clone()), -n));
            }
            if p.side != Some(PaySide::Debit) {
                lines.push((Account::Persona(p.borrower.clone()), n));
            }
            ledger(e, lines)?
        }
        // v3.2 Task 2: a claim's payout (room: from the treasury; world:
        // new coins). Nothing paid, no row.
        K::ClaimSettled(p) if p.paid > 0 => {
            let n = i64::from(p.paid);
            let mut lines = vec![];
            if p.to == room_core::kinds::ClaimTo::Room {
                lines.push((Account::Treasury, -n));
            }
            lines.push((Account::Persona(p.claimant.clone()), n));
            ledger(e, lines)?
        }
        // v3.2 Task 4: the world desk moves the treasury.
        K::WorldProfit(p) if p.amount > 0 => {
            ledger(e, vec![(Account::Treasury, i64::from(p.amount))])?
        }
        K::WorldLoss(p) if p.amount > 0 => {
            ledger(e, vec![(Account::Treasury, -i64::from(p.amount))])?
        }
        K::BudgetShare(p) => vec![
            Row::new("budget_shares", e)?
                .room(e)?
                .set("day", int(p.day))
                .set("living_rooms", int(p.living_rooms))
                .set("configured_usd", real(p.configured_usd))
                .set("usd_per_day", real(p.usd_per_day))
                .set("share_usd", real(p.share_usd)),
        ],
        K::PersonaDeparted(p) => {
            let mut rows = vec![
                Row::new("persona_departures", e)?
                    .room(e)?
                    .set("persona_id", text(p.persona_id.as_str()))
                    .set("to_room", text(p.to.as_str()))
                    .set("reason", text(enum_str(&p.reason)?))
                    .set("move_id", text(&p.move_id))
                    .set("coins", int(p.coins))
                    .set("day", int(p.day)),
            ];
            rows.extend(ledger(
                e,
                vec![(Account::Persona(p.persona_id.clone()), -i64::from(p.coins))],
            )?);
            rows
        }
        K::PersonaArrived(p) => {
            let born = PersonaBorn {
                persona_id: p.persona_id.clone(),
                name: p.name.clone(),
                birth_kind: p.birth_kind,
                parents: p.parents.clone(),
                generation: p.generation,
                inherited_memory_ids: vec![],
                tools_allowed: p.tools_allowed.clone(),
                model: p.model.clone(),
                model_origin: p.model_origin.clone(),
                seeds: vec![],
                mix_fallback: None,
                origin: None,
                genotype: p.genotype.clone(),
                expressed: p.expressed.clone(),
                inherited: None,
                mutation: None,
            };
            let mut rows = vec![
                born_row(e, &born)?,
                Row::new("persona_arrivals", e)?
                    .room(e)?
                    .set("persona_id", text(p.persona_id.as_str()))
                    .set("from_room", text(p.from_room.as_str()))
                    .set("from_persona_id", text(p.from_persona_id.as_str()))
                    .set("move_id", text(&p.move_id))
                    .set("coins", int(p.coins))
                    .set("day", e.day.map_or(Value::Null, int)),
            ];
            if let (Some(g), Some(x)) = (&p.genotype, &p.expressed) {
                let basis = format!("arrived:{}/{}", p.from_room, p.from_persona_id);
                rows.push(genes_row(e, &p.persona_id, g, x, Some(&basis))?);
            }
            rows.extend(ledger(
                e,
                vec![(Account::Persona(p.persona_id.clone()), i64::from(p.coins))],
            )?);
            rows
        }
        K::RoomPaused(_)
        | K::StagnationNominated(_) // v2 Task 4: events only
        | K::StagnationDeferred(_) // v2 final fix wave (C1): events only
        | K::ChildWished(_) // v2 Task 5: events only
        | K::ChildWishLapsed(_)
        | K::ChronicleFailed(_) // chronicler: events only
        | K::NewsArrived(_) // news from outside: events only
        | K::NewsFailed(_)
        | K::FloorGiven(_) // v2.2 Task 5b (G18): events only
        | K::FloorSpent(_)
        | K::HumanShown(_) // reply reaches requester: events only
        | K::OperatorSaid(_) // operator broadcast: events only
        | K::OutcomeShown(_) // requester learns outcome: events only
        | K::LoanDue(_)
        | K::LoanRepaid(_)
        | K::PactProposed(_)
        | K::PactAccepted(_)
        | K::ActProposed(_)
        | K::ActPassed(_)
        | K::ActRejected(_)
        | K::NeighboursShown(_)
        | K::EnvoyAgreed(_)
        | K::EnvoySent(_)
        | K::EnvoyArrived(_)
        | K::EnvoyReturned(_)
        | K::EnvoyLapsed(_)
        | K::PetitionFiled(_)
        | K::PetitionAdmitted(_)
        | K::PetitionLapsed(_)
        | K::FoundingProposed(_)
        | K::FoundingJoined(_)
        | K::FoundingLapsed(_)
        | K::RoomFounded(_) // v3 Task 1: events only
        | K::NewcomerLapsed(_) // v3.1 Task 2: events only
        | K::ClaimFiled(_) // v3.2 Task 2: events only
        | K::ClaimSettled(_) // v3.2 Task 2: nothing paid
        | K::JobPosted(_) // v3.2 Task 3: events only
        | K::JobAwarded(_)
        | K::JobCancelled(_)
        | K::WorldProfit(_) // v3.2 Task 4: 0 coins
        | K::WorldLoss(_)
        | K::WorldCost(_)
        // v4 Task 1: events only (the coin halves are `wealth.paid`).
        | K::TiesOffered(_)
        | K::TiesOpened(_)
        | K::TiesLapsed(_)
        | K::TiesClosed(_)
        | K::BoardPosted(_)
        | K::MergeOffered(_)
        | K::MergeLapsed(_)
        | K::MergeAgreed(_)
        | K::RoomMerged(_)
        | K::MergeReceived(_)
        | K::FoundingEndowed(_)
        | K::ChronicleRequested(_) // chronicle backfill: events only
        | K::EmbedDisabledForDay(_) // v1 Task 5 fix round 1: events only
        | K::AuditStarted(_) // v1 Task 7: events only
        | K::AuditFailed(_)
        | K::RoomResumed(_)
        | K::RoomCollapsed(_)
        | K::RoomEnded(_)
        | K::MemoryDistilled(_)
        | K::PersonaSeated(_)
        | K::StagnationFlagged(_)
        | K::RuleProposed(_)
        | K::RuleVoted(_)
        | K::RuleRejected(_)
        | K::ReflectionFailed(_)
        | K::ActionReplied(_)
        | K::ActionClamped(_)
        | K::HumanNudged(_)
        | K::HumanReplied(_)
        | K::HumanSilent(_)
        | K::KillPulled(_)
        | K::StoreUpgraded(_) // v1 Task 1
        // v2 Task 3: events only; `Store::persona_gene` and
        // `Store::model_switch` read them from the log.
        | K::PersonaGeneRecorded(_)
        | K::PersonaModelFallback(_)
        | K::PersonaModelRestored(_)
        // v2.1 Task 2: events only; `Store::tools_granted` reads them
        // from the log. A pass's turn is the `turns` row of its
        // `turn.spoken`.
        | K::TurnPassed(_)
        | K::PersonaToolsGranted(_)
        // v2.1 Task 7: events only; `Store::rule_retired` reads it, and
        // `Store::current_rules` leaves a retired rule out.
        | K::RuleRetired(_) => vec![],
    };
    Ok(rows)
}

// v2.1 Task 3
fn norm_row(e: &Event, phase: &str, proposal: &str) -> Result<Row, StoreError> {
    Ok(Row::new("norms", e)?
        .room(e)?
        .set("day", e.day.map_or(Value::Null, int))
        .set("phase", text(phase))
        .set("proposal_id", text(proposal)))
}

fn day_row(e: &Event, day: u32, phase: &str) -> Result<Row, StoreError> {
    Ok(Row::new("days", e)?
        .set("session_id", session_required(e)?)
        .set("day", int(day))
        .set("phase", text(phase)))
}

/// A `turns` row; a turn needs the envelope's day and round.
fn turn_row(
    e: &Event,
    persona: &room_core::id::PersonaId,
    slot: u32,
    phase: &str,
) -> Result<Row, StoreError> {
    Ok(Row::new("turns", e)?
        .turn(e)
        .session(e)
        .set("day", int(day_required(e)?))
        .set("round", int(round_required(e)?))
        .set("slot", int(slot))
        .set("phase", text(phase))
        .set("persona_id", text(persona.as_str())))
}

fn day_required(e: &Event) -> Result<u32, StoreError> {
    e.day
        .ok_or_else(|| StoreError::Refused(format!("{} needs a day", e.body.name())))
}

fn round_required(e: &Event) -> Result<u32, StoreError> {
    e.round
        .ok_or_else(|| StoreError::Refused(format!("{} needs a round", e.body.name())))
}

fn session_required(e: &Event) -> Result<Value, StoreError> {
    e.session_id
        .as_ref()
        .map(|s| text(s.as_str()))
        .ok_or_else(|| StoreError::Refused(format!("{} needs a session_id", e.body.name())))
}

// v1 Task 8
fn mail_row(e: &Event, mail: &str, mail_id: &str, phase: &str) -> Result<Row, StoreError> {
    Ok(Row::new("mail_sends", e)?
        .set("mail", text(mail))
        .set("mail_id", text(mail_id))
        .set("phase", text(phase))
        .session(e))
}

fn decision_row(
    e: &Event,
    action_id: &room_core::id::ActionId,
    state: &str,
    note: &Option<String>,
) -> Result<Row, StoreError> {
    Ok(Row::new("actions", e)?
        .set("action_id", text(action_id.as_str()))
        .set("state", text(state))
        .set("decided_by", text(&e.actor.id))
        .set("note", opt_string(note))
        .session(e))
}

// v2.2 Task 2: split out of `project` (a birth may add a genes row too).
/// The `personas` row of a `persona.born`.
fn born_row(e: &Event, p: &PersonaBorn) -> Result<Row, StoreError> {
    Row::new("personas", e)?
        .set("persona_id", text(p.persona_id.as_str()))
        .set("name", text(&p.name))
        .set("birth_kind", text(enum_str(&p.birth_kind)?))
        .set("parents", json(&p.parents)?)
        .set("generation", int(p.generation))
        .set("birth_day", e.day.map_or(Value::Null, int))
        .set("inherited_memory_ids", json(&p.inherited_memory_ids)?)
        .set("tools_allowed", json(&p.tools_allowed)?) // retarget Task 4
        // v2 Task 1: the gene, NULL without one.
        .set(
            "model_provider",
            opt(p.model.as_ref().map(|m| m.provider.as_str())),
        )
        .set(
            "model_name",
            opt(p.model.as_ref().map(|m| m.model.as_str())),
        )
        .set(
            "model_reasoning",
            match p.model.as_ref().and_then(|m| m.reasoning) {
                Some(r) => text(enum_str(&r)?),
                None => Value::Null,
            },
        )
        .set(
            "model_origin",
            match &p.model_origin {
                Some(o) => json(o)?,
                None => Value::Null,
            },
        )
        .room(e)
}

// v2.2 Task 2 (migration 14)
/// A `persona_genes` row: `basis` is `None` for a genotype given at birth.
fn genes_row(
    e: &Event,
    persona: &room_core::id::PersonaId,
    genotype: &room_core::traits::Genotype,
    expressed: &room_core::traits::Expressed,
    basis: Option<&str>,
) -> Result<Row, StoreError> {
    Row::new("persona_genes", e)?
        .set("persona_id", text(persona.as_str()))
        .set("genotype", json(genotype)?)
        .set("expressed", json(expressed)?)
        .set("basis", opt(basis))
        .room(e)
}

// v3 Task 1 (migration 15)
/// The `wealth_ledger` rows of one event: one per account, `line` from 0 in
/// the order given (debits, then credits). An account named twice has its
/// deltas summed into its first line.
fn ledger(e: &Event, lines: Vec<(Account, i64)>) -> Result<Vec<Row>, StoreError> {
    let mut merged: Vec<(String, i64)> = vec![];
    for (account, delta) in lines {
        let key = crate::wealth::account_key(&account);
        match merged.iter_mut().find(|(k, _)| *k == key) {
            Some((_, d)) => *d += delta,
            None => merged.push((key, delta)),
        }
    }
    merged
        .into_iter()
        .zip(0i64..)
        .map(|((account, delta), line)| {
            Ok(Row::new("wealth_ledger", e)?
                .room(e)?
                .set("line", int(line))
                .set("day", e.day.map_or(Value::Null, int))
                .set("account", text(account))
                .set("delta", int(delta))
                .set("kind", text(e.body.name())))
        })
        .collect()
}
