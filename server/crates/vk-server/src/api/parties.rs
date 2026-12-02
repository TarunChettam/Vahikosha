//! Parties: one profile for every customer, dealer, supplier, transporter and service partner.
//!
//! Parties are made automatically from the Tally debtor and creditor ledgers after each sync and
//! stay linked to their ledger (Tally owns the name, GSTIN, address and phone). Vahikosha adds
//! what Tally does not hold: contacts, roles, party group, territory, the people in charge and
//! notes. A party can also be made in Vahikosha; it gets a Tally ledger only when someone presses
//! "Push to Tally" for one of its entries (Phase 3b).
//!
//! Permissions: parties.view / create / edit, with scope (own = the person is its salesperson or
//! collector). Checked on the server for every call.

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;
use vk_store::ids::new_id;

use super::books::{self, PartyScope};
use super::clean_upper;
use crate::error::{ApiError, ApiResult};
use crate::perms::Scope;
use crate::state::AppState;
use crate::ws::WsCtx;

pub const ROLES: &[&str] = &["customer", "dealer", "supplier", "transporter", "service_partner"];

fn trimmed(v: &Option<String>, max: usize) -> ApiResult<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.chars().count() > max => Err(ApiError::BadRequest(format!("keep it under {max} characters"))),
        Some(s) => Ok(Some(s.to_string())),
    }
}

fn digits_ok(v: &Option<String>) -> bool {
    v.as_deref().is_none_or(|s| {
        let d: String = s.chars().filter(char::is_ascii_digit).collect();
        (6..=15).contains(&d.len()) && s.chars().all(|c| c.is_ascii_digit() || " +-()".contains(c))
    })
}

// ---------- making parties from Tally ----------

/// After a sync: names follow Tally, Vahikosha parties whose ledger now exists in Tally are
/// linked to it, and every debtor or creditor ledger without a party gets one. Runs inside the
/// sync's transaction. Returns how many parties were made.
pub fn refresh_from_tally(tx: &Transaction<'_>, ws: &str, now: i64) -> rusqlite::Result<usize> {
    tx.execute(
        "UPDATE party SET name = (SELECT l.name FROM tally_ledger l WHERE l.workspace_id = party.workspace_id AND l.guid = party.tally_ledger_guid),
                updated_at = ?2, version = version + 1
         WHERE workspace_id = ?1 AND tally_ledger_guid IS NOT NULL
           AND EXISTS (SELECT 1 FROM tally_ledger l WHERE l.workspace_id = party.workspace_id AND l.guid = party.tally_ledger_guid AND l.name <> party.name)",
        params![ws, now],
    )?;
    tx.execute(
        "UPDATE party SET tally_ledger_guid = (
                SELECT l.guid FROM tally_ledger l WHERE l.workspace_id = party.workspace_id AND l.name = party.name AND l.deleted_in_tally = 0
                   AND NOT EXISTS (SELECT 1 FROM party q WHERE q.workspace_id = l.workspace_id AND q.tally_ledger_guid = l.guid)),
                updated_at = ?2, version = version + 1
         WHERE workspace_id = ?1 AND tally_ledger_guid IS NULL AND archived_at IS NULL
           AND EXISTS (SELECT 1 FROM tally_ledger l WHERE l.workspace_id = party.workspace_id AND l.name = party.name AND l.deleted_in_tally = 0
                   AND NOT EXISTS (SELECT 1 FROM party q WHERE q.workspace_id = l.workspace_id AND q.tally_ledger_guid = l.guid))",
        params![ws, now],
    )?;
    let mut made = 0;
    for (reserved, role) in [("Sundry Debtors", "customer"), ("Sundry Creditors", "supplier")] {
        let sql = format!(
            "SELECT l.guid, l.name, l.parent FROM tally_ledger l
             WHERE l.workspace_id = ?1 AND l.deleted_in_tally = 0 AND l.name IN ({})
               AND NOT EXISTS (SELECT 1 FROM party p WHERE p.workspace_id = l.workspace_id AND p.tally_ledger_guid = l.guid)",
            books::ledgers_under(&[reserved])
        );
        let todo: Vec<(String, String, Option<String>)> = tx
            .prepare(&sql)?
            .query_map([ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (guid, name, parent) in todo {
            let id = new_id();
            tx.execute(
                "INSERT INTO party (id, workspace_id, name, source, tally_ledger_guid, tally_parent, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'tally', ?4, ?5, ?6, ?6)",
                params![id, ws, name, guid, parent, now],
            )?;
            tx.execute(
                "INSERT INTO party_role (workspace_id, party_id, role) VALUES (?1, ?2, ?3)",
                params![ws, id, role],
            )?;
            made += 1;
        }
    }
    Ok(made)
}

// ---------- reading ----------

const PARTY_COLS: &str = "p.id, p.name, p.source, p.tally_ledger_guid, l.name, l.parent, l.deleted_in_tally,
    COALESCE(l.gstin, p.gstin), COALESCE(l.state, p.state), COALESCE(l.address, p.address), COALESCE(l.pincode, p.pincode),
    COALESCE(l.mobile, l.phone, p.phone), COALESCE(l.email, p.email), p.pan, p.credit_days, p.credit_limit_paise,
    p.group_id, g.name, p.territory_id, t.name, p.branch_id, p.salesperson_id, us.display_name, p.collector_id, uc.display_name,
    p.notes, p.archived_at, p.created_at, p.updated_at, p.version, l.closing_paise, l.credit_period, p.tally_parent,
    (SELECT GROUP_CONCAT(role) FROM party_role r WHERE r.party_id = p.id)";

const PARTY_FROM: &str = "FROM party p
    LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
    LEFT JOIN party_group g ON g.id = p.group_id
    LEFT JOIN territory t ON t.id = p.territory_id
    LEFT JOIN app_user us ON us.id = p.salesperson_id
    LEFT JOIN app_user uc ON uc.id = p.collector_id";

fn party_json(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let roles: Option<String> = r.get(33)?;
    let mut roles: Vec<&str> = roles.as_deref().map(|s| s.split(',').collect()).unwrap_or_default();
    roles.sort_by_key(|x| ROLES.iter().position(|r| r == x));
    let guid: Option<String> = r.get(3)?;
    let ledger: Option<String> = r.get(4)?;
    let person = |id: Option<String>, name: Option<String>| id.map(|id| json!({ "id": id, "name": name }));
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "name": r.get::<_, String>(1)?,
        "source": r.get::<_, String>(2)?,
        "tally": {
            "linked": guid.is_some(),
            "found": ledger.is_some(),
            "ledger": ledger,
            "group": r.get::<_, Option<String>>(5)?,
            "deleted_in_tally": r.get::<_, Option<bool>>(6)?.unwrap_or(false),
            "closing_paise": r.get::<_, Option<i64>>(30)?,
            "credit_period": r.get::<_, Option<String>>(31)?,
            "parent_for_new": r.get::<_, Option<String>>(32)?,
        },
        "gstin": r.get::<_, Option<String>>(7)?,
        "state": r.get::<_, Option<String>>(8)?,
        "address": r.get::<_, Option<String>>(9)?,
        "pincode": r.get::<_, Option<String>>(10)?,
        "phone": r.get::<_, Option<String>>(11)?,
        "email": r.get::<_, Option<String>>(12)?,
        "pan": r.get::<_, Option<String>>(13)?,
        "credit_days": r.get::<_, Option<i64>>(14)?,
        "credit_limit_paise": r.get::<_, Option<i64>>(15)?,
        "group": r.get::<_, Option<String>>(16)?.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(17).ok().flatten() })),
        "territory": r.get::<_, Option<String>>(18)?.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(19).ok().flatten() })),
        "branch_id": r.get::<_, Option<String>>(20)?,
        "salesperson": person(r.get(21)?, r.get(22)?),
        "collector": person(r.get(23)?, r.get(24)?),
        "notes": r.get::<_, Option<String>>(25)?,
        "archived": r.get::<_, Option<i64>>(26)?.is_some(),
        "created_at": r.get::<_, i64>(27)?,
        "updated_at": r.get::<_, i64>(28)?,
        "version": r.get::<_, i64>(29)?,
        "roles": roles,
    }))
}

pub fn load_party(c: &Connection, ws: &str, id: &str, scope: &PartyScope) -> ApiResult<Value> {
    c.query_row(
        &format!("SELECT {PARTY_COLS} {PARTY_FROM} WHERE p.workspace_id = ?1 AND p.id = ?2 AND {}", scope.sql()),
        params![ws, id],
        party_json,
    )
    .optional()?
    .ok_or(ApiError::NotFound)
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    q: Option<String>,
    role: Option<String>,
    group_id: Option<String>,
    territory_id: Option<String>,
    person: Option<String>,
    /// "receivable" or "payable": only parties with something pending on that side.
    due: Option<String>,
    #[serde(default)]
    archived: bool,
    /// "name" (default) or "receivable" (largest first).
    sort: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub async fn list_parties(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            Ok(Json(s.store.read(|c| {
                let like = format!("%{}%", q.q.as_deref().unwrap_or("").trim().replace(['%', '_'], ""));
                let mut filter = format!(
                    "p.workspace_id = ?1 AND {} AND (p.archived_at IS NULL) <> ?2
                     AND (p.name LIKE ?3 OR IFNULL(COALESCE(l.gstin, p.gstin), '') LIKE ?3 OR IFNULL(COALESCE(l.mobile, l.phone, p.phone), '') LIKE ?3
                          OR EXISTS (SELECT 1 FROM party_contact pc WHERE pc.party_id = p.id AND pc.archived_at IS NULL AND (pc.name LIKE ?3 OR IFNULL(pc.mobile, '') LIKE ?3)))
                     AND (?4 = '' OR EXISTS (SELECT 1 FROM party_role r WHERE r.party_id = p.id AND r.role = ?4))
                     AND (?5 = '' OR p.group_id = ?5) AND (?6 = '' OR p.territory_id = ?6)
                     AND (?7 = '' OR p.collector_id = ?7 OR p.salesperson_id = ?7)",
                    scope.sql()
                );
                match q.due.as_deref() {
                    Some("receivable") => filter.push_str(" AND IFNULL(o.rec, 0) > 0"),
                    Some("payable") => filter.push_str(" AND IFNULL(o.pay, 0) > 0"),
                    _ => {}
                }
                let with = "WITH o AS (SELECT ledger, SUM(CASE WHEN pending_paise < 0 THEN -pending_paise ELSE 0 END) AS rec,
                                   SUM(CASE WHEN pending_paise > 0 THEN pending_paise ELSE 0 END) AS pay
                            FROM tally_outstanding WHERE workspace_id = ?1 GROUP BY ledger)";
                let order = if q.sort.as_deref() == Some("receivable") { "IFNULL(o.rec, 0) DESC, p.name COLLATE NOCASE" } else { "p.name COLLATE NOCASE" };
                let args = params![
                    ws, q.archived, like, q.role.clone().unwrap_or_default(), q.group_id.clone().unwrap_or_default(),
                    q.territory_id.clone().unwrap_or_default(), q.person.clone().unwrap_or_default(),
                    q.limit.unwrap_or(50).clamp(1, 500), q.offset.unwrap_or(0).max(0)
                ];
                let rows = c
                    .prepare(&format!(
                        "{with} SELECT {PARTY_COLS}, IFNULL(o.rec, 0), IFNULL(o.pay, 0) {PARTY_FROM} LEFT JOIN o ON o.ledger = l.name
                         WHERE {filter} ORDER BY {order} LIMIT ?8 OFFSET ?9"
                    ))?
                    .query_map(args, |r| {
                        let mut v = party_json(r)?;
                        v["receivable_paise"] = json!(r.get::<_, i64>(34)?);
                        v["payable_paise"] = json!(r.get::<_, i64>(35)?);
                        Ok(v)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let total: i64 = c.query_row(
                    &format!("{with} SELECT COUNT(*) {PARTY_FROM} LEFT JOIN o ON o.ledger = l.name WHERE {filter} AND ?8 > 0 AND ?9 >= 0"),
                    args,
                    |r| r.get(0),
                )?;
                Ok::<_, ApiError>(json!({ "parties": rows, "total": total }))
            })?))
        })
        .await
}

pub async fn get_party(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let money = ctx.perms.allows("receivables", "view");
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let mut p = load_party(c, &ws, &id, &scope)?;
                p["contacts"] = json!(contacts(c, &id)?);
                if money && let Some(ledger) = p["tally"]["ledger"].as_str().map(str::to_string) {
                    let today = books::india_today(now_ms());
                    let bills = books::open_bills(c, &ws, &scope, None, Some(&ledger), &today)?;
                    let (rec, pay): (Vec<_>, Vec<_>) = bills.iter().cloned().partition(|b| b.receivable);
                    p["receivable"] = books::ageing(&rec);
                    p["payable"] = books::ageing(&pay);
                }
                if money {
                    let (by_party, _) = super::money::received_not_in_tally(c, &ws)?;
                    p["received_not_in_tally_paise"] = json!(by_party.get(&id).copied().unwrap_or(0));
                }
                let open: (i64, i64, i64) = c.query_row(
                    "SELECT COUNT(*) FILTER (WHERE kind = 'promise' AND status = 'open'),
                            COUNT(*) FILTER (WHERE kind = 'dispute' AND status = 'open'),
                            COUNT(*) FILTER (WHERE kind IN ('call', 'visit', 'note') AND status = 'open' AND next_date IS NOT NULL)
                     FROM follow_up WHERE workspace_id = ?1 AND party_id = ?2",
                    params![ws, id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                p["open"] = json!({ "promises": open.0, "disputes": open.1, "follow_ups": open.2 });
                Ok(Json(p))
            })
        })
        .await
}

fn contacts(c: &Connection, party: &str) -> rusqlite::Result<Vec<Value>> {
    c.prepare(
        "SELECT id, name, designation, mobile, phone, email, whatsapp, is_primary FROM party_contact
         WHERE party_id = ?1 AND archived_at IS NULL ORDER BY is_primary DESC, name COLLATE NOCASE",
    )?
    .query_map([party], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "designation": r.get::<_, Option<String>>(2)?,
            "mobile": r.get::<_, Option<String>>(3)?, "phone": r.get::<_, Option<String>>(4)?, "email": r.get::<_, Option<String>>(5)?,
            "whatsapp": r.get::<_, bool>(6)?, "is_primary": r.get::<_, bool>(7)?,
        }))
    })?
    .collect()
}

// ---------- writing ----------

#[derive(Deserialize, Default)]
pub struct PartyInput {
    name: Option<String>,
    roles: Option<Vec<String>>,
    /// For a party made in Vahikosha: the Tally group its ledger will go under.
    tally_parent: Option<String>,
    gstin: Option<String>,
    pan: Option<String>,
    state: Option<String>,
    address: Option<String>,
    pincode: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    credit_days: Option<Option<i64>>,
    credit_limit_paise: Option<Option<i64>>,
    group_id: Option<Option<String>>,
    territory_id: Option<Option<String>>,
    salesperson_id: Option<Option<String>>,
    collector_id: Option<Option<String>>,
    notes: Option<String>,
    archived: Option<bool>,
    version: Option<i64>,
}

fn check_roles(roles: &[String]) -> ApiResult<()> {
    if roles.is_empty() || roles.iter().any(|r| !ROLES.contains(&r.as_str())) {
        return Err(ApiError::BadRequest("choose at least one role: customer, dealer, supplier, transporter or service partner".into()));
    }
    Ok(())
}

fn check_contact_fields(b: &PartyInput) -> ApiResult<()> {
    if let Some(g) = clean_upper(&b.gstin)
        && !super::valid_gstin(&g)
    {
        return Err(ApiError::BadRequest("GSTIN is not valid".into()));
    }
    if let Some(p) = clean_upper(&b.pan)
        && !super::valid_pan(&p)
    {
        return Err(ApiError::BadRequest("PAN is not valid".into()));
    }
    if !digits_ok(&b.phone) {
        return Err(ApiError::BadRequest("phone number is not valid".into()));
    }
    if b.email.as_deref().is_some_and(|e| !e.trim().is_empty() && !e.contains('@')) {
        return Err(ApiError::BadRequest("email is not valid".into()));
    }
    if b.pincode.as_deref().is_some_and(|p| !p.trim().is_empty() && !(p.trim().len() == 6 && p.trim().bytes().all(|c| c.is_ascii_digit()))) {
        return Err(ApiError::BadRequest("PIN code must be 6 digits".into()));
    }
    if let Some(Some(d)) = b.credit_days
        && !(0..=3650).contains(&d)
    {
        return Err(ApiError::BadRequest("credit days must be 0 to 3650".into()));
    }
    if let Some(Some(l)) = b.credit_limit_paise
        && l < 0
    {
        return Err(ApiError::BadRequest("credit limit cannot be negative".into()));
    }
    Ok(())
}

fn check_refs(c: &Connection, ws: &str, b: &PartyInput) -> ApiResult<()> {
    let exists = |sql: &str, id: &str| -> ApiResult<()> {
        let ok: bool = c.query_row(sql, params![ws, id], |r| r.get(0))?;
        if ok { Ok(()) } else { Err(ApiError::BadRequest("a chosen group, territory or person is not in this business".into())) }
    };
    if let Some(Some(g)) = &b.group_id {
        exists("SELECT EXISTS (SELECT 1 FROM party_group WHERE workspace_id = ?1 AND id = ?2 AND archived_at IS NULL)", g)?;
    }
    if let Some(Some(t)) = &b.territory_id {
        exists("SELECT EXISTS (SELECT 1 FROM territory WHERE workspace_id = ?1 AND id = ?2 AND archived_at IS NULL)", t)?;
    }
    for u in [&b.salesperson_id, &b.collector_id].into_iter().flatten().flatten() {
        exists("SELECT EXISTS (SELECT 1 FROM workspace_member WHERE workspace_id = ?1 AND user_id = ?2 AND status = 'active')", u)?;
    }
    Ok(())
}

fn name_taken(c: &Connection, ws: &str, name: &str, except: Option<&str>) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS (SELECT 1 FROM party WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND id <> ?3 AND archived_at IS NULL)
             OR EXISTS (SELECT 1 FROM tally_ledger WHERE workspace_id = ?1 AND name = ?2 COLLATE NOCASE AND deleted_in_tally = 0
                        AND NOT EXISTS (SELECT 1 FROM party p WHERE p.workspace_id = ?1 AND p.tally_ledger_guid = tally_ledger.guid AND p.id = ?3))",
        params![ws, name, except.unwrap_or("")],
        |r| r.get(0),
    )
}

/// Make a party in Vahikosha (it reaches Tally only through "Push to Tally").
pub async fn create_party(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<PartyInput>) -> ApiResult<Json<Value>> {
    let scope_kind = ctx.require("parties", "create")?;
    let name = trimmed(&b.name, 200)?.ok_or_else(|| ApiError::BadRequest("party name is required".into()))?;
    let roles = b.roles.clone().unwrap_or_else(|| vec!["customer".into()]);
    check_roles(&roles)?;
    check_contact_fields(&b)?;
    let full = scope_kind == Scope::Workspace;
    let parent = trimmed(&b.tally_parent, 100)?.unwrap_or_else(|| {
        if roles.iter().all(|r| r == "supplier" || r == "transporter") { "Sundry Creditors".into() } else { "Sundry Debtors".into() }
    });
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    state
        .db(move |s| {
            let id = s.store.write(|tx| {
                check_refs(tx, &ws, &b)?;
                if name_taken(tx, &ws, &name, None)? {
                    return Err(ApiError::Conflict(format!("a party or Tally ledger named \"{name}\" already exists")));
                }
                // Someone who sees only their own parties is put in charge of the new one.
                let (mut sp, mut col) = (b.salesperson_id.clone().flatten(), b.collector_id.clone().flatten());
                if !full {
                    sp = sp.filter(|u| *u == me);
                    col = col.filter(|u| *u == me);
                    if sp.is_none() && col.is_none() {
                        sp = Some(me.clone());
                    }
                }
                let (id, now) = (new_id(), now_ms());
                tx.execute(
                    "INSERT INTO party (id, workspace_id, name, source, tally_parent, gstin, pan, state, address, pincode, phone, email,
                        credit_days, credit_limit_paise, group_id, territory_id, salesperson_id, collector_id, notes,
                        created_at, created_by, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, 'vahikosha', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?19, ?20)",
                    params![
                        id, ws, name, parent, clean_upper(&b.gstin), clean_upper(&b.pan), trimmed(&b.state, 60)?, trimmed(&b.address, 500)?,
                        trimmed(&b.pincode, 6)?, trimmed(&b.phone, 20)?, trimmed(&b.email, 200)?, b.credit_days.flatten(),
                        b.credit_limit_paise.flatten(), b.group_id.clone().flatten(), b.territory_id.clone().flatten(), sp, col,
                        trimmed(&b.notes, 2000)?, now, me
                    ],
                )?;
                for r in &roles {
                    tx.execute("INSERT INTO party_role (workspace_id, party_id, role) VALUES (?1, ?2, ?3)", params![ws, id, r])?;
                }
                ctx.audit(tx, "party.created", "party", Some(&id), json!({ "name": name, "roles": roles }))?;
                Ok(id)
            })?;
            Ok(Json(s.store.read(|c| load_party(c, &ws, &id, &scope))?))
        })
        .await
}

/// Change a party. For a party linked to Tally, the name and the details Tally owns
/// (GSTIN, address, phone, email, state) are changed in Tally, not here.
pub async fn update_party(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Json(b): Json<PartyInput>,
) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("parties", "edit")?);
    let full = scope.scope == Scope::Workspace;
    check_contact_fields(&b)?;
    if let Some(r) = &b.roles {
        check_roles(r)?;
    }
    if !full && (b.salesperson_id.is_some() || b.collector_id.is_some() || b.archived.is_some()) {
        return Err(ApiError::Denied("parties_assign", "only someone who sees every party can change who is in charge or archive a party".into()));
    }
    let ws = ctx.workspace_id.clone();
    let view = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    state
        .db(move |s| {
            s.store.write(|tx| {
                let before = load_party(tx, &ws, &id, &scope)?;
                if let Some(v) = b.version
                    && before["version"].as_i64() != Some(v)
                {
                    return Err(ApiError::Conflict("someone else changed this party; reload and try again".into()));
                }
                let linked = before["tally"]["linked"].as_bool().unwrap_or(false);
                let tally_fields = b.name.is_some() || b.gstin.is_some() || b.address.is_some() || b.state.is_some()
                    || b.pincode.is_some() || b.phone.is_some() || b.email.is_some() || b.tally_parent.is_some();
                if linked && tally_fields {
                    return Err(ApiError::BadRequest(
                        "this party's name, GSTIN, address and phone come from Tally; change them in Tally and they follow here".into(),
                    ));
                }
                check_refs(tx, &ws, &b)?;
                let mut sets: Vec<(&str, rusqlite::types::Value)> = Vec::new();
                use rusqlite::types::Value as V;
                let opt = |v: Option<String>| v.map(V::Text).unwrap_or(V::Null);
                if let Some(n) = &b.name {
                    let n = trimmed(&Some(n.clone()), 200)?.ok_or_else(|| ApiError::BadRequest("party name is required".into()))?;
                    if name_taken(tx, &ws, &n, Some(&id))? {
                        return Err(ApiError::Conflict(format!("a party or Tally ledger named \"{n}\" already exists")));
                    }
                    sets.push(("name", V::Text(n)));
                }
                if b.tally_parent.is_some() { sets.push(("tally_parent", opt(trimmed(&b.tally_parent, 100)?))); }
                if b.gstin.is_some() { sets.push(("gstin", opt(clean_upper(&b.gstin)))); }
                if b.pan.is_some() { sets.push(("pan", opt(clean_upper(&b.pan)))); }
                if b.state.is_some() { sets.push(("state", opt(trimmed(&b.state, 60)?))); }
                if b.address.is_some() { sets.push(("address", opt(trimmed(&b.address, 500)?))); }
                if b.pincode.is_some() { sets.push(("pincode", opt(trimmed(&b.pincode, 6)?))); }
                if b.phone.is_some() { sets.push(("phone", opt(trimmed(&b.phone, 20)?))); }
                if b.email.is_some() { sets.push(("email", opt(trimmed(&b.email, 200)?))); }
                if b.notes.is_some() { sets.push(("notes", opt(trimmed(&b.notes, 2000)?))); }
                if let Some(v) = b.credit_days { sets.push(("credit_days", v.map(V::Integer).unwrap_or(V::Null))); }
                if let Some(v) = b.credit_limit_paise { sets.push(("credit_limit_paise", v.map(V::Integer).unwrap_or(V::Null))); }
                if let Some(v) = &b.group_id { sets.push(("group_id", opt(v.clone()))); }
                if let Some(v) = &b.territory_id { sets.push(("territory_id", opt(v.clone()))); }
                if let Some(v) = &b.salesperson_id { sets.push(("salesperson_id", opt(v.clone()))); }
                if let Some(v) = &b.collector_id { sets.push(("collector_id", opt(v.clone()))); }
                if let Some(a) = b.archived { sets.push(("archived_at", if a { V::Integer(now_ms()) } else { V::Null })); }
                let now = now_ms();
                let mut sql = String::from("UPDATE party SET updated_at = ?1, updated_by = ?2, version = version + 1");
                let mut vals: Vec<V> = vec![V::Integer(now), V::Text(ctx.auth.user_id.clone())];
                for (col, v) in &sets {
                    vals.push(v.clone());
                    sql.push_str(&format!(", {col} = ?{}", vals.len()));
                }
                vals.push(V::Text(ws.clone()));
                vals.push(V::Text(id.clone()));
                sql.push_str(&format!(" WHERE workspace_id = ?{} AND id = ?{}", vals.len() - 1, vals.len()));
                tx.execute(&sql, rusqlite::params_from_iter(vals))?;
                if let Some(roles) = &b.roles {
                    tx.execute("DELETE FROM party_role WHERE party_id = ?1", [&id])?;
                    for r in roles {
                        tx.execute("INSERT INTO party_role (workspace_id, party_id, role) VALUES (?1, ?2, ?3)", params![ws, id, r])?;
                    }
                }
                let changed: Vec<&str> = sets.iter().map(|(c, _)| *c).chain(b.roles.as_ref().map(|_| "roles")).collect();
                ctx.audit(tx, "party.updated", "party", Some(&id), json!({ "changed": changed }))?;
                Ok::<_, ApiError>(())
            })?;
            Ok(Json(s.store.read(|c| load_party(c, &ws, &id, &view))?))
        })
        .await
}

#[derive(Deserialize)]
pub struct ContactInput {
    name: Option<String>,
    designation: Option<String>,
    mobile: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    whatsapp: Option<bool>,
    is_primary: Option<bool>,
    archived: Option<bool>,
}

pub async fn add_contact(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, party)): Path<(String, String)>,
    Json(b): Json<ContactInput>,
) -> ApiResult<Json<Value>> {
    save_contact(state, ctx, party, None, b).await
}

pub async fn update_contact(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, party, cid)): Path<(String, String, String)>,
    Json(b): Json<ContactInput>,
) -> ApiResult<Json<Value>> {
    save_contact(state, ctx, party, Some(cid), b).await
}

async fn save_contact(state: AppState, ctx: WsCtx, party: String, cid: Option<String>, b: ContactInput) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("parties", "edit")?);
    if !digits_ok(&b.mobile) || !digits_ok(&b.phone) {
        return Err(ApiError::BadRequest("phone number is not valid".into()));
    }
    if b.email.as_deref().is_some_and(|e| !e.trim().is_empty() && !e.contains('@')) {
        return Err(ApiError::BadRequest("email is not valid".into()));
    }
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                if !scope.allows_party(tx, &ws, &party)? {
                    return Err(ApiError::NotFound);
                }
                let now = now_ms();
                let id = match &cid {
                    None => {
                        let name = trimmed(&b.name, 100)?.ok_or_else(|| ApiError::BadRequest("contact name is required".into()))?;
                        let id = new_id();
                        tx.execute(
                            "INSERT INTO party_contact (id, workspace_id, party_id, name, designation, mobile, phone, email, whatsapp, is_primary, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                            params![id, ws, party, name, trimmed(&b.designation, 100)?, trimmed(&b.mobile, 20)?, trimmed(&b.phone, 20)?,
                                    trimmed(&b.email, 200)?, b.whatsapp.unwrap_or(true), b.is_primary.unwrap_or(false), now],
                        )?;
                        id
                    }
                    Some(cid) => {
                        let n = tx.execute(
                            "UPDATE party_contact SET name = COALESCE(?4, name), designation = CASE WHEN ?5 THEN ?6 ELSE designation END,
                                mobile = CASE WHEN ?7 THEN ?8 ELSE mobile END, phone = CASE WHEN ?9 THEN ?10 ELSE phone END,
                                email = CASE WHEN ?11 THEN ?12 ELSE email END, whatsapp = COALESCE(?13, whatsapp),
                                is_primary = COALESCE(?14, is_primary),
                                archived_at = CASE WHEN ?15 IS NULL THEN archived_at WHEN ?15 THEN ?16 ELSE NULL END, updated_at = ?16
                             WHERE id = ?1 AND workspace_id = ?2 AND party_id = ?3",
                            params![cid, ws, party, trimmed(&b.name, 100)?, b.designation.is_some(), trimmed(&b.designation, 100)?,
                                    b.mobile.is_some(), trimmed(&b.mobile, 20)?, b.phone.is_some(), trimmed(&b.phone, 20)?,
                                    b.email.is_some(), trimmed(&b.email, 200)?, b.whatsapp, b.is_primary, b.archived, now],
                        )?;
                        if n == 0 {
                            return Err(ApiError::NotFound);
                        }
                        cid.clone()
                    }
                };
                if b.is_primary == Some(true) {
                    tx.execute("UPDATE party_contact SET is_primary = 0 WHERE party_id = ?1 AND id <> ?2", params![party, id])?;
                }
                ctx.audit(tx, if cid.is_some() { "party.contact_updated" } else { "party.contact_added" }, "party", Some(&party), json!({ "contact": id }))?;
                Ok(Json(json!({ "contacts": contacts(tx, &party)? })))
            })
        })
        .await
}

// ---------- groups, territories, people, search ----------

pub async fn list_lists(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("parties", "view")?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let list = |table: &str| -> rusqlite::Result<Vec<Value>> {
                    c.prepare(&format!(
                        "SELECT x.id, x.name, (SELECT COUNT(*) FROM party p WHERE p.{col} = x.id AND p.archived_at IS NULL)
                         FROM {table} x WHERE x.workspace_id = ?1 AND x.archived_at IS NULL ORDER BY x.name COLLATE NOCASE",
                        col = if table == "party_group" { "group_id" } else { "territory_id" }
                    ))?
                    .query_map([&ws], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "parties": r.get::<_, i64>(2)? })))?
                    .collect()
                };
                let people: Vec<Value> = c
                    .prepare(
                        "SELECT u.id, u.display_name, r.code, r.name FROM workspace_member m JOIN app_user u ON u.id = m.user_id
                         JOIN role r ON r.id = m.role_id WHERE m.workspace_id = ?1 AND m.status = 'active' AND r.code <> 'support'
                         ORDER BY u.display_name COLLATE NOCASE",
                    )?
                    .query_map([&ws], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "role_code": r.get::<_, String>(2)?, "role": r.get::<_, String>(3)? }))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(Json(json!({ "groups": list("party_group")?, "territories": list("territory")?, "people": people })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct NameInput {
    name: String,
    #[serde(default)]
    archived: bool,
}

pub async fn create_group(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<NameInput>) -> ApiResult<Json<Value>> {
    add_list_item(state, ctx, "party_group", b).await
}

pub async fn create_territory(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<NameInput>) -> ApiResult<Json<Value>> {
    add_list_item(state, ctx, "territory", b).await
}

async fn add_list_item(state: AppState, ctx: WsCtx, table: &'static str, b: NameInput) -> ApiResult<Json<Value>> {
    if ctx.require("parties", "edit")? != Scope::Workspace {
        return Err(ApiError::Forbidden);
    }
    let name = trimmed(&Some(b.name.clone()), 100)?.ok_or_else(|| ApiError::BadRequest("name is required".into()))?;
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.write(|tx| {
                let id = new_id();
                tx.execute(
                    &format!("INSERT INTO {table} (id, workspace_id, name, created_at) VALUES (?1, ?2, ?3, ?4)"),
                    params![id, ws, name, now_ms()],
                )
                .map_err(|e| match ApiError::from(e) {
                    ApiError::Conflict(_) => ApiError::Conflict(format!("\"{name}\" already exists")),
                    o => o,
                })?;
                if b.archived {
                    tx.execute(&format!("UPDATE {table} SET archived_at = ?2 WHERE id = ?1"), params![id, now_ms()])?;
                }
                ctx.audit(tx, if table == "territory" { "territory.created" } else { "party_group.created" }, table, Some(&id), json!({ "name": name }))?;
                Ok(Json(json!({ "id": id, "name": name })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
}

/// The top bar's search (Ctrl K): parties by name, GSTIN, phone or contact.
pub async fn search(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<SearchQuery>) -> ApiResult<Json<Value>> {
    let products = ctx.perms.allows("inventory", "view");
    let term = q.q.trim().replace(['%', '_'], "");
    if term.chars().count() < 2 {
        return Ok(Json(json!({ "parties": [], "products": [] })));
    }
    let Ok(sc) = ctx.require("parties", "view") else {
        if !products {
            return Ok(Json(json!({ "parties": [], "products": [] })));
        }
        let ws = ctx.workspace_id.clone();
        return state
            .db(move |s| s.store.read(|c| Ok(Json(json!({ "parties": [], "products": super::products::search(c, &ws, &term)? })))))
            .await;
    };
    let scope = PartyScope::new(&ctx, sc);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let rows: Vec<Value> = c
                    .prepare(&format!(
                        "SELECT p.id, p.name, COALESCE(l.mobile, l.phone, p.phone), COALESCE(l.gstin, p.gstin),
                                (SELECT GROUP_CONCAT(role) FROM party_role r WHERE r.party_id = p.id)
                         FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
                         WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {}
                           AND (p.name LIKE ?2 OR IFNULL(COALESCE(l.gstin, p.gstin), '') LIKE ?2 OR IFNULL(COALESCE(l.mobile, l.phone, p.phone), '') LIKE ?2
                                OR EXISTS (SELECT 1 FROM party_contact pc WHERE pc.party_id = p.id AND pc.archived_at IS NULL AND (pc.name LIKE ?2 OR IFNULL(pc.mobile, '') LIKE ?2)))
                         ORDER BY (p.name LIKE ?3) DESC, p.name COLLATE NOCASE LIMIT 8",
                        scope.sql()
                    ))?
                    .query_map(params![ws, format!("%{term}%"), format!("{term}%")], |r| {
                        Ok(json!({
                            "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "phone": r.get::<_, Option<String>>(2)?,
                            "gstin": r.get::<_, Option<String>>(3)?, "roles": r.get::<_, Option<String>>(4)?.unwrap_or_default().split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
                        }))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let found = if products { super::products::search(c, &ws, &term)? } else { Vec::new() };
                Ok(Json(json!({ "parties": rows, "products": found })))
            })
        })
        .await
}

// ---------- the party's bills, ledger and activity ----------

fn party_ledger_name(c: &Connection, ws: &str, id: &str, scope: &PartyScope) -> ApiResult<Option<String>> {
    let p = load_party(c, ws, id, scope)?;
    Ok(p["tally"]["ledger"].as_str().map(str::to_string))
}

pub async fn party_bills(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ctx.require("receivables", "view")?;
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let Some(ledger) = party_ledger_name(c, &ws, &id, &scope)? else {
                    return Ok(Json(json!({ "bills": [], "linked": false })));
                };
                let today = books::india_today(now_ms());
                let bills = books::open_bills(c, &ws, &scope, None, Some(&ledger), &today)?;
                let (_, by_bill) = super::money::received_not_in_tally(c, &ws)?;
                let rows: Vec<Value> = bills
                    .iter()
                    .map(|b| {
                        let mut v = b.json();
                        v["received_not_in_tally_paise"] = json!(by_bill.get(&(id.clone(), b.bill.clone())).copied().unwrap_or(0));
                        v
                    })
                    .collect();
                Ok(Json(json!({ "bills": rows, "linked": true })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct LedgerQuery {
    from: Option<String>,
    to: Option<String>,
}

/// The party's ledger account from the Tally copy, with a running balance (Tally's sign:
/// negative = debit = the party owes).
pub async fn party_ledger(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    Query(q): Query<LedgerQuery>,
) -> ApiResult<Json<Value>> {
    ctx.require("receivables", "view")?;
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let Some(ledger) = party_ledger_name(c, &ws, &id, &scope)? else {
                    return Ok(Json(json!({ "lines": [], "linked": false })));
                };
                let from = q.from.filter(|d| books::valid_date(d)).unwrap_or_else(|| "0000-01-01".into());
                let to = q.to.filter(|d| books::valid_date(d)).unwrap_or_else(|| "9999-12-31".into());
                let opening: i64 = c.query_row(
                    "SELECT IFNULL((SELECT opening_paise FROM tally_ledger WHERE workspace_id = ?1 AND name = ?2 AND deleted_in_tally = 0), 0)
                          + IFNULL((SELECT SUM(l.amount_paise) FROM tally_voucher_ledger l JOIN tally_voucher v ON v.workspace_id = l.workspace_id AND v.guid = l.voucher_guid
                                    WHERE l.workspace_id = ?1 AND l.ledger = ?2 AND v.vdate < ?3 AND v.deleted_in_tally = 0 AND v.is_cancelled = 0 AND v.is_optional = 0), 0)",
                    params![ws, ledger, from],
                    |r| r.get(0),
                )?;
                let mut running = opening;
                let mut lines = Vec::new();
                let mut st = c.prepare(
                    "SELECT v.guid, v.vdate, v.voucher_type, v.number, v.narration, SUM(l.amount_paise)
                     FROM tally_voucher_ledger l JOIN tally_voucher v ON v.workspace_id = l.workspace_id AND v.guid = l.voucher_guid
                     WHERE l.workspace_id = ?1 AND l.ledger = ?2 AND v.vdate BETWEEN ?3 AND ?4 AND v.deleted_in_tally = 0
                       AND v.is_cancelled = 0 AND v.is_optional = 0
                     GROUP BY v.guid ORDER BY v.vdate, v.master_id LIMIT 2000",
                )?;
                let rows = st.query_map(params![ws, ledger, from, to], |r| {
                    Ok((
                        r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?, r.get::<_, Option<String>>(4)?, r.get::<_, i64>(5)?,
                    ))
                })?;
                for row in rows {
                    let (guid, date, vtype, number, narration, amt) = row?;
                    running += amt;
                    lines.push(json!({
                        "guid": guid, "date": date, "voucher_type": vtype, "number": number, "narration": narration,
                        "amount_paise": amt, "balance_paise": running,
                    }));
                }
                Ok(Json(json!({ "ledger": ledger, "opening_paise": opening, "closing_paise": running, "lines": lines, "linked": true })))
            })
        })
        .await
}

/// Everything that happened with a party, newest first: follow-ups and Tally vouchers.
pub async fn party_activity(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let money = ctx.perms.allows("receivables", "view");
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let ledger = party_ledger_name(c, &ws, &id, &scope)?;
                let mut items: Vec<(i64, Value)> = Vec::new();
                let mut st = c.prepare(
                    "SELECT f.id, f.kind, f.note, f.status, f.created_at, u.display_name, f.promise_paise, f.promise_date, f.bill_name
                     FROM follow_up f JOIN app_user u ON u.id = f.created_by
                     WHERE f.workspace_id = ?1 AND f.party_id = ?2 ORDER BY f.created_at DESC LIMIT 100",
                )?;
                for r in st.query_map(params![ws, id], |r| {
                    Ok((r.get::<_, i64>(4)?, json!({
                        "type": "follow_up", "id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "note": r.get::<_, Option<String>>(2)?,
                        "status": r.get::<_, String>(3)?, "at": r.get::<_, i64>(4)?, "by": r.get::<_, String>(5)?,
                        "promise_paise": r.get::<_, Option<i64>>(6)?, "promise_date": r.get::<_, Option<String>>(7)?, "bill": r.get::<_, Option<String>>(8)?,
                    })))
                })? {
                    items.push(r?);
                }
                if money && let Some(l) = ledger {
                    let mut st = c.prepare(
                        "SELECT v.guid, v.vdate, v.voucher_type, v.number, SUM(x.amount_paise) FROM tally_voucher_ledger x
                         JOIN tally_voucher v ON v.workspace_id = x.workspace_id AND v.guid = x.voucher_guid
                         WHERE x.workspace_id = ?1 AND x.ledger = ?2 AND v.deleted_in_tally = 0 AND v.is_cancelled = 0
                         GROUP BY v.guid ORDER BY v.vdate DESC, v.master_id DESC LIMIT 50",
                    )?;
                    for r in st.query_map(params![ws, l], |r| {
                        let date: String = r.get(1)?;
                        Ok((date.clone(), json!({
                            "type": "tally_voucher", "guid": r.get::<_, String>(0)?, "date": date, "voucher_type": r.get::<_, String>(2)?,
                            "number": r.get::<_, Option<String>>(3)?, "amount_paise": r.get::<_, i64>(4)?,
                        })))
                    })? {
                        let (date, v) = r?;
                        // Place a voucher at midday of its date (India) so it sorts among the day's notes.
                        let at = books::parse_date(&date)
                            .map(|d| d.midnight().assume_utc().unix_timestamp() * 1000 + (12 * 3600 - 19800) * 1000)
                            .unwrap_or(0);
                        items.push((at, v));
                    }
                }
                items.sort_by_key(|x| std::cmp::Reverse(x.0));
                items.truncate(100);
                Ok(Json(json!({ "items": items.into_iter().map(|(_, v)| v).collect::<Vec<_>>() })))
            })
        })
        .await
}

/// Ledger names a person may see (for filtering Tally figures to their parties).
pub fn ledger_names(c: &Connection, ws: &str, scope: &PartyScope) -> rusqlite::Result<HashSet<String>> {
    Ok(books::parties_by_ledger(c, ws, scope)?.into_keys().collect())
}
