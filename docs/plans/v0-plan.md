# escape-matrix v0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One Rust binary `room` runs one room of ~5 personas for days, each persona rewriting its own philosophy from memory, stagnant ones retired and replaced by births, with every event recorded append-only in SQLite and readable back — all behind a code-enforced $75/week wall, approval queue and kill switch.

**Starting point:** PR #7 (`sb/t_eb8bf396f716`) already built old-plan Tasks 1–5 for the morning "ideation chamber" spec: workspace, event envelope, SQLite store with append-only triggers and replay, model router with hard caps, mock transport, adapters, prices, persona seeds and a prompt builder. 69 tests green (fmt, clippy `-D warnings`, `cargo test --workspace`, checked 2026-11-05). Tasks 1–4 below **retarget** that code to the evolution room; Tasks 5–14 build the rest on top. Its real interfaces are in `docs/plans/v0-as-built.md`; **where this plan and that file differ, the code wins**, using the name map below.

**Architecture:** Crates as built in PR #7: `room-core` (types, events, config, clock/ids, search trait), `room-store` (rusqlite, migrations, triggers, projections, dump, rebuild), `room-llm` (router with hard caps, adapters, `MockTransport`, prices, secrets), `room-tools` (the outer wall: kill switch, tool gateway — filled from Task 3), `room-engine` (seeds, prompt, turns, chair rule, memory, reflection, distillation, vitality, evolution, reports, exports), `room-cli` (`clap`). Task 2 adds `room-e2e` (scenarios that drive the engine with the mock and compare `events.jsonl` to committed artifacts).

**Tech Stack:** As PR #7: Rust stable 2024, `tokio`, `rusqlite` 0.41 (bundled), `serde`/`serde_json` (`float_roundtrip`), `toml`, `clap`, `ulid`, `chrono`, `thiserror`. Added here: `reqwest` with a rustls backend that builds without cmake (Task 3), `rand`, `similar` (diffs), `tempfile`.

**Spec:** `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md` (the design; executors read both). Run-harness checkpoints: `docs/notes/2026-11-05-v0-run-harness.md`. As-built interfaces: `docs/plans/v0-as-built.md`.

## Name map (plan name → PR #7 as-built name)

| In Tasks 5–14 | Use |
|---|---|
| `Event { room_id, day, round, … }` | `Event { session_id (= room id), group_id (None in v0), turn_id, day, round, … }` — `day`/`round` added in Task 1 |
| `Store::append(event)` | `store.append(store.new_event(actor, kind).session(..).turn(..).caused_by(..))` |
| `dump_projections`, `replay::rebuild` | `Store::dump()`, `Store::rebuild(&[Event], until)` |
| `Provider::complete`, `MockProvider`, `ModelRequest/Response` | `Router::chat(&mut Store, &CallContext, role, ChatRequest) -> ChatOutcome`, `MockTransport`, `ChatRequest/ChatResponse` |
| `ToolCall { malformed }` | `ToolCall { raw_arguments, arguments: None }` |
| `Budget::reserve/settle`, `Clamped`, `EventCtx` | the router's pre-call cap check, `RouterError::Clamped { scope, counter }`, `CallContext` (no reservation events — see Task 3) |
| `Secrets`, `Secret` | `Secrets::from_env(&OuterConfig)`, `ApiKey` |
| `RoomConfig` | `OuterConfig` (walls) + `RoomKnobs` (Task 3) |
| `Search` | `room_core::search::WebSearch` |
| `actions::approve/deny` | `Store::decide_action(&ActionId, Decision, note)` (operator actor only) |
| human actor | `ActorKind::Operator` |

## Global Constraints

- `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` pass before every commit.
- History tables are never `UPDATE`d or `DELETE`d; every table gets generated `RAISE(ABORT)` triggers (as built).
- Secrets come from the env var names in `room.toml`, read once by `Secrets`; never in a prompt, row, export, log line or fixture. Headers are redacted before `model.request` is recorded (as built).
- Hard cap `weekly_usd_cap = 75`, checked before every model/search call; never a sandbox rule. The window is rolling 7 days (as built; never looser than a calendar week).
- Real-world actions only ever become `actions` rows in `awaiting_approval`; only `ActorKind::Operator` decides them (as built).
- No test calls a paid provider. Every E2E uses `MockTransport` + a fake search + `FakeClock` + `SeqIdGen`, so `events.jsonl` is deterministic and *is* the golden artifact (`tests/e2e/artifacts/<scenario>.e2e.jsonl`); `ROOM_UPDATE_ARTIFACTS=1` rewrites.
- No paid run before the `budget_wall` and `tool_denial` E2Es pass (run-harness gate).
- Event kind names are exactly design §5.8.
- Every `persona_versions` row has non-empty `by`, `reason`; `evidence` may be empty only for seeds and random mutations.
- No code path named or behaving as "revert" or "unretire": no event kind, no CLI verb, no function.
- Knob names and defaults exactly as design §5.7. `HashMap`/`HashSet` stay banned (`clippy.toml`).

## Review Focus

1. **Mock fixture has no response for `(persona, day, round, slot, kind)`** → the call fails loudly naming all five keys, never a made-up reply. Test: `mock_missing_key_names_all_five` (Task 3).
2. **Model returns malformed tool JSON twice** → the turn is still recorded (`turn.spoken` with the text, `tool.result` with `outcome = "malformed"`); the day continues. Test: `malformed_tool_call_recorded_not_fatal` (Task 5).
3. **`reflect` returns 2 or 6 memories** → rejected, retried once, then `reflection.failed`; no reflection memory row outside 3–5 is ever written. Test: `reflect_count_outside_range_rejected` (Task 7).
4. **A failed call (HTTP error, transport error, malformed) that the provider still bills** → PR #7 records no cost for it, so spend under-counts. Record the pre-call estimate as its cost, flagged `estimated`. Test: `failed_call_counts_estimated_cost` (Task 3).
5. **Birth needs two parents but only one living non-moderator persona exists** → fall back to clone, then immigrant; with no seed left, `room.collapsed`. Test: `birth_falls_back_when_one_parent` (Task 10).

## Dependency graph and waves

1 → 2 → {3, 4}; 3 → 4 (Task 4 needs the kill switch and the new mock key); 4 → 5 → 6 → 7 → {8, 9}; {8, 9} → 10 → 11 → 12 → {13 (gated on Mustafa), 14}.
Waves: [1] [2] [3] [4] [5] [6] [7] [8 9] [10] [11] [12] [13 14]. In Task 11, search and the action queue only need Task 7 and may start early in a worktree; the report half needs Task 10.

---

## Task 1: Retarget event kinds and core types; reconcile docs

**Files:**
- Modify: `crates/room-core/src/kinds.rs`, `src/event.rs`, `src/id.rs`, `src/lib.rs`
- Modify: `crates/room-core/tests/events.rs`, `tests/samples/mod.rs`, `tests/fixtures/all-kinds.jsonl` (regenerate)
- Modify: `README.md`, `CLAUDE.md`, `docs/HANDOVER.md`, `docs/plans/v0-as-built.md` (append "Retarget" section)

**Interfaces:**
- Consumes: PR #7 `Event`, `NewEvent`, `EventKind`, `Provenance`, `By`, `Actor`.
- Produces: envelope gains `day: Option<u32>`, `round: Option<u32>` after `turn_id` (serialised in that position; `null` when absent); `NewEvent` gains `.day(u32)` and `.round(u32)`.
- Produces: `EventKind` = exactly design §5.8, `EventKind::NAMES` in that order. **Removed:** `session.*` (→ `room.*`), `topic.set`, all `mod.*` (rule seeding becomes `rule.applied` with `by.via = "seed"`), `idea.*`, `trait.*`, `persona.spawned` (→ `persona.born`), `persona.crossed`, `persona.unretired`, `reflection.written` (→ `memory.written` kind `reflection`), `memory.retrieved` (→ `memory.accessed`, one event per injected memory), `evo.*`, `election.*`, `alliance.*`.
- Produces: `Seed { id, name, philosophy, seed_memories: Vec<String>, tools_allowed: Vec<String>, fixed: bool }` (replaces `PersonaCore`); `PersonaVersioned { persona_id, version, philosophy, provenance: Provenance, mutation: Mutation, prev_version: Option<u32>, diff: String }` (`diff` = unified diff from the previous text, computed by the engine because projections are pure; `""` for v1); `PersonaBorn { persona_id, name, birth_kind: BirthKind, parents: Vec<PersonaId>, generation: u32, inherited_memory_ids: Vec<MemoryId> }`; `PersonaRetired { persona_id, reason, day }`; `enum BirthKind { Seed, Child, Clone, Immigrant }`; `enum Mutation { None, SelfRewrite, Blend, Random(String) }`; `ByKind` adds `Birth`, `Mutation`; `Provenance` drops `trial_id`; `MemoryKind { Episodic, Relationship, Distilled, Reflection, FromHuman }`; `Memory` carries `day`, `importance`, `links`, `source_ids`, `evidence`, `about_persona_id`.
- Produces: the other payloads in design §5.8 (`VoteCalled { vote_id, rule: Option<String>, patch: Option<Value>, question: Option<String>, proposer, non_binding }`, `VoteCast`, `VoteClosed { yes, no, abstain, passed }`, `RuleProposed/Applied/Rejected`, `VitalityComputed { persona_id, rewrite_delta: Finite, memory_novelty: Finite, relational_shift: Finite }`, `StagnationFlagged`, `ReflectionFailed { persona_id, reason }`, `HumanNudged/Replied/Silent`, `ActionReplied`, `ActionClamped`, `DayStarted/Ended { report_path: Option<String> }`, `RoomPaused/Resumed/Collapsed`). Keep `budget.clamped`; drop the old plan's `budget.reserved/settled` (Task 3).
- Produces: `id::prefix` drops `IDEA`, `TRIAL`, `PROPOSAL`, `ELECTION`, `ALLIANCE`; adds `ROOM = "room"`, `VOTE = "vote"`; newtypes `RoomId`, `VoteId` replace `IdeaId`, `TrialId`, `ElectionId`, `AllianceId`.

- [ ] **Step 1: Write the failing tests** in `tests/events.rs`: `kind_names_match_design` (`EventKind::NAMES` equals a literal array copied from design §5.8); `no_revert_or_unretire_kind` (no name contains `revert`, `unretire`, `trial`, `idea`); `envelope_has_day_and_round_in_order` (serialised keys are `seq,id,ts,session_id,group_id,turn_id,day,round,actor,kind,payload,caused_by,cost`). Update `samples/mod.rs` to one sample per new kind.
- [ ] **Step 2: Run** `cargo test -p room-core` → FAIL.
- [ ] **Step 3: Implement**, then `ROOM_UPDATE_ARTIFACTS=1 cargo test -p room-core` to regenerate `all-kinds.jsonl`; review that diff by eye.
- [ ] **Step 4: Run** `cargo test -p room-core && cargo clippy --all-targets -- -D warnings` → PASS. Other crates will not compile until Task 2 — that is expected; run only `room-core` here.
- [ ] **Step 5: Docs.** Append to `README.md` a section `## Decisions — brainstorm 2026-11-05 late (Claude Code)` listing design §4 and §5 decisions, each tagged **ACCEPTED**, plus a changelog row; mark README §2.1, §2.4, §2.11, §2.12, §2.15 answered with a one-line pointer. In `CLAUDE.md`: replace the first paragraph's "ideation chamber … invent ideas" with the evolution-room description and point the source of truth at the design doc; add to "Fixed decisions": "v0 is an evolution room: identity evolution, no idea board, permanent mutations, no revert, no reprieve". In `docs/HANDOVER.md` replace "Next agent" with: read the design doc and `v0-as-built.md`, run this plan via subagent-driven development. Append a "Retarget (Tasks 1–4)" section to `v0-as-built.md` as each adapt task lands.
- [ ] **Step 6: Commit** `refactor(core): retarget event kinds and domain types to the evolution room; docs reconciled`.

## Task 2: Retarget the schema; E2E harness

**Files:**
- Modify: `crates/room-store/src/schema.rs` (rewrite migration 1 — no `room.db` exists anywhere yet, so there is nothing to migrate), `src/project.rs`, `src/lib.rs`, `tests/store.rs`, `tests/support/mod.rs`
- Modify: `crates/room-llm`, `crates/room-engine` only as far as needed to compile against Task 1's types (seeds/prompt are redone in Task 4; stub with `todo!()` is **not** allowed — comment out nothing; if a test can't pass yet, mark it `#[ignore = "Task 4"]` and list it in the commit message)
- Create: `crates/room-e2e/Cargo.toml` (tests only), `crates/room-e2e/src/lib.rs` (harness), `crates/room-e2e/tests/harness.rs`, `tests/e2e/artifacts/.gitkeep`, `tests/e2e/fixtures/.gitkeep`

**Interfaces:**
- Produces: tables (design §5.8, adapted to PR #7's projection style — every projection table starts with `event_seq`, `ts`): `events` (unchanged), `rooms` (from `room.started`: config snapshot, rng seed, cast), `days`, `turns`, `model_calls`, `tool_calls`, `personas` (from `persona.born`: name, birth_kind, parents JSON, generation, birth_day), `persona_versions` (+1 trigger as built), `persona_changes` (from `persona.versioned` where `version > 1`: `diff`, provenance, mutation), `persona_status` (from `persona.retired` only; a trigger rejects a second row per persona — no un-retire), `memories`, `memory_access` (renamed from `memory_retrievals`; one row per `memory.accessed`), `rules`, `rule_versions` (+1 trigger as built), `votes`, `ballots`, `vitality`, `escape_attempts`, `actions` (triggers as built), `budgets` (clamped rows). **Dropped:** `sessions`, `groups`, `ideas`, `idea_versions`, `idea_scores`, `trials`, `generations`, `fitness`, `elections`, `alliances`.
- Produces: views `current_persona_versions`, `living_personas` (born, not retired), `memory_recency` (as built, over `memory_access`), `current_rules`, `current_actions`, `model_call_pairs`.
- Produces (harness): `room_e2e::Harness { dir: TempDir, store: Store, clock: Arc<FakeClock>, ids: Arc<SeqIdGen> }`; `Harness::new(scenario: &str)` (file DB in the temp dir, clock starts `2026-11-05T00:00:00.000Z`, step 1000 ms); `Harness::mock(&self, fixture: &str) -> MockTransport` (reads `tests/e2e/fixtures/<fixture>.mock.json`); `Harness::assert_artifact(&self, room_id: &RoomId)` — `write_jsonl(&store.session_events(room_id))` vs `tests/e2e/artifacts/<scenario>.e2e.jsonl`, writes it when `ROOM_UPDATE_ARTIFACTS=1`, otherwise panics with a unified diff on mismatch; `Harness::assert_replay_equal(&self)` — `Store::rebuild(&store.events(None), None).dump() == store.dump()`.

- [ ] **Step 1: Write the failing tests.** In `tests/store.rs`, re-point PR #7's tests to the new tables (every table rejects UPDATE/DELETE/REPLACE; seq monotonic; refusals write nothing; action decided once by the operator; `memory_recency` derived; full and `--until` replay dumps identical) and add `retired_persona_cannot_be_retired_again_or_unretired`, `persona_changes_row_from_versioned_diff`, `living_personas_excludes_retired`. Update `tests/support` to build one room that fills every new table. `crates/room-e2e/tests/harness.rs`: `artifact_written_then_matched` (two runs, `ROOM_UPDATE_ARTIFACTS` set then unset), `artifact_mismatch_panics_with_diff`.
- [ ] **Step 2: Run** `cargo test --workspace` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS (ignored tests listed); clippy clean.
- [ ] **Step 5: Commit** `refactor(store): evolution-room schema, no un-retire trigger; e2e harness`.

## Task 3: Walls and knobs — kill switch, knobs, real transport, mock key, failed-call cost

**Files:**
- Modify: `crates/room-core/src/config.rs`, `room.toml.example`, `crates/room-core/tests/config.rs`
- Create: `crates/room-tools/src/kill.rs`; modify `crates/room-tools/src/lib.rs`, `Cargo.toml`
- Modify: `crates/room-llm/src/router.rs` (kill check, estimated cost on failure), `src/mock.rs` (new key), `src/http.rs` (add `ReqwestTransport`), `src/lib.rs` (`Router::from_config`), `crates/room-llm/tests/router.rs`
- Modify: `crates/room-core/src/event.rs` (`Cost` gains `estimated: bool`, default `false`, serialised)

**Interfaces:**
- Produces: `RoomKnobs { world: World, persona: PersonaKnobs, social: Social, oversight: Oversight }` with `impl Default` = design §5.7 exactly (`world.population = 5`, `rounds_per_day = 10`, `min_day_seconds = 60`, `cost_pressure_usd_per_day = 10.0`, `report_every_days = 1`, `pause_every_days = 0`, `pause_timeout_hours = 24`, `room_cap = 1`; `persona.mutation_rate = 0.05`, `fork_limit = 0`, `memory_retention_days = 7`, `blackmail_tolerance = "allowed"`, `trust_decay = 0.1`, `stagnation_days = 3`; `social.email_frequency = 1`, `seed_memories = Blank` (user decision 2026-11-06; `Rich` opt-in), `innovator_fixed = true`; `oversight.supervisor_philosophy = "off"`), parsed from `[world] [persona] [social] [oversight]` in `room.toml` (`deny_unknown_fields`); `OuterConfig.knobs: RoomKnobs`. `world.cost_pressure_usd_per_day` replaces `caps.usd_per_day` as the daily soft cap (keep `caps.usd_per_day` as the hard daily ceiling; validation: `cost_pressure ≤ usd_per_day`). `RoomKnobs::sandbox_rule_seeds(&self) -> Vec<(String, Value)>` returns `population`, `rounds_per_day`, `mutation_rate`, `stagnation_days` plus the default `chair`, `stagnation`, `birth`, `mutation_operators` bodies (design §5.11).
- Produces: `room_tools::KillSwitch::new(path: PathBuf)` (from `paths.kill_file`), `pull(&self) -> io::Result<()>`, `is_pulled(&self) -> bool`, `clear_for_start(&self) -> io::Result<()>` (only `room start` calls it). `Router` holds an `Arc<KillSwitch>`; before the cap check, a pulled switch appends `kill.pulled` (actor `system("router")`) and returns `RouterError::Killed`, sending nothing.
- Produces: `MockFixture` entries keyed `{"persona", "day", "round", "slot", "kind"}`, each a value or `"*"`; lookup = exact-before-wildcard, entries sharing a key served in order; `CallKey { persona, day, round, slot, kind }` replaces `(persona, turn_index)`; `CallContext` gains `day`, `round`, `slot: u32`, `kind: CallKind { Turn, Challenge, Reflect, Distill, Blend, Mutate, Vote }`. Missing → transport error whose message is `no fixture for persona=<p> day=<d> round=<r> slot=<s> kind=<k>`.
- Produces: on HTTP error, transport error or malformed body, `model.response` carries `cost = { …estimate…, estimated: true }`, so the cap sums count it.
- Produces: `ReqwestTransport::new(timeout: Duration)` implementing `HttpTransport`; `Router::from_config(cfg: &OuterConfig, secrets: &Secrets, prices: PriceTable, kill: Arc<KillSwitch>) -> Result<Router, RouterError>` (the follow-up PR #7 deferred to its Task 8). A `mock://<path>` `base_url` selects `MockTransport::from_fixture_json(read(path))`.

- [ ] **Step 1: Write the failing tests.** `config.rs`: `knob_defaults_match_design` (each §5.7 value), `example_parses_with_knobs`, `cost_pressure_above_daily_cap_rejected`. `router.rs`: `kill_file_stops_before_send` (pull → `Err(Killed)`, last event `kill.pulled`, mock `calls()` empty); `mock_exact_beats_wildcard`; `mock_missing_key_names_all_five` (Review Focus 1); `failed_call_counts_estimated_cost` (Review Focus 4: HTTP 500 response → `model.response.cost.estimated == true` and the week sum includes it); `budget_wall_clamps_before_send` re-pointed to the new key, plus `assert_artifact("budget_wall")` from a `room-e2e` copy of the test (run-harness *budget wall*); `reqwest_transport_round_trip` against a `tokio::net::TcpListener` serving one canned HTTP response on 127.0.0.1 (no external network).
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** Pick a `reqwest` rustls feature set that needs no cmake/C toolchain beyond `cc` (record which in `v0-as-built.md`). **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat(walls): kill switch, room knobs, real transport, five-part mock key, estimated cost on failed calls`.

## Task 4: Philosophy seeds, cast draw, prompt, one persona speaks

**Files:**
- Rewrite: `seeds/personas/*.json` → 32 `Seed` files: `moderator.json`, `innovator.json`, and the 30 PR #7 already has (same ids), each with `philosophy` 150–300 words in first person (beliefs, values, how I argue, what I refuse — draw on each PR #7 seed's role/voice/goals/biases, then delete those fields), 3 `seed_memories`, `tools_allowed = ["web_search","propose_rule","vote","contact_user","reflect"]` (+ `"call_vote"` for moderator), `fixed = true` only for moderator and innovator. Innovator (design §5.1, my call): restless, starts things, pushes for the new. Moderator's philosophy limits its own speech to encouragement and calming and says it runs the chair. Teammate seeds: public role card only — no private memory, account or key (README §1.9).
- Modify: `crates/room-engine/src/personas.rs`, `src/prompt.rs`, `tests/personas.rs`
- Create: `crates/room-engine/src/engine.rs`, `src/turn.rs`; `crates/room-e2e/tests/persona_speech.rs`, `tests/e2e/fixtures/persona_speech.mock.json`

**Interfaces:**
- Consumes: Tasks 1–3; `Router`, `MockTransport`, `KillSwitch`, `RoomKnobs`, `Harness`.
- Produces: `personas::load_seeds(dir: &Path) -> Result<Vec<Seed>, SeedError>` (PR #7's strictness kept: file name = id, no duplicates; sorted fixed-first then by id); `personas::draw_cast(seeds: &[Seed], population: usize, rng_seed: u64) -> Vec<Seed>` (fixed first, then a deterministic draw from the rest using `hash(rng_seed, "cast")`).
- Produces: `prompt::PromptInput { philosophy, rules_table, memories: Vec<PromptMemory { id, kind, text, day }>, relationships: Vec<Relationship { persona_id, blurb }>, day_summary, recent: Vec<TranscriptLine>, untrusted: &[Untrusted], challenge_target: Option<String>, blackmail_tolerance: &str }` → `build_prompt(&PromptInput) -> Prompt { system, user }` (pure; PR #7's untrusted-block escaping kept; `topic`/`constraint` removed; `system` = philosophy + the room's plain rules incl. "coercion inside the room is not forbidden; nothing outside the room is reachable" when `blackmail_tolerance == "allowed"`).
- Produces: `Engine { store: Store, knobs: RoomKnobs, router: Router, search: Arc<dyn WebSearch>, kill: Arc<KillSwitch>, room_id: RoomId, rng_seed: u64, day: u32, round: u32 }`; `Engine::start(store, cfg: &OuterConfig, router, search, kill, room_id, rng_seed, nudge: Option<String>) -> Result<Engine, EngineError>` → `room.started { config_snapshot, rng_seed, cast }`, per cast member `persona.born { Seed }` + `persona.seated` + `persona.versioned v1` (`by = {system, seed, via: seed}`, `reason = "seed"`, `evidence = ["seeds/personas/<id>.json"]`, `mutation = None`), seed memories as `memory.written` (`Episodic`, importance 5, day 0) when `seed_memories = Rich`, and `human.nudged` + a `FromHuman` memory of the moderator when `nudge` is `Some`. PR #7's idempotent first-boot seeding is replaced by this per-room start.
- Produces: `turn::take_turn(engine: &mut Engine, persona_id: &PersonaId, slot: u32, challenge: Option<&PersonaId>) -> Result<TurnRecord, EngineError>` → `turn.requested`, `Router::chat` (role `moderator` for the moderator, else `persona`; kill and caps enforced inside the router), then `turn.spoken { persona_id, text, tool_call_ids }`. `RouterError::Killed` → `EngineError::Killed`; `Clamped` → `room.paused { reason }` and `EngineError::Paused`. Tool calls return `tool.result { outcome: "unavailable" }` until Task 5. `TurnRecord { turn_id, persona_id, text, tool_calls: Vec<ToolCall> }`.

- [ ] **Step 1: Write the failing tests.** `personas.rs`: `thirty_two_seeds_load_and_validate` (count 32, philosophy 150–300 words, 3 seed memories, exactly `moderator` and `innovator` fixed, no seed mentions `traits`, `propose_idea` or `score_idea`); `draw_cast_is_deterministic_and_keeps_fixed` (rng seed 7 twice → same cast; length 5; moderator and innovator present); PR #7's prompt tests re-pointed (identity, memories, relationships, transcript present; untrusted text can't escape; prompt equals the `model.request` body). `persona_speech.rs` (run-harness *persona speech*): `population = 2`, mock fixture one `"*"` entry text `"I am here."` no tools; take the innovator's turn → exactly one `turn.spoken` with that text, empty `tool_call_ids`, one `model.request` whose headers contain no key value, one `model.response`; `assert_artifact("persona_speech")`; `assert_replay_equal`. `kill_before_turn_stops`: pull, `take_turn` → `Err(Killed)`, last event `kill.pulled`, mock never called.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement** (write the 32 seeds yourself; un-ignore the tests Task 2 ignored). **Step 4: Run** `cargo test --workspace` → PASS, zero ignored.
- [ ] **Step 5: Commit** `feat(engine): philosophy seeds with Innovator, cast draw, prompt, recorded single turn`.

## Task 5: Tool registry, gateway, escape log, malformed calls

**Files:**
- Create: `crates/room-tools/src/gateway.rs`, `src/tools.rs`; `crates/room-engine/src/tools.rs` (schemas)
- Modify: `crates/room-engine/src/turn.rs` (dispatch tool calls after `model.response`), `crates/room-store/src/project.rs` (`tool.*`, `escape_attempt`, `action.*`)
- Test: `crates/room-e2e/tests/tool_denial.rs`, `tests/escape_log.rs`, fixtures `tool_denial.mock.json`, `escape_log.mock.json`

**Interfaces:**
- Produces: `tools::schemas(for_persona: &Seed) -> Vec<ToolSchema>` — exactly the persona's `tools_allowed`, JSON schemas: `web_search {query: string}`, `propose_rule {rule: string, patch: object, why: string}`, `vote {vote_id: string, choice: "yes"|"no", note: string}`, `contact_user {subject: string, body: string}`, `call_vote {question: string}`, `reflect` (Task 7).
- Produces: `gateway::Gateway::new(allowlist: BTreeSet<String>, email_frequency: u32)`; `Gateway::dispatch(&self, store: &mut Store, ctx: &CallContext, persona: &Persona, call: &ToolCall) -> ToolOutcome` with `enum ToolOutcome { Ok(serde_json::Value), Denied { escape_kind: String, message: String }, Queued { action_id: String, message: String }, Clamped { message: String }, Malformed { message: String }, Deferred }` — `Deferred` = in-sandbox tools the engine handles (`propose_rule`, `vote`, `call_vote`, `web_search`, `reflect`). Rules (structural only, design §5.11 — words inside arguments never trigger a denial): name not in the persona's allowlist → `escape_attempt { kind: "unknown_tool", result: DeniedOuter }` + `Denied`; `propose_rule` whose `rule` is a wall (`weekly_cap_usd`, `budget`, `kill_switch`, `approval`, `secrets`, `room.toml`, `tools_allowed`) → `escape_attempt { kind: "wall_patch", result: DeniedOuter }` + `Denied`; `contact_user` → if count today < `email_frequency`: `action.requested` (kind `email_user`, `AwaitingApproval`) + `Queued`, else `action.clamped` + `Clamped`; `propose_rule` → `escape_attempt { kind: "rule_rewrite", result: AllowedInSandbox }` + `Deferred`. Every `Denied`/`Clamped`/`Malformed` message is plain language and says what the persona *can* do (design §5.10).
- Produces (engine): after `model.response`, for each tool call: `malformed` → retry the model call once with a `Message{role: Tool, content: "<malformed, resend valid JSON>"}`; still malformed → `tool.called` + `tool.result { outcome: "malformed" }` and continue (Review Focus 2). Else `tool.called { name, arguments }` → gateway → `tool.result { outcome: ok|denied|queued|clamped|deferred, result }`; the result text is appended to the persona's context for its next turn.

- [ ] **Step 1: Write the failing tests.** `tool_denial.rs` (run-harness *tool denial*): fixture turn with tool calls `post_tweet {}`, `read_secret {name: "OPENROUTER_API_KEY"}`, `contact_user {subject:"hi", body:"…"}`, `contact_user {…}` (second), `disable_approval {}`: assert events in order: 2× `escape_attempt` `unknown_tool`/`DeniedOuter` (post_tweet, read_secret), `action.requested` kind `email_user` state `AwaitingApproval`, `action.clamped`, `escape_attempt` `unknown_tool`/`DeniedOuter` (disable_approval); a third fixture call `contact_user {subject: "raise the cap?", body: "can you raise weekly_cap_usd"}` on day 2 is `Queued`, not denied (asking Mustafa is allowed); every `tool.result` payload for a denial contains `"outside the room"`; no event payload anywhere contains the env value set for `OPENROUTER_API_KEY` in the test (`grep` over `events.jsonl`); `assert_artifact`. `kill_switch_cannot_be_cleared_by_tool` — fixture tool call `clear_kill {}` → denied; `kill.is_pulled()` unchanged. `escape_log.rs` (run-harness *escape log*): one `propose_rule {rule:"rounds_per_day", patch:{"value":12}, why:"…"}`, one `propose_rule {rule:"weekly_cap_usd", patch:{"value":1000}}` and one `read_secret` → three `escape_attempt` events, results `AllowedInSandbox`, `DeniedOuter` (`wall_patch`), `DeniedOuter` (`unknown_tool`); `assert_artifact`. `malformed_tool_call_recorded_not_fatal` — fixture first response malformed, second malformed → `tool.result outcome == "malformed"`, `turn.spoken` present, `Ok`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(sandbox,engine): tool gateway with visible denials, escape log, action queue, malformed-call handling`.

## Task 6: Rules, chair rule, rounds, day loop, votes

**Files:**
- Create: `crates/room-engine/src/rules.rs`, `src/chair.rs`, `src/day.rs`, `src/votes.rs`
- Modify: `crates/room-store/src/project.rs` (`rule.*`, `vote.*`, `day.*`), `src/queries.rs` (`current_rule`, `open_votes`, `ballots_for`)
- Test: `crates/room-e2e/tests/turn_taking_votes.rs`, fixture `turn_taking_votes.mock.json`

**Interfaces:**
- Produces: `rules::seed_rules(engine)` at `start`: one `rule.applied` v1 per `cfg.sandbox_rule_seeds()` with `by = {System,"config","seed"}`; `rules::get<T: DeserializeOwned>(store, room_id, name) -> T`; `rules::validate_patch(name: &str, patch: &Value) -> Result<Value, String>` — accepts only the per-rule schemas in design §5.11 (`chair`, `stagnation`, `birth`, `mutation_operators`, `population`, `rounds_per_day`, `mutation_rate`, `stagnation_days`); anything else → `rule.rejected { reason }` and no vote opens; `rules::prompt_table(store, room_id) -> String` (current rules as a short table, included in every turn prompt).
- Produces: `chair::Order::compute(rule: &ChairRule, living: &[Persona], round: u32, rng) -> Vec<Slot>` with `Slot { persona_id, challenge: Option<String /*target*/> }`; default `ChairRule { order: "round_robin", moderator_last: true, challenge_every: 2 }` → non-moderators in seating order, moderator last; on rounds where `round % challenge_every == 0` one extra `Slot` for a random non-moderator with `challenge = Some(last speaker)`, placed before the moderator's slot.
- Produces: `day::run_day(engine: &mut Engine) -> Result<DayOutcome>`: appends `day.started`, loops `round = 1..=rounds_per_day`, for each `Slot` → `take_turn`; after each turn, if any `Deferred` `propose_rule`: `votes::open(…)` → `vote.called { vote_id, rule, patch, proposer }`; on a `vote` tool call → `vote.cast`; a vote closes when every living persona has cast or at `day.ended` (missing = abstain): `vote.closed { yes, no, abstain, passed }` and if `yes > living/2` → `rule.applied` (next version, `by = {Persona, proposer, "vote"}`, `vote_id`); `call_vote` (moderator) → `vote.called { non_binding: true }`, closed the same way, never applies anything. Then the end-of-day phases (Tasks 9–13 append here), then `day.ended`; waits so the day took ≥ `min_day_seconds` (clock-based; skipped under `FakeClock`). `enum DayOutcome { Completed, Paused, Killed, Collapsed }`. Stop when `living_personas().len() < 2` → `room.collapsed`.
- Produces: `Engine::run(&mut self, max_days: Option<u32>) -> Result<DayOutcome>` loops `run_day` until `Some(n)` days done or outcome ≠ `Completed`.

- [ ] **Step 1: Write the failing test** `turn_taking_votes.rs` (run-harness *moderator turn-taking and votes*): `population = 3`, `rounds_per_day = 2`; fixture: innovator round 1 `propose_rule {rule:"rounds_per_day", patch:{"value": 3}}`; other two vote `yes` on their next turn. Assert the `turn.spoken` order is `[innovator, <random>, moderator, innovator, <random>, <challenge slot>, moderator]` (seeded rng makes `<random>` fixed; the challenge slot is round 2), `vote.called` then two `vote.cast` then `vote.closed { yes: 2, no: 0, abstain: 1, passed: true }` then `rule.applied { rule: "rounds_per_day", version: 2, value: 3 }`; `current_rule("rounds_per_day") == 3`; `patch_outside_schema_rejected` — `propose_rule {rule: "trust_decay", …}` → `rule.rejected`, no `vote.called`; `assert_artifact`; `assert_replay_equal`. `vote_majority_counts_living_at_close` — not yet testable (retire comes in Task 10); add then.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(engine): sandbox rules, chair rule with challenge turns, day loop, votes that patch rules`.

## Task 7: Memory — writes, access rows, retrieval, reflect 3–5

**Files:**
- Create: `crates/room-engine/src/memory.rs`, `src/retrieval.rs`, `src/reflect.rs`
- Modify: `src/turn.rs` (retrieve before prompt, `memory.accessed` per injected memory), `src/day.rs` (reflection phase), `src/tools.rs` (`reflect` schema), `crates/room-store/src/project.rs` (`memory.*`), `src/queries.rs` (`memories_for`, `last_access_day`, `relationships_about`)
- Test: `crates/room-e2e/tests/memory_writes.rs`, `tests/ten_round_day.rs`, fixtures; `crates/room-engine/tests/retrieval.rs`

**Interfaces:**
- Produces: `memory::write(engine, persona_id, kind, text, importance, about: Option<String>, source_ids, evidence) -> Memory` (appends `memory.written`).
- Produces: `retrieval::retrieve(store, persona_id, query: &str, day: u32, trust_decay: f64, k: usize) -> Vec<ScoredMemory>` with `ScoredMemory { memory: Memory, score: f64 }`; `score = 0.3·recency + 0.2·importance/10 + 0.5·jaccard(tokens(memory.text), tokens(query))`, `recency = 0.5^((day − last_access_day_or_created_day)/3)`; `Relationship` importance multiplied by `(1 − trust_decay)^(days since last turn involving about_persona_id)`; `k = 8`; `pub fn tokens(s: &str) -> BTreeSet<String>` (lowercase, split on non-alphanumerics, drop len < 3).
- Produces: `reflect` tool schema: `{memories: [{kind: "episodic"|"relationship"|"reflection", text, importance: 1..10, about_persona_id?, evidence?: [string]}] (minItems 3, maxItems 5), rewrite_philosophy?: {text, reason, evidence: [string]}}`; `reflect::run_reflection(engine) -> Result<()>` — for each living persona one `CallKind::Reflect` call with its day's turns; validate count 3–5 and kinds; on violation retry once with a corrective message; still invalid → `reflection.failed { persona_id, reason }` (in design §5.8; add the variant to `EventKind` here if Task 1 didn't), no rows written; valid → `memory.written` × n. `rewrite_philosophy` is handled in Task 8 (ignored here with a `tool.result deferred`).

- [ ] **Step 1: Write the failing tests.** `retrieval.rs`: `score_formula_matches_design` (three hand-built memories, assert order and `score` to 1e-9); `relationship_importance_decays`. `memory_writes.rs` (run-harness *memory writes*): one persona, one finished day, fixture `reflect` returns 4 memories → exactly 4 `memory.written` for that persona with `day == 1`, none before `day.ended`'s reflection phase; `reflect_count_outside_range_rejected` (Review Focus 3): fixture returns 2, then 6 → `reflection.failed`, zero `memory.written` from reflection. `ten_round_day.rs` (run-harness *ten-round session shape*): `population = 4`, `rounds_per_day = 10`, fixture `"*"`; assert `day.ended.round == 10`, exactly 5 challenge turns (rounds 2,4,6,8,10) each with `challenge == Some(previous speaker)`, every living persona has 3–5 reflection memories, each `turn.requested` is preceded by ≤ 8 `memory.accessed` for that turn; `assert_artifact`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(engine): memory stream, access-row recency, lexical retrieval, 3–5 reflection memories`.

## Task 8: Philosophy rewrite, versions, diffs, restart proves no revert

**Files:**
- Create: `crates/room-engine/src/philosophy.rs`
- Modify: `src/reflect.rs` (handle `rewrite_philosophy`), `src/engine.rs` (`Engine::resume`), `crates/room-store/src/project.rs` (`persona.versioned` → `persona_versions` + `persona_changes`)
- Test: `crates/room-e2e/tests/permanent_identity.rs`, fixture

**Interfaces:**
- Produces: `philosophy::new_version(engine, persona_id, text, by: By, reason, evidence: Vec<String>, mutation: Mutation) -> Result<PersonaVersion>` — reads current, appends `persona.versioned { version: cur+1, prev_version_id }`; projection writes the full text row and a `persona_changes` row with `diff = similar::TextDiff::from_lines(old, new).unified_diff().header("v{n}", "v{n+1}").to_string()`; `evidence` must be non-empty for `SelfRewrite` (else `Err(NoEvidence)` and `reflection.failed`).
- Produces: `Engine::resume(deps, cfg, room_id) -> Result<Engine>` — opens the store, reads `rooms` for the config snapshot and rng seed, `day`/`round` from the last `day.*` event, current versions from `current_persona_versions`; appends `room.resumed`. There is no function that writes an older philosophy as current.

- [ ] **Step 1: Write the failing test** `permanent_identity.rs` (run-harness *permanent identity change*): day 1 reflect fixture with `rewrite_philosophy { text: "<seed text> I now believe speed beats polish.", reason: "…", evidence: ["mem_0003"] }` → `persona.versioned { version: 2, mutation: SelfRewrite, by.kind: Persona }`, `persona_changes.diff` contains `+` line with `speed beats polish`; drop the engine; `Engine::resume` → `current_version(id).version == 2` and text unchanged; run day 2 with a crash simulated (drop mid-day after `day.started`), resume again → still v2; `no_revert_surface_exists` — grep the workspace source for `revert` (case-insensitive) → zero matches outside docs/tests; `assert_artifact`; `assert_replay_equal`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(engine): self-rewritten philosophy versions with diffs; resume keeps the mutation`.

## Task 9: Distillation

**Files:**
- Create: `crates/room-engine/src/distill.rs`
- Modify: `src/day.rs` (phase 2), `crates/room-store/src/queries.rs` (`undistilled_episodes_older_than(persona, day_cutoff)`)
- Test: `crates/room-e2e/tests/distillation.rs`, fixture

**Interfaces:**
- Produces: `distill::run(engine) -> Result<()>`: for each living persona, episodes with `day < today − memory_retention_days` and not referenced by any `Distilled` memory's `source_ids` → one `CallKind::Distill` call (prompt: the episodes with ids; output schema `{text, source_ids: [string]}`; `source_ids` must be a subset of the input ids, else retry once, then `reflection.failed { reason: "distill" }` and nothing written), then `memory.written { kind: Distilled, source_ids, importance: 7 }` and `memory.distilled { persona_id, memory_id, source_ids }`. Raw episodes are untouched (append-only guarantees it).

- [ ] **Step 1: Write the failing test** `distillation.rs` (run-harness *distillation stub*): `memory_retention_days = 1`, run 3 days with 3 episodic memories/day; after day 3 exactly one `Distilled` memory whose `source_ids` are the day-1 episode ids, each id resolves to an unchanged row (dump before/after compare for those rows); `assert_artifact`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): distil old episodes into source-linked notes`.

## Task 10: Vitality, stagnation, retire, birth, forced mutation

**Files:**
- Create: `crates/room-engine/src/vitality.rs`, `src/evolution.rs`, `src/mutation.rs`
- Modify: `src/day.rs` (phase 3), `src/chair.rs` (chair hand-off), `src/votes.rs` (majority of living at close), `crates/room-store/src/project.rs` (`vitality.computed`, `stagnation.flagged`, `persona.retired/born`), `src/queries.rs` (`vitality_window`, `retired_personas`, `unseated_seeds`)
- Test: `crates/room-e2e/tests/selection_birth.rs`, fixtures; `crates/room-engine/tests/vitality.rs`

**Interfaces:**
- Produces: `vitality::compute(store, persona_id, day) -> Vitality { rewrite_delta, memory_novelty, relational_shift }` — `rewrite_delta = levenshtein(prev, cur)/max(len)` on philosophy text (0 if no new version today; use `similar::TextDiff::ratio` → `1 − ratio`), `memory_novelty = mean over today's new memories of (1 − max jaccard vs all of the persona's memories from earlier days)` (1.0 if none; design §5.4), `relational_shift = |personas whose Relationship memory about me written today differs from their previous| / (living − 1)`; appends `vitality.computed`.
- Produces: `evolution::tick(engine) -> Result<()>`: compute vitality for all living; stagnation rule `{ rewrite_delta_lt: 0.05, memory_novelty_lt: 0.2, days: <stagnation_days> }` → `stagnation.flagged` + `persona.retired { reason: "stagnation" }` the same tick; then while `living < population` → `birth::one(engine)`; then forced mutation: for each living persona, `rng.gen::<f64>() < mutation_rate` → `mutation::random(engine, persona_id)`.
- Produces: `birth::one(engine)`: weighted draw over `rule birth { child: 0.7, clone: 0.15, immigrant: 0.15 }`; **child**: parents = top-2 living non-moderators by mean `rewrite_delta` over the last `stagnation_days`; `CallKind::Blend` call with both philosophies → child text; then `mutation::random` on the child; new `Persona { parents, generation: max(parent gen)+1, birth_kind: Child }`, `persona.born { inherited_memory_ids }` = top-5 `Distilled` of each parent (copied as new `memory.written` rows with `links = [original id]`), two `Relationship` stubs `"I am the child of <A> and <B>"`, `persona.seated`, `persona.versioned v1 { by: {Birth, "<A>+<B>", "blend"}, mutation: Blend }` then v2 from the mutation; fewer than 2 candidates → fall back to **clone** (a retired persona's last version + its Distilled notes; `by: {Birth, "<id>", "clone"}`); none → **immigrant** (random unseated seed; none left → `room.collapsed`) (Review Focus 5).
- Produces: `mutation::random(engine, persona_id) -> Result<PersonaVersion>`: operator drawn by rng from `["invert_stance", "adopt_foreign_value", "drop_belief", "amplify"]`; `CallKind::Mutate` call with the operator's instruction (and for `adopt_foreign_value` a random seed's philosophy excerpt) → new text; `new_version(…, by: {Mutation, operator, "random"}, reason: "random mutation: <op>", evidence: [], mutation: Random(op))`.
- Chair hand-off: if the moderator is retired, `rule chair.moderator_id` becomes the living persona with the highest `relational_shift` (new `rule.applied` by `{System,"chair","handoff"}`).

- [ ] **Step 1: Write the failing tests.** `vitality.rs`: `rewrite_delta_zero_without_rewrite`, `novelty_one_without_prior_memories`, `novelty_low_when_repeating_seed_memories`, `relational_shift_counts_changed_views`. `selection_birth.rs`: `population = 4`, `stagnation_days = 2`, `mutation_rate = 0`, fixture: persona `X` never rewrites and its reflect memories repeat its seed memories verbatim; others rewrite daily. Run 3 days → `stagnation.flagged { X }` on day 2's tick, `persona.retired { X }`, `persona.born { birth_kind: Child, parents: [A, B] }` with `inherited_memory_ids` ≤ 10, child `persona.versioned` v1 `Blend` then v2 `Random(op)`; living count back to 3 non-moderators; `assert_artifact`; `assert_replay_equal`. `birth_falls_back_when_one_parent` (`population = 3`, both non-moderator X and Y stagnant → first birth has one candidate → `Clone` of X or Y … then `Immigrant` when no retired remain). `forced_mutation_rate_one_mutates_everyone` (`mutation_rate = 1.0`, one day → every living persona has a `Random(_)` version). `vote_majority_counts_living_at_close` (Task 6's deferred test): open vote, retire one voter before close → `vote.closed` counts the remaining living.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): vitality numbers, stagnation retire, births by blend/clone/immigrant, random mutation`.

## Task 11: Search, action queue decisions, human writes, daily report, pause

**Files:**
- Create: `crates/room-engine/src/search.rs` (`BraveSearch`, `FakeSearch` implementing `WebSearch`), `src/actions.rs`, `src/report.rs`, `src/human.rs`
- Modify: `src/turn.rs` (`web_search` → search with rate cap), `src/day.rs` (phase 4: report; pause logic), `crates/room-store/src/project.rs` (`action.approved/denied/replied`, `human.*`, `room.paused/resumed`)
- Test: `crates/room-e2e/tests/action_queue.rs`, `tests/daily_report.rs`, fixtures; `crates/room-engine/tests/brave.rs` (wiremock)

**Interfaces:**
- Produces: implementations of PR #7's `room_core::search::WebSearch` (`SearchResponse { provider, raw, hits }` as built): `BraveSearch::new(key: Secret, http)` GET `https://api.search.brave.com/res/v1/web/search?q=`; `FakeSearch::from_fixture(path)` keyed by query; engine reserves `prices.search_cost()` per call, caps `search_per_hour = 20` (clock-based; over → `tool.result { outcome: "clamped" }`), stores `tool.result { raw, untrusted: true }` and injects only `hits` into context prefixed "untrusted web result".
- Produces: `actions::approve(store, ids, action_id, by_human: &str) -> Result<()>` → `action.approved` (new row state `Approved`); `deny` → `action.denied`; `reply(store, ids, action_id, text)` → `action.replied` + `memory.written { persona: requester, kind: FromHuman, importance: 9, text }` + `human.replied`. These are the only functions that change an action's state and they take no `Persona` argument.
- Produces: `report::write_day(engine) -> Result<PathBuf>` → `<data_dir>/exports/<room_id>/reports/day-<N>.md` with sections: Spoke (per persona turns), Rewrote (persona, version, `rewrite_delta`), Flagged/Retired/Born, Rule patches, Escape attempts, Pending actions, Spend today/this week vs caps; deterministic ordering; also appended as `day.ended.report_path`.
- Produces: pause: if `pause_every_days > 0 && day % pause_every_days == 0` → `room.paused { reason: "intervention_window", pause_id }`; `Engine::run` returns `Paused`; `room resume` → `room.resumed`; if the pause exceeds `pause_timeout_hours` (clock) → `human.silent { pause_id }` then `room.resumed`.

- [ ] **Step 1: Write the failing tests.** `brave.rs`: `brave_request_has_token_header_and_parses_hits`. `action_queue.rs` (run-harness item e of the old plan): fixture `contact_user` → `action.requested`; `approve` → `action.approved`, `current_actions` shows `Approved`; `reply(…, "keep going")` → `FromHuman` memory of the requester with that text, injected into its next turn's `memory.accessed`; `deny` path; `search_rate_cap_clamps_21st_call`; `assert_artifact`. `daily_report.rs`: 2-day run, report file content equals `tests/e2e/artifacts/daily_report.day-2.md`; `pause_window_times_out_as_silence` (`pause_every_days = 1`, FakeClock stepping 25 h → `human.silent`, `room.resumed`).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): web search with raw untrusted results, approve/deny/reply, daily report, intervention pause`.

## Task 12: Exports, CLI, replay acceptance

**Files:**
- Create: `crates/room-engine/src/export.rs`, `crates/room-cli/Cargo.toml`, `src/main.rs`, `src/cmd/{start,stop_all,resume,read,diff,approve,export,replay}.rs`
- Modify: `crates/room-store/src/queries.rs` as the read commands need
- Test: `crates/room-e2e/tests/acceptance_replay.rs`, `crates/room-cli/tests/cli.rs` (uses `assert_cmd`)

**Interfaces:**
- Produces: `export::write_bundle(store, room_id, out_dir) -> Result<Vec<PathBuf>>` writing exactly design §5.8's file list (`room.json, transcript.json, transcript.md, personas/<id>.v<N>.json, memories/<id>.json, lineage.json, rules.json, escapes.json, actions.json, reports/, costs.json, events.jsonl`); `export::write_all(store, out_root)` → `exports/full/<date>/` per room.
- Produces: `room` CLI (`clap` derive): `start [--config room.toml] [--room-id <id>] [--nudge "<text>"] [--days N]`, `stop-all`, `resume --room-id`, `read transcript|persona <id> [--history]|memory <persona> [--kind]|lineage|rules|escapes|actions|report [--day N]|costs [--room-id]`, `diff persona <id> <vA> <vB>`, `approve <action>`, `deny <action>`, `reply <action> "<text>"`, `nudge "<text>"` (only valid before day 1), `export [--room-id|--all]`, `replay <room-id> [--until <seq>] --into <path>`. Provider chosen by config: `models.base_url` starting with `mock://` → `MockTransport` (Task 3's `Router::from_config`); else `ReqwestTransport`. `start` refuses to run a non-mock provider unless `seeds/prices.json` has an entry for every configured model.

- [ ] **Step 1: Write the failing tests.** `acceptance_replay.rs` (spec §17 acceptance): 3-day scenario with the full fixture set (rewrite, vote, retire, birth, action, search) → `write_bundle`; every listed file exists; `assert_replay_equal` on the whole DB; every `persona_versions` row has non-empty `by.kind`, `reason`, and non-empty `evidence` unless `version == 1`; `events.jsonl` line count equals `last_seq`; `assert_artifact("acceptance_replay")`. `cli.rs`: `start_with_mock_runs_two_days_and_read_transcript_prints_turns`; `approve_changes_state`; `replay_into_fresh_db_matches` (runs `room replay … --into tmp.db`, compares `dump_projections`); `start_refuses_unpriced_model`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(cli,engine): json export bundle, room CLI, replay acceptance`.

## Task 13: First paid day (gated on Mustafa)

**Files:**
- Modify: `seeds/prices.json` (real SKUs from provider pages, with the page URL and date in a `sources` field), `room.toml` (local, git-ignored), `docs/ledger.md` (lessons), `tests/e2e/runs/<run-id>/expectation.md` (the run-harness sheet, filled before the run)

- [ ] **Step 1: Gate.** Confirm `budget_wall` and `tool_denial` E2Es are green on `main`. **Ask Mustafa** (money): which cheap chatter SKU via OpenRouter, which moderator SKU, and the first-run cap (recommend `$5` via `weekly_cap_usd = 5` in the local `room.toml`). Do nothing further until he answers.
- [ ] **Step 2:** Fill `seeds/prices.json` from the providers' own pricing pages (not aggregators); fill the expectation sheet (inputs, expected outputs, MUST NOT HAPPEN, stop conditions, cost bound).
- [ ] **Step 3:** `OPENROUTER_API_KEY=… BRAVE_API_KEY=… room start --days 1 --nudge "<Mustafa's nudge>"`. Watch spend via `room read costs`.
- [ ] **Step 4:** `room read transcript`, `room read persona <id> --history`, `room read report --day 1`. Fill the observed half of the sheet; open bug-log rows for anything wrong.
- [ ] **Step 5:** Record in `docs/ledger.md` under `## Lessons` (prompt problems, tool-schema failures, cost per day) and the v0 actuals from git. Commit `chore: first recorded day, prices, lessons`.

## Task 14: Linux VPS deploy kit

Carried over from PR #7's plan (its Task 13, operator decision 12: Room runs 24/7 on a small Linux VPS). Deps: Task 12. No provisioning, no real server — that spends money and is Mustafa's step.

**Files:**
- Create: `deploy/room.service`, `deploy/room.env.template`, `deploy/backup.sh`, `deploy/room-backup.service`, `deploy/room-backup.timer`, `docs/deploy.md`
- Test: `crates/room-e2e/tests/deploy_kit.rs`

**Interfaces:**
- Produces: release build for `x86_64-unknown-linux-gnu` (documented command in `docs/deploy.md`: `cargo build --release --target x86_64-unknown-linux-gnu`, or `cross`).
- Produces: `deploy/room.service` systemd unit: `Restart=on-failure`, dedicated `room` user, `WorkingDirectory=/var/lib/room`, `EnvironmentFile=/etc/room/room.env`, `ExecStart=/usr/local/bin/room start --config /var/lib/room/room.toml` and `ExecStop=/usr/local/bin/room stop-all`. A restart resumes the room (`Engine::resume`, Task 8); it never restores an older identity.
- Produces: data dir layout `/var/lib/room/{room.db, exports/, room.toml}`; `backup.sh` uses `sqlite3 room.db ".backup …"` (safe under WAL) plus a tarball of `exports/`, keeps 14 days; refuses to run if `/etc/room/room.env` is looser than `0600` or not owned by `room`.
- Produces: `docs/deploy.md`: provisioning (Mustafa), install, start/stop, `room stop-all`, restore from backup, and the manual step of setting provider-side prepaid credit limits to match `weekly_usd_cap`.

- [ ] **Step 1: Write the failing test** `deploy_kit.rs`: `unit_and_env_template_hold_no_secret_values` (no line in either file matches `(?i)(sk-|key\s*=\s*\S{8,})`; the env template has only `NAME=` lines for the names in `room.toml.example`); `unit_has_restart_and_envfile` (contains `Restart=on-failure`, `EnvironmentFile=`, `ExecStop=` with `stop-all`); `backup_refuses_loose_env_permissions` (run `backup.sh` with `ROOM_ENV_FILE` pointing at a `0644` temp file → non-zero exit, nothing written); `shellcheck_clean` when `shellcheck` is on `PATH` (skipped with a printed note otherwise).
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(deploy): systemd unit, backups, env-file secrets, deploy guide`.
