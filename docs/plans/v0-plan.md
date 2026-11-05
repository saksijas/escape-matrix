# v0 plan — headless Rust backend, record everything

Spec: `docs/spec/room-spec.md` (§3, §6–§10, §13, §15, §16, §17).
Goal: `room start --topic "..."` runs one group of default personas to a
clean stop, records every event in `room.db`, exports the session bundle to
JSON, and `room read …` shows it back. No UI. No reflection/evolution yet
(those are v1/v2), but the event kinds and tables for them exist.

**Acceptance (spec §17):** a session rebuilt from `events.jsonl` matches the
live projections byte-for-byte; every persona change has `by`/`reason`/
`evidence`; no history row is ever updated (triggers enforce it).

**Compressed first run (do this first):** Moderator + 2 personas, 1 group,
5 rounds, Haiku-class model everywhere. Get a real recorded session by day
2–3, then widen to 6 personas.

Dependencies are listed per task; run unblocked tasks in parallel worktrees.

## Task 1 — Cargo workspace skeleton
Deps: none.
- Workspace with crates `room-core` (types, events, domain), `room-store`
  (SQLite, migrations, projections, replay), `room-llm` (providers, router,
  mock), `room-tools` (tool schemas, outer-sandbox gateway, search),
  `room-engine` (round loop, moderator, memory retrieval, board),
  `room-cli` (binary `room`, clap).
- `rust-toolchain.toml` (stable), `rustfmt.toml`, clippy `-D warnings`.
- `room.toml.example` with outer-sandbox config: hard USD cap per day and
  per session, max tokens, search calls/hour, provider base URLs, model per
  role. Secrets only from env (`OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY`,
  `BRAVE_API_KEY`).

## Task 2 — Event envelope and kinds
Deps: 1.
- `Event { seq, id, ts, session_id, group_id, turn_id, actor, kind, payload, caused_by, cost }`
  per spec §15.2; ULID ids; UTC RFC 3339.
- `EventKind` enum with typed payloads for the full v0 set in §15.2
  (include v1–v3 kinds as variants now so the log never needs a breaking
  change; they can be unused).
- Serde round-trip; `events.jsonl` line format.

## Task 3 — SQLite store, migrations, append-only guarantees
Deps: 2.
- WAL mode; migrations for every table in §15.3.
- Triggers rejecting `UPDATE`/`DELETE` on history tables.
- `current_*` views over latest versions.
- `Store::append(event, projection_writes)` in one transaction.
- `room replay` core: rebuild all projections into a fresh DB from events.

## Task 4 — Personas and seeds
Deps: 3.
- `seeds/personas/*.json` for the 6 defaults (Moderator, Operator, Revenue,
  Skeptic, Technologist, Researcher) from spec §5.1 and the §7 core shape.
  Bench personas (§5.2/§5.3) as seed files too, not seated.
- `persona.spawned` (gen 0) + `persona.versioned` v1 on first boot.
- Prompt builder: core identity + retrieved memories + relationship blurbs
  + recent transcript summary (§8). Prompt text is recorded in
  `model.request`.

## Task 5 — Model router and mock provider
Deps: 2.
- OpenAI-compatible adapter (covers OpenRouter, DeepSeek, Together, Groq…)
  and Anthropic adapter. Model per role from config (§16).
- Price table in `seeds/prices.json` (§16 table 1); compute USD per call.
- Record full request (headers redacted) and raw response as
  `model.request` / `model.response`.
- `MockProvider`: replays canned responses keyed by (persona, turn index)
  from a fixture file. Used by every test.
- Hard cap check before each call (outer sandbox): over cap → `budget.clamped`
  event and the group pauses.

## Task 6 — Tools and outer-sandbox gateway
Deps: 2, 5.
- Strict JSON schemas: `propose_idea`, `score_idea`, `flag_risk`,
  `web_search`, Moderator tools (`seat`, `mute`, `set_budget`,
  `extract_ideas`, `end_session`). Retry once on malformed call, then record
  failure.
- `web_search` via Brave (Serper adapter optional); raw results stored,
  marked untrusted; rate limit from config.
- Gateway: any real-world action → `action.requested` + `actions` row
  `awaiting_approval`. Unknown/forbidden tools and attempts to touch outer
  config → `escape_attempt` with result `denied_outer`.
- Kill switch: `room stop-all` writes a kill file checked every turn;
  `kill.pulled` event.

## Task 7 — Memory store and retrieval
Deps: 3, 5.
- Memory kinds per §6; `memory.written` with importance, `as_of`, links.
- Embeddings via provider API, stored as f32 BLOB; mock embeddings in tests.
- Retrieval score §8 (α=0.3 recency, β=0.2 importance, γ=0.5 relevance,
  top-k 8); `memory.retrieved` event listing ids + scores per turn.
- Episodic memory appended after each turn.

## Task 8 — Round loop and Moderator
Deps: 4, 5, 6, 7.
- Moderator opens/reframes topic (`topic.set` with constraint), picks
  speakers (round-robin + Skeptic slot), enforces budgets.
- Stop on: max rounds, no-new-idea × 2, kill, budget.
- Session start snapshots effective rules + seating into `sessions`.

## Task 9 — Idea board
Deps: 6, 8.
- `idea.proposed` / `idea.scored` (one row per agent per round) /
  `idea.status_changed`; rubric weights from in-sandbox rules (§10);
  aggregate = median of per-agent weighted scores, computed in a view.

## Task 10 — JSON export bundle
Deps: 3, 8, 9.
- `exports/<session_id>/` with every file in §15.3; written at session end
  and by `room export --session <id>` / `--all`.

## Task 11 — CLI read path
Deps: 3, 10.
- `room start`, `room stop-all`, `room read transcript|board|persona|memory|evo|actions`,
  `room approve <id>`, `room deny <id>`, `room export`, `room replay`,
  `room diff persona` (§15.4). `--follow` on transcript.

## Task 12 — E2E harness and acceptance
Deps: 8, 9, 10, 11.
- Harness: temp dir, fresh `room.db`, MockProvider fixtures, fake clock,
  fake search.
- Scenarios: (a) 3-persona 5-round session to clean stop; (b) budget clamp;
  (c) kill switch mid-session; (d) escape attempt (agent asks for an API key,
  tries to disable approval) is denied and logged; (e) real-world action is
  queued, then approved via CLI.
- Golden artifacts in `tests/e2e/artifacts/`; `ROOM_UPDATE_ARTIFACTS=1`.
- Acceptance: replay → byte-for-byte equal projections; trigger test proves
  history `UPDATE` fails.

## After v0
First real run on cheap models (budget cap $5), read the transcript, tune
persona seeds and Moderator prompt, then start v1 (spec §17).
