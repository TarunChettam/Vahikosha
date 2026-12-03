//! Phase 3b: receipts, payments made and expenses saved in Vahikosha; Push to Tally for them
//! (with a new party's ledger first); refusals said plainly; taking a push back; the optional
//! check by a second person; offline entries; cash held by collectors and handed over.

mod common;

use axum::http::StatusCode;
use base64::Engine;
use common::books_env::{Books, today};
use serde_json::{Value, json};

impl Books {
    async fn push_on(&self) {
        let (st, v) = self
            .put("/tally/push", &self.owner, json!({ "enabled": true }))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    /// What the connector does on the Tally PC: send waiting pushes to Tally.
    async fn connector_pushes(&self) -> usize {
        vk_connector::push::run(&self.pc.client, &self.pc.server)
            .await
            .unwrap()
    }
    async fn entry(&self, id: &str, token: &str) -> Value {
        let (st, v) = self.get(&format!("/money/entries/{id}"), token).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        v
    }
    async fn assign_collector(&self, party: &str, user: &str) {
        let p = self.party(party).await;
        let (st, v) = self
            .patch(
                &format!("/parties/{}", p["id"].as_str().unwrap()),
                &self.owner,
                json!({ "version": p["version"], "collector_id": user }),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_receipt_goes_to_tally_once_and_settles_its_bill() {
    let b = Books::new().await;
    let (ravi, ravi_t) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    b.assign_collector("Ganesh Agencies", &ravi).await;
    let ganesh = id(&b.party("Ganesh Agencies").await);

    // The collector writes a cash receipt against bill S-1 and sends it.
    let (st, e) = b
        .post("/money/entries", &ravi_t, json!({
            "kind": "receipt", "party_id": ganesh, "amount_paise": 2_000_000, "mode": "cash",
            "allocations": [{ "bill": "S-1", "amount_paise": 2_000_000 }], "submit": true, "narration": "Paid at shop"
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["label"], "R-1");
    assert_eq!(e["status"], "submitted");
    assert_eq!(e["collected_by"]["id"], ravi.as_str());
    let rid = id(&e);

    // Outstanding shows it beside Tally's figure, not mixed into it.
    let (_, r) = b.get("/receivables", &b.owner).await;
    let row = r["parties"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ledger"] == "Ganesh Agencies")
        .unwrap()
        .clone();
    assert_eq!(row["pending_paise"], 5_900_000);
    assert_eq!(row["received_not_in_tally_paise"], 2_000_000);

    // A collector cannot push. Pushing is off until the Owner switches it on.
    let (st, _) = b
        .post(&format!("/money/entries/{rid}/push"), &ravi_t, json!({}))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = b
        .post(&format!("/money/entries/{rid}/push"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["error"], "tally_push_off");
    b.push_on().await;

    // Cash goes to Tally's own "Cash" ledger until the office chooses another; a ledger that is
    // not in Tally is refused.
    assert_eq!(e["cash_bank_ledger"], "Cash", "{e}");
    let (st, v) = b
        .patch(
            &format!("/money/entries/{rid}"),
            &b.owner,
            json!({ "cash_bank_ledger": "Petty Cash", "version": e["version"] }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

    let (st, e) = b
        .post(&format!("/money/entries/{rid}/push"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["push"]["status"], "queued");
    // Pressed twice: still one push.
    let (st, _) = b
        .post(&format!("/money/entries/{rid}/push"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    // On its way: it cannot be changed or cancelled.
    let (st, _) = b
        .patch(
            &format!("/money/entries/{rid}"),
            &b.owner,
            json!({ "amount_paise": 100 }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = b
        .post(
            &format!("/money/entries/{rid}/cancel"),
            &b.owner,
            json!({ "reason": "x" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);

    assert_eq!(b.connector_pushes().await, 1);
    let e = b.entry(&rid, &b.owner).await;
    assert_eq!(e["status"], "pushed", "{e}");
    assert!(e["tally_voucher_number"].is_string(), "{e}");
    assert_eq!(e["in_tally_copy"], false);

    // In Tally: Dr Cash, Cr Ganesh Agencies against S-1.
    let v = b.tally.with(|m| {
        m.vouchers
            .iter()
            .find(|v| v.remote_id.is_some())
            .cloned()
            .unwrap()
    });
    assert_eq!(v.vtype, "Receipt");
    assert_eq!(v.party.as_deref(), Some("Ganesh Agencies"));
    let party_line = v
        .lines
        .iter()
        .find(|l| l.ledger == "Ganesh Agencies")
        .unwrap();
    assert_eq!(party_line.amount, "20000.00");
    assert_eq!(
        party_line.bills,
        vec![(
            "S-1".to_string(),
            "Agst Ref".to_string(),
            "20000.00".to_string()
        )]
    );
    assert_eq!(
        v.lines.iter().find(|l| l.ledger == "Cash").unwrap().amount,
        "-20000.00"
    );
    // The connector never sends it again.
    assert_eq!(b.connector_pushes().await, 0);
    assert_eq!(
        b.tally
            .with(|m| m.vouchers.iter().filter(|v| v.remote_id.is_some()).count()),
        1
    );

    // After the next sync Tally's copy has it: read back, and the bill is settled there.
    assert_eq!(b.sync().await["status"], "ok");
    let e = b.entry(&rid, &b.owner).await;
    assert_eq!(e["in_tally_copy"], true);
    let (_, bills) = b.get(&format!("/parties/{ganesh}/bills"), &b.owner).await;
    let s1 = bills["bills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["bill"] == "S-1")
        .unwrap()
        .clone();
    assert_eq!(s1["pending_paise"], 1_000_000, "{bills}");
    assert_eq!(s1["received_not_in_tally_paise"], 0);

    // In Tally it is changed or cancelled in Tally, not here.
    let (st, _) = b
        .post(
            &format!("/money/entries/{rid}/cancel"),
            &b.owner,
            json!({ "reason": "wrong" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_new_party_gets_its_tally_ledger_first_on_the_same_press() {
    let b = Books::new().await;
    b.push_on().await;
    let (st, p) = b
        .post("/parties", &b.owner, json!({ "name": "Hampi Tiles", "roles": ["customer"], "gstin": "29AAACH1234K1ZO", "phone": "9845000000" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    let pid = id(&p);
    // Nothing in Tally yet, so no bills to settle.
    let (st, _) = b
        .post("/money/entries", &b.owner, json!({ "kind": "receipt", "party_id": pid, "amount_paise": 500_000, "mode": "upi",
            "cash_bank_ledger": "HDFC Bank", "allocations": [{ "bill": "X-1", "amount_paise": 100 }], "submit": true }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, e) = b
        .post(
            "/money/entries",
            &b.owner,
            json!({ "kind": "receipt", "party_id": pid, "amount_paise": 500_000, "mode": "upi",
            "cash_bank_ledger": "HDFC Bank", "reference": "UPI 4412", "submit": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    let eid = id(&e);
    let (st, e) = b
        .post(&format!("/money/entries/{eid}/push"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["push"]["waits_for_ledger"], true);
    let (_, q) = b.get("/tally/pushes", &b.owner).await;
    let kinds: Vec<&str> = q["pushes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds.len(), 2, "{q}");
    assert!(kinds.contains(&"ledger") && kinds.contains(&"voucher"));

    // First the ledger; the receipt waits for it, then goes on the next round.
    assert_eq!(b.connector_pushes().await, 1);
    assert!(
        b.tally
            .with(|m| m.masters.iter().any(|x| x.name == "Hampi Tiles"
                && x.parent == "Sundry Debtors"
                && x.gstin.as_deref() == Some("29AAACH1234K1ZO")))
    );
    assert_eq!(b.entry(&eid, &b.owner).await["status"], "submitted");
    assert_eq!(b.connector_pushes().await, 1);
    assert_eq!(b.entry(&eid, &b.owner).await["status"], "pushed");
    let v = b.tally.with(|m| {
        m.vouchers
            .iter()
            .find(|v| v.remote_id.is_some())
            .cloned()
            .unwrap()
    });
    let line = v.lines.iter().find(|l| l.ledger == "Hampi Tiles").unwrap();
    assert_eq!(line.bills.len(), 1, "unallocated money goes on account");
    assert_eq!(line.bills[0].1, "On Account");

    // After the sync the party is linked to its new ledger.
    assert_eq!(b.sync().await["status"], "ok");
    let p = b.party("Hampi Tiles").await;
    assert_eq!(p["tally"]["linked"], true, "{p}");

    // A second receipt for it needs no new ledger.
    let (_, e2) = b
        .post("/money/entries", &b.owner, json!({ "kind": "receipt", "party_id": pid, "amount_paise": 1000, "mode": "cash", "cash_bank_ledger": "Cash", "submit": true }))
        .await;
    let (_, e2) = b
        .post(
            &format!("/money/entries/{}/push", id(&e2)),
            &b.owner,
            json!({}),
        )
        .await;
    assert_eq!(e2["push"]["waits_for_ledger"], false);
}

#[tokio::test]
async fn a_refusal_is_explained_and_a_queued_push_can_be_taken_back() {
    let b = Books::new().await;
    b.push_on().await;
    let (st, e) = b
        .post("/money/entries", &b.owner, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 45_000, "mode": "cash", "cash_bank_ledger": "Cash", "submit": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["label"], "E-1");
    let eid = id(&e);
    // Someone deletes the Fuel ledger in Tally before the push reaches it.
    b.tally.with(|m| m.master("Fuel").deleted = true);
    b.post(&format!("/money/entries/{eid}/push"), &b.owner, json!({}))
        .await;
    b.connector_pushes().await;
    let e = b.entry(&eid, &b.owner).await;
    assert_eq!(e["status"], "submitted", "{e}");
    assert_eq!(e["push"]["status"], "refused");
    assert!(e["push"]["error"].as_str().unwrap().contains("Fuel"), "{e}");
    assert!(
        e["push"]["explained"]
            .as_str()
            .unwrap()
            .contains("Tally has no ledger named \"Fuel\""),
        "{e}"
    );
    // Fixed in Tally, pushed again: created, once.
    b.tally.with(|m| m.master("Fuel").deleted = false);
    let (st, e) = b
        .post(&format!("/money/entries/{eid}/push"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    b.connector_pushes().await;
    assert_eq!(b.entry(&eid, &b.owner).await["status"], "pushed");

    // A push not yet sent can be taken back, and the entry changed and pushed later.
    let (_, e) = b
        .post("/money/entries", &b.owner, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 9_900, "mode": "cash", "cash_bank_ledger": "Cash", "submit": true }))
        .await;
    let eid = id(&e);
    let (_, e) = b
        .post(&format!("/money/entries/{eid}/push"), &b.owner, json!({}))
        .await;
    let push = e["push"]["id"].as_str().unwrap().to_string();
    let (st, v) = b
        .post(&format!("/tally/pushes/{push}/cancel"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = b
        .post(&format!("/tally/pushes/{push}/cancel"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(b.connector_pushes().await, 0);
    let e = b.entry(&eid, &b.owner).await;
    assert_eq!(e["push"]["status"], "cancelled");
    let (st, e) = b
        .patch(
            &format!("/money/entries/{eid}"),
            &b.owner,
            json!({ "amount_paise": 9_000, "version": e["version"] }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    let (st, _) = b
        .post(&format!("/money/entries/{eid}/cancel"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a reason is needed");
    let (st, e) = b
        .post(
            &format!("/money/entries/{eid}/cancel"),
            &b.owner,
            json!({ "reason": "Paid twice" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["status"], "cancelled");
    let (st, _) = b
        .post(&format!("/money/entries/{eid}/push"), &b.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn the_owner_can_ask_for_a_second_person_to_check_first() {
    let b = Books::new().await;
    b.push_on().await;
    let (_, meera_t) = b.member("meera", "Meera N", "accountant").await;
    let (ravi, ravi_t) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    b.assign_collector("Lakshmi Stores", &ravi).await;
    let lakshmi = id(&b.party("Lakshmi Stores").await);

    // Only the Owner changes the rule.
    let body = json!({ "receipt_voucher_type": "Receipt", "payment_voucher_type": "Payment", "expense_voucher_type": "Payment", "default_cash_ledger": "Cash", "require_check": true });
    let (st, v) = b.put("/money/settings", &meera_t, body.clone()).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    let (st, v) = b.put("/money/settings", &b.owner, body).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let (_, e) = b
        .post("/money/entries", &ravi_t, json!({ "kind": "receipt", "party_id": lakshmi, "amount_paise": 300_000, "mode": "cash", "submit": true }))
        .await;
    assert_eq!(
        e["cash_bank_ledger"], "Cash",
        "the default cash ledger is used"
    );
    let eid = id(&e);
    let (st, _) = b
        .post(&format!("/money/entries/{eid}/push"), &meera_t, json!({}))
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "not checked yet");
    let (st, _) = b
        .post(&format!("/money/entries/{eid}/check"), &ravi_t, json!({}))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, list) = b.get("/money/entries?status=to_check", &meera_t).await;
    assert_eq!(list["total"], 1);
    let (st, e) = b
        .post(&format!("/money/entries/{eid}/check"), &meera_t, json!({}))
        .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["status"], "checked");
    let (_, list) = b.get("/money/entries?status=to_push", &meera_t).await;
    assert_eq!(list["total"], 1);
    // The person who wrote an entry cannot check it.
    let (_, own) = b
        .post("/money/entries", &meera_t, json!({ "kind": "payment", "party_id": id(&b.party("Shree Metals").await), "amount_paise": 1_000_000,
            "mode": "bank", "cash_bank_ledger": "HDFC Bank", "allocations": [{ "bill": "PB-7", "amount_paise": 1_000_000 }], "submit": true }))
        .await;
    assert_eq!(own["label"], "P-1", "{own}");
    let (st, _) = b
        .post(
            &format!("/money/entries/{}/check", id(&own)),
            &meera_t,
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A collector cannot record payments made.
    let (st, _) = b
        .post(
            "/money/entries",
            &ravi_t,
            json!({ "kind": "payment", "party_id": lakshmi, "amount_paise": 100, "mode": "cash" }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The payment, checked by the Owner and pushed: Dr Shree Metals against PB-7, Cr bank.
    let (st, _) = b
        .post(
            &format!("/money/entries/{}/check", id(&own)),
            &b.owner,
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = b
        .post(
            &format!("/money/entries/{}/push", id(&own)),
            &meera_t,
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    b.connector_pushes().await;
    let v = b.tally.with(|m| {
        m.vouchers
            .iter()
            .find(|v| v.remote_id.is_some() && v.vtype == "Payment")
            .cloned()
            .unwrap()
    });
    let l = v.lines.iter().find(|l| l.ledger == "Shree Metals").unwrap();
    assert_eq!(l.amount, "-10000.00");
    assert_eq!(
        l.bills[0],
        (
            "PB-7".to_string(),
            "Agst Ref".to_string(),
            "-10000.00".to_string()
        )
    );
}

#[tokio::test]
async fn offline_entries_arrive_once_and_cash_is_handed_over() {
    let b = Books::new().await;
    let (ravi, ravi_t) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    b.assign_collector("Ganesh Agencies", &ravi).await;
    let ganesh = id(&b.party("Ganesh Agencies").await);

    // The phone has the party and its bills for when there is no signal.
    let (st, pack) = b.get("/money/offline-pack", &ravi_t).await;
    assert_eq!(st, StatusCode::OK, "{pack}");
    assert_eq!(
        pack["parties"].as_array().unwrap().len(),
        1,
        "only his parties"
    );
    assert_eq!(pack["parties"][0]["bills"].as_array().unwrap().len(), 2);

    // Written offline against S-2 for more than is pending now: kept, with a note for the office.
    let body = json!({ "id": "phone-ravi-0001", "kind": "receipt", "party_id": ganesh, "amount_paise": 3_500_000, "mode": "cash",
        "entry_date": today(), "allocations": [{ "bill": "S-2", "amount_paise": 3_500_000 }], "submit": true, "offline": true });
    let (st, e) = b.post("/money/entries", &ravi_t, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["offline"], true);
    assert!(e["review_note"].as_str().unwrap().contains("S-2"), "{e}");
    // The phone did not hear the answer and sends it again: still one entry.
    let (st, again) = b.post("/money/entries", &ravi_t, body).await;
    assert_eq!(st, StatusCode::OK, "{again}");
    assert_eq!(again["id"], e["id"]);
    let (_, list) = b.get("/money/entries", &ravi_t).await;
    assert_eq!(list["total"], 1);
    // Online, the same mistake is refused.
    let (st, _) = b
        .post("/money/entries", &ravi_t, json!({ "kind": "receipt", "party_id": ganesh, "amount_paise": 9_000_000, "mode": "cash",
            "allocations": [{ "bill": "S-2", "amount_paise": 9_000_000 }] }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Not his party: not found.
    let (st, _) = b
        .post("/money/entries", &ravi_t, json!({ "kind": "receipt", "party_id": id(&b.party("Lakshmi Stores").await), "amount_paise": 100, "mode": "cash" }))
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Fuel paid from the cash he holds.
    let (st, fuel) = b
        .post("/money/entries", &ravi_t, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 50_000, "mode": "cash", "submit": true }))
        .await;
    assert_eq!(st, StatusCode::OK, "{fuel}");
    // A photo of the bill.
    let png = base64::engine::general_purpose::STANDARD.encode([0x89, b'P', b'N', b'G', 1, 2, 3]);
    let (st, f) = b
        .post(
            &format!("/money/entries/{}/attachments", id(&fuel)),
            &ravi_t,
            json!({ "file_name": "fuel.png", "mime": "image/png", "data": png }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{f}");
    let aid = f["attachments"][0]["id"].as_str().unwrap().to_string();
    let (st, bytes) =
        b.h.get_bytes(&b.p(&format!("/money/attachments/{aid}")), &ravi_t)
            .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, vec![0x89, b'P', b'N', b'G', 1, 2, 3]);

    // An entry the office made is not his to see.
    let (_, office) = b
        .post("/money/entries", &b.owner, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 100, "mode": "cash", "cash_bank_ledger": "Cash" }))
        .await;
    let (st, _) = b
        .get(&format!("/money/entries/{}", id(&office)), &ravi_t)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Cash he holds: 35,000 collected less 500 fuel.
    let (_, cash) = b.get("/money/cash", &b.owner).await;
    assert_eq!(cash["people"].as_array().unwrap().len(), 1, "{cash}");
    assert_eq!(cash["people"][0]["held_paise"], 3_450_000);
    let (_, mine) = b.get("/money/cash", &ravi_t).await;
    assert_eq!(mine["people"][0]["user"]["id"], ravi.as_str());
    // A collector cannot record a handover; the office does.
    let ids = json!([e["id"], fuel["id"]]);
    let (st, _) = b
        .post(
            "/money/handovers",
            &ravi_t,
            json!({ "from_user": ravi, "entry_ids": ids }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, h) = b
        .post(
            "/money/handovers",
            &b.owner,
            json!({ "from_user": ravi, "entry_ids": ids, "note": "Counted at the counter" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{h}");
    assert_eq!(h["amount_paise"], 3_450_000);
    let (st, _) = b
        .post(
            "/money/handovers",
            &b.owner,
            json!({ "from_user": ravi, "entry_ids": ids }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "not handed over twice");
    let (_, cash) = b.get("/money/cash", &b.owner).await;
    assert_eq!(cash["people"].as_array().unwrap().len(), 0);
    assert_eq!(cash["handovers"][0]["amount_paise"], 3_450_000);
}
