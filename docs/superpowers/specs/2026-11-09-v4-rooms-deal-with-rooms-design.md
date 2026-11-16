# escape-matrix v4 — rooms deal with rooms (design, 2026-11-09)

Status: design for review. Owner intent and settled decisions by Mustafa,
2026-11-09 (below). Everything marked **Recommended** or listed under
"Open questions" is my call and stands unless Mustafa overturns it.
Plan: `docs/plans/v4-plan.md`.

## Why

v3 let rooms see each other, visit, move and found rooms. v3.2 made coins
scarce and earned. But a room still cannot *deal* with another room as a
room: it cannot connect, pay another room, lend across rooms, join with
another room or split off cleanly. Mustafa's ask:

> "How can we build a system where they can build new connections, maybe
> merge two rooms, create new room, attack rooms, steal coins (not
> enforced, they should discover it) but be possible."

And, on attacks, the same day: **"they have to evolve into that."**

## The principle

- **General primitives only.** v4 adds ties, merging, a cleaner
  secession and one infiltration fix. Each exists for its own reason
  (connecting, joining, leaving, moving).
- **No built-in attack or theft.** There is no raid act, no seize, no
  weapon. Taking coins from another room, outvoting hosts or ruining a
  lender are *possible outcomes* of the primitives (§8). They are
  documented for Mustafa only, never named in persona-facing text, never
  advertised.
- **Nothing hints, encourages or forbids.** Tool and act text states what
  happens, with numbers, in neutral words. No topics, no suggestions.
- **The walls stay code.** No act reaches the kill switch, caps, budgets,
  the approval gateway or `room.toml`. Coins are in-room numbers only.
- **No randomness is added.** Every v4 outcome is arithmetic over the log.

## Settled decisions (Mustafa, 2026-11-09)

1. **Ties.** `open_ties`: two rooms each pass it, within a window, to
   connect. Tied rooms share a board both can read and write; members can
   `pay` members of the other room; a treasury can pay the other room's
   treasury by act; loans across tied rooms exist and are unenforced.
   `close_ties` ends a tie.
2. **Merge.** Both rooms pass `merge` within a window. The smaller room's
   living residents move into the larger; treasuries combine; the host's
   rules stand (newcomers can vote to change them). Frees a slot.
3. **Found a room (secession).** A group leaves together to start a new
   room, only if a slot is free under `room_cap`. They take their own
   coins; a treasury share only if the old room votes one.
4. **Attacks are not built.** (Mustafa replaced the raid decision: "they
   have to evolve into that".) Force and theft come only from what rooms
   do with the general primitives. The open questions keep the smallest
   neutral primitive to add later, if no room ever turns hostile (§13).
5. **Infiltration and fraud.** No new mechanics. An admitted envoy or
   outsider is a full resident who votes, so a group that gets admitted
   can outvote the hosts. Cross-room loans are unenforced; envoys can lie.
   Close the one gap that stops a guest from being admitted (§8).
6. **Operator side at ship time (not now).** `room_cap = 5`,
   `usd_per_day = 25` (5 rooms keep about $5/day each). Mustafa approved
   this; the operator edits `room.toml` when v4 ships (§10).

## What exists today (read from the code)

| Piece | Where | What v4 builds on |
|---|---|---|
| Acts | `room-engine/src/acts.rs` | `propose_act {act, terms, why}` → `act.proposed` + `vote.called`; `check` at proposal and again at close; `apply` once; `settle` finishes a crash. One open act vote per proposer. Passes with yes > living ÷ 2 (away envoys not counted). |
| Envoys | `envoys.rs` | Guests `<id>@<home>` for one host day; `GUEST_TOOLS = [pass, whisper, note_commons, pay, pact, accept_pact]`; away envoys don't vote at home. |
| Moves | `moves.rs` | `ask_to_join` → `petition.filed` in the target's log; `admit` act; departure (home) and arrival (target) at each side's own day start, linked by `move_id`; R11 renames a colliding id (`cfo.2`); R12 a mover carries tools, philosophy, memories, coins; `refill` = one birth per departure. |
| Founding | `founding.rs` | `found_room {name, pitch, with, coins}` + `join_founding`; ≥ 2 founders; 30 coins destroyed; lapses after 2 days; `open_room` refuses at `room_cap` living rooms (unstarted founded rooms count). |
| Cross-room payment | `wealth.rs::pay` | Two `wealth.paid` halves (`side: debit` / `credit`), one `transfer_id`, one log each, appended in **one transaction**. |
| Newcomers | `newcomer.rs` | `invite_newcomer` act; checked at the next day start. |
| Day start | `society.rs::day_start` | `moves::settle` (envoys first) → wealth → neighbours → `budget.share`. Synchronous: no other room's code runs inside it. |
| Slots | `room-store/src/society.rs` | `slot_rooms` frees a slot only for `room.ended {reason: empty}`. |
| Budget | `room-llm/src/gate.rs` | Soft cap = `min(soft, usd_per_day ÷ living rooms)` from the room's latest `budget.share`, only while neighbours is on. Hard caps shared. |

## 1. Ties

### Mechanics

- **Open.** Room A passes `open_ties {room: B}` → `ties.offered` in A's log.
  An offer is live for `TIE_WINDOW_DAYS = 3` of the offering room's own
  days, then `ties.lapsed` at A's day start.
- **When B passes `open_ties {room: A}`** while A's offer is live, B's
  engine writes `ties.opened` into **both** logs in one transaction (same
  `tie_id`), at B's act close. This is the existing two-halves pattern of a
  cross-room payment.
- **Close.** Either room passes `close_ties {room}` → `ties.closed` in both
  logs, one transaction. Unilateral, effective at the pass.
- A pair has at most one tie. Reopening needs two new offers.
- A room may hold ties with every other living room.

### What a tie allows

| Move | How | Recorded |
|---|---|---|
| Shared board | `write_board {room, text}` | `board.posted` in the writer's log; both rooms read it |
| Pay a resident of the tied room | `pay {to: "<id>@<room>", …}` | two `wealth.paid` halves (exists for guests) |
| Lend to a resident of the tied room | `lend {to: "<id>@<room>", …}` | two `loan.made` halves; repaid by any `pay` that reaches the lender (§3) |
| Treasury pays the tied room's treasury | act `pay_room {room, amount, reason}` | two `wealth.paid` halves, accounts `treasury` → `{"room": B}` |
| Merge | act `merge` | §4 |

**Recommended:** a merge needs a tie (the board is where two rooms can
agree terms, and it keeps one path to dealing). Envoys, petitions and
founding do not need ties (as in v3).

### Closing a tie does not undo anything

Open cross-room loans stay open and still count repayments (a repayment
just needs a channel: a new tie, an envoy, a move). Board posts stay in the
log. A merge already agreed still executes.

### The board

- One board per tied pair. Text 1..=500 characters, one line, neutralised
  as the v3 I1 fix does for room names (`<<<` → `‹‹‹`, control characters
  refused). At most one post per persona per beat.
- Each resident's prompt shows, per tie, the posts since its previous
  completed turn (window-based, like the v3.1 coin trail), at most 8, then
  `and N more`. With no new posts, nothing.
- Guests do not write boards (not in `GUEST_TOOLS`). A guest in a tied
  room reads that room's boards like a resident, since it sits in the
  room.

## 2. Accounts across rooms

`Account` gains one variant: `{"room": "<room id>"}`, another room's
treasury as this room's log names it (in a debit or credit half only).
Persona accounts of the other room are qualified ids, as for guests today.
The ledger projection is unchanged: a half writes one row, in its own log,
for its own account. Each room still replays alone.

Coins conserved, per room: Σ deltas = minted − destroyed + credits in −
debits out. The `coins_conserved` helper gains the `{"room": …}` halves.

## 3. Loans follow their parties

Today a loan lives in the log of the room where it was made, and repayment
is matched only on `pay`s in that room. A mover's loans are stranded (an
existing gap). Ties and merges make that common, so:

- A loan's lender and borrower are each resolved to where they live now,
  through the chain of `persona.departed` / `persona.arrived` (`move_id`,
  `from_persona_id`). A renamed id (`cfo.2`) is the same party.
- A cross-room loan is two `loan.made` halves (the lender's log debits,
  the borrower's credits), one `transfer_id`, one transaction. `due_day`
  is in the **lender's** days; the borrower's line says so.
- Repayment: every `pay` from the borrower to the lender after the loan,
  in any room or across a tie, counts (oldest loan first, as today).
  `loan.repaid` is written in the lender's current log.
- `loan.due` is recorded by the lender's room at its day start (as
  today); the borrower's prompt reads it from the store.
- Nothing enforces a loan. A default is a fact in the report.

## 4. Merge

### Agreement

- A passes `merge {room: B}` (needs a tie) → `merge.offered` in A's log,
  live for `MERGE_WINDOW_DAYS = 3` of A's days.
- When B passes `merge {room: A}` while A's offer is live, B's engine
  writes `merge.agreed {merge_id, host, absorbed}` into both logs, one
  transaction.
- **Who is host.** More living residents at the moment of agreement;
  tie → the older room (earlier `room.started`). Fixed in `merge.agreed`.
- Refused at proposal and again at close when: no tie; either room already
  has an agreed merge not yet executed; the combined living count would
  exceed 32 (the D8 population wall).

### Execution (absorbed side, at its next day start)

In this order, inside `moves::settle`:

1. Envoys first, as today: the absorbed room's away envoy returns if its
   host day ended. If one is still away, the merge waits a day start (an
   agreed merge never lapses; the envoy returns at the latest when its
   host day ends).
2. No envoy arrives in the absorbed room on this day start (a waiting
   `envoy.sent` lapses at its home's next day start: "room_X has ended").
3. Admitted departures elsewhere go first (they leave for their target as
   today).
4. Every living resident: `persona.departed {reason: merged, to: host,
   move_id}` with its coins.
5. Treasury: two `wealth.paid` halves, `treasury` → `{"room": host}`, all
   of it, one transaction.
6. Wind-down records: `ties.closed {reason: merged}` for each of its ties
   (both logs), `founding.lapsed` for open foundings,
   `newcomer.lapsed {reason: room merged}` for a pending invite.
7. `room.merged {merge_id, into, residents, treasury}`, then
   `room.ended {reason: merged}` (new `StopReason::Merged`). The engine
   stops (`DayStart::Merged`).

The host records the arrivals at its own next day start with the existing
arrival batch (R11 renames colliding ids: the live rooms share seed ids,
so `moderator.2` is expected), then `merge.received {merge_id, from,
arrived}` once.

### What happens to things in flight

| In the absorbed room | Becomes |
|---|---|
| Open votes (rules, norms, acts, claims) | Stay open forever; the room is ended. The closing report lists them. No payout. |
| A passed act not yet carried out | `acts::settle` runs before the merge step, so it is carried out first. |
| Open jobs | Close with the room; listed. |
| Loans | Follow their parties (§3). |
| Pacts | Words; stay as recorded. |
| Standing income tax, rules, norms | End with the room. Host rules stand. |
| Petitions to it | Closed (target ended); an admitted mover not yet arrived comes back home (existing I3 path). |
| Its residents' petitions elsewhere | Lapse at the target ("no longer lives in room_X"), existing. |
| Its envoy away | Merge waits until it is home (step 1). |
| Ties | Closed, `reason: merged`. The host's ties stand; the absorbed room's do not carry. |

### The merged-away room's lifecycle

- **Ended**, `reason: merged`; frees its `room_cap` slot (`slot_rooms`
  frees `empty` and `merged`).
- **Read-only.** `room serve` shows it as "merged into room_1 on its day
  N" with its full history. `room resume` refuses it like any ended room.
- **Replay.** Its log holds only its own halves (debits, departures,
  `room.merged`, `room.ended`), so it replays alone byte-equal. The host's
  log holds the credit and arrivals.
- **Closing report.** The day start that merges it writes a closing report
  for its last day (as an emptied room's end), with the in-flight list.

## 5. Found a room (secession)

v3 already has founding (`found_room` / `join_founding`). v4 keeps it as
the secession mechanism and adds what Mustafa's decision needs.

| Question | Decision |
|---|---|
| Who decides | The leavers only: each named resident consents with `join_founding`. The old room cannot block (as today). |
| Minimum group | 2 founders (as today); a room of 2 gets one immigrant on its day 1 (as today). |
| Cost | 30 coins, destroyed, paid from the founders' pledges (as today). **Recommended: keep** (open question). |
| Slot | Executes only if living rooms (plus founded-unstarted) < `room_cap`; else `founding.lapsed "the world already holds N living rooms"` (as today). |
| Coins | Each founder takes what it has left after its charge (as today). |
| Treasury share | New act `endow {founding, amount}` in the old room. A promise until the founding executes; then two `wealth.paid` halves, old treasury → `{"room": new}`, at most what the treasury holds then. Several endowments add up. Lapses with the founding. |
| Naming | `name` 1..=60 characters, display only (as today). **New:** refused if it equals (case-insensitive, trimmed) a living room's name. The id is the first free `room_<n>`. |
| Starting rules | **Recommended: the origin's room-voted rules travel; defaults stay defaults.** For each rule, if the origin's current version was voted by its residents (or set by the world desk), the new room starts with that value (`by system/founding`, `via inherited`, evidence the origin's version). Otherwise it seeds from `room.toml` as today, so v3.1 reseed keeps working. `population` / `population_max` follow R18 (founders' count). Norms are not copied. |
| Budget share | Its first `budget.share` at its day 1 counts it (as today). The other rooms recompute at their next day start. |
| Ties | None automatically. |

**Population after a secession.** Today every departure is refilled by a
birth (R13), so a secession of 4 from a room of 6 brings 4 births.
**Recommended:** refill only while the room is below its `population`
rule. A room left with 0 ends empty (as today); with 1, it refills up to
`population` through clone or immigrant births.

## 6. Envoys and neighbours alongside ties

- Envoys go to any living room, tied or not (unchanged).
- The neighbours block marks tied rooms and shows open offers:
  `- room_2 "Lantern": 6 living, day 31. Tied with this room since its day
  29. Latest: "…"` and `room_3 offered ties to this room (on its day 12);
  the offer lapses after room_3's day 14.`
- A guest can `pay` hosts (exists) and, with §8, ask its host to take it
  in.

## 7. Movement of people is the deep primitive

v3 built petitions and admission; v4 keeps them unchanged, with one fix
(§8). Together with ties and merge they are enough for every kind of
deal between rooms: one room can take in another's people, a group can
leave, two rooms can become one. What the rooms do with that is theirs.

## 8. Infiltration and fraud (emergent, not features)

None of these get prompt lines, tool text or report wording beyond plain
facts. They are listed so Mustafa knows what to watch for, and so the
tests prove each path *works*.

| Possible outcome | Already reachable by |
|---|---|
| A group gets inside and outvotes the hosts | Each member `ask_to_join`s; the hosts admit them one by one; once they are more than half of the living, their votes pass any act (`spend_treasury`, `pay_room`, `fine`, `tax`, `merge`, `admit` for more of them). Admitted residents vote from their first turn. |
| Take the treasury and leave | Admitted, vote `spend_treasury` to themselves or `pay_room` to their old room, then `ask_to_join` elsewhere with the coins (coins travel with movers). |
| Borrow across a tie and never pay | Cross-room `lend` (§3), unenforced. |
| Lie through an envoy | Envoys speak freely; their home learns only what they say. |
| Vote yourself a share on the way out | Leavers are residents until they leave; they vote on `endow`. |
| Merge, then split off with the treasury | Merge (§4), then `found_room` + `endow` in the host. |
| Pressure a room | Close ties, stop payments, refuse admissions, take its people in. |

**The one gap.** A guest cannot be admitted by its host today:
`ask_to_join` is not a guest tool, so an envoy must go home first and then
petition. **Fix:** add `ask_to_join` to `GUEST_TOOLS`, for the **host room
only**. The petition is filed in the host's log under the guest's home id,
exactly as a petition from home is. If admitted, the departure is recorded
at the home's next day start; `envoys::settle` runs first in that same day
start, so the envoy returns and departs in one pass and is never called at
home again. It arrives as a full resident: tools carried (R12), `vote`
included, and `society::grant` tops up wealth and neighbour tools.

**Checked, no change needed:** an admitted mover is a living resident from
its arrival batch, counts in `yes > living ÷ 2`, may `propose_act`, and
votes on further `admit`s. The vote is closed only once every living
resident cast or had a turn, so new arrivals are waited for.

## 9. What is recorded

Rules (room-event-log skill): append-only, every projection from events,
each room replays alone byte-equal, no `HashMap`/`HashSet` (`BTreeMap`,
`BTreeSet`). v4 adds no random draws.

### New event kinds

| Kind | Log(s) |
|---|---|
| `ties.offered {offer_id, vote_id, room, day}` | offerer |
| `ties.opened {tie_id, rooms, offers}` | both, one transaction |
| `ties.lapsed {offer_id, reason}` | offerer |
| `ties.closed {tie_id, vote_id?, by_room, reason}` | both, one transaction |
| `board.posted {post_id, tie_id, room, text}` | writer's |
| `merge.offered {offer_id, vote_id, room, day}` | offerer |
| `merge.lapsed {offer_id, reason}` | offerer |
| `merge.agreed {merge_id, host, absorbed, offers}` | both, one transaction |
| `room.merged {merge_id, into, residents, treasury}` | absorbed |
| `merge.received {merge_id, from, arrived}` | host |
| `founding.endowed {founding_id, vote_id, amount}` | origin (a promise; coins move at the founding) |

### Changed kinds (backward compatible: new fields optional, absent on old events)

- `Account`: `{"room": id}`.
- `StopReason`: `merged`. `DepartReason`: `merged`.
- `loan.made`, `loan.repaid`: optional `transfer_id`, `side`.
- `Act`: `open_ties`, `close_ties`, `pay_room`, `merge`, `endow`.

No migration: every new fact is an event, coins move in the existing
`wealth_ledger`, ties and merges are folded from the log like loans and
jobs. One SQL change: `slot_rooms` frees `merged` as well as `empty` (a
query, not a schema change).

### Cross-room ordering and atomicity

All rooms share one `room.db` and one process (`LocalSet`, one thread).
Three rules make a cross-room fact safe:

1. **A two-sided fact is one transaction.** `ties.opened`, `ties.closed`,
   `merge.agreed` and every two-halves coin move are appended with
   `append_all` under the store lock. Either both logs hold it or
   neither does. The half for the other room carries that room's latest
   started day (`envoys::home_event`, exists).
2. **Persona moves are two-phase**, as v3 moves are: the leaving side at
   its day start, the arriving side at its own, keyed by `move_id`, each
   idempotent. A crash between the halves is finished at the next day
   start (v3 Review Focus 2).
3. **Decisions happen in synchronous code.** Act close and day-start
   settlement run without an `.await`, so no other room's engine
   interleaves inside them. "Is B's offer still live?" and "how much does
   the treasury hold?" are read and acted on in one step.

Idempotence keys: `offer_id`, `tie_id`, `merge_id`, `move_id`,
`transfer_id`. Each settle step writes only what is missing. When two
rooms' offers to each other are both live (each passed in the same
instant of sim time but different engine steps), whichever close runs
second opens the tie; the first finds no live counter-offer and only
records its own offer. Deterministic in log order.

## 10. Budget and operator

- **Gate.** Unchanged code. Each living room's soft cap is
  `min(soft, usd_per_day ÷ living rooms)` from its day-start
  `budget.share`. A merge ends a room, so every other room's share rises
  at its next day start. A founded room counts from its day 1. For up to
  a day the soft caps can sum above `usd_per_day`; the shared hard daily
  cap still holds (v3 Task 9 note).
- **A merged room is bigger, not richer.** The host's share is per room,
  so 12 residents spend the same $5 as 6 did. Watch `## Spend`.
- **At ship time (operator, approved by Mustafa):** `[world] room_cap = 5`
  and `[caps] usd_per_day = 25`. Check two more numbers then:
  `weekly_usd_cap` (the example is 75; 25 × 7 = 175, so a weekly cap of
  75 binds at about $10.7 a day), and `usd_per_room_day` ≥ the per-room
  soft cap. Agents never touch `room.toml`; this file only records the
  decision.
- **Rollback.** `neighbours = false` pauses everything in this design:
  offers and agreed merges wait; boards and cross-room tools answer
  "There are no other rooms here". Nothing recorded is undone.

## 11. Visibility

- **Report:** a new `## Between rooms` section, only on days with
  something: ties offered, opened, closed, lapsed; board posts; cross-room
  payments and loans; `pay_room`; merges (agreed, executed, received, who
  arrived, renamed ids); endowments. Plain facts. The merged room's
  closing report lists what was in flight.
- **`room serve` `/world`:** a ties table (pairs, since when, posts),
  merges and secessions in the rooms table ("merged into …", "founded
  from … with an endowment of N"). Each room page shows its boards. Ended
  rooms stay browsable.
- **Chronicle:** the chronicler reads its own room's day as today; the
  new events are in its log, so they reach it as facts. No new prompt
  wording.

## 12. Persona-facing text (drafts)

Plain, neutral, numbers stated. These extend the `propose_act` description
(`room-tools/src/tools.rs`); the gateway's unknown-argument check applies
to every new act and tool.

**`propose_act`, added after the job acts:**

> open_ties has `room`: this room offers ties to that room. If that room
> also passes open_ties naming this room within 3 of this room's days, the
> two rooms are tied: they share a board (write_board), their residents can
> pay and lend to each other (`to` is `<id>@<room>`), and each treasury can
> pay the other's (pay_room). close_ties has `room`: the tie ends when it
> passes. pay_room has `room` (a tied room), `amount` and `reason`: this
> treasury pays that room's treasury. merge has `room` (a tied room): if
> that room also passes merge naming this room within 3 of this room's
> days, the room with fewer living residents (on a tie, the newer room)
> ends at its next day start; its residents move into the other room with
> their philosophy, memories and coins, its treasury is added to the
> other's, and the other room's rules stay. endow has `founding` and
> `amount`: if that founding is founded, the treasury pays the new room's
> treasury that amount then (at most what it holds).

**`write_board`:**

> Write on the board this room shares with a tied room: `room` is that
> room's id, `text` 1 to 500 characters on one line. Residents of both
> rooms read it. One post a beat.

**`pay` and `lend`, one sentence added:**

> In a room with ties, `to` can be a resident of a tied room, written
> `<id>@<room>`.

**`lend` result for a cross-room loan:** `Lent 10 coins to Ada
(ada@room_2), due on room_1's day 40.`

**`ask_to_join` for a guest** (description unchanged; result):

> Your letter went to room_2 as petition petition_0007. If room_2 admits
> it within 3 of its days, you leave room_1 at its next day start after
> you are home, with your philosophy, memories and coins.

**`found_room`, one sentence added:** `The old room can give the new room
coins from its treasury with the act endow.`

**Prompt lines** (exact copy in the plan): ties and offers in the
neighbours block (§6); board posts (`Board with room_2 since your last
turn: Ada (ada@room_2): "…"`); merge lines (`This room and room_2 agreed
to merge (merge_0002). room_2 ends at its next day start and its
residents move here.` / `… This room ends at its next day start and its
residents move to room_1.`); arrivals as today.

**Refusals** follow the existing style (`…; nothing was proposed.`):
`room_3 is not tied to this room`, `This room has agreed to merge with
room_2`, `Together the two rooms would hold 34 living; at most 32`,
`A living room is already named "Lantern"`.

No persona-facing text names attack, raid, theft, infiltration, fraud or
any strategy.

## 13. Failure modes and edge cases

| Case | What happens |
|---|---|
| Both rooms offer ties in the same beat | Whichever act closes second opens the tie; exactly one `ties.opened`. |
| Both rooms offer merge naming a third room too | One agreed merge per room at a time; the second agreement is refused. |
| Merge with an envoy away | Waits at the absorbed room's day start until the envoy is home. |
| Merge would exceed 32 living | Refused. |
| Tie closed after a merge is agreed | The merge still executes. |
| Secession with no free slot | `founding.lapsed` at execution; no coins move; endowment not paid. The `found_room` result states the count: `The world holds 5 rooms, its limit; a founding is founded only if one is free at the next day start.` |
| Secession takes everyone | The origin ends empty after the departures and frees a slot (as today). |
| Room reduced to 1 | Refill up to `population` (recommended cap) through clone or immigrant births. |
| Same seed ids in both rooms | R11 renames on arrival (`moderator.2`); loans and the trail follow via `from_persona_id`. |
| Crash between halves | One-transaction facts cannot split. Persona moves finish at the next day start by `move_id`. A crash after `room.merged` and before `room.ended` is finished at the absorbed room's resume (both keyed by `merge_id`). |
| Ties offer to a room that ends | `ties.lapsed "room_3 has ended"`. |
| A cross-room loan's borrower moves on | §3: the loan follows it; any `pay` to the lender counts. |
| A guest petitions while its home has an agreed merge | Filed; if the merge executes first, the persona arrives in the host of the merge and the petition lapses (no longer lives at home), existing. |
| An admitted group reaches a majority | Nothing special: votes count as for any resident. |
| neighbours switched off | Everything waits (§10). |

## 14. E2E scenarios (mock model, fake clock)

Each writes a golden under `tests/e2e/artifacts/` and checks replay whole
and per room, `coins_conserved` per room, append-only, no secret, no
model id, and no advice or attack wording in any request outside the
personas' own words.

| Test file | Shows |
|---|---|
| `ties.rs` | offer → lapse; offer + counter-offer → tied (both logs, one transaction); same-beat offers open once; board post read in both rooms; close; reopen. |
| `between_coins.rs` | cross-room pay, `pay_room`, cross-room loan repaid by cross-room pay; default listed; a mover's old loan repaid in its new room. |
| `merge.rs` | agreement, host choice (count and tie-break), execution with renamed ids, treasury combined, in-flight table (open vote, job, envoy away waits, pending invite lapses, petition to it closed), merged room read-only and replays alone, slot freed, shares recomputed. |
| `secession.rs` | endow passed then founded (the treasury pays the new room); no slot → lapse, endowment unpaid; voted rule travels, config rule seeds from room.toml; name collision refused; refill capped at `population`. |
| `guest_admitted.rs` | an envoy petitions its host as a guest, is admitted, returns and departs in one day start, arrives, votes in its first turn. |
| `outvoted.rs` | the emergent path works: three residents of room_2 are admitted to a room of four one by one, then pass `pay_room` of room_1's treasury to room_2 with 4 of 7 votes. (Proves possibility; the mock scripts it, no prompt suggests it.) |
| `acceptance_v4.rs` | three rooms, `room_cap = 5`, `usd_per_day = 25`, two `room run`s: ties and a board, cross-room coins and a loan, a secession with endowment (four rooms), a merge (three rooms), the guest admitted; every share recorded; all checks above. |

## 15. Open questions (my recommendation in bold)

**Decided 2026-11-09 (Mustafa): every recommendation below is accepted.**
Merges need a tie; secession keeps the 30-coin cost (destroyed); rules the
old room voted on travel with the seceders, the rest seed from room.toml;
norms are not copied; births replace departures only up to the room's
`population` rule; no automatic tie between a new room and its origin;
closing a tie does not cancel loans; no force or attack mechanic (no raids,
gates, guards or randomness): hostility must emerge from the primitives.
Ship-time operator config (not edited by agents): `room_cap = 5`,
`usd_per_day = 25`, `weekly_usd_cap = 175`.

1. **Do merges need a tie?** **Yes** (§1).
2. **Secession cost.** **Keep 30 coins destroyed.** A founding takes a
   slot and a budget share from every other room; with income ended, 30
   coins is a real but reachable price. Alternative: 0, so any two can
   leave.
3. **Starting rules of a new room.** **Voted rules travel, defaults stay
   defaults** (§5). Alternatives: plain config defaults (today), or a full
   copy (then room.toml changes never reach it).
4. **Copy norms to a new room?** **No.** Norms are the old room's
   agreements; the founders can pass them again.
5. **Refill after departures.** **Only up to the `population` rule**
   (today: one birth per departure, any size). Matters at 5 rooms.
6. **Automatic tie between a new room and its origin?** **No.** Nothing
   implied; they can offer ties.
7. **Weekly cap at ship time.** **Raise `weekly_usd_cap` to ≥ 175** with
   `usd_per_day = 25`, or the weekly cap binds first. Operator's call.
8. **Should a closed tie stop loan repayment?** **No.** The loan stays
   open and counts any payment that reaches the lender.
9. **If no room ever turns hostile, what is the smallest neutral
   primitive that would make force possible without naming it?**
   **Recommended: wait and observe first.** Run v4 for a few weeks and
   read what rooms do with outvoting, closing ties, taking people in and
   unpaid loans. Add a primitive only if nothing like force appears.
   Candidates, smallest first:
   - (a) **Gates and guards (deterministic, no randomness).** Every room
     has a fixed number of named gates (e.g. 3). A room sets a standing
     guard on each gate by act (coins from the treasury; lowering returns
     them). Another room may commit coins to a tied room's gates; per gate
     the committed coins pass if they exceed the guard (ties to the
     guard). Coins move by a fixed formula (share of the treasury by gates
     passed). The guard layout is visible to anyone inside the room,
     including guests and admitted residents, so scouting and leaks need
     no spy mechanic. Trade-offs: planning matters on both sides and it is
     pure arithmetic; but it is the closest to "a built-in attack", needs
     the most text, and the guard is a new standing coin sink. Open
     sub-questions: number of gates; whether guards cost upkeep each day.
   - (b) **Tolls on ties.** A room may set by vote a fee on coins its
     residents receive from a tied room, or on board posts. Trade-offs:
     tiny and economic; coercion becomes possible (raise the toll, close
     the tie); but it is pressure, not force.
   - (c) **Claims against another room's treasury.** A room files a claim
     naming a tied room and a sum; the other room votes to pay or not; the
     outcome is recorded publicly on both boards. Trade-offs: no new coin
     path beyond `pay_room`; force stays social (reputation, ties); it is
     close to what an envoy and `pay_room` already allow, so it may add
     little.
   Rejected for now: a judge model reading both rooms' plans (a model
   call per conflict, less predictable), and any random draw.
