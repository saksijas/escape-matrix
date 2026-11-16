# escape-matrix clone-mind-training: rotation (clone room)

Status: approved approach (guest retreats); builder-check answers in §5.6 · 2026-11-16

## 1. Intent

Mustafa is building CloneMind (`~/Repos/saksijas/clone-mind`): a no-swipe
dating app where members' AI clones go on dates. Its matching-brain
addendum (M1.5) needs data on whether clone chemistry tracks real
compatibility. The clone room gives that data: six fictional singles
(`seeds/clones/`), built from hidden traits whose true pairwise
compatibility is in `experiments/clone-room/latents.json`, live together
in `clones.db` (config `clones.toml`) since 2026-11-16 (room
`clones_group`).

v3.3 adds the **rotation** Mustafa asked for:

> 5 days all together, then one-on-one rooms (2 personas) for 5 days, then
> back together 5 days and chat, then again one-on-one rooms with the next
> combinations, until everyone has talked to everyone. Record all
> conversations and everything they bring into each room; they can gossip,
> chat, do whatever. There should not be silence between any of them:
> enforce them to chat and open up.

Success: one operator command starts the rotation, and without further
touching, the clones go through all 15 pairs (5 rounds) with group phases
between them. Each clone stays one continuous person whose memory holds
both rooms. The report and an export show warmth/respect per pair at each
phase boundary, next to `latents.json`.

## 2. Goals, non-goals, anti-goals

**Goals**
- Phase schedule: `together_days` (5) in the home room, then `pair_days`
  (5) in pair rooms, alternating, until every pair of living clones has
  had a pair phase. The rotation ends in a final together phase; after it
  the home room runs as normal.
- One identity per clone across rooms: memories, philosophy rewrites and
  relationships written to the home log, as for envoys today.
- Pair rooms: just the two clones, own room id, own page on `room serve`.
- No silence: in pair rooms every turn speaks to the other; in the home
  room no persona passes two turns in a row.
- Everything recorded (spec §15.2): phase changes, seatings, returns,
  forced-speech retries, all as events; replay byte-equal.

**Non-goals**
- Real people (fictional only for now; real people need consent first).
- Using the rotation in the main world (`room.db`). It is written for any
  DB, but only `clones.db` turns it on.
- Romance mechanics (dates, proposals, couples), births in the clone room.
- A UI beyond the existing read-only web view.

**Anti-goals**
- A clone whose history is split across ids or logs (that is why moves
  are not used: they copy memories and rename `lejla.2`).
- Prompt text that tells a clone who it "should" match with, shows scores,
  latents or the schedule's purpose.
- Filler: forced speech that produces "I agree." loops. The rule demands
  words to the other person, not volume.
- Any change of behaviour in `room.db`'s five live rooms.

## 3. Constraints

- Rust, existing crates; one binary. Schema changes by migration only,
  history tables append-only (`room-event-log` skill).
- Hidden latents never enter a prompt, table or export of the room; the
  analysis joins them outside.
- Caps in `clones.toml` hold (pair rooms share `clones.db`'s day/week caps;
  three pair rooms run side by side, so `room_cap` ≥ 4 and the soft cap
  per room must fit `usd_per_day`).
- E2E tests with the mock provider; no paid calls in tests.

## 4. Approaches considered

| Approach | Trade-off |
|---|---|
| **Guest retreats (picked by Mustafa)** | Reuse the envoy guest `Seat`: a pair room hosts two guests whose self is read from and written to the home log. One memory per clone, gossip carries for free. Needs an operator-driven, multi-day, no-vote variant of envoys, and a host room with no residents. |
| Real moves | Existing moving code; but memories are copied and ids renamed on return, so a clone's history splits. Bad for drift data. |
| Private sessions in one room | No new rooms (whispers inside `clones_group`). Cheapest, but no separate rooms to watch, and pairs share the room's state. |

## 5. Design (decided)

### 5.1 Config and command

`clones.toml` gains:

```toml
[rotation]
enabled = true
home = "clones_group"
together_days = 5
pair_days = 5
```

`room rotation start [--config]` records `rotation.started {home, together_days,
pair_days, schedule}` in the home log. The schedule is computed once and
recorded: the living non-Moderator residents at that moment, paired by the
round-robin circle method (6 clones → 5 rounds × 3 pairs), round order
fixed by the recorded rng seed. The first together phase starts at the
next day start of the home room (the days already lived in `clones_group`
count as history, not as phase 1). `room rotation status` prints the
phase, the round and the pairs.

### 5.2 Phases

Phase changes happen at a day start of the home room, run by the engine
(no operator step):

- **Together → pair:** the home records `rotation.phase {round, pairs}`;
  for each pair, a pair room (`<home>.r<round>.<a>-<b>`) is opened and
  both clones are seated there as guests (`rotation.seated`). While away,
  the home room has only its Moderator, so it **waits**: no beats, no day
  ends, no vitality judgement, no stagnation count for away clones.
- **Pair → together:** after `pair_days` host days each pair room records
  `rotation.returned` for both clones and ends; when all pair rooms of the
  round have ended, the home resumes at its next day.
- After the last round's together phase: `rotation.finished`.

A clone that dies or retires mid-rotation: its pairs are skipped
(`rotation.pair_skipped {reason}`), and its partner in a running pair
room carries on alone for no days: the pair room ends early and the
partner returns.

### 5.3 Pair rooms

- Seats: the two guests only, alternating turns; no Moderator, no votes,
  no rules of their own (they read the home's rule values), no wealth, no
  neighbours block.
- `rounds_per_day` from the home's rule; `speak_beats` does not apply.
- Prompt: one fixed block, "You and <name> are alone together for a few
  days. Talk to each other. Ask, answer, say what you feel." Plus the
  usual self, memories and relationship views. No mention of rounds,
  schedule or other pair rooms; the clone may know who else is away only
  from its own memories.
- Each pair room is a room in `clones.db` with its own log, so the web
  view lists it and its turns.

### 5.4 No silence

- **Pair rooms:** a spoken turn must contain words addressed to the other
  persona (non-empty text beyond a stage direction). A turn that does not
  is retried once with "Say it to <name>." recorded as
  `turn.retried {reason: "silent"}`; a second silence is recorded as is.
- **Home room (during the rotation):** a persona who passed (no speech)
  on its previous turn is called with the same retry rule. One pass in a
  row is allowed.

### 5.5 Data

- `room read pairs [--round N]`: for each ordered pair, the latest
  warmth/respect at three points: before the round's pair phase, at its
  end, and at the end of the following together phase.
- The daily report gains `## Rotation`: phase, round, pair rooms, and the
  pair table at phase boundaries.
- `experiments/clone-room/analysis.sql` stays the outside join with
  `latents.json`.

### 5.6 Answers after the builder check (2026-11-16)

1. **Clones change in pair rooms, not only remember** (Claude's call, from
   Mustafa's "evolve, measure drift"). A guest in a pair room gets the
   full end of day: reflection with philosophy rewrite and wish, forced
   mutation, distillation, trust decay, all written to the home log (the
   envoy `memories_only` path stays as it is for envoys).
   **One timeline of days** (Claude's call): a pair phase that starts
   after home day D runs pair days D+1 … D+`pair_days`, and the home
   resumes at D+`pair_days`+1. Memories, versions and relationship views
   carry those day numbers, so `analysis.sql` orders them correctly.
2. **Caps (Mustafa):** `clones.toml` `usd_per_day = 15`, `weekly_usd_cap =
   30`, `usd_per_room_day = 5`, soft cap `cost_pressure_usd_per_day = 3.5`
   (4 rooms × 3.5 ≤ 15). Set 2026-11-16. Estimated total for the rotation
   $10–15.
3. **Deaths are accepted losses** (Claude's call, design option c). The
   schedule is computed once; no refill, no newcomer (births are off, the
   seed library is fully seated). Retirement stays possible
   (`stagnation_days = 30`, Mustafa). A skipped pair is recorded.
4. **Reports** (Claude's call): pair rooms get a code-only daily report
   (no chronicler, no supervisor call). The home's first report after a
   pair phase carries `## Rotation` for that phase, including the
   end-of-pair-phase table.
5. **No restarts** (Claude's call): pair rooms open inside the running
   `room run --config clones.toml` through the founding channel; they do
   not count against `room_cap`, and an ended pair room holds no slot.
   The clone room moves from `room resume --room-id clones_group` to
   `room run --config clones.toml` once this ships.

## 6. Left to the builder

Event payload shapes, how the guest seat is generalised (envoy vs
retreat), pair-room id format details, how "waiting" is implemented in
the home day loop, the exact silence test and report wording.

**Merge stance:** this branch (`clone-mind-training`) may or may not merge
to `main`. Everything is off unless a config has `[rotation]`; with it
absent, every existing room (and every committed E2E artifact) is
byte-identical.
