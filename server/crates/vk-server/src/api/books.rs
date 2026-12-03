//! Shared money helpers for parties, receivables, follow-ups and the dashboard: today's date in
//! India, which parties a person may see, and pending bills with their age and due date.
//!
//! Pending bills come from the Tally copy (tally_outstanding). Nothing here writes to Tally.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use time::Date;
use time::macros::format_description;

use crate::perms::Scope;
use crate::ws::WsCtx;

const ISO: &[time::format_description::FormatItem<'static>] =
    format_description!("[year]-[month]-[day]");

/// Today's date in India (UTC+5:30), "YYYY-MM-DD".
pub fn india_today(now_ms: i64) -> String {
    let ist = now_ms / 1000 + 5 * 3600 + 30 * 60;
    let d =
        time::OffsetDateTime::from_unix_timestamp(ist).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    d.date().format(ISO).unwrap_or_default()
}

pub fn parse_date(s: &str) -> Option<Date> {
    Date::parse(s, ISO).ok()
}

pub fn fmt_date(d: Date) -> String {
    d.format(ISO).unwrap_or_default()
}

pub fn add_days(iso: &str, days: i64) -> Option<String> {
    Some(fmt_date(parse_date(iso)? + time::Duration::days(days)))
}

/// Whole days from `a` to `b` (positive when b is later).
pub fn days_between(a: &str, b: &str) -> Option<i64> {
    Some((parse_date(b)? - parse_date(a)?).whole_days())
}

pub fn valid_date(s: &str) -> bool {
    parse_date(s).is_some()
}

/// Days in a Tally credit period like "30 Days". Other forms are not counted.
pub fn credit_days(period: Option<&str>) -> Option<i64> {
    let p = period?.trim();
    let n: i64 = p.split_whitespace().next()?.parse().ok()?;
    (0..=3650).contains(&n).then_some(n)
}

/// IDs made by the server are safe to place in SQL text; anything else is refused.
fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Which parties a person may see for an action, as a SQL condition on the party table `p`.
///
/// - Workspace: every party.
/// - Branch: parties of the person's branches (all, if not limited to branches), plus their own.
/// - Own: parties where the person is the salesperson or the collector.
#[derive(Debug, Clone)]
pub struct PartyScope {
    pub scope: Scope,
    pub user_id: String,
    pub branches: Vec<String>,
}

impl PartyScope {
    pub fn new(ctx: &WsCtx, scope: Scope) -> Self {
        Self {
            scope,
            user_id: ctx.auth.user_id.clone(),
            branches: ctx.branches.clone(),
        }
    }

    pub fn is_all(&self) -> bool {
        self.scope == Scope::Workspace || (self.scope == Scope::Branch && self.branches.is_empty())
    }

    /// SQL condition on alias `p` (a party row). Always safe to paste: IDs are checked.
    pub fn sql(&self) -> String {
        if self.is_all() {
            return "1".into();
        }
        let me = if safe_id(&self.user_id) {
            self.user_id.as_str()
        } else {
            "-"
        };
        let own = format!("(p.collector_id = '{me}' OR p.salesperson_id = '{me}')");
        match self.scope {
            Scope::Own => own,
            _ => {
                let list: Vec<String> = self
                    .branches
                    .iter()
                    .filter(|b| safe_id(b))
                    .map(|b| format!("'{b}'"))
                    .collect();
                format!(
                    "(p.branch_id IN ({}) OR {own})",
                    if list.is_empty() {
                        "''".into()
                    } else {
                        list.join(",")
                    }
                )
            }
        }
    }

    pub fn allows_party(&self, c: &Connection, ws: &str, party_id: &str) -> rusqlite::Result<bool> {
        c.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM party p WHERE p.workspace_id = ?1 AND p.id = ?2 AND {})", self.sql()),
            params![ws, party_id],
            |r| r.get(0),
        )
    }
}

/// A party as the money screens need it, keyed by its Tally ledger name.
#[derive(Debug, Clone)]
pub struct PartyRef {
    pub id: String,
    pub name: String,
    pub group: Option<String>,
    pub group_id: Option<String>,
    pub territory: Option<String>,
    pub territory_id: Option<String>,
    pub collector_id: Option<String>,
    pub collector: Option<String>,
    pub salesperson_id: Option<String>,
    pub credit_days: Option<i64>,
    pub phone: Option<String>,
}

/// Parties in scope that have a Tally ledger: ledger name -> party.
pub fn parties_by_ledger(
    c: &Connection,
    ws: &str,
    scope: &PartyScope,
) -> rusqlite::Result<HashMap<String, PartyRef>> {
    let sql = format!(
        "SELECT l.name, p.id, p.name, g.name, p.group_id, t.name, p.territory_id, p.collector_id, u.display_name,
                p.salesperson_id, p.credit_days, COALESCE(l.mobile, l.phone, p.phone)
         FROM party p
         JOIN tally_ledger l ON l.workspace_id = p.workspace_id AND l.guid = p.tally_ledger_guid
         LEFT JOIN party_group g ON g.id = p.group_id
         LEFT JOIN territory t ON t.id = p.territory_id
         LEFT JOIN app_user u ON u.id = p.collector_id
         WHERE p.workspace_id = ?1 AND {}",
        scope.sql()
    );
    let mut out = HashMap::new();
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map([ws], |r| {
        Ok((
            r.get::<_, String>(0)?,
            PartyRef {
                id: r.get(1)?,
                name: r.get(2)?,
                group: r.get(3)?,
                group_id: r.get(4)?,
                territory: r.get(5)?,
                territory_id: r.get(6)?,
                collector_id: r.get(7)?,
                collector: r.get(8)?,
                salesperson_id: r.get(9)?,
                credit_days: r.get(10)?,
                phone: r.get(11)?,
            },
        ))
    })?;
    for row in rows {
        let (ledger, p) = row?;
        out.insert(ledger, p);
    }
    Ok(out)
}

/// One pending bill, with what the screens show about it.
#[derive(Debug, Clone)]
pub struct OpenBill {
    pub ledger: String,
    pub bill: String,
    /// Always positive: what is still to receive (receivable side) or to pay (payable side).
    pub pending: i64,
    pub receivable: bool,
    pub bill_date: Option<String>,
    pub due_date: Option<String>,
    pub days_old: Option<i64>,
    pub overdue_days: i64,
    pub party: Option<PartyRef>,
    pub disputed: bool,
}

impl OpenBill {
    pub fn bucket(&self) -> &'static str {
        match self.days_old {
            None => "no_date",
            Some(d) if d <= 30 => "0_30",
            Some(d) if d <= 60 => "31_60",
            Some(d) if d <= 90 => "61_90",
            Some(_) => "over_90",
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "ledger": self.ledger,
            "bill": self.bill,
            "pending_paise": self.pending,
            "side": if self.receivable { "receivable" } else { "payable" },
            "bill_date": self.bill_date,
            "due_date": self.due_date,
            "days_old": self.days_old,
            "overdue_days": self.overdue_days,
            "bucket": self.bucket(),
            "disputed": self.disputed,
            "party": self.party.as_ref().map(|p| json!({ "id": p.id, "name": p.name })),
        })
    }
}

/// Pending bills a person may see, with age, due date and dispute marks.
/// `side`: Some(true) receivable only, Some(false) payable only, None both.
pub fn open_bills(
    c: &Connection,
    ws: &str,
    scope: &PartyScope,
    side: Option<bool>,
    only_ledger: Option<&str>,
    today: &str,
) -> rusqlite::Result<Vec<OpenBill>> {
    let parties = parties_by_ledger(c, ws, scope)?;
    let disputes: HashSet<(String, String)> = c
        .prepare("SELECT party_id, IFNULL(bill_name, '') FROM follow_up WHERE workspace_id = ?1 AND kind = 'dispute' AND status = 'open'")?
        .query_map([ws], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let sign = match side {
        Some(true) => " AND pending_paise < 0",
        Some(false) => " AND pending_paise > 0",
        None => "",
    };
    let mut st = c.prepare(&format!(
        "SELECT ledger, bill_name, pending_paise, bill_date, credit_period FROM tally_outstanding
         WHERE workspace_id = ?1 AND (?2 = '' OR ledger = ?2){sign} ORDER BY bill_date, ledger, bill_name"
    ))?;
    let rows = st.query_map(params![ws, only_ledger.unwrap_or("")], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (ledger, bill, pending, bill_date, period) = row?;
        let party = parties.get(&ledger).cloned();
        if party.is_none() && !scope.is_all() {
            continue;
        }
        let days = credit_days(period.as_deref())
            .or(party.as_ref().and_then(|p| p.credit_days))
            .unwrap_or(0);
        let due_date = bill_date.as_deref().and_then(|d| add_days(d, days));
        let days_old = bill_date.as_deref().and_then(|d| days_between(d, today));
        let overdue_days = due_date
            .as_deref()
            .and_then(|d| days_between(d, today))
            .filter(|n| *n > 0)
            .unwrap_or(0);
        let disputed = party.as_ref().is_some_and(|p| {
            disputes.contains(&(p.id.clone(), bill.clone()))
                || disputes.contains(&(p.id.clone(), String::new()))
        });
        out.push(OpenBill {
            ledger,
            bill,
            pending: pending.abs(),
            receivable: pending < 0,
            bill_date,
            due_date,
            days_old,
            overdue_days,
            party,
            disputed,
        });
    }
    Ok(out)
}

/// Ageing buckets and totals over a set of bills.
pub fn ageing(bills: &[OpenBill]) -> Value {
    let mut b: HashMap<&str, i64> = HashMap::new();
    let (mut total, mut overdue, mut disputed) = (0i64, 0i64, 0i64);
    for x in bills {
        *b.entry(x.bucket()).or_default() += x.pending;
        total += x.pending;
        if x.overdue_days > 0 {
            overdue += x.pending;
        }
        if x.disputed {
            disputed += x.pending;
        }
    }
    let g = |k: &str| b.get(k).copied().unwrap_or(0);
    json!({
        "total_paise": total,
        "overdue_paise": overdue,
        "disputed_paise": disputed,
        "buckets": [
            { "key": "0_30", "label": "0 to 30 days", "paise": g("0_30") },
            { "key": "31_60", "label": "31 to 60 days", "paise": g("31_60") },
            { "key": "61_90", "label": "61 to 90 days", "paise": g("61_90") },
            { "key": "over_90", "label": "Over 90 days", "paise": g("over_90") },
            { "key": "no_date", "label": "No bill date", "paise": g("no_date") },
        ],
    })
}

/// SQL for the ledgers under a primary group (by Tally's reserved name), at any depth.
pub fn ledgers_under(reserved: &[&str]) -> String {
    let names: Vec<String> = reserved.iter().map(|r| format!("'{r}'")).collect();
    format!(
        "WITH RECURSIVE g(name) AS (
            SELECT name FROM tally_group WHERE workspace_id = ?1 AND deleted_in_tally = 0
              AND IFNULL(NULLIF(reserved_name, ''), name) IN ({})
            UNION SELECT t.name FROM tally_group t JOIN g ON t.parent = g.name
             WHERE t.workspace_id = ?1 AND t.deleted_in_tally = 0)
         SELECT name FROM tally_ledger WHERE workspace_id = ?1 AND deleted_in_tally = 0 AND parent IN (SELECT name FROM g)",
        names.join(",")
    )
}

/// Money received from parties in Tally, per day: credits to debtor ledgers in Receipt-class
/// vouchers. `ledgers`: only these party ledgers (None = every debtor).
pub fn tally_receipts_by_day(
    c: &Connection,
    ws: &str,
    from: &str,
    to: &str,
    ledgers: Option<&HashSet<String>>,
) -> rusqlite::Result<HashMap<String, i64>> {
    let sql = format!(
        "WITH debtors AS ({}),
         rtypes AS (SELECT 'Receipt' AS name UNION SELECT name FROM tally_master
                    WHERE workspace_id = ?1 AND kind = 'voucher_type' AND parent = 'Receipt' AND deleted_in_tally = 0)
         SELECT v.vdate, l.ledger, SUM(l.amount_paise)
         FROM tally_voucher v JOIN tally_voucher_ledger l ON l.workspace_id = v.workspace_id AND l.voucher_guid = v.guid
         WHERE v.workspace_id = ?1 AND v.vdate BETWEEN ?2 AND ?3 AND v.deleted_in_tally = 0 AND v.is_cancelled = 0
           AND v.is_optional = 0 AND v.voucher_type IN (SELECT name FROM rtypes)
           AND l.amount_paise > 0 AND l.ledger IN (SELECT name FROM debtors)
         GROUP BY v.vdate, l.ledger",
        ledgers_under(&["Sundry Debtors"])
    );
    let mut out: HashMap<String, i64> = HashMap::new();
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map(params![ws, from, to], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (day, ledger, amt) = row?;
        if ledgers.is_none_or(|set| set.contains(&ledger)) {
            *out.entry(day).or_default() += amt;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_india() {
        // 2026-12-01 20:00 UTC is already 2 Dec in India.
        assert_eq!(india_today(1_796_155_200_000), "2026-12-02");
        assert_eq!(add_days("2026-11-25", 30).as_deref(), Some("2026-12-25"));
        assert_eq!(days_between("2026-11-01", "2026-12-01"), Some(30));
        assert_eq!(credit_days(Some("45 Days")), Some(45));
        assert_eq!(credit_days(Some("15-Jan-2027")), None);
    }

    #[test]
    fn scope_sql_never_pastes_unsafe_ids() {
        let s = PartyScope {
            scope: Scope::Own,
            user_id: "x' OR 1 --".into(),
            branches: vec![],
        };
        assert!(!s.sql().contains("OR 1"));
        let s = PartyScope {
            scope: Scope::Branch,
            user_id: "u1".into(),
            branches: vec!["b1".into(), "b'2".into()],
        };
        assert_eq!(
            s.sql(),
            "(p.branch_id IN ('b1') OR (p.collector_id = 'u1' OR p.salesperson_id = 'u1'))"
        );
    }
}
