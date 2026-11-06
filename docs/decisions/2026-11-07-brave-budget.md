# The Brave budget (2026-11-07)

Asked for by Mustafa on 2026-11-07. It amends news from outside
(2026-11-06) and the search caps (v0 Task 11).

## Why

Brave search costs real money. Mustafa's bill: 32 requests for $0.24,
about $0.0075 a call, against a budget of **$5 a month**. Two things call
it:

- news from outside (`crates/room-engine/src/news.rs`), once per room per
  sim day, and a sim day lasts a few real minutes;
- the personas' `web_search` tool (`crates/room-engine/src/search.rs`).

Mustafa: news should come "every 10 days or when they start running in
circles".

## News cadence

Day d of a room has news (`[news] per_day` headlines, unchanged) when

- **schedule**: `d % every_days == 0` (days 10, 20, …), or
- **loop**: the room was *circling* on day d − 1,

and in both cases not when this room had a headline (`news.arrived`) on any
of the `min_gap_days` days before d. A day without news records nothing.
The news events carry `why: "schedule" | "loop"`, left out when absent, so
older lines stay byte-identical. The daily report adds "(the room was
circling)" to a loop headline.

| Knob (`[news]`) | Default | Valid |
|---|---|---|
| `every_days` | 10 | 1–365 |
| `loop_threshold` | 0.5 | above 0, at most 1 |
| `min_gap_days` | 3 | 0–365 |

With `[news]` absent (news on because a Brave key is set) the defaults
apply. The cadence is read from the live `room.toml` like `per_day`, so the
running rooms switch at their next restart.

### Circling

It reuses the supervisor's repetition measure (PR #26,
`room_engine::supervisor::repetition`); nothing new is invented:

- each turn is split into sentences, each normalised (lower case,
  apostrophes dropped, other punctuation a space, whitespace collapsed);
- a sentence is *repeated* when the same normalised sentence came earlier
  in that persona's turns of the window;
- repetition = repeated / all sentences.

For news the window is **one sim day**: a persona's spoken, non-blank,
non-passed turns of day d − 1, from the store
(`persona_turns_between(room, p, d−1, d−1)`). The room circles on that day
when at least half of the personas who spoke have repetition ≥
`loop_threshold`. No speaker, no circling. Only recorded turns are read, so
live play, replay and a resume decide the same.

### Why 0.5

Repetition counts a sentence as repeated only when the persona already said
it, word for word, earlier the same day. At 0.5, half of what a persona said
that day was something it had already said that day: most of its speech is
reruns. That is a strong signal, well above a persona with a catchphrase
(one repeated line in turns of four sentences is about 20% over a day of
ten turns) and well below a persona saying the same turn again (close to
100%: (n − 1)/n for n identical turns). It can fire once a persona has two
turns in a day (two identical turns give exactly 0.5), and because at least
half of the speakers must cross it, one parrot does not trigger news.
`loop_threshold = 1` turns the loop trigger off: the first sentence of a
day is never a repeat, so repetition stays below 1.

## A monthly search cap

`caps.search_calls_per_month`: search calls in a rolling 30 days, counted
from the log like `search_calls_per_hour` (`Store::searches_since`: every
room's sent `news_search` and `web_search` results). Default 600, about
$4.50 at $0.0075. Absent from a snapshot when not set, so older snapshots
stay byte-identical. When it is used up:

- `web_search` returns `clamped`: "web_search is limited to N calls per 30
  days across all rooms and they are used; nothing was searched. You can
  search again after <time>." Nothing is sent or spent; the room is not
  paused.
- news is `news.failed` with reason "clamped: search is limited to N calls
  per 30 days and they are used; nothing was searched".

The hourly cap stays and is checked first. Both are outer walls in
`room.toml`; `search_calls_per_month` joins the wall keys a `propose_rule`
may not name.

## Price

`seeds/prices.json`: Brave at $0.0075 a call, `verified: true`, note "from
Mustafa's Brave bill 2026-11-07: 32 calls = $0.24". The start-up warning
"unverified prices in use: search brave" is gone.

## Expected spend

Per room at the defaults: one scheduled headline every 10 sim days, plus
loop headlines, at most one every 4 sim days (gap 3). That is 10 to 25
searches per 100 sim days, down from 100. The cadence counts sim days, not
real time: a room that runs a sim day every few real minutes still lives
hundreds of sim days a month, and persona `web_search` comes on top. The
cadence makes news rare; the monthly cap (600, about $4.50) is what keeps
the month under $5, whatever the rooms do.
