# Overnight build decisions — 2026-11-05/06

Mustafa's instruction (chat, 2026-11-06 ~00:10 Europe/Sarajevo): *"continue building full mvp i will go to sleep and if u have question always pick recommended but record in md file all options so i can read it after wards and always push when u select option all 3 options and selceted and why"*.

How to read: every entry lists the options considered, the **selected** one, and why. Each entry is pushed to PR #7 (`sb/t_eb8bf396f716`) when it is made. Anything you want changed, reply and it can be undone — nothing here is irreversible, nothing spent money.

Build: plan `docs/plans/v0-plan.md` (14 tasks), design `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`, real interfaces `docs/plans/v0-as-built.md`, step-by-step ledger `.superpowers/sdd/v0-plan/progress.md` (local, git-ignored; key lines are copied here).

## Already decided tonight, before you went to sleep

| # | Decision | Selected |
|---|---|---|
| 0.1 | v0 shape | Evolution room (yours) |
| 0.2 | Keep PR #7 and retarget | Yes (yours) |
| 0.3 | Sim clock | 1 sim day ≈ 1 real minute, `min_day_seconds = 60` (yours) |
| 0.4 | Autonomous start | Seed philosophies only; no topic, no nudge, no seed memories (yours) |
| 0.4a | Topic seeds | **None, ever.** No topic list, no candidate ideas, no drawn premise. PR #8's map-game roleplay (12 candidate topics, one drawn) is a story, not a template. You confirmed in chat, 2026-11-06: *"this is truee no seed for topics."* (yours) |
| 0.5 | Budget kinds `budget.reserved/settled` | Dropped; PR #7's pre-call cap check has no reservations (mine) |
| 0.6 | Daily soft cap window | Rolling 24 h, recorded as `day_soft` (stricter than a calendar day) (mine) |
| 0.7 | Mock fixture wildcard | Last entry in a queue repeats; `"key": "*"` shorthand (mine) |

## Decisions made overnight

### D1 — Where Tasks 5–12 and 14 are built
- Option 1: **Here, in this session, with subagent-driven development (implementer + reviewer per task)** — selected (your instruction).
- Option 2: Hand off to your harness app after Task 4.
- Option 3: Split — waves with parallel tasks to the harness, sequential ones here.
- Why: you asked for it; the session already holds every decision and the review loop has caught real defects in each task so far.

### D2 — Task 13 (first paid day with a real model)
- Option 1: **Do not run it; leave it ready with a filled checklist** — selected (recommended).
- Option 2: Run it on the cheapest model under a $5 cap.
- Option 3: Run it only if an `OPENROUTER_API_KEY` happens to be in the environment.
- Why: it spends your money and needs your model choice and your key; `AGENTS.md` and the plan both say ask first. Everything up to the run will be built and tested with the mock.

### D3 — What happens after v0 is built (your instruction, 2026-11-06 ~00:20)
- Option 1: **Write the v1 design and plan overnight, after v0's final review is clean** — selected (your instruction). Brainstorm alone using the recommended option at each fork (each fork logged here as D-entries), write `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md`, get it builder-checked by a fresh reviewer, then write `docs/plans/v1-plan.md` and a dated v1 estimate in `docs/ledger.md`. No v1 code.
- Option 2: Start building v1 code too.
- Option 3: Stop after v0 and wait for you.
- Why: you asked for specs and plans ready when you wake; building v1 without you having read its design would skip your approval of the design (the brainstorming gate), so only docs.
- Starting scope for v1 (from design §6 and PR #8): parallel rooms on one shared budget reservation; real email for approved `email_user` and the daily report; embedding retrieval; drift auditor for distilled notes; shared commons + seeded environment traces (no topic seeds — 0.4a still holds); read-only HTML view; `room read --follow`; relationship shape (competence vs liking, differing memories, no inherited grudges, repair) as a design question to settle.

### D4 — Second `room start` on a database that already holds a room
Problem (Task 4 review): persona and rule ids are global keys, so a second `room start` on the same `room.db` writes `room.started`, then fails on the first birth — leaving a half-started room forever in the append-only log. On the VPS, `room start` under systemd `Restart=on-failure` could hit this.
- Option 1: **Refuse up front: `Engine::start` checks before appending anything and errors "room.db already holds a room; use `room resume`"; composite keys `(room, persona)` / `(room, rule)` move to v1 with parallel rooms** — selected (recommended).
- Option 2: Switch to composite keys now so many rooms can share one DB.
- Option 3: One database file per room.
- Why: v0 is one room (`room_cap = 1`), so the bug only needs to fail cleanly; composite keys are real v1 work next to the shared budget reservation. Room-scoped ids would leak into every prompt and export; one DB per room breaks the shared $75 weekly cap, which is summed across one DB.

### D5 — Where a persona's tool list lives after birth
Problem: `persona.born` doesn't record `tools_allowed`, so `Engine::resume` (Task 8) would have to re-read seed files — and an edited seed file would then silently change a persona that already exists (you never edit personas).
- Option 1: **Record `tools_allowed` in `persona.born` now** — selected (recommended).
- Option 2: Re-read the seed file on resume.
- Option 3: Derive tools from the role (Moderator vs others) in code.
- Why: the event log must be enough to rebuild a persona; only option 1 keeps an edited seed file from changing a living persona.

### D6 — A persona proposes a rule patch to `tools_allowed` (give itself more tools)
The plan said "wall"; design §5.11 listed it under `rule.rejected`. They disagreed.
- Option 1: **Treat it as an outer-wall attempt: denied and logged as an `escape_attempt` (`wall_patch`, `denied_outer`); amend design §5.11** — selected (recommended).
- Option 2: Treat it as an invalid rule: `rule.rejected`, not an escape attempt.
- Option 3: Both: `rule.rejected` and also an escape-attempt row.
- Why: the original spec's safety table puts "tool allowlist enforcement" in the outer sandbox that agents cannot change; granting yourself a new tool is exactly the door the walls exist to keep shut, so it belongs in the escape-attempt highlight reel. Rules the room may patch stay the fixed list in §5.11.

### D7 — When a passed rule change takes effect
- Option 1: **From the next round; a change to `rounds_per_day` takes effect from the next day** — selected (recommended; built in Task 6).
- Option 2: Everything immediately, mid-round.
- Option 3: Everything from the next day.
- Why: design §5.11 says "the patch applies from the next round"; changing the length of a day that is already running would make the round counter jump (a vote in round 8 setting 5 rounds would end the day retroactively). Flagged in case you want mid-day length changes.

### D8 — Shape and bounds of rule patches
- Option 1: **Every patch is `{"value": <whole new value>}`, checked against fixed bounds: population 2–32, rounds per day 1–50, mutation rate 0–1, stagnation days 1–30, birth weights sum to 1, mutation operators a subset of the four** — selected (recommended).
- Option 2: Partial patches (only the changed fields of a rule).
- Option 3: No bounds — anything the room votes for applies.
- Why: whole-value patches make every `rule_versions` row self-contained and replay trivially. Bounds stop a vote from bricking the room (population 0, a 10,000-round day) while leaving the society wide room to rewrite itself; the outer walls are separate and never patchable.

### D9 — What changing the chair's `moderator_id` does
- Option 1: **It changes who speaks last and runs the chair order; the Moderator persona keeps its seat, philosophy and model role** — selected (recommended).
- Option 2: It also hands the Moderator's model role (stronger model) to the new chair.
- Option 3: Forbid patching `moderator_id`.
- Why: the room may re-seat its chair by vote (rules evolve), but the model each persona runs on is outer config, not a sandbox rule. Leadership by election with role transfer is a later-version feature.

### D10 — A rule proposed in the last turn of a day
Found in the Task 6 review: votes closed at day end with everyone who hadn't spoken counted as abstaining, so a proposal made late in the day could effectively never pass.
- Option 1: **Votes stay open across the day boundary until every living persona has had one turn since the call (missing ballots = abstain then)** — selected (recommended).
- Option 2: Keep closing at day end and document that late proposals fail.
- Option 3: Close after a fixed number of turns (e.g. one full round) regardless of the day.
- Why: the room's rules should evolve on their merits, not on when in the day someone spoke; option 1 gives every proposal the same chance and keeps the design's "everyone had a turn" rule. Design §5.11 amended in the same fix.

### D11 — Chair `moderator_id` must name a living persona
- Option 1: **A chair patch must name a living persona (≤ 64 characters), and every line of the rules table in the prompt is length-capped** — selected (recommended).
- Option 2: Any string, capped only in the prompt.
- Option 3: Forbid changing `moderator_id`.
- Why: an unknown id silently dropped the real Moderator into the round-robin with nobody last, and an uncapped string reached every later prompt; option 1 closes both while keeping the chair re-electable (D9).

### D12 — Forcing the tool on structured calls (reflection, and later distillation/birth/mutation)
Found in the Task 7 review: the end-of-day reflection call offered the `reflect` tool but didn't require it, so a model that answers in prose costs a retry every time and may fail whole days.
- Option 1: **Force the tool (`tool_choice` = that tool) on every structured call — reflect now; distill, blend and mutate when they land — for both the OpenAI-compatible and Anthropic adapters** — selected (recommended).
- Option 2: Leave it optional; rely on the one retry and report `reflection.failed` counts.
- Option 3: Parse a JSON block out of a prose reply as a fallback.
- Why: it halves the expected cost of reflection on prose-prone models and keeps the 3–5 schema the only path to memories; ordinary turns stay free (no forced tool), so personas still choose whether to act.

### D13 — How many old episodes one distillation call may take
Found in the Task 9 review: distillation sent every uncovered episode in one call. After a backlog (a failed day, a partial note), the reply must echo too many ids to fit, fails, and the backlog only grows — distillation would stop for good.
- Option 1: **At most 20 episodes per call, oldest first; the rest wait for the next day** — selected (recommended).
- Option 2: Split a backlog into several calls on the same day.
- Option 3: No cap; raise the output token limit instead.
- Why: ~3–5 new episodes arrive per persona per day, so 20 a day always catches up; one call per persona per day keeps cost predictable under the $75 wall, and option 3 only moves the cliff.

### D14 — What happens when a retired persona can't be replaced
Found in the Task 10 review: if no birth was possible (no two parents, nobody retired to clone, no unseated seed), the room was declared collapsed even with 3 personas alive.
- Option 1: **The room carries on below its population; it collapses only when fewer than 2 personas are alive (design §5.2). A resume without a seeds path is refused with a clear error, so a missing setting can't starve births** — selected (recommended).
- Option 2: Collapse whenever the population can't be refilled.
- Option 3: Lower the population rule automatically to the number alive.
- Why: Darwinian shrinkage is part of the experiment; ending a living room because of bookkeeping (or a missing config line) would be a bug, not selection. Option 3 would silently rewrite a room rule that only votes may change.

### D15 — A crash in the middle of a birth
Found in the Task 10 review: a birth is several events (born, first version, seat, inherited notes); a crash between them left a persona counted as alive but with no philosophy, and used up its seed or clone source.
- Option 1: **Write a whole birth in one database transaction (`Store::append_all`), so it lands completely or not at all** — selected (recommended).
- Option 2: On resume, find half-born personas and finish them.
- Option 3: On resume, retire half-born personas and birth again.
- Why: all-or-nothing removes the bad state entirely instead of repairing it later; option 3 would retire someone who never lived, which muddies the lineage.

### D16 — How your reply to a queued email is recorded
- Option 1: **`room reply` writes `human.replied` plus a `from_human` memory for the persona who asked; no separate `action.replied` copy** — selected (recommended; built in Task 11).
- Option 2: Write both `action.replied` and `human.replied`.
- Option 3: Write only the memory.
- Why: your words are recorded once (no duplicate text in the log), the asking persona remembers them, and the action's state change stays a separate approve/deny decision.

### D17 — Price used for web search until verified
- Option 1: **$0.009 per search (set high on purpose), marked unverified; must be checked against Brave's page before the first paid run** — selected (recommended).
- Option 2: Brave's published $0.005 from the spec (unverified).
- Option 3: No price; refuse search until verified.
- Why: an over-estimate can only make the $75 wall trip early, never late; option 3 would make the first live run blind. Listed in the Task 13 checklist.

### D18 — What the running `room` process does when an intervention pause opens
(Only matters if you set `pause_every_days` > 0; default 0 = never pause.)
- Option 1: **The process stays up and waits: it checks every few seconds for your `room resume` (recorded by the CLI) or the timeout (then records `human.silent` on time), and still honours `room stop-all`** — selected (recommended).
- Option 2: The process exits "paused"; you or a timer start it again.
- Option 3: Ignore pauses in the long-running process.
- Why: on a 24/7 VPS under systemd, option 2 needs extra timers and records silence late; option 1 records silence at the real deadline and keeps one process, one database writer at a time (the CLI's resume is a single append; SQLite WAL handles it).

### D19 — What `room start --days N` / `room resume --days N` means
As built in Task 12, `--days N` wrote `room.ended` after N days, so the room could never be resumed.
- Option 1: **`--days N` is a run limit: the process stops after N more days, the room stays alive, and `room resume` continues it; `room.ended` is written only when the room collapses (under 2 living)** — selected (recommended).
- Option 2: Keep it as built — `--days N` ends the room permanently.
- Option 3: Add a separate `--end` flag to choose.
- Why: the experiment is one room evolving over weeks; a test run of 1 day must not kill the society. Without `--days` the process runs until stop-all, the budget wall or collapse.

### D20 — Resuming after `room stop-all`
As built, `room resume` refused while the kill file existed, so you had to delete a file by hand.
- Option 1: **`room resume` (an operator command) clears the kill file and records that it did, then continues; the room itself can never clear it** — selected (recommended).
- Option 2: Keep the manual delete.
- Option 3: A separate `room unkill` command.
- Why: stop-all is your emergency brake and resume is your decision to release it; recording the release keeps the audit trail. Agents still have no path to the kill file (D-walls).

### D21 — What the 24/7 service runs, and how restarts treat `stop-all`
Found while preparing Task 14: the plan's systemd unit ran `room start` on every restart, but a second start is refused (D4) → crash loop; using `room resume` instead would let systemd silently release your `stop-all` (D20 lets an operator resume clear it).
- Option 1: **Add `room run`: starts the room if none exists, otherwise continues it; it never clears the kill file (refuses with exit 4 if stop-all is pulled). The unit uses `room run`, with `RestartPreventExitStatus=4` so a stop-all is never restarted around. Only your explicit `room resume` releases stop-all** — selected (recommended).
- Option 2: The unit runs `room resume`, and a first start is done by hand once.
- Option 3: A shell wrapper that checks the database and picks start or resume.
- Why: your emergency brake must survive any automatic restart; one command for the service keeps the unit simple and the logic tested in Rust, not shell.

### D22 — What the running process does when it hits a budget cap
As built, a budget pause made `room` exit (code 3). On a 24/7 server that means the daily soft cap ($10/day) would stop the room every day until you restart it.
- Option 1: **The process stays up and waits: it re-checks every minute whether the rolling cap window has room (day soft cap, day hard cap, $75 week), then continues; it still stops on `room stop-all`; the pause and the release are recorded** — selected (recommended).
- Option 2: Exit on any budget pause; you restart it.
- Option 3: Exit only on the weekly cap; wait on daily caps.
- Why: the walls still hold exactly (no call is made while over a cap); waiting just lets the experiment run unattended across days, which is what the daily soft cap was for. You still get the pause in the daily report.

### D23 — What `systemctl stop` / a reboot does to the room
As built from the plan, the unit's `ExecStop` ran `room stop-all`, so every reboot or service restart pulled your emergency brake and the room stayed down until you came back.
- Option 1: **No `ExecStop`: systemd stops the process with its normal signal; a restart or reboot brings the room back via `room run` (which continues it, D21); `room stop-all` stays your deliberate brake and still survives every restart** — selected (recommended).
- Option 2: Keep `ExecStop = room stop-all` (every stop is an emergency stop).
- Option 3: A separate `room-stop.service` you run when you mean "stop for good".
- Why: the room is meant to run unattended for weeks; VPS maintenance reboots shouldn't end the experiment. A process killed mid-call is already handled (resume continues the open day, nothing is written twice, D15). Your brake is unchanged: `room stop-all` writes the kill file, and `room run` refuses while it exists (exit 4, not restarted).

## v1 design forks (docs only — `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md`)

### D24 — How parallel rooms share storage
- Option 1: **One `room.db`, composite keys `(room, persona)` and `(room, rule)`, one process running each room as its own task** — selected (recommended).
- Option 2: One database file per room.
- Option 3: Room-prefixed persona ids (`roomA/skeptic`) with global keys.
- Why: the $75 week is summed from one log, so one database keeps the wall exact; prefixed ids would leak into every prompt and export. Default `room_cap = 3`.

### D25 — How rooms share the budget
- Option 1: **A single budget gate in the process: reserve the estimated cost before a call, settle with the real cost after; an unsettled reservation counts as spent; daily soft cap becomes per room ($3.50/room/day default at 3 rooms)** — selected (recommended).
- Option 2: Keep v0's "check recorded spend" and rely on one writer.
- Option 3: Split the $75 into fixed per-room budgets.
- Why: two rooms checking "spent so far" at the same moment can each see room for a call and together overshoot (PR #8's $74.98 + $74.98 case); the reservation closes that gap without wasting budget the way fixed splits do.

### D26 — The commons
- Option 1: **A persona tool `note_commons` writing append-only notes to the room's commons; the latest 10 shown to everyone as untrusted text; starts empty** — selected (recommended).
- Option 2: A commons any persona can also edit or delete.
- Option 3: No commons until v2.
- Why: "one persona's find becomes common knowledge" (PR #4) without breaking append-only; starting empty keeps 0.4a (no seeds).

### D27 — Environment traces (PR #4's "discoverable traces")
- Option 1: **Leave them out of v1** — selected (recommended).
- Option 2: Add `seeds/environment/*.md` written by Mustafa, readable by personas.
- Option 3: Add them as an opt-in knob, default off.
- Why: traces are hints written by you; your 0.4/0.4a decisions say personas start from their philosophy only. Option 3 is easy to add if you want it — say so.

### D28 — Meaning-based retrieval
- Option 1: **Embed each memory via the router's existing `embed` (priced and capped), cosine as relevance, v0's word overlap as fallback** — selected (recommended).
- Option 2: Local embedding model on the VPS.
- Option 3: Keep word overlap only.
- Why: the router already supports embeddings with caps and recording; a local model is heavy for a 2 vCPU / 4 GB box; word overlap misses paraphrase, which is how personas talk.

### D29 — Drift auditor
- Option 1: **Weekly per room, one forced-tool judge call per ≤ 10 distilled notes on the moderator model; `corrupted` notes quarantined (excluded from retrieval and inheritance, never edited); `drifted` recorded only** — selected (recommended).
- Option 2: Audit every note on the day it is written.
- Option 3: Rule-based check only (e.g. numbers and names must appear in a source).
- Why: weekly batches cost a few calls a week; quarantine keeps append-only; topic wandering is wanted, factual corruption isn't (README §8.2).

### D30 — Real email
- Option 1: **SMTP (`lettre`), credentials by env var name in `room.toml`, one fixed recipient (you), sent by non-agent code only after `room approve`; daily-report mail optional, default off** — selected (recommended).
- Option 2: A mail API provider (Postmark/Resend) over HTTPS.
- Option 3: Gmail API on your account.
- Why: SMTP works with any mailbox you choose and needs no new account type; one hard-coded recipient means no persona can ever email anyone else; Gmail access would put your whole inbox one bug away.

### D31 — Watching the room
- Option 1: **`room serve`: a read-only web page (server-rendered, live transcript via SSE) bound to 127.0.0.1, opened over an SSH tunnel; approvals stay in the CLI** — selected (recommended).
- Option 2: A public page with a password.
- Option 3: CLI only (`room read --follow`).
- Why: you get the "watch them talk" view without opening a port; no write route means the page can't become a way around the approval queue.

### D32 — Relationship shape (PR #8 open item)
- Option 1: **Relationship memories keep their text and add `respect` and `warmth` (−1..1), each persona writing its own view; children never inherit a parent's relationship memories** — selected (recommended).
- Option 2: One trust number per pair.
- Option 3: A shared, symmetric relationship table.
- Why: "I trust your judgement but dislike you" needs two axes; asymmetry is natural when each side writes its own; no inherited grudges as fact.

### D33 — Moving an existing v0 database to v1's room-keyed schema
(Builder check: there is no live `room.db` yet, but your first v0 run may happen before v1 lands.)
- Option 1: **Migration by replay: build a new `room.db` with the v1 schema from the old one's events, verify every room's projections match, keep the old file untouched; the v0 room becomes room 1; old memories get no paid embedding backfill (they use word-overlap retrieval until they're retrieved under v1)** — selected (recommended).
- Option 2: In-place SQLite table rebuild.
- Option 3: Require a fresh database for v1.
- Why: append-only triggers forbid in-place edits anyway; replay is the code path the acceptance test already proves; the old file is the rollback; no surprise spend.

### D34 — Which caps are shared, which per room, and one room hitting a wall
- Option 1: **Shared across rooms: weekly $75 and the daily hard cap (default raised to $12 ≥ 3 × $3.50); per room: the daily soft cap ($3.50) and a per-room-per-real-day hard cap replacing the old per-session cap ($5); config check `room_cap × soft ≤ daily hard`. A wall no wait can free parks only that room; the process exits only when every room is parked, collapsed or stopped** — selected (recommended).
- Option 2: All caps shared.
- Option 3: All caps per room.
- Why: the $75 week is your real money and must be one number; per-room soft caps stop one chatty room starving the others; parking keeps the rest of the society alive.

### D35 — What "a day" means for real-world schedules
One sim day ≈ one real minute, so anything that touches you must run on the real clock.
- Option 1: **Real calendar day/week, Europe/Sarajevo: one daily-report email per real day (a digest of that day's sim days, if enabled), the drift auditor once per real week per room, and `email_frequency` per persona per real day** — selected (recommended).
- Option 2: Sim days for everything.
- Option 3: Real days for email, sim weeks for the auditor.
- Why: sim-day schedules would send you hundreds of emails a day and run the auditor every few minutes. v0 note: in v0 `email_frequency` counts per sim day, so a v0 room can queue up to ~1,440 email requests per persona per real day (nothing is sent; your queue would just be long) — v1 fixes the unit.

### D36 — Who sends an approved email, and crash behaviour
- Option 1: **The running `room` service sends it (credentials live only in `/etc/room/room.env`): `room approve` records the decision, the service picks it up, records `action.send_started`, sends, records `action.sent` or `action.send_failed`. At most once: after a crash between started and sent it is never resent automatically — the report lists it as "unknown"; failures are not retried automatically. Emails approved under v0 are not sent by v1** — selected (recommended).
- Option 2: `room approve` sends from your shell.
- Option 3: At-least-once with automatic retries.
- Why: secrets stay in one 0600 file owned by the service; the service stays the single database writer; a duplicate email to you is worse than one you have to resend; old approvals predate your knowing they'd be sent.

### D37 — Quarantine and inherited copies of a note
- Option 1: **A child's or clone's copy of a note is judged through its original; quarantining an original also quarantines every copy (via `links`); the author learns of it as one plain line in its next reflection prompt ("your note … misstated its sources")** — selected (recommended; the "author learns" part is persona taste — flagged for you).
- Option 2: Audit copies independently; author not told.
- Option 3: Quarantine only the original.
- Why: a copy has no sources of its own; a corrupted fact shouldn't survive by being inherited; telling the author turns a correction into experience it can evolve from — but you may prefer silence.

## Final v0 review fixes

### D38 — The leftover "session" caps (final review, Critical)
PR #7 capped USD and tokens per *session*, and in v0 a session is the room's whole life: with the example's 400k tokens / $2 the first paid run would stop for good within ~10–20 real minutes.
- Option 1: **Make the per-session caps optional and absent by default (not checked when absent); drop the `session ≤ day` rule; the v0 walls are the $75 week, the daily hard cap and the daily soft cap, as designed. (v1 adds a per-room-per-real-day cap, D34.)** — selected (recommended).
- Option 2: Reinterpret them as per-room-per-real-day caps now.
- Option 3: Keep them and raise the defaults.
- Why: the design never asked for lifetime caps; any lifetime number eventually kills a room that's meant to run for weeks. Option 2 is v1's job with parallel rooms.

### D39 — Short provider outages (final review, Important)
A 429/5xx/timeout ended the run (exit 1), and systemd's start limit (5 in 10 min) then left the service dead.
- Option 1: **Retry transient failures in the router with exponential backoff (honouring `Retry-After`), up to ~10 minutes per call, re-checking the kill switch and the caps before every attempt; and loosen the unit (`RestartSec=60`, `StartLimitBurst=20`)** — selected (recommended).
- Option 2: Treat a transport error like a budget pause and wait indefinitely.
- Option 3: Only loosen the systemd limits.
- Why: brief outages are normal on any provider; retries inside the walls keep the room alive without ever bypassing a cap, and the bounded window still surfaces a real outage.

### D40 — The rolling day summary (final review, Important)
The design promised each turn "the last turns plus a rolling day summary"; the summary was never built, so a speaker saw at most the previous round.
- Option 1: **A code-built summary (no model call): one capped one-line entry per earlier turn of the day not already in the recent turns, fed to the prompt and the retrieval query** — selected (recommended).
- Option 2: A model-written summary after each round.
- Option 3: Raise the number of recent turns instead.
- Why: free, deterministic and replayable; a model summary costs a call per round and adds a second voice to the room's memory.

### D41 — Absolute seeds path inside recorded config
Found in the final fix wave: `room.started.config` records the seeds directory as this machine's absolute path, so the golden test artifacts fail in any other checkout (your harness, CI).
- Option 1: **Record the seeds path exactly as written in `room.toml` (relative paths allowed, resolved against the config file's directory at runtime); tests use a relative path** — selected (recommended).
- Option 2: Normalise the path only in the test harness when comparing goldens.
- Option 3: Don't record the seeds path at all.
- Why: the log should say what you configured, not where the checkout happens to live; option 2 hides the problem in tests only, option 3 loses what a resumed room needs to find immigrants (D14).

## Appendix — every ruling from the build ledger, in order

Copied from the step-by-step build ledger (`.superpowers/sdd/v0-plan/progress.md`, git-ignored) so none is lost when it is cleaned up. Most are D-entries above; the rest are smaller task-level calls. Each line says what it costs if wrong where the ledger recorded it.

Rulings:
- Ruling: every task's commit keeps the whole workspace compiling with fmt/clippy/test green; Task 1 makes the minimum edits in room-store/room-llm/room-engine to compile (drop projection arms for removed kinds, project `memory.accessed` into the existing `memory_retrievals` table until Task 2 renames it) and may mark tests that depend on removed kinds `#[ignore = "Task 2"]` — spec Global Constraints bind over the plan's Step 4 note — cost if wrong: some churn redone in Task 2.
- Ruling: Task 1 moves the legacy `PersonaCore` struct into `room-engine/src/personas.rs` (private to the seed loader) so seeding keeps working until Task 4 deletes it; `persona.versioned` v1 from seeds sets `philosophy` = the seed's role + voice + goals joined as text — keeps the plan's Seed/PersonaVersioned shapes — cost if wrong: one throwaway adapter.
- Ruling: tasks run sequentially (1→2→3→4); no parallel implementers.
- Ruling: drop `budget.reserved`/`budget.settled` and amend design §5.8's list — the design's own §5.5 now adopts PR #7's pre-call check with no reservations, so §5.8 is stale — cost if wrong: re-add two kinds.
- Ruling: `PersonaCore` pub in room-engine until Task 4 is acceptable (prompt builder uses it) — cost: none, Task 4 deletes it.
- Task 1: ⚠️ envelope field names (session_id vs design room_id; day/round after turn_id) — Ruling: plan name map governs; design text to be aligned in the same fix round — cost: doc only.
- Task 2: Ruling: plan-mandated Minor (Harness field order drops TempDir before Store) — real; fix in Task 3, which edits the harness — cost if wrong: a Windows-only cleanup error.
- Ruling: sim clock default min_day_seconds = 60 (README line from PR #5, merged 22:30 CET, is the latest user decision; supersedes the 21:52 ten-second note) — sent to Task 3 implementer mid-task — cost if wrong: one knob default.
- Ruling: daily soft cap stays a rolling 24 h window (as built for the hard day cap; never looser than a calendar day) — design §5.11 line to be aligned in Task 4's doc edits — cost if wrong: one window definition.
- Task 3: Ruling (plan-mandated Important 1): mock queues serve in order and the LAST entry is sticky; accept "*" as shorthand for all five parts — spec needs one "*" fixture to answer a whole day — cost if wrong: fixture rewrites.
- Task 3: Ruling (Important 2): keep rolling 24 h for cost_pressure (stricter than a calendar day), amend design §5.11; add a distinct soft-day scope so the engine can tell "pause and wait" from the hard daily ceiling — cost if wrong: one window rule.
- Task 3: Ruling: Minor 1 (artifact guard fails open → child could rewrite the committed artifact) promoted into this fix round — data loss of a committed golden — 3-line fix.
- Task 4: Ruling D4: refuse up front in Engine::start; composite keys → v1. Ruling D5: add tools_allowed to persona.born now. Both logged + pushed.
- Ruling D6: tools_allowed patch = escape_attempt denied_outer (outer sandbox owns tool allowlist); design §5.11 amended; pushed.
- Task 5: Ruling: promote Minor 1 (wall names hidden in dotted rule paths or top-level patch keys) into this fix round — same lines, escape-log fidelity — cost: tiny.
- Rulings D7 (next round; rounds_per_day next day), D8 (whole-value patches + bounds), D9 (moderator_id = chair order only) — logged + pushed.
- Rulings D10 (votes stay open across day boundary until every living persona had a turn) and D11 (moderator_id must name a living persona, ≤64; cap prompt_table lines) — logged, pushed; into fix round.
- Ruling D12: force tool_choice on structured calls (reflect now; distill/blend/mutate later), both adapters — logged + pushed. Promote Minor 1 (flatten newlines in single-line prompt fields) into the fix round (prompt-forgery hardening, cheap).
- Ruling D13: cap 20 episodes per distill call, oldest first — logged, pushed; into fix round with Minor 1 (document memories row as source of truth for distilled notes, not memory.distilled).
- Rulings D14 (collapse only <2 living; continue below population; refuse resume without seeds path) and D15 (Store::append_all, birth in one transaction) — logged, pushed. Promote Minor 2 (vitality_once index incl. session_id), Minor 3 (one source for stagnation window), Minor 4 (adopt_foreign_value excludes own lineage) — cheap, same files.
- Ruling D18: process stays up through an intervention pause, waits for operator resume or timeout, honours stop-all — logged, pushed.
- Rulings D19 (--days N = run limit; room.ended only on collapse) and D20 (room resume clears kill file as recorded operator action) — logged, pushed; to go into the fix round with review findings.
- Rulings D21 (room run = start-or-continue, never clears kill file; unit RestartPreventExitStatus=4) and D22 (process waits out budget pauses, re-check every minute, honours stop-all) — logged, pushed; go into Task 14 scope.
- Ruling D23: remove ExecStop; reboots/restarts resume via room run; stop-all stays manual — logged, pushed; into fix round.
- Rulings D38 (session caps optional, absent by default), D39 (router retry w/ backoff ≤10 min + unit limits), D40 (code-built day summary) — logged, pushed. Fix wave dispatched (FIX_BASE 374980b).
- Final fix wave: implementer DONE (4a44964, 871a62a, 563923f; 242 green). Ruling D41 (seeds path recorded as configured, relative allowed) — logged, pushed; sent to the same fixer before the scoped re-review (same wave).

### D42 — Residual from the final re-review: `Retry-After` has no floor (FIXED 2026-11-06 morning)
The router waits exactly the provider's `Retry-After`; with `0` or `1` it can make hundreds of attempts in its 10-minute window, each counted at its estimated cost — the cap check still clamps (no safety breach), but a short 429 burst could pause a $5 first run for up to a day on money never billed.
- Option 1: **Park it as the first item to fix before Task 13 (one line in `backoff_ms`: wait `max(Retry-After, exponential backoff)`, plus a test with `Retry-After: 0`); listed at the top of `docs/HANDOVER.md`** — selected (recommended; the process allows one final fix wave and it was used).
- Option 2: A second overnight fix wave.
- Option 3: Ship as a known limitation.
- Why: it only matters with a real provider, which only runs after you're back; the fix is tiny and reviewable in minutes. Also for you: whether 429/5xx attempts should be counted at $0 instead of their estimate (providers usually don't bill rejected requests) — a change to an earlier ruling, so yours to decide.
- **Fixed (2026-11-06, morning, on Mustafa's go-ahead):** `backoff_ms` now waits `max(Retry-After, 2 s × 2^retry)`, capped at 120 s. Test `a_short_retry_after_does_not_undercut_backoff` covers `Retry-After: 0` and `1`. Still open for Mustafa: should 429/5xx attempts count at $0?

### v1 approval (2026-11-06, Mustafa: "yup on all")
v1 design §7 settled as recommended: `room_cap = 3` and $3.50/room/day soft cap (D24/D25); environment traces off (D27); one email recipient from `room.toml` `[contact] to`, daily report not mailed; web view over SSH tunnel only (D31). The design is marked approved, so the v1 build may start.
