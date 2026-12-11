//! Detach or delete a device, and revoke or delete a person, from Administration
//! (Tarun, 9 Dec 2026).

mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::{Value, json};

fn find<'a>(list: &'a Value, key: &str, field: &str, id: &str) -> Option<&'a Value> {
    list[key].as_array().unwrap().iter().find(|r| r[field] == id)
}

#[tokio::test]
async fn devices_can_be_detached_and_deleted() {
    let h = Harness::new();
    let mut office = Device::new();
    let s = h.setup(&mut office).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let (phone, phone_token) = h.phone_user(&owner, &ws, "ravi", "Ravi", "salesperson").await;
    let dev = phone.id.clone().unwrap();

    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    let row = list["attachments"].as_array().unwrap().iter().find(|a| a["device"]["id"] == dev.as_str()).unwrap().clone();
    let att = row["attachment_id"].as_str().unwrap().to_string();

    // Detach: the phone is signed out and shows as Detached.
    let (st, v) = h.post(&format!("/w/{ws}/devices/attachments/{att}/detach"), Some(&owner), json!({ "version": row["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = h.get("/me", &phone_token).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    let row = find(&list, "attachments", "attachment_id", &att).unwrap().clone();
    assert_eq!(row["status"], "detached");

    // Delete: gone from the list; the history stays.
    let (st, v) = h.post(&format!("/w/{ws}/devices/attachments/{att}/delete"), Some(&owner), json!({ "version": row["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    assert!(find(&list, "attachments", "attachment_id", &att).is_none(), "{list}");
    let (_, hist) = h.get(&format!("/w/{ws}/devices/{dev}/history"), &owner).await;
    assert!(hist["events"].as_array().unwrap().iter().any(|e| e["kind"] == "delete"), "{hist}");

    // The Owner cannot delete the device they are using.
    let (_, list) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    let mine = list["attachments"].as_array().unwrap().iter().find(|a| a["device"]["id"] == office.id.clone().unwrap().as_str()).unwrap().clone();
    let (st, _) = h
        .post(&format!("/w/{ws}/devices/attachments/{}/delete", mine["attachment_id"].as_str().unwrap()), Some(&owner), json!({ "version": mine["version"] }))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn people_can_be_revoked_restored_and_deleted() {
    let h = Harness::new();
    let mut office = Device::new();
    let s = h.setup(&mut office).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let (phone, phone_token) = h.phone_user(&owner, &ws, "ravi", "Ravi", "salesperson").await;

    let member = |list: &Value| find(list, "members", "login_id", "ravi").cloned();
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let m = member(&list).unwrap();
    let mid = m["member_id"].as_str().unwrap().to_string();
    assert_eq!(m["sign_in_blocked"], false);

    // Revoke: signed out, cannot sign in, still listed as blocked.
    let (st, v) = h.post(&format!("/w/{ws}/members/{mid}/revoke"), Some(&owner), json!({ "version": m["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = h.get("/me", &phone_token).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = h.login("ravi", "phone password 1", &phone, None).await;
    assert_ne!(st, StatusCode::OK);
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let m = member(&list).unwrap();
    assert_eq!(m["sign_in_blocked"], true);

    // Restore: they can sign in again on the same phone.
    let (st, v) = h.post(&format!("/w/{ws}/members/{mid}/restore"), Some(&owner), json!({ "version": m["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = h.login("ravi", "phone password 1", &phone, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // Each action bumps the version, so the old one is refused.
    let (st, _) = h.post(&format!("/w/{ws}/members/{mid}/delete"), Some(&owner), json!({ "version": m["version"] })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let m = member(&list).unwrap();

    // Delete: off the Users list, devices detached and hidden, cannot sign in here.
    let (st, v) = h.post(&format!("/w/{ws}/members/{mid}/delete"), Some(&owner), json!({ "version": m["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    assert!(member(&list).is_none(), "{list}");
    let (_, devs) = h.get(&format!("/w/{ws}/devices"), &owner).await;
    assert!(devs["attachments"].as_array().unwrap().iter().all(|a| a["device"]["id"] != phone.id.clone().unwrap().as_str()), "{devs}");
    let (st, _) = h.login("ravi", "phone password 1", &phone, None).await;
    assert_ne!(st, StatusCode::OK);

    // Adding the same login again brings them back.
    let (st, v) = h.post(&format!("/w/{ws}/members"), Some(&owner), json!({ "login_id": "ravi", "role_code": "salesperson" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    assert_eq!(member(&list).unwrap()["status"], "active");

    // The person's phone history shows the detach.
    let (_, hist) = h.get(&format!("/w/{ws}/devices/{}/history", phone.id.clone().unwrap()), &owner).await;
    assert!(hist["events"].as_array().unwrap().iter().any(|e| e["kind"] == "detach"), "{hist}");

    // Nobody can revoke or delete themselves.
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let me = find(&list, "members", "role_code", "owner").unwrap().clone();
    let (st, _) = h.post(&format!("/w/{ws}/members/{}/delete", me["member_id"].as_str().unwrap()), Some(&owner), json!({ "version": me["version"] })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

/// Review fixes (11 Dec 2026): only an Owner may revoke, restore or delete, never another Owner,
/// and sign-in can be changed only by someone who is Owner in every company the person is in.
#[tokio::test]
async fn revoke_needs_an_owner_of_every_company_the_person_is_in() {
    let h = Harness::new();
    let mut office = Device::new();
    let s = h.setup(&mut office).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (owner, _) = h.owner_full_token(&office).await;
    let (_ravi_phone, ravi_token) = h.phone_user(&owner, &ws, "ravi", "Ravi", "salesperson").await;
    let (_, admin) = h.phone_user(&owner, &ws, "meena", "Meena", "administrator").await;
    let (_, kiran) = h.phone_user(&owner, &ws, "kiran", "Kiran", "owner").await;
    // Kiran is a second Owner here; give them their app code so they have full access.
    let (st, sec) = h.post("/auth/app-code/setup", Some(&kiran), json!({})).await;
    if st == StatusCode::OK {
        let secret = totp_rs::Secret::Encoded(sec["secret_base32"].as_str().unwrap().to_string()).to_bytes().unwrap();
        let totp = totp_rs::TOTP::new(totp_rs::Algorithm::SHA1, 6, 1, 30, secret, Some("Vahikosha".into()), "kiran".into()).unwrap();
        let (st, v) = h.post("/auth/app-code/confirm", Some(&kiran), json!({ "app_code": totp.generate_current().unwrap() })).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    let row = |list: &Value, login: &str| find(list, "members", "login_id", login).cloned().unwrap();
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let ravi = row(&list, "ravi");
    let rid = ravi["member_id"].as_str().unwrap().to_string();

    // An Administrator can do none of the three.
    for action in ["revoke", "restore", "delete"] {
        let (st, v) = h.post(&format!("/w/{ws}/members/{rid}/{action}"), Some(&admin), json!({ "version": ravi["version"] })).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{action}: {v}");
    }

    // One Owner cannot revoke or delete another Owner.
    let asha = row(&list, "owner");
    for action in ["revoke", "delete"] {
        let (st, v) = h
            .post(&format!("/w/{ws}/members/{}/{action}", asha["member_id"].as_str().unwrap()), Some(&kiran), json!({ "version": asha["version"] }))
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{action}: {v}");
    }

    // Ravi also works in a second company where Kiran is not an Owner.
    let (st, w) = h.post("/workspaces", Some(&owner), json!({ "name": "Cash" })).await;
    assert_eq!(st, StatusCode::OK, "{w}");
    let cash = w["id"].as_str().unwrap().to_string();
    let (st, v) = h.post(&format!("/w/{cash}/members"), Some(&owner), json!({ "login_id": "ravi", "role_code": "salesperson" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // So Kiran cannot block Ravi's sign-in: it would lock him out of Cash too.
    let (st, v) = h.post(&format!("/w/{ws}/members/{rid}/revoke"), Some(&kiran), json!({ "version": ravi["version"] })).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Cash"), "{v}");
    let (st, _) = h.get("/me", &ravi_token).await;
    assert_eq!(st, StatusCode::OK);

    // Asha owns both companies, so she can.
    let (st, v) = h.post(&format!("/w/{ws}/members/{rid}/revoke"), Some(&owner), json!({ "version": ravi["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let ravi = row(&list, "ravi");
    let (st, v) = h.post(&format!("/w/{ws}/members/{rid}/restore"), Some(&owner), json!({ "version": ravi["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // Kiran can still take Ravi out of this company; Ravi stays in Cash.
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let ravi = row(&list, "ravi");
    let (st, v) = h.post(&format!("/w/{ws}/members/{rid}/delete"), Some(&kiran), json!({ "version": ravi["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, list) = h.get(&format!("/w/{cash}/members"), &owner).await;
    assert_eq!(row(&list, "ravi")["status"], "active", "{list}");

    // An Owner of another company cannot reach this company's people.
    let (_, list) = h.get(&format!("/w/{ws}/members"), &owner).await;
    let meena = row(&list, "meena");
    let (st, _) = h
        .post(&format!("/w/{cash}/members/{}/delete", meena["member_id"].as_str().unwrap()), Some(&owner), json!({ "version": meena["version"] }))
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}
