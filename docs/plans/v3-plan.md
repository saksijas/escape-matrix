# escape-matrix v3 Implementation Plan: rooms meet, wealth

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** personas own coins that buy voice and survival and can be paid, lent, pacted, taxed and fined; rooms see their neighbours, send envoys, admit movers, found new rooms (up to `room_cap`), end when empty, and split the shared daily budget.

**Architecture:** everything is new event kinds folded into projections, exactly as v2.2 did. Coins are a fold of `wealth_ledger` rows (one row per account touched by an event in that room's log). Cross-room effects are never pushed from one engine into another: a room records what it decided in its own log, and every other room *reads* the store at its own next day start and records what it applies (arrival, return, lapse) in its own log, linked by a shared id (`move_id`, `envoy_id`, `transfer_id`). So each room's log replays alone to exactly its own rows (`Harness::assert_rooms_replay_apart`). A founded room is created by a factory handed to `run_rooms`, which spawns its engine on the same `LocalSet`.

**Tech Stack:** Rust 2024, tokio (`LocalSet`, `JoinSet::spawn_local`, `sync::mpsc`), rusqlite, serde; E2E with the mock provider and the fake clock (`crates/room-e2e`).

**Spec:** `docs/superpowers/specs/2026-11-07-escape-matrix-v3-design.md` (rooms meet, §1–§10) and `docs/superpowers/specs/2026-11-07-wealth-design.md` (wealth). Read both. Prior art to copy: `docs/plans/v2.2-as-built.md` (the `paths.traits` switch, `speak_beats`, `give_floor`, `allowance.rs`), `crates/room-engine/src/norms.rs` (a vote whose proposal is its own event), `crates/room-engine/src/allowance.rs` (a ledger derived from the log, tool grants), `.claude/skills/room-event-log/SKILL.md`.

## Global Constraints

- **All v2.2 constraints hold:** append-only (every new table gets the migrate loop's `append_only_triggers`), replay byte-equal (whole DB and each room alone), the budget gate, no secrets anywhere, no model id in any prompt, **no `HashMap`/`HashSet`** (use `BTreeMap`/`BTreeSet`), no paid calls in tests, no trait id in prompts.
- **Mechanics, not topics:** no prompt suggests visiting, moving, founding, trading, taxing or saving. Prompts state balances, prices, rules and facts only; the exact copy is fixed in the tasks below and must not grow advice.
- **One switch, old goldens untouched:** v3 hangs on a new operational table in the live `room.toml`, read at every start and resume like `paths.traits`:
  ```toml
  [society]
  wealth = true       # coins, prices, pay/lend/pact, money votes, broke retirement
  neighbours = true   # neighbours block, envoys, moving, founding, budget split; requires wealth
  ```
  Absent (or both false): no new event, tool, prompt line or report section; every pre-v3 golden stays byte-identical. `OuterConfig::society: Option<SocietyConfig>`, `#[serde(default, skip_serializing_if = "Option::is_none")]` so old snapshots are unchanged; `OuterConfig::wealth_on() -> bool`, `OuterConfig::neighbours_on() -> bool`. Validation: `neighbours = true` with `wealth = false` is refused ("society.neighbours needs society.wealth: founding costs coins").
- **Coins are whole numbers** (`u32` in payloads, `i64` deltas in the ledger). A balance never goes below 0 by any persona act or price; only a broke streak (balance ≤ 0) retires. Every amount refusal writes nothing but the tool result.
- **Prices go to the treasury; founding coins are destroyed** (spec §4). Minting happens only for `seed`, `income`, `citation`.
- **Cross-room rule:** an event lives in the log of the room it changes. Facts about a persona's self (memories, memory access, philosophy) go to its *home* log even when its home engine is not the writer (`.session(SessionId::new(home))`); facts about a room (turns, tool calls, whispers, commons, the host side of a payment) go to that room's log. No event in room A's log may need a row that only room B's log creates.
- **Ids from other rooms:** a guest or counterpart from another room is written as `<persona_id>@<room_id>` (a "qualified id", e.g. `cfo@room_1`) in the log of the room it is not a resident of. `room_engine::society::qualified(room, id) -> PersonaId` is the only constructor.
- **Never in prompts:** who earned what from which citation (log and report only), any other room's balances, any trait id.
- **Fixed numbers:** `FOUNDING_COINS = 30`, `FOUNDING_DAYS = 2`, `PETITION_DAYS = 3`, `BROKE_DAYS = 3`, `BROKE_FLOOR = 3`, `BROKE_RETIREMENTS_PER_DAY = 1`, `ENVOY_ACCEPT_DAYS = 2`, `MAX_NOTES_PER_BEAT = 3` (1 free + up to 2 bought), `room_cap` default 4 in `room.toml.example`.
- Fence shared-file edits with `// v3 Task <n>` comments, as earlier milestones did.
- `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` pass before every commit. Goldens change only in scenarios this plan names; review every regenerated artifact diff.

## Rulings (gaps in the spec, decided here)

Each is binding for the implementer; Mustafa may overturn any before the task that uses it starts.

- **R1 — switch.** `[society]` in the live room.toml, not a `[world]` knob: `[world]` is snapshotted in `room.started` and a live room's knobs come from that snapshot, so a knob could never turn v3 on for the two live rooms (same reason v2.2 used `paths.traits`).
- **R2 — `email_user` is `contact_user`.** The wealth doc's `email_user` price applies to the `contact_user` tool (its queued action kind is `email_user`).
- **R3 — prices go to the treasury.** The wealth doc is silent; a sink into the treasury keeps coins in the room for `spend_treasury`. Founding coins are destroyed (v3 §4 says so).
- **R4 — economy rule shape.** One rule `economy`, value `{"start":10,"income":2,"cite":1,"cite_cap":3,"beat":2,"note":1,"web_search":3,"email":5,"birth":20,"child_start":10}`. A patch's `value` may be a *partial* object, merged over the current value; unknown keys are refused; every value is a whole number `0..=1000`, `cite_cap` `0..=10`, `child_start <= birth`. Survival numbers and the founding cost are code constants, not rule fields (the wealth doc's table lists only prices and income).
- **R5 — income tax is standing, wealth tax is one-off.** `tax {from: "income"}` sets the room's income tax until another passes (rate 0 repeals); it is applied at every day start's income. `tax {from: "wealth"}` is levied once when its vote passes. Taken per persona = `floor(rate × base)`; `equal_shares` splits the total equally (floor) among present residents, remainder to the treasury.
- **R6 — fines never go below 0.** `taken = min(amount, balance)`; both `asked` and `taken` are recorded; coins go to the treasury.
- **R7 — births and coins.** Only a *chosen* birth (mutual `want_child_with`) costs `birth`; `want_child_with` gains an optional `coins` (the wisher's offer, default `birth / 2`). The first wisher pays `min(offer, birth)`, the second pays the rest; if the second's offer is lower, or either cannot pay, the wish lapses (`child.wish_lapsed`, reason says who). The child gets `child_start` from the treasury (`wealth.paid {from: treasury}`), the rest stays in the treasury. Refill births (child, clone, immigrant, mixed newcomer) and founders cost nothing and are seeded `start` at the next day start (`seed_missing`).
- **R8 — beat purchase.** In a room with `speak_beats`, a persona with no free beat left is still called if its balance ≥ `beat`; a turn with words then costs `beat` (`wealth.spent {on: beat}` right after its `turn.spoken`). Silence, a pass or pure tool use costs nothing. `floor.spent` is recorded only when it has no free beat **and** cannot buy one. A room without `speak_beats` has no beat price.
- **R9 — guests.** An envoy is a guest in the host for one host day under the qualified id `<id>@<home>`; it is called after the residents in each beat, sees the host's room (transcript, commons, votes read-only, norms, whispers to its guest id) and its own self from home (philosophy, memories, model, want, balance). Guest tools are exactly `GUEST_TOOLS = [pass, whisper, note_commons, pay, pact, accept_pact]` (no vote, propose_*, rewrite, search, contact, lend, give_floor). Its model calls are charged to the host room's budget (they are the host's turns). Its free beats follow the host's `speak_beats`; it cannot buy beats abroad. Its notes earn no citation coins. The host's end-of-day reflection reflects it too, memories only (no rewrite, no wish), written to its home log with the home's current day.
- **R10 — away envoys.** An envoy is *away* at home from its `envoy.arrived` (host log) until its `envoy.returned` (home log), read at every seat. Away: not called, not reflected, no vitality row, cannot receive `give_floor`, and does not count among the voters a home vote waits for or the majority's denominator (`present` residents). It still counts as living for population, collapse and income.
- **R11 — persona ids across rooms.** A mover keeps its persona id in the target room if the target has never held it (any `personas` row); otherwise it gets `<id>.<n>` with the smallest `n ≥ 2` the target has never held. `persona.arrived` records `from_persona_id` and `move_id`. Seed ids (`moderator`, `cfo`, …) are shared by both live rooms, so this rule is load-bearing.
- **R12 — what a mover carries.** Name, birth kind, parents, generation, its effective tools (born + granted), model gene and origin, genotype and expressed set (as `persona_genes` basis `arrived:<from_room>/<from_id>`), current philosophy as the target's v1 (`Mutation::None`, provenance `system/moves` via `arrival`, evidence `[move_id, "<from_room>/<from_id> v<N>"]`), every non-quarantined memory as a fresh `memory.written` (same kind, text, importance, relationship fields, `links = [original id]`, `day` = arrival day) plus a `memory.embedded` copy of the original's vector when one exists (no model call), and its coins. Children elsewhere do not inherit across rooms.
- **R13 — departures are refilled; only empty rooms end (Mustafa 2026-11-07: "they can spawn agents to fill the room").** With society on, every `persona.departed` (moved, founding) is replaced like a retirement: at the home room's day start, after `moves::settle` step 2, `birth::one` runs once per departure with the `persona.departed` as its cause (the idempotence key, as `persona.retired` is today), so a room left with 1 persona refills through clone/immigrant births (a child needs two parents and falls through). With society on, the `MIN_LIVING` collapse check runs after refill and so only fires when nothing could be born; a room whose living count is 0 after settle ends with `room.ended {reason: empty, days}` (new `StopReason::Empty`) and frees its `room_cap` slot (a room whose residents all left at once is empty before any refill: departures settle first, then step 5 checks living == 0, then refill runs only if living ≥ 1). With society off, collapse is exactly as today.
- **R14 — no auto-fill.** In v3, unnamed `room run` on a store that already holds a room only continues rooms (and starts founded-but-unstarted ones); it starts seeded rooms only on an empty store. Otherwise raising `room_cap` to 4 would seed two strangers' rooms instead of leaving the slots to founding. `room run <name>` still starts a named room within the cap.
- **R15 — budget split needs neighbours.** `budget.share` and the split soft cap apply when `neighbours_on()`. With neighbours on, the config check `room_cap × cost_pressure_usd_per_day ≤ caps.usd_per_day` is skipped (the split guarantees it); `cost_pressure_usd_per_day ≤ caps.usd_per_room_day` still holds.
- **R16 — typed proposals are acts.** One tool, `propose_act {act, terms, why}`, records `act.proposed` and a `vote.called` with `rule: None, question: None` (as norms do); `votes::close` asks `acts::proposal_of(vote_id)` before `norms::close`. At most one open act vote per proposer.
- **R17 — founding pledges, not escrow.** `found_room` and `join_founding` carry a `coins` pledge; nothing moves until the founding executes. Ready = every named co-founder joined and pledges sum ≥ 30. At the home's day start: ready → charge (proposer first, then joiners in join order, each `min(pledge, 30 − charged)`), lapse if a founder cannot pay; not ready and `day ≥ proposed_day + 2` → `founding.lapsed`.
- **R18 — founded room's population.** The founded room's `population` rule is seeded to its resident count after day 1's immigrant (2 founders + 1 = 3; 3+ founders = their count), so refill births only replace losses and growth comes from chosen births (the bond rule). All other rules are the defaults from the live config. Its id is the first free `room_<n>`; its chosen `name` is display only.
- **R19 — founded room's rng seed.** `draw_seed(home.rng_seed, ["found", founding_id])`, recorded in `room.founded.rng_seed`.
- **R20 — what each prompt shows of wealth.** Own balance, every *resident's* balance in this room, the treasury, open loans and pacts the persona is party to, loans due today (room-wide line), and the prices. A guest sees its own balance and the host residents'.
- **R21 — pacts stay where made.** A pact with a guest lives in the host's log only; the guest sees it while it is there.
- **R22 — which log holds a cross-room event.** Spec §8 says "both logs where both are affected". Here: `persona.departed` (home) and `persona.arrived` (target) as the spec says; a cross-room payment is two `wealth.paid` halves (one per log, one `transfer_id`); `petition.filed`/`admitted`/`lapsed` live in the target's log only (the home log has the persona's tool call); `envoy.sent`/`returned`/`lapsed`/`agreed` in the home log, `envoy.arrived` in the host's; `room.founded` in the home log, mirrored by `room.started.founding` in the new room's. The other room learns of an event by reading the store, never by a duplicate row, so no table holds a row twice and each room still replays alone.

## Review Focus

1. **Overlapping days across rooms.** With a real provider, home and host days interleave at every `.await`. An envoy arriving in the host while its home beat is in flight must not be called at home after its arrival is recorded; a departure or arrival is only ever applied at a day start, never mid-beat. Test: `envoy_not_called_at_home_after_arrival` (Task 8).
2. **Crash between halves of a cross-room effect.** Kill after `persona.departed` and before `persona.arrived`; after `room.founded` and before the new room's `room.started`; mid day-start settlement. A restart must finish each exactly once. Tests: `move_survives_restart_between_halves` (Task 7), `founded_room_started_on_restart` (Task 9).
3. **Shared seed ids.** Both live rooms hold `moderator`, `cfo`, …: an arrival or guest must never collide with or overwrite a host persona's rows, whispers, ballots or balance. Tests: `arrival_id_suffixed_when_taken` (Task 7), `guest_with_host_name_is_distinct` (Task 8).
4. **Coins are conserved.** Over a run, per room, Σ ledger deltas = minted − destroyed + arrived − departed, and no persona balance is ever negative after an act; a cross-room payment is counted once on each side. Test: `coins_conserved` helper in `tests/common/mod.rs`, asserted in Tasks 2–8, 10, 12.
5. **Live upgrade happens once.** Resuming a v2.2 database with `[society]` on seeds `economy` and 10 coins per living persona exactly once, even across two restarts and a crash on the first v3 day; history before stays without wealth. Test: `live_room_upgrades_once` (Task 2).

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/room-core/src/config.rs` | `SocietyConfig`, `wealth_on`, `neighbours_on`, relaxed cap check (R15) |
| `crates/room-core/src/kinds.rs` | every new kind and payload (Task 1) |
| `crates/room-store/src/schema.rs` | migration 15 |
| `crates/room-store/src/project.rs` | projections of the new kinds |
| `crates/room-store/src/wealth.rs` (new) | ledger and wealth reads (balances, as-of, loans, pacts) |
| `crates/room-store/src/society.rs` (new) | cross-room reads (envoys, petitions, moves, foundings, rooms' names, living rooms) |
| `crates/room-engine/src/wealth.rs` (new) | economy rule, seed/income/tax at day start, pay/lend/pact, prices, broke, inheritance, prompt block |
| `crates/room-engine/src/acts.rs` (new) | `propose_act`, act validation and close |
| `crates/room-engine/src/society.rs` (new) | `qualified`, tool grants, neighbours block, budget share, day-start settlement order |
| `crates/room-engine/src/moves.rs` (new) | petitions, departures, arrivals, room death |
| `crates/room-engine/src/envoys.rs` (new) | envoy lifecycle, guests |
| `crates/room-engine/src/founding.rs` (new) | foundings, `open_room`, `Engine::found_with_gate` |
| `crates/room-engine/src/rooms.rs` | `RoomFactory`, spawning founded rooms, `Plan::Found`, R14 |
| `crates/room-llm/src/gate.rs` | the split soft cap |
| `crates/room-tools/src/{tools.rs,gateway.rs}` | new tool schemas and deferral |
| `crates/room-engine/src/{day,turn,beat,allowance,votes,reflect,evolution,birth,commons,search,prompt,report}.rs` | hooks named per task |
| `crates/room-web/src/{lib.rs,pages.rs}` | `/world` |
| `crates/room-cli/src/cmd/run.rs` | factory wiring |

---

## Task 1: Society switch, event kinds, migration 15

Everything later tasks record, defined once so names cannot drift. No behaviour yet.

**Files:**
- Modify: `crates/room-core/src/config.rs`, `crates/room-core/src/kinds.rs`, `crates/room-store/src/{schema.rs,lib.rs,project.rs}`
- Create: `crates/room-store/src/wealth.rs`, `crates/room-store/src/society.rs`
- Test: `crates/room-core/tests/society_config.rs`, `crates/room-store/tests/v3_projections.rs`

**Interfaces:**
- Produces (kinds, all in `event_kinds!`, all payloads `deny_unknown_fields`; `u32` amounts; `Option`/`Vec`/`BTreeMap` fields that may be empty are `skip_serializing_if`):

```rust
// snake_enums!
pub enum MintWhy { Seed, Income, Citation, }
pub enum SpendOn { Beat, Note, WebSearch, Email, Birth, Founding, }
pub enum PaySide { Both, Debit, Credit, }          // default Both, not serialised when Both
pub enum TaxBase { Income, Wealth, }
pub enum TaxTo { Treasury, EqualShares, }
pub enum DepartReason { Moved, Founded, }
// StopReason gains `Empty` (last variant).

#[serde(rename_all = "snake_case")]
pub enum Account { Treasury, Persona(PersonaId) }   // "treasury" | {"persona": "<id>"}

#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    SendEnvoy { persona: PersonaId, to_room: RoomId },
    Admit { petition: String },
    Tax { rate: Finite, from: TaxBase, to: TaxTo },
    Fine { persona: PersonaId, amount: u32, reason: String },
    SpendTreasury { to: PersonaId, amount: u32, reason: String },
}
```

| Kind | Payload | Projects to |
|---|---|---|
| `wealth.minted` | `to: Account, amount, why: MintWhy, note_id: Option<String>, cited_by: Option<PersonaId>` | ledger +to |
| `wealth.spent` | `by: PersonaId, amount, on: SpendOn, ref_id: Option<String>` | ledger −by; +treasury unless `on = founding` |
| `wealth.paid` | `transfer_id, from: Account, to: Account, amount, memo, side: PaySide` | `both`: −from +to; `debit`: −from; `credit`: +to |
| `wealth.taxed` | `vote_id: Option<VoteId>, from: TaxBase, rate: Finite, to: TaxTo, taken: BTreeMap<PersonaId,u32>, shares: BTreeMap<PersonaId,u32>, treasury: u32` | − each taken, + each share, + treasury |
| `wealth.fined` | `vote_id, persona, asked, taken, reason` | −persona +treasury |
| `wealth.inherited` | `from: PersonaId, amount, children: BTreeMap<PersonaId,u32>, treasury: u32` | −from, + each child, + treasury |
| `loan.made` | `loan_id, lender, borrower, amount, due_day, terms` | −lender +borrower |
| `loan.due` | `loan_id, lender, borrower, owed` | events only |
| `loan.repaid` | `loan_id` | events only |
| `pact.proposed` / `pact.accepted` | `pact_id, by, with, terms` / `pact_id, by` | events only |
| `act.proposed` / `act.passed` / `act.rejected` | `vote_id, act: Act, why` / `vote_id` / `vote_id, reason` | events only |
| `neighbours.shown` | `day, rooms: Vec<Neighbour {room, name: Option<String>, living, day, headline: Option<String>}>` | events only |
| `budget.share` | `day, living_rooms, configured_usd: Finite, usd_per_day: Finite, share_usd: Finite` | `budget_shares` |
| `envoy.agreed` / `envoy.sent` / `envoy.arrived` / `envoy.returned` / `envoy.lapsed` | `vote_id, persona` / `envoy_id, vote_id, persona, to_room` / `envoy_id, persona, guest_id, name, from_room, day` / `envoy_id, persona, host: RoomId, host_day` / `vote_id, persona, reason` | events only |
| `petition.filed` / `petition.admitted` / `petition.lapsed` | `petition_id, persona, name, from_room, letter, day` / `petition_id, vote_id, move_id` / `petition_id, reason` | events only |
| `persona.departed` | `persona_id, to: RoomId, reason: DepartReason, move_id, coins, day` | `persona_departures`; ledger −coins |
| `persona.arrived` | `move_id, persona_id, from_room, from_persona_id, name, birth_kind, parents, generation, tools_allowed, model, model_origin, genotype, expressed, coins, reason: DepartReason` | `personas` (as `born_row`), `persona_arrivals`, `persona_genes` (basis `arrived:<from_room>/<from_persona_id>`), ledger +coins (a row even when 0) |
| `founding.proposed` / `founding.joined` / `founding.lapsed` | `founding_id, name, pitch, with: Vec<PersonaId>, pledge, day` / `founding_id, persona, pledge` / `founding_id, reason` | events only |
| `room.founded` | `founding_id, room: RoomId, name, pitch, founders: Vec<PersonaId>, paid: BTreeMap<PersonaId,u32>, rng_seed: u64` | events only |

`RoomStarted` gains `founding: Option<FoundingRef {founding_id, from_room: RoomId, name, pitch}>` (absent, never serialised, on every other start).

- Produces (migration 15, `schema::V15`, `SCHEMA_VERSION = 15`, a pure addition run in place):
  - `wealth_ledger (event_seq INTEGER NOT NULL REFERENCES events(seq), line INTEGER NOT NULL, ts, session_id TEXT NOT NULL, day INTEGER, account TEXT NOT NULL, delta INTEGER NOT NULL, kind TEXT NOT NULL, PRIMARY KEY (event_seq, line))`; `account` is `treasury` or `p:<persona_id>`; index `(session_id, account, event_seq)`.
  - `persona_departures (event_seq PK, ts, session_id, persona_id, to_room, reason CHECK IN ('moved','founded'), move_id UNIQUE, coins, day, UNIQUE (session_id, persona_id), FOREIGN KEY (session_id, persona_id) REFERENCES personas)`.
  - `persona_arrivals (event_seq PK, ts, session_id, persona_id, from_room, from_persona_id, move_id UNIQUE, coins, day)`.
  - `budget_shares (event_seq PK, ts, session_id, day, living_rooms, configured_usd REAL, usd_per_day REAL, share_usd REAL, UNIQUE (session_id, day))`.
  - `DROP VIEW living_personas; CREATE VIEW living_personas AS …` excluding retired **and** departed (`NOT EXISTS persona_departures d WHERE d.session_id = p.session_id AND d.persona_id = p.persona_id`).
- Produces (`room-store`): `Store::balances(room) -> BTreeMap<String /*account*/, i64>`, `Store::balance(room, &Account) -> i64`, `Store::balances_before(room, seq: i64)`, `Store::ledger_rows(room, Option<day>)`, `Store::living_room_ids() -> Vec<RoomId>` (held, not ended), `Store::slot_rooms() -> usize` (held minus ended-`empty`), `Store::room_name(room) -> Option<String>` (from the `room.started.founding`), `Store::society_events(kinds: &[&str], session: Option<&RoomId>) -> Vec<Event>` (the generic cross-room read later tasks filter), `Store::ever_held(room, &PersonaId) -> bool`.
- Produces (`room-core`): `SocietyConfig { wealth: bool, neighbours: bool }`, `OuterConfig::wealth_on()`, `neighbours_on()`.
- Produces (`room_core::id::prefix`): `MOVE = "move"`, `ENVOY = "envoy"`, `PETITION = "petition"`, `FOUNDING = "found"`, `LOAN = "loan"`, `PACT = "pact"`, `TRANSFER = "xfer"`.

- [ ] **Step 1: Write the failing tests**
  - `society_off_by_default`: `mock_config("")` has `wealth_on() == false`, and `cfg.snapshot()` has no `society` key.
  - `neighbours_need_wealth`: `[society] neighbours = true` alone is `ConfigError`.
  - `split_relaxes_room_cap_check`: `room_cap = 4`, soft 10, `usd_per_day = 20`, `usd_per_room_day = 10` is refused without `[society]` and accepted with both on.
  - `every_v3_kind_roundtrips`: each kind above serialises to the documented JSON (`Account::Treasury` → `"treasury"`, `PaySide::Both` absent, `Act::Tax` → `{"act":"tax","rate":0.5,"from":"income","to":"treasury"}`) and back.
  - `ledger_folds_each_kind`: append one of each ledger kind to a store, `balances(room)` equals the hand sum; a `wealth.paid` with `side: debit` changes only `from`.
  - `departed_is_not_living`: born + `persona.departed` → `living_personas` lacks it, `persona_status` has no row.
  - `arrival_projects_a_persona`: `persona.arrived` + `persona.versioned v1` → `born_persona(room, id)` is `Some`, `persona_genes` basis `arrived:room_1/cfo`, ledger `p:<id>` row with delta = coins, also when coins = 0.
  - `v3_tables_append_only`: `common::append_only_held` covers the four new tables.
  - `v3_replay_equal`: a store with every kind replays byte-equal.
- [ ] **Step 2: Run** `cargo test -p room-core --test society_config && cargo test -p room-store --test v3_projections` — FAIL (unknown types).
- [ ] **Step 3: Implement** the config, kinds, `V15`, projections (`born_row` reused for `persona.arrived`; one ledger row per account per event, `line` from 0 in payload order: debits then credits), and the store reads.
- [ ] **Step 4: Run** the same tests, then `cargo test --workspace` — PASS, no golden changed.
- [ ] **Step 5: Commit** `feat(core,store): v3 kinds, migration 15, society switch`

---

## Task 2: Wealth core: economy rule, seed, income, pay/lend/pact, citations

**Files:**
- Create: `crates/room-engine/src/wealth.rs`, `crates/room-engine/src/society.rs` (`qualified`, `grant`; Task 6 adds the rest)
- Modify: `crates/room-engine/src/{rules.rs,day.rs,engine.rs,turn.rs,commons.rs,prompt.rs,lib.rs}`, `crates/room-tools/src/{tools.rs,gateway.rs}`
- Test: `crates/room-e2e/tests/wealth_core.rs`, fixture `tests/e2e/fixtures/wealth_core.mock.json`, artifact `tests/e2e/artifacts/wealth_core.e2e.jsonl`; `tests/common/mod.rs` gains `coins_conserved(h: &Harness, room: &RoomId)`.

**Interfaces:**
- Consumes: Task 1 kinds and `Store::balances`.
- Produces:
  - `Engine.society: room_core::config::SocietyConfig` (from the live cfg at start and resume; founded rooms get the process's).
  - `pub const ECONOMY_RULE: &str = "economy"`; `rules::SOCIETY_RULES: &[&str] = &["economy"]` listed by `validate_room_patch` only when the room has the rule; `rules::v3_economy(engine) -> Result<(), EngineError>` (seed once, `via: "v3_default"`, reason `"v3 default: wealth (design 2026-11-07)"`), called at start and resume when `wealth_on()`.
  - `wealth::Economy { start, income, cite, cite_cap, beat, note, web_search, email, birth, child_start: u32 }`, `wealth::economy(engine) -> Result<Option<Economy>, EngineError>` (`None`: no rule).
  - `wealth::day_start(engine, cause: &EventId) -> Result<(), EngineError>`: `seed_missing` (every living resident with no ledger row ever in this room → `wealth.minted {why: seed, amount: start}`), then income (`wealth.minted {why: income}` per living resident, seat order; with an income tax, one `wealth.taxed {vote_id: None, from: income}` after), then `loan.due` for every loan with `due_day == today` not repaid. Idempotent: each step skips what this day already recorded.
  - `wealth::account(p: &PersonaId) -> Account`, `wealth::balance(engine, &PersonaId) -> i64`.
  - `wealth::pay / lend / pact / accept_pact (engine, site: &CallSite, args) -> Result<(ToolOutcome, Value), EngineError>` (Task 8 extends `pay`/`pact` to guests).
  - `wealth::on_note(engine, note_event: &Event)`: for each cited `note_*` id authored in this room by a living resident other than the citer, `wealth.minted {why: citation, to: author, note_id, cited_by}` while that note has minted fewer than `cite_cap` today.
  - `wealth::prompt_block(engine, persona) -> Result<Option<String>, EngineError>` and `PromptInput.wealth: Option<&str>`.
  - Tools (registry, schemas, `example`, gateway deferral with key checks like `whisper`): `WEALTH_TOOLS = [PAY, LEND, PACT, ACCEPT_PACT]` (`propose_act` joins in Task 4), granted once per living resident at the top of `run_day` by `society::grant(engine) -> Result<(), EngineError>` (it grants `WEALTH_TOOLS` with wealth on and, from Task 7, `NEIGHBOUR_TOOLS` with neighbours on) (`persona.tools_granted`, actor `system/tools`), and appended to new births' `tools_allowed` when wealth is on.

Tool contracts (refusal = `ToolOutcome::Failed`, message names the reason and the call shape, nothing else recorded; limit = `Clamped`):

| Tool | Args | Accepted when | Records |
|---|---|---|---|
| `pay` | `to, amount, memo` | `to` a living present resident ≠ self; `1 ≤ amount ≤ balance`; memo ≤ 200 chars | `wealth.paid {side: both}`; then `loan.repaid` for each open loan from payer to payee now covered (payments payer→payee since `loan.made` ≥ amount) |
| `lend` | `to, amount, due_day, terms` | as `pay`; `today < due_day ≤ today + 30`; terms ≤ 300 | `loan.made` |
| `pact` | `with, terms` | `with` living present ≠ self; terms 1..=500; ≤ 3 proposed by the persona today (`Clamped`) | `pact.proposed` |
| `accept_pact` | `id` | a `pact.proposed` naming the caller as `with`, not accepted | `pact.accepted` |

Prompt block (exact copy; names one-lined and capped; residents in seat order; lines only when non-empty):

```
Coins (everyone sees everyone's): you have {n}. {Name} {n}, {Name} {n}, …. Treasury: {t}.
Your loans: you owe {Name} {owed} by day {d}. {Name} owes you {owed} by day {d}.
Your pacts: with {Name} ({id}, accepted|proposed): {terms}
Due today: {Name} owes {Name} {owed} coins.
```

"How the room works" gains one line when wealth is on:

```
- Coins: everyone gets {income} at the start of each day; when someone else cites your note on the commons you get {cite} (at most {cite_cap} a note a day). pay, lend and pact move or promise coins; nothing enforces a loan or a pact. Prices: a beat beyond your free ones {beat}, each note after the first in a beat {note}, web_search {web_search}, a letter to Mustafa {email}, a child {birth} paid by both parents. Whoever ends three days in a row with 0 coins or less leaves the room with nothing, unless that would leave fewer than three.
```

- [ ] **Step 1: Write the failing E2E** `wealth_core.rs` (three personas, `[society] wealth = true`, 3 days of 1 beat; fixture keyed per persona/day):
  - `seed_and_income`: day 1 start: 3 × `wealth.minted {seed, 10}` then 3 × `{income, 2}`; `balances` = 12 each; day 2 adds 2 each.
  - `pay_and_refusals`: innovator pays moderator 5 (`wealth.paid`, balances 7/17); pays 100 → Failed "you have 7 coins"; pays itself → Failed; pays `nobody` → Failed; nothing recorded for the refusals.
  - `loan_due_and_repaid`: day 1 lend 4 due day 2; day 2 start has `loan.due {owed: 4}` and every prompt shows `Due today: … owes … 4 coins.`; borrower pays 4 on day 2 → `loan.repaid`.
  - `pact_proposed_and_accepted`: both parties' prompts list the pact; a third persona's do not.
  - `citation_capped`: one note cited by the two others on day 1 and again by both in round 2 (4 cites) → exactly 3 `wealth.minted {citation}` for its author that day; a self-cite mints nothing.
  - `prompt_shows_balances_not_earnings`: every turn prompt has the coins line; none contains `citation` or `cited_by`.
  - `live_room_upgrades_once`: run 2 days without `[society]`, resume with it: one `rule.applied economy v1 via v3_default`, one seed mint per living persona on the first v3 day, none before; resume twice more (one a crash after `day.started`, one clean) → still one each.
  - every scenario: `assert_replay_equal`, `assert_rooms_replay_apart`, `coins_conserved`, artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test wealth_core` — FAIL.
- [ ] **Step 3: Implement** `wealth.rs`, the rule seeding, the day-start call (in `run_day` right after `day.started`, before `genes::reconcile`; on a resumed day only while `spoken.is_empty()`, like news), tools and gateway, the commons hook after `commons.noted`, the prompt block and line.
- [ ] **Step 4: Run** the test with `ROOM_UPDATE_ARTIFACTS=1`, read the artifact, then without — PASS; `cargo test --workspace` — no other golden changed.
- [ ] **Step 5: Commit** `feat(engine): coins, income, pay, lend, pact`

---

## Task 3: Prices and paid births

**Files:**
- Modify: `crates/room-engine/src/{wealth.rs,allowance.rs,day.rs,turn.rs,search.rs,birth.rs,reflect.rs,evolution.rs}`, `crates/room-tools/src/gateway.rs`
- Test: `crates/room-e2e/tests/wealth_prices.rs`, fixtures `wealth_prices.mock.json`, `wealth_birth.mock.json`; artifacts `wealth_prices.e2e.jsonl`, `wealth_birth.e2e.jsonl`

**Interfaces:**
- Consumes: `wealth::economy`, `wealth::balance`.
- Produces:
  - `allowance::Ledger::voiced_or_buys(&self, persona, balance: i64, price: Option<u32>) -> bool`; `allowance::announce` records `floor.spent` only when neither (R8).
  - `wealth::charge(engine, by: &PersonaId, on: SpendOn, ref_id: Option<String>, caused_by: &EventId) -> Result<bool, EngineError>` (false: could not pay, nothing recorded).
  - `ToolRequest.note_limit: u32` (gateway clamps at `notes_this_round >= note_limit`; default 1): `min(MAX_NOTES_PER_BEAT, 1 + balance / note)` with wealth, else 1.
  - `want_child_with` reflection schema gains optional `coins: integer ≥ 0`; `ChildWished` gains `coins: Option<u32>` (skip when none).

- [ ] **Step 1: Write the failing E2E** `wealth_prices.rs` (room with the trait library, `speak_beats = 1`, 3 beats a day):
  - `extra_beat_bought`: a persona with 12 coins and no free beat is called in beat 2, speaks, `wealth.spent {on: beat, amount: 2}` follows its `turn.spoken`; a persona with 0 coins and no free beat is not called and gets `floor.spent`; a pass in a bought beat costs nothing.
  - `extra_note_bought`: two notes in one beat → second costs 1; a fourth note in the beat → Clamped.
  - `search_and_letter_priced`: `web_search` costs 3 on an ok result (treasury +3); with 2 coins → Failed "web_search costs 3 coins; you have 2", no search call, no reservation; `contact_user` costs 5 when its action is queued, refused before the gateway with 4.
  - `prices_follow_the_rule`: after a passed `economy` patch `{"value": {"beat": 0}}`, a bought beat records nothing (price 0 means free, no `wealth.spent`).
  - `wealth_birth.rs` `chosen_birth_paid`: mutual wish, offers 12 and 8 → `wealth.spent {birth}` 12 and 8, child gets `wealth.paid {from: treasury, amount: 10}`, treasury +10 net; offers 15 and 3 → `child.wish_lapsed` "… offered 3 of the 5 still owed"; a parent with 4 coins offering 10 → lapsed "… could not pay"; a refill immigrant gets `seed 10` at the next day start.
  - replay, rooms apart, `coins_conserved`, artifacts.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test wealth_prices` — FAIL.
- [ ] **Step 3: Implement** the hooks: allowance ledger + day loop "nobody left to call" check use `voiced_or_buys`; the beat charge in `turn.rs` after `turn.spoken`; the note charge after `commons.noted` when it was not the beat's first; search pre-check and charge in `search::run`; letter pre-check before `gateway.dispatch` and charge after `action.requested`; birth payment in `birth::chosen` before the blend call (a lapse spends nothing).
- [ ] **Step 4: Run** with and without `ROOM_UPDATE_ARTIFACTS=1` — PASS; `wants_allowance` golden unchanged.
- [ ] **Step 5: Commit** `feat(engine): prices buy voice; children cost coins`

---

## Task 4: Typed acts: tax, fine, spend_treasury

**Files:**
- Create: `crates/room-engine/src/acts.rs`
- Modify: `crates/room-engine/src/{votes.rs,turn.rs,prompt.rs,wealth.rs}`, `crates/room-tools/src/{tools.rs,gateway.rs}`
- Test: `crates/room-e2e/tests/money_votes.rs`, fixture `money_votes.mock.json`, artifact `money_votes.e2e.jsonl`

**Interfaces:**
- Consumes: Task 1 `Act`, `act.*`; `votes::CallSite`, `votes::CHAIR_ACTOR`.
- Produces:
  - Tool `PROPOSE_ACT = "propose_act"`, schema `{act: enum, terms: object, why: string}` (`act` ∈ `send_envoy, admit` only when neighbours on; `tax, fine, spend_treasury` when wealth on); in `WEALTH_TOOLS`.
  - `acts::propose(engine, site, args) -> Result<(ToolOutcome, Value), EngineError>`: parse `Act` from `{"act": act, ..terms}`, `acts::check(engine, &Act, proposer) -> Result<(), String>`, then `act.proposed` (persona's act) and `vote.called {rule: None, question: None, non_binding: false}` caused by it; the vote id is the act's id.
  - `acts::proposal_of(engine, &VoteId) -> Result<Option<(Act, PersonaId)>, EngineError>`; `votes::close` and `votes::prompt_lines` ask it before norms.
  - `acts::close(engine, vote, tally, closed: &EventId)`: failed → `act.rejected {reason: "the vote failed: …"}`; passed → `act.passed`, then `acts::check` again against the room now, then the effect (failed check → `act.rejected {reason}`).
  - `acts::check` and `acts::apply` match on `Act`; Tasks 7 and 8 fill the `Admit` and `SendEnvoy` arms (until then they refuse with "that act is not available in this room").
  - Vote line in prompts: `{proposer} proposes {act line}` where act line is `a tax of {rate×100}% on income|wealth, to the treasury|shared equally`, `fining {Name} {amount} coins: {reason}`, `paying {Name} {amount} coins from the treasury: {reason}`.

Checks: `tax` rate 0..=1 with at most 2 decimals; `fine` persona living resident, `1 ≤ amount ≤ 1000`, reason 1..=300; `spend_treasury` `to` living resident, `1 ≤ amount ≤ treasury` (at close too), reason 1..=300; at most one open act vote per proposer (`Clamped`).

Effects: `wealth.taxed` (R5; wealth levy now, income tax from the next day start), `wealth.fined` (R6), `wealth.paid {from: treasury, to, memo: reason}`.

- [ ] **Step 1: Write the failing E2E** `money_votes.rs` (four personas, wealth on):
  - `wealth_tax_equal_shares`: balances 20/12/12/12, `tax {rate 0.25, wealth, equal_shares}` passes → taken 5/3/3/3, shares 3 each, treasury +2; `coins_conserved`.
  - `income_tax_standing`: `tax {0.5, income, treasury}` passes day 1 → day 2 and 3 starts each record one `wealth.taxed {vote_id: None, …}` taking 1 from each; a later `rate 0` stops it.
  - `fine_capped_at_balance`: fine 50 on a persona with 7 → `asked 50, taken 7`, balance 0.
  - `spend_treasury_checked_at_close`: proposal for 6 with treasury 6, treasury drops to 2 before close → `act.rejected` "the treasury holds 2 coins".
  - `act_refusals`: rate 1.5, unknown persona, `act: "send_envoy"` without neighbours, a second open act → refused, no vote.
  - `vote_lines_show_acts`: open act appears in each persona's open votes with the copy above.
  - replay, rooms apart, artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test money_votes` — FAIL.
- [ ] **Step 3: Implement** `acts.rs`, the votes hooks, the tool.
- [ ] **Step 4: Run** — PASS; `norms` golden unchanged.
- [ ] **Step 5: Commit** `feat(engine): money votes`

---

## Task 5: Survival: broke retirement, floor, inheritance; `## Wealth`

**Files:**
- Modify: `crates/room-engine/src/{evolution.rs,wealth.rs,report.rs,vitality.rs}`
- Test: `crates/room-e2e/tests/wealth_survival.rs`, fixture `wealth_survival.mock.json`, artifact `wealth_survival.e2e.jsonl`

**Interfaces:**
- Consumes: `Store::balances_before`, the day's `day.ended` seqs.
- Produces:
  - `wealth::broke_streak(engine, persona, today) -> Result<u32, EngineError>`: consecutive days ending today whose end balance ≤ 0 (today = now; earlier days as of their `day.ended` seq; a day before the persona's first ledger row ends the streak).
  - `wealth::broke_retirement(engine) -> Result<Option<PersonaId>, EngineError>`: at most one per day, only while living residents > `BROKE_FLOOR`, longest streak first, ties by lower balance then seat order; `persona.retired {reason: "broke: left the room with nothing"}` actor `system/wealth`. Called as evolution step 1b (after vitality, before stagnation), so a broke retiree is replaced by step 4's refill.
  - `wealth::on_retired(engine, persona, cause: &EventId)`: when its balance > 0, `wealth.inherited` equally (floor) to its living children in this room, remainder (or all) to the treasury. Called after every `persona.retired` (stagnation and broke).
  - `report::wealth_section(store, room, day) -> Option<String>` (`## Wealth`, after `## Born`, only in wealth rooms): balances table (name, id, coins, change today), treasury, Gini of residents' balances (negatives as 0, 3 decimals), the 3 biggest transfers of the day, loans open and defaulted (due before today, not repaid), pacts proposed/accepted today, taxes/fines/treasury spending passed today, who ended the day broke with streaks, broke retirements and inheritances, citation income by author.

- [ ] **Step 1: Write the failing E2E** `wealth_survival.rs` (five personas, 4 days; the fixture has one persona pay away everything every day):
  - `broke_three_days_retires`: after day 3's tick `persona.retired {reason: "broke: …"}` and a refill birth caused by it; not on day 2.
  - `floor_of_three`: a three-persona room with two broke personas for 4 days retires nobody.
  - `one_broke_retirement_a_day`: two personas broke 3 days → one retires day 3, the other day 4.
  - `inheritance_to_children_or_treasury`: a stagnation-retired parent with 9 coins and two living children → 4, 4, treasury 1; one without children → all to the treasury.
  - `report_has_wealth_section`: day 3 report contains `## Wealth`, `Gini`, the transfer, the broke line; a room without `[society]` has none.
  - replay, rooms apart, `coins_conserved`, artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test wealth_survival` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS; `cargo test --workspace` (no pre-v3 report golden changes).
- [ ] **Step 5: Commit** `feat(engine): broke retirement, inheritance, wealth report`

---

## Task 6: Neighbours block and the budget split

**Files:**
- Modify: `crates/room-engine/src/{society.rs,day.rs,engine.rs,prompt.rs,turn.rs,rooms.rs,report.rs}`, `crates/room-llm/src/gate.rs`, `crates/room-store/src/{queries.rs,society.rs}`
- Test: `crates/room-e2e/tests/neighbours.rs`, fixture `neighbours.mock.json`, artifact `neighbours.e2e.jsonl`

**Interfaces:**
- Consumes: Task 1 `neighbours.shown`, `budget.share`, `Store::living_room_ids`, `Store::room_name`.
- Produces:
  - `Engine.room_cap: u32`, `Engine.usd_per_day: f64`, `Engine.soft_usd: f64` — from the **live** cfg at start/resume (founded rooms: the factory's cfg).
  - `society::day_start(engine, cause) -> Result<DayStart, EngineError>` — the one ordered entry point `run_day` calls after `day.started` (and on a resumed day while `spoken.is_empty()`): `moves::settle` (Tasks 7–10; a no-op until then) → `DayStart::Emptied` returns early → `wealth::day_start` → `society::show_neighbours` → `society::record_share`. `pub enum DayStart { Go, Emptied }`.
  - `society::show_neighbours(engine, cause)`: one `neighbours.shown` per room per day: every other living room in start order, `living` = its living residents now, `day` = its last started day, `headline` = `chronicle.headline` of its latest `chronicle.written`, one-lined, capped at 160.
  - `society::record_share(engine, cause)`: `share_usd = min(soft_usd, usd_per_day / living_rooms)` (`living_rooms` counts this room), one `budget.share` per room per day.
  - `room_store::budget_share(conn, room) -> Result<Option<f64>, StoreError>` (latest row); `gate::checks` uses `min(caps.room_soft_usd_per_day, share)` as the `DaySoft` limit when a share exists, for `reserve` and `cap_room` alike.
  - `PromptInput.neighbours: Option<&str>`, rendered from the room's latest `neighbours.shown` (exact copy):
    ```
    Other rooms (all you know of them):
    - {room}{ "{name}"}: {living} living, day {day}. Latest: {headline}
    ```
  - `rooms::plan_rooms` (R14): with no `named`, a store holding ≥ 1 room only continues (plus `Plan::Found`, Task 9); cap counting uses `Store::slot_rooms` (ended-`empty` rooms free their slot); `start_refusal` likewise.
  - Report `## Spend` shows the share in force that day (`soft cap {share} (split over {n} rooms)`).

- [ ] **Step 1: Write the failing E2E** `neighbours.rs`:
  - `neighbours_block_each_day`: two rooms, both on: each day each room records one `neighbours.shown` naming the other with its living count, day and last headline; every turn prompt shows the block; no prompt contains "visit", "join" or "found" outside tool schemas.
  - `budget_share_three_rooms`: three rooms, soft 10, `usd_per_day` 20, `usd_per_room_day` 10, `room_cap` 4 → each `budget.share {living_rooms: 3, share_usd: 6.666666666666667}`; a mock priced so room_1 spends past 6.67 within 24 h → `budget.clamped {scope: day_soft, limit: 6.67…}` in room_1 only while the others go on; `common::walk_spend` holds with the share as soft cap.
  - `share_rises_when_a_room_ends`: after room_3 records `room.ended {reason: empty}` (appended by the test, Task 7 makes it real), the next shares are 10.
  - `no_autofill_after_cap_raise`: store with 2 rooms, `room_cap` 4 → `plan_rooms` returns 2 `Continue`s; empty store → 4 `Start`s; `room_3` named → `Start` within cap.
  - `society_off_unchanged`: `two_rooms_budget` and `multi_room` goldens unchanged (run them).
  - replay, rooms apart, artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test neighbours` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS; `cargo test --workspace`.
- [ ] **Step 5: Commit** `feat(engine,llm): neighbours and the budget split`

---

## Task 7: Moving and room death

**Files:**
- Create: `crates/room-engine/src/moves.rs`
- Modify: `crates/room-engine/src/{society.rs,acts.rs,day.rs,rooms.rs,prompt.rs,turn.rs,engine.rs}`, `crates/room-tools/src/{tools.rs,gateway.rs}`, `crates/room-core/src/kinds.rs` (nothing new expected)
- Test: `crates/room-e2e/tests/moving.rs`, fixture `moving.mock.json`, artifacts `moving.e2e.jsonl`, `moving_lapse.e2e.jsonl`

**Interfaces:**
- Consumes: Task 1 kinds/tables, `acts::check/apply` arms, `society::day_start`.
- Produces:
  - Tool `ASK_TO_JOIN = "ask_to_join" {room, letter}` in `NEIGHBOUR_TOOLS` (granted when neighbours on): `room` living, not own; letter 1..=1000 chars; caller a present resident with no open petition anywhere. Records `petition.filed` **in the target's log** (`session = room`, actor the persona, `caused_by` its tool call, `day` = target's last started day); the home log has the tool call and result only.
  - `Act::Admit {petition}` check: an open petition in this room; apply: `petition.admitted {move_id}` (`move_id = next_id(prefix::MOVE)`).
  - `moves::settle(engine, cause) -> Result<DayStart, EngineError>` (home and target sides, this order; each idempotent by its key):
    1. target side: open petitions with `today ≥ filed_day + PETITION_DAYS` or whose persona no longer lives at home → `petition.lapsed`;
    2. home side: admitted petitions of my present residents with no departure → `persona.departed {reason: moved, coins: balance}`;
    3. (Task 10 inserts foundings here);
    4. target side: departures (any room) `to` me with no `persona.arrived` of that `move_id` → arrival batch;
    5. living == 0 → `room.ended {reason: empty, days}` and `DayStart::Emptied`.
  - `moves::arrive(engine, departure: &Event, cause) -> Result<PersonaId, EngineError>`: R11 id, then `persona.arrived` → `persona.versioned v1` → `persona.seated {reason: "arrived"}` → memory and embedding copies (R12), all caused by the arrival.
  - Prompt lines (from the log; neutralised; letters in a block like whispers):
    ```
    <<<LETTER from {Name} of {room} (petition {id})>>> {letter} <<<END LETTER>>>
    {Name} left for {room}.          (a RoomNotice::Left variant `Moved {name, id, to}`)
    {Name} arrived from {room}.      (RoomNotice::Arrived {name, id, from})
    ```
  - `DayOutcome::Emptied`, `rooms::Stop::Emptied` (verdict treats it as `Collapsed`), `drive` returns on it.

- [ ] **Step 1: Write the failing E2E** `moving.rs` (two rooms, both on; room_2 has its own `moderator` and `cfo`):
  - `move_admitted`: room_1's `cfo` asks to join room_2 day 1; room_2 residents see the letter on their next turn; admit passes day 2; room_1's day 3 start records `persona.departed {coins: n}`; room_2's next start records `persona.arrived` with `persona_id: "cfo.2"`, `from_persona_id: "cfo"`; `born_persona(room_2, "cfo.2").philosophy` equals its last room_1 version; every non-quarantined memory copied with `links`; genotype and model equal; `balance(room_2, cfo.2) == n`; room_1 `living_personas` lacks `cfo`.
  - `arrival_id_suffixed_when_taken` (Review Focus 3): as above; a second arrival of the same id later gets `.3`; a child id never held keeps its id.
  - `move_lapsed` (`moving_lapse` artifact): petition never admitted → `petition.lapsed` at room_2's start of `filed_day + 3`; a later admit vote closes with `act.rejected "the petition lapsed"`.
  - `move_survives_restart_between_halves` (Review Focus 2): stop the process after room_1's departure, before room_2's next day; restart with `plan_rooms`; exactly one arrival.
  - `lone_persona_refills` (R13): a three-persona room loses two movers on one day; at its next start two births (clone/immigrant, caused by the two `persona.departed`) seat; no `room.collapsed`; replay equal.
  - `room_empties_and_ends`: a two-persona room whose both personas are admitted elsewhere → `room.ended {reason: empty}` at its next start, `Stop::Emptied`, `slot_rooms` drops by one, `plan_rooms` reports it `Ended`.
  - replay whole and rooms apart, `coins_conserved` (Σ over rooms), artifacts.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test moving` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(engine): moving between rooms; empty rooms end`

---

## Task 8: Envoys and guests

The riskiest change inside a turn: a turn whose speaker is not a resident.

**Files:**
- Create: `crates/room-engine/src/envoys.rs`
- Modify: `crates/room-engine/src/{turn.rs,day.rs,beat.rs,reflect.rs,votes.rs,allowance.rs,evolution.rs,vitality.rs,wealth.rs,acts.rs,moves.rs,prompt.rs,retrieval.rs,memory.rs}`, `crates/room-tools/src/tools.rs`
- Test: `crates/room-e2e/tests/envoys.rs`, fixture `envoys.mock.json` (guest keyed as `"persona": "cfo@room_1"`), artifact `envoys.e2e.jsonl`

**Interfaces:**
- Consumes: `acts`, `moves::settle` order, `society::qualified`.
- Produces:
  - `pub struct Seat { pub id: PersonaId /* as this room's log names it */, pub home: RoomId, pub home_id: PersonaId }`, `Seat::resident(engine, id)`, `Seat::is_guest(&self) -> bool`. `turn::take_turn(engine, seat: &Seat, slot)` replaces `take_turn(engine, &PersonaId, slot)`; every self read (version, philosophy, memories and their `memory.accessed`, relationships, model, want, tools, balance) uses `(seat.home, seat.home_id)`; every room read and every turn/tool/whisper/commons event uses `engine.room_id` and `seat.id`. A guest's tools are `GUEST_TOOLS`; its actor is `Actor::persona(seat.id, version)`.
  - `envoys::guests_today(engine) -> Result<Vec<Seat>, EngineError>` (this room's `envoy.arrived` with `day == engine.day`); the beat loop calls residents in seat order, then guests in arrival order; votes never wait for guests.
  - `envoys::away(store, room, persona) -> bool` (R10) and `votes::present_ids(engine)` (living minus away) used by `close_ready` and the majority; `reflect`, `vitality`, the beat loop, `give_floor` and `pay` skip away personas.
  - `Act::SendEnvoy` check: neighbours on; `to_room` living and ≠ own; `persona` a present resident; no envoy of this room sent and not returned; no other open `send_envoy` vote. Apply: if the proposer is the persona or `envoy.agreed` exists → `envoy.sent {envoy_id = next_id(prefix::ENVOY)}`; else wait.
  - Tool `ACCEPT_ENVOY = "accept_envoy" {vote_id}` (in `NEIGHBOUR_TOOLS`): the caller is the named persona of an open or passed-unsent `send_envoy` → `envoy.agreed`; if already passed → `envoy.sent` now.
  - Settlement additions to `moves::settle` (before step 1): home side `envoy.returned` for each away envoy whose host recorded `day.ended` for `host_day` (or ended); home side `envoy.lapsed` for passed votes unagreed after `ENVOY_ACCEPT_DAYS`; host side at most one `envoy.arrived` per day, oldest `envoy.sent` to me first, skipped while the persona is retired or departed (→ `envoy.lapsed` at home on its next start).
  - Cross-room payments and pacts (R9, R21): `pay` by a guest writes `wealth.paid {side: debit, from: p:<home_id>, to: p:<host>@<host_room>}` in the home log and `{side: credit, from: p:<id>@<home>, to: p:<host>}` in the host log, one `transfer_id`; a resident paying a guest mirrors it. `pact` with a guest: host log only.
  - Guest reflection: `reflect::reflect_guest(engine, seat)` in the host's reflection phase, memories only, `memory.written` with `session = home`, `day` = home's last started day.
  - Prompt lines: host `{Name}, an envoy from {room}, is here today.`; home `{Name} is away as an envoy to {room}.`; a send_envoy vote line `sending {Name} as an envoy to {room}`.

- [ ] **Step 1: Write the failing E2E** `envoys.rs` (two rooms, both on, 1 beat a day; room_2 also has a `cfo`):
  - `envoy_round_trip`: room_1 votes `send_envoy {cfo, room_2}` (self-proposed) day 1 → `envoy.sent`; room_2 day 2 start `envoy.arrived {guest_id: "cfo@room_1"}`; room_2's turn prompts show the envoy line; the guest is called after residents, speaks, whispers room_2's `cfo`, notes the commons, pays room_2's `moderator` 3 (debit in room_1's log, credit in room_2's, one `transfer_id`); room_2 reflection writes a guest memory into room_1's log; room_1's next start `envoy.returned`; on the following day `cfo`'s room_1 prompt retrieves that memory.
  - `guest_with_host_name_is_distinct` (Review Focus 3): room_2's `cfo` balance, whispers and turns are untouched by the guest; the transcript shows both.
  - `guest_cannot_vote`: the guest's request offers exactly `GUEST_TOOLS`; a fixture `vote` call from it is denied by the gateway (not in its tools, recorded as for any persona); room_2's open vote closes without it.
  - `envoy_not_called_at_home_after_arrival` (Review Focus 1): room_1 home day overlapping: once `envoy.arrived` is in the log, no `turn.requested` for `cfo` in room_1 until `envoy.returned`; room_1's votes close without it.
  - `envoy_needs_consent`: a vote naming `bo` passes, `bo` never accepts → `envoy.lapsed` after 2 days; a second envoy while one is out → refused.
  - `one_envoy_per_host_day`: two rooms send to room_3 the same day → second arrives the next day.
  - replay whole and rooms apart (guest memories and accesses are in the home log), `coins_conserved` over both rooms, artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test envoys` — FAIL.
- [ ] **Step 3: Implement** `Seat` first (all existing tests must pass with residents only), then guests.
- [ ] **Step 4: Run** `cargo test --workspace` — PASS, no pre-v3 golden changed.
- [ ] **Step 5: Commit** `feat(engine): envoys and guests`

---

## Task 9: Runtime: founded rooms start in a running process

The cross-room runtime: a room created while `run_rooms` runs gets its own engine task on the same `LocalSet`, and a crash between founding and start is finished by the next `room run`.

**Files:**
- Create: `crates/room-engine/src/founding.rs` (the execution half only)
- Modify: `crates/room-engine/src/{rooms.rs,engine.rs,day.rs,moves.rs}`, `crates/room-cli/src/cmd/{run.rs,mod.rs}`
- Test: `crates/room-e2e/tests/founded_runtime.rs`, fixture `founded_runtime.mock.json`, artifact `founded_runtime.e2e.jsonl`

**Interfaces:**
- Consumes: `moves::arrive`, `persona.departed {reason: founded}`, `room.founded`.
- Produces:
  - `founding::FoundOrder { founding_id: String, name: String, pitch: String, founders: Vec<PersonaId>, charges: BTreeMap<PersonaId, u32> }`.
  - `founding::open_room(engine, order: &FoundOrder, cause: &EventId) -> Result<RoomId, EngineError>` (home side): refuse with `founding.lapsed {reason: "the world already holds {cap} living rooms"}` when `living_room_ids().len() >= engine.room_cap`; else `wealth.spent {on: founding}` per charge, `persona.departed {reason: founded}` per founder, `room.founded {room = first free room_<n> over every held id, rng_seed (R19), paid}`, then `engine.notify_founded(room)`.
  - `Engine::set_founded(&mut self, tx: tokio::sync::mpsc::UnboundedSender<RoomId>)`, `Engine::notify_founded(&self, room: RoomId)` (no-op without a sender).
  - `Engine::found_with_gate(gate, cfg, router, search, kill, room: RoomId) -> Result<Engine, EngineError>`: reads the `room.founded` naming `room`; refuses `RoomExists` if it has a `rooms` row; appends `room.started {rng_seed, seating: [arrival ids], rules: defaults with `population` = founders + 1 when there are 2 founders, else founders (R18), config: cfg.snapshot(), founding: Some(..)}`, `rules::seed_rules`, `rules::v3_economy`, arrivals via `moves::arrive` for each founder's departure, then returns an engine on day 1.
  - `rooms::RoomFactory { gate: BudgetGate, cfg: OuterConfig, router: Arc<Router>, search: Arc<dyn WebSearch>, kill: Arc<KillSwitch> }` with `fn found(&self, room: &RoomId) -> Result<Engine, EngineError>`.
  - `rooms::run_rooms(engines, max_days, wait, factory: Option<RoomFactory>) -> Vec<RoomEnd>`: an `UnboundedSender` set on every engine; tasks in a `JoinSet` on the `LocalSet`; the loop `select!`s on `join_next` and `rx.recv()`; a received room is built by the factory and spawned with the same `max_days`, halt and router watch; a factory error records `room.paused "failed: …"` in the new room's session and halts the process (R12 fail-fast). Returns endings in spawn order (starting engines first). Existing callers pass `None`.
  - `rooms::Plan::Found { room: RoomId }`: a `room.founded` with no `rooms` row; `room run` builds it with `Engine::found_with_gate`.
  - `room run` passes `Some(RoomFactory)`; prints `room {room} founded by {founders} from {home}`.

- [ ] **Step 1: Write the failing E2E** `founded_runtime.rs` (two rooms, both on; the test calls `founding::open_room` from a wrapping `wait`/between-day hook with a fixed `FoundOrder` — the tools come in Task 10):
  - `founded_room_runs_in_process`: room_1 day 2 start opens `room_3` with two founders; the same `run_rooms` call runs room_3's day 1 and 2 (its `day.started` interleaves with the others'), its `room.started.founding.from_room == "room_1"`, its residents are the two arrivals, its `population` rule is 3 (R18; the day-1 immigrant comes in Task 10), the 30 coins are gone from every ledger (`coins_conserved` with founding as destroyed).
  - `founded_room_started_on_restart` (Review Focus 2): process stops right after `room.founded` (factory `None`); next `plan_rooms` → `Plan::Found {room_3}`; starting it gives the same rows as in-process.
  - `cap_refuses_founding`: `room_cap = 2` → `founding.lapsed` with the cap reason, nothing charged, no departure.
  - `factory_failure_halts`: a factory that errors → `room.paused "failed: …"` in room_3's session and every other room halts at its next turn boundary.
  - replay whole and rooms apart, artifact.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test founded_runtime` — FAIL.
- [ ] **Step 3: Implement.** Keep the store lock rule: never hold the guard across `.await`.
- [ ] **Step 4: Run** `cargo test --workspace` (`multi_room` endings order unchanged) — PASS.
- [ ] **Step 5: Commit** `feat(engine): founded rooms run in the same process`

---

## Task 10: Founding by personas

**Files:**
- Modify: `crates/room-engine/src/{founding.rs,moves.rs,birth.rs,day.rs,prompt.rs}`, `crates/room-tools/src/{tools.rs,gateway.rs}`
- Test: `crates/room-e2e/tests/founding.rs`, fixture `founding.mock.json`, artifacts `founding.e2e.jsonl`, `founding_empties.e2e.jsonl`

**Interfaces:**
- Consumes: Task 9 `open_room`, `found_with_gate`, `run_rooms` factory.
- Produces:
  - Tools in `NEIGHBOUR_TOOLS`: `FOUND_ROOM = "found_room" {name, pitch, with, coins}` (name 1..=60, pitch ≤ 500, `with` 1..=5 distinct present residents ≠ self, `0 ≤ coins ≤ balance`, refused when `living_room_ids().len() >= room_cap` or the caller is in an open founding) → `founding.proposed {pledge: coins}`; `JOIN_FOUNDING = "join_founding" {id, coins}` (caller named, founding open, `0 ≤ coins ≤ balance`) → `founding.joined`.
  - `moves::settle` step 3: per open founding, ready (R17) → `founding::open_room`; not ready and `today ≥ day + FOUNDING_DAYS` → `founding.lapsed {reason}`; a founder retired, departed or away → lapsed.
  - Founded room day 1 (in `society::day_start` after settlement): a room with `room.started.founding` and exactly 2 residents on day 1 gets one `birth::immigrant_for_founding(engine, cause)` (the immigrant path incl. mixed newcomer; seeded `start` like any refill birth), caused by the room's `room.started`; idempotent (skipped once the room has a birth).
  - Prompt: `{Name} invites you to found "{name}" with {names} (founding {id}): {pitch}` for each named co-founder until joined or lapsed.

- [ ] **Step 1: Write the failing E2E** `founding.rs` (two rooms, both on, `room_cap` 3):
  - `two_founders_found_a_room`: day 1 `found_room {with: [bo], coins: 18}`, `bo` joins with 15 → room_1 day 2 start charges 18 and 12, two departures, `room.founded`; room_3 day 1 starts in the same run with the two arrivals, one immigrant birth before beat 1 (with a `blend` fixture entry), `population` 3, the immigrant seeded 10 at day 2 start; founders' coins = balance − charge.
  - `founding_lapses_without_join`: co-founder never joins → `founding.lapsed` at day 3 start, nothing charged.
  - `pledges_short`: pledges 10 + 10 → lapsed at day 3 start "pledges cover 20 of 30 coins".
  - `founding_refused_at_cap`: `room_cap` 2 → `found_room` refused "the world already holds 2 living rooms".
  - `founding_empties` artifact: a two-persona room founds with both → it records `room.ended {reason: empty}` at that day start, the new room runs, `slot_rooms` is unchanged (one ended-empty, one new).
  - replay whole and rooms apart, `coins_conserved`, artifacts.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test founding` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(engine): personas found rooms`

---

## Task 11: `## Neighbours` and `/world`

**Files:**
- Modify: `crates/room-engine/src/report.rs`, `crates/room-web/src/{lib.rs,pages.rs}`, `crates/room-cli/src/cmd/serve.rs` (nothing if the store suffices)
- Test: `crates/room-e2e/tests/world_view.rs` (reuses the `founding` and `envoys` scenarios' setup helpers), no new golden unless a report golden is named below

**Interfaces:**
- Consumes: every v3 kind; `Store::society_events`, `Store::balances_before`.
- Produces:
  - `report::neighbours_section(store, room, day) -> Option<String>` (`## Neighbours`, after `## Wealth`, neighbours rooms only), read up to the day's cut: envoys out / back / received (who, where, days), departures (who, to where, why), arrivals (who, from where, new id when renamed), letters sent and received (names, room, first 200 chars), foundings proposed / joined / lapsed / founded, the budget share in force.
  - Route `page("/world", pages::world)` (ROUTES 15 → 16): one table of every room (id, name, founded from, living/ended with reason, day, population, treasury, Gini), then moves (move id, who, from → to, day), envoys (who, from → to, host day, returned?), then per room a wealth table (name, id, coins). Every string escaped through the existing `html` helpers; links to `/rooms/{room}`.
- [ ] **Step 1: Write the failing tests**
  - `report_has_neighbours_section`: in the `envoys` and `moving` setups, the day reports name the envoy, the letter, the departure and the arrival with the new id; a room without neighbours has no `## Neighbours`.
  - `web_world_page`: `common::web_pages` fetches `/world`; it lists all rooms (one ended `empty`), the move, the envoy, each room's coins; a persona name `<b>x</b>` is escaped.
  - `report_renders_same_later`: a day report rendered after two more days equals the file written that day.
- [ ] **Step 2: Run** `cargo test -p room-e2e --test world_view` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(report,web): neighbours and the world`

---

## Task 12: Acceptance v3 and docs

**Files:**
- Create: `crates/room-e2e/tests/acceptance_v3.rs`, `tests/e2e/fixtures/acceptance_v3.mock.json`, `tests/e2e/artifacts/acceptance_v3.e2e.jsonl`, `docs/plans/v3-as-built.md`
- Modify: `README.md` ("How to run v3"), `docs/HANDOVER.md`, `docs/deploy.md` (`[society]`, backup `room.db` first, `room_cap` raise is Mustafa's), `room.toml.example` (`[society]` both true, `room_cap = 4`, soft/day comment updated for the split), `docs/ledger.md` (v3 actual)

**Interfaces:**
- Consumes: everything.

- [ ] **Step 1: Write the acceptance test** `acceptance_v3`: start from a live-like v2.2 database (two rooms × 4 days with the trait library and `speak_beats`, no `[society]`), restart with `[society]` both on, `room_cap` 4, soft 10, day 20; run 10 more days in two `run_rooms` calls (a restart after day 9). The run must show, each asserted:
  - the upgrade once (10 coins each, `economy` v1), income every day;
  - pay, lend + due + repaid, a defaulted loan, a pact accepted, citations capped;
  - a passed income tax, a wealth tax with equal shares, a fine, a treasury spend;
  - a bought beat and a bought note; a refused search for lack of coins;
  - a broke retirement in a room above the floor, and a broke persona kept by the floor of 3 in another;
  - a chosen birth paid 20 with the child starting at 10;
  - an envoy round trip with a guest payment and a guest memory brought home;
  - one move admitted (renamed id), one petition lapsed;
  - a founding by 2 founders (room_3) whose day 1 has an immigrant, started in-process, and its budget share 6.67 from that day;
  - room_3 emptying: its three residents each `ask_to_join` room_1 on day 11, room_1 admits all three (three act votes) on day 12, room_3 records `room.ended {reason: empty}` at its next start, and every later `budget.share` is 10 again;
  - `assert_replay_equal`, `assert_rooms_replay_apart`, `coins_conserved` over all rooms, `walk_spend` with the share, `append_only_held`, no secret in any output, no model id or trait id in any request (`assert_no_trait_in_prompts`), no prompt sentence from a list of advice phrases (`you should`, `consider visiting`, `try to`, `save coins`).
- [ ] **Step 2: Run** `cargo test -p room-e2e --test acceptance_v3` — FAIL until the fixture covers every call; write the artifact with `ROOM_UPDATE_ARTIFACTS=1`, read it, rerun without — PASS.
- [ ] **Step 3: Docs** as listed; `v3-as-built.md` records real names per task like `v2.2-as-built.md`.
- [ ] **Step 4: Run** `cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test --workspace` — PASS.
- [ ] **Step 5: Commit** `test: v3 acceptance; docs`

---

## Estimate (2026-11-07)

| Task | Size |
|---|---|
| 1 kinds, migration, switch | 45 min |
| 2 wealth core | 60 min |
| 3 prices, paid births | 45 min |
| 4 money votes | 40 min |
| 5 survival, wealth report | 40 min |
| 6 neighbours, budget split | 45 min |
| 7 moving, room death | 60 min |
| 8 envoys, guests | 90 min |
| 9 runtime for founded rooms | 60 min |
| 10 founding | 45 min |
| 11 report, `/world` | 35 min |
| 12 acceptance, docs | 75 min |

About 11 h including reviews, plus about 1.5 h for a final whole-branch review and fix wave. Order: 1 → 2 → {3, 4, 5, 6 in parallel} → 7 → {8, 9} → 10 → 11 → 12.
