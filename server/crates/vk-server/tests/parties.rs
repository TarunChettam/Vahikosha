//! Phase 3a: parties made from Tally, parties made in Vahikosha, who sees which parties,
//! outstanding and ageing that match Tally, follow-ups (promises, disputes, balance
//! confirmations) and the dashboard.

mod common;

use axum::http::StatusCode;
use common::books_env::{Books, days_ago, today};
use common::fake_tally::line;
use serde_json::json;

#[tokio::test]
async fn parties_come_from_tally_and_follow_its_names() {
    let b = Books::new().await;
    let (st, v) = b.get("/parties?limit=50", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let names: Vec<&str> = v["parties"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    // Debtors (also in sub-groups) and creditors get a party; cash, bank and sales ledgers do not.
    assert_eq!(
        names,
        vec!["Ganesh Agencies", "Lakshmi Stores", "Shree Metals"],
        "{v}"
    );
    let g = b.party("Ganesh Agencies").await;
    assert_eq!(g["roles"], json!(["customer"]));
    assert_eq!(g["gstin"], "29ABCDE1234F1Z5");
    assert_eq!(g["tally"]["group"], "Mysuru Dealers");
    assert_eq!(g["receivable_paise"], 5_900_000);
    assert_eq!(b.party("Shree Metals").await["roles"], json!(["supplier"]));

    // Tally owns the name of a linked party.
    let id = g["id"].as_str().unwrap();
    let (st, e) = b
        .patch(
            &format!("/parties/{id}"),
            &b.owner,
            json!({ "name": "Ganesh & Sons" }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{e}");
    // Vahikosha's own details can change.
    let (st, e) = b
        .post("/party-groups", &b.owner, json!({ "name": "Key accounts" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    let grp = e["id"].as_str().unwrap().to_string();
    let (st, e) = b
        .patch(&format!("/parties/{id}"), &b.owner, json!({ "roles": ["customer", "dealer"], "group_id": grp, "credit_days": 30, "notes": "Pays by cheque" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["roles"], json!(["customer", "dealer"]));
    assert_eq!(e["group"]["name"], "Key accounts");
    let (st, e) = b
        .post(
            &format!("/parties/{id}/contacts"),
            &b.owner,
            json!({ "name": "Ravi", "mobile": "98450 12345", "is_primary": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["contacts"][0]["name"], "Ravi");

    // Renamed in Tally: the party follows, keeping Vahikosha's details.
    b.tally
        .with(|m| m.rename("Ganesh Agencies", "Ganesh Agencies Pvt Ltd"));
    assert_eq!(b.sync().await["status"], "ok");
    let g2 = b.party("Ganesh Agencies Pvt Ltd").await;
    assert_eq!(g2["id"], id);
    assert_eq!(g2["notes"], "Pays by cheque");

    // Search finds a party by its contact's mobile number.
    let (_, s) = b.get("/search?q=12345", &b.owner).await;
    assert_eq!(s["parties"][0]["id"], id, "{s}");
}

#[tokio::test]
async fn parties_made_in_vahikosha_link_when_their_ledger_reaches_tally() {
    let b = Books::new().await;
    // A name Tally already has is refused (it would be the same party twice).
    let (st, e) = b
        .post("/parties", &b.owner, json!({ "name": "lakshmi stores" }))
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "{e}");
    let (st, bad) = b
        .post(
            "/parties",
            &b.owner,
            json!({ "name": "X", "gstin": "29ABCDE1234F1Z0" }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    let (st, p) = b
        .post("/parties", &b.owner, json!({ "name": "Nandi Electricals", "roles": ["customer"], "phone": "0821 2345678", "address": "Hebbal\nMysuru", "pincode": "570016" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["source"], "vahikosha");
    assert_eq!(p["tally"]["linked"], false);
    assert_eq!(p["tally"]["parent_for_new"], "Sundry Debtors");
    // Until it has a ledger, its details are Vahikosha's own and can be changed.
    let id = p["id"].as_str().unwrap();
    let (st, e) = b
        .patch(
            &format!("/parties/{id}"),
            &b.owner,
            json!({ "phone": "0821 2345679", "version": 1 }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    let (st, e) = b
        .patch(
            &format!("/parties/{id}"),
            &b.owner,
            json!({ "phone": "1", "version": 1 }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{e}");
    let (st, e) = b
        .patch(
            &format!("/parties/{id}"),
            &b.owner,
            json!({ "notes": "x", "version": 1 }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "stale version: {e}");

    // The ledger appears in Tally (later, Push to Tally makes it): the party links, no second party.
    b.tally.with(|m| {
        m.add_master("LEDGER", "Nandi Electricals", "Sundry Debtors");
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (_, v) = b.get("/parties?q=Nandi", &b.owner).await;
    assert_eq!(v["total"], 1, "{v}");
    assert_eq!(v["parties"][0]["id"], id);
    assert_eq!(v["parties"][0]["tally"]["linked"], true);
}

#[tokio::test]
async fn outstanding_and_ageing_match_tally_to_the_rupee() {
    let b = Books::new().await;
    let (st, r) = b.get("/receivables", &b.owner).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    // Tally: Ganesh 59,000 Dr + Lakshmi 11,800 Dr.
    assert_eq!(r["summary"]["total_paise"], 7_080_000, "{r}");
    let buckets = &r["summary"]["buckets"];
    assert_eq!(buckets[0]["paise"], 1_180_000, "0 to 30 days: S-3");
    assert_eq!(buckets[1]["paise"], 2_900_000, "31 to 60 days: S-2");
    assert_eq!(buckets[3]["paise"], 3_000_000, "over 90 days: S-1");
    assert_eq!(r["parties"][0]["party"]["name"], "Ganesh Agencies");
    // Bills carry Tally's 30-day credit period: S-3 (10 days old) is not due yet.
    assert_eq!(r["summary"]["overdue_paise"], 5_900_000);
    let (_, r) = b.get("/receivables?by=bill", &b.owner).await;
    let s2 = r["bills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["bill"] == "S-2")
        .unwrap();
    assert_eq!(s2["overdue_days"], 15, "{s2}");
    assert_eq!(s2["due_date"], days_ago(15));
    let (_, r) = b
        .get("/receivables?overdue=true&bucket=over_90", &b.owner)
        .await;
    assert_eq!(r["summary"]["total_paise"], 3_000_000);

    // Payables side.
    let (_, p) = b.get("/receivables?side=payable", &b.owner).await;
    assert_eq!(p["summary"]["total_paise"], 4_000_000);
    assert_eq!(p["parties"][0]["party"]["name"], "Shree Metals");

    // A receipt entered in Tally settles S-1; after the sync it is gone from the list.
    b.tally.with(|m| {
        m.add_voucher(
            &today(),
            "Receipt",
            "R-1",
            Some("Ganesh Agencies"),
            vec![
                line("Cash", "-30000.00", None),
                line("Ganesh Agencies", "30000.00", Some(("S-1", "Agst Ref"))),
            ],
            vec![],
        );
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (_, r) = b.get("/receivables", &b.owner).await;
    assert_eq!(r["summary"]["total_paise"], 4_080_000);
    let (_, d) = b.get("/dashboard", &b.owner).await;
    assert_eq!(d["collections"]["today_paise"], 3_000_000, "{d}");
    assert_eq!(d["receivable"]["total_paise"], 4_080_000);
    assert_eq!(d["payable"]["total_paise"], 4_000_000);
    assert_eq!(d["collections"]["trend"].as_array().unwrap().len(), 30);
}

#[tokio::test]
async fn collectors_see_only_their_own_parties() {
    let b = Books::new().await;
    let (ravi, ravi_t) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    // Nothing assigned yet: Ravi sees no parties and no money.
    let (st, v) = b.get("/parties", &ravi_t).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["total"], 0);
    let lakshmi = b.party("Lakshmi Stores").await;
    let lid = lakshmi["id"].as_str().unwrap();
    let (st, e) = b
        .patch(
            &format!("/parties/{lid}"),
            &b.owner,
            json!({ "collector_id": ravi }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    let (_, v) = b.get("/parties", &ravi_t).await;
    assert_eq!(v["total"], 1);
    let (_, r) = b.get("/receivables", &ravi_t).await;
    assert_eq!(
        r["summary"]["total_paise"], 1_180_000,
        "only Lakshmi's bill: {r}"
    );
    let g = b.party("Ganesh Agencies").await;
    let gid = g["id"].as_str().unwrap();
    let (st, _) = b.get(&format!("/parties/{gid}"), &ravi_t).await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "another collector's party stays hidden"
    );
    let (st, _) = b.get(&format!("/parties/{gid}/ledger"), &ravi_t).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // He cannot hand his party to someone else, or follow up on a party that is not his.
    let (st, _) = b
        .patch(
            &format!("/parties/{lid}"),
            &ravi_t,
            json!({ "collector_id": null }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b
        .post(
            "/follow-ups",
            &ravi_t,
            json!({ "party_id": gid, "kind": "call", "note": "x" }),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, f) = b
        .post(
            "/follow-ups",
            &ravi_t,
            json!({ "party_id": lid, "kind": "visit", "note": "Owner away", "next_date": today() }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{f}");
    let (_, list) = b.get("/follow-ups?view=today&mine=true", &ravi_t).await;
    assert_eq!(list["follow_ups"].as_array().unwrap().len(), 1, "{list}");
    let (_, d) = b.get("/dashboard", &ravi_t).await;
    assert_eq!(d["receivable"]["total_paise"], 1_180_000, "{d}");
    assert_eq!(d["my_follow_ups"]["due_today"], 1);
    assert!(d.get("tally").is_none(), "a collector has no Tally screen");
    // A salesperson can make a party, and is put in charge of it.
    let (asha, asha_t) = b.member("asha", "Asha S", "salesperson").await;
    let (st, p) = b
        .post("/parties", &asha_t, json!({ "name": "Kaveri Traders" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["salesperson"]["id"], asha);
}

#[tokio::test]
async fn promises_disputes_and_confirmations() {
    let b = Books::new().await;
    let g = b.party("Ganesh Agencies").await;
    let gid = g["id"].as_str().unwrap().to_string();
    // A promise whose date has passed is broken.
    let (st, p) = b
        .post("/follow-ups", &b.owner, json!({ "party_id": gid, "kind": "promise", "promise_paise": 1_000_000, "promise_date": days_ago(1) }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(p["state"], "broken");
    // One for today, then the party pays in Tally: kept.
    let (_, p2) = b
        .post("/follow-ups", &b.owner, json!({ "party_id": gid, "kind": "promise", "promise_paise": 2_000_000, "promise_date": today() }))
        .await;
    assert_eq!(p2["state"], "due_today");
    b.tally.with(|m| {
        m.add_voucher(
            &today(),
            "Receipt",
            "R-9",
            Some("Ganesh Agencies"),
            vec![
                line("HDFC Bank", "-25000.00", None),
                line("Ganesh Agencies", "25000.00", Some(("S-1", "Agst Ref"))),
            ],
            vec![],
        );
    });
    b.sync().await;
    let (_, list) = b
        .get(
            &format!("/follow-ups?party_id={gid}&view=promises"),
            &b.owner,
        )
        .await;
    let states: Vec<&str> = list["follow_ups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["state"].as_str().unwrap())
        .collect();
    assert!(states.contains(&"kept"), "{list}");
    // A promise needs an amount and a date.
    let (st, _) = b
        .post(
            "/follow-ups",
            &b.owner,
            json!({ "party_id": gid, "kind": "promise" }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // A dispute on S-2 marks the bill, and it leaves the "chase first" list.
    let (st, d) = b
        .post("/follow-ups", &b.owner, json!({ "party_id": gid, "kind": "dispute", "bill": "S-2", "note": "Two fans damaged" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    let (_, r) = b.get("/receivables?by=bill", &b.owner).await;
    let s2 = r["bills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["bill"] == "S-2")
        .unwrap()
        .clone();
    assert_eq!(s2["disputed"], true);
    let (_, dash) = b.get("/dashboard", &b.owner).await;
    assert!(
        dash["top_overdue"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["overdue_paise"] != 2_900_000 || t["ledger"] != "Ganesh Agencies"),
        "{dash}"
    );
    let did = d["id"].as_str().unwrap();
    let (st, e) = b
        .post(
            &format!("/follow-ups/{did}/close"),
            &b.owner,
            json!({ "status": "kept" }),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "a dispute is resolved, not kept: {e}"
    );
    let (st, _) = b
        .post(
            &format!("/follow-ups/{did}/close"),
            &b.owner,
            json!({ "status": "resolved", "note": "Credit note given" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b
        .post(
            &format!("/follow-ups/{did}/close"),
            &b.owner,
            json!({ "status": "resolved" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "already closed");

    // Balance confirmation: sent, then confirmed.
    let (st, bc) = b
        .post("/follow-ups", &b.owner, json!({ "party_id": gid, "kind": "balance_confirmation", "bc_as_of": today(), "bc_balance_paise": -3_400_000 }))
        .await;
    assert_eq!(st, StatusCode::OK, "{bc}");
    assert_eq!(bc["status"], "sent");
    let (st, _) = b
        .post(
            &format!("/follow-ups/{}/close", bc["id"].as_str().unwrap()),
            &b.owner,
            json!({ "status": "confirmed" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Sent twice by a phone with a weak signal: stored once.
    let body = json!({ "id": "phone-0001-abcd", "party_id": gid, "kind": "call", "note": "Will pay Friday", "offline": true });
    let (st, a) = b.post("/follow-ups", &b.owner, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    let (st, again) = b.post("/follow-ups", &b.owner, body).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    let (_, all) = b
        .get(&format!("/follow-ups?party_id={gid}&view=all"), &b.owner)
        .await;
    assert_eq!(
        all["follow_ups"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["id"] == "phone-0001-abcd")
            .count(),
        1
    );

    // The party's activity shows the notes and the Tally vouchers.
    let (_, act) = b.get(&format!("/parties/{gid}/activity"), &b.owner).await;
    let types: Vec<&str> = act["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["type"].as_str().unwrap())
        .collect();
    assert!(
        types.contains(&"follow_up") && types.contains(&"tally_voucher"),
        "{act}"
    );
    let (_, led) = b.get(&format!("/parties/{gid}/ledger"), &b.owner).await;
    assert_eq!(led["closing_paise"], -3_400_000, "{led}");
}
