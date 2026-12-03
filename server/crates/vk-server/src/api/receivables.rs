//! Receivables and payables: who owes what and for how long, by party or by bill, with ageing,
//! due dates and disputes. Read from the Tally copy; each person sees only their parties.
//!
//! Also the dashboard: the same figures, shaped by role.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::extract::{Query, State};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;

use super::books::{self, OpenBill, PartyScope};
use crate::error::ApiResult;
use crate::state::AppState;
use crate::tally::{freshness, load_link};
use crate::ws::WsCtx;

#[derive(Deserialize, Default)]
pub struct Q {
    /// receivable (default) | payable
    side: Option<String>,
    /// party (default) | bill
    by: Option<String>,
    q: Option<String>,
    group_id: Option<String>,
    territory_id: Option<String>,
    person: Option<String>,
    /// 0_30 | 31_60 | 61_90 | over_90 | no_date
    bucket: Option<String>,
    #[serde(default)]
    overdue: bool,
    limit: Option<i64>,
    offset: Option<i64>,
}

fn keep(b: &OpenBill, q: &Q) -> bool {
    let term = q.q.as_deref().unwrap_or("").trim().to_lowercase();
    let p = b.party.as_ref();
    (term.is_empty()
        || b.ledger.to_lowercase().contains(&term)
        || b.bill.to_lowercase().contains(&term)
        || p.is_some_and(|p| p.name.to_lowercase().contains(&term)))
        && q.group_id
            .as_deref()
            .is_none_or(|g| g.is_empty() || p.and_then(|p| p.group_id.as_deref()) == Some(g))
        && q.territory_id
            .as_deref()
            .is_none_or(|t| t.is_empty() || p.and_then(|p| p.territory_id.as_deref()) == Some(t))
        && q.person.as_deref().is_none_or(|u| {
            u.is_empty()
                || p.is_some_and(|p| {
                    p.collector_id.as_deref() == Some(u) || p.salesperson_id.as_deref() == Some(u)
                })
        })
        && q.bucket
            .as_deref()
            .is_none_or(|k| k.is_empty() || b.bucket() == k)
        && (!q.overdue || b.overdue_days > 0)
}

pub async fn list(
    State(state): State<AppState>,
    ctx: WsCtx,
    Query(q): Query<Q>,
) -> ApiResult<Json<Value>> {
    let scope = PartyScope::new(&ctx, ctx.require("receivables", "view")?);
    let ws = ctx.workspace_id.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let today = books::india_today(now_ms());
                let receivable = q.side.as_deref() != Some("payable");
                let all = books::open_bills(c, &ws, &scope, Some(receivable), None, &today)?;
                let bills: Vec<&OpenBill> = all.iter().filter(|b| keep(b, &q)).collect();
                let summary = books::ageing(&bills.iter().map(|b| (*b).clone()).collect::<Vec<_>>());
                let (limit, offset) = (q.limit.unwrap_or(100).clamp(1, 1000) as usize, q.offset.unwrap_or(0).max(0) as usize);
                let link = load_link(c, &ws)?;
                let fresh = freshness(link.as_ref(), now_ms());
                // Received in Vahikosha, not yet in Tally (shown beside Tally's figures, never mixed in).
                let (by_party, by_bill) = if receivable { super::money::received_not_in_tally(c, &ws)? } else { Default::default() };
                if q.by.as_deref() == Some("bill") {
                    let total = bills.len();
                    let rows: Vec<Value> = bills
                        .iter()
                        .skip(offset)
                        .take(limit)
                        .map(|b| {
                            let mut v = b.json();
                            let k = b.party.as_ref().map(|p| (p.id.clone(), b.bill.clone()));
                            v["received_not_in_tally_paise"] = json!(k.and_then(|k| by_bill.get(&k).copied()).unwrap_or(0));
                            v
                        })
                        .collect();
                    return Ok(Json(json!({ "bills": rows, "total": total, "summary": summary, "today": today, "freshness": fresh })));
                }
                // By party: one row per ledger, largest first.
                let mut by: HashMap<&str, (Vec<&OpenBill>, i64, i64, i64)> = HashMap::new();
                for b in &bills {
                    let e = by.entry(b.ledger.as_str()).or_default();
                    e.0.push(b);
                    e.1 += b.pending;
                    if b.overdue_days > 0 {
                        e.2 += b.pending;
                    }
                    e.3 = e.3.max(b.overdue_days);
                }
                #[allow(clippy::type_complexity)]
                let mut rows: Vec<(&str, (Vec<&OpenBill>, i64, i64, i64))> = by.into_iter().collect();
                rows.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(b.0)));
                let total = rows.len();
                let out: Vec<Value> = rows
                    .into_iter()
                    .skip(offset)
                    .take(limit)
                    .map(|(ledger, (list, pending, overdue, oldest))| {
                        let p = list[0].party.as_ref();
                        let mut buckets: BTreeMap<&str, i64> = BTreeMap::new();
                        for b in &list {
                            *buckets.entry(b.bucket()).or_default() += b.pending;
                        }
                        json!({
                            "ledger": ledger,
                            "party": p.map(|p| json!({ "id": p.id, "name": p.name, "phone": p.phone, "collector": p.collector })),
                            "bills": list.len(),
                            "pending_paise": pending,
                            "overdue_paise": overdue,
                            "oldest_overdue_days": oldest,
                            "disputed": list.iter().any(|b| b.disputed),
                            "buckets": buckets,
                            "received_not_in_tally_paise": p.and_then(|p| by_party.get(&p.id).copied()).unwrap_or(0),
                        })
                    })
                    .collect();
                Ok(Json(json!({ "parties": out, "total": total, "summary": summary, "today": today, "freshness": fresh })))
            })
        })
        .await
}

/// Follow-up counts for a person (or everyone): due today or earlier, promises due, broken.
fn follow_up_counts(
    c: &Connection,
    ws: &str,
    scope: &PartyScope,
    me: Option<&str>,
    today: &str,
) -> rusqlite::Result<Value> {
    let mine = me
        .map(|u| {
            format!(
                " AND (f.assigned_to = '{u}' OR (f.assigned_to IS NULL AND f.created_by = '{u}'))"
            )
        })
        .unwrap_or_default();
    let (due, promises_due, promises_broken): (i64, i64, i64) = c.query_row(
        &format!(
            "SELECT COUNT(*) FILTER (WHERE f.kind IN ('call', 'visit', 'note') AND f.next_date <= ?2),
                    COUNT(*) FILTER (WHERE f.kind = 'promise' AND f.promise_date = ?2),
                    COUNT(*) FILTER (WHERE f.kind = 'promise' AND f.promise_date < ?2)
             FROM follow_up f JOIN party p ON p.id = f.party_id
             WHERE f.workspace_id = ?1 AND f.status = 'open' AND {}{mine}",
            scope.sql()
        ),
        params![ws, today],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let disputes: i64 = c.query_row(
        &format!("SELECT COUNT(*) FROM follow_up f JOIN party p ON p.id = f.party_id WHERE f.workspace_id = ?1 AND f.kind = 'dispute' AND f.status = 'open' AND {}", scope.sql()),
        [ws],
        |r| r.get(0),
    )?;
    Ok(
        json!({ "due_today": due, "promises_due_today": promises_due, "promises_broken": promises_broken, "open_disputes": disputes }),
    )
}

/// The dashboard's numbers. What a person sees follows their role and scope: the Owner sees the
/// whole business, a collector sees their own parties and their own day.
pub async fn dashboard(State(state): State<AppState>, ctx: WsCtx) -> ApiResult<Json<Value>> {
    ctx.require("dashboard", "view")?;
    let money = ctx.perms.scope("receivables", "view");
    let parties = ctx.perms.scope("parties", "view");
    let tally_view = ctx.perms.allows("tally", "view");
    let ws = ctx.workspace_id.clone();
    let me = ctx.auth.user_id.clone();
    let ctx2 = ctx.clone();
    state
        .db(move |s| {
            s.store.read(|c| {
                let now = now_ms();
                let today = books::india_today(now);
                let mut out = json!({ "today": today, "role": ctx2.role_code });
                if let Some(sc) = money {
                    let scope = PartyScope::new(&ctx2, sc);
                    let bills = books::open_bills(c, &ws, &scope, None, None, &today)?;
                    let (rec, pay): (Vec<OpenBill>, Vec<OpenBill>) = bills.into_iter().partition(|b| b.receivable);
                    out["receivable"] = books::ageing(&rec);
                    let week = books::add_days(&today, 7).unwrap_or_else(|| today.clone());
                    let pay_due: i64 = pay.iter().filter(|b| b.due_date.as_deref().is_some_and(|d| d <= week.as_str())).map(|b| b.pending).sum();
                    out["payable"] = json!({ "total_paise": pay.iter().map(|b| b.pending).sum::<i64>(), "due_7_days_paise": pay_due });
                    // Biggest overdue parties, to chase first.
                    let mut by: HashMap<&str, (i64, i64, Option<&books::PartyRef>)> = HashMap::new();
                    for b in rec.iter().filter(|b| b.overdue_days > 0 && !b.disputed) {
                        let e = by.entry(b.ledger.as_str()).or_insert((0, 0, b.party.as_ref()));
                        e.0 += b.pending;
                        e.1 = e.1.max(b.overdue_days);
                    }
                    let mut top: Vec<_> = by.into_iter().collect();
                    top.sort_by_key(|x| std::cmp::Reverse(x.1.0));
                    out["top_overdue"] = json!(top.into_iter().take(5).map(|(l, (amt, days, p))| json!({
                        "ledger": l, "party": p.map(|p| json!({ "id": p.id, "name": p.name, "phone": p.phone })),
                        "overdue_paise": amt, "oldest_overdue_days": days,
                    })).collect::<Vec<_>>());
                    // Collections, from Tally receipts (only the person's parties unless they see all).
                    let from = books::add_days(&today, -29).unwrap_or_else(|| today.clone());
                    let month_start = format!("{}-01", &today[..7]);
                    let start = from.as_str().min(month_start.as_str()).to_string();
                    let only: Option<HashSet<String>> = if scope.is_all() { None } else { Some(super::parties::ledger_names(c, &ws, &scope)?) };
                    let days = books::tally_receipts_by_day(c, &ws, &start, &today, only.as_ref())?;
                    let mut trend = Vec::new();
                    let mut d = from.clone();
                    while d.as_str() <= today.as_str() {
                        trend.push(json!({ "date": d, "paise": days.get(&d).copied().unwrap_or(0) }));
                        d = books::add_days(&d, 1).unwrap_or_else(|| "9999-12-31".into());
                    }
                    out["collections"] = json!({
                        "today_paise": days.get(&today).copied().unwrap_or(0),
                        "month_paise": days.iter().filter(|(k, _)| k.as_str() >= month_start.as_str()).map(|(_, v)| v).sum::<i64>(),
                        "trend": trend,
                        "source": "tally",
                    });
                }
                if let Some(sc) = parties {
                    let scope = PartyScope::new(&ctx2, sc);
                    out["follow_ups"] = follow_up_counts(c, &ws, &scope, (!scope.is_all()).then_some(me.as_str()), &today)?;
                    out["my_follow_ups"] = follow_up_counts(c, &ws, &scope, Some(me.as_str()), &today)?;
                    out["parties"] = json!(c.query_row(
                        &format!("SELECT COUNT(*) FROM party p WHERE p.workspace_id = ?1 AND p.archived_at IS NULL AND {}", scope.sql()),
                        [&ws],
                        |r| r.get::<_, i64>(0),
                    )?);
                }
                if tally_view {
                    let link = load_link(c, &ws)?;
                    out["tally"] = json!({
                        "company": link.as_ref().and_then(|l| l.company_name.clone()),
                        "freshness": freshness(link.as_ref(), now),
                    });
                }
                Ok(Json(out))
            })
        })
        .await
}
