//! Phase 5a: sales. Enquiries, quotations, orders and returns kept in Vahikosha only: numbering,
//! conversions and revisions, orders across companies, the credit check, price changes that stay
//! on one order, party schemes, the salesperson's own scope, short stock, Tally invoices linked
//! by a person's decision, returns, offline orders, draft edits and cancelling, and what each
//! viewer may see. Nothing is pushed to Tally.

mod common;

use std::collections::{HashMap, HashSet};

use axum::http::StatusCode;
use common::books_env::{Books, Pc, connect_company, days_ago, today};
use common::fake_tally::{FakeTally, Flavor, Item, line};
use serde_json::{Value, json};

const GST18: &str = "<GSTDETAILS.LIST><APPLICABLEFROM TYPE=\"Date\">20230401</APPLICABLEFROM><STATEWISEDETAILS.LIST>\
    <RATEDETAILS.LIST><GSTRATEDUTYHEAD TYPE=\"String\">IGST</GSTRATEDUTYHEAD><GSTRATE TYPE=\"Number\"> 18</GSTRATE></RATEDETAILS.LIST>\
    </STATEWISEDETAILS.LIST></GSTDETAILS.LIST>";

fn item(name: &str, qty: &str, rate: &str, amount: &str) -> Item {
    Item { item: name.into(), qty: qty.into(), rate: rate.into(), amount: amount.into(), sales_ledger: "Sales".into() }
}

struct Shop {
    b: Books,
    fan: String,
    bulb: String,
    lakshmi: String,
    ganesh: String,
}

/// Demo Traders with Ceiling Fan (12 Nos) and LED Bulb (300 Nos), both 18% GST, on a default
/// "Dealer" list before GST: Fan 2,400, Bulb 60. Ganesh Agencies has a bill 100 days old;
/// Lakshmi Stores owes 11,800 on a bill 10 days old.
async fn shop() -> Shop {
    let b = Books::new().await;
    b.tally.with(|m| {
        m.add_master("VOUCHERTYPE", "Credit Note", "Credit Note");
        m.add_master("STOCKGROUP", "Electricals", "&#4; Primary");
        let fan = m.add_master("STOCKITEM", "Ceiling Fan", "Electricals");
        fan.qty = Some(" 12 Nos".into());
        fan.closing = "24000.00".into();
        fan.extra = GST18.into();
        let bulb = m.add_master("STOCKITEM", "LED Bulb", "Electricals");
        bulb.qty = Some(" 300 Nos".into());
        bulb.closing = "18000.00".into();
        bulb.extra = GST18.into();
    });
    assert_eq!(b.sync().await["status"], "ok");
    let fan = pid(&b, &b.ws, "Ceiling Fan").await;
    let bulb = pid(&b, &b.ws, "LED Bulb").await;
    let (st, l) = b.post("/price-lists", &b.owner, json!({ "name": "Dealer", "gst_mode": "before" })).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    let list = l["id"].as_str().unwrap().to_string();
    let (st, v) = b
        .post(&format!("/price-lists/{list}/prices"), &b.owner, json!({ "items": [
            { "product_id": fan, "price_paise": 240_000 }, { "product_id": bulb, "price_paise": 6_000 }
        ] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let lakshmi = b.party("Lakshmi Stores").await["id"].as_str().unwrap().to_string();
    let ganesh = b.party("Ganesh Agencies").await["id"].as_str().unwrap().to_string();
    Shop { b, fan, bulb, lakshmi, ganesh }
}

async fn pid(b: &Books, ws: &str, name: &str) -> String {
    let (_, v) = b.h.get(&format!("/w/{ws}/products?limit=100"), &b.owner).await;
    v["products"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("no product {name}: {v}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn ln(product: &str, qty: i64) -> Value {
    json!({ "product_id": product, "qty": qty })
}

async fn make(b: &Books, token: &str, kind: &str, party: &str, lines: Vec<Value>, submit: bool) -> (StatusCode, Value) {
    b.post("/sales/docs", token, json!({ "kind": kind, "submit": submit, "parts": [{ "party_id": party, "lines": lines }] })).await
}

async fn ok_doc(b: &Books, token: &str, kind: &str, party: &str, lines: Vec<Value>, submit: bool) -> Value {
    let (st, v) = make(b, token, kind, party, lines, submit).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

async fn act(b: &Books, token: &str, doc: &str, action: &str, body: Value) -> (StatusCode, Value) {
    b.post(&format!("/sales/docs/{doc}/{action}"), token, body).await
}

/// An action that needs the version (submit, approve, close): sends the current one.
async fn act_v(b: &Books, token: &str, doc: &str, action: &str) -> (StatusCode, Value) {
    let (_, d) = b.get(&format!("/sales/docs/{doc}"), &b.owner).await;
    act(b, token, doc, action, json!({ "version": d["version"] })).await
}

fn fy() -> String {
    vk_server::api::sales::fy_of(&today()).unwrap()
}

fn kinds(v: &Value) -> Vec<String> {
    v["approval_reasons"].as_array().unwrap().iter().map(|r| r["kind"].as_str().unwrap().to_string()).collect()
}

/// Nothing in sales ever reaches Tally: no push queued, no import sent.
async fn nothing_pushed(b: &Books, ws: &str, tally: &FakeTally) {
    let (st, q) = b.h.get(&format!("/w/{ws}/tally/pushes"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{q}");
    assert!(q["pushes"].as_array().unwrap().is_empty(), "{q}");
    assert!(tally.with(|m| m.requests.iter().all(|r| !r.contains("Import Data"))));
}

/// A full Tally check, which also finds vouchers deleted in Tally.
async fn full_sync(b: &Books) {
    let (st, v) = b.post("/tally/sync", &b.owner, json!({ "full": true })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let orders = b.pc.hello().await;
    vk_connector::sync::run(&b.pc.client, &b.pc.server, &orders).await.unwrap();
}

/// Take prices.view away from the Salesperson role of this business.
async fn salesperson_without_prices(b: &Books) {
    let (_, roles) = b.get("/roles", &b.owner).await;
    let role = roles["roles"].as_array().unwrap().iter().find(|r| r["code"] == "salesperson").unwrap().clone();
    let perms: Vec<Value> = role["permissions"].as_array().unwrap().iter().filter(|p| !(p["module"] == "prices" && p["action"] == "view")).cloned().collect();
    let (st, v) = b.put(&format!("/roles/{}/permissions", role["id"].as_str().unwrap()), &b.owner, json!({ "version": role["version"], "permissions": perms })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn numbers_follow_kind_and_year_and_a_resend_is_kept_once() {
    let s = shop().await;
    let b = &s.b;
    let body = json!({ "id": "phone-order-000001", "kind": "order", "parts": [{ "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] }] });
    let (st, first) = b.post("/sales/docs", &b.owner, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(first["label"], format!("SO/{}/0001", fy()));
    assert_eq!(first["status"], "draft");
    assert_eq!(first["parts"][0]["lines"][0]["rate_paise"], 240_000);
    assert_eq!(first["totals"], json!({ "before_gst": 240_000, "gst": 43_200, "with_gst": 283_200 }));
    // The phone did not hear the answer and sends it again: the same order, once.
    let (st, again) = b.post("/sales/docs", &b.owner, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    assert_eq!((again["id"].clone(), again["label"].clone()), (first["id"].clone(), first["label"].clone()));
    let (_, list) = b.get("/sales/docs?kind=order", &b.owner).await;
    assert_eq!(list["docs"].as_array().unwrap().len(), 1, "{list}");
    // Someone else cannot take over that ID, and learns nothing about it.
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (st, v) = b.post("/sales/docs", &acct, body).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(v["message"], "this ID is already used");

    let second = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.bulb, 5000)], false).await;
    assert_eq!(second["label"], format!("SO/{}/0002", fy()));
    let enq = ok_doc(b, &b.owner, "enquiry", &s.lakshmi, vec![], false).await;
    assert_eq!((enq["label"].as_str().unwrap(), enq["status"].as_str().unwrap()), (format!("ENQ/{}/0001", fy()).as_str(), "open"));
    let qt = ok_doc(b, &b.owner, "quotation", &s.lakshmi, vec![ln(&s.fan, 1000)], false).await;
    assert_eq!(qt["label"], format!("QT/{}/0001", fy()));
    // A quotation or order needs a product; an enquiry does not.
    let (st, v) = make(b, &b.owner, "order", &s.lakshmi, vec![], false).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    // The financial year comes from the date: March is the year before.
    let (st, old) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "order", "doc_date": "2026-03-31",
            "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000 }] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{old}");
    assert_eq!(old["label"], "SO/25-26/0001");
    // Sending needs the version.
    let (st, _) = act(b, &b.owner, &id(&first), "submit", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn dates_far_back_need_the_office_and_far_ahead_are_refused() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let body = |date: String| json!({ "kind": "order", "doc_date": date,
        "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000 }] }] });
    let (st, v) = b.post("/sales/docs", &sp, body(days_ago(10))).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"], "sales_backdate");
    let (st, _) = b.post("/sales/docs", &sp, body(days_ago(5))).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b.post("/sales/docs", &b.owner, body(days_ago(10))).await;
    assert_eq!(st, StatusCode::OK);
    let ahead = vk_server::api::books::add_days(&today(), 40).unwrap();
    let (st, _) = b.post("/sales/docs", &b.owner, body(ahead)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn offline_work_written_long_ago_is_kept_and_an_order_waits() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let body = |id: &str, kind: &str, date: String, offline: bool| json!({ "id": id, "kind": kind, "doc_date": date, "offline": offline, "submit": true,
        "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000 }] }] });
    // Online, the salesperson still cannot date an order 12 days back.
    let (st, v) = b.post("/sales/docs", &sp, body("phone-sunil-back0001", "order", days_ago(12), false)).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::FORBIDDEN, Some("sales_backdate")), "{v}");
    // Written on the phone 12 days ago and only now sent: kept with its date, waiting for approval.
    let (st, o) = b.post("/sales/docs", &sp, body("phone-sunil-back0002", "order", days_ago(12), true)).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!((o["doc_date"].as_str(), o["status"].as_str()), (Some(days_ago(12).as_str()), Some("waiting_approval")), "{o}");
    let r = o["approval_reasons"].as_array().unwrap().iter().find(|r| r["kind"] == "backdated").unwrap_or_else(|| panic!("{o}"));
    assert_eq!(r, &json!({ "kind": "backdated", "part_id": null, "workspace_id": null,
        "text": "Written on the phone 12 days before it reached the server", "figures": null }));
    // Sent again: the same order once.
    let (st, again) = b.post("/sales/docs", &sp, body("phone-sunil-back0002", "order", days_ago(12), true)).await;
    assert_eq!((st, again["id"].clone()), (StatusCode::OK, o["id"].clone()));
    // An offline return keeps its date and is submitted as usual; the audit records the delay.
    let (st, r) = b.post("/sales/docs", &sp, json!({ "id": "phone-sunil-back0003", "kind": "return", "doc_date": days_ago(9), "offline": true,
        "submit": true, "return_reason": "Damaged", "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000 }] }] })).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!((r["doc_date"].as_str(), r["status"].as_str()), (Some(days_ago(9).as_str()), Some("submitted")));
    assert!(r["approval_reasons"].as_array().unwrap().is_empty(), "{r}");
    let created = r["history"].as_array().unwrap().iter().find(|h| h["action"] == "sales.doc_created").unwrap();
    assert_eq!(created["detail"]["backdated_days"], 9, "{created}");
    // Recent offline work is not flagged; far ahead is refused even offline.
    let (st, o) = b.post("/sales/docs", &sp, body("phone-sunil-back0004", "order", days_ago(3), true)).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert!(kinds(&o).iter().all(|k| k != "backdated"), "{o}");
    let ahead = vk_server::api::books::add_days(&today(), 40).unwrap();
    let (st, _) = b.post("/sales/docs", &sp, body("phone-sunil-back0005", "order", ahead, true)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn enquiry_becomes_quotation_then_revision_then_order() {
    let s = shop().await;
    let b = &s.b;
    let enq = ok_doc(b, &b.owner, "enquiry", &s.lakshmi, vec![], false).await;
    let eid = id(&enq);
    assert_eq!(enq["can"]["convert_to_quotation"], true);
    // Nothing to quote yet.
    let (st, v) = act(b, &b.owner, &eid, "convert", json!({ "to": "quotation" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    // Stale version is refused; the right one replaces the lines.
    let (st, _) = b.patch(&format!("/sales/docs/{eid}"), &b.owner, json!({ "version": 99, "parts": [] })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, enq) = b
        .patch(&format!("/sales/docs/{eid}"), &b.owner, json!({ "version": enq["version"], "notes": "Wants 2 fans",
            "parts": [{ "party_id": s.lakshmi, "lines": [ln(&s.fan, 2000)] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{enq}");
    assert_eq!(enq["notes"], "Wants 2 fans");

    let (st, qt) = act(b, &b.owner, &eid, "convert", json!({ "to": "quotation" })).await;
    assert_eq!(st, StatusCode::OK, "{qt}");
    assert_eq!((qt["kind"].as_str(), qt["status"].as_str()), (Some("quotation"), Some("draft")));
    assert_eq!(qt["source"]["id"], eid.as_str());
    assert_eq!(qt["source"]["label"], format!("ENQ/{}/0001", fy()));
    assert_eq!(qt["parts"][0]["lines"][0]["qty"], 2000);
    let (_, e) = b.get(&format!("/sales/docs/{eid}"), &b.owner).await;
    assert_eq!(e["status"], "quoted");
    let qid = id(&qt);
    let (st, qt) = act(b, &b.owner, &qid, "submit", json!({ "version": qt["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{qt}");
    assert_eq!(qt["status"], "sent");

    // Revise: same number, R1, a draft; the old one points to it and can no longer be converted.
    let (st, r1) = act(b, &b.owner, &qid, "revise", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{r1}");
    assert_eq!(r1["label"], format!("QT/{}/0001-R1", fy()));
    assert_eq!(r1["status"], "draft");
    let (_, old) = b.get(&format!("/sales/docs/{qid}"), &b.owner).await;
    assert_eq!(old["replaced_by"]["id"], r1["id"]);
    assert_eq!(old["can"]["convert_to_order"], false);
    let (st, _) = act(b, &b.owner, &qid, "convert", json!({ "to": "order" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Change the revision's price, then turn it into an order: the quoted price is kept.
    let r1id = id(&r1);
    let (st, r1) = b
        .patch(&format!("/sales/docs/{r1id}"), &b.owner, json!({ "version": r1["version"],
            "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 2000, "rate_paise": 235_000, "price_reason": "Two pieces" }] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{r1}");
    let (st, so) = act(b, &b.owner, &r1id, "convert", json!({ "to": "order" })).await;
    assert_eq!(st, StatusCode::OK, "{so}");
    assert_eq!((so["kind"].as_str(), so["status"].as_str()), (Some("order"), Some("draft")));
    assert_eq!(so["label"], format!("SO/{}/0001", fy()));
    assert!(so["approval_reasons"].as_array().unwrap().is_empty(), "{so}");
    let l = &so["parts"][0]["lines"][0];
    assert_eq!((l["rate_paise"].as_i64(), l["list_rate_paise"].as_i64(), l["price_reason"].as_str()), (Some(235_000), Some(240_000), Some("Two pieces")));
    assert_eq!(so["source"]["id"], r1id.as_str());
    let (_, r1) = b.get(&format!("/sales/docs/{r1id}"), &b.owner).await;
    assert_eq!(r1["status"], "accepted");
    let actions: Vec<&str> = r1["history"].as_array().unwrap().iter().map(|h| h["action"].as_str().unwrap()).collect();
    assert!(actions.contains(&"sales.doc_created") && actions.contains(&"sales.doc_converted"), "{actions:?}");

    // An enquiry line nobody priced cannot become a quotation.
    let (st, p) = b.post("/products", &b.owner, json!({ "name": "Wall Clock", "unit": "Nos" })).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    let e2 = ok_doc(b, &b.owner, "enquiry", &s.lakshmi, vec![ln(p["id"].as_str().unwrap(), 1000)], false).await;
    assert_eq!(e2["parts"][0]["lines"][0]["rate_paise"], 0);
    let (st, v) = act(b, &b.owner, &id(&e2), "convert", json!({ "to": "quotation" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("enter a rate for Wall Clock"), "{v}");
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn an_expired_quotation_still_becomes_an_order_that_waits() {
    let s = shop().await;
    let b = &s.b;
    let yesterday = days_ago(1);
    let (st, qt) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "quotation", "valid_until": yesterday,
            "parts": [{ "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{qt}");
    assert_eq!(qt["expired"], true);
    let (st, so) = act(b, &b.owner, &id(&qt), "convert", json!({ "to": "order" })).await;
    assert_eq!(st, StatusCode::OK, "{so}");
    assert_eq!(kinds(&so), vec!["quotation_expired"]);
    assert_eq!(so["approval_reasons"][0]["text"], format!("Quotation expired on {yesterday}"));
    let (st, so) = act_v(b, &b.owner, &id(&so), "submit").await;
    assert_eq!(st, StatusCode::OK, "{so}");
    assert_eq!(so["status"], "waiting_approval");
    assert_eq!(kinds(&so), vec!["quotation_expired"]);

    // A product hidden since the quotation was made stops the conversion.
    let qt2 = ok_doc(b, &b.owner, "quotation", &s.lakshmi, vec![ln(&s.bulb, 1000)], false).await;
    let (st, _) = b.patch(&format!("/products/{}", s.bulb), &b.owner, json!({ "hidden": true })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = act(b, &b.owner, &id(&qt2), "convert", json!({ "to": "order" })).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::CONFLICT, Some("product_unavailable")), "{v}");
    assert_eq!(v["message"], "LED Bulb is no longer sold in Demo Traders.");
}

#[tokio::test]
async fn overdue_bills_and_credit_limit_make_an_order_wait_for_approval() {
    let s = shop().await;
    let b = &s.b;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    b.patch(&format!("/parties/{}", s.ganesh), &b.owner, json!({ "salesperson_id": spid })).await;

    // Ganesh has a bill 100 days old (limit 30): the order waits.
    let o = ok_doc(b, &sp, "order", &s.ganesh, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(o["status"], "waiting_approval", "{o}");
    assert_eq!(kinds(&o), vec!["overdue"]);
    // The salesperson has no receivables.view beyond their scope? They do (own scope): bill shown.
    assert!(o["approval_reasons"][0]["text"].as_str().unwrap().contains("S-1"), "{o}");
    assert_eq!(o["can"]["approve"], false);
    let oid = id(&o);
    // Stores staff see the order, but no bill names, no money, no audit figures.
    let (st, seen) = b.get(&format!("/sales/docs/{oid}"), &store).await;
    assert_eq!(st, StatusCode::OK, "{seen}");
    assert_eq!(seen["approval_reasons"][0]["text"], "Ganesh Agencies (Demo Traders) has a bill overdue by more than 30 days");
    assert_eq!(seen["approval_reasons"][0]["figures"], Value::Null);
    assert_eq!(seen["parts"][0]["lines"][0]["rate_paise"], Value::Null);
    assert_eq!(seen["totals"], Value::Null);
    for h in seen["history"].as_array().unwrap() {
        for k in ["companies", "prices_changed", "reason_kinds", "old_lines"] {
            assert!(h["detail"].get(k).is_none(), "{h}");
        }
    }

    let (st, _) = act_v(b, &sp, &oid, "approve").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, cur) = b.get(&format!("/sales/docs/{oid}"), &acct).await;
    let (st, v) = act(b, &acct, &oid, "approve", json!({ "note": "Promised payment Friday", "version": cur["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "confirmed");
    assert_eq!(v["approved_by"]["name"], "Ravi Accountant");
    assert_eq!(v["approval_note"], "Promised payment Friday");

    // Lakshmi owes 11,800; limit 14,000; one fan with GST is 2,832: over the limit.
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "credit_limit_paise": 1_400_000 })).await;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(o["status"], "waiting_approval");
    assert_eq!(kinds(&o), vec!["credit_limit"]);
    assert!(o["approval_reasons"][0]["text"].as_str().unwrap().contains("credit limit of ₹14,000.00"), "{o}");
    assert_eq!(o["approval_reasons"][0]["figures"]["outstanding_paise"], 1_180_000);
    let (_, seen) = b.get(&format!("/sales/docs/{}", id(&o)), &store).await;
    assert_eq!(seen["approval_reasons"][0]["text"], "Lakshmi Stores (Demo Traders) is over the credit limit");
    assert_eq!(seen["approval_reasons"][0]["figures"], Value::Null);
    // Bulbs for 70.80 fit under the limit: straight to confirmed.
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.bulb, 1000)], true).await;
    assert_eq!(o["status"], "confirmed", "{o}");

    // The overdue limit is per organisation; only sales.approve (everywhere) may change it.
    let (st, _) = b.put("/sales/settings", &sp, json!({ "overdue_days": 120 })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = b.put("/sales/settings", &acct, json!({ "overdue_days": 120 })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(b.get("/sales/settings", &sp).await.1["overdue_days"], 120);
    let o = ok_doc(b, &sp, "order", &s.ganesh, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(o["status"], "confirmed", "{o}");
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn confirmed_orders_not_yet_invoiced_count_against_the_credit_limit() {
    let s = shop().await;
    let b = &s.b;
    // Owes 11,800; limit 15,000. One fan (2,832) fits; a second fan on top of the first does not.
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "credit_limit_paise": 1_500_000 })).await;
    let first = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(first["status"], "confirmed", "{first}");
    let second = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(second["status"], "waiting_approval", "{second}");
    let f = &second["approval_reasons"][0]["figures"];
    assert_eq!((f["outstanding_paise"].as_i64(), f["open_orders_paise"].as_i64(), f["order_paise"].as_i64()), (Some(1_180_000), Some(283_200), Some(283_200)));
}

#[tokio::test]
async fn a_changed_price_stays_on_that_order_only() {
    let s = shop().await;
    let b = &s.b;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi,
        vec![json!({ "product_id": s.fan, "qty": 2000, "rate_paise": 230_000, "price_reason": "Matched a competitor" })], false).await;
    let l = &o["parts"][0]["lines"][0];
    assert_eq!(l["list_rate_paise"], 240_000);
    assert_eq!(l["rate_paise"], 230_000);
    assert_eq!(l["price_changed"], true);
    assert_eq!(l["price_changed_by"]["name"], "Asha Owner");
    assert_eq!(l["price_reason"], "Matched a competitor");
    assert_eq!(l["amount_paise"], 460_000);
    // The price list and the party's price are untouched; the next order gets the list price.
    let (_, pc) = b.get(&format!("/price-check?party_id={}&product_id={}", s.lakshmi, s.fan), &b.owner).await;
    assert_eq!(pc["price"]["price_paise"], 240_000, "{pc}");
    let next = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], false).await;
    let l = &next["parts"][0]["lines"][0];
    assert_eq!((l["rate_paise"].as_i64(), l["price_changed"].as_bool()), (Some(240_000), Some(false)));
    // A rate with GST is kept in that mode; the list rate is shown in the same mode.
    let w = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![json!({ "product_id": s.fan, "qty": 1000, "gst_mode": "with", "rate_paise": 283_200 })], false).await;
    let l = &w["parts"][0]["lines"][0];
    assert_eq!((l["gst_mode"].as_str(), l["list_rate_paise"].as_i64(), l["price_changed"].as_bool(), l["amount_paise"].as_i64()), (Some("with"), Some(283_200), Some(false), Some(240_000)));
    // 100 fans at 2,831.99 with GST: the total is exact, not 100 times a rounded unit price.
    let w = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![json!({ "product_id": s.fan, "qty": 100_000, "gst_mode": "with", "rate_paise": 283_199 })], false).await;
    assert_eq!(w["totals"], json!({ "before_gst": 23_999_915, "gst": 4_319_985, "with_gst": 28_319_900 }), "{w}");
    // A product with no price needs a rate.
    let (st, p) = b.post("/products", &b.owner, json!({ "name": "Wall Clock", "unit": "Nos" })).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    let (st, v) = make(b, &b.owner, "order", &s.lakshmi, vec![ln(p["id"].as_str().unwrap(), 1000)], false).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("no price"), "{v}");
}

#[tokio::test]
async fn editing_a_draft_keeps_prices_and_who_changed_them() {
    let s = shop().await;
    let b = &s.b;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi,
        vec![json!({ "product_id": s.fan, "qty": 1000, "rate_paise": 230_000, "price_reason": "Deal" }), ln(&s.bulb, 1000)], false).await;
    let oid = id(&o);
    let fan_line = o["parts"][0]["lines"][0]["id"].as_str().unwrap().to_string();
    // Two fans now, the bulbs out, five bulbs in: the fan keeps its rate, reason and who changed it.
    let (st, e) = b
        .patch(&format!("/sales/docs/{oid}"), &b.owner, json!({ "version": o["version"], "parts": [{ "party_id": s.lakshmi, "lines": [
            { "line_id": fan_line, "product_id": s.fan, "qty": 2000 }, ln(&s.bulb, 5000)
        ] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["version"], o["version"].as_i64().unwrap() + 1);
    let lines = e["parts"][0]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2);
    let fan = &lines[0];
    assert_eq!((fan["qty"].as_i64(), fan["rate_paise"].as_i64(), fan["list_rate_paise"].as_i64()), (Some(2000), Some(230_000), Some(240_000)));
    assert_eq!((fan["price_changed_by"]["name"].as_str(), fan["price_reason"].as_str(), fan["amount_paise"].as_i64()), (Some("Asha Owner"), Some("Deal"), Some(460_000)));
    assert_eq!(fan["price_changed_at"], o["parts"][0]["lines"][0]["price_changed_at"]);
    assert_eq!(lines[1]["qty"], 5000);
    // The old lines are in the audit log, not in what viewers see.
    let changed = e["history"].as_array().unwrap().iter().find(|h| h["action"] == "sales.doc_changed").unwrap();
    assert!(changed["detail"].get("old_lines").is_none(), "{changed}");
    assert_eq!(changed["detail"]["lines_replaced"], true);

    // Someone who cannot see prices edits a line: its rate stays, never back to the list price.
    salesperson_without_prices(b).await;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let d = ok_doc(b, &sp, "order", &s.lakshmi, vec![json!({ "product_id": s.fan, "qty": 1000, "rate_paise": 1 })], false).await;
    let did = id(&d);
    assert_eq!(d["parts"][0]["lines"][0]["rate_paise"], Value::Null, "prices hidden from them");
    let (_, d) = b.get(&format!("/sales/docs/{did}"), &b.owner).await;
    assert_eq!(d["parts"][0]["lines"][0]["rate_paise"], 240_000, "their rate was ignored");
    let line_id = d["parts"][0]["lines"][0]["id"].as_str().unwrap().to_string();
    let (st, d) = b
        .patch(&format!("/sales/docs/{did}"), &b.owner, json!({ "version": d["version"], "parts": [{ "party_id": s.lakshmi, "lines": [
            { "line_id": line_id, "product_id": s.fan, "qty": 1000, "rate_paise": 220_000, "price_reason": "Owner deal" }
        ] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    let line_id = d["parts"][0]["lines"][0]["id"].as_str().unwrap().to_string();
    let (st, d) = b
        .patch(&format!("/sales/docs/{did}"), &sp, json!({ "version": d["version"], "parts": [{ "party_id": s.lakshmi, "lines": [
            { "line_id": line_id, "product_id": s.fan, "qty": 3000, "rate_paise": 999 }
        ] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    let (_, d) = b.get(&format!("/sales/docs/{did}"), &b.owner).await;
    let l = &d["parts"][0]["lines"][0];
    assert_eq!((l["qty"].as_i64(), l["rate_paise"].as_i64(), l["price_reason"].as_str()), (Some(3000), Some(220_000), Some("Owner deal")));
    assert_eq!(l["price_changed_by"]["name"], "Asha Owner");
    assert_eq!(l["amount_paise"], 660_000);
}

#[tokio::test]
async fn party_and_group_schemes_pick_the_best_price() {
    let s = shop().await;
    let b = &s.b;
    let (_, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let scheme = |body: Value| async move {
        let (st, v) = b.post("/sales/schemes", &b.owner, body).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        v
    };
    scheme(json!({ "party_id": s.ganesh, "product_id": s.fan, "kind": "slab", "min_qty": 10_000, "rate_paise": 230_000, "gst_mode": "before" })).await;
    scheme(json!({ "party_id": s.ganesh, "product_id": s.fan, "kind": "discount", "min_qty": 5_000, "discount_bp": 500 })).await;
    let free = scheme(json!({ "party_id": s.ganesh, "product_id": s.fan, "kind": "free", "buy_qty": 10_000, "free_qty": 1_000 })).await;
    assert_eq!(free["text"], "Scheme: 1 free on every 10");
    // Only prices.edit sets schemes.
    let (st, _) = b.post("/sales/schemes", &sp, json!({ "party_id": s.ganesh, "kind": "discount", "discount_bp": 100 })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = b.post("/sales/schemes", &b.owner, json!({ "kind": "discount", "discount_bp": 100 })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "no company-wide schemes: {v}");

    let (ganesh, fan) = (&s.ganesh, &s.fan);
    let quote = |qty: i64, token: &'static str| async move {
        let t = if token == "owner" { b.owner.clone() } else { token.to_string() };
        let (st, v) = b.get(&format!("/sales/quote?party_id={ganesh}&product_id={fan}&qty={qty}"), &t).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        v
    };
    // 10 fans: slab 2,300, 5% off 2,280, 1 free on 10 = 2,181.82 each: the free scheme wins.
    let q = quote(10_000, "owner").await;
    assert_eq!((q["scheme"]["kind"].as_str(), q["free_qty"].as_i64()), (Some("free"), Some(1_000)), "{q}");
    assert_eq!(q["schemes"].as_array().unwrap().len(), 3);
    assert_eq!(q["free_stock"]["tally_qty"], 12_000);
    // 5 fans: only the discount helps.
    let q = quote(5_000, "owner").await;
    assert_eq!((q["scheme"]["kind"].as_str(), q["discount_bp"].as_i64()), (Some("discount"), Some(500)), "{q}");
    assert_eq!(q["amount_paise"], 1_140_000);
    // 4 fans: none.
    assert_eq!(quote(4_000, "owner").await["scheme"], Value::Null);
    // Someone without prices.view learns that a scheme applies, not its terms.
    let (st, q) = b.get(&format!("/sales/quote?party_id={ganesh}&product_id={fan}&qty=5000"), &store).await;
    assert_eq!(st, StatusCode::OK, "{q}");
    assert_eq!(q["scheme"], json!({ "applies": true, "free_qty": 0, "text": "Scheme applied" }));
    assert!(q.get("schemes").is_none() && q.get("discount_bp").is_none() && q.get("price").is_none(), "{q}");

    // On an order line the scheme shows with its free quantity.
    let o = ok_doc(b, &b.owner, "order", &s.ganesh, vec![ln(&s.fan, 20_000)], false).await;
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["free_qty"].as_i64(), l["scheme_text"].as_str(), l["amount_paise"].as_i64()), (Some(2_000), Some("Scheme: 1 free on every 10"), Some(4_800_000)), "{l}");
    let (_, seen) = b.get(&format!("/sales/docs/{}", id(&o)), &store).await;
    assert_eq!(seen["parts"][0]["lines"][0]["scheme_text"], "Scheme applied");

    // A group scheme reaches every party in the group; the party's own scheme wins a tie.
    let (st, g) = b.post("/party-groups", &b.owner, json!({ "name": "Big Dealers" })).await;
    assert_eq!(st, StatusCode::OK, "{g}");
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "group_id": g["id"] })).await;
    let gs = scheme(json!({ "group_id": g["id"], "kind": "discount", "discount_bp": 300 })).await;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.bulb, 1000)], false).await;
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["discount_bp"].as_i64(), l["amount_paise"].as_i64(), l["scheme_id"].as_str()), (Some(300), Some(5_820), gs["id"].as_str()));
    let own = scheme(json!({ "party_id": s.lakshmi, "product_id": s.bulb, "kind": "discount", "discount_bp": 300 })).await;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.bulb, 1000)], false).await;
    assert_eq!(o["parts"][0]["lines"][0]["scheme_id"], own["id"]);
    let (_, list) = b.get(&format!("/sales/schemes?party_id={}", s.lakshmi), &b.owner).await;
    assert_eq!(list["schemes"].as_array().unwrap().len(), 2, "party's and group's: {list}");
    // A salesperson with no parties sees only the group's scheme, not other parties' deals.
    let (_, list) = b.get("/sales/schemes", &sp).await;
    let ids: Vec<&str> = list["schemes"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec![gs["id"].as_str().unwrap()], "{list}");
    // Archived schemes stop applying.
    let (st, _) = b.post(&format!("/sales/schemes/{}/archive", id(&own)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b.post(&format!("/sales/schemes/{}/archive", id(&gs)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK);
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.bulb, 1000)], false).await;
    assert_eq!(o["parts"][0]["lines"][0]["discount_bp"], 0);
    // The price list itself never changed.
    let (_, pc) = b.get(&format!("/price-check?party_id={}&product_id={}", s.ganesh, s.fan), &b.owner).await;
    assert_eq!(pc["price"]["price_paise"], 240_000);
}

#[tokio::test]
async fn a_salesperson_works_only_with_their_own_parties() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (_, sp2) = b.member("meena", "Meena Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;

    let (st, _) = make(b, &sp, "order", &s.ganesh, vec![ln(&s.fan, 1000)], false).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "Ganesh is not Sunil's party");
    let mine = ok_doc(b, &sp, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(mine["salesperson"]["name"], "Sunil Sales");
    let theirs = ok_doc(b, &b.owner, "order", &s.ganesh, vec![ln(&s.fan, 1000)], true).await;

    let (_, list) = b.get("/sales/docs", &sp).await;
    let ids: Vec<&str> = list["docs"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec![mine["id"].as_str().unwrap()], "{list}");
    let (_, list) = b.get("/sales/docs?q=Ganesh", &sp).await;
    assert!(list["docs"].as_array().unwrap().is_empty(), "{list}");
    let (st, _) = b.get(&format!("/sales/docs/{}", id(&theirs)), &sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = act(b, &sp, &id(&theirs), "approve", json!({ "version": theirs["version"] })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Another salesperson sees neither.
    let (_, list) = b.get("/sales/docs", &sp2).await;
    assert!(list["docs"].as_array().unwrap().is_empty(), "{list}");
    let (st, _) = b.get(&format!("/sales/docs/{}", id(&mine)), &sp2).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // The owner sees both.
    let (_, list) = b.get("/sales/docs", &b.owner).await;
    assert_eq!(list["docs"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn short_stock_never_blocks_and_shows_on_pending() {
    let s = shop().await;
    let b = &s.b;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 20_000)], true).await;
    assert_eq!(o["status"], "confirmed", "{o}");
    let l = &o["parts"][0]["lines"][0];
    assert_eq!(l["remaining_qty"], 20_000);
    assert_eq!(l["free_stock"]["tally_qty"], 12_000);
    assert_eq!(l["free_stock"]["free_qty"], -8_000, "{l}");
    assert_eq!(o["progress"], "not_invoiced");
    let (st, p) = b.get("/sales/pending", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    let rows = p["lines"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{p}");
    assert_eq!((rows[0]["remaining_qty"].as_i64(), rows[0]["free_stock"]["free_qty"].as_i64()), (Some(20_000), Some(-8_000)));
    assert_eq!(rows[0]["party"]["name"], "Lakshmi Stores");
    assert!(rows[0]["free_stock"]["freshness"]["state"].is_string());
    // A draft does not hold stock.
    ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 5_000)], false).await;
    let (_, q) = b.get(&format!("/sales/quote?party_id={}&product_id={}&qty=1000", s.lakshmi, s.fan), &b.owner).await;
    assert_eq!(q["free_stock"]["free_qty"], -8_000, "{q}");
}

#[tokio::test]
async fn tally_invoices_are_suggested_and_linked_by_a_person() {
    let s = shop().await;
    let b = &s.b;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let o = ok_doc(b, &sp, "order", &s.lakshmi, vec![ln(&s.fan, 3000), ln(&s.bulb, 10_000)], true).await;
    assert_eq!(o["status"], "confirmed", "{o}");
    let oid = id(&o);
    let part = o["parts"][0]["id"].as_str().unwrap().to_string();
    let other = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], true).await;
    let other_part = other["parts"][0]["id"].as_str().unwrap().to_string();

    let d = today();
    let (s21, s22, s23) = b.tally.with(|m| {
        let a = m.add_voucher(&d, "Sales", "S-21", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-5400.00", Some(("S-21", "New Ref"))), line("Sales", "5400.00", None)],
            vec![item("Ceiling Fan", "2 Nos", "2400.00/Nos", "4800.00"), item("LED Bulb", "10 Nos", "60.00/Nos", "600.00")]);
        let b2 = m.add_voucher(&d, "Sales", "S-22", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-100.00", Some(("S-22", "New Ref"))), line("Sales", "100.00", None)], vec![]);
        let c = m.add_voucher(&d, "Sales", "S-23", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "-2400.00", Some(("S-23", "New Ref"))), line("Sales", "2400.00", None)],
            vec![item("Ceiling Fan", "1 Nos", "2400.00/Nos", "2400.00")]);
        (a, b2, c)
    });
    assert_eq!(b.sync().await["status"], "ok");

    let (st, inv) = b.get(&format!("/sales/docs/{oid}/invoices"), &acct).await;
    assert_eq!(st, StatusCode::OK, "{inv}");
    let sugg = inv["parts"][0]["suggestions"].as_array().unwrap();
    let numbers: Vec<&str> = sugg.iter().map(|v| v["number"].as_str().unwrap()).collect();
    assert_eq!(numbers, vec!["S-21", "S-22"], "best match first, Ganesh's bill not offered: {inv}");
    assert_eq!(sugg[0]["matching_products"], 2);
    assert_eq!(inv["parts"][0]["can_decide"], true);

    let decide = |who: &str, part: &str, guid: &str, decision: &str| {
        let body = json!({ "part_id": part, "voucher_guid": guid, "decision": decision });
        let (who, oid) = (who.to_string(), oid.clone());
        async move { b.post(&format!("/sales/docs/{oid}/invoices"), &who, body).await }
    };
    // Only sales.approve decides.
    let (st, _) = decide(&sp, &part, &s21, "confirm").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, bad) = decide(&acct, &part, &s23, "confirm").await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "another party's bill: {bad}");
    let (st, _) = decide(&acct, &part, "no-such-voucher", "reject").await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a decision needs a real voucher");
    let (st, inv) = decide(&acct, &part, &s21, "confirm").await;
    assert_eq!(st, StatusCode::OK, "{inv}");
    assert_eq!(inv["parts"][0]["links"][0]["number"], "S-21");
    let (st, inv) = decide(&acct, &part, &s22, "reject").await;
    assert_eq!(st, StatusCode::OK, "{inv}");
    assert!(inv["parts"][0]["suggestions"].as_array().unwrap().is_empty(), "{inv}");
    // A voucher belongs to one order only.
    let (st, _) = b.post(&format!("/sales/docs/{}/invoices", id(&other)), &acct, json!({ "part_id": other_part, "voucher_guid": s21, "decision": "confirm" })).await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (_, o) = b.get(&format!("/sales/docs/{oid}"), &sp).await;
    assert_eq!(o["progress"], "partly_invoiced", "{o}");
    assert_eq!(o["parts"][0]["tally_invoice_made"], true);
    let lines = o["parts"][0]["lines"].as_array().unwrap();
    assert_eq!((lines[0]["invoiced_qty"].as_i64(), lines[0]["remaining_qty"].as_i64()), (Some(2000), Some(1000)));
    assert_eq!(lines[1]["remaining_qty"], 0);
    let (_, p) = b.get("/sales/pending", &b.owner).await;
    let mine: Vec<&Value> = p["lines"].as_array().unwrap().iter().filter(|r| r["doc_id"] == oid.as_str()).collect();
    assert_eq!(mine.len(), 1, "{p}");
    assert_eq!(mine[0]["remaining_qty"], 1000);
    // Once an invoice is linked the order cannot be cancelled, only closed.
    let (st, v) = act(b, &b.owner, &oid, "cancel", json!({ "reason": "Changed mind" })).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");

    let s24 = b.tally.with(|m| {
        m.add_voucher(&d, "Sales", "S-24", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-2400.00", Some(("S-24", "New Ref"))), line("Sales", "2400.00", None)],
            vec![item("Ceiling Fan", "1 Nos", "2400.00/Nos", "2400.00")])
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (st, _) = decide(&acct, &part, &s24, "confirm").await;
    assert_eq!(st, StatusCode::OK);
    let (_, o) = b.get(&format!("/sales/docs/{oid}"), &acct).await;
    assert_eq!((o["progress"].as_str(), o["status"].as_str()), (Some("invoiced"), Some("confirmed")), "not closed by itself");
    let (st, o) = act(b, &acct, &oid, "close", json!({ "version": o["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["status"], "closed");
    // Unlinking is a decision too; the row stays.
    let (st, _) = decide(&acct, &part, &s24, "reject").await;
    assert_eq!(st, StatusCode::OK);
    let (_, o) = b.get(&format!("/sales/docs/{oid}"), &acct).await;
    assert_eq!(o["progress"], "partly_invoiced");
    let actions: Vec<&str> = o["history"].as_array().unwrap().iter().map(|h| h["action"].as_str().unwrap()).collect();
    assert!(actions.contains(&"sales.invoice_linked") && actions.contains(&"sales.invoice_unlinked") && actions.contains(&"sales.invoice_rejected"), "{actions:?}");

    // The linked invoice is deleted in Tally: the link stays, flagged, and no longer counts.
    b.tally.with(|m| m.delete_voucher(&s21));
    full_sync(b).await;
    let (_, o) = b.get(&format!("/sales/docs/{oid}"), &acct).await;
    assert_eq!(o["parts"][0]["links"][0]["removed_in_tally"], true, "{o}");
    assert_eq!(o["parts"][0]["tally_invoice_made"], false);
    assert_eq!(o["progress"], "not_invoiced");
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn a_return_is_received_then_its_credit_note_is_linked() {
    let s = shop().await;
    let b = &s.b;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let d = days_ago(2);
    let (sale, ganesh_sale) = b.tally.with(|m| {
        let a = m.add_voucher(&d, "Sales", "S-31", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-600.00", Some(("S-31", "New Ref"))), line("Sales", "600.00", None)],
            vec![item("LED Bulb", "10 Nos", "60.00/Nos", "600.00")]);
        let g = m.add_voucher(&d, "Sales", "S-32", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "-600.00", Some(("S-32", "New Ref"))), line("Sales", "600.00", None)],
            vec![item("LED Bulb", "10 Nos", "60.00/Nos", "600.00")]);
        (a, g)
    });
    assert_eq!(b.sync().await["status"], "ok");

    let ret = |guid: &str| json!({ "kind": "return", "return_reason": "Five bulbs broken in transit", "submit": true,
        "parts": [{ "party_id": s.lakshmi, "invoice_guid": guid, "lines": [ln(&s.bulb, 5000)] }] });
    // The goods must come from one of this party's own sales invoices.
    let (st, v) = b.post("/sales/docs", &sp, ret(&ganesh_sale)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, r) = b.post("/sales/docs", &sp, ret(&sale)).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!((r["label"].as_str().unwrap(), r["status"].as_str().unwrap()), (format!("SR/{}/0001", fy()).as_str(), "submitted"));
    assert_eq!(r["parts"][0]["invoice_guid"], sale.as_str());
    assert_eq!(r["return_reason"], "Five bulbs broken in transit");
    let rid = id(&r);
    let (st, _) = act(b, &sp, &rid, "receive", json!({})).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "goods are checked by inventory or the office");
    let (st, r) = act(b, &acct, &rid, "receive", json!({})).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!((r["status"].as_str(), r["received_by"]["name"].as_str()), (Some("received"), Some("Ravi Accountant")));

    let cn = b.tally.with(|m| {
        m.add_voucher(&today(), "Credit Note", "CN-1", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "300.00", None), line("Sales", "-300.00", None)],
            vec![item("LED Bulb", "5 Nos", "60.00/Nos", "300.00")])
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (_, inv) = b.get(&format!("/sales/docs/{rid}/invoices"), &acct).await;
    let numbers: Vec<&str> = inv["parts"][0]["suggestions"].as_array().unwrap().iter().map(|v| v["number"].as_str().unwrap()).collect();
    assert_eq!(numbers, vec!["CN-1"], "credit notes only: {inv}");
    let (st, _) = b.post(&format!("/sales/docs/{rid}/invoices"), &acct, json!({ "part_id": r["parts"][0]["id"], "voucher_guid": sale, "decision": "confirm" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a sales invoice is not a credit note");
    let (st, _) = b.post(&format!("/sales/docs/{rid}/invoices"), &acct, json!({ "part_id": r["parts"][0]["id"], "voucher_guid": cn, "decision": "confirm" })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, r) = act_v(b, &acct, &rid, "close").await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!((r["status"].as_str(), r["parts"][0]["tally_invoice_made"].as_bool()), (Some("closed"), Some(true)));
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn an_offline_order_keeps_the_phones_price_and_waits_for_approval() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let body = json!({ "id": "phone-sunil-00000001", "kind": "order", "offline": true, "submit": true,
        "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 250_000 }] }] });
    let (st, o) = b.post("/sales/docs", &sp, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["offline"], true);
    assert_eq!(o["status"], "waiting_approval");
    assert_eq!(kinds(&o), vec!["phone_price"]);
    assert!(o["approval_reasons"][0]["text"].as_str().unwrap().ends_with(vk_server::api::sales::PHONE_APPROVAL), "{o}");
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["rate_paise"].as_i64(), l["list_rate_paise"].as_i64(), l["phone_price"].as_bool()), (Some(250_000), Some(240_000), Some(true)));
    assert_eq!(l["price_reason"], vk_server::api::sales::PHONE_REASON);
    // Sent again after the phone lost the answer: one order.
    let (st, again) = b.post("/sales/docs", &sp, body).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(again["id"], o["id"]);
    assert_eq!(b.get("/sales/docs?kind=order", &sp).await.1["docs"].as_array().unwrap().len(), 1);
    // Without the phone's list rate the server cannot tell a deliberate change from a stale copy:
    // the order waits.
    let (st, o2) = b
        .post("/sales/docs", &sp, json!({ "id": "phone-sunil-00000002", "kind": "order", "offline": true, "submit": true,
            "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 235_000, "price_reason": "Festival offer" }] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{o2}");
    assert_eq!(o2["status"], "waiting_approval", "{o2}");
    assert_eq!(o2["parts"][0]["lines"][0]["price_reason"], vk_server::api::sales::PHONE_REASON);
    // The phone's price matches the server's: straight through.
    let (st, o3) = b
        .post("/sales/docs", &sp, json!({ "id": "phone-sunil-00000003", "kind": "order", "offline": true, "submit": true,
            "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000 }] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{o3}");
    assert_eq!(o3["status"], "confirmed", "{o3}");

    // Above the MRP: refused online, kept offline and sent for approval.
    let (st, _) = b.patch(&format!("/products/{}", s.fan), &b.owner, json!({ "mrp_paise": 300_000 })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = make(b, &sp, "order", &s.lakshmi, vec![json!({ "product_id": s.fan, "qty": 1000, "rate_paise": 290_000 })], true).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("MRP"), "{v}");
    let (st, o4) = b
        .post("/sales/docs", &sp, json!({ "id": "phone-sunil-00000004", "kind": "order", "offline": true, "submit": true,
            "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 290_000 }] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{o4}");
    assert_eq!(o4["status"], "waiting_approval");
    assert_eq!(kinds(&o4), vec!["phone_price", "mrp"]);
}

#[tokio::test]
async fn cancel_and_lose_need_a_reason_and_follow_the_rules() {
    let s = shop().await;
    let b = &s.b;
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], false).await;
    let oid = id(&o);
    let (st, _) = act(b, &b.owner, &oid, "cancel", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, c) = act(b, &b.owner, &oid, "cancel", json!({ "reason": "Entered twice" })).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    assert_eq!((c["status"].as_str(), c["cancel_reason"].as_str()), (Some("cancelled"), Some("Entered twice")));
    let (st, _) = act(b, &b.owner, &oid, "cancel", json!({ "reason": "again" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.patch(&format!("/sales/docs/{oid}"), &b.owner, json!({ "version": c["version"], "notes": "x" })).await;
    assert_eq!(st, StatusCode::CONFLICT, "a cancelled order is not edited");

    let e = ok_doc(b, &b.owner, "enquiry", &s.lakshmi, vec![], false).await;
    let (st, _) = act(b, &b.owner, &id(&e), "lose", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, l) = act(b, &b.owner, &id(&e), "lose", json!({ "reason": "Bought elsewhere" })).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!(l["status"], "lost");

    // A confirmed order with no invoice yet: cancelled by sales.approve, not by its salesperson.
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let o = ok_doc(b, &sp, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(o["status"], "confirmed");
    assert_eq!(o["can"]["cancel"], false);
    let (st, _) = act(b, &sp, &id(&o), "cancel", json!({ "reason": "Party called" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = act(b, &b.owner, &id(&o), "cancel", json!({ "reason": "Party called" })).await;
    assert_eq!(st, StatusCode::OK);
    let (_, list) = b.get("/sales/docs?status=active", &b.owner).await;
    assert!(list["docs"].as_array().unwrap().is_empty(), "{list}");
}

/// Demo Traders and Vamana Enterprises (its own Tally): Shree Metals buys from Vamana; Bolt M8
/// has 4 Nos there, no GST known, on a Vamana list at 100 before GST.
async fn two_companies(s: &Shop) -> (String, String, String, FakeTally, Pc) {
    let b = &s.b;
    let (st, w) = b.h.post("/workspaces", Some(&b.owner), json!({ "name": "Vamana Enterprises" })).await;
    assert_eq!(st, StatusCode::OK, "{w}");
    let vam = w["id"].as_str().unwrap().to_string();
    let t = FakeTally::start(Flavor::Prime).await;
    t.with(|m| {
        m.company = "Vamana Enterprises".into();
        m.company_guid = "co-guid-2".into();
        m.add_master("GROUP", "Sundry Debtors", "&#4; Primary");
        m.add_master("GROUP", "Sales Accounts", "&#4; Primary");
        m.add_master("VOUCHERTYPE", "Sales", "Sales");
        m.add_master("LEDGER", "Sales", "Sales Accounts");
        m.add_master("LEDGER", "Shree Metals", "Sundry Debtors");
        m.add_voucher(&days_ago(5), "Sales", "V-2", Some("Shree Metals"),
            vec![line("Shree Metals", "-5000.00", Some(("V-2", "New Ref"))), line("Sales", "5000.00", None)], vec![]);
        m.add_master("STOCKGROUP", "Fasteners", "&#4; Primary");
        let bolt = m.add_master("STOCKITEM", "Bolt M8", "Fasteners");
        bolt.closing = "480.00".into();
        bolt.qty = Some(" 4 Nos".into());
    });
    let pc = connect_company(&b.h, &vam, &b.owner, &t, "Vamana Enterprises", "co-guid-2").await;
    let (st, v) = b.h.post(&format!("/w/{vam}/tally/sync"), Some(&b.owner), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let orders = pc.hello().await;
    vk_connector::sync::run(&pc.client, &pc.server, &orders).await.unwrap();
    let bolt = pid(b, &vam, "Bolt M8").await;
    let (_, l) = b.h.post(&format!("/w/{vam}/price-lists"), Some(&b.owner), json!({ "name": "Vamana", "gst_mode": "before" })).await;
    let (st, v) = b.h.post(&format!("/w/{vam}/price-lists/{}/prices", l["id"].as_str().unwrap()), Some(&b.owner),
        json!({ "items": [{ "product_id": bolt, "price_paise": 10_000 }] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, ps) = b.h.get(&format!("/w/{vam}/parties?q=Shree"), &b.owner).await;
    let shree = ps["parties"][0]["id"].as_str().unwrap().to_string();
    (vam, bolt, shree, t, pc)
}

#[tokio::test]
async fn one_order_reaches_two_companies() {
    let s = shop().await;
    let b = &s.b;
    let (vam, bolt, shree, t2, _pc2) = two_companies(&s).await;
    // Shree Metals is over a small credit limit in Vamana.
    let (st, v) = b.h.call(axum::http::Method::PATCH, &format!("/w/{vam}/parties/{shree}"), Some(&b.owner), Some(json!({ "credit_limit_paise": 1_000 }))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, o) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "order", "submit": true, "parts": [
            { "workspace_id": b.ws, "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] },
            { "workspace_id": vam, "party_id": shree, "lines": [ln(&bolt, 6000)] },
        ] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["status"], "waiting_approval", "{o}");
    assert_eq!(kinds(&o), vec!["credit_limit"]);
    assert_eq!(o["approval_reasons"][0]["workspace_id"], vam.as_str());
    assert_eq!(o["companies"], json!(["Demo Traders", "Vamana Enterprises"]));
    assert_eq!(o["parties"], json!(["Lakshmi Stores", "Shree Metals"]));
    // 2,400 + 18% on the fan; 6 bolts at 100 with no GST known.
    assert_eq!(o["totals"], json!({ "before_gst": 300_000, "gst": 43_200, "with_gst": 343_200 }));
    assert_eq!(o["parts"][1]["totals"]["before_gst"], 60_000);
    let oid = id(&o);
    // Two parts in one company are refused; a party of another company in this part too.
    let (st, _) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "order", "parts": [
            { "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] }, { "party_id": s.ganesh, "lines": [ln(&s.fan, 1000)] },
        ] }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = b.post("/sales/docs", &b.owner, json!({ "kind": "order", "parts": [{ "workspace_id": vam, "party_id": s.lakshmi, "lines": [ln(&bolt, 1000)] }] })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.post("/sales/docs", &b.owner, json!({ "kind": "order", "parts": [{ "workspace_id": vam, "party_id": shree, "lines": [ln(&s.fan, 1000)] }] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a Demo Traders product on a Vamana line");

    // A salesperson and an accountant of Demo Traders only see the Demo Traders part: not
    // Vamana's reason, not Vamana's party in a search.
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let (st, seen) = b.get(&format!("/sales/docs/{oid}"), &sp).await;
    assert_eq!(st, StatusCode::OK, "{seen}");
    assert_eq!((seen["parts"].as_array().unwrap().len(), seen["hidden_parts"].as_i64()), (1, Some(1)));
    assert!(seen["approval_reasons"].as_array().unwrap().is_empty(), "{seen}");
    assert_eq!(seen["can"]["cancel"], false);
    let (_, found) = b.get("/sales/docs?q=Shree", &sp).await;
    assert!(found["docs"].as_array().unwrap().is_empty(), "{found}");
    let (_, found) = b.get("/sales/docs?q=Lakshmi", &sp).await;
    assert_eq!(found["docs"].as_array().unwrap().len(), 1);
    // Approving needs sales.approve in every part's business: the accountant of one cannot.
    let (st, _) = act_v(b, &acct, &oid, "approve").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // The overdue limit covers both companies: an accountant of one cannot change it.
    let (st, _) = b.put("/sales/settings", &acct, json!({ "overdue_days": 45 })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.put("/sales/settings", &b.owner, json!({ "overdue_days": 45 })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, o) = act_v(b, &b.owner, &oid, "approve").await;
    assert_eq!(st, StatusCode::OK, "{o}");

    // Seen the same from either company.
    let (st, from_vam) = b.h.get(&format!("/w/{vam}/sales/docs/{oid}"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{from_vam}");
    assert_eq!(from_vam["parts"].as_array().unwrap().len(), 2);
    let (_, p) = b.h.get(&format!("/w/{vam}/sales/pending"), &b.owner).await;
    let rows = p["lines"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{p}");
    let bolt_row = rows.iter().find(|r| r["product"]["name"] == "Bolt M8").unwrap();
    assert_eq!((bolt_row["company"]["name"].as_str(), bolt_row["free_stock"]["free_qty"].as_i64()), (Some("Vamana Enterprises"), Some(-2_000)));
    let (_, l) = b.get(&format!("/sales/docs?workspace_id={vam}"), &b.owner).await;
    assert_eq!(l["docs"].as_array().unwrap().len(), 1);
    nothing_pushed(b, &b.ws, &b.tally).await;
    nothing_pushed(b, &vam, &t2).await;
}

#[tokio::test]
async fn the_return_form_lists_the_partys_own_sales_invoices() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let deleted = b.tally.with(|m| {
        let _old = m.add_voucher(&days_ago(20), "Sales", "S-41", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-2400.00", Some(("S-41", "New Ref"))), line("Sales", "2400.00", None)],
            vec![item("Ceiling Fan", "1 Nos", "2400.00/Nos", "2400.00")]);
        let _new = m.add_voucher(&days_ago(2), "Sales", "S-42", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-600.00", Some(("S-42", "New Ref"))), line("Sales", "600.00", None)],
            vec![item("LED Bulb", "10 Nos", "60.00/Nos", "600.00")]);
        let gone = m.add_voucher(&days_ago(1), "Sales", "S-43", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-60.00", Some(("S-43", "New Ref"))), line("Sales", "60.00", None)], vec![]);
        m.add_voucher(&days_ago(3), "Sales", "S-44", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "-600.00", Some(("S-44", "New Ref"))), line("Sales", "600.00", None)], vec![]);
        m.add_voucher(&days_ago(1), "Credit Note", "CN-9", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "60.00", None), line("Sales", "-60.00", None)], vec![]);
        gone
    });
    assert_eq!(b.sync().await["status"], "ok");
    b.tally.with(|m| m.delete_voucher(&deleted));
    full_sync(b).await;

    let url = |party: &str, q: &str| format!("/sales/invoices-for-party?workspace_id={}&party_id={party}&q={q}", b.ws);
    let (st, v) = b.get(&url(&s.lakshmi, ""), &sp).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let inv = v["invoices"].as_array().unwrap();
    let guids: Vec<&str> = inv.iter().map(|i| i["number"].as_str().unwrap()).collect();
    assert_eq!(guids, vec!["S-42", "S-3", "S-41"], "newest first; not deleted, not Ganesh's, not credit notes: {v}");
    assert_eq!((inv[0]["number"].as_str(), inv[0]["voucher_type"].as_str(), inv[0]["amount_paise"].as_i64()), (Some("S-42"), Some("Sales"), Some(60_000)));
    assert_eq!(inv[0]["items"][0], json!({ "item": "LED Bulb", "qty": 10_000, "unit": "Nos", "rate_paise": 6_000, "amount_paise": 60_000 }));
    // Search by number or item.
    let (_, v) = b.get(&url(&s.lakshmi, "Fan"), &sp).await;
    assert_eq!(v["invoices"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["invoices"][0]["number"], "S-41");
    // Not their party.
    let (st, _) = b.get(&url(&s.ganesh, ""), &sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // Without prices.view: what was sold, not for how much.
    salesperson_without_prices(b).await;
    let (_, v) = b.get(&url(&s.lakshmi, ""), &sp).await;
    assert_eq!(v["invoices"][0]["amount_paise"], Value::Null);
    assert_eq!(v["invoices"][0]["items"][0]["rate_paise"], Value::Null);
    assert_eq!(v["invoices"][0]["items"][0]["qty"], 10_000);
    // No sales.create: refused.
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (st, _) = b.get(&url(&s.lakshmi, ""), &store).await;
    assert!(st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND, "{st}");
    nothing_pushed(b, &b.ws, &b.tally).await;
}

// ---------- the phone's offline copy for orders and returns ----------

fn names(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn the_phone_pack_holds_only_what_the_salesperson_may_see() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    // Lakshmi's and Ganesh's own schemes; a scheme of Lakshmi's group and of another group.
    let (_, g) = b.post("/party-groups", &b.owner, json!({ "name": "Big Dealers" })).await;
    let (_, g2) = b.post("/party-groups", &b.owner, json!({ "name": "Other Dealers" })).await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "group_id": g["id"] })).await;
    let scheme = |body: Value| async move {
        let (st, v) = b.post("/sales/schemes", &b.owner, body).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        id(&v)
    };
    let mine = scheme(json!({ "party_id": s.lakshmi, "product_id": s.fan, "kind": "discount", "min_qty": 5_000, "discount_bp": 500 })).await;
    let theirs = scheme(json!({ "party_id": s.ganesh, "product_id": s.fan, "kind": "slab", "rate_paise": 200_000, "gst_mode": "before" })).await;
    let group = scheme(json!({ "group_id": g["id"], "kind": "free", "buy_qty": 10_000, "free_qty": 1_000 })).await;
    let other_group = scheme(json!({ "group_id": g2["id"], "kind": "discount", "discount_bp": 900 })).await;
    let ended = scheme(json!({ "party_id": s.lakshmi, "kind": "discount", "discount_bp": 100, "valid_to": days_ago(1) })).await;
    // Lakshmi's own price for bulbs, and Sales invoices: one in the window, one too old.
    let (st, v) = b.post(&format!("/parties/{}/prices", s.lakshmi), &b.owner, json!({ "product_id": s.bulb, "price_paise": 5_500, "gst_mode": "before" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    b.tally.with(|m| {
        m.add_voucher(&days_ago(20), "Sales", "S-41", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-2400.00", Some(("S-41", "New Ref"))), line("Sales", "2400.00", None)],
            vec![item("Ceiling Fan", "1 Nos", "2400.00/Nos", "2400.00")]);
        m.add_voucher(&days_ago(120), "Sales", "S-0", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-60.00", Some(("S-0", "New Ref"))), line("Sales", "60.00", None)], vec![]);
        m.add_voucher(&days_ago(3), "Sales", "S-44", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "-600.00", Some(("S-44", "New Ref"))), line("Sales", "600.00", None)], vec![]);
    });
    assert_eq!(b.sync().await["status"], "ok");
    // A confirmed order holds 2 fans.
    ok_doc(b, &b.owner, "order", &s.ganesh, vec![ln(&s.fan, 2_000)], false).await;
    let held = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 2_000)], true).await;
    let (st, held) = act_v(b, &b.owner, &id(&held), "approve").await;
    assert_eq!((st, held["status"].as_str()), (StatusCode::OK, Some("confirmed")), "{held}");

    let (st, p) = b.get("/sales/offline-pack", &sp).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert!(p["made_at"].as_i64().unwrap() > 0 && p["today"] == today());
    assert_eq!(p["invoice_days"], 90);
    let cos = p["companies"].as_array().unwrap();
    assert_eq!(cos.len(), 1);
    let co = &cos[0];
    assert_eq!((co["id"].as_str(), co["sees_prices"].as_bool()), (Some(b.ws.as_str()), Some(true)));
    assert!(co["freshness"]["state"].is_string(), "{co}");
    // Only Sunil's party.
    assert_eq!(names(&co["parties"]), vec!["Lakshmi Stores"]);
    let lk = &co["parties"][0];
    assert_eq!(lk["group_id"], g["id"]);
    assert_eq!(lk["own_prices"][&s.bulb], json!({ "price_paise": 5_500, "gst_mode": "before" }));
    assert_eq!(lk["lists"].as_array().unwrap().len(), 1, "the default list: {lk}");
    let inv: Vec<&str> = lk["invoices"].as_array().unwrap().iter().map(|i| i["number"].as_str().unwrap()).collect();
    assert_eq!(inv, vec!["S-3", "S-41"], "last 90 days, newest first, only this party's");
    assert_eq!(lk["invoices"][1]["items"][0]["item"], "Ceiling Fan");
    assert_eq!(lk["invoices"][1]["amount_paise"], 240_000);
    // Products with free stock and the Dealer list; no cost anywhere.
    let fan = co["products"].as_array().unwrap().iter().find(|x| x["id"] == s.fan.as_str()).unwrap();
    assert_eq!(fan["free_stock"], json!({ "tally_qty": 12_000, "on_orders_qty": 2_000, "free_qty": 10_000 }));
    assert_eq!((fan["gst_rate_bp"].as_i64(), fan["tally_item"].as_str()), (Some(1800), Some("Ceiling Fan")));
    let dealer = &co["lists"][0];
    assert_eq!((dealer["name"].as_str(), dealer["prices"][&s.fan]["price_paise"].as_i64()), (Some("Dealer"), Some(240_000)));
    let text = p.to_string();
    assert!(!text.contains("cost") && !text.contains("closing_value"), "never cost: {text}");
    // Schemes of Lakshmi and of her group, still running; never Ganesh's or another group's.
    let ids: HashSet<&str> = co["schemes"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, HashSet::from([mine.as_str(), group.as_str()]), "{}", co["schemes"]);
    assert!(!ids.contains(theirs.as_str()) && !ids.contains(other_group.as_str()) && !ids.contains(ended.as_str()));

    // The Owner gets every party and every running scheme of a party or a group with parties
    // (Other Dealers has none, so its scheme helps nobody on the phone).
    let (_, op) = b.get("/sales/offline-pack", &b.owner).await;
    let oco = &op["companies"][0];
    let on = names(&oco["parties"]);
    assert!(on.contains(&"Ganesh Agencies".to_string()) && on.contains(&"Lakshmi Stores".to_string()), "{on:?}");
    let ids: HashSet<&str> = oco["schemes"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, HashSet::from([mine.as_str(), theirs.as_str(), group.as_str()]), "{}", oco["schemes"]);

    // Without prices.view: no lists, own prices, schemes or invoice amounts.
    salesperson_without_prices(b).await;
    let (_, p) = b.get("/sales/offline-pack", &sp).await;
    let co = &p["companies"][0];
    assert_eq!(co["sees_prices"], false);
    assert!(co.get("lists").is_none() && co.get("schemes").is_none(), "{co}");
    let lk = &co["parties"][0];
    assert!(lk.get("own_prices").is_none() && lk.get("lists").is_none() && lk.get("group_id").is_none(), "{lk}");
    assert_eq!(lk["invoices"][1]["amount_paise"], Value::Null);
    assert_eq!(lk["invoices"][1]["items"][0]["rate_paise"], Value::Null);
    assert_eq!(lk["invoices"][1]["items"][0]["qty"], 1_000);
    assert!(!co["products"].as_array().unwrap().is_empty(), "products and stock still");

    // No sales.create anywhere: no pack.
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (st, _) = b.get("/sales/offline-pack", &store).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, coll) = b.member("ravi", "Ravi Collector", "collection_executive").await;
    let (st, _) = b.get("/sales/offline-pack", &coll).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn the_phone_pack_covers_each_company_and_links_the_same_party() {
    let s = shop().await;
    let b = &s.b;
    let (vam, bolt, shree, t2, _pc2) = two_companies(&s).await;
    let (st, v) = b.post("/companies/links", &b.owner, json!({ "kind": "party", "a": s.lakshmi, "b": shree, "decision": "same" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, p) = b.get("/sales/offline-pack", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    let cos = p["companies"].as_array().unwrap();
    assert_eq!(names(&p["companies"]), vec!["Demo Traders", "Vamana Enterprises"]);
    let lk = cos[0]["parties"].as_array().unwrap().iter().find(|x| x["id"] == s.lakshmi.as_str()).unwrap();
    assert_eq!(lk["linked"], json!([{ "company_id": vam, "party_id": shree, "name": "Shree Metals" }]));
    let sh = cos[1]["parties"].as_array().unwrap().iter().find(|x| x["id"] == shree.as_str()).unwrap();
    assert_eq!(sh["linked"][0]["party_id"], s.lakshmi.as_str());
    assert_eq!(sh["invoices"][0]["number"], "V-2");
    let b8 = cos[1]["products"].as_array().unwrap().iter().find(|x| x["id"] == bolt.as_str()).unwrap();
    assert_eq!(b8["free_stock"]["tally_qty"], 4_000);
    assert_eq!(cos[1]["lists"][0]["prices"][&bolt]["price_paise"], 10_000);
    // Ganesh is linked to nothing.
    let gn = cos[0]["parties"].as_array().unwrap().iter().find(|x| x["id"] == s.ganesh.as_str()).unwrap();
    assert_eq!(gn["linked"], json!([]));
    // A salesperson of Demo Traders only: one company, and no link into a company they cannot open.
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let (_, p) = b.get("/sales/offline-pack", &sp).await;
    assert_eq!(names(&p["companies"]), vec!["Demo Traders"]);
    assert_eq!(p["companies"][0]["parties"][0]["linked"], json!([]));
    // An order made from the pack reaches both companies, sent the way the phone sends it.
    let body = json!({ "id": "phone-owner-two-cos-1", "kind": "order", "offline": true, "submit": true, "parts": [
        { "workspace_id": b.ws, "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000, "gst_mode": "before" }] },
        { "workspace_id": vam, "party_id": shree, "lines": [{ "product_id": bolt, "qty": 2000, "rate_paise": 10_000, "gst_mode": "before" }] },
    ] });
    let (st, o) = b.post("/sales/docs", &b.owner, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!((o["status"].as_str(), o["offline"].as_bool()), (Some("confirmed"), Some(true)), "{o}");
    let (st, again) = b.post("/sales/docs", &b.owner, body).await;
    assert_eq!((st, again["id"].clone()), (StatusCode::OK, o["id"].clone()));
    nothing_pushed(b, &b.ws, &b.tally).await;
    nothing_pushed(b, &vam, &t2).await;
}

/// A tiny deterministic random source, so the run is the same every time.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pct(&mut self) -> u64 {
        self.next() % 100
    }
}

/// 300 orders queued on a phone with no signal, sent the way the phone sends them (oldest
/// first, stopping at a network failure and trying again later), with requests lost before the
/// server, answers lost after it, and the same order sent twice. Exactly 300 orders arrive.
#[tokio::test]
async fn three_hundred_queued_orders_arrive_once_through_failures_and_duplicates() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    const N: usize = 300;
    let mut queue: Vec<(String, Value)> = (0..N)
        .map(|i| {
            let id = format!("phone-sunil-sim-{i:05}");
            let lines = vec![json!({ "product_id": if i % 2 == 0 { &s.fan } else { &s.bulb }, "qty": 1000 + (i as i64 % 5) * 1000,
                "rate_paise": if i % 2 == 0 { 240_000 } else { 6_000 }, "gst_mode": "before" })];
            (id.clone(), json!({ "id": id, "kind": "order", "offline": true, "submit": true, "notes": format!("sim {i}"),
                "parts": [{ "party_id": s.lakshmi, "lines": lines }] }))
        })
        .collect();
    let mut rng = Lcg(20261204);
    let mut labels: HashMap<String, String> = HashMap::new();
    let (mut lost_requests, mut lost_answers, mut duplicates, mut rounds) = (0, 0, 0, 0);
    while !queue.is_empty() {
        rounds += 1;
        assert!(rounds < 5_000, "the queue never emptied: {} left", queue.len());
        // One run of the phone's sender: oldest first, until a network failure.
        while let Some((id, body)) = queue.first().cloned() {
            let roll = rng.pct();
            if roll < 15 {
                lost_requests += 1; // never reached the server
                break;
            }
            let (st, v) = b.post("/sales/docs", &sp, body.clone()).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            let label = v["label"].as_str().unwrap().to_string();
            if let Some(first) = labels.insert(id.clone(), label.clone()) {
                assert_eq!(first, label, "a resend must answer with the same document");
            }
            if roll < 30 {
                lost_answers += 1; // the server kept it; the phone did not hear back
                break;
            }
            if roll < 45 {
                duplicates += 1; // sent twice (two quick taps, two tabs)
                let (st, v2) = b.post("/sales/docs", &sp, body).await;
                assert_eq!(st, StatusCode::OK, "{v2}");
                assert_eq!(v2["id"], v["id"]);
            }
            queue.remove(0);
        }
    }
    assert!(lost_requests > 10 && lost_answers > 10 && duplicates > 10, "{lost_requests} {lost_answers} {duplicates}");
    let (st, list) = b.get("/sales/docs?kind=order", &sp).await;
    assert_eq!(st, StatusCode::OK);
    let docs = list["docs"].as_array().unwrap();
    assert_eq!(docs.len(), N, "exactly {N} orders, none lost or doubled");
    let ids: HashSet<&str> = docs.iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), N);
    assert!((0..N).all(|i| ids.contains(format!("phone-sunil-sim-{i:05}").as_str())));
    let numbers: HashSet<i64> = docs.iter().map(|d| d["number"].as_i64().unwrap()).collect();
    assert_eq!(numbers, (1..=N as i64).collect::<HashSet<_>>(), "numbers 1..{N}, no gaps or repeats");
    assert!(docs.iter().all(|d| d["offline"] == true && d["status"] == "confirmed"), "{list}");
    // Numbers follow the order the phone wrote them in (oldest first).
    let mut by_id: Vec<(String, i64)> = docs.iter().map(|d| (d["id"].as_str().unwrap().to_string(), d["number"].as_i64().unwrap())).collect();
    by_id.sort();
    assert!(by_id.windows(2).all(|w| w[0].1 < w[1].1), "sent oldest first");
    nothing_pushed(b, &b.ws, &b.tally).await;
}

#[tokio::test]
async fn archived_parties_and_products_no_longer_sold_are_refused_plainly() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let (st, v) = b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "archived": true })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let body = |id: &str, party: &str, product: &str| json!({ "id": id, "kind": "order", "offline": true, "submit": true,
        "parts": [{ "party_id": party, "lines": [{ "product_id": product, "qty": 1000, "rate_paise": 240_000 }] }] });
    let (st, v) = b.post("/sales/docs", &sp, body("phone-sunil-arch0001", &s.lakshmi, &s.fan)).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::CONFLICT, Some("party_archived")), "{v}");
    assert_eq!(v["message"], "Lakshmi Stores is archived in Vahikosha. Unarchive it or choose another party.");
    // A party outside their scope stays not found, archived or not.
    let (st, _) = b.post("/sales/docs", &sp, body("phone-sunil-arch0002", &s.ganesh, &s.fan)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // A hidden product.
    let (st, _) = b.patch(&format!("/products/{}", s.bulb), &b.owner, json!({ "hidden": true })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = b.post("/sales/docs", &b.owner, body("owner-arch-000003", &s.ganesh, &s.bulb)).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::CONFLICT, Some("product_unavailable")), "{v}");
    assert_eq!(v["message"], "LED Bulb is no longer sold in Demo Traders.");
    // The same on a draft edit.
    let d = ok_doc(b, &b.owner, "order", &s.ganesh, vec![ln(&s.fan, 1000)], false).await;
    let (st, v) = b
        .patch(&format!("/sales/docs/{}", id(&d)), &b.owner, json!({ "version": d["version"], "parts": [{ "party_id": s.ganesh, "lines": [ln(&s.bulb, 1000)] }] }))
        .await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::CONFLICT, Some("product_unavailable")), "{v}");
}

#[tokio::test]
async fn a_price_changed_on_purpose_on_the_phone_needs_no_approval() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let body = |id: &str, phone_list: i64, reason: Option<&str>| json!({ "id": id, "kind": "order", "offline": true, "submit": true,
        "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 235_000,
            "phone_list_rate_paise": phone_list, "price_reason": reason }] }] });
    // The phone showed today's 2,400 and the salesperson gave 2,350: their own decision.
    let (st, o) = b.post("/sales/docs", &sp, body("phone-sunil-delib001", 240_000, Some("Festival offer"))).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["status"], "confirmed", "{o}");
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["rate_paise"].as_i64(), l["phone_price"].as_bool(), l["price_reason"].as_str()), (Some(235_000), Some(false), Some("Festival offer")));
    assert_eq!(l["price_changed_by"]["name"], "Sunil Sales");
    let (_, o) = b.post("/sales/docs", &sp, body("phone-sunil-delib002", 240_000, None)).await;
    assert_eq!((o["status"].as_str(), o["parts"][0]["lines"][0]["price_reason"].as_str()), (Some("confirmed"), Some(vk_server::api::sales::PHONE_CHANGED)));
    // The phone's copy said 2,300 but the list is now 2,400: stale, so the order waits.
    let (st, o) = b.post("/sales/docs", &sp, body("phone-sunil-stale001", 230_000, Some("Festival offer"))).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["status"], "waiting_approval");
    assert_eq!(kinds(&o), vec!["phone_price"]);
    assert_eq!(o["approval_reasons"][0]["text"], "Lakshmi Stores (Demo Traders): the price list changed after the phone's copy was saved");
    assert_eq!(o["approval_reasons"][0]["figures"]["lines"][0]["list_rate_paise"], 240_000);
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["rate_paise"].as_i64(), l["phone_price"].as_bool(), l["price_reason"].as_str()), (Some(235_000), Some(true), Some(vk_server::api::sales::PHONE_REASON)));
    // Stores staff see the reason, not the figures.
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (_, seen) = b.get(&format!("/sales/docs/{}", id(&o)), &store).await;
    assert_eq!(seen["approval_reasons"][0]["figures"], Value::Null);
}

#[tokio::test]
async fn a_rate_typed_by_hand_is_final_and_the_scheme_discount_is_not_added() {
    let s = shop().await;
    let b = &s.b;
    let (st, v) = b.post("/sales/schemes", &b.owner, json!({ "party_id": s.lakshmi, "product_id": s.fan, "kind": "discount", "discount_bp": 500 })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // At the list rate the 5% applies.
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], false).await;
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["discount_bp"].as_i64(), l["amount_paise"].as_i64(), l["scheme_text"].as_str()), (Some(500), Some(228_000), Some("Scheme: 5% off")));
    // A typed 2,300 is the price: no 5% on top.
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![json!({ "product_id": s.fan, "qty": 1000, "rate_paise": 230_000 })], false).await;
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["discount_bp"].as_i64(), l["amount_paise"].as_i64(), l["scheme_id"].clone()), (Some(0), Some(230_000), Value::Null), "{l}");
    assert_eq!(l["scheme_text"], "Scheme: 5% off not applied: rate typed by hand");
    // A line discount sent with it is kept.
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![json!({ "product_id": s.fan, "qty": 1000, "rate_paise": 230_000, "discount_bp": 100 })], false).await;
    assert_eq!(o["parts"][0]["lines"][0]["amount_paise"], 227_700);
    // A free-goods scheme still gives its free quantity on a typed rate.
    let (st, _) = b.post("/sales/schemes", &b.owner, json!({ "party_id": s.ganesh, "product_id": s.fan, "kind": "free", "buy_qty": 10_000, "free_qty": 1_000 })).await;
    assert_eq!(st, StatusCode::OK);
    let o = ok_doc(b, &b.owner, "order", &s.ganesh, vec![json!({ "product_id": s.fan, "qty": 10_000, "rate_paise": 230_000 })], false).await;
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["free_qty"].as_i64(), l["scheme_text"].as_str()), (Some(1_000), Some("Scheme: 1 free on every 10")));
}

#[tokio::test]
async fn invoices_show_rejected_ones_and_suggest_right_after_approval() {
    let s = shop().await;
    let b = &s.b;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let d = today();
    let s51 = b.tally.with(|m| {
        m.add_voucher(&d, "Sales", "S-51", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "-2400.00", Some(("S-51", "New Ref"))), line("Sales", "2400.00", None)],
            vec![item("Ceiling Fan", "1 Nos", "2400.00/Nos", "2400.00")])
    });
    assert_eq!(b.sync().await["status"], "ok");
    // Ganesh's old bill makes the order wait; once approved the invoice is suggested at once.
    let o = ok_doc(b, &b.owner, "order", &s.ganesh, vec![ln(&s.fan, 1000)], true).await;
    assert_eq!(o["status"], "waiting_approval");
    let oid = id(&o);
    let (_, inv) = b.get(&format!("/sales/docs/{oid}/invoices"), &acct).await;
    assert!(inv["parts"][0]["suggestions"].as_array().unwrap().is_empty(), "nothing to link before approval: {inv}");
    let (st, _) = act_v(b, &acct, &oid, "approve").await;
    assert_eq!(st, StatusCode::OK);
    let (_, inv) = b.get(&format!("/sales/docs/{oid}/invoices"), &acct).await;
    assert_eq!(inv["parts"][0]["suggestions"][0]["number"], "S-51", "{inv}");
    let part = o["parts"][0]["id"].as_str().unwrap().to_string();
    // "Not this one": listed as rejected, with who and when.
    let (st, inv) = b.post(&format!("/sales/docs/{oid}/invoices"), &acct, json!({ "part_id": part, "voucher_guid": s51, "decision": "reject" })).await;
    assert_eq!(st, StatusCode::OK, "{inv}");
    let r = &inv["parts"][0]["rejected"][0];
    assert_eq!((r["voucher_guid"].as_str(), r["number"].as_str(), r["date"].as_str(), r["amount_paise"].as_i64()), (Some(s51.as_str()), Some("S-51"), Some(d.as_str()), Some(240_000)));
    assert_eq!(r["decided_by_name"], "Ravi Accountant");
    assert!(r["decided_at"].is_i64());
    let (_, seen) = b.get(&format!("/sales/docs/{oid}/invoices"), &store).await;
    assert_eq!(seen["parts"][0]["rejected"][0]["amount_paise"], Value::Null, "{seen}");
    // Linked after all.
    let (st, inv) = b.post(&format!("/sales/docs/{oid}/invoices"), &acct, json!({ "part_id": part, "voucher_guid": s51, "decision": "confirm" })).await;
    assert_eq!(st, StatusCode::OK, "{inv}");
    assert!(inv["parts"][0]["rejected"].as_array().unwrap().is_empty(), "{inv}");
    assert_eq!(inv["parts"][0]["links"][0]["number"], "S-51");
}

#[tokio::test]
async fn a_return_shows_the_invoice_its_goods_came_on() {
    let s = shop().await;
    let b = &s.b;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let d = days_ago(3);
    let sale = b.tally.with(|m| {
        m.add_voucher(&d, "Sales", "S-229", Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-600.00", Some(("S-229", "New Ref"))), line("Sales", "600.00", None)],
            vec![item("LED Bulb", "10 Nos", "60.00/Nos", "600.00")])
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (st, r) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "return", "return_reason": "Broken", "submit": true,
            "parts": [{ "party_id": s.lakshmi, "invoice_guid": sale, "lines": [ln(&s.bulb, 2000)] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["parts"][0]["invoice"], json!({ "guid": sale, "number": "S-229", "date": d, "amount_paise": 60_000, "missing": false }));
    let (_, seen) = b.get(&format!("/sales/docs/{}", id(&r)), &store).await;
    assert_eq!((seen["parts"][0]["invoice"]["number"].as_str(), seen["parts"][0]["invoice"]["amount_paise"].clone()), (Some("S-229"), Value::Null));
    // Gone from Tally: the number is no longer known.
    b.tally.with(|m| m.delete_voucher(&sale));
    full_sync(b).await;
    let (_, r) = b.get(&format!("/sales/docs/{}", id(&r)), &b.owner).await;
    assert_eq!(r["parts"][0]["invoice"], json!({ "guid": sale, "number": null, "date": null, "amount_paise": null, "missing": true }));
    // An order has no such invoice.
    let o = ok_doc(b, &b.owner, "order", &s.lakshmi, vec![ln(&s.fan, 1000)], false).await;
    assert_eq!(o["parts"][0]["invoice"], Value::Null);
}

#[tokio::test]
async fn the_day_written_on_the_phone_decides_lateness_and_prices() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    // The price list starts today; the phone priced the fan at today's 2,400.
    let body = |id: &str, date: String, written: String| json!({ "id": id, "kind": "order", "offline": true, "submit": true,
        "doc_date": date, "written_at": written,
        "parts": [{ "party_id": s.lakshmi, "lines": [{ "product_id": s.fan, "qty": 1000, "rate_paise": 240_000, "phone_list_rate_paise": 240_000 }] }] });
    let backdated = |o: &Value| -> Vec<Value> { o["approval_reasons"].as_array().unwrap().iter().filter(|r| r["kind"] == "backdated").cloned().collect() };

    // Dated 10 days back by hand, written and sent today: one "Dated…" reason, no phone price.
    let (st, o) = b.post("/sales/docs", &sp, body("phone-sunil-writ0001", days_ago(10), today())).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["status"], "waiting_approval", "{o}");
    let r = backdated(&o);
    assert_eq!(r.len(), 1, "{o}");
    assert_eq!(r[0]["text"], "Dated 10 days before the day it was written on the phone");
    assert!(!kinds(&o).contains(&"phone_price".to_string()), "{o}");
    let l = &o["parts"][0]["lines"][0];
    assert_eq!((l["phone_price"].as_bool(), l["price_changed"].as_bool(), l["list_rate_paise"].as_i64()), (Some(false), Some(false), Some(240_000)), "{l}");
    let created = o["history"].as_array().unwrap().iter().find(|h| h["action"] == "sales.doc_created").unwrap();
    assert_eq!((created["detail"]["written_at"].as_str(), created["detail"]["delay_days"].as_i64(), created["detail"]["backdated_days"].as_i64()),
        (Some(today().as_str()), Some(0), Some(10)), "{created}");

    // Written 9 days ago (dated that day) and only now sent: one "Written…" reason. The server had
    // no price that day and the phone sent its list rate: not a phone price.
    let (st, o) = b.post("/sales/docs", &sp, body("phone-sunil-writ0002", days_ago(9), days_ago(9))).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    let r = backdated(&o);
    assert_eq!(r.len(), 1, "{o}");
    assert_eq!(r[0]["text"], "Written on the phone 9 days before it reached the server");
    assert_eq!(o["status"], "waiting_approval");
    assert!(!kinds(&o).contains(&"phone_price".to_string()), "{o}");

    // Both at once: two reasons.
    let (_, o) = b.post("/sales/docs", &sp, body("phone-sunil-writ0003", days_ago(20), days_ago(9))).await;
    assert_eq!(backdated(&o).len(), 2, "{o}");

    // Written today, dated today: straight through.
    let (_, o) = b.post("/sales/docs", &sp, body("phone-sunil-writ0004", today(), today())).await;
    assert_eq!(o["status"], "confirmed", "{o}");

    // A phone saying it was written after tomorrow is refused.
    let ahead = vk_server::api::books::add_days(&today(), 2).unwrap();
    let (st, v) = b.post("/sales/docs", &sp, body("phone-sunil-writ0005", today(), ahead)).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_written_at")), "{v}");
    let (st, _) = b.post("/sales/docs", &sp, body("phone-sunil-writ0006", today(), "not-a-date".into())).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}
