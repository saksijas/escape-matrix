# Handover — 2026-11-06 (after v1)

## State

- **v0 and v1 are built.** v0 (PR #7) and v1 Tasks 1–10 (branch
  `v1-build`) are done; every v1 task was reviewed. fmt and clippy
  (`-D warnings`) are clean and `cargo test --workspace` is green. Nothing
  has ever called a paid API.
- **What v1 adds** (design `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md`;
  real interfaces in the v1 sections at the end of
  `docs/plans/v0-as-built.md`):
  - up to `world.room_cap` rooms (default 3) in one `room.db` and one
    `room run` process, each with its own cast and lineage, never reading
    each other's rows;
  - one budget gate for all rooms: every call reserves its estimate, then
    settles; the week ($75) and the day ($12) are shared, each room has a
    hard ($5) and a soft ($3.50) day cap; a full window is waited out, a
    call that can never fit parks only its room;
  - the room commons (`note_commons`), meaning-based retrieval with
    embeddings (word overlap as the fallback), relationship `respect` and
    `warmth`;
  - a weekly drift auditor that quarantines corrupted distilled notes
    (never edits them);
  - real email: the service mails each `email_user` action the operator
    approved, at most once, to `[contact] to` over `[smtp]`;
  - `room serve`, a read-only web view on 127.0.0.1 (SSH tunnel only), and
    `room read transcript --follow`;
  - `room upgrade --from <v0.db> --to <new.db>` for a v0 database.
- **Acceptance:** `crates/room-e2e/tests/acceptance_v1.rs`: three rooms ×
  seven sim days on the mock with every v1 feature live, replay byte-equal
  per room and for the whole DB, spend never over any cap at any point of
  the log, no row ever updated, no secret in any export, report or web
  page.
- **Final review fix wave** (after the whole-branch review): a provider
  outage now fails the room even beside a binding soft cap (C1; the retry
  window is the room's failure streak, from the log), retry waits observe
  the R12 halt (M4), SMTP errors are scrubbed of base64 credentials and
  the recipient (I1), and room-less events (`store.upgraded`, digests) are
  exported to `exports/_shared/events.jsonl` and replayed (M1). Report:
  `.superpowers/sdd/v1-plan/final-fix-report.md`.
- **Ledger:** v1 actuals in `docs/ledger.md` are added by the controller
  after the final review.
- **Source of truth:** the v0 design
  `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`, the v1
  design above, `docs/plans/v0-as-built.md`, and the decision log
  `docs/decisions/2026-11-06-overnight-build.md`.

## What to do first: the first paid run (Mustafa's; Task 13)

Full steps: `docs/deploy.md` §1–§5. No agent calls a paid API.

1. **Pick and verify the model IDs.** Every model in `room.toml.example`
   is marked `# unverified`. Choose `models.persona` and `models.moderator`
   (the auditor runs on the moderator's model) and check each ID against
   the provider's own model list.
2. **Copy the real prices into `seeds/prices.json`** from the providers'
   own pricing pages, and set `verified: true` only after checking. That
   includes the **embeddings** row (`openai` / `text-embedding-3-small`,
   or whatever `[embeddings]` names) and the **Brave** search price (D17
   left a deliberately high placeholder, $0.009 a call).
3. **First-run caps (ruling R9):** one cheap room.

   ```toml
   [caps]
   weekly_usd_cap = 5.0
   usd_per_day = 5.0
   usd_per_room_day = 5.0
   [world]
   room_cap = 1
   cost_pressure_usd_per_day = 2.0
   ```

   Several rooms on a first run need soft ≤ day ÷ `room_cap`. Set the
   providers' prepaid credit to match, auto-reload off.
4. **Keys:** on the VPS in `/etc/room/room.env` only (mode 0600, owner
   `room`); on a laptop in `room.env` at the repo root (git-ignored).
   Never in git, a ticket or a chat. `OPENAI_API_KEY` turns embeddings on;
   without it retrieval stays word overlap.
5. **Email (optional):** `[contact] to` set on the server only, and the
   `ROOM_SMTP_*` lines in `/etc/room/room.env` (`docs/deploy.md` *Email*).
   No real address is committed anywhere; templates use
   `you@example.invalid`.
6. **HTTPS:** after the first real call, check every recorded
   `model.request` URL is `https://` and the provider you chose
   (`docs/deploy.md` §4 step 6).

## What to watch after the first paid days

- **Stagnation novelty vs the 0.2 threshold** (`vitality.computed`;
  `rules.stagnation.memory_novelty_lt = 0.2`). It was set without real
  model output or real embeddings. If every persona sits far above or
  below it, nobody (or everybody) stagnates: bring Mustafa the observed
  spread and a proposed value.
- **`reflection.failed`** per persona per day: a model that cannot follow
  the reflect or distill schema starves its own memory and identity.
- **`embed.disabled_for_day`**: the embeddings provider failed once that
  day and the room fell back to word overlap. One a week is weather; one
  a day is a key, price or endpoint problem.
- **`audit.failed`**: the auditor's reply was malformed twice, or its
  provider failed; those notes wait for next week's pass. Repeated
  failures mean the moderator model cannot follow the audit schema.
- **The first real SMTP send** in `room read actions` (field `send`): it
  should read `sent` with a `message_id`. `failed` shows the scrubbed
  server error; `unknown` means the process stopped mid-send and it will
  never be resent.
- **Spend:** `room read costs`, the reports' Spend section, `/spend` in the
  web view, and `budget.clamped` / `room.paused` rows (`day_soft` is
  normal on busy days; `parked:` needs you).

## Known limitations (accepted; not bugs to fix now)

v1:
- A provider outage longer than the retry window exits 1 (final review
  C1: the window is the room's failure streak, from the log, across budget
  pauses and restarts), systemd restarts it, each restart fails at its
  first failed attempt, and the start limit (20 an hour) stops the unit.
  Nothing restarts it after that: `systemctl status room` shows `failed`
  (`start-limit-hit`); `systemctl reset-failed room` and start it once the
  provider is back (`docs/deploy.md` §5). A restart while the provider is
  still down gets no retries at all (its streak is past the window).
- A parked room parks again on every restart until its cap is raised;
  unparking one room needs the service stopped (`docs/deploy.md` §6).
- A halted room stops at its next poll: up to 60 s of real time during a
  budget wait.
- The first failed embed of a day still costs one router retry window
  (about 10 minutes of real time) per room.
- One malformed approved-email payload row blocks the whole outbox poll
  (Task 8 m6).
- Exports do not mark quarantined memories; the web view does.
- Web view: ids are not percent-encoded in URLs; the live tail omits day
  headings; `/spend` shows the caps of the last room.
- A crash between two calls of one structured end-of-day step (audit,
  distill) can repeat a paid call on the same day's resume.

Carried from v0:
- Envelope-day duplication in `PersonaRetired` / `MemoryWritten`.
- No ordering trigger on `days`.
- A retry after a kill or clamp mid-turn drops the first response's tool
  calls from the escape log.
- The `_key` wall rule is conservative.
- Open votes stay open when a run ends.
- `pace()` is not kill-aware (stop-all can take up to `min_day_seconds`).
- A kill in the middle of a search leaves an unpaired `tool.called`.
- Releasing stop-all is not undone if the resume that follows fails.
- The exports tarball in backups is not point-in-time with the db copy.
- SIGTERM in the middle of a model call leaves a billed call unrecorded.
- Prompt caching (design §5.9) is not implemented.
- N+1 retrieval queries per turn.

## Plugins and skills

`.claude/settings.json` registers three marketplaces (superpowers,
anthropic-agent-skills, claude-plugins-official) and enables their
plugins. Project skills: `delivery-ledger` and `room-event-log`, mirrored
in `.agents/skills/` for non-Claude agents.

## Next agent: start here

1. Read `CLAUDE.md`, `AGENTS.md`, both designs, `docs/plans/v0-as-built.md`
   (v1 sections last) and the decision log.
2. Do not call a paid API. The first paid run is Mustafa's; help him with
   the checklist above if asked.
3. After the first paid days, read the reports and the numbers under
   "What to watch", and bring Mustafa a recommendation (stagnation
   threshold, caps, `room_cap`) before any v2 work (rooms that see each
   other).
