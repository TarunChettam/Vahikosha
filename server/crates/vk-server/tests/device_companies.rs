//! A device approved in one company can be allowed in the person's other companies of the same
//! group, so "All companies together" works on it (Tarun, 9 Dec 2026: a PC paired after the
//! companies were added saw only Chittam Enterprises, and balances never showed combined).

mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::{Value, json};

fn names(me: &Value) -> Vec<String> {
    me["workspaces"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn second_owner_device_can_be_allowed_in_every_company() {
    let h = Harness::new();
    let mut office = Device::new();
    let s = h.setup(&mut office).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, totp) = h.owner_full_token(&office).await;
    let (st, w) = h.post("/workspaces", Some(&owner), json!({ "name": "Vamana Enterprises" })).await;
    assert_eq!(st, StatusCode::OK, "{w}");
    let vamana = w["id"].as_str().unwrap().to_string();
    let (_, me) = h.get("/me", &owner).await;
    let owner_id = me["user"]["id"].as_str().unwrap().to_string();

    // The Owner pairs a second PC in the first company and approves it there only.
    let (_, pc) = h.post(&format!("/w/{ws}/devices/pairing-codes"), Some(&owner), json!({ "user_id": owner_id })).await;
    let code = pc["code"].as_str().unwrap().to_string();
    let mut second = Device::new();
    let (st, p) = h
        .post("/pair", None, json!({ "code": code, "device": second.info("Sync window", "windows"),
            "signature": second.sign(&format!("vahikosha-pair-v1:{}:{}", code, second.public_key())) }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    second.id = Some(p["device_id"].as_str().unwrap().to_string());
    let att = p["attachment_id"].as_str().unwrap().to_string();

    // The Devices list shows the other company and that the device is not in it yet.
    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    let row = list["attachments"].as_array().unwrap().iter().find(|a| a["attachment_id"] == att.as_str()).unwrap().clone();
    assert_eq!(row["companies"], json!([{ "id": vamana, "name": "Vamana Enterprises", "status": "none", "can_allow": true }]));

    let (st, v) = h.post(&format!("/w/{ws}/devices/attachments/{att}/approve"), Some(&owner), json!({ "version": 1 })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = h.login("owner", "owner password 1", &second, Some(&next_step_code(&totp))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let t2 = v["token"].as_str().unwrap().to_string();
    let (_, me) = h.get("/me", &t2).await;
    assert_eq!(names(&me), ["Demo Traders"], "approved in one company only: the cause of the bug");
    let (st, _) = h.get(&format!("/w/{vamana}/companies"), &t2).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // On that device the app offers to allow it in the other company, and the Owner does.
    let (st, this) = h.get(&format!("/w/{ws}/devices/this-device"), &t2).await;
    assert_eq!(st, StatusCode::OK, "{this}");
    assert_eq!(this["companies"][0]["status"], "none");
    assert_eq!(this["companies"][0]["can_allow"], true);
    let (st, v) = h
        .post(&format!("/w/{ws}/devices/attachments/{}/allow-in", this["attachment_id"].as_str().unwrap()), Some(&t2),
            json!({ "version": this["version"], "workspace_ids": [vamana] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["allowed_in"], json!([vamana]));
    let (_, me) = h.get("/me", &t2).await;
    assert_eq!(names(&me), ["Demo Traders", "Vamana Enterprises"]);
    let (st, c) = h.get(&format!("/w/{ws}/companies"), &t2).await;
    assert_eq!(st, StatusCode::OK, "{c}");
    assert_eq!(c["companies"].as_array().unwrap().len(), 2, "both companies count together now: {c}");
    assert_eq!(c["view"], "together");

    // Recorded in the other company's device history.
    let (_, hist) = h.get(&format!("/w/{vamana}/devices/{}/history", second.id.clone().unwrap()), &owner).await;
    assert_eq!(hist["events"][0]["kind"], "approve");
    // Doing it again changes nothing.
    let (_, this) = h.get(&format!("/w/{ws}/devices/this-device"), &t2).await;
    assert_eq!(this["companies"][0]["status"], "active");
}

#[tokio::test]
async fn only_companies_the_person_belongs_to_and_only_by_an_approver() {
    let h = Harness::new();
    let mut office = Device::new();
    let s = h.setup(&mut office).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let (_, w) = h.post("/workspaces", Some(&owner), json!({ "name": "Cash" })).await;
    let cash = w["id"].as_str().unwrap().to_string();

    // A collector of the first company only: no other company is offered, and none can be forced.
    let (_phone, ravi) = h.phone_user(&owner, &ws, "ravi", "Ravi", "salesperson").await;
    let (_, this) = h.get(&format!("/w/{ws}/devices/this-device"), &ravi).await;
    assert_eq!(this["companies"], json!([]));
    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    let row = list["attachments"].as_array().unwrap().iter().find(|a| a["user"]["display_name"] == "Ravi").unwrap().clone();
    assert_eq!(row["companies"], json!([]));
    let att = row["attachment_id"].as_str().unwrap();
    let (st, _) = h
        .post(&format!("/w/{ws}/devices/attachments/{att}/allow-in"), Some(&owner), json!({ "version": row["version"], "workspace_ids": [cash] }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // The collector cannot allow devices at all.
    let (st, _) = h
        .post(&format!("/w/{ws}/devices/attachments/{att}/allow-in"), Some(&ravi), json!({ "version": row["version"], "workspace_ids": [cash] }))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}
