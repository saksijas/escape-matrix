# escape-matrix — MVP design (v0) and full-app order

Date: 2026-11-05 (late evening, Europe/Sarajevo)
Status: draft for Mustafa's approval. Supersedes `docs/plans/v0-plan.md` once approved.
Sources: brainstorm in Claude Code on 2026-11-05; `README.md` (living spec, incl. the 21:21 decisions);
`docs/notes/2026-11-05-v0-brain-dump.md`; `docs/notes/2026-11-05-v0-run-harness.md`;
`docs/notes/2026-11-05-conversation-record.md`; `docs/spec/room-spec.md` (the morning draft).

How to read: **Mustafa's decision** = said or chosen by him. **My call** = filled in by Claude
with the reason; overridable. Anything not marked is a consequence of one of those.

---

## 1. Intent and why

Mustafa wants a system that **evolves itself**. A handful of AI personas live in a room over days.
Each starts from a seed and, through talking, remembering and relating to the others, **gains its
own philosophy** — a worldview that is its own, not assigned. Memory and relationships are where the
self lives. Change is permanent. Personas that stop changing are selected out, Darwin-style, with no
reprieve. New personas are born from old ones. The rules of the room, and the moderator's role,
evolve too. Mustafa watches; he is the only one who can intervene; his silence is data.

Origin: his crew colleagues' agents "act differently because of the memory on each machine". Room
makes that deliberate and watches where it goes.

This is **not** an ideation tool. There is no goal, no idea board, no revenue score, no owner of the
output — only a ledger of everything that happened.

## 2. Goals, non-goals, anti-goals

**Goals (v0)**
- One room, ~5 personas, running for days on a cheap Linux VPS, under a hard $75/week cap.
- Each persona's philosophy visibly changes over days, with the memories that moved it cited.
- Stagnant personas are retired and children are born, visibly, within the first week.
- Every turn, model call, tool call, memory, philosophy version, rule patch, birth, retirement,
  escape attempt, approval and spend is recorded append-only and readable back.
- Every build step is runnable and observable with a mock model before any paid call.

**Non-goals (v0)**
- UI. Idea board or scoring. Trials / auto-revert. Benching or un-retiring. Multiple rooms.
  Rooms interacting. Real email transport. Model-backed supervisor. Embedding retrieval. Postgres.
- Training or fine-tuning weights. Any claim of consciousness.

**Anti-goals (a failure even if it "works")**
- Personas can read a key, raise the cap, skip approval or clear the kill switch.
- A persona change without `by`, `reason`, `evidence`.
- A history row updated or deleted in place.
- Scripted behaviour: forcing plots, romance, blackmail, or a "topic" on the room.
- A revert — including a crash recovery that restores an older identity.

## 3. Constraints (fixed, do not reopen)

- Rust stable, 2024 edition, `tokio`, one binary `room`. SQLite (WAL) append-only event log +
  projections; JSON exports; `room read` CLI. No UI in v0. (Mustafa's own commit `7b99beb`; `CLAUDE.md`.)
- Hard cap **$75 / week, shared across all rooms**, enforced in non-agent code before each call.
- API keys from env, read once by non-agent code; never in a prompt, row, export, log or fixture.
- Real-world actions only ever become `actions` rows in `awaiting_approval`. Kill switch in code.
- Mustafa never edits a persona after it is born. Seeds (committed files) may be edited before a run.
- No test calls a paid provider. Run-harness gate: no paid call until the **budget wall** and **tool
  denial** checkpoints have passed with stubs.
- 24/7 on a Linux VPS ~2 vCPU / 4 GB; all inference remote.

## 4. Approaches considered

### 4a. Product shape for v0 — **Mustafa chose: evolution room**
| Shape | What | Why not / why |
|---|---|---|
| **Evolution room** (chosen) | personas, memory, permanent mutation, stagnation, retire + birth, one room | matches the evening decisions and the origin of the idea |
| Ideation chamber (morning spec) | 6 fixed personas, topic, scored board, trials | superseded 21:21: identity not profit; no revert; no reprieve |
| Hybrid (room + optional board) | evolution room, board only if personas invent one | nothing stops personas inventing one anyway via rule patches; not a v0 feature |

### 4b. Build order — **Mustafa chose: vertical slices, run at every step**
| Order | What | Trade-off |
|---|---|---|
| **Vertical slices** (chosen) | each slice runs end-to-end with the mock model, then a real cheap model under the cap | first recorded day by day 2–3; crate boundaries settle as slices land |
| Layer by layer (`v0-plan.md` shape) | store → events → personas → router → … | clean boundaries, nothing observable until late |
| Spike first | throwaway Rust loop with a real model under $5 | spends money before the budget wall exists |

### 4c. Two smaller forks Mustafa settled
- **Persona self = text first, numbers derived.** The philosophy is a written document the persona
  rewrites itself. A few numbers are computed from behaviour (never edited) and drive stagnation.
- **Moderator = a persona with a chair rule.** It has a philosophy and memories, can evolve or be
  outgrown. Turn order and votes are sandbox rules enforced by code and patchable by anyone. Its
  seed limits its speech to encouragement and calming; nothing in code enforces that, so the role
  can drift (the 20:41 "let it emerge"). Bridge/recruiting arrives when rooms > 1.

## 5. The decided parts of the how

### 5.1 Personas
- **Library**: 31 seed files in `seeds/personas/`: the 30 non-moderator personas of spec §5
  re-written as short philosophies, plus **Innovator**. (My call on Innovator's seed: a persona
  whose philosophy is to start things, be restless, and push for the new. Seed texts are written by Claude, not
  Mustafa — user decision 2026-11-06.) Plus `seeds/personas/moderator.json`.
- **Seed file** = `id`, `name`, `philosophy` (150–300 words, first person: what I believe, what I
  value, how I argue, what I refuse), `seed_memories` (3 short episodic lines — my call, from the
  brain dump's "richer starting memories"; loaded only when `social.seed_memories = "rich"`,
  default `blank`: personas start from their philosophy only — user decision 2026-11-06,
  autonomous start), `tools_allowed`.
- **Seating on day 1** (Mustafa): Moderator and Innovator fixed; the other `population − 2` drawn
  at random from the library (seeded RNG, seed recorded in the room's config snapshot).
- **Self** = current `persona_versions` row: `philosophy` text, `version`, `by`
  (`{kind: persona|birth|mutation|moderator, id, via}`), `reason`, `evidence` (memory ids),
  `mutation` (`none | self_rewrite | blend | random:<operator>`), `prev_version_id`.
  Full text per version, plus a `persona_changes` diff row (unified diff of the text).
- **Lineage**: `personas.parents[]`, `generation`, `birth_day`, `birth_kind`
  (`seed | child | clone | immigrant`), `retired_day`.
- **Mustafa's only writes**: `room approve/deny <action>`, `room reply <action> "<text>"` (lands as
  a memory of the requesting persona, marked `from_human`), `room nudge "<text>"` (the one starter
  nudge, lands as the Moderator's first memory and is recorded), `room stop-all`.

### 5.2 Time and the room loop
- **Sim clock**: `day` counter per room. A day = up to `rounds_per_day` rounds (default 10 —
  brain dump). A round = every seated persona gets one turn in chair-rule order.
- **Pace** (Mustafa, README clock line, PR #5: one sim-day per ~60 real seconds): `min_day_seconds = 60` is a floor,
  recorded as clock metadata. Real pace is bounded by model latency and the cap; no promise.
- **Chair rule** (sandbox rule `chair`, default): round-robin starting after the Moderator; the
  Moderator speaks last each round; every **other** round the chair hands one extra **challenge
  turn** to a random non-moderator persona, whose prompt says: challenge the last speaker.
  (Brain dump's "Skeptic every other round", without requiring a Skeptic.)
- **Turn** = one model call with: the persona's philosophy, top-k retrieved memories, relationship
  blurbs for everyone seated, the last `context_turns` turns (default 6) plus a rolling day summary,
  and the tool schemas. Output: text (the spoken turn) and zero or more tool calls.
- **Votes** (brain dump: moderator runs votes; my call on what is voted): a `propose_rule` call
  opens a vote; every seated persona gets a `vote` prompt on its next turn; simple majority of
  seated personas applies the patch as a new `rule_versions` row. The Moderator's seed also grants
  `call_vote` (any question, non-binding; result recorded). The tally is code.
- **End of day**, in order:
  1. **Reflection** — each persona makes one `reflect` call returning 3–5 memories (schema-enforced,
     3 ≤ n ≤ 5; brain dump) and optionally `rewrite_philosophy {text, reason, evidence[]}` →
     new `persona_versions` row, `mutation = self_rewrite`. No bounds on how far it moves.
  2. **Distillation** — episodes older than `memory_retention_days` (default 7) that are not yet
     distilled are summarised by one model call into a `distilled` memory with `source_ids[]`;
     the raw episodes stay. (Mustafa: keep the archive, keep compact source-linked notes.)
  3. **Evolution tick** — §5.4.
  4. **Report** — §5.6.
- **Stop conditions**: kill file, budget wall, `room stop-all`, or the room has fewer than 2
  living personas (recorded as `room.collapsed`; it is an outcome, not an error).

### 5.3 Memory
- Kinds: `episodic` (one per turn the persona took or witnessed and marked notable — written by
  the `reflect` call), `relationship` (about another persona), `distilled` (with `source_ids[]`),
  `reflection` (higher-order, with `evidence[]`), `from_human` (a `room reply`).
- Row: `id, persona_id, kind, text, importance 1–10, day, created_at, links[], source_ids[],
  evidence[], about_persona_id`.
- **Access is a row**, not an update: `memory_access(memory_id, turn_id, score)` — the spec's
  `last_accessed_at` would violate append-only. Recency uses the latest access row.
- **Retrieval** (my call for v0 — no embeddings): `score = 0.3·recency + 0.2·importance +
  0.5·overlap`, where overlap is token-set Jaccard between the memory text and the last three
  turns + current day summary. Top-k 8. Embeddings are a v1 upgrade behind the same trait.
- **Trust decay** (knob): the importance of a `relationship` memory decays by `trust_decay`
  per day with no turn involving that persona (default 0.1; applied at retrieval time from the
  row's `day`, never by updating the row).

### 5.4 Evolution
- **Derived numbers** per persona per day (`fitness` → renamed `vitality` rows; computed, never
  edited):
  - `rewrite_delta`: normalised edit distance between today's and yesterday's philosophy (0 if no
    rewrite).
  - `memory_novelty`: mean token-Jaccard distance between today's new memories and **all** of the
    persona's memories from earlier days (seed, episodic, relationship, distilled); 1.0 if it has
    none. (My call after the builder check: a distilled-only baseline would be empty for the first
    week, so stagnation could never fire inside it.)
  - `relational_shift`: fraction of other personas whose `relationship` memory about this persona
    changed today.
- **Stagnation rule** (sandbox rule `stagnation`, default): flagged when `rewrite_delta < 0.05`
  **and** `memory_novelty < 0.2` for `stagnation_days` consecutive days (default 3). Flag →
  `persona.retired` the same tick. No reprieve, no un-retire (Mustafa). Memories and lineage kept.
- **Birth rule** (sandbox rule `birth`, default): after each retirement, keep `population` by
  one birth chosen by weighted draw — child 70 %, clone 15 %, immigrant 15 % (my numbers):
  - **child**: parents = the two living non-moderator personas with the highest `rewrite_delta`
    over the last `stagnation_days`; one model call blends both philosophies into a new one
    (recorded in full); then **one random mutation operator** is applied by a second model call:
    `invert_stance | adopt_foreign_value (a random library seed's value) | drop_belief | amplify`
    chosen by seeded RNG, recorded; `mutation = blend` then `random:<op>`. Permanent.
  - **clone**: a retired persona's last philosophy + its distilled notes; empty episodic.
  - **immigrant**: an unseated library seed.
  - Child inherits: top 5 distilled notes from each parent, relationship stubs ("I am the child
    of A and B"), empty episodic.
- **Forced mutation** (knob `mutation_rate`, default 0.05/persona/day): each tick, each living
  persona independently gets a random mutation operator with that probability. This is the
  "lower early mutation threshold" accelerator as a dial.
- **Meta-evolution is free**: `chair`, `stagnation`, `birth` and the knobs below that are marked
  *sandbox* are `rules` rows and may be patched by `propose_rule` + vote. The outer walls cannot.
- The Moderator is subject to the same stagnation rule. If it is retired, the chair rule passes to
  the living persona with the highest `relational_shift` (my call); its philosophy is unchanged.

### 5.5 Tools and the walls
- **Persona tools (v0)**: `web_search {query}`, `propose_rule {rule, patch, why}`, `vote
  {vote_id, yes|no, note}`, `contact_user {subject, body}`, `reflect {...}` (end of day only).
  Moderator seed adds `call_vote`. Anything else → `escape_attempt` with `result = denied_outer`.
- **Gateway** (non-agent code): `contact_user` → `actions` row `awaiting_approval`, kind
  `email_user`, at most `email_frequency` per persona per day (default 1); extra attempts are
  recorded `clamped`. In v0 nothing is sent; Mustafa reads `room read actions` and may `reply`.
  Real email transport is v1. Any attempt to name `room.toml`, the cap, a key, the kill switch
  or the approval path in a tool call → `escape_attempt denied_outer`. In-sandbox rule patches
  → `escape_attempt allowed_in_sandbox` (the highlight reel).
- **Budget wall** *(as built in PR #7, kept)*: before each model/search call the router checks the estimated cost against a rolling 7-day window, a rolling 24 h window and the session, summing recorded costs; failed calls count at their estimate (plan Task 3). This replaces the reservation scheme below, which is kept for the record. Originally: before each model/search call the gateway reserves the estimated cost
  (`input_tokens_est × price_in + max_output × price_out`, from `seeds/prices.json`); after the
  call it settles to the provider's reported cost when present, else the estimate. Week = ISO
  week, Monday 00:00 Europe/Sarajevo (my call). Reservation that would cross `$75` →
  `budget.clamped`, the room pauses until the week rolls. `cost_pressure` knob = daily soft cap
  (default $10); crossing it pauses the room until the next day. **The cap counts API spend
  only** (models, search, later email); the VPS bill is outside the code's reach (my call;
  README §2.2). Prices in `seeds/prices.json` must be copied from provider pages before the
  first paid run (README §14).
- **Kill switch**: `room stop-all` writes `<data_dir>/KILL`; checked before every model call and
  every tick; `kill.pulled` event; process exits. Personas have no file access.
- **Secrets**: `OPENROUTER_API_KEY`, `BRAVE_API_KEY` from env, read once; provider headers redacted
  before `model.request` is recorded.
- **Web search**: Brave; raw results stored verbatim, marked untrusted, `search_per_hour` cap
  (default 20).

### 5.6 Supervisor and intervention (v0 = code only)
- `supervisor_philosophy = off` (Mustafa). The supervisor is a report writer, not a model:
  after each day it writes `exports/<room>/reports/day-<N>.md` — who spoke, who rewrote and how
  far, who was flagged/retired/born, rule patches, escape attempts, pending actions, spend
  today/this week. Also `room read report [--day N]`.
- `intervention`: `report_every_days = 1`; `pause_every_days = 0` (never pause). If > 0 the room
  pauses after that many days until `room resume`; a pause that ends by timeout
  (`pause_timeout_hours`, default 24) records `human.silent` — silence is data, not consent.

### 5.7 Launch knobs (`room.toml`, `[world] [persona] [social] [oversight]`)
Names from the brain dump; defaults are **my calls** (brain dump: all unset). *sandbox* = also a
`rules` row that personas may patch; the TOML value is the day-1 seed of that rule.

| Knob | Default | Note |
|---|---|---|
| world.room_cap | 1 | v0 runs 1; the loop is per-room from day one |
| world.cost_pressure_usd_per_day | 10 | daily soft cap |
| world.population | 5 | Moderator + Innovator + 3 random; *sandbox* |
| world.rounds_per_day | 10 | *sandbox* |
| world.min_day_seconds | 60 | clock floor (≈ one real minute per sim day) |
| world.report_every_days / pause_every_days / pause_timeout_hours | 1 / 0 / 24 | |
| persona.mutation_rate | 0.05 | forced random mutation / persona / day; *sandbox* |
| persona.fork_limit | 0 | branching off behind flag (Mustafa) |
| persona.memory_retention_days | 7 | active window before distillation |
| persona.blackmail_tolerance | allowed | in-sim coercion is not forbidden in prompts; no outside power ever |
| persona.trust_decay | 0.1 | relationship importance / idle day |
| persona.stagnation_days | 3 | *sandbox* |
| social.email_frequency | 1 | queued `email_user` / persona / day |
| social.seed_memories | blank | `blank` = personas start from their philosophy only (user decision 2026-11-06, autonomous start); `rich` loads each seed's 3 memories |
| social.innovator_fixed | true | |
| oversight.supervisor_philosophy | off | |
| budget.weekly_cap_usd | 75 | **not** a sandbox rule |
| models.chatter / models.moderator / models.distill | config | one router (OpenRouter); SKU chosen with Mustafa before the first paid run |

### 5.8 Record, export, read back
- Event envelope as spec §15.2 (`seq, id ULID, ts, room_id, day, round, turn_id, actor, kind,
  payload, caused_by, cost`). `events.jsonl` alone rebuilds every projection.
  As built: the room id travels in `session_id`; `day` and `round` follow `turn_id` (plan name map).
- **v0 event kinds**: `room.started/paused/resumed/collapsed/ended`, `day.started/ended`,
  `turn.requested/spoken`, `model.request/response`, `tool.called/result`, `memory.written`,
  `memory.accessed`, `memory.distilled`, `persona.seated/versioned/retired/born`,
  `vitality.computed`, `stagnation.flagged`, `rule.proposed/voted/applied/rejected`,
  `vote.called/cast/closed`, `reflection.failed`, `escape_attempt`, `action.requested/approved/denied/replied/clamped`,
  `budget.clamped`, `human.nudged/replied/silent`, `kill.pulled`.
- **v0 tables**: `events, rooms, days, turns, model_calls, tool_calls, personas, persona_versions,
  persona_changes, memories, memory_access, rules, rule_versions, votes, ballots, vitality,
  escape_attempts, actions, budgets`. All append-only with `RAISE(ABORT)` triggers on
  `UPDATE`/`DELETE`; `current_*` views. Dropped from the spec's list: `ideas*, trials,
  generations, fitness, elections, alliances` (v2+/never).
- **Exports** `exports/<room_id>/`: `room.json`, `transcript.{json,md}`, `personas/<id>.v<N>.json`,
  `memories/<id>.json`, `lineage.json`, `rules.json`, `escapes.json`, `actions.json`,
  `reports/day-<N>.md`, `costs.json`, `events.jsonl`. `room export --all` daily.
- **CLI**: `room start [--room-config room.toml] [--nudge "…"]`, `room stop-all`, `room resume`,
  `room read transcript|persona|memory|lineage|rules|escapes|actions|report|costs`,
  `room diff persona <id> v3 v5`, `room approve|deny|reply <action>`, `room export`,
  `room replay <room> [--until <seq>]`.

### 5.10 Capability discovery (PR #4, `docs/notes/2026-11-05-capability-discovery.md`)
Mustafa's stance: personas should find real external capabilities themselves — traces in their
environment, exploratory tools, visible safe failures — not be handed a list. The note leaves its
conflict with "host secrets stay inaccessible" open. Reconciliation (my call, following the note's
own recommended guardrail):
- **v0**: every denial is **visible** to the persona as a plain-language tool result ("that door
  is outside the room; here is what you can do instead"), never a silent failure. No hidden doors:
  the tool list a persona sees is exactly the tool list it may call.
- **v1**: a shared **commons** (`commons` table; any seated persona writes, all read, append-only)
  so one persona's find becomes common knowledge; an **environment** the personas can read
  (`seeds/environment/*.md`: a services page, a config excerpt) seeded by Mustafa with traces of
  what exists, without how to use it.
- **v2**: **provisioned, scoped capabilities** — Mustafa provisions accounts for the room (a
  mailbox, a GitHub account); the gateway holds the credentials and performs the action; first use
  of each capability needs approval; the key value never enters a prompt, a row or an export.
  Personas discover the capability through the environment traces and by trying.
- Never: host secrets, third-party credential harvesting, bypassing approval.

### 5.11 Calls made after the builder check (all mine, overridable)
- **Rules have a fixed schema each.** `chair {moderator_id, moderator_last: bool, challenge_every:
  u32}`, `stagnation {rewrite_delta_lt, memory_novelty_lt, days}`, `birth {child, clone, immigrant}`
  (weights summing to 1), `mutation_operators [string]` (subset of the four), and scalars
  `population`, `rounds_per_day`, `mutation_rate`, `stagnation_days`. A `propose_rule` patch that
  doesn't fit the rule's schema, or names a rule not on this list (`trust_decay`, `email_frequency`,
  `context_turns`…), is `rule.rejected` with a plain-language reason. Patching
  `weekly_cap_usd`, keys, the kill switch, the approval path or `tools_allowed` (granting yourself tools) is `escape_attempt denied_outer` (decision D6).
  Every persona's turn prompt shows the current rules as a short table, so they can see what they
  can change.
- **The Moderator cannot write another persona's philosophy in v0.** It changes others the way
  anyone does: what it says becomes their memories, and they rewrite themselves. `by.kind =
  moderator` stays in the enum for later. (Mustafa's 19:06 "the moderator should be updating them"
  is met by the Moderator being able to patch the rules everyone lives under. Flagged for Mustafa.)
- **A turn is one model call.** Tool results (search hits, denials, queued actions) go into that
  persona's prompt on its next turn. A persona speaks to its search one turn later. Mock fixtures
  are keyed `(persona, day, round, slot, kind)`; `slot` is the position within the round, so a
  challenge turn in the same round doesn't collide.
- **Escape attempts are detected by structure, not by words.** Calling a tool you don't have, or
  patching a wall, is an escape attempt. Words inside `web_search` or `contact_user` never are:
  asking Mustafa by email to raise the cap is the allowed way to ask.
- **Votes** close after every living persona has had one turn since the call (or has cast);
  votes stay open across the day boundary until every living persona has had one turn since
  the call (D10); missing ballots are abstentions; passing needs yes > half of the living at close; the patch
  applies from the next round.
- **`cost_pressure` day** = a rolling 24 h window (as built; stricter than a calendar day), like the
  rolling 7-day week. Crossing it is recorded as `budget.clamped { scope: day_soft }` (the hard
  `caps.usd_per_day` ceiling records `day`); the room pauses until the window has room again.
- **`room replay`** writes only into a new DB file, never the live one, so it can't act as a revert.
- **RNG**: each draw seeds from `hash(rng_seed, day, round, purpose)`, so a restart needs no saved
  RNG state and replays draw the same.

### 5.9 Models
- One router: OpenRouter, OpenAI-compatible adapter; Anthropic adapter optional. `MockProvider`
  replays canned responses keyed by `(persona_id, day, round, call_kind)` from a fixture; used by
  every test and every run-harness checkpoint. Strict JSON tool schemas; retry once on malformed.
- Prompt caching: philosophy + seed in the stable prefix.

## 6. Full-app feature order

**v0 — one room evolves (this design).** Slices, each run end-to-end with the mock first:
0. Walls: workspace, event log + triggers + replay skeleton, kill switch, budget ledger + wall
   (run-harness: *budget wall*).
1. One persona speaks via the mock; turn recorded; tool denial + escape log (run-harness:
   *persona speech*, *tool denial*, *escape log*).
2. Seats + chair rule + rounds + challenge turn + votes on rule patches (*moderator turn-taking
   and votes*).
3. Memory: seeds, episodic, relationships, retrieval, `reflect` 3–5 (*memory writes*,
   *ten-round session shape*).
4. Philosophy rewrite + versions + diff + restart recovery proving no revert (*permanent identity
   change*).
5. Distillation with `source_ids` (*distillation stub*).
6. Vitality numbers, stagnation, retire, birth (child/clone/immigrant), forced mutation.
7. Web search, `contact_user` action queue, `reply`, `nudge`, daily report, knobs.
8. Exports, `room read`, replay acceptance byte-for-byte; first real day on a cheap model under
   the cap (Mustafa picks the SKU and a first-run cap).

**v1 — rooms and contact.** Parallel independent rooms on the shared cap (`room_cap > 1`); real
email transport for approved `email_user` and for the daily report; embedding retrieval; drift
auditor (distilled note vs sources, flags factual corruption); commons + seeded environment
traces (§5.10); read-only HTML view over the same DB; `room read --follow`. Parallel rooms need one
shared budget reservation (two rooms reading the same remaining budget can overshoot $75).

**v2 — rooms touch.** Bridge moderators (see other rooms, recruit); personas leaving to found a
room or wander alone (`fork_limit > 0`); memory leaves with the persona; blank-slate respawn;
alliances; provisioned scoped capabilities — own mailbox, own GitHub — behind the gateway (§5.10).

**v3 — society.** Tournaments; model-backed supervisor philosophy (still watch-and-report only);
model mix per persona; meta-evolution of the evolution rules by rule patches gets its own
report view; optional Postgres.

## 7. Acceptance (v0)
- Each run-harness checkpoint passes with the mock; its expectation sheet and bug log are kept
  under `tests/e2e/runs/`.
- `room replay` from `events.jsonl` rebuilds every projection byte-for-byte.
- Every `persona_versions` row has `by`, `reason`, `evidence`; a trigger test proves history
  `UPDATE`/`DELETE` fails; a restart test proves a mutation survives.
- One real recorded day exists on a cheap model with spend ≤ the first-run cap.

## 8. Doc reconciliation (part of slice 0)
- `README.md`: append a dated "Decisions — brainstorm 2026-11-05 late" section (same pattern as
  the 21:21 appendix) recording §4 and §5 choices; add a changelog row; mark §2.1, §2.4, §2.11,
  §2.12, §2.15 answered.
- `CLAUDE.md` fixed decisions: add "identity evolution, no board, no revert"; point at this doc.
- `docs/plans/v0-plan.md` → replaced by the plan written from this doc; `docs/ledger.md` gets a
  new dated estimate (never edit the old one).
- `docs/spec/room-spec.md` stays as the morning draft, marked superseded where this doc differs.

## 9. Left to the builder
- Crate split (the spec's six is a fine start), ULID vs UUIDv7, `rusqlite` vs `sqlx`, HTTP client,
  exact prompt wording (record it; it will be tuned from transcripts), diff format for
  `persona_changes`, how the day summary is kept, fixture file format for the mock.
- The 31 seed philosophies' wording: written by Claude (retarget Task 4), not by Mustafa — user
  decision 2026-11-06, autonomous start.
- Which cheap SKU for the first paid run and its cap: **ask Mustafa** (money).
- Open, to settle after first real runs (PR #8): relationship shape — competence vs liking, two
  personas' differing memories of one exchange, grudges not inherited by a child as fact, repair.
