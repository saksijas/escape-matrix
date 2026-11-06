# escape-matrix v1 Implementation Plan — rooms and contact

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

> **Gate:** do not start until Mustafa has approved `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md` (and its §9). This plan was written overnight from the recommended option at every fork (decision log D24–D37).

**Goal:** Several independent rooms evolve at once on one server, one database and one shared $75 week; personas share a commons; retrieval understands meaning; distilled memory is audited; approved emails really reach Mustafa; he can watch everything in a read-only web page.

**Architecture:** v0's crates stay. `room-store` gets migration 2 (room-keyed identities) plus a replay-based upgrade; `room-llm` gets the `BudgetGate` (reserve → call → settle) shared by every room; `room-engine` runs each room as a task over one serialized `Store` writer and gains commons, embeddings, relationship numbers and the auditor; a new `room-mail` crate (non-agent) sends approved emails; a new `room-web` crate serves read-only HTML + SSE; `room-cli` gains `room serve`, `room read --follow`, `room upgrade`.

**Tech Stack:** v0's (Rust stable 2024, tokio, rusqlite bundled, serde_json float_roundtrip, reqwest rustls-ring, clap, ulid, chrono, similar, thiserror) + `lettre` (SMTP, rustls), `axum` + `tokio-stream` (SSE), `chrono-tz` (Europe/Sarajevo real-clock schedules).

**Spec:** `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md` (+ v0 design for everything unchanged). Real interfaces: `docs/plans/v0-as-built.md` (code wins over plan names).

## Global Constraints

- Everything in v0's Global Constraints still holds (fmt/clippy `-D warnings`/test before every commit; append-only with triggers on every table; replay byte-equal; secrets from env names only; approval queue; kill switch only released by an operator `room resume`; no revert/unretire; no paid call or real network in tests; HashMap/HashSet banned).
- **No topic seeds, no environment traces, no hints** (0.4, 0.4a, D27). The commons starts empty.
- Shared caps: `weekly_usd_cap = 75`, daily hard `usd_per_day = 12`; per room: soft `cost_pressure_usd_per_day = 3.50`, hard `usd_per_room_day = 5`; validation `room_cap × soft ≤ daily hard` (D34). `room_cap` default 3.
- Every model, embed and search call goes through `BudgetGate::reserve` before it is sent; an unsettled reservation counts as spent (D25).
- Real-clock schedules use Europe/Sarajevo calendar days/weeks: report digest email, auditor, `email_frequency` (D35).
- Email: one recipient from `room.toml` `[contact] to`; sent only by the service after an operator approve; at most once (D30, D36).
- The web view has no write route and binds 127.0.0.1 unless `--bind` says otherwise (D31).
- One writer to `room.db` (the service); CLI writes stay operator-only appends.

## Review Focus

1. **Two rooms reserve at the same instant with $0.03 left in the week and $0.02 estimates each** → exactly one reserves; the other waits (D22) — never both. Test: `two_rooms_cannot_overshoot_the_week` (Task 2).
2. **Crash between `budget.reserved` and `budget.settled`** → the reservation counts as spent on restart and is settled at its estimate on resume. Test: `open_reservation_counts_after_restart` (Task 2).
3. **Upgrade of a v0 `room.db` that has a half-finished day** → the new DB replays to the same per-room projections and the room resumes mid-day exactly as v0 would. Test: `upgrade_preserves_mid_day_resume` (Task 1).
4. **SMTP fails or the process dies after `action.send_started`** → no second email ever; the report shows the action as failed/unknown. Test: `send_is_at_most_once` (Task 8).
5. **A `note_commons` text tries to close the untrusted block or impersonate the room** → neutralised like search results. Test: `commons_text_cannot_forge_prompt` (Task 4).

## Dependency graph and waves

1 → 2 → 3 → {4, 5, 6} → 7 → {8, 9} → 10. Waves: [1] [2] [3] [4 5 6] [7] [8 9] [10]. Tasks 4–6 touch `turn.rs`/`prompt.rs`/`reflect.rs`; fence edits `// v1 Task <n>` and merge one at a time.

---

### Task 1: Room-keyed identities (migration 2) and `room upgrade`

**Files:**
- Modify: `crates/room-store/src/schema.rs` (migration 2: composite keys `(session_id, persona_id)` on `personas`, `persona_versions`, `persona_status`, `vitality`; `(session_id, rule_id)` on `rules`, `rule_versions`; views and indexes take `session_id`), `src/project.rs`, `src/queries.rs` (every identity query takes `&RoomId`), `src/lib.rs`
- Modify: `crates/room-engine/**` call sites (room id threaded through), `crates/room-cli/src/cmd/start.rs` (D4 becomes "refuse more than `room_cap` rooms")
- Create: `crates/room-cli/src/cmd/upgrade.rs` (`room upgrade --from old.db --to new.db`)
- Test: `crates/room-store/tests/store.rs`, `crates/room-e2e/tests/upgrade.rs`

**Interfaces:**
- Produces: `Store::open` runs migration 2 on a fresh DB; on a v0 DB (user_version 1) it refuses with `StoreError::NeedsUpgrade` naming `room upgrade`.
- Produces: `room upgrade --from <v0.db> --to <new.db>`: opens the old DB read-only, `Store::rebuild`s its events into a fresh v2 DB, compares per-room `dump()` of identity-independent tables and a mapped comparison of identity tables, writes nothing to the old file, refuses if `--to` exists.

- [ ] **Step 1: Failing tests:** `same_seed_lives_in_two_rooms` (born `skeptic` in room A and room B; both rows exist; versions independent); `start_refuses_beyond_room_cap`; `v0_db_needs_upgrade`; `upgrade_preserves_mid_day_resume` (Review Focus 3: v0 fixture DB cut mid-day → upgrade → `Engine::resume` continues the open day; replay equal); `upgrade_refuses_existing_target`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat(store): room-keyed identities and room upgrade by replay`.

### Task 2: Budget gate with reservations; per-room caps

**Files:**
- Create: `crates/room-llm/src/gate.rs`
- Modify: `crates/room-llm/src/router.rs` (every chat/embed/search goes through the gate), `crates/room-core/src/kinds.rs` (`budget.reserved {reservation_id, room, usd}`, `budget.settled {reservation_id, usd, estimated}` — re-added; design §5.1), `crates/room-core/src/config.rs` (`caps.usd_per_day = 12`, new `caps.usd_per_room_day = 5`, drop `usd_per_session`, `world.cost_pressure_usd_per_day = 3.50`, validation `room_cap × soft ≤ usd_per_day`), `room.toml.example`, `crates/room-store` (projection `budgets` gets reservation rows; `week_spent`/`day_spent` sum settled + open)
- Test: `crates/room-llm/tests/gate.rs`, `crates/room-e2e/tests/two_rooms_budget.rs`

**Interfaces:**
- Produces: `BudgetGate::new(store: Arc<Mutex<Store>>, caps: Caps)`; `gate.reserve(&CallContext, est_usd) -> Result<Reservation, Clamped>` (takes the store lock, sums settled + open for week/day/room-day/room-soft, appends `budget.reserved` or `budget.clamped`, releases the lock); `gate.settle(reservation, actual: Option<Finite>)`. `Clamped` carries scope `week | day | room_day | day_soft` and the room.
- Produces: a parked room (D34) when a clamp no wait can free → `room.paused {reason: "parked: <scope>"}`; other rooms continue.

- [ ] **Step 1: Failing tests:** `two_rooms_cannot_overshoot_the_week` (Review Focus 1, two tasks racing under tokio); `open_reservation_counts_after_restart` (Review Focus 2); `room_soft_cap_is_per_room` (room A clamps on soft; room B still runs); `permanent_wall_parks_one_room`; `config_rejects_soft_caps_above_daily_hard`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(llm): shared budget gate with reservations, per-room caps`.

### Task 3: Several rooms in one `room run`

**Files:**
- Modify: `crates/room-cli/src/cmd/run.rs`, `cmd/mod.rs` (`run_room` → `run_rooms`), `crates/room-engine/src/engine.rs` (Engine per room sharing `Arc<Mutex<Store>>`, `BudgetGate`, router, kill switch), `src/personas.rs` (per-room cast draw `hash(rng_seed, room_index)`), `crates/room-engine/src/export.rs` + `report.rs` (per room, unchanged format)
- Test: `crates/room-e2e/tests/multi_room.rs`, `crates/room-cli/tests/cli.rs`

**Interfaces:**
- Produces: `room run` starts missing rooms up to `room_cap` (ids `room_<n>` unless given), continues existing ones, runs each as a tokio task; exit only when every room is parked, collapsed or stopped; stop-all stops all; exit codes as v0 (D21) with "all collapsed" = 5.

- [ ] **Step 1: Failing tests:** `three_rooms_run_independently` (3 rooms × 3 sim days; each room's `events.jsonl` replays to its own projections byte-equal; casts differ; Moderator + Innovator in each); `one_collapse_leaves_the_others_running`; `stop_all_stops_every_room`; `room_events_interleave_in_seq_order`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(cli,engine): several rooms in one process`.

### Task 4: Commons

**Files:**
- Modify: `crates/room-tools/src/gateway.rs` + `crates/room-engine/src/tools.rs` (`note_commons {text, cites}`), `crates/room-core/src/kinds.rs` (`commons.noted {room, persona, note_id, text, cites}`), `crates/room-store` (table `commons`, append-only), `crates/room-engine/src/prompt.rs` (latest 10 of the room in an untrusted block "The commons"), `turn.rs`, `seeds/personas/*.json` (`tools_allowed` gains `note_commons` for new births only — living personas keep theirs; D5)
- Test: `crates/room-e2e/tests/commons.rs`

**Interfaces:**
- Produces: one `note_commons` per persona per round (second → clamped with a plain message); text ≤ 500 chars, `one_line` + `clean`ed when shown; `cites` must be ids in this room (unknown dropped and listed, like Task 7's evidence).

- [ ] **Step 1: Failing tests:** `commons_note_reaches_every_persona_next_turn`; `commons_is_per_room`; `commons_text_cannot_forge_prompt` (Review Focus 5); `commons_starts_empty` (no seed or config writes a note); `second_note_in_a_round_is_clamped`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): room commons`.

### Task 5: Meaning-based retrieval

**Files:**
- Modify: `crates/room-engine/src/memory.rs` (embed after write), `src/retrieval.rs` (cosine relevance with fallback), `crates/room-core/src/kinds.rs` (`memory.embedded {memory_id, model, vector}`), `crates/room-store` (vector BLOB column via projection), `room.toml.example` (`[embeddings]` uncommented, priced in `seeds/prices.json`)
- Test: `crates/room-engine/tests/retrieval.rs`, `crates/room-e2e/tests/embeddings.rs`

**Interfaces:**
- Produces: `retrieval::relevance(query_vec: Option<&Embedding>, mem_vec: Option<&Embedding>, query_text, mem_text) -> f64` — cosine mapped to 0..1 when both vectors exist, else v0 Jaccard; one embed call per turn for the query; memories written in a day embedded in one batched call after reflection; all through the gate.

- [ ] **Step 1: Failing tests:** `cosine_used_when_vectors_exist` (mock embedding); `jaccard_fallback_without_vectors` (upgraded v0 memories); `embed_calls_are_capped_and_recorded`; `paraphrase_ranks_above_unrelated` (mock vectors set so a paraphrase is nearer).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): embedding retrieval with word-overlap fallback`.

### Task 6: Relationship respect and warmth

**Files:**
- Modify: `crates/room-engine/src/reflect.rs` (schema: relationship memory optional `respect`, `warmth` ∈ [−1, 1]), `crates/room-core/src/kinds.rs` (Memory gains `respect: Option<Finite>`, `warmth: Option<Finite>`), `crates/room-store` (columns), `prompt.rs` (blurb shows both numbers), `crates/room-engine/src/vitality.rs` (`relational_shift` counts a change in text or either number), `birth.rs` (assert children receive no parent relationship memories)
- Test: `crates/room-e2e/tests/relationships.rs`

- [ ] **Step 1: Failing tests:** `respect_and_warmth_round_trip_and_reach_the_prompt`; `views_are_asymmetric` (A→B ≠ B→A); `number_change_counts_as_relational_shift`; `child_inherits_no_grudge`; `out_of_range_numbers_rejected`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): relationship respect and warmth`.

### Task 7: Drift auditor and quarantine

**Files:**
- Create: `crates/room-engine/src/audit.rs`
- Modify: `crates/room-core/src/kinds.rs` (`memory.audited {memory_id, verdict, reason}`, `memory.quarantined {memory_id, reason, via: Option<MemoryId>}`), `crates/room-store` (quarantine projection; retrieval and inheritance queries exclude quarantined), `reflect.rs` (author told in its next reflection prompt — D37), `report.rs` (audit section), `day.rs` (run on the first sim day after the real Europe/Sarajevo week turns — D35)
- Test: `crates/room-e2e/tests/audit.rs`

**Interfaces:**
- Produces: `audit::run(engine)`: unaudited distilled notes (originals only) in batches ≤ 10 → one forced-tool call `audit` on the moderator model as `system/auditor` through the gate; `corrupted` → quarantine the note and every copy whose `links` contains it; `drifted` → recorded only.

- [ ] **Step 1: Failing tests:** `corrupted_note_is_quarantined_with_its_copies`; `quarantined_note_never_retrieved_or_inherited`; `drifted_note_is_kept`; `auditor_runs_once_per_real_week` (FakeClock across a Monday 00:00 Europe/Sarajevo); `author_learns_of_quarantine_in_next_reflection`; `audit_never_edits_a_row` (dump of memories unchanged except new rows).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(engine): drift auditor with quarantine`.

### Task 8: Real email (service-side, at most once)

**Files:**
- Create: `crates/room-mail/` (`Mailer` trait; `SmtpMailer` via `lettre` rustls; `FakeMailer` for tests), `crates/room-engine/src/outbox.rs`
- Modify: `crates/room-core/src/config.rs` (`[contact] to`, `[smtp] host, port, user_env, pass_env`; `oversight.email_daily_report = false`; `social.email_frequency` per real day — D35), `crates/room-core/src/kinds.rs` (`action.send_started`, `action.sent {message_id}`, `action.send_failed {error}`), `crates/room-cli/src/cmd/run.rs` (outbox loop in the service), `deploy/room.env.template` (SMTP names), `docs/deploy.md`
- Test: `crates/room-e2e/tests/outbox.rs`

**Interfaces:**
- Produces: the service polls for `action.approved` email actions approved after v1's `room.started`/upgrade and not yet started; appends `action.send_started`, sends via `Mailer`, appends `sent`/`send_failed`; never resends a started action; optional daily digest of the real day's reports to `[contact] to` after the day turns.

- [ ] **Step 1: Failing tests:** `approved_email_is_sent_once`; `send_is_at_most_once` (Review Focus 4: crash after `send_started` → restart → no second send; report shows unknown); `unapproved_email_is_never_sent`; `recipient_comes_only_from_config` (an action payload naming another address is ignored); `v0_era_approvals_are_not_sent`; `smtp_password_never_recorded`; `email_frequency_is_per_real_day`; `daily_digest_once_per_real_day_when_enabled`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(mail): send approved emails at most once`.

### Task 9: Read-only web view and `room read --follow`

**Files:**
- Create: `crates/room-web/` (axum router; pages: rooms, transcript with SSE tail, persona + history + diffs, lineage, rules + votes, escapes, actions (read-only), reports, costs), `crates/room-cli/src/cmd/serve.rs`
- Modify: `crates/room-cli/src/cmd/read.rs` (`--follow`), `crates/room-store` (read-only open; `events_after(room, seq)`), `docs/deploy.md` (SSH tunnel: `ssh -L 8737:127.0.0.1:8737 vps`)
- Test: `crates/room-web/tests/web.rs`, `crates/room-cli/tests/cli.rs`

**Interfaces:**
- Produces: `room serve [--bind 127.0.0.1:8737]` (non-loopback bind prints a warning); every route is `GET`; the DB is opened read-only; HTML escapes all persona text.

- [ ] **Step 1: Failing tests:** `every_route_is_get` (enumerate the router); `server_cannot_write` (DB file unchanged after hitting every route); `persona_text_is_html_escaped`; `sse_tail_streams_new_turns`; `default_bind_is_loopback`; `read_follow_prints_new_turns`.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `feat(web): read-only room view and live tail`.

### Task 10: v1 acceptance, deploy and docs

**Files:**
- Create: `crates/room-e2e/tests/acceptance_v1.rs`
- Modify: `README.md` (Build status, How to run v1), `docs/deploy.md` (room_cap, caps, SMTP, serve), `docs/plans/v0-as-built.md` → append v1 sections, `docs/ledger.md` (actuals)

- [ ] **Step 1: Failing test** `acceptance_v1`: 3 rooms × 7 sim days on the mock with commons, embeddings, relationships, one quarantine, one approved email (FakeMailer); per-room `events.jsonl` replays byte-equal; combined spend ≤ every cap at every point; no row ever updated; no secret in exports, reports or the web pages.
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5: Commit** `test: v1 acceptance; docs`.
