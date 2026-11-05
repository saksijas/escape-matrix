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
