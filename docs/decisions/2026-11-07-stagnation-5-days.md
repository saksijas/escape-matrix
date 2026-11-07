# Stagnation after 5 days, not 3 (2026-11-07)

Decided by Mustafa on 2026-11-07, for every room.

## Why

The `stagnation` rule (`{rewrite_delta_lt, memory_novelty_lt, days}`)
nominates a persona for the supervisor's judgement after `days` days
without rewriting its philosophy. With `days` 3 a newborn could be judged
on its third day alive, and one bonded child was retired at 3 days old.

## What changes

- **New rooms.** The day-1 seed of `stagnation.days` and of the
  `stagnation_days` scalar is 5: `[persona] stagnation_days` defaults to 5
  (`crates/room-core/src/config.rs`, `room.toml.example`). A persona has
  no vitality on its birth day, so one born on day d is nominated on day
  d + 5 at the earliest (it was d + 3).
- **Live rooms, once.** At start or resume, right after the v2 default
  switch (ruling V-R12), `rules::stagnation_5_days`
  (`crates/room-engine/src/rules.rs`) looks at the room's current
  `stagnation` rule. If `days` is 3, it records one `rule.applied`:
  - actor `system/rules`, by `{system, rules, stagnation_5_days}`, reason
    "5 days instead of 3, Mustafa 2026-11-07";
  - `from_version` the current version, `to_version` that + 1;
  - the current value with `days` set to 5 and every other field kept (a
    room that voted `memory_novelty_lt` 0.5 keeps 0.5).

  The `stagnation_days` scalar follows through the usual window mirror
  (`{system, rules, mirror}`, caused by the switch), so the two stay one
  number.
- **Exactly once.** No switch if any earlier `stagnation` version was made
  via `stagnation_5_days`, so a room whose personas vote `days` back to 3
  keeps their vote. No switch if `days` is anything other than 3.
- **Prompts and report.** The rules table shows the new value the way it
  shows every rule. Nothing else changes.

## Not changed

The live `room.toml` needs no edit: an explicit `stagnation_days = 3`
there only affects rooms started later, and those are switched at their
first resume like any other room on 3 days.

## Tests

`crates/room-e2e/tests/stagnation_five.rs`:
`stagnation_switches_to_five_days_once`,
`voted_stagnation_keeps_other_fields`, `voted_back_to_three_is_kept`,
`persona_not_nominated_before_day_five`.
