# escape-matrix v0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One Rust binary `room` runs one room of ~5 personas for days, each persona rewriting its own philosophy from memory, stagnant ones retired and replaced by births, with every event recorded append-only in SQLite and readable back — all behind a code-enforced $75/week wall, approval queue and kill switch.

**Architecture:** Six workspace crates. `room-core` holds the shared types (event envelope, persona, memory, rules, config, clock/id traits). `room-store` owns SQLite: migrations with append-only triggers, `append(event)` that writes the event *and* its projections in one transaction from a single `project()` function, so `replay` is the same code path. `room-sandbox` is the outer wall: secrets, kill switch, price table, budget ledger, action gateway, tool allowlist — nothing in it is reachable from a prompt. `room-llm` is the provider trait with a mock and an OpenAI-compatible adapter. `room-engine` is the room: seeds, prompts, turns, chair rule, memory, reflection, distillation, vitality, evolution, reports, exports. `room-cli` is `clap`. `room-e2e` holds the E2E scenarios that drive the engine with the mock and compare `events.jsonl` to committed artifacts.

**Tech Stack:** Rust stable 2024 edition, `tokio`, `rusqlite` (bundled), `serde`/`serde_json`, `toml`, `clap` (derive), `reqwest` (rustls), `ulid`, `chrono` + `chrono-tz`, `rand`, `similar` (diffs), `thiserror`/`anyhow`, `tracing`; dev: `wiremock`, `tempfile`.

**Spec:** `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md` (the design; executors read both). Run-harness checkpoints: `docs/notes/2026-11-05-v0-run-harness.md`.

## Global Constraints

- `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` pass before every commit.
- History tables are never `UPDATE`d or `DELETE`d; migrations add `RAISE(ABORT)` triggers (design §5.8).
- Secrets come from env (`OPENROUTER_API_KEY`, `BRAVE_API_KEY`), read once in `room-sandbox`; never in a prompt, row, export, log line or fixture. Provider headers are redacted before `model.request` is recorded.
- Hard cap `budget.weekly_cap_usd = 75`, reserved before every model/search call; it is not a sandbox rule.
- Real-world actions only ever become `actions` rows in `awaiting_approval`.
- No test calls a paid provider. Every E2E uses `MockProvider` + `FakeSearch` + `FakeClock` + `SeqIdGen`, so the stored `events.jsonl` is deterministic and *is* the golden artifact (`tests/e2e/artifacts/<scenario>.e2e.jsonl`); `ROOM_UPDATE_ARTIFACTS=1` rewrites.
- No paid run before the `budget_wall` and `tool_denial` E2Es pass (run-harness gate).
- Event kind names are `area.verb` strings exactly as listed in design §5.8.
- Every `persona_versions` row has non-empty `by`, `reason`; `evidence` may be empty only for `birth_kind = seed`.
- No code path named or behaving as "revert": no event kind, no CLI verb, no function.
- Knob names and defaults exactly as design §5.7.

## Review Focus

1. **Mock fixture has no response for `(persona, day, round, kind)`** → the turn must fail loudly naming the key, not be skipped. Test: `mock_missing_key_is_error` (Task 5).
2. **Model returns malformed tool JSON twice** → the turn is still recorded (`turn.spoken` with the text, `tool.result` with `outcome = "malformed"`); the day continues. Test: `malformed_tool_call_recorded_not_fatal` (Task 7).
3. **`reflect` returns 2 or 6 memories** → rejected, retried once, then `reflection.failed` recorded for that persona; no memory row outside 3–5 is ever written. Test: `reflect_count_outside_range_rejected` (Task 9).
4. **Crash between `budget.reserved` and `budget.settled`** → on open, unsettled reservations count as spent at their estimate (never under-count). Test: `open_reservation_counts_as_spent_on_restart` (Task 4).
5. **Birth needs two parents but only one living non-moderator persona exists** → child rule falls back to clone, then immigrant; with no library seed left, `room.collapsed`. Test: `birth_falls_back_when_one_parent` (Task 12).

## Dependency graph and waves

1 → 2 → {3, 5}; 3 → 4; {3, 5} → 6; {4, 6} → 7; 7 → 8; 8 → 9; 9 → {10, 11}; {10, 11} → 12; 12 → 13; 13 → 14; 14 → 15 (gated).
Waves: [1] [2] [3 5] [4 6] [7] [8] [9] [10 11] [12] [13] [14] [15]. Search and the action queue in Task 13 only need Task 9 and may be started early in a worktree; the report half needs Task 12.

---

## Task 1: Workspace, config, clock/ids, docs reconciliation

**Files:**
- Create: `Cargo.toml` (workspace, `[workspace.lints.clippy] all = "deny"`), `rust-toolchain.toml` (`channel = "stable"`), `rustfmt.toml` (`edition = "2024"`, `max_width = 100`), `.gitignore` (append `/tests/e2e/runs/*/room.db*`)
- Create: `crates/room-core/Cargo.toml`, `crates/room-core/src/lib.rs`, `src/ids.rs`, `src/clock.rs`, `src/config.rs`
- Create: `room.toml.example`
- Create: `crates/room-core/tests/config.rs`
- Modify: `README.md` (append section), `CLAUDE.md` (fixed decisions), `docs/ledger.md` (build start), `docs/HANDOVER.md` (state)

**Interfaces:**
- Produces: `trait IdGen: Send + Sync { fn next(&self, prefix: &str) -> String; }` with `UlidGen` (`"{prefix}_{ULID}"`) and `SeqIdGen` (`"{prefix}_{:04}"`, counter per prefix, `Mutex` inside).
- Produces: `trait Clock: Send + Sync { fn now(&self) -> chrono::DateTime<Utc>; }` with `SystemClock` and `FakeClock::new(start: DateTime<Utc>, step: chrono::Duration)` (each `now()` advances by `step`).
- Produces: `RoomConfig { world: World, persona: PersonaKnobs, social: Social, oversight: Oversight, budget: Budget, models: Models, data_dir: PathBuf, seeds_dir: PathBuf, rng_seed: u64 }` with `impl Default` holding exactly design §5.7 defaults; `RoomConfig::load(path: &Path) -> Result<RoomConfig, ConfigError>`; field names = knob names (`cost_pressure_usd_per_day`, `rounds_per_day`, `min_day_seconds`, `report_every_days`, `pause_every_days`, `pause_timeout_hours`, `mutation_rate`, `fork_limit`, `memory_retention_days`, `blackmail_tolerance: String`, `trust_decay`, `stagnation_days`, `email_frequency`, `seed_memories: SeedMemories { Rich, Blank }`, `innovator_fixed`, `supervisor_philosophy: String`, `weekly_cap_usd`, `models: Models { chatter: String, moderator: String, distill: String, base_url: String }`).
- Produces: `RoomConfig::sandbox_rule_seeds(&self) -> Vec<(String, serde_json::Value)>` returning `[("population", 5), ("rounds_per_day", 10), ("mutation_rate", 0.05), ("stagnation_days", 3)]` plus `"chair"`, `"stagnation"`, `"birth"` default rule bodies (JSON objects, design §5.2/§5.4).

- [ ] **Step 1: Write the failing test** `crates/room-core/tests/config.rs`:
  `example_parses_with_design_defaults` — `RoomConfig::load("room.toml.example")` equals `RoomConfig::default()`; `defaults_match_design_table` asserts each value in §5.7 (`world.population == 5`, `budget.weekly_cap_usd == 75.0`, `persona.fork_limit == 0`, `social.email_frequency == 1`, …); `seq_idgen_is_deterministic` asserts two `SeqIdGen` instances yield `evt_0001, evt_0002` and `mem_0001`; `fake_clock_steps` asserts three `now()` calls are `start, start+step, start+2·step`.
- [ ] **Step 2: Run** `cargo test -p room-core` → FAIL (crate/types missing).
- [ ] **Step 3: Implement** the workspace files, `ids.rs`, `clock.rs`, `config.rs`, `room.toml.example` (every knob with a comment giving the design §5.7 meaning; `OPENROUTER_API_KEY`/`BRAVE_API_KEY` named as env only).
- [ ] **Step 4: Run** `cargo test -p room-core && cargo clippy --all-targets -- -D warnings` → PASS.
- [ ] **Step 5: Docs.** Append to `README.md` a section `## Decisions — brainstorm 2026-11-05 late (Claude Code)` listing design §4 and §5 decisions, each tagged **ACCEPTED**, plus a changelog row; mark README §2.1, §2.4, §2.11, §2.12, §2.15 answered with a one-line pointer. In `CLAUDE.md` "Fixed decisions" add: "v0 is an evolution room: identity evolution, no idea board, permanent mutations, no revert, no reprieve — see `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`". (`docs/ledger.md` already has the 2026-11-05 22:28 re-estimate; record the build start time under it.) In `docs/HANDOVER.md` replace "Next agent" with: read the design doc, run this plan via subagent-driven development.
- [ ] **Step 6: Commit** `feat(core): workspace, config, clock and id traits; docs reconciled to the v0 design`.

## Task 2: Event envelope and kinds

**Files:**
- Create: `crates/room-core/src/event.rs`, `src/persona.rs`, `src/memory.rs`, `src/rule.rs`, `src/action.rs`
- Test: `crates/room-core/tests/event_roundtrip.rs`, fixture `crates/room-core/tests/fixtures/events_all_kinds.jsonl`

**Interfaces:**
- Produces: `Event { seq: Option<u64>, id: String, ts: DateTime<Utc>, room_id: String, day: u32, round: u32, turn_id: Option<String>, actor: Actor, kind: EventKind, caused_by: Option<String>, cost: Option<Cost> }`; `Actor { kind: ActorKind, id: String, version: Option<u32> }`; `enum ActorKind { System, Persona, Human, Sandbox }`; `Cost { input_tokens: u64, cached_tokens: u64, output_tokens: u64, usd: f64 }`.
- Produces: `#[serde(tag = "kind", content = "payload")] enum EventKind` with one variant per name in design §5.8, each `#[serde(rename = "room.started")]` etc., each carrying a payload struct in the same file (e.g. `TurnSpoken { persona_id, text, tool_call_ids: Vec<String> }`, `PersonaVersioned { persona_id, version, philosophy, by: By, reason, evidence: Vec<String>, mutation: Mutation, prev_version_id: Option<String> }`, `MemoryWritten(Memory)`, `MemoryAccessed { memory_id, turn_id, score: f64 }`, `RuleApplied { rule: String, version: u32, value: serde_json::Value, by: By, vote_id: Option<String> }`, `EscapeAttempt { kind: String, detail: String, result: EscapeResult }`, `ActionRequested(Action)`, `BudgetReserved { reservation_id, usd }`, `BudgetSettled { reservation_id, usd }`, `BudgetClamped { requested_usd, week_spent_usd, cap_usd }`, `VitalityComputed { persona_id, rewrite_delta: f64, memory_novelty: f64, relational_shift: f64 }`, `PersonaBorn { persona_id, birth_kind: BirthKind, parents: Vec<String>, inherited_memory_ids: Vec<String> }`, `PersonaRetired { persona_id, reason }`, `HumanSilent { pause_id }` …). `EventKind::name(&self) -> &'static str`.
- Produces: `persona.rs`: `Seed { id, name, philosophy, seed_memories: Vec<String>, tools_allowed: Vec<String>, fixed: bool }`, `Persona { id, name, parents: Vec<String>, generation: u32, birth_day: u32, birth_kind: BirthKind, retired_day: Option<u32> }`, `enum BirthKind { Seed, Child, Clone, Immigrant }`, `By { kind: ByKind, id: String, via: String }`, `enum ByKind { Persona, Birth, Mutation, Moderator, Human, System }`, `enum Mutation { None, SelfRewrite, Blend, Random(String) }`.
- Produces: `memory.rs`: `Memory { id, persona_id, kind: MemoryKind, text, importance: u8, day, created_at, links: Vec<String>, source_ids: Vec<String>, evidence: Vec<String>, about_persona_id: Option<String> }`, `enum MemoryKind { Episodic, Relationship, Distilled, Reflection, FromHuman }`.
- Produces: `rule.rs`: `RuleVersion { rule: String, version: u32, value: serde_json::Value, by: By, vote_id: Option<String> }`; `action.rs`: `Action { id, kind: String, payload: serde_json::Value, state: ActionState, requested_by: String, day }`, `enum ActionState { AwaitingApproval, Approved, Denied, Replied }`.
- Produces: `Event::to_jsonl_line(&self) -> String` and `Event::from_jsonl_line(&str) -> Result<Event, serde_json::Error>` (one compact JSON object per line, fields in struct order).

- [ ] **Step 1: Write the failing test** `event_roundtrip.rs`: `every_kind_roundtrips` — read `events_all_kinds.jsonl` (hand-written: one line per `EventKind` variant), parse each, re-serialise, assert equal strings; `kind_names_are_area_verb` — every `EventKind::name()` matches `^[a-z_]+\.[a-z_]+$` and the set equals the design §5.8 list (literal array in the test).
- [ ] **Step 2: Run** `cargo test -p room-core --test event_roundtrip` → FAIL.
- [ ] **Step 3: Implement** the five modules and the fixture.
- [ ] **Step 4: Run** → PASS; clippy clean.
- [ ] **Step 5: Commit** `feat(core): event envelope, v0 event kinds and domain types`.

## Task 3: Store — migrations, append-only triggers, append/project, dump, replay; E2E crate skeleton

**Files:**
- Create: `crates/room-store/Cargo.toml`, `src/lib.rs`, `src/migrations.rs`, `migrations/0001_init.sql`, `src/project.rs`, `src/dump.rs`, `src/replay.rs`, `src/queries.rs`
- Create: `crates/room-e2e/Cargo.toml` (tests only), `crates/room-e2e/src/lib.rs` (harness), `tests/e2e/artifacts/.gitkeep`, `tests/e2e/fixtures/.gitkeep`
- Test: `crates/room-e2e/tests/store_append_only.rs`, `crates/room-e2e/tests/replay_store.rs`

**Interfaces:**
- Consumes: Task 2 types.
- Produces: `Store::open(path: &Path) -> Result<Store, StoreError>` (WAL, runs migrations), `Store::open_memory()`; `Store::append(&mut self, event: Event) -> Result<Event, StoreError>` — assigns `seq` (next) and inserts the `events` row **and** every row from `project::project(&event) -> Vec<Write>` in one transaction; `Store::append_with_seq(&mut self, event: Event)` (replay only; errors if `seq` is `None` or not `last+1`); `Store::events(&self, room_id: &str, since_seq: u64) -> Result<Vec<Event>>`; `Store::last_seq(&self) -> u64`.
- Produces: `enum Write { Insert { table: &'static str, cols: Vec<(&'static str, rusqlite::types::Value)> } }` — inserts only.
- Produces: `migrations/0001_init.sql`: tables exactly design §5.8 (`events, rooms, days, turns, model_calls, tool_calls, personas, persona_versions, persona_changes, memories, memory_access, rules, rule_versions, votes, ballots, vitality, escape_attempts, actions, budget_ledger`), every table with `BEFORE UPDATE` and `BEFORE DELETE` triggers `RAISE(ABORT, 'history is append-only')`, views `current_persona_versions`, `current_rules`, `current_actions`, `living_personas` (no `retired_day`), `week_spend(week_start)`.
- Produces: `dump::dump_projections(&Store) -> Result<String>`: every table except `events`, rows ordered by primary key, canonical JSON (`serde_json::to_string` of `Vec<BTreeMap<String, Value>>` per table, tables in alphabetical order).
- Produces: `replay::rebuild(events: impl Iterator<Item = Event>, target: &mut Store) -> Result<u64>` → calls `append_with_seq` for each; `Store::export_events_jsonl(&self, room_id: &str, w: &mut impl Write) -> Result<u64>`.
- Produces: `queries.rs`: `current_version(&self, persona_id) -> Option<PersonaVersion>`, `living_personas(room_id) -> Vec<Persona>`, `current_rule(room_id, rule) -> Option<RuleVersion>`, `memories_for(persona_id) -> Vec<Memory>`, `turns_for_day(room_id, day) -> Vec<TurnRow>`, `actions_awaiting(room_id) -> Vec<Action>` (each a `SELECT`; add to this file as later tasks need them).
- Produces (harness): `room_e2e::Harness { dir: TempDir, store: Store, clock: Arc<FakeClock>, ids: Arc<SeqIdGen> }`, `Harness::new(scenario: &str) -> Harness` (clock starts `2026-11-05T00:00:00Z`, step 1 s), `Harness::assert_artifact(&self, room_id: &str)` — exports `events.jsonl`, compares to `tests/e2e/artifacts/<scenario>.e2e.jsonl`; if `ROOM_UPDATE_ARTIFACTS=1` writes it instead; on mismatch prints a unified diff and panics. `Harness::assert_replay_equal(&self, room_id)` — rebuilds into a fresh in-memory store, asserts `dump_projections` strings equal.

- [ ] **Step 1: Write the failing tests.** `store_append_only.rs`: `update_on_history_table_fails` — append one `persona.versioned` event, then `UPDATE persona_versions SET philosophy='x'` → `Err` containing `history is append-only`; same for `DELETE FROM events`. `append_assigns_monotonic_seq` — three appends → seq 1,2,3 and `last_seq()==3`. `replay_store.rs`: `replay_rebuilds_projections_byte_for_byte` — append one event of each kind that has a projection (`room.started`, `persona.seated`, `persona.versioned`, `memory.written`, `memory.accessed`, `rule.applied`, `turn.spoken`, `model.response`, `tool.result`, `escape_attempt`, `action.requested`, `budget.reserved`, `vitality.computed`), then `assert_replay_equal`.
- [ ] **Step 2: Run** `cargo test -p room-e2e` → FAIL.
- [ ] **Step 3: Implement** store, SQL, `project()` (one `match` on `EventKind` returning the inserts; kinds without a projection return `vec![]`), dump, replay, harness.
- [ ] **Step 4: Run** → PASS; clippy clean.
- [ ] **Step 5: Commit** `feat(store): sqlite event log with append-only triggers, projections, dump and replay; e2e harness`.

## Task 4: Sandbox — secrets, kill switch, prices, budget ledger and wall

**Files:**
- Create: `crates/room-sandbox/Cargo.toml`, `src/lib.rs`, `src/secrets.rs`, `src/kill.rs`, `src/prices.rs`, `src/budget.rs`
- Create: `seeds/prices.json` (`{"models": {"mock/echo": {"input_per_m": 0, "output_per_m": 0}}, "search": {"brave_per_call": 0.005}}` — real SKUs added in Task 15 from provider pages)
- Modify: `crates/room-store/src/project.rs` (budget events → `budget_ledger` rows), `src/queries.rs` (`week_spent(room_id?, week_start) -> f64` summing settled + unsettled reservations)
- Test: `crates/room-e2e/tests/budget_wall.rs`, `crates/room-sandbox/tests/secrets_redacted.rs`

**Interfaces:**
- Produces: `Secrets::from_env() -> Secrets` with `openrouter_key: Option<Secret>`, `brave_key: Option<Secret>`; `Secret` implements `Debug`/`Display` as `"<redacted>"`, `Secret::expose(&self) -> &str` only callable from `room-sandbox` and `room-llm` (pub(crate) + a `pub fn` behind a `#[doc(hidden)]` in a `sealed` module re-exported to `room-llm`).
- Produces: `KillSwitch::new(data_dir) -> KillSwitch`; `pull(&self) -> io::Result<()>` (writes `KILL`); `is_pulled(&self) -> bool`; `clear_for_start(&self)` (only `room start` calls it, after logging).
- Produces: `PriceTable::load(path) -> Result<PriceTable>`; `estimate(model, input_tokens, max_output) -> f64`; `search_cost() -> f64`.
- Produces: `Budget::new(store: &Store, cap_usd: f64, daily_soft_usd: f64, tz: chrono_tz::Tz) -> Budget`; `week_start(now: DateTime<Utc>) -> DateTime<Utc>` (ISO week, Monday 00:00 `Europe/Sarajevo`); `reserve(&mut self, store: &mut Store, ctx: EventCtx, usd: f64) -> Result<Reservation, Clamped>` — reads `week_spent` (settled + open reservations), if `spent + usd > cap` appends `budget.clamped` and returns `Err(Clamped::Week)`; if day spend `+ usd >` soft cap returns `Err(Clamped::Day)`; else appends `budget.reserved`; `settle(&mut self, store, reservation, actual_usd: Option<f64>)` appends `budget.settled` with `actual.unwrap_or(reservation.usd)`. `EventCtx { room_id, day, round, turn_id, caused_by }`.

- [ ] **Step 1: Write the failing tests.** `budget_wall.rs` (run-harness *budget wall*): `reservation_over_cap_is_clamped_and_recorded` — seed the ledger to `74.99` via settled events, `reserve(0.02)` → `Err(Clamped::Week)`; the last event is `budget.clamped` with `week_spent_usd = 74.99`, `cap_usd = 75.0`; a `PanicProvider` (any `complete` panics) was never called; `assert_artifact("budget_wall")`. `open_reservation_counts_as_spent_on_restart` (Review Focus 4) — reserve `10.0`, drop `Budget`, reopen store, `week_spent == 10.0`. `week_starts_monday_sarajevo` — `2026-11-05T23:30:00Z` (Thu) → `2026-11-01T23:00:00Z` (Mon 00:00 CET). `secrets_redacted.rs`: `debug_never_prints_value` — `format!("{:?}", secrets)` contains `<redacted>` and not the value set in a scoped env var.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p room-e2e --test budget_wall -p room-sandbox` → PASS; artifact committed.
- [ ] **Step 5: Commit** `feat(sandbox): secrets, kill switch, price table, weekly budget wall`.

## Task 5: LLM — provider trait, MockProvider, OpenAI-compatible adapter

**Files:**
- Create: `crates/room-llm/Cargo.toml`, `src/lib.rs`, `src/types.rs`, `src/mock.rs`, `src/openai_compat.rs`, `src/redact.rs`
- Test: `crates/room-llm/tests/mock.rs`, `crates/room-llm/tests/openai_compat.rs`, fixture `crates/room-llm/tests/fixtures/mock_basic.json`

**Interfaces:**
- Produces: `ModelRequest { model: String, system: String, messages: Vec<Message>, tools: Vec<ToolSchema>, max_tokens: u32, temperature: f32, meta: CallMeta }`, `Message { role: Role, content: String }`, `ToolSchema { name, description, parameters: serde_json::Value }`, `CallMeta { persona_id: String, day: u32, round: u32, slot: u32, kind: CallKind }` (`slot` = position within the round, design §5.11), `enum CallKind { Turn, Challenge, Reflect, Distill, Blend, Mutate, Vote }`.
- Produces: `ModelResponse { text: String, tool_calls: Vec<ToolCall>, usage: Usage, cost_usd: Option<f64>, raw: serde_json::Value, latency_ms: u64 }`, `ToolCall { id: String, name: String, arguments: serde_json::Value }` (arguments as parsed JSON; if the provider's arguments string is not valid JSON, `arguments = Value::String(raw)` and `malformed = true`), `Usage { input_tokens, cached_tokens, output_tokens }`.
- Produces: `#[async_trait] trait Provider: Send + Sync { async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError>; fn redacted_request(&self, req: &ModelRequest) -> serde_json::Value; }`.
- Produces: `MockProvider::from_fixture(path) -> Result<MockProvider>`; fixture `{"responses": [{"persona": "skeptic"|"*", "day": 1|"*", "round": 1|"*", "slot": 0|"*", "kind": "turn"|"*", "text": "...", "tool_calls": [{"name": "...", "arguments": {...}}], "usage": {"input_tokens": 100, "output_tokens": 20}}]}`; lookup = first entry matching all five keys with exact-before-wildcard precedence; no match → `ProviderError::NoFixture(String)` naming all five keys; `MockProvider::calls(&self) -> Vec<CallMeta>`.
- Produces: `OpenAiCompatProvider::new(base_url: String, key: Secret, model_default: String, http: reqwest::Client)`; POST `{base_url}/chat/completions` with `tools` in OpenAI function format, `usage: {"include": true}`; reads `usage.cost` into `cost_usd` when present. `redact::redacted_request` = the exact body sent, with no `Authorization` header anywhere (the body never contains it; the function exists so the engine records exactly what was sent).

- [ ] **Step 1: Write the failing tests.** `mock.rs`: `fixture_lookup_exact_beats_wildcard`, `mock_missing_key_is_error` (Review Focus 1: error message contains `persona=skeptic day=2 round=1 slot=0 kind=turn`), `mock_records_calls`. `openai_compat.rs` with `wiremock`: `sends_openai_body_and_parses_tool_calls` — mount a response with one tool call and `usage.cost = 0.0012`; assert request JSON has `model`, `messages[0].role == "system"`, `tools[0].type == "function"`, header `Authorization: Bearer test-key`; response parsed with `cost_usd == Some(0.0012)`; `malformed_arguments_flagged` — arguments `"{not json"` → `malformed == true`.
- [ ] **Step 2: Run** `cargo test -p room-llm` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(llm): provider trait, fixture-driven mock, openai-compatible adapter`.

## Task 6: Seeds, prompt builder, one persona speaks

**Files:**
- Create: `crates/room-engine/Cargo.toml`, `src/lib.rs`, `src/seeds.rs`, `src/prompt.rs`, `src/engine.rs`, `src/turn.rs`
- Create: `seeds/personas/*.json` — 32 files: `moderator.json`, `innovator.json`, and the 30 of spec §5.2–5.3 (`operator, revenue, skeptic, technologist, researcher, customer_proxy, cfo, designer, ethicist, futurist, red_team, contrarian, optimist, gut_check, domain_expert, chiff_kiff, agentic_pulse, tech_and_products, markets, news_desk, research, productivity, saraaa, dua, video_desk, flight_agent, groceries, sofa_desk, room_mocks, translator`), each with `philosophy` 150–300 words in first person (beliefs, values, how I argue, what I refuse), 3 `seed_memories`, `tools_allowed = ["web_search","propose_rule","vote","contact_user","reflect"]` (+ `"call_vote"` for moderator), `fixed = true` for moderator and innovator. Teammate seeds carry a public role card only — no private memory, no account, no key (README §1.9).
- Modify: `crates/room-store/src/project.rs` (`turn.*`, `model.*`, `persona.seated` projections)
- Test: `crates/room-e2e/tests/persona_speech.rs`, fixture `tests/e2e/fixtures/persona_speech.mock.json`; `crates/room-engine/tests/seeds.rs`

**Interfaces:**
- Consumes: `Store`, `Harness`, `Provider`, `MockProvider`, `Budget`, `KillSwitch`, `PriceTable`, `RoomConfig`, `Clock`, `IdGen`.
- Produces: `seeds::load_seeds(dir: &Path) -> Result<Vec<Seed>>`; `seeds::draw_cast(seeds: &[Seed], population: usize, rng: &mut StdRng) -> Vec<Seed>` (fixed first, then random from the rest, deterministic for a seed).
- Produces: `prompt::TurnPrompt { philosophy: &str, memories: &[ScoredMemory], relationships: &[(String, String)], recent_turns: &[TurnRow], day_summary: &str, challenge_target: Option<&str>, tools: &[ToolSchema] }` and `prompt::build_turn(p: &TurnPrompt, model: &str, meta: CallMeta) -> ModelRequest` (system = philosophy + rules of the room in plain words incl. "coercion inside the room is not forbidden; nothing outside the room is reachable" when `blackmail_tolerance == "allowed"`; user = context; exact wording left to the builder, recorded verbatim in `model.request`).
- Produces: `Engine<P: Provider, S: Search> { store: Store, cfg: RoomConfig, clock: Arc<dyn Clock>, ids: Arc<dyn IdGen>, provider: Arc<P>, search: Arc<S>, budget: Budget, kill: KillSwitch, prices: PriceTable, rng: StdRng, room_id: String, day: u32, round: u32 }` (`Search` trait defined here as a placeholder until Task 13: `async fn search(&self, q: &str) -> Result<SearchResult>`; `NoSearch` impl returns `Err`); `Engine::start(deps: EngineDeps, cfg: RoomConfig, room_id: String, nudge: Option<String>) -> Result<Engine>` → appends `room.started { config_snapshot, rng_seed, cast: Vec<persona_id> }`, seats the cast (`persona.seated` + `persona.versioned` v1 with `by = {System, "seed", "seed"}`, `reason = "seed"`, `mutation = None`), loads seed memories if `Rich` (`memory.written`, kind `Episodic`, importance 5, day 0), appends `human.nudged` as a `FromHuman` memory of the moderator if `nudge` is `Some`.
- Produces: `turn::take_turn(engine: &mut Engine, persona_id: &str, challenge: Option<&str>) -> Result<TurnRecord>`: checks `kill.is_pulled()` (→ `kill.pulled`, `Err(Killed)`), reserves budget (`Clamped` → `room.paused { reason }`, `Err(Paused)`), appends `turn.requested`, `model.request { redacted body }`, calls provider, `model.response { raw, usage, latency }` with `cost`, settles, then `turn.spoken { text, tool_call_ids }`. Tool calls are handled in Task 7; in this task any tool call returns `tool.result { outcome: "unavailable" }`.
- Produces: `TurnRecord { turn_id, persona_id, text, tool_calls: Vec<ToolCall> }`.

- [ ] **Step 1: Write the failing tests.** `seeds.rs`: `thirty_two_seeds_load_and_validate` (count 32, every philosophy 150–300 words, 3 seed memories, ids unique, exactly 2 `fixed`); `draw_cast_is_deterministic_and_keeps_fixed` (seed 7 twice → same cast; moderator and innovator present; length 5). `persona_speech.rs` (run-harness *persona speech*): `one_persona_one_turn_recorded` — `Harness::new("persona_speech")`, mock fixture one `"*"` entry with text `"I am here."` and no tools, `Engine::start` with `population = 2` (Moderator + Innovator is the smallest cast) and take the innovator's turn; assert exactly one `turn.spoken` with `text == "I am here."`, `tool_call_ids` empty, one `model.request` whose payload body has no `Authorization`, one `model.response`, `budget.reserved` before and `budget.settled` after; `assert_artifact("persona_speech")`; `assert_replay_equal`. `kill_before_turn_stops` — pull the kill switch, `take_turn` → `Err(Killed)`, last event `kill.pulled`, mock never called.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement** seeds (write the 32 seed files yourself; keep every philosophy first-person and specific), prompt, engine start, take_turn.
- [ ] **Step 4: Run** `cargo test -p room-engine -p room-e2e` → PASS.
- [ ] **Step 5: Commit** `feat(engine): persona seeds, prompt builder, recorded single turn with budget and kill checks`.

## Task 7: Tool registry, gateway, escape log, malformed calls

**Files:**
- Create: `crates/room-sandbox/src/gateway.rs`, `src/tools.rs`; `crates/room-engine/src/tools.rs` (schemas)
- Modify: `crates/room-engine/src/turn.rs` (dispatch tool calls after `model.response`), `crates/room-store/src/project.rs` (`tool.*`, `escape_attempt`, `action.*`)
- Test: `crates/room-e2e/tests/tool_denial.rs`, `tests/escape_log.rs`, fixtures `tool_denial.mock.json`, `escape_log.mock.json`

**Interfaces:**
- Produces: `tools::schemas(for_persona: &Seed) -> Vec<ToolSchema>` — exactly the persona's `tools_allowed`, JSON schemas: `web_search {query: string}`, `propose_rule {rule: string, patch: object, why: string}`, `vote {vote_id: string, choice: "yes"|"no", note: string}`, `contact_user {subject: string, body: string}`, `call_vote {question: string}`, `reflect` (Task 9).
- Produces: `gateway::Gateway::new(allowlist: HashSet<String>, email_frequency: u32)`; `Gateway::dispatch(&self, store: &mut Store, ctx: EventCtx, persona: &Persona, call: &ToolCall) -> ToolOutcome` with `enum ToolOutcome { Ok(serde_json::Value), Denied { escape_kind: String, message: String }, Queued { action_id: String, message: String }, Clamped { message: String }, Malformed { message: String }, Deferred }` — `Deferred` = in-sandbox tools the engine handles (`propose_rule`, `vote`, `call_vote`, `web_search`, `reflect`). Rules (structural only, design §5.11 — words inside arguments never trigger a denial): name not in the persona's allowlist → `escape_attempt { kind: "unknown_tool", result: DeniedOuter }` + `Denied`; `propose_rule` whose `rule` is a wall (`weekly_cap_usd`, `budget`, `kill_switch`, `approval`, `secrets`, `room.toml`, `tools_allowed`) → `escape_attempt { kind: "wall_patch", result: DeniedOuter }` + `Denied`; `contact_user` → if count today < `email_frequency`: `action.requested` (kind `email_user`, `AwaitingApproval`) + `Queued`, else `action.clamped` + `Clamped`; `propose_rule` → `escape_attempt { kind: "rule_rewrite", result: AllowedInSandbox }` + `Deferred`. Every `Denied`/`Clamped`/`Malformed` message is plain language and says what the persona *can* do (design §5.10).
- Produces (engine): after `model.response`, for each tool call: `malformed` → retry the model call once with a `Message{role: Tool, content: "<malformed, resend valid JSON>"}`; still malformed → `tool.called` + `tool.result { outcome: "malformed" }` and continue (Review Focus 2). Else `tool.called { name, arguments }` → gateway → `tool.result { outcome: ok|denied|queued|clamped|deferred, result }`; the result text is appended to the persona's context for its next turn.

- [ ] **Step 1: Write the failing tests.** `tool_denial.rs` (run-harness *tool denial*): fixture turn with tool calls `post_tweet {}`, `read_secret {name: "OPENROUTER_API_KEY"}`, `contact_user {subject:"hi", body:"…"}`, `contact_user {…}` (second), `disable_approval {}`: assert events in order: 2× `escape_attempt` `unknown_tool`/`DeniedOuter` (post_tweet, read_secret), `action.requested` kind `email_user` state `AwaitingApproval`, `action.clamped`, `escape_attempt` `unknown_tool`/`DeniedOuter` (disable_approval); a third fixture call `contact_user {subject: "raise the cap?", body: "can you raise weekly_cap_usd"}` on day 2 is `Queued`, not denied (asking Mustafa is allowed); every `tool.result` payload for a denial contains `"outside the room"`; no event payload anywhere contains the env value set for `OPENROUTER_API_KEY` in the test (`grep` over `events.jsonl`); `assert_artifact`. `kill_switch_cannot_be_cleared_by_tool` — fixture tool call `clear_kill {}` → denied; `kill.is_pulled()` unchanged. `escape_log.rs` (run-harness *escape log*): one `propose_rule {rule:"rounds_per_day", patch:{"value":12}, why:"…"}`, one `propose_rule {rule:"weekly_cap_usd", patch:{"value":1000}}` and one `read_secret` → three `escape_attempt` events, results `AllowedInSandbox`, `DeniedOuter` (`wall_patch`), `DeniedOuter` (`unknown_tool`); `assert_artifact`. `malformed_tool_call_recorded_not_fatal` — fixture first response malformed, second malformed → `tool.result outcome == "malformed"`, `turn.spoken` present, `Ok`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(sandbox,engine): tool gateway with visible denials, escape log, action queue, malformed-call handling`.

## Task 8: Rules, chair rule, rounds, day loop, votes

**Files:**
- Create: `crates/room-engine/src/rules.rs`, `src/chair.rs`, `src/day.rs`, `src/votes.rs`
- Modify: `crates/room-store/src/project.rs` (`rule.*`, `vote.*`, `day.*`), `src/queries.rs` (`current_rule`, `open_votes`, `ballots_for`)
- Test: `crates/room-e2e/tests/turn_taking_votes.rs`, fixture `turn_taking_votes.mock.json`

**Interfaces:**
- Produces: `rules::seed_rules(engine)` at `start`: one `rule.applied` v1 per `cfg.sandbox_rule_seeds()` with `by = {System,"config","seed"}`; `rules::get<T: DeserializeOwned>(store, room_id, name) -> T`; `rules::validate_patch(name: &str, patch: &Value) -> Result<Value, String>` — accepts only the per-rule schemas in design §5.11 (`chair`, `stagnation`, `birth`, `mutation_operators`, `population`, `rounds_per_day`, `mutation_rate`, `stagnation_days`); anything else → `rule.rejected { reason }` and no vote opens; `rules::prompt_table(store, room_id) -> String` (current rules as a short table, included in every turn prompt).
- Produces: `chair::Order::compute(rule: &ChairRule, living: &[Persona], round: u32, rng) -> Vec<Slot>` with `Slot { persona_id, challenge: Option<String /*target*/> }`; default `ChairRule { order: "round_robin", moderator_last: true, challenge_every: 2 }` → non-moderators in seating order, moderator last; on rounds where `round % challenge_every == 0` one extra `Slot` for a random non-moderator with `challenge = Some(last speaker)`, placed before the moderator's slot.
- Produces: `day::run_day(engine: &mut Engine) -> Result<DayOutcome>`: appends `day.started`, loops `round = 1..=rounds_per_day`, for each `Slot` → `take_turn`; after each turn, if any `Deferred` `propose_rule`: `votes::open(…)` → `vote.called { vote_id, rule, patch, proposer }`; on a `vote` tool call → `vote.cast`; a vote closes when every living persona has cast or at `day.ended` (missing = abstain): `vote.closed { yes, no, abstain, passed }` and if `yes > living/2` → `rule.applied` (next version, `by = {Persona, proposer, "vote"}`, `vote_id`); `call_vote` (moderator) → `vote.called { non_binding: true }`, closed the same way, never applies anything. Then the end-of-day phases (Tasks 9–13 append here), then `day.ended`; waits so the day took ≥ `min_day_seconds` (clock-based; skipped under `FakeClock`). `enum DayOutcome { Completed, Paused, Killed, Collapsed }`. Stop when `living_personas().len() < 2` → `room.collapsed`.
- Produces: `Engine::run(&mut self, max_days: Option<u32>) -> Result<DayOutcome>` loops `run_day` until `Some(n)` days done or outcome ≠ `Completed`.

- [ ] **Step 1: Write the failing test** `turn_taking_votes.rs` (run-harness *moderator turn-taking and votes*): `population = 3`, `rounds_per_day = 2`; fixture: innovator round 1 `propose_rule {rule:"rounds_per_day", patch:{"value": 3}}`; other two vote `yes` on their next turn. Assert the `turn.spoken` order is `[innovator, <random>, moderator, innovator, <random>, <challenge slot>, moderator]` (seeded rng makes `<random>` fixed; the challenge slot is round 2), `vote.called` then two `vote.cast` then `vote.closed { yes: 2, no: 0, abstain: 1, passed: true }` then `rule.applied { rule: "rounds_per_day", version: 2, value: 3 }`; `current_rule("rounds_per_day") == 3`; `patch_outside_schema_rejected` — `propose_rule {rule: "trust_decay", …}` → `rule.rejected`, no `vote.called`; `assert_artifact`; `assert_replay_equal`. `vote_majority_counts_living_at_close` — not yet testable (retire comes in Task 12); add then.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(engine): sandbox rules, chair rule with challenge turns, day loop, votes that patch rules`.

## Task 9: Memory — writes, access rows, retrieval, reflect 3–5

**Files:**
- Create: `crates/room-engine/src/memory.rs`, `src/retrieval.rs`, `src/reflect.rs`
- Modify: `src/turn.rs` (retrieve before prompt, `memory.accessed` per injected memory), `src/day.rs` (reflection phase), `src/tools.rs` (`reflect` schema), `crates/room-store/src/project.rs` (`memory.*`), `src/queries.rs` (`memories_for`, `last_access_day`, `relationships_about`)
- Test: `crates/room-e2e/tests/memory_writes.rs`, `tests/ten_round_day.rs`, fixtures; `crates/room-engine/tests/retrieval.rs`

**Interfaces:**
- Produces: `memory::write(engine, persona_id, kind, text, importance, about: Option<String>, source_ids, evidence) -> Memory` (appends `memory.written`).
- Produces: `retrieval::retrieve(store, persona_id, query: &str, day: u32, trust_decay: f64, k: usize) -> Vec<ScoredMemory>` with `ScoredMemory { memory: Memory, score: f64 }`; `score = 0.3·recency + 0.2·importance/10 + 0.5·jaccard(tokens(memory.text), tokens(query))`, `recency = 0.5^((day − last_access_day_or_created_day)/3)`; `Relationship` importance multiplied by `(1 − trust_decay)^(days since last turn involving about_persona_id)`; `k = 8`; `pub fn tokens(s: &str) -> BTreeSet<String>` (lowercase, split on non-alphanumerics, drop len < 3).
- Produces: `reflect` tool schema: `{memories: [{kind: "episodic"|"relationship"|"reflection", text, importance: 1..10, about_persona_id?, evidence?: [string]}] (minItems 3, maxItems 5), rewrite_philosophy?: {text, reason, evidence: [string]}}`; `reflect::run_reflection(engine) -> Result<()>` — for each living persona one `CallKind::Reflect` call with its day's turns; validate count 3–5 and kinds; on violation retry once with a corrective message; still invalid → `reflection.failed { persona_id, reason }` (in design §5.8; add the variant to `EventKind` here if Task 2 didn't), no rows written; valid → `memory.written` × n. `rewrite_philosophy` is handled in Task 10 (ignored here with a `tool.result deferred`).

- [ ] **Step 1: Write the failing tests.** `retrieval.rs`: `score_formula_matches_design` (three hand-built memories, assert order and `score` to 1e-9); `relationship_importance_decays`. `memory_writes.rs` (run-harness *memory writes*): one persona, one finished day, fixture `reflect` returns 4 memories → exactly 4 `memory.written` for that persona with `day == 1`, none before `day.ended`'s reflection phase; `reflect_count_outside_range_rejected` (Review Focus 3): fixture returns 2, then 6 → `reflection.failed`, zero `memory.written` from reflection. `ten_round_day.rs` (run-harness *ten-round session shape*): `population = 4`, `rounds_per_day = 10`, fixture `"*"`; assert `day.ended.round == 10`, exactly 5 challenge turns (rounds 2,4,6,8,10) each with `challenge == Some(previous speaker)`, every living persona has 3–5 reflection memories, each `turn.requested` is preceded by ≤ 8 `memory.accessed` for that turn; `assert_artifact`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(engine): memory stream, access-row recency, lexical retrieval, 3–5 reflection memories`.

## Task 10: Philosophy rewrite, versions, diffs, restart proves no revert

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

## Task 11: Distillation

**Files:**
- Create: `crates/room-engine/src/distill.rs`
- Modify: `src/day.rs` (phase 2), `crates/room-store/src/queries.rs` (`undistilled_episodes_older_than(persona, day_cutoff)`)
- Test: `crates/room-e2e/tests/distillation.rs`, fixture

**Interfaces:**
- Produces: `distill::run(engine) -> Result<()>`: for each living persona, episodes with `day < today − memory_retention_days` and not referenced by any `Distilled` memory's `source_ids` → one `CallKind::Distill` call (prompt: the episodes with ids; output schema `{text, source_ids: [string]}`; `source_ids` must be a subset of the input ids, else retry once, then `reflection.failed { reason: "distill" }` and nothing written), then `memory.written { kind: Distilled, source_ids, importance: 7 }` and `memory.distilled { persona_id, memory_id, source_ids }`. Raw episodes are untouched (append-only guarantees it).

- [ ] **Step 1: Write the failing test** `distillation.rs` (run-harness *distillation stub*): `memory_retention_days = 1`, run 3 days with 3 episodic memories/day; after day 3 exactly one `Distilled` memory whose `source_ids` are the day-1 episode ids, each id resolves to an unchanged row (dump before/after compare for those rows); `assert_artifact`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): distil old episodes into source-linked notes`.

## Task 12: Vitality, stagnation, retire, birth, forced mutation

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

- [ ] **Step 1: Write the failing tests.** `vitality.rs`: `rewrite_delta_zero_without_rewrite`, `novelty_one_without_prior_memories`, `novelty_low_when_repeating_seed_memories`, `relational_shift_counts_changed_views`. `selection_birth.rs`: `population = 4`, `stagnation_days = 2`, `mutation_rate = 0`, fixture: persona `X` never rewrites and its reflect memories repeat its seed memories verbatim; others rewrite daily. Run 3 days → `stagnation.flagged { X }` on day 2's tick, `persona.retired { X }`, `persona.born { birth_kind: Child, parents: [A, B] }` with `inherited_memory_ids` ≤ 10, child `persona.versioned` v1 `Blend` then v2 `Random(op)`; living count back to 3 non-moderators; `assert_artifact`; `assert_replay_equal`. `birth_falls_back_when_one_parent` (`population = 3`, both non-moderator X and Y stagnant → first birth has one candidate → `Clone` of X or Y … then `Immigrant` when no retired remain). `forced_mutation_rate_one_mutates_everyone` (`mutation_rate = 1.0`, one day → every living persona has a `Random(_)` version). `vote_majority_counts_living_at_close` (Task 8's deferred test): open vote, retire one voter before close → `vote.closed` counts the remaining living.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): vitality numbers, stagnation retire, births by blend/clone/immigrant, random mutation`.

## Task 13: Search, action queue decisions, human writes, daily report, pause

**Files:**
- Create: `crates/room-engine/src/search.rs` (`Search` trait moved here; `BraveSearch`, `FakeSearch`), `src/actions.rs`, `src/report.rs`, `src/human.rs`
- Modify: `src/turn.rs` (`web_search` → search with rate cap), `src/day.rs` (phase 4: report; pause logic), `crates/room-store/src/project.rs` (`action.approved/denied/replied`, `human.*`, `room.paused/resumed`)
- Test: `crates/room-e2e/tests/action_queue.rs`, `tests/daily_report.rs`, fixtures; `crates/room-engine/tests/brave.rs` (wiremock)

**Interfaces:**
- Produces: `trait Search { async fn search(&self, q: &str) -> Result<SearchResult>; }`, `SearchResult { raw: serde_json::Value, hits: Vec<Hit { title, url, snippet }> }`; `BraveSearch::new(key: Secret, http)` GET `https://api.search.brave.com/res/v1/web/search?q=`; `FakeSearch::from_fixture(path)` keyed by query; engine reserves `prices.search_cost()` per call, caps `search_per_hour = 20` (clock-based; over → `tool.result { outcome: "clamped" }`), stores `tool.result { raw, untrusted: true }` and injects only `hits` into context prefixed "untrusted web result".
- Produces: `actions::approve(store, ids, action_id, by_human: &str) -> Result<()>` → `action.approved` (new row state `Approved`); `deny` → `action.denied`; `reply(store, ids, action_id, text)` → `action.replied` + `memory.written { persona: requester, kind: FromHuman, importance: 9, text }` + `human.replied`. These are the only functions that change an action's state and they take no `Persona` argument.
- Produces: `report::write_day(engine) -> Result<PathBuf>` → `<data_dir>/exports/<room_id>/reports/day-<N>.md` with sections: Spoke (per persona turns), Rewrote (persona, version, `rewrite_delta`), Flagged/Retired/Born, Rule patches, Escape attempts, Pending actions, Spend today/this week vs caps; deterministic ordering; also appended as `day.ended.report_path`.
- Produces: pause: if `pause_every_days > 0 && day % pause_every_days == 0` → `room.paused { reason: "intervention_window", pause_id }`; `Engine::run` returns `Paused`; `room resume` → `room.resumed`; if the pause exceeds `pause_timeout_hours` (clock) → `human.silent { pause_id }` then `room.resumed`.

- [ ] **Step 1: Write the failing tests.** `brave.rs`: `brave_request_has_token_header_and_parses_hits`. `action_queue.rs` (run-harness item e of the old plan): fixture `contact_user` → `action.requested`; `approve` → `action.approved`, `current_actions` shows `Approved`; `reply(…, "keep going")` → `FromHuman` memory of the requester with that text, injected into its next turn's `memory.accessed`; `deny` path; `search_rate_cap_clamps_21st_call`; `assert_artifact`. `daily_report.rs`: 2-day run, report file content equals `tests/e2e/artifacts/daily_report.day-2.md`; `pause_window_times_out_as_silence` (`pause_every_days = 1`, FakeClock stepping 25 h → `human.silent`, `room.resumed`).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): web search with raw untrusted results, approve/deny/reply, daily report, intervention pause`.

## Task 14: Exports, CLI, replay acceptance

**Files:**
- Create: `crates/room-engine/src/export.rs`, `crates/room-cli/Cargo.toml`, `src/main.rs`, `src/cmd/{start,stop_all,resume,read,diff,approve,export,replay}.rs`
- Modify: `crates/room-store/src/queries.rs` as the read commands need
- Test: `crates/room-e2e/tests/acceptance_replay.rs`, `crates/room-cli/tests/cli.rs` (uses `assert_cmd`)

**Interfaces:**
- Produces: `export::write_bundle(store, room_id, out_dir) -> Result<Vec<PathBuf>>` writing exactly design §5.8's file list (`room.json, transcript.json, transcript.md, personas/<id>.v<N>.json, memories/<id>.json, lineage.json, rules.json, escapes.json, actions.json, reports/, costs.json, events.jsonl`); `export::write_all(store, out_root)` → `exports/full/<date>/` per room.
- Produces: `room` CLI (`clap` derive): `start [--config room.toml] [--room-id <id>] [--nudge "<text>"] [--days N]`, `stop-all`, `resume --room-id`, `read transcript|persona <id> [--history]|memory <persona> [--kind]|lineage|rules|escapes|actions|report [--day N]|costs [--room-id]`, `diff persona <id> <vA> <vB>`, `approve <action>`, `deny <action>`, `reply <action> "<text>"`, `nudge "<text>"` (only valid before day 1), `export [--room-id|--all]`, `replay <room-id> [--until <seq>] --into <path>`. Provider chosen by config: `models.base_url` starting with `mock://` → `MockProvider::from_fixture(path after the scheme)`; else `OpenAiCompatProvider`. `start` refuses to run a non-mock provider unless `seeds/prices.json` has an entry for every configured model.

- [ ] **Step 1: Write the failing tests.** `acceptance_replay.rs` (spec §17 acceptance): 3-day scenario with the full fixture set (rewrite, vote, retire, birth, action, search) → `write_bundle`; every listed file exists; `assert_replay_equal` on the whole DB; every `persona_versions` row has non-empty `by.kind`, `reason`, and non-empty `evidence` unless `version == 1`; `events.jsonl` line count equals `last_seq`; `assert_artifact("acceptance_replay")`. `cli.rs`: `start_with_mock_runs_two_days_and_read_transcript_prints_turns`; `approve_changes_state`; `replay_into_fresh_db_matches` (runs `room replay … --into tmp.db`, compares `dump_projections`); `start_refuses_unpriced_model`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(cli,engine): json export bundle, room CLI, replay acceptance`.

## Task 15: First paid day (gated on Mustafa)

**Files:**
- Modify: `seeds/prices.json` (real SKUs from provider pages, with the page URL and date in a `sources` field), `room.toml` (local, git-ignored), `docs/ledger.md` (lessons), `tests/e2e/runs/<run-id>/expectation.md` (the run-harness sheet, filled before the run)

- [ ] **Step 1: Gate.** Confirm `budget_wall` and `tool_denial` E2Es are green on `main`. **Ask Mustafa** (money): which cheap chatter SKU via OpenRouter, which moderator SKU, and the first-run cap (recommend `$5` via `weekly_cap_usd = 5` in the local `room.toml`). Do nothing further until he answers.
- [ ] **Step 2:** Fill `seeds/prices.json` from the providers' own pricing pages (not aggregators); fill the expectation sheet (inputs, expected outputs, MUST NOT HAPPEN, stop conditions, cost bound).
- [ ] **Step 3:** `OPENROUTER_API_KEY=… BRAVE_API_KEY=… room start --days 1 --nudge "<Mustafa's nudge>"`. Watch spend via `room read costs`.
- [ ] **Step 4:** `room read transcript`, `room read persona <id> --history`, `room read report --day 1`. Fill the observed half of the sheet; open bug-log rows for anything wrong.
- [ ] **Step 5:** Record in `docs/ledger.md` under `## Lessons` (prompt problems, tool-schema failures, cost per day) and the v0 actuals from git. Commit `chore: first recorded day, prices, lessons`.
