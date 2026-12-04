//! All companies together: balances (to receive, to pay) and stock across every business of one
//! organisation, with each company's share. In Vahikosha each Tally company is its own business,
//! so "Cash", "Chittam Enterprises" and "Vamana Enterprises" are three businesses of one owner.
//!
//! Rules:
//! - Nothing is copied between businesses. Each business's figures are read with the person's own
//!   permissions in that business, and only then added up. A collector who works only in one
//!   company sees only that company.
//! - What to receive and what to pay stay apart and are never netted (Tarun, 3 Dec 2026).
//! - The same party in several companies is linked: by itself when the GSTIN or a mobile number
//!   is the same, and by a person's decision for a same-name match. Products are linked by
//!   exact name, barcode or another name. A person with edit rights in both companies can link or
//!   unlink; the decision is kept in `cross_link` and applied on every read.
//! - The Owner chooses which businesses count in "All companies" (all count at first).
//! - Nothing here writes to Tally.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;

use super::books::{self, OpenBill, PartyScope};
use super::products::stock_value;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::tally::{freshness, load_link};
use crate::ws::{self, WsCtx};

/// A key shared by more records than this (an office number on every party, say) is too common
/// to mean "same party", so it links nothing by itself.
const COMMON_KEY: usize = 12;

// ---------- which companies ----------

/// One business of the organisation that this person may open on this device.
#[derive(Clone)]
pub struct Company {
    pub ctx: WsCtx,
    pub name: String,
    pub included: bool,
}

impl Company {
    fn id(&self) -> &str {
        &self.ctx.workspace_id
    }
    fn tag(&self) -> Value {
        json!({ "id": self.ctx.workspace_id, "name": self.name })
    }
    fn party_scope(&self, module: &str) -> Option<PartyScope> {
        self.ctx.perms.scope(module, "view").map(|s| PartyScope::new(&self.ctx, s))
    }
}

/// The organisation of the business the person is in, and every business of it the person can
/// open on this device (the current one first is not promised; sorted by name).
pub fn companies(c: &Connection, anchor: &WsCtx) -> ApiResult<(String, Vec<Company>)> {
    let org: String = c.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [&anchor.workspace_id], |r| r.get(0))?;
    let rows: Vec<(String, String, bool)> = c
        .prepare(
            "SELECT w.id, w.name, w.in_all_companies FROM workspace w
             JOIN workspace_member m ON m.workspace_id = w.id AND m.user_id = ?2 AND m.status = 'active'
             WHERE w.organisation_id = ?1 AND w.deleted_at IS NULL
             ORDER BY w.name COLLATE NOCASE",
        )?
        .query_map(params![org, anchor.auth.user_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, name, included) in rows {
        let ctx = if id == anchor.workspace_id {
            anchor.clone()
        } else {
            // Not approved on this device, or support access not granted: left out, silently.
            match ws::load(c, anchor.auth.clone(), id) {
                Ok(x) => x,
                Err(_) => continue,
            }
        };
        out.push(Company { ctx, name, included });
    }
    Ok((org, out))
}

fn included(list: &[Company]) -> Vec<&Company> {
    list.iter().filter(|c| c.included).collect()
}

// ---------- linking the same party or product across companies ----------

/// One record that can be linked: a party or a product in one company.
#[derive(Debug, Clone)]
pub struct Rec {
    pub company: usize,
    pub id: String,
    pub name: String,
    /// Keys that link by themselves ("g:" GSTIN, "m:" mobile, "n:" name, "b:" barcode).
    pub keys: Vec<String>,
    /// Keys that only suggest a link ("n:" name for parties).
    pub hints: Vec<String>,
}

/// Lower case, letters and digits only, single spaces; "M/s." and trailing punctuation dropped.
pub fn norm_name(s: &str) -> String {
    let lower = s.to_lowercase();
    let cleaned: String = lower.chars().map(|ch| if ch.is_alphanumeric() { ch } else { ' ' }).collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let words = match words.as_slice() {
        ["m", "s", rest @ ..] | ["ms", rest @ ..] if !rest.is_empty() => rest.to_vec(),
        _ => words,
    };
    words.join(" ")
}

/// Indian mobile numbers in a mobile field (it may hold several), as their last 10 digits.
/// Landline fields are not used: a Karnataka landline (080, 0821...) can look like a mobile.
pub fn mobiles(s: &str) -> Vec<String> {
    s.split([',', '/', ';', '|'])
        .filter_map(|part| {
            let d: String = part.chars().filter(char::is_ascii_digit).collect();
            let last = d.get(d.len().saturating_sub(10)..)?;
            (last.len() == 10 && matches!(last.as_bytes()[0], b'6'..=b'9')).then(|| last.to_string())
        })
        .collect()
}

fn pair(a: &str, b: &str) -> (String, String) {
    if a < b { (a.to_string(), b.to_string()) } else { (b.to_string(), a.to_string()) }
}

/// Decisions people made: (smaller id, larger id) -> true for "same", false for "different".
fn decisions(c: &Connection, org: &str, kind: &str) -> rusqlite::Result<HashMap<(String, String), bool>> {
    c.prepare("SELECT a_id, b_id, decision FROM cross_link WHERE organisation_id = ?1 AND kind = ?2")?
        .query_map(params![org, kind], |r| Ok(((r.get(0)?, r.get(1)?), r.get::<_, String>(2)? == "same")))?
        .collect()
}

struct Uf(Vec<usize>);

impl Uf {
    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// Records grouped into "the same party (or product)" across companies.
pub struct Links {
    pub recs: Vec<Rec>,
    /// Group of each record: the index of its first record.
    pub group: Vec<usize>,
    /// Pairs of records with the same name, in different companies, not linked and not decided.
    pub suggestions: Vec<(usize, usize)>,
}

impl Links {
    pub fn build(recs: Vec<Rec>, decided: &HashMap<(String, String), bool>) -> Links {
        let n = recs.len();
        let mut uf = Uf((0..n).collect());
        let index: HashMap<&str, usize> = recs.iter().enumerate().map(|(i, r)| (r.id.as_str(), i)).collect();
        let bucket = |hints: bool| {
            let mut m: HashMap<&str, Vec<usize>> = HashMap::new();
            for (i, r) in recs.iter().enumerate() {
                let keys = if hints { &r.hints } else { &r.keys };
                let mut seen = HashSet::new();
                for k in keys {
                    if seen.insert(k.as_str()) {
                        m.entry(k.as_str()).or_default().push(i);
                    }
                }
            }
            m
        };
        for list in bucket(false).values() {
            if list.len() > COMMON_KEY {
                continue;
            }
            for (x, &a) in list.iter().enumerate() {
                for &b in &list[x + 1..] {
                    if recs[a].company != recs[b].company && decided.get(&pair(&recs[a].id, &recs[b].id)) != Some(&false) {
                        uf.join(a, b);
                    }
                }
            }
        }
        for ((a, b), same) in decided {
            if let (true, Some(&a), Some(&b)) = (*same, index.get(a.as_str()), index.get(b.as_str())) {
                uf.join(a, b);
            }
        }
        let group: Vec<usize> = (0..n).map(|i| uf.find(i)).collect();
        let mut suggestions = Vec::new();
        let mut offered = HashSet::new();
        for list in bucket(true).values() {
            if list.len() > COMMON_KEY {
                continue;
            }
            for (x, &a) in list.iter().enumerate() {
                for &b in &list[x + 1..] {
                    let (ga, gb) = (group[a], group[b]);
                    if recs[a].company != recs[b].company
                        && ga != gb
                        && !decided.contains_key(&pair(&recs[a].id, &recs[b].id))
                        && offered.insert((ga.min(gb), ga.max(gb)))
                    {
                        suggestions.push((a, b));
                    }
                }
            }
        }
        suggestions.sort_by(|x, y| recs[x.0].name.to_lowercase().cmp(&recs[y.0].name.to_lowercase()));
        Links { recs, group, suggestions }
    }

    /// Records in each group, groups in the order of their first record.
    pub fn members(&self) -> BTreeMap<usize, Vec<usize>> {
        let mut m: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, g) in self.group.iter().enumerate() {
            m.entry(*g).or_default().push(i);
        }
        m
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.recs.iter().position(|r| r.id == id)
    }
}

/// Every party of these companies (all of them, so links do not change with who is looking).
fn party_recs(c: &Connection, list: &[&Company], index_of: impl Fn(&Company) -> usize) -> rusqlite::Result<Vec<Rec>> {
    let mut out = Vec::new();
    for co in list {
        let ws = co.id();
        let mut contacts: HashMap<String, Vec<String>> = HashMap::new();
        for row in c
            .prepare("SELECT party_id, IFNULL(mobile, '') FROM party_contact WHERE workspace_id = ?1 AND archived_at IS NULL")?
            .query_map([ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        {
            let (pid, phones) = row?;
            contacts.entry(pid).or_default().extend(mobiles(&phones));
        }
        let mut st = c.prepare(
            "SELECT p.id, p.name, UPPER(TRIM(COALESCE(NULLIF(TRIM(l.gstin), ''), p.gstin, ''))),
                    IFNULL(l.mobile, '') || ',' || IFNULL(p.phone, '')
             FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
             WHERE p.workspace_id = ?1 AND p.archived_at IS NULL",
        )?;
        let rows = st.query_map([ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        for row in rows {
            let (id, name, gstin, phones) = row?;
            let mut keys = Vec::new();
            if gstin.len() == 15 {
                keys.push(format!("g:{gstin}"));
            }
            let mut ms = mobiles(&phones);
            ms.extend(contacts.remove(&id).unwrap_or_default());
            keys.extend(ms.into_iter().map(|m| format!("m:{m}")));
            let n = norm_name(&name);
            let hints = if n.is_empty() { vec![] } else { vec![format!("n:{n}")] };
            out.push(Rec { company: index_of(co), id, name, keys, hints });
        }
    }
    Ok(out)
}

/// Every product (not hidden) of these companies.
fn product_recs(c: &Connection, list: &[&Company], index_of: impl Fn(&Company) -> usize) -> rusqlite::Result<Vec<Rec>> {
    let mut out = Vec::new();
    for co in list {
        let mut st = c.prepare("SELECT id, name, IFNULL(barcode, ''), IFNULL(other_names, '') FROM product WHERE workspace_id = ?1 AND hidden_at IS NULL")?;
        let rows = st.query_map([co.id()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        for row in rows {
            let (id, name, barcode, others) = row?;
            let mut keys: Vec<String> = std::iter::once(name.as_str())
                .chain(others.lines())
                .map(norm_name)
                .filter(|n| !n.is_empty())
                .map(|n| format!("n:{n}"))
                .collect();
            if !barcode.trim().is_empty() {
                keys.push(format!("b:{}", barcode.trim()));
            }
            out.push(Rec { company: index_of(co), id, name, keys, hints: vec![] });
        }
    }
    Ok(out)
}

fn position(all: &[Company], co: &Company) -> usize {
    all.iter().position(|x| x.id() == co.id()).unwrap_or(0)
}

/// Links among the parties of the companies that count in "All companies".
pub fn party_links(c: &Connection, org: &str, all: &[Company]) -> rusqlite::Result<Links> {
    let recs = party_recs(c, &included(all), |co| position(all, co))?;
    Ok(Links::build(recs, &decisions(c, org, "party")?))
}

/// Links among the parties of every company the person can open (counted in All companies or
/// not), for checks such as "is this code already another party's".
pub fn party_links_all(c: &Connection, org: &str, all: &[Company]) -> rusqlite::Result<Links> {
    let list: Vec<&Company> = all.iter().collect();
    let recs = party_recs(c, &list, |co| position(all, co))?;
    Ok(Links::build(recs, &decisions(c, org, "party")?))
}

pub fn product_links(c: &Connection, org: &str, all: &[Company]) -> rusqlite::Result<Links> {
    let recs = product_recs(c, &included(all), |co| position(all, co))?;
    Ok(Links::build(recs, &decisions(c, org, "product")?))
}

// ---------- the company list and the Owner's choice ----------

pub async fn list(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let view: String = c.query_row("SELECT companies_view FROM organisation WHERE id = ?1", [&org], |r| r.get(0))?;
                let now = now_ms();
                let mut rows = Vec::new();
                for co in &all {
                    let link = load_link(c, co.id())?;
                    rows.push(json!({
                        "id": co.id(),
                        "name": co.name,
                        "included": co.included,
                        "current": co.id() == ctx.workspace_id,
                        "role": co.ctx.role_code,
                        "owner": co.ctx.role_code == "owner",
                        "tally_company": link.as_ref().and_then(|l| l.company_name.clone()),
                        "freshness": freshness(link.as_ref(), now),
                        "sees": {
                            "balances": co.ctx.perms.allows("receivables", "view"),
                            "stock": co.ctx.perms.allows("inventory", "view"),
                            "cost": co.ctx.perms.allows("costs", "view"),
                            "parties": co.ctx.perms.allows("parties", "view"),
                        },
                    }));
                }
                Ok::<_, ApiError>(Json(json!({ "companies": rows, "can_choose": all.iter().any(|c| c.ctx.role_code == "owner"), "view": view })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct Choice {
    /// Businesses that count in "All companies"; the others are left out of the totals.
    included: Vec<String>,
}

/// The Owner picks which businesses count. Only businesses where the person is Owner change.
pub async fn choose(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<Choice>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (_, all) = companies(tx, &ctx)?;
                let want: HashSet<&str> = b.included.iter().map(String::as_str).collect();
                if !all.iter().any(|c| c.ctx.role_code == "owner") {
                    return Err(ApiError::Forbidden);
                }
                if !all.iter().any(|c| want.contains(c.id())) {
                    return Err(ApiError::BadRequest("keep at least one company in All companies".into()));
                }
                for co in all.iter().filter(|c| c.ctx.role_code == "owner") {
                    let on = want.contains(co.id());
                    if on != co.included {
                        tx.execute("UPDATE workspace SET in_all_companies = ?2, updated_at = ?3 WHERE id = ?1", params![co.id(), on, now_ms()])?;
                        co.ctx.audit(tx, "companies.included", "workspace", Some(co.id()), json!({ "included": on }))?;
                    }
                }
                Ok(super::ok())
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct ViewChoice {
    view: String,
}

/// The Owner's per-client setting (Business profile): "together" shows parties, ledgers,
/// outstanding and the Dashboard for all chosen companies in one window; "separate" keeps each
/// company on its own. Permissions do not change either way.
pub async fn set_view(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<ViewChoice>) -> ApiResult<Json<Value>> {
    if ctx.role_code != "owner" {
        return Err(ApiError::Denied("owner_only", "only the Owner can change how companies are shown".into()));
    }
    if !matches!(b.view.as_str(), "together" | "separate") {
        return Err(ApiError::BadRequest("choose together or separately".into()));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let org: String = tx.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [&ctx.workspace_id], |r| r.get(0))?;
                let n = tx.execute(
                    "UPDATE organisation SET companies_view = ?2, updated_at = ?3, version = version + 1 WHERE id = ?1 AND companies_view <> ?2",
                    params![org, b.view, now_ms()],
                )?;
                if n > 0 {
                    ctx.audit(tx, "companies.view", "organisation", Some(&org), json!({ "view": b.view }))?;
                }
                Ok(Json(json!({ "view": b.view })))
            })
        })
        .await
}

// ---------- overview: each company's figures and the totals ----------

pub async fn overview(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let now = now_ms();
                let today = books::india_today(now);
                let week = books::add_days(&today, 7).unwrap_or_else(|| today.clone());
                let mut rows = Vec::new();
                let mut tot = HashMap::<&str, i64>::new();
                let mut seen = (false, false, false);
                for co in included(&all) {
                    let link = load_link(c, co.id())?;
                    let mut row = json!({ "company": co.tag(), "freshness": freshness(link.as_ref(), now) });
                    if let Some(scope) = co.party_scope("receivables") {
                        seen.0 = true;
                        let bills = books::open_bills(c, co.id(), &scope, None, None, &today)?;
                        let (rec, pay): (Vec<OpenBill>, Vec<OpenBill>) = bills.into_iter().partition(|b| b.receivable);
                        let r = books::ageing(&rec);
                        let due7: i64 = pay.iter().filter(|b| b.due_date.as_deref().is_some_and(|d| d <= week.as_str())).map(|b| b.pending).sum();
                        let pay_total: i64 = pay.iter().map(|b| b.pending).sum();
                        let pay_overdue: i64 = pay.iter().filter(|b| b.overdue_days > 0).map(|b| b.pending).sum();
                        for (k, v) in [
                            ("receivable", r["total_paise"].as_i64().unwrap_or(0)),
                            ("receivable_overdue", r["overdue_paise"].as_i64().unwrap_or(0)),
                            ("payable", pay_total),
                            ("payable_overdue", pay_overdue),
                            ("payable_due_7", due7),
                        ] {
                            *tot.entry(k).or_default() += v;
                        }
                        row["receivable"] = json!({ "total_paise": r["total_paise"], "overdue_paise": r["overdue_paise"] });
                        row["payable"] = json!({ "total_paise": pay_total, "overdue_paise": pay_overdue, "due_7_days_paise": due7 });
                    }
                    if co.ctx.perms.allows("inventory", "view") {
                        seen.1 = true;
                        let cost = co.ctx.perms.allows("costs", "view");
                        let (products, in_stock, low, out, value): (i64, i64, i64, i64, i64) = c.query_row(
                            "SELECT COUNT(*),
                                    IFNULL(SUM(CASE WHEN i.closing_qty > 0 THEN 1 ELSE 0 END), 0),
                                    IFNULL(SUM(CASE WHEN i.closing_qty > 0 AND p.min_stock_qty IS NOT NULL AND i.closing_qty < p.min_stock_qty THEN 1 ELSE 0 END), 0),
                                    IFNULL(SUM(CASE WHEN i.guid IS NOT NULL AND i.closing_qty <= 0 AND p.min_stock_qty IS NOT NULL THEN 1 ELSE 0 END), 0),
                                    IFNULL(SUM(CASE WHEN i.closing_qty > 0 THEN ABS(i.closing_paise) ELSE 0 END), 0)
                             FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
                             WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL",
                            [co.id()],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )?;
                        row["stock"] = json!({ "products": products, "in_stock": in_stock, "low": low, "out": out });
                        if cost {
                            row["stock"]["value_paise"] = json!(value);
                            *tot.entry("stock_value").or_default() += value;
                        } else {
                            seen.2 = true;
                        }
                    }
                    rows.push(row);
                }
                // Parties that are in more than one company (only counted among parties this person
                // may see, so the count does not tell about others).
                let links = party_links(c, &org, &all)?;
                let mut visible: HashSet<&str> = HashSet::new();
                for co in &all {
                    if let Some(scope) = co.party_scope("parties") {
                        for id in visible_party_ids(c, co.id(), &scope)? {
                            if let Some(i) = links.find(&id) {
                                visible.insert(links.recs[i].id.as_str());
                            }
                        }
                    }
                }
                let shared = links
                    .members()
                    .values()
                    .filter(|m| m.iter().filter(|&&i| visible.contains(links.recs[i].id.as_str())).map(|&i| links.recs[i].company).collect::<HashSet<_>>().len() > 1)
                    .count();
                let g = |k: &str| tot.get(k).copied().unwrap_or(0);
                let mut totals = json!({});
                if seen.0 {
                    totals["receivable"] = json!({ "total_paise": g("receivable"), "overdue_paise": g("receivable_overdue") });
                    totals["payable"] = json!({ "total_paise": g("payable"), "overdue_paise": g("payable_overdue"), "due_7_days_paise": g("payable_due_7") });
                }
                if seen.1 && !seen.2 {
                    totals["stock_value_paise"] = json!(g("stock_value"));
                }
                Ok::<_, ApiError>(Json(json!({
                    "today": today,
                    "companies": rows,
                    "left_out": all.iter().filter(|c| !c.included).map(Company::tag).collect::<Vec<_>>(),
                    "totals": totals,
                    "parties_in_many": shared,
                })))
            })
        })
        .await
}

fn visible_party_ids(c: &Connection, ws: &str, scope: &PartyScope) -> rusqlite::Result<Vec<String>> {
    c.prepare(&format!("SELECT p.id FROM party p WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {}", scope.sql()))?
        .query_map([ws], |r| r.get(0))?
        .collect()
}

// ---------- combined balances, by party ----------

#[derive(Deserialize, Default)]
pub struct BalanceQ {
    /// receivable (default) | payable
    side: Option<String>,
    q: Option<String>,
    /// One company only (the company filter).
    company: Option<String>,
    #[serde(default)]
    overdue: bool,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Default)]
struct Part {
    pending: i64,
    overdue: i64,
    oldest: i64,
    bills: usize,
    disputed: bool,
}

/// To receive (or to pay), one row per party across the companies: what each company is owed
/// (or owes), and the total. A party in several companies is one row.
pub async fn balances(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<BalanceQ>) -> ApiResult<Json<Value>> {
    let receivable = q.side.as_deref() != Some("payable");
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let today = books::india_today(now_ms());
                let links = party_links(c, &org, &all)?;
                // Row key -> (name, per company parts).
                #[allow(clippy::type_complexity)]
                let mut rows: HashMap<String, (String, BTreeMap<usize, (Value, Part)>)> = HashMap::new();
                let mut sums = HashMap::<usize, (i64, i64)>::new();
                for (ci, co) in all.iter().enumerate().filter(|(_, c)| c.included && q.company.as_deref().is_none_or(|w| w == c.id())) {
                    let Some(scope) = co.party_scope("receivables") else { continue };
                    for b in books::open_bills(c, co.id(), &scope, Some(receivable), None, &today)? {
                        let (key, name, party) = match &b.party {
                            Some(p) => {
                                let key = links.find(&p.id).map(|i| links.recs[links.group[i]].id.clone()).unwrap_or_else(|| p.id.clone());
                                (key, p.name.clone(), json!({ "id": p.id, "name": p.name, "phone": p.phone }))
                            }
                            None => (format!("ledger:{ci}:{}", b.ledger), b.ledger.clone(), json!({ "id": null, "name": b.ledger })),
                        };
                        let e = rows.entry(key).or_insert_with(|| (name, BTreeMap::new()));
                        let part = &mut e.1.entry(ci).or_insert_with(|| (party, Part::default())).1;
                        part.pending += b.pending;
                        part.bills += 1;
                        part.disputed |= b.disputed;
                        if b.overdue_days > 0 {
                            part.overdue += b.pending;
                            part.oldest = part.oldest.max(b.overdue_days);
                        }
                        let s = sums.entry(ci).or_default();
                        s.0 += b.pending;
                        if b.overdue_days > 0 {
                            s.1 += b.pending;
                        }
                    }
                }
                let term = q.q.as_deref().unwrap_or("").trim().to_lowercase();
                let mut out: Vec<(i64, Value)> = rows
                    .into_values()
                    .filter_map(|(name, parts)| {
                        let names: Vec<String> = parts.values().map(|(p, _)| p["name"].as_str().unwrap_or("").to_lowercase()).collect();
                        if !term.is_empty() && !names.iter().any(|n| n.contains(&term)) {
                            return None;
                        }
                        let pending: i64 = parts.values().map(|(_, p)| p.pending).sum();
                        let overdue: i64 = parts.values().map(|(_, p)| p.overdue).sum();
                        if q.overdue && overdue == 0 {
                            return None;
                        }
                        let first = parts.values().next().map(|(p, _)| p.clone()).unwrap_or(Value::Null);
                        Some((
                            pending,
                            json!({
                                "name": name,
                                "party": first,
                                "pending_paise": pending,
                                "overdue_paise": overdue,
                                "oldest_overdue_days": parts.values().map(|(_, p)| p.oldest).max().unwrap_or(0),
                                "disputed": parts.values().any(|(_, p)| p.disputed),
                                "companies": parts.iter().map(|(ci, (party, p))| json!({
                                    "company": all[*ci].tag(),
                                    "party": party,
                                    "pending_paise": p.pending,
                                    "overdue_paise": p.overdue,
                                    "bills": p.bills,
                                })).collect::<Vec<_>>(),
                            }),
                        ))
                    })
                    .collect();
                out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1["name"].as_str().cmp(&b.1["name"].as_str())));
                let total = out.len();
                let (limit, offset) = (q.limit.unwrap_or(50).clamp(1, 500) as usize, q.offset.unwrap_or(0).max(0) as usize);
                let by_company: Vec<Value> = all
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.included && c.ctx.perms.allows("receivables", "view") && q.company.as_deref().is_none_or(|w| w == c.id()))
                    .map(|(ci, co)| {
                        let (p, o) = sums.get(&ci).copied().unwrap_or_default();
                        json!({ "company": co.tag(), "pending_paise": p, "overdue_paise": o })
                    })
                    .collect();
                Ok::<_, ApiError>(Json(json!({
                    "side": if receivable { "receivable" } else { "payable" },
                    "today": today,
                    "parties": out.into_iter().skip(offset).take(limit).map(|x| x.1).collect::<Vec<_>>(),
                    "total": total,
                    "by_company": by_company,
                    "total_paise": sums.values().map(|s| s.0).sum::<i64>(),
                    "overdue_paise": sums.values().map(|s| s.1).sum::<i64>(),
                })))
            })
        })
        .await
}

// ---------- every party across the companies (the "together" Parties page) ----------

#[derive(Deserialize, Default)]
pub struct PartiesQ {
    q: Option<String>,
    /// One company only (the company filter); all chosen companies when left out.
    company: Option<String>,
    /// "receivable" or "payable": only parties with something pending on that side.
    due: Option<String>,
    /// "name" (default) or "receivable" (largest first).
    sort: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Default)]
struct Money {
    receivable: i64,
    payable: i64,
    overdue: i64,
    oldest_days: i64,
    oldest_overdue: i64,
}

/// Every party of the chosen companies in one list: a party in several companies is one row, with
/// each company's amounts (owed to us and owed by us kept apart), the totals, the oldest bill and
/// what is overdue. Each company is read with the person's own permissions there.
pub async fn parties(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<PartiesQ>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let today = books::india_today(now_ms());
                let links = party_links(c, &org, &all)?;
                let term = norm_name(q.q.as_deref().unwrap_or(""));
                #[allow(clippy::type_complexity)]
                let mut rows: HashMap<String, (String, BTreeMap<usize, (Value, Option<Money>)>)> = HashMap::new();
                for (ci, co) in all.iter().enumerate().filter(|(_, c)| c.included) {
                    if q.company.as_deref().is_some_and(|w| w != co.id()) {
                        continue;
                    }
                    let Some(scope) = co.party_scope("parties") else { continue };
                    let money_scope = co.party_scope("receivables");
                    let mut money: HashMap<String, Money> = HashMap::new();
                    if let Some(ms) = &money_scope {
                        for b in books::open_bills(c, co.id(), ms, None, None, &today)? {
                            let Some(p) = &b.party else { continue };
                            let m = money.entry(p.id.clone()).or_default();
                            if b.receivable {
                                m.receivable += b.pending;
                            } else {
                                m.payable += b.pending;
                            }
                            if b.overdue_days > 0 {
                                if b.receivable {
                                    m.overdue += b.pending;
                                }
                                m.oldest_overdue = m.oldest_overdue.max(b.overdue_days);
                            }
                            m.oldest_days = m.oldest_days.max(b.days_old.unwrap_or(0));
                        }
                    }
                    let mut st = c.prepare(&format!(
                        "SELECT p.id, p.name, COALESCE(p.code, l.alias), COALESCE(NULLIF(l.gstin, ''), p.gstin), COALESCE(l.mobile, l.phone, p.phone), p.city,
                                p.tally_ledger_guid IS NOT NULL AND l.guid IS NOT NULL
                         FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
                         WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {}",
                        scope.sql()
                    ))?;
                    let found = st.query_map([co.id()], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, Option<String>>(5)?,
                            r.get::<_, bool>(6)?,
                        ))
                    })?;
                    for f in found {
                        let (id, name, code, gstin, phone, city, in_tally) = f?;
                        let key = links.find(&id).map(|i| links.recs[links.group[i]].id.clone()).unwrap_or_else(|| id.clone());
                        let m = if money_scope.is_some() { Some(money.remove(&id).unwrap_or_default()) } else { None };
                        let party = json!({ "id": id, "name": name, "code": code, "gstin": gstin, "phone": phone, "city": city, "in_tally": in_tally });
                        rows.entry(key).or_insert_with(|| (name, BTreeMap::new())).1.insert(ci, (party, m));
                    }
                }
                let mut out: Vec<(String, i64, Value)> = rows
                    .into_values()
                    .filter_map(|(name, parts)| {
                        if !term.is_empty()
                            && !parts.values().any(|(p, _)| {
                                ["name", "code", "gstin", "phone", "city"].iter().any(|k| norm_name(p[*k].as_str().unwrap_or("")).contains(&term))
                            })
                        {
                            return None;
                        }
                        let sum = |f: fn(&Money) -> i64| parts.values().filter_map(|(_, m)| m.as_ref().map(f)).sum::<i64>();
                        let max = |f: fn(&Money) -> i64| parts.values().filter_map(|(_, m)| m.as_ref().map(f)).max().unwrap_or(0);
                        let (rec, pay) = (sum(|m| m.receivable), sum(|m| m.payable));
                        match q.due.as_deref() {
                            Some("receivable") if rec == 0 => return None,
                            Some("payable") if pay == 0 => return None,
                            _ => {}
                        }
                        let sees = parts.values().any(|(_, m)| m.is_some());
                        Some((
                            name.to_lowercase(),
                            rec,
                            json!({
                                "name": name,
                                "receivable_paise": sees.then_some(rec),
                                "payable_paise": sees.then_some(pay),
                                "overdue_paise": sees.then(|| sum(|m| m.overdue)),
                                "oldest_days": sees.then(|| max(|m| m.oldest_days)),
                                "oldest_overdue_days": sees.then(|| max(|m| m.oldest_overdue)),
                                "companies": parts.iter().map(|(ci, (party, m))| json!({
                                    "company": all[*ci].tag(),
                                    "party": party,
                                    "receivable_paise": m.as_ref().map(|m| m.receivable),
                                    "payable_paise": m.as_ref().map(|m| m.payable),
                                    "overdue_paise": m.as_ref().map(|m| m.overdue),
                                })).collect::<Vec<_>>(),
                            }),
                        ))
                    })
                    .collect();
                if q.sort.as_deref() == Some("receivable") {
                    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                } else {
                    out.sort_by(|a, b| a.0.cmp(&b.0));
                }
                let total = out.len();
                let (limit, offset) = (q.limit.unwrap_or(50).clamp(1, 500) as usize, q.offset.unwrap_or(0).max(0) as usize);
                let shown: Vec<Value> = all
                    .iter()
                    .filter(|c| c.included && c.party_scope("parties").is_some() && q.company.as_deref().is_none_or(|w| w == c.id()))
                    .map(Company::tag)
                    .collect();
                Ok::<_, ApiError>(Json(json!({
                    "parties": out.into_iter().skip(offset).take(limit).map(|x| x.2).collect::<Vec<_>>(),
                    "total": total,
                    "companies": shown,
                })))
            })
        })
        .await
}

// ---------- one party across the companies ----------

/// A party and its linked parties in the other companies: for each company, what they owe and
/// what is owed to them (kept apart), with the pending bills. Only companies and parties the
/// person may see are shown; a party they may not see is left out without a word.
pub async fn party(State(state): State<AppState>, ctx: WsCtx, Path((_, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                Ok::<_, ApiError>(Json(party_view(c, &org, &all, &id)?))
            })
        })
        .await
}

/// The combined view of one party; used by the party screen and by sharing.
pub fn party_view(c: &Connection, org: &str, all: &[Company], id: &str) -> ApiResult<Value> {
    let today = books::india_today(now_ms());
    // Which company the party belongs to, and may this person see it there.
    let home = all
        .iter()
        .position(|co| {
            co.party_scope("parties")
                .or_else(|| co.party_scope("receivables"))
                .is_some_and(|sc| sc.allows_party(c, co.id(), id).unwrap_or(false))
        })
        .ok_or(ApiError::NotFound)?;
    let links = party_links(c, org, all)?;
    let ids: Vec<(usize, String)> = match links.find(id) {
        Some(i) => {
            let g = links.group[i];
            let mut v: Vec<(usize, String)> = links.members().remove(&g).unwrap_or_default().into_iter().map(|j| (links.recs[j].company, links.recs[j].id.clone())).collect();
            v.sort_by_key(|(ci, _)| all[*ci].name.to_lowercase());
            v
        }
        // The party's company does not count in All companies: show it alone.
        None => vec![(home, id.to_string())],
    };
    let mut members = Vec::new();
    let (mut to_receive, mut to_pay) = (0i64, 0i64);
    for (ci, pid) in ids {
        let co = &all[ci];
        let parties_scope = co.party_scope("parties");
        let money_scope = co.party_scope("receivables");
        let sees = |sc: &Option<PartyScope>| sc.as_ref().is_some_and(|s| s.allows_party(c, co.id(), &pid).unwrap_or(false));
        if !sees(&parties_scope) && !sees(&money_scope) {
            continue;
        }
        let (name, gstin, phone, ledger): (String, Option<String>, Option<String>, Option<String>) = c.query_row(
            "SELECT p.name, COALESCE(NULLIF(TRIM(l.gstin), ''), p.gstin), COALESCE(NULLIF(l.mobile, ''), NULLIF(l.phone, ''), p.phone), l.name
             FROM party p LEFT JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
             WHERE p.workspace_id = ?1 AND p.id = ?2",
            params![co.id(), pid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut m = json!({
            "company": co.tag(),
            "party": { "id": pid, "name": name, "gstin": gstin, "phone": phone },
            "sees_balances": sees(&money_scope),
            "ledger": ledger,
        });
        if let (true, Some(scope), Some(ledger)) = (sees(&money_scope), money_scope.as_ref(), ledger.as_deref()) {
            let bills = books::open_bills(c, co.id(), scope, None, Some(ledger), &today)?;
            let r: i64 = bills.iter().filter(|b| b.receivable).map(|b| b.pending).sum();
            let p: i64 = bills.iter().filter(|b| !b.receivable).map(|b| b.pending).sum();
            to_receive += r;
            to_pay += p;
            m["receivable_paise"] = json!(r);
            m["payable_paise"] = json!(p);
            m["overdue_paise"] = json!(bills.iter().filter(|b| b.receivable && b.overdue_days > 0).map(|b| b.pending).sum::<i64>());
            m["bills"] = json!(bills.iter().map(OpenBill::json).collect::<Vec<_>>());
        } else if sees(&money_scope) {
            m["receivable_paise"] = json!(0);
            m["payable_paise"] = json!(0);
            m["overdue_paise"] = json!(0);
            m["bills"] = json!([]);
        }
        members.push(m);
    }
    let name = members
        .iter()
        .find(|m| m["party"]["id"] == id)
        .and_then(|m| m["party"]["name"].as_str().map(str::to_string))
        .unwrap_or_default();
    Ok(json!({
        "name": name,
        "today": today,
        "members": members,
        "totals": { "receivable_paise": to_receive, "payable_paise": to_pay },
    }))
}

// ---------- combined stock ----------

#[derive(Deserialize, Default)]
pub struct StockQ {
    q: Option<String>,
    /// "in" (anything in stock), "out", "low"
    stock: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

struct StockRow {
    product: String,
    name: String,
    unit: Option<String>,
    qty: Option<i64>,
    value: Option<i64>,
    min: Option<i64>,
    match_text: String,
}

fn stock_rows(c: &Connection, co: &Company) -> rusqlite::Result<Vec<StockRow>> {
    let cost = co.ctx.perms.allows("costs", "view");
    c.prepare(
        "SELECT p.id, p.name, COALESCE(i.unit, p.unit), i.closing_qty, i.closing_paise, p.min_stock_qty,
                lower(p.name || ' ' || IFNULL(p.other_names, '') || ' ' || IFNULL(p.barcode, '') || ' ' || IFNULL(p.brand, ''))
         FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
         WHERE p.workspace_id = ?1 AND p.hidden_at IS NULL",
    )?
    .query_map([co.id()], |r| {
        let qty: Option<i64> = r.get(3)?;
        let v: Option<i64> = r.get(4)?;
        Ok(StockRow {
            product: r.get(0)?,
            name: r.get(1)?,
            unit: r.get(2)?,
            qty,
            value: if cost { v.map(|v| stock_value(qty.unwrap_or(0), v)) } else { None },
            min: r.get(5)?,
            match_text: r.get(6)?,
        })
    })?
    .collect()
}

fn same_unit(units: &[Option<&str>]) -> Option<String> {
    let first = units.first().copied().flatten()?;
    units.iter().all(|u| u.is_some_and(|u| u.eq_ignore_ascii_case(first))).then(|| first.to_string())
}

/// Stock, one row per product across the companies: each company's quantity and the total when
/// every company counts it in the same unit.
pub async fn stock(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<StockQ>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let links = product_links(c, &org, &all)?;
                let mut by_id: HashMap<String, (usize, StockRow)> = HashMap::new();
                let mut value_all = true;
                let mut companies_seen = Vec::new();
                for (ci, co) in all.iter().enumerate().filter(|(_, c)| c.included && c.ctx.perms.allows("inventory", "view")) {
                    value_all &= co.ctx.perms.allows("costs", "view");
                    companies_seen.push(co.tag());
                    for r in stock_rows(c, co)? {
                        by_id.insert(r.product.clone(), (ci, r));
                    }
                }
                let sees_value = value_all && !companies_seen.is_empty();
                let term = q.q.as_deref().unwrap_or("").trim().to_lowercase();
                let mut out = Vec::new();
                let mut total_value = 0i64;
                for members in links.members().values() {
                    let rows: Vec<&(usize, StockRow)> = members.iter().filter_map(|&i| by_id.get(&links.recs[i].id)).collect();
                    if rows.is_empty() {
                        continue;
                    }
                    total_value += rows.iter().filter_map(|(_, r)| r.value).sum::<i64>();
                    if !term.is_empty() && !rows.iter().any(|(_, r)| r.match_text.contains(&term)) {
                        continue;
                    }
                    let units: Vec<Option<&str>> = rows.iter().map(|(_, r)| r.unit.as_deref()).collect();
                    let unit = same_unit(&units);
                    let total_qty = unit.as_ref().map(|_| rows.iter().map(|(_, r)| r.qty.unwrap_or(0)).sum::<i64>());
                    let any_in = rows.iter().any(|(_, r)| r.qty.unwrap_or(0) > 0);
                    let any_low = rows.iter().any(|(_, r)| r.qty.unwrap_or(0) > 0 && r.min.is_some_and(|m| r.qty.unwrap_or(0) < m));
                    let keep = match q.stock.as_deref() {
                        Some("in") => any_in,
                        Some("out") => !any_in && rows.iter().any(|(_, r)| r.qty.is_some()),
                        Some("low") => any_low,
                        _ => true,
                    };
                    if !keep {
                        continue;
                    }
                    let value: Option<i64> = rows.iter().map(|(_, r)| r.value).sum();
                    out.push(json!({
                        "name": rows[0].1.name,
                        "product_id": rows[0].1.product,
                        "unit": unit,
                        "units_differ": unit.is_none() && units.iter().flatten().collect::<HashSet<_>>().len() > 1,
                        "total_qty": total_qty,
                        "value_paise": value,
                        "low": any_low,
                        "companies": rows.iter().map(|(ci, r)| {
                            let mut v = json!({ "company": all[*ci].tag(), "product_id": r.product, "name": r.name, "unit": r.unit, "qty": r.qty });
                            if let Some(val) = r.value {
                                v["value_paise"] = json!(val);
                            }
                            v
                        }).collect::<Vec<_>>(),
                    }));
                }
                out.sort_by(|a, b| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase()));
                let total = out.len();
                let (limit, offset) = (q.limit.unwrap_or(50).clamp(1, 500) as usize, q.offset.unwrap_or(0).max(0) as usize);
                let mut resp = json!({
                    "products": out.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),
                    "total": total,
                    "companies": companies_seen,
                    "sees_value": sees_value,
                });
                if sees_value {
                    resp["value_paise"] = json!(total_value);
                }
                Ok::<_, ApiError>(Json(resp))
            })
        })
        .await
}

/// One product across the companies, with stock by godown in each.
pub async fn product(State(state): State<AppState>, ctx: WsCtx, Path((_, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let home = all
                    .iter()
                    .position(|co| {
                        co.ctx.perms.allows("inventory", "view")
                            && c.query_row("SELECT EXISTS (SELECT 1 FROM product WHERE workspace_id = ?1 AND id = ?2)", params![co.id(), id], |r| r.get::<_, bool>(0)).unwrap_or(false)
                    })
                    .ok_or(ApiError::NotFound)?;
                let links = product_links(c, &org, &all)?;
                let ids: Vec<(usize, String)> = match links.find(&id) {
                    Some(i) => links.members().remove(&links.group[i]).unwrap_or_default().into_iter().map(|j| (links.recs[j].company, links.recs[j].id.clone())).collect(),
                    None => vec![(home, id.clone())],
                };
                let mut members = Vec::new();
                for (ci, pid) in ids {
                    let co = &all[ci];
                    if !co.ctx.perms.allows("inventory", "view") {
                        continue;
                    }
                    let cost = co.ctx.perms.allows("costs", "view");
                    #[allow(clippy::type_complexity)]
                    let row: Option<(String, Option<String>, Option<i64>, Option<i64>, Option<String>)> = c
                        .query_row(
                            "SELECT p.name, COALESCE(i.unit, p.unit), i.closing_qty, i.closing_paise, i.name
                             FROM product p LEFT JOIN tally_stock_item i ON i.workspace_id = p.workspace_id AND i.guid = p.tally_item_guid
                             WHERE p.workspace_id = ?1 AND p.id = ?2",
                            params![co.id(), pid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )
                        .optional()?;
                    let Some((name, unit, qty, val, item)) = row else { continue };
                    let godowns: Vec<Value> = match &item {
                        Some(item) => c
                            .prepare("SELECT godown, SUM(closing_qty), SUM(closing_paise) FROM tally_godown_stock WHERE workspace_id = ?1 AND item = ?2 GROUP BY godown ORDER BY godown COLLATE NOCASE")?
                            .query_map(params![co.id(), item], |r| {
                                let q: i64 = r.get(1)?;
                                let mut g = json!({ "godown": r.get::<_, String>(0)?, "qty": q });
                                if cost {
                                    g["value_paise"] = json!(stock_value(q, r.get(2)?));
                                }
                                Ok(g)
                            })?
                            .collect::<rusqlite::Result<_>>()?,
                        None => vec![],
                    };
                    let mut m = json!({ "company": co.tag(), "product_id": pid, "name": name, "unit": unit, "qty": qty, "in_tally": item.is_some(), "godowns": godowns });
                    if cost {
                        m["value_paise"] = json!(val.map(|v| stock_value(qty.unwrap_or(0), v)));
                    }
                    members.push(m);
                }
                let units: Vec<Option<&str>> = members.iter().map(|m| m["unit"].as_str()).collect();
                let unit = same_unit(&units);
                let total = unit.as_ref().map(|_| members.iter().map(|m| m["qty"].as_i64().unwrap_or(0)).sum::<i64>());
                let name = members.iter().find(|m| m["product_id"] == id.as_str()).and_then(|m| m["name"].as_str()).unwrap_or("").to_string();
                Ok::<_, ApiError>(Json(json!({ "name": name, "unit": unit, "total_qty": total, "members": members })))
            })
        })
        .await
}

// ---------- linking and unlinking ----------

#[derive(Deserialize, Default)]
pub struct LinksQ {
    /// party (default) | product
    kind: Option<String>,
    q: Option<String>,
}

fn kind_of(k: Option<&str>) -> ApiResult<(&'static str, &'static str)> {
    match k.unwrap_or("party") {
        "party" => Ok(("party", "parties")),
        "product" => Ok(("product", "inventory")),
        _ => Err(ApiError::BadRequest("kind must be party or product".into())),
    }
}

/// Linked groups (records in more than one company) and same-name suggestions to confirm.
pub async fn links(State(state): State<AppState>, ctx: WsCtx, Query(q): Query<LinksQ>) -> ApiResult<Json<Value>> {
    let (kind, module) = kind_of(q.kind.as_deref())?;
    state
        .db(move |s| {
            s.store.read(|c| {
                let (org, all) = companies(c, &ctx)?;
                let links = if kind == "party" { party_links(c, &org, &all)? } else { product_links(c, &org, &all)? };
                // Only records the person may see, in companies where they may see that module.
                let mut visible: HashSet<String> = HashSet::new();
                for co in all.iter().filter(|c| c.included) {
                    if kind == "party" {
                        if let Some(scope) = co.party_scope("parties") {
                            visible.extend(visible_party_ids(c, co.id(), &scope)?);
                        }
                    } else if co.ctx.perms.allows("inventory", "view") {
                        visible.extend(links.recs.iter().filter(|r| all[r.company].id() == co.id()).map(|r| r.id.clone()));
                    }
                }
                let edits = |ci: usize| all[ci].ctx.perms.allows(module, "edit");
                let term = q.q.as_deref().unwrap_or("").trim().to_lowercase();
                let rec = |i: usize| {
                    let r = &links.recs[i];
                    json!({ "id": r.id, "name": r.name, "company": all[r.company].tag() })
                };
                let mut groups = Vec::new();
                for members in links.members().values() {
                    let seen: Vec<usize> = members.iter().copied().filter(|&i| visible.contains(&links.recs[i].id)).collect();
                    if seen.iter().map(|&i| links.recs[i].company).collect::<HashSet<_>>().len() < 2 {
                        continue;
                    }
                    if !term.is_empty() && !seen.iter().any(|&i| links.recs[i].name.to_lowercase().contains(&term)) {
                        continue;
                    }
                    let why = |i: usize| -> &'static str {
                        let r = &links.recs[i];
                        let shares = |p: &str| seen.iter().any(|&j| j != i && links.recs[j].company != r.company && r.keys.iter().any(|k| k.starts_with(p) && links.recs[j].keys.contains(k)));
                        if shares("g:") {
                            "Same GSTIN"
                        } else if shares("m:") {
                            "Same mobile number"
                        } else if shares("b:") {
                            "Same barcode"
                        } else if shares("n:") {
                            "Same name"
                        } else {
                            "Linked by hand"
                        }
                    };
                    groups.push(json!({
                        "name": links.recs[seen[0]].name,
                        "members": seen.iter().map(|&i| { let mut v = rec(i); v["why"] = json!(why(i)); v["can_unlink"] = json!(seen.iter().all(|&j| edits(links.recs[j].company))); v }).collect::<Vec<_>>(),
                    }));
                }
                groups.sort_by(|a, b| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase()));
                let suggestions: Vec<Value> = links
                    .suggestions
                    .iter()
                    .filter(|(a, b)| visible.contains(&links.recs[*a].id) && visible.contains(&links.recs[*b].id))
                    .filter(|(a, b)| term.is_empty() || links.recs[*a].name.to_lowercase().contains(&term) || links.recs[*b].name.to_lowercase().contains(&term))
                    .map(|&(a, b)| json!({ "a": rec(a), "b": rec(b), "why": "Same name", "can_decide": edits(links.recs[a].company) && edits(links.recs[b].company) }))
                    .collect();
                let total_groups = groups.len();
                groups.truncate(300);
                Ok::<_, ApiError>(Json(json!({ "kind": kind, "groups": groups, "total_groups": total_groups, "suggestions": suggestions })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct Decide {
    kind: Option<String>,
    /// Two records in different companies: decide whether they are the same.
    a: Option<String>,
    b: Option<String>,
    /// "same" or "different"
    decision: Option<String>,
    /// Take this record out of its linked group (marks it different from every other member).
    unlink: Option<String>,
}

/// Link two records, keep them apart, or take one record out of its group. Needs edit rights
/// (parties.edit or inventory.edit) in every company involved.
pub async fn decide(State(state): State<AppState>, ctx: WsCtx, Json(b): Json<Decide>) -> ApiResult<Json<Value>> {
    let (kind, module) = kind_of(b.kind.as_deref())?;
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (org, all) = companies(tx, &ctx)?;
                let links = if kind == "party" { party_links(tx, &org, &all)? } else { product_links(tx, &org, &all)? };
                let find = |id: &str| links.find(id).ok_or(ApiError::NotFound);
                let may = |i: usize| -> ApiResult<()> {
                    let co = &all[links.recs[i].company];
                    if !co.ctx.perms.allows(module, "edit") {
                        return Err(ApiError::Forbidden);
                    }
                    if kind == "party" {
                        let sc = co.party_scope("parties").ok_or(ApiError::Forbidden)?;
                        if !sc.allows_party(tx, co.id(), &links.recs[i].id)? {
                            return Err(ApiError::NotFound);
                        }
                    }
                    Ok(())
                };
                let now = now_ms();
                let set = |x: usize, y: usize, same: bool| -> ApiResult<()> {
                    let (p, q) = pair(&links.recs[x].id, &links.recs[y].id);
                    tx.execute(
                        "INSERT INTO cross_link (organisation_id, kind, a_id, b_id, decision, decided_by, decided_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT (kind, a_id, b_id) DO UPDATE SET decision = excluded.decision, decided_by = excluded.decided_by, decided_at = excluded.decided_at",
                        params![org, kind, p, q, if same { "same" } else { "different" }, ctx.auth.user_id, now],
                    )?;
                    for i in [x, y] {
                        let co = &all[links.recs[i].company];
                        co.ctx.audit(tx, if same { "companies.linked" } else { "companies.kept_apart" }, kind, Some(&links.recs[i].id),
                            json!({ "with": links.recs[if i == x { y } else { x }].id, "with_company": all[links.recs[if i == x { y } else { x }].company].name }))?;
                    }
                    Ok(())
                };
                if let Some(id) = b.unlink.as_deref() {
                    let i = find(id)?;
                    let others: Vec<usize> = links.members().remove(&links.group[i]).unwrap_or_default().into_iter().filter(|&j| j != i && links.recs[j].company != links.recs[i].company).collect();
                    may(i)?;
                    for &j in &others {
                        may(j)?;
                    }
                    for j in others {
                        set(i, j, false)?;
                    }
                    return Ok(super::ok());
                }
                let (Some(a), Some(bb)) = (b.a.as_deref(), b.b.as_deref()) else {
                    return Err(ApiError::BadRequest("say which two records, or which one to unlink".into()));
                };
                let same = match b.decision.as_deref() {
                    Some("same") => true,
                    Some("different") => false,
                    _ => return Err(ApiError::BadRequest("decision must be same or different".into())),
                };
                let (x, y) = (find(a)?, find(bb)?);
                if links.recs[x].company == links.recs[y].company {
                    return Err(ApiError::BadRequest("both are in the same company; only records in different companies can be linked".into()));
                }
                may(x)?;
                may(y)?;
                set(x, y, same)?;
                Ok(super::ok())
            })
        })
        .await
}

// ---------- for the phone's offline pack ----------

/// For each party of this business the person may see: what its linked parties in the other
/// companies owe and are owed (only companies and parties the person may see there).
pub fn other_companies(c: &Connection, ctx: &WsCtx, party_ids: &HashSet<String>) -> ApiResult<HashMap<String, Vec<Value>>> {
    let (org, all) = companies(c, ctx)?;
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    if all.len() < 2 || !all.iter().any(|co| co.id() == ctx.workspace_id && co.included) {
        return Ok(out);
    }
    let links = party_links(c, &org, &all)?;
    let today = books::india_today(now_ms());
    // Balances in the other companies, per party, computed once per company.
    let mut sums: HashMap<String, (i64, i64)> = HashMap::new();
    for co in all.iter().filter(|co| co.included && co.id() != ctx.workspace_id) {
        let Some(scope) = co.party_scope("receivables") else { continue };
        for b in books::open_bills(c, co.id(), &scope, None, None, &today)? {
            if let Some(p) = &b.party {
                let e = sums.entry(p.id.clone()).or_default();
                if b.receivable {
                    e.0 += b.pending;
                } else {
                    e.1 += b.pending;
                }
            }
        }
    }
    let members = links.members();
    for (i, r) in links.recs.iter().enumerate() {
        if all[r.company].id() != ctx.workspace_id || !party_ids.contains(&r.id) {
            continue;
        }
        let list: Vec<Value> = members[&links.group[i]]
            .iter()
            .filter(|&&j| links.recs[j].company != r.company)
            .filter_map(|&j| {
                let (rec, pay) = sums.get(&links.recs[j].id).copied()?;
                Some(json!({ "company": all[links.recs[j].company].name, "receivable_paise": rec, "payable_paise": pay }))
            })
            .collect();
        if !list.is_empty() {
            out.insert(r.id.clone(), list);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(company: usize, id: &str, name: &str, keys: &[&str]) -> Rec {
        Rec { company, id: id.into(), name: name.into(), keys: keys.iter().map(|s| s.to_string()).collect(), hints: vec![format!("n:{}", norm_name(name))] }
    }

    #[test]
    fn names_and_mobiles() {
        assert_eq!(norm_name("M/s. Ganesh  Agencies."), "ganesh agencies");
        assert_eq!(norm_name("MS Ganesh Agencies"), "ganesh agencies");
        assert_eq!(norm_name("Ms"), "ms");
        assert_eq!(mobiles("+91 98450-12345, 2345 6789 / 9886012345"), vec!["9845012345", "9886012345"]);
        assert!(mobiles("2345678").is_empty());
            }

    #[test]
    fn links_across_companies_only_and_respect_decisions() {
        let recs = vec![
            rec(0, "a1", "Ganesh Agencies", &["g:29ABCDE1234F1Z5"]),
            rec(1, "b1", "Ganesh Agencies Mysuru", &["g:29ABCDE1234F1Z5"]),
            rec(2, "c1", "Ganesh Agencies", &[]),
            rec(0, "a2", "Lakshmi Stores", &["m:9845012345"]),
            rec(0, "a3", "Lakshmi Traders", &["m:9845012345"]),
            rec(1, "b2", "Shree Metals", &[]),
            rec(2, "c2", "Shree Metals", &[]),
        ];
        let l = Links::build(recs.clone(), &HashMap::new());
        assert_eq!(l.group[0], l.group[1], "same GSTIN links");
        assert_ne!(l.group[0], l.group[2], "same name only suggests");
        assert_ne!(l.group[3], l.group[4], "two parties of one company are not linked to each other");
        assert_eq!(l.suggestions.len(), 2, "{:?}", l.suggestions);

        let mut d = HashMap::new();
        d.insert(pair("a1", "b1"), false);
        d.insert(pair("b2", "c2"), true);
        d.insert(pair("a1", "c1"), false);
        let l = Links::build(recs, &d);
        assert_ne!(l.group[0], l.group[1], "kept apart");
        assert_eq!(l.group[5], l.group[6], "linked by hand");
        // a1/c1 decided different; b1/c1 still a suggestion (b1 is not named exactly the same).
        assert!(l.suggestions.is_empty(), "{:?}", l.suggestions);
    }

    #[test]
    fn a_too_common_key_links_nothing() {
        let recs: Vec<Rec> = (0..=COMMON_KEY).map(|i| rec(i % 3, &format!("p{i}"), &format!("Party {i}"), &["m:9999999999"])).collect();
        let l = Links::build(recs, &HashMap::new());
        assert_eq!(l.members().len(), COMMON_KEY + 1);
    }

    #[test]
    fn units() {
        assert_eq!(same_unit(&[Some("Nos"), Some("nos")]).as_deref(), Some("Nos"));
        assert_eq!(same_unit(&[Some("Nos"), Some("Box")]), None);
        assert_eq!(same_unit(&[Some("Nos"), None]), None);
    }
}
