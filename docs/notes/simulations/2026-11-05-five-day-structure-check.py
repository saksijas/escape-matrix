#!/usr/bin/env python3
"""Structural checks for the imported five-day map-game event log.

Does not regenerate dialogue. Does not judge psychology.
"""

from __future__ import annotations

import json
import sys
from collections import defaultdict
from pathlib import Path

EVENTS = Path(__file__).resolve().parent / "2026-11-05-five-day-map-game" / "events.jsonl"


def main() -> None:
    rows = [json.loads(line) for line in EVENTS.read_text().splitlines() if line.strip()]
    ids = [row["id"] for row in rows]
    failures: list[str] = []
    if len(rows) != 430:
        failures.append(f"row count {len(rows)} != 430")
    if len(ids) != len(set(ids)):
        failures.append("ids are not unique")

    by_kind: dict[str, list[dict]] = defaultdict(list)
    for row in rows:
        by_kind[row["kind"]].append(row)

    bases = by_kind["base"]
    challenges = by_kind["challenge"]
    memories = by_kind["memory"]
    if len(bases) != 250:
        failures.append(f"base turns {len(bases)} != 250")
    if len(challenges) != 25:
        failures.append(f"challenges {len(challenges)} != 25")
    if len(memories) != 100:
        failures.append(f"memories {len(memories)} != 100")

    days = {row["day"] for row in bases}
    if days != {1, 2, 3, 4, 5}:
        failures.append(f"base days {sorted(days)} != 1..5")

    per_round: dict[tuple[int, int], int] = defaultdict(int)
    for row in bases:
        per_round[(row["day"], row["round"])] += 1
    expected_rounds = {(day, rnd) for day in range(1, 6) for rnd in range(1, 11)}
    if set(per_round) != expected_rounds:
        failures.append("base turns do not cover exactly 5 days x 10 rounds")
    if any(count != 5 for count in per_round.values()):
        failures.append("some round does not have exactly 5 base turns")

    for row in challenges:
        if row["round"] % 2 != 0:
            failures.append(f"challenge on odd round {row['id']}")
        speaker = row.get("speaker", "")
        if speaker.lower() == "moderator":
            failures.append(f"Moderator challenge {row['id']}")
    challenge_slots = {(row["day"], row["round"]) for row in challenges}
    expected_challenges = {(day, rnd) for day in range(1, 6) for rnd in (2, 4, 6, 8, 10)}
    if challenge_slots != expected_challenges:
        failures.append("challenge turns are not exactly one per even round")

    turn_ids = {row["id"] for row in bases + challenges}
    missing = [row["id"] for row in memories if row.get("ref_turn") not in turn_ids]
    if missing:
        failures.append(f"memory refs unresolved: {missing[:5]}")

    report = {
        "events_file": str(EVENTS.relative_to(Path.cwd()) if EVENTS.is_relative_to(Path.cwd()) else EVENTS),
        "rows": len(rows),
        "unique_ids": len(set(ids)),
        "base": len(bases),
        "challenge": len(challenges),
        "memory": len(memories),
        "unresolved_memory_refs": len(missing),
        "ok": not failures,
        "failures": failures,
    }
    print(json.dumps(report, indent=2))
    if failures:
        sys.exit(1)


if __name__ == "__main__":
    main()
