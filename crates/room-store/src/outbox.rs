//! v1 Task 8 (design v1 §5.5 D30, §9 D35 D36): what the service's outbox
//! reads. Sends are recorded in `mail_sends` (migration 8).
//!
//! **Which approvals are sent (R3).** An `email_user` action is sendable
//! when its current state is `approved`, its `action.approved` has a `seq`
//! greater than every `store.upgraded` marker's (a DB that never held v0
//! data has no marker, so every approval counts), and it has no
//! `mail_sends` row yet (no `action.send_started`). Everything before the
//! marker came from the v0 database: those approvals were made under v0,
//! where approving never sent anything, and are never sent (D36).

use room_core::id::{ActionId, EventId, PersonaId, RoomId};
use room_core::time::Timestamp;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use crate::{Store, StoreError};

/// An approved `email_user` action the outbox has not started.
#[derive(Debug, Clone, PartialEq)]
pub struct EmailToSend {
    pub action_id: ActionId,
    pub room: RoomId,
    pub requested_by: PersonaId,
    /// The request's payload, as the gateway recorded it.
    pub payload: Value,
    /// The `action.approved` event (what `action.send_started` is caused by).
    pub approved: EventId,
}

/// One action's send, from `action_send_status`.
#[derive(Debug, Clone, PartialEq)]
pub struct SendStatus {
    /// `sent`, `failed` or `unknown` (started, no outcome recorded).
    pub state: String,
    pub started_at: String,
    pub message_id: Option<String>,
    pub error: Option<String>,
    pub ended_at: Option<String>,
}

const SENDABLE: &str = "SELECT c.action_id, c.session_id, c.requested_by, c.payload, e.id \
     FROM current_actions c JOIN events e ON e.seq = c.event_seq \
     WHERE c.state = 'approved' AND c.action_kind = 'email_user' \
     AND c.session_id IS NOT NULL \
     AND NOT EXISTS (SELECT 1 FROM events u WHERE u.kind = 'store.upgraded' AND u.seq > c.event_seq) \
     AND NOT EXISTS (SELECT 1 FROM mail_sends m WHERE m.mail = 'action' AND m.mail_id = c.action_id)";

/// The sendable actions (see the module doc), oldest approval first;
/// `only` narrows to one action. Takes a connection so the outbox can
/// re-check inside the transaction that records `send_started`.
pub fn emails_to_send(
    conn: &Connection,
    only: Option<&ActionId>,
) -> Result<Vec<EmailToSend>, StoreError> {
    let sql = match only {
        Some(_) => format!("{SENDABLE} AND c.action_id = ?1 ORDER BY c.event_seq"),
        None => format!("{SENDABLE} ORDER BY c.event_seq"),
    };
    let mut stmt = conn.prepare(&sql)?;
    let map = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    };
    let rows: Vec<_> = match only {
        Some(id) => stmt
            .query_map([id.as_str()], map)?
            .collect::<Result<_, _>>()?,
        None => stmt.query_map([], map)?.collect::<Result<_, _>>()?,
    };
    rows.into_iter()
        .map(|(action, room, by, payload, approved)| {
            Ok(EmailToSend {
                action_id: ActionId::new(action),
                room: RoomId::new(room),
                requested_by: PersonaId::new(by),
                payload: serde_json::from_str(&payload)?,
                approved: EventId::new(approved),
            })
        })
        .collect()
}

/// Whether the digest of the Sarajevo day `date` was ever started.
pub fn digest_started(conn: &Connection, date: &str) -> Result<bool, StoreError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM mail_sends WHERE mail = 'digest' AND mail_id = ?1 LIMIT 1",
            [date],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

impl Store {
    /// [`emails_to_send`] on this store.
    pub fn emails_to_send(&self) -> Result<Vec<EmailToSend>, StoreError> {
        emails_to_send(self.conn(), None)
    }

    /// The send of `action`, if it ever started.
    pub fn send_status(&self, action: &ActionId) -> Result<Option<SendStatus>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT send_state, started_at, message_id, error, ended_at \
                 FROM action_send_status WHERE action_id = ?1",
                [action.as_str()],
                |r| {
                    Ok(SendStatus {
                        state: r.get(0)?,
                        started_at: r.get(1)?,
                        message_id: r.get(2)?,
                        error: r.get(3)?,
                        ended_at: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// The `seq` of the last `store.upgraded` marker, if any.
    pub fn upgrade_marker_seq(&self) -> Result<Option<u64>, StoreError> {
        let seq: Option<i64> = self.conn().query_row(
            "SELECT MAX(seq) FROM events WHERE kind = 'store.upgraded'",
            [],
            |r| r.get(0),
        )?;
        Ok(seq.and_then(|s| u64::try_from(s).ok()))
    }

    /// D35: `action.requested` events of `action_kind` by `persona` in
    /// `room` with `from <= ts < to` (a real day's bounds).
    pub fn actions_requested_between(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        action_kind: &str,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'action.requested' AND session_id = ?1 \
             AND ts >= ?2 AND ts < ?3 \
             AND json_extract(json, '$.payload.requested_by') = ?4 \
             AND json_extract(json, '$.payload.action_kind') = ?5",
            (
                room.as_str(),
                from.to_rfc3339(),
                to.to_rfc3339(),
                persona.as_str(),
                action_kind,
            ),
            |r| r.get(0),
        )?)
    }

    /// Every room's daily reports whose `day.ended` has `from <= ts < to`,
    /// as `(room, day)` in log order.
    pub fn reports_ended_between(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(RoomId, u32)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT session_id, json_extract(json, '$.payload.day') FROM events \
             WHERE kind = 'day.ended' AND session_id IS NOT NULL \
             AND json_extract(json, '$.payload.report_path') IS NOT NULL \
             AND ts >= ?1 AND ts < ?2 ORDER BY seq",
        )?;
        let rows = stmt.query_map((from.to_rfc3339(), to.to_rfc3339()), |r| {
            Ok((RoomId::new(r.get::<_, String>(0)?), r.get::<_, u32>(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
