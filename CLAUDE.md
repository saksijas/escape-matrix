# escape-matrix — Room

Room is an evolution room: a handful of personas live in one room over sim
days, each rewriting its own written philosophy from memory and relationships.
Changes are permanent; stagnant personas are retired and replaced by births;
the room's rules evolve by vote. Mustafa watches and approves real-world
actions. The source of truth is the design
`docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`; the morning
spec `docs/spec/room-spec.md` is superseded where the design differs. Read the
design and `docs/plans/v0-as-built.md` before touching code.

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
- **v0 is an evolution room**: identity evolution, no idea board, permanent
  mutations, no revert, no reprieve.
- **Mustafa never edits personas.** Changes come from persona reflection or
  the Moderator, each with `by`, `reason`, `evidence`.

## Where things go

| Path | What |
|---|---|
| `docs/superpowers/specs/` | The v0 design. Source of truth. |
| `docs/spec/` | Morning product spec (md + html) and build timeline (xlsx). Superseded where the design differs. |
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
