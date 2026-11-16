# Room delivery ledger

Kept per the `delivery-ledger` skill. Never edit an estimate; add a dated
line under it. Actuals come from git timestamps, not memory.

## Progress

| Milestone | Tasks | Done | Status |
|---|---|---|---|
| v0 — one room evolves (evolution room) | 14 | 13 | built + reviewed on PR #7; Task 13 (paid run) waits on Mustafa |
| v1 — rooms and contact | 10 | 10 | built + reviewed on `v1-build`; final review fixes done |
| v2 — varied minds (model gene, supervisor, mixed newcomers, chosen parenthood) | 7 | 7 | built + reviewed on `v2-build`; final review fixes done; PR open |
| v3 — elections, tournaments, meta-evolution, full UI | (not planned yet, ~14) | 0 | — |
| v3 — rooms meet + wealth (`docs/plans/v3-plan.md`; the milestone the roadmap now calls v3) | 12 | 12 | built, task-reviewed and final-reviewed on `v3`; PR open, not merged |
| v4 — rooms deal with rooms (`docs/plans/v4-plan.md`) | 8 | 8 | built and task-reviewed on `v4` (2026-11-16); final whole-branch review not run; not merged |

Total ≈ 0% (tasks done / tasks planned; later milestones are guesses).

## v0

**Estimate — 2026-11-05 19:40 CET** (from `docs/spec/room-build-timeline.xlsx`):
12 tasks, ~4 waves (1 → 2 → {3,5} → {4,6,7} → 8 → {9,10,11} → 12).
Agent build 2–4 days Python-equivalent, Rust-adjusted ×1.3 → 2.6–5.2 days;
calendar ~1 week including first real session and prompt fixes.
Add a 20–30% stall buffer for unattended runs.

**2026-11-05 revised: wave re-cut** — 13 tasks (Task 12 split into 12a
harness and 12b scenarios), 8 waves: {1} → {2} → {3,5} → {4,6,7,11,12a} →
{8} → {9} → {10} → {12b}. Critical path 1 → 2 → 3 → 7 → 8 → 9 → 10 → 12b
(8 tasks; was 9, as 10 → 11 → 12). Reason: the read path (11) needs only
the store's projections, and the harness (12a) needs only the store and the
mock provider, so both move to wave 4. The engine tasks 8–10 can then
write their E2E tests first against the harness. The original line's
"~4 waves" undercounted its own chain, which had 9 sequential steps. From
the default rates (single-task waves 25–50 min, large waves 1–1.75h, final
review 1.5–2h), ×1.3 for Rust: ~9.5–16h active,
~11.5–21h with a 20–30% stall buffer. Calendar unchanged (~1 week including
the first real session). See `docs/plans/v0-plan.md` Decisions.

**2026-11-05 revised: Task 13 (Linux VPS deploy kit)** — 14 tasks and
9 waves; the critical path grows by one step (… → 10 → 12b → 13). Reason:
operator decisions 12 and 13. Room runs 24/7 on a small Linux VPS, so v0
ships a deploy kit (systemd unit, backups, env-file secrets, docs). There is
also a $75/week hard cap, which adds the weekly window to Task 5's cap check,
`budget.reallocated` to Task 8, and one scenario to 12b. Task 13 is
small-to-medium, adding +25–50 min (×1.3 Rust/infra → ~0.5–1.1h). The
in-task additions add ~15–30 min. Revised total: ~10.5–18h active,
~12.5–23.5h with the stall buffer. Server provisioning is the operator's
step and is not included.

**Re-estimate — 2026-11-05 22:28 CET** (scope changed: v0 is now the evolution
room in `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`; plan
rewritten in `docs/plans/v0-plan.md`). 15 tasks, 12 waves
([1] [2] [3 5] [4 6] [7] [8] [9] [10 11] [12] [13] [14] [15]). Rates from the
skill defaults (no project rates yet): 9 small/medium tasks × 10–15 min +
5 large (3, 7, 8, 12, 14) × 20–25 min ≈ 3.2–4.3 h active, ×1.3 Rust overhead ≈
4.2–5.6 h; + final review and fix round 1.5–2 h ≈ 5.7–7.6 h; with a 20–30%
stall buffer ≈ 6.8–9.9 h. Task 15 (first paid day) waits on Mustafa and is
not in the hours. The old 12-task estimate above stays as recorded.

**Re-estimate — 2026-11-05 23:05 CET** (retarget onto PR #7). Old-plan Tasks
1–5 are built and green on PR #7 (69 tests). The plan now has 14 tasks:
4 adapt tasks (1–4) that retarget PR #7's kinds, schema, sandbox and seeds to
the evolution room, the 9 remaining feature tasks (5–13), and Task 14, the
Linux VPS deploy kit carried over from PR #7's plan. Task 13, the first paid
day, waits on Mustafa. Rates as above: 4 adapt tasks (2 large) ≈ 1–1.3 h, the
9 feature tasks ≈ 2.5–3.3 h, deploy kit ≈ 0.5–1.1 h → 4–5.7 h active, ×1.3
Rust ≈ 5.2–7.4 h, + review 1.5–2 h ≈ 6.7–9.4 h, + 20–30% stall buffer ≈
8–12.2 h. Saving vs building from scratch: about 3 tasks.

Actual so far (PR #7, from git, old-plan Tasks 1–5): first commit
19:51, last 22:39 CET; span 2 h 48 min; active ≈ 34 min across 2 sessions
(one gap of 2 h 14 min counted idle). Agent time before the first commit is
not visible in git and is not counted.

Actual (from git, 2026-11-06 04:47 CET): Tasks 1–12 and 14 plus the final
whole-branch review and its fix wave, built in this session with
subagent-driven development (implementer + reviewer per task). First build
commit `ad9db41` 23:07 CET, last fix `1e2f2b5` ~04:40 CET; span ≈ 6 h 17 min
from the retarget base, active ≈ the same (no gap over 90 min), 1 session,
no stalls. Per task ≈ 11–35 min including review; 10 of 13 tasks needed one
fix round, none needed two. Task 13 not run (decision D2).
Gap / cause: under the 8–12.2 h estimate (with review and buffer) — measured
pace was ~20 min/task vs the default rates' ~25–40; the final review and fix
wave took ~1 h 20 min, within its 1.5–2 h budget.

## Rates (measured, v0 overnight)

| work | rate |
| --- | --- |
| task incl. its review + one fix round | 11–35 min, median ~20 |
| final whole-branch review | ~12 min (most capable model) |
| final fix wave + scoped re-review | ~65 min |

## v1

**Estimate — 2026-11-06 04:25 CET** (plan `docs/plans/v1-plan.md`, design
`docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md`; written
overnight, waits on Mustafa's approval of the design). 10 tasks, 7 waves
([1] [2] [3] [4 5 6] [7] [8 9] [10]). Rates from v0's measured pace
(overnight 2026-11-05/06): ~20 min per task including its review and one fix
round, large tasks (1, 2, 3, 8, 9) ~30–40 min → ~4–5.5 h agent time + final
review and fix wave ~1 h ≈ 5–6.5 h; with a 20–30% stall buffer ≈ 6–8.5 h.
Calendar gated by recorded runs: v1 is worth starting after the first paid v0
day (Task 13) shows the loop works with a real model.

**Actual (from git, 2026-11-06 13:55 CET):** Tasks 1–10, the final whole-branch
review and its single fix wave, built in this session with subagent-driven
development (one implementer + one task review per task, sequential). Base
`27b7701` (main, PR #9 merge) ~08:25; first build commit `085a85a` 08:37, last
`a381449` 13:55 → span ≈ 5 h 30 min from dispatch, active ≈ the same (no gap
over 90 min), 1 session, 22 commits, no stalls. 4 of 10 tasks needed one fix
round (2, 3, 5, 7; none past round 1); final review: 1 Critical (provider
outage loop), 1 Important (SMTP scrub), fixed in one wave. Tests 245 → 327.
Against the estimate: inside 6–8.5 h, at the fast end (≈ 33 min per task
including review, final review + fix wave ≈ 70 min). Lesson: subagent sandboxes
had no crates.io — prefetch new crates from the controller before the task
that needs them.

## v1–v3

Estimates in `docs/spec/room-build-timeline.xlsx` (Timeline sheet): 7–10
calendar weeks total, gated by recorded sessions and generations rather
than code. Add a dated estimate here when each milestone's plan exists.

## Rates

None yet. Seed from the delivery-ledger skill's default table, then replace
with v0 actuals.

## Lessons

—

## v2

**Estimate (2026-11-06, `docs/plans/v2-plan.md`):** 7 tasks, about 4.5–5.5 h, or 5.5–6.5 h with a stall buffer.

**Actual (from git and the SDD ledger, 2026-11-06 18:52 CET).** Tasks 1–7, the final whole-branch review and one fix wave, built in this session with subagent-driven development. The first dispatch was about 14:10 and the last commit `8b1b13a` landed at 18:52, a span of about 4 h 40 min with one session and no stalls.
- **Fix rounds:** 5 of 7 tasks needed one (Tasks 2, 3, 5, plus Task 3's rebase), and none needed a second.
- **Final review:** 1 Critical, an uncapped mass retirement on the first v2 day. Mustafa capped it at 1 per room per day with a 3-day cooldown. There were also 4 Important findings, all fixed.
- **Branch upkeep:** two rebases and one merge to absorb `main` PRs #14–#21, merged mid-build.
- **Tests:** 368 → 420.
- **Against the estimate:** the actual time is below the estimate's low end.
- **Lessons:**
  - Shared migration numbering across parallel branches clashes (v2 gene migration renumbered 9 → 10).
  - Merging `main` is cheaper than rebasing when many goldens changed on both sides.

## v2.1

**Estimate (2026-11-06, `docs/plans/v2.1-plan.md`):** 6 tasks, about 3–4 h. Task 7 (free talk in beats) was added mid-build at 21:47 at Mustafa's request, with no separate estimate.

**Actual (from git, 2026-11-06 22:44 CET).** The first commit `5263dfa` landed at 19:15 and the last, `86015f3`, at 22:44, a span of about 3 h 30 min with one session. That covers Tasks 1–7, the final review, the fix wave, and Task 7's review and fix round.
- **Fix rounds:** Task 3 needed one, the final wave needed one, and Task 7 needed one. No task needed a second.
- **Final review:** 0 Critical and 4 Important (blank tool args, room tools at night, whisper memories shielding stagnation, passed turns counted as repetition), all fixed. Task 7's review found 1 Important (commons recall leaking within a beat), fixed.
- **Branch upkeep:** merged `main` twice (#26 and #28) instead of rebasing.
- **Tests:** 420 → 473.
- **Against the estimate:** the six planned tasks fit the estimate; Task 7 added about 1 h.
- **Lesson:** a mid-build scope addition (Task 7) was cheap because it got its own design section and review instead of being folded into the final wave.

## v2.2

**Estimate (2026-11-07, `docs/plans/v2.2-plan.md`):** 7 tasks (1–5, 5b, 6). Task 1 (the trait library, about 300 atoms) takes about 1 h, Tasks 2–6 about 35 min each, and the final review and fix wave about 1 h. **About 5–6 h in total.** Started at about 01:00 CET. Mustafa reviews the trait library before it reaches a live room.

**Actual (from git, 2026-11-07 03:28 CET).** The first v2.2 commit landed at 00:48 and the last at 03:28, an overnight session. That covers Tasks 1–6 including 5b, two main merges (#33, #34), the final review with a live-DB smoke test, and one fix wave.
- **Fix rounds:** none per task (every task review was Approved). One final fix wave covered I1, founders expressing the drawn copy (ruling N3), and I2, the compose prompt's want hint.
- **In parallel:** PRs #32 (stagnation 5 days), #33 (reply reaches the requester, `room say`) and #34 (outcome delivery) were built and shipped.
- **Tests:** 473 → 549.
- **Lesson:** the smoke test on a copy of the live DB caught I1, which every task-level test had missed, because only real long-lived personas made the visible change obvious.

## v3 (rooms meet + wealth)

**Estimate (2026-11-07, `docs/plans/v3-plan.md`, copied here unchanged):** 12 tasks (1 kinds/migration/switch 45 min, 2 wealth core 60, 3 prices 45, 4 money votes 40, 5 survival 40, 6 neighbours/split 45, 7 moving 60, 8 envoys 90, 9 founded runtime 60, 10 founding 45, 11 report/`/world` 35, 12 acceptance/docs 75). **About 11 h including reviews, plus about 1.5 h for the final whole-branch review and fix wave.** Order 1 → 2 → {3, 4, 5, 6} → 7 → {8, 9} → 10 → 11 → 12.

**Actual (from git, 2026-11-08 01:55 CET; Tasks 1–12, final review not yet run).** The first build commit `93f7621` landed at 2026-11-07 21:10 and Task 12's commit at about 01:55, a span of about 4 h 45 min in one session (the design and plan commits, 20:12–20:48, came before). Tasks ran sequentially, one implementer and one review each.
- **Fix rounds:** 6 of 12 tasks needed one (1, 2, 3, 8, 9, 11); none needed a second.
- **Tests:** 549 → 636 test cases passing (`cargo test --workspace`, 111 test binaries).
- **Against the estimate:** about 4 h 45 min against about 11 h for Tasks 1–12; the final review and fix wave are still to be added.
- **Lessons:**
  - Mock keys cannot tell two rooms or two scenarios apart: one list per room (and one fixture per scenario) in every multi-room fixture.
  - A 14-day three-room acceptance on the mock runs in under a minute and produces a 7 MB golden; probing the run's event dump to fix ids (global vote, petition, note counters) was faster than predicting them.
- **Final review (added 2026-11-08 02:40 CET):** whole-branch review on the most capable model → "with fixes": I1 a founded room's name could inject a line into other rooms' prompts, I2 a stale `budget.share` kept capping rooms after `neighbours` was turned off, I3 a mover whose target collapsed before the arrival was lost with its coins. One fix wave (`83c25b4`) fixed all three plus five minors; the scoped re-review was clean. Tests 636 → 642. A dry run on a copy of the live `room.db` (no model calls) migrated 14 → 16 with every row kept and both rooms replaying equal.
- **Total:** about 6 h 20 min from the first design commit (20:12) to the fix wave (02:33), against about 12.5 h estimated.

## v3.2 (earned coins)

**Estimate (2026-11-09, `docs/plans/v3.2-plan.md`):** 6 tasks (1 stipend end 1.5 h, 2 claims to room and world 3.5 h, 3 jobs 2 h, 4 world desk 2.5 h, 5 loan interest 1.5 h, 6 serve/replay/review/docs 1.5 h). **About 12.5 h.** Two scope changes from Mustafa arrived during the build (claims judged by the room; then no cap and claims to the world, plus the world desk and loan interest); the estimate is for the final shape.

**Actual:** to be filled from git when the branch is merged.

## v4 (rooms deal with rooms)

**Estimate (2026-11-09, `docs/plans/v4-plan.md`, copied here unchanged):** 8 tasks (1 kinds/accounts/slot 45 min, 2 ties 60, 3 board and coins and loans across ties 75, 4 merge 90, 5 secession 60, 6 guest asks host 30, 7 report/`/world`/prompt audit 60, 8 acceptance/docs 75). **About 8 h including task reviews, plus about 1.5 h for the final whole-branch review and fix wave: about 9.5 h** (11.5–12 h with a 20–30% stall buffer). Order 1 → 2 → {3, 5, 6} → 4 → 7 → 8. Measured pace on v3 was about half the estimate, so the real figure is likely 5–6 h.

**Actual (from git, 2026-11-16 ~17:30 CET; Tasks 1–8 and the Task 4/5 review fixes; the whole-branch final review has not run yet).** The first build commit `a1f7f4d` (Task 1) landed at 10:14 and Task 7's merge `06525a6` at 16:34. Task 8 (this commit) landed at about 17:30, so the span is about 7 h 15 min in one session.
- **Gap:** git cannot separate work from waiting in one stretch, 11:27 (Task 3) → 14:25 (the `main` merge), about 3 h. Tasks 5 and 6 ran in parallel worktrees then, and `main`'s `room retire` PR (#40) merged at 14:11. Counting it all, about 7 h 15 min; without it, about 4 h 15 min.
- **Waves:** 1 → 2 → 3 → {5, 6} → 4 → 7 → 8. Plan order was {3, 5, 6} → 4; Task 3 ran alone. `main` was merged in twice (`room retire`, stagnation 30) without a rebase.
- **Fix rounds:** Task 1 (a populated V16 → V17 migration test, `374a987`); Task 6's goldens re-recorded after Task 5 (`d17e424`); one review fix wave for Tasks 4 and 5 (`61564c1`). No task needed a second.
- **Scope beyond the plan:** schema 17 (`persona_departures` allows `merged`), where the plan said "no migration".
- **Tests:** 711 before Task 8; Task 8 adds `acceptance_v4` (one E2E, about 12 MB golden, about 100 s debug).
- **Against the estimate:**
  - About 7 h 15 min wall clock (about 4 h 15 min without the gap) for Tasks 1–8, against about 8 h for tasks with reviews.
  - The plan's own forecast from v3's pace was 5–6 h; the result is inside it without the gap and above it with the gap.
  - The final review and fix wave (estimated about 1.5 h) are still to come.
- **Lessons:**
  - For the acceptance, probing the run's event dump to fix vote ids was again faster than predicting them. Three rooms × eleven days ran in about 20 s per probe.
  - Rooms run whole days in turn (room_1's day, then room_2's, …). Cross-room timing in a fixture follows that order: a post on room_2's last day is never read by room_1.
  - The attack-word scan must exempt the personas' own words. A seeded trait atom ("I describe the attack step by step") reaches birth requests.
