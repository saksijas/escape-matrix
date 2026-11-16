-- Latest directed view A -> B per clone room: warmth, respect, day.
-- sqlite3 clones.db < experiments/clone-room/analysis.sql
-- Compare with latents.json pairs (fit_ab = A's want vs B's self; true = hidden mutual compatibility).
WITH r AS (
  SELECT m.session_id AS room_id, m.persona_id AS a, m.about_persona_id AS b, m.warmth, m.respect, m.day,
         ROW_NUMBER() OVER (PARTITION BY m.session_id, m.persona_id, m.about_persona_id ORDER BY m.event_seq DESC) AS rn,
         COUNT(*) OVER (PARTITION BY m.session_id, m.persona_id, m.about_persona_id) AS n
  FROM memories m
  WHERE m.kind = 'relationship' AND m.about_persona_id IS NOT NULL
    AND m.persona_id <> 'moderator' AND m.about_persona_id <> 'moderator'
)
SELECT room_id, a, b, round(warmth,2) AS warmth, round(respect,2) AS respect, day AS last_day, n AS views
FROM r WHERE rn = 1 ORDER BY room_id, a, b;
