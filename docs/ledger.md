# Room delivery ledger

Kept per the `delivery-ledger` skill. Never edit an estimate; add a dated
line under it. Actuals come from git timestamps, not memory.

## Progress

| Milestone | Tasks | Done | Status |
|---|---|---|---|
| v0 — one room evolves (evolution room) | 15 | 0 | planned |
| v1 — reflection, trials, escape log, replay | (not planned yet, ~8) | 0 | — |
| v2 — clone/spawn, split/merge, fitness, first UI | (not planned yet, ~12) | 0 | — |
| v3 — elections, tournaments, meta-evolution, full UI | (not planned yet, ~14) | 0 | — |

Total ≈ 0% (tasks done / tasks planned; later milestones are guesses).

## v0

**Estimate — 2026-11-05 19:40 CET** (from `docs/spec/room-build-timeline.xlsx`):
12 tasks, ~4 waves (1 → 2 → {3,5} → {4,6,7} → 8 → {9,10,11} → 12).
Agent build 2–4 days Python-equivalent, Rust-adjusted ×1.3 → 2.6–5.2 days;
calendar ~1 week including first real session and prompt fixes.
Add a 20–30% stall buffer for unattended runs.

**Re-estimate — 2026-11-05 22:28 CET** (scope changed: v0 is now the evolution
room in `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`; plan
rewritten in `docs/plans/v0-plan.md`). 15 tasks, 12 waves
([1] [2] [3 5] [4 6] [7] [8] [9] [10 11] [12] [13] [14] [15]). Rates from the
skill defaults (no project rates yet): 9 small/medium tasks × 10–15 min +
5 large (3, 7, 8, 12, 14) × 20–25 min ≈ 3.2–4.3 h active, ×1.3 Rust overhead ≈
4.2–5.6 h; + final review and fix round 1.5–2 h ≈ 5.7–7.6 h; with a 20–30%
stall buffer ≈ 6.8–9.9 h. Task 15 (first paid day) waits on Mustafa and is
not in the hours. The old 12-task estimate above stays as recorded.

Actual: —
Gap / cause: —

## v1–v3

Estimates in `docs/spec/room-build-timeline.xlsx` (Timeline sheet): 7–10
calendar weeks total, gated by recorded sessions and generations rather
than code. Add a dated estimate here when each milestone's plan exists.

## Rates

None yet. Seed from the delivery-ledger skill's default table, then replace
with v0 actuals.

## Lessons

—
