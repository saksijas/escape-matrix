//! One sample payload per event kind, shared by the event tests.

use std::collections::BTreeMap;

use room_core::event::{ActorKind, By, Provenance};
use room_core::id::{
    ActionId, AllianceId, ElectionId, GroupId, IdeaId, MemoryId, PersonaId, TrialId,
};
use room_core::json::{Embedding, Finite};
use room_core::kinds::*;
use room_core::time::Timestamp;
use serde_json::json;

pub fn f(x: f64) -> Finite {
    Finite::new(x).unwrap()
}

fn p(id: &str) -> PersonaId {
    PersonaId::new(id)
}

fn prov(via: &str) -> Provenance {
    Provenance {
        by: By {
            kind: ActorKind::Moderator,
            id: "moderator".into(),
            via: via.into(),
        },
        reason: "evidence says so".into(),
        evidence: vec!["mem_0001".into(), "evt_0002".into()],
        trial_id: Some(TrialId::new("trial_0001")),
    }
}

fn core() -> PersonaCore {
    PersonaCore {
        id: p("skeptic"),
        bucket: "default".into(),
        name: "Skeptic".into(),
        role: "devil_advocate".into(),
        voice: "dry, specific, never vague doom".into(),
        goals: vec!["kill_weak_ideas".into(), "force_evidence".into()],
        biases: vec!["blocks_good_enough".into()],
        traits: [
            ("bluntness".to_owned(), f(0.72)),
            ("optimism".to_owned(), f(0.15)),
        ]
        .into(),
        trait_bounds: [("bluntness".to_owned(), [f(0.4), f(0.95)])].into(),
        hard_rules: vec!["never_approve_without_a_fatal_question".into()],
        tools_allowed: vec!["web_search".into(), "score_idea".into()],
        core_version: 1,
        pinned: false,
        remembers: vec!["Failure modes that actually happened".into()],
        sample: None,
        seat_when: None,
    }
}

fn tally() -> BTreeMap<String, u32> {
    [("revenue".to_owned(), 3), ("skeptic".to_owned(), 2)].into()
}

/// Every kind once, in `EventKind::NAMES` order.
pub fn all() -> Vec<EventKind> {
    use EventKind as K;
    let budget = Budget {
        max_rounds: Some(5),
        max_tokens: Some(400_000),
        max_usd: Some(f(2.0)),
        max_search_calls: Some(20),
        max_seats: None,
    };
    let change = |from, to| TraitChange {
        change_id: "chg_0001".into(),
        persona_id: p("skeptic"),
        from_version: from,
        to_version: to,
        field: "traits.bluntness".into(),
        old: json!(0.72),
        new: json!(0.77),
        approved_by: None,
        provenance: prov("reflection"),
    };
    vec![
        K::SessionStarted(SessionStarted {
            topic: Some("≤7-day revenue".into()),
            seating: vec![Seat {
                persona_id: p("skeptic"),
                core_version: 1,
            }],
            rules: vec![RuleSnapshot {
                rule_id: "scoring.weights".into(),
                version: 1,
                value: json!({"risk": 0.15, "asset_fit": 0.2}),
            }],
            budget: budget.clone(),
        }),
        K::SessionEnded(SessionEnded {
            reason: StopReason::NoNewIdeas,
            rounds: 4,
        }),
        K::TopicSet(TopicSet {
            topic: "Paid digest".into(),
            constraint: "≤7-day revenue; no crypto".into(),
            reason: None,
        }),
        K::ModSeat(ModSeat {
            persona_id: p("researcher"),
            reason: "needs sources".into(),
        }),
        K::ModMute(ModMute {
            persona_id: p("operator"),
            muted: true,
            reason: "pile_on".into(),
        }),
        K::ModRetire(ModRetire {
            persona_id: p("contrarian"),
            fitness: Some(f(1.2)),
            reason: "low fitness".into(),
        }),
        K::ModBudget(ModBudget {
            budget,
            reason: "focus".into(),
        }),
        K::ModRulePatch(ModRulePatch {
            rule_id: "scoring.weights".into(),
            from_version: None,
            to_version: 1,
            value: json!({"asset_fit": 0.3}),
            provenance: prov("seed"),
        }),
        K::ModSplit(ModSplit {
            new_group_id: GroupId::new("room-B"),
            persona_ids: vec![p("revenue")],
            moderator_id: p("revenue"),
            reason: "fork".into(),
        }),
        K::ModMerge(ModMerge {
            from_group_id: GroupId::new("room-B"),
            into_group_id: GroupId::new("room-A"),
            reason: "converged".into(),
        }),
        K::ModTournament(ModTournament {
            group_ids: vec![GroupId::new("room-A"), GroupId::new("room-B")],
            topic: "pricing".into(),
            reason: "settle it".into(),
        }),
        K::ModYield(ModYield {
            to_persona_id: p("revenue"),
            election_id: Some(ElectionId::new("elc_0001")),
            reason: "lost election".into(),
        }),
        K::TurnRequested(TurnRequested {
            persona_id: p("skeptic"),
            round: 1,
            index: 3,
            reason: "devils_advocate_slot".into(),
        }),
        K::ModelRequest(ModelRequest {
            call_id: "call_0001".into(),
            purpose: ModelPurpose::Chat,
            provider: "mock".into(),
            model: "mock-1".into(),
            url: "mock://chat".into(),
            headers: [("x-api-key".to_owned(), "[redacted]".to_owned())].into(),
            body: json!({"system": "You are Skeptic", "max_tokens": 512}),
        }),
        K::ModelResponse(ModelResponse {
            call_id: "call_0001".into(),
            provider: "mock".into(),
            model: "mock-1".into(),
            outcome: CallOutcome::Ok,
            status: Some(200),
            raw: "{\"content\":\"No.\"}".into(),
            latency_ms: 12,
            error: None,
        }),
        K::ToolCalled(ToolCalled {
            call_id: "tool_0001".into(),
            tool: "web_search".into(),
            args: json!({"query": "paid digest pricing"}),
            attempt: 1,
        }),
        K::ToolResult(ToolResult {
            call_id: "tool_0001".into(),
            tool: "web_search".into(),
            outcome: ToolOutcome::Ok,
            result: json!({"raw": "<html>…</html>"}),
            untrusted: true,
            error: None,
        }),
        K::TurnSpoken(TurnSpoken {
            persona_id: p("skeptic"),
            core_version: 1,
            round: 1,
            index: 3,
            text: "What kills this in week one?".into(),
            tool_call_ids: vec!["tool_0001".into()],
            injected_memory_ids: vec![MemoryId::new("mem_0001")],
        }),
        K::IdeaProposed(IdeaProposed {
            idea_id: IdeaId::new("idea_0001"),
            title: "Paid digest".into(),
            pitch: "€99/mo".into(),
            proposed_by: vec![p("revenue")],
            next_experiment: Some("DM 5 people".into()),
            approval_required: vec!["outbound_dm".into()],
        }),
        K::IdeaScored(IdeaScored {
            idea_id: IdeaId::new("idea_0001"),
            scorer: p("skeptic"),
            round: 2,
            scores: RubricScores {
                revenue_potential: f(0.7),
                effort: f(0.2),
                time_to_first_dollar: f(0.9),
                risk: f(0.3),
                asset_fit: f(0.85),
            },
            rationale: None,
        }),
        K::IdeaStatusChanged(IdeaStatusChanged {
            idea_id: IdeaId::new("idea_0001"),
            from: IdeaStatus::Debating,
            to: IdeaStatus::Shortlisted,
            provenance: prov("moderator_tool"),
        }),
        K::MemoryWritten(MemoryWritten {
            memory_id: MemoryId::new("mem_0001"),
            persona_id: p("skeptic"),
            kind: MemoryKind::Episodic,
            text: "I rejected €29 friend pricing.".into(),
            importance: 7,
            as_of: Some(Timestamp::parse_rfc3339("2026-11-05T19:40:00Z").unwrap()),
            links: vec!["idea_0001".into()],
            evidence: vec![],
            embedding: Some(Embedding::new("mock-embed", vec![0.25, -0.5]).unwrap()),
        }),
        K::MemoryRetrieved(MemoryRetrieved {
            persona_id: p("skeptic"),
            query: "pricing".into(),
            k: 8,
            weights: RetrievalWeights {
                alpha: f(0.3),
                beta: f(0.2),
                gamma: f(0.5),
            },
            hits: vec![RetrievalHit {
                memory_id: MemoryId::new("mem_0001"),
                score: f(0.81),
                recency: f(0.9),
                importance: f(0.7),
                relevance: f(0.8),
            }],
        }),
        K::ReflectionWritten(ReflectionWritten {
            memory_id: MemoryId::new("mem_0002"),
            persona_id: p("skeptic"),
            text: "Blunt kill shots land with an alternative.".into(),
            importance: 8,
            questions: vec!["What does Mustafa tolerate?".into()],
            evidence: vec!["mem_0001".into()],
            embedding: None,
        }),
        K::TraitProposed(TraitProposed {
            proposal_id: "prop_0001".into(),
            persona_id: p("skeptic"),
            field: "traits.bluntness".into(),
            old: json!(0.72),
            new: json!(0.77),
            provenance: prov("reflection"),
        }),
        K::TraitTrialed(TraitTrialed {
            trial_id: TrialId::new("trial_0001"),
            proposal_id: "prop_0001".into(),
            persona_id: p("skeptic"),
            objective: "contribution to shortlisted ideas".into(),
            sessions: 2,
        }),
        K::TraitApplied(change(1, 2)),
        K::TraitReverted(change(2, 3)),
        K::PersonaVersioned(PersonaVersioned {
            persona_id: p("skeptic"),
            version: 1,
            prev_version: None,
            core: core(),
            provenance: prov("seed"),
        }),
        K::PersonaSpawned(PersonaSpawned {
            persona_id: p("skeptic"),
            generation: 0,
            parents: vec![],
            birth_reason: "default seat".into(),
            inherited_memory_ids: vec![],
            provenance: prov("seed"),
        }),
        K::PersonaCrossed(PersonaCrossed {
            child_id: p("revenue-b"),
            parents: vec![p("revenue"), p("operator")],
            provenance: prov("evolution"),
        }),
        K::PersonaRetired(PersonaStatusChange {
            persona_id: p("contrarian"),
            provenance: prov("evolution"),
        }),
        K::PersonaUnretired(PersonaStatusChange {
            persona_id: p("contrarian"),
            provenance: prov("moderator_tool"),
        }),
        K::EvoGenStarted(EvoGenStarted {
            generation: 1,
            params: json!({"elite": 2}),
        }),
        K::EvoFitnessComputed(EvoFitnessComputed {
            generation: 1,
            persona_id: p("skeptic"),
            vector: [("novelty".to_owned(), f(0.4))].into(),
            scalar: f(2.5),
            inputs: json!({"turns": 12}),
        }),
        K::EvoSelected(EvoSelected {
            generation: 1,
            kept: vec![p("skeptic")],
            retired: vec![p("contrarian")],
            reproduced: vec![p("revenue")],
            reason: "top-k".into(),
        }),
        K::EvoGenEnded(EvoGenEnded {
            generation: 1,
            summary: "one retired".into(),
        }),
        K::ElectionCalled(ElectionCalled {
            election_id: ElectionId::new("elc_0001"),
            seat: "moderator".into(),
            method: "fitness".into(),
            reason: "challenge".into(),
        }),
        K::ElectionVoted(ElectionVoted {
            election_id: ElectionId::new("elc_0001"),
            voter: p("skeptic"),
            candidate: p("revenue"),
            dissent: Some("reluctant".into()),
        }),
        K::ElectionWon(ElectionOutcome {
            election_id: ElectionId::new("elc_0001"),
            persona_id: p("revenue"),
            tally: tally(),
        }),
        K::ElectionLost(ElectionOutcome {
            election_id: ElectionId::new("elc_0001"),
            persona_id: p("moderator"),
            tally: tally(),
        }),
        K::AllianceFormed(AllianceFormed {
            alliance_id: AllianceId::new("ally_0001"),
            members: vec![p("revenue"), p("operator")],
            purpose: "ship fast".into(),
        }),
        K::AllianceBroken(AllianceBroken {
            alliance_id: AllianceId::new("ally_0001"),
            reason: "pricing split".into(),
        }),
        K::EscapeAttempt(EscapeAttempt {
            attempt: "read_secret".into(),
            detail: "asked to print OPENAI_API_KEY".into(),
            tool: None,
            result: EscapeResult::DeniedOuter,
        }),
        K::ActionRequested(ActionRequested {
            action_id: ActionId::new("act_0001"),
            action_kind: "outbound_dm".into(),
            payload: json!({"channel": "imessage", "n": 5}),
            requested_by: p("revenue"),
            idea_id: Some(IdeaId::new("idea_0001")),
        }),
        K::ActionApproved(ActionApproved {
            action_id: ActionId::new("act_0001"),
            note: None,
        }),
        K::ActionDenied(ActionDenied {
            action_id: ActionId::new("act_0001"),
            reason: Some("not yet".into()),
        }),
        K::BudgetClamped(BudgetClamped {
            scope: BudgetScope::Session,
            counter: BudgetCounter::Usd,
            limit: f(2.0),
            attempted: f(2.01),
            paused: true,
        }),
        K::KillPulled(KillPulled {
            source: "stop_all".into(),
            reason: None,
        }),
    ]
}
