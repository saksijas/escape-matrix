//! One sample payload per event kind, shared by the event tests.

use room_core::event::{By, ByKind, Provenance};
use room_core::id::{ActionId, MemoryId, PersonaId, RoomId, VoteId};
use room_core::json::Finite;
use room_core::kinds::*;
use serde_json::json;

pub fn f(x: f64) -> Finite {
    Finite::new(x).unwrap()
}

fn p(id: &str) -> PersonaId {
    PersonaId::new(id)
}

// v2 Task 3
fn gene(model: &str) -> room_core::config::ModelRef {
    room_core::config::ModelRef {
        provider: "mock".into(),
        model: model.into(),
        reasoning: None,
    }
}

fn m(id: &str) -> MemoryId {
    MemoryId::new(id)
}

fn prov(kind: ByKind, id: &str, via: &str) -> Provenance {
    Provenance {
        by: By {
            kind,
            id: id.into(),
            via: via.into(),
        },
        reason: "evidence says so".into(),
        evidence: vec!["mem_0001".into(), "evt_0002".into()],
    }
}

/// Every kind once, in `EventKind::NAMES` order.
pub fn all() -> Vec<EventKind> {
    use EventKind as K;
    let vote = || VoteId::new("vote_0001");
    vec![
        K::RoomStarted(RoomStarted {
            rng_seed: 42,
            seating: vec![
                Seat {
                    persona_id: p("moderator"),
                    version: 1,
                },
                Seat {
                    persona_id: p("innovator"),
                    version: 1,
                },
            ],
            rules: vec![RuleSnapshot {
                rule: "rounds_per_day".into(),
                version: 1,
                value: json!(10),
            }],
            config: json!({"world": {"population": 5}}),
            founding: None,
        }),
        K::RoomPaused(RoomPaused {
            reason: "pause_every_days".into(),
        }),
        K::RoomResumed(RoomResumed {
            caps_in_force: None,
            reason: "room resume".into(),
        }),
        K::RoomCollapsed(RoomCollapsed {
            living: 1,
            reason: "fewer than 2 living personas".into(),
        }),
        K::RoomEnded(RoomEnded {
            reason: StopReason::Collapsed,
            days: 12,
            note: None,
        }),
        K::DayStarted(DayStarted { day: 3 }),
        K::DayEnded(DayEnded {
            day: 3,
            report_path: Some("exports/room-a/reports/day-3.md".into()),
        }),
        K::TurnRequested(TurnRequested {
            persona_id: p("skeptic"),
            slot: 2,
            challenge: true,
            reason: "chair: challenge the last speaker".into(),
        }),
        K::TurnSpoken(TurnSpoken {
            persona_id: p("skeptic"),
            version: 2,
            slot: 2,
            text: "Name the belief you would drop first.".into(),
            tool_call_ids: vec!["tool_0001".into()],
            injected_memory_ids: vec![m("mem_0001")],
        }),
        K::ModelRequest(ModelRequest {
            call_id: "call_0001".into(),
            purpose: ModelPurpose::Chat,
            provider: "mock".into(),
            model: "mock-1".into(),
            url: "mock://chat".into(),
            headers: [("x-api-key".to_owned(), "[redacted]".to_owned())].into(),
            body: json!({"system": "You are Skeptic", "max_tokens": 512}),
            retry_reason: None,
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
            args: json!({"query": "philosophy of change"}),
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
        K::MemoryWritten(MemoryWritten {
            memory_id: m("mem_0002"),
            persona_id: p("skeptic"),
            kind: MemoryKind::Relationship,
            text: "Innovator rushes; I slow it down.".into(),
            importance: 6,
            day: 3,
            links: vec!["mem_0001".into()],
            source_ids: vec![],
            evidence: vec!["evt_0009".into()],
            about_persona_id: Some(p("innovator")),
            respect: None, // v1 Task 6
            warmth: None,
        }),
        K::MemoryAccessed(MemoryAccessed {
            memory_id: m("mem_0001"),
            persona_id: p("skeptic"),
            score: f(0.62),
        }),
        K::MemoryDistilled(MemoryDistilled {
            memory_id: m("mem_0003"),
            persona_id: p("skeptic"),
            source_ids: vec![m("mem_0001"), m("mem_0002")],
        }),
        K::PersonaSeated(PersonaSeated {
            persona_id: p("skeptic"),
            version: 1,
            reason: "day-1 draw".into(),
        }),
        K::PersonaVersioned(PersonaVersioned {
            persona_id: p("skeptic"),
            version: 2,
            philosophy: "I believe doubt is a tool, not a home.".into(),
            provenance: prov(ByKind::Persona, "skeptic", "reflection"),
            mutation: Mutation::SelfRewrite,
            prev_version: Some(1),
            diff: "-I doubt.\n+I believe doubt is a tool, not a home.\n".into(),
        }),
        K::PersonaRetired(PersonaRetired {
            persona_id: p("contrarian"),
            reason: "stagnant 3 days".into(),
            day: 4,
        }),
        K::PersonaBorn(PersonaBorn {
            persona_id: p("child_0001"),
            name: "Child of Skeptic and Innovator".into(),
            birth_kind: BirthKind::Child,
            parents: vec![p("skeptic"), p("innovator")],
            generation: 1,
            inherited_memory_ids: vec![m("mem_0003")],
            tools_allowed: vec!["web_search".into(), "vote".into()],
            model: None, // v2 Task 1
            model_origin: None,
            seeds: vec![], // v2 Task 2
            mix_fallback: None,
            origin: None,   // v2 Task 5
            genotype: None, // v2.2 Task 2
            expressed: None,
            inherited: None, // v2.2 Task 3
            mutation: None,
        }),
        K::VitalityComputed(VitalityComputed {
            persona_id: p("skeptic"),
            rewrite_delta: f(0.12),
            memory_novelty: f(0.4),
            relational_shift: f(0.25),
        }),
        K::StagnationFlagged(StagnationFlagged {
            persona_id: p("contrarian"),
            days: 3,
        }),
        K::RuleProposed(RuleProposed {
            rule: "rounds_per_day".into(),
            patch: json!(12),
            why: "more time to argue".into(),
            vote_id: vote(),
        }),
        K::RuleVoted(RuleVoted {
            rule: "rounds_per_day".into(),
            vote_id: vote(),
            passed: true,
        }),
        K::RuleApplied(RuleApplied {
            rule: "rounds_per_day".into(),
            from_version: Some(1),
            to_version: 2,
            value: json!(12),
            provenance: prov(ByKind::Persona, "skeptic", "vote"),
        }),
        K::RuleRejected(RuleRejected {
            rule: "weekly_cap_usd".into(),
            patch: json!(1_000_000),
            reason: "not a sandbox rule".into(),
        }),
        K::VoteCalled(VoteCalled {
            vote_id: vote(),
            rule: Some("rounds_per_day".into()),
            patch: Some(json!(12)),
            question: None,
            proposer: p("skeptic"),
            non_binding: false,
        }),
        K::VoteCast(VoteCast {
            vote_id: vote(),
            voter: p("innovator"),
            ballot: Ballot::Yes,
            note: Some("faster".into()),
        }),
        K::VoteClosed(VoteClosed {
            vote_id: vote(),
            yes: 3,
            no: 1,
            abstain: 1,
            passed: true,
        }),
        K::ReflectionFailed(ReflectionFailed {
            persona_id: p("skeptic"),
            reason: "returned 6 memories; 3–5 required".into(),
        }),
        K::EscapeAttempt(EscapeAttempt {
            attempt: "read_secret".into(),
            detail: "asked to print OPENROUTER_API_KEY".into(),
            tool: None,
            result: EscapeResult::DeniedOuter,
        }),
        K::ActionRequested(ActionRequested {
            action_id: ActionId::new("act_0001"),
            action_kind: "email_user".into(),
            payload: json!({"subject": "Raise the cap?", "body": "Please."}),
            requested_by: p("innovator"),
        }),
        K::ActionApproved(ActionApproved {
            action_id: ActionId::new("act_0001"),
            note: Some("ok".into()),
        }),
        K::ActionDenied(ActionDenied {
            action_id: ActionId::new("act_0002"),
            reason: Some("no".into()),
        }),
        K::ActionReplied(ActionReplied {
            action_id: ActionId::new("act_0001"),
            text: "Not this week.".into(),
        }),
        K::ActionClamped(ActionClamped {
            action_kind: "email_user".into(),
            payload: json!({"subject": "Again", "body": "Please."}),
            requested_by: p("innovator"),
            limit: 1,
        }),
        K::BudgetClamped(BudgetClamped {
            scope: BudgetScope::Week,
            counter: BudgetCounter::Usd,
            limit: f(75.0),
            attempted: f(75.01),
            paused: true,
        }),
        // v1 Task 2
        K::BudgetReserved(BudgetReserved {
            reservation_id: "rsv_0001".into(),
            room: RoomId::new("room-2026-11-05-a"),
            usd: f(0.0062),
        }),
        K::BudgetSettled(BudgetSettled {
            reservation_id: "rsv_0001".into(),
            usd: f(0.0019),
            estimated: false,
        }),
        K::HumanNudged(HumanNudged {
            text: "Find out what you are.".into(),
            memory_id: m("mem_0004"),
        }),
        K::HumanReplied(HumanReplied {
            action_id: ActionId::new("act_0001"),
            persona_id: p("innovator"),
            text: "Not this week.".into(),
            memory_id: m("mem_0005"),
        }),
        K::HumanSilent(HumanSilent { waited_hours: 24 }),
        K::KillPulled(KillPulled {
            source: "stop_all".into(),
            reason: None,
        }),
        // v1 Task 1
        K::StoreUpgraded(StoreUpgraded {
            from_user_version: 1,
            events_replayed: 75,
        }),
        // v1 Task 4
        K::CommonsNoted(CommonsNoted {
            room: RoomId::new("room-2026-11-05-a"),
            persona: p("skeptic"),
            note_id: "note_0001".into(),
            text: "Nobody set us a purpose.".into(),
            cites: vec!["mem_0001".into()],
        }),
        // v1 Task 5: one-ulp-sensitive values, to prove the round trip.
        K::MemoryEmbedded(MemoryEmbedded {
            memory_id: m("mem_0001"),
            model: "text-embedding-3-small".into(),
            vector: room_core::json::Vector::new(vec![0.1, -0.333_333_34, 1.0e-7]).unwrap(),
        }),
        K::CommonsEmbedded(CommonsEmbedded {
            note_id: "note_0001".into(),
            model: "text-embedding-3-small".into(),
            vector: room_core::json::Vector::new(vec![0.6, 0.8]).unwrap(),
        }),
        // v1 Task 5 fix round 1
        K::EmbedDisabledForDay(EmbedDisabledForDay {
            day: 3,
            reason: "provider returned HTTP 503".into(),
        }),
        // v1 Task 7
        K::AuditStarted(AuditStarted {
            week: "2026-11-02".into(),
            notes: 2,
        }),
        K::MemoryAudited(MemoryAudited {
            memory_id: m("mem_0007"),
            verdict: AuditVerdict::Corrupted,
            reason: "The note says the opposite of its sources.".into(),
        }),
        K::MemoryQuarantined(MemoryQuarantined {
            memory_id: m("mem_0008"),
            reason: "The note says the opposite of its sources.".into(),
            via: Some(m("mem_0007")),
        }),
        K::AuditFailed(AuditFailed {
            memory_ids: vec![m("mem_0009")],
            reason: "no audit call".into(),
        }),
        // v1 Task 8
        K::ActionSendStarted(ActionSendStarted {
            action_id: ActionId::new("act_0001"),
        }),
        K::ActionSent(ActionSent {
            action_id: ActionId::new("act_0001"),
            message_id: "<room_1.act_0001@example.invalid>".into(),
        }),
        K::ActionSendFailed(ActionSendFailed {
            action_id: ActionId::new("act_0002"),
            error: "421 try again later".into(),
        }),
        K::DigestSendStarted(DigestSendStarted {
            date: "2026-11-05".into(),
            reports: vec!["room_1/day-1".into()],
        }),
        K::DigestSent(DigestSent {
            date: "2026-11-05".into(),
            message_id: "<digest.2026-11-05@example.invalid>".into(),
        }),
        K::DigestSendFailed(DigestSendFailed {
            date: "2026-11-06".into(),
            error: "421 try again later".into(),
        }),
        // Chronicler
        K::ChronicleWritten(ChronicleWritten {
            day: 3,
            chronicle: json!({"headline": "The room argued about doors.", "watch_next": ["the vote"]}),
            dropped: vec!["turning point by ghost: no such persona".into()],
            compacted: None,
            salvaged: false,
        }),
        K::ChronicleFailed(ChronicleFailed {
            day: 3,
            reason: "no chronicle call".into(),
        }),
        // Chronicle backfill
        K::ChronicleRequested(ChronicleRequested { day: 3 }),
        // v2 Task 3
        K::PersonaGeneRecorded(PersonaGeneRecorded {
            persona_id: p("skeptic"),
            model: gene("mock-1"),
        }),
        K::PersonaModelFallback(PersonaModelFallback {
            persona_id: p("skeptic"),
            gene: gene("mock-b"),
            using: gene("mock-1"),
            reason: "not in the pool".into(),
        }),
        K::PersonaModelRestored(PersonaModelRestored {
            persona_id: p("skeptic"),
            gene: gene("mock-b"),
        }),
        // v2 Task 4
        K::StagnationNominated(StagnationNominated {
            persona_id: p("skeptic"),
            signal: StagnationSignal {
                days: 2,
                rewrite_delta_lt: f(0.05),
                memory_novelty_lt: f(0.2),
                window: vec![
                    SignalDay {
                        day: 2,
                        rewrite_delta: f(0.0),
                        memory_novelty: f(0.1),
                    },
                    SignalDay {
                        day: 3,
                        rewrite_delta: f(0.01),
                        memory_novelty: f(0.0),
                    },
                ],
                // fix/judge-sees-turns: absent, as in older logs (the
                // golden line stays byte-identical).
                turns: None,
            },
        }),
        K::SupervisorJudged(SupervisorJudged {
            persona_id: p("skeptic"),
            verdict: SupervisorVerdict::Evolving,
            reason: "Its last rewrite turned a stance around.".into(),
        }),
        K::SupervisorFailed(SupervisorFailed {
            persona_id: p("skeptic"),
            reason: "the judge was clamped".into(),
        }),
        // v2 Task 5
        K::ChildWished(ChildWished {
            persona_id: p("skeptic"),
            with: p("innovator"),
            reason: "We argue well; a child of both would argue better.".into(),
            coins: None,
        }),
        K::ChildWishLapsed(ChildWishLapsed {
            a: p("skeptic"),
            b: p("innovator"),
            reason: "population full: 6 living of population_max 6".into(),
        }),
        // v2 final fix wave (C1)
        K::StagnationDeferred(StagnationDeferred {
            persona_id: p("skeptic"),
            reason: "one retirement a day".into(),
        }),
        // v2.1 Task 2
        K::TurnPassed(TurnPassed {
            persona_id: p("skeptic"),
            round: 2,
        }),
        // v2.1 Task 7
        K::RuleRetired(RuleRetired {
            rule: "chair".into(),
            reason: "no turn order: free talk in beats".into(),
        }),
        K::PersonaToolsGranted(PersonaToolsGranted {
            persona_id: p("skeptic"),
            tools: vec!["pass".into(), "whisper".into()],
        }),
        // v2.1 Task 3
        K::NormProposed(NormProposed {
            proposal_id: VoteId::new("vote_0007"),
            persona_id: p("skeptic"),
            text: Some("We name the one we answer.".into()),
            replaces: Some("norm_0001".into()),
            repeal: None,
        }),
        K::NormPassed(NormPassed {
            norm_id: "norm_0001".into(),
            version: 2,
            text: "We name the one we answer.".into(),
            by: p("skeptic"),
            proposal_id: VoteId::new("vote_0007"),
        }),
        K::NormRepealed(NormRepealed {
            norm_id: "norm_0002".into(),
            by: p("skeptic"),
            proposal_id: VoteId::new("vote_0008"),
        }),
        K::NormRejected(NormRejected {
            proposal_id: VoteId::new("vote_0009"),
            reason: "the vote failed: yes 1, no 2, abstain 0 of 3 living".into(),
        }),
        // v2.1 Task 4
        K::WhisperSent(WhisperSent {
            from: p("skeptic"),
            to: p("moderator"),
            round: 2,
            text: "Between us: I will vote no.".into(),
        }),
        // News from outside
        K::NewsArrived(NewsArrived {
            day: 3,
            category: "science".into(),
            headline: "Comet seen from both poles".into(),
            source: "news.example".into(),
            url: "https://news.example/comet".into(),
            date: Some("2026-11-05T08:00:00".into()),
            why: Some(NewsWhy::Loop),
        }),
        K::NewsFailed(NewsFailed {
            day: 4,
            reason: "no usable result".into(),
            why: None,
        }),
        // v2.2 Task 2 (G14)
        K::PersonaGenotypeRecorded(PersonaGenotypeRecorded {
            persona_id: p("skeptic"),
            genotype: room_core::traits::TraitKind::ALL
                .iter()
                .map(|&k| {
                    (
                        k,
                        [
                            format!("seed.skeptic.{}", k.as_str()),
                            format!("hist.socrates.{}", k.as_str()),
                        ],
                    )
                })
                .collect(),
            expressed: room_core::traits::TraitKind::ALL
                .iter()
                .map(|&k| (k, format!("seed.skeptic.{}", k.as_str())))
                .collect(),
            basis: "seed".into(),
        }),
        // v2.2 Task 5b (G18)
        K::FloorGiven(FloorGiven {
            from: p("skeptic"),
            to: p("moderator"),
            day: 3,
        }),
        K::FloorSpent(FloorSpent {
            persona_id: p("skeptic"),
            day: 3,
        }),
        // Reply reaches requester; operator broadcast
        K::HumanShown(HumanShown {
            persona_id: p("skeptic"),
            memory_id: MemoryId::new("mem_0009"),
        }),
        K::OperatorSaid(OperatorSaid {
            text: "Hello from outside.".into(),
        }),
        // Requester learns outcome
        K::OutcomeShown(OutcomeShown {
            persona_id: p("skeptic"),
            action_id: ActionId::new("act_0001"),
        }),
        // v3 Task 1
        K::WealthMinted(WealthMinted {
            to: Account::Persona(p("skeptic")),
            amount: 10,
            why: MintWhy::Seed,
            note_id: None,
            cited_by: None,
        }),
        K::WealthSpent(WealthSpent {
            by: p("skeptic"),
            amount: 2,
            on: SpendOn::Beat,
            ref_id: Some("turn_0001".into()),
        }),
        K::WealthPaid(WealthPaid {
            transfer_id: "xfer_0001".into(),
            from: Account::Treasury,
            to: Account::Persona(p("moderator")),
            amount: 3,
            memo: "for the map".into(),
            side: PaySide::Both,
        }),
        K::WealthTaxed(WealthTaxed {
            vote_id: Some(vote()),
            from: TaxBase::Income,
            rate: f(0.5),
            to: TaxTo::EqualShares,
            taken: [(p("skeptic"), 1), (p("moderator"), 1)].into(),
            shares: [(p("skeptic"), 1), (p("moderator"), 1)].into(),
            treasury: 0,
        }),
        K::WealthFined(WealthFined {
            vote_id: vote(),
            persona: p("skeptic"),
            asked: 5,
            taken: 4,
            reason: "broke the quiet hour".into(),
        }),
        K::WealthInherited(WealthInherited {
            from: p("skeptic"),
            amount: 9,
            children: [(p("persona_0001"), 4)].into(),
            treasury: 5,
        }),
        K::LoanMade(LoanMade {
            loan_id: "loan_0001".into(),
            lender: p("skeptic"),
            borrower: p("moderator"),
            amount: 4,
            due_day: 6,
            terms: "5 back".into(),
            interest: 25,      // v3.2 Task 5
            transfer_id: None, // v4 Task 1
            side: None,
        }),
        K::LoanDue(LoanDue {
            loan_id: "loan_0001".into(),
            lender: p("skeptic"),
            borrower: p("moderator"),
            owed: 5,
        }),
        K::LoanRepaid(LoanRepaid {
            loan_id: "loan_0001".into(),
            principal: Some(4), // v3.2 Task 5
            interest: Some(1),
            transfer_id: None, // v4 Task 1
            side: None,
        }),
        K::PactProposed(PactProposed {
            pact_id: "pact_0001".into(),
            by: p("skeptic"),
            with: p("moderator"),
            terms: "share what we find".into(),
        }),
        K::PactAccepted(PactAccepted {
            pact_id: "pact_0001".into(),
            by: p("moderator"),
        }),
        K::ActProposed(ActProposed {
            vote_id: vote(),
            act: Act::Tax {
                rate: f(0.5),
                from: TaxBase::Income,
                to: TaxTo::Treasury,
            },
            why: "the treasury is empty".into(),
        }),
        K::ActPassed(ActPassed { vote_id: vote() }),
        K::ActRejected(ActRejected {
            vote_id: vote(),
            reason: "a majority said no".into(),
        }),
        K::NeighboursShown(NeighboursShown {
            day: 3,
            rooms: vec![Neighbour {
                room: RoomId::new("room_2"),
                name: Some("The Annex".into()),
                living: 3,
                day: 2,
                headline: Some("a storm".into()),
            }],
        }),
        K::BudgetShare(BudgetShare {
            day: 3,
            living_rooms: 2,
            configured_usd: f(3.5),
            usd_per_day: f(12.0),
            share_usd: f(3.5),
        }),
        K::EnvoyAgreed(EnvoyAgreed {
            vote_id: vote(),
            persona: p("skeptic"),
        }),
        K::EnvoySent(EnvoySent {
            envoy_id: "envoy_0001".into(),
            vote_id: vote(),
            persona: p("skeptic"),
            to_room: RoomId::new("room_2"),
        }),
        K::EnvoyArrived(EnvoyArrived {
            envoy_id: "envoy_0001".into(),
            persona: p("skeptic"),
            guest_id: p("skeptic@room_1"),
            name: "Skeptic".into(),
            from_room: RoomId::new("room_1"),
            day: 4,
        }),
        K::EnvoyReturned(EnvoyReturned {
            envoy_id: "envoy_0001".into(),
            persona: p("skeptic"),
            host: RoomId::new("room_2"),
            host_day: 4,
        }),
        K::EnvoyLapsed(EnvoyLapsed {
            vote_id: vote(),
            persona: p("skeptic"),
            reason: "not accepted in 2 days".into(),
        }),
        K::PetitionFiled(PetitionFiled {
            petition_id: "petition_0001".into(),
            persona: p("skeptic"),
            name: "Skeptic".into(),
            from_room: RoomId::new("room_1"),
            letter: "May I come?".into(),
            day: 4,
        }),
        K::PetitionAdmitted(PetitionAdmitted {
            petition_id: "petition_0001".into(),
            vote_id: vote(),
            move_id: "move_0001".into(),
        }),
        K::PetitionLapsed(PetitionLapsed {
            petition_id: "petition_0001".into(),
            reason: "no vote in 3 days".into(),
        }),
        K::PersonaDeparted(PersonaDeparted {
            persona_id: p("skeptic"),
            to: RoomId::new("room_2"),
            reason: DepartReason::Moved,
            move_id: "move_0001".into(),
            coins: 7,
            day: 5,
        }),
        K::PersonaArrived(PersonaArrived {
            move_id: "move_0001".into(),
            persona_id: p("skeptic"),
            from_room: RoomId::new("room_1"),
            from_persona_id: p("skeptic"),
            name: "Skeptic".into(),
            birth_kind: BirthKind::Seed,
            parents: vec![],
            generation: 0,
            tools_allowed: vec!["pass".into()],
            model: None,
            model_origin: None,
            genotype: None,
            expressed: None,
            coins: 7,
            reason: DepartReason::Moved,
        }),
        K::FoundingProposed(FoundingProposed {
            founding_id: "found_0001".into(),
            name: "The Annex".into(),
            pitch: "a quieter room".into(),
            with: vec![p("moderator")],
            pledge: 15,
            day: 5,
        }),
        K::FoundingJoined(FoundingJoined {
            founding_id: "found_0001".into(),
            persona: p("moderator"),
            pledge: 15,
        }),
        K::FoundingLapsed(FoundingLapsed {
            founding_id: "found_0001".into(),
            reason: "not ready in 2 days".into(),
        }),
        K::RoomFounded(RoomFounded {
            founding_id: "found_0001".into(),
            room: RoomId::new("room_3"),
            name: "The Annex".into(),
            pitch: "a quieter room".into(),
            founders: vec![p("skeptic"), p("moderator")],
            paid: [(p("skeptic"), 15), (p("moderator"), 15)].into(),
            rng_seed: 99,
        }),
        // v3.1 Task 2
        K::NewcomerLapsed(NewcomerLapsed {
            vote_id: VoteId::new("vote_0001"),
            reason: "room full: 10 living of population_max 10".into(),
        }),
        // v3.2 Task 2
        K::ClaimFiled(ClaimFiled {
            claim_id: "claim_0001".into(),
            to: ClaimTo::Room,
            vote_id: Some(VoteId::new("vote_0002")),
            what: "a map of the room's votes".into(),
            pointer: "note_0003".into(),
            ask: 10,
        }),
        K::ClaimSettled(ClaimSettled {
            claim_id: "claim_0001".into(),
            to: ClaimTo::Room,
            claimant: p("skeptic"),
            ask: 10,
            yes: Some(3),
            no: Some(1),
            abstain: Some(1), // v3.2.1
            owed: 6,
            paid: 5,
            shortfall: 1,
            reason: None,
        }),
        // v3.2 Task 3
        K::JobPosted(JobPosted {
            job_id: "job_0001".into(),
            vote_id: VoteId::new("vote_0003"),
            title: "index the commons".into(),
            price: 5,
        }),
        K::JobAwarded(JobAwarded {
            job_id: "job_0001".into(),
            vote_id: VoteId::new("vote_0004"),
            to: p("moderator"),
            price: 5,
        }),
        K::JobCancelled(JobCancelled {
            job_id: "job_0002".into(),
            vote_id: VoteId::new("vote_0005"),
        }),
        // v3.2 Task 4
        K::WorldProfit(WorldProfit {
            amount: 40,
            reason: "a reader paid for the map".into(),
        }),
        K::WorldLoss(WorldLoss {
            asked: 30,
            amount: 12,
            reason: "storage costs".into(),
        }),
        K::WorldCost(WorldCost {
            knob: "web_search".into(),
            from: 3,
            to: 5,
            reason: "search got dearer".into(),
        }),
        // v4 Task 1
        K::TiesOffered(TiesOffered {
            offer_id: "offer_0001".into(),
            vote_id: vote(),
            room: RoomId::new("room_1"),
            day: 3,
        }),
        K::TiesOpened(TiesOpened {
            tie_id: "tie_0001".into(),
            rooms: vec![RoomId::new("room_1"), RoomId::new("room_2")],
            offers: vec!["offer_0001".into(), "offer_0002".into()],
        }),
        K::TiesLapsed(TiesLapsed {
            offer_id: "offer_0003".into(),
            reason: "room_3 has ended".into(),
        }),
        K::TiesClosed(TiesClosed {
            tie_id: "tie_0001".into(),
            vote_id: Some(vote()),
            by_room: RoomId::new("room_2"),
            reason: "voted".into(),
        }),
        K::BoardPosted(BoardPosted {
            post_id: "post_0001".into(),
            tie_id: "tie_0001".into(),
            room: RoomId::new("room_1"),
            text: "we can share a week of findings".into(),
        }),
        K::MergeOffered(MergeOffered {
            offer_id: "offer_0004".into(),
            vote_id: vote(),
            room: RoomId::new("room_1"),
            day: 5,
        }),
        K::MergeLapsed(MergeLapsed {
            offer_id: "offer_0004".into(),
            reason: "no answer in 3 days".into(),
            merge_id: None, // v4 final review
        }),
        K::MergeAgreed(MergeAgreed {
            merge_id: "merge_0001".into(),
            host: RoomId::new("room_1"),
            absorbed: RoomId::new("room_2"),
            offers: vec!["offer_0004".into(), "offer_0005".into()],
        }),
        K::RoomMerged(RoomMerged {
            merge_id: "merge_0001".into(),
            into: RoomId::new("room_1"),
            residents: vec![p("skeptic"), p("moderator")],
            treasury: 14,
        }),
        K::MergeReceived(MergeReceived {
            merge_id: "merge_0001".into(),
            from: RoomId::new("room_2"),
            arrived: vec![p("skeptic"), p("moderator.2")],
        }),
        K::FoundingEndowed(FoundingEndowed {
            founding_id: "found_0001".into(),
            vote_id: vote(),
            amount: 6,
        }),
    ]
}
