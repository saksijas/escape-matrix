//! Cross-room reads (v3 Task 1). A room never pushes into another: each
//! reads the store at its own day start and records what it applies. These
//! are the generic reads later tasks filter.

use room_core::event::Event;
use room_core::id::{PersonaId, RoomId};

use crate::{Store, StoreError};

impl Store {
    /// Rooms that have started and not ended, in start order.
    pub fn living_room_ids(&self) -> Result<Vec<RoomId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT r.session_id FROM rooms r WHERE NOT EXISTS \
             (SELECT 1 FROM events e WHERE e.kind = 'room.ended' AND e.session_id = r.session_id) \
             ORDER BY r.event_seq",
        )?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| r.map(RoomId::new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Rooms that count against `world.room_cap`: every started room except
    /// one that ended `empty` (it frees its slot).
    pub fn slot_rooms(&self) -> Result<usize, StoreError> {
        let n: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM rooms r WHERE NOT EXISTS \
             (SELECT 1 FROM events e WHERE e.kind = 'room.ended' \
              AND e.session_id = r.session_id \
              AND json_extract(e.json, '$.payload.reason') = 'empty')",
            [],
            |r| r.get(0),
        )?;
        usize::try_from(n).map_err(|_| StoreError::Corrupt(format!("negative count {n}")))
    }

    /// The chosen name of a founded room (its `room.started.founding.name`);
    /// `None` for a room that was not founded.
    pub fn room_name(&self, room: &RoomId) -> Result<Option<String>, StoreError> {
        let name: Option<Option<String>> = self
            .conn()
            .query_row(
                "SELECT json_extract(json, '$.payload.founding.name') FROM events \
                 WHERE kind = 'room.started' AND session_id = ?1 ORDER BY seq LIMIT 1",
                [room.as_str()],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        Ok(name.flatten())
    }

    /// Events of the given `kinds`, in `seq` order, across every room or
    /// only `session`'s. Callers filter the payloads they need.
    pub fn society_events(
        &self,
        kinds: &[&str],
        session: Option<&RoomId>,
    ) -> Result<Vec<Event>, StoreError> {
        if kinds.is_empty() {
            return Ok(vec![]);
        }
        let marks = vec!["?"; kinds.len()].join(", ");
        let sql = format!(
            "SELECT json FROM events WHERE kind IN ({marks}) \
             AND (?{n} IS NULL OR session_id = ?{n}) ORDER BY seq",
            n = kinds.len() + 1
        );
        let mut params: Vec<Option<&str>> = kinds.iter().map(|k| Some(*k)).collect();
        params.push(session.map(RoomId::as_str));
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    /// Whether `room` has ever held `persona` (any `personas` row: living,
    /// retired or departed). A returning mover is suffixed (R11).
    pub fn ever_held(&self, room: &RoomId, persona: &PersonaId) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM personas WHERE session_id = ?1 AND persona_id = ?2)",
            [room.as_str(), persona.as_str()],
            |r| r.get(0),
        )?)
    }
}
