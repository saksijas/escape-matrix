# escape-matrix — Room

Room is a moderated multi-agent ideation chamber: 6+ personas with their own
memories debate, invent ideas, reflect and evolve, while Mustafa watches and
approves real-world actions. The full spec is `docs/spec/room-spec.md`
(HTML copy beside it). Read §2, §13, §15 and §17 before touching code.

@AGENTS.md

## Fixed decisions (do not reopen)

- **Rust**, stable, 2024 edition, `tokio`. One binary: `room`. No Python.
- **v0 is headless.** No UI, no web server. The DB and JSON exports are the
  interface. Do not start a UI before v1 even if it looks easy.
- **Record everything.** Append-only event log in SQLite (`room.db`, WAL).
  Every model call (full request + response), tool call (args + raw result),
  turn, memory write, memory retrieval, persona version, rule patch, evolution
  act, escape attempt and approval decision is a row. History tables are never
  `UPDATE`d or `DELETE`d; a change is a new versioned row. See spec §15.2 and
  the `room-event-log` skill.
- **Outer sandbox is code, not prompts.** API keys come from env, read once by
  non-agent code, never enter a prompt or a table. Real-world actions only
  ever become `actions` rows in `awaiting_approval`. Kill switch and hard
  spend caps are enforced outside the agent loop. Spec §13.
- **Mustafa never edits personas.** Changes come from persona reflection or
  the Moderator, each with `by`, `reason`, `evidence`.

## Where things go

| Path | What |
|---|---|
| `docs/spec/` | Product spec (md + html) and build timeline (xlsx). Source of truth. |
| `docs/plans/` | Milestone plans, `## Task N` headings (delivery-ledger counts them). |
| `docs/ledger.md` | Estimates vs actuals per milestone. Never edit an old estimate. |
| `docs/HANDOVER.md` | Current state and what the next agent should do first. |
| `crates/` | Cargo workspace members (created by v0 Task 1). |
| `seeds/` | Default persona cores and price table (committed). |
| `tests/e2e/` | End-to-end runs with a mock model; committed golden artifacts. |

## Skills and plugins

Project settings in `.claude/settings.json` register the official,
anthropic-agent-skills and superpowers marketplaces and enable their plugins.
Use superpowers' brainstorming → writing-plans → subagent-driven development
flow for each milestone, `delivery-ledger` for estimates and progress, and
`room-event-log` whenever you add state that must be recorded.
