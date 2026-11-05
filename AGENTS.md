# Agent instructions

Applies to every coding agent working in this repo (Claude Code, Codex, others).
Adapted from saksijas/harness-app.

## Build and check

- `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test --workspace` must pass before every commit.
- Prefer `cargo check` in the edit loop; full `cargo test` before committing.

## Testing

- Never write unit tests after you write code.
- Highly prefer E2E tests as the main testing mechanism. An E2E test runs the
  real round loop against a throwaway `room.db` with a **mock model provider**
  (deterministic canned responses) and fakes only at external boundaries
  (LLM providers, web search, clock).
- Every E2E scenario writes a deterministic artifact under
  `tests/e2e/artifacts/*.e2e.json` (normally the session's `events.jsonl`
  with ids/timestamps normalised) and compares it with the committed file.
  `ROOM_UPDATE_ARTIFACTS=1` rewrites artifacts after an intended change.
- The v0 acceptance test (spec §17) is mandatory: rebuild every projection
  from `events.jsonl` and compare byte-for-byte with the live tables.
- If you must test a component in isolation, first write down all the ways
  it could fail, then write the code.
- No test may call a real provider or spend money. Live tests, if any, go in
  `tests/live/` behind `ROOM_LIVE=1` and are never run by agents.

## Decisions you make yourself

Default rule: when a choice can be undone, sits inside the brief and has a
repo convention or an obvious safest option, make it, record it under
**Decisions** in your report, and carry on. Do not ask.

- Crate choice between two equivalent options (`sqlx` vs `rusqlite`, `ulid`
  vs `uuid v7`): pick one, name why, keep it behind a trait.
- A review finding outside the brief: fix it if your change caused it or the
  fix is small and in files you already touch; otherwise record it as a
  follow-up (file, risk, suggested fix).

Ask only to change what the spec says, for security or data-loss risk, an
irreversible step, money (anything that calls a paid API outside tests), or
wording/persona taste. Every question carries your recommended option and
what you will do if nobody answers.

## Hard rules

- Never put a secret in a prompt, a table, an export, a log or a fixture.
- Never `UPDATE`/`DELETE` a history table. Add a migration with a trigger
  that rejects it instead.
- Never let agent-controlled code reach the approval gateway's "approve"
  path, the kill switch, spend caps or `room.toml`.
- Never build UI in v0.

## Parallel execution (milestone builds)

- Run every task whose dependencies have merged at once, each in its own
  worktree (`git worktree add .worktrees/<task>`).
- Fence shared-file edits (`// v0 Task <n>`) so merges stay mechanical.
- Update `docs/ledger.md` when a milestone starts (estimate) and ends
  (actual from git timestamps), per the delivery-ledger skill.
