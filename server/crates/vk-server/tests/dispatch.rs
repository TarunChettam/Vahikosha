//! Phase 5b: dispatch. Numbering and resends kept once, quantity limits with free quantity and
//! part shipments, cancel and return freeing the quantity, dispatch before the Tally invoice,
//! the status flow, who may see and do what (warehouse, salesperson, accountant, other
//! companies), two companies, transporters, pick lists, and the order page. Nothing is pushed to
//! Tally.

mod common;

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

/// Demo Traders with Ceiling Fan (12 Nos) and LED Bulb (300 Nos), on a "Dealer" list before GST:
/// Fan 2,400, Bulb 60 (the same shop as the sales tests).
async fn shop() -> Shop {
    let b = Books::new().await;
    b.tally.with(|m| {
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

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn fy() -> String {
    vk_server::api::sales::fy_of(&today()).unwrap()
}

/// A confirmed order for Lakshmi Stores (no credit limit, nothing overdue): (order, part id).
async fn confirmed(b: &Books, party: &str, lines: Vec<Value>) -> (Value, String) {
    let (st, o) = b.post("/sales/docs", &b.owner, json!({ "kind": "order", "submit": true, "parts": [{ "party_id": party, "lines": lines }] })).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    if o["status"] == "waiting_approval" {
        let (st, a) = b.post(&format!("/sales/docs/{}/approve", id(&o)), &b.owner, json!({ "version": o["version"] })).await;
        assert_eq!(st, StatusCode::OK, "{a}");
        let part = a["parts"][0]["id"].as_str().unwrap().to_string();
        return (a, part);
    }
    assert_eq!(o["status"], "confirmed", "{o}");
    let part = o["parts"][0]["id"].as_str().unwrap().to_string();
    (o, part)
}

fn line_id(order: &Value, n: usize) -> String {
    order["parts"][0]["lines"][n]["id"].as_str().unwrap().to_string()
}

fn dl(line: &str, qty: i64) -> Value {
    json!({ "sales_line_id": line, "qty": qty })
}

async fn plan(b: &Books, token: &str, part: &str, lines: Vec<Value>) -> (StatusCode, Value) {
    b.post("/dispatch", token, json!({ "part_id": part, "lines": lines })).await
}

async fn ok_plan(b: &Books, token: &str, part: &str, lines: Vec<Value>) -> Value {
    let (st, v) = plan(b, token, part, lines).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

/// An action with the current version.
async fn act(b: &Books, token: &str, ds: &str, action: &str, mut body: Value) -> (StatusCode, Value) {
    let (_, d) = b.get(&format!("/dispatch/{ds}"), &b.owner).await;
    body["version"] = d["version"].clone();
    b.post(&format!("/dispatch/{ds}/{action}"), token, body).await
}

async fn ok_act(b: &Books, token: &str, ds: &str, action: &str, body: Value) -> Value {
    let (st, v) = act(b, token, ds, action, body).await;
    assert_eq!(st, StatusCode::OK, "{action}: {v}");
    v
}

/// Nothing in dispatch reaches Tally: no push row at all, no import sent to Tally.
fn nothing_pushed(b: &Books, tallies: &[&FakeTally]) {
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM tally_push", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 0, "no tally_push rows");
    for t in tallies {
        assert!(t.with(|m| m.requests.iter().all(|r| !r.contains("Import Data"))));
    }
    // The audit chain is still whole after every dispatch write.
    assert!(b.h.state.0.store.read(vk_store::audit::verify).unwrap() > 0);
}

/// Sync a Tally sales invoice for Lakshmi with fans, and let the accountant confirm the link.
async fn invoice_and_link(b: &Books, acct: &str, order: &str, part: &str, number: &str) {
    let d = today();
    let guid = b.tally.with(|m| {
        m.add_voucher(&d, "Sales", number, Some("Lakshmi Stores"),
            vec![line("Lakshmi Stores", "-4800.00", Some((number, "New Ref"))), line("Sales", "4800.00", None)],
            vec![item("Ceiling Fan", "2 Nos", "2400.00/Nos", "4800.00")])
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (st, v) = b.post(&format!("/sales/docs/{order}/invoices"), acct, json!({ "part_id": part, "voucher_guid": guid, "decision": "confirm" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn numbers_follow_the_year_and_a_resend_is_kept_once() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000), ln(&s.bulb, 10_000)]).await;
    let (fan_line, bulb_line) = (line_id(&o, 0), line_id(&o, 1));
    let body = json!({ "id": "phone-dispatch-0001", "part_id": part, "lines": [dl(&fan_line, 1000)], "vehicle_no": "KA-09-1234", "notes": "Fragile" });
    let (st, first) = b.post("/dispatch", &b.owner, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    assert_eq!(first["label"], format!("DS/{}/0001", fy()));
    assert_eq!((first["status"].as_str(), first["planned_date"].as_str()), (Some("planned"), Some(today().as_str())));
    assert_eq!(first["order"]["label"], format!("SO/{}/0001", fy()));
    assert_eq!(first["company"]["name"], "Demo Traders");
    assert_eq!(first["party"]["name"], "Lakshmi Stores");
    assert_eq!(first["lines"].as_array().unwrap().len(), 1);
    assert_eq!(first["lines"][0]["this_qty"], 1000);
    assert_eq!(first["lines"][0]["product"]["name"], "Ceiling Fan");
    assert_eq!(first["lines"][0]["free_stock"]["tally_qty"], 12_000);
    assert_eq!(first["part_lines"].as_array().unwrap().len(), 2);
    assert_eq!(first["tally_invoice_made"], false);
    assert_eq!(first["tally_invoice"], json!({ "made": false, "numbers": [] }));
    assert_eq!(first["can"], json!({ "edit": true, "edit_lines": true, "pack": true, "dispatch": true, "deliver": false, "return": false, "cancel": true }));
    assert_eq!(first["history"][0]["action"], "dispatch.created");
    // Sent again by a device that did not hear the answer: the same dispatch, once.
    let (st, again) = b.post("/dispatch", &b.owner, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    assert_eq!((again["id"].clone(), again["label"].clone()), (first["id"].clone(), first["label"].clone()));
    let (_, list) = b.get("/dispatch", &b.owner).await;
    assert_eq!(list["dispatches"].as_array().unwrap().len(), 1, "{list}");
    // Someone else cannot take over that ID.
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (st, v) = b.post("/dispatch", &store, body).await;
    assert_eq!((st, v["message"].as_str()), (StatusCode::CONFLICT, Some("this ID is already used")));
    let second = ok_plan(b, &store, &part, vec![dl(&bulb_line, 10_000)]).await;
    assert_eq!(second["label"], format!("DS/{}/0002", fy()));
    // The list row.
    let (_, list) = b.get("/dispatch", &b.owner).await;
    let row = list["dispatches"].as_array().unwrap().iter().find(|r| r["id"] == first["id"]).unwrap().clone();
    assert_eq!((row["lines_count"].as_i64(), row["vehicle_no"].as_str()), (Some(1), Some("KA-09-1234")));
    let (_, found) = b.get(&format!("/dispatch?q=DS/{}/0002", fy()), &b.owner).await;
    assert_eq!(found["dispatches"].as_array().unwrap().len(), 1, "{found}");
    let (_, found) = b.get("/dispatch?q=KA-09", &b.owner).await;
    assert_eq!(found["dispatches"][0]["id"], first["id"]);
    let (_, found) = b.get("/dispatch?status=packed", &b.owner).await;
    assert!(found["dispatches"].as_array().unwrap().is_empty());
    let (st, _) = b.get("/dispatch?status=lost", &b.owner).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // A draft order cannot be dispatched; nor can a line of another part.
    let (st, draft) = b.post("/sales/docs", &b.owner, json!({ "kind": "order", "parts": [{ "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] }] })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = plan(b, &b.owner, draft["parts"][0]["id"].as_str().unwrap(), vec![dl(&line_id(&draft, 0), 1000)]).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, v) = plan(b, &b.owner, &part, vec![dl(&line_id(&draft, 0), 1000)]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, _) = plan(b, &b.owner, "no-such-part", vec![dl(&fan_line, 1000)]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = plan(b, &b.owner, &part, vec![]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = plan(b, &b.owner, &part, vec![dl(&fan_line, 500), dl(&fan_line, 500)]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a line once per dispatch");
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn quantity_is_limited_to_what_is_left_including_free_quantity() {
    let s = shop().await;
    let b = &s.b;
    // 1 free on every 10 for Lakshmi: 10 fans ordered, 11 to dispatch.
    let (st, v) = b.post("/sales/schemes", &b.owner, json!({ "party_id": s.lakshmi, "product_id": s.fan, "kind": "free", "buy_qty": 10_000, "free_qty": 1_000 })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 10_000)]).await;
    assert_eq!(o["parts"][0]["lines"][0]["free_qty"], 1_000, "{o}");
    let fan = line_id(&o, 0);
    let (st, v) = plan(b, &b.owner, &part, vec![dl(&fan, 11_001)]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(v["message"], "only 11 Nos of Ceiling Fan is left to dispatch");
    let a = ok_plan(b, &b.owner, &part, vec![dl(&fan, 6_000)]).await;
    let (st, v) = plan(b, &b.owner, &part, vec![dl(&fan, 5_500)]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(v["message"], "only 5 Nos of Ceiling Fan is left to dispatch");
    let bb = ok_plan(b, &b.owner, &part, vec![dl(&fan, 5_000)]).await;
    assert_eq!(bb["lines"][0]["elsewhere_qty"], 6_000);
    assert_eq!(bb["lines"][0]["available_qty"], 5_000);
    let (st, _) = plan(b, &b.owner, &part, vec![dl(&fan, 1)]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "nothing left");
    // Ready to dispatch no longer lists the order.
    let (_, r) = b.get("/dispatch/ready", &b.owner).await;
    assert!(r["parts"].as_array().unwrap().is_empty(), "{r}");
    // A planned dispatch's lines can be replaced (within what is left), with the old ones in the audit.
    let (st, v) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "lines": [dl(&fan, 6_001)] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, a2) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "lines": [dl(&fan, 4_000)], "lr_no": "LR-77" })).await;
    assert_eq!(st, StatusCode::OK, "{a2}");
    assert_eq!((a2["lines"][0]["this_qty"].as_i64(), a2["lr_no"].as_str()), (Some(4_000), Some("LR-77")));
    let changed = a2["history"].as_array().unwrap().iter().find(|h| h["action"] == "dispatch.changed").unwrap();
    assert_eq!(changed["detail"]["lines_replaced"], true);
    assert!(changed["detail"].get("old_lines").is_none(), "old lines stay in the audit log only: {changed}");
    let old: String = b.h.state.0.store.read(|c| {
        c.query_row("SELECT detail FROM audit_log WHERE entity_type = 'dispatch' AND action = 'dispatch.changed'", [], |r| r.get(0))
    }).unwrap();
    assert!(old.contains("\"qty\":6000"), "{old}");
    // A stale version is refused, and so is a missing one.
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "notes": "x" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "notes": "x" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // 2 fans are free again and show on Ready to dispatch.
    let (_, r) = b.get("/dispatch/ready", &b.owner).await;
    let p = &r["parts"][0];
    assert_eq!((p["part_id"].as_str(), p["lines"][0]["remaining_qty"].as_i64()), (Some(part.as_str()), Some(2_000)), "{r}");
    assert_eq!((p["lines"][0]["ordered_qty"].as_i64(), p["lines"][0]["planned_qty"].as_i64()), (Some(11_000), Some(9_000)));
    // Lines change only while planned.
    ok_act(b, &b.owner, &id(&a), "pack", json!({})).await;
    let (_, cur) = b.get(&format!("/dispatch/{}", id(&a)), &b.owner).await;
    assert_eq!(cur["can"]["edit_lines"], false);
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": cur["version"], "lines": [dl(&fan, 1_000)] })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, cur) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": cur["version"], "packages": 3, "freight_paise": 50_000, "freight_paid_by": "party" })).await;
    assert_eq!(st, StatusCode::OK, "{cur}");
    assert_eq!((cur["packages"].as_i64(), cur["freight_paise"].as_i64(), cur["freight_paid_by"].as_str()), (Some(3), Some(50_000), Some("party")));
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": cur["version"], "freight_paid_by": "someone" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, cur) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": cur["version"], "freight_paise": null })).await;
    assert_eq!((st, cur["freight_paise"].clone()), (StatusCode::OK, Value::Null), "null clears");
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn cancel_and_return_free_the_quantity_and_the_flow_is_enforced() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 4000)]).await;
    let fan = line_id(&o, 0);
    let a = ok_plan(b, &b.owner, &part, vec![dl(&fan, 4000)]).await;
    let aid = id(&a);
    // Invalid transitions are refused.
    for (action, body) in [("deliver", json!({ "delivered_on": today() })), ("return", json!({ "reason": "x" }))] {
        let (st, v) = act(b, &b.owner, &aid, action, body).await;
        assert_eq!(st, StatusCode::CONFLICT, "{action} from planned: {v}");
    }
    let (st, _) = act(b, &b.owner, &aid, "fly", json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.post(&format!("/dispatch/{aid}/pack"), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the version is needed");
    // Cancel needs a reason, then frees the quantity.
    let (st, _) = act(b, &b.owner, &aid, "cancel", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let c = ok_act(b, &b.owner, &aid, "cancel", json!({ "reason": "Party asked to wait" })).await;
    assert_eq!((c["status"].as_str(), c["cancel_reason"].as_str()), (Some("cancelled"), Some("Party asked to wait")));
    assert!(c["cancelled_by"]["name"].is_string(), "{c}");
    assert_eq!(c["can"], json!({ "edit": false, "edit_lines": false, "pack": false, "dispatch": false, "deliver": false, "return": false, "cancel": false }));
    for action in ["pack", "cancel", "deliver"] {
        let (st, _) = act(b, &b.owner, &aid, action, json!({ "reason": "x", "delivered_on": today() })).await;
        assert_eq!(st, StatusCode::CONFLICT, "{action} after cancel");
    }
    let (st, _) = b.patch(&format!("/dispatch/{aid}"), &b.owner, json!({ "version": c["version"], "notes": "x" })).await;
    assert_eq!(st, StatusCode::CONFLICT, "a cancelled dispatch is not changed");

    // planned -> packed -> dispatched -> returned undelivered frees it again.
    let d = ok_plan(b, &b.owner, &part, vec![dl(&fan, 4000)]).await;
    let did = id(&d);
    let p = ok_act(b, &b.owner, &did, "pack", json!({})).await;
    assert_eq!(p["status"], "packed");
    let (st, _) = act(b, &b.owner, &did, "dispatch", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "the dispatch date is needed");
    let ahead = vk_server::api::books::add_days(&today(), 3).unwrap();
    let (st, _) = act(b, &b.owner, &did, "dispatch", json!({ "dispatch_date": ahead })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "not in the future");
    let (_, tr) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "VRL Logistics", "phone": "9800000000" })).await;
    let x = ok_act(b, &b.owner, &did, "dispatch", json!({ "dispatch_date": days_ago(1), "transporter_id": tr["id"], "vehicle_no": "KA-01-9", "lr_no": "VRL-55",
        "lr_date": days_ago(1), "freight_paise": 120_000, "freight_paid_by": "us", "packages": 2, "note": "Two cartons" })).await;
    assert_eq!((x["status"].as_str(), x["dispatch_date"].as_str()), (Some("dispatched"), Some(days_ago(1).as_str())));
    assert_eq!((x["transporter"]["name"].as_str(), x["lr_no"].as_str(), x["packages"].as_i64()), (Some("VRL Logistics"), Some("VRL-55"), Some(2)));
    assert_eq!(x["notes"], "Two cartons");
    assert_eq!(x["can"]["deliver"], true);
    let (st, _) = act(b, &b.owner, &did, "cancel", json!({ "reason": "x" })).await;
    assert_eq!(st, StatusCode::CONFLICT, "a dispatched dispatch is returned, not cancelled");
    let (_, r) = b.get("/dispatch/ready", &b.owner).await;
    assert!(r["parts"].as_array().unwrap().is_empty());
    let (_, od) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    assert_eq!(od["dispatch_progress"], "dispatched");
    let ret = ok_act(b, &b.owner, &did, "return", json!({ "reason": "Shop closed" })).await;
    assert_eq!(ret["status"], "returned_undelivered");
    let (st, _) = act(b, &b.owner, &did, "deliver", json!({ "delivered_on": today() })).await;
    assert_eq!(st, StatusCode::CONFLICT, "returned is final");
    let (_, r) = b.get("/dispatch/ready", &b.owner).await;
    assert_eq!(r["parts"][0]["lines"][0]["remaining_qty"], 4000, "{r}");
    let (_, od) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    assert_eq!(od["dispatch_progress"], "not_dispatched");

    // Delivered: a date (not before the dispatch date), an optional name and note. Final.
    let e = ok_plan(b, &b.owner, &part, vec![dl(&fan, 1500)]).await;
    let eid = id(&e);
    ok_act(b, &b.owner, &eid, "pack", json!({})).await;
    ok_act(b, &b.owner, &eid, "dispatch", json!({ "dispatch_date": today() })).await;
    let (st, _) = act(b, &b.owner, &eid, "deliver", json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = act(b, &b.owner, &eid, "deliver", json!({ "delivered_on": days_ago(2) })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "before the dispatch date");
    let dv = ok_act(b, &b.owner, &eid, "deliver", json!({ "delivered_on": today(), "received_by": "Ramesh", "note": "At the back door" })).await;
    assert_eq!((dv["status"].as_str(), dv["received_by"].as_str(), dv["delivery_note"].as_str()), (Some("delivered"), Some("Ramesh"), Some("At the back door")));
    for action in ["return", "cancel", "deliver"] {
        let (st, _) = act(b, &b.owner, &eid, action, json!({ "reason": "x", "delivered_on": today() })).await;
        assert_eq!(st, StatusCode::CONFLICT, "{action} after delivery");
    }
    let actions: Vec<&str> = dv["history"].as_array().unwrap().iter().map(|h| h["action"].as_str().unwrap()).collect();
    assert_eq!(actions, vec!["dispatch.created", "dispatch.packed", "dispatch.dispatched", "dispatch.delivered"]);
    assert_eq!(dv["history"][3]["detail"]["received_by"], "Ramesh");
    let ret_hist = ret["history"].as_array().unwrap().iter().find(|h| h["action"] == "dispatch.returned").unwrap();
    assert_eq!(ret_hist["detail"]["reason"], "Shop closed");

    // The order page: per line planned / dispatched / delivered, and the dispatches.
    let (_, od) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    assert_eq!(od["dispatch_progress"], "partly_dispatched");
    let dp = &od["parts"][0]["dispatch"];
    assert_eq!(dp["lines"][0], json!({ "line_id": fan, "planned_qty": 0, "dispatched_qty": 1500, "delivered_qty": 1500, "remaining_qty": 2500 }));
    let labels: Vec<&str> = dp["dispatches"].as_array().unwrap().iter().map(|d| d["status"].as_str().unwrap()).collect();
    assert_eq!(labels, vec!["cancelled", "returned_undelivered", "delivered"]);
    assert_eq!(dp["dispatches"][1]["freight_paise"], 120_000, "the owner sees freight");
    assert_eq!(dp["dispatches"][1]["transporter"]["name"], "VRL Logistics");
    assert_eq!(dp["can_plan"], true);
    // Closing the order is not blocked by dispatches still on the way.
    let f = ok_plan(b, &b.owner, &part, vec![dl(&fan, 1000)]).await;
    let (st, closed) = b.post(&format!("/sales/docs/{}/close", id(&o)), &b.owner, json!({ "version": od["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{closed}");
    assert_eq!(closed["parts"][0]["dispatch"]["can_plan"], false, "no new dispatch on a closed order");
    let (st, _) = plan(b, &b.owner, &part, vec![dl(&fan, 500)]).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // The dispatch already planned can still go out.
    ok_act(b, &b.owner, &id(&f), "pack", json!({})).await;
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn dispatch_before_the_tally_invoice_says_so_until_a_link_is_confirmed() {
    let s = shop().await;
    let b = &s.b;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000)]).await;
    let a = ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 1000)]).await;
    assert_eq!(a["tally_invoice_made"], false);
    let (_, r) = b.get("/dispatch/ready?invoiced=no", &b.owner).await;
    assert_eq!(r["parts"].as_array().unwrap().len(), 1);
    assert_eq!(r["parts"][0]["tally_invoice_made"], false);
    let (_, r) = b.get("/dispatch/ready?invoiced=yes", &b.owner).await;
    assert!(r["parts"].as_array().unwrap().is_empty());
    let (st, _) = b.get("/dispatch/ready?invoiced=maybe", &b.owner).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Dispatched with no invoice yet: allowed.
    ok_act(b, &b.owner, &id(&a), "pack", json!({})).await;
    ok_act(b, &b.owner, &id(&a), "dispatch", json!({ "dispatch_date": today() })).await;

    invoice_and_link(b, &acct, &id(&o), &part, "S-41").await;
    let (_, d) = b.get(&format!("/dispatch/{}", id(&a)), &b.owner).await;
    assert_eq!(d["tally_invoice_made"], true);
    assert_eq!(d["tally_invoice"], json!({ "made": true, "numbers": ["S-41"] }));
    let (_, l) = b.get("/dispatch", &b.owner).await;
    assert_eq!(l["dispatches"][0]["tally_invoice_numbers"], json!(["S-41"]));
    let (_, r) = b.get("/dispatch/ready?invoiced=yes", &b.owner).await;
    assert_eq!(r["parts"][0]["tally_invoice_numbers"], json!(["S-41"]), "{r}");
    let (_, o2) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    assert_eq!(o2["parts"][0]["tally_invoice_made"], true);
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn who_may_see_and_do_what() {
    let s = shop().await;
    let b = &s.b;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000)]).await;
    let fan = line_id(&o, 0);

    // Warehouse staff plan, pack and dispatch; they see freight on the dispatch itself.
    let a = ok_plan(b, &store, &part, vec![dl(&fan, 1000)]).await;
    let aid = id(&a);
    ok_act(b, &store, &aid, "pack", json!({})).await;
    let x = ok_act(b, &store, &aid, "dispatch", json!({ "dispatch_date": today(), "freight_paise": 30_000 })).await;
    assert_eq!(x["freight_paise"], 30_000);
    let (st, _) = b.get("/dispatch/ready", &store).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b.post("/dispatch/transporters", &store, json!({ "name": "Own vehicle" })).await;
    assert_eq!(st, StatusCode::OK);

    // A salesperson has no Dispatch screens, but sees dispatch status on their own order.
    for path in ["/dispatch", "/dispatch/ready", "/dispatch/transporters", "/dispatch/picklist?date=2026-12-01"] {
        let (st, v) = b.get(path, &sp).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{path}: {v}");
    }
    let (st, _) = b.get(&format!("/dispatch/{aid}"), &sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = plan(b, &sp, &part, vec![dl(&fan, 1000)]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, seen) = b.get(&format!("/sales/docs/{}", id(&o)), &sp).await;
    assert_eq!(st, StatusCode::OK, "{seen}");
    let dp = &seen["parts"][0]["dispatch"];
    assert_eq!(dp["dispatches"][0]["status"], "dispatched");
    assert_eq!(dp["lines"][0]["dispatched_qty"], 1000);
    assert_eq!(dp["can_plan"], false, "no dispatch.create");
    assert_eq!(seen["dispatch_progress"], "partly_dispatched");
    // Freight on the order page needs prices.view: take it away from the Salesperson role.
    let (_, roles) = b.get("/roles", &b.owner).await;
    let role = roles["roles"].as_array().unwrap().iter().find(|r| r["code"] == "salesperson").unwrap().clone();
    let perms: Vec<Value> = role["permissions"].as_array().unwrap().iter().filter(|p| !(p["module"] == "prices" && p["action"] == "view")).cloned().collect();
    let (st, v) = b.put(&format!("/roles/{}/permissions", role["id"].as_str().unwrap()), &b.owner, json!({ "version": role["version"], "permissions": perms })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, seen) = b.get(&format!("/sales/docs/{}", id(&o)), &sp).await;
    assert_eq!(seen["parts"][0]["dispatch"]["dispatches"][0]["freight_paise"], Value::Null, "no freight without prices.view");
    // Warehouse staff have no prices.view either: no freight on the order page.
    let (_, seen) = b.get(&format!("/sales/docs/{}", id(&o)), &store).await;
    assert_eq!(seen["parts"][0]["dispatch"]["dispatches"][0]["freight_paise"], Value::Null);
    assert_eq!(seen["parts"][0]["dispatch"]["can_plan"], true);

    // The accountant may look and not touch.
    let (st, l) = b.get("/dispatch", &acct).await;
    assert_eq!((st, l["can_create"].clone()), (StatusCode::OK, json!(false)));
    let (st, d) = b.get(&format!("/dispatch/{aid}"), &acct).await;
    assert_eq!(st, StatusCode::OK);
    assert!(d["can"].as_object().unwrap().values().all(|v| v == false), "{d}");
    let (st, _) = plan(b, &acct, &part, vec![dl(&fan, 1000)]).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = act(b, &acct, &aid, "deliver", json!({ "delivered_on": today() })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.patch(&format!("/dispatch/{aid}"), &acct, json!({ "version": d["version"], "notes": "x" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.post("/dispatch/transporters", &acct, json!({ "name": "Someone" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, t) = b.get("/dispatch/transporters", &acct).await;
    assert_eq!((st, t["can_edit"].clone()), (StatusCode::OK, json!(false)));
    let (st, r) = b.get("/dispatch/ready", &acct).await;
    assert_eq!((st, r["can_create"].clone()), (StatusCode::OK, json!(false)));
    assert_eq!(r["parts"][0]["can_create"], false);

    // Branch scope: once Gopal is limited to the Hassan branch, Lakshmi (no branch, not his
    // party) and her dispatch are out of his scope.
    let (st, br) = b.post("/branches", &b.owner, json!({ "code": "HSN", "name": "Hassan" })).await;
    assert_eq!(st, StatusCode::OK, "{br}");
    let (_, members) = b.get("/members", &b.owner).await;
    let g = members["members"].as_array().unwrap().iter().find(|m| m["display_name"] == "Gopal Stores").unwrap().clone();
    let (st, v) = b.patch(&format!("/members/{}", g["member_id"].as_str().unwrap()), &b.owner, json!({ "branch_ids": [br["id"]], "version": g["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = b.get(&format!("/dispatch/{aid}"), &store).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, l) = b.get("/dispatch", &store).await;
    assert!(l["dispatches"].as_array().unwrap().is_empty(), "{l}");
    let (_, r) = b.get("/dispatch/ready", &store).await;
    assert!(r["parts"].as_array().unwrap().is_empty(), "{r}");
    let (st, _) = plan(b, &store, &part, vec![dl(&fan, 500)]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    nothing_pushed(b, &[&b.tally]);
}

/// Demo Traders and Vamana Enterprises (its own Tally): Shree Metals buys Bolt M8 from Vamana.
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
async fn two_companies_dispatch_on_their_own_and_share_one_series() {
    let s = shop().await;
    let b = &s.b;
    let (vam, bolt, shree, t2, _pc2) = two_companies(&s).await;
    let (st, o) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "order", "submit": true, "parts": [
            { "workspace_id": b.ws, "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] },
            { "workspace_id": vam, "party_id": shree, "lines": [ln(&bolt, 6000)] },
        ] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["status"], "confirmed", "{o}");
    let demo_part = o["parts"][0]["id"].as_str().unwrap().to_string();
    let vam_part = o["parts"][1]["id"].as_str().unwrap().to_string();
    let bolt_line = o["parts"][1]["lines"][0]["id"].as_str().unwrap().to_string();
    let fan_line = o["parts"][0]["lines"][0]["id"].as_str().unwrap().to_string();
    // A line of the other part is refused.
    let (st, _) = plan(b, &b.owner, &demo_part, vec![dl(&bolt_line, 1000)]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // The owner plans both, from Demo Traders: one series across the organisation, each
    // dispatch in its own company.
    let d1 = ok_plan(b, &b.owner, &demo_part, vec![dl(&fan_line, 1000)]).await;
    let d2 = ok_plan(b, &b.owner, &vam_part, vec![dl(&bolt_line, 6000)]).await;
    assert_eq!((d1["label"].clone(), d2["label"].clone()), (json!(format!("DS/{}/0001", fy())), json!(format!("DS/{}/0002", fy()))));
    assert_eq!((d1["company"]["name"].as_str(), d2["company"]["name"].as_str()), (Some("Demo Traders"), Some("Vamana Enterprises")));
    assert_eq!(d2["lines"][0]["free_stock"]["tally_qty"], 4000);
    // The write was audited in Vamana, the dispatch's company.
    let ws: String = b.h.state.0.store.read(|c| {
        c.query_row("SELECT workspace_id FROM audit_log WHERE entity_type = 'dispatch' AND entity_id = ?1", [d2["id"].as_str().unwrap()], |r| r.get(0))
    }).unwrap();
    assert_eq!(ws, vam);
    // Transporters belong to one company.
    let (st, tv) = b.post("/dispatch/transporters", &b.owner, json!({ "workspace_id": vam, "name": "Vamana Roadways" })).await;
    assert_eq!(st, StatusCode::OK, "{tv}");
    assert_eq!(tv["workspace_id"], vam.as_str());
    let (st, v) = b.patch(&format!("/dispatch/{}", id(&d1)), &b.owner, json!({ "version": d1["version"], "transporter_id": tv["id"] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "another company's transporter: {v}");
    let (st, v) = b.patch(&format!("/dispatch/{}", id(&d2)), &b.owner, json!({ "version": d2["version"], "transporter_id": tv["id"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // A filter per company; the same list from either company.
    let (_, l) = b.get(&format!("/dispatch?workspace_id={vam}"), &b.owner).await;
    assert_eq!(l["dispatches"].as_array().unwrap().len(), 1);
    let (_, l) = b.h.get(&format!("/w/{vam}/dispatch"), &b.owner).await;
    assert_eq!(l["dispatches"].as_array().unwrap().len(), 2);
    // Warehouse staff of Demo Traders only: Vamana's part and dispatch are not theirs.
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (st, _) = plan(b, &store, &vam_part, vec![dl(&bolt_line, 1000)]).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.get(&format!("/dispatch/{}", id(&d2)), &store).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = act(b, &store, &id(&d2), "pack", json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, l) = b.get("/dispatch", &store).await;
    assert_eq!(l["dispatches"].as_array().unwrap().len(), 1);
    let (st, _) = b.get(&format!("/dispatch/transporters?workspace_id={vam}"), &store).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.post(&format!("/dispatch/transporters/{}/archive", id(&tv)), &store, json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, pick) = b.get(&format!("/dispatch/picklist?date={}", today()), &store).await;
    assert_eq!(pick["dispatches"].as_array().unwrap().len(), 1, "{pick}");
    let (st, _) = b.get(&format!("/dispatch/picklist?ids={}", id(&d2)), &store).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // The order page from Demo Traders shows each part's dispatches.
    let (_, od) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    assert_eq!(od["parts"][1]["dispatch"]["dispatches"][0]["label"], d2["label"]);
    nothing_pushed(b, &[&b.tally, &t2]);
}

#[tokio::test]
async fn transporters_are_unique_while_live_and_archived_ones_are_not_chosen() {
    let s = shop().await;
    let b = &s.b;
    let (st, t) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "VRL Logistics", "phone": "9800000000", "gstin": "29abcde1234f1z5",
        "vehicles_note": "KA-01-1111, KA-01-2222" })).await;
    assert_eq!(st, StatusCode::OK, "{t}");
    assert_eq!((t["gstin"].as_str(), t["archived"].as_bool()), (Some("29ABCDE1234F1Z5"), Some(false)));
    let (st, v) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "vrl logistics" })).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, _) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "  " })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "Bad GST", "gstin": "123" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000)]).await;
    let (st, a) = b.post("/dispatch", &b.owner, json!({ "part_id": part, "lines": [dl(&line_id(&o, 0), 1000)], "transporter_id": t["id"] })).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    assert_eq!(a["transporter"]["name"], "VRL Logistics");

    let (st, arch) = b.post(&format!("/dispatch/transporters/{}/archive", id(&t)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK, "{arch}");
    assert_eq!(arch["archived"], true);
    let (st, _) = b.post(&format!("/dispatch/transporters/{}/archive", id(&t)), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Not listed unless asked; not chosen for a new dispatch; the old dispatch keeps it.
    let (_, l) = b.get("/dispatch/transporters", &b.owner).await;
    assert!(l["transporters"].as_array().unwrap().is_empty(), "{l}");
    let (_, l) = b.get("/dispatch/transporters?archived=1", &b.owner).await;
    assert_eq!(l["transporters"].as_array().unwrap().len(), 1);
    let (st, _) = b.post("/dispatch", &b.owner, json!({ "part_id": part, "lines": [dl(&line_id(&o, 0), 500)], "transporter_id": t["id"] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, a2) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "notes": "Keeps its transporter" })).await;
    assert_eq!(st, StatusCode::OK, "{a2}");
    assert_eq!(a2["transporter"]["name"], "VRL Logistics");
    // The name is free again once archived.
    let (st, t2) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "VRL Logistics" })).await;
    assert_eq!(st, StatusCode::OK, "{t2}");
    let actions: Vec<String> = b.h.state.0.store.read(|c| {
        let mut st = c.prepare("SELECT action FROM audit_log WHERE entity_type = 'transporter' ORDER BY seq")?;
        st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()
    }).unwrap();
    assert_eq!(actions, vec!["transporter.created", "transporter.archived", "transporter.created"]);
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn pick_lists_for_a_day_or_chosen_dispatches() {
    let s = shop().await;
    let b = &s.b;
    let (o1, p1) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000), ln(&s.bulb, 10_000)]).await;
    let (o2, p2) = confirmed(b, &s.ganesh, vec![ln(&s.fan, 2000)]).await;
    let a = ok_plan(b, &b.owner, &p1, vec![dl(&line_id(&o1, 0), 3000), dl(&line_id(&o1, 1), 10_000)]).await;
    let bb = ok_plan(b, &b.owner, &p2, vec![dl(&line_id(&o2, 0), 2000)]).await;
    let tomorrow = vk_server::api::books::add_days(&today(), 1).unwrap();
    let (st, c) = b.post("/dispatch", &b.owner, json!({ "part_id": p1, "planned_date": tomorrow, "lines": [] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{c}");

    let (st, pick) = b.get(&format!("/dispatch/picklist?date={}", today()), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{pick}");
    assert_eq!(pick["dispatches"].as_array().unwrap().len(), 2);
    assert_eq!(pick["dispatches"][0]["lines"].as_array().unwrap().len(), 2);
    let fan_total = pick["totals"].as_array().unwrap().iter().find(|t| t["product"]["name"] == "Ceiling Fan").unwrap();
    assert_eq!((fan_total["qty"].as_i64(), fan_total["product"]["tally_item"].as_str()), (Some(5000), Some("Ceiling Fan")));
    assert_eq!(fan_total["free_stock"]["tally_qty"], 12_000);
    // Dispatched ones leave the day's pick list, and cannot be chosen for one either: only
    // planned or packed goods go on a sheet the warehouse picks from.
    ok_act(b, &b.owner, &id(&bb), "pack", json!({})).await;
    let (_, pick) = b.get(&format!("/dispatch/picklist?ids={},{}", id(&a), id(&bb)), &b.owner).await;
    assert_eq!(pick["dispatches"].as_array().unwrap().len(), 2, "planned and packed: {pick}");
    ok_act(b, &b.owner, &id(&bb), "dispatch", json!({ "dispatch_date": today() })).await;
    let (_, pick) = b.get(&format!("/dispatch/picklist?date={}", today()), &b.owner).await;
    assert_eq!(pick["dispatches"].as_array().unwrap().len(), 1);
    let refused = |what: &Value, status: &str| json!(format!("{} is {status}; pick lists are for planned or packed dispatches", what["label"].as_str().unwrap()));
    let (st, v) = b.get(&format!("/dispatch/picklist?ids={},{}", id(&a), id(&bb)), &b.owner).await;
    assert_eq!((st, v["message"].clone()), (StatusCode::CONFLICT, refused(&bb, "dispatched")), "{v}");
    ok_act(b, &b.owner, &id(&bb), "deliver", json!({ "delivered_on": today() })).await;
    let (st, v) = b.get(&format!("/dispatch/picklist?ids={}", id(&bb)), &b.owner).await;
    assert_eq!((st, v["message"].clone()), (StatusCode::CONFLICT, refused(&bb, "delivered")));
    let (o3, p3) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 1000)]).await;
    let c3 = ok_plan(b, &b.owner, &p3, vec![dl(&line_id(&o3, 0), 1000)]).await;
    ok_act(b, &b.owner, &id(&c3), "cancel", json!({ "reason": "Not needed" })).await;
    let (st, v) = b.get(&format!("/dispatch/picklist?ids={},{}", id(&a), id(&c3)), &b.owner).await;
    assert_eq!((st, v["message"].clone()), (StatusCode::CONFLICT, refused(&c3, "cancelled")));
    let (st, pick) = b.get(&format!("/dispatch/picklist?ids={}", id(&a)), &b.owner).await;
    assert_eq!((st, pick["dispatches"].as_array().unwrap().len()), (StatusCode::OK, 1));
    let (st, _) = b.get("/dispatch/picklist", &b.owner).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = b.get("/dispatch/picklist?ids=nope", &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.get("/dispatch/picklist?date=09-12-2026", &b.owner).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn packing_is_optional_a_planned_dispatch_may_go_out() {
    let s = shop().await;
    let b = &s.b;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000)]).await;
    let a = ok_plan(b, &store, &part, vec![dl(&line_id(&o, 0), 2000)]).await;
    assert_eq!((a["can"]["pack"].as_bool(), a["can"]["dispatch"].as_bool()), (Some(true), Some(true)));
    let x = ok_act(b, &store, &id(&a), "dispatch", json!({ "dispatch_date": today(), "note": "Own vehicle" })).await;
    assert_eq!((x["status"].as_str(), x["notes"].as_str()), (Some("dispatched"), Some("Own vehicle")));
    let actions: Vec<&str> = x["history"].as_array().unwrap().iter().map(|h| h["action"].as_str().unwrap()).collect();
    assert_eq!(actions, vec!["dispatch.created", "dispatch.dispatched"]);
    // Once out, it cannot be packed or dispatched again.
    for action in ["pack", "dispatch"] {
        let (st, _) = act(b, &store, &id(&a), action, json!({ "dispatch_date": today() })).await;
        assert_eq!(st, StatusCode::CONFLICT, "{action}");
    }
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn an_order_with_live_or_delivered_dispatches_cannot_be_cancelled() {
    let s = shop().await;
    let b = &s.b;
    let cancel = |doc: String| async move {
        b.post(&format!("/sales/docs/{doc}/cancel"), &b.owner, json!({ "reason": "Party changed mind" })).await
    };
    // Planned, packed or dispatched: cancel or finish the dispatches first.
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000)]).await;
    let oid = id(&o);
    let a = ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 1000)]).await;
    for step in ["planned", "packed", "dispatched"] {
        match step {
            "packed" => drop(ok_act(b, &b.owner, &id(&a), "pack", json!({})).await),
            "dispatched" => drop(ok_act(b, &b.owner, &id(&a), "dispatch", json!({ "dispatch_date": today() })).await),
            _ => {}
        }
        let (st, v) = cancel(oid.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "{step}: {v}");
        assert_eq!((v["error"].as_str(), v["message"].as_str()), (Some("dispatches_active"), Some("Cancel or finish its dispatches first")), "{step}");
        let (_, d) = b.get(&format!("/sales/docs/{oid}"), &b.owner).await;
        assert_eq!(d["can"]["cancel"], false, "{step}");
    }
    // Returned undelivered (or cancelled) dispatches no longer block it.
    ok_act(b, &b.owner, &id(&a), "return", json!({ "reason": "Shop closed" })).await;
    let c = ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 500)]).await;
    ok_act(b, &b.owner, &id(&c), "cancel", json!({ "reason": "Not needed" })).await;
    let (_, d) = b.get(&format!("/sales/docs/{oid}"), &b.owner).await;
    assert_eq!(d["can"]["cancel"], true);
    let (st, v) = cancel(oid.clone()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "cancelled");

    // Delivered goods: close the order instead.
    let (o2, part2) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000)]).await;
    let d2 = ok_plan(b, &b.owner, &part2, vec![dl(&line_id(&o2, 0), 2000)]).await;
    ok_act(b, &b.owner, &id(&d2), "dispatch", json!({ "dispatch_date": today() })).await;
    ok_act(b, &b.owner, &id(&d2), "deliver", json!({ "delivered_on": today() })).await;
    let (st, v) = cancel(id(&o2)).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!((v["error"].as_str(), v["message"].as_str()), (Some("dispatches_active"), Some("Goods were delivered; close the order instead")));
    let (_, d) = b.get(&format!("/sales/docs/{}", id(&o2)), &b.owner).await;
    assert_eq!(d["status"], "confirmed");
    let (st, closed) = b.post(&format!("/sales/docs/{}/close", id(&o2)), &b.owner, json!({ "version": d["version"] })).await;
    assert_eq!((st, closed["status"].clone()), (StatusCode::OK, json!("closed")), "{closed}");
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn the_planned_date_stays_within_a_year_of_today() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000)]).await;
    let fan = line_id(&o, 0);
    let day = |n: i64| vk_server::api::books::add_days(&today(), n).unwrap();
    for n in [366, -366] {
        let (st, v) = b.post("/dispatch", &b.owner, json!({ "part_id": part, "planned_date": day(n), "lines": [dl(&fan, 1000)] })).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{n}: {v}");
    }
    let (st, a) = b.post("/dispatch", &b.owner, json!({ "part_id": part, "planned_date": day(365), "lines": [dl(&fan, 1000)] })).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    let (st, bb) = b.post("/dispatch", &b.owner, json!({ "part_id": part, "planned_date": day(-365), "lines": [dl(&fan, 1000)] })).await;
    assert_eq!(st, StatusCode::OK, "{bb}");
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "planned_date": day(400) })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, a2) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "planned_date": day(10) })).await;
    assert_eq!((st, a2["planned_date"].clone()), (StatusCode::OK, json!(day(10))));
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn the_order_list_shows_each_orders_own_dispatch_progress() {
    let s = shop().await;
    let b = &s.b;
    // Four orders: nothing out, partly out (one dispatch only planned), fully out across two
    // dispatches (one delivered), and one whose only dispatch came back. Plus a quotation.
    let (none, _) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 1000)]).await;
    let (part_o, p2) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000), ln(&s.bulb, 10_000)]).await;
    let (full_o, p3) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000)]).await;
    let (back_o, p4) = confirmed(b, &s.lakshmi, vec![ln(&s.bulb, 5000)]).await;
    let (st, qt) = b.post("/sales/docs", &b.owner, json!({ "kind": "quotation", "parts": [{ "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] }] })).await;
    assert_eq!(st, StatusCode::OK, "{qt}");

    let x = ok_plan(b, &b.owner, &p2, vec![dl(&line_id(&part_o, 0), 2000)]).await;
    ok_act(b, &b.owner, &id(&x), "dispatch", json!({ "dispatch_date": today() })).await;
    ok_plan(b, &b.owner, &p2, vec![dl(&line_id(&part_o, 1), 10_000)]).await;
    let y = ok_plan(b, &b.owner, &p3, vec![dl(&line_id(&full_o, 0), 1000)]).await;
    ok_act(b, &b.owner, &id(&y), "dispatch", json!({ "dispatch_date": today() })).await;
    ok_act(b, &b.owner, &id(&y), "deliver", json!({ "delivered_on": today() })).await;
    let z = ok_plan(b, &b.owner, &p3, vec![dl(&line_id(&full_o, 0), 2000)]).await;
    ok_act(b, &b.owner, &id(&z), "dispatch", json!({ "dispatch_date": today() })).await;
    let w = ok_plan(b, &b.owner, &p4, vec![dl(&line_id(&back_o, 0), 5000)]).await;
    ok_act(b, &b.owner, &id(&w), "dispatch", json!({ "dispatch_date": today() })).await;
    ok_act(b, &b.owner, &id(&w), "return", json!({ "reason": "Shop closed" })).await;

    let want = [(id(&none), "not_dispatched"), (id(&part_o), "partly_dispatched"), (id(&full_o), "dispatched"), (id(&back_o), "not_dispatched")];
    let (_, list) = b.get("/sales/docs", &b.owner).await;
    let rows = list["docs"].as_array().unwrap();
    for (doc, progress) in &want {
        let row = rows.iter().find(|r| r["id"] == doc.as_str()).unwrap();
        assert_eq!(row["dispatch_progress"], *progress, "list row {doc}");
        let (_, d) = b.get(&format!("/sales/docs/{doc}"), &b.owner).await;
        assert_eq!(d["dispatch_progress"], *progress, "detail {doc}");
    }
    let q = rows.iter().find(|r| r["id"] == qt["id"]).unwrap();
    assert_eq!(q["dispatch_progress"], Value::Null, "not an order");
    // The same in a filtered list.
    let (_, list) = b.get("/sales/docs?kind=order&status=confirmed", &b.owner).await;
    assert_eq!(list["docs"].as_array().unwrap().len(), 4);
    let row = list["docs"].as_array().unwrap().iter().find(|r| r["id"] == full_o["id"]).unwrap();
    assert_eq!(row["dispatch_progress"], "dispatched");
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn lines_freeze_once_the_order_is_closed() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000)]).await;
    let fan = line_id(&o, 0);
    let a = ok_plan(b, &b.owner, &part, vec![dl(&fan, 1000)]).await;
    assert_eq!(a["can"]["edit_lines"], true);
    let (_, od) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    let (st, v) = b.post(&format!("/sales/docs/{}/close", id(&o)), &b.owner, json!({ "version": od["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, a) = b.get(&format!("/dispatch/{}", id(&a)), &b.owner).await;
    assert_eq!((a["status"].as_str(), a["can"]["edit_lines"].as_bool(), a["can"]["edit"].as_bool()), (Some("planned"), Some(false), Some(true)), "{a}");
    let (st, v) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "lines": [dl(&fan, 500)] })).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    // Other details still change, and the dispatch can still go out.
    let (st, a2) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "lr_no": "LR-1" })).await;
    assert_eq!(st, StatusCode::OK, "{a2}");
    assert_eq!(a2["lines"][0]["this_qty"], 1000);
    ok_act(b, &b.owner, &id(&a), "dispatch", json!({ "dispatch_date": today() })).await;
    nothing_pushed(b, &[&b.tally]);
}

#[tokio::test]
async fn order_progress_counts_only_the_parts_a_viewer_sees() {
    let s = shop().await;
    let b = &s.b;
    let (vam, bolt, shree, t2, _pc2) = two_companies(&s).await;
    let (st, o) = b
        .post("/sales/docs", &b.owner, json!({ "kind": "order", "submit": true, "parts": [
            { "workspace_id": b.ws, "party_id": s.lakshmi, "lines": [ln(&s.fan, 1000)] },
            { "workspace_id": vam, "party_id": shree, "lines": [ln(&bolt, 6000)] },
        ] }))
        .await;
    assert_eq!((st, o["status"].as_str()), (StatusCode::OK, Some("confirmed")), "{o}");
    let oid = id(&o);
    let (demo_part, vam_part) = (o["parts"][0]["id"].as_str().unwrap().to_string(), o["parts"][1]["id"].as_str().unwrap().to_string());
    let (fan_line, bolt_line) = (o["parts"][0]["lines"][0]["id"].as_str().unwrap().to_string(), o["parts"][1]["lines"][0]["id"].as_str().unwrap().to_string());
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let progress = |token: String| {
        let oid = oid.clone();
        async move {
            let (_, d) = b.get(&format!("/sales/docs/{oid}"), &token).await;
            let (_, l) = b.get("/sales/docs?kind=order", &token).await;
            let row = l["docs"].as_array().unwrap().iter().find(|r| r["id"] == oid.as_str()).unwrap().clone();
            assert_eq!(row["dispatch_progress"], d["dispatch_progress"], "list and detail agree");
            (d["hidden_parts"].as_i64().unwrap(), d["dispatch_progress"].as_str().unwrap().to_string())
        }
    };
    // Vamana's part fully out, Demo's not: the owner sees part of the order out; a Demo
    // accountant, who sees only the Demo part, sees nothing out (and learns nothing of Vamana).
    let v = ok_plan(b, &b.owner, &vam_part, vec![dl(&bolt_line, 6000)]).await;
    ok_act(b, &b.owner, &id(&v), "dispatch", json!({ "dispatch_date": today() })).await;
    assert_eq!(progress(b.owner.clone()).await, (0, "partly_dispatched".into()));
    assert_eq!(progress(acct.clone()).await, (1, "not_dispatched".into()));
    // Demo's part out too, Vamana's brought back: the accountant now sees it all out.
    let d = ok_plan(b, &b.owner, &demo_part, vec![dl(&fan_line, 1000)]).await;
    ok_act(b, &b.owner, &id(&d), "dispatch", json!({ "dispatch_date": today() })).await;
    ok_act(b, &b.owner, &id(&v), "return", json!({ "reason": "Wrong address" })).await;
    assert_eq!(progress(b.owner.clone()).await, (0, "partly_dispatched".into()));
    assert_eq!(progress(acct.clone()).await, (1, "dispatched".into()));
    nothing_pushed(b, &[&b.tally, &t2]);
}

#[tokio::test]
async fn cancelling_an_order_checks_the_right_first() {
    let s = shop().await;
    let b = &s.b;
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    b.patch(&format!("/parties/{}", s.lakshmi), &b.owner, json!({ "salesperson_id": spid })).await;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 1000)]).await;
    ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 1000)]).await;
    // Sunil sees the confirmed order but may not cancel it: 403, not the dispatches refusal.
    let (st, v) = b.post(&format!("/sales/docs/{}/cancel", id(&o)), &sp, json!({ "reason": "x" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert_ne!(v["error"], "dispatches_active");
    let (st, v) = b.post(&format!("/sales/docs/{}/cancel", id(&o)), &b.owner, json!({ "reason": "x" })).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::CONFLICT, Some("dispatches_active")));
}

#[tokio::test]
async fn client_ids_are_kept_once_for_the_same_person_part_and_lines() {
    let s = shop().await;
    let b = &s.b;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (_, store2) = b.member("hari", "Hari Stores", "warehouse_staff").await;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000), ln(&s.bulb, 10_000)]).await;
    let (o2, part2) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 1000)]).await;
    let (fan, bulb) = (line_id(&o, 0), line_id(&o, 1));
    for word in ["picklist", "transporters", "Transporters"] {
        let (st, v) = b.post("/dispatch", &store, json!({ "id": word, "part_id": part, "lines": [dl(&fan, 1000)] })).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{word}: {v}");
    }
    let body = json!({ "id": "gopal-phone-00001", "part_id": part, "lines": [dl(&fan, 1000), dl(&bulb, 2000)] });
    let first = b.post("/dispatch", &store, body.clone()).await.1;
    assert!(first["id"].is_string(), "{first}");
    // The same lines in another order: still the same dispatch.
    let (st, again) = b.post("/dispatch", &store, json!({ "id": "gopal-phone-00001", "part_id": part, "lines": [dl(&bulb, 2000), dl(&fan, 1000)] })).await;
    assert_eq!((st, again["id"].clone()), (StatusCode::OK, first["id"].clone()));
    // Different lines, a different part, or someone else: refused.
    let (st, _) = b.post("/dispatch", &store, json!({ "id": "gopal-phone-00001", "part_id": part, "lines": [dl(&fan, 1000)] })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.post("/dispatch", &store, json!({ "id": "gopal-phone-00001", "part_id": part2, "lines": [dl(&line_id(&o2, 0), 1000)] })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b.post("/dispatch", &store2, body.clone()).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Without the right to create, the ID is not even looked at.
    let (st, _) = b.post("/dispatch", &acct, body).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Changing the lines later does not change what a resend is compared with.
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&first)), &store, json!({ "version": first["version"], "lines": [dl(&fan, 500)] })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, again) = b.post("/dispatch", &store, json!({ "id": "gopal-phone-00001", "part_id": part, "lines": [dl(&fan, 1000), dl(&bulb, 2000)] })).await;
    assert_eq!((st, again["lines"][0]["this_qty"].clone()), (StatusCode::OK, json!(500)));
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM dispatch", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn the_audit_keeps_old_and_new_values_and_the_history_leaves_freight_out() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000)]).await;
    let fan = line_id(&o, 0);
    let (_, t1) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "VRL" })).await;
    let (_, t2) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "SRS" })).await;
    let a = ok_plan(b, &b.owner, &part, vec![dl(&fan, 1000)]).await;
    let aid = id(&a);
    let (st, a) = b.patch(&format!("/dispatch/{aid}"), &b.owner, json!({ "version": a["version"], "ship_to": "Godown 2", "transporter_id": t1["id"],
        "vehicle_no": "KA-1", "lr_no": "L-1", "lr_date": today(), "planned_date": days_ago(1), "packages": 4, "freight_paise": 90_000, "freight_paid_by": "us" })).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    ok_act(b, &b.owner, &aid, "dispatch", json!({ "dispatch_date": today(), "transporter_id": t2["id"], "freight_paise": 95_000 })).await;
    let audit: Vec<(String, Value)> = b.h.state.0.store.read(|c| {
        let mut st = c.prepare("SELECT action, detail FROM audit_log WHERE entity_type = 'dispatch' AND entity_id = ?1 ORDER BY seq")?;
        st.query_map([&aid], |r| Ok((r.get::<_, String>(0)?, serde_json::from_str::<Value>(&r.get::<_, String>(1)?).unwrap())))?
            .collect::<rusqlite::Result<Vec<_>>>()
    }).unwrap();
    let get = |a: &str| audit.iter().find(|x| x.0 == a).unwrap().1.clone();
    assert_eq!(get("dispatch.created")["lines"], json!([{ "sales_line_id": fan, "qty": 1000 }]));
    let ch = get("dispatch.changed");
    assert_eq!(ch["old"]["ship_to"], Value::Null);
    assert_eq!(ch["new"]["ship_to"], "Godown 2");
    assert_eq!((ch["old"]["planned_date"].as_str(), ch["new"]["planned_date"].as_str()), (Some(today().as_str()), Some(days_ago(1).as_str())));
    assert_eq!((ch["new"]["transporter_id"].clone(), ch["new"]["packages"].clone()), (t1["id"].clone(), json!(4)));
    assert_eq!((ch["new"]["vehicle_no"].as_str(), ch["new"]["lr_no"].as_str(), ch["new"]["lr_date"].as_str()), (Some("KA-1"), Some("L-1"), Some(today().as_str())));
    assert_eq!((ch["old"]["freight_paise"].clone(), ch["new"]["freight_paise"].clone()), (Value::Null, json!(90_000)), "freight is in the audit log");
    let dp = get("dispatch.dispatched");
    assert_eq!((dp["old"]["transporter_id"].clone(), dp["new"]["transporter_id"].clone()), (t1["id"].clone(), t2["id"].clone()));
    assert_eq!((dp["old"]["dispatch_date"].clone(), dp["new"]["dispatch_date"].as_str()), (Value::Null, Some(today().as_str())));
    assert_eq!((dp["old"]["freight_paise"].clone(), dp["new"]["freight_paise"].clone()), (json!(90_000), json!(95_000)));
    // The history shown on the dispatch has the values but not freight.
    let (_, d) = b.get(&format!("/dispatch/{aid}"), &b.owner).await;
    let shown = serde_json::to_string(&d["history"]).unwrap();
    assert!(!shown.contains("freight_paise") && !shown.contains("90000") && !shown.contains("95000"), "{shown}");
    let h = d["history"].as_array().unwrap().iter().find(|h| h["action"] == "dispatch.changed").unwrap();
    assert_eq!(h["detail"]["new"]["ship_to"], "Godown 2");
    assert!(h["detail"]["changed"].as_array().unwrap().contains(&json!("freight")), "{h}");
}

#[tokio::test]
async fn patch_never_sets_the_dispatch_date_and_searches_and_pick_ids_behave() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 3000)]).await;
    let (o2, part2) = confirmed(b, &s.ganesh, vec![ln(&s.fan, 1000)]).await;
    let a = ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 1000)]).await;
    let (st, v) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "dispatch_date": today() })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (_, a) = b.get(&format!("/dispatch/{}", id(&a)), &b.owner).await;
    assert_eq!(a["dispatch_date"], Value::Null);
    let (st, _) = b.patch(&format!("/dispatch/{}", id(&a)), &b.owner, json!({ "version": a["version"], "dispatch_date": null })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // DS/... finds that dispatch; SO/... the order's dispatches; a bare number either.
    let bb = ok_plan(b, &b.owner, &part2, vec![dl(&line_id(&o2, 0), 1000)]).await;
    let (_, by_ds) = b.get(&format!("/dispatch?q=DS/{}/0002", fy()), &b.owner).await;
    let ids = |v: &Value| v["dispatches"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&by_ds), vec![id(&bb)]);
    let (_, by_so) = b.get(&format!("/dispatch?q=SO/{}/0001", fy()), &b.owner).await;
    assert_eq!(ids(&by_so), vec![id(&a)]);
    let (_, wrong_year) = b.get("/dispatch?q=DS/19-20/0002", &b.owner).await;
    assert!(ids(&wrong_year).is_empty());
    // DS/../0003 is on SO/../0001: "1" finds it by its order, "3" by its own number.
    let c = ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 500)]).await;
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let (_, bare) = b.get("/dispatch?q=1", &b.owner).await;
    assert_eq!(sorted(ids(&bare)), sorted(vec![id(&a), id(&c)]));
    let (_, bare) = b.get("/dispatch?q=3", &b.owner).await;
    assert_eq!(ids(&bare), vec![id(&c)]);
    let (_, pct) = b.get("/dispatch?q=%25", &b.owner).await;
    assert!(ids(&pct).is_empty(), "a % is a literal");
    let (_, name) = b.get("/dispatch?q=ganesh", &b.owner).await;
    assert_eq!(ids(&name), vec![id(&bb)]);
    // The same dispatch twice in a pick list is listed once.
    let (st, pick) = b.get(&format!("/dispatch/picklist?ids={0},{0},{1}", id(&a), id(&bb)), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{pick}");
    assert_eq!(pick["dispatches"].as_array().unwrap().len(), 2, "{pick}");
    let fan = pick["totals"].as_array().unwrap().iter().find(|t| t["product"]["name"] == "Ceiling Fan").unwrap();
    assert_eq!(fan["qty"], 2000);
    let (_, r) = b.get("/dispatch/ready", &b.owner).await;
    assert_eq!(r["truncated"], false);
}

#[tokio::test]
async fn another_companys_transporter_and_another_organisation_are_refused() {
    let s = shop().await;
    let b = &s.b;
    let (o, part) = confirmed(b, &s.lakshmi, vec![ln(&s.fan, 2000)]).await;
    let a = ok_plan(b, &b.owner, &part, vec![dl(&line_id(&o, 0), 1000)]).await;
    let (_, mine) = b.post("/dispatch/transporters", &b.owner, json!({ "name": "VRL" })).await;
    // A second business in the same organisation, with its own transporter.
    let (st, w) = b.h.post("/workspaces", Some(&b.owner), json!({ "name": "Other Business" })).await;
    assert_eq!(st, StatusCode::OK, "{w}");
    let other = w["id"].as_str().unwrap().to_string();
    let (st, theirs) = b.post("/dispatch/transporters", &b.owner, json!({ "workspace_id": other, "name": "Far Away Roadways" })).await;
    assert_eq!(st, StatusCode::OK, "{theirs}");
    let (st, v) = act(b, &b.owner, &id(&a), "dispatch", json!({ "dispatch_date": today(), "transporter_id": theirs["id"] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (_, still) = b.get(&format!("/dispatch/{}", id(&a)), &b.owner).await;
    assert_eq!(still["status"], "planned");

    // Now that business moves to an organisation of its own: from there, nothing of Demo
    // Traders can be reached, even by the same person.
    b.h.state.0.store.write(|tx| -> Result<(), vk_store::Error> {
        tx.execute("INSERT INTO organisation (id, name, created_at, updated_at) VALUES ('org-elsewhere', 'Elsewhere', 0, 0)", [])?;
        tx.execute("UPDATE workspace SET organisation_id = 'org-elsewhere' WHERE id = ?1", [&other])?;
        Ok(())
    }).unwrap();
    let w = |path: String| format!("/w/{other}{path}");
    let (st, _) = b.h.get(&w(format!("/dispatch/{}", id(&a))), &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.call(axum::http::Method::PATCH, &w(format!("/dispatch/{}", id(&a))), Some(&b.owner), Some(json!({ "version": still["version"], "notes": "x" }))).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.post(&w(format!("/dispatch/{}/pack", id(&a))), Some(&b.owner), json!({ "version": still["version"] })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.post(&w("/dispatch".into()), Some(&b.owner), json!({ "part_id": part, "lines": [dl(&line_id(&o, 0), 500)] })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.post(&w(format!("/dispatch/transporters/{}/archive", id(&mine))), Some(&b.owner), json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.get(&w(format!("/dispatch/transporters?workspace_id={}", b.ws)), &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.get(&w(format!("/dispatch/picklist?ids={}", id(&a))), &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, l) = b.h.get(&w("/dispatch".into()), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert!(l["dispatches"].as_array().unwrap().is_empty());
    let (_, r) = b.h.get(&w("/dispatch/ready".into()), &b.owner).await;
    assert!(r["parts"].as_array().unwrap().is_empty(), "{r}");
    let (_, p) = b.h.get(&w(format!("/dispatch/picklist?date={}", today())), &b.owner).await;
    assert!(p["dispatches"].as_array().unwrap().is_empty());
    // The dispatch is untouched.
    let (_, d) = b.get(&format!("/dispatch/{}", id(&a)), &b.owner).await;
    assert_eq!((d["status"].as_str(), d["version"].clone()), (Some("planned"), still["version"].clone()));
    nothing_pushed(b, &[&b.tally]);
}
