//! Phone sync: what phones pull, and applying what phones push.
//!
//! Pull: `sync_change` holds the latest state of every record a phone may keep (Tally parties
//! and stock items, visit notes), one row per record. Changing a record replaces its row with
//! a new, higher `seq`, so "everything after my cursor" is always complete and never repeats
//! old states. Deletions stay as rows so a phone that was away hears about them.
//!
//! Push: each phone change is an operation with an ID the phone chose. Applying it and
//! recording its answer in `sync_op` happen in one transaction, so a resend gets the stored
//! answer and nothing is applied twice. Edits carry the values the phone saw before (`base`);
//! a field that changed on the server in the meantime is not overwritten silently. The server
//! keeps its value and records a conflict for a person to decide.

use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use vk_store::ids::new_id;

use crate::error::{ApiError, ApiResult};

type R<T> = rusqlite::Result<T>;

pub const ENTITY_PARTY: &str = "party";
pub const ENTITY_ITEM: &str = "stock_item";
pub const ENTITY_VISIT: &str = "visit_note";

/// Put the latest state of one record on the feed (replacing any earlier state).
pub fn feed_put(
    tx: &Transaction<'_>,
    ws: &str,
    entity: &str,
    id: &str,
    body: Option<&Value>,
    owner: Option<&str>,
    now: i64,
) -> R<i64> {
    tx.execute(
        "DELETE FROM sync_change WHERE workspace_id = ?1 AND entity = ?2 AND entity_id = ?3",
        params![ws, entity, id],
    )?;
    tx.execute(
        "INSERT INTO sync_change (workspace_id, entity, entity_id, op, owner_user_id, body, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            ws,
            entity,
            id,
            if body.is_some() { "upsert" } else { "delete" },
            owner,
            body.map(|b| b.to_string()),
            now
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

// ---------------------------------------------------------------------------------------
// Tally records for phones

const UNDER_GROUPS: &str = "WITH RECURSIVE g(name) AS (
        SELECT name FROM tally_group WHERE workspace_id = ?1 AND deleted_in_tally = 0
          AND IFNULL(NULLIF(reserved_name, ''), name) IN ('Sundry Debtors', 'Sundry Creditors')
        UNION SELECT t.name FROM tally_group t JOIN g ON t.parent = g.name
         WHERE t.workspace_id = ?1 AND t.deleted_in_tally = 0)";

/// Bring the phone feed in line with the Tally copy: parties (ledgers under Sundry Debtors or
/// Sundry Creditors, at any depth) and stock items. Only records whose phone view changed get
/// a new feed row, so a sync where nothing moved costs one comparison per record.
pub fn publish_tally(tx: &Transaction<'_>, ws: &str, now: i64) -> R<usize> {
    let mut changed = 0;
    let parties: Vec<(String, Value)> = tx
        .prepare(&format!(
            "{UNDER_GROUPS}
             SELECT l.guid, l.name, l.parent, l.gstin, l.state, l.address, l.pincode, l.phone, l.mobile, l.email,
                    l.closing_paise, l.credit_period
             FROM tally_ledger l
             WHERE l.workspace_id = ?1 AND l.deleted_in_tally = 0 AND l.parent IN (SELECT name FROM g)"
        ))?
        .query_map([ws], |r| {
            Ok((
                r.get::<_, String>(0)?,
                json!({
                    "name": r.get::<_, String>(1)?, "group": r.get::<_, Option<String>>(2)?,
                    "gstin": r.get::<_, Option<String>>(3)?, "state": r.get::<_, Option<String>>(4)?,
                    "address": r.get::<_, Option<String>>(5)?, "pincode": r.get::<_, Option<String>>(6)?,
                    "phone": r.get::<_, Option<String>>(7)?, "mobile": r.get::<_, Option<String>>(8)?,
                    "email": r.get::<_, Option<String>>(9)?, "closing_paise": r.get::<_, i64>(10)?,
                    "credit_period": r.get::<_, Option<String>>(11)?,
                }),
            ))
        })?
        .collect::<R<_>>()?;
    changed += reconcile(tx, ws, ENTITY_PARTY, parties, now)?;

    let items: Vec<(String, Value)> = tx
        .prepare(
            "SELECT guid, name, parent, unit, hsn, gst_rate_bp, closing_qty, closing_paise
             FROM tally_stock_item WHERE workspace_id = ?1 AND deleted_in_tally = 0",
        )?
        .query_map([ws], |r| {
            Ok((
                r.get::<_, String>(0)?,
                json!({
                    "name": r.get::<_, String>(1)?, "group": r.get::<_, Option<String>>(2)?,
                    "unit": r.get::<_, Option<String>>(3)?, "hsn": r.get::<_, Option<String>>(4)?,
                    "gst_rate_bp": r.get::<_, Option<i64>>(5)?, "closing_qty": r.get::<_, i64>(6)?,
                    "closing_paise": r.get::<_, i64>(7)?,
                }),
            ))
        })?
        .collect::<R<_>>()?;
    changed += reconcile(tx, ws, ENTITY_ITEM, items, now)?;
    Ok(changed)
}

fn reconcile(
    tx: &Transaction<'_>,
    ws: &str,
    entity: &str,
    current: Vec<(String, Value)>,
    now: i64,
) -> R<usize> {
    use std::collections::HashMap;
    let mut on_feed: HashMap<String, Option<String>> = tx
        .prepare("SELECT entity_id, body FROM sync_change WHERE workspace_id = ?1 AND entity = ?2")?
        .query_map(params![ws, entity], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<R<_>>()?;
    let mut changed = 0;
    for (id, body) in current {
        let text = body.to_string();
        let same = matches!(on_feed.remove(&id), Some(Some(old)) if old == text);
        if !same {
            feed_put(tx, ws, entity, &id, Some(&body), None, now)?;
            changed += 1;
        }
    }
    // Left over: on the feed as present, but no longer a party / item (deleted, moved, or
    // the business switched company).
    for (id, body) in on_feed {
        if body.is_some() {
            feed_put(tx, ws, entity, &id, None, None, now)?;
            changed += 1;
        }
    }
    Ok(changed)
}

// ---------------------------------------------------------------------------------------
// Operations pushed from phones

#[derive(Debug, Deserialize, Clone)]
pub struct Op {
    pub op_id: String,
    pub entity: String,
    pub entity_id: String,
    /// create | update | delete
    pub kind: String,
    #[serde(default)]
    pub fields: Map<String, Value>,
    /// For update: the value of each changed field as the phone last saw it.
    #[serde(default)]
    pub base: Map<String, Value>,
    /// For delete: the record version the phone last saw.
    pub base_version: Option<i64>,
    /// When the change was made on the phone (ms).
    pub made_at: Option<i64>,
}

/// Who is pushing, and what they may do with visit notes.
pub struct Actor<'a> {
    pub ws: &'a str,
    pub user_id: &'a str,
    pub device_id: &'a str,
    pub can_create: bool,
    /// None: cannot edit. Some(true): any note. Some(false): only their own.
    pub edit_any: Option<bool>,
}

fn rejected(code: &str, message: &str) -> (String, Value) {
    (
        "rejected".into(),
        json!({ "status": "rejected", "error": code, "message": message }),
    )
}

/// Apply one operation exactly once. Returns the answer to send back; a repeat of an
/// operation already applied returns the stored answer with `"repeat": true`.
pub fn apply(tx: &Transaction<'_>, a: &Actor<'_>, op: &Op, now: i64) -> ApiResult<Value> {
    if op.op_id.is_empty()
        || op.op_id.len() > 64
        || op.entity_id.is_empty()
        || op.entity_id.len() > 64
    {
        return Err(ApiError::BadRequest(
            "each change needs an op_id and entity_id of 1 to 64 characters".into(),
        ));
    }
    let seen: Option<(String, String)> = tx
        .query_row(
            "SELECT device_id, result FROM sync_op WHERE workspace_id = ?1 AND op_id = ?2",
            params![a.ws, op.op_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((device, result)) = seen {
        if device != a.device_id {
            return Ok(
                json!({ "op_id": op.op_id, "status": "rejected", "error": "op_id_taken",
                "message": "another device already used this change ID" }),
            );
        }
        let mut v: Value = serde_json::from_str(&result)?;
        v["repeat"] = json!(true);
        return Ok(v);
    }
    let (status, mut result) = match op.entity.as_str() {
        ENTITY_VISIT => visit_note(tx, a, op, now)?,
        _ => rejected("unknown_entity", "phones cannot change this kind of record"),
    };
    result["op_id"] = json!(op.op_id);
    tx.execute(
        "INSERT INTO sync_op (workspace_id, op_id, device_id, user_id, entity, entity_id, kind, status, result, made_at, applied_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![a.ws, op.op_id, a.device_id, a.user_id, op.entity, op.entity_id, op.kind, status, result.to_string(), op.made_at, now],
    )?;
    Ok(result)
}

/// Fields a phone may set on a visit note.
const VISIT_FIELDS: &[&str] = &[
    "party_guid",
    "party_name",
    "note",
    "outcome",
    "visited_at",
    "lat",
    "lng",
    "photo_ids",
];

fn check_visit_field(
    tx: &Transaction<'_>,
    ws: &str,
    k: &str,
    v: &Value,
    now: i64,
) -> Result<(), String> {
    let text = |max: usize, required: bool| -> Result<(), String> {
        match v {
            Value::Null if !required => Ok(()),
            Value::String(s) if !s.trim().is_empty() && s.chars().count() <= max => Ok(()),
            Value::String(s) if s.trim().is_empty() && !required => Ok(()),
            _ => Err(format!(
                "{k} must be text of up to {max} characters{}",
                if required { " and not empty" } else { "" }
            )),
        }
    };
    match k {
        "party_name" => text(200, true),
        "note" => text(4000, true),
        "outcome" => text(200, false),
        "party_guid" => text(100, false),
        "visited_at" => match v.as_i64() {
            Some(t) if t > 1_577_836_800_000 && t <= now + 86_400_000 => Ok(()),
            _ => Err("visited_at must be a time (ms) after 2020 and not in the future".into()),
        },
        "lat" | "lng" => {
            let lim = if k == "lat" { 90.0 } else { 180.0 };
            match v {
                Value::Null => Ok(()),
                _ => match v.as_f64() {
                    Some(x) if x.abs() <= lim => Ok(()),
                    _ => Err(format!("{k} must be a number between -{lim} and {lim}")),
                },
            }
        }
        "photo_ids" => {
            let ids = v.as_array().ok_or("photo_ids must be a list")?;
            if ids.len() > 10 {
                return Err("a visit note can have up to 10 photos".into());
            }
            for id in ids {
                let id = id.as_str().ok_or("photo_ids must be a list of file IDs")?;
                let known: bool = tx
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM sync_file WHERE workspace_id = ?1 AND id = ?2)",
                        params![ws, id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if !known {
                    return Err(format!(
                        "photo {id} has not been announced; send the file first"
                    ));
                }
            }
            Ok(())
        }
        _ => Err(format!("{k} cannot be set on a visit note")),
    }
}

/// A visit note's phone-settable fields, its owner, version and whether it is deleted.
type VisitRow = (Map<String, Value>, String, i64, bool);

fn visit_row(tx: &Transaction<'_>, ws: &str, id: &str) -> R<Option<VisitRow>> {
    tx.query_row(
        "SELECT party_guid, party_name, note, outcome, visited_at, lat, lng, photo_ids, created_by, version, deleted
         FROM visit_note WHERE workspace_id = ?1 AND id = ?2",
        params![ws, id],
        |r| {
            let mut m = Map::new();
            m.insert("party_guid".into(), json!(r.get::<_, Option<String>>(0)?));
            m.insert("party_name".into(), json!(r.get::<_, String>(1)?));
            m.insert("note".into(), json!(r.get::<_, String>(2)?));
            m.insert("outcome".into(), json!(r.get::<_, Option<String>>(3)?));
            m.insert("visited_at".into(), json!(r.get::<_, i64>(4)?));
            m.insert("lat".into(), json!(r.get::<_, Option<f64>>(5)?));
            m.insert("lng".into(), json!(r.get::<_, Option<f64>>(6)?));
            let photos: String = r.get(7)?;
            m.insert("photo_ids".into(), serde_json::from_str(&photos).unwrap_or(json!([])));
            Ok((m, r.get(8)?, r.get(9)?, r.get::<_, bool>(10)?))
        },
    )
    .optional()
}

/// The phone's view of a visit note, as put on the feed.
pub fn visit_body(tx: &Transaction<'_>, ws: &str, id: &str) -> R<Option<(Value, String)>> {
    tx.query_row(
        "SELECT v.party_guid, v.party_name, v.note, v.outcome, v.visited_at, v.lat, v.lng, v.photo_ids, v.created_by,
                IFNULL(u.display_name, ''), v.created_at, v.updated_at, v.version, v.deleted
         FROM visit_note v LEFT JOIN app_user u ON u.id = v.created_by
         WHERE v.workspace_id = ?1 AND v.id = ?2",
        params![ws, id],
        |r| {
            let photos: String = r.get(7)?;
            let owner: String = r.get(8)?;
            Ok((
                json!({
                    "party_guid": r.get::<_, Option<String>>(0)?, "party_name": r.get::<_, String>(1)?,
                    "note": r.get::<_, String>(2)?, "outcome": r.get::<_, Option<String>>(3)?,
                    "visited_at": r.get::<_, i64>(4)?, "lat": r.get::<_, Option<f64>>(5)?, "lng": r.get::<_, Option<f64>>(6)?,
                    "photo_ids": serde_json::from_str::<Value>(&photos).unwrap_or(json!([])),
                    "created_by": owner, "created_by_name": r.get::<_, String>(9)?,
                    "created_at": r.get::<_, i64>(10)?, "updated_at": r.get::<_, i64>(11)?,
                    "version": r.get::<_, i64>(12)?, "deleted": r.get::<_, bool>(13)?,
                }),
                owner,
            ))
        },
    )
    .optional()
}

fn publish_visit(tx: &Transaction<'_>, ws: &str, id: &str, now: i64) -> R<()> {
    if let Some((body, owner)) = visit_body(tx, ws, id)? {
        if body["deleted"] == json!(true) {
            feed_put(tx, ws, ENTITY_VISIT, id, None, Some(&owner), now)?;
        } else {
            feed_put(tx, ws, ENTITY_VISIT, id, Some(&body), Some(&owner), now)?;
        }
    }
    Ok(())
}

fn sql_value(v: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as S;
    match v {
        Value::Null => S::Null,
        Value::Bool(b) => S::Integer(*b as i64),
        Value::Number(n) if n.is_i64() => S::Integer(n.as_i64().unwrap_or_default()),
        Value::Number(n) => S::Real(n.as_f64().unwrap_or_default()),
        Value::String(s) if s.trim().is_empty() => S::Null,
        Value::String(s) => S::Text(s.trim().to_string()),
        other => S::Text(other.to_string()),
    }
}

/// Text and numbers compared the way they are stored (empty text is no value).
fn same(a: &Value, b: &Value) -> bool {
    let norm = |v: &Value| match v {
        Value::String(s) if s.trim().is_empty() => Value::Null,
        Value::String(s) => Value::String(s.trim().to_string()),
        Value::Number(n) => json!(n.as_f64()),
        other => other.clone(),
    };
    norm(a) == norm(b)
}

fn visit_note(
    tx: &Transaction<'_>,
    a: &Actor<'_>,
    op: &Op,
    now: i64,
) -> ApiResult<(String, Value)> {
    let existing = visit_row(tx, a.ws, &op.entity_id)?;
    for (k, v) in &op.fields {
        if !VISIT_FIELDS.contains(&k.as_str()) {
            return Ok(rejected(
                "bad_field",
                &format!("{k} cannot be set on a visit note"),
            ));
        }
        if let Err(m) = check_visit_field(tx, a.ws, k, v, now) {
            return Ok(rejected("invalid", &m));
        }
    }
    match op.kind.as_str() {
        "create" => {
            if !a.can_create {
                return Ok(rejected(
                    "forbidden",
                    "you do not have permission to add visit notes",
                ));
            }
            if existing.is_some() {
                return Ok(rejected("exists", "a record with this ID already exists"));
            }
            for k in ["party_name", "note", "visited_at"] {
                if !op.fields.contains_key(k) {
                    return Ok(rejected("invalid", &format!("{k} is required")));
                }
            }
            let f = |k: &str| sql_value(op.fields.get(k).unwrap_or(&Value::Null));
            let photos = op
                .fields
                .get("photo_ids")
                .cloned()
                .unwrap_or(json!([]))
                .to_string();
            tx.execute(
                "INSERT INTO visit_note (workspace_id, id, party_guid, party_name, note, outcome, visited_at, lat, lng, photo_ids,
                    created_by, device_id, created_at, updated_at, updated_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?11)",
                params![a.ws, op.entity_id, f("party_guid"), f("party_name"), f("note"), f("outcome"), f("visited_at"),
                    f("lat"), f("lng"), photos, a.user_id, a.device_id, now],
            )?;
            publish_visit(tx, a.ws, &op.entity_id, now)?;
            Ok((
                "applied".into(),
                json!({ "status": "applied", "version": 1 }),
            ))
        }
        "update" | "delete" => {
            let Some((cur, owner, version, deleted)) = existing else {
                return Ok(rejected(
                    "not_found",
                    "this visit note is not on the server",
                ));
            };
            match a.edit_any {
                Some(true) => {}
                Some(false) if owner == a.user_id => {}
                _ => {
                    return Ok(rejected(
                        "forbidden",
                        "you can only change your own visit notes",
                    ));
                }
            }
            if op.kind == "delete" {
                if deleted {
                    return Ok((
                        "applied".into(),
                        json!({ "status": "applied", "version": version }),
                    ));
                }
                let mut conflicts = vec![];
                if op.base_version.is_some_and(|b| b < version) {
                    // Someone changed it after this phone last saw it. Delete as asked (the row
                    // is kept), but let a person see that newer changes went with it.
                    let id = new_id();
                    tx.execute(
                        "INSERT INTO sync_conflict (id, workspace_id, entity, entity_id, field, base_value, server_value, device_value,
                            op_id, device_id, user_id, owner_user_id, created_at)
                         VALUES (?1, ?2, ?3, ?4, '_deleted', ?5, ?6, 'deleted', ?7, ?8, ?9, ?10, ?11)",
                        params![id, a.ws, ENTITY_VISIT, op.entity_id, op.base_version.map(|b| format!("version {b}")),
                            format!("version {version}"), op.op_id, a.device_id, a.user_id, owner, now],
                    )?;
                    conflicts.push(json!({ "id": id, "field": "_deleted" }));
                }
                tx.execute(
                    "UPDATE visit_note SET deleted = 1, version = version + 1, updated_at = ?3, updated_by = ?4
                     WHERE workspace_id = ?1 AND id = ?2",
                    params![a.ws, op.entity_id, now, a.user_id],
                )?;
                publish_visit(tx, a.ws, &op.entity_id, now)?;
                let status = if conflicts.is_empty() {
                    "applied"
                } else {
                    "merged"
                };
                return Ok((
                    status.into(),
                    json!({ "status": status, "version": version + 1, "conflicts": conflicts }),
                ));
            }
            if deleted {
                return Ok(rejected("deleted", "this visit note was deleted"));
            }
            // Three-way merge, field by field.
            let mut apply: Vec<(&str, &Value)> = vec![];
            let mut conflicts = vec![];
            for (k, new) in &op.fields {
                let now_v = cur.get(k).unwrap_or(&Value::Null);
                let Some(base) = op.base.get(k) else {
                    return Ok(rejected(
                        "invalid",
                        &format!("base value for {k} is missing"),
                    ));
                };
                if same(now_v, new) {
                    continue;
                }
                if same(now_v, base) {
                    apply.push((k.as_str(), new));
                } else {
                    let id = new_id();
                    tx.execute(
                        "INSERT INTO sync_conflict (id, workspace_id, entity, entity_id, field, base_value, server_value, device_value,
                            op_id, device_id, user_id, owner_user_id, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![id, a.ws, ENTITY_VISIT, op.entity_id, k, base.to_string(), now_v.to_string(), new.to_string(),
                            op.op_id, a.device_id, a.user_id, owner, now],
                    )?;
                    conflicts.push(json!({ "id": id, "field": k }));
                }
            }
            let mut new_version = version;
            if !apply.is_empty() {
                set_visit_fields(tx, a.ws, &op.entity_id, &apply, a.user_id, now)?;
                new_version += 1;
            }
            publish_visit(tx, a.ws, &op.entity_id, now)?;
            let status = if conflicts.is_empty() {
                "applied"
            } else {
                "merged"
            };
            Ok((
                status.into(),
                json!({ "status": status, "version": new_version, "conflicts": conflicts }),
            ))
        }
        _ => Ok(rejected("invalid", "kind must be create, update or delete")),
    }
}

pub fn set_visit_fields(
    tx: &Transaction<'_>,
    ws: &str,
    id: &str,
    fields: &[(&str, &Value)],
    by: &str,
    now: i64,
) -> R<()> {
    for (k, v) in fields {
        // `k` comes from VISIT_FIELDS only, so it is safe to place in the statement.
        debug_assert!(VISIT_FIELDS.contains(k));
        let value = if *k == "photo_ids" {
            rusqlite::types::Value::Text(v.to_string())
        } else {
            sql_value(v)
        };
        tx.execute(
            &format!("UPDATE visit_note SET {k} = ?3 WHERE workspace_id = ?1 AND id = ?2"),
            params![ws, id, value],
        )?;
    }
    tx.execute(
        "UPDATE visit_note SET version = version + 1, updated_at = ?3, updated_by = ?4 WHERE workspace_id = ?1 AND id = ?2",
        params![ws, id, now, by],
    )?;
    Ok(())
}

/// Use the phone's value for a conflict (the server value stays when a person keeps it).
pub fn resolve_with_device(
    tx: &Transaction<'_>,
    ws: &str,
    conflict_id: &str,
    by: &str,
    now: i64,
) -> ApiResult<()> {
    let (entity, id, field, device_value): (String, String, String, Option<String>) = tx
        .query_row(
            "SELECT entity, entity_id, field, device_value FROM sync_conflict WHERE workspace_id = ?1 AND id = ?2",
            params![ws, conflict_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(ApiError::NotFound)?;
    if entity != ENTITY_VISIT {
        return Err(ApiError::BadRequest(
            "this conflict cannot be resolved here".into(),
        ));
    }
    if field == "_deleted" {
        // The phone deleted it; "use phone" keeps it deleted. Nothing to change.
        return Ok(());
    }
    if !VISIT_FIELDS.contains(&field.as_str()) {
        return Err(ApiError::BadRequest("unknown field".into()));
    }
    let v: Value = serde_json::from_str(device_value.as_deref().unwrap_or("null"))?;
    let k = VISIT_FIELDS
        .iter()
        .find(|f| **f == field)
        .copied()
        .unwrap_or_default();
    set_visit_fields(tx, ws, &id, &[(k, &v)], by, now)?;
    publish_visit(tx, ws, &id, now)?;
    Ok(())
}
