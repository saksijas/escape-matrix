# Handover — 2026-11-06

> **Fix before the first paid run (Task 13):** `crates/room-llm/src/router.rs` `backoff_ms` waits exactly the provider's `Retry-After` with no floor — `Retry-After: 0/1` allows hundreds of attempts per 10-minute window, each counted at its estimate, which can clamp a $5 day for up to 24 h. Make the wait `max(Retry-After, exponential backoff)` and add a `Retry-After: 0` test (decision D42). Also yours to decide: count 429/5xx attempts at $0 instead of their estimate. Minor: `crates/room-e2e/tests/permanent_identity.rs` header comment still says a refused rewrite discards the reflection (it now keeps the memories), and the empty-evidence refusal lost its E2E case.


## State

- **v0 is built and reviewed.** v0 Tasks 1–12 and 14 are done on PR #7
  (`sb/t_eb8bf396f716`, worked on locally as branch `pr6-retarget`),
  including the final whole-branch review and its fix wave (decisions
  D38–D40). 240+ tests pass, 0 ignored (`cargo test --workspace`); fmt and
  clippy (`-D warnings`) are clean. Nothing has called a paid API.
- **Task 13 (the first paid day) waits on Mustafa.** It is the only v0
  task left, and only he can do it (keys, money, model choice). His
  checklist is below.
- **Source of truth:** the design
  `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`; the real
  interfaces are in `docs/plans/v0-as-built.md` (read its "Final review fix
  wave" section last). Every decision made without Mustafa during the
  overnight build is in `docs/decisions/2026-11-06-overnight-build.md`
  (D1–D41): read it before changing anything it covers.
- **v1** (parallel rooms, contact with the outside): the design
  `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md` and the
  plan `docs/plans/v1-plan.md` exist and **wait for Mustafa's approval**.
  Do not start v1 before he approves it and the first paid day is read.

## Mustafa's checklist for the first paid day (Task 13)

Full steps: `docs/deploy.md` §1–§5.

1. **Server:** `apt install sqlite3 ca-certificates` (the HTTPS client
   verifies providers against the system certificate store).
2. **Keys:** `OPENROUTER_API_KEY` and `BRAVE_API_KEY` (plus any other
   provider you route to) in `/etc/room/room.env` only, mode 0600, owner
   `room`. Never in git, a ticket or a chat.
3. **Models:** choose the chatter (`models.persona`) and moderator
   (`models.moderator`) models in `room.toml`; every model ID in the
   example is marked `# unverified`.
4. **First-run caps (ruling D38):** `weekly_usd_cap = 5.0`,
   `usd_per_day = 5.0`, `[world] cost_pressure_usd_per_day = 2.0`, and
   **no** `usd_per_session` / `max_tokens_per_session` (they are lifetime
   caps on the room; leave them unset). Set provider-side prepaid credit
   to match, auto-reload off.
5. **Prices:** verify every row of `seeds/prices.json` you use against the
   provider's own pricing page and set `verified: true`; copy the real
   Brave search price over the deliberately high placeholder (D17).
6. **HTTPS:** after the first real call, check every recorded
   `model.request` URL is `https://` and the provider you chose
   (`docs/deploy.md` §4 step 6).

## What to watch after the first paid day

- **`vitality.computed` novelty values vs the 0.2 stagnation threshold.**
  The threshold (`rules.stagnation.memory_novelty_lt = 0.2`) was set
  without real model output; the final review flagged it as a plan defect
  that likely needs recalibrating once real embeddings and memories exist.
  If every persona sits far above or below 0.2, nobody (or everybody)
  stagnates; propose a new value to Mustafa with the observed spread.
- **`reflection.failed` counts** per persona per day (a model that cannot
  follow the reflect schema starves its own memory and identity).
- **Spend per sim day** (`room read costs`, the daily report's Spend
  section) against the caps above; and `budget.clamped` / `room.paused`
  rows.
- Retries (D39): repeated `model.response` rows with HTTP 429/5xx for the
  same turn show provider trouble; each failed attempt is billed at its
  estimate.

## Known v0 limitations (accepted, not bugs to fix now)

- Envelope-day duplication in `PersonaRetired` / `MemoryWritten` (the day
  is in the payload and the envelope).
- No ordering trigger on `days` (only the engine keeps day numbers
  monotonic).
- A retry after a kill or clamp mid-turn drops the first response's tool
  calls from the escape log.
- The `_key` wall rule is conservative (any rule name ending in `_key` is
  refused).
- Open votes stay open when a run ends.
- `pace()` is not kill-aware: `room stop-all` can take up to ~3 minutes to
  stop a running day (the router's retry waits are kill-aware).
- Up to 2 repeated paid calls after a crash in the middle of a structured
  call (reflect, distill, blend, mutate).
- Approve/deny events carry no envelope day.
- A kill in the middle of a search leaves an unpaired `tool.called`.
- Releasing stop-all is not undone if the resume that follows fails.
- The exports tarball in backups is not point-in-time with the db copy.
- SIGTERM in the middle of a model call leaves a billed call unrecorded.
- Prompt caching (design §5.9) is not implemented.
- `email_frequency` counts per sim day (v1 D35 fixes the unit).
- N+1 retrieval queries (one per memory) per turn.

## Plugins and skills

`.claude/settings.json` registers three marketplaces (superpowers,
anthropic-agent-skills, claude-plugins-official) and enables their
plugins. Project skills: `delivery-ledger` (estimates, progress, actuals)
and `room-event-log` (the record-everything checklist), mirrored in
`.agents/skills/` for non-Claude agents. If `/plugin` says a plugin is not
found, look it up in its Discover tab and fix the name.

## Next agent: start here

1. Read `CLAUDE.md`, `AGENTS.md`, the design, `docs/plans/v0-as-built.md`
   and `docs/decisions/2026-11-06-overnight-build.md`.
2. Do not call a paid API. Task 13 is Mustafa's; help him with the
   checklist above if asked.
3. After the first paid day, read its report and the numbers under "What
   to watch", and bring Mustafa a recommendation (stagnation threshold,
   caps) before any v1 work.
