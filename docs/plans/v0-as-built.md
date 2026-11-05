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
  - `caps: Caps { usd_per_day: f64, usd_per_session: f64, max_tokens_per_call: u32, max_tokens_per_session: u64, search_calls_per_hour: u32 }`
  - `providers: BTreeMap<String, ProviderConfig { kind: ProviderKind, base_url, api_key_env }>`
    (`ProviderKind::{OpenAiCompatible, Anthropic}`, TOML `openai_compatible` / `anthropic`)
  - `models: BTreeMap<role, ModelRef { provider, model }>`; `REQUIRED_ROLES = ["moderator", "persona"]`
  - `embeddings: EmbeddingsConfig { kind, base_url, api_key_env, model, dimensions: u32 }`
  - `search: SearchConfig { kind: SearchKind::{Brave, Serper}, base_url, api_key_env }`
  - `paths: PathsConfig { db, exports, kill_file }`
  - `ConfigError::{Parse(toml::de::Error), Invalid(String)}`.
  Every struct is `deny_unknown_fields`. Validation: caps positive and
  finite, session cap ≤ day cap, every `api_key_env` is an `UPPER_SNAKE`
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

**Tests (11):** `room-cli/tests/cli.rs` (3, runs the real binary);
`room-core/tests/config.rs` (8).

**Not run:** nothing skipped; no network calls in tests.
