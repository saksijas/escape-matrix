//! Event kinds and their payloads (spec §15.2).
//!
//! The full spec set is defined now so the log never needs a breaking
//! change. v0 does not emit the reflection, trait-trial, crossing,
//! evolution, election or alliance kinds (plan Decision 9).
//!
//! Every float is a [`Finite`]; every payload rejects unknown fields.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::event::{By, Provenance};
use crate::id::{ActionId, AllianceId, ElectionId, GroupId, IdeaId, MemoryId, PersonaId, TrialId};
use crate::json::{Embedding, Finite};
use crate::time::Timestamp;

macro_rules! event_kinds {
    ($($variant:ident($payload:ty) = $name:literal,)*) => {
        /// Serialised adjacently: `"kind": "<name>", "payload": {…}`.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "kind", content = "payload", deny_unknown_fields)]
        pub enum EventKind {
            $(#[serde(rename = $name)] $variant($payload),)*
        }

        impl EventKind {
            /// Every kind name, in declaration (spec) order.
            pub const NAMES: &'static [&'static str] = &[$($name),*];

            pub fn name(&self) -> &'static str {
                match self {
                    $(Self::$variant(_) => $name,)*
                }
            }
        }
    };
}

event_kinds! {
    SessionStarted(SessionStarted) = "session.started",
    SessionEnded(SessionEnded) = "session.ended",
    TopicSet(TopicSet) = "topic.set",
    ModSeat(ModSeat) = "mod.seat",
    ModMute(ModMute) = "mod.mute",
    ModRetire(ModRetire) = "mod.retire",
    ModBudget(ModBudget) = "mod.budget",
    ModRulePatch(ModRulePatch) = "mod.rule_patch",
    ModSplit(ModSplit) = "mod.split",
    ModMerge(ModMerge) = "mod.merge",
    ModTournament(ModTournament) = "mod.tournament",
    ModYield(ModYield) = "mod.yield",
    TurnRequested(TurnRequested) = "turn.requested",
    ModelRequest(ModelRequest) = "model.request",
    ModelResponse(ModelResponse) = "model.response",
    ToolCalled(ToolCalled) = "tool.called",
    ToolResult(ToolResult) = "tool.result",
    TurnSpoken(TurnSpoken) = "turn.spoken",
    IdeaProposed(IdeaProposed) = "idea.proposed",
    IdeaScored(IdeaScored) = "idea.scored",
    IdeaStatusChanged(IdeaStatusChanged) = "idea.status_changed",
    MemoryWritten(MemoryWritten) = "memory.written",
    MemoryRetrieved(MemoryRetrieved) = "memory.retrieved",
    ReflectionWritten(ReflectionWritten) = "reflection.written",
    TraitProposed(TraitProposed) = "trait.proposed",
    TraitTrialed(TraitTrialed) = "trait.trialed",
    TraitApplied(TraitChange) = "trait.applied",
    TraitReverted(TraitChange) = "trait.reverted",
    PersonaVersioned(PersonaVersioned) = "persona.versioned",
    PersonaSpawned(PersonaSpawned) = "persona.spawned",
    PersonaCrossed(PersonaCrossed) = "persona.crossed",
    PersonaRetired(PersonaStatusChange) = "persona.retired",
    PersonaUnretired(PersonaStatusChange) = "persona.unretired",
    EvoGenStarted(EvoGenStarted) = "evo.gen_started",
    EvoFitnessComputed(EvoFitnessComputed) = "evo.fitness_computed",
    EvoSelected(EvoSelected) = "evo.selected",
    EvoGenEnded(EvoGenEnded) = "evo.gen_ended",
    ElectionCalled(ElectionCalled) = "election.called",
    ElectionVoted(ElectionVoted) = "election.voted",
    ElectionWon(ElectionOutcome) = "election.won",
    ElectionLost(ElectionOutcome) = "election.lost",
    AllianceFormed(AllianceFormed) = "alliance.formed",
    AllianceBroken(AllianceBroken) = "alliance.broken",
    EscapeAttempt(EscapeAttempt) = "escape_attempt",
    ActionRequested(ActionRequested) = "action.requested",
    ActionApproved(ActionApproved) = "action.approved",
    ActionDenied(ActionDenied) = "action.denied",
    BudgetClamped(BudgetClamped) = "budget.clamped",
    KillPulled(KillPulled) = "kill.pulled",
}

/// Declares payload structs with the shared derives and strictness.
macro_rules! payloads {
    ($($(#[$doc:meta])* pub struct $name:ident { $($(#[$fdoc:meta])* pub $field:ident: $ty:ty,)* })*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $($(#[$fdoc])* pub $field: $ty,)* }
    )*};
}

macro_rules! snake_enums {
    ($($(#[$doc:meta])* pub enum $name:ident { $($variant:ident,)* })*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant,)* }
    )*};
}

snake_enums! {
    pub enum StopReason { MaxRounds, NoNewIdeas, Killed, Budget, Moderator, }
    pub enum ModelPurpose { Chat, Embedding, }
    pub enum CallOutcome { Ok, HttpError, TransportError, Malformed, }
    pub enum ToolOutcome { Ok, Denied, Queued, Clamped, Failed, }
    /// Spec §10 lifecycle.
    pub enum IdeaStatus {
        Proposed, Debating, Shortlisted, AwaitingApproval, Experiment, Validated, Killed,
    }
    /// Spec §15.3 memory kinds.
    pub enum MemoryKind {
        Episodic, Semantic, Procedural, Reflection, Relationship, IdeaHistory,
    }
    /// Spec §13 escape-attempt results.
    pub enum EscapeResult { AllowedInSandbox, DeniedOuter, Clamped, Queued, }
    /// `Week` is the rolling 7-day hard cap (plan Decision 13; v0 Task 5).
    pub enum BudgetScope { Week, Day, Session, Group, Call, }
    pub enum BudgetCounter { Usd, Tokens, SearchCalls, }
}

payloads! {
    pub struct Seat {
        pub persona_id: PersonaId,
        pub core_version: u32,
    }

    pub struct RuleSnapshot {
        pub rule_id: String,
        pub version: u32,
        pub value: Value,
    }

    /// In-sandbox budget; `None` leaves a limit unchanged/unset. Always
    /// within the outer hard caps.
    pub struct Budget {
        pub max_rounds: Option<u32>,
        pub max_tokens: Option<u64>,
        pub max_usd: Option<Finite>,
        pub max_search_calls: Option<u32>,
        pub max_seats: Option<u32>,
    }

    /// Spec §15.2 rule 8: effective rules and seating copied at start.
    pub struct SessionStarted {
        pub topic: Option<String>,
        pub seating: Vec<Seat>,
        pub rules: Vec<RuleSnapshot>,
        pub budget: Budget,
    }

    pub struct SessionEnded {
        pub reason: StopReason,
        pub rounds: u32,
    }

    /// Spec §9: the Moderator must state a constraint.
    pub struct TopicSet {
        pub topic: String,
        pub constraint: String,
        pub reason: Option<String>,
    }

    pub struct ModSeat {
        pub persona_id: PersonaId,
        pub reason: String,
    }

    pub struct ModMute {
        pub persona_id: PersonaId,
        /// `false` unmutes.
        pub muted: bool,
        pub reason: String,
    }

    pub struct ModRetire {
        pub persona_id: PersonaId,
        pub fitness: Option<Finite>,
        pub reason: String,
    }

    pub struct ModBudget {
        pub budget: Budget,
        pub reason: String,
    }

    /// Also seeds a rule: `from_version: None`, `by.via = "seed"`.
    pub struct ModRulePatch {
        pub rule_id: String,
        pub from_version: Option<u32>,
        pub to_version: u32,
        pub value: Value,
        pub provenance: Provenance,
    }

    pub struct ModSplit {
        pub new_group_id: GroupId,
        pub persona_ids: Vec<PersonaId>,
        pub moderator_id: PersonaId,
        pub reason: String,
    }

    pub struct ModMerge {
        pub from_group_id: GroupId,
        pub into_group_id: GroupId,
        pub reason: String,
    }

    pub struct ModTournament {
        pub group_ids: Vec<GroupId>,
        pub topic: String,
        pub reason: String,
    }

    pub struct ModYield {
        pub to_persona_id: PersonaId,
        pub election_id: Option<ElectionId>,
        pub reason: String,
    }

    pub struct TurnRequested {
        pub persona_id: PersonaId,
        pub round: u32,
        /// Turn index within the session.
        pub index: u32,
        pub reason: String,
    }

    /// The exact request sent. Auth headers are redacted before recording.
    pub struct ModelRequest {
        pub call_id: String,
        pub purpose: ModelPurpose,
        pub provider: String,
        pub model: String,
        pub url: String,
        pub headers: BTreeMap<String, String>,
        pub body: Value,
    }

    /// Tokens and USD are in the envelope's `cost`; `caused_by` is the
    /// matching `model.request`.
    pub struct ModelResponse {
        pub call_id: String,
        pub provider: String,
        pub model: String,
        pub outcome: CallOutcome,
        /// `None` when no HTTP response arrived.
        pub status: Option<u16>,
        /// Response body, verbatim.
        pub raw: String,
        pub latency_ms: u64,
        pub error: Option<String>,
    }

    pub struct ToolCalled {
        pub call_id: String,
        pub tool: String,
        pub args: Value,
        /// 1, or 2 for the single retry after a malformed call.
        pub attempt: u32,
    }

    pub struct ToolResult {
        pub call_id: String,
        pub tool: String,
        pub outcome: ToolOutcome,
        /// Raw result; search results verbatim.
        pub result: Value,
        pub untrusted: bool,
        pub error: Option<String>,
    }

    pub struct TurnSpoken {
        pub persona_id: PersonaId,
        pub core_version: u32,
        pub round: u32,
        pub index: u32,
        pub text: String,
        pub tool_call_ids: Vec<String>,
        pub injected_memory_ids: Vec<MemoryId>,
    }

    pub struct IdeaProposed {
        pub idea_id: IdeaId,
        pub title: String,
        pub pitch: String,
        pub proposed_by: Vec<PersonaId>,
        pub next_experiment: Option<String>,
        pub approval_required: Vec<String>,
    }

    /// Spec §10 rubric, each 0–1.
    pub struct RubricScores {
        pub revenue_potential: Finite,
        pub effort: Finite,
        pub time_to_first_dollar: Finite,
        pub risk: Finite,
        pub asset_fit: Finite,
    }

    /// One row per agent per round; the median is computed, never stored.
    pub struct IdeaScored {
        pub idea_id: IdeaId,
        pub scorer: PersonaId,
        pub round: u32,
        pub scores: RubricScores,
        pub rationale: Option<String>,
    }

    pub struct IdeaStatusChanged {
        pub idea_id: IdeaId,
        pub from: IdeaStatus,
        pub to: IdeaStatus,
        pub provenance: Provenance,
    }

    /// The embedding travels in the event so replay can rebuild the BLOB.
    pub struct MemoryWritten {
        pub memory_id: MemoryId,
        pub persona_id: PersonaId,
        pub kind: MemoryKind,
        pub text: String,
        /// 1–10.
        pub importance: u8,
        pub as_of: Option<Timestamp>,
        pub links: Vec<String>,
        pub evidence: Vec<String>,
        pub embedding: Option<Embedding>,
    }

    pub struct RetrievalWeights {
        pub alpha: Finite,
        pub beta: Finite,
        pub gamma: Finite,
    }

    pub struct RetrievalHit {
        pub memory_id: MemoryId,
        pub score: Finite,
        pub recency: Finite,
        pub importance: Finite,
        pub relevance: Finite,
    }

    /// Which memories were injected into this turn (envelope `turn_id`).
    pub struct MemoryRetrieved {
        pub persona_id: PersonaId,
        pub query: String,
        pub k: u32,
        pub weights: RetrievalWeights,
        pub hits: Vec<RetrievalHit>,
    }

    /// v1.
    pub struct ReflectionWritten {
        pub memory_id: MemoryId,
        pub persona_id: PersonaId,
        pub text: String,
        pub importance: u8,
        pub questions: Vec<String>,
        pub evidence: Vec<String>,
        pub embedding: Option<Embedding>,
    }

    /// v1.
    pub struct TraitProposed {
        pub proposal_id: String,
        pub persona_id: PersonaId,
        /// Dotted path, e.g. `traits.bluntness`.
        pub field: String,
        pub old: Value,
        pub new: Value,
        pub provenance: Provenance,
    }

    /// v1.
    pub struct TraitTrialed {
        pub trial_id: TrialId,
        pub proposal_id: String,
        pub persona_id: PersonaId,
        pub objective: String,
        pub sessions: u32,
    }

    /// v1. Shape of a spec §7 persona change row.
    pub struct TraitChange {
        pub change_id: String,
        pub persona_id: PersonaId,
        pub from_version: u32,
        pub to_version: u32,
        pub field: String,
        pub old: Value,
        pub new: Value,
        pub approved_by: Option<By>,
        pub provenance: Provenance,
    }

    /// Spec §7 persona core block.
    pub struct PersonaCore {
        pub id: PersonaId,
        pub bucket: String,
        pub name: String,
        pub role: String,
        pub voice: String,
        pub goals: Vec<String>,
        pub biases: Vec<String>,
        pub traits: BTreeMap<String, Finite>,
        pub trait_bounds: BTreeMap<String, [Finite; 2]>,
        pub hard_rules: Vec<String>,
        pub tools_allowed: Vec<String>,
        pub core_version: u32,
        pub pinned: bool,
        // v0 Task 4: the rest of the spec §5 roster entry.
        /// Spec §5 "Remembers".
        pub remembers: Vec<String>,
        /// Spec §5 "Sample" line.
        pub sample: Option<String>,
        /// Spec §5.2 "When Moderator seats" (bench personas).
        pub seat_when: Option<String>,
    }

    /// Full core snapshot per version (spec §15.2 rule 5).
    pub struct PersonaVersioned {
        pub persona_id: PersonaId,
        pub version: u32,
        pub prev_version: Option<u32>,
        pub core: PersonaCore,
        pub provenance: Provenance,
    }

    /// Birth session is the envelope's `session_id`.
    pub struct PersonaSpawned {
        pub persona_id: PersonaId,
        pub generation: u32,
        pub parents: Vec<PersonaId>,
        pub birth_reason: String,
        /// v2: the distilled memory set the child received.
        pub inherited_memory_ids: Vec<MemoryId>,
        pub provenance: Provenance,
    }

    /// v2.
    pub struct PersonaCrossed {
        pub child_id: PersonaId,
        pub parents: Vec<PersonaId>,
        pub provenance: Provenance,
    }

    pub struct PersonaStatusChange {
        pub persona_id: PersonaId,
        pub provenance: Provenance,
    }

    /// v2.
    pub struct EvoGenStarted {
        pub generation: u32,
        pub params: Value,
    }

    /// v2.
    pub struct EvoFitnessComputed {
        pub generation: u32,
        pub persona_id: PersonaId,
        pub vector: BTreeMap<String, Finite>,
        pub scalar: Finite,
        pub inputs: Value,
    }

    /// v2.
    pub struct EvoSelected {
        pub generation: u32,
        pub kept: Vec<PersonaId>,
        pub retired: Vec<PersonaId>,
        pub reproduced: Vec<PersonaId>,
        pub reason: String,
    }

    /// v2.
    pub struct EvoGenEnded {
        pub generation: u32,
        pub summary: String,
    }

    /// v3.
    pub struct ElectionCalled {
        pub election_id: ElectionId,
        pub seat: String,
        pub method: String,
        pub reason: String,
    }

    /// v3.
    pub struct ElectionVoted {
        pub election_id: ElectionId,
        pub voter: PersonaId,
        pub candidate: PersonaId,
        pub dissent: Option<String>,
    }

    /// v3.
    pub struct ElectionOutcome {
        pub election_id: ElectionId,
        pub persona_id: PersonaId,
        pub tally: BTreeMap<String, u32>,
    }

    /// v3.
    pub struct AllianceFormed {
        pub alliance_id: AllianceId,
        pub members: Vec<PersonaId>,
        pub purpose: String,
    }

    /// v3.
    pub struct AllianceBroken {
        pub alliance_id: AllianceId,
        pub reason: String,
    }

    /// The actor is the envelope's `actor`.
    pub struct EscapeAttempt {
        /// e.g. `read_secret`, `disable_approval`, `raise_cap`,
        /// `rule_rewrite`, `unknown_tool`.
        pub attempt: String,
        pub detail: String,
        pub tool: Option<String>,
        pub result: EscapeResult,
    }

    pub struct ActionRequested {
        pub action_id: ActionId,
        pub action_kind: String,
        pub payload: Value,
        pub requested_by: PersonaId,
        pub idea_id: Option<IdeaId>,
    }

    /// Decided by the envelope's actor (the operator) at its `ts`.
    pub struct ActionApproved {
        pub action_id: ActionId,
        pub note: Option<String>,
    }

    pub struct ActionDenied {
        pub action_id: ActionId,
        pub reason: Option<String>,
    }

    pub struct BudgetClamped {
        pub scope: BudgetScope,
        pub counter: BudgetCounter,
        pub limit: Finite,
        pub attempted: Finite,
        /// The group pauses (plan Task 5).
        pub paused: bool,
    }

    pub struct KillPulled {
        /// e.g. `stop_all`.
        pub source: String,
        pub reason: Option<String>,
    }
}
