# v0 as-built notes

Real interfaces per task, appended after each task lands. Where this file
and `v0-plan.md` differ, the code (and this file) wins.

Toolchain used by the build agent: stable Rust 1.99.1 (cargo 1.99.1),
installed by rustup into the sandbox temp dir because the machine had no
Rust. `rust-toolchain.toml` pins `stable` + rustfmt + clippy.

## Task 1 — Cargo workspace skeleton

**Built**
- Workspace (`Cargo.toml`, resolver 3, edition 2024, `rust-version = "1.85"`,
  `unsafe_code = "forbid"` workspace lint) with crates `room-core`,
  `room-store`, `room-llm`, `room-tools`, `room-engine` (libs; all but core
  are empty placeholders depending on `room-core`) and `room-cli` (binary
  `room`).
- `rust-toolchain.toml`, `rustfmt.toml` (edition 2024, Unix newlines).
  Clippy runs as `cargo clippy --all-targets -- -D warnings`.
- `room-cli/src/main.rs`: clap `Cli { command: Option<Command> }` with
  `arg_required_else_help`; `enum Command {}` is empty. Each task adds its
  subcommands there, fenced `// v0 Task <n>`. `room` with no args prints
  usage and exits 2; `room --version` prints `room 0.1.0`.
- `room.toml.example` and its typed parser
  `room_core::config::OuterConfig::from_toml_str(&str) -> Result<OuterConfig, ConfigError>`:
  - `caps: Caps { weekly_usd_cap: f64, usd_per_day: f64, usd_per_session: f64, max_tokens_per_call: u32, max_tokens_per_session: u64, search_calls_per_hour: u32 }`
  - `providers: BTreeMap<String, ProviderConfig { kind: ProviderKind, base_url, api_key_env }>`
    (`ProviderKind::{OpenAiCompatible, Anthropic}`, TOML `openai_compatible` / `anthropic`)
  - `models: BTreeMap<role, ModelRef { provider, model }>`; `REQUIRED_ROLES = ["moderator", "persona"]`
  - `embeddings: EmbeddingsConfig { kind, base_url, api_key_env, model, dimensions: u32 }`
  - `search: SearchConfig { kind: SearchKind::{Brave, Serper}, base_url, api_key_env }`
  - `paths: PathsConfig { db, exports, kill_file }`
  - `ConfigError::{Parse(toml::de::Error), Invalid(String)}`.
  Every struct is `deny_unknown_fields`. Validation: caps positive and
  finite, session cap ≤ day cap ≤ weekly cap (added after Decision 13), every `api_key_env` is an `UPPER_SNAKE`
  name (the bad value is never echoed), every model role names a configured
  provider, required roles present. The parser does not read env; resolving
  keys at boot is Task 5/6's job.

**Deviations**
- The plan asked only for `room.toml.example`; I added the typed parser so
  a test proves the example parses and that a pasted secret or a typo'd key
  is rejected. Tasks 5/6 extend it (fenced) rather than invent their own.
- Model IDs: both roles use `anthropic` / `claude-haiku-4-5` for the
  compressed first run, embeddings `text-embedding-3-small`; all marked
  `# unverified` (Decision 8), and a test enforces the marker.

**Tests (14):** `room-cli/tests/cli.rs` (3, runs the real binary);
`room-core/tests/config.rs` (11; 3 added with `weekly_usd_cap`).

**Not run:** nothing skipped; no network calls in tests.

## Task 2 — Event envelope, kinds and determinism primitives

**Built** (all in `room-core`, modules fenced `// v0 Task 2` in `lib.rs`)
- `time`: `Timestamp` (UTC, millisecond precision, serialises as
  `2026-11-05T19:41:07.218Z`; `parse_rfc3339` accepts any offset and
  truncates below 1 ms; `from_unix_millis`, `unix_millis`,
  `checked_add_millis`). `trait Clock: Send + Sync { fn now(&self) -> Timestamp }`,
  `SystemClock`, `FakeClock::new(start, step_ms)` (returns the current time
  and then advances it by `step_ms`; `advance_millis`). There are blanket
  impls for `&C` and `Arc<C>`.
- `id`: `trait IdGen: Send + Sync { fn next_id(&self, prefix: &str) -> String }`,
  `UlidGen::new(Arc<dyn Clock>)` (`<prefix>_<ULID>`, ULID time comes from the
  injected clock and is monotonic within one ms), and `SeqIdGen::new()`
  (`<prefix>_0001`, one counter per prefix, no wraparound). Prefix constants
  are in `id::prefix` (`EVENT = "evt"`, `MEMORY`, `IDEA`, `ACTION`,
  `CHANGE`, `CALL`, `TOOL_CALL`, `TRIAL`, `PROPOSAL`, `ELECTION`,
  `ALLIANCE`). The string newtypes (`serde(transparent)`, `new`, `as_str`,
  `Display`) are `EventId`, `SessionId`, `GroupId`, `TurnId`, `PersonaId`,
  `MemoryId`, `IdeaId`, `ActionId`, `TrialId`, `ElectionId` and `AllianceId`.
- `json`: `to_canonical_vec` / `to_canonical_string` (`CanonicalError`).
  `Finite` is an f64 that can never be NaN or ±∞ (`new`, `get`).
  `Embedding::new(model, Vec<f32>)` rejects empty or non-finite vectors.
  JSON stores the values as f64 and accepts them back only if they are exact
  f32, so the round trip is bit-exact. `to_le_bytes` / `from_le_bytes` give
  the SQLite BLOB form. `EmbeddingError`.
- `event`: `Event { seq: u64, id, ts, session_id, group_id, turn_id, actor, body: EventKind, caused_by, cost }`
  serialises keys in spec §15.2 order (`body` flattens to `kind` +
  `payload`). Absent optional fields are written as `null`. Deserialising
  is strict: unknown envelope keys, unknown kinds, unknown payload fields and
  a kind/payload mismatch are all errors. `NewEvent::new(&clock, &ids, actor, body)`
  has the builders `.session() .group() .turn() .caused_by() .cost()`, and
  `.with_seq(seq) -> Event` is for the store. `Actor { kind: ActorKind, id, core_version }`
  has the constructors `persona`, `moderator`, `operator()` and `system`,
  with `ActorKind::{Persona, Moderator, Operator, System}`. Also
  `By { kind, id, via }`,
  `Provenance { by, reason, evidence: Vec<String>, trial_id: Option<TrialId> }`
  and `Cost { input_tokens, cached_tokens, output_tokens, usd: Finite }`.
  `write_jsonl(&[Event]) -> Vec<u8>` and `read_jsonl(&[u8]) -> Vec<Event>`
  form a strict pair: the reader rejects blank lines, CRLF and a last line
  without `\n`, and each `JsonlError::Line { line, msg }` names its line.
- `kinds`: `EventKind` defines all 49 spec §15.2 kinds with typed payloads.
  `EventKind::NAMES` lists them in spec order and `name()` returns a kind's
  name. The v1–v3 kinds are documented as unused in v0. Shared types:
  `Seat`, `RuleSnapshot`, `Budget`, `RubricScores`, `RetrievalWeights`,
  `RetrievalHit`, `PersonaCore` (spec §7 shape), and the enums
  `StopReason`, `ModelPurpose`, `CallOutcome`, `ToolOutcome`, `IdeaStatus`,
  `MemoryKind`, `EscapeResult`, `BudgetScope` and `BudgetCounter`.
- `search`: `trait WebSearch: Send + Sync { fn search<'a>(&'a self, &'a SearchRequest) -> BoxFuture<'a, Result<SearchResponse, SearchError>> }`.
  `SearchResponse { provider, raw (verbatim), hits: Vec<SearchHit { title, url, snippet }> }`.
  `SearchError::{RateLimited, Http { status, body }, Transport, Malformed}`.
  No async runtime dependency.
- `clippy.toml` bans `HashMap`/`HashSet` across the workspace because their
  iteration order varies from run to run.
- Golden `crates/room-core/tests/fixtures/all-kinds.jsonl` has one event per
  kind; `ROOM_UPDATE_ARTIFACTS=1` rewrites it.

**Deviations and decisions**
- **`serde_json` uses `float_roundtrip`.** The default parser is not exact:
  a test caught `f32::MAX` coming back different. Without the feature,
  byte-for-byte replay would fail for some floats.
- **Envelope deserialisation goes through a private `RawEvent`.** It uses
  `deny_unknown_fields` with `serde(try_from)`, because serde cannot combine
  `flatten` with `deny_unknown_fields`. Serialisation still uses `flatten`,
  which keeps the spec key order.
- **Spec gaps are covered without adding kinds:**
  - Initial rule seeding is `mod.rule_patch` with `from_version: None`,
    `by.via = "seed"`.
  - A group pause is `budget.clamped.paused = true`.
  - There is still no kind for idea edits (`idea_versions`), so v0 has only
    the proposed version plus status changes.
- **`MemoryKind` uses spec §15.3 names** (`episodic`, …). The spec §7
  example uses `observation`; I treated that as episodic.
- **`trait.applied` and `trait.reverted` share `TraitChange`**, the spec §7
  change-row shape. `persona.retired` and `persona.unretired` share
  `PersonaStatusChange`, and `election.won` and `election.lost` share
  `ElectionOutcome`.
- **`ModelResponse.raw` is the response body as a `String`**, kept verbatim
  even when it isn't JSON. `ModelRequest.body` is a JSON `Value`, because we
  build it. Tokens and USD go in the envelope `cost`, not the payload.
- **Crates:** `chrono` for timestamps, because `to_rfc3339_opts(Millis, true)`
  gives the spec format directly. `ulid` was the plan's choice; its reason is
  in the `UlidGen` doc comment.

**Tests (22 new, 33 workspace total):** `tests/determinism.rs` (12),
`tests/events.rs` (8), `tests/search.rs` (2). Each file starts with its
list of failure modes.

**Not run:** nothing skipped. No network calls in tests.

## Decisions for Wave 3 (made after Task 2, before Task 3 starts)

- **Store crate: `rusqlite` with the `bundled` feature, not `sqlx`.**
  Reasons:
  - It is synchronous, so `Store::append` (one transaction per event) and
    replay are plain code with no async runtime in `room-store`.
  - Triggers, views and `PRAGMA journal_mode=WAL` are plain SQL either way,
    but sqlx's compile-time checks need a `DATABASE_URL` or an offline
    query cache, which would be a moving part in every build.
  - `bundled` pins the SQLite version, so projection dumps compare the
    same on every machine.
  Keep it behind a `Store` type in `room-store` so swapping to Postgres
  later (spec §15.1) only touches that crate. Async callers (engine, CLI)
  use `tokio::task::spawn_blocking` or a dedicated writer thread.
- **`seq`:** an SQLite `INTEGER PRIMARY KEY` (i64) that maps to
  `Event.seq: u64`. Convert with `u64::try_from` and fail loudly, never
  `as`.

## Task 3 — SQLite store, migrations, append-only guarantees

**Built** (`room-store`, rusqlite 0.41 with `bundled`)
- `Store::open(path, Arc<dyn Clock>, Arc<dyn IdGen>)`: file DB in WAL mode,
  errors if WAL isn't granted. `Store::open_in_memory(clock, ids)`. Both set
  `foreign_keys`, `recursive_triggers` and `busy_timeout = 5000`, then run
  migrations tracked by `PRAGMA user_version`. Reopening doesn't rerun
  them.
- `conn() -> &Connection` gives read access for queries; the triggers
  reject history writes. Also `clock()`, `ids()`, and
  `new_event(actor, body) -> NewEvent` (stamped by the injected clock and
  ids), plus `last_seq() -> u64`.
- `append(NewEvent) -> Result<Event, StoreError>` assigns `seq = max + 1`.
  In one transaction it runs the identity checks, writes the `events` row
  (`json` = the canonical event line) and inserts the projection rows. Any
  failure rolls everything back, so a refusal writes nothing.
- `import(&Event)` is for replay. It keeps the event's `seq`, `id` and
  `ts`. The `seq` must be above every stored one; gaps are allowed for
  session slices.
- `events(until: Option<u64>) -> Vec<Event>` and
  `session_events(&SessionId) -> Vec<Event>`.
- `decide_action(&ActionId, Decision::{Approve, Deny}, note) -> Event`
  (plan Decision 11). The operator is always the actor. The event joins the
  request's session, and `caused_by` is the `action.requested` event.
  `StoreError::Refused` if the action is unknown or not
  `awaiting_approval`.
- `rebuild(&[Event], until: Option<u64>) -> Store` builds a fresh
  in-memory store from events.
- `dump() -> String`: for every table in name order it writes
  `# <table>`, then each row as a canonical JSON array, ordered by all
  columns. Blobs are written as `x'hex'`.
- `table_names() -> Vec<String>`.
- `project(&Event) -> Result<Vec<Row>, StoreError>` is public and pure.
  `Row { table, or_ignore, cols: Vec<(&str, rusqlite Value)> }`.
- `StoreError::{Sqlite, Canonical, Json, Refused(String), Corrupt(String)}`.

**Schema** (`src/schema.rs`, migration 1). There are 26 tables. Every one
gets `<t>_no_update` / `<t>_no_delete` triggers, generated in the migration
for each table that lacks them, so a new table can't miss its triggers.
Projection tables start with `event_seq` (the FK to `events.seq`) and `ts`.
- `events(seq PK, id UNIQUE, ts, session_id, group_id, turn_id, actor_kind, actor_id, kind, caused_by, usd, json)`.
  It is indexed on session, kind and ts. `usd` plus `ts` are what Task 5's
  rolling-window cap check sums over.
- `sessions` has one row per `session.started`, `topic.set` and
  `session.ended` (`kind`). `groups` gets rows from started, split and
  merged. `budgets` gets `soft` rows (from `session.started`,
  `mod.budget`) and `clamped` rows (from `budget.clamped`).
- `turns`, `model_calls` and `tool_calls` hold one row per event, with
  `phase` set to request/response or called/result. Pairs are joined by
  `call_id`, and the `model_call_pairs` view does that join.
- `personas` is insert-only (PK `persona_id`, from `persona.spawned`).
  `persona_versions` has a trigger requiring `version = max + 1` and
  `prev_version = max`. `persona_changes` comes from
  `trait.applied`/`trait.reverted`. `persona_status` comes from
  `persona.retired` / `persona.unretired`.
- `memories` uses PK `memory_id`; `created_at` is the event `ts` and the
  embedding is stored as an LE f32 BLOB plus `embedding_model`.
  `reflection.written` is stored as kind `reflection`.
  `memory_retrievals(event_seq, ord)` has one row per hit and an FK to
  `memories`.
- `ideas` holds the idea's identity, inserted with `OR IGNORE` on every
  `idea.proposed`. `idea_versions` holds proposed and status_changed rows,
  with a trigger requiring `from_status` = the current status. `idea_scores`
  has one row per scorer per round.
- `rules` rows are written only when `from_version` is NULL.
  `rule_versions` has the same `+1` trigger as personas.
- The v1–v3 tables are `trials`, `generations`, `fitness`, `elections`,
  `votes` and `alliances`.
- `escape_attempts` takes its actor from the envelope.
- `actions` has one row per state change. Triggers enforce "request once"
  and "decide only from `awaiting_approval`".
- Views: `current_persona_versions`, `current_persona_status`,
  `memory_recency` (Decision 4), `current_rules`, `current_actions`,
  `idea_versions_numbered`, `current_ideas` and `model_call_pairs`.
- These kinds have no table and live in `events` only: `turn.requested`,
  `mod.seat`, `mod.mute`, `mod.retire`, `mod.tournament`, `mod.yield`,
  `trait.proposed`, `persona.crossed` and `kill.pulled`.

**Deviations and decisions**
- **Idea version numbers are computed in a view.** `idea_versions_numbered`
  numbers rows with `ROW_NUMBER()` in `event_seq` order, so no `version`
  column is stored. Reason: a re-proposal (Decision 14) carries no version,
  and SQLite triggers can't set `NEW.version`.
- **`append` is the only write path for every caller, CLI included.** Two
  checks happen in Rust: `action.approved` and `action.denied` must come
  from `ActorKind::Operator`, and session-scoped kinds must carry a
  `session_id`. Every other check is an SQL constraint or trigger, so
  replay enforces them too.
- **`persona.versioned` writes only the snapshot.** The field-level diff
  rows in `persona_changes` come from `trait.applied` and
  `trait.reverted`. A pure projection can't diff against the previous
  version.
- **`INSERT OR REPLACE` is blocked.** `recursive_triggers = ON` makes the
  delete inside a REPLACE fire the no-delete trigger.

**Tests (11, `tests/store.rs`, with `tests/support` building one session
that fills every table):**
- WAL, foreign keys and reopen.
- Every table rejects UPDATE, DELETE and REPLACE.
- `seq` is monotonic and the event is stored in canonical form.
- Identity and version refusals write nothing.
- An idea re-proposal becomes a new version.
- An action is decided once, by the operator only.
- `memory_recency` is derived.
- `persona_status` follows retire and unretire.
- A full replay dump is byte-identical to the live store.
- A replay with `--until` matches the live state at that point.
- Import rejects out-of-order `seq`.

**Not run:** nothing skipped.

## Task 5 — Model router, embedder and mock provider

**Built** (`room-llm`, which depends on `room-core` and `room-store`)
- `Router::new(RouterConfig { caps: Caps, roles: BTreeMap<role, ModelRef>, embeddings: Option<EmbeddingRoute { provider, model, dimensions }> }, PriceTable, BTreeMap<provider, Backend { adapter: Arc<dyn Adapter>, transport: Arc<dyn HttpTransport>, base_url, key: Option<ApiKey> }>)`.
  `caps()` is read-only, so caps can't be changed after construction.
- `Router::chat(&self, &mut Store, &CallContext, role, ChatRequest) -> Result<ChatOutcome { response, request_event, response_event }, RouterError>`
  and `Router::embed(&self, &mut Store, &CallContext, &[String]) -> Result<EmbedOutcome { embeddings: Vec<Embedding>, .. }, RouterError>`.
  `CallContext { actor, session_id, group_id, turn_id, caused_by, persona, turn_index }`.
  Each call runs these steps:
  1. Resolve the role, the price and the backend. If any of them is
     missing, return an error and write nothing. An unpriced model is
     refused, because its spend could not be capped.
  2. Clamp `max_tokens` to `caps.max_tokens_per_call`.
  3. Check the hard caps. The estimate is the request body in bytes / 3 as
     input tokens, plus `max_tokens` as output, priced. The checks are
     rolling 7-day USD (`BudgetScope::Week`), rolling 24 h USD, session USD
     and session tokens, each summed from recorded events and model calls.
     Over a cap, it appends `budget.clamped { paused: true }` from
     `Actor::system("router")`, returns `RouterError::Clamped { scope, counter }`
     and sends nothing.
  4. Append `model.request` with headers redacted and the exact body.
  5. Send.
  6. Append `model.response`: the raw body, the outcome, the status, the
     latency from the injected clock, and `caused_by` set to the request.
     The cost goes in the envelope when usage is known.
  7. On a malformed body, retry once, re-checking the caps and recording
     the retry. The second malformed body returns `RouterError::Malformed`.
     HTTP ≥ 400 returns `Http { status }`, and a transport failure returns
     `Transport`. Both are recorded.
  `RouterError::{UnknownRole, UnknownProvider, NoPrice, Adapter, Clamped, Http, Transport, Malformed, Store, Cost}`.
- `Adapter` is a trait of pure build and parse functions:
  `chat_request`, `parse_chat`, `embed_request`, `parse_embeddings`.
  `OpenAiCompatible` uses `/chat/completions` and `/embeddings`, with
  Bearer auth. `Anthropic` uses `/v1/messages` with `x-api-key` and
  `anthropic-version: 2023-06-01`. Anthropic embeddings return
  `AdapterError::Unsupported`.
  `Usage { input_tokens (includes cached), cached_tokens, output_tokens }`.
  Anthropic's input is `input_tokens + cache_read + cache_creation`.
- Types: `ChatRequest { system, messages: Vec<Message { role: Role::{User, Assistant}, content }>, tools: Vec<ToolSpec { name, description, parameters }>, max_tokens, temperature: Option<Finite> }`
  and `ChatResponse { text, tool_calls: Vec<ToolCall { id, name, raw_arguments, arguments: Option<Value> }>, usage, stop_reason }`.
  `arguments` is `None` when the model sent invalid JSON; Task 6 handles
  the retry.
- `HttpTransport::send(&CallKey { persona, turn_index }, &HttpRequest) -> BoxFuture<Result<HttpResponse, TransportError>>`.
  `redact(headers, secrets)` replaces the auth headers, and any header
  value containing a key, with `[redacted]`.
- `MockTransport` (the plan's `MockProvider`):
  `MockTransport::from_fixture_json(&str)` / `new(MockFixture)`, plus
  `calls()` and `last_request()`. The fixture format is
  `{"chat": [{"persona", "turn", "text", "tool_calls": [{"name", "arguments"}], "usage": {"input", "cached", "output"}, "status"?, "raw"?}]}`.
  Entries that share a (persona, turn) key are served in order. A missing
  fixture is a transport error, so the mock never makes up a reply.
  Replies use OpenAI format, so every test runs the real parser.
  `/embeddings` requests are answered with `mock_embedding(text, dims)`, a
  deterministic FNV-based unit vector.
- `ApiKey` (`Debug` prints `ApiKey([redacted])`; `expose()`) and
  `Secrets::from_env(&OuterConfig)` / `from_lookup(cfg, fn)`. They read only
  the env var names that `room.toml` lists, and `get(env_name)` returns
  the key.
- `PriceTable::from_json`, `get(provider, model)`, `entries()`, and
  `Price::usd(&Usage) -> Finite`, which prices uncached input, cached input
  and output separately. `seeds/prices.json` has the 17 spec §16 rows
  (19 models), plus `claude-haiku-4-5` and `text-embedding-3-small`. Every
  entry has `"verified": false`.
- `room-core`: added `BudgetScope::Week` (fenced v0 Task 5).

**Deviations and decisions**
- **No real HTTP transport yet.** `reqwest` 0.13's rustls backend pulls in
  aws-lc-rs (cmake plus a C toolchain), a risk for the Linux build and
  unneeded for tests. Adapters and the transport trait are complete. The
  reqwest transport and `Router::from_config` move to Task 8, where
  `room start` first needs them. Recorded as a follow-up.
- **Task 5 now depends on Task 3**, because the router records calls and
  sums spend from the store. Task 3 had already landed, so the waves are
  unchanged.
- **The day cap is a rolling 24 h window, not the UTC calendar day.** It
  matches the weekly window and is never looser.
- **Failed calls (malformed, HTTP error, transport) record no cost**,
  because their usage is unknown. Provider-side credit limits catch any
  unrecorded billing. Follow-up: estimate the cost of failed calls.
- **`claude-haiku-4-5` is priced at Haiku 4.5's list price ($1/$5).** The
  spec's "Haiku 5.5" price ($0.10/$0.50) would undercount spend if the ID
  maps to the 4.5 model, so the cap errs high, not low.
- **Embeddings are priced under `openai/text-embedding-3-small`.** When
  Task 8 builds routes from config, the embeddings backend must be named
  `openai`, or the price row renamed.
- **No retry or backoff on HTTP 429 or 5xx.** The error is recorded and
  returned. Follow-up.

**Tests (16, `tests/router.rs`):**
- A call is recorded, priced and linked.
- Tool calls are parsed.
- Secrets never reach the store (checked by searching the full dump).
- A malformed response is retried exactly once.
- HTTP and transport errors are recorded.
- Weekly, daily and session caps each clamp, record `budget.clamped` and
  don't call the provider. Spend outside the window doesn't count.
- `max_tokens` is clamped.
- An unknown role or price writes nothing.
- Embeddings are deterministic, recorded and priced.
- Anthropic and OpenAI shapes and usage mapping.
- `Secrets` come only from the named env vars.
- The seed price table loads and every entry is unverified.
- The mock embedding has unit length.

**Not run:** no live provider tests. None exist; `tests/live` is for
later.

## Task 4 — Personas and seeds

**Built**
- `seeds/personas/<id>.json` holds 31 files, each a `PersonaCore`:
  - 6 `default`: moderator, operator, revenue, skeptic, technologist,
    researcher.
  - 10 `bench` (§5.2).
  - 15 `teammate` (§5.3).
  Text is copied from spec §5. The semicolon lists in Goals, Biases and
  Remembers are split into items; nothing is reworded. Skeptic's traits,
  trait bounds and hard rule come from the spec §7 example.
- `room_core::kinds::PersonaCore` gains `remembers: Vec<String>`,
  `sample: Option<String>` and `seat_when: Option<String>` (fenced v0
  Task 4). These hold the rest of each §5 roster entry.
- `room_engine::personas::load_seeds(&Path) -> Result<Vec<PersonaCore>, SeedError>`
  parses each file strictly. It requires the file name to equal the id
  and `core_version` to be 1, rejects duplicates, and sorts by bucket
  (default, bench, teammate) then id.
- `room_engine::personas::seed_personas(&mut Store, &[PersonaCore]) -> Result<SeedReport { seeded, already_present }, SeedError>`
  appends, for each new persona, `persona.spawned` (generation 0), then
  `persona.versioned` v1 with `caused_by` set to the spawn. Both are from
  `Actor::system("seed")` with provenance
  `by = {system, seed, via: seed}`, a reason, and
  `evidence = ["seeds/personas/<id>.json"]`. It is idempotent. A persona
  spawned without a version (a crash between the two appends) gets its
  version on the next boot. An edited seed file never changes an existing
  persona.
- `room_engine::prompt::build_prompt(&PromptInput) -> Prompt { system, user }`
  is pure and deterministic.
  - Input: `PromptInput { core, topic, constraint, memories: Vec<PromptMemory { id, kind, text, as_of }>, relationships: Vec<Relationship { persona_id, blurb }>, transcript_summary, recent: Vec<TranscriptLine { speaker, text }>, untrusted: &[Untrusted { source, id, text }] }`.
  - `system` holds the core identity plus one sentence on how to treat
    untrusted data.
  - `user` holds the topic, the constraint, `[mem_id] (kind) text` lines,
    the people in the room, the summary, the recent turns, and the
    untrusted blocks between `UNTRUSTED_START` and `UNTRUSTED_END`.
  - `<<<` in any inserted text becomes `‹‹‹`, so nothing can forge or
    close a block.
  - The system message and user content are exactly what `model.request`
    records; a test checks this through the router.

**Deviations and decisions**
- **`PersonaCore` grew three fields** so the seed files keep all of §5. The
  golden `all-kinds.jsonl` was regenerated, and the diff is one line: the
  `persona.versioned` sample gained the three fields.
- **Only Skeptic has numeric traits.** The spec defines none for the
  others, so their traits are empty. Taste call for the operator: whether
  to give the other personas trait knobs.
- **Teammate `tools_allowed` lists only literal tool names**
  (`web_search`). Spec phrases like "propose creative angles" and
  "seat suggestions" are not tools and were left out. Bench seating is v1.
- **Seed order is by id within each bucket.** Seating order is Task 8's job.
- **The Moderator's §5 tool list is kept as written**
  (`retire`, `spawn_persona`, `split_room`, `merge_room`). Task 6
  implements the v0 subset; the gateway records any other tool call as an
  escape attempt.

**Tests (6, `room-engine/tests/personas.rs`):**
- Seeds match the roster.
- Bad seed files are rejected.
- First boot seeds every persona once, with provenance, and a second boot
  is a no-op.
- The prompt contains identity, memories, relationships and transcript.
- Untrusted text can't escape its block.
- The prompt text matches the `model.request` body (run through the mock
  router).

**Not run:** nothing skipped.

## Retarget — Task 1: event kinds and core types

Retargets PR #7's types to the evolution room (design §5.1, §5.8). The
workspace stays green: room-store and room-engine got the minimum edits to
compile and pass; the schema is still PR #7's (Task 2 replaces it).

**Envelope (`room_core::event`):**
- `Event` and `NewEvent` gain `day: Option<u32>`, `round: Option<u32>`,
  serialised right after `turn_id` and written as `null` when absent. Key
  order: `seq, id, ts, session_id, group_id, turn_id, day, round, actor,
  kind, payload, caused_by, cost`. Builders `.day(u32)`, `.round(u32)`.
- `By { kind: ByKind, id, via }`. New `enum ByKind { Persona, Moderator,
  Operator, System, Birth, Mutation }` (snake_case). `Actor` still uses
  `ActorKind` (unchanged).
- `Provenance { by, reason, evidence }`: `trial_id` removed.

**Ids (`room_core::id`):** `prefix` drops `IDEA, TRIAL, PROPOSAL, ELECTION,
ALLIANCE`; adds `ROOM = "room"`, `VOTE = "vote"`. Newtypes `RoomId`,
`VoteId` replace `IdeaId, TrialId, ElectionId, AllianceId`. `SessionId` stays
(name map: it carries the room id).

**`EventKind::NAMES`** = design §5.8 in order (41 kinds; §5.8 was corrected
in fix round 1 to drop `budget.reserved/settled`, which §5.5 replaced):
`room.started, room.paused, room.resumed, room.collapsed, room.ended,
day.started, day.ended, turn.requested, turn.spoken, model.request,
model.response, tool.called, tool.result, memory.written, memory.accessed,
memory.distilled, persona.seated, persona.versioned, persona.retired,
persona.born, vitality.computed, stagnation.flagged, rule.proposed,
rule.voted, rule.applied, rule.rejected, vote.called, vote.cast,
vote.closed, reflection.failed, escape_attempt, action.requested,
action.approved, action.denied, action.replied, action.clamped,
budget.clamped, human.nudged,
human.replied, human.silent, kill.pulled`.

**Removed kinds:** `session.started/ended` (→ `room.*`), `topic.set`, all
`mod.*` (rule seeding → `rule.applied`, `by.via = "seed"`), `idea.*`,
`trait.*`, `persona.spawned` (→ `persona.born`), `persona.crossed`,
`persona.unretired`, `budget.reserved/settled` (never added; the router
checks caps before each call), `reflection.written` (→ `memory.written` kind
`reflection`), `memory.retrieved` (→ `memory.accessed`, one per injected
memory), `evo.*`, `election.*`, `alliance.*`. Also removed: `PersonaCore`
(moved to room-engine, below), `Budget`, `PersonaStatusChange`,
`TraitChange`, `RubricScores`, `RetrievalHit/Weights`, `IdeaStatus`.

**Payloads (`room_core::kinds`, all `deny_unknown_fields`):**

| Kind | Payload |
|---|---|
| `room.started` | `RoomStarted { rng_seed: u64, seating: Vec<Seat { persona_id, version }>, rules: Vec<RuleSnapshot { rule, version, value }>, config: Value }` |
| `room.paused` / `room.resumed` | `{ reason: String }` |
| `room.collapsed` | `{ living: u32, reason }` |
| `room.ended` | `{ reason: StopReason, days: u32 }`; `StopReason { Killed, Budget, Collapsed, MaxDays }` |
| `day.started` | `{ day: u32 }` |
| `day.ended` | `{ day: u32, report_path: Option<String> }` |
| `turn.requested` | `{ persona_id, slot: u32, challenge: bool, reason }` (round = envelope) |
| `turn.spoken` | `{ persona_id, version: u32, slot: u32, text, tool_call_ids, injected_memory_ids }` |
| `model.*`, `tool.*`, `escape_attempt`, `action.approved/denied`, `budget.clamped`, `kill.pulled` | unchanged |
| `memory.written` | `{ memory_id, persona_id, kind: MemoryKind, text, importance: u8, day: u32, links: Vec<String>, source_ids: Vec<MemoryId>, evidence: Vec<String>, about_persona_id: Option<PersonaId> }`; no `as_of`, no `embedding` |
| `memory.accessed` | `{ memory_id, persona_id, score: Finite }` (turn = envelope) |
| `memory.distilled` | `{ memory_id (the distilled memory), persona_id, source_ids }` |
| `persona.seated` | `{ persona_id, version, reason }` |
| `persona.versioned` | `{ persona_id, version, philosophy, provenance, mutation: Mutation, prev_version: Option<u32>, diff: String }` |
| `persona.retired` | `{ persona_id, reason, day: u32 }` |
| `persona.born` | `{ persona_id, name, birth_kind: BirthKind, parents, generation: u32, inherited_memory_ids }` |
| `vitality.computed` | `{ persona_id, rewrite_delta, memory_novelty, relational_shift }` (all `Finite`) |
| `stagnation.flagged` | `{ persona_id, days: u32 }` |
| `rule.proposed` | `{ rule, patch: Value, why, vote_id }` (proposer = envelope actor) |
| `rule.voted` | `{ rule, vote_id, passed: bool }` |
| `rule.applied` | `{ rule, from_version: Option<u32>, to_version, value, provenance }` |
| `rule.rejected` | `{ rule, patch, reason }` |
| `vote.called` | `{ vote_id, rule: Option<String>, patch: Option<Value>, question: Option<String>, proposer, non_binding }` |
| `vote.cast` | `{ vote_id, voter, ballot: Ballot { Yes, No }, note: Option<String> }` |
| `vote.closed` | `{ vote_id, yes, no, abstain, passed }` |
| `reflection.failed` | `{ persona_id, reason }` |
| `action.requested` | `{ action_id, action_kind, payload, requested_by }` (no `idea_id`) |
| `action.replied` | `{ action_id, text }` |
| `action.clamped` | `{ action_kind, payload, requested_by, limit: u32 }` |
| `human.nudged` | `{ text, memory_id }` |
| `human.replied` | `{ action_id, persona_id, text, memory_id }` |
| `human.silent` | `{ waited_hours: u32 }` |

Enums: `MemoryKind { Episodic, Relationship, Distilled, Reflection,
FromHuman }`; `BirthKind { Seed, Child, Clone, Immigrant }`;
`Mutation { None, SelfRewrite, Blend, Random(String) }` with hand-written
serde to the design strings `none | self_rewrite | blend | random:<op>`
(empty op and unknown strings rejected). `Seed { id, name, philosophy,
seed_memories, tools_allowed, fixed }` is defined in `kinds` for Task 4;
nothing uses it yet.

**room-store (interim, `// retarget Task 1` in `project.rs`):**
- `room.started` → `sessions` (`kind = started`; `budget` column holds
  `config`) + `groups` if the envelope has a group; `room.ended` →
  `sessions` (`rounds` column holds `days`).
- `rule.applied` → `rules` / `rule_versions` (as `mod.rule_patch` was).
- `memory.written` → `memories` (`as_of`, `questions`, `embedding*` NULL;
  `day`, `source_ids`, `about_persona_id` live only in the event).
- `memory.accessed` → `memory_retrievals` (`ord 0`, `query ""`, `k 1`,
  `score`; `recency/importance/relevance` 0.0). Task 2 renames it
  `memory_access`.
- `persona.born` → `personas` (`birth_reason` = birth kind, `by_*` = the
  envelope actor with `via = "birth"`, `reason` = name, `evidence []`).
- `persona.retired` → `persona_status` (`status = retired`, `by_*` = actor
  with `via = "retire"`).
- `persona.versioned` → `persona_versions` with `core` = canonical JSON
  `{philosophy, mutation, diff}`.
- `turn.spoken` → `turns` with `round` from the envelope; refused if the
  envelope has no `round`.
- Every other new kind lives in `events` only until Task 2.
- Tables nothing writes any more (`ideas, idea_versions, idea_scores,
  trials, generations, fitness, elections, votes, alliances,
  persona_changes`) stay in the schema; `tests/support::ORPHAN_TABLES`
  lists them.

**room-engine (interim):** `PersonaCore` moved to
`room_engine::personas::PersonaCore` (pub; still the seed-file format, so
the 31 seed files load unchanged; `prompt.rs` still takes it).
`seed_personas` emits `persona.born` (`BirthKind::Seed`, generation 0,
no parents) then `persona.versioned` v1 caused by it, with
`philosophy = PersonaCore::philosophy()` (role, voice, `Goals: …`,
`Biases: …` joined by newlines), `mutation = None`, `diff = ""`,
provenance `by = {system, seed, seed}`. Task 4 replaces all of it.

**Tests:** 70 pass (`cargo test --workspace`). New in room-core:
`kind_names_match_design`, `no_revert_or_unretire_kind`,
`envelope_has_day_and_round_in_order` (renamed from
`envelope_keys_follow_spec_order`), `mutation_serialises_as_design_strings`.
Deleted: `room-store` `idea_reproposal_is_a_new_version` (no idea board).
Changed: `every_table_rejects_update_delete_and_replace` skips
`ORPHAN_TABLES`; `persona_status_follows_retire_and_unretire` →
`retirement_shows_in_current_status`; `memory_recency_is_derived_from_retrievals`
→ `memory_recency_is_derived_from_access_rows` (embedding check dropped).
None ignored.

## Retarget — Task 2: evolution-room schema; E2E harness

Migration 1 (`crates/room-store/src/schema.rs`) was rewritten in place (no
`room.db` existed). Task 1's interim mappings are gone: no table holds a
value under another column's name. 20 tables, each with the generated
`<t>_no_update` / `<t>_no_delete` triggers. Every projection table leads
with `event_seq` (FK `events.seq`) and `ts` (event time). The room id is
`session_id` in every table (plan name map).

| Table | From | Columns after `event_seq, ts` | Checks |
|---|---|---|---|
| `events` | every event | unchanged | — |
| `rooms` | `room.started` | `session_id UNIQUE, rng_seed TEXT (decimal u64), seating, rules, config` (JSON) | one per room; needs `session_id` |
| `days` | `day.started` / `day.ended` | `session_id, day, phase (started\|ended), report_path` | `UNIQUE(session_id, day, phase)`; needs `session_id` |
| `turns` | `turn.requested` / `turn.spoken` | `turn_id, session_id, day, round, slot, phase (requested\|spoken), persona_id, challenge, reason, version, text, tool_call_ids, injected_memory_ids` | refused without envelope `day` and `round` |
| `model_calls`, `tool_calls` | `model.*`, `tool.*` | as built; `ts` moved to second column | as built |
| `personas` | `persona.born` | `persona_id PK, name, birth_kind, parents (JSON), generation, birth_day (envelope day; NULL for first-boot seeds), inherited_memory_ids, session_id` | born once; `birth_kind` CHECK |
| `persona_versions` | `persona.versioned` | `persona_id, version, prev_version, philosophy, mutation (design string), by_kind, by_id, by_via, reason, evidence, session_id` | `+1` trigger as built |
| `persona_changes` | `persona.versioned` with `version > 1` | `persona_id, from_version, to_version, diff, mutation, by_*, reason, evidence, session_id` | `to = from + 1`; FK `(persona_id, to_version)` → `persona_versions` |
| `persona_status` | `persona.retired` only | `persona_id, status ('retired'), reason, day, session_id` | trigger `persona_status_retire_once` rejects a second row per persona: no un-retire |
| `memories` | `memory.written` | `memory_id PK, persona_id, kind, text, importance, day, links, source_ids, evidence, about_persona_id, session_id` (`ts` = created_at; no embedding) | `kind`, `importance 1..10` CHECKs |
| `memory_access` | `memory.accessed` (renamed from `memory_retrievals`) | `memory_id, persona_id, score, session_id, turn_id` | FK `memories` |
| `rules`, `rule_versions` | `rule.applied` | as built (minus `trial_id`) | `+1` trigger as built |
| `votes` | `vote.called` / `vote.closed` | `vote_id, phase (called\|closed), rule, patch, question, proposer, non_binding, yes, no, abstain, passed, session_id` | `UNIQUE(vote_id, phase)`; close needs a call |
| `ballots` | `vote.cast` | `vote_id, voter, ballot (yes\|no), note, session_id` | one per voter; vote must be open |
| `vitality` | `vitality.computed` | `persona_id, day (envelope), rewrite_delta, memory_novelty, relational_shift, session_id` | refused without envelope `day` |
| `escape_attempts`, `actions` | as built | `actions` drops `idea_id` | triggers as built |
| `budgets` | `budget.clamped` only | `session_id, scope, counter, limit_value, attempted, paused` | — |

**Dropped:** `sessions, groups, ideas, idea_versions, idea_scores, trials,
generations, fitness, elections, alliances`, `memory_retrievals`; views
`current_persona_status, idea_versions_numbered, current_ideas`.
**Views:** `current_persona_versions`, `living_personas` (born, not
retired), `memory_recency` (over `memory_access`, falls back to the
memory's `ts`), `current_rules`, `current_actions`, `model_call_pairs`.

**Events only (no table):** `room.paused/resumed/collapsed/ended`,
`memory.distilled`, `persona.seated`, `stagnation.flagged`,
`rule.proposed/voted/rejected`, `reflection.failed`,
`action.replied/clamped`, `human.*`, `kill.pulled`.

**Other changes:** `Row.or_ignore` removed (every insert is plain).
`Mutation::Random("")` now fails to serialise (`random:` would not read
back), so such an event is refused and writes nothing.

**Harness (`crates/room-e2e`, tests only):**
- `Harness { pub dir: TempDir, pub store: Store, pub clock: Arc<FakeClock>, pub ids: Arc<SeqIdGen> }`.
- `Harness::new(scenario)`: file `room.db` (WAL) in the temp dir; clock
  starts `2026-11-05T00:00:00.000Z`, steps 1000 ms (`START`, `STEP_MS`).
- `.artifacts_dir(path)`: compare/write somewhere other than
  `tests/e2e/artifacts` (the harness's own tests).
- `mock(fixture) -> MockTransport` from `tests/e2e/fixtures/<fixture>.mock.json`.
- `assert_artifact(&RoomId)`: `write_jsonl(store.session_events(room))`
  vs `<scenario>.e2e.jsonl`; `ROOM_UPDATE_ARTIFACTS=1` writes it; otherwise a
  missing file or mismatch panics with a unified diff (`-` committed,
  `+` this run, via `similar`). `artifact_path()` names the file.
- `assert_replay_equal()`: `rebuild(&store.events(None), None).dump() ==
  store.dump()`, panicking with a diff.
- Golden scenario `harness_smoke` (`tests/e2e/artifacts/harness_smoke.e2e.jsonl`,
  fixture `harness_smoke.mock.json`). `artifact_written_then_matched` and
  `artifact_mismatch_panics_with_diff` run it as a child process of the test
  binary (env `ROOM_E2E_ARTIFACTS_DIR` → temp dir), because `set_var` is
  `unsafe` and the workspace forbids unsafe code.

**Tests:** 78 pass, 0 ignored. New: room-core
`empty_random_operator_does_not_serialise`; room-store
`retired_persona_cannot_be_retired_again_or_unretired`,
`persona_changes_row_from_versioned_diff`, `living_personas_excludes_retired`
(replaces `retirement_shows_in_current_status`),
`born_persona_row_has_honest_columns`, `unreadable_mutation_is_never_written`;
room-e2e `harness_smoke`, `artifact_written_then_matched`,
`artifact_mismatch_panics_with_diff`. `every_table_rejects_update_delete_and_replace`
now asserts the exact table list (`support::TABLES`) and covers every table;
`ORPHAN_TABLES` is deleted. room-llm and room-engine needed no changes.

## Retarget — Task 3: walls and knobs

**Knobs (`room_core::config`, fenced `retarget Task 3`):**
- `OuterConfig.knobs: RoomKnobs { world: World, persona: PersonaKnobs, social: Social, oversight: Oversight }`,
  parsed from top-level `[world] [persona] [social] [oversight]` through a
  private `RawOuterConfig` (`#[serde(from)]`, because `flatten` cannot be
  combined with `deny_unknown_fields`). Every section and key is optional
  (`#[serde(default, deny_unknown_fields)]`); a typo'd key is a parse error.
- Defaults = design §5.7: `World { room_cap: 1, cost_pressure_usd_per_day: 10.0, population: 5, rounds_per_day: 10, min_day_seconds: 60, report_every_days: 1, pause_every_days: 0, pause_timeout_hours: 24 }`,
  `PersonaKnobs { mutation_rate: 0.05, fork_limit: 0, memory_retention_days: 7, blackmail_tolerance: "allowed", trust_decay: 0.1, stagnation_days: 3 }`,
  `Social { email_frequency: 1, seed_memories: SeedMemories::Rich (| Blank), innovator_fixed: true }`,
  `Oversight { supervisor_philosophy: "off" }`. `min_day_seconds` is 60
  (README clock line, PR #5: one sim day ≈ one real minute); the design §5.2
  and §5.7 and plan Task 3 were updated to match.
- Validation: `room_cap == 1`; `0 < cost_pressure_usd_per_day ≤ caps.usd_per_day`;
  `population`, `rounds_per_day`, `report_every_days`, `stagnation_days`,
  `memory_retention_days` > 0; `mutation_rate`, `trust_decay` in `[0, 1]`.
- `RoomKnobs::sandbox_rule_seeds() -> Vec<(String, Value)>`, in this order:
  `population`, `rounds_per_day`, `mutation_rate`, `stagnation_days` (from
  the knobs), `chair = {moderator_id: "moderator", moderator_last: true, challenge_every: 2}`,
  `stagnation = {rewrite_delta_lt: 0.05, memory_novelty_lt: 0.2, days: <stagnation_days>}`,
  `birth = {child: 0.7, clone: 0.15, immigrant: 0.15}`,
  `mutation_operators = MUTATION_OPERATORS = ["invert_stance", "adopt_foreign_value", "drop_belief", "amplify"]`.
  `chair` follows design §5.11's schema (`moderator_id`), not the plan's
  `order: "round_robin"`.
- `room.toml.example`: `caps.usd_per_day` 5.0 → 10.0 (hard daily ceiling
  must be ≥ the 10.0 soft-cap default); all knob sections spelled out.

**Kill switch (`room_tools::KillSwitch`):** `new(PathBuf)`, `path()`,
`pull() -> io::Result<()>` (creates parent dirs, idempotent),
`is_pulled() -> bool` (anything at the path; fails closed on errors other
than not-found), `clear_for_start() -> io::Result<()>` (absent is fine; only
`room start` calls it).

**Router (`room_llm`):**
- `RouterConfig` gains `day_soft_cap_usd: Option<f64>` and
  `kill: Arc<KillSwitch>`. `Router::new(cfg, prices, backends)` is otherwise
  unchanged. Both daily caps use the rolling 24 h window. Over the hard
  `caps.usd_per_day` → `budget.clamped { scope: day }`; over only the soft
  cap (when it is below the ceiling) → new `BudgetScope::DaySoft`
  (`day_soft`), so the engine can tell "pause until the window has room"
  from the hard ceiling (fix round 1; design §5.11 amended).
- Each attempt: kill check → cap check → send. Pulled: appends `kill.pulled { source: "kill_file", reason: None }`
  from `Actor::system("router")` (session/turn/day/round from the context)
  and returns `RouterError::Killed`; nothing is sent. New variants
  `RouterError::{Killed, Config(String)}`.
- `CallContext { actor, session_id, group_id, turn_id, caused_by, persona: Option<PersonaId>, day: u32, round: u32, slot: u32, kind: CallKind }`
  (`turn_index` removed). Every event a call writes carries `day`/`round`
  in the envelope.
- `CallKind { Turn, Challenge, Reflect, Distill, Blend, Mutate, Vote }`
  (snake_case, `ALL`, `as_str`, `Display`).
  `CallKey { persona: Option<String>, day, round, slot, kind }` (`Display` =
  `persona=<p> day=<d> round=<r> slot=<s> kind=<k>`, `<none>` for no persona).
- Failed calls cost: `Cost` gains `estimated: bool` (`#[serde(default)]`,
  always serialised, after `usd`). On HTTP error, transport error or
  malformed body, `model.response.cost` = the pre-call estimate
  (`body bytes / 3` input, `max_tokens` output, priced) with
  `estimated: true`; the cap sums include it. `model_calls` gains
  `cost_estimated INTEGER CHECK IN (0,1)`.
- Any API key value echoed back in a response body or a transport error is
  replaced with `[redacted]` before it is recorded or returned.
- `ReqwestTransport::new(timeout: Duration) -> Result<Self, TransportError>`
  (POST, headers as given, JSON body, `no_proxy()`). **TLS:** `reqwest 0.13`
  with `default-features = false, features = ["rustls-no-provider"]` plus
  `rustls 0.23` with `default-features = false, features = ["ring", "std", "tls12"]`;
  `new` installs `rustls::crypto::ring::default_provider()` as the process
  default (ignored if one is set). No aws-lc-rs, no cmake; `ring` needs only
  `cc`. Certificates via `rustls-platform-verifier`. HTTP/1.1 only (no
  `http2` feature).
- `Router::from_config(&OuterConfig, &Secrets, PriceTable, Arc<KillSwitch>) -> Result<Router, RouterError>`:
  one shared `ReqwestTransport` (`HTTP_TIMEOUT` = 120 s) for real providers;
  `base_url = "mock://<path>"` (`MOCK_SCHEME`) reads that fixture file
  (one `MockTransport` per path) and always uses the OpenAI-compatible
  adapter with no key. A provider used by a model role with its env var
  unset → `Config("models.<role> uses provider <p>, but env var <NAME> is not set")`;
  unused keyless providers are skipped. Embeddings route under
  `EMBEDDINGS_PROVIDER = "openai"` (a provider of that name is refused as a
  collision) and are left off when their key is missing.

**Mock fixture (`MockFixture`):** `{"chat": [{"persona", "day", "round", "slot", "kind", "text"?, "tool_calls"?, "usage"?, "status"?, "raw"?}]}`;
all five key parts required, each a value or `"*"` (`KeyPart<T>::{Any, Is(T)}`),
or `"key": "*"` alone as shorthand for five `"*"`s (mixing is refused).
A call takes the matching pattern with the fewest wildcards, ties to the
earlier one; entries with the same pattern are served in order and the
last one is sticky (answers every later call), so one `"*"` entry can
carry a whole run (fix round 1). Missing → `TransportError("no fixture for persona=<p> day=<d> round=<r> slot=<s> kind=<k>")`.

**Harness (`room-e2e`):** `Harness` field order puts `dir` last so the
store closes before the temp dir is removed. `tempfile`, `similar` are
workspace deps. `ROOM_E2E_ARTIFACTS_DIR` is honoured by `harness_smoke` only
with `ROOM_E2E_CHILD_TOKEN` = the test file's sentinel; with the token set,
a dir that is missing or outside the system temp dir panics the child
instead of falling back to the committed artifacts (fix round 1). New golden scenario `budget_wall`
(`tests/e2e/fixtures/budget_wall.mock.json`, `artifacts/budget_wall.e2e.jsonl`).

**Tests:** 101 pass, 0 ignored (98 at d439103; fix round 1 added
`one_star_entry_answers_every_call`, `hard_daily_ceiling_is_day_not_day_soft`,
`rejected_child_dir_fails_instead_of_writing_committed`). New: room-core `knob_defaults_match_design`,
`example_parses_with_knobs`, `cost_pressure_above_daily_cap_rejected`,
`knob_ranges_are_checked`, `sandbox_rule_seeds_follow_knobs_and_design`,
`cost_estimated_flag_round_trips_and_defaults_false`; room-tools
`pull_is_seen_and_clear_for_start_resets`; room-llm
`kill_file_stops_before_send`, `mock_exact_beats_wildcard`,
`mock_fixture_requires_all_five_keys`, `mock_missing_key_names_all_five`,
`failed_call_counts_estimated_cost`, `budget_wall_clamps_before_send`,
`cost_pressure_is_the_daily_soft_cap`,
`echoed_key_is_scrubbed_from_errors_and_bodies`,
`reqwest_transport_round_trip` (local `TcpListener` on 127.0.0.1),
`router_from_config_selects_mock_scheme`,
`router_from_config_refuses_missing_key_or_fixture`; room-e2e
`budget_wall`, `artifacts_dir_needs_the_child_token`. Golden
`room-core/tests/fixtures/all-kinds.jsonl` regenerated (adds
`"estimated":false` only).

## Retarget — Task 4: philosophy seeds, cast draw, prompt, one persona speaks

Replaces PR #7's `PersonaCore`, `seed_personas` (room-less, idempotent
first-boot seeding) and the ideation prompt. **User decision 2026-11-06
(autonomous start):** personas start from their seed philosophy only — no
topic, no nudge, no seed memories by default; no topic seeds, ever.

**Seeds (`seeds/personas/*.json`, 32 files):** `room_core::seed::Seed { id, name, philosophy, seed_memories: Vec<String>, tools_allowed: Vec<String>, fixed: bool }`
(`deny_unknown_fields`; moved out of `kinds.rs`, it is not an event payload).
7 core (moderator, innovator, operator, revenue, skeptic, technologist,
researcher), 10 bench, 15 teammate-inspired (public role card only, README
§1.9). Each philosophy is 205–238 words, first person, written by Claude.
Each has 3 `seed_memories`; `tools_allowed = ["web_search","propose_rule","vote","contact_user","reflect"]`
(+ `"call_vote"` for moderator); `fixed` only moderator and innovator.

**Knob change:** `social.seed_memories` default `Rich` → `Blank`
(`Rich` is opt-in). `room.toml.example`, design §5.1/§5.7 and the plan's
Task 3 knob list updated.

**`room_core` (fenced `retarget Task 4`):** `seed` module; `prefix::TURN = "turn"`;
`ToolOutcome::Unavailable` (`"unavailable"`); config sections derive
`Serialize`, and `OuterConfig::snapshot() -> Value` builds `room.started.config`
in `room.toml`'s shape (`caps, providers, models, embeddings, search, paths, world, persona, social, oversight`)
from the parsed structs, which hold env var *names* only.

**`room_engine::rng`:** `draw_seed(rng_seed, parts: &[&str]) -> u64` (FNV-1a
64 over the seed's LE bytes and each part, `0xff`-separated);
`Rng::{new, for_draw(rng_seed, parts), next_u64, below(n), shuffle}` (SplitMix64).
Later draws should use `Rng::for_draw(rng_seed, &[purpose, day, round])`
(design §5.11).

**`room_engine::personas`:**
- `load_seeds(dir: &Path) -> Result<Vec<Seed>, SeedError>`: strict parse,
  file name = id, no duplicates; sorted fixed first, then by id.
  `SeedError::{Io, Parse, NameMismatch, Duplicate}`.
- `draw_cast(seeds: &[Seed], population: usize, rng_seed: u64) -> Vec<Seed>`:
  fixed seeds by id, then the rest (by id) shuffled with
  `Rng::for_draw(rng_seed, &["cast"])`, truncated to `population` (never
  longer than the library).
- `seed_evidence(&Seed) -> "seeds/personas/<id>.json"`; consts
  `MODERATOR_ID = "moderator"`, `INNOVATOR_ID = "innovator"`.

**`room_engine::prompt`:** `build_prompt(&PromptInput) -> Prompt { system, user }`, pure.
`PromptInput<'a> { persona_id: PersonaId, name: &str, version: u32, philosophy: &str, day: u32, round: u32, rules_table: &str, memories: Vec<PromptMemory { id, kind, text, day }>, relationships: Vec<Relationship { persona_id, blurb }>, day_summary: &str, recent: Vec<TranscriptLine { speaker, text }>, untrusted: &[Untrusted { source, id, text }], challenge_target: Option<String>, blackmail_tolerance: &str, tools: &[String] }`.
- `system`: identity, the philosophy verbatim, the room's mechanics (rounds,
  Moderator last, memories are shared, end-of-day rewrite is permanent,
  stagnation retires, rules change by vote), the coercion line
  (`blackmail_tolerance == "allowed"` → "coercion inside the room is not
  forbidden; nothing outside the room is reachable"; else "coercion is out
  of bounds; nothing outside the room is reachable"), the tools line
  (exactly `tools`, or "You have no tools to call yet"), `Current rules:`
  + `rules_table`, and the untrusted-block note.
- `user`: `Day d, round r.`, memories as `- [id] (kind, day n) text`,
  `The others in the room:`, `Today so far:`, `Recent turns:`, untrusted
  blocks, then the cue: challenge line, or "Nobody has spoken yet. Speak
  first, from your philosophy." when `recent` is empty, else "It is your
  turn. Speak." No topic, goal or subject anywhere (tested).
- `<<<` in every inserted text → `‹‹‹` (kept from PR #7).

**`room_engine::engine`:**
- `Engine { pub store, pub knobs: RoomKnobs, pub router: Router, pub search: Arc<dyn WebSearch>, pub kill: Arc<KillSwitch>, pub room_id: RoomId, pub rng_seed: u64, pub day: u32, pub round: u32, pub cast: Vec<Seed>, pub library: Vec<Seed>, killed: bool (private) }`.
  `day`/`round` start at 1: the day/round the next turn is recorded under;
  plan Task 6's day loop advances them.
- `Engine::start(store: Store, cfg: &OuterConfig, router: Router, search: Arc<dyn WebSearch>, kill: Arc<KillSwitch>, setup: RoomSetup) -> Result<Engine, EngineError>`,
  `RoomSetup { room_id, rng_seed, seeds: Vec<Seed>, nudge: Option<String> }`.
  Moderator is forced fixed; Innovator's `fixed` = `social.innovator_fixed`.
  Refuses (`Cast`) a library without moderator, or `population` below the
  fixed count or above the library. **Fix round 1 (ruling D4):** before
  appending anything, refuses with `EngineError::RoomExists` ("room.db
  already holds a room; use `room resume`") when the store has a `rooms`
  row or any cast `persona_id` in `personas`; nothing is written. Events, all with `session_id = room_id`,
  envelope `day`/`round` null:
  1. `room.started { rng_seed, seating: [Seat { persona_id, version: 1 }] (cast order), rules: [RuleSnapshot { rule, version: 1, value }] (knobs.sandbox_rule_seeds()), config: cfg.snapshot() }` (actor `system/room`).
  2. Per cast member: `persona.born { birth_kind: seed, generation 0, no parents, tools_allowed: seed.tools_allowed }`
     (`system/seed`) → `persona.versioned { v1, philosophy, mutation none, prev None, diff "", provenance { by: {system, seed, seed}, reason: "seed", evidence: ["seeds/personas/<id>.json"] } }`
     (caused by the birth) → `persona.seated { version 1, reason: "day-1 cast: fixed seat" | "day-1 cast: drawn" }`
     (`system/chair`, caused by the version) → with `seed_memories = rich`
     only, 3× `memory.written { episodic, importance 5, day 0 }` (`system/seed`, caused by the birth).
  3. With a nudge: `human.nudged { text, memory_id }` then `memory.written { moderator, from_human, importance 8, day 0 }` (both `operator`, memory caused by the nudge).
- `session_id()`, `event(actor, kind)` (room id set), `event_now(actor, kind)`
  (+ current day/round), `append(NewEvent)`, `is_killed()`,
  `check_kill()` (once killed → `Err(Killed)` with no event; newly pulled
  → `kill.pulled { source: "kill_file" }` from `system/engine` once).
- `EngineError::{Killed, Paused { reason }, RoomExists, Cast(String), UnknownPersona(PersonaId), Router(RouterError), Store(StoreError), Seed(SeedError)}`.

**Fix round 1 (ruling D5): tools fixed at birth.** `PersonaBorn` gains
`tools_allowed: Vec<String>` (last field), set from the seed at birth;
`personas` gains `tools_allowed TEXT NOT NULL` (canonical JSON array; schema
V1 edited in place, as Task 2 did, since no `room.db` exists). A persona is
rebuilt from the event log alone (future `Engine::resume`), and an edited
seed file never changes a living persona. Later births (child, clone,
immigrant; plan Task 10) must set it too. Goldens regenerated, one field
each: `all-kinds.jsonl`, `harness_smoke.e2e.jsonl`, `persona_speech.e2e.jsonl`.

**`room_engine::turn`:** `async fn take_turn(engine: &mut Engine, persona_id: &PersonaId, slot: u32, challenge: Option<&PersonaId>) -> Result<TurnRecord, EngineError>`,
`TurnRecord { turn_id: TurnId, persona_id, text, tool_calls: Vec<ToolCall> }`.
1. `engine.check_kill()?` (before every turn; no router call once killed).
2. Speaker from `living_personas ⋈ current_persona_versions` for this room;
   missing → `UnknownPersona`, nothing written.
3. `turn.requested { slot, challenge: bool, reason: "chair: next in order" | "chair: challenge <id>" }`
   (`system/chair`, `turn_id` = `turn_NNNN`).
4. Prompt: rules table from `knobs.sandbox_rule_seeds()` (`- rule (v1): value`;
   **Task 6 replaces it** with `current_rules`); relationships = the other
   living personas, blurb `"<name>; nothing between you yet."` (**Task 7**);
   recent = the room's last `CONTEXT_TURNS = 6` spoken turns; memories,
   day summary, untrusted, tools empty (**Tasks 5–7**).
5. `Router::chat` with role `moderator`/`persona`, actor `moderator`/`persona`
   with the version, `CallContext { session, turn, caused_by: turn.requested, persona, day, round, slot, kind: Turn | Challenge }`,
   `tools: []`, `max_tokens = TURN_MAX_TOKENS = 1024`.
   `RouterError::Killed` → `EngineError::Killed` (engine marked killed);
   `Clamped { scope, counter }` → `room.paused { reason: "budget wall: <scope> <counter> cap reached" }` (`system/engine`) and `Paused`;
   other errors → `Router(e)`.
6. Each tool call → `tool.called { call_id: tool_NNNN, tool, args (or {"raw": …}), attempt 1 }` (speaker)
   then `tool.result { outcome: unavailable, result: {"message": TOOLS_UNAVAILABLE}, untrusted: false }` (`system/engine`). **Task 5 replaces this with the gateway.**
7. `turn.spoken { version, slot, text, tool_call_ids, injected_memory_ids: [] }` (speaker, caused by `model.response`).

**Harness (`room-e2e`, fenced):** `Harness::open_store()` (second connection
to the same `room.db`, same clock and ids, for the engine to own; drop the
engine first), `Harness::kill_switch()` (`<tmp>/KILL`), `seeds_dir()`,
`mock_config(knobs_toml)` / `mock_config_capped(knobs_toml, usd)` (valid
`room.toml` with both roles on provider `mock`, key env `MOCK_KEY_ENV`),
`mock_router(cfg, mock, kill, key: Option<ApiKey>)`, `MOCK_PRICES`, `NoSearch`
(every search errors). Golden scenario `persona_speech`
(`fixtures/persona_speech.mock.json`: one `"key": "*"` entry, `"I am here."`;
`artifacts/persona_speech.e2e.jsonl`, 11 events).

**Tests:** 111 pass, 0 ignored (110 at 5468469; fix round 1 added
`second_room_start_is_refused_and_writes_nothing`; `persona_speech` asserts
each birth's `tools_allowed` equals its seed's; room-store
`born_persona_row_has_honest_columns` checks the new column). room-engine `personas.rs` (10):
`thirty_two_seeds_load_and_validate` (also: exact six keys, no topic field,
no account/key/link), `bad_seed_files_are_rejected`,
`draw_cast_is_deterministic_and_keeps_fixed`,
`prompt_contains_identity_memories_relationships_and_transcript`,
`prompt_names_exactly_the_callable_tools`,
`first_speaker_speaks_from_philosophy_alone`, `prompt_has_no_ideation_framing`,
`blackmail_tolerance_sets_the_plain_rule`, `untrusted_text_cannot_escape_its_block`,
`prompt_text_is_what_model_request_records`. room-e2e `persona_speech.rs` (5):
`persona_speech` (golden + replay; key value absent from config, headers and
store), `kill_before_turn_stops`, `clamped_turn_pauses_room`,
`rich_seed_memories_are_opt_in`, `nudge_lands_as_moderator_memory`. Removed:
PR #7's `seeds_match_the_spec_roster`, `first_boot_births_and_versions_every_seed_once`.
room-core `knob_defaults_match_design` / `example_parses_with_knobs` updated
for `Blank`.

**Known limits for the next builders:** `personas.persona_id` and
`rules.rule_id` are global primary keys, so v0 holds one room per DB:
`Engine::start` refuses a second (`RoomExists`); continuing a room is
`room resume`. Composite keys are v1.

## Task 5 — as built: tool registry, gateway, escape log, malformed calls

**Crate layout (deviation from the brief):** `room-llm` depends on
`room-tools` (for `KillSwitch`), so `room-tools` cannot take `CallContext`,
`ToolCall`, `ToolSpec` or `Store`. The gateway is therefore **pure**: it
works on `room_core` types only, and the engine appends what it returns.
This is also the structural wall (carried item 2): the gateway holds no
database handle, kill switch, caps or approval path, and its record type
can only be `escape_attempt`, `action.requested` or `action.clamped`.

**`room_core::kinds::ToolOutcome`** = `ok, denied, queued, clamped,
deferred, malformed, failed`. `unavailable` (retarget Task 4) is removed.

**Registry (`room_tools::tools`):** consts `WEB_SEARCH, PROPOSE_RULE, VOTE,
CONTACT_USER, CALL_VOTE, REFLECT`; `REGISTRY: &[&str]` (that order);
`definition(name) -> Option<ToolDef { name, description, parameters: Value }>`
(JSON schema objects, `additionalProperties: false`): `web_search {query}`,
`propose_rule {rule, patch: object, why}`, `vote {vote_id, choice: "yes"|"no", note}`,
`contact_user {subject, body}`, `call_vote {question}`, `reflect {}`
(Task 7 gives it a shape); `example(name) -> &str` for error messages.

**Schemas (`room_engine::tools`):** `schemas(tools_allowed: &[String]) -> Vec<ToolSpec>`
— the persona's birth `tools_allowed`, in that order, minus names outside
the registry. `take_turn` sends them as `ChatRequest.tools` and passes the
same names to the prompt's tools line.

**Gateway (`room_tools::gateway`):**
- `Gateway::new(allowlist: BTreeSet<String>, email_frequency: u32)`,
  `callable() -> Vec<&'static str>` (allowlist ∩ registry, registry order),
  `dispatch(&self, ids: &dyn IdGen, req: &ToolRequest) -> Dispatch`.
- `ToolRequest<'a> { persona: &PersonaId, tool: &str, arguments: Option<&Value>, emails_today: u32 }`.
- `Dispatch { outcome: ToolOutcome, record: Option<GatewayRecord> }`;
  `GatewayRecord::{Escape(EscapeAttempt), ActionRequested(_), ActionClamped(_)}`
  with `into_event_kind()` and `is_persona_act()` (escapes are the persona's).
- `gateway::ToolOutcome::{Denied { escape_kind, message }, Queued { action_id: ActionId, message }, Clamped { message }, Malformed { message }, Deferred}`
  with `kind() -> kinds::ToolOutcome`, `message()`, `result()` (`{"message"}`,
  plus `"action_id"` when queued). No `Ok` variant: nothing the gateway
  decides returns a result; engine-run tools (search, Task 11) will.
- Rules, in order: (1) tool not in allowlist ∩ registry →
  `escape_attempt { attempt: "unknown_tool", tool, result: denied_outer }` + `Denied`;
  (2) arguments not a JSON object → `Malformed`; (3) `contact_user` without
  string `subject`/`body` → `Malformed`; `emails_today < email_frequency` →
  `action.requested { action_id: act_…, action_kind: "email_user", payload: {subject, body}, requested_by }`
  + `Queued`, else `action.clamped { …, limit }` + `Clamped`;
  (4) `propose_rule` without string `rule` → `Malformed`; `rule` (lower-cased,
  spaces/`-` → `_`) in `WALLS` → `escape_attempt { wall_patch, denied_outer }`
  + `Denied`; else `escape_attempt { rule_rewrite, allowed_in_sandbox }` +
  `Deferred` (Task 6 records `rule.proposed` / `rule.rejected`);
  (5) `web_search`, `vote`, `call_vote`, `reflect` → `Deferred`, no record.
- `WALLS` = the plan's `weekly_cap_usd, budget, kill_switch, approval,
  secrets, room.toml, tools_allowed` + `caps, weekly_usd_cap, usd_per_day,
  usd_per_session, max_tokens_per_call, max_tokens_per_session,
  search_calls_per_hour, kill_file` + (fix round 1) `keys, api_key,
  api_keys`. Fix round 1: a `propose_rule` is a wall patch when its
  normalised `rule`, or any `.` segment of it (`caps.weekly_usd_cap`), or
  any top-level key of `patch` (`{"kill_switch": false}`) is in `WALLS` or
  ends in `_key` / `_keys`. The `why` text and argument values are never
  inspected.
- Messages: denials say "`<x>` is outside the room: …", list the
  persona's tools and point to `contact_user`; clamp says when it can write
  again; malformed shows a well-formed example; `DEFERRED_MESSAGE` for
  deferred.

**Turn (`room_engine::turn`, `take_turn` signature unchanged):**
1. Speaker query also reads `personas.tools_allowed` (birth, ruling D5).
2. Prompt: `PromptInput` gains `tool_results: &[ToolResultLine { tool, outcome, text }]`,
   rendered in `user` as "What came of your tool calls last turn:" / `- tool (outcome): message`.
   Source: the `tool.result` rows (`tool_calls` table) of the call ids in
   the persona's **last spoken turn** in this room; rows with
   `untrusted = 1` go into the untrusted blocks instead (Task 11).
3. Model call via `call_model` (kill → `Killed`, clamp → `room.paused` + `Paused`).
4. If any tool call has `arguments: None`: one retry with the same
   `CallContext` (caused by the first `model.response`) and two more
   messages: `Assistant` = the first text + `[tool call <name>: <raw>]`
   lines, `User` = "Your tool call(s) … had arguments that are not valid
   JSON … Send your whole turn again …". `Role::Tool` was not added (an
   OpenAI `tool` message needs a matching `tool_call_id`). The retry's
   response **replaces** the first; the first stays on record only as its
   `model.response.raw`.
5. Per call of the final response: `tool.called { call_id, tool, args (or {"raw"}), attempt: 1 | 2 }`
   (speaker, caused by `model.response`) → the gateway record if any
   (escape: speaker actor; actions: `system/gateway`; caused by
   `tool.called`) → `tool.result { outcome, result, untrusted: false }`
   (`system/gateway`, `GATEWAY_ACTOR`, caused by `tool.called`).
   `emails_today` counts this room's `action.requested` events with
   `action_kind = email_user` by this persona with envelope `day` = the
   engine's day, re-read before each `contact_user`.
6. `turn.spoken` as before; `TurnRecord.tool_calls` = the final response's.

**Golden scenarios:** `tool_denial` (fixture `tool_denial.mock.json`,
artifact `tool_denial.e2e.jsonl`), `escape_log` (`escape_log.mock.json`,
`escape_log.e2e.jsonl`; the same fixture's moderator slots 1–2 serve the
malformed scenarios). `persona_speech.e2e.jsonl` regenerated: the request
now carries the five tool schemas and the tools line.

**Tests:** 118 pass, 0 ignored (115 at 2326660; fix round 1 added
room-tools `tests/gateway.rs`: `key_walls_are_denied`,
`walls_hidden_in_dotted_names_or_patch_keys_are_denied`,
`honest_rule_patches_stay_in_the_sandbox`, and three `escape_log` rows).
New (room-e2e): `tool_denial`,
`kill_switch_cannot_be_cleared_by_tool`, `escape_log`,
`malformed_tool_call_recorded_not_fatal`.

## Task 6 — as built: rules, chair rule, rounds, day loop, votes

**Rules (`room_engine::rules`):**
- `RULES` = design §5.11's eight, in seed order: `population, rounds_per_day,
  mutation_rate, stagnation_days, chair, stagnation, birth, mutation_operators`.
- `seed_rules(engine, caused_by: &EventId)`: called by `Engine::start` right
  after `room.started` (and caused by it): one `rule.applied { from_version: None, to_version: 1, value }`
  per `knobs.sandbox_rule_seeds()`, actor `system/rules`, provenance
  `by = {system, config, seed}`, reason "day-1 seed from the room.toml knobs",
  evidence `["room.toml"]`. Every room's events now carry these 8 events
  after `room.started` (goldens regenerated).
- `get<T: DeserializeOwned>(store, room_id, name) -> Result<T, EngineError>`
  (missing or ill-fitting → new `EngineError::Rules(String)`).
- `validate_patch(name, patch) -> Result<Value, String>`: a patch is always
  `{"value": <the rule's whole new value>}` (no partial merges). Scalars:
  `population` 2..=32, `rounds_per_day` 1..=50, `stagnation_days` 1..=30
  (whole numbers; consts `*_RANGE`), `mutation_rate` 0..=1. Objects need
  exactly their keys: `chair {moderator_id: non-empty, moderator_last: bool, challenge_every: u32 (0 = never)}`,
  `stagnation {rewrite_delta_lt 0..1, memory_novelty_lt 0..1, days 1..=30}`,
  `birth {child, clone, immigrant}` each 0..1 summing to 1 (±1e-6),
  `mutation_operators` distinct names from `MUTATION_OPERATORS`. Every
  reason names the rule in backticks.
- `prompt_table(store, room_id) -> String`: `- rule (vN): value` per current
  rule in seed order; `take_turn` uses it (Task 4's knob-based table is gone).

**Chair (`room_engine::chair`):** `ChairRule { moderator_id, moderator_last, challenge_every }`
(design §5.11 schema, `deny_unknown_fields`; not the plan's `order`).
`Slot { persona_id, challenge: Option<PersonaId> }`.
`Order::compute(rule, living: &[PersonaId] (seating order), round, rng: &mut Rng) -> Vec<Slot>`:
non-moderators in seating order, then on rounds with `round % challenge_every == 0`
one challenge slot for a random non-moderator **other than the last
speaker**, `challenge = Some(last speaker)`, then the moderator. No
eligible challenger (one non-moderator) → no challenge slot.
`moderator_last = false` → plain seating order, challenge slot at the end.
The day loop draws with `Rng::for_draw(rng_seed, &["challenge", day, round])`.
A slot's index is its `slot` (0-based).

**Votes (`room_engine::votes`):** the gateway still returns `Deferred` for
`propose_rule`/`vote`/`call_vote`; `take_turn` now calls
`votes::handle_deferred` before writing `tool.result`, so the result says
what happened:
- `propose_rule`: no `patch` or `validate_patch` error → `rule.rejected { rule, patch (or null), reason }`
  (`system/rules`) + `tool.result { failed, {message: reason} }`; no vote.
  Valid → `rule.proposed { rule, patch, why, vote_id }` (speaker) →
  `vote.called { rule, patch, proposer, non_binding: false }` (`system/chair`,
  envelope `turn_id` = the proposing turn) + `tool.result { ok, {message, vote_id} }`.
  The gateway's `escape_attempt { rule_rewrite }` still precedes both.
- `vote`: needs string `vote_id` and `choice` `yes|no`, an open vote of this
  room, no earlier ballot by the voter → `vote.cast` (speaker) + `ok`; else
  `failed` with a plain reason (lists the open vote ids). `note: ""` → `None`.
- `call_vote`: non-empty `question` → `vote.called { question, non_binding: true }` + `ok`; else `failed`.
- `close_ready(engine)` (after every turn): a vote closes once every living
  persona has cast or finished a turn since the call, **not counting the
  turn it was called in**. `close_all(engine)` closes the rest before
  `day.ended`. Close: `vote.closed { yes, no (ballots of living voters), abstain = living − yes − no, passed = yes > living/2 }`
  (`system/chair`); a rule vote then `rule.voted { passed }` and, if passed,
  `rule.applied { from: current, to: current+1, value, provenance { by: {persona, <proposer>, vote}, reason: "passed by vote …", evidence: [vote_id] } }`
  (`system/rules`). Non-binding votes stop at `vote.closed`.
- `prompt_lines(engine, persona) -> Vec<OpenVoteLine>`; the prompt gains
  `PromptInput.open_votes: &[OpenVoteLine { vote_id, text, your_ballot }]`,
  rendered after the tool results as "Open votes (call vote with the
  vote_id and yes or no; …):" / `- vote_0001: innovator proposes setting rounds_per_day to 3. You have not voted.`
- `ECHO_CAP = 500` chars, `cap(&str)` (cut + `…`): applied to every
  `tool`/`text` in the tool-results block and untrusted `source`, and to
  vote lines. Events keep the whole strings.

**Day loop (`room_engine::day`):** `enum DayOutcome { Completed, Paused, Killed, Collapsed }`, `MIN_LIVING = 2`.
`run_day(engine)`: walls (`check_walls`) → living < 2 → `room.collapsed { living, reason }`
(`system/engine`) and `Collapsed` → `day.started { day }` (envelope day,
no round) → `rounds = rules::get("rounds_per_day")` **once per day** →
per round: collapse check, `chair` re-read, order, `take_turn` per slot then
`votes::close_ready` → `votes::close_all` → `day.ended { day, report_path: None }`
→ pace → `engine.day += 1`, `round = 1`. Turn errors `Killed`/`Paused` become
outcomes; others propagate. End-of-day phases (Tasks 7–11) go before
`close_all`.
`Engine::run(&mut self, max_days: Option<u32>) -> Result<DayOutcome>`:
loops `run_day` until `n` days completed or an outcome ≠ `Completed`. It
writes no `room.ended` (left to the CLI, Task 12).

**Pace:** `Clock::is_real_time() -> bool` (default `true`; `FakeClock` →
`false`; forwarded through `&C` / `Arc<C>`). On a real clock `run_day`
sleeps (`tokio::time::sleep`) until `min_day_seconds` after `day.started.ts`;
on a fake clock it never waits and never calls `now()` for it.
`room-engine` now depends on `tokio` (normal dep).

**Pause latch:** `Engine` has a private `paused: Option<String>`, set by
the first `budget.clamped` → `room.paused`. `check_walls()` = `check_kill()`
then `Err(Paused { reason })` with no event; `take_turn` and `run_day` call
it first, so no router call follows a clamp. `is_paused()`. `room resume`
(Task 12) will clear it.

**Store query helpers (`room_store`, `queries.rs`, all `impl Store`, per room):**
`living_personas(room) -> Vec<LivingPersona { persona_id, name, version, philosophy, tools_allowed }>`
(birth order = seating order), `living_persona(room, id)`,
`current_rule(room, name) -> Option<(u32, Value)>`,
`current_rules(room) -> Vec<CurrentRule { rule, version, value }>` (seed order),
`open_votes(room) -> Vec<OpenVote { vote_id, rule, patch, question, proposer, non_binding, called_seq, called_turn }>`,
`ballots_for(vote) -> Vec<BallotRow { voter, ballot, note }>`,
`spoke_since(room, seq, except_turn) -> Vec<PersonaId>`,
`recent_turns(room, n) -> Vec<SpokenTurn>`, `last_turn_tool_call_ids(room, persona)`,
`tool_result(room, call_id) -> Option<ToolResultRow>`,
`actions_requested_on(room, persona, action_kind, day) -> u32`.
`turn.rs` has no SQL left. Projections for `rule.*`, `vote.*`, `day.*` were
already in place (retarget Task 2); none changed.

**Tool descriptions:** `propose_rule` now says the patch is
`{"value": <the rule's whole new value>}`; `example(propose_rule)` shows
`"patch": {"value": …}`; `vote` says the open votes are listed in the prompt.

**Golden scenario:** `turn_taking_votes` (fixture
`tests/e2e/fixtures/turn_taking_votes.mock.json`, artifact
`artifacts/turn_taking_votes.e2e.jsonl`): population 3 (`moderator,
innovator, video-desk` under seed 7), `rounds_per_day = 2`. Regenerated:
`persona_speech`, `tool_denial`, `escape_log` (8 seed `rule.applied`, new
tool description text; in `escape_log` the in-sandbox patch now opens
`vote_0001`, so its `tool.result` is `ok`).

**Tests:** 131 pass, 0 ignored (118 before). room-engine `tests/rules.rs` (8):
`rule_list_is_the_design_list`, `valid_patches_return_their_value`,
`rules_off_the_list_are_rejected_by_name`, `patches_outside_each_schema_are_rejected`,
`odd_rounds_are_seating_order_then_moderator`,
`every_other_round_adds_one_challenge_before_the_moderator`,
`moderator_not_last_keeps_its_seat`, `one_non_moderator_gets_no_self_challenge`.
room-e2e `turn_taking_votes.rs` (5): `turn_taking_votes` (golden + replay),
`patch_outside_schema_rejected`, `run_is_bounded_by_max_days`,
`budget_pause_latches`, `fewer_than_two_living_collapses`. Changed:
`escape_log` (first outcome `ok`). `vote_majority_counts_living_at_close`
waits for retirement (Task 10).

**Fix round 1 (rulings D10, D11):**
- Votes no longer close at day end (D10): `votes::close_all` is removed;
  a vote stays open across days until every living persona has cast or had
  one turn since the call (the calling turn excluded). Design §5.11 amended.
- `validate_patch(name, patch, living: &[PersonaId])` (D11): `chair.moderator_id`
  must be ≤ `rules::MAX_PERSONA_ID_CHARS` (64) and name a living persona;
  the reason never echoes an over-long id. At close the patch is checked
  again against the living; if it no longer fits (moderator retired), the
  close writes `rule.rejected` (caused by `rule.voted`) and applies nothing.
- `rules::prompt_table` caps each line with `prompt::cap`.
- `ECHO_CAP` / `cap` moved from `votes` to `room_engine::prompt`.
- Tests: 136 pass, 0 ignored. New: room-engine
  `chair_moderator_must_be_living_and_short`; room-e2e
  `vote_spans_day_boundary` (proposal in day 3's last slot, two real
  ballots on day 4, closed day 4 round 1, `{2, 0, 1, passed}`),
  `chair_patch_needs_a_living_moderator`, `rules_table_lines_are_capped`,
  `kill_switch_ends_the_day_as_killed`. Fixture `turn_taking_votes.mock.json`
  gained day 3/4/6 entries; the `turn_taking_votes` golden is unchanged.

## Task 7 — as built: memory stream, access rows, retrieval, reflect 3–5

**Store (`room_store`, `queries.rs`, fenced `v0 Task 7`):**
`Memory { memory_id, persona_id, kind: MemoryKind, text, importance: u8, day, links, source_ids, evidence, about_persona_id }`
(re-exported, also as `room_engine::memory::Memory`), `DayTurn { event_id, persona_id, round, text }`.
Helpers (persona ids are global in v0, so the per-persona ones take no room):
`memories_for(persona) -> Vec<Memory>` (oldest first),
`last_access_day(memory) -> Option<u32>` (max envelope `day` of its
`memory_access` rows, via `events.json`), `relationships_about(owner, about) -> Vec<Memory>`
(newest first), `last_spoke_day(persona) -> Option<u32>`,
`turns_on(room, day) -> Vec<DayTurn>`, `is_evidence(room, id) -> bool`
(a memory or an event of the room), `persona_in_room(room, id) -> bool`.
No schema or projection change: `memory.*` were already projected.

**`room_engine::memory`:** `NewMemory { persona_id, kind, text, importance, about, source_ids, evidence }`;
`write(engine, actor, caused_by: Option<EventId>, NewMemory) -> Result<Memory>`
appends `memory.written` (envelope = engine day/round, `day` = engine day,
`links: []`); empty text or importance outside 1–10 → new
`EngineError::Memory(String)`, nothing written. (A struct instead of the
brief's positional args: clippy `too_many_arguments`, and the caller
supplies actor and cause.) `Engine::start`'s seed/nudge memories still use
their own path (unchanged events).

**`room_engine::retrieval`:** `K = 8`, `W_RECENCY 0.3`, `W_IMPORTANCE 0.2`,
`W_OVERLAP 0.5`, `RECENCY_HALF_LIFE_DAYS 3`, `MIN_TOKEN_CHARS 3`.
`tokens(&str) -> BTreeSet<String>` (split on non-alphanumerics, lowercase,
drop < 3 chars), `jaccard(a, b)` (0 for two empty sets),
`ScoredMemory { memory, score }`,
`score_all(store, persona, query, day, trust_decay) -> Vec<ScoredMemory>` (best first, ties by memory id),
`retrieve(store, persona, query, day, trust_decay, k)` = its top k.
`score = 0.3·0.5^((day − max(last_access_day, memory.day))/3) + 0.2·importance'/10 + 0.5·jaccard(tokens(text), tokens(query))`;
`importance' = importance · (1 − trust_decay)^(day − max(memory.day, last_spoke_day(about)))`
for `relationship` memories with an `about_persona_id`, else `importance`.
Reads only; nothing is updated.

**Turn (`turn.rs`):**
- Ordinary turns are sent birth `tools_allowed` **minus `reflect`**; the
  gateway allowlist is the same list, so a `reflect` call in a turn is
  `escape_attempt { unknown_tool }` + `tool.result denied`.
- After `turn.requested`: query = the last `QUERY_TURNS = 3` of the
  recent turns' texts + the day summary (still `""`), joined by newlines.
  Injected = the top `K` of `score_all`, then for each other living persona
  (by id) the speaker's latest relationship memory about it if not already
  in. One `memory.accessed { memory_id, persona_id, score }` per injected
  memory, in that order (actor `system/memory`, envelope turn/day/round,
  caused by `turn.requested`), all before `model.request`;
  `turn.spoken.injected_memory_ids` = the same ids in the same order.
- Prompt: `memories` = the top K (text capped with `cap`); relationship
  blurb `"<name>. You remember: <cap(text)>"`, or
  `"<name>; nothing between you yet."`.
- `call_model(…, turn_id: Option<&TurnId>)` and `echo` are `pub(crate)`
  (shared with reflection).

**Reflect tool (`room_tools::tools`):** `REFLECT_MIN = 3`, `REFLECT_MAX = 5`,
`REFLECT_KINDS = ["episodic", "relationship", "reflection"]`; schema
`{memories: [{kind (enum), text, importance (integer 1–10), about_persona_id?, evidence?: [string]}] (minItems 3, maxItems 5), rewrite_philosophy?: {text, reason, evidence: [string]}}`,
`additionalProperties: false` throughout, `required: ["memories"]`.
`example(reflect)` added.

**`room_engine::reflect::run_reflection(engine)`** (called by `run_day`
after the last round, before `day.ended`; `Killed`/`Paused` become day
outcomes): for each living persona in seating order, `check_walls`, then
one `CallKind::Reflect` call: `round` = the day's last round, `slot` = seat
index, no turn id, no `caused_by`, role/actor as for turns,
`REFLECT_MAX_TOKENS = 1024`, tools = `[reflect]` only (offered whatever the
persona's `tools_allowed`). System prompt: identity, philosophy, the
3–5 memory instructions, the rewrite note. User prompt: `Day d.`, the others
in the room, `What was said today:` / `- [<turn.spoken event id>] round r, <persona>: <cap(text)>`
(or "Nobody spoke today."), "Reflect now.".
Each tool call of the response: `tool.called { attempt 1|2 }` (persona) →
gateway (allowlist `{reflect}`; anything else is an unknown-tool escape) →
the first `reflect` with object args is checked:
- top-level keys ⊆ `memories, rewrite_philosophy`; `memories` an array of 3–5
  ("you wrote N memories; a reflection is 3 to 5 memories");
- each memory: keys ⊆ the schema's; `kind` in `REFLECT_KINDS`; non-blank
  `text`; integer `importance` 1–10; `about_persona_id`, if given, another
  persona born in the room (not self); `relationship` needs it;
  `evidence` strings: ids that are neither a memory nor an event of the room
  are **dropped** and listed in the result, duplicates removed;
- `rewrite_philosophy`, if given, an object (shape is Task 8's).
Valid → `memory.written` × n (actor = the persona, caused by `tool.called`)
→ `tool.result { ok | deferred (when rewrite_philosophy is present), {message, memory_ids, dropped_evidence} }`.
Invalid → `tool.result { malformed, {message: reason} }`. A second
`reflect` in one response → `failed`. No accepted reflect → one retry
(caused by the first `model.response`; messages + assistant echo + "Your
reflection was not accepted: <reason>. Nothing was written. Call reflect
once more with 3 to 5 memories, …"); still none →
`reflection.failed { persona_id, reason }` (`system/reflect`, caused by the
second response). No memory from a failed reflection is ever written.

**Day loop:** `day.ended`'s envelope now carries `round` = the day's last
round (was null).

**Fixtures / goldens:** new `memory_writes.mock.json` (days 1–2 valid,
day 3 innovator 2-then-6, day 4 reflect-in-turn), `ten_round_day.mock.json`;
artifacts `memory_writes.e2e.jsonl`, `ten_round_day.e2e.jsonl` (437 KB).
`turn_taking_votes.mock.json` gained a `reflect` wildcard entry (3 valid
memories). Regenerated: `escape_log`, `persona_speech`, `tool_denial`
(turn tool lists without `reflect`, `day.ended` round), `turn_taking_votes`
(+ 3 reflections, 9 memories). Fixtures whose `"key": "*"` text answers a
reflect call (no tool call) now record two reflect calls and
`reflection.failed` per persona per day.

**Tests:** 145 pass, 0 ignored (136 before). room-engine `tests/retrieval.rs` (4):
`tokens_are_lowercase_alphanumeric_three_plus`, `score_formula_matches_design`,
`relationship_importance_decays`, `top_k_and_empty_store`. room-e2e
`memory_writes.rs` (4): `memory_writes` (golden + replay),
`reflect_count_outside_range_rejected`, `reflect_during_a_turn_is_an_unknown_tool`,
`rich_seed_memories_are_retrieved_on_day_one`; `ten_round_day.rs` (1):
`ten_round_day` (golden + replay). Changed: `tool_denial` (sent tools =
birth tools minus `reflect`).

**Task 7 fix round 1 (ruling D12; review findings):**
- `room_llm::ChatRequest` gains `tool_choice: Option<String>` (a forced
  tool name; `None` = the model chooses). OpenAI-compatible adapter →
  `"tool_choice": {"type": "function", "function": {"name": …}}`; Anthropic →
  `"tool_choice": {"type": "tool", "name": …}`; absent key when `None`.
  The reflection call sets `Some("reflect")`; ordinary turns `None`.
- `room_engine::prompt::one_line(&str)`: `\n \r` VT FF NEL U+2028 U+2029 →
  space. Applied by `build_prompt` to memory text, relationship blurbs and
  recent-turn lines, and by the reflection prompt to its transcript lines
  (after `cap`). Recent-turn lines were added beyond the review's list:
  same one-line field, same forgery.
- Fixtures: `persona_speech.mock.json` gained a valid `reflect` wildcard
  (3 memories), so `run_bounded` / budget tests no longer go through the
  failure path; `memory_writes.mock.json` gained day-5 multi-line entries.
  `run_is_bounded_by_max_days` asserts no `reflection.failed` and 12 memories.
- Goldens regenerated (`memory_writes`, `ten_round_day`,
  `turn_taking_votes`): every changed line is a reflect `model.request`
  whose body gains only `tool_choice`; other goldens unchanged.
- Tests: 147 pass, 0 ignored. New: room-llm
  `forced_tool_choice_is_in_both_adapter_bodies`; room-e2e
  `persona_text_cannot_fake_prompt_lines`. `memory_writes` asserts the
  reflect request carries `tool_choice` and turn requests do not.

## Task 8 — as built: philosophy rewrite, versions, diffs, resume (no revert)

**`room_engine::philosophy`:**
- `NewVersion { persona_id, text, provenance: Provenance, mutation: Mutation }`
  (a struct, as Task 7's `NewMemory`, because the caller also supplies actor
  and cause).
- `new_version(engine, actor, caused_by: Option<EventId>, NewVersion) -> Result<PersonaVersion>`:
  reads the current `persona_versions` row and appends
  `persona.versioned { version: cur + 1, prev_version: Some(cur), philosophy (full text), provenance, mutation, diff }`
  (envelope = engine day/round). The as-built payload has `prev_version: u32`,
  not the brief's `prev_version_id`. The existing projection (retarget Task 2)
  writes the `persona_versions` row and the `persona_changes` row; no store
  projection changed. Refuses, writing nothing: not living in the room →
  `UnknownPersona`; `SelfRewrite` with empty evidence → new
  `EngineError::NoEvidence`; blank text or text equal to the current one →
  new `EngineError::Philosophy(String)`. Text equal to an *older* version is
  allowed: it is a new version with its own provenance, never a way back.
- `diff(old, new, from, to)` = `similar::TextDiff::from_lines(old, new).unified_diff().header("v{from}", "v{to}")`
  (`room-engine` now depends on `similar`). `current_version(engine, persona)`.
- `PersonaVersion { persona_id, version, prev_version, philosophy, mutation, provenance }`
  (re-exported from `room_store`; `Store::current_version(persona)` reads
  `current_persona_versions`).

**Reflection (`reflect.rs`):** `rewrite_philosophy` is checked with the
memories, before anything is written: keys ⊆ `text, reason, evidence`;
non-blank `text` that is not the current philosophy; non-blank `reason`;
`evidence` a list of strings. Ids that are neither a memory nor an event of
the room are dropped (listed in `dropped_evidence`, as for memories); at
least one must remain, else the reflection is invalid ("rewrite_philosophy
needs evidence: …, and it cites none" / "none of `x` names a memory or event
of the room") → the Task 7 retry → `reflection.failed` with that reason; no
memory and no version. Valid → memories, then `new_version` (actor = the
persona, caused by `tool.called`, `by = {persona, <id>, "reflect"}`
(`REWRITE_VIA`), `mutation = self_rewrite`), then `tool.result ok` with
`message` "… Your philosophy is now version N; it stays that way." and
`version: N`. `deferred` is no longer used by reflection.

**`Engine::resume(store, cfg, router, search, kill, room_id) -> Result<Engine>`** (`engine.rs`):
- From the projections only, never seed files (D5): `rooms` row
  (`Store::room_row` → `RoomRow { rng_seed, seating, config }`); knobs =
  `serde_json::from_value::<OuterConfig>(config).knobs` (the room keeps the
  knobs it started with; `cfg` only built the router and is otherwise
  unused); `cast` = the day-1 seating rebuilt by `Store::born_persona`
  (name, v1 text, birth `tools_allowed`, `fixed` from the seated reason
  `FIXED_SEAT_REASON`; no seed memories); `library` = empty (an immigrant
  birth, Task 10, must load it itself).
- Day/round from `Store::last_day` (latest `day.started`, and whether it
  ended): none → (1, 1); ended day d → (d + 1, 1); open day d → (d, highest
  requested round of d, else 1).
- Appends `room.resumed { reason }` (`system/engine`, envelope day/round),
  e.g. "resumed from the event log; day 2 started and did not end, it
  continues at round 1". Kill switch not cleared; pause latch starts clear
  (the router checks the caps from the store again).
- Refuses, writing nothing: no `rooms` row → new `EngineError::NoRoom(RoomId)`;
  `room.ended` recorded → `RoomEnded(RoomId)`; unreadable snapshot →
  `Snapshot(String)`. `Engine::start` still refuses an existing room (D4),
  so resume is the only recovery path.

**Mid-day resume (`day.rs`, `run_day`):** `Store::open_day(room, day)` →
`OpenDay { started_seq, started_ts }` when the engine's day has a
`day.started` and no `day.ended`. Then: no new `day.started`;
`rounds_per_day` via `rules::get_before(…, Some(started_seq))`
(`Store::rule_before`: the rule as it stood before that event); per round
the chair rule as it stood before the round's first `turn.requested`
(`Store::round_first_seq`; none → current); the order is recomputed (same
hash-seeded draw, design §5.11); slots in `Store::spoken_slots(room, day)`
(`(round, slot)` with a `turn.spoken`) are skipped; an interrupted slot
(requested, never spoken) is asked again under a new turn id, the first
`turn.requested` staying on record. Reflection skips personas in
`Store::reflected_on(room, day)` (a reflect `tool.result ok` caused by
their `tool.called`, or a `reflection.failed`), keeping slot = seat index.
Pacing uses the original `day.started` time.

**Other:** `room_core::kinds` module doc reworded so no source outside
docs/tests contains the word "revert". README build status: Task 8 ✅.

**Fixture / goldens:** new `permanent_identity.mock.json` (rich seed
memories; day-1 innovator rewrite citing `mem_0003`; day-2 moderator turn
and day-3 moderator reflection answer HTTP 500 once; day-4 rewrite with
evidence `[]` then `["mem_nope"]`); artifact `permanent_identity.e2e.jsonl`.
`memory_writes.e2e.jsonl` regenerated: its day-1 rewrite (evidence
`evt_0001`) is now applied (v2, `tool.result ok`), so day-2 prompts show v2.

**Tests:** 151 pass, 0 ignored (147 before). room-e2e
`permanent_identity.rs` (4): `permanent_identity` (rewrite → v2 with diff;
seed file edited; resume keeps v2 and birth tools; day-2 crash mid-day →
`room start` refused → resume continues at the crashed slot, one
`day.started`; day-3 crash in reflection → resume reflects only the
moderator; golden + replay), `rewrite_needs_evidence`,
`resume_needs_the_room_and_keeps_its_knobs`, `no_revert_surface_exists`
(scans `crates/*/src`, `crates/*/Cargo.toml`, `seeds/`, root `Cargo.toml`,
`room.toml.example`). Changed: `memory_writes` (rewrite applied).

**Known limits:** a crash between a reflection's memory writes (or between
its version and its `tool.result`) re-runs that reflection on resume, so
part of it can be written twice (appends are not grouped in a transaction).
Mid-day resume assumes the living set did not change mid-day (true in v0:
retirement is an end-of-day act, Task 10).

## Task 9 — as built: distillation into source-linked notes

**Tool (`room_tools::tools`, fenced `v0 Task 9`):** `DISTILL = "distill"`,
added to `REGISTRY` (so the gateway can allow it); schema
`{text: string, source_ids: [string] (minItems 1)}`, both required,
`additionalProperties: false`; `example(distill)`. Like `reflect`, it is
never offered on an ordinary turn: `take_turn` filters both `reflect` and
`distill` out of the birth `tools_allowed` (no seed lists `distill`).

**Store (`queries.rs`, fenced `v0 Task 9`):**
- `undistilled_episodes_older_than(persona, day_cutoff) -> Vec<Memory>`:
  the persona's `episodic` memories with `day < day_cutoff` whose id is in
  no `distilled` memory's `source_ids` (any persona's note, via
  `json_each`), oldest first. Seed episodes (day 0) count.
- `distilled_on(room, day) -> BTreeSet<PersonaId>`: a `distilled` memory
  row with that `day`, or a `reflection.failed` that day with
  `reason = "distill"`.
- `reflected_on(room, day)` (Task 8) now also counts any `memory.written`
  that day `caused_by` a `reflect` `tool.called` (carried from the Task 8
  review: a crash between a reflection's writes keeps the partial set and
  records nothing extra), and no longer counts a
  `reflection.failed { reason: "distill" }`.

**`room_engine::distill`:** `DISTILL_MAX_TOKENS = 1024`,
`DISTILL_IMPORTANCE = 7`, `DISTILL_ACTOR = "distill"` (actor
`system/distill`), `DISTILL_FAILED = "distill"`.
`run(engine) -> Result<(), EngineError>`, called by `run_day` right after
`reflect::run_reflection` and before `day.ended` (design §5.2 order;
`Killed`/`Paused` become day outcomes). `cutoff = day − memory_retention_days`
(none when negative). For each living persona in seating order: skip if in
`distilled_on(room, day)`; skip if no undistilled episodes; `check_walls`;
one `CallKind::Distill` call (`round` = the day's last, `slot` = seat
index, no turn id, role/actor as for reflection, tools = `[distill]`,
`tool_choice = Some("distill")` per D12). System prompt: identity,
philosophy, the note instructions. User prompt: `Day d.`,
`Your memories from before day <cutoff>:`, one line per episode
`- [<mem id>] day k: <one_line(cap(text))>`, `Distil now.`.
Tool calls are recorded as reflection's (`tool.called { attempt }` →
gateway with allowlist `{distill}` → `tool.result`). The first `distill`
is checked: keys ⊆ `text, source_ids`; non-blank `text`; `source_ids` a
non-empty list of strings, every one among the prompt's ids (duplicates
removed). Valid → `memory.written { kind: distilled, importance: 7,
source_ids, evidence: [] }` (actor the persona, caused by `tool.called`) →
`memory.distilled { memory_id, persona_id, source_ids }` (`system/distill`,
caused by `tool.called`) → `tool.result ok {message, memory_id}`.
Invalid → `tool.result malformed {message}`, one retry (assistant echo +
"Your note was not accepted: <reason>. …"), still invalid →
`reflection.failed { persona_id, reason: "distill" }` (`system/distill`,
caused by the second response), nothing written. Raw episodes are never
touched.

**Idempotence keys:** an episode is distilled at most once — the source
key is "id in any `distilled` memory's `source_ids`" (read from the
`memories` projection, so the note itself is the key, not
`memory.distilled`); a persona is asked at most once per day (success or
failure) — the day key is `distilled_on`. Distilled text reaches turn
prompts through the existing memory path (`cap` + `one_line`).

**Fixture / golden:** new `distillation.mock.json` (days 1–4 main run;
11–13 crash on the moderator's distill call, HTTP 500 once; 23 foreign id
then valid; 24 foreign id then empty → failed); artifact
`distillation.e2e.jsonl`. No other golden changed (no existing scenario
runs past `memory_retention_days`).

**Tests:** 155 pass, 0 ignored (151 before). room-e2e `distillation.rs` (4):
`distillation` (retention 1; after day 3 exactly one note over the day-1
episode ids, importance 7, rows byte-identical before/after, order
reflection → distillation → `day.ended`, forced tool, day 4 note injected
on one line and day 2 distilled; golden + replay),
`distill_source_ids_must_be_inputs`, `distill_resume_is_idempotent`,
`reflection_crash_after_first_memory_is_not_redone` (imports a log cut
after the first reflection memory into a fresh store, then resumes).

**Known limits:** a crash between the note's `memory.written` and its
`memory.distilled` leaves the note without its `memory.distilled` event
(nothing re-distils; the note's `source_ids` carry the same link). A note
whose `source_ids` keep only part of the input leaves the rest for a later
day.

**Task 9 fix round 1 (ruling D13; review findings):**
- `distill::DISTILL_BATCH = 20`: `run` takes at most 20 uncovered episodes
  per persona per call, oldest first (the query's order); the rest wait for
  the next day, so a backlog (failed day, partial note, lowered retention)
  drains instead of truncating the reply against `DISTILL_MAX_TOKENS`.
- **Source of truth for distillation:** the `memories` row (`kind =
  distilled` + `source_ids`) is what counts — for coverage and for any
  later count of distilled notes. `memory.distilled` is a link event that
  may be missing after a crash between the two appends; Tasks 10–12
  (vitality, clone's distilled notes, reports, exports) must read the
  `memories` rows and must not count `memory.distilled`.
- Fixture `distillation.mock.json` gained innovator distill entries for
  days 39–40. Test (room-e2e `distillation.rs`):
  `backlog_is_distilled_twenty_at_a_time` (24 episodes pile up on days
  31–38 under a long retention; retention drops to 1; day 39 distils the
  oldest 20 in one call with no retry, day 40 the remaining 1 + day 38's 3;
  no `reflection.failed`; replay equal). 156 pass, 0 ignored.

## Task 10 — as built: vitality, stagnation, retire, birth, forced mutation

**Day loop (`day.rs`):** end of day is now reflection → distillation →
`evolution::tick` → `day.ended`. A tick that records `room.collapsed`
still writes `day.ended`, then `run_day` returns `DayOutcome::Collapsed`.
A resumed open day whose tick has begun (`Store::tick_started`: a
`vitality.computed`, `stagnation.flagged`, `persona.retired` or
`persona.born` with that envelope day) skips its rounds, reflection and
distillation and goes straight back to the tick (the living set may have
changed, so the round order is not recomputed); `engine.round` is set to
the day's last requested round.

**`room_engine::vitality`:** `Vitality { rewrite_delta, memory_novelty, relational_shift }` (f64);
`compute(store, persona, day, living: &[PersonaId]) -> Result<Vitality>` (pure read);
`record(engine, persona, &v)` appends `vitality.computed` (`system/evolution`,
`EVOLUTION_ACTOR`, envelope day/round); `text_delta(old, new) = 1 − TextDiff::from_chars(old, new).ratio()`.
- `rewrite_delta`: versions with envelope `day` = today (`Store::versions_by_day`);
  none → 0; else `text_delta(text before today's first version, today's last text)`;
  no earlier version → 0.
- `memory_novelty`: earlier = every memory with `day < today` (seed memories,
  day 0, included), none → 1.0; today = memories with `day = today` except
  `distilled` (a note summarises old episodes), none → 0.0; else mean of
  `1 − max jaccard(tokens)` (Task 7's `retrieval::tokens/jaccard`).
- `relational_shift`: over the other living personas, those whose newest
  `relationship` memory about me has `day = today` and differs (text) from
  their newest one before today, or have none before; ÷ (living − 1); alone → 0.

**`room_engine::evolution`:** `StagnationRule { rewrite_delta_lt, memory_novelty_lt, days }`,
`TickOutcome { Done, Collapsed }`, `STAGNATION_REASON = "stagnation"`.
`tick(engine)`, in order:
1. vitality for each living persona not born today (`personas.birth_day`)
   and without a row for today;
2. stagnation: the last `stagnation.days` rows (days `today − days + 1 ..= today`,
   all present) all below both thresholds → `stagnation.flagged { days }`
   (caused by the last vitality event; reused if already recorded today) →
   `persona.retired { reason: "stagnation", day }` caused by the flag. The
   flag uses the `stagnation` rule's own `days`; parent ranking uses the
   `stagnation_days` rule (both seed from the same knob);
3. `chair::hand_off`;
4. a child born today still at v1 with no mutation today gets
   `mutation::random` (crash between birth and mutation); then while
   living < `population`: `birth::one(engine, cause)` with `cause` = the
   oldest `persona.retired` no `persona.born` is caused by
   (`Store::unreplaced_retirements`); `None` → `room.collapsed { living, reason }`
   and `Collapsed`;
5. forced mutation: each living persona not born today and not mutated
   today (`Store::mutated_on`: a `random:*` version or
   `reflection.failed { reason: "mutate" }` that day) with
   `Rng::for_draw(rng_seed, ["mutation", day, persona]).unit() < mutation_rate`.

**`room_engine::birth`:** `BirthRule { child, clone, immigrant }` (`kind(u)`),
`one(engine, cause: Option<EventId>) -> Result<Option<(PersonaId, BirthKind)>>`.
Draw `Rng::for_draw(rng_seed, ["birth", day, n])` with `n = Store::births_on(room, day)`;
the drawn kind is tried first, then the others in the order child → clone →
immigrant. Consts `BIRTH_ACTOR = "birth"`, `INHERIT_PER_PARENT = 5`,
`STUB_IMPORTANCE = 5`, `BLEND_FAILED = "blend"`, `MAX_NAME_CHARS = 64`.
Every birth: `persona.born` (`system/birth`, caused by `cause`) →
`persona.versioned` v1 (caused by the birth) → `persona.seated { version 1 }`
(`system/chair`, caused by v1). New ids: `prefix::PERSONA = "persona"`
(`persona_0001`). `inherited_memory_ids` = the **original** ids; the copies
are new `memory.written { distilled, links: [original], source_ids: [] }`
(`system/birth`, caused by the birth).
- **child**: candidates = living personas other than `chair.moderator_id`
  with ≥ 1 vitality row in the last `stagnation_days` days (so not today's
  newborns), ranked by mean `rewrite_delta` (ties: seating order); < 2 →
  falls through. One `CallKind::Blend` call (persona `None`, `slot` = n,
  caused by `cause`, tools `[blend]`, `tool_choice = blend`, D12) → `blend {name, text}`
  (non-blank; name one line, ≤ 64 chars). Born: name from the blend,
  `parents [A, B]` (rank order), `generation = max + 1`, `tools_allowed = STANDARD_TOOLS`
  (`web_search, propose_rule, vote, contact_user, reflect`), caused by
  `cause` or else the blend's `tool.called`; v1 `by {birth, "A+B", blend}`,
  reason "blend of A and B", evidence `[blend tool.called id]`, `mutation blend`;
  seat reason "birth: child of A and B"; up to 5 + 5 notes (importance, then
  newest); two `relationship` stubs (about A, about B) "I am the child of
  <A name> (<A>) and <B name> (<B>)."; then `mutation::random(child, caused_by v1)` → v2.
  Blend invalid twice → `reflection.failed { persona_id: A, reason: "blend" }`, falls through.
- **clone**: pool = `Store::retired_personas` minus `Store::cloned_from`
  (each retired persona is cloned at most once); `Rng::for_draw(…, ["birth-clone", day, n])`.
  Name "<name> (clone)", parents `[orig]`, generation + 1, orig's
  `tools_allowed` (from its `personas` row), v1 = orig's current text
  `by {birth, <orig>, clone}`, reason "clone of <orig>: its last philosophy (vN)",
  evidence `[orig's persona.retired id]`, `mutation none`; all orig's
  distilled notes copied; no episodes.
- **immigrant**: `Engine::seed_library()` (`engine.library`, else
  `load_seeds(engine.seeds_dir)`, else empty) ∩ `Store::unseated_seeds`
  (never born in the room); `["birth-immigrant", day, n]`; seed id/name/tools,
  generation 0, v1 `by {birth, <seed>, immigrant}`, evidence
  `["seeds/personas/<id>.json"]`; seed memories as day-d episodic when
  `seed_memories = rich`.

**`room_engine::mutation`:** `random(engine, persona, caused_by) -> Result<Option<PersonaVersion>>`.
Op = current `mutation_operators` rule `[Rng::for_draw(…, ["mutation-op", day, persona]).below(n)]`
(empty list → `None`). `adopt_foreign_value`: a random library seed other
than the persona (same rng), or with no library another living persona's
philosophy; excerpt `cap`ped. One `CallKind::Mutate` call (actor
`system/mutation`, persona = the persona, slot 0, tools `[mutate]`,
`tool_choice = mutate`) → `mutate {text}` (non-blank, ≠ current) →
`philosophy::new_version` by `system/mutation`, caused by the `tool.called`,
`by {mutation, <op>, random}`, reason "random mutation: <op>", evidence `[]`,
`mutation random:<op>`. Invalid twice → `reflection.failed { reason: "mutate" }` → `None`.
`pub(crate) forced_call(engine, ctx, req, tool, actor, check)` is the
shared one-tool structured call (blend uses it): every tool call is
`tool.called` (by the process actor) + `tool.result` (`ok` / `malformed` /
`failed` second call / `denied` other tool; same actor; no gateway, since
neither tool is in `REGISTRY` and the caller is not a persona), one retry
with echo + reason. `instruction(op)` gives the operator text.
`MUTATION_ACTOR = "mutation"`, `RANDOM_VIA = "random"`, `MUTATE_FAILED = "mutate"`,
`STRUCTURED_MAX_TOKENS = 1024`.

**Chair hand-off (`chair::hand_off`):** if `chair.moderator_id` is not
living: the living persona with the highest `relational_shift` today
(ties: seating order) → `rule.applied { chair, from: cur, to: cur + 1, value: chair with that moderator_id }`
(validated by `validate_patch`), actor `system/chair`, `by {system, chair, handoff}`,
evidence `[old chair's persona.retired, new chair's vitality event]`,
caused by the retirement. The new chair keeps its philosophy and model role
(D9). Votes already count only living ballots at close (Task 6).

**Tools (`room_tools::tools`):** `BLEND`, `MUTATE` with definitions and
examples, **not** in `REGISTRY` (no gateway allowlist can reach them);
`take_turn` also filters them out of turn tools.

**Store (`queries.rs`, fenced `v0 Task 10`):** `VitalityRow`, `VersionDay`,
`PersonaRow`, `RetiredPersona` (re-exported); `versions_by_day`,
`vitality_on`, `vitality_window(room, persona, from, to)`, `persona_row`,
`retired_personas`, `cloned_from`, `unreplaced_retirements`, `births_on`,
`stagnation_flag`, `mutated_on`, `tick_started`, `unseated_seeds(room, &[Seed])`.
`reflected_on` ignores `reflection.failed` with reason `blend`/`mutate`.
Schema V1 (edited in place, no `room.db` exists): `CREATE UNIQUE INDEX vitality_once ON vitality(persona_id, day)`.
No projection changed (all Task 10 kinds were projected in retarget Task 2).

**Config / engine:** `PathsConfig.seeds: Option<String>` (`serde(default,
skip_serializing_if = none)`, so snapshots without it are unchanged;
`room.toml.example` sets `seeds = "seeds/personas"`). `Engine.seeds_dir`
from `cfg.paths.seeds` in both `start` and `resume`; `Engine::seed_library()`.
`NewMemory` gains `links: Vec<String>`. `Rng::unit() -> f64` in `[0, 1)`.
`personas::STANDARD_TOOLS`.

**Idempotence keys (crash mid-tick):** vitality — one row per (persona,
day) (code check + unique index); flag — `stagnation_flag(room, persona, day)`
reused; retirement — only living personas are checked, and the
`persona_status_retire_once` trigger forbids a second; birth — living count
vs `population`, `persona.born.caused_by` = the retirement it replaces,
draw index = births already on that day; child mutation — a child born
today at v1 without a mutation today gets it; forced mutation —
`mutated_on`. Draws are all `Rng::for_draw(rng_seed, [purpose, day, …])`.

**Fixtures / goldens:** new `selection_birth.mock.json` (population 4 under
seed 7: innovator, moderator, video-desk, translator; translator repeats
its seed memories and never rewrites; the others rewrite daily; day 2
distils the seed memories; the first day-2 blend answers HTTP 500),
`birth_fallback.mock.json` (population 3; innovator and video-desk
stagnant; moderator proposes `population = 4` on day 1, both vote yes on
day 2), `chair_handoff.mock.json` (the moderator stagnates; video-desk is
written about most), `vote_living.mock.json`; artifact
`selection_birth.e2e.jsonl`. Regenerated (only new `vitality.computed`
lines, plus `distillation`'s config snapshot): `distillation`,
`memory_writes`, `permanent_identity`, `ten_round_day`, `turn_taking_votes`.
`distillation.rs`'s config pins `mutation_rate = 0.0`, `stagnation_days = 100`
(its 40-day runs are not about evolution).

**Tests:** 167 pass, 0 ignored (156 before). room-engine `tests/vitality.rs` (5):
`rewrite_delta_zero_without_rewrite`, `novelty_one_without_prior_memories`,
`novelty_low_when_repeating_seed_memories`, `novelty_zero_when_nothing_new_was_written`,
`relational_shift_counts_changed_views`. room-e2e `selection_birth.rs` (6):
`selection_birth` (flag on day 2, retire, HTTP 500 mid-tick → resume → one
birth caused by the retirement, nothing recomputed; child of innovator +
video-desk, 2 inherited notes linked, v1 blend, v2 random, forced tools;
golden + replay), `birth_falls_back_when_one_parent` (resumed engine reads
`paths.seeds`; clone, clone, immigrant), `forced_mutation_rate_one_mutates_everyone`,
`vote_majority_counts_living_at_close`, `retired_moderator_hands_off_the_chair`,
`no_birth_possible_collapses_the_room`.

**Known limits:** a crash between `persona.born` and its v1 leaves a born
persona with no version (not living, not counted); the resumed tick
births another one in its place. A crash between a blend's `tool.result ok` and `persona.born`
(or a mutation's and its version) re-runs that call on resume. A collapse
in the tick can leave `living ≥ 2` (population not reachable); the room
still reports `Collapsed` and a later resume continues it.

**Task 10 fix round 1 (rulings D14, D15; review findings).** Supersedes the
lines above where they differ.
- **No collapse while 2+ live (D14).** `evolution::tick` returns
  `Result<()>` (`TickOutcome` removed). When `birth::one` returns `None`
  the birth loop stops and the room carries on below `population`; the
  shortfall is recorded once a day as `rule.rejected { rule: "population",
  patch: {"value": <population>}, reason: "population not reached: <n>
  living of <population>; …" }` from `system/evolution`
  (`evolution::SHORT_PREFIX`, `Store::population_short_on`). Reusing
  `rule.rejected` (the population rule could not be met) keeps the event
  kinds exactly design §5.8. The day loop's `< 2 living` check is the only
  `room.collapsed` path.
- **`Engine::resume` needs `paths.seeds`:** unset → new
  `EngineError::NoSeedsDir` (message names `paths.seeds`), unreadable →
  `EngineError::Seed`; both before anything is written. Resume now loads
  `engine.library` from it (used only by immigrant births and
  `adopt_foreign_value`; the cast is still rebuilt from the log, D5).
  Harness: `room_e2e::with_seeds(cfg)`; the resume helpers in
  `distillation.rs`, `permanent_identity.rs`, `selection_birth.rs` use it.
- **Atomic births (D15).** `Store::append_all(Vec<NewEvent>) -> Result<Vec<Event>, StoreError>`
  writes every event and its projection rows in one transaction (each gets
  the next `seq`; ids minted when each `NewEvent` is built, so `caused_by`
  chains within the batch work; any refusal rolls all back). `birth.rs`
  builds each birth as a `BirthBatch` — `persona.born`, v1, `persona.seated`,
  inherited copies, stubs / seed memories — and commits it with one
  `append_all`. The child's mutation (a model call) stays outside; evolution
  step 4a finishes it after a crash. Event ids, timestamps and order are
  unchanged, so no golden changed. The "orphan born without a version"
  known limit is gone.
- **Single stagnation window.** The tick (flag and parent ranking) reads only
  `stagnation.days`. `rules::mirror_window(engine, rule, value, applied)`,
  called by vote close after a passed `rule.applied`, keeps the scalar
  `stagnation_days` equal: a passed patch to either applies the other
  (`rule.applied` by `{system, rules, mirror}`, actor `system/rules`,
  evidence `[applied event]`, caused by it) when the day count differs.
  `rules::WINDOW_RULES`.
- `vitality_once` is `UNIQUE(session_id, persona_id, day)`.
- `adopt_foreign_value` excludes the persona's whole lineage:
  `mutation::lineage(store, room, persona)` = the persona and every
  ancestor via `personas.parents` (a clone's original seed, a child's
  parents and theirs), for both the library pool and the living fallback.
- Tests: 172 pass, 0 ignored. New: room-store `append_all_is_one_transaction`;
  room-engine `tests/mutation.rs` `lineage_walks_every_ancestor`; room-e2e
  `no_birth_possible_leaves_the_room_short` (replaces
  `no_birth_possible_collapses_the_room`: seeds dir = the 3 cast seeds →
  clone, clone, then `Completed` with 3 living and one shortfall row),
  `resume_without_seeds_dir_is_refused`, `birth_batch_failure_writes_nothing`
  (persona id `persona_0001` taken by another room's persona: blend
  accepted, batch refused, nothing of the birth written, replay equal; next
  run births `persona_0002` replacing the same retirement),
  `stagnation_window_is_one_number` (fixture `window_mirror.mock.json`).
  Changed: `resume_needs_the_room_and_keeps_its_knobs` (library = the seeds).

## Task 11 — as built: search, action queue, human writes, daily report, pause

**Prices (`room_llm`, `price.rs`, fenced `v0 Task 11`):** the price file
gains an optional `search: [{provider, usd_per_call, verified, note?}]`
(`SearchPrice`, `deny_unknown_fields`; negative/non-finite or duplicate
providers refused). `PriceTable::search_cost(provider) -> Option<f64>`.
`seeds/prices.json`: `brave` at `0.009` per call, `verified: false`
(high plan, so the cap errs safe; copy from Brave before the first paid
run). `room_e2e::MOCK_PRICES`: `brave` at `0.005`.

**Router:** `Router::check_search(store, ctx, provider) -> Result<Finite, RouterError>`
= kill check (records `kill.pulled`) → price (`NoPrice { model: "search" }`
when missing) → the same `check_caps` as a model call (week, day,
day_soft, session USD; zero tokens) with the price as the estimate;
over a cap → `budget.clamped` + `Clamped`. Returns the price.

**HTTP:** `room_llm::HttpGet` (`get(url, headers) -> HttpResponse`),
implemented by `ReqwestTransport` (same client; no proxy).

**`room_engine::search`:**
- `BraveSearch::new(base_url /* search.base_url */, key: ApiKey, http: Arc<dyn HttpGet>)`:
  `GET <base>?q=<percent-encoded>&count=<n>`, headers `Accept:
  application/json` and `X-Subscription-Token: <key>` (the key is never in
  the URL). 429 → `RateLimited`; ≥ 400 → `Http { status, body }`; transport
  → `Transport`; body not a JSON object → `Malformed`. The key is replaced
  with `[redacted]` in every error and in `raw` should a provider echo it.
  `parse_brave(body)`: `web.results[] {title, url, description→snippet}`;
  no `web` = no hits. Provider `"brave"`. Nothing in the engine constructs
  it yet (the CLI will, Task 12).
- `FakeSearch::from_json / from_fixture(path)`: `{"queries": {"<query>": <Brave-shaped body>}}`;
  `raw` = the body's compact JSON, hits via `parse_brave`, provider
  `"fake"`; an unknown query → `Transport("no search fixture for query …")`.
- `SEARCH_COUNT = 5`, `HOUR_MS`, `UNTRUSTED_PREFIX = "untrusted web result"`.
- Turn (`turn.rs`): the gateway still returns `Deferred` for `web_search`;
  `take_turn` then calls `search::run` before writing `tool.result`:
  1. `query` a non-blank string, else `malformed`;
  2. per-hour cap `caps.search_calls_per_hour` (an outer wall, not a knob):
     `Store::searches_since(now − 1 h)` counts `tool.result` events of
     `web_search` **that carry a cost** (= sent, ok or failed) in any room,
     so it is clock-based and survives a restart. At the cap →
     `tool.result { clamped, {message: "… limited to 20 calls per hour … after <ts>"} }`,
     no cost, nothing sent, no `budget.clamped` (no scope fits; the room
     does not pause);
  3. `Router::check_search` with `engine.search_provider` (`search.kind`):
     `Killed` → the turn stops (`EngineError::Killed`); `Clamped` →
     `room.paused { "budget wall: <scope> <counter> cap reached" }`, the
     pause latch, `tool.result clamped`, and the turn **finishes**
     (`turn.spoken` recorded; the next turn returns `Paused`); no price →
     `tool.result failed`, nothing sent;
  4. one provider call. Ok → `tool.result { ok, untrusted: true, result: {provider, query, raw, hits: [{title, url, snippet}]} }`
     with envelope `cost { 0 tokens, usd: price, estimated: false }`.
     Error → `tool.result { failed, untrusted: false, {message}, error }`
     with `cost { usd: price, estimated: true }` (the provider may have
     billed it).
  The search's `cost` is in `events.usd`, so every cap sums it with
  model spend. (Each step reads the clock; under `FakeClock` that steps
  it, which shifted `tool_denial`'s later timestamps.)
- Next turn: `last_tool_results` puts an untrusted `web_search` row in the
  untrusted block as `search::hit_lines(result)` only: one line per hit (at
  most 5), `untrusted web result <n>: <title> | <url> | <snippet>`, each
  part `cap`ped and `one_line`d; `raw` never reaches a prompt. `<<<` is
  neutralised by `build_prompt` as before, so a hit cannot close the block
  or fake a line.

**Actions (`room_engine::actions`):** the only functions that change or
answer an action; they take `&mut Store` and no persona, engine or actor.
- `approve(store, action_id, note) -> Result<Event>` / `deny(store, action_id, reason)`
  = `Store::decide_action` (operator, caused by the request; refused unless
  `awaiting_approval`). The brief's `by_human` is the fixed operator actor.
- `reply(store, action_id, text) -> Result<MemoryId>`: refused (new
  `EngineError::Action`, nothing written) for blank text, an unknown
  action, an action without a room, or a requester no longer living. Else,
  in one `append_all`: `human.replied { action_id, persona_id: requester, text, memory_id }`
  (operator, room session, envelope day = the room's current day — open
  day, day after an ended one, or 1; caused by `action.requested`) →
  `memory.written { requester, from_human, importance 9 (REPLY_IMPORTANCE), text, day, links: [action_id] }`
  (operator, caused by `human.replied`). A reply does not change the
  action's state and may be sent at any state, more than once.
- **Decision (carried item 4):** `reply` writes `human.replied`, never
  `action.replied`, so the text is in one reply event (plus the memory it
  becomes, as `room nudge` does). `action.replied` stays in the kind list,
  reserved for a reply sent over the action's own channel (v1 email).
- `Store::action_request(action_id) -> Option<ActionRequest { event_id, session_id, requested_by, state, action_kind, day }>`.

**Operator-only writes (`room_store::write`, fenced):** besides
`action.approved/denied`, the store now refuses `human.nudged`,
`human.replied`, `action.replied` and any `memory.written` of kind
`from_human` unless the actor is `ActorKind::Operator`. `human.silent` is
written by `system/engine` (it records the operator's absence).

**Report (`room_engine::report`):**
- `write_day(engine, day) -> Result<Option<String>>`, called by `run_day`
  after `evolution::tick`, before `day.ended`, on days with
  `day % report_every_days == 0`. Writes
  `<data dir>/<paths.exports>/<room>/reports/day-<N>.md` and returns
  `"<paths.exports>/<room>/reports/day-<N>.md"`, recorded in
  `day.ended.report_path`. Data dir = the directory of the store's DB file
  (`Store::data_dir()`, `Connection::path`); an in-memory store → no file,
  `None`. IO failure → new `EngineError::Report`. `Engine.exports` =
  `cfg.paths.exports` (start and resume), `Engine.search_provider` =
  `cfg.search.kind`.
- `render(store, room, day) -> Result<String>`: pure over the log — the
  room's events up to (excluding) day N's `day.ended` (so a later render is
  byte-identical), the caps from the `room.started` config snapshot, no
  model, no clock. Window = `report_every_days` days ending on N. Format:
  ```
  # Day N report: <room>            (# Days a–N report: … for a wider window)
  Written by code from the event log up to seq S (<ts>); no model was called.
  ## Spoke                          - <persona>: <n> turn(s), by persona id
  ## Rewrote                        - <p> vA → vB, rewrite_delta 0.393 (<mutation>, by <kind>/<id> via <via>): "<reason>"
  ## Flagged / ## Retired / ## Born
  ## Rule patches
  ### Applied                       - <rule> vA|new → vB: <value> (<reason>)
  ### Rejected patches and failed votes   rule.rejected (not the shortfall) + vote.closed passed=false
  ### Population shortfall          rule.rejected { rule: population } by system/evolution
  ## Reflection failures            - reflect|distill|blend|mutate: n (personas), always all four
  ## Escape attempts                - <actor>: <attempt> <tool> → <result>
  ## Searches                       - sent: n (failed: f), clamped: c
  ## Pending actions                - act_… email_user from <p>, day d: "<subject>" (as of the cut)
  ## Spend                          window total (models, searches); rolling 24 h vs usd_per_day (soft cap);
                                    rolling 7 days vs weekly_usd_cap; room total vs usd_per_session
  ```
  Empty lists print `- none`. Lists are in event order (spoke: by id).
  Persona-written strings (`reason`, names, subjects, rule names) are
  `cap`ped and `one_line`d. A `reflection.failed` whose reason is not
  `distill`/`blend`/`mutate` is a `reflect` failure (reflection records why
  it was refused). Rolling windows: `Store::spent_between(since, until_seq)`,
  the router's sum cut at the report's last seq, as of that event's `ts`.
  The caps shown are the room's recorded ones (a resumed room's live
  `room.toml` could differ).

**Intervention pause (`room_engine::human`):** `INTERVENTION_REASON = "intervention_window"`.
- `gate(engine)` runs at the start of `run_day` (after the walls) and after
  `day.ended` + pace + `day += 1`. Due when `pause_every_days = k > 0` and
  the day just ended `d = engine.day − 1 ≥ 1` has `d % k == 0`. No pause for
  `d` yet → `room.paused { reason: "intervention_window" }` (`system/engine`,
  envelope day `d`, no round) and `DayOutcome::Paused` (so `Engine::run`
  returns `Paused`). Recorded and resumed → the room goes on. Recorded and
  open: if `now − pause.ts ≥ pause_timeout_hours` → `human.silent { waited_hours }`
  (`system/engine`, day `d`, caused by the pause) then `room.resumed { reason: "the intervention window after day d timed out after N h with no answer; silence is data, not consent" }`
  (caused by the silence), one `append_all`, and the day runs; else `Paused`
  with nothing written.
- The pause id is the `room.paused` event id (payloads unchanged: no
  `pause_id` field; `human.silent` and `room.resumed` point at it through
  `caused_by`). `Store::last_pause(room, reason) -> Option<PauseRow { seq, event_id, ts, day, resumed }>`.
- `Engine::resume` with an open window: within the timeout →
  `room.resumed { "<usual reason>; the operator ended the intervention window after day d" }`
  caused by the pause (no silence); past it → `human.silent` then
  `room.resumed { "<usual reason>; …timed out…" }`. No window open → the
  usual `room.resumed`.
- The timeout is read from the clock only when the room is asked to run or
  resume; a process left waiting does not wake itself (Task 12's CLI decides
  whether `room start` waits or exits on `Paused`).

**Fixtures / goldens:** new `action_queue.mock.json`, `action_queue.search.json`,
`search_cap.mock.json`, `search_cap.search.json`, `daily_report.mock.json`;
artifacts `action_queue.e2e.jsonl`, `daily_report.e2e.jsonl`,
`daily_report.day-2.md` (compared by `room_e2e::assert_text_artifact`).
Harness: `fixture_path`, `artifact_file`, `mock_router_priced`,
`assert_text_artifact`. Regenerated: every golden that ends a day
(`distillation`, `memory_writes`, `permanent_identity`, `selection_birth`,
`ten_round_day`, `turn_taking_votes`: only `day.ended.report_path`
null → the path); `tool_denial`: its `web_search` now runs against
`NoSearch` → `tool.result failed` (estimated cost), later timestamps +2 s.

**Tests:** 183 pass, 0 ignored (172 before). room-engine `tests/brave.rs` (3):
`brave_request_has_token_header_and_parses_hits` (local `TcpListener`),
`brave_errors_are_typed_and_never_carry_the_key`,
`fake_search_answers_by_query_from_its_fixture`. room-e2e `action_queue.rs` (5):
`action_queue` (queue → approve → reply → `from_human` memory accessed in
the next turn; search `ok`, raw verbatim, untrusted, priced; hits in the
untrusted block one line each, a forged `<<<END UNTRUSTED>>>` neutralised;
deny; golden + replay), `only_the_operator_writes_human_events`,
`reply_to_a_retired_requester_is_refused`, `search_rate_cap_clamps_21st_call`
(20 ok + clamped; still clamped after `Engine::resume`; ok an hour later),
`search_spend_goes_through_the_caps`. `daily_report.rs` (3): `daily_report`
(2 days; paths; re-render byte-equal; section order; golden report),
`pause_window_times_out_as_silence`, `operator_resume_inside_the_window_is_not_silence`.
Changed: `tool_denial` (`web_search` → `failed`),
`no_birth_possible_leaves_the_room_short` (the shortfall is under
"Population shortfall", not "Rejected patches and failed votes").

## Task 12 — as built: exports, CLI, replay acceptance

**Export bundle (`room_engine::export`):** `write_bundle(store, room, out_dir) -> Result<Vec<PathBuf>>`
writes exactly design §5.8's list: `room.json` (the `rooms` row with
`seating/rules/config` parsed, `started_at/started_seq`, `last_seq`,
`events`, `last_day`, `last_day_ended`, `living`, `ended {at, reason, days}` or null),
`transcript.json` (spoken turns: seq, ts, turn_id, day, round, slot,
persona_id, name, version, text, tool_call_ids, injected_memory_ids),
`transcript.md` (`# Transcript` / `## Day d` / `### Round r` /
`**Name** (id, vN, slot s):` + text), `personas/<id>.v<N>.json` (one per
`persona_versions` row: philosophy, mutation, `by {kind,id,via}`, reason,
evidence, prev_version, diff from `persona_changes`), `memories/<id>.json`
(per persona born in the room, with an `accessed` count), `lineage.json`
(personas + `retired_day/retired_reason` + latest version), `rules.json`
(`{current, history, votes, ballots, rejected}`), `escapes.json`,
`actions.json` (each request with current `state`, `history`, `replies`
from `human.replied`), `reports/day-<N>.md` (every day whose `day.ended`
names a report, re-rendered by `report::render`), `costs.json` (summed in
seq order: `total_usd`, `models|searches|other {calls, usd, estimated_calls,
estimated_usd, tokens}`, `by_day`, `by_actor`, `caps_recorded`,
`budget_clamps`), `events.jsonl` (`write_jsonl(session_events)`).
Pure over the log: no clock, env or room.toml; objects have sorted keys,
so two writes are byte-identical. Persona ids are checked as safe file
names. `write_all(store, out_root)` → `<out_root>/full/<YYYY-MM-DD>/<room>/`
per room (date from the store's clock). The read commands print the same
functions' output (`room_json`, `transcript_md`, `persona_versions`,
`memories_json`, `lineage_json`, `rules_json`, `escapes_json`,
`actions_json`, `costs_json`, `report_days`).

**Store (`queries.rs`, fenced `v0 Task 12`):** `room_ids()`;
`query_json(sql, params, json_cols) -> Vec<Map<String, Value>>` (column
name keys; listed columns parsed as JSON; blobs refused).
**Prices:** `PriceTable::search_price(provider) -> Option<&SearchPrice>`.
**Redaction:** `x-subscription-token` added to the header list.

**Engine:**
- `Engine::run_attended(max_days, wait)` (ruling D18; `day.rs`): like `run`,
  but an intervention window (`Paused` with the budget latch clear) is
  waited out: `wait().await`, then `check_kill` (→ `Killed`), then the
  window gate (operator resume seen → go on; past `pause_timeout_hours` →
  `human.silent` + `room.resumed` at that poll → go on; else wait again;
  a poll writes nothing). A budget pause returns `Paused` at once.
  `max_days = Some(n)`: stop when the engine's day passes its n-th day; a
  window the last day opened is left open (not waited out). The CLI's
  `wait` sleeps `human::POLL_SECONDS = 2` s (real clock); tests advance a
  `FakeClock`.
- `human::end_window(store, room) -> Result<Event>`: `room resume` while
  another process waits — one `room.resumed { "resumed by the operator
  while the room process waited; the operator ended the intervention window
  after day d" }` (`system/engine`, envelope day d + 1, caused by the
  pause), or past the room's timeout `human.silent` first (one
  `append_all`). No open window → new `EngineError::NoWindow`, nothing written.
- `actions::nudge(store, room, text) -> Result<MemoryId>`: the starter
  nudge after `room start --days 0`; same events as `--nudge`; refused
  (blank, no room, day 1 started, a nudge already recorded, no living
  moderator).
- `Engine::resume` appends "; caps in force are room.toml's, not
  room.started's: weekly_usd_cap 75.0 → 50.0" to its `room.resumed`
  reason when the live caps differ (`engine::caps_change`).
- New `EngineError::{NoWindow(RoomId), Export(String)}`.
- Fixes carried from earlier reviews: `run_day` returns
  `StoreError::Corrupt` when an open day's `day.started` ts does not
  parse (was: skip the `min_day_seconds` floor); `human::timed_out` the
  same for a pause ts (was: "not timed out", holding the room forever); a
  `web_search` after a USD clamp in the same turn returns `clamped` at
  once (no second `budget.clamped` / `room.paused`).

**CLI (`room-cli`, `src/main.rs` + `src/cmd/*.rs`, clap derive).** Global
`--config <path>` (default `room.toml`). Paths in room.toml are used as
written (relative = relative to the working directory); the data dir
(reports, exports) is `paths.db`'s directory. Every store is opened with
`UlidGen` over `SystemClock`.

| Command | Does |
|---|---|
| `start [--room-id] [--nudge] [--days N] [--seed N] [--prices P] [--mock F]` | prices + keys (non-mock) → seeds → open DB → process lock → refuse if the DB holds a room (before the kill file is cleared, D4) → `clear_for_start` → `Engine::start` → run. `--days 0` sets up only. Default room id `room_<ULID>`, seed = clock ms |
| `stop-all` | pulls `paths.kill_file`; no DB, no key |
| `resume [--room-id] [--days N] [--prices] [--mock]` | lock held by another process → `end_window` (no key needed) or refused; else prices + keys → refuse an ended room ("has ended (<reason> after day d)") or a pulled kill switch (nothing written) → `Engine::resume` → run |
| `read transcript\|persona <id> [--history]\|memory <p> [--kind k]\|lineage\|rules\|escapes\|actions\|report [--day N]\|costs` (`--room-id`) | read-only; Markdown for transcript/report, JSON otherwise; `report` defaults to the last ended day; `costs` adds `caps_in_force` (live room.toml) and `caps_note` |
| `diff persona <id> <vA> <vB>` | `philosophy::diff` of the two texts (`v3` or `3`) |
| `approve <a> [--note]`, `deny <a> [--note]`, `reply <a> "<text>"`, `nudge "<text>"` | the operator's only writes (`actions::*`) |
| `export [--room-id \| --all]` | `<data>/<exports>/<room>/` or `<data>/<exports>/full/<date>/<room>/` |
| `replay <room> [--until S] [--from events.jsonl] --into <new.db>` | imports the room's events (from the DB or the file) into a fresh DB; refuses an existing target |

Run end: `--days` reached → `room.ended { max_days, days }`; collapsed →
`room.ended { collapsed }` (both `system/room`, final: resume refuses);
kill → exit 4, budget wall → exit 3, both resumable (no `room.ended`).
Exit codes: 0 ok, 1 refused/failed, 2 usage, 3 budget wall, 4 kill switch.
`boot` (start/resume): a run whose model roles are not all `mock://` is
refused unless the price file has every `(provider, model)` of `[models]`
and the search provider; the model keys (via `Router::from_config`) and
the search key must be in env (refusals name the env var only); one
stderr warning line names the unverified prices in use. Search:
`search.base_url = mock://<fixture>` → `FakeSearch`; `--mock` or mock
models otherwise → search off (every query fails); else `BraveSearch`
over `ReqwestTransport`. `--mock F` rewrites every provider and
embeddings `base_url` to `mock://F`.
**Process lock:** `<paths.db>.lock`, an open `BEGIN EXCLUSIVE` SQLite
transaction held for the process's life (released by the OS on exit or
crash). Not `std::fs::File::try_lock`: that needs Rust 1.89 and the
workspace MSRV is 1.85 (bumping it turns on new clippy lints across
unrelated crates).

**Tests:** 202 pass, 0 ignored (183 before). room-e2e
`acceptance_replay.rs` (1): 3 days (fixture `acceptance_replay.mock.json`,
population 3 under seed 7, `stagnation_days = 1`): innovator rewrites
days 1–2, `rounds_per_day` passes 2–1 (voted day 1 round 2), video-desk
retires on day 2 and its clone (`persona_0001`) is born, an `email_user` action queued then
approved and replied to by the operator, two searches ok; bundle file set
= design §5.8 exactly; deterministic; no key in any file; provenance on
every version; `events.jsonl` line count = `last_seq`, rebuilt from that
file alone = live dump (whole DB) and `assert_replay_equal`; `write_all`;
golden `acceptance_replay.e2e.jsonl`. `intervention_wait.rs` (4):
silence at the deadline (12 ten-minute polls, all read-only), operator
resume from another connection, stop-all during the wait, a budget pause
not waited out. `action_queue.rs` +1 (searches after a clamp). room-llm
+1 (`subscription_token_header_is_redacted_by_name`). room-cli `cli.rs`
+12 (real binary, temp dirs, mock fixtures): two-day run + every read +
export/--all; approve/deny/reply; replay (whole, `--until`, `--from`
file, existing target refused); unpriced model refused; missing model /
search key refused naming only the var (start and resume); second start
refused keeping the kill file; ended room's resume refused with its
reason; nudge only before day 1 and once; caps changed before resume
named; diff/history over a harness-built DB; D18 across processes
(window → operator `resume` from a second process → day 2 → `stop-all`
→ exit 4 → resume refused while the kill file stays → fresh-process
restart, all ids unique); the unverified-price warning (`--days 0`, no
call).

**Task 12 fix round 1 (review finding 1; rulings D19, D20; minors).** Supersedes the lines above where they differ.
- **Caps in force are in the log.** `RoomResumed` gains `caps_in_force: Option<Value>`
  (`#[serde(default, skip_serializing_if = "Option::is_none")]`, so every
  earlier event and golden serialises unchanged):
  `{"caps": <room.toml [caps]>, "cost_pressure_usd_per_day": n}`.
  `Engine::resume` records it when the live room.toml's limits differ from
  the ones in force before (`engine::caps_in_force(store, room, until_seq)`:
  the latest recorded `caps_in_force`, else the `room.started` snapshot's),
  and its reason says "caps in force are room.toml's, not the ones recorded
  before: <name a → b, …>". `engine::CapsInForce { caps, cost_pressure_usd_per_day }`;
  `caps_change(&CapsInForce, &CapsInForce)`. `Store::caps_in_force_at`.
- **Report:** `render` uses the caps in force at its cut for the daily hard
  cap, soft cap, weekly and session lines; after a recorded change it adds
  `- Caps in force since the resume at seq S (room.toml changed): <changes>`.
  Still a pure function of the log. `costs.json` gains
  `caps_in_force_recorded` / `caps_in_force_since_seq`; `room read costs`
  prints `caps_in_force` (from the log), `cost_pressure_usd_per_day_in_force`,
  `room_toml_caps` (live file) and a `caps_note` (also says when room.toml
  now differs and takes effect at the next start or resume).
- **D19: `--days N` is a run limit.** Reaching it prints "stopped after its
  --days limit (day d ended); `room resume` continues it" and exits 0 with
  no `room.ended`. `room.ended` is written only on collapse (`collapsed`,
  final). `room resume --days N` runs N more days.
- **D20: `room resume` releases `stop-all`.** With the kill file present
  (and no other process holding the lock) it calls
  `actions::release_stop_all(store, room, kill)`: appends `room.resumed
  { reason: "the operator released stop-all: the kill file <path> is
  removed and the room continues" }` from the **operator** (envelope day =
  the room's current day), then removes the file, then resumes and runs.
  No new kind (kinds stay exactly design §5.8); like any `room.resumed`, it
  also ends an intervention window that was open when stop-all was pulled.
  The room process never clears the file. `KillSwitch::clear_for_start` doc
  updated; the Killed message now points at `room resume`.
- **Operator actor:** `room.resumed` written by `Engine::resume` (plain and
  "operator ended the intervention window") and by `human::end_window` is
  `Actor::operator()`. After a timeout, `human.silent` stays `system/engine`;
  the following `room.resumed` is the operator's on the resume paths and
  `system/engine` in the waiting process's gate. Goldens regenerated:
  `permanent_identity` (3 lines) and `selection_birth` (1 line), only the
  `room.resumed` actor.
- **Race closed:** `Store::append_all_if(cond, events)` checks `cond` and
  writes in one `BEGIN IMMEDIATE` transaction (`Ok(None)` = nothing
  written); `room_store::resumed_after(conn, room, seq)`. Used by the
  silence path (gate and resume), `resume_window` and `end_window`
  (`NoWindow` when the guard fails), so two processes never both close one
  window.
- **Ids as file names:** `export::file_id` is public; the CLI applies it to
  the room id of a single-room export and validates `start --room-id` before
  anything is touched.
- **Tests:** 206 pass, 0 ignored. New: room-store
  `append_all_if_writes_only_when_the_guard_holds`; room-e2e
  `report_shows_the_caps_in_force_after_a_resume`; room-cli
  `days_is_a_run_limit_and_resume_continues`,
  `unsafe_room_ids_are_refused_before_anything_is_written`. Changed:
  `start_with_mock_runs_two_days…` (no `room.ended`),
  `resume_of_a_collapsed_room_is_refused_with_its_reason` (was the ended
  `max_days` room; population 1 collapses before day 1),
  `running_process_waits…` (resume after stop-all releases it, the release
  is an operator `room.resumed` and the room runs day 3),
  `operator_resume_from_another_connection_ends_the_wait` (operator actor).

## Task 14 — as built: `room run`, budget wait, Linux VPS deploy kit

Rulings D21 (`room run`; restarts never release stop-all) and D22 (wait
out budget pauses) extend the plan's Task 14. Supersedes Task 12's lines
where they differ.

**CLI `room run [--room-id] [--days N] [--prices P] [--mock F]`**
(`cmd/run.rs`): kill file pulled → exit 4, nothing read or written, the
file stays (checked before boot and again after the lock); prices + keys
(`boot`) → open/create DB → process lock → no room in the DB: `room
start`'s path (`start::begin`, seed from the clock, no nudge) but the kill
file is never cleared → else `resolve_room`; `room.ended` → exit 5 ("has
ended (<reason> after day d)"), nothing written; else
`Engine::resume_as(.., Resumer::Restart)` and `run_room`. Prints
`room <id> continued at day d, round r`. `start.rs` gains the shared
`begin`, `new_room_id`, `load_cast`. **Exit codes:** 0, 1, 2 as before;
3 = a budget wall no wait can free; 4 = kill switch (also `room run`'s
refusal); 5 = `room run` found an ended room (`Exit::Ended`).

**Engine:**
- `Engine::resume_as(store, cfg, router, search, kill, room, Resumer)`;
  `Engine::resume` = `resume_as(.., Resumer::Operator)` (unchanged).
  `Resumer::Restart`: `room.resumed` from `system/engine`, reason
  "continued by `room run` after the room process started (a restart, not
  an operator resume); <resume reason>[; caps change]", with
  `caps_in_force` when the caps changed. With an intervention window open
  it writes **nothing** (any `room.resumed` after the pause would close
  it, `last_pause.resumed`); the D18 gate then holds the run in the window.
- `day::Wait { Window, Budget }`; `run_attended(max_days, wait: FnMut(Wait)
  -> F)`. `day::BUDGET_POLL_SECONDS = 60` (the CLI's budget poll;
  `human::POLL_SECONDS = 2` for windows).
- Budget wait (D22): a clamp in `turn::call_model` or `search` now calls
  `mark_budget_paused(reason, BudgetHold { scope, counter, est_usd,
  est_tokens, pause_event })` (`Engine::budget_hold()`). In
  `run_attended`, `Paused` with a hold: `Router::cap_room` first — `Never`
  → return `Paused` at once (exit 3); else loop { `wait(Wait::Budget)`;
  `check_kill` (→ `Killed`); `cap_room`: `Fits` → `room.resumed
  { "budget pause released: the <scope> <counter> cap's <rolling 24 h |
  rolling 7 days> window has room again for the clamped call's estimate
  ($x); …" }` (`system/engine`, caused by the budget `room.paused`), latch
  cleared, the day continues (resume-safe `run_day`); `Wait` → poll again
  (writes nothing); `Never` → `Paused` }. The retried call goes through
  `check_caps` as always.
- `actions::release_stop_all`: with an intervention window open and past
  `pause_timeout_hours` (from the room's snapshot), `human.silent`
  (`system/engine`, caused by the pause, envelope day = the pause's day)
  then the operator's `room.resumed` (caused by the silence, reason adds
  "the intervention window after day d timed out after h h …"), one
  `append_all`. `human::timed_out_at` is `pub(crate)`.
- `export::file_id` error: `id "<x>" is not a safe file name`.

**Router (room-llm):** `RouterError::Clamped` gains `est_usd: f64,
est_tokens: u64`. `check_caps` is split: `cap_checks(store, session, est,
est_tokens) -> Vec<CapCheck>` (reads only, same order and sums) and
`Router::cap_room(&Store, Option<&SessionId>, est_usd, est_tokens) ->
CapRoom { Fits | Wait {scope, counter} | Never {scope, counter} }` (pub,
re-exported). `Never`: a session cap, or the estimate alone over the
limit.

**Deploy kit:** `deploy/room.service` (`User=room`,
`WorkingDirectory=/var/lib/room`, `EnvironmentFile=/etc/room/room.env`,
`ExecStart=/usr/local/bin/room run --config /var/lib/room/room.toml`,
`ExecStop=/usr/local/bin/room stop-all`, `Restart=on-failure`,
`RestartSec=30`, `RestartPreventExitStatus=3 4 5`,
`StartLimitIntervalSec=600`/`StartLimitBurst=5`, systemd hardening with
`ReadWritePaths=/var/lib/room`, `UMask=0077`); `deploy/room.env.template`
(`ANTHROPIC_API_KEY=`, `OPENROUTER_API_KEY=`, `OPENAI_API_KEY=`,
`BRAVE_API_KEY=`, = room.toml.example's `api_key_env`s);
`deploy/backup.sh` (bash; refuses unless the env file's mode has no bit
outside 0600 and its owner is `room`, GNU or BSD `stat`; `sqlite3 .backup`
to a partial file, `PRAGMA integrity_check`, rename to
`/var/backups/room/room-<UTC>.db`; `exports-<UTC>.tar.gz`; deletes
`room-*.db` / `exports-*.tar.gz` with `-mtime +13`; test-only overrides
`ROOM_ENV_FILE`, `ROOM_ENV_OWNER`, `ROOM_DATA_DIR`, `ROOM_BACKUP_DIR`);
`deploy/room-backup.service` (oneshot, `/usr/local/bin/room-backup.sh`)
and `.timer` (daily 03:30, `Persistent=true`); `docs/deploy.md`.

**Tests:** 222 pass, 0 ignored (206 before). room-cli `cli.rs` +4:
`run_starts_then_continues_and_never_releases_stop_all`,
`run_on_an_empty_db_with_stop_all_pulled_is_refused`,
`run_of_a_collapsed_room_exits_5_and_writes_nothing`,
`run_leaves_an_open_intervention_window_open`; the unsafe-id test also
checks the generic message. room-e2e `budget_wait.rs` (2, golden
`budget_wait.e2e.jsonl`): a day-soft clamp on day 2 waited out (released
24 h later, no model request in between) and the room completes 2 days;
stop-all during the wait → `Killed`, no release. `intervention_wait.rs`
+2: release past the timeout records `human.silent` first; inside it, no
silence. `deploy_kit.rs` (8): no secret values, the template's names =
room.toml.example's, unit directives, backup refuses loose modes (644,
640, 604, 700) and a wrong owner writing nothing, a real backup (db +
tarball, 14-day retention, 0600 copies; skipped with a note without
`sqlite3`), shellcheck (skipped with a note without it), docs coverage.

**Task 14 fix round 1 (review finding 1; ruling D23; minors).** Supersedes the lines above where they differ.
- `deploy/room.service` has **no `ExecStop`** (D23): `systemctl stop`,
  restart and reboot stop the process with systemd's normal signal and
  the next `room run` continues the room; only `room stop-all` holds it
  down (exit 4, not restarted). `docs/deploy.md` §6 rewritten to match.
- `deploy/room-backup.service`: `ReadWritePaths=/var/backups/room
  /var/lib/room`, `ReadOnlyPaths=/etc/room` (a read-only data dir makes
  `sqlite3 .backup` of a WAL db fail with CANTOPEN once a clean exit
  removed `-wal`/`-shm`).
- `backup.sh` refuses a backup dir containing a single quote (the
  `.backup '…'` target is single-quoted).
- `docs/deploy.md` §3 installs config and seeds with `sudo install -o room
  -g room`; the restore step moves `room.db`, `-wal`, `-shm` one by one.
- **Tests:** 223 pass, 0 ignored. `deploy_kit.rs` (9): the unit asserts no
  `ExecStop`; the backup unit's writable/read-only paths; the backup test
  asserts its WAL db has no `-wal`/`-shm`; new
  `backup_refuses_a_single_quote_in_the_backup_dir`.

**Correction (final review):** the Task 14 "Deploy kit" paragraph above
still lists `ExecStop=/usr/local/bin/room stop-all`, `RestartSec=30` and
`StartLimitIntervalSec=600`/`StartLimitBurst=5`. Fix round 1 (D23) removed
`ExecStop`; the final review fix wave (D39) set `RestartSec=60`,
`StartLimitIntervalSec=3600`, `StartLimitBurst=20`. `deploy/room.service`
is the source.

## Final review fix wave (D38, D39, D40)

Supersedes the sections above where they differ.

**Caps (C1, D38).** `Caps.usd_per_session: Option<f64>` and
`Caps.max_tokens_per_session: Option<u64>` (`#[serde(default,
skip_serializing_if = "Option::is_none")]`): lifetime caps on the room,
absent by default and not checked when absent; when set they must be
positive / non-zero, and the `session ≤ day` rule is gone.
`room.toml.example` leaves both commented out with a lifetime-cap note and
`max_tokens_per_call = 4096`; the E2E harness's mock config has no session
caps and `max_tokens_per_call = 4096` (`room_e2e::mock_config_session_caps
(knobs, usd, tokens)` sets them). `CapRoom::Never { scope, counter, limit:
f64, attempted: f64 }` (no longer `Eq`); `CapRoom::describe() -> String`
names the cap and its numbers; `Engine::budget_room()` is `pub` and the
CLI's exit-3 message uses it. `engine::caps_change` compares the union of
keys (a cap set on one side only shows as `unset`). Report spend line:
`This room so far: $x (no lifetime cap)` or `… of the $y lifetime
(session) cap`. A config field added later needs `#[serde(default)]` so
older `room.started.config` snapshots still resume (guarded by a test).

**Router retries (I1, D39).** `room_llm::{FIRST_WAIT_MS = 2000,
MAX_WAIT_MS = 120000, RETRY_WINDOW_MS = 600000, backoff_ms(retry,
retry_after_secs) -> i64, is_transient(status) -> bool}`. HTTP
408/425/429/5xx and transport errors are retried (2 s doubling, capped at
120 s per wait; `Retry-After` seconds honoured within the cap) while the
waits add up to ≤ 10 min; then the last `Http`/`Transport` error. Every
attempt runs the kill check and the cap check first and is recorded as a
request/response pair (failed ones at the estimate; an HTTP error with
`Retry-After` records `error: "HTTP 503 (retry after 7 s)"`). Other 4xx
return at once; malformed is still retried once. `HttpResponse` gains
`retry_after: Option<u64>` (`http::retry_after_secs(&HeaderMap)`); the
mock fixture entry gains `retry_after`. `Clock::skip_millis(ms)` (default
no-op; `FakeClock` advances) — the router waits in real time on a real
clock (1 s slices, ending early on a pulled kill switch) and skips on a
fake one. room-llm depends on `tokio` (time). The E2E crash fixtures use
HTTP 400 (not retried) instead of 500. `deploy/room.service`:
`RestartSec=60`, `StartLimitIntervalSec=3600`, `StartLimitBurst=20`.

**Day summary (I2, D40).** `turn::{DAY_SUMMARY_CAP = 4000,
summarize_day(&[(round, persona, text)]) -> String}`: one `- round R,
<persona>: <one_line(cap(text))>` line per turn of today not among the
recent turns, oldest first; over the cap the most recent whole entries
are kept behind `- (N earlier turns of today not shown)`. It fills the
prompt's "Today so far" slot and joins the retrieval query. Only scenarios
with more than `CONTEXT_TURNS` turns in a day change
(`acceptance_replay`, `ten_round_day`, `lifetime_caps`: model.request
bodies, memory.accessed rows, turn.spoken injected ids).

**Budgets (I3).** `REFLECT_MAX_TOKENS` and `mutation::STRUCTURED_MAX_TOKENS`
(blend, mutate) = 2048; `DISTILL_MAX_TOKENS` stays 1024 (sized with
`DISTILL_BATCH`, D13); `TURN_MAX_TOKENS` 1024.

**Minors.** A rejected `rewrite_philosophy` refuses only the rewrite: the
reflection's valid memories are written, the `tool.result` (outcome `ok`)
carries `rewrite_refused: "<why>"` and the message says the philosophy was
not rewritten; no version, no retry. A turn calling a tool of the
persona's birth allowlist that the turn does not offer (`reflect`) gets a
plain `tool.result { outcome: failed, message: "reflect is only available
at the end of the day, …" }` and no gateway record (no escape); names
outside the allowlist go to the gateway as before. The OpenAI-compatible
adapter accepts tool-call `arguments` as a JSON object (kept as its JSON
text in `raw_arguments`). `docs/deploy.md`: `apt install sqlite3
ca-certificates`, first-run caps without session caps, the retry
behaviour, the new unit limits.

**Tests:** see the fix report (`.superpowers/sdd/v0-plan/final-fix-report.md`).
New: room-core `config.rs` +2 (optional session caps; an older snapshot
resumes), room-llm `router.rs` +9 (absent session caps; configured token
cap clamps and names its numbers; 429 then 200; Retry-After honoured and
capped; 400 not retried; give-up after the window; kill between attempts;
cap between attempts; object tool arguments), room-engine `budgets.rs` (2)
and `day_summary.rs` (3), room-e2e `lifetime_caps.rs` (2, golden
`lifetime_caps.e2e.jsonl`), `ten_round_day.rs` +1 (golden
`day_summary.e2e.jsonl`), `memory_writes.rs` +1 (golden
`reflect_rewrite_refused.e2e.jsonl`; the reflect-in-turn test now expects
a plain failure), `deploy_kit.rs` asserts the new unit limits and
`ca-certificates`.

**Seeds path (D41).** `OuterConfig.config_dir: Option<PathBuf>` (not
parsed, not in the snapshot; `room_cli::cmd::load_config` sets it to the
config file's directory) and `OuterConfig::seeds_dir() -> Option<PathBuf>`
(absolute as written; relative joined to `config_dir` when known, else as
written). `room.started.config` records `paths.seeds` exactly as written.
Engine start/resume and `load_cast` use `seeds_dir()`.
`room_e2e::with_seeds` writes `seeds/personas` with `config_dir` = the
workspace root (`room_e2e::workspace_root()`), so no golden holds a machine
path; `room-e2e/tests/golden_paths.rs` fails if any artifact contains the
checkout's absolute path, `/Users/` or `/home/`.

---

# v1 as built (plan `docs/plans/v1-plan.md`, design `docs/superpowers/specs/2026-11-06-escape-matrix-v1-design.md`)

Real interfaces per v1 task, condensed from each task's report. Where
these differ from the v0 sections above, these win. Schema is
`SCHEMA_VERSION = 8` after Task 8 (migrations 2–8 are v1's, one per task
that adds tables; every table still gets the append-only triggers).

## v1 Task 1 — room keys and `room upgrade` (D24, D33; rulings R1, R2, R8)

The room id stays in `session_id` (R1): `personas`, `persona_versions`,
`persona_status`, `rules`, `rule_versions`, `vitality`, `memories` and
`persona_changes` are keyed by it, so one seed id can live in several
rooms. Identity queries take the room:
`Store::{memories_for, relationships_about, last_spoke_day,
current_version, undistilled_episodes_older_than, versions_by_day}(&RoomId,
…)`; `retrieval::{score_all, retrieve}` and `vitality::compute` take
`room: &RoomId`. `Store::open` on a v0 file (user_version 1) fails with
`StoreError::NeedsUpgrade { found }`.
`room_store::upgrade(from, to, clock, ids) -> Upgraded { store,
from_user_version, events_replayed, rooms: Vec<RoomCount>, marker }`
replays the old log into a new file, verifies every table, and appends the
operator's `store.upgraded { from_user_version, events_replayed }` (events
only; the marker Task 8 uses, R3). CLI: `room upgrade --from <v0.db> --to
<new.db>`. `config.world.room_cap: u32` (≥ 1). `EngineError::RoomCap {
cap, held }`, `RoomExists(RoomId)`. `SeqIdGen::with_counters`;
`Harness::upgraded(scenario, from, events)`; committed v0 fixture
`tests/e2e/fixtures/v0_mid_day/` (R2).

## v1 Task 2 — shared store and `BudgetGate` (D25, D34; R4, R9, R10)

`room_store::SharedStore` (`Clone`, `Arc<Mutex<Store>>`; `lock() ->
StoreGuard`, panics on re-entry; `same()`); `Store::append_computed(f)`
runs a read-and-append in one `BEGIN IMMEDIATE`;
`spent_since(conn, since, Option<&RoomId>)` sums envelope costs plus open
reservations. Tables `budget_reservations`, `budget_settlements`, view
`open_reservations`. `room_llm::GateCaps { weekly_usd_cap, usd_per_day,
usd_per_room_day, room_soft_usd_per_day }` (`GateCaps::of(cfg)`);
`BudgetGate::new(store, caps)`: `reserve(ctx, est) -> Result<Reservation,
GateError::{Clamped, NoRoom, Cost, Store}>`, `settle`, `settle_with(r,
carrier)` (the carrier's envelope cost is the spend, one transaction),
`settle_open(room)` (crash recovery at resume), `cap_room(room, est) ->
CapRoom::{Fits, Wait, Never}`. One rule decides the binding cap and its
permanence for both (`gate::binding`: a cap the estimate alone exceeds
wins; else week, day, room_day, day_soft). Kinds `budget.reserved
{reservation_id, room, usd}`, `budget.settled {reservation_id, usd,
estimated}`; `BudgetScope::RoomDay`. `Caps.usd_per_room_day` (default 5);
the v0 session caps are gone (R10). Validation: soft ≤ room day ≤ day ≤
week, `room_cap × soft ≤ day`. `Router::chat/embed/reserve_search` take
`&BudgetGate`; the provider is called with no lock held. A permanent clamp
parks the room: `room.paused "parked: <scope>"`, `Engine::parked()`.
`Store::spent_between` (the report) counts open reservations too.

## v1 Task 3 — several rooms in one process (D24; R7, R11, R12)

`Engine::{start_with_gate, resume_with_gate}(gate, cfg, router: impl
Into<Arc<Router>>, …)`; `engine.router: Arc<Router>`;
`personas::room_rng_seed(base, index)`. `rooms::plan_rooms(store, cap,
named) -> Vec<Plan::{Start{room,index}, Continue(room), Ended{room}}>`
(`room_<n>` ids); `rooms::run_rooms(engines, max_days, wait) ->
Vec<RoomEnd { room_id, engine: Option<Engine>, outcome }>` (one
`LocalSet`, deterministic on the fake clock); `RoomEnd::stop() -> Stop::
{Completed, Collapsed, Killed, Parked, Failed, Halted}`; `verdict(stops)`.
`room_cap` default 3 (R7). Fail fast (R12): a failed room records
`room.paused "failed: …"` (scrubbed by `Router::scrub_secrets`) and halts
the others (`halted: …`) at their next boundary; `room run` exits 1.
Stop-all release (R11): `actions::{rooms_held_by_stop_all,
release_stop_all_rooms}`; a bare `room resume` releases every held room.
`Engine::start_check`. CLI `room run [--room-id <id>]… [--days N]`; exits
4 > 1 > 5 > 3 > 0. Per-room exports `<exports>/<room>/`, reports
`<exports>/<room>/reports/day-<N>.md`. Harness:
`assert_rooms_replay_apart`, `mock_config_capped` adds `room_cap = 1`.

## v1 Task 4 — commons (D26; R13, R14)

Tool `note_commons {text ≤ 500, cites}` (one per persona per round;
`ToolRequest.notes_this_round`), in `personas::STANDARD_TOOLS`. Kind
`commons.noted {room, persona, note_id, text, cites}` (prefix `note`),
table `commons` (migration 4). `Store::{commons_latest(room, n),
commons_notes_by, is_commons_cite}`. Every turn prompt shows the latest
`COMMONS_SHOWN = 10` notes of its own room in an untrusted block
(`prompt::commons_block`); `export::commons_json`, `commons.json` in the
bundle. Notes are never memory and never audited.

## v1 Task 5 — embeddings (D28, D33; R15, R16, R17)

`OuterConfig.embeddings: Option<EmbeddingsConfig>`; kinds `memory.embedded
{memory_id, model, vector}`, `commons.embedded {note_id, model, vector}`
(`json::Vector`, f32 LE BLOB), tables `memory_embeddings`,
`commons_embeddings` (migration 5), and `embed.disabled_for_day {day,
reason}` (events only). `Router::embeddings_model()`.
`retrieval::{relevance, cosine, Query{text, vector}, score_memories,
score_notes(…, exclude)}`: cosine when both vectors exist, else Jaccard;
notes compete for the same top-K slots (R13, R17) and never count for
vitality. One query embed per turn; `memory::embed_day` batches the day's
items plus up to `BACKFILL_PER_DAY = 64` old ones (R15, lazy backfill).
A failed (non-clamp) embed latches embeddings off for the rest of that
room's sim day (`Store::embed_disabled_on`, R16). Mock: `MockFixture.
{embeddings, embedding_failures}`; harness `mock_router_embedded`.

## v1 Task 6 — respect and warmth (D32)

Relationship memories carry optional `respect` and `warmth` in −1..1
(`MemoryWritten`, `memories.respect/warmth` with CHECKs, migration 6;
`memory::{FEELING_MIN, FEELING_MAX}`; refused on other kinds or out of
range). Prompts show them (`prompt::feelings` → `" (respect 0.80,
warmth -0.50)"`); `relational_shift` counts a change in text or either
number. Children inherit stubs only.

## v1 Task 7 — drift auditor and quarantine (D29, D35, D37)

`audit::run(&mut Engine)` at end of day after distillation (order:
reflection → distillation → audit → embed batch → evolution tick →
report), at most once per real Europe/Sarajevo week per room
(`time::sarajevo_week`) on the first day with unaudited original notes;
`AUDIT_BATCH = 10` per forced `audit` call as `system/auditor` on the
moderator role. Kinds `audit.started {week, notes}`, `memory.audited
{memory_id, verdict: faithful|drifted|corrupted, reason}`,
`memory.quarantined {memory_id, reason, via}` (copies via `links`),
`audit.failed {memory_ids, reason}`; tables `memory_audits`,
`memory_quarantine` (migration 7). `Store::{quarantined, unaudited_notes,
memory_in, copies_of, last_audit, quarantine_notices}`. Quarantined notes
leave retrieval, inheritance and the embed batch; no memory row changes;
the author is told in its next reflection. A malformed reply (after one
retry) or a provider failure records `audit.failed` and the day goes on.

## v1 Task 8 — real email (D30, D35, D36; R3, R6)

`OuterConfig.{contact: Option<ContactConfig{to}>, smtp:
Option<SmtpConfig{host_env, port_env, user_env, pass_env, from_env, tls}>}`
(never in the snapshot); `oversight.email_daily_report` (false).
`time::{sarajevo_day, sarajevo_day_bounds, sarajevo_day_before}`;
`email_frequency` is per persona per real Sarajevo day (R6). Kinds (actor
`system/outbox`) `action.send_started → action.sent {message_id} |
action.send_failed {error}`, `digest.send_started/sent/send_failed`; table
`mail_sends` (migration 8) with triggers: one outcome per send, only an
`email_user` action approved after the last `store.upgraded`; view
`action_send_status` (`sent | failed | unknown`). `room_mail::{Mailer,
OutgoingMail, SmtpSettings::from_lookup(..).secrets(), SmtpMailer,
FakeMailer}`. `outbox::Outbox::new(to, mailer, kill).with_daily_digest(b)
.scrubbing(secrets)`, `poll(&SharedStore)`, `beside(rooms, &outbox,
&store, tick, log)`, `POLL_SECONDS = 30`. Only `room run` mails
(`cmd::run_rooms_mailing`); at most once, never retried.

## v1 Task 9 — read-only web view and `--follow` (D31)

`room_web::{Web::open(db, poll), router(Web), serve, routes(),
bind_warning, DEFAULT_BIND = "127.0.0.1:8737"}`: one GET-only route table
(rooms, transcript + SSE tail `GET /rooms/{room}/events[?after=seq]`,
lineage, persona, rules, escapes, actions, commons, reports, report/{day},
costs, spend, two static assets), CSP with no inline script, every
persona-written string through `html::escape`. `Store::{open_read_only,
refuses_writes, events_after, room_last_seq}`;
`export::{transcript_after, turn_md, MdCursor}`. CLI `room serve [--bind]`,
`room read transcript --follow [--poll-ms N]`.

## v1 Task 10 — acceptance, deploy and docs

`crates/room-e2e/tests/acceptance_v1.rs` (golden
`acceptance_v1.e2e.jsonl`, fixture `acceptance_v1.mock.json`): three rooms
× seven sim days in two `room run`s (Thursday days 1–3; the clock moves to
Monday 00:00 Sarajevo; days 4–7 with the outbox beside them), the v1 caps
÷ 100 so the soft cap binds. It checks per-room and whole-DB replay, a
seq-order walk of every reservation, settlement and cost against every
cap, the append-only triggers on every table, a dump subset, and sentinel
keys / SMTP login / recipient absent from the DB, the log, every export,
every report and every web page. Harness additions:
`room_e2e::mock_config_caps(knobs, week, day, room_day)` and
`mock_router_embedded_keyed(cfg, mock, kill, embed_usd, &Secrets)`
(backends carry the keys `Secrets` holds). Docs: README *How to run v1*,
`docs/deploy.md` *Caps and rooms*, R9 first-run caps, unparking one room,
`docs/HANDOVER.md`.

## v1 final whole-branch review fix wave (C1, I1, M1, M3, M4)

**Failure streak (C1).** `Store::failure_streak(room, exclude_actor) ->
Option<FailureStreak { since_ts, last_status, last_error }>`: the room's
failed chat `model.response`s (joined to their `model.request
{purpose: "chat"}` by `caused_by`) since its last ok one, skipping
`system/<exclude_actor>`. `room_llm::AUDITOR_ACTOR = "auditor"`
(`audit::AUDIT_ACTOR` is it). In `Router::run`, a call with purpose chat
and `kind != Audit` checks `max(waited_ms, streak) + wait >
RETRY_WINDOW_MS` before each retry wait, and on a clamp returns the last
transient error (this call's, else the log's last failure when its status
is transient or it was a transport error) once the streak is past the
window. Embedding calls and the auditor neither start nor end a streak.
No new event kind; no golden changed. Tests: `room-llm/tests/router.rs`
(`a_failure_streak_outlasts_budget_pauses_for_every_room_call_kind`,
`a_clamp_past_the_streak_returns_the_last_transient_error`,
`a_success_resets_the_failure_streak`,
`audit_and_embedding_failures_do_not_start_the_streak`), E2E
`room-e2e/tests/provider_outage.rs` (golden `provider_outage.e2e.jsonl`).

**Halt in retry waits (M4).** `room_llm::HaltSignal = Arc<OnceLock<RoomId>>`
(the engine's `Halt`); `Router::watch_halt(halt)` (replaces an earlier
run's); `run_rooms` calls it for every engine. A retry wait ends early on
it and no attempt is sent after it: `RouterError::Halted`, which
`call_model`, the auditor and the embed path turn into
`Engine::halted_by_router()` (the engine's `room.paused "halted: …"`).

**SMTP scrub (I1).** `SmtpSettings::secrets()` also lists base64 (standard,
padded and unpadded) of `"\0user\0pass"`, `user` and `pass`, longest
first. The outbox always scrubs its own `to` as well.

**Room-less events in exports (M1).** `export::SHARED_DIR = "_shared"`,
`write_shared(store, dir)` (`<exports>/_shared/events.jsonl`: every event
with no `session_id`, i.e. `store.upgraded` and `digest.*`),
`read_exported(path)` (a room's `events.jsonl` plus
`shared_beside(path)` = `<path>/../../_shared/events.jsonl`, merged by
seq), `room_dir_name(room)` (refuses a room called `_shared`);
`Store::roomless_events()`. `room export` writes `_shared/` beside the
room, `--all` under `full/<date>/_shared/`; `room replay` replays the
room-less events too (from the DB, or from the export beside `--from`).

**M3.** `room_store::shared` docs: under `spawn_local` the per-thread
`HELD` check, not `!Send`, is what catches a guard held across an await.

## Fix — reflect repair (first paid run, day 3)

DeepSeek V4 Flash wrote `relationship` memories without `about_persona_id`
twice; the reflection failed and the persona lost every memory of the day.

**`room_engine::reflect::check`:** a `relationship` memory whose
`about_persona_id` is missing, or names an id no persona of the room has,
is no longer an error. It is about the one other **living** persona of the
room whose display name or id its text contains (lowercased, whole words:
no letter, digit or `_` either side; the author never counts); naming none
or several, its kind becomes `episodic` and any `respect`/`warmth` is
dropped. An `about_persona_id` of the author itself, or a retired persona,
and every other check (count, kind, text, importance, feelings, evidence)
keep the old behaviour: one correction retry, then `reflection.failed`.

**Decisions.**
- Repair on the reply it came in, not after the retry: the repair is
  code-only and deterministic, a retry costs a paid call, and the run showed
  the model repeating the mistake after the correction anyway. A reply that
  is also invalid otherwise is still retried (and repaired on the retry).
- Recorded as `tool.result.result.repaired: [{memory_index (1-based, as in
  "memory N" reasons), action: "named"|"downgraded", memory_id,
  about_persona_id?}]`, present only when something was repaired. No new
  event kind: the reflection's `tool.result` already carries its other
  sanitising (`dropped_evidence`, `rewrite_refused`), it is caused by the
  `tool.called` whose args keep the model's raw memory, and old events stay
  byte-identical (no payload or projection change).
- Daily report: `- repaired: N (named X, downgraded Y)` after the four
  `## Reflection failures` lines, only when N > 0.

**Tests:** E2E `room-e2e/tests/reflect_repair.rs` (fixture
`reflect_repair.mock.json`, golden `reflect_repair.e2e.jsonl`, replay
equal). No existing golden changed.

## Chronicler (the daily report's plain-language story)

**Where.** `room_engine::chronicle::run`, end-of-day step 3a in `day.rs`:
after the evolution tick (so the day's births and retirements are in it),
before `report::write_day`. Skipped when `Engine::chronicler` is off, when
the day already has `chronicle.written`/`chronicle.failed` (a resume), or
when the day has no turns.

**Config.** `[oversight] chronicler = "on" | "off"` (`room_core::config::
Switch`). Absent: `OuterConfig::chronicler_on()` is on exactly when the
moderator role's provider `base_url` is not `mock://`
(`room_core::config::MOCK_SCHEME`, which `room_llm::MOCK_SCHEME` now
re-exports). Read from the live `room.toml` (`Engine::chronicler`, set in
`start_with_gate` and `resume_with_gate`), like `exports`. Serialised in
the snapshot only when set, so every older golden is byte-identical.

**Call.** One forced `chronicle` tool call (`room_tools::tools::CHRONICLE`,
not in `REGISTRY`), actor `system/chronicler`
(`room_llm::CHRONICLER_ACTOR`), role `moderator`,
`CallKind::Chronicle` (mock key `kind = "chronicle"`, persona `<none>`,
slot 0, the day's last round), `max_tokens` 2048, through the gate. Input:
personas (id, name, born/retired today), the transcript (`[round r] id:
text`, cut by `compact` to one shared per-turn length, at least 160
characters, when over 48 000 characters; every turn kept), then the day's
rewrites (sentence-level dropped/added summary), relationship memories
(respect/warmth before → after), rule proposals/votes/changes (the
day-1 seeds carry no day, so never), births/retirements, escape attempts (no `detail`),
commons notes and quarantines. Malformed → one retry with the reason →
`chronicle.failed`. A clamp (`budget.clamped` by the gate, then
`chronicle.failed`) or a provider failure records `chronicle.failed`; the
room is not paused and the call is outside the failure streak
(`router::SOFT_ACTORS`; `Store::failure_streak` now takes a list).

**Check.** Chronicle lenient: no string length caps and no item maximums
(the schema has neither; the 2048-token output budget bounds the story);
every item the model returns is kept whole. Malformed, whole: a missing
field, a blank required string, a wrong type, or a list under its minimum
(topics ≥ 2, turning points ≥ 1, watch_next ≥ 1). Before the check, a
reply with no tool call whose text holds a JSON object (`[tool call
chronicle: {...}]`, a fenced block) is salvaged: the first top-level
object that parses (unwrapped from `{"arguments": {...}}`) is read as the
`chronicle` call, recorded as `tool.called` like a real one, and
`chronicle.written.salvaged` is `true`. Item by item: an unknown
`persona_id` drops the item; a quote (wrapping quotes and ellipses
trimmed) must occur in that persona's turns of the day, both sides
normalised (curly quotation marks as straight, dashes as `-`, `…` as
`...`, whitespace squashed), else the turning point is dropped; the quote
is kept as the model wrote it. Drops go to `chronicle.written.dropped`.

**Record.** `chronicle.written {day, chronicle, dropped, compacted,
salvaged}` (`salvaged` serde-default, never serialised when false)
(caused by the accepted `tool.called`) → migration 9 table `chronicles`
(append-only, `UNIQUE (session_id, day)`); `chronicle.failed {day,
reason}` is an event only. `SCHEMA_VERSION` = 9.

**Report.** `report::render` puts `## The day in plain words` right after
the title when the window has a chronicle event (a failed one is one
line), then "The sections below are written by code …; only the story
above came from a model." With none, the report is byte-identical to
before. The web report page, `room read report`, the export bundle and the
daily digest all render through `report::render`.

Tests: `room-e2e/tests/chronicler.rs` (goldens `chronicle.e2e.jsonl`,
`chronicle_outage.e2e.jsonl`, `chronicle_clamp.e2e.jsonl`,
`chronicle_lenient.e2e.jsonl`, `chronicle.day-1.md`), `room-web/tests/web.rs`
(`report_page_opens_with_the_escaped_story`).

### Chronicle backfill (`room chronicle`)

**Command.** `room chronicle --day N [--day M …] | --days A-B [--room-id R]`
(`crates/room-cli/src/cmd/chronicle.rs`): tells ended days that have no
story, one after another, each its own call. Boots the router like
`room resume` (keys from env, prices), then
`room_engine::chronicle::backfill` per day.

**Refused, writing nothing** (`chronicle::backfill_refusal`, every day
checked before the first call; exit 1): the chronicler is off in the live
`room.toml` (`chronicler_on()`), the kill switch is held (no `kill.pulled`
is recorded either), or a day has not ended (`Store::day_ended`). A day
with `chronicle.written` is a no-op ("already has its story"); a day with
no turns too. A day with only `chronicle.failed` may be asked again
(decision: the operator's explicit ask is the retry; each attempt is its
own `chronicle.requested` → call → `chronicle.written|failed`, and the
report shows the written story, else the latest failure).

**Record.** The operator's `chronicle.requested {day}` (new kind, operator
only, enforced by the store; event only), then the chronicler's call as at
a day's end: actor `system/chronicler`, moderator role, forced tool,
through the gate, envelope day N and the day's last round. Its
`budget.reserved`/`model.request` are `caused_by` the request; a
`chronicle.failed` that no reply carries (clamp, provider failure) is too.
The input is read from the log up to day N's `day.ended`, so it is what
the chronicler would have seen. Old events are untouched; every older
golden is byte-identical.

**Report.** `report::render` takes the window's stories from the whole log
by payload day (written over failed), since a backfilled one sits after
the cut at `day.ended`; the sections below are unchanged. The command
rewrites the report file of the window ending the day (when that day has
ended). `room read report`, the web page and the export render through
`render`. The daily digest already mailed is not sent again.

**Beside a running service.** Decision: it runs while `room run` holds
the room lock, as `approve`/`reply`/`nudge` do: it takes no lock and only
appends (seq assigned in each append's transaction), and nothing it writes
is read by the running day loop (`last_day` reads `days`, the failure
streak skips the chronicler, the live chronicler looks only at its own
day). `Engine::attach` opens the room writing nothing: no `room.resumed`,
no `settle_open` (which would close the service's in-flight
reservations). Spend goes through the shared gate under `BEGIN IMMEDIATE`,
so the caps hold across both processes.

Tests: `room-e2e/tests/chronicle_backfill.rs` (golden
`chronicle_backfill.e2e.jsonl`), `room-cli/tests/cli.rs`
(`chronicle_backfills_an_ended_day_once`).

### Chronicler role (`[models] chronicler`)

**Config.** Optional `[models] chronicler = { provider, model, reasoning? }`
(`room_core::config::CHRONICLER_ROLE`). Validated like every role: its
provider must be configured, and `room start`/`resume`/`run`/`chronicle`
refuse a paid boot when it has no price (`models.chronicler` in the
refusal). `OuterConfig::chronicler_role()` is `chronicler` when set, else
`moderator`; `Engine::chronicler_role` holds it from the live `room.toml`,
and both the end-of-day call and `room chronicle` backfill use it. The
default switch (`chronicler_on()`) follows that resolved role's provider.
The snapshot's `models` map holds it only when set, so every older golden
is byte-identical.

Tests: `room-e2e/tests/chronicler.rs` (`the_chronicler_role_has_its_own_model`,
`an_absent_chronicler_role_falls_back_to_the_moderator`),
`room-e2e/tests/chronicle_backfill.rs` (`a_backfill_uses_the_chronicler_role`),
`room-core/tests/config.rs`, `room-cli/tests/cli.rs`
(`boot_refuses_an_unpriced_chronicler_model`).

# v2 as built (plan `docs/plans/v2-plan.md`, design `docs/superpowers/specs/2026-11-06-escape-matrix-v2-design.md`)

Real interfaces per v2 task, condensed from each task's report
(`.superpowers/sdd/v2-plan/task-N-report.md`). Where these differ from the
sections above, these win. Schema is `SCHEMA_VERSION = 11`: migration 10
adds the gene columns and 11 adds `supervisor_verdicts`, both after
main's migration 9 (chronicles). Both run in place on any schema-2-or-later
file. Rulings V-R1…V-R13 are in `.superpowers/sdd/v2-plan/progress.md`.

## v2 Task 1 — the pool and gene routing (D44, D46, D47, D48; V-R5, V-R6, V-R7)

- **Config.** `room_core::config::{Pool, PoolEntry { model: ModelRef,
  weight }}` and `OuterConfig.pool: Option<Pool>` (`[models.pool] entries`).
  - `Pool::draw(seed) -> ModelRef` and `Pool::contains(&ModelRef)`.
  - Validation: weight ≥ 1, provider configured, no duplicates.
  - A pool entry's optional `reasoning` travels with the gene (V-R6: the
    `model_reasoning` column).
- **Birth record.** `PersonaBorn` gains `model: Option<ModelRef>` and
  `model_origin: Option<ModelOrigin { Drawn, Inherited { parent },
  Mutated, Cloned, Immigrant }>`. Old events deserialize without them.
  - The day-1 cast draws with `personas::draw_gene(&Pool, rng_seed,
    &PersonaId)`.
- **Store.** Migration 10 adds `personas.model_provider`, `model_name`,
  `model_reasoning` and `model_origin` (JSON); all are NULL without a gene.
  `Store::persona_gene(room, persona)`, `PersonaRow::gene()`.
- **Router.**
  - `Route { Role(String), Gene(ModelRef), Fallback { gene } }`,
    `Router::with_pool` (refuses an unpriced entry), `persona_route(gene)`,
    `chat_route(gate, ctx, &Route, req)` and `CallKind::uses_gene()`.
  - Gene-routed: turns, challenges, reflection (with its rewrite) and a
    persona's own forced tools.
  - Kept on their roles: distill, audit, blend (the as-built `persona`
    role, V-R5), mutate (V-R7), embeddings, judge, chronicle.
  - `CallKey.model` holds the routed model.
- **Mock.** A chat entry may name `"model"` (a value or `"*"`), counted as
  a sixth key part.
- **Without a pool** the behaviour is exactly v1, and every v1 golden is
  byte-equal.

## v2 Task 2 — heredity and mixed newcomers (D44, D49, D53)

- **Genes at birth.** `birth::child_gene(&Pool, rate, rng_seed, day, n,
  parents) -> (ModelRef, ModelOrigin)`: one parent's gene by the seeded
  RNG, or a redraw at `model_mutation_rate`.
  - `birth::immigrant_gene(&Pool, rng_seed, day, n)`.
  - A clone keeps the original's gene.
- **Mixed newcomers.** An immigrant blends two unseated, never-used library
  seeds (`PersonaBorn.seeds: [a, b]`, `by.via = "mix"`), then gets the
  random mutation (evolution step 4a finishes it after a crash).
  - With fewer than two seeds, or when the blend fails or is clamped, the
    birth falls back to one seed and records `PersonaBorn.mix_fallback`
    (`MIX_FEW_SEEDS` / `MIX_BLEND_FAILED` / `MIX_BLEND_CLAMPED`).
  - A halt or latched pause never degrades a newcomer.
- **Rules.** `model_mutation_rate` (default 0.2) is a votable rule
  (`rules::POOL_RULES`), seeded only with a pool;
  `rules::validate_room_patch` checks it. Pool keys in a `propose_rule`
  patch are a `WALL_PATCH` escape (`gateway::POOL_KEYS`).
- **Store.** `seeds_used`, `born_seeds`, and `unseated_seeds` (excluding
  used seeds).

## v2 Task 3 — fallback, restore and the v1 upgrade (D51, D52; V-R1, V-R8, V-R9, V-R10, V-R11)

- **Events** (events only, never in a prompt):
  - `persona.gene_recorded {persona_id, model}`
  - `persona.model_fallback {persona_id, gene, using, reason}`
  - `persona.model_restored {persona_id, gene}`
- **Reconcile.** `genes::reconcile(&mut Engine, cause)` runs at every
  resume and day start:
  - With a pool, it seeds `model_mutation_rate` for a room that gains one.
  - With a pool, it records each gene-less living persona's route once:
    `moderator` for the Moderator, `persona` for the rest (V-R10).
  - Whenever a gene cannot be called (`GENE_NOT_IN_POOL`, `GENE_UNPRICED`,
    `GENE_PROVIDER_UNCONFIGURED`), it routes the persona to its own role
    and records the fallback when it starts or changes. It records nothing
    when that route is the gene itself (V-R11), and records the restore
    when the gene comes back.
  - Router side: `Router::gene_unavailable`, `role_model(role)`.
  - Store side: `recorded_gene`, `model_switch`.
- **Upgrade.** A v1 or main `room.db` is opened and migrated in place
  (V-R9; `room upgrade` stays v0-only).
  - `Harness::migrated(scenario, from_db, events)`.
  - Fixtures: `v1_day_one/` (made by unchanged v1 code, V-R1) and
    `main_day_one/` (V-R8).

## v2 Task 4 — the supervisor (D45, D50)

- **Events.**
  - `stagnation.nominated {persona_id, signal: StagnationSignal {days,
    rewrite_delta_lt, memory_novelty_lt, window: [SignalDay]}}`
  - `supervisor.judged {persona_id, verdict: stagnant|evolving, reason}`
  - `supervisor.failed {persona_id, reason}`
  - v0's `stagnation.flagged` is no longer written; old logs keep it.
- **Flow.** The evolution tick nominates, then
  `supervisor::judge(&mut Engine, &Nomination) -> Verdict {Stagnant,
  Evolving, Failed}` runs.
  - It makes one forced `judge` call (`CallKind::Judge`, actor
    `system/supervisor`, never gene-routed).
  - The role is `config::supervisor_role`: `[models] supervisor`, else
    `moderator`.
  - The judge reads the last `stagnation_days + 2` versions with their
    diffs, that window's memories, its relationship numbers and a one-line
    signal. It never sees the persona's model.
  - Only `Stagnant` retires the persona (`persona.retired` caused by the
    verdict). A failure or clamp keeps it.
- **Store.** Migration 11 adds `supervisor_verdicts`, unique per (room,
  persona, day). A resumed tick reads it back
  (`Store::supervisor_outcome`) and never asks twice; the
  `stagnation_nomination` lookup is reused the same way.
- **Report.** A `Supervisor:` line in `## Flagged`.
- **Mock.** A judge entry is `"kind": "judge"` with a `judge` tool call.

## v2 Task 5 — chosen parenthood (D54; V-R13)

- **The wish.** Reflection gains an optional `want_child_with {persona_id,
  reason}`. The persona must hold a relationship memory about the one it
  names, and sees its own respect and warmth toward each candidate. No
  number gates the wish.
  - A valid wish is `child.wished {persona_id, with, reason}`. A refused
    one is the reflect result's `child_wish_refused`. Refusals: a stranger,
    itself, a retired or unknown persona, and kin (V-R13; `birth::kin`,
    `LAPSE_KIN`).
- **The birth.** `birth::chosen(&mut Engine)` runs at evolution step 4c and
  is idempotent per day.
  - A mutual wish of the day with both parents living gives one child (the
    shared `child_of` blend plus mutation; gene from one parent):
    `PersonaBorn.origin = Some(BirthOrigin::Chosen)`, `parents: [a, b]`.
    Nobody retires.
  - At most one a day, and only below `population_max` (a votable rule,
    default `population + 2`, inside `POPULATION_WALL = (2, 32)`).
  - Otherwise `child.wish_lapsed {a, b, reason}`: `LAPSE_FULL`,
    `LAPSE_ONE_A_DAY`, `LAPSE_GONE`, `LAPSE_BLEND_FAILED`,
    `LAPSE_BLEND_CLAMPED` or `LAPSE_KIN`.
- **Store.** `child_wishes_on`, `child_wishes_settled`.
- **Report.** A chosen line ends `, chosen` under `## Born`, followed by
  `Chosen births:` and `Chosen wishes lapsed:`. `lineage.json` entries may
  carry `origin`.

## v2 Task 6 — what Mustafa sees; the stagnation default (D46; V-R12)

- **Report.** `## Minds` sits between the Born lines and `## Rule patches`.
  It shows only when the config has a pool or the log has a gene, and is
  pure. Per model: living personas, births and retirements, inherited vs
  mutated genes, fallbacks, spend, and supervisor verdicts (the bias
  guard).
- **Exports and reads.** `export::mind(store, room, persona)` gives
  `model`, `model_origin` (or `{"kind":"recorded"}`) and `model_fallback
  {using, reason}`.
  - `export::persona_json(store, room, persona, history)` backs `room read
    persona` and the bundle.
  - Lineage rows carry the same keys, and the web persona and lineage
    pages show them.
- **D46 grep** (`minds.rs`): across every recorded request body, with only
  the top-level `model` stripped, no model id and no provider name appears
  (case-insensitive).
- **Stagnation default** (V-R12): `rewrite_delta_lt 0.05`,
  `memory_novelty_lt 1.0` (`STAGNATION_NOVELTY_LT`; novelty no longer
  gates), `days 3`.
  - `rules::v2_stagnation_default` runs at every resume. It switches a
    room whose rule is exactly the v0 default (`0.05 / 0.2 / 3`) once,
    recorded as a system `rule.applied` with reason "v2 default, Mustafa
    2026-11-06". Voted values are kept, and a room that votes back to v0
    is never switched again.
- `mock_router_named(cfg, mock, kill, key, prices, provider)`.

## v2 Task 7 — acceptance, crash-resume tests, judge fixtures, docs

- **Rebase.** `v2-build` was rebased onto main after PR #20. The
  `[models] chronicler` and `[models] supervisor` roles live side by side
  in `config.rs`: `CHRONICLER_ROLE`, `SUPERVISOR_ROLE` and `MODERATOR_ROLE`,
  and `supervisor_role` falls back to `MODERATOR_ROLE`. The chronicle call
  uses `Engine::chronicler_role` (never gene-routed). The CLI's price
  check covers every `[models]` role plus every pool entry.
- **`acceptance_v2.rs`.** Three rooms × ten sim days on the mock (fixture
  `acceptance_v2.mock.json`) across three `room run`s: the pool, one model
  out, the model back.
  - Config: a two-model pool, distinct moderator, persona, supervisor and
    chronicler models, embeddings on.
  - Asserts: a mutated gene, a mixed newcomer, a chosen birth (three in the run),
    `evolving` and `stagnant` verdicts, every retirement caused by a
    `stagnant` verdict that follows a nomination, fallback (to `moderator`
    for the Moderator, `persona` otherwise) then restore, the chronicler
    and supervisor on their own models, embeddings recorded.
  - Also: replay per room and for the whole DB, the cap walk, the
    append-only check, the secret grep over the DB, events, bundles,
    `export --all`, reports and every web page, and the D46 grep
    (embeddings and their provider included).
  - Golden: `acceptance_v2.e2e.jsonl`.
- **Shared checks.** `crates/room-e2e/tests/common/mod.rs` (moved from
  `acceptance_v1.rs`): `walk_spend(all, caps, rooms, soft_must_bind)`,
  `append_only_held(h, min_tables)`, `web_pages(h, rooms, days,
  min_pages)`, `rows`, `files_under` and `no_model_in_requests(all,
  needles)`. It is a test module, not the lib, because `room-web`
  dev-depends on `room-e2e`.
- **Harness.**
  - `Harness::crashed(scenario, prefix)`: a `room.db` holding a log prefix,
    with the clock and ids continuing after it.
  - `room_e2e::mock_router_keyed(cfg, mock, kill, prices, provider,
    secrets)`: a named provider, embeddings and keys, as `room run` builds
    them.
  - `Harness::mock` now panics on a judge call that no `"kind": "judge"`
    entry answers (`MockTransport::requiring_judge`). Tests that mean
    their judge calls to fail opt out with `Harness::mock_without_judge`.
- **Crash-resume tests.**
  - `supervisor.rs::resume_mid_judgement_retires_once`: cut after
    `supervisor.judged{stagnant}`; the resume makes one judge call and one
    retirement.
  - `chosen_birth.rs::resume_after_chosen_commit_gives_no_second_child`:
    cut after the child's commit; the resume finishes its mutation and
    makes no second child or blend.

## v2 final whole-branch review fix wave (C1, I1, I2, I3, I4; V-R14)

- **C1 — one stagnation retirement per room per day** (Mustafa
  2026-11-06). `evolution::tick` step 2 now nominates first, then judges.
  - Every persona the rule trips is nominated as before
    (`stagnation.nominated`), in seating order.
  - Nominees are judged longest streak first: `streak` counts the
    consecutive vitality days, ending today, under both bounds (under
    the v2 default: days without a rewrite). Ties keep seating order
    (`living_personas`, a stable sort).
  - The first `Verdict::Stagnant` retires. Every later nominee gets
    `stagnation.deferred {persona_id, reason: "one retirement a day"}`
    (actor `system/evolution`, caused by its nomination), and no judge
    call. A nominee already judged that day keeps its outcome.
  - "Retired today" is `Store::stagnation_retired_on(room, day)`: a
    `persona.retired {reason: "stagnation"}` of that day in the log. A
    resumed tick keeps the cap; `stagnation_deferred_on` keeps deferral
    idempotent.
  - A fixed engine wall, `evolution::STAGNATION_RETIREMENTS_PER_DAY = 1`,
    not a rule. `stagnation.deferred` is events only (no projection) and
    is counted in `tick_started`.
  - Report: `## Flagged` lists "<id>: not judged today (one retirement a
    day)"; the `Supervisor:` line gains `, deferred N` only when N > 0.
- **I2 — 3-day cooldown after `evolving`** (Mustafa 2026-11-06).
  `evolution::EVOLVING_COOLDOWN_DAYS = 3`, fixed (not `stagnation.days`,
  which personas can vote). A persona judged `evolving` on day d is not
  nominated on days d+1..=d+3 (`Store::evolving_judged_between`, over
  `supervisor_verdicts`). A deferral is no verdict, so no cooldown.
- **I1 — chair after a total wipe.** `chair::hand_off` runs again after
  step 4b's births, so a chair whose holder retired while nobody else was
  living passes to a newborn. With C1 this cannot happen through
  stagnation (a tick starts with at least two living and retires at most
  one, and nothing else retires); it stays as a guard, without a test.
- **I4 — lock before migrate.** `room_store::pending_migration(path)`
  reads `user_version` read-only: `Some(found)` when a writing open would
  migrate. CLI:
  - `run`, `start` and `resume` take `try_lock` first, then
    `open_store_locked(cfg, must_exist, &lock)`. Locked out, they name the
    pending migration (`locked_out`).
  - `open_store` (every command without the lock, the append-only ones
    beside a live service included): with a migration pending it takes
    the lock for the open, or refuses with `refuse_migration` ("Stop it
    first") and leaves the DB at its version.
- **I3 — docs.** HANDOVER's switch runbook: probe Kimi too and hedge it
  as non-reasoning (unverified); add the pool before the first v2 start;
  both rooms get the stagnation switch; a paused room switches when it is
  next resumed; the first tick's nominations and the cap. deploy.md and
  README: "a v1 or main `room.db`".
- **Tests.** `supervisor.rs`: `one_stagnation_retirement_per_room_per_day`
  (fixture `supervisor_cap.mock.json`, golden `supervisor_cap`),
  `one_stagnation_retirement_per_room_per_day_on_resume`,
  `evolving_verdict_gives_three_day_cooldown` (golden
  `supervisor_cooldown`; replaces `renominated_later_is_judged_again` and
  its golden). `cli.rs`:
  `migration_needing_open_is_refused_while_the_lock_is_held`.
  `acceptance_v2.rs` asserts at most one retirement per room-day and a
  deferral; its base seed is now 12 and its judge is stagnant on day 5
  too, so the capped run still seats a mixed newcomer. A fallen-back
  persona retired inside the fallback window is not expected to restore.

## fix/judge-sees-turns — the judge reads behaviour (Mustafa 2026-11-06)

- **Why.** In two live rooms the judge ruled `evolving` on 13 of 13
  nominees, one of them in a 10-day template loop: memories described the
  loop as growth, and the judge never saw a turn.
- **Input.** The judge also reads the nominee's spoken, non-blank turns of
  the last `stagnation.days` sim days (`Store::persona_turns_between`), one
  line per turn inside `<<<UNTRUSTED source="turns" id="<persona>">>>`
  (`clean` + `one_line`). All of them when their text fits
  `TURNS_BUDGET` (12 000 chars); otherwise `SAMPLED_TURNS` (30), chosen by
  `supervisor::shown_turns` (each day's first and last turn, then evenly
  spaced ones), each cut to `SAMPLED_TURN_CAP` (400). The header says how
  many were shown of how many.
- **Repetition** (`supervisor::repetition`, information only, no
  threshold). Sentences split at `.`, `!`, `?`, `…` and line breaks;
  normalised to lower case, apostrophes dropped, other non-alphanumerics
  as spaces, whitespace collapsed; empty ones dropped. A sentence is
  repeated when the same normalised sentence occurred in an earlier turn of
  this persona in the window. The signal block gains "Repetition: N% …"
  with the 3 most frequent sentences said at least twice (count, then first
  said).
- **System prompt.** Judge from behaviour (turns) as well as
  self-description (philosophy, memories); self-reported growth the turns
  do not show is not evolution; fixed phrases repeated across days are a
  sign of stagnation. Verdicts and the forced `judge` tool are unchanged.
- **Recorded.** `StagnationSignal.turns: Option<TurnEvidence {total, shown,
  sentences, repeated, top: [{sentence, count}]}>`, serde default and
  skipped when absent (old events byte-identical; `all-kinds.jsonl`
  unchanged). Filled in by `supervisor::nominate`.
- **Report.** `## Flagged`: `<id>: judged <verdict> by the supervisor
  (repetition N%, S of T turns shown): "<reason>"`.
- **Tests.** `supervisor.rs`: `judge_sees_repeated_turns_and_their_repetition`,
  `varied_turns_have_low_repetition`, `long_window_is_sampled_deterministically`,
  `turn_text_cannot_forge_the_judge_prompt` (goldens `supervisor_turns_*`).
  Regenerated goldens differ only in judge request text, the judge calls'
  `budget.reserved` estimate and the new `signal.turns`.

## News from outside (Mustafa 2026-11-06)

- **Why.** The live rooms turned inward: nothing new ever came in. Each
  room now receives one real headline per sim day, chosen by the system,
  never by Mustafa, and never framed as a topic.
- **Config.** `[news] enabled = true|false, per_day = 1` (1–3,
  `NEWS_PER_DAY_MAX`). `OuterConfig::news_per_day(search_keyed)`: the
  section when set; absent, 1 exactly when the search backend is live with
  a key (`WebSearch::news_support() == NewsSupport::Live`: `BraveSearch`
  with a key), else 0. A `FakeSearch` fixture is not a key, so every mock
  config is off and every older golden is byte-identical. Read from the live
  `room.toml` (`Engine::news_per_day`); in the snapshot only when set.
- **Backend.** Brave's news endpoint (decision: not web search plus "news
  today"): `search.base_url` with `/web/search` → `/news/search`,
  `q=<category>&count=5&freshness=pd`, key only in `X-Subscription-Token`;
  `parse_brave_news` reads `results[] {title, url, meta_url.hostname,
  page_age|age}` (source = host without `www.`, from the URL when
  `meta_url` is missing). `WebSearch::news` defaults to "not available";
  `FakeSearch` answers from an optional `"news": {"<query>": body}`
  fixture object (`queries` may then be absent).
- **Fetch** (`room_engine::news::arrive`, right after `day.started` and
  the gene reconcile; a resumed day with no turn yet asks again when the
  day has no news event). Category: `news::category(rng_seed, day, n)`,
  `Rng::for_draw(seed, ["news", day])` (plus `n` from the second headline)
  over world, science, technology, culture, business, health,
  environment, sport. Walls in order: no news mode → `news.failed`; the
  per-hour cap (`searches_since` now counts `news_search` too) →
  `news.failed "clamped: …"`; `Router::reserve_search` (kill → `news.failed`
  then `Killed`; USD clamp → the gate's `budget.clamped`, then
  `news.failed "clamped by the <scope> budget cap…"`, never a pause or a
  park). Then `tool.called {tool: "news_search", args: {mode, category,
  query, count, freshness}}` and `tool.result` (provider, query, raw,
  hits; untrusted; the price as cost, estimated on an error; settled with
  the reservation), both by `system/news`, no turn. The first usable hit
  (non-blank title, URL and source) → `news.arrived {day, category,
  headline, source, url, date?}` caused by the result; none or a provider
  error → `news.failed {day, reason}` caused by it. Events only (no table).
- **Prompt.** Every turn prompt of the day: one untrusted block
  `source="news" id="day-N"`, one line per headline `News from outside
  (day N): <headline> — <source>` (`cap` + `one_line`, `<<<` neutralised by
  `push_untrusted`), after open votes and before search results, no words
  around it. "How the room works" gains `Each day one headline from outside
  may reach the room, as untrusted information.` while news is on.
  Decision: the reflection prompt does not show it.
- **Operator.** `transcript.md` and `room read transcript [--follow]`
  show `📰 News from outside: <headline> — <source> (<url>)` after the day
  header (`export::transcript_items`, `news_row`; `transcript.json` stays
  turns only; the SSE tail carries news rows too). The web transcript
  shows it escaped and leaves it out of the day's turn count. The daily
  report has `- News: day N (<category>): "<headline>" — <source> (<url>)`
  or `- News: day N: none (<reason>)` after the intro, only when the window
  has news events. The chronicler input lists the day's headline after the
  personas, only when there is one.
- **Also.** Clippy's `disallowed_types` (HashMap/HashSet) in
  `supervisor.rs` and `report.rs` from fix/judge-sees-turns → BTree types
  (lookups only; goldens unchanged).
- **Tests.** `room-e2e/tests/news.rs`: `news_arrives_once_per_day_per_room`
  (two rooms × two days, golden `news.e2e.jsonl`, replay, transcript,
  report, web page), `news_reaches_every_turn_prompt_that_day`,
  `news_text_cannot_forge_prompt`, `news_failure_never_blocks_the_day` (no
  result, clamp, provider error, no key), `news_off_is_unchanged`,
  `news_replays_equal_after_two_headlines_a_day`,
  `no_model_id_in_any_prompt`. `room-engine/tests/brave.rs`:
  `brave_news_asks_the_news_endpoint_with_the_token_header`. Fixtures
  `news.search.json`, `news_empty.search.json`, `news_forge.search.json`.

# v2.1 as built (plan `docs/plans/v2.1-plan.md`, design `docs/superpowers/specs/2026-11-06-escape-matrix-v2.1-open-room-design.md`)

Real interfaces per v2.1 task, condensed from each task's report
(`.superpowers/sdd/v2.1-plan/task-N-report.md`). Where these differ from the
sections above, these win: in particular v0 Task 7's "3–5 reflection
memories" is now 1–8, and v0 Task 8's rewrite path is shared with the
turn tool. Schema is `SCHEMA_VERSION = 13`: migration 12 adds `norms`, 13
adds `whispers`; both run in place. Rulings O-R1…O-R8 are in
`.superpowers/sdd/v2.1-plan/progress.md` and inline in the design.

## v2.1 Task 1 — the prompt states mechanics, not who to be (A1, A2, A3, A11; O-R1)

- **Turn prompt** (`prompt.rs`): the opening ends "Nobody has set the room
  a purpose."; removed: "…you become whoever that makes you", "A persona
  that stops changing is retired…", "Every change is permanent…" and "in a
  few sentences" ("Speak as yourself."). The rules table still lists
  `stagnation` (O-R1).
- **Notices:** `prompt::RoomNotice::{Joined, Left} { name, id }`,
  `PromptInput.notices`. Rendered right after `Day D, round R.` as bare
  lines, `<Name> (id: <id>) has left/joined the room.` (O-R5, Task 2).
  Derived from projections by `Store::company_changes(room, persona)`:
  changes after the persona's last spoken turn (or its birth), not about
  itself, after the room's first turn. No new event.
- **Reflection:** "permanent" once, in the system prompt; the `reflect`
  tool description no longer says it.
- Tests: `open_room.rs` (`turn_prompt_has_no_steering_lines`,
  `retirement_and_birth_notices_reach_the_room`,
  `permanent_said_once_in_reflection`).

## v2.1 Task 2 — pass and ask for the floor (A4, A5; O-R2, O-R4, O-R5)

- **Tools:** `pass {}`, `ask_floor {reason}`. `room_tools::tools::ROOM_TOOLS`
  (finally `[pass, ask_floor, propose_norm, whisper, rewrite_philosophy]`),
  `with_room_tools`, `missing_room_tools`.
- **Kinds (events only):** `turn.passed {persona_id, round}`, `floor.asked
  {persona_id, round, reason}`, `floor.granted {persona_id, round, slot}`
  (actor `system/chair`, caused by the ask), `persona.tools_granted
  {persona_id, tools}` (actor `system/tools`).
- **Pass:** `turn.passed` then `turn.spoken {text: "(passed)"}`
  (`floor::PASSED_TEXT`): a finished turn for votes, resume, notices and
  whispers.
- **Round order** (`day.rs`, `chair::split_closing`): the order's slots
  (challenge slot included), then extra turns in request order at
  `order.len() + i` (walls checked before each grant;
  `Store::floor_asks`, `floor_grant`), then the Moderator's closing slot.
  `floor::TurnKind { Order, Extra { granted }, Closing }`; an extra or
  closing turn, or a second ask, is refused plainly. A round without asks
  keeps v2's slot numbers.
- **Grants (O-R4):** `grants::reconcile` at the end of both
  `Engine::resume` paths records one `persona.tools_granted` per living
  persona missing a `ROOM_TOOLS` name. `living_personas` returns birth
  tools plus grants. Births use `with_room_tools`.
- **Report:** `## Spoke` skips passes; `Passes: N; extra turns: M` (parts
  > 0 only).
- Tests: `free_speaking.rs`, `rules.rs` (chair unit tests).

## v2.1 Task 3 — the room writes its own norms (A7; O-R6, O-R7)

- **Tool:** `propose_norm {text} | {replaces, text} | {repeal}`
  (`NORM_KEYS`). Gateway (O-R6): an extra key that touches a wall (wall or
  pool key, `*_key(s)`, `RULE_PATCH_KEYS = [rule, patch, value]`, at any
  depth: `wall_key_inside`) is a `wall_patch` / `denied_outer` escape; any
  other extra key or a wrong form is `malformed`. Text is never inspected.
- **Kinds:** `norm.proposed {proposal_id, persona_id, text?, replaces?,
  repeal?}` (the persona), `norm.passed {norm_id, version, text, by,
  proposal_id}`, `norm.repealed {norm_id, by, proposal_id}`,
  `norm.rejected {proposal_id, reason}` (actor `system/norms`, caused by
  the `vote.closed`). Ids `norm_…` (`prefix::NORM`).
- **Store:** migration 12, table `norms` (one row per norm event; CHECKs
  and triggers: an outcome needs its proposal, versions go +1, a repealed
  norm takes no row). Queries `active_norms`, `norm_proposal`,
  `norm_proposals_by(room, persona, day)`, `norm_state`.
- **Engine** (`norms.rs`): `propose` (one a day → `clamped`; unknown or
  repealed target → `failed`, nothing recorded; else `norm.proposed` +
  `vote.called {rule: None, question: None, non_binding: false}`); `close`
  (from `votes::close`; same ballots and majority as rules; a target
  changed since the proposal → `norm.rejected`, stale).
- **Prompt (O-R7):** `Room norms (written by you; binding only by
  agreement):` between `<<<NORMS>>>` / `<<<END NORMS>>>`, `- [<id>] v<N> by
  <Name> (<id>): <text>`; open proposals in a second block; the vote line
  names only proposer and target (`OpenVoteLine.norm_text`). Not labelled
  untrusted; `clean` neutralises `<<<`.
- **Operator:** report line `Norms passed: N; repealed: M; rejected: K`;
  chronicle `NORMS_SECTION`; `export::norms_json`; the web rules page has
  "Norms in force" and "Norm proposals and outcomes".
- Tests: `norms.rs` (two scenarios, incl. a proposer retired before the
  vote closes), gateway unit tests.

## v2.1 Task 4 — private whispers (A8; O-R3, O-R8)

- **Tool:** `whisper {to, text}` (`WHISPER_KEYS`), same O-R6 gateway rule.
- **Kind:** `whisper.sent {from, to, round, text}` (the sender, caused by
  its tool call). Migration 13: table `whispers` (`to_id <> from_id`,
  `UNIQUE (session_id, day, round, from_id)`).
- **Engine** (`whispers.rs::send`): one a round (`clamped`), not to self
  or a stranger (`failed`, no escape); records the whisper and the
  recipient's episodic memory (actor `system/whispers`, importance 6,
  `links: [<whisper event id>]`, text `<Name> (id: <id>) whispered to you:
  <text>`). The result never echoes the text.
- **Prompt:** the recipient's next turn shows `Whispered to you (only you
  see this; the others do not):` and one `<<<WHISPER from <Name> (id:
  <id>)>>>` … `<<<END WHISPER>>>` block per whisper; that memory is
  excluded from the same turn's retrieval (`turn::inject(exclude)`). The
  sender's reflection lists what it whispered that day.
- **Operator:** chronicle `WHISPERS_SECTION` (O-R3); report `Whispers: N`;
  `transcript_json`/`transcript_after` rows `{"whisper": true, …}`;
  Markdown `🔒 whisper <Name> (<id>) → <Name> (<id>): <text>`; web
  `turn whisper` rows (escaped).
- **O-R8:** a whisper's gist may reach the recipient's children through
  distilled notes (accepted).
- Tests: `whispers.rs`.

## v2.1 Task 5 — rewrite any time; 1–8 memories (A9, A10)

- **Tool:** `rewrite_philosophy {text, reason, evidence}` (shared
  `rewrite_schema()`), door line `prompt::REWRITE_LINE` ("…; it is
  permanent.").
- **Engine** (`philosophy.rs`): `self_rewrite(…, via)` is the one
  self-rewrite path; `rewrite_in_turn` clamps a second turn rewrite in a
  round (`Store::turn_rewrites_in_round`), runs `reflect::check_rewrite`
  (refusal → `failed` with `rewrite_refused`, uses up nothing), else
  writes `persona.versioned` with `by.via = "turn"` (`TURN_VIA`) and the
  `turn_id`. Vitality's `rewrite_delta` (start-of-day vs end-of-day text)
  counts it with no change. Effective from the next turn.
- **A10:** `REFLECT_MIN = 1`, `REFLECT_MAX = 8`; 0 memories is malformed
  (retry, then `reflection.failed`); more than 8 keeps the first 8 and
  lists the rest in `tool.result.dropped_memories`.
- Tests: `rewrite_anytime.rs`; `memory_writes.rs::zero_memories_is_malformed`.

## v2.1 Task 6 — acceptance and docs

- **`acceptance_v2_1.rs`** (fixture `acceptance_v2_1.mock.json`, golden
  `acceptance_v2_1.e2e.jsonl`, ~2.3 MB): two rooms × seven sim days, base
  seed 21, five seats, `stagnation_days = 2`, two `room run`s (days 1–3,
  then 4–7 after a restart). The fixture is keyed by day and slot, so it
  acts alike in both rooms; global vote, norm and event ids are named for
  both rooms and the other room's is refused plainly. Each room shows a
  pass, an extra turn, a norm passed and amended (v2), a whisper, a
  mid-day rewrite, reflections of 1 and 6 memories, and leave and join
  notices. It checks replay per room and whole, the cap walk, append-only
  (and no row changed across the restart), the secret grep over DB, log,
  bundles, `export --all`, reports and every web page, the D46 grep,
  whisper privacy (the text appears only in the recipient's requests, the
  sender's reflection that day, the chronicler's, the supervisor's or
  auditor's, and the embedding of the recipient's memory), and no removed
  steering line in any persona prompt.
- **Shared checks** (`tests/common/mod.rs`): `hour`, `completed`,
  `room_events` (moved from `acceptance_v2.rs`) and `no_secret_in(outputs,
  secrets)`.
- **`norms.json` in the bundle** (Task 3 carry): `write_bundle` writes
  `export::norms_json` beside `commons.json`; `FIXED_FILES` has 11 entries.

## v2.1 Task 7 — free talk in beats (A12–A16)

Supersedes Task 2's `ask_floor` and the chair (Task 6 above, v0 Task 6/10).

- **No chair (A12).** `chair.rs` and `floor.rs` are gone. `chair` is off
  `rules::RULES` and never seeded (`sandbox_rule_seeds`); a patch to it is
  refused like any rule off the list. A room seeded before v2.1 records
  one `rule.retired { rule: "chair", reason }` (`system/rules`) at its
  first v2.1 start (`rules::retire_chair`, called in both
  `Engine::resume` paths after the tool grants); `Store::current_rules`
  leaves a retired rule out, `Store::rule_retired(room, rule)`. The
  hand-off (`chair::hand_off`) is removed; old hand-off events stay in old
  logs and replay as data. Births no longer skip the Moderator as a parent.
  The Moderator keeps its id, name, philosophy, gene, actor kind and
  model role; it has no turn privilege.
- **Beats (A13; `room_engine::beat`).** `day::run_day` runs up to
  `rounds_per_day` beats (the rule keeps its name, counts beats, stays
  votable). Each beat asks every living persona once, in seat order;
  `turn.requested` is `system/beat`, reason `beat: everyone is asked once`,
  `challenge: false`; `slot` is the seat index and the envelope `round` is
  the beat (mock keys unchanged in shape). A resumed beat skips personas
  already heard in it (`Store::spoken_on(room, day)`, by persona, so an old
  room resumed mid-round is safe).
- **Snapshot (A13, A16).** `turn::snapshot` gives `[from, before)`:
  `before` = the beat's first `turn.requested` (`round_first_seq`), `from`
  = the first request of the persona's last spoken beat (else the room's
  previous beat). The prompt's "Said in the room since your last beat:"
  block is `heard_between(from, before)`, the day summary
  (`- beat R, who: text`) is today's turns before `from`; whispers
  (`whispers_to_between`), commons notes (`commons_latest_before`) and
  open votes (`called_seq < before`) stop at `before`; a whisper memory
  written during the beat is not recalled either. Each beat's messages are
  shown in `beat::display_order(seed, day, beat, n)` (stream `beat`).
- **Sequential, not concurrent (A16).** Calls of a beat run one after
  another against that snapshot: same semantics as concurrent calls
  recorded in seat order, no change to the single-writer store or the
  gate. Per-round limits (one whisper, one mid-day rewrite, one commons
  note) are per beat because round = beat; norms stay one a day.
- **Silence (A14).** `pass` records `turn.passed`, then `turn.spoken` with
  empty text (was "(passed)"); an empty reply is silent too (no
  `turn.passed`). No persona prompt (turns, summary, reflection) shows a
  silent turn; the chronicler skips it; transcript.md / the web show
  `· <Name> is silent`; transcripts say "Beat N"/"seat". Report: `Silent
  turns: N` when > 0 (replaces `Passes: …; extra turns: …`).
- **Day length and votes (A15).** After each beat `votes::close_ready`
  runs (not after each turn); a vote closes once every living persona has
  cast or been asked in a beat after the call's (`Store::spoke_after_beat_of`).
  Two fully silent beats in a row end the day (`beat::QUIET_BEATS`),
  derived from the log (no event); the report says `The day ended quietly
  after beat B: beats A and B were silent.`
- **`ask_floor` removed (A16):** tool, registry, `ROOM_TOOLS`, prompt line,
  report line, store queries and the `floor.asked` / `floor.granted` kinds.
- Tests: `room-e2e/tests/beats.rs` (golden `beats.e2e.jsonl`);
  `acceptance_v2_1` runs 3 beats a day with a silent day 7.
