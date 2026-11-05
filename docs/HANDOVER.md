# Handover — 2026-11-05

## State

- **Code:** PR #7's foundation (workspace, event envelope, SQLite store with
  append-only triggers and replay, model router with hard caps, mock, seeds,
  prompt builder) is in; retargeting it to the evolution room is in progress
  (`docs/plans/v0-plan.md` Tasks 1–4; Task 1 done). Source of truth:
  `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`.
- **Decisions fixed:** Rust; v0 headless (no UI); record everything
  append-only in SQLite + JSON exports; outer sandbox enforced in code;
  Mustafa never edits personas. See `CLAUDE.md`.
- **Timeline:** `docs/spec/room-build-timeline.xlsx` — ~4–7 agent-weeks of
  build over ~7–10 calendar weeks; v1–v3 gated by recorded sessions.
- **v0 plan:** `docs/plans/v0-plan.md`, 12 tasks with dependencies.
- **Ledger:** `docs/ledger.md` has the v0 estimate.

## Next agent: start here

1. Open the repo in Claude Code and accept the workspace trust prompt (needed
   for the marketplaces in `.claude/settings.json` to register). Run
   `/plugin` and check every entry in `enabledPlugins` installed.
2. Read the design, `docs/superpowers/specs/2026-11-05-escape-matrix-mvp-design.md`
   (source of truth), and `docs/plans/v0-as-built.md` (the real interfaces,
   including the "Retarget" sections), then `CLAUDE.md` and `AGENTS.md`.
3. Run `docs/plans/v0-plan.md` via superpowers subagent-driven development.
   Tasks 1–4 retarget PR #7's code to the evolution room; Tasks 5–14 build
   on top.
4. Ask Mustafa before any call to a paid API outside tests, and for the
   first real run's model choice and cap.

## Plugins and skills

`.claude/settings.json` registers three marketplaces and enables:

| Marketplace | Plugins |
|---|---|
| `superpowers-marketplace` (obra/superpowers-marketplace) | `superpowers` (same as harness-app) |
| `anthropic-agent-skills` (anthropics/skills) | `document-skills` (xlsx/docx/pptx/pdf), `example-skills` |
| `claude-plugins-official` (anthropics/claude-plugins-official) | `rust-analyzer-lsp`, `feature-dev`, `code-review`, `pr-review-toolkit`, `commit-commands`, `security-guidance`, `hookify`, `plugin-dev`, `agent-sdk-dev`, `frontend-design` |

Project skills (also mirrored in `.agents/skills/` for non-Claude agents):
- `delivery-ledger` — copied from harness-app; estimates, progress, actuals.
- `room-event-log` — new; the record-everything checklist.

**Verify on first open:** plugin names in the official catalog change; if
`/plugin` says one isn't found, look it up in its Discover tab and fix the
name in `.claude/settings.json` (or drop it). The claude.ai artifact skills
(artifact design/capabilities) aren't installable per repo — they reach
Claude Code as synced plugins from Mustafa's claude.ai account when
`syncClaudeAiPlugins` is on (the default).

## Open items

- Repo not pushed yet: local commit only (GitHub wasn't linked in the
  session that wrote this). Push with `git push -u origin main`.
- If the GitHub repo already has commits, run
  `git pull --rebase origin main` first and resolve.
- `crew` integration (`room.*` metrics) is v3; nothing to do now.
