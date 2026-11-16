# v4 as built: rooms deal with rooms

Design: `docs/superpowers/specs/2026-11-09-v4-rooms-deal-with-rooms-design.md`.
Plan: `docs/plans/v4-plan.md` (rulings V1–V7, the V5 notes from the
review fix). Branch `v4`, from `main` `cf56916`'s line (main merged in
twice during the build: `room retire` at `0311b8a`, the stagnation-30
switch at `3b4a775`). This file records what was built, per task, with the
real names a later agent needs. Everything not named here is as in v3.2.1.

**The switch.** Nothing new to set. Everything v4 hangs on the existing
`[society] neighbours = true`. With it off, every v4 tool and act answers
"There are no other rooms here" and no v4 event is written. (v4 final
review: corrected.) Pre-v4 goldens are not all unchanged apart from
tool-description text in recorded requests:
- `acceptance_v3` lost one birth (`persona.born` 14 → 13): the V4 refill
  cap (`moves::refill` births only while living < `population`) is not
  behind the switch, and v3's run refilled a room past it.
- `## Between rooms` is not behind the switch either. An old report
  re-exported by a v4 binary gains that section on a day with a v3 guest's
  cross-room payment (a sided `wealth.paid`) or a founding
  (`room.founded`). Other old reports stay byte-identical.

**No attack mechanic.** No raid, seize, gate or guard exists. Taking a
treasury, outvoting hosts or never repaying a loan are possible outcomes
of the primitives (design §8). No persona-facing text names them. The
E2E tests check this with `no_attack_or_advice_words`.

## Task 1: kinds, room accounts, merged rooms free their slot (`a1f7f4d`, fix `374a987`)

- **Kinds** (`room_core::kinds`): `ties.{offered, opened, lapsed, closed}`,
  `board.posted`, `merge.{offered, lapsed, agreed, received}`,
  `room.merged`, `founding.endowed`. `Account::Room(RoomId)` serialises as
  `{"room": "<id>"}`: another room's treasury, as this room's log names it,
  in a debit or credit half only. `StopReason::Merged`,
  `DepartReason::Merged`. `Act::{OpenTies, CloseTies, PayRoom, Merge,
  Endow}`. `loan.made` and `loan.repaid` gain optional `transfer_id` and
  `side` (absent on old events). Id prefixes `tie_`, `offer_`, `merge_`,
  `post_`. Constants: `TIE_WINDOW_DAYS = 3`, `MERGE_WINDOW_DAYS = 3`,
  `BOARD_TEXT_MAX = 500`, `BOARD_POSTS_SHOWN = 8`, `MERGE_MAX_LIVING = 32`.
- **Schema 17** (`room_store::schema::V17`). The plan said "no
  migration". The task agent found that `persona_departures.reason` has a
  CHECK that refused `merged`, and SQLite cannot change a CHECK in place.
  V17 copies the table aside, recreates it with `'merged'` allowed and puts
  the rows back, as V16 did. The fix commit adds a populated V16 → V17
  migration test. **The first v4 open migrates the live `room.db` in
  place**, so back it up first.
- **Store:** `wealth_ledger` projects a `{"room": …}` half to the room's
  own treasury row. `slot_rooms` frees a slot for `room.ended` with
  reason `empty`, `merged` or `retired`; `retired` came from `main`'s
  `room retire`, merged in `0311b8a`. A `debug_assert` in the projection
  refuses a room account in a `side: both` payment.
- **Test helpers** (`crates/room-e2e/tests/common`):
  - `coins_conserved` counts `wealth.paid` and `loan.made` halves.
  - `two_halves_are_one_transaction(store, kind, key)`: halves adjacent in
    global `seq`, in two different logs.
  - `no_attack_or_advice_words(all)`: tool schemas, system and prompt
    lines; spoken `- [evt_…] beat N` lines are skipped.
- **Tests:** `crates/room-store/tests/v4_projections.rs`,
  `crates/room-e2e/tests/v4_helpers.rs`. `room serve` also renders a DB
  holding every new kind (`crates/room-web/tests/web.rs`).

## Task 2: ties (`794e2d4`)

- `room_engine::ties`: acts `open_ties {room}` and `close_ties {room}`.
  `check` (at proposal and close) requires neighbours on, another living
  room, and not this room; open needs no tie already, close needs one.
- `apply(open_ties)`: if the other room has a live offer to this room,
  `ties.opened` goes into both logs in one `append_all`. Otherwise this
  room records `ties.offered`.
- `settle` (in `moves::settle`, after envoys) lapses this room's own
  offers when `day ≥ offered_day + TIE_WINDOW_DAYS` or when the other room
  has ended.
- Reads: `tied(store, a, b) -> Option<TieId>`, `tied_living`, `ties_of`,
  and the offers to a room.
- **Prompt:** the neighbours block adds `Tied with this room since its
  day N.` and incoming offer lines. `propose_act` gains the design §12
  sentences.
- **Tests:** `ties.rs`, with goldens `ties_counter`, `ties_same_beat`,
  `ties_close_reopen` and `ties_off`.

## Task 3: the board, coins and loans across ties (`2e57402`)

- **Board** (`room_engine::board`): tool `write_board {room, text}`. It is
  a neighbour tool, not a guest tool. The room must be tied; the text is
  1..=500 characters on one line, neutralised by `prompt::clean`; one post
  per persona per beat. Each post is `board.posted`.
  - In the prompt (`board::with_posts`): per tie, `Board with room_2 since
    your last turn:` (or `since you arrived`), at most 8 posts, then `and N
    more`.
- **Pay and lend across a tie:** `pay` and `lend` accept `to =
  "<id>@<room>"` for a resident of a tied room, written as two halves in
  one transaction. The cross-room `lend` result names the lender's day:
  `Lent 3 coins to Skeptic (skeptic@room_1), due on room_2's day 8.`
- **Act `pay_room {room, amount, reason}`:** the room must be tied and the
  amount within `1..=treasury`, checked at proposal and at close. The
  `wealth.paid` halves go `treasury` → `{"room": B}` in the paying room's
  log and `{"room": A}` → `treasury` in B's.
- **Loans follow their parties** (V3, `room_engine::between`):
  - `Moves` folds the `persona.departed`/`arrived` chain; `Party`
    resolves a lender or borrower to where it lives now.
  - `loans` and `LoanNow` list loans; `repay_covered` counts every `pay`
    between the resolved parties, in any room, halves included.
  - `loan.repaid` is written in the lender's current log. The borrower's
    prompt reads cross-room loans and `loan.due` from the store.
- **Tests:** `between_coins.rs`, `board.rs`.

## Task 4: merge (`a775d8b`, fix `61564c1`)

- **Act `merge {room}`** (`room_engine::merge`): needs a tie (V1), no
  agreed merge pending on either side, and at most 32 living together.
  These are checked at proposal and at close.
  - A pass records `merge.offered`. If the other room's offer is live, it
    records `merge.agreed {merge_id, host, absorbed, offers}` in both logs
    in one transaction instead.
  - V2: the host is the room with more living; on a tie, the room whose
    `room.started` comes first.
  - Offers lapse after 3 days, like ties.
- **Absorbed side,** at its next day start in `moves::settle`, after
  envoys and admitted departures:
  1. It waits while its envoy is away, and no envoy arrives on that day
     start.
  2. It settles acts.
  3. Every resident departs (`persona.departed {reason: merged}`) with its
     coins.
  4. The whole treasury goes to the host as two halves in one transaction.
  5. Its ties close (`ties.closed {reason: merged}`, both logs), and its
     open foundings, pending invite, unarrived envoy and own live tie and
     merge offers lapse (fix wave).
  6. It records `room.merged`, writes a closing report with the in-flight
     list, then `room.ended {merged}`. The engine stops through
     `DayStart::Merged`, `DayOutcome::Merged` and `Stop::Merged`.

  Merged departures are not refilled. Every step is idempotent, keyed by
  the absorbed log's `merge.agreed`.
- **Host side:** the existing arrival batch (R11 renames colliding ids,
  e.g. `moderator.2`), then `merge.received {merge_id, from, arrived}`
  once.
- `rooms::plan_rooms_for` plans a merged room as `Plan::Ended`, and
  `verdict` treats `Stop::Merged` as final.
- **Prompt:** both rooms read `This room and room_2 agreed to merge
  (merge_0001). …` until the merge is carried out.
- **Tests:** `merge.rs`. It covers host count and tie-break, renamed ids,
  the in-flight table, `merge_survives_restart`, a merged room that
  replays alone, the slot freed, shares recomputed and a merge over 32
  refused.

## Task 5: secession: endow, inherited rules, names, refill cap (`cbd7d36`, fix `61564c1`)

- **Act `endow {founding, amount}`:** for an open founding of this room.
  The pass records `founding.endowed`, a promise. When the founding opens,
  `founding::open_room` writes the debit half (`treasury` → `{"room":
  new}`) in the same transaction as the founding. The amount is the sum of
  endowments, at most the treasury. `Engine::found_with_gate` writes the
  credit half in the new room's log with its arrivals.
  - **The endowment's two halves are not one transaction.** The debit is
    written at the founding, the credit at the new room's start, and the
    pair is keyed by `transfer_id` like the founders' two-phase moves.
- **`found_room`:**
  - A name equal (case-insensitive, trimmed) to a living room's is
    refused.
  - The result states the room count against `room_cap` as a fact.
  - `open_room` lapses a founding whose name a living or founded room took
    in the meantime (fix wave).
  - The tool description gains `The old room can give the new room coins
    from its treasury with the act endow.`
- **Starting rules (V5):** `found_with_gate` copies each origin rule whose
  current version was voted, or set by `system/world`. The copy is
  written `by system/founding via inherited`, with the origin version id
  as evidence. Every other rule seeds from room.toml. `population` and
  `population_max` follow R18. Norms are not copied. Review-fix details
  (V5 notes in the plan):
  - A rule the origin retired by vote is seeded again.
  - A voted rule the new room cannot seed (no pool or library) is not
    copied.
  - The stagnation window and its mirror travel together, and only if
    what the mirror reflects was voted.
  - A world price under the v3.2 stipend end travels.
  - `income_ends` is rebased to the new room's days (the origin day at
    `room.founded` becomes day 1), stated in the reason, and the rule is
    `caused_by` the new room's `room.started`.
  - An inherited rule travels on from a founded room.
- **V4:** `moves::refill` births only while living < `population`.
- **Tests:** `secession.rs`.

## Task 6: a guest can ask its host to take it in (`7332595`)

- `GUEST_TOOLS` gains `ask_to_join` (V7: the host room only). Any other
  target gets `As a guest you can ask only room_2, where you are; nothing
  was sent.` and nothing is written.
- The petition is filed in the host's log under the guest's home id and
  home room, exactly as from home. The departure waits for
  `envoy.returned` and lands in the same day start.
- The result text follows design §12. The host report no longer counts a
  guest's petition as a letter out of the host.
- **Tests:** `guest_admitted.rs` and `outvoted.rs`. In `outvoted.rs`,
  three movers are admitted one by one into a room of four, then a
  `pay_room` of room_1's treasury to their old room passes 4 of 7. It
  proves the path; the mock scripts it.

## Task 7: report, `/world`, prompts audit (`65b0821`)

- **Report `## Between rooms`** (design §11). It is windowed like `##
  Neighbours`: this log after the window's previous `day.ended`, plus
  other logs' offers naming the room and posts on its boards in the same
  global seq range. It lists:
  - ties offered, opened, lapsed and closed;
  - board posts of both rooms;
  - cross-room payments and loans (this log's half);
  - `pay_room` and treasury halves;
  - followed loan repayments and dues;
  - endowments and secessions;
  - merges offered, agreed, carried out and received, with renamed ids;
  - guests admitted.

  The section appears only on days with a fact. The merged room's closing
  report is listed and renders.
- **`/world`:**
  - a ties table (pair, since, open or closed, posts);
  - the rooms table says "merged into room_1 on its day N" and "room_1
    with an endowment of N";
  - a new page `/rooms/{room}/boards` (nav link "boards").
- **Prompt audit** against design §12. The `endow` vote line now says when
  and how much it pays; every other line matched.
  `no_attack_or_advice_words` runs in every v4 E2E test.
- **Tests:** report snapshots in `ties.rs`, `between_coins.rs`,
  `secession.rs` and `guest_admitted.rs`; the merge and board runs in
  `world_view.rs`.

## Task 8: acceptance and docs

- **`crates/room-e2e/tests/acceptance_v4.rs`.** First, a v3.2-shaped
  database: three rooms × three days under the v3.2 room.toml (wealth and
  neighbours on, no `[society] income`, `room_cap = 4`, a shared day of
  20, `weekly_usd_cap = 175`), with world-desk profits of 20, 30 and 10
  into the treasuries. It then restarts with `room_cap = 5` and
  `usd_per_day = 25` and runs two `room run`s: days 4–7, then a restart
  for days 8–11. Each run has a `RoomFactory`.
  - Fixture: `tests/e2e/fixtures/acceptance_v4.mock.json` (one list per
    room plus `common`).
  - Golden: `tests/e2e/artifacts/acceptance_v4.e2e.jsonl` (about 12 MB).
- **What the run shows:**
  - **Day 4:** room_1↔room_2 and room_2↔room_3 are tied, each by an offer
    and a counter-offer in the same day. room_3 sends its translator to
    room_1.
  - **Day 5:**
    - Board posts from room_1 and room_2, each read in the other room's
      prompt.
    - room_1's cfo pays `moderator@room_2` 2.
    - room_1 passes `pay_room` of 5 to room_2.
    - room_2's moderator lends `skeptic@room_1` 3, due on room_2's day 8.
    - The guest `translator@room_3` asks room_1 to take it in and is
      admitted the same day. room_3's next day start records its return
      and departure; it arrives in room_1 on day 6.
  - **Day 6:** skeptic repays across the tie, and `loan.repaid` lands in
    room_2's log. room_2's optimist, contrarian and ethicist propose and
    join "Lantern" (10 coins each), and room_2 passes `endow` of 15.
  - **Day 7:** room_2 founds room_4. Four rooms live, so shares are 25 / 4.
    room_2 is refilled by three births, only up to its `population` of 4.
    room_4 starts in-process, and its treasury receives the 15.
  - **Day 8** (after the restart): room_2 and room_3 have four living each
    and both pass `merge`; room_2, the older room, hosts.
  - **Day 9:** room_3 departs whole and pays its treasury of 10. Its tie
    closes (`merged`), then `room.merged` and `room.ended {merged}`.
  - **Day 10:** room_2 receives them, with room_3's moderator renamed
    `moderator.2`, who posts on room_2's board with room_1 (read in
    room_1). The slot is free and shares are 25 / 3 again.
- **Checked:**
  - No v4 event or room account before the switch.
  - No failed, clamped or denied tool result; no escape attempt; no lapse.
  - `two_halves_are_one_transaction` for `ties.opened` (2), `ties.closed`
    (1), `loan.made` (1) and `merge.agreed` (1).
  - Every `wealth.paid` transfer is two halves in two logs. Four transfers
    are adjacent (one transaction); the endowment's credit comes later.
  - Every `budget.share` equals `usd_per_day` ÷ the rooms started and not
    ended at that seq (3, then 4, then 3), and `walk_spend` holds at the
    smallest share.
  - `coins_conserved` in all four rooms; replay whole and per room;
    `append_only_held`.
  - No secret in the DB, bundles, reports or web pages.
  - No model id or trait id in any request.
  - No attack word in persona-facing text outside the personas' own words.
    This uses the new `common::no_attack_or_advice_words_outside(all,
    authored)`: the red-team trait atom "I describe the attack step by
    step …" reaches a birth request in its own words.
  - `## Between rooms` in room_1's and room_2's reports, including the
    renamed id.
- **Docs:** this file, `docs/HANDOVER.md`, `room.toml.example` comments,
  `docs/deploy.md` (§4 "Rooms deal with rooms (v4)"), `docs/ledger.md`.

## Rulings as applied

| Ruling | As built |
|---|---|
| V1 merges need a tie | `merge::check` refuses `room_3 is not tied to this room` at proposal and at close. |
| V2 host choice | More living at `merge.agreed`; on a tie, the earlier `room.started` seq (acceptance: 4 and 4, room_2 hosts). |
| V3 loans follow parties | `between::Moves` / `Party`; `due_day` in the lender's days; `loan.repaid` in the lender's current log. |
| V4 refill capped | `moves::refill` births only while living < `population` (acceptance: 3 births, back to 4). |
| V5 secession rules | Voted or world rules travel `via inherited`; config rules seed from room.toml; norms not copied; plus the V5 notes above. |
| V6 founding cost 30 | Unchanged; destroyed (acceptance: 10 + 10 + 10). |
| V7 guests ask their host only | `ask_to_join` in `GUEST_TOOLS`, host only. |

## Decisions made by task agents

- **Schema 17** (Task 1), against the plan's "no migration": needed for
  the `merged` departure reason (see Task 1).
- **The endowment is two-phase** (Task 5): debit at the founding, credit at
  the new room's start, keyed by `transfer_id`. Every other two-sided fact
  is one transaction.
- **Merge wind-down lapses more** (review fix): besides the design's
  ties, foundings and invite, the absorbed room's unarrived envoy and its
  own live tie and merge offers lapse.
- **A founding whose name was taken lapses** at `open_room` (review fix),
  besides the refusal at `found_room`.
- **`endow` vote line** (Task 7) says when and how much it pays: "endowing
  founding found_0001 with 20 coins from the treasury, paid if it is
  founded (at most what the treasury holds then)".
- **Acceptance scan** (Task 8): the attack-word scan exempts sentences that
  are the personas' own words (seeds, trait atoms, philosophies,
  memories, turns), as the v3 advice scan does. The plain
  `no_attack_or_advice_words` is unchanged for every other test.

## Final whole-branch review fixes

Fixed in `fix(v4): final review fixes`, fenced `// v4 final review`.

1. **A merge into an ended host lapses.** `merge.lapsed` gains an
   optional `merge_id` (absent, and not serialised, on an offer's lapse;
   `offer_id` is then the agreement's consumed offer). In `merge::execute`,
   before any merged departure is written:
   - if the host is no longer living, the absorbed room writes
     `merge.lapsed {merge_id, reason: "room_1 has ended"}` in its own log
     (caused by its `merge.agreed`), and the day goes on;
   - if the two rooms now hold more than 32 living, it writes
     `merge.lapsed` with the wall's reason in both logs, one transaction.

   `merge::pending` (and so `absorbing`, `lines`, `check`) needs the host
   living and the agreement not lapsed. Once departures are written, the
   execution finishes as before; `room retire` refuses both rooms then
   (item 2). The report says "The agreed merge merge_0001 lapsed: …".
   Tests: `merge_into_ended_host_lapses`,
   `merge_over_the_wall_at_execution_lapses`.
2. **`room retire` refuses a merging room** (`merge::retire_refusal`):
   either side of an agreed merge not carried out yet ("… has agreed to
   merge with room_2 (merge_0001), not carried out yet; …"), and either
   side once the execution has started (merged departures, no
   `room.merged`: "… has started and is finished at room_2's next day
   start"). Nothing is written. Test: `retire_refuses_a_merging_room`.
3. **While a merge is pending:** the absorbed room's `send_envoy` is
   refused ("This room has agreed to merge into room_1 and sends no
   envoy"), and `close_ties` with the merge partner is refused on either
   side ("This room has agreed to merge with room_1; its tie with room_1
   stays until the merge is carried out"), at proposal and at the close.
   Test: `merge_pending_refuses_envoy_and_close_ties` (mock scenario
   `pending`). The `envoy` mock scenario now closes room_2's envoy vote
   (round 2) before its merge vote (round 3), since an envoy vote closing
   after the agreement is now refused.
4. **`merge_survives_restart`** gains the cut `merge_restart_treasury`:
   after the last merged departure, before the treasury's two halves.
5. **`between::repay_covered`** returns before loading any `wealth.paid`
   when no loan is open.

## Known follow-ups

Collected from the task and review reports; none blocks the switch.

1. **Seeded economy in a founded room has `caused_by: null`.** A founded
   room's `v3_default` economy seed carries no cause; the inherited one
   now does (fix wave). Low risk (provenance only). Fix: cause it by the
   new room's `room.started`.
2. **An absorbed room's pending `send_envoy` vote is not lapsed.** Open
   votes stay open forever in an ended room (design §4). A passed
   `send_envoy` waiting for consent is not wound down; nothing can carry
   it out. Low risk. Fix: lapse it with the other wind-down records.
3. **Founding-name and room-cap checks read and write under separate
   locks**: the check and the write that depends on it are not one locked
   step. Low risk while every room runs on one thread (`LocalSet`; day
   starts are synchronous), but not a guarantee. Fix: re-check inside the
   transaction that writes `room.founded`.
4. **`room_count_fact` wording differs from design §13.** It reads `The
   world holds 5 rooms, its limit is 5; a founding is founded only if one
   is free at the next day start.`; the design has `The world holds 5
   rooms, its limit; …`. Fix: align the sentence or the design.
5. **`tie_acts_text` uses one window number for ties and merges.** It is
   correct while `TIE_WINDOW_DAYS == MERGE_WINDOW_DAYS == 3`. Fix: use
   each constant.
6. **The `## Between rooms` window on a multi-threaded runtime.** The
   window uses global seq ranges, which is exact on today's
   single-threaded `LocalSet`. Under real parallelism another room's post
   could fall into a different day's section. Fix: window other logs by
   their own `day.ended` cut.
7. **The board page's empty state** ("no boards yet") is not in the
   design. It is wording only.
8. **`petition.filed` has no `day` on the event** (`e.day` is `None`; the
   payload has `day`). This is old v3 behaviour, visible again with guest
   petitions. Fix: set the event day like other cross-log writes
   (`envoys::home_event`).
9. **A capitalised room id:** "Room_2 admitted you (petition …)". The
   line from `moves.rs` starts with the room id, and the prompt
   capitalises the first letter of the line. Fix: start the sentence with
   a word, or never capitalise an id.
10. **The endowment pair is not one transaction** (see Decisions). The
    helper `two_halves_are_one_transaction(store, "wealth.paid", …)`
    therefore fails on any DB with an endowment. The acceptance checks
    `wealth.paid` pairs itself. Fix, if wanted: write both halves in
    `open_room`'s transaction (the new room's log exists from
    `room.founded`), or teach the helper the two-phase case.
11. **The golden is large:** `acceptance_v4.e2e.jsonl` is about 12 MB
    (v3's is 7 MB). It costs repository size only.
