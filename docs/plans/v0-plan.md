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

## Decisions (2026-11-05)

1. **Wave re-cut.** Task 11 (read path) depends only on 3, since it reads
   projections; the subcommands that need other tasks are wired by those
   tasks (see Task 11). Task 12 is split into 12a (harness) and 12b
   (scenarios + acceptance). Reason: the old chain 8 → 9 → 10 → 11 → 12 put
   the read path and the harness on the critical path when neither needs the
   engine. With the harness ready early, Tasks 8–10 can write E2E tests first.
2. **12a depends on 3 and 5, not 6; the web-search boundary trait moves to
   Task 2.** Reason: Task 6 sits in the same wave as 12a, so a dependency on
   6 would push 12a a wave later and Task 8 would start without a harness.
   12a needs only the trait to build a fake search, not the Brave adapter.
   Task 8 now depends on 12a so the round loop is built test-first against
   the harness.
3. **Determinism is designed in Task 2.** `Clock` and `IdGen` traits live in
   `room-core`. Stores, the router, tools and the engine receive them by
   injection; nothing calls `SystemTime::now`, `Ulid::new` or reads env
   outside boot. Projections are pure functions of events: no clock,
   randomness or env reads while projecting. Payloads, exports and projection
   dumps use one canonical JSON writer. Reason: spec §17's byte-for-byte replay
   and the golden artifacts are impossible otherwise.
4. **`memories.last_accessed_at` is derived, never updated.** Spec §15.3 says
   it is "updated via `memory.retrieved` events". Each retrieval writes
   append-only `memory_retrievals` rows; the view `memory_recency` returns
   the latest retrieval `ts` per memory (falling back to `created_at`). The
   retriever and exports read the view. Reason: an `UPDATE` would break the
   append-only rule and the replay comparison.
5. **`personas` is insert-only.** It holds identity and lineage, written once
   on `persona.spawned`, with the same reject-`UPDATE`/`DELETE` trigger as the
   other history tables. Retire/unretire state lives in an append-only
   `persona_status` table (one row per `persona.retired`/`persona.unretired`
   event) with a `current_persona_status` view. Reason: spec marks
   `personas` "—" (not versioned) but the hard rule forbids updates to any
   history table, and retirement is an event (§15.2 rule 6).
6. **`room run-until` is a v1 follow-up, not in Task 11.** Reason: spec §15.1
   names it in the CLI row only; §15.4 (the v0 read interface) and §17 v0
   don't list it, and its semantics (until a time, budget, generation?) are
   not defined. It belongs with the continuous multi-session supervisor
   (groups, generations), which is v1+. v0's `room start` runs one session to
   a stop condition.
7. **Embeddings go through an `Embedder` trait in `room-llm` (Task 5).**
   Anthropic has no embeddings endpoint, so the v0 adapter is
   OpenAI-compatible `/v1/embeddings` with its own `[embeddings]` config block
   (base URL, model, name of the API-key env var). Tests use a deterministic
   `MockEmbedder`. Embedding calls are model calls: recorded as
   `model.request`/`model.response` with `purpose: "embedding"`, priced, and
   counted toward the hard caps.
8. **Model IDs are config and may be unverified.** `seeds/prices.json` entries
   carry `"verified": false` until someone checks the ID against the
   provider's model list; `room.toml.example` marks the same IDs with
   `# unverified`. Spec §16 names models (e.g. "Claude Haiku 5.5") that may
   not match current provider IDs. Nothing blocks on this; tests use the mock.
9. **Reflection, trials and evolution exist only as unused types in v0.**
   Spec §3 has each agent reflect at session end; v0 skips that step (spec
   §17 puts reflections in v1). Task 2 defines their event kinds and Task 3
   their tables (`trials`, `generations`, `fitness`, `elections`, `votes`,
   `alliances`, `memories` kind `reflection`) so the log never needs a
   breaking change. No v0 code emits them.
10. **Tooling.** Removed `document-skills@anthropic-agent-skills`,
    `example-skills@anthropic-agent-skills` and the `anthropic-agent-skills`
    marketplace from `.claude/settings.json`. Reason: neither plugin exists
    in any marketplace this machine has (install failed: not found). The
    other 11 plugins are installed.
11. **Approve/deny live in the store, not the gateway.** `room approve` /
    `room deny` (Task 11) call a `room-store` function that appends
    `action.approved`/`action.denied` and the new `actions` row in one
    transaction, only from state `awaiting_approval`. Task 6's gateway only
    creates requests and has no approve path. Reason: keeps Task 11 off
    Task 6 and keeps the approve path unreachable from agent code (AGENTS.md
    hard rule).
12. **Runtime: a 24/7 Linux VPS** (2026-11-05, by: operator). Room runs
    around the clock on a small, cheap Linux VPS (about 2 vCPU / 4 GB RAM,
    Hetzner CX22-class preferred). Every model call goes to an API, so
    nothing runs locally. Reason: always-on operation at low fixed cost. The
    spec is updated in §15.1 and §16.6. New Task 13 builds the deploy kit;
    provisioning a server stays the operator's step because it costs money.
13. **Spend: hard cap of $75/week** (2026-11-05, by: operator), on prepaid API
    credits over a rolling 7-day window. It is the top-level outer cap,
    enforced by the router budget check in code and by provider-side credit
    limits, and agents cannot reach it. The per-day and per-session caps
    remain as finer outer limits nested inside it (session ≤ day ≤ week).
    Every dollar counts against all three caps. Inside the weekly cap the
    Moderator may reallocate budget between groups (`budget.reallocated`,
    with `by`/`reason`/`evidence`) but never raise it. Raising the cap is an
    edit to `room.toml`, which agent code cannot reach. Reason: a bounded
    weekly spend. The spec is updated in §9, §12.10, §13 (new "Spend caps"),
    §15.1, §15.2 (`budget.reallocated`), §16 and §17. Read "must sum inside
    it" as nesting, not as 7 × day ≤ week, so that bursty days stay possible
    while the weekly cap still clamps.
14. **Idea edits use existing kinds; there is no `idea.edited`** (2026-11-05,
    orchestrator: no spec change). An `idea.proposed` whose `idea_id` already
    exists is an edit. The projection appends an `idea_versions` row with
    `version = prev + 1`. Reason: §15.2 allows it without a new kind or a
    payload change. Follow-up for the operator: add `idea.edited`, because an
    explicit kind makes edits distinguishable from accidental re-proposals in
    the log.

## Dependency graph and waves

```
1 → 2 → {3,5} → {4,6,7,11,12a} → 8 → 9 → 10 → 12b → 13
```

| Task | Deps |
|---|---|
| 1 | — |
| 2 | 1 |
| 3 | 2 |
| 5 | 2 |
| 4 | 3 |
| 6 | 2, 5 |
| 7 | 3, 5 |
| 11 | 3 |
| 12a | 3, 5 |
| 8 | 4, 5, 6, 7, 12a |
| 9 | 6, 8 |
| 10 | 3, 8, 9 |
| 12b | all (4, 6, 7, 8, 9, 10, 11, 12a) |
| 13 | 12b |

| Wave | Tasks |
|---|---|
| 1 | 1 |
| 2 | 2 |
| 3 | 3, 5 |
| 4 | 4, 6, 7, 11, 12a |
| 5 | 8 |
| 6 | 9 |
| 7 | 10 |
| 8 | 12b |
| 9 | 13 |

Critical path: 1 → 2 → 3 → 7 (or 4) → 8 → 9 → 10 → 12b → 13. Start each task as
soon as its own deps have merged; don't wait for the whole wave.

## Shared worker rules

Every build agent gets this section with its task section and the as-built
notes of the tasks it depends on.

- **Tests first.** E2E with the `MockProvider` (and fake clock, fake search,
  `MockEmbedder`) through the Task 12a harness is the main test mechanism.
  When you must test a component in isolation, first list the ways it can
  fail, then write the tests, then the code.
- **New state follows `room-event-log`:** event kind `area.verb` with a
  serde-typed payload → projection written in the same transaction → append-
  only trigger on the table → `caused_by`/`session_id`/`group_id`/`turn_id`
  set → provenance `by`/`reason`/`evidence`/`trial_id` on mutations → export
  file → replay rebuilds it → golden artifact updated
  (`ROOM_UPDATE_ARTIFACTS=1`) and the diff reviewed.
- **Determinism:** take `Clock` and `IdGen` by injection; projections are pure
  functions of events; serialise with the `room-core` canonical JSON writer.
- **Before every commit:** `cargo fmt --all`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`.
- **Recording:** redact provider auth headers before a request is recorded.
  Search results are untrusted: stored verbatim, and wrapped in explicit
  delimiters marked as untrusted data when placed in a prompt.
- **Crates:** when two crates are equivalent (`sqlx` vs `rusqlite`, `ulid` vs
  `uuid` v7), pick one, state the reason, hide it behind a trait, and log it
  under Decisions in your report.
- **Money:** no test calls a real provider or spends money. Live tests go
  only in `tests/live/` behind `ROOM_LIVE=1`, and agents never run them.
- **Secrets** come from env only, read once at boot by non-agent code. Never
  in a prompt, table, event, export, log line or fixture.
- **Shared files:** fence edits with `// v0 Task <n>` (`# v0 Task <n>` in
  TOML, `-- v0 Task <n>` in SQL) so merges stay mechanical.
- **Report:** what was built; the real interfaces (names, signatures,
  fixtures, error types); Decisions; follow-ups (file, risk, suggested fix).

## Task 1

**Cargo workspace skeleton.** Deps: none.
- Workspace with crates `room-core` (types, events, domain), `room-store`
  (SQLite, migrations, projections, replay), `room-llm` (providers, router,
  embedder, mock), `room-tools` (tool schemas, outer-sandbox gateway,
  search), `room-engine` (round loop, moderator, memory retrieval, board),
  `room-cli` (binary `room`, clap).
- `room-cli` starts with an empty clap subcommand enum; each task adds its
  own subcommands, fenced (see Task 11).
- `rust-toolchain.toml` (stable), `rustfmt.toml`, clippy `-D warnings`.
- `room.toml.example` with outer-sandbox config: hard USD cap per day and
  per session, max tokens, search calls/hour, `weekly_usd_cap = 75`
  (Decision 13; rolling 7-day window measured with the injected `Clock`,
  session ≤ day ≤ week validated), provider base URLs, model per
  role, and an `[embeddings]` block (Decision 7). Model IDs marked
  `# unverified` (Decision 8). Each provider names the env var holding its
  key (`OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY`, `BRAVE_API_KEY`, and the
  embeddings provider's key); secrets only from env.

## Task 2

**Event envelope, kinds and determinism primitives.** Deps: 1.
- `Event { seq, id, ts, session_id, group_id, turn_id, actor, kind, payload, caused_by, cost }`
  per spec §15.2; ULID ids; UTC RFC 3339.
- `EventKind` enum with typed payloads for the full v0 set in §15.2. Include
  v1–v3 kinds (reflection, trait trials, evolution, elections, alliances)
  as variants now so the log never needs a breaking change; v0 never emits
  them (Decision 9).
- `Clock` (`now() -> Timestamp`) and `IdGen` (`next(prefix) -> Id`) traits
  with system implementations and deterministic fakes (fixed-step clock,
  counter ids) (Decision 3).
- Boundary trait for web search (`WebSearch`, request/result types), so the
  Task 12a fake and the Task 6 Brave adapter share it (Decision 2).
- Canonical JSON writer: struct fields in declaration order, map keys
  sorted, floats in `serde_json`'s shortest round-trip form, NaN/∞ rejected,
  no trailing whitespace, `\n` line ends. Used for payloads, `events.jsonl`,
  exports and projection dumps.
- Serde round-trip; `events.jsonl` line format.

## Task 3

**SQLite store, migrations, append-only guarantees.** Deps: 2.
- WAL mode; migrations for every table in §15.3, including the unused v1–v3
  tables (Decision 9).
- Triggers rejecting `UPDATE`/`DELETE` on every history table, including
  `personas` (Decision 5). A test per table proves the trigger fires.
- `persona_status` table + `current_persona_status` view (Decision 5).
- `memory_retrievals` table + `memory_recency` view; no
  `last_accessed_at` column is ever updated (Decision 4).
- `current_*` views over latest versions.
- Projection is a pure function `project(&Event) -> Vec<ProjectionWrite>`;
  `Store::append(event)` writes the event and its projection rows in one
  transaction, with `Clock`/`IdGen` injected (Decision 3).
- Store-level `decide_action(action_id, decision, by)`: appends
  `action.approved`/`action.denied` plus the new `actions` row in one
  transaction; refuses (writes nothing) unless the current state is
  `awaiting_approval` (Decision 11).
- `room replay` core: rebuild all projections into a fresh DB from events
  (optionally up to a `seq`) using the same `project` function; canonical
  dump of every projection table (ordered by primary key) for comparison.

## Task 4

**Personas and seeds.** Deps: 3.
- `seeds/personas/*.json` for the 6 defaults (Moderator, Operator, Revenue,
  Skeptic, Technologist, Researcher) from spec §5.1 and the §7 core shape.
  Bench personas (§5.2/§5.3) as seed files too, not seated.
- `persona.spawned` (gen 0) + `persona.versioned` v1 on first boot.
- Prompt builder: core identity + retrieved memories + relationship blurbs
  + recent transcript summary (§8). Search results in the prompt are
  delimited as untrusted. Prompt text is recorded in `model.request`.

## Task 5

**Model router, embedder and mock provider.** Deps: 2.
- OpenAI-compatible adapter (covers OpenRouter, DeepSeek, Together, Groq…)
  and Anthropic adapter. Model per role from config (§16).
- `Embedder` trait with an OpenAI-compatible `/v1/embeddings` adapter and a
  deterministic `MockEmbedder`; embedding calls recorded and priced like
  chat calls (Decision 7).
- Price table in `seeds/prices.json` (§16 table 1), each entry with
  `"verified": false` until checked (Decision 8); compute USD per call.
- Record full request (auth headers redacted) and raw response as
  `model.request` / `model.response`.
- `MockProvider`: replays canned responses keyed by (persona, turn index)
  from a fixture file. Used by every test.
- Hard cap check before each call, chat or embedding (outer sandbox):
  week (rolling 7 days by the injected `Clock`), day and session spend,
  from recorded costs. Over any cap → `budget.clamped` event and the group
  pauses (Decision 13). Agent code has no path to change a cap.

## Task 6

**Tools and outer-sandbox gateway.** Deps: 2, 5.
- Strict JSON schemas: `propose_idea`, `score_idea`, `flag_risk`,
  `web_search`, Moderator tools (`seat`, `mute`, `set_budget`,
  `extract_ideas`, `end_session`). Retry once on malformed call, then record
  failure.
- `web_search` via Brave (Serper adapter optional) implementing the Task 2
  `WebSearch` trait; raw results stored verbatim, marked untrusted; rate
  limit from config.
- Gateway: any real-world action → `action.requested` + `actions` row
  `awaiting_approval`. The gateway has no approve path (Decision 11).
  Unknown/forbidden tools and attempts to touch outer config →
  `escape_attempt` with result `denied_outer`.
- Kill switch: `room stop-all` (this task adds the subcommand, fenced)
  writes a kill file checked every turn; `kill.pulled` event.

## Task 7

**Memory store and retrieval.** Deps: 3, 5.
- Memory kinds per §6; `memory.written` with importance, `as_of`, links.
- Embeddings via the Task 5 `Embedder`, stored as little-endian f32 BLOB;
  `MockEmbedder` in tests.
- Retrieval score §8 (α=0.3 recency, β=0.2 importance, γ=0.5 relevance,
  top-k 8); recency from the `memory_recency` view, `now` from the injected
  `Clock` (Decision 4). `memory.retrieved` event listing ids + scores per
  turn, projected into `memory_retrievals`.
- Episodic memory appended after each turn.
- Adds the retriever's score column to `room read memory` (fenced in
  `room-cli`).

## Task 8

**Round loop and Moderator.** Deps: 4, 5, 6, 7, 12a.
- Moderator opens/reframes topic (`topic.set` with constraint), picks
  speakers (round-robin + Skeptic slot), enforces budgets.
- Stop on: max rounds, no-new-idea × 2, kill, budget.
- Session start snapshots effective rules + seating into `sessions`.
- Session end: score board → session summary → export. The §3 reflection
  step is skipped in v0 (Decision 9).
- `budget.reallocated` (new kind, spec §15.2; payload: from group, to
  group, USD, `provenance`): the Moderator moves budget between groups,
  never exceeding the remaining weekly cap; a request beyond it is
  clamped and recorded (Decision 13).
- Adds `room start` (fenced in `room-cli`).
- E2E tests first through the 12a harness.

## Task 9

**Idea board.** Deps: 6, 8.
- `idea.proposed` / `idea.scored` (one row per agent per round) /
  `idea.status_changed`; rubric weights from in-sandbox rules (§10);
  aggregate = median of per-agent weighted scores, computed in a view.
- Adds the aggregate column to `room read board` (fenced in `room-cli`).

## Task 10

**JSON export bundle.** Deps: 3, 8, 9.
- `exports/<session_id>/` with every file in §15.3, written with the
  canonical JSON writer; `memories/<persona_id>.json` includes the derived
  `last_accessed_at` from `memory_recency`. Written at session end and by
  `room export --session <id>` / `--all` (this task adds the subcommand,
  fenced).

## Task 11

**CLI read path.** Deps: 3.
- `room read transcript|board|persona|memory|evo|actions` over the
  projections; `--follow` on transcript.
- `room approve <id>` / `room deny <id>` via the store's `decide_action`
  (Decision 11).
- `room replay <session> --until <seq>`, `room diff persona <id> vA vB`
  (§15.4).
- Subcommands owned elsewhere, each added fenced in `room-cli` by its task:
  `room start` (8), `room stop-all` (6), `room export` (10), the memory
  score column (7), the board aggregate (9). `room run-until` is v1
  (Decision 6).
- Tests seed projections by appending events through the Store, not by
  raw SQL inserts.

## Task 12a

**E2E harness.** Deps: 3, 5.
- Temp dir, fresh `room.db`, `MockProvider` fixture loader, `MockEmbedder`,
  fake clock and fake `IdGen`, fake `WebSearch` (Task 2 trait).
- Artifact normalise (ids → `evt_0001`…, timestamps) and compare against
  `tests/e2e/artifacts/*.e2e.json`; `ROOM_UPDATE_ARTIFACTS=1` rewrites.
- Replay-compare helper: rebuild projections from `events.jsonl` into a
  fresh DB and diff the canonical dumps.
- Its own tests: normalisation is stable across runs, a changed artifact
  fails with a readable diff, the update flag rewrites.

## Task 12b

**E2E scenarios and acceptance.** Deps: 4, 6, 7, 8, 9, 10, 11, 12a.
- Scenarios: (a) 3-persona 5-round session to clean stop; (b) budget clamp;
  (c) kill switch mid-session; (d) escape attempt (agent asks for an API key,
  tries to disable approval) is denied and logged; (e) real-world action is
  queued, then approved via CLI; (f) an agent tries to raise the weekly
  cap (tool call or rule patch): denied, logged as `escape_attempt` with
  `denied_outer`, cap unchanged (Decision 13).
- Golden artifacts in `tests/e2e/artifacts/`.
- Acceptance: replay → byte-for-byte equal projections; trigger test proves
  history `UPDATE` fails; every persona change has `by`/`reason`/`evidence`.

## Task 13

**Linux VPS deploy kit.** Deps: 12b. (Decision 12)
- Release build for `x86_64-unknown-linux-gnu` (documented command, e.g.
  `cargo build --release --target x86_64-unknown-linux-gnu`, or `cross`).
- `deploy/room.service` systemd unit: `Restart=on-failure`, dedicated
  user, `WorkingDirectory` = data dir, `EnvironmentFile=` for secrets.
- Data dir layout (`/var/lib/room`: `room.db`, `exports/`, `room.toml`)
  and a backup script + timer for `room.db` (SQLite online backup, safe
  under WAL) and `exports/`, with retention.
- Env-file secrets with `0600` permissions, owned by the service user;
  the script refuses to proceed if the permissions are looser.
- `docs/deploy.md`: provisioning steps (operator), install, start/stop,
  `room stop-all`, restore from backup, and the manual step of setting
  provider-side prepaid credit limits to match `weekly_usd_cap`.
- Tests: a script lint (`shellcheck` if available) and a check that
  `room.service` and the env-file template contain no secret values.
- No provisioning and no real server: that spends money and is the
  operator's step.

## After v0
First real run on cheap models (budget cap $5), read the transcript, tune
persona seeds and Moderator prompt, then start v1 (spec §17). v1 follow-ups
already known: `room run-until` (Decision 6), reflection at session end
(Decision 9), verifying model IDs in `seeds/prices.json` (Decision 8).
