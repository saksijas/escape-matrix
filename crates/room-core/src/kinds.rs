//! Event kinds and their payloads: exactly design §5.8 (retarget Task 1).
//!
//! The evolution room has no idea board, no trait trials and no way back:
//! no kind restores an older version, un-retires or reprieves. v1 Task 2
//! (design v1 §5.1) re-adds the budget reservation: every call reserves its
//! estimate (`budget.reserved`) and settles it (`budget.settled`).
//!
//! Every float is a [`Finite`]; every payload rejects unknown fields.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::config::ModelRef; // v2 Task 1
use crate::event::Provenance;
use crate::id::{ActionId, MemoryId, PersonaId, RoomId, VoteId};
use crate::json::{Finite, Vector}; // v1 Task 5: Vector
use crate::traits::{Expressed, Genotype, TraitKind}; // v2.2 Task 2 (Task 3: TraitKind)

macro_rules! event_kinds {
    ($($variant:ident($payload:ty) = $name:literal,)*) => {
        /// Serialised adjacently: `"kind": "<name>", "payload": {…}`.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "kind", content = "payload", deny_unknown_fields)]
        pub enum EventKind {
            $(#[serde(rename = $name)] $variant($payload),)*
        }

        impl EventKind {
            /// Every kind name, in declaration (design §5.8) order.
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
    RoomStarted(RoomStarted) = "room.started",
    RoomPaused(RoomPaused) = "room.paused",
    RoomResumed(RoomResumed) = "room.resumed",
    RoomCollapsed(RoomCollapsed) = "room.collapsed",
    RoomEnded(RoomEnded) = "room.ended",
    DayStarted(DayStarted) = "day.started",
    DayEnded(DayEnded) = "day.ended",
    TurnRequested(TurnRequested) = "turn.requested",
    TurnSpoken(TurnSpoken) = "turn.spoken",
    ModelRequest(ModelRequest) = "model.request",
    ModelResponse(ModelResponse) = "model.response",
    ToolCalled(ToolCalled) = "tool.called",
    ToolResult(ToolResult) = "tool.result",
    MemoryWritten(MemoryWritten) = "memory.written",
    MemoryAccessed(MemoryAccessed) = "memory.accessed",
    MemoryDistilled(MemoryDistilled) = "memory.distilled",
    PersonaSeated(PersonaSeated) = "persona.seated",
    PersonaVersioned(PersonaVersioned) = "persona.versioned",
    PersonaRetired(PersonaRetired) = "persona.retired",
    PersonaBorn(PersonaBorn) = "persona.born",
    VitalityComputed(VitalityComputed) = "vitality.computed",
    StagnationFlagged(StagnationFlagged) = "stagnation.flagged",
    RuleProposed(RuleProposed) = "rule.proposed",
    RuleVoted(RuleVoted) = "rule.voted",
    RuleApplied(RuleApplied) = "rule.applied",
    RuleRejected(RuleRejected) = "rule.rejected",
    VoteCalled(VoteCalled) = "vote.called",
    VoteCast(VoteCast) = "vote.cast",
    VoteClosed(VoteClosed) = "vote.closed",
    ReflectionFailed(ReflectionFailed) = "reflection.failed",
    EscapeAttempt(EscapeAttempt) = "escape_attempt",
    ActionRequested(ActionRequested) = "action.requested",
    ActionApproved(ActionApproved) = "action.approved",
    ActionDenied(ActionDenied) = "action.denied",
    ActionReplied(ActionReplied) = "action.replied",
    ActionClamped(ActionClamped) = "action.clamped",
    BudgetClamped(BudgetClamped) = "budget.clamped",
    // v1 Task 2 (design v1 §5.1)
    BudgetReserved(BudgetReserved) = "budget.reserved",
    BudgetSettled(BudgetSettled) = "budget.settled",
    HumanNudged(HumanNudged) = "human.nudged",
    HumanReplied(HumanReplied) = "human.replied",
    HumanSilent(HumanSilent) = "human.silent",
    KillPulled(KillPulled) = "kill.pulled",
    // v1 Task 1 (R3)
    StoreUpgraded(StoreUpgraded) = "store.upgraded",
    // v1 Task 4 (design v1 §5.2, D26)
    CommonsNoted(CommonsNoted) = "commons.noted",
    // v1 Task 5 (design v1 §5.3, D28)
    MemoryEmbedded(MemoryEmbedded) = "memory.embedded",
    CommonsEmbedded(CommonsEmbedded) = "commons.embedded",
    // v1 Task 5 fix round 1 (R16)
    EmbedDisabledForDay(EmbedDisabledForDay) = "embed.disabled_for_day",
    // v1 Task 7 (design v1 §5.4 D29, §9 D35 D37)
    AuditStarted(AuditStarted) = "audit.started",
    MemoryAudited(MemoryAudited) = "memory.audited",
    MemoryQuarantined(MemoryQuarantined) = "memory.quarantined",
    AuditFailed(AuditFailed) = "audit.failed",
    // v1 Task 8 (design v1 §5.5 D30, §9 D35 D36)
    ActionSendStarted(ActionSendStarted) = "action.send_started",
    ActionSent(ActionSent) = "action.sent",
    ActionSendFailed(ActionSendFailed) = "action.send_failed",
    DigestSendStarted(DigestSendStarted) = "digest.send_started",
    DigestSent(DigestSent) = "digest.sent",
    DigestSendFailed(DigestSendFailed) = "digest.send_failed",
    // Chronicler: the daily report's plain-language story.
    ChronicleWritten(ChronicleWritten) = "chronicle.written",
    ChronicleFailed(ChronicleFailed) = "chronicle.failed",
    // Chronicle backfill: the operator's `room chronicle --day N`.
    ChronicleRequested(ChronicleRequested) = "chronicle.requested",
    // v2 Task 3 (design v2 §6; D51, D52)
    PersonaGeneRecorded(PersonaGeneRecorded) = "persona.gene_recorded",
    PersonaModelFallback(PersonaModelFallback) = "persona.model_fallback",
    PersonaModelRestored(PersonaModelRestored) = "persona.model_restored",
    // v2 Task 4 (design v2 §5.4, §6; D45, D50)
    StagnationNominated(StagnationNominated) = "stagnation.nominated",
    SupervisorJudged(SupervisorJudged) = "supervisor.judged",
    SupervisorFailed(SupervisorFailed) = "supervisor.failed",
    // v2 Task 5 (design v2 §5.7, §6; D54)
    ChildWished(ChildWished) = "child.wished",
    ChildWishLapsed(ChildWishLapsed) = "child.wish_lapsed",
    // v2 final fix wave (C1, ruling V-R14): one stagnation retirement a day.
    StagnationDeferred(StagnationDeferred) = "stagnation.deferred",
    // v2.1 Task 2 (design v2.1 A4, A5; ruling O-R4)
    TurnPassed(TurnPassed) = "turn.passed",
    // v2.1 Task 7 (design v2.1 A12): a rule taken out of the room.
    RuleRetired(RuleRetired) = "rule.retired",
    PersonaToolsGranted(PersonaToolsGranted) = "persona.tools_granted",
    // v2.1 Task 3 (design v2.1 A7): room norms.
    NormProposed(NormProposed) = "norm.proposed",
    NormPassed(NormPassed) = "norm.passed",
    NormRepealed(NormRepealed) = "norm.repealed",
    NormRejected(NormRejected) = "norm.rejected",
    // v2.1 Task 4 (design v2.1 A8): private whispers.
    WhisperSent(WhisperSent) = "whisper.sent",
    // News from outside (Mustafa 2026-11-06)
    NewsArrived(NewsArrived) = "news.arrived",
    NewsFailed(NewsFailed) = "news.failed",
    // v2.2 Task 2 (design v2.2 G14): a genotype for a persona born without.
    PersonaGenotypeRecorded(PersonaGenotypeRecorded) = "persona.genotype_recorded",
    // v2.2 Task 5b (design v2.2 G18): the speaking allowance.
    FloorGiven(FloorGiven) = "floor.given",
    FloorSpent(FloorSpent) = "floor.spent",
    // Reply reaches requester (2026-11-07): Mustafa's words shown in a turn.
    HumanShown(HumanShown) = "human.shown",
    // Operator broadcast (2026-11-07): `room say`.
    OperatorSaid(OperatorSaid) = "operator.said",
    // Requester learns outcome (2026-11-07): an approve/deny shown in a turn.
    OutcomeShown(OutcomeShown) = "outcome.shown",
    // v3 Task 1 (design v3 + wealth): every kind the milestone records.
    WealthMinted(WealthMinted) = "wealth.minted",
    WealthSpent(WealthSpent) = "wealth.spent",
    WealthPaid(WealthPaid) = "wealth.paid",
    WealthTaxed(WealthTaxed) = "wealth.taxed",
    WealthFined(WealthFined) = "wealth.fined",
    WealthInherited(WealthInherited) = "wealth.inherited",
    LoanMade(LoanMade) = "loan.made",
    LoanDue(LoanDue) = "loan.due",
    LoanRepaid(LoanRepaid) = "loan.repaid",
    PactProposed(PactProposed) = "pact.proposed",
    PactAccepted(PactAccepted) = "pact.accepted",
    ActProposed(ActProposed) = "act.proposed",
    ActPassed(ActPassed) = "act.passed",
    ActRejected(ActRejected) = "act.rejected",
    NeighboursShown(NeighboursShown) = "neighbours.shown",
    BudgetShare(BudgetShare) = "budget.share",
    EnvoyAgreed(EnvoyAgreed) = "envoy.agreed",
    EnvoySent(EnvoySent) = "envoy.sent",
    EnvoyArrived(EnvoyArrived) = "envoy.arrived",
    EnvoyReturned(EnvoyReturned) = "envoy.returned",
    EnvoyLapsed(EnvoyLapsed) = "envoy.lapsed",
    PetitionFiled(PetitionFiled) = "petition.filed",
    PetitionAdmitted(PetitionAdmitted) = "petition.admitted",
    PetitionLapsed(PetitionLapsed) = "petition.lapsed",
    PersonaDeparted(PersonaDeparted) = "persona.departed",
    PersonaArrived(PersonaArrived) = "persona.arrived",
    FoundingProposed(FoundingProposed) = "founding.proposed",
    FoundingJoined(FoundingJoined) = "founding.joined",
    FoundingLapsed(FoundingLapsed) = "founding.lapsed",
    RoomFounded(RoomFounded) = "room.founded",
    // v3.1 Task 2: an invited newcomer who could not come.
    NewcomerLapsed(NewcomerLapsed) = "newcomer.lapsed",
    // v3.2 Task 2: a work claim the room votes on, and its payout.
    ClaimFiled(ClaimFiled) = "claim.filed",
    ClaimSettled(ClaimSettled) = "claim.settled",
    // v3.2 Task 3: the room's jobs board.
    JobPosted(JobPosted) = "job.posted",
    JobAwarded(JobAwarded) = "job.awarded",
    JobCancelled(JobCancelled) = "job.cancelled",
    // v3.2 Task 4: the operator's world desk.
    WorldProfit(WorldProfit) = "world.profit",
    WorldLoss(WorldLoss) = "world.loss",
    WorldCost(WorldCost) = "world.cost",
    // v4 Task 1: ties, the shared board, merges, endowments.
    TiesOffered(TiesOffered) = "ties.offered",
    TiesOpened(TiesOpened) = "ties.opened",
    TiesLapsed(TiesLapsed) = "ties.lapsed",
    TiesClosed(TiesClosed) = "ties.closed",
    BoardPosted(BoardPosted) = "board.posted",
    MergeOffered(MergeOffered) = "merge.offered",
    MergeLapsed(MergeLapsed) = "merge.lapsed",
    MergeAgreed(MergeAgreed) = "merge.agreed",
    RoomMerged(RoomMerged) = "room.merged",
    MergeReceived(MergeReceived) = "merge.received",
    FoundingEndowed(FoundingEndowed) = "founding.endowed",
}

// v4 Task 1: the fixed numbers of rooms dealing with rooms.
/// An offer to tie is live for this many of the offering room's own days.
pub const TIE_WINDOW_DAYS: u32 = 3;
/// An offer to merge is live for this many of the offering room's days.
pub const MERGE_WINDOW_DAYS: u32 = 3;
/// A board post is 1..=this many characters.
pub const BOARD_TEXT_MAX: usize = 500;
/// A prompt shows at most this many new board posts per tie.
pub const BOARD_POSTS_SHOWN: usize = 8;
/// A merge is refused if the combined living count would exceed this.
pub const MERGE_MAX_LIVING: usize = 32;

// v3.2 Task 5: for `skip_serializing_if` on a number that is absent at 0.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &u32) -> bool {
    *n == 0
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
    /// Design §5.2 stop conditions; `MaxDays` ends a bounded (test) run.
    pub enum StopReason { Killed, Budget, Collapsed, MaxDays, Empty, Merged, Retired, } // v3 Task 1: Empty (R13); v4 Task 1: Merged; retire-room: Retired
    pub enum ModelPurpose { Chat, Embedding, }
    pub enum CallOutcome { Ok, HttpError, TransportError, Malformed, }
    /// v0 Task 5: the gateway's verdicts. `Deferred`: an in-sandbox tool
    /// the engine handles (rules, votes, search, reflect); `Malformed`: the
    /// arguments were not valid JSON (after one retry) or missed a field.
    /// `Unavailable` (retarget Task 4) is gone: every call is dispatched.
    pub enum ToolOutcome { Ok, Denied, Queued, Clamped, Deferred, Malformed, Failed, }
    /// Design §5.3 memory kinds.
    pub enum MemoryKind { Episodic, Relationship, Distilled, Reflection, FromHuman, }
    /// Design §5.1 `birth_kind`.
    pub enum BirthKind { Seed, Child, Clone, Immigrant, }
    /// v1 Task 7 (D29): the drift auditor's verdict on a distilled note.
    /// `drifted` (the topic wandered, the facts held) is recorded only;
    /// `corrupted` quarantines the note and its copies.
    pub enum AuditVerdict { Faithful, Drifted, Corrupted, }
    // v2 Task 4 (D45)
    /// The supervisor's verdict on a nominated persona.
    pub enum SupervisorVerdict { Stagnant, Evolving, }
    // v2 Task 5 (D54)
    /// How a birth came about, when it was not the evolution tick's own
    /// choice: `chosen` = two living personas named each other in the same
    /// day's reflection.
    pub enum BirthOrigin { Chosen, }
    pub enum Ballot { Yes, No, }
    /// Spec §13 escape-attempt results.
    pub enum EscapeResult { AllowedInSandbox, DeniedOuter, Clamped, Queued, }
    /// `Week` is the rolling 7-day hard cap (plan Decision 13; v0 Task 5).
    /// `Day` is the hard daily ceiling (`caps.usd_per_day`); `DaySoft`
    /// (`day_soft`) is the `cost_pressure` soft cap, recorded when it binds
    /// below the ceiling: the room pauses until the rolling 24 h window has
    /// room again (retarget Task 3). v1 Task 2 (D34): `Week` and `Day` are
    /// shared by every room; `RoomDay` (`caps.usd_per_room_day`) and
    /// `DaySoft` are one room's, over its own rolling 24 h. `Session` (the
    /// dropped lifetime caps) is no longer produced; old logs keep it.
    pub enum BudgetScope { Week, Day, Session, Group, Call, DaySoft, RoomDay, }
    pub enum BudgetCounter { Usd, Tokens, SearchCalls, }
    // Brave budget (Mustafa 2026-11-07)
    /// Why a day had news: `schedule` (`[news] every_days`) or `loop` (the
    /// room was circling the day before).
    pub enum NewsWhy { Schedule, Loop, }
    // v3 Task 1
    /// Where minted coins come from.
    pub enum MintWhy { Seed, Income, Citation, }
    /// What a persona's spent coins bought. `Founding` coins are destroyed.
    pub enum SpendOn { Beat, Note, WebSearch, Email, Birth, Founding, }
    /// Which halves of a transfer this room's log holds.
    pub enum PaySide { Both, Debit, Credit, }
    pub enum TaxBase { Income, Wealth, }
    pub enum TaxTo { Treasury, EqualShares, }
    /// v3 final fix wave (I3): `Returned` only on a `persona.arrived` in
    /// the mover's own home, when the target ended before the arrival.
    pub enum DepartReason { Moved, Founded, Returned, Merged, } // v4 Task 1: Merged
    /// v3.2 Task 2: who a work claim asks: the room (a vote, paid from the
    /// treasury) or the world (the operator's desk, new coins).
    pub enum ClaimTo { Room, World, }
}

// (`snake_enums!` cannot mark a `#[default]` variant.)
#[allow(clippy::derivable_impls)]
impl Default for PaySide {
    fn default() -> Self {
        Self::Both
    }
}

impl PaySide {
    /// For `skip_serializing_if`: `both` is not written.
    pub fn is_both(&self) -> bool {
        *self == Self::Both
    }
}

// v3 Task 1
/// A ledger account: the room treasury or one persona. Serialised as
/// `"treasury"` or `{"persona": "<id>"}`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Account {
    Treasury,
    Persona(PersonaId),
    // v4 Task 1: another room's treasury, as this room's log names it
    // (in a debit or credit half only). `{"room": "<id>"}`.
    Room(RoomId),
}

// v3 Task 1 (R16)
/// A typed proposal (`propose_act`): what a passed vote does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    SendEnvoy {
        persona: PersonaId,
        to_room: RoomId,
    },
    Admit {
        petition: String,
    },
    Tax {
        rate: Finite,
        from: TaxBase,
        to: TaxTo,
    },
    Fine {
        persona: PersonaId,
        amount: u32,
        reason: String,
    },
    SpendTreasury {
        to: PersonaId,
        amount: u32,
        reason: String,
    },
    // v3.1 Task 2: one immigrant at the next day start.
    InviteNewcomer {},
    // v3.2 Task 3: the jobs board, paid from the treasury.
    PostJob {
        title: String,
        price: u32,
    },
    AwardJob {
        job: String,
        to: PersonaId,
    },
    CancelJob {
        job: String,
    },
    // v4 Task 1: acts between rooms (added to the persona-facing list by
    // Tasks 2-5, for rooms with neighbours on only).
    OpenTies {
        room: RoomId,
    },
    CloseTies {
        room: RoomId,
    },
    PayRoom {
        room: RoomId,
        amount: u32,
        reason: String,
    },
    Merge {
        room: RoomId,
    },
    Endow {
        founding: String,
        amount: u32,
    },
}

/// Design §5.1 `mutation`: serialised as `none`, `self_rewrite`, `blend`
/// or `random:<operator>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mutation {
    None,
    SelfRewrite,
    Blend,
    /// The random operator's name, e.g. `invert_stance`. Must be
    /// non-empty: an empty name fails to serialise, so it is never recorded.
    Random(String),
}

impl Serialize for Mutation {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::None => s.serialize_str("none"),
            Self::SelfRewrite => s.serialize_str("self_rewrite"),
            Self::Blend => s.serialize_str("blend"),
            // retarget Task 2: `random:` would never read back (replay).
            Self::Random(op) if op.is_empty() => Err(serde::ser::Error::custom(
                "mutation random needs an operator name",
            )),
            Self::Random(op) => s.serialize_str(&format!("random:{op}")),
        }
    }
}

impl<'de> Deserialize<'de> for Mutation {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "none" => Ok(Self::None),
            "self_rewrite" => Ok(Self::SelfRewrite),
            "blend" => Ok(Self::Blend),
            other => match other.strip_prefix("random:") {
                Some(op) if !op.is_empty() => Ok(Self::Random(op.to_owned())),
                _ => Err(serde::de::Error::custom(format!("unknown mutation {s:?}"))),
            },
        }
    }
}

payloads! {
    pub struct Seat {
        pub persona_id: PersonaId,
        pub version: u32,
    }

    pub struct RuleSnapshot {
        pub rule: String,
        pub version: u32,
        pub value: Value,
    }

    /// Spec §15.2 rule 8: effective config, seating and rules copied at
    /// start; `rng_seed` drives every seeded draw (design §5.11).
    pub struct RoomStarted {
        pub rng_seed: u64,
        pub seating: Vec<Seat>,
        pub rules: Vec<RuleSnapshot>,
        pub config: Value,
        // v3 Task 1: the founding that made this room; absent on every
        // other start and never serialised then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub founding: Option<FoundingRef>,
    }

    pub struct RoomPaused {
        pub reason: String,
    }

    pub struct RoomResumed {
        pub reason: String,
        /// v0 Task 12 fix round 1: the caps the resumed process enforces
        /// (`{"caps": <room.toml [caps]>, "cost_pressure_usd_per_day": n}`),
        /// recorded when they differ from the ones in force before (the
        /// `room.started` snapshot or an earlier resume). Absent otherwise,
        /// and never serialised when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub caps_in_force: Option<Value>,
    }

    /// Fewer than 2 living personas: an outcome, not an error.
    pub struct RoomCollapsed {
        pub living: u32,
        pub reason: String,
    }

    pub struct RoomEnded {
        pub reason: StopReason,
        pub days: u32,
        // retire-room: the operator's free-text reason for `retired`; absent
        // (and not serialised) on every other ending.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub note: Option<String>,
    }

    pub struct DayStarted {
        pub day: u32,
    }

    pub struct DayEnded {
        pub day: u32,
        /// `exports/<room>/reports/day-<N>.md`, once written.
        pub report_path: Option<String>,
    }

    /// Round is the envelope's `round`; `slot` is the position within it.
    pub struct TurnRequested {
        pub persona_id: PersonaId,
        pub slot: u32,
        /// The chair rule's extra "challenge the last speaker" turn.
        pub challenge: bool,
        pub reason: String,
    }

    pub struct TurnSpoken {
        pub persona_id: PersonaId,
        /// The persona version that spoke.
        pub version: u32,
        pub slot: u32,
        pub text: String,
        pub tool_call_ids: Vec<String>,
        pub injected_memory_ids: Vec<MemoryId>,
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
        // Token budget
        /// Why this request is a retry the router chose: `"truncated"` when
        /// the reply it is `caused_by` was cut off at its `max_tokens` and
        /// this one asks for more. Absent on every other request and in
        /// older logs, and never serialised when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub retry_reason: Option<String>,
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

    /// Design §5.3 memory row; `created_at` is the envelope's `ts`.
    pub struct MemoryWritten {
        pub memory_id: MemoryId,
        pub persona_id: PersonaId,
        pub kind: MemoryKind,
        pub text: String,
        /// 1–10.
        pub importance: u8,
        pub day: u32,
        pub links: Vec<String>,
        /// The episodes a `distilled` memory summarises.
        pub source_ids: Vec<MemoryId>,
        /// Memory or event ids behind a `reflection`.
        pub evidence: Vec<String>,
        /// The other persona a `relationship` memory is about.
        pub about_persona_id: Option<PersonaId>,
        // v1 Task 6 (design v1 §5.7, D32)
        /// A `relationship` memory's respect for the other persona's
        /// judgement, −1..1, as the persona wrote it. Absent on every other
        /// memory, on a relationship written without it and in v0 logs, and
        /// never serialised when absent (old lines stay byte-identical).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub respect: Option<Finite>,
        // v1 Task 6
        /// A `relationship` memory's warmth toward the other persona, −1..1;
        /// absent as `respect` is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub warmth: Option<Finite>,
    }

    /// One per memory injected into a turn (envelope `turn_id`). Access is
    /// a row, never an update (design §5.3).
    pub struct MemoryAccessed {
        pub memory_id: MemoryId,
        pub persona_id: PersonaId,
        pub score: Finite,
    }

    /// A distillation pass: `memory_id` is the new `distilled` memory.
    pub struct MemoryDistilled {
        pub memory_id: MemoryId,
        pub persona_id: PersonaId,
        pub source_ids: Vec<MemoryId>,
    }

    pub struct PersonaSeated {
        pub persona_id: PersonaId,
        pub version: u32,
        pub reason: String,
    }

    /// Full philosophy text per version. `diff` is the unified diff from
    /// the previous text, computed by the engine (projections are pure);
    /// `""` for v1.
    pub struct PersonaVersioned {
        pub persona_id: PersonaId,
        pub version: u32,
        pub philosophy: String,
        pub provenance: Provenance,
        pub mutation: Mutation,
        pub prev_version: Option<u32>,
        pub diff: String,
    }

    /// Permanent: there is no un-retire.
    pub struct PersonaRetired {
        pub persona_id: PersonaId,
        pub reason: String,
        pub day: u32,
    }

    /// Birth day is the envelope's `day`; who decided is its `actor`.
    pub struct PersonaBorn {
        pub persona_id: PersonaId,
        pub name: String,
        pub birth_kind: BirthKind,
        pub parents: Vec<PersonaId>,
        pub generation: u32,
        pub inherited_memory_ids: Vec<MemoryId>,
        /// retarget Task 4 (ruling D5): the tools this persona may call,
        /// fixed at birth, so a persona is rebuilt from the event log alone
        /// and an edited seed file never changes a living persona.
        pub tools_allowed: Vec<String>,
        /// v2 Task 1 (design v2 §5.1, §6; D44): the persona's model, its
        /// hidden heritable gene, set only here, at birth. Absent without
        /// a pool (and on every pre-v2 event), and never serialised then,
        /// so old logs stay byte-identical.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model: Option<ModelRef>,
        /// v2 Task 1: how the gene came about. Present exactly when `model`
        /// is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model_origin: Option<ModelOrigin>,
        // v2 Task 2 (design v2 §5.2, D53)
        /// An immigrant's library seeds: `[a, b]` for a mixed newcomer
        /// (a blend of two seeds never seated in the room), `[a]` when it
        /// fell back to one seed. Empty (and not serialised) for every
        /// other birth and every pre-v2 event.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub seeds: Vec<PersonaId>,
        /// v2 Task 2: why an immigrant is one seed, not a mix (fewer than
        /// two unseated seeds, or the blend failed or was clamped).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mix_fallback: Option<String>,
        // v2 Task 5 (design v2 §5.7, D54)
        /// `chosen` for a child its two parents asked for (mutual
        /// `child.wished` the same day). Absent (and not serialised) for
        /// every other birth and every pre-v2 event.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub origin: Option<BirthOrigin>,
        // v2.2 Task 2 (design v2.2 G3, G10, G11, G13)
        /// Two alleles (trait atom ids) per trait kind. Absent (and not
        /// serialised) without a trait library, and on every pre-v2.2
        /// event; such a persona gets `persona.genotype_recorded` instead.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub genotype: Option<Genotype>,
        /// The expressed allele of each kind (G10). Present exactly when
        /// `genotype` is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expressed: Option<Expressed>,
        // v2.2 Task 3 (design v2.2 G3, G12)
        /// For a child, chosen child or mixed newcomer: per kind, the
        /// allele drawn from each parent (`[from parents[0], from
        /// parents[1]]`; a newcomer's "parents" are `seeds[0]`, `seeds[1]`),
        /// before any [`AlleleMutation`]. Absent for every other birth.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub inherited: Option<Genotype>,
        /// The one allele a birth's mutation swapped (`mutation_rate`), if
        /// any: `genotype` is `inherited` with `from` replaced by `to`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mutation: Option<AlleleMutation>,
    }

    // v2.2 Task 3 (design v2.2 G12)
    /// One allele of `kind` replaced by a random library atom of that kind.
    pub struct AlleleMutation {
        pub kind: TraitKind,
        pub from: String,
        pub to: String,
    }

    /// Design §5.4 derived numbers for one persona on the envelope's `day`.
    pub struct VitalityComputed {
        pub persona_id: PersonaId,
        pub rewrite_delta: Finite,
        pub memory_novelty: Finite,
        pub relational_shift: Finite,
    }

    // v2 Task 3 (design v2 §5.6, §6; D52)
    /// The gene of a persona born before v2 (no `model` on its
    /// `persona.born`): the route it ran on, recorded once, by the system,
    /// at the first start with a pool. Its `persona.born` is untouched.
    // v2.2 Task 2 (design v2.2 G14)
    /// The genotype of a living persona that has none (born before v2.2, or
    /// by a birth that does not yet make one), recorded once, by
    /// `system/genes`, at the first start or resume with a trait library.
    /// Its `persona.born` and its philosophy are untouched. `basis`:
    /// `seed` (its own seed's atoms plus a drawn recessive),
    /// `ancestor:<id>` (both alleles of its nearest seed ancestor) or
    /// `random` (no seed ancestor at all).
    pub struct PersonaGenotypeRecorded {
        pub persona_id: PersonaId,
        pub genotype: Genotype,
        pub expressed: Expressed,
        pub basis: String,
    }

    // v2.2 Task 5b (design v2.2 G18)
    /// A `give_floor` call (actor: the giver; `caused_by` = its tool
    /// call): one of `from`'s remaining speaking beats of sim `day` goes to
    /// `to`, another living persona, usable that day only. Recorded only
    /// when the giver had one left and `to` had received fewer than three
    /// that day. An event, no table: the allowance is derived from the log.
    pub struct FloorGiven {
        pub from: PersonaId,
        pub to: PersonaId,
        pub day: u32,
    }

    // v2.2 Task 5b (design v2.2 G18)
    /// `persona_id` has no speaking beat left on sim `day` (actor
    /// `system/floor`): it is not called again that day. Recorded once each
    /// time its allowance reaches zero; the transcript shows it as
    /// `· <Name> has no voice left today`. An event, no table.
    pub struct FloorSpent {
        pub persona_id: PersonaId,
        pub day: u32,
    }

    pub struct PersonaGeneRecorded {
        pub persona_id: PersonaId,
        pub model: ModelRef,
    }

    // v2 Task 3 (D51)
    /// The persona's gene cannot be called (`reason`: not in the pool, its
    /// provider not configured, or not priced), so its persona-owned calls
    /// run on `using`, the `[models] persona` route. The gene is kept.
    /// Recorded once per change.
    pub struct PersonaModelFallback {
        pub persona_id: PersonaId,
        pub gene: ModelRef,
        pub using: ModelRef,
        pub reason: String,
    }

    // v2 Task 3 (D51)
    /// The gene can be called again: the persona's calls go back to it.
    pub struct PersonaModelRestored {
        pub persona_id: PersonaId,
        pub gene: ModelRef,
    }

    // v2 Task 4 (design v2 §5.4, D45, D50)
    /// The numeric `stagnation` rule nominated a persona for the
    /// supervisor's judgement (actor `system/evolution`; `caused_by` = the
    /// persona's last `vitality.computed`). Not a retirement: only a
    /// `supervisor.judged { verdict: stagnant }` the same day retires it.
    /// Replaces v0's `stagnation.flagged`, which old logs keep.
    pub struct StagnationNominated {
        pub persona_id: PersonaId,
        /// The numbers that tripped the rule, exactly as the judge is told.
        pub signal: StagnationSignal,
    }

    // v2 Task 4
    /// The `stagnation` rule as it stood and the persona's vitality over
    /// its window (consecutive days, oldest first).
    pub struct StagnationSignal {
        pub days: u32,
        pub rewrite_delta_lt: Finite,
        pub memory_novelty_lt: Finite,
        pub window: Vec<SignalDay>,
        // fix/judge-sees-turns (Mustafa 2026-11-06)
        /// What the persona said in the window (its spoken turns of the
        /// last `days` sim days) as the judge is shown it: how many turns
        /// were shown of how many, and how much of it repeats. Absent in
        /// older logs, and never serialised when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub turns: Option<TurnEvidence>,
    }

    // fix/judge-sees-turns
    /// The nominee's spoken turns in the nomination window, counted.
    /// `repeated` of `sentences` is the repetition the judge is told
    /// (`room_engine::supervisor::repetition` defines it); `top` holds the
    /// (at most 3) most frequent normalised sentences said more than once.
    pub struct TurnEvidence {
        pub total: u32,
        pub shown: u32,
        pub sentences: u32,
        pub repeated: u32,
        pub top: Vec<RepeatedSentence>,
    }

    // fix/judge-sees-turns
    /// A normalised sentence and how many times it was said in the window.
    pub struct RepeatedSentence {
        pub sentence: String,
        pub count: u32,
    }

    // v2 Task 4
    /// One day of a [`StagnationSignal`]'s window.
    pub struct SignalDay {
        pub day: u32,
        pub rewrite_delta: Finite,
        pub memory_novelty: Finite,
    }

    // v2 Task 4 (D45)
    /// The supervisor (`system/supervisor`) judged a nominated persona
    /// (`caused_by` = its accepted `tool.called`). `stagnant` retires it
    /// the same tick; `evolving` is recorded only, and the persona lives.
    pub struct SupervisorJudged {
        pub persona_id: PersonaId,
        pub verdict: SupervisorVerdict,
        pub reason: String,
    }

    // v2 Task 4 (D50)
    /// The supervisor gave no verdict on a nominated persona: a clamp, a
    /// provider failure, or a malformed reply after one retry. No verdict,
    /// so no retirement; the persona may be nominated again. One line.
    pub struct SupervisorFailed {
        pub persona_id: PersonaId,
        pub reason: String,
    }

    // v2 final fix wave (C1, ruling V-R14; design v2 §5.4)
    /// A nominee the supervisor was not asked about because the room had
    /// already retired one persona for stagnation that day (the engine
    /// wall: at most one a room a day). Actor `system/evolution`;
    /// `caused_by` = its `stagnation.nominated`. Not a verdict: the persona
    /// lives, is not on the `evolving` cooldown, and may be nominated again
    /// the next day.
    pub struct StagnationDeferred {
        pub persona_id: PersonaId,
        pub reason: String,
    }

    // v2.1 Task 2 (design v2.1 A4)
    /// The persona passed its turn with the `pass` tool (actor: the
    /// persona; `caused_by` = its `pass` tool call). Recorded just before
    /// the turn's `turn.spoken`. v2.1 Task 7 (A14): that text is empty
    /// (silence leaves nothing in the room); before Task 7 it was
    /// "(passed)". Not an error and not a failure.
    pub struct TurnPassed {
        pub persona_id: PersonaId,
        pub round: u32,
    }

    // v2.1 Task 7 (design v2.1 A12)
    /// A rule taken out of the room for good (actor `system/rules`): it
    /// leaves the rules table and can no longer be voted on. Recorded once,
    /// at a room's first v2.1 start, for the `chair` rule (no turn order).
    pub struct RuleRetired {
        pub rule: String,
        pub reason: String,
    }

    // v2.1 Task 2 (ruling O-R4)
    /// Room-mechanics tools a living persona lacked, granted once by the
    /// system (actor `system/tools`) when a room is taken up. Its
    /// `persona.born.tools_allowed` is untouched; its tools are the birth
    /// list plus every grant, in that order.
    pub struct PersonaToolsGranted {
        pub persona_id: PersonaId,
        pub tools: Vec<String>,
    }

    // v2.1 Task 3 (design v2.1 A7)
    /// A `propose_norm` call (actor: the persona; `caused_by` = its tool
    /// call), followed by the `vote.called` that `proposal_id` names: the
    /// proposal's id is its vote's id. Exactly one form: a new norm
    /// (`text`), an amendment (`replaces` + `text`) or a repeal (`repeal`).
    /// At most one per persona per sim day. The text is never read by code
    /// for a decision: norms bind only socially.
    pub struct NormProposed {
        pub proposal_id: VoteId,
        pub persona_id: PersonaId,
        pub text: Option<String>,
        pub replaces: Option<String>,
        pub repeal: Option<String>,
    }

    // v2.1 Task 3 (A7)
    /// A norm vote passed (actor `system/norms`; `caused_by` = the
    /// `vote.closed`): a new norm is version 1 under a fresh `norm_id`; an
    /// amendment is the norm's next version. `by` is the proposer.
    pub struct NormPassed {
        pub norm_id: String,
        pub version: u32,
        pub text: String,
        pub by: PersonaId,
        pub proposal_id: VoteId,
    }

    // v2.1 Task 3 (A7)
    /// A repeal vote passed (actor `system/norms`; `caused_by` = the
    /// `vote.closed`). The norm's rows stay; it leaves the prompt.
    pub struct NormRepealed {
        pub norm_id: String,
        pub by: PersonaId,
        pub proposal_id: VoteId,
    }

    // v2.1 Task 3 (A7)
    /// A norm proposal that did not pass: its vote failed, or the norm it
    /// amends or repeals changed since it was proposed (actor
    /// `system/norms`; `caused_by` = the `vote.closed`).
    pub struct NormRejected {
        pub proposal_id: VoteId,
        pub reason: String,
    }

    // v2.1 Task 4 (design v2.1 A8; ruling O-R3)
    /// A `whisper` call (actor: the sender; `caused_by` = its tool call):
    /// `text` for `to` only, another living persona of the room. At most
    /// one per persona per round. No other persona ever sees it: the
    /// recipient on its next turn (and as an episodic memory linked to
    /// this event), the sender in its own reflection, the operator and the
    /// chronicler everywhere.
    pub struct WhisperSent {
        pub from: PersonaId,
        pub to: PersonaId,
        pub round: u32,
        pub text: String,
    }

    // News from outside (Mustafa 2026-11-06)
    /// One real headline reached the room at the start of sim `day`
    /// (actor `system/news`; `caused_by` = the `news_search` `tool.result`
    /// that carries the provider's raw body and the search's cost). The
    /// system chose it: `category` was drawn with the room's seeded RNG and
    /// the first usable result kept. Every turn prompt of that day shows it
    /// as untrusted data; nobody is told to discuss it. `date` is the
    /// provider's, when it gave one. An event, no table.
    pub struct NewsArrived {
        pub day: u32,
        pub category: String,
        pub headline: String,
        pub source: String,
        pub url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub date: Option<String>,
        // Brave budget: why the day had news; absent on older lines.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub why: Option<NewsWhy>,
    }

    // News from outside
    /// No headline for `day`: no search key, no usable result, a clamp,
    /// the per-hour or (Brave budget) per-30-day search cap, a provider
    /// error or the kill switch. Only a day that has news ([`NewsWhy`])
    /// records one.
    /// `reason` is one scrubbed line. The day goes on; at most one
    /// `news.arrived` or `news.failed` per room and day.
    pub struct NewsFailed {
        pub day: u32,
        pub reason: String,
        // Brave budget: why the day was to have news; absent on older lines.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub why: Option<NewsWhy>,
    }

    // Reply reaches requester (2026-11-07)
    /// Mustafa's words reached `persona_id`: its turn prompt showed them,
    /// once, outside the memory block (actor `system/human`; `caused_by` =
    /// the `human.replied` or `operator.said`; `turn_id` = the turn that
    /// showed them). `memory_id` is the persona's `from_human` memory of
    /// those words, written with them, so one delivery is one memory: a
    /// memory with no `human.shown` is still to be shown. An event, no table.
    pub struct HumanShown {
        pub persona_id: PersonaId,
        pub memory_id: MemoryId,
    }

    // Operator broadcast (2026-11-07)
    /// `room say "<text>"`: Mustafa speaks to the whole room (actor: the
    /// operator). Written with one `from_human` memory per persona living
    /// then, each caused by this event; each is shown once in that
    /// persona's next turn (`human.shown`). An event, no table.
    pub struct OperatorSaid {
        pub text: String,
    }

    // Requester learns outcome (2026-11-07)
    /// Mustafa's decision on `action_id` reached its requester `persona_id`:
    /// its turn prompt showed the outcome once, beside his words (actor
    /// `system/human`; `caused_by` = the `action.approved` or
    /// `action.denied`; `turn_id` = the turn that showed it). An action is
    /// decided at most once, so a decision with no `outcome.shown` is still
    /// to be shown. An event, no table.
    pub struct OutcomeShown {
        pub persona_id: PersonaId,
        pub action_id: ActionId,
    }

    // v2 Task 5 (design v2 §5.7, §6; D54)
    /// A persona's valid end-of-day wish for a child with `with` (actor:
    /// the persona; `caused_by` = its `reflect` tool call). Valid: `with`
    /// is another living persona of the room it holds at least one
    /// relationship memory about. A one-sided wish has no effect.
    pub struct ChildWished {
        pub persona_id: PersonaId,
        pub with: PersonaId,
        pub reason: String,
        // v3 Task 3 (R7): the wisher's offer toward the birth price.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub coins: Option<u32>,
    }

    // v2 Task 5 (D54)
    /// A mutual wish of `a` and `b` (`a` named the other first) that gave
    /// no child: the population was full, the day already had its chosen
    /// birth, a parent no longer lived, or the blend failed or was clamped.
    pub struct ChildWishLapsed {
        pub a: PersonaId,
        pub b: PersonaId,
        pub reason: String,
    }

    pub struct StagnationFlagged {
        pub persona_id: PersonaId,
        /// Consecutive stagnant days that tripped the rule.
        pub days: u32,
    }

    /// A `propose_rule` call; the proposer is the envelope's `actor`.
    pub struct RuleProposed {
        pub rule: String,
        pub patch: Value,
        pub why: String,
        pub vote_id: VoteId,
    }

    /// The vote on a proposal closed.
    pub struct RuleVoted {
        pub rule: String,
        pub vote_id: VoteId,
        pub passed: bool,
    }

    /// A new rule version. Seeding: `from_version: None`, `by.via = "seed"`.
    pub struct RuleApplied {
        pub rule: String,
        pub from_version: Option<u32>,
        pub to_version: u32,
        pub value: Value,
        pub provenance: Provenance,
    }

    pub struct RuleRejected {
        pub rule: String,
        pub patch: Value,
        /// Plain language, shown to the proposer.
        pub reason: String,
    }

    /// A rule vote (`rule` + `patch`) or the Moderator's non-binding
    /// `call_vote` (`question`).
    pub struct VoteCalled {
        pub vote_id: VoteId,
        pub rule: Option<String>,
        pub patch: Option<Value>,
        pub question: Option<String>,
        pub proposer: PersonaId,
        pub non_binding: bool,
    }

    pub struct VoteCast {
        pub vote_id: VoteId,
        pub voter: PersonaId,
        pub ballot: Ballot,
        pub note: Option<String>,
    }

    /// Missing ballots are abstentions.
    pub struct VoteClosed {
        pub vote_id: VoteId,
        pub yes: u32,
        pub no: u32,
        pub abstain: u32,
        pub passed: bool,
    }

    pub struct ReflectionFailed {
        pub persona_id: PersonaId,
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

    /// The operator replied to an action (`room reply`).
    pub struct ActionReplied {
        pub action_id: ActionId,
        pub text: String,
    }

    /// An action over its per-day limit; it never becomes an `actions` row.
    pub struct ActionClamped {
        pub action_kind: String,
        pub payload: Value,
        pub requested_by: PersonaId,
        pub limit: u32,
    }

    pub struct BudgetClamped {
        pub scope: BudgetScope,
        pub counter: BudgetCounter,
        pub limit: Finite,
        pub attempted: Finite,
        /// The room pauses (plan Task 5).
        pub paused: bool,
    }

    // v1 Task 2 (design v1 §5.1, D25)
    /// The gate reserved `usd` (a call's pre-call estimate) for `room`
    /// against every cap; the call may now be sent. Open until its
    /// `budget.settled`, and counted as spent while open.
    pub struct BudgetReserved {
        pub reservation_id: String,
        pub room: RoomId,
        pub usd: Finite,
    }

    /// The reservation closed at `usd`: the real cost, or the estimate
    /// (`estimated`) when the call failed or the process died with it in
    /// flight. The spend itself is carried once, by an envelope `cost`:
    /// the event recorded with this settle (`model.response`, a search's
    /// `tool.result`), or, when there is none, this event's own.
    pub struct BudgetSettled {
        pub reservation_id: String,
        pub usd: Finite,
        pub estimated: bool,
    }

    /// `room nudge`: lands as the Moderator's memory `memory_id`.
    pub struct HumanNudged {
        pub text: String,
        pub memory_id: MemoryId,
    }

    /// `room reply`: lands as `persona_id`'s `from_human` memory.
    pub struct HumanReplied {
        pub action_id: ActionId,
        pub persona_id: PersonaId,
        pub text: String,
        pub memory_id: MemoryId,
    }

    /// A pause ended by timeout: silence is data, not consent.
    pub struct HumanSilent {
        pub waited_hours: u32,
    }

    pub struct KillPulled {
        /// e.g. `stop_all`.
        pub source: String,
        pub reason: Option<String>,
    }

    /// v1 Task 1 (D33, R3): `room upgrade` replayed a v0 `room.db` into
    /// this one. The operator's, with no room: everything before it in
    /// `seq` order came from the old database. An action approved before it
    /// was approved under v0 and is never sent (D36).
    pub struct StoreUpgraded {
        /// The old database's schema version (`PRAGMA user_version`).
        pub from_user_version: u32,
        /// How many events were replayed, unchanged, from the old database.
        pub events_replayed: u64,
    }

    // v1 Task 4 (design v1 §5.2, D26)
    /// A persona's `note_commons`: one note on its room's append-only
    /// notice board. `text` is verbatim (at most 500 characters; it is
    /// neutralised only when shown in a prompt); `cites` are the ids it
    /// named that exist in `room` (memory, event or note ids), in the
    /// order given. `room` equals the envelope's `session_id`. The actor
    /// is the persona; the envelope carries the day, round and turn.
    pub struct CommonsNoted {
        pub room: RoomId,
        pub persona: PersonaId,
        pub note_id: String,
        pub text: String,
        pub cites: Vec<String>,
    }

    // v1 Task 5 (design v1 §5.3, D28)
    /// The embedding of a memory, as the provider returned it from one
    /// `model.response` (`caused_by`). A memory has at most one per
    /// `model`; the vector is stored as an f32 BLOB.
    pub struct MemoryEmbedded {
        pub memory_id: MemoryId,
        pub model: String,
        pub vector: Vector,
    }

    // v1 Task 5 (design v1 §5.2, R13)
    /// The embedding of a commons note of the envelope's room, as
    /// [`MemoryEmbedded`] is for a memory. A note is never a memory.
    pub struct CommonsEmbedded {
        pub note_id: String,
        pub model: String,
        pub vector: Vector,
    }

    // v1 Task 5 fix round 1 (R16)
    /// An embed call of the envelope's room failed (provider or transport,
    /// after the router's retries; never a budget clamp): the room makes no
    /// more embed calls on sim `day`, and retrieval is word overlap until
    /// the next day. `reason` is the error, scrubbed of keys, one line.
    pub struct EmbedDisabledForDay {
        pub day: u32,
        pub reason: String,
    }

    // v1 Task 7 (design v1 §5.4 D29, §9 D35)
    /// The drift auditor's pass of the envelope's room for the real
    /// Europe/Sarajevo `week` (its Monday, `2026-11-09`) began, over `notes`
    /// unaudited original distilled notes. At most one pass per room and
    /// week; the actor is `system/auditor`.
    pub struct AuditStarted {
        pub week: String,
        pub notes: u32,
    }

    // v1 Task 7
    /// The auditor's verdict on one original distilled note, judged against
    /// its sources (`caused_by` = the `tool.called` it came in). A note is
    /// audited at most once; its copies are judged through it.
    pub struct MemoryAudited {
        pub memory_id: MemoryId,
        pub verdict: AuditVerdict,
        pub reason: String,
    }

    // v1 Task 7 (D37)
    /// A note is quarantined: never recalled or inherited again, never
    /// edited. `via` = `None` for the note judged `corrupted`, or that
    /// original for a copy whose `links` lead to it (`caused_by` = the
    /// original's `memory.audited`).
    pub struct MemoryQuarantined {
        pub memory_id: MemoryId,
        pub reason: String,
        pub via: Option<MemoryId>,
    }

    // v1 Task 7
    /// An audit call gave no usable verdicts (two malformed replies, or a
    /// provider failure after the router's retries): `memory_ids` stay
    /// unaudited for the room's next weekly pass. `reason` is one line.
    pub struct AuditFailed {
        pub memory_ids: Vec<MemoryId>,
        pub reason: String,
    }

    // v1 Task 8 (D36)
    /// The service's outbox is about to hand an approved `email_user`
    /// action to the SMTP server (actor `system/outbox`; the envelope's
    /// room is the action's; `caused_by` = its `action.approved`).
    /// Recorded before the send and at most once per action: an action
    /// with one is never sent again, even after a crash.
    pub struct ActionSendStarted {
        pub action_id: ActionId,
    }

    // v1 Task 8
    /// The SMTP server accepted the mail; `message_id` is its
    /// `Message-ID` header (`caused_by` = the `action.send_started`).
    pub struct ActionSent {
        pub action_id: ActionId,
        pub message_id: String,
    }

    // v1 Task 8
    /// The send failed; there is no automatic retry. `error` is one line,
    /// scrubbed of the SMTP credentials (`caused_by` = the
    /// `action.send_started`).
    pub struct ActionSendFailed {
        pub action_id: ActionId,
        pub error: String,
    }

    // v1 Task 8 (D30, D35)
    /// The outbox is about to mail the digest of the real Europe/Sarajevo
    /// day `date` (`YYYY-MM-DD`): `reports` are its daily reports as
    /// `<room>/day-<n>`, in log order. No room; actor `system/outbox`; at
    /// most once per date.
    pub struct DigestSendStarted {
        pub date: String,
        pub reports: Vec<String>,
    }

    // v1 Task 8
    pub struct DigestSent {
        pub date: String,
        pub message_id: String,
    }

    // v1 Task 8
    /// As [`ActionSendFailed`]: one scrubbed line, never retried.
    pub struct DigestSendFailed {
        pub date: String,
        pub error: String,
    }

    // Chronicler
    /// The chronicler's (`system/chronicler`) story of the envelope room's
    /// sim `day`, for the daily report's top section (`caused_by` = the
    /// accepted `tool.called`). `chronicle` is the `chronicle` tool's
    /// arguments as checked, with every invalid item removed; `dropped`
    /// says what was removed and why, one line each. `compacted` says how
    /// the transcript was cut to fit the input budget, `None` when nothing
    /// was cut. At most one per room and day; never shown to a persona.
    pub struct ChronicleWritten {
        pub day: u32,
        pub chronicle: Value,
        pub dropped: Vec<String>,
        pub compacted: Option<String>,
        /// Chronicle lenient: the reply had no tool call and the chronicle
        /// was read from a JSON object in its text. Never serialised when
        /// false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub salvaged: bool,
    }

    // Chronicler
    /// No story for `day`: two malformed replies, a provider failure after
    /// the router's retries, or a budget clamp. `reason` is one line. The
    /// day goes on; at most one per room and day.
    pub struct ChronicleFailed {
        pub day: u32,
        pub reason: String,
    }

    // Chronicle backfill
    /// The operator asked (`room chronicle --day N`) for the story of an
    /// ended `day` that has none: the chronicler's call for it is
    /// `caused_by` this event. Operator only; an event, no table.
    pub struct ChronicleRequested {
        pub day: u32,
    }

    // v3 Task 1 (wealth design; ledger folds: see room-store `wealth_ledger`)
    /// Coins created: `seed` (a persona's start), `income`, or `citation`
    /// (`cited_by` cited note `note_id`). Ledger: +`to`.
    pub struct WealthMinted {
        pub to: Account,
        pub amount: u32,
        pub why: MintWhy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub note_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cited_by: Option<PersonaId>,
    }

    /// A price paid. Ledger: -`by`, +treasury unless `on = founding`
    /// (those coins are destroyed).
    pub struct WealthSpent {
        pub by: PersonaId,
        pub amount: u32,
        pub on: SpendOn,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ref_id: Option<String>,
    }

    /// A transfer. `both`: -from +to; `debit`: -from only; `credit`: +to
    /// only (the two halves of a cross-room payment, one `transfer_id`).
    pub struct WealthPaid {
        pub transfer_id: String,
        pub from: Account,
        pub to: Account,
        pub amount: u32,
        pub memo: String,
        #[serde(default, skip_serializing_if = "PaySide::is_both")]
        pub side: PaySide,
    }

    /// A passed tax: -each `taken`, +each `shares`, +`treasury`.
    pub struct WealthTaxed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub vote_id: Option<VoteId>,
        pub from: TaxBase,
        pub rate: Finite,
        pub to: TaxTo,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub taken: BTreeMap<PersonaId, u32>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub shares: BTreeMap<PersonaId, u32>,
        pub treasury: u32,
    }

    /// A passed fine: -`persona` +treasury by `taken` (at most `asked`).
    pub struct WealthFined {
        pub vote_id: VoteId,
        pub persona: PersonaId,
        pub asked: u32,
        pub taken: u32,
        pub reason: String,
    }

    /// A retired persona's coins: -`from`, +each child, +treasury.
    pub struct WealthInherited {
        pub from: PersonaId,
        pub amount: u32,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub children: BTreeMap<PersonaId, u32>,
        pub treasury: u32,
    }

    /// Ledger: -`lender` +`borrower`.
    pub struct LoanMade {
        pub loan_id: String,
        pub lender: PersonaId,
        pub borrower: PersonaId,
        pub amount: u32,
        pub due_day: u32,
        pub terms: String,
        // v3.2 Task 5: whole percent of `amount` owed on top; absent = 0.
        #[serde(default, skip_serializing_if = "is_zero")]
        pub interest: u32,
        // v4 Task 1: a cross-room loan is two halves, one transfer id;
        // absent on every other loan.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub transfer_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub side: Option<PaySide>,
    }

    /// A loan reached its due day, `owed` coins. An event, no table.
    pub struct LoanDue {
        pub loan_id: String,
        pub lender: PersonaId,
        pub borrower: PersonaId,
        pub owed: u32,
    }

    pub struct LoanRepaid {
        pub loan_id: String,
        // v3.2 Task 5: the split of what was repaid (absent before v3.2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub principal: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub interest: Option<u32>,
        // v4 Task 1: as on `loan.made`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub transfer_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub side: Option<PaySide>,
    }

    pub struct PactProposed {
        pub pact_id: String,
        pub by: PersonaId,
        pub with: PersonaId,
        pub terms: String,
    }

    pub struct PactAccepted {
        pub pact_id: String,
        pub by: PersonaId,
    }

    /// A `propose_act` call, followed by the `vote.called` `vote_id` names.
    pub struct ActProposed {
        pub vote_id: VoteId,
        pub act: Act,
        pub why: String,
    }

    pub struct ActPassed {
        pub vote_id: VoteId,
    }

    pub struct ActRejected {
        pub vote_id: VoteId,
        pub reason: String,
    }

    /// One neighbouring room as a room saw it at a day start.
    pub struct Neighbour {
        pub room: RoomId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        pub living: u32,
        pub day: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub headline: Option<String>,
    }

    /// The neighbours block shown on `day`. An event, no table.
    pub struct NeighboursShown {
        pub day: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub rooms: Vec<Neighbour>,
    }

    /// The room's share of the daily budget on `day` (projection
    /// `budget_shares`).
    pub struct BudgetShare {
        pub day: u32,
        pub living_rooms: u32,
        pub configured_usd: Finite,
        pub usd_per_day: Finite,
        pub share_usd: Finite,
    }

    pub struct EnvoyAgreed {
        pub vote_id: VoteId,
        pub persona: PersonaId,
    }

    pub struct EnvoySent {
        pub envoy_id: String,
        pub vote_id: VoteId,
        pub persona: PersonaId,
        pub to_room: RoomId,
    }

    pub struct EnvoyArrived {
        pub envoy_id: String,
        pub persona: PersonaId,
        pub guest_id: PersonaId,
        pub name: String,
        pub from_room: RoomId,
        pub day: u32,
    }

    pub struct EnvoyReturned {
        pub envoy_id: String,
        pub persona: PersonaId,
        pub host: RoomId,
        pub host_day: u32,
    }

    pub struct EnvoyLapsed {
        pub vote_id: VoteId,
        pub persona: PersonaId,
        pub reason: String,
    }

    pub struct PetitionFiled {
        pub petition_id: String,
        pub persona: PersonaId,
        pub name: String,
        pub from_room: RoomId,
        pub letter: String,
        pub day: u32,
    }

    pub struct PetitionAdmitted {
        pub petition_id: String,
        pub vote_id: VoteId,
        pub move_id: String,
    }

    pub struct PetitionLapsed {
        pub petition_id: String,
        pub reason: String,
    }

    // v3.1 Task 2
    /// A passed `invite_newcomer` whose newcomer did not come at the next
    /// day start (`room full`, `treasury short`, ...). An event, no table.
    pub struct NewcomerLapsed {
        pub vote_id: VoteId,
        pub reason: String,
    }

    // v3.2 Task 2
    /// A resident's claim to be paid for work it did, asking `ask` coins.
    /// `to: room`: put to the room's vote `vote_id`, paid from the
    /// treasury by the tally. `to: world`: waits for the operator's world
    /// desk (`room world settle`), which mints what it pays. The
    /// claimant's act. An event, no table.
    pub struct ClaimFiled {
        pub claim_id: String,
        pub to: ClaimTo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub vote_id: Option<VoteId>,
        pub what: String,
        #[serde(rename = "where")]
        pub pointer: String,
        pub ask: u32,
    }

    // v3.2 Task 2
    /// A claim's payout. Room: `owed` = floor(ask × yes ÷ (yes + no +
    /// abstain)) since v3.2.1 (before: ÷ (yes + no), `abstain` absent),
    /// `paid` from the treasury (at most what it held), `shortfall` = owed
    /// − paid; system/claims. World: `paid` new coins chosen by the
    /// operator (0 = refused), `owed` = `paid`; operator only. `reason`:
    /// the operator's words, or why nothing was paid (claimant gone).
    /// Ledger: +`paid` to the claimant (room: −`paid` from the treasury).
    pub struct ClaimSettled {
        pub claim_id: String,
        pub to: ClaimTo,
        pub claimant: PersonaId,
        pub ask: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub yes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub no: Option<u32>,
        /// v3.2.1: the vote's abstentions (voters, claimant excluded, who
        /// cast neither yes nor no). Absent on claims settled before
        /// v3.2.1, whose `owed` was floor(ask × yes ÷ (yes + no)).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub abstain: Option<u32>,
        pub owed: u32,
        pub paid: u32,
        pub shortfall: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub reason: Option<String>,
    }

    // v3.2 Task 3
    /// A passed `post_job`: an open job on the board.
    pub struct JobPosted {
        pub job_id: String,
        pub vote_id: VoteId,
        pub title: String,
        pub price: u32,
    }

    // v3.2 Task 3
    /// A passed `award_job`: the job is closed and `price` coins go from
    /// the treasury to `to` (the `wealth.paid` beside it).
    pub struct JobAwarded {
        pub job_id: String,
        pub vote_id: VoteId,
        pub to: PersonaId,
        pub price: u32,
    }

    // v3.2 Task 3
    /// A passed `cancel_job`: the job is closed unpaid.
    pub struct JobCancelled {
        pub job_id: String,
        pub vote_id: VoteId,
    }

    // v3.2 Task 4
    /// The operator's world desk: the outside world paid the room.
    /// Ledger: +`amount` to the treasury (new coins).
    pub struct WorldProfit {
        pub amount: u32,
        pub reason: String,
    }

    // v3.2 Task 4
    /// The world desk: the room lost coins. `amount` is what left the
    /// treasury (at most what it held), `asked` what the operator named.
    /// Ledger: -`amount` from the treasury.
    pub struct WorldLoss {
        pub asked: u32,
        pub amount: u32,
        pub reason: String,
    }

    // v3.2 Task 4
    /// The world desk changed a price of the `economy` rule (the
    /// `rule.applied` beside it, by `system/world`).
    pub struct WorldCost {
        pub knob: String,
        pub from: u32,
        pub to: u32,
        pub reason: String,
    }

    /// The home half of a move or founding (projection
    /// `persona_departures`). Ledger: -`coins`.
    pub struct PersonaDeparted {
        pub persona_id: PersonaId,
        pub to: RoomId,
        pub reason: DepartReason,
        pub move_id: String,
        pub coins: u32,
        pub day: u32,
    }

    /// The target half of a move or founding: seats `persona_id` as a
    /// persona of this room (as a `persona.born` would), with its coins.
    /// v3 final fix wave (I3): with `reason: returned`, the home's own
    /// arrival of a mover whose target ended first (`from_room` is the home;
    /// the same `move_id` as the departure).
    pub struct PersonaArrived {
        pub move_id: String,
        pub persona_id: PersonaId,
        pub from_room: RoomId,
        pub from_persona_id: PersonaId,
        pub name: String,
        pub birth_kind: BirthKind,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub parents: Vec<PersonaId>,
        pub generation: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub tools_allowed: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model: Option<ModelRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model_origin: Option<ModelOrigin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub genotype: Option<Genotype>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expressed: Option<Expressed>,
        pub coins: u32,
        pub reason: DepartReason,
    }

    // v4 Task 1: ties and the shared board.
    pub struct TiesOffered {
        pub offer_id: String,
        pub vote_id: VoteId,
        pub room: RoomId,
        pub day: u32,
    }

    /// Both logs, one transaction.
    pub struct TiesOpened {
        pub tie_id: String,
        pub rooms: Vec<RoomId>,
        pub offers: Vec<String>,
    }

    pub struct TiesLapsed {
        pub offer_id: String,
        pub reason: String,
    }

    /// Both logs, one transaction.
    pub struct TiesClosed {
        pub tie_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub vote_id: Option<VoteId>,
        pub by_room: RoomId,
        pub reason: String,
    }

    pub struct BoardPosted {
        pub post_id: String,
        pub tie_id: String,
        pub room: RoomId,
        pub text: String,
    }

    // v4 Task 1: merges.
    pub struct MergeOffered {
        pub offer_id: String,
        pub vote_id: VoteId,
        pub room: RoomId,
        pub day: u32,
    }

    pub struct MergeLapsed {
        pub offer_id: String,
        pub reason: String,
        // v4 final review: an agreed merge that lapses before it is carried
        // out (its host ended, or the two rooms grew past the wall): the
        // agreement's id (`offer_id` is then its consumed offer). Absent,
        // and never serialised, on an offer's lapse.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub merge_id: Option<String>,
    }

    /// Both logs, one transaction.
    pub struct MergeAgreed {
        pub merge_id: String,
        pub host: RoomId,
        pub absorbed: RoomId,
        pub offers: Vec<String>,
    }

    /// The absorbed room's log: who moved and the treasury paid over.
    pub struct RoomMerged {
        pub merge_id: String,
        pub into: RoomId,
        pub residents: Vec<PersonaId>,
        pub treasury: u32,
    }

    /// The host's log, once its arrival batch is recorded.
    pub struct MergeReceived {
        pub merge_id: String,
        pub from: RoomId,
        pub arrived: Vec<PersonaId>,
    }

    /// A promise from the origin room's treasury; coins move at the founding.
    pub struct FoundingEndowed {
        pub founding_id: String,
        pub vote_id: VoteId,
        pub amount: u32,
    }

    pub struct FoundingProposed {
        pub founding_id: String,
        pub name: String,
        pub pitch: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub with: Vec<PersonaId>,
        pub pledge: u32,
        pub day: u32,
    }

    pub struct FoundingJoined {
        pub founding_id: String,
        pub persona: PersonaId,
        pub pledge: u32,
    }

    pub struct FoundingLapsed {
        pub founding_id: String,
        pub reason: String,
    }

    /// The home log's record of a new room; the new room's own
    /// `room.started.founding` mirrors it.
    pub struct RoomFounded {
        pub founding_id: String,
        pub room: RoomId,
        pub name: String,
        pub pitch: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub founders: Vec<PersonaId>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub paid: BTreeMap<PersonaId, u32>,
        pub rng_seed: u64,
    }

    // v3 Task 1
    /// Which founding created a room, on its `room.started`.
    pub struct FoundingRef {
        pub founding_id: String,
        pub from_room: RoomId,
        pub name: String,
        pub pitch: String,
    }
}

// v2 Task 1 (design v2 §5.1, §5.2, §6; D44)
/// How a persona got its gene: `drawn` from the pool at first birth,
/// `inherited` from one parent, `mutated` (redrawn at a child's birth),
/// `cloned` from the original, or drawn fresh by an `immigrant`.
/// Serialised as `{"kind": "drawn"}` / `{"kind": "inherited", "parent": …}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelOrigin {
    Drawn,
    Inherited { parent: PersonaId },
    Mutated,
    Cloned,
    Immigrant,
}
