# escape-matrix

**Room** — a moderated multi-agent ideation chamber, built in Rust.

Personas with their own persistent memories debate, search, propose and score
ideas, reflect, and evolve (mutate, clone, retire, elect moderators) inside a
sandbox they are allowed to break. A hard outer sandbox — keys, network,
spend caps, approval queue, kill switch — stays out of their reach.
Everything they do is recorded.

- Spec: [`docs/spec/room-spec.md`](docs/spec/room-spec.md) ([HTML](docs/spec/room-spec.html))
- Timeline: [`docs/spec/room-build-timeline.xlsx`](docs/spec/room-build-timeline.xlsx)
- v0 plan: [`docs/plans/v0-plan.md`](docs/plans/v0-plan.md)
- Status / next steps: [`docs/HANDOVER.md`](docs/HANDOVER.md)

Status: spec complete, no code yet. v0 = headless Rust backend + SQLite
event log + JSON exports + `room read` CLI.
