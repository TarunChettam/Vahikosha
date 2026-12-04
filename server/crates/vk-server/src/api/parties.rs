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
    // An empty box means "no number".
    v.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none_or(|s| {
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
    (SELECT GROUP_CONCAT(role) FROM party_role r WHERE r.party_id = p.id),
    p.code, l.alias, p.route_code, p.city, p.ledger_wanted_at";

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
        // The party code: Vahikosha's, or the alias Tally has for the ledger.
        "code": r.get::<_, Option<String>>(34)?.or(r.get::<_, Option<String>>(35)?),
        "code_in_tally": r.get::<_, Option<String>>(35)?,
        "route_code": r.get::<_, Option<String>>(36)?,
        "city": r.get::<_, Option<String>>(37)?,
        "ledger_waiting": r.get::<_, Option<i64>>(38)?.is_some(),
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
                          OR IFNULL(COALESCE(p.code, l.alias), '') LIKE ?3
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
                        v["receivable_paise"] = json!(r.get::<_, i64>(39)?);
                        v["payable_paise"] = json!(r.get::<_, i64>(40)?);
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
    /// Party code (route code, city, running number), sent to Tally as the ledger's alias.
    /// An empty string clears it.
    code: Option<String>,
    route_code: Option<String>,
    city: Option<String>,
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
                let code = clean_code(&b.code)?;
                if let Some(code) = &code {
                    check_code_free(tx, &ctx, code, &[])?;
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
                tx.execute(
                    "UPDATE party SET code = ?3, route_code = ?4, city = ?5 WHERE workspace_id = ?1 AND id = ?2",
                    params![ws, id, code, code_part(&b.route_code), trimmed(&b.city, 60)?],
                )?;
                ctx.audit(tx, "party.created", "party", Some(&id), json!({ "name": name, "roles": roles, "code": code }))?;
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
                if b.code.is_some() {
                    let code = clean_code(&b.code)?;
                    if let Some(c) = &code {
                        check_code_free(tx, &ctx, c, std::slice::from_ref(&id))?;
                    }
                    sets.push(("code", opt(code)));
                }
                if b.route_code.is_some() { sets.push(("route_code", opt(code_part(&b.route_code)))); }
                if b.city.is_some() { sets.push(("city", opt(trimmed(&b.city, 60)?))); }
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
                                OR IFNULL(COALESCE(p.code, l.alias), '') LIKE ?2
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

// ---------- party codes, and creating a party in several companies ----------
//
// Tarun, 3 Dec 2026: a party code is made of the route code, the city and a running number
// (R1-MYSURU-001). It goes to Tally as the ledger's alias, on a press of Push to Tally only. A
// new party can be made in any of the person's companies at once (none ticked at first), and its
// ledger created in each; when the Owner or an Accountant ticks "Create ledger in Tally" that
// counts as their press, otherwise the ledger waits for them.

/// One part of a code: upper case letters and digits only.
pub fn code_part(v: &Option<String>) -> Option<String> {
    let s: String = v.as_deref().unwrap_or("").chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_uppercase();
    (!s.is_empty()).then_some(s)
}

/// A code as typed: trimmed, upper case, spaces turned into dashes. Letters, digits, - and / only.
pub fn clean_code(v: &Option<String>) -> ApiResult<Option<String>> {
    let Some(raw) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    let s: String = raw.split_whitespace().collect::<Vec<_>>().join("-").to_uppercase();
    if s.chars().count() > 30 || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '/') {
        return Err(ApiError::BadRequest("a party code may have letters, digits, - and / only (up to 30)".into()));
    }
    Ok(Some(s))
}

/// The next free code for a route and city across every company of the organisation:
/// ROUTE-CITY-001, then 002... (CITY-001 when there is no route code).
pub fn next_code(c: &Connection, org: &str, route: Option<&str>, city: Option<&str>) -> rusqlite::Result<String> {
    let prefix: String = [route, city].into_iter().flatten().filter(|p| !p.is_empty()).map(|p| format!("{p}-")).collect();
    let used: Vec<String> = c
        .prepare(
            "SELECT p.code FROM party p JOIN workspace w ON w.id = p.workspace_id WHERE w.organisation_id = ?1 AND p.code LIKE ?2 || '%'
             UNION SELECT l.alias FROM tally_ledger l JOIN workspace w ON w.id = l.workspace_id WHERE w.organisation_id = ?1 AND l.alias LIKE ?2 || '%'",
        )?
        .query_map(params![org, prefix], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let top = used
        .iter()
        .filter_map(|u| u.get(prefix.len()..).filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())))
        .filter_map(|n| n.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    Ok(format!("{prefix}{:03}", top + 1))
}

fn org_of(c: &Connection, ws: &str) -> rusqlite::Result<String> {
    c.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [ws], |r| r.get(0))
}

/// Two different parties never share a code. The same party in another company (linked in All
/// companies) may, and should, carry the same code. `me`: the party (or new copies) being saved.
pub fn check_code_free(c: &Connection, ctx: &WsCtx, code: &str, me: &[String]) -> ApiResult<()> {
    let org = org_of(c, &ctx.workspace_id)?;
    let others: Vec<(String, String, String)> = c
        .prepare(
            "SELECT p.workspace_id, p.id, p.name FROM party p JOIN workspace w ON w.id = p.workspace_id
             LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
             WHERE w.organisation_id = ?1 AND p.archived_at IS NULL AND COALESCE(p.code, l.alias) = ?2 COLLATE NOCASE",
        )?
        .query_map(params![org, code], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let others: Vec<_> = others.into_iter().filter(|o| !me.contains(&o.1)).collect();
    if others.is_empty() {
        return Ok(());
    }
    let (_, all) = super::companies::companies(c, ctx)?;
    let links = super::companies::party_links_all(c, &org, &all)?;
    let groups: HashSet<usize> = me.iter().filter_map(|id| links.find(id)).map(|i| links.group[i]).collect();
    for (ws, id, name) in others {
        let same = links.find(&id).is_some_and(|i| groups.contains(&links.group[i]) && !me.iter().any(|m| links.find(m).is_some_and(|j| links.recs[j].company == links.recs[i].company)));
        if !same {
            let co = all.iter().find(|c| c.ctx.workspace_id == ws);
            return Err(ApiError::Conflict(match co {
                Some(co) => format!("the code {code} is already used by {name} in {}", co.name),
                None => format!("the code {code} is already used by another party"),
            }));
        }
    }
    Ok(())
}

/// Pushing is on and a Tally company is chosen for this business; returns the company's name.
fn push_ready(c: &Connection, ws: &str) -> ApiResult<String> {
    let link = crate::tally::load_link(c, ws)?;
    let l = crate::tally::ensure_configured(link.as_ref())?;
    let on: bool = c.query_row("SELECT push_enabled FROM tally_link WHERE workspace_id = ?1", [ws], |r| r.get(0))?;
    if !on {
        return Err(ApiError::Denied("tally_push_off", "Push to Tally is switched off for this business".into()));
    }
    Ok(l.company_name.clone().unwrap_or_default())
}

/// A party code made by Vahikosha (ROUTE-CITY-001): letters and digits in parts joined by '-',
/// ending in a number. Only such an alias is taken to be the old code when a new one is sent.
fn looks_like_code(a: &str) -> bool {
    let parts: Vec<&str> = a.split('-').collect();
    parts.len() >= 2
        && parts.last().is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '/'))
}

/// Queue "create this party's ledger in Tally", with its code as the alias. This is a press of
/// Push to Tally: callers check tally.approve. Returns the push ID.
pub fn queue_ledger(tx: &Transaction<'_>, ctx: &WsCtx, pid: &str, company: &str, default_parent: &str) -> ApiResult<String> {
    let ws = &ctx.workspace_id;
    #[allow(clippy::type_complexity)]
    let (name, parent, gstin, state, address, pincode, phone, email, days, code): (
        String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>, Option<String>,
    ) = tx.query_row(
        "SELECT name, tally_parent, gstin, state, address, pincode, phone, email, credit_days, code FROM party WHERE id = ?1 AND workspace_id = ?2",
        params![pid, ws],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)),
    )?;
    let draft = vk_tally::push::LedgerDraft {
        name: name.clone(),
        parent: parent.unwrap_or_else(|| default_parent.to_string()),
        gstin, state, address, pincode, mobile: phone, email, credit_days: days, alias: code,
    };
    let (lid, now) = (new_id(), now_ms());
    tx.execute(
        "INSERT INTO tally_push (id, workspace_id, entry_type, entry_id, remote_id, xml, status, requested_by, requested_at, kind, lookup_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7, ?8, 'ledger', ?9)",
        params![lid, ws, super::money::LEDGER_TYPE, pid, format!("vahikosha-ledger-{lid}"), vk_tally::push::ledger_import(company, &draft), ctx.auth.user_id, now, name],
    )
    .map_err(|e| match ApiError::from(e) {
        ApiError::Conflict(_) => ApiError::Conflict("this party's ledger is already on its way to Tally".into()),
        other => other,
    })?;
    tx.execute("UPDATE party SET ledger_wanted_at = NULL, ledger_wanted_by = NULL WHERE id = ?1 AND workspace_id = ?2", params![pid, ws])?;
    ctx.audit(tx, "tally.ledger_push_requested", "party", Some(pid), json!({ "name": name, "parent": draft.parent, "alias": draft.alias }))?;
    Ok(lid)
}

#[derive(Deserialize)]
pub struct CodeQ {
    route: Option<String>,
    city: Option<String>,
}

/// The next free code for this route and city.
pub async fn suggest_code(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<CodeQ>) -> ApiResult<Json<Value>> {
    ctx.require("parties", "view")?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let org = org_of(c, &ctx.workspace_id)?;
                let code = next_code(c, &org, code_part(&q.route).as_deref(), code_part(&q.city).as_deref())?;
                Ok::<_, ApiError>(Json(json!({ "code": code })))
            })
        })
        .await
}

/// What a press of Push to Tally does for one party in one company.
enum LedgerStep {
    /// No ledger in Tally yet: create it (with the code as alias).
    Create { company: String, parent: String },
    /// The ledger exists: write the party code as its alias.
    Code { company: String, ledger: String, code: String, alias: Option<String>, keep: Vec<String> },
    /// Nothing to send (already in Tally with this code, or no code to send).
    Nothing(String),
}

fn ledger_step(tx: &rusqlite::Connection, ws: &str, id: &str) -> ApiResult<LedgerStep> {
    let company = push_ready(tx, ws)?;
    #[allow(clippy::type_complexity)]
    let (code, ledger, alias, parent, aliases): (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>) = tx.query_row(
        "SELECT p.code, l.name, l.alias, p.tally_parent, l.aliases FROM party p
         LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid AND l.deleted_in_tally = 0
         WHERE p.workspace_id = ?1 AND p.id = ?2",
        params![ws, id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    Ok(match ledger {
        None => LedgerStep::Create { company, parent: parent.unwrap_or_else(|| "Sundry Debtors".into()) },
        Some(ledger) => match code {
            None => LedgerStep::Nothing("already in Tally; it has no party code to send".into()),
            Some(code) if alias.as_deref() == Some(code.as_str()) => LedgerStep::Nothing(format!("already in Tally with {code} as its alias")),
            Some(code) => {
                // Aliases typed in Tally stay; only the old party code is replaced.
                let keep: Vec<String> = serde_json::from_str::<Vec<String>>(aliases.as_deref().unwrap_or("[]"))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|a| *a != code && !(alias.as_deref() == Some(a.as_str()) && looks_like_code(a)))
                    .collect();
                LedgerStep::Code { company, ledger, code, alias, keep }
            }
        },
    })
}

/// Queue one company's step. Returns what was queued ("ledger" or "code") and the push id.
fn queue_step(tx: &rusqlite::Transaction<'_>, ctx: &WsCtx, id: &str, step: LedgerStep) -> ApiResult<Value> {
    let ws = &ctx.workspace_id;
    match step {
        LedgerStep::Create { company, parent } => {
            let lid = queue_ledger(tx, ctx, id, &company, &parent)?;
            Ok(json!({ "id": lid, "status": "queued", "what": "ledger", "company": company }))
        }
        LedgerStep::Code { company, ledger, code, alias, keep } => {
            let (pid, now) = (new_id(), now_ms());
            tx.execute(
                "INSERT INTO tally_push (id, workspace_id, entry_type, entry_id, remote_id, xml, status, requested_by, requested_at, kind, lookup_name)
                 VALUES (?1, ?2, 'party_code', ?3, ?4, ?5, 'queued', ?6, ?7, 'ledger', ?8)",
                params![pid, ws, format!("{id}:{code}"), format!("vahikosha-code-{pid}"), vk_tally::push::ledger_alias_alter(&company, &ledger, &code, &keep), ctx.auth.user_id, now, ledger],
            )
            .map_err(|e| match ApiError::from(e) {
                ApiError::Conflict(_) => ApiError::Conflict("this code is already on its way to Tally".into()),
                other => other,
            })?;
            ctx.audit(tx, "tally.code_push_requested", "party", Some(id), json!({ "ledger": ledger, "code": code, "old": alias }))?;
            Ok(json!({ "id": pid, "status": "queued", "what": "code", "company": company }))
        }
        LedgerStep::Nothing(why) => Err(ApiError::BadRequest(why)),
    }
}

/// The copy of this party in another company (linked in All companies), if there is one.
fn copy_in(links: &super::companies::Links, all: &[super::companies::Company], here: usize, id: &str, there: usize) -> Option<String> {
    let me = links.recs.iter().position(|r| r.company == here && r.id == id)?;
    let g = links.group[me];
    let _ = all;
    links.recs.iter().enumerate().find(|(i, r)| links.group[*i] == g && r.company == there).map(|(_, r)| r.id.clone())
}

/// Make a copy of the party in another company (same name, code, Tally group and contact
/// details), linked to it as the same party, so its ledger can be created there.
fn copy_party(tx: &rusqlite::Transaction<'_>, org: &str, from_ws: &str, id: &str, to: &WsCtx) -> ApiResult<String> {
    let name: String = tx.query_row("SELECT name FROM party WHERE id = ?1 AND workspace_id = ?2", params![id, from_ws], |r| r.get(0))?;
    if name_taken(tx, &to.workspace_id, &name, None)? {
        return Err(ApiError::Conflict(format!("a party or Tally ledger named \"{name}\" already exists there; link the two in All companies first")));
    }
    let (new, now) = (new_id(), now_ms());
    tx.execute(
        "INSERT INTO party (id, workspace_id, name, source, tally_parent, gstin, pan, state, address, pincode, phone, email,
            credit_days, created_at, created_by, updated_at, updated_by, code, route_code, city)
         SELECT ?1, ?2, name, 'vahikosha', tally_parent, gstin, pan, state, address, pincode, phone, email,
            credit_days, ?3, ?4, ?3, ?4, code, route_code, city FROM party WHERE id = ?5 AND workspace_id = ?6",
        params![new, to.workspace_id, now, to.auth.user_id, id, from_ws],
    )?;
    tx.execute(
        "INSERT INTO party_role (workspace_id, party_id, role) SELECT ?1, ?2, role FROM party_role WHERE workspace_id = ?3 AND party_id = ?4",
        params![to.workspace_id, new, from_ws, id],
    )?;
    let (lo, hi) = if id < new.as_str() { (id.to_string(), new.clone()) } else { (new.clone(), id.to_string()) };
    tx.execute(
        "INSERT INTO cross_link (organisation_id, kind, a_id, b_id, decision, decided_by, decided_at) VALUES (?1, 'party', ?2, ?3, 'same', ?4, ?5)
         ON CONFLICT (kind, a_id, b_id) DO UPDATE SET decision = 'same', decided_by = excluded.decided_by, decided_at = excluded.decided_at",
        params![org, lo, hi, to.auth.user_id, now],
    )?;
    to.audit(tx, "party.created", "party", Some(&new), json!({ "name": name, "copied_from": id }))?;
    Ok(new)
}

/// What the confirm window shows before Push to Tally on a party: for each company the person may
/// push to, what would happen there, and what exactly would be written.
pub async fn push_ledger_preview(State(state): State<AppState>, ctx: WsCtx, Path((_ws, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    ctx.require("tally", "approve")?;
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    state
        .db(move |s| {
            s.store.read(|c| {
                if !scope.allows_party(c, &ctx.workspace_id, &id)? {
                    return Err(ApiError::NotFound);
                }
                let (_, all) = super::companies::companies(c, &ctx)?;
                let org: String = c.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [&ctx.workspace_id], |r| r.get(0))?;
                let links = super::companies::party_links_all(c, &org, &all)?;
                let here = all.iter().position(|co| co.ctx.workspace_id == ctx.workspace_id).ok_or(ApiError::NotFound)?;
                let what = c.query_row(
                    "SELECT name, code, tally_parent, gstin, phone, state FROM party WHERE id = ?1 AND workspace_id = ?2",
                    params![id, ctx.workspace_id],
                    |r| Ok(json!({ "name": r.get::<_, String>(0)?, "alias": r.get::<_, Option<String>>(1)?, "parent": r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "Sundry Debtors".into()),
                                   "gstin": r.get::<_, Option<String>>(3)?, "mobile": r.get::<_, Option<String>>(4)?, "state": r.get::<_, Option<String>>(5)? })),
                )?;
                let mut rows = Vec::new();
                for (i, co) in all.iter().enumerate() {
                    if !co.ctx.perms.allows("tally", "approve") {
                        continue;
                    }
                    let copy = if i == here { Some(id.clone()) } else { copy_in(&links, &all, here, &id, i) };
                    let (state, note, company) = match &copy {
                        Some(pid) => match ledger_step(c, &co.ctx.workspace_id, pid) {
                            Ok(LedgerStep::Create { company, .. }) => ("create", None, Some(company)),
                            Ok(LedgerStep::Code { company, ledger, .. }) => ("code", Some(format!("{ledger} is already in Tally; only its party code is written")), Some(company)),
                            Ok(LedgerStep::Nothing(why)) => ("nothing", Some(why), None),
                            Err(e) => ("unavailable", Some(e.to_string()), None),
                        },
                        None => match push_ready(c, &co.ctx.workspace_id) {
                            Ok(company) => ("copy", Some("the party is made in this company too, then its ledger is created".to_string()), Some(company)),
                            Err(e) => ("unavailable", Some(e.to_string()), None),
                        },
                    };
                    rows.push(json!({ "id": co.ctx.workspace_id, "name": co.name, "here": i == here, "state": state, "note": note, "tally_company": company }));
                }
                Ok(Json(json!({ "what": what, "companies": rows })))
            })
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct PushLedgerBody {
    /// The businesses to send to (the confirm window's ticks); empty = this business only.
    #[serde(default)]
    companies: Vec<String>,
}

/// Push to Tally pressed on a party (after the confirm window): in each ticked company, create its
/// ledger (with the code as alias), or, where it is already in Tally, set the code as its alias.
/// A company where the party is missing gets a linked copy first. Owner or Accountant only.
pub async fn push_ledger(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_ws, id)): Path<(String, String)>,
    body: Option<Json<PushLedgerBody>>,
) -> ApiResult<Json<Value>> {
    ctx.require("tally", "approve")?;
    let scope = PartyScope::new(&ctx, ctx.require("parties", "view")?);
    let mut targets = body.map(|b| b.0.companies).unwrap_or_default();
    if targets.is_empty() {
        targets.push(ctx.workspace_id.clone());
    }
    targets.dedup();
    if targets.len() > 50 {
        return Err(ApiError::BadRequest("tick at most 50 companies".into()));
    }
    let (out, wake) = state
        .db(move |s| {
            s.store.write(|tx| {
                if !scope.allows_party(tx, &ctx.workspace_id, &id)? {
                    return Err(ApiError::NotFound);
                }
                // One company (the old call): its answer as before.
                if targets.len() == 1 && targets[0] == ctx.workspace_id {
                    let step = ledger_step(tx, &ctx.workspace_id, &id)?;
                    return Ok((Json(queue_step(tx, &ctx, &id, step)?), vec![ctx.workspace_id.clone()]));
                }
                let (org, all) = super::companies::companies(tx, &ctx)?;
                let links = super::companies::party_links_all(tx, &org, &all)?;
                let here = all.iter().position(|co| co.ctx.workspace_id == ctx.workspace_id).ok_or(ApiError::NotFound)?;
                let mut rows = Vec::new();
                let mut wake = Vec::new();
                for t in &targets {
                    let i = all.iter().position(|co| &co.ctx.workspace_id == t).ok_or(ApiError::NotFound)?;
                    let co = &all[i];
                    co.ctx.require("tally", "approve")?;
                    let pid = match if i == here { Some(id.clone()) } else { copy_in(&links, &all, here, &id, i) } {
                        Some(p) => p,
                        None => {
                            push_ready(tx, t)?;
                            copy_party(tx, &org, &ctx.workspace_id, &id, &co.ctx)?
                        }
                    };
                    let step = ledger_step(tx, t, &pid)?;
                    let mut row = queue_step(tx, &co.ctx, &pid, step).map_err(|e| match e {
                        ApiError::BadRequest(m) => ApiError::BadRequest(format!("{}: {m}", co.name)),
                        ApiError::Conflict(m) => ApiError::Conflict(format!("{}: {m}", co.name)),
                        other => other,
                    })?;
                    row["business"] = json!({ "id": t, "name": co.name });
                    rows.push(row);
                    wake.push(t.clone());
                }
                Ok((Json(json!({ "results": rows })), wake))
            })
        })
        .await?;
    for w in wake {
        crate::tally::wake(&state.0, &w);
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct NewInCompanies {
    party: PartyInput,
    /// The businesses to make the party in (none is ticked at first; at least one is needed).
    companies: Vec<String>,
    #[serde(default)]
    create_ledger: bool,
}

/// New party, made in each ticked company at once and linked across them. With "Create ledger
/// in Tally" ticked, the ledger is queued where the person may push (that tick is their press),
/// and waits for the Owner or an Accountant elsewhere.
pub async fn create_in_companies(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<NewInCompanies>) -> ApiResult<Json<Value>> {
    let p = b.party;
    let name = trimmed(&p.name, 200)?.ok_or_else(|| ApiError::BadRequest("party name is required".into()))?;
    let roles = p.roles.clone().unwrap_or_else(|| vec!["customer".into()]);
    check_roles(&roles)?;
    check_contact_fields(&p)?;
    let mut wanted: Vec<String> = Vec::new();
    for c in &b.companies {
        if !wanted.contains(c) {
            wanted.push(c.clone());
        }
    }
    if wanted.is_empty() {
        return Err(ApiError::BadRequest("tick at least one company to make the party in".into()));
    }
    let parent = trimmed(&p.tally_parent, 100)?.unwrap_or_else(|| {
        if roles.iter().all(|r| r == "supplier" || r == "transporter") { "Sundry Creditors".into() } else { "Sundry Debtors".into() }
    });
    let me = ctx.auth.user_id.clone();
    let (out, wake) = state
        .db(move |s| {
            s.store.write(|tx| {
                let (org, all) = super::companies::companies(tx, &ctx)?;
                let code = clean_code(&p.code)?;
                let now = now_ms();
                let mut made: Vec<(usize, String)> = Vec::new();
                for wsid in &wanted {
                    let ci = all.iter().position(|c| &c.ctx.workspace_id == wsid).ok_or(ApiError::NotFound)?;
                    let co = &all[ci];
                    let kind = co.ctx.require("parties", "create")?;
                    if name_taken(tx, wsid, &name, None)? {
                        return Err(ApiError::Conflict(format!("a party or Tally ledger named \"{name}\" already exists in {}", co.name)));
                    }
                    // Group, territory and people belong to one business: kept only in the current one.
                    let here = *wsid == ctx.workspace_id;
                    if here {
                        check_refs(tx, wsid, &p)?;
                    }
                    let pick = |v: &Option<Option<String>>| if here { v.clone().flatten() } else { None };
                    let (mut sp, mut col) = (pick(&p.salesperson_id), pick(&p.collector_id));
                    if kind != Scope::Workspace {
                        sp = sp.filter(|u| *u == me);
                        col = col.filter(|u| *u == me);
                        if sp.is_none() && col.is_none() {
                            sp = Some(me.clone());
                        }
                    }
                    let id = new_id();
                    tx.execute(
                        "INSERT INTO party (id, workspace_id, name, source, tally_parent, gstin, pan, state, address, pincode, phone, email,
                            credit_days, credit_limit_paise, group_id, territory_id, salesperson_id, collector_id, notes,
                            created_at, created_by, updated_at, updated_by, code, route_code, city)
                         VALUES (?1, ?2, ?3, 'vahikosha', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?19, ?20, ?21, ?22, ?23)",
                        params![
                            id, wsid, name, parent, clean_upper(&p.gstin), clean_upper(&p.pan), trimmed(&p.state, 60)?, trimmed(&p.address, 500)?,
                            trimmed(&p.pincode, 6)?, trimmed(&p.phone, 20)?, trimmed(&p.email, 200)?, p.credit_days.flatten(),
                            p.credit_limit_paise.flatten(), pick(&p.group_id), pick(&p.territory_id), sp, col,
                            trimmed(&p.notes, 2000)?, now, me, code, code_part(&p.route_code), trimmed(&p.city, 60)?
                        ],
                    )?;
                    for r in &roles {
                        tx.execute("INSERT INTO party_role (workspace_id, party_id, role) VALUES (?1, ?2, ?3)", params![wsid, id, r])?;
                    }
                    co.ctx.audit(tx, "party.created", "party", Some(&id), json!({ "name": name, "roles": roles, "code": code, "companies": wanted.len() }))?;
                    made.push((ci, id));
                }
                // The copies are one party in All companies.
                for (x, (_, a)) in made.iter().enumerate() {
                    for (_, bb) in &made[x + 1..] {
                        let (lo, hi) = if a < bb { (a, bb) } else { (bb, a) };
                        tx.execute(
                            "INSERT INTO cross_link (organisation_id, kind, a_id, b_id, decision, decided_by, decided_at) VALUES (?1, 'party', ?2, ?3, 'same', ?4, ?5)
                             ON CONFLICT (kind, a_id, b_id) DO UPDATE SET decision = 'same', decided_by = excluded.decided_by, decided_at = excluded.decided_at",
                            params![org, lo, hi, me, now],
                        )?;
                    }
                }
                if let Some(code) = &code {
                    let ids: Vec<String> = made.iter().map(|m| m.1.clone()).collect();
                    check_code_free(tx, &ctx, code, &ids)?;
                }
                let mut rows = Vec::new();
                let mut wake = Vec::new();
                for (ci, id) in &made {
                    let co = &all[*ci];
                    let mut row = json!({ "company": { "id": co.ctx.workspace_id, "name": co.name }, "id": id, "ledger": "not_asked" });
                    if b.create_ledger {
                        let ready = if co.ctx.perms.allows("tally", "approve") { Some(push_ready(tx, &co.ctx.workspace_id)) } else { None };
                        match ready {
                            Some(Ok(company)) => {
                                queue_ledger(tx, &co.ctx, id, &company, &parent)?;
                                row["ledger"] = json!("queued");
                                wake.push(co.ctx.workspace_id.clone());
                            }
                            other => {
                                tx.execute("UPDATE party SET ledger_wanted_at = ?3, ledger_wanted_by = ?4 WHERE id = ?1 AND workspace_id = ?2", params![id, co.ctx.workspace_id, now, me])?;
                                row["ledger"] = json!("waiting");
                                if let Some(Err(e)) = other {
                                    row["note"] = json!(e.to_string());
                                }
                            }
                        }
                    }
                    rows.push(row);
                }
                Ok((Json(json!({ "parties": rows, "code": code })), wake))
            })
        })
        .await?;
    for w in wake {
        crate::tally::wake(&state.0, &w);
    }
    Ok(out)
}
