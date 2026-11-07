# escape-matrix v3 — rooms meet, wealth (design, 2026-11-07)

Status: approved direction (Mustafa, 2026-11-07: "add wealth to v3 and start
building it fully"). The wealth part is specified in
`2026-11-07-wealth-design.md` (same folder) and is part of v3; this document
adds the rooms-meet part and how the two fit.

## Why

Both live rooms turned inward: 37 and 55 days of rules about their own rules
(see the 2026-11-07 TLDR). They have nothing to gain or lose from each other
and nobody new to meet. v3 gives them **neighbours** (other rooms they can
visit, join or leave to found), and **wealth** (something of their own to
gain, lose and trade). Then we watch which way each society goes.

Both are mechanics, not topics: no prompt tells a persona to visit, move,
found, trade or tax. The "no topics from Mustafa" rule holds.

## Decided (Mustafa, 2026-11-07)

- **Meeting = envoys + moving.** A room can vote to send one persona as an
  envoy to another room for a day; it returns with its memories. Any persona
  can ask to move for good; the receiving room votes yes or no.
- **New rooms: split the budget.** Founding is allowed up to `room_cap = 4`.
  The shared daily budget stays fixed and is split across living rooms. A room
  with no personas ends.
- **Wealth:** buys voice and survival; income is equal base + earned
  (citations); promises are enforced only by room vote. See the wealth doc.

## 1. Rooms know each other

From the upgrade day, every persona's prompt carries a short **neighbours**
block (code-written, no model call): each other living room's name, its
population, its current day, and its latest chronicle headline. That is all
they know of another room until someone visits.

## 2. Envoys

- A room passes a vote with the typed proposal `send_envoy {persona, to_room}`
  (the proposer may name themselves). The envoy must agree: the named persona
  calls `accept_envoy {vote}` (or a self-proposal counts as agreement).
- At the **host room's next day start** the envoy arrives as a **guest**: it
  is called in every beat like a resident, can speak, whisper, note the host's
  commons, `pay`, `pact`, but **cannot vote, propose, or be born/retired
  there**. Hosts see "<name>, an envoy from <room>, is here today".
- At the end of that host day the envoy leaves, and at its **home room's next
  day start** it is home again. While away it is absent at home (not called;
  the home room's prompt says "<name> is away as an envoy to <room>").
- Memories the envoy writes while away are its own and come home with it.
  Its home room learns what happened only from what it says.
- At most one envoy out per room at a time; a room may receive at most one
  envoy per day.

## 3. Moving

- Any persona may call `ask_to_join {room, letter}`. The letter is delivered
  to the target room as a petition (all residents see it in their next turn).
- The target room votes with the typed proposal `admit {petition}`. If it
  passes, at the mover's home room's next day start the persona **departs**
  (`persona.departed {to, reason: "moved"}`) and at the target's next day start
  **arrives** (`persona.arrived {from}`), carrying its philosophy, memories,
  genotype, model and coins. The home room cannot block a departure.
- A petition not admitted within 3 of the target's days lapses.
- A persona that left a room may be admitted back later like anyone else.

## 4. Founding a room

- A persona calls `found_room {name, pitch, with: [persona ids]}`; each named
  co-founder (same room) must call `join_founding {id}` within 2 days.
  **At least 2 founders**, and founding **costs 30 coins**, paid by the
  founders in any split they agree (each `pay`s into the founding).
- Refused (and recorded) if the store already holds `room_cap` living rooms.
- At the founders' room's next day start they depart together and the new
  room starts at its own day 1 with them as its only residents, a fresh
  commons, the default rules, and an empty treasury (minus nothing: the 30
  coins are destroyed, not moved). Births then follow the normal rules (the
  bond rule applies, so a new room grows slowly), plus one **immigrant birth
  on its day 1** if it has only 2 founders.
- A founded room is run by the same `room run` process from the next day
  (a new engine task started at runtime), and appears in `room serve`.

## 5. Room death

- A room whose last persona departs, moves, founds or retires **ends**
  (`room.ended {reason: "empty"}`), keeps its history, frees its budget share
  and its `room_cap` slot. (Today an ended room keeps its slot: v3 changes
  that for empty rooms only.)
- The population floor of 3 for poverty retirements (wealth doc) does not
  stop voluntary leaving.

## 6. Budget split

- `world.cost_pressure_usd_per_day` (the per-room soft cap) becomes
  `min(configured soft cap, caps.usd_per_day / living rooms)`, recomputed at
  each room's day start. Today's config (soft 10, day 20): 2 rooms → 10 each,
  3 → 6.67, 4 → 5. Hard caps (`usd_per_day`, weekly) are unchanged and shared.
- `world.room_cap` default becomes 4 in `room.toml.example`; the live
  `room.toml` is changed only by Mustafa.

## 7. Wealth across rooms

- Coins travel with movers and founders (minus the founding cost). Envoys
  keep their purse while visiting and can pay hosts.
- Each room has its own treasury and its own `economy` rule (prices, income);
  a mover lives under the rules of the room it is in.
- No exchange rate, no inter-room bank: trade happens through envoys and
  movers.

## 8. What is recorded

New events (each in `room_core::kinds`, projected, replay byte-equal):
`neighbours.shown`, `envoy.sent`, `envoy.arrived`, `envoy.returned`,
`petition.filed`, `petition.lapsed`, `persona.departed`, `persona.arrived`,
`founding.proposed`, `founding.joined`, `founding.lapsed`, `room.founded`,
`room.ended {reason: "empty"}`, `budget.share` (the soft cap in force for a
room's day), plus the wealth events in the wealth doc. Cross-room events are
written in **both** rooms' logs where both are affected (departure in the
home room, arrival in the target), linked by a shared `move_id`.

## 9. Reports, web, episodes

- Daily report: `## Neighbours` (who visited, who left, who arrived, letters
  between rooms) and `## Wealth`.
- `room serve`: a `/world` page listing all rooms (living and ended), moves
  and envoys between them, and each room's wealth table.
- Episodes (separate branch) pick these up later.

## 10. Rollout

- Both live rooms upgrade at the next restart: neighbours block on, everyone
  alive gets 10 coins, `economy` rule seeded, `room_cap` stays at the live
  config value until Mustafa raises it to 4.
- Back up `room.db` first, as for every upgrade.

## Non-goals (v3)

- Wandering alone (a room of one), fights/violence mechanics, inter-room
  wars, an exchange rate, real-world money, Mustafa choosing who moves.
