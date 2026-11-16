# Clone room (CloneMind synthetic ground truth)

Started 2026-11-16. Six fictional singles (`seeds/clones/`) live in
`clones.db` (config `clones.toml`, not committed, like `room.toml`). Their
first-person philosophies were written from hidden traits on six
dimensions (kids, social energy, adventure, structure, emotional
openness, ambition): `latents.json` holds each clone's self, want and
importance, plus a hidden "true" compatibility per pair (CloneMind
addendum §4.2 fit + interaction terms the scorer does not model + noise).

**Never put anything from `latents.json` into a room prompt, a nudge or a
`say`.** The question is whether the room's warmth/respect finds the
hidden compatibility by itself.

- `analysis.sql`: the latest directed warmth/respect per pair per room
  (`sqlite3 -readonly clones.db < experiments/clone-room/analysis.sql`).
- Dealbreaker pairs (Nina, who wants no children, with everyone) have
  true romantic compatibility 0, but friendship warmth can still be high:
  compare romantic-eligible pairs first.
- Rotation (branch clone-mind-training, design `docs/superpowers/specs/2026-11-16-clone-mind-training-rotation-design.md`):
  5 days together, 5 days in pair rooms, until all 15 pairs have met.
