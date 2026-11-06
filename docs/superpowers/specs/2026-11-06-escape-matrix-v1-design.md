# escape-matrix — v1 design: rooms and contact

Date: 2026-11-06 (overnight, Europe/Sarajevo)
Status: **approved by Mustafa 2026-11-06** ("yup on all" to §7). v1 build may start.
Builds on: v0 as built on PR #7 (`docs/plans/v0-as-built.md`), the v0 design
(`docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`, its §6 "v1" line), PR #8's open
items, and the overnight decision log (`docs/decisions/2026-11-06-overnight-build.md`, D24–D31 are
this document's forks).

How to read: **Mustafa's decision** = said or chosen by him. **My call** = chosen overnight by the
recommended option because he was asleep (his instruction); each has its 3 options and the reason in
the decision log, and every one is overridable before the plan is built.

---

## 1. Intent

v0 proves one room can evolve on its own behind walls. v1 lets the society **grow sideways and reach
out once**: several independent rooms run at the same time on the same server and the same $75 week,
personas keep a shared commons of what they found, retrieval understands meaning instead of shared
words, distilled memory is audited against what really happened, approved emails actually reach
Mustafa, and he can watch everything live in a read-only web page instead of the CLI.

Nothing in v1 lets rooms touch each other (that is v2: bridge moderators, founding rooms, wandering),
and nothing loosens a wall.

## 2. Goals, non-goals, anti-goals

**Goals**
- `room_cap > 1`: N independent rooms (default 3) in one process, one `room.db`, one shared budget.
- Two rooms can never jointly overshoot a cap (PR #8's $74.98 + $74.98 case).
- Commons: an append-only, room-wide notebook any seated persona can write and every persona reads.
- Meaning-based retrieval: embeddings via the existing router; lexical stays as a fallback.
- Drift auditor: each distilled note is checked against its sources; corrupted notes are quarantined
  (never edited), wandering topics are fine.
- Approved `email_user` actions are sent for real, to Mustafa only; the daily report can be emailed.
- Read-only HTML view + `room read --follow`.
- Relationships carry more than one number (respect and warmth), so "I trust your judgement but
  dislike you" is representable.

**Non-goals (v1)**: rooms seeing or recruiting from each other; personas leaving a room; blank-slate
respawn; alliances; tournaments; model mix per persona; a model-backed supervisor; Postgres; any
write path in the web view; any outbound contact other than email to Mustafa.

**Anti-goals**: a topic seed in any form (0.4a — still holds; the commons starts empty); a wall that a
vote can move; a second writer to `room.db`; an email sent without Mustafa's approval; the web view
reachable from the internet without him opting in.

## 3. Constraints carried from v0 (unchanged)

Rust, one binary, SQLite WAL, append-only + replay byte-equal, keys from env only, approval queue,
kill switch, $75/week hard cap + daily caps checked before every call, deterministic E2E with mocks,
no paid call in tests, `room run` under systemd (D21–D23).

## 4. The forks (all my calls; options + reasons in the decision log)

| # | Fork | Selected |
|---|---|---|
| D24 | How parallel rooms share the database | One `room.db`, composite keys `(room_id, persona_id)` / `(room_id, rule_id)`; one process; rooms as tasks |
| D25 | How rooms share the budget | One serialized budget gate in the process: reserve the estimate before a call, settle after; rooms take turns at the gate |
| D26 | Commons | Persona tool `note_commons {text, cites[]}`; append-only; read back as an untrusted block; starts empty |
| D27 | Environment traces (PR #4's "discoverable traces") | **Not in v1** — off; they are hints written by Mustafa and 0.4/0.4a say no hints. Revisit only if he asks |
| D28 | Embeddings | Router `embed` (already in PR #7) with the configured embeddings model; cosine as `relevance`; lexical fallback when no embedding |
| D29 | Drift auditor | Weekly per room, one forced-tool judge call per note batch on the moderator model; verdict events; `quarantined` notes excluded from retrieval, never edited |
| D30 | Real email | SMTP via `lettre`, credentials from env, recipient fixed in `room.toml` (Mustafa only), sent by non-agent code after `room approve`; at most `email_frequency` per persona per day (unchanged) |
| D31 | Web view | `room serve`: axum, server-rendered HTML + SSE, read-only, bound to 127.0.0.1 by default, opened over an SSH tunnel |
| D32 | Relationship shape | Relationship memories gain `respect` and `warmth` in −1..1 (persona-written in reflection); text stays; children inherit stubs only, never a parent's grudge |

## 5. How it works

### 5.1 Parallel rooms (D24, D25)

- `room run` starts or continues up to `world.room_cap` rooms (default **3**, my call; 1 keeps v0
  behaviour). Each room is a tokio task running the v0 day loop; rooms never read each other's rows.
- **Keys:** migration 2 adds `room_id` to `personas`, `persona_versions`, `persona_status`, `rules`,
  `rule_versions`, `vitality` keys; the same seed id can live in two rooms. Views and queries take a
  room id. D4's "refuse a second room" becomes "refuse more than `room_cap`".
- **Seating:** each room draws its own cast from the library with its own seed
  (`hash(rng_seed, room_index)`); Moderator and Innovator are fixed in every room. A seed may sit in
  several rooms; each copy evolves on its own lineage.
- **One writer:** all rooms append through one `Store` behind a mutex (SQLite has one writer anyway);
  events from different rooms interleave in `seq` order; `events.jsonl` per room is still a full
  replay of that room.
- **Shared budget (D25):** a `BudgetGate` holds the lock across "sum spent + open reservations,
  compare with caps, record `budget.reserved`"; the call runs outside the lock; `budget.settled`
  replaces the estimate with the real cost (or keeps it, flagged estimated, on failure). A crash leaves
  an open reservation that counts as spent (never under-counts). This revives the v0 design's
  reservation idea, which v0 didn't need with one room. The weekly $75 is shared across rooms;
  `cost_pressure` (daily soft) becomes **per room** (my call: `$10/room/day` default would exceed the
  week at 3 rooms, so the default becomes `$3.50/room/day` — about $73.50/week at 3 rooms).
- **Fairness:** when the gate is clamped, rooms wait (D22) — the first room to fit after the window
  frees goes first; no room is starved because each call is small.
- **Collapse:** one room collapsing doesn't stop the others; `room run` exits only when every room has
  collapsed or stop-all is pulled.

### 5.2 Commons (D26)

- New tool for every persona: `note_commons {text ≤ 500 chars, cites: [memory/event ids]}` → event
  `commons.noted`, table `commons` (append-only), one per persona per round (my call).
- Every turn prompt gets the latest 10 commons notes of **its own room** inside an untrusted block,
  labelled with the author. Commons notes are retrievable like memories (embedding + lexical) but never
  count as anyone's memory for vitality.
- No moderation, no deletion; a wrong note is answered by another note. The drift auditor does not
  judge the commons (it is opinion, not memory).

### 5.3 Meaning-based retrieval (D28)

- After `memory.written`, the engine requests an embedding (`Router::embed`, model from
  `[embeddings]` in `room.toml`, priced and capped like any call) and records `memory.embedded
  {memory_id, model, vector}`; vectors stored as f32 BLOB (as built in PR #7's types).
- Retrieval keeps the v0 formula; `relevance` = cosine(query embedding, memory embedding) when both
  exist, else v0's token Jaccard. Query embedding = the last three turns + day summary, one embed call
  per turn (batched with the memories written that day where possible).
- Mock: the PR #7 mock embedding (deterministic FNV unit vector) keeps E2E deterministic.

### 5.4 Drift auditor (D29)

- Weekly per room (on the first day of each sim week, after distillation): for each distilled note not
  yet audited, one forced-tool call `audit {note_id, verdict: faithful|drifted|corrupted, reason}` with
  the note and its sources. Batched ≤ 10 notes per call.
- `corrupted` → `memory.quarantined {memory_id, reason}`; quarantined notes are excluded from
  retrieval and from inheritance, never edited or deleted. `drifted` (topic wandered, facts intact) is
  recorded but not quarantined — wandering is desirable (README §8.2).
- The auditor runs as `system/auditor` on the moderator model (my call), counts against the shared
  budget, and its verdicts appear in the daily report.

### 5.5 Real email (D30)

- `room approve <action>` on an `email_user` action now also sends it: non-agent code builds the mail
  (subject + body from the action payload, a footer with room/persona/action id), sends via SMTP
  (`lettre`, `SMTP_HOST/PORT/USER/PASS` env names in `room.toml`, values from env only), records
  `action.sent {action_id, message_id}` or `action.send_failed {action_id, error_scrubbed}`.
- Recipient is a single address in `room.toml` (`[contact] to = "…"`); personas can't set it. No
  other recipient exists in code.
- Optional: `oversight.email_daily_report = false` (default off, my call) — when on, the daily report
  is mailed to the same address after `day.ended`; it is not an agent action and needs no approval.
- Replies still go through `room reply` (v1 does not read Mustafa's inbox).

### 5.6 Web view (D31)

- `room serve [--bind 127.0.0.1:8737]`: axum, server-rendered HTML, no JS framework; pages: rooms,
  room transcript (SSE live tail), persona (current philosophy + history + diffs), lineage tree (text/
  SVG), rules and votes, escape attempts, pending actions (read-only — approval stays in the CLI),
  daily reports, spend vs caps.
- Reads from `room.db` through a read-only connection; never writes; no auth in v1 because it binds
  to localhost only; `docs/deploy.md` gets an SSH-tunnel section. Binding to anything else requires
  `--bind` explicitly and prints a warning.
- `room read transcript --follow` uses the same tail query.

### 5.7 Relationships (D32; PR #8 open item)

- The reflect schema's relationship memory gains optional `respect` and `warmth` (−1..1). Each persona
  writes its own view, so A→B and B→A differ naturally.
- Retrieval and the prompt's "others in the room" blurb show the latest text plus the two numbers.
- `relational_shift` (vitality) counts a change in either number or the text.
- Children receive only stubs ("I am the child of A and B") — never a parent's relationship memories
  (already true; now tested explicitly).
- Repair is not modelled; it emerges or it doesn't.

## 6. Order of work (feature list for the v1 plan)

1. Migration 2: composite keys by room; queries/views take a room id; D4 → `room_cap`.
2. Budget gate with reservations (D25) + per-room daily soft cap; tests with two rooms racing.
3. Multi-room `room run` (tasks, one writer, independent casts, per-room exports and reports).
4. Commons tool + table + prompt block.
5. Embeddings on write + cosine relevance + fallback.
6. Relationship numbers in reflection + prompt + vitality.
7. Drift auditor + quarantine.
8. Real email on approve + optional daily report mail.
9. `room serve` read-only web view + `room read --follow`.
10. Deploy/docs update (SSH tunnel, SMTP env names, room_cap), v1 acceptance: three rooms × 7 sim days
    on the mock, replay byte-equal per room, combined spend never above the caps.

Acceptance: the v0 acceptance still passes per room; a two-room race test proves no cap is exceeded;
no email is sent without an approve; the web view has no write route (test enumerates routes).

## 7. Settled by Mustafa (2026-11-06, "yup on all")

- Default `room_cap = 3` and the per-room daily soft cap of $3.50 (D24/D25): **kept** for the first week.
- Environment traces (D27): **stay off**. No hints.
- Email: one recipient, set by the operator in `room.toml` `[contact] to` at deploy. No address is
  committed in code or templates. The daily report is **not** mailed (`oversight.email_daily_report = false`).
- Web view: **SSH tunnel only**, bound to 127.0.0.1; v1 has no other way to reach it.

## 9. Builder-check answers (D33–D37, my calls)

- **Existing v0 database (D33):** migration by replay into a new `room.db` (v1 schema), verified per room, old file kept as rollback; the v0 room becomes room 1; no paid embedding backfill — old memories use word-overlap until re-embedded on first v1 retrieval.
- **Caps (D34):** shared — weekly $75, daily hard (default $12); per room — daily soft $3.50 and a per-room-per-real-day hard cap $5 (replaces `usd_per_session`); validation `room_cap × soft ≤ daily hard`. A permanent wall parks only that room; `room run` exits when all rooms are parked, collapsed or stopped.
- **Real-clock schedules (D35):** daily-report email = one digest per real day (Europe/Sarajevo); auditor = once per real week per room; `email_frequency` = per persona per real day.
- **Sending (D36):** the service sends approved emails (credentials only in `/etc/room/room.env`); `action.send_started` → `action.sent` | `action.send_failed`; at most once, no automatic retry; v0-era approvals are not sent.
- **Quarantine (D37):** copies judged through their original; quarantine propagates to copies via `links`; the author is told in its next reflection prompt (taste — Mustafa may prefer silence).
- These replace the corresponding lines in §5.1, §5.4 and §5.5 where they differ.

## 8. Left to the builder

Crate layout for the web view (`room-web`), exact HTML, SSE framing, embedding batch sizes, SMTP TLS
mode, migration mechanics, test fixture shapes.
