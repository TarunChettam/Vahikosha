//! All companies together: three businesses of one owner (three Tally companies), combined
//! balances and stock with each company's share, linking the same party across companies, the
//! Owner's choice of which companies count, and what a collector of one company sees.

mod common;

use axum::http::StatusCode;
use common::books_env::{Books, Pc, connect_company, days_ago};
use common::fake_tally::{FakeTally, Flavor, line};
use serde_json::{Value, json};

struct Three {
    b: Books,
    vamana: String,
    cash: String,
    _t2: FakeTally,
    _t3: FakeTally,
    _pc2: Pc,
    _pc3: Pc,
}

fn ledgers(m: &mut common::fake_tally::Model) {
    m.add_master("GROUP", "Sundry Debtors", "&#4; Primary");
    m.add_master("GROUP", "Sundry Creditors", "&#4; Primary");
    m.add_master("GROUP", "Sales Accounts", "&#4; Primary");
    m.add_master("GROUP", "Purchase Accounts", "&#4; Primary");
    m.add_master("VOUCHERTYPE", "Sales", "Sales");
    m.add_master("VOUCHERTYPE", "Purchase", "Purchase");
    m.add_master("LEDGER", "Sales", "Sales Accounts");
    m.add_master("LEDGER", "Purchase", "Purchase Accounts");
}

fn sale(m: &mut common::fake_tally::Model, age: i64, party: &str, bill: &str, amt: &str) {
    m.add_voucher(&days_ago(age), "Sales", bill, Some(party),
        vec![line(party, &format!("-{amt}"), Some((bill, "New Ref"))), line("Sales", amt, None)], vec![]);
}

fn purchase(m: &mut common::fake_tally::Model, age: i64, party: &str, bill: &str, amt: &str) {
    m.add_voucher(&days_ago(age), "Purchase", bill, Some(party),
        vec![line(party, amt, Some((bill, "New Ref"))), line("Purchase", &format!("-{amt}"), None)], vec![]);
}

async fn sync_other(b: &Books, ws: &str, pc: &Pc) {
    let (st, v) = b.h.post(&format!("/w/{ws}/tally/sync"), Some(&b.owner), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let orders = pc.hello().await;
    vk_connector::sync::run(&pc.client, &pc.server, &orders).await.unwrap();
}

/// Demo Traders (from Books): Ganesh Agencies owes 59,000 (GSTIN 29ABCDE1234F1Z5), Lakshmi Stores
/// owes 11,800, we owe Shree Metals 40,000. Bolt M8: 10 Nos.
/// Vamana Enterprises: "Ganesh Agencies Mysuru" with the same GSTIN owes 20,000; Shree Metals
/// buys from us and owes 5,000; we owe Lakshmi Stores 3,000. Bolt M8: 4 Nos.
/// Cash: Lakshmi Stores owes 1,000.
async fn three() -> Three {
    let b = Books::new().await;
    b.tally.with(|m| {
        m.add_master("STOCKGROUP", "Fasteners", "&#4; Primary");
        let bolt = m.add_master("STOCKITEM", "Bolt M8", "Fasteners");
        bolt.closing = "1200.00".into();
        bolt.qty = Some(" 10 Nos".into());
    });
    assert_eq!(b.sync().await["status"], "ok");

    let mut made = Vec::new();
    for (name, guid) in [("Vamana Enterprises", "co-guid-2"), ("Cash", "co-guid-3")] {
        let (st, w) = b.h.post("/workspaces", Some(&b.owner), json!({ "name": name })).await;
        assert_eq!(st, StatusCode::OK, "{w}");
        let ws = w["id"].as_str().unwrap().to_string();
        let t = FakeTally::start(Flavor::Prime).await;
        t.with(|m| {
            m.company = name.into();
            m.company_guid = guid.into();
            ledgers(m);
            if name == "Vamana Enterprises" {
                m.add_master("LEDGER", "Ganesh Agencies Mysuru", "Sundry Debtors").gstin = Some("29ABCDE1234F1Z5".into());
                m.add_master("LEDGER", "Shree Metals", "Sundry Debtors");
                m.add_master("LEDGER", "Lakshmi Stores", "Sundry Creditors");
                sale(m, 20, "Ganesh Agencies Mysuru", "V-1", "20000.00");
                sale(m, 5, "Shree Metals", "V-2", "5000.00");
                purchase(m, 3, "Lakshmi Stores", "VP-1", "3000.00");
                m.add_master("STOCKGROUP", "Fasteners", "&#4; Primary");
                let bolt = m.add_master("STOCKITEM", "Bolt M8", "Fasteners");
                bolt.closing = "480.00".into();
                bolt.qty = Some(" 4 Nos".into());
            } else {
                m.add_master("LEDGER", "Lakshmi Stores", "Sundry Debtors");
                sale(m, 2, "Lakshmi Stores", "C-1", "1000.00");
            }
        });
        let pc = connect_company(&b.h, &ws, &b.owner, &t, name, guid).await;
        sync_other(&b, &ws, &pc).await;
        made.push((ws, t, pc));
    }
    let (cash, t3, pc3) = made.pop().unwrap();
    let (vamana, t2, pc2) = made.pop().unwrap();
    Three { b, vamana, cash, _t2: t2, _t3: t3, _pc2: pc2, _pc3: pc3 }
}

fn row<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["parties"].as_array().unwrap().iter().find(|p| p["name"] == name || p["companies"].as_array().unwrap().iter().any(|c| c["party"]["name"] == name))
        .unwrap_or_else(|| panic!("no row {name}: {v}"))
}

fn share(r: &Value, company: &str) -> i64 {
    r["companies"].as_array().unwrap().iter().find(|c| c["company"]["name"] == company).map(|c| c["pending_paise"].as_i64().unwrap()).unwrap_or(0)
}

async fn party_in(b: &Books, ws: &str, name: &str) -> String {
    let (_, v) = b.h.get(&format!("/w/{ws}/parties?q={}", name.replace(' ', "%20")), &b.owner).await;
    v["parties"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("no party {name}: {v}"))["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn balances_and_stock_across_three_companies() {
    let t = three().await;
    let b = &t.b;

    let (st, list) = b.get("/companies", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["companies"].as_array().unwrap().len(), 3, "{list}");
    assert_eq!(list["can_choose"], true);

    // Overview: to receive and to pay stay apart, with each company's share.
    let (st, o) = b.get("/companies/overview", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{o}");
    assert_eq!(o["totals"]["receivable"]["total_paise"], 5_900_000 + 1_180_000 + 2_000_000 + 500_000 + 100_000, "{o}");
    assert_eq!(o["totals"]["payable"]["total_paise"], 4_000_000 + 300_000, "{o}");
    assert_eq!(o["totals"]["stock_value_paise"], 120_000 + 48_000, "{o}");
    let vam = o["companies"].as_array().unwrap().iter().find(|c| c["company"]["name"] == "Vamana Enterprises").unwrap();
    assert_eq!(vam["receivable"]["total_paise"], 2_500_000);
    assert_eq!(vam["payable"]["total_paise"], 300_000);
    assert_eq!(o["parties_in_many"], 1, "only Ganesh is linked by itself (same GSTIN)");

    // To receive by party: Ganesh is one row across two companies.
    let (_, r) = b.get("/companies/balances", &b.owner).await;
    let g = row(&r, "Ganesh Agencies");
    assert_eq!(g["pending_paise"], 7_900_000, "{g}");
    assert_eq!(share(g, "Vamana Enterprises"), 2_000_000);
    assert_eq!(r["total_paise"], 9_680_000);
    // Lakshmi Stores is only a same-name match: two rows until someone confirms.
    let lakshmi_rows = r["parties"].as_array().unwrap().iter().filter(|p| p["name"] == "Lakshmi Stores").count();
    assert_eq!(lakshmi_rows, 2, "{r}");

    // To pay: Shree Metals in Demo Traders, Lakshmi in Vamana.
    let (_, p) = b.get("/companies/balances?side=payable", &b.owner).await;
    assert_eq!(p["total_paise"], 4_300_000, "{p}");

    // Suggestions: Lakshmi (three companies) and Shree Metals.
    let (_, l) = b.get("/companies/links", &b.owner).await;
    let sugg = l["suggestions"].as_array().unwrap();
    assert!(sugg.iter().any(|s| s["a"]["name"] == "Lakshmi Stores"), "{l}");
    assert!(sugg.iter().any(|s| s["a"]["name"] == "Shree Metals"), "{l}");
    assert_eq!(l["groups"].as_array().unwrap().len(), 1);
    assert_eq!(l["groups"][0]["members"][0]["why"], "Same GSTIN");

    // Confirm Lakshmi Stores in all three companies.
    let l1 = party_in(b, &b.ws, "Lakshmi Stores").await;
    let l2 = party_in(b, &t.vamana, "Lakshmi Stores").await;
    let l3 = party_in(b, &t.cash, "Lakshmi Stores").await;
    for other in [&l2, &l3] {
        let (st, v) = b.post("/companies/links", &b.owner, json!({ "kind": "party", "a": l1, "b": other, "decision": "same" })).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let (st, bad) = b.post("/companies/links", &b.owner, json!({ "kind": "party", "a": l1, "b": party_in(b, &b.ws, "Ganesh Agencies").await, "decision": "same" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "same company: {bad}");

    let (_, r) = b.get("/companies/balances", &b.owner).await;
    let lk = row(&r, "Lakshmi Stores");
    assert_eq!(lk["pending_paise"], 1_280_000, "{lk}");
    assert_eq!(lk["companies"].as_array().unwrap().len(), 2);

    // The party across companies: what they owe and what we owe them, never netted.
    let (st, pv) = b.get(&format!("/companies/parties/{l3}"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{pv}");
    assert_eq!(pv["members"].as_array().unwrap().len(), 3, "{pv}");
    assert_eq!(pv["totals"]["receivable_paise"], 1_280_000);
    assert_eq!(pv["totals"]["payable_paise"], 300_000);
    assert!(pv["totals"].get("net_paise").is_none());

    // Take Ganesh in Vamana out of the group: rows split.
    let gv = party_in(b, &t.vamana, "Ganesh Agencies Mysuru").await;
    let (st, v) = b.post("/companies/links", &b.owner, json!({ "kind": "party", "unlink": gv })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, r) = b.get("/companies/balances?q=ganesh", &b.owner).await;
    assert_eq!(r["total"], 2, "{r}");

    // Stock: Bolt M8 is one row, 10 + 4 Nos.
    let (st, s) = b.get("/companies/stock?q=bolt", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert_eq!(s["total"], 1, "{s}");
    assert_eq!(s["products"][0]["total_qty"], 14_000);
    assert_eq!(s["products"][0]["companies"].as_array().unwrap().len(), 2);
    let pid = s["products"][0]["product_id"].as_str().unwrap();
    let (st, pd) = b.get(&format!("/companies/products/{pid}"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{pd}");
    assert_eq!(pd["total_qty"], 14_000, "{pd}");

    // The phone's offline pack shows the same party's balance in the other companies.
    let (st, pack) = b.get("/money/offline-pack", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{pack}");
    let lp = pack["parties"].as_array().unwrap().iter().find(|p| p["name"] == "Lakshmi Stores").unwrap();
    let oc = lp["other_companies"].as_array().unwrap();
    assert_eq!(oc.len(), 2, "{lp}");
    assert!(oc.iter().any(|o| o["company"] == "Vamana Enterprises" && o["payable_paise"] == 300_000 && o["receivable_paise"] == 0), "{lp}");

    // The Owner leaves Cash out of All companies.
    let ids: Vec<Value> = list["companies"].as_array().unwrap().iter().filter(|c| c["name"] != "Cash").map(|c| c["id"].clone()).collect();
    let (st, v) = b.put("/companies", &b.owner, json!({ "included": ids })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, o) = b.get("/companies/overview", &b.owner).await;
    assert_eq!(o["totals"]["receivable"]["total_paise"], 9_580_000, "{o}");
    assert_eq!(o["left_out"][0]["name"], "Cash");
    let (st, _) = b.put("/companies", &b.owner, json!({ "included": [] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_collector_of_one_company_sees_only_that_company() {
    let t = three().await;
    let b = &t.b;
    let (ravi, token) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    let lakshmi = b.party("Lakshmi Stores").await;
    let (st, v) = b
        .patch(&format!("/parties/{}", lakshmi["id"].as_str().unwrap()), &b.owner, json!({ "version": lakshmi["version"], "collector_id": ravi }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let (st, list) = b.get("/companies", &token).await;
    assert_eq!(st, StatusCode::OK, "{list}");
    assert_eq!(list["companies"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["can_choose"], false);

    let (_, r) = b.get("/companies/balances", &token).await;
    assert_eq!(r["total"], 1, "only his own party: {r}");
    assert_eq!(r["total_paise"], 1_180_000);

    // He cannot link, and cannot change which companies count.
    let (st, _) = b.put("/companies", &token, json!({ "included": [b.ws] })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.get(&format!("/companies/parties/{}", b.party("Ganesh Agencies").await["id"].as_str().unwrap()), &token).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

/// Part B: share a balance or statement as one message for all companies or one per company,
/// with the last choice remembered for the party; owed-to and owed-by are never set off.
#[tokio::test]
async fn share_balance_one_message_or_one_per_company() {
    let t = three().await;
    let b = &t.b;
    let lakshmi = b.party("Lakshmi Stores").await;
    let lid = lakshmi["id"].as_str().unwrap();
    for ws in [&t.vamana, &t.cash] {
        let other = party_in(b, ws, "Lakshmi Stores").await;
        let (st, v) = b.post("/companies/links", &b.owner, json!({ "kind": "party", "a": lid, "b": other, "decision": "same" })).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let (st, v) = b.get(&format!("/companies/parties/{lid}/share"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["companies"].as_array().unwrap().len(), 3, "{v}");
    assert!(v["last"].is_null());

    let (st, v) = b.post(&format!("/companies/parties/{lid}/share"), &b.owner, json!({ "mode": "one", "content": "balance", "format": "text" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let msgs = v["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    let text = msgs[0]["text"].as_str().unwrap();
    assert!(text.contains("Demo Group"), "{text}");
    assert!(text.contains("You owe us ₹11,800.00") && text.contains("We owe you ₹3,000.00"), "{text}");
    assert!(text.contains("*Summary*"), "{text}");
    assert!(text.contains("*Total, all companies:* you owe us ₹12,800.00; we owe you ₹3,000.00"), "kept apart: {text}");
    assert!(text.find("*Summary*") < text.find("Total, all companies"), "{text}");
    assert_eq!(b.get(&format!("/companies/parties/{lid}/share"), &b.owner).await.1["view"], "together");

    // All companies in one PDF: the summary table first, then each company's details.
    let r = b.h.get_bytes(&format!("/w/{}/companies/parties/{lid}/statement.pdf?content=statement", b.ws), &b.owner).await;
    assert_eq!(r.0, StatusCode::OK);
    assert!(r.1.starts_with(b"%PDF"));

    let (_, v) = b.post(&format!("/companies/parties/{lid}/share"), &b.owner, json!({ "mode": "each", "content": "statement", "format": "pdf" })).await;
    let msgs = v["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3, "{v}");
    let vam = msgs.iter().find(|m| m["company"]["name"] == "Vamana Enterprises").unwrap();
    assert!(vam["text"].as_str().unwrap().contains("Bills we owe you:\n• VP-1"), "{vam}");
    // The last choice is ticked next time, also when opened from another company.
    let (_, v) = b.get(&format!("/companies/parties/{lid}/share"), &b.owner).await;
    assert_eq!(v["last"], json!({ "mode": "each", "content": "statement", "format": "pdf" }));
    let vl = party_in(b, &t.vamana, "Lakshmi Stores").await;
    let (_, v) = b.h.get(&format!("/w/{}/companies/parties/{vl}/share", t.vamana), &b.owner).await;
    assert_eq!(v["last"]["mode"], "each", "{v}");

    // The PDFs.
    let pdf = vam["pdf"].as_str().unwrap();
    let r = b.h.get_bytes(pdf, &b.owner).await;
    assert_eq!(r.0, StatusCode::OK);
    assert!(r.1.starts_with(b"%PDF"));

    let (st, _) = b.post(&format!("/companies/parties/{lid}/share"), &b.owner, json!({ "mode": "all", "content": "balance", "format": "text" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// Tarun, 3 Dec 2026: a party code (route code - city - count) goes to Tally as the ledger's
/// alias; a new party can be made in the ticked companies at once, with its ledger created in
/// each on a press by the Owner or an Accountant; the same code never goes to two parties.
#[tokio::test]
async fn party_code_new_party_in_two_companies_and_ledger_with_alias() {
    let t = three().await;
    let b = &t.b;
    let push_on = |ws: String| async move {
        let (st, v) = b.h.call(axum::http::Method::PUT, &format!("/w/{ws}/tally/push"), Some(&b.owner), Some(json!({ "enabled": true }))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    };
    push_on(b.ws.clone()).await;
    push_on(t.vamana.clone()).await;

    // The next free code for a route and city.
    let (st, v) = b.get("/party-code?route=r1&city=Mysuru", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["code"], "R1-MYSURU-001");

    // No company ticked: refused.
    let party = json!({ "name": "Sri Ram Traders", "route_code": "R1", "city": "Mysuru", "code": "r1 mysuru 001", "phone": "9876500001" });
    let (st, _) = b.post("/parties/in-companies", &b.owner, json!({ "party": party, "companies": [] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Made in Demo Traders and Vamana, with "Create ledger in Tally" ticked by the Owner.
    let (st, v) = b.post("/parties/in-companies", &b.owner, json!({ "party": party, "companies": [b.ws, t.vamana], "create_ledger": true })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["code"], "R1-MYSURU-001");
    let rows = v["parties"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["ledger"] == "queued"), "{v}");
    let here = rows.iter().find(|r| r["company"]["id"] == b.ws.as_str()).unwrap()["id"].as_str().unwrap().to_string();

    // The copies are one party in All companies.
    let (_, c) = b.get(&format!("/companies/parties/{here}"), &b.owner).await;
    assert_eq!(c["members"].as_array().unwrap().len(), 2, "{c}");

    // The next code counts on; the same code is refused for another party, in any company.
    let (_, v) = b.get("/party-code?route=R1&city=MYSURU", &b.owner).await;
    assert_eq!(v["code"], "R1-MYSURU-002");
    let (st, v) = b.h.post(&format!("/w/{}/parties", t.cash), Some(&b.owner), json!({ "name": "Other Shop", "code": "R1-MYSURU-001" })).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["message"].as_str().unwrap_or(&v.to_string()).contains("Sri Ram Traders"), "{v}");

    // The connector creates the ledger in Tally with the code as its alias; the sync reads it back.
    assert_eq!(vk_connector::push::run(&b.pc.client, &b.pc.server).await.unwrap(), 1);
    assert!(b.tally.with(|m| m.masters.iter().any(|x| x.name == "Sri Ram Traders" && x.alias.as_deref() == Some("R1-MYSURU-001"))));
    assert_eq!(b.sync().await["status"], "ok");
    let p = b.party("Sri Ram Traders").await;
    assert_eq!(p["tally"]["linked"], true, "{p}");
    assert_eq!(p["code"], "R1-MYSURU-001");
    assert_eq!(p["code_in_tally"], "R1-MYSURU-001");

    // An existing Tally party gets a code, and Push to Tally sets it as its ledger's alias. An
    // alias typed in Tally stays.
    b.tally.with(|m| {
        let a = m.bump();
        let g = m.masters.iter_mut().find(|x| x.name == "Ganesh Agencies").unwrap();
        g.alias = Some("GANESH AGY".into());
        g.alter_id = a;
    });
    assert_eq!(b.sync().await["status"], "ok");
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    let (st, v) = b.patch(&format!("/parties/{gid}"), &b.owner, json!({ "version": ganesh["version"], "route_code": "R2", "city": "Mysuru", "code": "R2-MYSURU-001" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(b.tally.with(|m| m.masters.iter().any(|x| x.name == "Ganesh Agencies" && x.alias.as_deref() == Some("GANESH AGY"))), "nothing goes to Tally without a press");
    let (st, v) = b.post(&format!("/parties/{gid}/push-ledger"), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["what"], "code");
    assert_eq!(vk_connector::push::run(&b.pc.client, &b.pc.server).await.unwrap(), 1);
    let names = |b: &Books| b.tally.with(|m| m.masters.iter().find(|x| x.name == "Ganesh Agencies").map(|x| (x.alias.clone(), x.more_aliases.clone())).unwrap());
    assert_eq!(names(b), (Some("R2-MYSURU-001".into()), vec!["GANESH AGY".to_string()]));
    assert_eq!(b.sync().await["status"], "ok");
    assert_eq!(b.party("Ganesh Agencies").await["code_in_tally"], "R2-MYSURU-001");
    let (st, _) = b.post(&format!("/parties/{gid}/push-ledger"), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "already in Tally");
    // Rewriting the code replaces the old code only.
    let ganesh = b.party("Ganesh Agencies").await;
    let (st, v) = b.patch(&format!("/parties/{gid}"), &b.owner, json!({ "version": ganesh["version"], "code": "R3-MYSURU-001" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = b.post(&format!("/parties/{gid}/push-ledger"), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(vk_connector::push::run(&b.pc.client, &b.pc.server).await.unwrap(), 1);
    assert_eq!(names(b), (Some("R3-MYSURU-001".into()), vec!["GANESH AGY".to_string()]));
}

#[tokio::test]
async fn a_ledger_ticked_by_a_salesperson_waits_for_the_owner() {
    let b = Books::new().await;
    let (st, v) = b.put("/tally/push", &b.owner, json!({ "enabled": true })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, token) = b.member("sita", "Sita", "salesperson").await;
    let (st, v) = b
        .post("/parties/in-companies", &token, json!({ "party": { "name": "Hosa Angadi", "city": "Mandya" }, "companies": [b.ws], "create_ledger": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["parties"][0]["ledger"], "waiting");
    let pid = v["parties"][0]["id"].as_str().unwrap().to_string();
    let (_, q) = b.get("/tally/pushes", &b.owner).await;
    assert_eq!(q["pushes"].as_array().unwrap().len(), 0, "nothing queued: {q}");
    let p = b.party("Hosa Angadi").await;
    assert_eq!(p["ledger_waiting"], true, "{p}");

    // She cannot press Push to Tally; the Owner can.
    let (st, _) = b.post(&format!("/parties/{pid}/push-ledger"), &token, json!({})).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = b.post(&format!("/parties/{pid}/push-ledger"), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["what"], "ledger");
    assert_eq!(b.party("Hosa Angadi").await["ledger_waiting"], false);
    let (st, _) = b.post(&format!("/parties/{pid}/push-ledger"), &b.owner, json!({})).await;
    assert_eq!(st, StatusCode::CONFLICT, "already on its way");
}

#[tokio::test]
async fn first_setup_can_make_several_companies() {
    let h = common::Harness::new();
    let mut dev = common::Device::new();
    let (st, v) = h
        .post("/setup", None, json!({
            "organisation_name": "Chittam Group",
            "workspace": { "name": "Chittam Enterprises" },
            "more_workspaces": [{ "name": "Vamana Enterprises", "gstin": "27AAPFU0939F1ZV" }, { "name": "Cash" }],
            "companies_view": "separate",
            "owner": { "login_id": "Owner", "display_name": "Tarun", "password": "owner password 1" },
            "device": dev.info("Office PC", "windows"),
            "signature": dev.sign(&format!("vahikosha-pair-v1:SETUP:{}", dev.public_key())),
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    dev.id = Some(v["device_id"].as_str().unwrap().to_string());
    let (token, _) = h.owner_full_token(&dev).await;
    let (_, me) = h.get("/me", &token).await;
    let names: Vec<&str> = me["workspaces"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 3, "{me}");
    for n in ["Chittam Enterprises", "Vamana Enterprises", "Cash"] {
        assert!(names.contains(&n), "{me}");
    }
    let orgs: std::collections::HashSet<&str> = me["workspaces"].as_array().unwrap().iter().map(|w| w["organisation_id"].as_str().unwrap()).collect();
    assert_eq!(orgs.len(), 1);
    let vam = me["workspaces"].as_array().unwrap().iter().find(|w| w["name"] == "Vamana Enterprises").unwrap();
    assert_eq!(vam["role_code"], "owner");
    let (_, w) = h.get(&format!("/w/{}", vam["id"].as_str().unwrap()), &token).await;
    assert_eq!(w["gstin"], "27AAPFU0939F1ZV");
    assert_eq!(w["pan"], "AAPFU0939F");
    let (_, v) = h.get(&format!("/w/{}/companies", vam["id"].as_str().unwrap()), &token).await;
    assert_eq!(v["view"], "separate", "the choice made at setup: {v}");

    // Two companies with one name are refused.
    let h2 = common::Harness::new();
    let mut d2 = common::Device::new();
    let (st, _) = h2
        .post("/setup", None, json!({
            "organisation_name": "G", "workspace": { "name": "Cash" }, "more_workspaces": [{ "name": "cash" }],
            "owner": { "login_id": "Owner", "display_name": "T", "password": "owner password 1" },
            "device": d2.info("Office PC", "windows"),
            "signature": d2.sign(&format!("vahikosha-pair-v1:SETUP:{}", d2.public_key())),
        }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let _ = &mut d2;
}

/// Three companies for screenshots of the web app (not part of the normal test run).
/// Run: cargo test -p vk-server --test companies demo -- --ignored --nocapture
/// Serves the API on 127.0.0.1:8480 for 20 minutes; tokens go to $VK_SCREENS_OUT.
#[tokio::test]
#[ignore]
async fn demo_three_companies_for_screenshots() {
    let t = three().await;
    let b = &t.b;
    let (_, w) = b.h.get(&format!("/w/{}", b.ws), &b.owner).await;
    let (st, v) = b.h.call(axum::http::Method::PATCH, &format!("/w/{}", b.ws), Some(&b.owner), Some(json!({ "name": "Chittam Enterprises", "version": w["version"] }))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // More parties: Kaveri Paints buys from Chittam and Vamana (same contact mobile in both).
    b.tally.with(|m| {
        m.add_master("LEDGER", "Kaveri Paints", "Sundry Debtors");
        m.add_master("LEDGER", "Nandi Electricals", "Sundry Debtors");
        sale(m, 70, "Kaveri Paints", "S-41", "36200.00");
        sale(m, 12, "Nandi Electricals", "S-42", "22750.00");
        let a = m.bump();
        let g = m.masters.iter_mut().find(|x| x.name == "Ganesh Agencies").unwrap();
        g.opening = "-27358.00".into();
        g.opening_bill = Some(("2025-26/HR/114".into(), days_ago(288), "-27358.00".into()));
        g.alter_id = a;
        m.add_master("LEDGER", "Cash", "Cash-in-Hand");
        m.add_master("VOUCHERTYPE", "Receipt", "Receipt");
        m.add_voucher(&days_ago(40), "Receipt", "RCPT/77", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "10000.00", Some(("S-1", "Agst Ref"))), line("Cash", "-10000.00", None)], vec![]);
        m.add_voucher(&days_ago(9), "Receipt", "RCPT/79", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "10000.00", Some(("S-2", "Agst Ref"))), line("Cash", "-10000.00", None)], vec![]);
        let nut = m.add_master("STOCKITEM", "Nut M8", "Fasteners");
        nut.closing = "300.00".into();
        nut.qty = Some(" 50 Nos".into());
        let tile = m.add_master("STOCKITEM", "Vitrified Tile 600x600", "Fasteners");
        tile.closing = "52000.00".into();
        tile.qty = Some(" 200 Box".into());
    });
    assert_eq!(b.sync().await["status"], "ok");
    t._t2.with(|m| {
        m.add_master("LEDGER", "Kaveri Paints Mysuru", "Sundry Debtors");
        m.add_master("LEDGER", "Hampi Tiles", "Sundry Debtors");
        sale(m, 40, "Kaveri Paints Mysuru", "V-7", "18400.00");
        sale(m, 8, "Hampi Tiles", "V-8", "15400.00");
        let tile = m.add_master("STOCKITEM", "Vitrified Tile 600x600", "Fasteners");
        tile.closing = "13000.00".into();
        tile.qty = Some(" 50 Box".into());
    });
    sync_other(b, &t.vamana, &t._pc2).await;
    for (ws, name) in [(b.ws.clone(), "Kaveri Paints"), (t.vamana.clone(), "Kaveri Paints Mysuru")] {
        let id = party_in(b, &ws, name).await;
        let (st, v) = b.h.post(&format!("/w/{ws}/parties/{id}/contacts"), Some(&b.owner), json!({ "name": "Suresh K", "designation": "Proprietor", "mobile": "98450 22334", "is_primary": true })).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let lakshmi = party_in(b, &b.ws, "Lakshmi Stores").await;
    let (st, v) = b.post("/companies/links", &b.owner, json!({ "kind": "party", "a": lakshmi, "b": party_in(b, &t.cash, "Lakshmi Stores").await, "decision": "same" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    for ws in [&b.ws, &t.vamana, &t.cash] {
        let (st, v) = b.h.call(axum::http::Method::PUT, &format!("/w/{ws}/tally/push"), Some(&b.owner), Some(json!({ "enabled": true }))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let (st, v) = b.post("/parties", &b.owner, json!({ "name": "Hosa Angadi", "code": "R9-MANDYA-001", "gstin": "27AAPFU0939F1ZV", "phone": "98765 43210", "city": "Mandya" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let hosa = v["id"].as_str().unwrap().to_string();

    let app = vk_server::api::router(b.h.state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:8480").await.expect("port 8480 is free");
    let out = std::env::var("VK_SCREENS_OUT").unwrap_or_else(|_| "screens-env.json".into());
    let (_, me) = b.h.get("/me", &b.owner).await;
    std::fs::write(&out, json!({ "ws": b.ws, "owner": b.owner, "device_id": me["device_id"], "lakshmi": lakshmi, "hosa": hosa }).to_string()).unwrap();
    println!("serving on 127.0.0.1:8480, tokens in {out}");
    let serve = axum::serve(l, app.into_make_service_with_connect_info::<std::net::SocketAddr>());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1200), serve).await;
}

#[tokio::test]
async fn one_push_sends_a_ledger_to_several_companies_after_the_confirm_window() {
    let t = three().await;
    let b = &t.b;
    for ws in [&b.ws, &t.vamana, &t.cash] {
        let (st, v) = b.h.call(axum::http::Method::PUT, &format!("/w/{ws}/tally/push"), Some(&b.owner), Some(json!({ "enabled": true }))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let (st, v) = b.post("/parties", &b.owner, json!({ "name": "Hosa Angadi", "code": "R9-MANDYA-001", "gstin": "27AAPFU0939F1ZV", "phone": "9876543210" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let pid = v["id"].as_str().unwrap().to_string();

    // The confirm window: what is written, and what happens in each company. Nothing is queued yet.
    let (st, p) = b.get(&format!("/parties/{pid}/push-ledger"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["what"]["name"], "Hosa Angadi");
    assert_eq!(p["what"]["alias"], "R9-MANDYA-001");
    assert_eq!(p["what"]["gstin"], "27AAPFU0939F1ZV");
    assert_eq!(p["what"]["mobile"], "9876543210");
    let cos = p["companies"].as_array().unwrap();
    assert_eq!(cos.len(), 3, "{p}");
    let state_of = |id: &str| cos.iter().find(|c| c["id"] == id).unwrap()["state"].clone();
    assert_eq!(state_of(&b.ws), "create");
    assert_eq!(state_of(&t.vamana), "copy");
    assert_eq!(cos.iter().find(|c| c["id"] == b.ws.as_str()).unwrap()["here"], true);
    let (_, q) = b.get("/tally/pushes", &b.owner).await;
    assert_eq!(q["pushes"].as_array().unwrap().len(), 0, "the window sends nothing: {q}");

    // Send to Tally with two companies ticked: the party is made in Vamana too, and each company's
    // PC creates its own ledger.
    let (st, v) = b.post(&format!("/parties/{pid}/push-ledger"), &b.owner, json!({ "companies": [b.ws, t.vamana] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["results"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(vk_connector::push::run(&b.pc.client, &b.pc.server).await.unwrap(), 1);
    assert_eq!(vk_connector::push::run(&t._pc2.client, &t._pc2.server).await.unwrap(), 1);
    for tally in [&b.tally, &t._t2] {
        assert!(tally.with(|m| m.masters.iter().any(|x| x.name == "Hosa Angadi" && x.alias.as_deref() == Some("R9-MANDYA-001"))));
    }
    assert!(!t._t3.with(|m| m.masters.iter().any(|x| x.name == "Hosa Angadi")), "Cash was not ticked");
    party_in(b, &t.vamana, "Hosa Angadi").await;
    let (_, p) = b.get(&format!("/parties/{pid}/push-ledger"), &b.owner).await;
    let cos = p["companies"].as_array().unwrap();
    assert_eq!(cos.iter().find(|c| c["id"] == t.vamana.as_str()).unwrap()["state"], "create", "linked copy now, its ledger on its way: {p}");

    // A company the person cannot push to is refused.
    let (st, _) = b.post(&format!("/parties/{pid}/push-ledger"), &b.owner, json!({ "companies": ["nope"] })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn together_or_separately_and_every_party_in_one_list() {
    let t = three().await;
    let b = &t.b;
    let (_, v) = b.get("/companies", &b.owner).await;
    assert_eq!(v["view"], "together", "together by default: {v}");

    // Every party of the chosen companies in one list; the same party in two companies is one row.
    let ganesh = b.party("Ganesh Agencies").await;
    let (_, v) = b.get("/companies/parties?q=ganesh", &b.owner).await;
    let rows = v["parties"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "linked by GSTIN: {v}");
    assert_eq!(rows[0]["companies"].as_array().unwrap().len(), 2);
    assert_eq!(rows[0]["receivable_paise"], 7_900_000, "{v}");
    assert!(rows[0]["oldest_days"].as_i64().unwrap() >= 20);
    assert_eq!(ganesh["name"], "Ganesh Agencies");
    // Owed to us and owed by us stay apart.
    let (_, v) = b.get("/companies/parties?q=lakshmi", &b.owner).await;
    let total_rec: i64 = v["parties"].as_array().unwrap().iter().map(|r| r["receivable_paise"].as_i64().unwrap()).sum();
    let total_pay: i64 = v["parties"].as_array().unwrap().iter().map(|r| r["payable_paise"].as_i64().unwrap()).sum();
    assert_eq!((total_rec, total_pay), (1_280_000, 300_000), "{v}");
    // The company filter.
    let (_, v) = b.get(&format!("/companies/parties?company={}", t.cash), &b.owner).await;
    assert!(v["parties"].as_array().unwrap().iter().all(|r| r["companies"].as_array().unwrap().iter().all(|c| c["company"]["id"] == t.cash.as_str())), "{v}");
    assert_eq!(v["companies"].as_array().unwrap().len(), 1);
    let (_, v) = b.get("/companies/parties?due=payable", &b.owner).await;
    assert!(v["parties"].as_array().unwrap().iter().all(|r| r["payable_paise"].as_i64().unwrap() > 0), "{v}");

    // Only the Owner switches; the setting is kept for the whole client.
    let (_, token) = b.member("ravi", "Ravi", "accountant").await;
    let (st, _) = b.put("/companies/view", &token, json!({ "view": "separate" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = b.put("/companies/view", &b.owner, json!({ "view": "separate" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, v) = b.h.get(&format!("/w/{}/companies", t.vamana), &b.owner).await;
    assert_eq!(v["view"], "separate");
    let (st, _) = b.put("/companies/view", &b.owner, json!({ "view": "mixed" })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// Tarun, 4 Dec 2026: "Statement should like tally format". The ledger account behind the PDF:
/// opening balance, every voucher on the party's ledger (To/By), totals and the closing balance.
#[tokio::test]
async fn the_statement_is_a_tally_ledger_account() {
    let t = three().await;
    let b = &t.b;
    b.tally.with(|m| {
        let a = m.bump();
        let g = m.masters.iter_mut().find(|x| x.name == "Ganesh Agencies").unwrap();
        g.opening = "-5000.00".into();
        g.alter_id = a;
        m.add_master("LEDGER", "Cash", "Cash-in-Hand");
        m.add_voucher(&days_ago(1), "Receipt", "R-9", Some("Ganesh Agencies"),
            vec![line("Ganesh Agencies", "10000.00", Some(("S-1", "Agst Ref"))), line("Cash", "-10000.00", None)], vec![]);
    });
    assert_eq!(b.sync().await["status"], "ok");
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    let (st, v) = b.get(&format!("/companies/parties/{gid}/share"), &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let mine = v["companies"].as_array().unwrap().iter().find(|c| c["id"] == b.ws.as_str()).unwrap();
    let l = &mine["ledger"];
    assert_eq!(l["opening_paise"], -500_000, "{l}");
    // Sales of 59,000 plus the opening 5,000 on the debit side; the receipt of 10,000 on credit.
    assert_eq!(l["debit_paise"], 6_400_000, "{l}");
    assert_eq!(l["credit_paise"], 1_000_000, "{l}");
    assert_eq!(l["closing_paise"], -5_400_000, "{l}");
    assert!(l["from"].as_str().unwrap().ends_with("-04-01"), "{l}");
    let (st, pdf) = b.h.get_bytes(&format!("/w/{}/companies/parties/{gid}/statement.pdf?content=statement", b.ws), &b.owner).await;
    assert_eq!(st, StatusCode::OK);
    assert!(pdf.starts_with(b"%PDF"));
}
