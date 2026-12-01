//! The Tally connector's link with the server: one-time codes, unlinking, "Sync now" reaching a
//! waiting connector at once, update offers, and "Push to Tally" end to end (never twice, even
//! when Tally's answer is lost).

mod common;

use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::fake_tally::{FakeTally, Flavor};
use common::*;
use serde_json::json;
use vk_connector::server::Server;
use vk_tally::TallyClient;
use vk_tally::wire::{Hello, LinkRequest, TallyState};

fn link_req(code: &str) -> LinkRequest {
    LinkRequest {
        code: code.into(),
        pc_name: "TALLY-PC".into(),
        version: "0.1.0".into(),
        os: "test".into(),
    }
}

fn hello() -> Hello {
    Hello {
        version: "0.1.0".into(),
        os: "test".into(),
        pc_name: "TALLY-PC".into(),
        tally: TallyState::default(),
    }
}

async fn owner() -> (Harness, String, String, String) {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (token, _) = h.owner_full_token(&dev).await;
    let base = h.serve().await;
    (h, ws, token, base)
}

async fn code(h: &Harness, ws: &str, token: &str) -> String {
    let (st, v) = h
        .post(
            &format!("/w/{ws}/tally/connector/code"),
            Some(token),
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["code"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn codes_work_once_and_unlinking_stops_the_connector_at_once() {
    let (h, ws, token, base) = owner().await;
    let srv = Server::new(&base).unwrap();

    let e = srv.link(&link_req("AAAAA-BBBBB")).await.unwrap_err();
    assert_eq!(e.code(), "invalid_link_code");

    // Only the newest code works.
    let old = code(&h, &ws, &token).await;
    let c = code(&h, &ws, &token).await;
    assert_eq!(
        srv.link(&link_req(&old)).await.unwrap_err().code(),
        "invalid_link_code"
    );
    // Codes are accepted with or without the dash and in lower case.
    let reply = srv
        .link(&link_req(&c.replace('-', "").to_lowercase()))
        .await
        .unwrap();
    assert_eq!(
        srv.link(&link_req(&c)).await.unwrap_err().code(),
        "invalid_link_code",
        "used once"
    );

    let pc = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    pc.hello(&hello()).await.unwrap();
    // A wrong secret is refused.
    let bad = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, "not-the-secret");
    assert!(bad.hello(&hello()).await.unwrap_err().is_unlinked());

    let (_, s) = h.get(&format!("/w/{ws}/tally/connector"), &token).await;
    assert_eq!(s["connector"]["pc_name"], "TALLY-PC");
    assert_eq!(s["connector"]["online"], true);

    // Linking a second PC replaces the first.
    let c2 = code(&h, &ws, &token).await;
    let reply2 = srv.link(&link_req(&c2)).await.unwrap();
    assert!(pc.hello(&hello()).await.unwrap_err().is_unlinked());
    let pc2 = Server::new(&base)
        .unwrap()
        .with_credentials(&reply2.connector_id, &reply2.secret);
    pc2.hello(&hello()).await.unwrap();

    // Unlinking in the web app: the very next request is refused.
    let (st, _) = h
        .call(
            Method::DELETE,
            &format!("/w/{ws}/tally/connector"),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(pc2.hello(&hello()).await.unwrap_err().is_unlinked());
    let (_, s) = h.get(&format!("/w/{ws}/tally/connector"), &token).await;
    assert!(s["connector"].is_null());

    // Only Owners and Administrators make codes.
    let (_, viewer) = h
        .phone_user(&token, &ws, "viewer1", "Viewer", "viewer")
        .await;
    let (st, _) = h
        .post(
            &format!("/w/{ws}/tally/connector/code"),
            Some(&viewer),
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (_, a) = h.get(&format!("/w/{ws}/audit"), &token).await;
    assert!(a.to_string().contains("tally.connector_unlinked"));
}

#[tokio::test]
async fn sync_now_wakes_a_waiting_connector_at_once() {
    let (h, ws, token, base) = owner().await;
    let reply = Server::new(&base)
        .unwrap()
        .link(&link_req(&code(&h, &ws, &token).await))
        .await
        .unwrap();
    let pc = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/settings"),
            Some(&token),
            Some(json!({ "company_name": "Demo Traders" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    // Pretend a sync just happened, so nothing is due by the clock.
    h.state
        .0
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE tally_link SET last_attempt_at = ?1, last_success_at = ?1",
                [vk_store::clock::now_ms()],
            )
            .map_err(vk_store::Error::from)
        })
        .unwrap();
    let o = pc.hello(&hello()).await.unwrap();
    assert!(!o.sync_due);

    let waiting = tokio::spawn({
        let pc = pc.clone();
        async move {
            let t = Instant::now();
            let o = pc.wait().await.unwrap();
            (t.elapsed(), o)
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (st, v) = h
        .post(
            &format!("/w/{ws}/tally/sync"),
            Some(&token),
            json!({ "full": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["connector_online"], true);
    let (took, o) = waiting.await.unwrap();
    assert!(took < Duration::from_secs(5), "woke after {took:?}");
    assert!(o.sync_due && o.full_due);
}

#[tokio::test]
async fn update_offers_reach_older_connectors_only() {
    let (h, ws, token, base) = owner().await;
    let reply = Server::new(&base)
        .unwrap()
        .link(&link_req(&code(&h, &ws, &token).await))
        .await
        .unwrap();
    let pc = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    assert!(pc.hello(&hello()).await.unwrap().update.is_none());
    std::fs::write(
        h.dir.path().join("connector-release.json"),
        json!({ "version": "0.2.0", "url": "https://example.in/c.exe", "sha256": "ab", "signature": "x" }).to_string(),
    )
    .unwrap();
    let o = pc.hello(&hello()).await.unwrap();
    assert_eq!(o.update.unwrap().version, "0.2.0");
    let mut newer = hello();
    newer.version = "0.2.0".into();
    assert!(pc.hello(&newer).await.unwrap().update.is_none());
    // The Owner's Tally page offers the same release as the download for a new Tally PC.
    let (st, d) = h
        .get(&format!("/w/{ws}/tally/connector/download"), &token)
        .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    assert_eq!(d["download"]["url"], "https://example.in/c.exe");
    assert!(d["download"].get("signature").is_none());
}

#[tokio::test]
async fn push_to_tally_only_when_pressed_and_never_twice() {
    let (h, ws, token, base) = owner().await;
    let t = FakeTally::start(Flavor::Prime).await;
    t.with(|m| {
        m.add_master("LEDGER", "Cash", "Cash-in-Hand");
        m.add_master("LEDGER", "Ganesh Agencies", "Sundry Debtors");
    });
    let reply = Server::new(&base)
        .unwrap()
        .link(&link_req(&code(&h, &ws, &token).await))
        .await
        .unwrap();
    let pc = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    let tally = TallyClient::new("127.0.0.1", t.port, Duration::from_secs(10)).unwrap();
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/settings"),
            Some(&token),
            Some(json!({ "company_name": "Demo Traders" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let draft = |amount: i64, ledger: &str| {
        json!({ "draft": {
            "date": "2026-12-01", "voucher_type": "Receipt", "narration": "Test receipt",
            "lines": [ { "ledger": "Cash", "amount": -amount }, { "ledger": ledger, "amount": amount } ]
        }})
    };

    // Off until the Owner switches it on.
    let (st, e) = h
        .post(
            &format!("/w/{ws}/tally/pushes"),
            Some(&token),
            draft(150_000, "Ganesh Agencies"),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(e["error"], "tally_push_off");
    let (_, acct) = h
        .phone_user(&token, &ws, "acct1", "Accountant", "accountant")
        .await;
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/push"),
            Some(&acct),
            Some(json!({ "enabled": true })),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "only the Owner switches pushing on"
    );
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/push"),
            Some(&token),
            Some(json!({ "enabled": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Unbalanced entries never leave Vahikosha; a salesperson cannot push.
    let mut bad = draft(150_000, "Ganesh Agencies");
    bad["draft"]["lines"][1]["amount"] = json!(100);
    let (st, _) = h
        .post(&format!("/w/{ws}/tally/pushes"), Some(&token), bad)
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (_, sales) = h
        .phone_user(&token, &ws, "sales1", "Sales", "salesperson")
        .await;
    let (st, _) = h
        .post(
            &format!("/w/{ws}/tally/pushes"),
            Some(&sales),
            draft(1, "Ganesh Agencies"),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The Accountant pushes; the connector writes it into Tally once.
    let (st, p) = h
        .post(
            &format!("/w/{ws}/tally/pushes"),
            Some(&acct),
            draft(150_050, "Ganesh Agencies"),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert!(pc.hello(&hello()).await.unwrap().pushes_waiting);
    assert_eq!(vk_connector::push::run(&tally, &pc).await.unwrap(), 1);
    assert!(!pc.hello(&hello()).await.unwrap().pushes_waiting);
    let (_, list) = h.get(&format!("/w/{ws}/tally/pushes"), &token).await;
    assert_eq!(list["pushes"][0]["status"], "created", "{list}");
    assert_eq!(list["pushes"][0]["voucher_number"], "P-1");
    t.with(|m| {
        let v = &m.vouchers[0];
        assert_eq!(v.vtype, "Receipt");
        assert_eq!(v.lines[0].amount, "-1500.50");
        assert!(v.remote_id.as_deref().unwrap().starts_with("vahikosha-"));
    });

    // Tally refuses an entry (unknown ledger): nothing written, the reason is shown.
    let (st, _) = h
        .post(
            &format!("/w/{ws}/tally/pushes"),
            Some(&token),
            draft(500, "Nobody"),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    vk_connector::push::run(&tally, &pc).await.unwrap();
    let (_, list) = h.get(&format!("/w/{ws}/tally/pushes"), &token).await;
    assert_eq!(list["pushes"][0]["status"], "refused");
    assert!(
        list["pushes"][0]["error"]
            .as_str()
            .unwrap()
            .contains("Nobody")
    );
    assert_eq!(t.with(|m| m.vouchers.len()), 1);

    // Tally saves the voucher but the answer is lost. The push stays "sent"; when it is handed
    // back, the connector finds it in Tally by its REMOTEID instead of saving it again.
    t.with(|m| m.lose_import_reply = true);
    let (_, p) = h
        .post(
            &format!("/w/{ws}/tally/pushes"),
            Some(&token),
            draft(20_000, "Ganesh Agencies"),
        )
        .await;
    assert!(vk_connector::push::run(&tally, &pc).await.is_err());
    t.with(|m| m.lose_import_reply = false);
    assert_eq!(t.with(|m| m.vouchers.len()), 2, "Tally did save it");
    let (_, list) = h.get(&format!("/w/{ws}/tally/pushes"), &token).await;
    assert_eq!(list["pushes"][0]["status"], "sent");
    // Not handed back straight away (the answer may still be on its way)...
    assert_eq!(vk_connector::push::run(&tally, &pc).await.unwrap(), 0);
    // ...but after the wait it is, marked as a retry.
    let id = p["id"].as_str().unwrap().to_string();
    h.state
        .0
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE tally_push SET sent_at = sent_at - 600000 WHERE id = ?1",
                [&id],
            )
            .map_err(vk_store::Error::from)
        })
        .unwrap();
    let jobs = pc.pushes().await.unwrap();
    assert!(jobs.len() == 1 && jobs[0].retry);
    assert_eq!(vk_connector::push::run(&tally, &pc).await.unwrap(), 1);
    assert_eq!(t.with(|m| m.vouchers.len()), 2, "still only once in Tally");
    let (_, list) = h.get(&format!("/w/{ws}/tally/pushes"), &token).await;
    assert_eq!(list["pushes"][0]["status"], "created");

    // The same entry cannot be queued twice while it is live.
    let mut again = draft(1, "Ganesh Agencies");
    again["entry_type"] = json!("receipt");
    again["entry_id"] = json!("r-1");
    let (st, _) = h
        .post(
            &format!("/w/{ws}/tally/pushes"),
            Some(&token),
            again.clone(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = h
        .post(&format!("/w/{ws}/tally/pushes"), Some(&token), again)
        .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (_, a) = h.get(&format!("/w/{ws}/audit"), &token).await;
    let text = a.to_string();
    assert!(
        text.contains("tally.push_requested")
            && text.contains("tally.push_created")
            && text.contains("tally.push_refused")
    );
    assert!(h.state.0.store.read(vk_store::audit::verify).unwrap() > 0);
}
