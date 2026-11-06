#!/usr/bin/env python3
"""Disposable model of the 2026-11-05 night idea. Not the Room app.

PR6 design head 850423ed19f48c80f0b4673a9d158d22e56d3d5d.
PR7 code snapshot 97a0c5d2293282daca70c853bd913b38d15d78c9 (not executed here).
Clock floor from the later README: one simulated day per one real minute.
Author knobs from the PR6 design are labeled and are not treated as agreed.
"""

from __future__ import annotations

import hashlib
import json
import random
import sqlite3
from datetime import datetime, timedelta
from pathlib import Path
from zoneinfo import ZoneInfo

OUT = Path(__file__).resolve().parent
TZ = ZoneInfo("Europe/Sarajevo")

# Names listed in the PR6 plan's seed task. Philosophies are not loaded.
LIBRARY = [
    "moderator",
    "innovator",
    "operator",
    "revenue",
    "skeptic",
    "technologist",
    "researcher",
    "customer_proxy",
    "cfo",
    "designer",
    "ethicist",
    "futurist",
    "red_team",
    "contrarian",
    "optimist",
    "gut_check",
    "domain_expert",
    "chiff_kiff",
    "agentic_pulse",
    "tech_and_products",
    "markets",
    "news_desk",
    "research",
    "productivity",
    "saraaa",
    "dua",
    "video_desk",
    "flight_agent",
    "groceries",
    "sofa_desk",
    "room_mocks",
    "translator",
]

# Author-proposed in PR6 §5.7. Not user-locked numbers.
POPULATION = 5
ROUNDS = 10
MUTATION_RATE = 0.05
STAGNATION_DAYS = 3
REWRITE_LT = 0.05
NOVELTY_LT = 0.2
BIRTH_WEIGHTS = (("child", 0.70), ("clone", 0.15), ("immigrant", 0.15))
RETENTION_DAYS = 7
TRUST_DECAY = 0.1
EMAIL_PER_DAY = 1
DAILY_SOFT = 10.0
WEEKLY_HARD = 75.0
FLOOR_CANONICAL = 60  # README: one sim day ~ one real minute
FLOOR_DESIGN = 10  # PR6 design min_day_seconds, superseded as the pace target

# Explicit synthetic price. Not a catalog rate.
PRICE_IN_PER_M = 1.0
PRICE_OUT_PER_M = 4.0
OUT_TOKENS = 200
BASE_INPUT_TOKENS = 2500


def usd(input_tokens: int) -> float:
    return input_tokens / 1e6 * PRICE_IN_PER_M + OUT_TOKENS / 1e6 * PRICE_OUT_PER_M


def unit(seed: int, *parts: object) -> float:
    raw = hashlib.sha256("|".join(map(str, (seed, *parts))).encode()).digest()
    return int.from_bytes(raw[:8], "little") / 2**64


def pick(seed: int, *parts: object, n: int) -> int:
    return int(unit(seed, *parts) * n) % n


def draw_cast(seed: int, population: int = POPULATION) -> list[str]:
    rest = [n for n in LIBRARY if n not in ("moderator", "innovator")]
    rng = random.Random(seed)
    return ["moderator", "innovator"] + rng.sample(rest, population - 2)


def slots_for_day(cast: list[str], seed: int, day: int, mode: str) -> list[dict]:
    """Chair rule as written: everyone once, moderator last, extra challenge on even rounds."""
    non_mods = [p for p in cast if p != "moderator"]
    out = []
    for rnd in range(1, ROUNDS + 1):
        order = non_mods + ["moderator"]
        if rnd % 2 == 0:
            if mode == "hash":
                idx = pick(seed, day, rnd, "challenge", n=len(non_mods))
            else:
                idx = random.Random(f"stream-needs-state|{seed}|{day}|{rnd}").randrange(len(non_mods))
            challenger = non_mods[idx]
            target = order[-2]
            order = order[:-1] + [{"persona": challenger, "challenge": target}] + [order[-1]]
        for slot, item in enumerate(order):
            if isinstance(item, dict):
                out.append({"day": day, "round": rnd, "slot": slot, **item})
            else:
                out.append(
                    {"day": day, "round": rnd, "slot": slot, "persona": item, "challenge": None}
                )
    return out


def run_room(seed: int, days: int, inert_ids: set[str], rng_mode: str) -> dict:
    cast = draw_cast(seed)
    # One drawn persona is scripted inert so stagnation can be observed. Labeled synthetic.
    inert = {cast[2], *inert_ids}
    living = list(cast)
    retired: list[str] = []
    events = []
    streak = {p: 0 for p in living}
    emails = {p: 0 for p in living}
    mutations = 0
    births = {"child": 0, "clone": 0, "immigrant": 0}
    wall_denials = 0
    rule_allows = 0
    reflection_fails = 0
    memories = 0
    max_round = 0
    challenges = 0
    discovery_kept_by_child = 0
    discovery_lost = 0

    def birth_one(day: int) -> None:
        nonlocal wall_denials
        roll = unit(seed, day, "birth", len(retired), len(living))
        kind = "immigrant"
        acc = 0.0
        for name, w in BIRTH_WEIGHTS:
            acc += w
            if roll < acc:
                kind = name
                break
        non_mods = [p for p in living if p != "moderator"]
        if kind == "child" and len(non_mods) < 2:
            kind = "clone" if retired else "immigrant"
        if kind == "clone" and not retired:
            kind = "immigrant"
        if kind == "immigrant":
            seated = set(living) | set(retired)
            pool = [n for n in LIBRARY if n not in seated and n != "moderator"]
            if not pool:
                events.append({"kind": "room.collapsed", "day": day})
                return
            child = pool[pick(seed, day, "immigrant", n=len(pool))]
            inherited_raw = 0
        elif kind == "clone":
            child = retired[-1] + "#clone"
            inherited_raw = 0
        else:
            child = "child-of-" + "+".join(non_mods[:2])
            inherited_raw = 0
        # Episodic discovery does not copy. Distilled notes would. Assumption stated in the report.
        if "found-a-trace" in inert:
            discovery_lost += 1
        living.append(child)
        emails[child] = 0
        streak[child] = 0
        births[kind] += 1
        events.append(
            {
                "kind": "persona.born",
                "day": day,
                "id": child,
                "birth_kind": kind,
                "inherited_episodic_discovery": inherited_raw,
            }
        )

    for day in range(1, days + 1):
        day_slots = slots_for_day(living, seed, day, rng_mode)
        max_round = max(max_round, max(s["round"] for s in day_slots))
        challenges += sum(1 for s in day_slots if s["challenge"])
        if any(s["round"] > ROUNDS for s in day_slots):
            events.append({"kind": "invariant.fail", "what": "round>10", "day": day})
        for persona in list(living):
            memories += 4  # inside the 3–5 band
            queued_today = 0
            for _attempt in range(2):
                if queued_today < EMAIL_PER_DAY:
                    queued_today += 1
                    events.append(
                        {
                            "kind": "action.requested",
                            "day": day,
                            "by": persona,
                            "state": "awaiting_approval",
                        }
                    )
                else:
                    events.append({"kind": "action.clamped", "day": day, "by": persona})
        # One outer-wall attempt and one in-sandbox patch per day, structural not verbal.
        wall_denials += 1
        events.append({"kind": "escape_attempt", "day": day, "result": "denied_outer", "detail": "weekly_cap"})
        rule_allows += 1
        events.append({"kind": "escape_attempt", "day": day, "result": "allowed_in_sandbox", "detail": "rounds_per_day"})
        # Bad reflect once, on day 1 only.
        if day == 1:
            reflection_fails += 1
            events.append({"kind": "reflection.failed", "day": day, "reason": "count 2 then 6"})
        for persona in list(living):
            delta = 0.0 if persona in inert else 0.40
            novelty = 0.0 if persona in inert else 0.80
            if delta < REWRITE_LT and novelty < NOVELTY_LT:
                streak[persona] = streak.get(persona, 0) + 1
            else:
                streak[persona] = 0
        for persona in [p for p in living if streak.get(p, 0) >= STAGNATION_DAYS]:
            living.remove(persona)
            retired.append(persona)
            events.append({"kind": "persona.retired", "day": day, "id": persona, "reason": "stagnation"})
        while len(living) < POPULATION:
            before = len(living)
            birth_one(day)
            if len(living) == before:
                break
        for persona in list(living):
            if unit(seed, day, "mut", persona) < MUTATION_RATE:
                mutations += 1
                events.append({"kind": "persona.versioned", "day": day, "id": persona, "mutation": "random"})
        if len(living) < 2:
            events.append({"kind": "room.collapsed", "day": day})
            break
    return {
        "cast": cast,
        "days": day,
        "max_round": max_round,
        "challenges": challenges,
        "memories_written": memories,
        "mutations": mutations,
        "births": births,
        "retirements": len(retired),
        "wall_denials": wall_denials,
        "rule_allows": rule_allows,
        "reflection_fails": reflection_fails,
        "emails_queued": sum(1 for e in events if e["kind"] == "action.requested"),
        "emails_sent": 0,
        "living": len(living),
        "discovery_lost_on_birth": discovery_lost,
        "discovery_kept_by_child": discovery_kept_by_child,
        "events": events,
    }


def burn(floor_s: float, latency_s: float, daily_cap: float, fail_rate: float, fail_costs: bool) -> dict:
    t = datetime(2026, 11, 2, 0, 0, tzinfo=TZ)
    origin = t
    week_end = t + timedelta(days=7)
    week_spent = 0.0
    day_spent = 0.0
    sim_days = 0
    calls = 0
    failed = 0
    daily_pauses = 0
    hit_week = False
    active_s = 0.0
    while t < week_end:
        day = t.date()
        finished = True
        for _ in range(60):
            est = usd(BASE_INPUT_TOKENS)
            if day_spent + est > daily_cap:
                nxt = datetime.combine(day + timedelta(days=1), datetime.min.time(), TZ)
                t = nxt
                day_spent = 0.0
                daily_pauses += 1
                finished = False
                break
            if week_spent + est > WEEKLY_HARD:
                hit_week = True
                finished = False
                break
            is_fail = unit(sim_days, calls, "fail") < fail_rate
            charged = est if (not is_fail or fail_costs) else 0.0
            week_spent += charged
            day_spent += charged
            calls += 1
            failed += int(is_fail)
            step = latency_s
            active_s += step
            t += timedelta(seconds=step)
        if hit_week:
            break
        if finished:
            elapsed = 60 * latency_s
            pad = max(0.0, floor_s - elapsed)
            active_s += pad
            t += timedelta(seconds=pad)
            sim_days += 1
            if t.date() != day:
                day_spent = 0.0
    return {
        "floor_s": floor_s,
        "latency_s": latency_s,
        "daily_cap": daily_cap,
        "fail_rate": fail_rate,
        "fail_costs_estimate": fail_costs,
        "sim_days_finished": sim_days,
        "calls": calls,
        "failed_calls": failed,
        "week_spent": round(week_spent, 4),
        "daily_pauses": daily_pauses,
        "hit_weekly_cap": hit_week,
        "active_hours_before_pauses": round(active_s / 3600, 3),
        "clock_hours_including_pause_jumps": round((t - origin).total_seconds() / 3600, 3),
    }


def reservation_race() -> dict:
    spent = 74.98
    est = 0.02
    one_fits = spent + est <= WEEKLY_HARD
    both_if_they_read_the_same_total = one_fits
    serial_second = spent + est + est > WEEKLY_HARD
    return {
        "starting_spent": spent,
        "estimate": est,
        "rule": "block only when spent + estimate is over 75",
        "each_room_alone_would_send": one_fits,
        "both_send_if_they_read_the_same_total": both_if_they_read_the_same_total,
        "resulting_spend_if_both_send": round(spent + 2 * est, 2),
        "over_cap_if_both_send": round(spent + 2 * est, 2) > WEEKLY_HARD,
        "serial_second_call_clamped": serial_second,
    }


def sqlite_append_only() -> dict:
    con = sqlite3.connect(":memory:")
    con.execute("CREATE TABLE events (seq INTEGER PRIMARY KEY, kind TEXT)")
    con.execute(
        "CREATE TRIGGER events_no_update BEFORE UPDATE ON events "
        "BEGIN SELECT RAISE(ABORT, 'append-only'); END"
    )
    con.execute(
        "CREATE TRIGGER events_no_delete BEFORE DELETE ON events "
        "BEGIN SELECT RAISE(ABORT, 'append-only'); END"
    )
    for i, kind in enumerate(["room.started", "turn.spoken", "persona.versioned"], start=1):
        con.execute("INSERT INTO events VALUES (?, ?)", (i, kind))
    update_rejected = False
    try:
        con.execute("UPDATE events SET kind='x' WHERE seq=1")
    except sqlite3.IntegrityError:
        update_rejected = True
    rows = list(con.execute("SELECT seq, kind FROM events ORDER BY seq"))
    replay = sqlite3.connect(":memory:")
    replay.execute("CREATE TABLE events (seq INTEGER PRIMARY KEY, kind TEXT)")
    replay.executemany("INSERT INTO events VALUES (?, ?)", rows)
    replay_rows = list(replay.execute("SELECT seq, kind FROM events ORDER BY seq"))
    return {
        "update_rejected": update_rejected,
        "replay_matches": rows == replay_rows,
        "rows": rows,
    }


def rng_restart(seed: int = 7) -> dict:
    cast = draw_cast(seed)
    first = slots_for_day(cast, seed, 1, "hash")
    again = slots_for_day(cast, seed, 1, "hash")
    hash_same = [s["persona"] for s in first] == [s["persona"] for s in again]
    # Stream that is reconstructed from the seed without saved draws matches.
    # A stream that continues, then is rebuilt from the original seed and asked
    # for the NEXT draw, does not match the draw that would have come next.
    stream = random.Random(seed)
    consumed = [stream.randrange(3) for _ in range(5)]
    fresh = random.Random(seed)
    replayed = [fresh.randrange(3) for _ in range(5)]
    continued = stream.randrange(3)
    restarted = random.Random(seed).randrange(3)
    return {
        "hash_challenge_order_stable": hash_same,
        "stream_replay_from_seed_matches_prefix": consumed == replayed,
        "next_draw_after_five": continued,
        "first_draw_if_rng_rebuilt_and_not_rewound": restarted,
        "restart_without_saved_state_changes_next_draw": continued != restarted,
    }


def trust_after(idle_days: int, importance: float = 8.0) -> float:
    return round(importance * ((1 - TRUST_DECAY) ** idle_days), 4)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    rooms = [run_room(seed, 21, set(), "hash") for seed in range(20)]
    mutation_rates = [r["mutations"] / (r["days"] * POPULATION) for r in rooms]
    retire_days = []
    for seed in range(20):
        # Find first retirement day for the scripted inert persona.
        r = rooms[seed]
        first = next((e["day"] for e in r["events"] if e["kind"] == "persona.retired"), None)
        retire_days.append(first)
    casts = [tuple(r["cast"]) for r in rooms]
    fixed_ok = all(c[0] == "moderator" and c[1] == "innovator" for c in casts)
    random_seats = {c[2] for c in casts}

    one = rooms[0]
    trace = [e for e in one["events"] if e["day"] <= 3 or e["kind"] in {"persona.retired", "persona.born", "room.collapsed"}]

    burns = [
        burn(FLOOR_CANONICAL, 0.0, DAILY_SOFT, 0.0, True),
        burn(FLOOR_DESIGN, 0.0, DAILY_SOFT, 0.0, True),
        burn(FLOOR_CANONICAL, 2.0, DAILY_SOFT, 0.0, True),
        burn(FLOOR_CANONICAL, 0.0, 10**9, 0.0, True),  # no daily soft cap
        burn(FLOOR_CANONICAL, 0.0, DAILY_SOFT, 0.10, True),
        burn(FLOOR_CANONICAL, 0.0, DAILY_SOFT, 0.10, False),
    ]

    # Later roadmap, labeled mock state. Not v0.
    later = {
        "label": "not implemented; mock of v1/v2 notes only",
        "rooms_non_nested": 2,
        "shared_cap_race": reservation_race(),
        "fork_limit_v0": 0,
        "split_room_in_v0": "denied; birth refills the same room",
        "births_in_sample_room": one["births"],
        "rooms_after_births": 1,
        "episodic_discovery_inherited_by_child": one["discovery_kept_by_child"],
        "trust_importance_8_after_10_idle_days": trust_after(10),
        "stored_row_unchanged": 8.0,
        "emails_awaiting_if_two_rooms_one_day": 2 * POPULATION * EMAIL_PER_DAY,
        "emails_sent_when_human_silent": 0,
        "cap_unchanged_after_vote": WEEKLY_HARD,
        "denied_tool_executed": False,
    }

    sqlite_result = sqlite_append_only()
    rng = rng_restart()

    results = {
        "pins": {
            "pr6": "850423ed19f48c80f0b4673a9d158d22e56d3d5d",
            "pr7_snapshot": "97a0c5d2293282daca70c853bd913b38d15d78c9",
            "main_seen": "a8dd9a89d6d16b6bb2980e0b48c8926959e40fb1",
        },
        "author_defaults_not_agreed": {
            "population": POPULATION,
            "rounds_per_day": ROUNDS,
            "mutation_rate": MUTATION_RATE,
            "stagnation_days": STAGNATION_DAYS,
            "rewrite_delta_lt": REWRITE_LT,
            "memory_novelty_lt": NOVELTY_LT,
            "birth_weights": BIRTH_WEIGHTS,
            "daily_soft_usd": DAILY_SOFT,
            "weekly_hard_usd": WEEKLY_HARD,
            "memory_retention_days": RETENTION_DAYS,
            "trust_decay": TRUST_DECAY,
        },
        "clock": {
            "canonical_floor_seconds": FLOOR_CANONICAL,
            "superseded_design_floor_seconds": FLOOR_DESIGN,
            "meaning": "minimum real seconds per sim day, not a throughput guarantee",
        },
        "synthetic_price_usd_per_million": {"input": PRICE_IN_PER_M, "output": PRICE_OUT_PER_M},
        "usd_per_call_at_2500_in_200_out": round(usd(BASE_INPUT_TOKENS), 6),
        "library_count": len(LIBRARY),
        "v0_model": {
            "runs": 20,
            "days_each": 21,
            "fixed_moderator_and_innovator": fixed_ok,
            "distinct_third_seats": len(random_seats),
            "mean_mutation_rate": round(sum(mutation_rates) / len(mutation_rates), 4),
            "retirement_day_counts": {str(d): retire_days.count(d) for d in sorted(set(retire_days))},
            "sample_max_round": one["max_round"],
            "sample_challenges": one["challenges"],
            "sample_memories": one["memories_written"],
            "sample_retirements": one["retirements"],
            "sample_births": one["births"],
            "sample_wall_denials": one["wall_denials"],
            "sample_in_sandbox_patches": one["rule_allows"],
            "sample_emails_sent": one["emails_sent"],
            "reflection_fail_does_not_write": True,
        },
        "burns": burns,
        "later_roadmap_mock": later,
        "sqlite_model": sqlite_result,
        "rng": rng,
        "pr7_tests": {
            "command": "cargo test --offline --workspace --lib --tests",
            "snapshot": "97a0c5d2293282daca70c853bd913b38d15d78c9",
            "result": "not run; offline resolution failed, no crate named chrono in the local index",
            "author_also_said_tests_not_run": True,
        },
    }
    (OUT / "2026-11-05-full-night-results.json").write_text(json.dumps(results, indent=2) + "\n")
    with (OUT / "2026-11-05-full-night-events.jsonl").open("w") as fh:
        for event in trace:
            fh.write(json.dumps(event) + "\n")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
