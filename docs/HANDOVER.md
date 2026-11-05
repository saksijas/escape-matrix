# Handover — 2026-11-05

## State

- **Spec complete**, no code. `docs/spec/room-spec.md` is the source of truth
  (HTML twin beside it; keep both in sync when the spec changes).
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
   `/plugin` and check every entry in `enabledPlugins` installed; install any
   that report "not installed" with
   `claude plugin install <name>@<marketplace> --scope project`.
2. Read `CLAUDE.md`, `AGENTS.md`, spec §2, §13, §15, §17, then
   `docs/plans/v0-plan.md`.
3. Use superpowers: the plan already exists, so go straight to
   subagent-driven development. Wave 1 = Task 1; wave 2 = Task 2;
   wave 3 = Tasks 3 and 5 in parallel; and so on per the ledger.
4. Do the compressed first run (3 personas, 5 rounds, cheap model, $5 cap)
   as soon as Task 8 lands; record findings in `docs/ledger.md` lessons.
5. Ask Mustafa before any call to a paid API outside tests, and for the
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
