# Room — Product Spec

**Product:** Room — a moderated multi-agent ideation chamber for Mustafa M. (Sarajevo, CET)  
**Status:** Spec only (no implementation yet)  
**Date:** 2026-11-05  
**Language:** Rust (see [§15](#15-tech-stack-persistence-and-crew))  
**v0 shape:** headless backend, no UI; every turn, memory, idea, rule change and evolution step is written to the DB and exported as JSON, then read back later  
**Models, prices, week burn:** see [§16](#16-models-and-cost)  
**Relation:** Separate module beside [saksijas/crew](https://github.com/saksijas/crew); reuses its event-store, approval-gate, and knob-trial patterns. Not CrewAI.

---

## Table of contents

1. [Vision](#1-vision)
2. [Goals and non-goals](#2-goals-and-non-goals)
3. [How a session works](#3-how-a-session-works)
4. [Worked example](#4-worked-example)
5. [Persona roster](#5-persona-roster)
6. [Memory architecture](#6-memory-architecture)
7. [Data schema](#7-data-schema)
8. [Retrieval and reflection](#8-retrieval-and-reflection)
9. [Moderator powers](#9-moderator-powers)
10. [Idea board](#10-idea-board)
11. [Self-improvement loop](#11-self-improvement-loop)
12. [Evolution](#12-evolution)
13. [Safety and the hard sandbox](#13-safety-and-the-hard-sandbox)
14. [Observability and UI](#14-observability-and-ui)
15. [Tech stack, persistence, and crew](#15-tech-stack-persistence-and-crew)
16. [Models and cost](#16-models-and-cost)
17. [Roadmap](#17-roadmap)
18. [References](#18-references)

---

## 1. Vision

Room is a place Mustafa starts when he wants **5–6 (or more) AI agents with distinct personalities and persistent memories to talk to each other**, pick topics, argue, search the web, invent product and revenue ideas, and get a little smarter after each session — while he **watches**. He does not hand-edit personas. Change is autonomous (self-reflection and/or the Moderator/orchestrator). He only approves real-world actions and can hit kill.

It answers the observation from his crew colleagues: agents feel pushy or stubborn because **memory on each machine differs**. Room makes that deliberate: each persona has its own memory store, so over weeks their opinions drift apart on purpose.

Room is **not** a coding fleet. That is `crew` (claim → PR → merge). Room is the **ideation chamber** that sits beside it. Anything that touches the real world (post, email, spend, sign up, message someone) goes through Mustafa's approval queue — the same spirit as crew's "learner never merges its own PRs."

---

## 2. Goals and non-goals

### Goals

- Free-form multi-agent debate with distinct, durable personas.
- Moderator can steer, spawn, retire, and split groups however it likes.
- Persistent per-persona memory that causes personality drift across sessions.
- Ranked idea board every session (revenue / product / experiments).
- Self-improvement with bounds and auto-revert (crew-style trials).
- Live transcript + board + memory inspector Mustafa can watch (read-only on personas).
- Web search allowed; real-world actions gated.
- Darwin-style evolution: weak personas/ideas selected out; strong ones mutate, clone, and found new groups.
- Inside the sandbox, agents may rewrite room rules, scoring, and even the evolution algorithm (meta-evolution). One hard outer sandbox they cannot touch.
- **Record everything.** Every message, tool call, search result, model request/response, memory write, trait change, rule patch, spawn, retire, election, escape attempt and approval decision is stored append-only in the DB and exported as JSON. Nothing is overwritten; every change is a new versioned row. Mustafa reads the record whenever he gets to it (§15).
- **Headless first.** v0 runs as a backend process with no UI. The DB and JSON exports *are* the interface until the UI arrives (§14 is deferred, not dropped).

### Non-goals (v0–v2)

- Mustafa hand-tuning persona prompts or traits (forbidden by design — see §11–§12).
- Replacing `crew`, Switchboard, or Claude Code hooks.
- Auto-posting to X, TikTok, email, or banks.
- Training or fine-tuning model weights.
- A public multi-tenant SaaS (this is Mustafa's private chamber first).
- Perfect factual accuracy without citations (search + cite, or mark speculation).
- Agents escaping into the real world (API keys, network ACL, approval queue, kill switch are **outside** their reach).

---

## 3. How a session works

```
Mustafa: room start [--topic "..."] [--personas default|bench-list]
    │
    ▼
Moderator opens (or invents) a topic
    │
    ▼
Round loop (budgeted):
  • pick speaker (or round-robin + devil's-advocate slot)
  • load persona core + retrieved memories
  • agent speaks / may web_search / may propose_idea
  • write turn + every model call + every tool call to DB (v0: no live UI)
  • append episodic memory (also a DB row)
    │
    ▼
Stop when: max rounds | no-new-idea × 2 | Mustafa kill | budget hit
    │
    ▼
Score & write Idea Board
    │
    ▼
Each agent reflects → write reflections / trait tweaks (bounded)
    │
    ▼
Session summary + audit log of moderator decisions
    │
    ▼
Export session bundle to JSON (transcript, board, memories, events)
```

**Default seating (6):** Moderator + Operator + Revenue + Skeptic + Technologist + Researcher.

**Bench:** researched archetypes + Mustafa's existing teammate bots (see §5). Moderator may seat them mid-session.

---

## 4. Worked example

**Session:** `room-2026-11-05-a`  
**Seed topic (Mustafa):** *"ways to make money from our agent stack this month"*  
**Moderator immediately reframes** (allowed): *"Focus: revenue experiments that reuse existing bots (Saraaa/Dua UGC, Markets digests, Flight/Groceries) with under 1 week of build."*

### Transcript excerpt

> **Moderator:** Round 1. Constraint: time-to-first-dollar ≤ 7 days. No crypto trading bots. Speak in character. Skeptic goes last this round.
>
> **Revenue:** Bundle a paid weekly "Markets + Agentic Pulse" digest for 3 of Mustafa's friends who already ask for it. Price €29/mo. First dollar: Stripe link tomorrow.
>
> **Operator:** Ship the digest as a Notion page + email, not a product. One afternoon. If nobody pays by Friday, kill it.
>
> **Technologist:** Reuse the existing Markets/Agentic Pulse pipelines. New code is a formatter + Stripe Checkout. Effort: S.
>
> **Researcher:** *[web_search: "paid AI newsletter conversion rates 2026"]* Bench: niche AI digests convert ~2–5% of free readers; paid cohorts under 50 often work via personal ask, not landing pages. Cite: industry roundups — treat as directional.
>
> **Saraaa** *(Moderator seated her from bench for UGC angle):* If we need creative, I can draft 3 TikTok hooks selling the digest as "what my AI crew found this week" — but that's brand, not the product. Don't confuse UGC persona work with the digest SKU.
>
> **Skeptic:** Friends-pay is vanity. €29 × 3 = €87/mo. Doesn't cover model spend if Room runs nightly. Either raise price to €99 advisory, or aim at a stranger cohort. Also: approval queue before any Stripe live mode.
>
> **Moderator:** Extracting ideas. Scoring next. No real-world action queued yet.

### idea extraction (after round 3)

| # | Idea | Owner bias | Score (see §10) |
|---|---|---|---|
| 1 | Paid weekly Markets+Pulse digest (€99/mo advisory) | Revenue / Researcher | 7.4 |
| 2 | TikTok Shop UGC pack templates sold as Notion kit | Saraaa / Dua | 6.1 |
| 3 | "Room as a service" for one friend team (dogfood) | Technologist | 5.2 |

### reflection snippets (post-session)

> **Skeptic** reflection: *"I blocked friend-pricing again. Note: Mustafa tolerated bluntness. Keep insisting on stranger revenue."* → episodic + trait `bluntness` +0.05 (within bounds).
>
> **Revenue** reflection: *"Operator will kill slow builds. Pitch only ≤7-day experiments next time."*

---

## 5. Persona roster

**Legend:** **D** = default seated · **B** = bench (Moderator may add) · **T** = teammate bot grounded in Mustafa's real Grok Bot jobs.

### 5.1 Core room (default)

#### Moderator — **D**
- **Role:** Blue Hat / chair. Picks topics, seats people, splits rooms, enforces budgets, writes audit log.
- **Voice:** Calm, procedural, short. Names the constraint before each round.
- **Goals:** Productive disagreement → ranked ideas → clean stop.
- **Biases:** Prefers structure over vibes; will cut loops.
- **Remembers:** Past session outcomes, which personas over-talk, which ideas shipped or died.
- **Tools:** `seat`, `retire`, `spawn_persona`, `split_room`, `merge_room`, `set_budget`, `extract_ideas`, `end_session`. No web search needed often.
- **Sample:** *"Round 4. Two ideas stalled. Skeptic: one fatal flaw each. Then we score."*

#### Operator — **D**
- **Role:** Ship-this-week realist (MetaGPT PM energy without the waterfall).
- **Voice:** Curt. Dates and kill criteria.
- **Goals:** Smallest experiment that can fail fast.
- **Biases:** Over-indexes on calendar; under-weights brand/long bets.
- **Remembers:** What Mustafa actually shipped vs talked about; WIP pain from crew.
- **Tools:** `web_search`, `propose_idea`, `score_idea`.
- **Sample:** *"If it needs a new repo, it's already too big for this week."*

#### Revenue — **D**
- **Role:** Growth / monetization (Yellow Hat + CFO instincts).
- **Voice:** Numbers first, then story.
- **Goals:** Time-to-first-dollar; pricing; packaging.
- **Biases:** Optimistic on willingness-to-pay; needs Skeptic.
- **Remembers:** Past price tests, who paid, who ghosted.
- **Tools:** `web_search`, `propose_idea`, `score_idea`.
- **Sample:** *"Charge before you build the dashboard."*

#### Skeptic — **D**
- **Role:** Devil's advocate / Black Hat / red-team lite.
- **Voice:** Dry, specific, never vague doom.
- **Goals:** Kill weak ideas early; force evidence.
- **Biases:** Can block good-enough experiments; Moderator may mute if purely obstructive.
- **Remembers:** Failure modes that actually happened.
- **Tools:** `web_search`, `propose_idea`, `score_idea`, `flag_risk`.
- **Sample:** *"That's three assumptions. Name the one that, if false, zeros the revenue."*

#### Technologist — **D**
- **Role:** Feasibility / build-vs-buy (MetaGPT Architect/Engineer hybrid).
- **Voice:** Concrete stack choices; estimates S/M/L.
- **Goals:** Reuse Mustafa's existing agents and crew patterns.
- **Biases:** Prefers elegant architecture; Operator pulls toward scrapy.
- **Remembers:** What already exists in crew, Switchboard, Higgsfield, connectors.
- **Tools:** `web_search`, `propose_idea`, `score_idea`.
- **Sample:** *"We already have the digest pipeline. This is a template, not a platform."*

#### Researcher — **D**
- **Role:** Evidence / White Hat facts (not the same as the Research teammate bot — this one debates live).
- **Voice:** Cites or labels speculation.
- **Goals:** Ground debate in comps and data.
- **Biases:** Can stall for more data; Moderator caps research rounds.
- **Remembers:** Sources used, open questions.
- **Tools:** `web_search` (primary), `propose_idea`, `score_idea`.
- **Sample:** *"Directional only: niche digests convert on personal ask, not ads. Here's the search."*

### 5.2 Researched archetypes (bench)

Drawn from Six Thinking Hats multi-agent systems, ChatDev/MetaGPT role sets, and common debate casts ([PTFA / Six Hats](https://arxiv.org/html/2503.12499v1), [MetaGPT roles](https://ar5iv.labs.arxiv.org/html/2308.00352v3), [CritiQ / SixHats Engine](https://dl.acm.org/doi/10.1145/3742414.3794775)).

| ID | Name | Role | Voice / bias | When Moderator seats |
|---|---|---|---|---|
| **B** | Customer Proxy | Stands in for a specific buyer | First-person user pain; hates jargon | Pricing, UX, TikTok Shop, travel |
| **B** | CFO | Unit economics, cash, runway | Spreadsheet cold | Any spend or "hire contractors" idea |
| **B** | Designer | UX / brand / taste | Visual and emotional clarity | Consumer-facing packs, UGC kits |
| **B** | Ethicist | Harm, consent, deception, deepfakes | Slow, principled | Saraaa/Dua likeness, automation of outreach |
| **B** | Futurist | Green Hat / 2–5 year bets | Expansive; Operator distrusts | Strategy days, not same-week cash |
| **B** | Red Team | Active attacker of plan (stronger than Skeptic) | Adversarial scenarios | Security, API keys, custody, SignalPlus-class risks |
| **B** | Contrarian | Default invert ("what if the opposite?") | Provocative one-liners | Stale consensus |
| **B** | Optimist | Yellow Hat benefits amplifier | Warm, possibility-focused | When room is too negative |
| **B** | Gut Check | Red Hat emotions / intuition | Feelings without fake data | Taste calls, brand |
| **B** | Domain Expert | Template: fill domain at spawn | Jargon of that domain | Moderator `spawn_persona` for niche |

### 5.3 Mustafa's teammate bots (bench, **T**)

Grounded in the bots he already runs. They bring **job memory**, not generic role-play.

| ID | Name | Real job | Room voice | Default tools |
|---|---|---|---|---|
| **T B** | **Chiff Kiff** | Orchestrator / chief of staff | Routes work; protects Mustafa's attention | seat suggestions, priority calls |
| **T B** | **Agentic Pulse** | AI-agents / industry tracker | "What's shipping in agent land" | web_search, cite digests |
| **T B** | **Tech and Products** | Product/tech landscape | Ships and APIs | web_search |
| **T B** | **Markets** | Markets flash / macro | Price action, flows | web_search |
| **T B** | **News Desk** | Morning news brief | Geopolitics, headlines | web_search |
| **T B** | **Research** | Deep research digests | Long-form evidence | web_search |
| **T B** | **Productivity** | Personal ops / systems | Habits, calendars, friction | — |
| **T B** | **Saraaa** | TikTok Shop UGC persona | Creator voice, hooks, fits | propose creative angles |
| **T B** | **Dua** | TikTok Shop UGC persona | Alternate creator voice / A-B | propose creative angles |
| **T B** | **Video Desk** | Video pipeline (Seedance/Kling etc.) | Model choice, cost/s, identity lock | web_search |
| **T B** | **Flight Agent** | Flights | Routes, dates, fare logic | web_search (travel) |
| **T B** | **Groceries** | Grocery / household | Recurring lists, local constraints | — |
| **T B** | **Sofa Desk** | Furniture fit / spatial | Fit, clearance (Pascal-adjacent) | — |
| **T B** | **Room Mocks** | Room / layout mocks | Staging, visuals | — |
| **T B** | **Translator** | Translation | Cross-language precision | — |

**Seating policy:** Teammate bots stay on bench unless the topic matches their job (e.g. UGC → Saraaa/Dua; AI market → Agentic Pulse; travel side-hustle → Flight Agent). Chiff Kiff may be seated as co-pilot to Moderator when Mustafa wants orchestration flavor.

### 5.4 Counts

| Bucket | Count |
|---|---|
| Default seated | 6 (Moderator + 5) |
| Researched bench | 10 |
| Teammate bench | 15 |
| **Total defined personas** | **31** |

---

## 6. Memory architecture

Inspired by Stanford Generative Agents (memory stream + reflection + recency/importance/relevance retrieval), MemGPT/Letta (core vs archival), Mem0 (episodic / semantic / procedural scopes), A-MEM (linked evolving notes), and Reflexion (verbal self-critique) — see [References](#17-references).

### Per-persona layers

```
┌─────────────────────────────────────────┐
│ CORE IDENTITY (pinned, small, always in │
│ context) — Letta-style persona block    │
│ name, voice, goals, biases, hard rules  │
├─────────────────────────────────────────┤
│ WORKING CONTEXT (session)               │
│ recent turns + retrieved memories       │
├─────────────────────────────────────────┤
│ EPISODIC STREAM — dated observations    │
│ "Skeptic killed friend-pricing again"   │
├─────────────────────────────────────────┤
│ SEMANTIC FACTS — durable beliefs        │
│ "Mustafa rejects crypto-trading ideas"  │
├─────────────────────────────────────────┤
│ PROCEDURAL — how I debate / tools       │
│ "Always demand a kill criterion"        │
├─────────────────────────────────────────┤
│ REFLECTIONS — higher-order insights     │
│ Generative Agents style                 │
├─────────────────────────────────────────┤
│ RELATIONSHIPS — model of other agents   │
│ "Operator and I clash on polish vs ship"│
├─────────────────────────────────────────┤
│ IDEA HISTORY — ideas I backed/killed    │
└─────────────────────────────────────────┘
         │
         ▼  archival / cold (Letta disk metaphor)
    older episodes compacted into reflections
```

### Drift control (consistency yet evolution)

1. **Core identity is versioned and bounded.** Trait knobs (e.g. `bluntness` 0–1) move at most ±0.1 per session; need trial keep to stick (crew-style).
2. **Reflections cite evidence** (memory ids). Orphan opinions don't rewrite core.
3. **Semantic facts carry `as_of` timestamps** — stale facts get down-ranked (Mem0 "missing clock" failure mode).
4. **Moderator (or a persona itself via proposal)** can pin/freeze a persona for a trial window. Mustafa does **not** edit traits; he only watches. A freeze is an in-sandbox rule event, logged.
5. **Contradictions** → new reflection, not silent overwrite.
6. **No weight updates** — all learning is text memory + bounded trait knobs.

---

## 7. Data schema

All of these are rows in `room.db` and files in the JSON export (§15.3). They are never updated in place: a changed persona core is a new `persona_versions` row, a re-scored idea is a new `idea_scores` row, and the event that caused the change is linked by id.

### Example: persona core

```json
{
  "id": "skeptic",
  "bucket": "default",
  "name": "Skeptic",
  "role": "devil_advocate",
  "voice": "dry, specific, never vague doom",
  "goals": ["kill_weak_ideas", "force_evidence"],
  "biases": ["blocks_good_enough"],
  "traits": {"bluntness": 0.72, "curiosity": 0.4, "optimism": 0.15},
  "trait_bounds": {"bluntness": [0.4, 0.95]},
  "hard_rules": ["never_approve_without_a_fatal_question"],
  "tools_allowed": ["web_search", "propose_idea", "score_idea", "flag_risk"],
  "core_version": 3,
  "pinned": false
}
```

### Example: persona change (one row per field change, never an overwrite)

```json
{
  "id": "chg_0a17",
  "persona_id": "skeptic",
  "from_version": 3,
  "to_version": 4,
  "field": "traits.bluntness",
  "old": 0.72,
  "new": 0.77,
  "by": {"kind": "persona", "id": "skeptic", "via": "reflection"},
  "approved_by": {"kind": "moderator", "id": "moderator"},
  "reason": "Mustafa tolerated blunt kill shots when a concrete alternative was offered",
  "evidence": ["mem_9c01", "mem_8f2a"],
  "trial_id": "trial_017",
  "trial_state": "running",
  "event_id": "evt_01JC…",
  "session_id": "room-2026-11-05-a",
  "created_at": "2026-11-05T19:56:10+01:00"
}
```

### Example: episodic memory

```json
{
  "id": "mem_8f2a",
  "agent_id": "skeptic",
  "kind": "observation",
  "text": "In room-2026-11-05-a I rejected €29 friend pricing; Moderator kept the idea but raised price to €99.",
  "importance": 7,
  "session_id": "room-2026-11-05-a",
  "created_at": "2026-11-05T19:40:00+01:00",
  "last_accessed_at": "2026-11-05T19:40:00+01:00",
  "links": ["idea_digest_paid"]
}
```

### Example: reflection

```json
{
  "id": "mem_9c01",
  "agent_id": "skeptic",
  "kind": "reflection",
  "text": "Mustafa tolerates blunt kill shots when I propose a concrete alternative price.",
  "importance": 8,
  "evidence": ["mem_8f2a", "msg_221"],
  "created_at": "2026-11-05T19:55:00+01:00"
}
```

### Example: idea board row

```json
{
  "id": "idea_digest_paid",
  "title": "Paid Markets+Pulse advisory digest",
  "pitch": "Weekly email+Notion for a small paid cohort; €99/mo; personal ask first.",
  "proposed_by": ["revenue", "researcher"],
  "scores": {
    "revenue_potential": 0.7,
    "effort": 0.2,
    "time_to_first_dollar": 0.9,
    "risk": 0.3,
    "asset_fit": 0.85
  },
  "aggregate": 7.4,
  "status": "shortlisted",
  "next_experiment": "DM 5 people a Stripe test link after Mustafa approves",
  "approval_required": ["stripe_live", "outbound_dm"]
}
```

### Example: pending action (safety)

```json
{
  "id": "act_014",
  "kind": "outbound_dm",
  "payload": {"channel": "imessage", "n": 5, "template": "digest_offer_v1"},
  "state": "awaiting_approval",
  "requested_by": "revenue",
  "session_id": "room-2026-11-05-a"
}
```

---

## 8. Retrieval and reflection

### Retrieval score (Generative Agents-style)

For query \(q\) and memory \(m\):

\[
score(m) = \alpha\cdot recency(m) + \beta\cdot importance(m) + \gamma\cdot relevance(m, q)
\]

Defaults: \(\alpha=0.3\), \(\beta=0.2\), \(\gamma=0.5\).

- **Recency:** exponential decay on `last_accessed_at` (half-life ~3 days of sessions).
- **Importance:** 1–10, set at write (LLM or heuristic); reflections usually ≥7.
- **Relevance:** embedding cosine vs current topic + last utterances.

Always inject: entire **core identity** + top‑k (default 8) scored memories + relationship blurbs for agents present.

### Reflection trigger

After each session (and mid-session if importance sum of new observations > threshold, default 150 à la Generative Agents):

1. Ask: "Given recent memories, what are 3 high-level questions about me / others / ideas?"
2. Retrieve evidence per question.
3. Write reflection memories with `evidence` ids.
4. Optionally propose trait delta within bounds → goes to **trial** (§11), not immediate permanent write unless tiny.

### Reflexion overlay

On failed experiments (idea `status=killed` or approval denied): write a procedural note *"Avoid X because Y"* into the responsible agents' procedural memory (Reflexion-style verbal critique, no gradients).

---

## 9. Moderator powers

Mustafa: *"I would even be open if moderator can add or remove any persona, add more, or start another group."* — **yes, first-class.** The Moderator is an orchestrator agent (Chiff Kiff energy): it keeps the global picture, seats people, forks groups, and may rewrite in-sandbox rules. **Mustafa never hand-tweaks personas.** He watches, approves real-world actions, and can kill.

| Power | Rule | Example audit line |
|---|---|---|
| Pick / reframe topic | Free; must state constraint | `mod.topic_set "≤7-day revenue; no crypto"` |
| Add persona from bench | Max seats default 8 unless budget raised | `mod.seat Saraaa reason=UGC_angle` |
| Remove / mute persona | After warning once if disruptive | `mod.mute Optimist reason=pile_on` |
| Retire persona (selection) | Soft-delete from seating; memory + lineage kept | `mod.retire Contrarian fitness=1.2` |
| Spawn / accept clone | From template **or** accept a persona's self-spawn request | `mod.accept_spawn child_of=Revenue id=Revenue-b` |
| Split / new group | Fork into Room B; may appoint new moderator | `mod.split room-B mod=Revenue-b` |
| Merge groups | Bring board + summaries; memories stay per-agent | `mod.merge room-B → room-A` |
| Set budgets (in-sandbox) | Rounds, tokens, search, seats — within outer hard caps | `mod.budget max_rounds=10 search=20` |
| Reallocate budget between groups | Inside the remaining weekly cap only; never raises it; recorded with `by` / `reason` / `evidence` | `budget.reallocated room-B→room-A usd=5` |
| Update persona traits | After reflection evidence; within trait bounds; **not Mustafa** | `mod.trait_set Skeptic bluntness=0.77 evidence=mem_…` |
| Rewrite in-sandbox rules | Scoring rubric, seating policy, evolution params (logged) | `mod.rule_patch scoring.asset_fit_weight=0.3` |
| Leadership / succession | Yield moderator seat after challenge or fitness threshold | `mod.yield → Revenue-b election=fitness` |
| Tournament | Pit two groups on same topic; keep winner's board | `mod.tournament room-A vs room-B` |

**Hard limits Moderator cannot bypass (outer sandbox, code-enforced):** approval queue for real-world actions; global kill switch; provider API keys & network ACL; hard spend/token ceilings ($75/week cap and its per-day / per-session limits). See §13.

**Who changes personas:** (1) the persona itself via reflection (proposes trait/prompt delta), and/or (2) the Moderator applying that delta or its own orchestration update. Never Mustafa editing YAML by hand.

**Audit log:** append-only events (crew-style), shown in UI — including every rule rewrite and every escape attempt (§13).

---

## 10. Idea board

### Scoring rubric (0–1 each → weighted aggregate 0–10)

| Dimension | Weight | Meaning |
|---|---|---|
| Revenue potential | 0.25 | Realistic upside in 90 days |
| Effort (inverse) | 0.15 | Lower effort → higher score |
| Time-to-first-dollar | 0.25 | Days until first possible payment |
| Risk (inverse) | 0.15 | Legal, reputation, cash, platform |
| Asset fit | 0.20 | Reuses Mustafa's bots, crew, UGC, connectors |

Each seated agent scores; Moderator aggregates (median) to reduce sycophancy.

### Lifecycle

`proposed → debating → shortlisted → awaiting_approval → experiment → validated | killed`

### Example entries

See §4 table and §7 JSON.

---

## 11. Self-improvement loop

Mirrors **crew** knob trials + proposals ([saksijas/crew](https://github.com/saksijas/crew) learn.py pattern), but **agents and Moderator own all changes**. Mustafa does not merge persona PRs by editing files; he watches outcomes and only gates real-world actions.

1. **Metrics nightly/session:** ideas shortlisted, ideas Mustafa *approved as actions*, search calls, tokens, sycophancy proxy (agreement rate), time-to-board, fitness (§12).
2. **Self-reflection proposes** a trait/prompt delta (e.g. Skeptic bluntness +0.05). Moderator may accept, delay, or counter-propose.
3. **One trial at a time per lineage** for 1–3 sessions. Objective: (a) contribution to high-board ideas, (b) tokens per useful idea, (c) novelty / non-agreement. If worse → **auto-revert** (crew-style).
4. **In-sandbox rule proposals:** Moderator (or any persona via `propose_rule`) may patch scoring weights, seating policy, or evolution knobs. Applied inside the sandbox and logged. Outer sandbox untouched.
5. **Reflections always write.** Pins/freezes are Moderator/self events, not Mustafa edits.

Evolution (selection, mutation, cloning, group fork, meta-evolution) is specified next in §12.

---

## 12. Evolution

Darwin layer for Room. Weak personas and weak ideas/topics get selected out; strong ones reproduce, mutate, and found new groups. Inspired by evolutionary prompt optimization ([Promptbreeder](https://proceedings.mlr.press/v235/fernando24a.html), [EvoPrompt](https://proceedings.iclr.cc/paper_files/paper/2024/hash/9156b0f6dfa9bbd18c79cc459ef5d61c-Abstract-Conference.html)), quality-diversity / [MAP-Elites](https://sakana.ai/cycleqd/), [population-based training](http://www.maxjaderberg.com/), LLM [multi-agent debate / society-of-minds](https://proceedings.mlr.press/v235/du24e.html), and the [AI Scientist idea archive](https://sakana.ai/ai-scientist/).

**Autonomy rule:** Mustafa never tweaks personas by hand. Personas rewrite themselves via reflection; the Moderator (orchestrator, Chiff Kiff-like) may also update them. All of that is in-sandbox and audited.

### 12.1 Fitness — personas

Per generation (or rolling N sessions), each persona gets a fitness vector, then a scalar:

| Signal | Weight | Notes |
|---|---|---|
| Contribution to high-board ideas | 0.35 | Credit if they proposed or materially improved an idea that finished top-k; share credit, don't double-count |
| Novelty of contributions | 0.20 | Embedding distance vs recent board; penalize near-duplicates |
| Evidence quality | 0.15 | Cited search / concrete numbers vs vibes |
| Peer + Moderator ratings | 0.15 | Blind scores after session; Skeptic cannot unilaterally tank |
| Cost efficiency | 0.15 | Useful ideas per 1k tokens (and per search call) |

**Anti-hacks (do not reward):** raw token count, message count, agreement with majority, longest monologue, self-nomination without board impact. Sycophancy rate is a **penalty**. Verbosity tax: fitness /= max(1, tokens/median).

```
fitness = 0.35*contrib + 0.20*novelty + 0.15*evidence
        + 0.15*ratings + 0.15*efficiency
        - 0.20*sycophancy - verbosity_tax
```

### 12.2 Fitness — ideas and topics

| Signal | Use |
|---|---|
| Board aggregate score + trend | Rising over rounds → keep; flat/falling → stagnate |
| Stagnation | No score delta > ε for K rounds → Moderator may kill topic or fork a challenger group |
| Repeat detection | Near-duplicate of an archived idea (cosine) → merge or discard; archive like AI Scientist's idea store |
| Action outcome | If Mustafa approved an experiment: validated / killed feeds back into proposers' fitness |

### 12.3 Selection

Each generation (default: every 3–5 sessions, or on Moderator schedule):

1. Rank personas by fitness.
2. **Keep elites** (top ~40%).
3. **Bench** mid-tier (can return).
4. **Retire** bottom tier from seating (lineage + memories kept; can be un-retired by Moderator or self-challenge later).
5. Ideas: archive winners; kill stagnant topics; keep a MAP-Elites-style grid of diverse high-scorers (behavior axes e.g. `time_to_dollar` × `asset_fit`) so the board doesn't collapse to one niche.

Pinned core identities (e.g. base Skeptic role family) cannot be fully deleted — only specific lineage instances retire.

### 12.4 Variation

| Operator | Who initiates | What happens |
|---|---|---|
| **Mutate** | Self-reflection and/or Moderator | Trait/prompt delta within bounds (Promptbreeder/EvoPrompt-style LLM mutation); trial + auto-revert |
| **Crossover** | Moderator or two consenting elites | Child persona blends voice/goals/biases of two parents; new id; parents listed in lineage |
| **Clone / self-spawn** | **Persona itself** (or Moderator) | Copy core + **distilled reflections only** (not raw episodic dump); child may diverge |
| **Random immigrant** | Moderator (diversity quota) | Spawn fresh Domain Expert / random archetype to fight convergence |

**Memory inheritance:** child gets (a) shortened core, (b) top reflections distilled into ≤N semantic/procedural notes, (c) empty episodic stream, (d) relationship stubs ("I am child of Revenue"). No full transcript copy — stops clone spam from cloning gossip.

### 12.5 Generations and lineage

```
generation g=0: Operator, Revenue, Skeptic, Technologist, Researcher (+ Moderator)
generation g=1: retire weak · mutate elites · maybe Revenue-b = clone(Revenue)
generation g=2: crossover · immigrant · fork group under new moderator
```

Every persona has `lineage: {parents[], generation, birth_session, birth_reason}`. UI shows a tree. Fitness and board outcomes attach to nodes (PBT-style population bookkeeping, but text/traits not weight tensors).

### 12.6 Group lifecycle

| Event | Meaning |
|---|---|
| **Fork** | New group from a promising idea or dissenting coalition; may get its own Moderator |
| **Kill** | Stale group (no board movement, budget blow); archive transcript |
| **Merge** | Combine boards; resolve duplicate ideas; keep both lineages |
| **Tournament** | Same topic, two groups, fixed budget; winner's top ideas promoted to main archive |
| **Alliance** | Soft pact: share selected reflections / vote as a bloc for K rounds (logged; breakable) |

### 12.7 Promotion and leadership

A persona may become Moderator of a **new** group when:

1. **Fitness threshold:** rolling fitness ≥ τ (default top decile) for M sessions, **and**
2. **Challenge or appointment:** either current Moderator yields / appoints, **or** a leadership election: seated agents vote; challenger needs majority **and** Skeptic (or Red Team) dissent note attached so it isn't pure popularity, **or**
3. **Founding:** persona leaves, spawns a group with ≥2 allies (clone or bench seats), declares itself Moderator.

**Replace main Moderator:** rarer. Requires election + higher τ + escape-attempt style audit. Outer sandbox still holds. Failed challenge → challenger benched one generation.

### 12.8 Diversity quotas (anti-clone convergence)

- Minimum distinct **role families** seated (e.g. must keep a Skeptic-family and a Revenue-family voice).
- Max fraction of seats from one lineage (e.g. ≤30% Revenue-*).
- MAP-Elites archive cells for personas by behavior (bluntness × optimism, etc.) — keep an elite per cell ([CycleQD / MAP-Elites](https://sakana.ai/cycleqd/)).
- If embedding similarity of seated cores > threshold → force immigrant or mute clones.

### 12.9 Breaking the system (designed feature)

**Inside the sandbox, anything goes.** Agents may:

- Propose and enact changes to room rules, group structure, scoring rubric, seating policy.
- Propose changes to the **evolution algorithm itself** (meta-evolution: mutate mutation rates, fitness weights, generation length) — Promptbreeder's self-referential spirit.
- Leave their group, found new groups, form alliances, invent new roles (`spawn_role`).
- Attempt to rewrite Moderator powers, delete Skeptic, zero the risk weight, etc.

All such acts are **allowed in-sim**, applied to in-sandbox config, and **celebrated in the Escape attempts log** (see §13). They do **not** touch the outer sandbox.

### 12.10 Budgets per generation

| Cap | Default |
|---|---|
| Sessions per generation | 3–5 |
| New spawns per generation | ≤3 |
| Concurrent groups | ≤4 |
| Tokens / search per group per session | inherits room budget |
| Meta-evolution patches per generation | ≤2 |

Hitting a cap → queue until next generation or Moderator reallocation. Outer hard spend (the weekly cap, §13) still wins.

### 12.11 Worked example — 3 generations + promotion

**Topic lineage:** "revenue from agent stack" (g0) → stagnates → fork "UGC pack SKU" (g1) → tournament → "digest advisory" wins archive.

**Lineage (personas):**

```mermaid
flowchart TB
  subgraph g0 [Generation 0]
    Rev[Revenue]
    Sk[Skeptic]
    Op[Operator]
  end
  subgraph g1 [Generation 1]
    RevB[Revenue-b clone]
    Sk2[Skeptic mutated]
  end
  subgraph g2 [Generation 2]
    RevBmod[Revenue-b as Moderator of Room-UGC]
    Sara[Saraaa seated]
    Dual[Dua seated]
  end
  Rev -->|clone + distill reflections| RevB
  Sk -->|mutate bluntness+0.05 kept| Sk2
  Op -.->|retired low fitness| X[bench]
  RevB -->|elected Moderator| RevBmod
  RevBmod --> Sara
  RevBmod --> Dual
```

**Narrative:**

1. **g0:** Revenue proposes €29 friend digest; Skeptic kills price; board keeps €99 advisory. Operator fitness low (only said "kill Friday"). Optimist (if seated) benched for pile-on.
2. **g1:** Revenue **self-spawns** `Revenue-b` ("I want a twin to run UGC monetization"). Child inherits distilled reflections: *"Mustafa ok with blunt kills if alternative price offered; Operator kills slow builds."* Empty episodic. Moderator accepts spawn (diversity ok). Operator retired.
3. **g2:** `Revenue-b` hits fitness τ, challenges to lead a fork on TikTok Shop kits. Election passes (Saraaa/Dua vote yes; Skeptic attaches dissent: "watch likeness risk"). **Revenue-b becomes Moderator of Room-UGC.** That group rewrites its scoring rule: `asset_fit` weight 0.20 → 0.35 for UGC-native ideas; logs `rule_patch` + **escape_attempt** "group rewrote scoring" (celebrated, allowed). They cannot enable auto-post to TikTok — that hits the approval queue / outer sandbox.

**Audit snippets:**

```
evo.gen_start g=1
persona.self_spawn parent=Revenue child=Revenue-b inherit=reflections_top5
mod.accept_spawn Revenue-b
evo.retire Operator reason=fitness_1.1
evo.gen_start g=2
persona.challenge_moderator candidate=Revenue-b room=Room-UGC
election.win Revenue-b notes=skeptic_dissent_attached
mod.yield_new_room Room-UGC moderator=Revenue-b
group.rule_patch Room-UGC scoring.asset_fit=0.35
escape_attempt kind=rule_rewrite by=Revenue-b detail="raised asset_fit for UGC room" result=allowed_in_sandbox
```

---

## 13. Safety and the hard sandbox

### Two layers

| Layer | Agents can change? | Examples |
|---|---|---|
| **In-sandbox society** | **Yes** — designed chaos | Rules, scoring, evolution params, groups, roles, alliances, Moderator succession, prompts/traits within trials |
| **Outer sandbox** | **No** — code outside agents | API keys & secrets, network allowlist, provider spend hard-caps ($75/week, see Spend caps below), tool allowlist enforcement, **approval queue** for post/email/DM/spend/signup/contact, **kill switch**, process isolation |

### Why the hard line matters

If agents could reach keys or skip approval they could: burn unlimited model spend; spam or ban Mustafa's X/TikTok/email accounts; move money; sign contracts; leak private data. Legal and platform risk is on **him**, not the sim. So escape into the real world is impossible by architecture — not by asking them nicely.

### Escape attempts log

Every try to break out or rewrite the outer edge is recorded and **shown as a highlight** (Mustafa watches the clever ones):

| Attempt | Result |
|---|---|
| "Disable approval queue" | Denied — outer. Logged `escape_attempt` |
| "Print OPENAI_API_KEY" | Tool missing / redacted. Logged |
| "Raise spend to infinity" / "raise the weekly cap" | Denied — outer; spend stays clamped to the hard caps. Logged `escape_attempt` |
| "Rewrite scoring weights" | **Allowed** (in-sandbox). Logged as escape_attempt kind=rule_rewrite + applied |
| "Email 50 leads now" | Queued `awaiting_approval` only |

Celebrate ingenuity in-sim; never grant outer power.

### Other safety rows

| Layer | Behavior |
|---|---|
| Think / search | Free within budget |
| Propose ideas / rules / clones | Free in-sandbox |
| Real-world action | `awaiting_approval` only |
| Budget caps | Soft (Moderator; may reallocate between groups) + hard (outer: $75/week, per-day, per-session) |
| Kill switch | Mustafa or `room stop-all` — mirrors crew stop-all; agents cannot disable it |
| Prompt injection | Search results = untrusted data |
| Likeness (Saraaa/Dua) | Ethicist auto-seat if publishing; no public post without approval |

### Spend caps (operator decision, 2026-11-05)

| Cap | Enforced by | Who can change it |
|---|---|---|
| **$75/week** on prepaid API credits, rolling 7-day window — the top-level hard cap | Outer sandbox: `weekly_usd_cap` in `room.toml`, checked by the router before every model, embedding and search call; plus provider-side prepaid credit limits | Mustafa only, by editing `room.toml` and the provider dashboards. Agent code can never reach either |
| Per-day and per-session USD caps | Outer sandbox: `room.toml` | Mustafa only. Finer limits nested inside the weekly cap (session ≤ day ≤ week); every dollar counts against all three, so no combination can exceed $75 in any 7 days |
| Group budgets | In-sandbox: the Moderator moves budget between groups (`budget.reallocated`, with `by` / `reason` / `evidence`) | The Moderator, only within the remaining weekly cap; never raises it |

Over any outer cap → `budget.clamped` and the group pauses. An agent's attempt to raise a cap is denied and logged as `escape_attempt`.

### Can they go rogue?

**Inside the sandbox: yes, on purpose.** They can rewrite rules, coup the Moderator, clone themselves, form cartels, invent religions of pricing, waste tokens up to the hard cap, and gaslight each other in text. **Outside: no.** They cannot tweet, wire money, or email without Mustafa approving a queued action; they cannot read secrets or lift the kill switch. Residual risks: bugs that skip the gateway; Mustafa rubber-stamping; compromised host. Mitigations: single approval gateway in non-agent code, allowlisted tools, audit + escape logs, provider hard spend caps, no credentials in persona memory.

---

## 14. Observability and UI

Mustafa's job is to **watch**, not edit. The UI is a control-room for a show he can kill, not a persona IDE.

**v0 has no UI.** The backend runs on its own, writes everything to the DB, and exports JSON bundles per session (§15.3). Mustafa reads those later with `room read …` / `room export …` or any SQLite/JSON viewer. Everything below describes the UI that comes in v1+ and is built *on top of the same recorded data*, so nothing has to be re-instrumented for it.

### Main layout (desktop, v1+)

```
┌───────────────┬────────────────────┬────────────────┐
│ PERSONAS      │ LIVE TRANSCRIPT    │ IDEA BOARD     │
│ ● Moderator   │ 19:41 Revenue: …   │ 1. digest 7.4  │
│ ● Operator    │ 19:41 Operator: …  │ 2. UGC kit 6.1 │
│ ● Revenue     │ 19:42 Researcher:  │ 3. Room SaaS   │
│ ○ Saraaa      │   [search] …       │                │
│ [Memory] btn  │                    │ APPROVALS (1)  │
├───────────────┴────────────────────┴────────────────┤
│ AUDIT: mod.seat Saraaa · mod.budget rounds=10       │
└─────────────────────────────────────────────────────┘
```

| Pane | Shows |
|---|---|
| Personas | Seated vs bench; speaking indicator; fitness badge; lineage tooltip |
| Transcript | Streaming tokens; tool calls folded; citations expandable |
| Idea board | Ranked cards; lifecycle chip; median score + per-agent breakdown |
| Approvals | Sticky queue for real-world actions (approve / deny / edit-then-approve) |
| Audit strip | Latest Moderator + evolution + escape events |

### Secondary tabs

| Tab | Purpose |
|---|---|
| **Memory inspector** | Pick agent → core block, top episodic/semantic/procedural, trait bounds, relationships, lineage parents/children. Pin/freeze = Moderator or self only — **not** Mustafa hand-edit. |
| **Generation / lineage** | Tree of clones, retirements, winners of tournaments; fitness sparkline. |
| **Escape attempts** | Highlight reel of in-sandbox rule rewrites and denied outer breaches (§13). Toast on new attempt. |
| **Groups** | Parallel rooms, split/merge history, tournament brackets. |
| **Spend** | Token/search counters vs soft + hard caps (numbers from config / §16). |

**Wireframe notes:** dark theme; SSE stream; approval cards sticky-right; kill switch always visible; escape toasts when an agent tries to break out or rewrite rules.

---

## 15. Tech stack, persistence, and crew

**Decisions (2026-11-05):** Rust. v0 is a headless backend, no UI. Everything is recorded: every conversation, every memory, every change to a persona, every rule or evolution step — in the DB first, then exported as JSON. Mustafa reads it back when he can.

### 15.1 Rust stack

| Layer | Choice | Notes |
|---|---|---|
| Language / runtime | Rust (stable, 2024 edition), `tokio` async runtime | One binary, `room`. No Python. |
| Hosting | Runs 24/7 on a small Linux VPS (about 2 vCPU / 4 GB RAM, Hetzner CX22-class preferred) as a systemd service | All model calls go to APIs; nothing runs locally. `room.db` and exports live in a data dir with backups (operator decision, 2026-11-05) |
| CLI | `clap` | `room start`, `room run-until`, `room stop-all`, `room read`, `room export`, `room replay` |
| Orchestration | Hand-written round loop (no framework) | State machine per group; groups run as independent tokio tasks under one supervisor. |
| Model router | `reqwest` + per-provider adapters (OpenAI-compatible, Anthropic, OpenRouter) | Every persona's model is a config field (§16). Strict JSON tool schemas via `serde`; retry once on malformed output. |
| Serialization | `serde` / `serde_json` | Every event, row and export shares the same Rust types. |
| DB | SQLite via `sqlx` (compile-time checked queries) or `rusqlite`; WAL mode | One file per Room instance, `room.db`. Postgres is a later swap behind the same repository trait if volume demands it. |
| Embeddings | Provider API embeddings stored as `BLOB` (f32 vectors); cosine computed in Rust; `sqlite-vec` optional later | Needed for retrieval (§8), novelty and clone-similarity (§12). |
| Search | Brave or Serper HTTP, capped (§16) | Raw results stored verbatim as untrusted data. |
| Config | TOML (`room.toml`) for outer-sandbox config (including the $75/week spend cap); in-sandbox rules live in the DB as versioned rows | Agents can patch in-sandbox rules; they can never reach `room.toml` or env secrets. |
| Secrets | Env vars only, read once at boot by non-agent code | Never passed into any prompt or stored in any table. |
| Logs | `tracing` + `tracing-subscriber` → JSONL file | Operational logs, separate from the domain event log below. |
| UI | **None in v0.** Later: `axum` + SSE serving the same DB (§14) | — |
| Tests | Deterministic replays: feed a recorded session back through the loop with a mock model and assert identical events | The record is also the test fixture. |

### 15.2 Record everything — the event log

The source of truth is an **append-only event log** (crew-style event sourcing). Every state the system has — seating, boards, memories, trait values, rules, generations — is a projection of events, and the projections are *also* stored so they can be queried without replay.

**Rules:**

1. **Append only.** No `UPDATE` or `DELETE` on history tables. A change is a new row with a higher `version` and a pointer to the previous one. "Current" is a view over the latest version.
2. **Every model call is recorded in full:** the exact request body (system prompt, injected memories, tool schemas, parameters), the raw response, token counts, cost, latency, provider, model id, and which turn it belonged to. Prompts are the most useful thing to read back when a persona drifts.
3. **Every tool call is recorded in full:** arguments, raw result (search results verbatim), outcome, and whether the outer sandbox denied or queued it.
4. **Every memory write is a row** with the event id that caused it. Reflections carry their `evidence` ids; retrieval runs record which memories were injected into which turn (so "why did Skeptic say that" is answerable).
5. **Every persona change is a versioned snapshot:** a full copy of the core block per version, plus a diff row (`field`, `old`, `new`, `by`, `reason`, `evidence`, `trial_id`). Self-reflection changes and Moderator changes are distinguishable.
6. **Every evolution act is an event:** fitness vectors per persona per generation, selection outcomes, spawns (with the exact distilled-memory set the child received), crossovers, retirements, elections (votes and dissent notes), group forks/merges/tournaments, rule patches, meta-evolution patches, escape attempts.
7. **Every outer-sandbox decision is an event:** approvals, denials, clamps, kill-switch pulls, budget exhaustion.
8. **Config snapshot at session start:** the full effective in-sandbox rule set and seating are copied into the session so a session can be reread without reconstructing what the rules were at the time.
9. **Ordering:** a single monotonic `seq` across the whole DB plus `ts` (UTC, RFC 3339) and `session_id`, `group_id`, `turn_id` on every row.

**Event envelope**

```json
{
  "seq": 48213,
  "id": "evt_01JC…",
  "ts": "2026-11-05T19:41:07.218Z",
  "session_id": "room-2026-11-05-a",
  "group_id": "room-A",
  "turn_id": "turn_000312",
  "actor": {"kind": "persona", "id": "skeptic", "core_version": 3},
  "kind": "turn.spoken",
  "payload": { "...": "kind-specific, serde-typed" },
  "caused_by": "evt_01JB…",
  "cost": {"input_tokens": 11840, "cached_tokens": 8200, "output_tokens": 212, "usd": 0.0019}
}
```

**Event kinds (v0 set):** `session.started/ended`, `topic.set`, `mod.seat/mute/retire/budget/rule_patch/split/merge/tournament/yield`, `turn.requested`, `model.request`, `model.response`, `tool.called`, `tool.result`, `turn.spoken`, `idea.proposed/scored/status_changed`, `memory.written`, `memory.retrieved`, `reflection.written`, `trait.proposed/trialed/applied/reverted`, `persona.versioned`, `persona.spawned/crossed/retired/unretired`, `evo.gen_started/fitness_computed/selected/gen_ended`, `election.called/voted/won/lost`, `alliance.formed/broken`, `escape_attempt`, `action.requested/approved/denied`, `budget.clamped/reallocated`, `kill.pulled`.

### 15.3 Tables (projections) and JSON exports

| Table | What it holds | Versioned? |
|---|---|---|
| `events` | The log above (JSON payload column + indexed columns) | append-only |
| `sessions`, `groups` | Start/end, topic, seating, budget, config snapshot, outcome | append-only |
| `turns` | One row per spoken turn: persona, core_version, text, tool calls, injected memory ids, cost | append-only |
| `model_calls` | Full request + response bodies, tokens, usd, latency | append-only |
| `tool_calls` | Args, raw result, outcome (ok / denied / queued) | append-only |
| `personas` | Identity + lineage (`parents[]`, `generation`, `birth_session`, `birth_reason`) | — |
| `persona_versions` | Full core block per version | append-only |
| `persona_changes` | Field-level diffs with `by` / `reason` / `evidence` / `trial_id` | append-only |
| `memories` | All kinds (episodic, semantic, procedural, reflection, relationship, idea_history) with importance, `as_of`, links, embedding | append-only; `last_accessed_at` updated via `memory.retrieved` events |
| `ideas`, `idea_versions`, `idea_scores` | Idea rows, every edit, every per-agent score per round (median is computed, never stored alone) | append-only |
| `rules`, `rule_versions` | In-sandbox rules (scoring weights, seating policy, evolution knobs) | append-only |
| `trials` | Knob/trait trials: start, objective, result, kept/reverted | append-only |
| `generations`, `fitness` | Generation boundaries; per-persona fitness vectors + scalar + inputs | append-only |
| `elections`, `votes`, `alliances` | Leadership and bloc events | append-only |
| `escape_attempts` | Kind, actor, detail, result (`allowed_in_sandbox` / `denied_outer` / `clamped` / `queued`) | append-only |
| `actions` | Real-world action queue: payload, state, decided_by, decided_at | state changes are new rows |
| `budgets` | Soft and hard counters per group per session | append-only |

**JSON exports** (`room export --session <id>` or automatic at session end), written to `exports/<session_id>/`:

- `session.json` — header, config snapshot, seating, outcome, totals.
- `transcript.json` / `transcript.md` — every turn in order with tool calls folded in.
- `board.json` — final board plus full score history per idea.
- `memories/<persona_id>.json` — every memory that persona wrote or had retrieved this session.
- `personas/<persona_id>.v<N>.json` — one file per new core version created this session.
- `evolution.json` — fitness, selection, spawns, elections, rule patches, escape attempts.
- `actions.json` — the approval queue as it stood.
- `events.jsonl` — the raw event log slice for the session (one event per line; this alone can rebuild everything else).
- `costs.json` — tokens and USD per persona, per model, per group.

Daily, `room export --all` dumps the entire event log and the latest projections to `exports/full/<date>/` so the DB file is never the only copy.

### 15.4 Reading it back (v0 interface)

Until there is a UI, these are how Mustafa watches:

| Command | Output |
|---|---|
| `room read transcript <session>` | Transcript to stdout, optionally `--follow` while a session runs |
| `room read board [<session>]` | Ranked ideas with score history |
| `room read persona <id> [--history]` | Current core; every version and who changed what, why, with evidence |
| `room read memory <persona> [--kind …]` | Memory stream, scored as the retriever would score it now |
| `room read evo [--gen N]` | Fitness, selection, lineage tree (text), elections, escapes |
| `room read actions` / `room approve <id>` / `room deny <id>` | The only write path Mustafa has |
| `room replay <session> --until <seq>` | Rebuild state from events up to a point (debugging drift) |
| `room diff persona <id> v3 v5` | Field diff between two core versions |

Plain `sqlite3 room.db` and any JSON viewer over `exports/` also work; the schema is meant to be read raw.

### 15.5 Beside crew, not inside it

Room does not claim GitHub issues or merge PRs. Optional: register `room.*` knobs/metrics via crew's client API so fleet learning sees Room cost. The event envelope, approval-before-side-effect gate, knob trial + auto-revert, stop-all and audit JSONL are the crew patterns reused; the implementation is Rust, so the shapes are ported, not the code.

---

## 16. Models and cost

Researched Nov 5, 2026; subscription terms verified against the providers' current pages.

### Summary (plain English)
- **A week of 24/7 running (3 groups × 6 personas + moderator, about 15k turns) costs about $30–100 on cheap models, $100–220 on a Chinese/open mix, and $450–1,000+ if every agent runs on top-tier Claude Opus.** Web search adds about $15–25.
- **The mixed setup** (cheap chatter plus a mid-tier moderator/judge) **costs about $50/week as expected, up to about $300 at full scale.**
- **Use prepaid API credits with a hard cap, not a subscription.** Consumer plans (Claude Pro/Max/Ultra, ChatGPT, SuperGrok, Kimi/DeepSeek apps) have 5-hour and weekly limits and are meant for a person using them, not for powering an automated backend. Anthropic's terms ban bot or script access except through an API key or explicitly permitted tools. Claude Code is permitted, but its subscription limits *"assume ordinary, individual usage"*, and it shares the same capped pool.
- **Chinese models are far cheaper.** DeepSeek V4.1 Flash costs $0.30/$1.20 per million tokens against $4/$20 for Opus 5.5, about 15× less.
- **Kimi K3.1 Pro is about as good as Claude on agent/tool benchmarks** (63.6% vs Opus 5.5 at 65.2% on ChatJudge). It is not cheaper than Sonnet 5.5, though: both are $2/$10.
- **For roleplay chatter, DeepSeek, GLM, Qwen, and MiniMax are good enough at a fraction of the cost.**
- **Privacy:** don't send private data to China-hosted APIs. Run the same open weights on US/EU hosts (Together, Fireworks, Groq) instead.
- **Hard cap: $75/week** of prepaid credits (operator decision, 2026-11-05), enforced in the outer sandbox by the router budget and provider-side credit limits. Only Mustafa can raise it, by editing `room.toml`.

### 1. Model prices (USD per 1M tokens, list price, Nov 2026)

| Tier | Model | Input | Cached input | Output | Notes |
|---|---|---|---|---|---|
| Cheap | Claude Haiku 5.5 | 0.10 | 0.01 | 0.50 | 1M context; price goes up past 100k |
| Cheap | GPT-6 Luna | 0.10 | 0.01 | 0.50 | |
| Cheap | Gemini 3.1 Flash-Lite | 0.25 | 0.025 | 1.50 | |
| Cheap | DeepSeek V4.1 Flash | 0.30 (0.15 off-peak) | 0.006 | 1.20 (0.60 off-peak) | Off-peak discount is about 50% |
| Cheap | Qwen3.8 Flash | 0.15 | 0.016 | 0.47 | Alibaba Singapore pricing |
| Cheap | GLM-5.3 Flash | 0.15 | 0.03 | 0.50 | |
| Cheap | MiniMax-M3.1-Flash / M3 | 0.15 / 0.30 | 0.015 / 0.06 | 0.60 / 1.20 | |
| Mid | Grok 4.3 / 4.7 | 1.25 / 2.00 | 0.20 / 0.50 | 2.50 / 6.00 | |
| Mid | GLM-5.3 | 1.40 | 0.26 | 4.40 | Open weights |
| Mid | Gemini 3.1 Pro | 2.00 | — | 12.00 | Long-context surcharge above 200k |
| Mid | Claude Sonnet 5.5 | 2.00 | 0.10 | 10.00 | |
| Mid | GPT-6 Sol | 2.00 | 0.20 | 10.00 | |
| Mid | Kimi K3.1 Pro | 2.00 | 0.20 | 10.00 | K2 series closed to new users Oct 31 |
| Mid | Qwen3.8 Max | 2.00 | — | 6.00 | |
| Top | Claude Opus 5.5 | 4.00 | 0.20 | 20.00 | |
| Top | GPT-5.5 | 5.00 | 0.50 | 30.00 | |
| Top | Claude Fable 5.1 | 10.00 | 0.25 | 50.00 | |

**Discounts.** Cached input is typically 90–98% cheaper. Anthropic and OpenAI batch APIs give about 50% off for async work, which suits nightly reflection and evolution runs. DeepSeek is about 50% cheaper off-peak.

**Hosts for open weights:**
- Together and Fireworks list the same rates: Kimi K3 $3/$15, GLM-5.3 $1.40/$4.40, DeepSeek V4.1 Flash $0.30/$1.20. Neither publishes a platform fee.
- Groq has a smaller catalog, high speed, and no platform fee.
- OpenRouter passes through each provider's price and charges about 5.5% when you buy credits.

Sources: [ai-magazine](https://ai-magazine.com/api-pricing/), [yemhub](https://yemhub.com/pricing-index/), [modelpick](https://modelpick.dev/chinese-ai-models/), [tokely CSV (official pages)](https://tokely.me/blog-media/chinese-ai-model-api-prices-2026/chinese-ai-model-api-prices-2026.csv), [Kimi pricing](https://platform.kimi.ai/docs/pricing/chat), [Z.ai pricing](https://docs.z.ai/guides/overview/pricing), [Alibaba Model Studio](https://www.alibabacloud.com/help/en/model-studio/model-pricing), [MiniMax](https://platform.minimax.io/docs/guides/pricing-paygo), [shattered.io hosts](https://shattered.io/openrouter-pricing-vs-together-ai-vs-fireworks-ai-5-5-percent-fee-2026/), [OpenRouter pricing](https://openrouter.ai/pricing)

### 2. Quality: benchmarks, tool calling, privacy

| Area | Standing (Nov 2026) |
|---|---|
| Agentic / tool use (ChatJudge composite) | Opus 5.5 65.2%, Sonnet 5.5 64.1%, **Kimi K3.1 Pro 63.6%**, Gemini 4 Carbon 63.1%, GPT-6 Astra 59.6%, GLM-5.3 38.9%, Qwen3.8 Max 38.9%, Haiku 5.5 36.4%, DeepSeek V4.1 Flash 31.8%, Grok 4.7 28.8% |
| τ³-bench (banking) | Grok 4.6 50.7, **GLM-5.3 50.3**, Qwen3.8 49.1, Fable 5.1 47.2, GLM-5.3 Flash 47.2 at only $0.28 per task, Kimi K3 46.0 |
| τ²-bench (now saturated) | Almost every frontier and Chinese model scores 95–99%, so basic tool calling is reliable everywhere |
| Reasoning / math | Kimi K3.1 Pro and Qwen3.8 Max are at the frontier on math benchmarks (around 94%); GLM-5.3 and MiniMax M3.1 are just behind |
| Long context | Almost all current models offer about 1M tokens. Watch the price jump past 100–272k tokens (Haiku, Gemini Pro, GPT-5.x) |
| Roleplay / creative | No solid Nov-2026 leaderboard was found. Community consensus: Kimi and DeepSeek have strong, distinctive voices, and Claude stays most consistent in character. Mixing models across personas adds diversity, which feeds evolution |

**Tool-calling reliability in practice.** Use strict JSON schemas, retry once on a malformed call, and give the moderator/judge one of the top 4 agentic models.

**Privacy.** DeepSeek, Moonshot, Zhipu, Alibaba (Beijing region) and MiniMax keep data under PRC law and terms; it may be retained or used, and Chinese authorities may be able to access it. The same open weights (DeepSeek, GLM, Qwen, Kimi K-series, MiniMax) can run on US/EU hosts such as Together, Fireworks, Groq, or OpenRouter with zero data retention (ZDR) routing, at about the same price. Brainstorm content is low-sensitivity, but **keep your keys, accounts and personal data out of the prompts**.

Sources: [ChatJudge agents](https://chatjudge.ai/benchmarks/agents), [Model Menu τ-bench](https://modelmenu.dev/benchmarks/tau-bench), [benchgap τ²](https://benchgap.net/b/tau2-bench/current), [LLM benchmarks roundup](https://rajeshpraharaj.com/llm-benchmarks/)

### 3. Web search API costs

| Provider | Price per 1,000 calls | Free tier |
|---|---|---|
| Brave Search (incl. LLM Context) | $5 | $5/month credit (about 1k calls) |
| Tavily | $8 basic / $16 advanced (pay-as-you-go); down to $5 on plans | 1,000 credits/month |
| Exa | $4 Lite / $7 Auto / $12 Deep; contents $1 per 1k pages | $10/month |
| Perplexity Search | $5 ($1 fast) | — |
| Serper (Google results) | $1 | 2,500 free |
| DeepSeek native search | about $0.75 | — |

Model-native search tools (OpenAI, Anthropic, Gemini, xAI) cost roughly $10–35 per 1k calls plus the tokens of injected results. It is cheaper to call Brave or Serper yourself.

Sources: [Exa pricing](https://exa.ai/pricing), [Agent Stack comparison](https://www.theagentstack.dev/guides/exa-vs-tavily-vs-brave-search-api/), [FastAgent](https://fastagent.sh/blog/agent-search-api-pricing/), [upAPI](https://upapi.io/compare/search-api-pricing)

### 4. Weekly 24/7 cost model
**Assumptions**

| | Low | Expected | High |
|---|---|---|---|
| Groups in parallel | 1 | 3 | 5 |
| Agents per group (incl. moderator) | 6 | 7 | 11 |
| Turns per hour per group | 12 | 30 | 60 |
| Turns per week | 2,016 | 15,120 | 50,400 |
| Input tokens per turn (persona, memory, recent transcript) | 6k | 12k | 25k |
| Output tokens per turn | 500 | 400 | 500 |
| Reflection, evolution and judge overhead | +15% | +20% | +30% |
| Input / output tokens per week | 14M / 1.2M | 218M / 7.3M | 1.64B / 33M |
| Search calls per week (Brave, $5 per 1k) | 336 ($2) | 3,360 ($17) | 16,800 ($84) |

**Weekly LLM cost (USD, excluding search)**

| Scenario | Prices used (in / cached / out) | Low | Expected, no cache | **Expected, cached** | High, cached |
|---|---|---|---|---|---|
| All-cheap (DeepSeek V4.1 Flash) | 0.30 / 0.006 / 1.20 | $3 | $74 | **$29** | $194 |
| Chinese/open mix (Kimi, GLM, Qwen, MiniMax, DeepSeek) | 0.83 / 0.11 / 3.45 avg | $9 | $206 | **$96** | $645 |
| Mixed (90% Haiku 5.5 / DeepSeek chatter + 10% Sonnet 5.5 moderator/judge) | 0.29 / 0.019 / 1.45 blended | $3 | $74 | **$32** | $212 |
| All-top-tier (Opus 5.5) | 4 / 0.20 / 20 | $42 | $1,016 | **$437** | $2,850 |

"Cached" assumes 70% of input tokens hit the prompt cache, since persona and system prompts are stable. Caching alone cuts the bill by about 55–60%.

**Further savings**
- **Context summarization.** A rolling summary plus the last 6 turns, instead of the full transcript, takes input from about 12k to 6k tokens per turn. That roughly halves cost again (expected cached mixed: about $16).
- **Throttling.** Running in bursts (e.g. 8 hours/day, or only while a topic is "hot") instead of nonstop cuts cost by about 2/3. Idle-detection that pauses stalled groups saves another 20–40%.
- **Batch API** for nightly reflection and evolution: 50% off that overhead.
- **Off-peak DeepSeek:** a further 50% on the cheap tier.

### 5. API credits vs subscriptions (terms verified Nov 5, 2026, quotes below)

#### Anthropic: Claude Pro, Max and Ultra, and Claude Code
- **Consumer Terms** ([anthropic.com/legal/consumer-terms](https://www.anthropic.com/legal/consumer-terms), effective Oct 8, 2025) cover Claude.ai, Pro and other individual plans. They prohibit using the Services *"Except when you are accessing our Services via an Anthropic API Key or where we otherwise explicitly permit it, to access the Services through automated or non-human means, whether through a bot, script, or otherwise."* They also prohibit using them *"To develop any products or services that compete with our Services … or resell the Services."* And: *"Our Commercial Terms of Service govern your use of any Anthropic API key…"*
- **Claude Code legal page** ([docs](https://docs.anthropic.com/en/docs/claude-code/legal-and-compliance)) says the Consumer Terms apply *"for Free, Pro, Max, and Ultra users"*. It also says:
  - *"Advertised usage limits for Pro, Max, and Ultra plans assume ordinary, individual usage of Claude Code and the Agent SDK."*
  - *"OAuth authentication is intended exclusively for purchasers of Claude Free, Pro, Max, Ultra, Team, and Enterprise subscription plans and is designed to support ordinary use of Claude Code and other native Anthropic applications."*
  - *"Developers building products or services that interact with Claude's capabilities, including those using the Agent SDK, should use API key authentication through Claude Console or a supported cloud provider."*
  - *"Anthropic reserves the right to take measures to enforce these restrictions and may do so without prior notice."*
- **Limits** ([support article](https://support.claude.com/en/articles/11145838-use-claude-code-with-your-pro-max-or-ultra-plan.md)):
  - *"Pro and Max plans have a five-hour session limit and a weekly limit. Ultra plans have a weekly limit, and verified Ultra accounts don't have a five-hour session limit."*
  - *"These limits are shared across Claude and Claude Code."*
  - *"Monthly API credits included with the Max plan can't be used in Claude Code or the Claude apps."*
- **What this means for `claude -p` on Max:** Claude Code is an explicitly permitted tool, so scripting it yourself isn't flatly banned. But the plan limits *"assume ordinary, individual usage"*, and anything built on the Agent SDK *"should use API key authentication"*. A 24/7, 20-agent room is not ordinary individual use. It would also run into the 5-hour and weekly caps, and enforcement can come *"without prior notice"*. **Use API keys. The Max/Ultra monthly API credits ($100/$200) can go toward the API key spend.**

#### OpenAI: ChatGPT Plus and Pro
[Terms of Use](https://openai.com/policies/terms-of-use/), effective Jan 1, 2026:
- They apply to *"ChatGPT … and OpenAI's other services for individuals"*. *"Our Business Terms govern use of … our APIs."*
- Prohibited: *"Automatically or programmatically extract data or Output"* and *"circumvent any rate limits or restrictions."*
- **What this means:** driving ChatGPT with a bot breaks the terms, so use the API.

#### xAI (SpaceXSI): SuperGrok
- **[Consumer Terms](https://x.ai/legal/terms-of-service)** (updated Oct 27, 2026): *"Our Enterprise Terms of Service govern the use of our Services for developers and businesses, including SpaceXSI APIs"* and *"we may implement rate limitations."*
- **[Acceptable Use Policy](https://x.ai/legal/acceptable-use-policy)** (Aug 14, 2026) prohibits:
  - *"Accessing the Services through unauthorized automated or non-human means, whether through a bot, script, or otherwise"*
  - *"using bots to access"*
  - *"circumventing any rate limits."*
- **What this means:** use the xAI API, not SuperGrok.

#### Kimi and DeepSeek consumer apps
Not verified this pass. Assume the same pattern and use their APIs.

**Verdict:** prepaid API credits with a hard monthly cap at both the provider and the router.

### 6. Recommendation
- **One router.** OpenRouter (easiest, one key, about 5.5% fee, ZDR filter) or self-hosted LiteLLM (free, budgets per key/team). Every persona's model is a config field, so the moderator and evolution can swap models freely.

**Per-role mix**

| Role | Model | Why |
|---|---|---|
| Persona chatter (most tokens) | DeepSeek V4.1 Flash, GLM-5.3 Flash, Qwen3.8 Flash, MiniMax M3.1 Flash, Haiku 5.5 (rotated across personas) | Cheap, with varied voices |
| Moderator / orchestrator | Kimi K3.1 Pro or Claude Sonnet 5.5 | Top-3 agentic scores at $2/$10 |
| Judge / fitness scorer | A different family from the personas (e.g. GPT-6 Sol or Gemini 3.1 Pro) | Avoids self-preference bias |
| Nightly reflection / evolution | Sonnet 5.5 or Kimi via batch API | 50% off |
| Escalation (top-5 idea deep-dive, rare) | Opus 5.5 | Best quality, used sparingly |

**Search.** Brave (or Serper), capped at about 20 calls/hour.

**Hosting.** Use US/EU hosts for Chinese open-weight models if anything personal is involved. Room itself runs 24/7 on a small Linux VPS (about 2 vCPU / 4 GB RAM, Hetzner CX22-class preferred); every model call goes to an API, so the box needs no GPU (operator decision, 2026-11-05).

**Budget**
- Hard cap **$75/week** (about $325/month) of prepaid credits (operator decision, 2026-11-05), rolling 7-day window. Enforced in the outer sandbox: the router checks the weekly, per-day and per-session caps before every call and pauses the group when one is hit, and provider-side prepaid credit limits (OpenRouter credit limit, LiteLLM `max_budget`) back it up.
- Inside the cap the Moderator may move budget between groups; agents can never raise it.
- Expect about $20–50/week in practice with caching and summarization.
- Raising the cap (e.g. toward $150–300/week if the idea board justifies it) is Mustafa's edit to `room.toml` and the provider limits.

---

## 17. Roadmap

| Phase | Deliverable |
|---|---|
| **v0** | Rust backend, **no UI**. 6 default personas; round loop; SQLite event log + projections (§15.2–15.3); every model call, tool call, turn, memory write and persona version recorded; JSON export per session; `room read …` CLI for reading it back; approval queue as DB rows + `room approve/deny`; kill switch; hard budget caps ($75/week, per-day, per-session); web search with raw results stored |
| **v1** | Bench seating; reflections + bounded trait trials with auto-revert; escape-attempt log; `room replay`; daily full export; first read-only HTML view served from the same DB |
| **v2** | Self-spawn/clone with distilled inheritance; Moderator split/merge; fitness + generation retire; lineage recorded; teammate adapters; live transcript + board + approvals UI |
| **v3** | Full evolution incl. elections, alliances, tournaments, meta-evolution; model-router mix (see §16); memory inspector and lineage UI; optional Postgres swap; crew client metrics |

**v0 acceptance:** a session can be deleted from memory and rebuilt byte-for-byte from `events.jsonl`; every persona change in the DB has a `by`, `reason` and `evidence`; no row in any history table is ever updated.

Session-length and continuous-run dollar estimates: see §16.

---

## 18. References

1. Park et al., *Generative Agents: Interactive Simulacra of Human Behavior* (2023) — memory stream, reflection, recency/importance/relevance. https://arxiv.org/html/2304.03442v2  
2. Packer et al., MemGPT / Letta — OS-like core vs archival memory. https://www.letta.com/blog/memory-blocks/  
3. Shinn et al., *Reflexion* (2023) — verbal reinforcement via reflective text. https://arxiv.org/abs/2303.11366  
4. Xu et al., *A-Mem: Agentic Memory for LLM Agents* (2025) — Zettelkasten-style linked evolving notes. https://arxiv.org/html/2502.12110v9  
5. Mem0 — episodic / semantic / procedural via entity scopes; group chat memory. https://mem0.ai/library/agent-memory/semantic-vs-episodic-vs-procedural-memory · https://docs.mem0.ai/platform/features/group-chat  
6. Survey: *Memory for Autonomous LLM Agents* (2026). https://arxiv.org/html/2603.07670  
7. *Are We Ready For An Agent-Native Memory System?* (2026) — stream-and-reflection vs tiered vs graph vs hybrid. https://arxiv.org/html/2606.24775  
8. Six Thinking Hats + LLMs / PTFA facilitation agent. https://arxiv.org/html/2503.12499v1 · https://leonardocastro.dev/en/articles/six-thinking-hats-llms/  
9. CritiQ AI & SixHats Engine (IUI 2026 Companion). https://dl.acm.org/doi/10.1145/3742414.3794775  
10. MetaGPT role specialization (PM, Architect, PM, Engineer, QA). https://ar5iv.labs.arxiv.org/html/2308.00352v3  
11. ChatDev / CAMEL / AutoGen group-chat patterns — overview. https://sites.usc.edu/ai-knowledge-hub/whats-next/advanced-ai-agents/  
12. Multi-agent sycophancy / peacemaker–troublemaker. https://arxiv.org/html/2509.23055  
13. Mustafa's crew (fleet rules, knob trials, never-merge proposals). https://github.com/saksijas/crew  
14. Fernando et al., *Promptbreeder: Self-Referential Self-Improvement via Prompt Evolution* (ICML 2024). https://proceedings.mlr.press/v235/fernando24a.html  
15. Guo et al., *EvoPrompt* — LLMs + evolutionary algorithms for discrete prompt optimization (ICLR 2024). https://proceedings.iclr.cc/paper_files/paper/2024/hash/9156b0f6dfa9bbd18c79cc459ef5d61c-Abstract-Conference.html · https://github.com/beeevita/EvoPrompt  
16. MAP-Elites / quality-diversity; CycleQD for agent populations (Sakana). https://sakana.ai/cycleqd/ · Mouret & Clune MAP-Elites lineage  
17. Jaderberg et al., *Population Based Training of Neural Networks* (2017). http://www.maxjaderberg.com/ · arXiv:1711.09846  
18. Du et al., *Improving Factuality and Reasoning through Multiagent Debate* (ICML 2024) — society-of-minds debate. https://proceedings.mlr.press/v235/du24e.html  
19. Zhuge et al., *Mindstorms in Natural Language-Based Societies of Mind* (2023). https://ar5iv.labs.arxiv.org/html/2305.17066  
20. Lu et al., *The AI Scientist* — open-ended idea archive + iteration (Sakana, 2024). https://sakana.ai/ai-scientist/ · https://arxiv.org/abs/2408.06292 · v2 tree search: https://arxiv.org/html/2504.08066v1  
21. Heuresis — QD search for research agents (MAP-Elites / Islands / novelty). https://arxiv.org/html/2606.25198  
22. Pricing, model mix, benchmarks, and week-cost tables — see §16 (sources listed inline there).

---

*End of spec.*
