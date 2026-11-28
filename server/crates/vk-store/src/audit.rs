//! Append-only, hash-chained audit log.
//!
//! hash = SHA-256( prev_hash | id | at | workspace | actor_user | actor_device | action |
//!                 entity_type | entity_id | detail )
//! The first entry's prev_hash is 64 zeros. Database triggers block UPDATE and DELETE;
//! the chain additionally detects edits made by anyone who bypasses the triggers.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{Error, Result, clock::now_ms, ids::new_id};

pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Default, Serialize)]
pub struct AuditEntry<'a> {
    pub workspace_id: Option<&'a str>,
    pub actor_user_id: Option<&'a str>,
    pub actor_device_id: Option<&'a str>,
    pub action: &'a str,
    pub entity_type: &'a str,
    pub entity_id: Option<&'a str>,
    pub detail: serde_json::Value,
}

#[allow(clippy::too_many_arguments)]
fn chain_hash(
    prev: &str,
    id: &str,
    at: i64,
    workspace: Option<&str>,
    user: Option<&str>,
    device: Option<&str>,
    action: &str,
    entity_type: &str,
    entity_id: Option<&str>,
    detail: &str,
) -> String {
    let mut h = Sha256::new();
    // Each field is length-prefixed so that no two different rows can produce the same input.
    for part in [
        Some(prev),
        Some(id),
        Some(at.to_string().as_str()),
        workspace,
        user,
        device,
        Some(action),
        Some(entity_type),
        entity_id,
        Some(detail),
    ] {
        match part {
            Some(s) => {
                h.update((s.len() as u64).to_be_bytes());
                h.update(s.as_bytes());
            }
            None => h.update(u64::MAX.to_be_bytes()),
        }
    }
    hex::encode(h.finalize())
}

/// Append one entry. Call inside the same transaction as the change it records,
/// so the change and its audit entry are saved together or not at all.
pub fn append(conn: &Connection, e: &AuditEntry<'_>) -> Result<String> {
    let prev: String = conn
        .query_row(
            "SELECT hash FROM audit_log ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| GENESIS_HASH.to_string());
    let id = new_id();
    let at = now_ms();
    let detail = serde_json::to_string(&e.detail)?;
    let hash = chain_hash(
        &prev,
        &id,
        at,
        e.workspace_id,
        e.actor_user_id,
        e.actor_device_id,
        e.action,
        e.entity_type,
        e.entity_id,
        &detail,
    );
    conn.execute(
        "INSERT INTO audit_log (id, at, workspace_id, actor_user_id, actor_device_id, action,
                                entity_type, entity_id, detail, prev_hash, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            at,
            e.workspace_id,
            e.actor_user_id,
            e.actor_device_id,
            e.action,
            e.entity_type,
            e.entity_id,
            detail,
            prev,
            hash
        ],
    )?;
    Ok(id)
}

/// Walk the whole chain. Returns the number of entries checked.
pub fn verify(conn: &Connection) -> Result<u64> {
    let mut stmt = conn.prepare(
        "SELECT seq, id, at, workspace_id, actor_user_id, actor_device_id, action,
                entity_type, entity_id, detail, prev_hash, hash
         FROM audit_log ORDER BY seq",
    )?;
    let mut rows = stmt.query([])?;
    let mut expected_prev = GENESIS_HASH.to_string();
    let mut count = 0u64;
    while let Some(r) = rows.next()? {
        let seq: i64 = r.get(0)?;
        let prev: String = r.get(10)?;
        let stored: String = r.get(11)?;
        let computed = chain_hash(
            &prev,
            &r.get::<_, String>(1)?,
            r.get(2)?,
            r.get::<_, Option<String>>(3)?.as_deref(),
            r.get::<_, Option<String>>(4)?.as_deref(),
            r.get::<_, Option<String>>(5)?.as_deref(),
            &r.get::<_, String>(6)?,
            &r.get::<_, String>(7)?,
            r.get::<_, Option<String>>(8)?.as_deref(),
            &r.get::<_, String>(9)?,
        );
        if prev != expected_prev || computed != stored {
            return Err(Error::AuditChainBroken { seq });
        }
        expected_prev = stored;
        count += 1;
    }
    Ok(count)
}
