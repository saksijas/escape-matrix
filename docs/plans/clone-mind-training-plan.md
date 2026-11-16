# clone-mind-training: rotation — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** an operator-started rotation in `clones.db`: 5 days together, 5 days in two-person pair rooms, alternating until every pair of clones has met, with one continuous identity and day count per clone, and no silent turns.

**Architecture:** pair rooms are *retreat rooms*: rooms with zero residents and two guest seats, reusing the envoy `Seat` (self read from and written to the home log), behind their own rotation-gated paths (neighbours stays off). The home room's day loop gains a gate that opens retreats through the founding channel of the running `room run`, waits, and resumes at day D+P+1. All rotation state is events; phase is a pure function of the log.

**Tech Stack:** Rust 2024, tokio, rusqlite store, existing `room-*` crates; E2E via `room-e2e` mock harness.

**Spec:** `docs/superpowers/specs/2026-11-16-clone-mind-training-rotation-design.md` (approved 2026-11-16, §5.6 answers). Interface map from the code read of 2026-11-16 is summarised per task below.

## Global Constraints

- Off unless the config has `[rotation]`: with it absent, every committed artifact under `tests/e2e/artifacts/` is byte-identical (`cargo test --workspace` green without `ROOM_UPDATE_ARTIFACTS`).
- `[rotation]` is operational: never in `OuterConfig::snapshot()` (config.rs:948); `RawOuterConfig` keeps `deny_unknown_fields`.
- History is append-only; every new fact is an event (kinds.rs `event_kinds!` + `payloads!`, events-only arm in room-store `project.rs:660–700`, `DESIGN_KINDS` + samples in room-core tests).
- Each room's log replays alone (`assert_rooms_replay_apart`) and the whole DB replays equal.
- Nothing from `experiments/clone-room/latents.json` in any prompt; prompts never mention rounds, schedule or other pair rooms.
- Envoy behaviour unchanged (`memories_only` stays for envoys).
- Fence edits in shared files with `// clone-mind Task <n>`.
- No test calls a paid provider.

## Review Focus

1. **Restart mid pair phase** (process killed on pair day 3): the home must still wait, the three retreats resume at their own day, and nobody is seated twice. → Task 3 `restart_mid_pair_phase`.
2. **`room run --config clones.toml` must not start a new filler room** (room_cap 2, one living room, neighbours off) and ended retreats must not print "ended"/push `Stop::Collapsed`. → Task 3 `run_does_not_fill_or_collapse`.
3. **`--days` on the home must not hang** waiting on retreats that inherited `max_days`: retreats run with `max_days = None`. → Task 3 `home_days_limit_with_retreats`.
4. **Relationship `about` ids from pair rooms stay plain home ids** (`maja`, not `maja@clones_group`), or the analysis join breaks. → Task 4 `pair_memories_are_home_shaped`.
5. **A clone retired or gone at a phase boundary**: its pairs are skipped, its partner's retreat is not opened (or ends early), and the schedule is not recomputed. → Task 7 `skipped_pair_after_retirement`.

---

## Task 1: Core types and config

**Files:**
- Modify: `crates/room-core/src/config.rs` (`RotationConfig`, `rotation: Option<RotationConfig>` on `RawOuterConfig`/`OuterConfig`, validation in `OuterConfig::validate`)
- Modify: `crates/room-core/src/kinds.rs` (7 kinds, `RetreatRef`, `RoomStarted.retreat`)
- Modify: `crates/room-store/src/project.rs` (events-only arm), `crates/room-store/src/lib.rs` (`rotation.started` operator-only, like `world.*` ~675–700)
- Test: `crates/room-core/tests/events.rs`, `crates/room-core/tests/samples/mod.rs`, `crates/room-core/tests/config.rs`

**Interfaces:**
- Produces:
  - `pub struct RotationConfig { pub enabled: bool, pub home: RoomId, pub together_days: u32, pub pair_days: u32 }` (`deny_unknown_fields`; days 1..=30).
  - Kinds (payload structs, serde snake_case):
    `rotation.started {home, together_days, pair_days, rng_seed: u64, residents: Vec<PersonaId>, schedule: Vec<Vec<(PersonaId, PersonaId)>>, first_day: u32}`,
    `rotation.phase {round: u32, kind: PhaseKind /* together|pair */, first_day: u32, pairs: Vec<PairRoom>}` with `PairRoom {room: RoomId, a: PersonaId, b: PersonaId}`,
    `rotation.seated {guest_id, persona, name, from_room, round}`,
    `rotation.returned {persona, host: RoomId, last_day: u32}`,
    `rotation.pair_skipped {round, a, b, reason: String}`,
    `rotation.finished {rounds: u32, day: u32}`,
    `turn.retried {persona_id, reason: String /* "silent" */, attempt: u32}`.
  - `pub struct RetreatRef { pub home: RoomId, pub round: u32, pub a: PersonaId, pub b: PersonaId, pub first_day: u32 }`; `RoomStarted.retreat: Option<RetreatRef>` with `#[serde(default, skip_serializing_if = "Option::is_none")]` (pattern: `RoomStarted.founding`, kinds.rs:413–416).
  - Config validation with rotation on: `wealth` off is allowed; `(1 + ⌊(population−1)/2⌋) × cost_pressure_usd_per_day ≤ usd_per_day` (clones: 4 × 3.5 ≤ 15). This replaces the spec's "room_cap ≥ 4" (retreats don't hold slots, Task 3).

- [ ] **Step 1: Write failing tests**: `rotation_config_parses_and_validates` (good table loads; `together_days = 0` and an unknown key are refused; 5 × 3.5 > 15 refused with population 9), `rotation_absent_snapshot_unchanged` (snapshot JSON of `room.toml.example` equals the committed one), add the 7 kinds to `DESIGN_KINDS` and samples so `samples_cover_every_kind_in_order` fails.
- [ ] **Step 2: Run** `cargo test -p room-core` → FAIL (unknown kinds / field).
- [ ] **Step 3: Implement** the types, kinds, projection arms, operator-only guard for `rotation.started`.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS, no artifact changed (`git status tests/e2e/artifacts` clean).
- [ ] **Step 5: Commit** `feat(rotation): config table and event kinds`.

## Task 2: Schedule, `room rotation start|status`

**Files:**
- Create: `crates/room-engine/src/rotation.rs` (register in `lib.rs`), `crates/room-cli/src/cmd/rotation.rs`
- Modify: `crates/room-cli/src/main.rs` (Command variant + dispatch)
- Test: `crates/room-e2e/tests/rotation_start.rs`, artifact `tests/e2e/artifacts/rotation_start.e2e.json`

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `pub fn circle(ids: &[PersonaId], seed: u64) -> Vec<Vec<(PersonaId, PersonaId)>>`: circle method on the sorted ids, round order shuffled by `Rng::for_draw(seed, ["rotation-rounds"])`; an odd count gets a bye (that clone sits the pair phase out at home-waiting; recorded as `pair_skipped {reason: "bye"}` in Task 7).
  - `pub fn start(store: &Store, cfg: &RotationConfig, seed: u64) -> Result<EventId, EngineError>`: residents = living non-Moderator personas of `home`; `first_day` = home's next day; refuses a second start and fewer than 2 residents.
  - `pub enum Phase { Together { round: u32, first_day: u32 }, Pair { round: u32, first_day: u32 }, Finished }` and `pub fn phase_at(started: &RotationStarted, day: u32) -> Phase` (pure: rounds R; together T, pair P; day d ≥ first_day; cycle `T+P`; after R pair phases, one final together phase, then `Finished`).
  - CLI: `room rotation start [--config] [--seed]` (operator append, pattern `cmd/world.rs`, safe beside `room run`), `room rotation status` (phase, round, pairs, days left).

- [ ] **Step 1: Failing tests**: `circle_covers_every_pair_once` (6 ids → 5 rounds × 3 pairs, 15 distinct unordered pairs, nobody twice in a round; 5 ids → 5 rounds with one bye each), `phase_at_walks_the_cycle` (T=5,P=5,R=5,first_day=10: day 10→Together r1, 15→Pair r1, 20→Together r2, 59→Pair r5, 60→Together final, 65→Finished), E2E `rotation_start` (4-clone mock room: `rotation.started` recorded, Moderator excluded, second start refused, artifact compared).
- [ ] **Step 2: Run** `cargo test -p room-engine rotation && cargo test -p room-e2e --test rotation_start` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** same → PASS.
- [ ] **Step 5: Commit** `feat(rotation): schedule and operator start/status`.

## Task 3: Retreat rooms and the waiting home

**Files:**
- Modify: `crates/room-engine/src/engine.rs` (`retreat: Option<RetreatRef>` on `Engine`; `open_retreat_with_gate`, modelled on `found_with_gate` 914–1049; `resume_as` 694: a retreat with no day starts at `retreat.first_day` and skips `reseed` and the upgrade helpers 877–890)
- Modify: `crates/room-engine/src/rooms.rs` (`RoomFactory::found` dispatches retreats; `plan_rooms_for`: with rotation on force `no_fill`, skip ended retreats, retreats never fill a slot; spawn retreats with `max_days = None`)
- Modify: `crates/room-store/src/society.rs` (`slot_rooms` excludes rooms whose `room.started.retreat` is set), `crates/room-engine/src/founding.rs:439` (same exclusion), `start_refusal` (engine.rs:308)
- Modify: `crates/room-engine/src/envoys.rs` (rotation-gated seats: `is_away`/`guest_seat`/`guests_today` also see `rotation.seated` without `rotation.returned`, independent of `neighbours`)
- Modify: `crates/room-engine/src/day.rs` (`rotation::home_gate` after `human::gate`; `DayOutcome::Waiting`; `Wait::Rotation` in `run_attended` 527), `crates/room-cli/src/cmd/mod.rs:511–516`, `crates/room-cli/src/cmd/run.rs`
- Test: `crates/room-e2e/tests/rotation_phases.rs` (template `founded_runtime.rs`), artifact `rotation_phases.e2e.json`

**Interfaces:**
- Consumes: `phase_at`, `RotationStarted` (Task 2).
- Produces:
  - `pub async fn home_gate(engine: &mut Engine) -> Result<Option<DayOutcome>, EngineError>`: at a Together→Pair boundary records `rotation.phase` and calls `engine.notify_founded(room)` per pair (room id `<home>.r<round>.<a>-<b>`); while any retreat of the round has not ended returns `Waiting`; when all ended records `rotation.returned` per clone and sets `engine.day = first_day + pair_days` **inside** `run_day` (so `run_attended`'s `done` check sees the jump).
  - `Engine::open_retreat_with_gate(...)`: one transaction of `room.started {retreat}`, the home's current rules copied as `rule.applied` v1 (minus `speak_beats`), `rotation.seated` ×2; chronicler off, news off, `engine.day = first_day`.
  - Retreat rooms never run `run_day` (no `collapsed()`, no births, no audit, no embed, no evolution tick); their day is Task 4's `retreat_day`. For this task a stub that ends the room after `pair_days` days is enough.

- [ ] **Step 1: Failing tests** in `rotation_phases.rs` (4 clones, T=1, P=1): `home_waits_and_resumes` (home day D; retreats `…r1.a-b`, `…r1.c-d` opened via the channel; home records no `day.started` during the pair day; resumes at D+2 with `rotation.returned` ×4), `run_does_not_fill_or_collapse` (room_cap 2: no `room_2` started; no `Stop::Collapsed` from ended retreats), `restart_mid_pair_phase` (drop the process after the retreats' first beat, rerun: same rooms, nobody seated twice), `home_days_limit_with_retreats` (`--days 3` returns), `assert_rooms_replay_apart` + `assert_replay_equal`.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test rotation_phases` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS; full `cargo test --workspace` → no other artifact changed.
- [ ] **Step 5: Commit** `feat(rotation): retreat rooms and the waiting home`.

## Task 4: The pair-room day

**Files:**
- Modify: `crates/room-engine/src/rotation.rs` (`retreat_day`), `crates/room-engine/src/turn.rs` (`SelfAt` 115–127 and day stamping use `engine.day` when `engine.retreat` is set; `RETREAT_TOOLS`), `crates/room-engine/src/prompt.rs` (retreat block), `crates/room-engine/src/memory.rs:123` and `envoys.rs` `home_event:269` (same day rule), `crates/room-tools/src/tools.rs` (`RETREAT_TOOLS = [PASS, NOTE_COMMONS]`)
- Test: `crates/room-e2e/tests/rotation_pairs.rs`, artifact `rotation_pairs.e2e.json`

**Interfaces:**
- Consumes: Task 3 retreat engine.
- Produces:
  - `pub async fn retreat_day(engine: &mut Engine) -> Result<DayOutcome, EngineError>`: `day.started`, `2 × rounds_per_day` beats with one speaker per beat, alternating seat `(beat−1) % 2` (the beat snapshot then shows the partner's last line), guest reflection (Task 5 makes it full; here memories-only is acceptable), code-only `report::write_day`, `day.ended`; after `pair_days` days `room.ended {reason: "retreat"}`.
  - Retreat prompt block, exact copy: `You and {name} are alone together for a few days. Talk to each other. Ask, answer, say what you feel.`
  - All guest memory/version/access events land in the home log stamped with the retreat's day (D+1 … D+P).

- [ ] **Step 1: Failing tests**: `guests_alternate` (turn order a,b,a,b…), `pair_memories_are_home_shaped` (home `memories` rows for both clones with `day` in D+1..D+P and `about_persona_id` = plain partner id), `retreat_prompt_has_no_schedule` (no "round", "rotation", other pair names, or any latent dimension word in any retreat request), artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test rotation_pairs` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(rotation): pair-room day`.

## Task 5: Full guest evolution in pair rooms (parallel with 6, 7)

**Files:**
- Modify: `crates/room-engine/src/reflect.rs` (`reflect_guest` for retreats: no `memories_only`; `check()` 1268/1339–1360 takes others = the partner as home `LivingPersona` and validates `about` against home; `write_guest` 366/394 writes plain ids for retreats; strip `want_child_with` for retreat guests), `crates/room-engine/src/philosophy.rs` (`append_version_in(home: &RoomId, …)`), `crates/room-engine/src/mutation.rs` (`random_in(engine, home, id, cause)`, draw `Rng::for_draw(home_rng_seed, ["mutation", day, id])`, idempotent via `mutated_on(home, id, day)`), `crates/room-engine/src/distill.rs` (guest distill over home episodes)
- Test: `crates/room-e2e/tests/rotation_evolve.rs`, artifact

**Interfaces:**
- Consumes: `retreat_day` (Task 4).
- Produces: retreat end of day = reflection with rewrite → forced mutation (home `mutation_rate`) → distillation, all as home events with the retreat day.

- [ ] **Step 1: Failing tests**: `rewrite_in_pair_room_versions_at_home` (mock rewrite → home `persona.versioned` with the pair day, evidence citing pair-room events), `forced_mutation_in_pair_room` (rate 1.0), `distill_runs_for_guests`, `no_child_wish_from_retreat`, replay equal.
- [ ] **Step 2–4:** run → FAIL, implement, run → PASS.
- [ ] **Step 5: Commit** `feat(rotation): clones evolve in pair rooms`.

## Task 6: No silence (parallel with 5, 7)

**Files:**
- Modify: `crates/room-engine/src/turn.rs` (after the malformed retry 802–828: same echo + correction pattern, `turn.retried {reason: "silent", attempt: 2}`), `crates/room-store/src/queries.rs` (`last_turn_silent(room, persona) -> bool`)
- Test: `crates/room-e2e/tests/rotation_silence.rs`, artifact

**Interfaces:**
- Produces: a turn is silent when `passed_by` is set or `beat::is_silent_text` (beat.rs:83). In a retreat every silent turn is retried once with `Say it to {name}.`; in the rotation home a silent turn is retried once only if the persona's previous turn was silent, with `Say something to the room.` A second silence is recorded as is. Outside a rotation nothing changes.

- [ ] **Step 1: Failing tests**: `pair_silence_retried_once` (mock: pass then words → one `turn.retried`, spoken words), `second_silence_kept`, `home_one_pass_allowed_two_retried`, `no_retry_without_rotation` (existing `free_speaking` artifact unchanged).
- [ ] **Step 2–4:** run → FAIL, implement, run → PASS.
- [ ] **Step 5: Commit** `feat(rotation): no silent turns`.

## Task 7: Reports, `room read pairs`, finish and skips (parallel with 5, 6)

**Files:**
- Modify: `crates/room-engine/src/report.rs` (`## Rotation` in the home's first report after a pair phase: phase, round, pair rooms, the pair table; gated on rotation events so old reports are byte-identical), `crates/room-engine/src/export.rs` (`pairs(store, home, round: Option<u32>)`), `crates/room-cli/src/cmd/read.rs` (`ReadWhat::Pairs { round }`), `rotation::home_gate` (`rotation.pair_skipped` for a gone clone or bye at a boundary; `rotation.finished` after the final together phase)
- Test: `crates/room-e2e/tests/rotation_report.rs`, artifact

**Interfaces:**
- Produces: `pairs` JSON: `[{round, a, b, before: {warmth, respect, day}|null, after_pair: …, after_together: …}]` for each ordered pair (latest relationship view of a about b at or before each boundary day).

- [ ] **Step 1: Failing tests**: `home_report_has_rotation_section` (bytes compared), `read_pairs_three_points`, `skipped_pair_after_retirement` (a clone retired before round 2 → its pairs `pair_skipped`, partner not seated, schedule unchanged), `finished_recorded`.
- [ ] **Step 2–4:** run → FAIL, implement, run → PASS.
- [ ] **Step 5: Commit** `feat(rotation): report, read pairs, skips and finish`.

## Task 8: Acceptance and switch-over notes

**Files:**
- Test: `crates/room-e2e/tests/acceptance_rotation.rs`, fixture `tests/e2e/fixtures/acceptance_rotation.mock.json`, artifact
- Modify: `docs/HANDOVER.md`, `docs/ledger.md`, `experiments/clone-room/README.md`

- [ ] **Step 1: Failing test** `full_rotation_six_clones`: the 6 `seeds/clones` + Moderator, T=1, P=1 → 5 rounds, 15 pairs, `rotation.finished`; `assert_replay_equal`; `assert_rooms_replay_apart`; no latent words (`kids`, `ambition`, … the six dimension names and the literal numbers from `latents.json`) and no "round"/"rotation" in any request; two runs with the same seed give the same artifact.
- [ ] **Step 2–4:** run → FAIL, fix, run → PASS; `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`.
- [ ] **Step 5: Docs**: HANDOVER section "Clone-room rotation" with the operator steps (add `[rotation]` to `clones.toml`; stop the `resume` process with SIGTERM; start `room run --config clones.toml`; `room rotation start`), the stagnation note (pair phases reset the streak, so nobody retires during the rotation with `stagnation_days = 30`), and that home `persona.versioned` evidence may cite pair-room event ids. Ledger actuals.
- [ ] **Step 6: Commit** `test(rotation): acceptance; docs`.

**Order:** 1 → 2 → 3 → 4 → {5, 6, 7 in parallel worktrees} → 8.

---

## Separate branch: `world-pay` (from `main`, not part of this plan's branch)

Mustafa (2026-11-16) wants to pay individual personas for their work. `room world profit` pays only treasuries. This is a main-world change and must not wait on, or depend on, `clone-mind-training`.

- `room world pay <room> <persona> <coins> --reason "…"`: operator only, new kind `world.paid {persona, coins, reason}`, new coins into `p:<persona>` (wealth_ledger kind `world_pay`); the persona reads the reason once in its next turn, like `world.profit`. Refused for a persona not living in the room or coins ≤ 0.
- E2E: `world_pay.rs` (paid coins in the ledger, the persona's next prompt shows the line, others' prompts don't, replay equal, non-operator refused).
- Deploy: the running main `room run` must be restarted on the new binary **before** the first `world pay`, since an old binary may not read the new kind.
