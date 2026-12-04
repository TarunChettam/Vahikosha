//! Sharing a party's balance or statement across companies (All companies, part B).
//!
//! Tarun, 3 Dec 2026: ask every time whether to send one message for all companies or one
//! message per company, with the last choice for that party ticked; offer a short balance or a
//! full statement, each as WhatsApp text or a PDF. What the party owes and what is owed to them
//! are always shown apart, never set off against each other.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use vk_store::clock::now_ms;

use super::catalogue::{indian_date, pdf_response};
use super::companies::{Company, companies, party_view};
use super::prices::inr;
use crate::error::{ApiError, ApiResult};
use crate::pdf::{A4, Pdf, hex};
use crate::state::AppState;
use crate::ws::WsCtx;

/// One company's part of what is shared.
struct Part {
    id: String,
    name: String,
    gstin: Option<String>,
    address: Option<String>,
    /// The party's mobile as this company has it.
    mobile: Option<String>,
    /// The ledger account in Tally's layout; None when the party has no Tally ledger here.
    account: Option<Account>,
    receivable: i64,
    payable: i64,
    overdue: i64,
    bills: Vec<Value>,
}

struct Shared {
    party: String,
    group: String,
    today: String,
    phone: Option<String>,
    member_ids: Vec<(String, String)>,
    parts: Vec<Part>,
}

fn gather(c: &Connection, ctx: &WsCtx, id: &str) -> ApiResult<(Vec<Company>, Shared)> {
    ctx.require("receivables", "view")?;
    let (org, all) = companies(c, ctx)?;
    let v = party_view(c, &org, &all, id)?;
    let group: String = c.query_row("SELECT name FROM organisation WHERE id = ?1", [&org], |r| r.get(0))?;
    let mut parts = Vec::new();
    let mut member_ids = Vec::new();
    let mut phone = None;
    for m in v["members"].as_array().into_iter().flatten() {
        let ws = m["company"]["id"].as_str().unwrap_or_default().to_string();
        member_ids.push((ws.clone(), m["party"]["id"].as_str().unwrap_or_default().to_string()));
        if phone.is_none() {
            phone = m["party"]["phone"].as_str().filter(|p| !p.trim().is_empty()).map(str::to_string);
        }
        if m["sees_balances"] != true {
            continue;
        }
        let gstin: Option<String> = c.query_row("SELECT gstin FROM workspace WHERE id = ?1", [&ws], |r| r.get(0)).optional()?.flatten();
        // The company's address: its main branch's, when one is written down.
        let address: Option<String> = c
            .query_row(
                "SELECT address FROM branch WHERE workspace_id = ?1 AND address IS NOT NULL AND TRIM(address) <> '' ORDER BY created_at LIMIT 1",
                [&ws],
                |r| r.get(0),
            )
            .optional()?;
        let today = v["today"].as_str().unwrap_or_default();
        let account = match m["ledger"].as_str() {
            Some(l) => Some(ledger_account(c, &ws, l, today)?),
            None => None,
        };
        parts.push(Part {
            id: ws,
            name: m["company"]["name"].as_str().unwrap_or_default().to_string(),
            gstin,
            address,
            mobile: m["party"]["phone"].as_str().map(str::to_string),
            account,
            receivable: m["receivable_paise"].as_i64().unwrap_or(0),
            payable: m["payable_paise"].as_i64().unwrap_or(0),
            overdue: m["overdue_paise"].as_i64().unwrap_or(0),
            bills: m["bills"].as_array().cloned().unwrap_or_default(),
        });
    }
    if parts.is_empty() {
        return Err(ApiError::Forbidden);
    }
    let shared = Shared {
        party: v["name"].as_str().unwrap_or_default().to_string(),
        group,
        today: v["today"].as_str().unwrap_or_default().to_string(),
        phone,
        member_ids,
        parts,
    };
    Ok((all, shared))
}

/// One line of a ledger account, as Tally prints it.
struct Row {
    date: String,
    /// "To <ledger>" (debit) or "By <ledger>" (credit).
    particulars: String,
    vch: String,
    /// Tally's sign: negative is debit.
    amount: i64,
}

/// A party's ledger account in one company for the financial year so far: the opening balance on
/// the first day, every voucher line on the party's ledger, and the closing balance.
struct Account {
    from: String,
    to: String,
    opening: i64,
    rows: Vec<Row>,
}

impl Account {
    fn debit(&self) -> i64 {
        self.rows.iter().filter(|r| r.amount < 0).map(|r| -r.amount).sum::<i64>() + (-self.opening).max(0)
    }
    fn credit(&self) -> i64 {
        self.rows.iter().filter(|r| r.amount > 0).map(|r| r.amount).sum::<i64>() + self.opening.max(0)
    }
    /// Negative is a debit balance (they owe us).
    fn closing(&self) -> i64 {
        self.credit() - self.debit()
    }
}

/// The first day of the financial year that holds `today`.
fn fy_start(today: &str, start_month: u32) -> String {
    let y: i32 = today.get(0..4).and_then(|s| s.parse().ok()).unwrap_or(2026);
    let m: u32 = today.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
    let y = if m >= start_month { y } else { y - 1 };
    format!("{y:04}-{start_month:02}-01")
}

fn ledger_account(c: &Connection, ws: &str, ledger: &str, today: &str) -> rusqlite::Result<Account> {
    let fy: u32 = c.query_row("SELECT financial_year_start_month FROM workspace WHERE id = ?1", [ws], |r| r.get(0))?;
    let from = fy_start(today, fy);
    let opening_books: i64 = c
        .query_row("SELECT opening_paise FROM tally_ledger WHERE workspace_id = ?1 AND name = ?2 AND deleted_in_tally = 0", params![ws, ledger], |r| r.get(0))
        .optional()?
        .unwrap_or(0);
    let mut opening = opening_books;
    let mut rows = Vec::new();
    let mut st = c.prepare(
        "SELECT v.guid, v.vdate, v.voucher_type, IFNULL(v.number, ''), vl.amount_paise
         FROM tally_voucher_ledger vl JOIN tally_voucher v ON v.workspace_id = vl.workspace_id AND v.guid = vl.voucher_guid
         WHERE vl.workspace_id = ?1 AND vl.ledger = ?2 AND v.deleted_in_tally = 0 AND v.is_cancelled = 0 AND v.is_optional = 0
           AND v.vdate <= ?3
         ORDER BY v.vdate, v.master_id, vl.line_no",
    )?;
    let lines: Vec<(String, String, String, String, i64)> =
        st.query_map(params![ws, ledger, today], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut other = c.prepare("SELECT ledger, amount_paise FROM tally_voucher_ledger WHERE workspace_id = ?1 AND voucher_guid = ?2 AND ledger <> ?3")?;
    for (guid, date, vtype, number, amount) in lines {
        if date < from {
            opening += amount;
            continue;
        }
        // Tally names the ledger on the other side: the biggest line of the opposite sign.
        let others: Vec<(String, i64)> = other.query_map(params![ws, guid, ledger], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let contra = others
            .iter()
            .filter(|(_, a)| (*a < 0) != (amount < 0))
            .max_by_key(|(_, a)| a.abs())
            .map(|(l, _)| l.clone())
            .unwrap_or(vtype);
        rows.push(Row { date, particulars: format!("{} {contra}", if amount < 0 { "To" } else { "By" }), vch: number, amount });
    }
    Ok(Account { from, to: today.to_string(), opening, rows })
}

/// "1-Apr-26", as Tally prints dates.
fn tally_date(iso: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match (iso.get(2..4), iso.get(5..7).and_then(|m| m.parse::<usize>().ok()), iso.get(8..10).and_then(|d| d.parse::<u32>().ok())) {
        (Some(y), Some(m @ 1..=12), Some(d)) => format!("{d}-{}-{y}", M[m - 1]),
        _ => iso.to_string(),
    }
}

/// "27,358.00" (no rupee sign, as in Tally).
fn amt(paise: i64) -> String {
    inr(paise.abs()).trim_start_matches('₹').to_string()
}

/// "30,758.00 Dr" or "3,000.00 Cr"; Tally's sign, negative is debit.
fn dr_cr(paise: i64) -> String {
    format!("{} {}", amt(paise), if paise <= 0 { "Dr" } else { "Cr" })
}

/// Phone number as WhatsApp wants it: digits only, with India's 91 for a 10-digit number.
fn wa_number(p: &str) -> Option<String> {
    let d: String = p.chars().filter(char::is_ascii_digit).collect();
    let d = d.trim_start_matches('0').to_string();
    match d.len() {
        10 => Some(format!("91{d}")),
        11..=15 => Some(d),
        _ => None,
    }
}

fn amounts(p: &Part) -> Vec<String> {
    let mut v = Vec::new();
    if p.receivable > 0 {
        let od = if p.overdue > 0 { format!(" ({} overdue)", inr(p.overdue)) } else { String::new() };
        v.push(format!("You owe us {}{od}", inr(p.receivable)));
    }
    if p.payable > 0 {
        v.push(format!("We owe you {}", inr(p.payable)));
    }
    if v.is_empty() {
        v.push("Nothing pending".into());
    }
    v
}

fn bill_line(b: &Value) -> String {
    let bill = b["bill"].as_str().filter(|s| !s.is_empty()).unwrap_or("On account");
    let date = b["bill_date"].as_str().map(indian_date).map(|d| format!(" dated {d}")).unwrap_or_default();
    let due = b["due_date"].as_str().map(indian_date).map(|d| format!(", due {d}")).unwrap_or_default();
    let od = b["overdue_days"].as_i64().filter(|d| *d > 0).map(|d| format!(" ({d} days overdue)")).unwrap_or_default();
    format!("{bill}{date}{due}: {}{od}", inr(b["pending_paise"].as_i64().unwrap_or(0)))
}

fn statement_lines(p: &Part, out: &mut Vec<String>) {
    for (side, head) in [("receivable", "Bills you owe us"), ("payable", "Bills we owe you")] {
        let bills: Vec<&Value> = p.bills.iter().filter(|b| b["side"] == side).collect();
        if bills.is_empty() {
            continue;
        }
        out.push(format!("{head}:"));
        for b in bills {
            out.push(format!("• {}", bill_line(b)));
        }
    }
}

fn text_one(s: &Shared, statement: bool) -> String {
    let mut l = vec![format!("Dear {},", s.party), format!("Your balance with {} as on {}:", s.group, indian_date(&s.today)), String::new()];
    // The summary first: each company on its own line, then the totals of all companies.
    if s.parts.len() > 1 {
        l.push("*Summary*".into());
    }
    for p in &s.parts {
        l.push(format!("• {}: {}", p.name, amounts(p).join("; ")));
    }
    let (r, py): (i64, i64) = (s.parts.iter().map(|p| p.receivable).sum(), s.parts.iter().map(|p| p.payable).sum());
    if s.parts.len() > 1 {
        l.push(format!("*Total, all companies:* you owe us {}; we owe you {}", inr(r), inr(py)));
    }
    l.push(String::new());
    if statement {
        for p in &s.parts {
            if p.bills.is_empty() {
                continue;
            }
            l.push(format!("*{}*", p.name));
            statement_lines(p, &mut l);
            l.push(String::new());
        }
    }
    l.push("Thank you.".into());
    l.join("\n")
}

fn text_each(s: &Shared, p: &Part, statement: bool) -> String {
    let mut l = vec![format!("Dear {},", s.party), format!("Your balance with {} as on {}:", p.name, indian_date(&s.today))];
    l.extend(amounts(p));
    if statement {
        statement_lines(p, &mut l);
    }
    l.push(String::new());
    l.push(format!("Thank you.\n{}", p.name));
    l.join("\n")
}

/// A4 PDF in Tally's ledger layout (Tarun, 4 Dec 2026: "Statement should like tally format").
/// Several companies: a balance summary first, with each company's closing balance and the total
/// of all companies, then each company's ledger account on its own page. A statement lists every
/// voucher; a balance shows the opening, totals and closing only. Pending bills follow each account.
fn render_pdf(s: &Shared, parts: &[&Part], title_co: &str, statement: bool) -> Vec<u8> {
    let (navy, blue, tint) = (hex("#14234B"), hex("#24458F"), hex("#EAF0FB"));
    let (ink, muted, line, grid) = (hex("#111827"), hex("#6B7280"), hex("#111827"), hex("#C7CCD4"));
    let m = 40.0;
    let w = A4.0 - 2.0 * m;
    let bottom = m + 30.0;
    let top = A4.1 - m;
    let mut p = Pdf::new();
    let center = |p: &mut Pdf, y: f32, size: f32, bold: bool, color, t: &str| {
        let t = p.fit(t, size, bold, w);
        let x = (A4.0 - p.width(&t, size, bold)) / 2.0;
        p.text(x, y, size, bold, color, &t);
    };
    let period = |a: Option<&Account>| match a {
        Some(a) => format!("{} to {}", tally_date(&a.from), tally_date(&a.to)),
        None => format!("as on {}", tally_date(&s.today)),
    };

    // ---- the balance summary (several companies), at the top of page 1 ----
    let mut after_summary: Option<f32> = None;
    if parts.len() > 1 {
        p.new_page();
        let mut y = top - 6.0;
        center(&mut p, y, 14.0, true, ink, title_co);
        y -= 20.0;
        center(&mut p, y, 12.0, true, ink, &s.party);
        y -= 14.0;
        center(&mut p, y, 9.0, false, ink, "Statement of account, all companies");
        y -= 12.0;
        if let Some(ph) = &s.phone {
            center(&mut p, y, 9.0, false, ink, &format!("Mobile: {ph}"));
            y -= 12.0;
        }
        center(&mut p, y, 9.0, true, ink, &period(parts.iter().find_map(|x| x.account.as_ref())));
        y -= 26.0;
        p.text(m, y, 11.0, true, ink, "Balance summary");
        y -= 8.0;
        p.rect(m, y, w, 0.9, Some(line), None);
        y -= 15.0;
        let close = |x: &Part| x.account.as_ref().map(Account::closing).unwrap_or(x.payable - x.receivable);
        for x in parts {
            let t = p.fit(&format!("{} - Closing Balance", x.name), 10.0, false, w - 130.0);
            p.text(m + 4.0, y, 10.0, false, ink, &t);
            p.text_right(m + w - 4.0, y, 10.0, false, ink, &dr_cr(close(x)));
            y -= 16.0;
        }
        p.rect(m, y + 10.0, w, 0.9, Some(line), None);
        y -= 6.0;
        // Owed to us and owed by us are never set off: one total per side when both exist.
        let dr: i64 = parts.iter().map(|x| close(x)).filter(|c| *c < 0).sum();
        let cr: i64 = parts.iter().map(|x| close(x)).filter(|c| *c > 0).sum();
        let tot = |p: &mut Pdf, y: &mut f32, label: &str, v: i64| {
            p.rect(m, *y - 5.0, w, 17.0, Some(tint), None);
            p.text(m + 4.0, *y, 10.5, true, navy, label);
            p.text_right(m + w - 4.0, *y, 10.5, true, navy, &dr_cr(v));
            *y -= 20.0;
        };
        if dr != 0 && cr != 0 {
            tot(&mut p, &mut y, "Total you owe us (all companies)", dr);
            tot(&mut p, &mut y, "Total we owe you (all companies)", cr);
        } else {
            tot(&mut p, &mut y, "Grand Total (all companies)", dr + cr);
        }
        p.rect(m, y - 4.0, w, 0.6, Some(grid), None);
        after_summary = Some(y - 34.0);
    }

    // ---- each company's ledger account ----
    let (c_date, c_part, c_vch, c_dr, c_cr) = (m + 4.0, m + 70.0, m + 260.0, m + w - 96.0, m + w - 4.0);
    for x in parts {
        // The first company follows the summary on page 1; each other company starts a page.
        let mut y = match after_summary.take() {
            Some(y) => y,
            None => {
                p.new_page();
                top - 6.0
            }
        };
        center(&mut p, y, 13.0, true, ink, &x.name);
        y -= 13.0;
        for l in x.address.as_deref().unwrap_or("").lines().map(str::trim).filter(|l| !l.is_empty()).take(4) {
            center(&mut p, y, 8.0, false, ink, l);
            y -= 10.0;
        }
        if let Some(g) = &x.gstin {
            center(&mut p, y, 8.0, false, ink, &format!("GSTIN: {g}"));
            y -= 10.0;
        }
        y -= 8.0;
        center(&mut p, y, 11.5, true, ink, &s.party);
        y -= 13.0;
        center(&mut p, y, 8.5, false, ink, &format!("{} - Ledger Account", x.name));
        y -= 11.0;
        if let Some(ph) = x.mobile.as_ref().or(s.phone.as_ref()) {
            center(&mut p, y, 8.5, false, ink, &format!("Mobile: {ph}"));
            y -= 11.0;
        }
        center(&mut p, y, 8.5, true, ink, &period(x.account.as_ref()));
        y -= 20.0;

        let head = |p: &mut Pdf, y: &mut f32| {
            p.rect(m, *y + 12.0, w, 0.9, Some(line), None);
            for (cx, h) in [(c_date, "Date"), (c_part, "Particulars"), (c_vch, "Vch No.")] {
                p.text(cx, *y, 8.5, true, ink, h);
            }
            p.text_right(c_dr, *y, 8.5, true, ink, "Debit");
            p.text_right(c_cr, *y, 8.5, true, ink, "Credit");
            p.rect(m, *y - 6.0, w, 0.9, Some(line), None);
            *y -= 20.0;
        };
        if let Some(a) = &x.account {
            head(&mut p, &mut y);
            let row = |p: &mut Pdf, y: &mut f32, date: &str, part: &str, vch: &str, amount: i64, bold: bool| {
                p.text(c_date, *y, 8.5, false, ink, date);
                let t = p.fit(part, 8.5, bold, c_vch - c_part - 8.0);
                p.text(c_part, *y, 8.5, bold, ink, &t);
                let v = p.fit(vch, 8.5, false, c_dr - c_vch - 70.0);
                p.text(c_vch, *y, 8.5, false, ink, &v);
                p.text_right(if amount < 0 { c_dr } else { c_cr }, *y, 8.5, bold, ink, &amt(amount));
                *y -= 17.0;
            };
            if a.opening != 0 {
                let o = if a.opening < 0 { "To Opening Balance" } else { "By Opening Balance" };
                row(&mut p, &mut y, &tally_date(&a.from), o, "", a.opening, true);
            }
            if statement {
                for r in &a.rows {
                    if y < bottom + 60.0 {
                        p.new_page();
                        y = top - 10.0;
                        head(&mut p, &mut y);
                    }
                    row(&mut p, &mut y, &tally_date(&r.date), &r.particulars, &r.vch, r.amount, false);
                }
            } else if !a.rows.is_empty() {
                p.text(c_part, y, 8.5, false, muted, &format!("{} vouchers this year (full statement lists them)", a.rows.len()));
                y -= 17.0;
            }
            if y < bottom + 50.0 {
                p.new_page();
                y = top - 10.0;
            }
            p.rect(m, y + 11.0, w, 0.9, Some(line), None);
            p.text_right(c_dr - 82.0, y, 8.5, true, ink, "Current Total :");
            for (cx, v) in [(c_dr, a.debit()), (c_cr, a.credit())] {
                if v != 0 {
                    p.text_right(cx, y, 8.5, true, ink, &amt(v));
                }
            }
            y -= 8.0;
            p.rect(m, y - 12.0, w, 17.0, Some(tint), None);
            y -= 7.0;
            p.text_right(c_dr - 82.0, y, 8.5, true, blue, "Closing Balance :");
            let cl = a.closing();
            p.text_right(if cl <= 0 { c_dr } else { c_cr }, y, 8.5, true, blue, &dr_cr(cl));
            y -= 30.0;
        } else {
            p.text(m, y, 9.0, false, muted, "No Tally ledger for this party in this company yet.");
            y -= 24.0;
        }

        // Pending bills, bill by bill.
        if !x.bills.is_empty() {
            if y < bottom + 70.0 {
                p.new_page();
                y = top - 10.0;
            }
            p.text(m, y, 9.5, true, ink, &format!("Pending bills - {}", x.name));
            y -= 8.0;
            let cols = [m, m + 72.0, m + 182.0, m + 254.0, m + 296.0, m + 380.0, m + w];
            let cell_row = |p: &mut Pdf, y: f32, h: f32| {
                for i in 0..cols.len() - 1 {
                    p.rect(cols[i], y, cols[i + 1] - cols[i], h, None, Some((grid, 0.5)));
                }
            };
            let rh = 15.0;
            cell_row(&mut p, y - rh, rh);
            p.rect(m, y - rh, w, rh, Some(hex("#F3F4F6")), None);
            cell_row(&mut p, y - rh, rh);
            for (i, h) in ["Bill Date", "Bill No.", "Due on", "Days", "Overdue by", "Pending Amount"].iter().enumerate() {
                p.text(cols[i] + 3.0, y - 10.5, 7.5, true, ink, h);
            }
            y -= rh;
            let mut total = 0i64;
            for b in &x.bills {
                if y - rh < bottom {
                    p.new_page();
                    y = top - 10.0;
                }
                cell_row(&mut p, y - rh, rh);
                let pend = b["pending_paise"].as_i64().unwrap_or(0);
                let signed = if b["side"] == "receivable" { -pend } else { pend };
                total += signed;
                let ty = y - 10.5;
                p.text(cols[0] + 3.0, ty, 7.5, false, ink, &b["bill_date"].as_str().map(tally_date).unwrap_or_default());
                let bill = p.fit(b["bill"].as_str().filter(|s| !s.is_empty()).unwrap_or("On account"), 7.5, false, cols[2] - cols[1] - 6.0);
                p.text(cols[1] + 3.0, ty, 7.5, false, ink, &bill);
                p.text(cols[2] + 3.0, ty, 7.5, false, ink, &b["due_date"].as_str().map(tally_date).unwrap_or_default());
                if let Some(d) = b["days_old"].as_i64() {
                    p.text_right(cols[4] - 3.0, ty, 7.5, false, ink, &d.to_string());
                }
                if let Some(d) = b["overdue_days"].as_i64().filter(|d| *d > 0) {
                    p.text_right(cols[5] - 3.0, ty, 7.5, false, ink, &format!("{d} days"));
                }
                p.text_right(cols[6] - 3.0, ty, 7.5, false, ink, &dr_cr(signed));
                y -= rh;
            }
            cell_row(&mut p, y - rh, rh);
            p.text_right(cols[5] - 3.0, y - 10.5, 7.5, true, ink, "Total");
            p.text_right(cols[6] - 3.0, y - 10.5, 7.5, true, ink, &dr_cr(total));
        }
    }
    // "Page 1 of 3" on every page.
    let n = p.page_count();
    for i in 0..n {
        p.goto_page(Some(i));
        p.text_right(A4.0 - m, m - 14.0, 7.0, false, muted, &format!("Page {} of {n}", i + 1));
        p.text(m, m - 14.0, 7.0, false, muted, "Made with Vahikosha");
    }
    p.goto_page(None);
    p.finish(&format!("{title_co} - {}", s.party))
}

/// What the share box needs: the party's companies, phone, and the last choice for this party.
pub async fn get_share(State(state): State<AppState>, ctx: WsCtx, Path((_, id)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (_, sh) = gather(c, &ctx, &id)?;
                let view: String = c.query_row(
                    "SELECT o.companies_view FROM organisation o JOIN workspace w ON w.organisation_id = o.id WHERE w.id = ?1",
                    [&ctx.workspace_id],
                    |r| r.get(0),
                )?;
                let last: Option<(String, String, String)> = c
                    .query_row("SELECT mode, content, format FROM share_choice WHERE workspace_id = ?1 AND party_id = ?2", params![ctx.workspace_id, id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .optional()?;
                Ok::<_, ApiError>(Json(json!({
                    "party": sh.party,
                    "phone": sh.phone,
                    "whatsapp": sh.phone.as_deref().and_then(wa_number),
                    "companies": sh.parts.iter().map(|p| json!({
                        "id": p.id, "name": p.name, "receivable_paise": p.receivable, "payable_paise": p.payable,
                        // The ledger account as the statement prints it (Tally's sign: negative is Dr).
                        "ledger": p.account.as_ref().map(|a| json!({
                            "from": a.from, "to": a.to, "opening_paise": a.opening, "debit_paise": a.debit(), "credit_paise": a.credit(),
                            "closing_paise": a.closing(), "lines": a.rows.len(),
                        })),
                    })).collect::<Vec<_>>(),
                    "view": view,
                    "last": last.map(|(m, c, f)| json!({ "mode": m, "content": c, "format": f })),
                })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct ShareReq {
    mode: String,
    content: String,
    format: String,
}

/// Make the message(s), and remember the choice for this party (in every company it is in).
pub async fn share(State(state): State<AppState>, ctx: WsCtx, Path((_, id)): Path<(String, String)>, Json(b): Json<ShareReq>) -> ApiResult<Json<Value>> {
    if !matches!(b.mode.as_str(), "one" | "each") || !matches!(b.content.as_str(), "balance" | "statement") || !matches!(b.format.as_str(), "text" | "pdf") {
        return Err(ApiError::BadRequest("choose one message or one per company, balance or statement, text or PDF".into()));
    }
    state
        .db(move |s| {
            s.store.write(|tx| {
                let (all, sh) = gather(tx, &ctx, &id)?;
                let statement = b.content == "statement";
                let now = now_ms();
                for (ws, pid) in &sh.member_ids {
                    if all.iter().any(|c| &c.ctx.workspace_id == ws) {
                        tx.execute(
                            "INSERT INTO share_choice (workspace_id, party_id, mode, content, format, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                             ON CONFLICT (workspace_id, party_id) DO UPDATE SET mode = excluded.mode, content = excluded.content, format = excluded.format,
                                updated_by = excluded.updated_by, updated_at = excluded.updated_at",
                            params![ws, pid, b.mode, b.content, b.format, ctx.auth.user_id, now],
                        )?;
                    }
                }
                let pdf = |company: Option<&str>| {
                    let q = company.map(|c| format!("&company={c}")).unwrap_or_default();
                    format!("/w/{}/companies/parties/{id}/statement.pdf?content={}{q}", ctx.workspace_id, b.content)
                };
                let messages: Vec<Value> = if b.mode == "one" || sh.parts.len() == 1 {
                    let one = sh.parts.len() == 1;
                    vec![json!({
                        "company": if one { json!({ "id": sh.parts[0].id, "name": sh.parts[0].name }) } else { Value::Null },
                        "text": if one { text_each(&sh, &sh.parts[0], statement) } else { text_one(&sh, statement) },
                        "pdf": pdf(one.then(|| sh.parts[0].id.as_str())),
                    })]
                } else {
                    sh.parts
                        .iter()
                        .filter(|p| p.receivable != 0 || p.payable != 0)
                        .map(|p| json!({ "company": { "id": p.id, "name": p.name }, "text": text_each(&sh, p, statement), "pdf": pdf(Some(&p.id)) }))
                        .collect()
                };
                ctx.audit(tx, "party.balance_shared", "party", Some(&id), json!({ "mode": b.mode, "content": b.content, "format": b.format, "messages": messages.len() }))?;
                Ok(Json(json!({ "messages": messages, "whatsapp": sh.phone.as_deref().and_then(wa_number) })))
            })
        })
        .await
}

#[derive(Deserialize)]
pub struct PdfQ {
    content: Option<String>,
    /// One company only; all of the party's companies when left out.
    company: Option<String>,
}

pub async fn statement_pdf(State(state): State<AppState>, ctx: WsCtx, Path((_, id)): Path<(String, String)>, Query(q): Query<PdfQ>) -> ApiResult<impl IntoResponse> {
    let (bytes, name) = state
        .db(move |s| {
            s.store.read(|c| {
                let (_, sh) = gather(c, &ctx, &id)?;
                let statement = q.content.as_deref() == Some("statement");
                let parts: Vec<&Part> = sh.parts.iter().filter(|p| q.company.as_deref().is_none_or(|w| w == p.id)).collect();
                let Some(first) = parts.first() else { return Err(ApiError::NotFound) };
                let title = if parts.len() == 1 { first.name.clone() } else { sh.group.clone() };
                let name = format!("{} {}", sh.party, if statement { "statement" } else { "balance" });
                Ok::<_, ApiError>((render_pdf(&sh, &parts, &title, statement), name))
            })
        })
        .await?;
    Ok(pdf_response(&name, bytes, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatsapp_numbers() {
        assert_eq!(wa_number("98450 12345").as_deref(), Some("919845012345"));
        assert_eq!(wa_number("09845012345").as_deref(), Some("919845012345"));
        assert_eq!(wa_number("+91 98450 12345").as_deref(), Some("919845012345"));
        assert_eq!(wa_number("12345"), None);
    }

    #[test]
    fn tally_dates_amounts_and_the_financial_year() {
        assert_eq!(tally_date("2026-04-01"), "1-Apr-26");
        assert_eq!(tally_date("2026-11-21"), "21-Nov-26");
        assert_eq!(amt(-2_735_800), "27,358.00");
        assert_eq!(dr_cr(-3_075_800), "30,758.00 Dr");
        assert_eq!(dr_cr(300_000), "3,000.00 Cr");
        assert_eq!(fy_start("2026-12-04", 4), "2026-04-01");
        assert_eq!(fy_start("2027-02-10", 4), "2026-04-01");
        assert_eq!(fy_start("2026-12-04", 1), "2026-01-01");
        let a = Account {
            from: "2026-04-01".into(),
            to: "2026-11-21".into(),
            opening: -2_735_800,
            rows: vec![
                Row { date: "2026-04-04".into(), particulars: "To Sales".into(), vch: "RP/1".into(), amount: -270_000 },
                Row { date: "2026-06-18".into(), particulars: "To Sales".into(), vch: "MK/19".into(), amount: -2_070_000 },
                Row { date: "2026-09-04".into(), particulars: "By Cash".into(), vch: "R/77".into(), amount: 1_000_000 },
                Row { date: "2026-10-03".into(), particulars: "By Cash".into(), vch: "R/79".into(), amount: 1_000_000 },
            ],
        };
        // The figures of Tarun's sample ledger.
        assert_eq!((a.debit(), a.credit(), a.closing()), (5_075_800, 2_000_000, -3_075_800));
    }
}
