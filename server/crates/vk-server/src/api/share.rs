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
    let group: String =
        c.query_row("SELECT name FROM organisation WHERE id = ?1", [&org], |r| {
            r.get(0)
        })?;
    let mut parts = Vec::new();
    let mut member_ids = Vec::new();
    let mut phone = None;
    for m in v["members"].as_array().into_iter().flatten() {
        let ws = m["company"]["id"].as_str().unwrap_or_default().to_string();
        member_ids.push((
            ws.clone(),
            m["party"]["id"].as_str().unwrap_or_default().to_string(),
        ));
        if phone.is_none() {
            phone = m["party"]["phone"]
                .as_str()
                .filter(|p| !p.trim().is_empty())
                .map(str::to_string);
        }
        if m["sees_balances"] != true {
            continue;
        }
        let gstin: Option<String> = c
            .query_row("SELECT gstin FROM workspace WHERE id = ?1", [&ws], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        parts.push(Part {
            id: ws,
            name: m["company"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            gstin,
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
        let od = if p.overdue > 0 {
            format!(" ({} overdue)", inr(p.overdue))
        } else {
            String::new()
        };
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
    let bill = b["bill"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("On account");
    let date = b["bill_date"]
        .as_str()
        .map(indian_date)
        .map(|d| format!(" dated {d}"))
        .unwrap_or_default();
    let due = b["due_date"]
        .as_str()
        .map(indian_date)
        .map(|d| format!(", due {d}"))
        .unwrap_or_default();
    let od = b["overdue_days"]
        .as_i64()
        .filter(|d| *d > 0)
        .map(|d| format!(" ({d} days overdue)"))
        .unwrap_or_default();
    format!(
        "{bill}{date}{due}: {}{od}",
        inr(b["pending_paise"].as_i64().unwrap_or(0))
    )
}

fn statement_lines(p: &Part, out: &mut Vec<String>) {
    for (side, head) in [
        ("receivable", "Bills you owe us"),
        ("payable", "Bills we owe you"),
    ] {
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
    let mut l = vec![
        format!("Dear {},", s.party),
        format!(
            "Your balance with {} as on {}:",
            s.group,
            indian_date(&s.today)
        ),
        String::new(),
    ];
    for p in &s.parts {
        if statement {
            l.push(format!("*{}*", p.name));
            l.extend(amounts(p));
            statement_lines(p, &mut l);
            l.push(String::new());
        } else {
            l.push(format!("• {}: {}", p.name, amounts(p).join("; ")));
        }
    }
    if !statement {
        l.push(String::new());
    }
    let (r, py): (i64, i64) = (
        s.parts.iter().map(|p| p.receivable).sum(),
        s.parts.iter().map(|p| p.payable).sum(),
    );
    if s.parts.len() > 1 {
        if r > 0 {
            l.push(format!("Total you owe us: {}", inr(r)));
        }
        if py > 0 {
            l.push(format!("Total we owe you: {}", inr(py)));
        }
    }
    l.push("Thank you.".into());
    l.join("\n")
}

fn text_each(s: &Shared, p: &Part, statement: bool) -> String {
    let mut l = vec![
        format!("Dear {},", s.party),
        format!(
            "Your balance with {} as on {}:",
            p.name,
            indian_date(&s.today)
        ),
    ];
    l.extend(amounts(p));
    if statement {
        statement_lines(p, &mut l);
    }
    l.push(String::new());
    l.push(format!("Thank you.\n{}", p.name));
    l.join("\n")
}

/// A4 PDF: a block per company with what each side owes and, for a statement, its pending bills.
fn render_pdf(s: &Shared, parts: &[&Part], title_co: &str, statement: bool) -> Vec<u8> {
    let (navy, blue, gold) = (hex("#14234B"), hex("#24458F"), hex("#E9A51A"));
    let (ink, muted, line, red) = (
        hex("#1F2937"),
        hex("#6B7280"),
        hex("#E5E7EB"),
        hex("#B91C1C"),
    );
    let m = 40.0;
    let w = A4.0 - 2.0 * m;
    let bottom = m + 30.0;
    let mut p = Pdf::new();
    p.new_page();
    p.rect(0.0, A4.1 - 6.0, A4.0, 6.0, Some(gold), None);
    let mut y = A4.1 - m - 14.0;
    let t = p.fit(title_co, 18.0, true, w);
    p.text(m, y, 18.0, true, navy, &t);
    y -= 20.0;
    let what = if statement {
        "Statement of pending bills"
    } else {
        "Balance"
    };
    let sub = p.fit(
        &format!("{what} for {}  ·  as on {}", s.party, indian_date(&s.today)),
        11.0,
        false,
        w,
    );
    p.text(m, y, 11.0, false, blue, &sub);
    y -= 14.0;
    p.rect(m, y, w, 0.8, Some(line), None);
    y -= 22.0;
    let cols = [m, m + 90.0, m + 190.0, m + 280.0];
    let (rx, px) = (m + w - 90.0, m + w);
    for part in parts {
        let need = if statement {
            70.0 + 14.0 * part.bills.len().min(3) as f32
        } else {
            60.0
        };
        if y - need < bottom {
            p.new_page();
            y = A4.1 - m - 10.0;
        }
        let head = match &part.gstin {
            Some(g) => format!("{}  ·  GSTIN {g}", part.name),
            None => part.name.clone(),
        };
        let head = p.fit(&head, 12.0, true, w);
        p.text(m, y, 12.0, true, navy, &head);
        y -= 16.0;
        for a in amounts(part) {
            p.text(m, y, 10.0, false, ink, &a);
            y -= 13.0;
        }
        if statement && !part.bills.is_empty() {
            y -= 4.0;
            for (x, h) in cols.iter().zip(["Bill date", "Bill", "Due", "Overdue"]) {
                p.text(*x, y, 8.5, true, muted, h);
            }
            p.text_right(rx, y, 8.5, true, muted, "You owe us");
            p.text_right(px, y, 8.5, true, muted, "We owe you");
            y -= 4.0;
            p.rect(m, y, w, 0.6, Some(line), None);
            y -= 12.0;
            for b in &part.bills {
                if y < bottom {
                    p.new_page();
                    y = A4.1 - m - 10.0;
                }
                let bill = b["bill"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("On account");
                p.text(
                    cols[0],
                    y,
                    9.0,
                    false,
                    ink,
                    &b["bill_date"].as_str().map(indian_date).unwrap_or_default(),
                );
                let bill = p.fit(bill, 9.0, false, 95.0);
                p.text(cols[1], y, 9.0, false, ink, &bill);
                p.text(
                    cols[2],
                    y,
                    9.0,
                    false,
                    ink,
                    &b["due_date"].as_str().map(indian_date).unwrap_or_default(),
                );
                if let Some(d) = b["overdue_days"].as_i64().filter(|d| *d > 0) {
                    p.text(cols[3], y, 9.0, false, red, &format!("{d} days"));
                }
                let amt = inr(b["pending_paise"].as_i64().unwrap_or(0));
                p.text_right(
                    if b["side"] == "receivable" { rx } else { px },
                    y,
                    9.0,
                    false,
                    ink,
                    &amt,
                );
                y -= 13.0;
            }
        }
        y -= 6.0;
        p.rect(m, y, w, 0.6, Some(line), None);
        y -= 20.0;
    }
    if parts.len() > 1 {
        let (r, py): (i64, i64) = (
            parts.iter().map(|p| p.receivable).sum(),
            parts.iter().map(|p| p.payable).sum(),
        );
        if y - 40.0 < bottom {
            p.new_page();
            y = A4.1 - m - 10.0;
        }
        p.text(
            m,
            y,
            11.0,
            true,
            navy,
            &format!("Total you owe us: {}", inr(r)),
        );
        y -= 15.0;
        p.text(
            m,
            y,
            11.0,
            true,
            navy,
            &format!("Total we owe you: {}", inr(py)),
        );
    }
    let n = p.page_count();
    let foot = format!(
        "{} pages  ·  as on {}  ·  Made with Vahikosha",
        n,
        indian_date(&s.today)
    );
    p.text_right(
        A4.0 - m,
        m - 10.0,
        7.5,
        false,
        muted,
        if n == 1 { "Made with Vahikosha" } else { &foot },
    );
    p.finish(&format!("{title_co} - {}", s.party))
}

/// What the share box needs: the party's companies, phone, and the last choice for this party.
pub async fn get_share(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |s| {
            s.store.read(|c| {
                let (_, sh) = gather(c, &ctx, &id)?;
                let last: Option<(String, String, String)> = c
                    .query_row("SELECT mode, content, format FROM share_choice WHERE workspace_id = ?1 AND party_id = ?2", params![ctx.workspace_id, id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .optional()?;
                Ok::<_, ApiError>(Json(json!({
                    "party": sh.party,
                    "phone": sh.phone,
                    "whatsapp": sh.phone.as_deref().and_then(wa_number),
                    "companies": sh.parts.iter().map(|p| json!({ "id": p.id, "name": p.name, "receivable_paise": p.receivable, "payable_paise": p.payable })).collect::<Vec<_>>(),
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
pub async fn share(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
    Json(b): Json<ShareReq>,
) -> ApiResult<Json<Value>> {
    if !matches!(b.mode.as_str(), "one" | "each")
        || !matches!(b.content.as_str(), "balance" | "statement")
        || !matches!(b.format.as_str(), "text" | "pdf")
    {
        return Err(ApiError::BadRequest(
            "choose one message or one per company, balance or statement, text or PDF".into(),
        ));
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

pub async fn statement_pdf(
    State(state): State<AppState>,
    ctx: WsCtx,
    Path((_, id)): Path<(String, String)>,
    Query(q): Query<PdfQ>,
) -> ApiResult<impl IntoResponse> {
    let (bytes, name) = state
        .db(move |s| {
            s.store.read(|c| {
                let (_, sh) = gather(c, &ctx, &id)?;
                let statement = q.content.as_deref() == Some("statement");
                let parts: Vec<&Part> = sh
                    .parts
                    .iter()
                    .filter(|p| q.company.as_deref().is_none_or(|w| w == p.id))
                    .collect();
                let Some(first) = parts.first() else {
                    return Err(ApiError::NotFound);
                };
                let title = if parts.len() == 1 {
                    first.name.clone()
                } else {
                    sh.group.clone()
                };
                let name = format!(
                    "{} {}",
                    sh.party,
                    if statement { "statement" } else { "balance" }
                );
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
        assert_eq!(
            wa_number("+91 98450 12345").as_deref(),
            Some("919845012345")
        );
        assert_eq!(wa_number("12345"), None);
    }
}
