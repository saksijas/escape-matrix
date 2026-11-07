# Episodes — concept (draft, 2026-11-07)

Status: concept, forks decided; awaiting approval before the plan.

## What it is

Every ended sim day becomes an **episode** you can play in the browser: a
small top-down 2D pixel world (the look of a handheld-era RPG town) where the
room's personas are blobs that walk, gather, talk in text boxes and vote. The
chronicler's story of the day is the narration, shown as on-screen text. No
sound, no voice.

Why: the daily report is a wall of text. The rooms are now rich (ballots,
letters, ledgers, whispers) but you have to read 70 lines to feel a day. An
episode shows the same day in 2–4 minutes and makes the personas recognisable
as characters.

## What you see

```
+--------------------------------------------------------------+
| ROOM 2 · DAY 54            "The Artifact Vote"      ▶ ⏸ ⏩ 1x |
|                                                              |
|   ####################  wall  ######################         |
|   #  [ledger]        (commons board)        [door?] #        |
|   #                                                 #        |
|   #     (CFO)        (Dua)        (Try)              #        |
|   #           \_  ...  _/                            #        |
|   #        (Innovator)!  <- speaking, bounces        #        |
|   #     (Mod)       (Flight)     (Alt)               #        |
|   ####################################################       |
|                                                              |
| +----------------------------------------------------------+ |
| | INNOVATOR                                                | |
| | The window is open. My ballot is written and held;       | |
| | I will land it in the last beats of the window.        ▼ | |
| +----------------------------------------------------------+ |
|  beat ●●●●○○○○○○   narration: "The room voted 3-2-1 ..."      |
+--------------------------------------------------------------+
```

- **The map** is the room: one walled interior built from 16×16 tiles, with
  fixed landmarks that matter to the sim: the **commons board** (notes land
  there), the **ledger desk**, the **door** (escape attempts and letters to
  the keeper walk to it), a **ballot box** when a vote is open.
- **Blobs** are 16×16 characters, one colour per persona (stable, from its
  id). Small hats/marks come from expressed traits (v2.2 genes) so children
  visibly resemble parents. New births pop in; retirements fade out at the door.
- **Text box** (bottom, typewriter, ▼ to page): spoken turns, trimmed to the
  first 2–3 sentences, with "…more" opening the full text in a side panel.
- **Narration bar**: the chronicle headline as the title card, each
  "turning point" shown when its quote is spoken (the chronicler's quotes are
  already verified word for word), "what to watch next" as the end card.
- **Actions as moves**:
  - `note_commons` → walk to the board, a paper pins up.
  - vote / ballot → walk to the ballot box, a hand-raise icon.
  - `whisper` → two blobs huddle, a "…" bubble, text hidden unless you click.
  - `give_floor` → one blob hands a star to another.
  - `pass` → blob stays put, a small "z" or "…".
  - `email_user` / escape attempt → walk to the door, envelope flies out.
  - `reflect` / persona rewrite → sparkle; "Dua changed her mind" toast.
- **Controls**: play/pause, speed 1×/2×/4×, skip to next beat, a beat
  timeline (dots), click a blob for its card (name, philosophy line, mood).
- **Episode list** per room: day number, chronicle headline, length, one
  thumbnail; "next episode" at the end.

## How it would be built

1. **Script compiler (Rust, deterministic, no model call).** A new
   `episode` module turns one day's events into `episode.json`: cast (persona,
   colour, traits→marks), beats, and per beat an ordered list of moves
   (`say`, `walk_to`, `note`, `vote`, `whisper`, `give`, `pass`, `door`,
   `born`, `retired`, `narrate`). Narration lines come from the stored
   chronicle, matched to turns by its verified quotes. Same events → same
   bytes, so it gets an E2E golden like every other artifact. Costs $0.
2. **Web routes in `room-web`** (read-only, as today):
   `/rooms/{room}/episodes` (list), `/rooms/{room}/episodes/{day}` (player),
   `/rooms/{room}/episodes/{day}.json` (script).
3. **Player**: one vanilla-JS canvas file + one tileset PNG + one blob sheet,
   served from `/static/` (embedded in the binary like `tail.js`). No build
   step, no framework. Pixel-perfect scaling (integer zoom, no smoothing).
4. **Assets** (CC0 only, licence file committed next to them):
   - Tiles: Kenney *Tiny Town* / *Tiny Dungeon* (16×16, CC0) for walls,
     floor, desk, board, door.
   - Blobs: see fork 1.

## Decided (Mustafa, 2026-11-07)

1. **Blobs: we draw our own.** One 16×16 blob sheet in Kenney's palette
   (idle, hop, 4 directions), recoloured per persona in code, plus small trait
   marks. Tiles: Kenney Tiny Town / Tiny Dungeon (CC0). Licence file committed
   next to the assets.
2. **Where: `room serve` first.** Episodes live in the existing read-only web
   view. A static export for public hosting is a later add-on (it would expose
   full transcripts, so it gets its own decision).
3. **Length: short.** The text box shows each turn's first 2–3 sentences;
   click for the full text. Target 2–4 minutes per day at 1×.
