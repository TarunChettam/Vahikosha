//! Detach and delete a device, revoke and delete a person (Tarun, 9 Dec 2026: Administration
//! needed a way to clear out old devices and people after testing). "Delete" only hides the row:
//! history and the audit log stay, and a deleted person can be added again.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

async fn add_person(h: &Harness, ws: &str, owner: &str, login: &str) -> Value {
    let (st, m) = h
        .post(&format!("/w/{ws}/members"), Some(owner), json!({
            "login_id": login, "display_name": format!("{login} test"), "temporary_password": "temporary pass 1", "role_code": "salesperson"
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{m}");
    m
}

/// Pair a new device for the person; returns (device, attachment id).
async fn pair(h: &Harness, ws: &str, owner: &str, user_id: &str, name: &str) -> (Device, String) {
    let (_, pc) = h.post(&format!("/w/{ws}/devices/pairing-codes"), Some(owner), json!({ "user_id": user_id })).await;
    let code = pc["code"].as_str().unwrap().to_string();
    let mut d = Device::new();
    let (st, p) = h
        .post("/pair", None, json!({
            "code": code, "device": d.info(name, "android"),
            "signature": d.sign(&format!("vahikosha-pair-v1:{}:{}", code, d.public_key())),
        }))
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    d.id = Some(p["device_id"].as_str().unwrap().to_string());
    (d, p["attachment_id"].as_str().unwrap().to_string())
}

async fn device_row(h: &Harness, ws: &str, owner: &str, att: &str) -> Option<Value> {
    let (_, l) = h.get(&format!("/w/{ws}/devices"), owner).await;
    l["attachments"].as_array().unwrap().iter().find(|a| a["attachment_id"] == att).cloned()
}

async fn member_row(h: &Harness, ws: &str, owner: &str, user_id: &str) -> Option<Value> {
    let (_, l) = h.get(&format!("/w/{ws}/members"), owner).await;
    l["members"].as_array().unwrap().iter().find(|m| m["user_id"] == user_id).cloned()
}

#[tokio::test]
async fn devices_can_be_detached_then_deleted_from_the_list() {
    let h = Harness::new();
    let mut office = Device::new();
    let ws = h.setup(&mut office).await["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let ravi = add_person(&h, &ws, &owner, "ravi").await["user_id"].as_str().unwrap().to_string();

    // A pending device can be detached straight away.
    let (_, att1) = pair(&h, &ws, &owner, &ravi, "Old phone").await;
    let (st, v) = h.post(&format!("/w/{ws}/devices/attachments/{att1}/detach"), Some(&owner), json!({ "version": 1 })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(device_row(&h, &ws, &owner, &att1).await.unwrap()["status"], "detached");

    // An approved device: detach signs it out; delete is refused while it is still live.
    let (phone, att2) = pair(&h, &ws, &owner, &ravi, "New phone").await;
    let (st, _) = h.post(&format!("/w/{ws}/devices/attachments/{att2}/approve"), Some(&owner), json!({ "version": 1 })).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = h.login("ravi", "temporary pass 1", &phone, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let token = v["token"].as_str().unwrap().to_string();
    let (st, v) = h.post(&format!("/w/{ws}/devices/attachments/{att2}/delete"), Some(&owner), json!({ "version": 2 })).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, v) = h.post(&format!("/w/{ws}/devices/attachments/{att2}/detach"), Some(&owner), json!({ "version": 2 })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = h.get("/me", &token).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "a detached device is signed out");

    // Delete hides the device from the list; its history stays.
    for (att, v) in [(&att1, 2), (&att2, 3)] {
        let (st, r) = h.post(&format!("/w/{ws}/devices/attachments/{att}/delete"), Some(&owner), json!({ "version": v })).await;
        assert_eq!(st, StatusCode::OK, "{r}");
        assert!(device_row(&h, &ws, &owner, att).await.is_none(), "deleted device left the list");
    }
    let (st, hist) = h.get(&format!("/w/{ws}/devices/{}/history", phone.id.clone().unwrap()), &owner).await;
    assert_eq!(st, StatusCode::OK);
    let kinds: Vec<&str> = hist["events"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["delete", "detach", "approve", "pair_requested"]);

    let n = h.state.0.store.read(vk_store::audit::verify).unwrap();
    assert!(n > 0);
}

#[tokio::test]
async fn people_can_be_revoked_deleted_and_added_back() {
    let h = Harness::new();
    let mut office = Device::new();
    let ws = h.setup(&mut office).await["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let m = add_person(&h, &ws, &owner, "sita").await;
    let (sita, member_id) = (m["user_id"].as_str().unwrap().to_string(), m["member_id"].as_str().unwrap().to_string());
    let path = format!("/w/{ws}/members/{member_id}");

    // Delete is refused while the person still has access.
    let (st, v) = h.call(Method::DELETE, &path, Some(&owner), Some(json!({ "version": 1 }))).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");

    // Revoke access, then delete.
    let (st, v) = h.call(Method::PATCH, &path, Some(&owner), Some(json!({ "version": 1, "status": "removed" }))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(member_row(&h, &ws, &owner, &sita).await.unwrap()["status"], "removed");
    let (st, v) = h.call(Method::DELETE, &path, Some(&owner), Some(json!({ "version": 1 }))).await;
    assert_eq!(st, StatusCode::CONFLICT, "stale version is refused: {v}");
    let (st, v) = h.call(Method::DELETE, &path, Some(&owner), Some(json!({ "version": 2 }))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(member_row(&h, &ws, &owner, &sita).await.is_none(), "deleted person left the list");
    let (st, _) = h.call(Method::DELETE, &path, Some(&owner), Some(json!({ "version": 3 }))).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // The same user ID can be added again, on the same person and membership.
    let again = add_person(&h, &ws, &owner, "sita").await;
    assert_eq!(again["user_id"], sita.as_str());
    assert_eq!(again["member_id"], member_id.as_str());
    let row = member_row(&h, &ws, &owner, &sita).await.unwrap();
    assert_eq!(row["status"], "active");

    // The Owner cannot delete themselves.
    let (_, me) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let own = me["members"].as_array().unwrap().iter().find(|m| m["role_code"] == "owner").unwrap()["member_id"].as_str().unwrap().to_string();
    let (st, _) = h.call(Method::DELETE, &format!("/w/{ws}/members/{own}"), Some(&owner), Some(json!({ "version": 1 }))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let n = h.state.0.store.read(vk_store::audit::verify).unwrap();
    assert!(n > 0);
}

#[tokio::test]
async fn salesperson_cannot_delete_devices_or_people() {
    let h = Harness::new();
    let mut office = Device::new();
    let ws = h.setup(&mut office).await["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let ravi = add_person(&h, &ws, &owner, "ravi").await["user_id"].as_str().unwrap().to_string();
    let other = add_person(&h, &ws, &owner, "gopi").await["member_id"].as_str().unwrap().to_string();
    let (phone, att) = pair(&h, &ws, &owner, &ravi, "Ravi phone").await;
    h.post(&format!("/w/{ws}/devices/attachments/{att}/approve"), Some(&owner), json!({ "version": 1 })).await;
    let (_, v) = h.login("ravi", "temporary pass 1", &phone, None).await;
    let token = v["token"].as_str().unwrap().to_string();

    let (st, _) = h.post(&format!("/w/{ws}/devices/attachments/{att}/delete"), Some(&token), json!({ "version": 2 })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = h.post(&format!("/w/{ws}/devices/attachments/{att}/detach"), Some(&token), json!({ "version": 2 })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = h.call(Method::DELETE, &format!("/w/{ws}/members/{other}"), Some(&token), Some(json!({ "version": 1 }))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}
