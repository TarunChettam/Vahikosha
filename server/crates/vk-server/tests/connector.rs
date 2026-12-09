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
                "UPDATE tally_link SET last_attempt_at = ?1, last_success_at = ?1, last_full_at = ?1",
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

fn open_three() -> Hello {
    let co = |name: &str, guid: &str| vk_tally::wire::OpenCompany {
        name: name.into(),
        guid: guid.into(),
        books_from: Some("2025-04-01".into()),
        last_voucher_date: None,
    };
    Hello {
        tally: TallyState {
            reachable: true,
            product: Some("prime".into()),
            companies: vec![
                co("Chittam Enterprises - 2025", "g-chittam"),
                co("Chittam Traders", "g-traders"),
                co("Cash", "g-cash"),
            ],
            ..Default::default()
        },
        ..hello()
    }
}

#[tokio::test]
async fn one_pc_link_feeds_every_ticked_company() {
    let (h, ws, token, base) = owner().await;
    let reply = Server::new(&base).unwrap().link(&link_req(&code(&h, &ws, &token).await)).await.unwrap();
    let pc = Server::new(&base).unwrap().with_credentials(&reply.connector_id, &reply.secret);
    let first = pc.hello(&open_three()).await.unwrap();
    assert_eq!(first.businesses.len(), 1, "only its own business so far");

    // The Tally page lists every company open on the PC, none synced yet.
    let (st, v) = h.get(&format!("/w/{ws}/tally/companies"), &token).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["pc"]["name"], "TALLY-PC");
    assert_eq!(v["open"].as_array().unwrap().len(), 3);
    assert!(v["open"].as_array().unwrap().iter().all(|o| o["business_id"].is_null()));

    // A company that is not open in Tally is refused.
    let (st, v) = h
        .post(&format!("/w/{ws}/tally/companies"), Some(&token),
            json!({ "picks": [{ "name": "Old Books", "guid": "g-old" }] }))
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");

    // Tick all three: the first into this business, the others into new businesses.
    let (st, v) = h
        .post(&format!("/w/{ws}/tally/companies"), Some(&token), json!({ "picks": [
            { "name": "Chittam Enterprises - 2025", "guid": "g-chittam", "business_id": ws },
            { "name": "Chittam Traders", "guid": "g-traders" },
            { "name": "Cash", "guid": "g-cash", "new_name": "Cash Book" },
        ] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let r = v["results"].as_array().unwrap();
    assert_eq!(r[1]["business_name"], "Chittam Traders");
    assert_eq!(r[1]["created"], true);
    assert_eq!(r[2]["business_name"], "Cash Book");
    let traders = r[1]["business_id"].as_str().unwrap().to_string();
    let cash = r[2]["business_id"].as_str().unwrap().to_string();

    // The same link now gets orders for all three, nothing to join, no new code.
    let o = pc.hello(&open_three()).await.unwrap();
    assert!(o.join.is_empty());
    let mut got: Vec<(String, String)> = o
        .businesses
        .iter()
        .map(|b| (b.workspace_id.clone(), b.orders.company.as_ref().unwrap().name.clone()))
        .collect();
    got.sort();
    let mut want = vec![
        (ws.clone(), "Chittam Enterprises - 2025".to_string()),
        (traders.clone(), "Chittam Traders".to_string()),
        (cash.clone(), "Cash".to_string()),
    ];
    want.sort();
    assert_eq!(got, want);
    assert!(o.businesses.iter().all(|b| b.orders.sync_due), "never synced: all due");
    // Calls name their business; one the link does not feed is refused.
    assert!(pc.for_business(&traders).pushes().await.unwrap().is_empty());
    let err = pc.for_business("not-a-business").pushes().await.unwrap_err();
    assert!(err.to_string().contains("no longer syncs") || format!("{err:?}").contains("business_not_served"), "{err:?}");
    // Each business shows the PC on its own Tally page.
    let (_, v) = h.get(&format!("/w/{cash}/tally"), &token).await;
    assert_eq!(v["connector"]["pc_name"], "TALLY-PC", "{v}");
    assert_eq!(v["connector"]["home"], false);

    let (_, v) = h.get(&format!("/w/{ws}/tally/companies"), &token).await;
    let by: Vec<_> = v["open"].as_array().unwrap().iter().map(|o| o["business_id"].as_str().unwrap().to_string()).collect();
    assert_eq!(by, vec![ws.clone(), traders.clone(), cash.clone()]);
    assert!(v["businesses"].as_array().unwrap().iter().all(|b| b["same_pc"] == true && b["not_reached"] == false), "{v}");

    // Cash closed in Tally: that business shows "not reached"; the others go on.
    let mut two = open_three();
    two.tally.companies.retain(|c| c.name != "Cash");
    pc.hello(&two).await.unwrap();
    let (_, v) = h.get(&format!("/w/{ws}/tally/companies"), &token).await;
    let nr: Vec<_> = v["businesses"].as_array().unwrap().iter().filter(|b| b["not_reached"] == true).map(|b| b["name"].clone()).collect();
    assert_eq!(nr, vec![json!("Cash Book")]);

    // One Tally company feeds one business.
    let (st, v) = h
        .post(&format!("/w/{traders}/tally/companies"), Some(&token),
            json!({ "picks": [{ "name": "Chittam Traders", "guid": "g-traders", "business_id": cash }] }))
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");

    // Unlinking from a business the PC was not linked from stops only that business.
    let (st, v) = h.call(Method::DELETE, &format!("/w/{traders}/tally/connector"), Some(&token), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(pc.hello(&open_three()).await.unwrap().businesses.len(), 2);
    // Unlinking from its own business stops the PC link for all.
    let (st, v) = h.call(Method::DELETE, &format!("/w/{ws}/tally/connector"), Some(&token), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(pc.hello(&open_three()).await.unwrap_err().is_unlinked());
    let (_, v) = h.get(&format!("/w/{cash}/tally"), &token).await;
    assert!(v["connector"].is_null(), "{v}");
}

#[tokio::test]
async fn a_new_financial_year_company_takes_over_by_itself() {
    let (h, ws, token, base) = owner().await;
    let reply = Server::new(&base).unwrap().link(&link_req(&code(&h, &ws, &token).await)).await.unwrap();
    let pc = Server::new(&base).unwrap().with_credentials(&reply.connector_id, &reply.secret);
    let co = |name: &str, guid: &str, last: Option<&str>| vk_tally::wire::OpenCompany {
        name: name.into(),
        guid: guid.into(),
        books_from: None,
        last_voucher_date: last.map(str::to_string),
    };
    let with = |list: Vec<vk_tally::wire::OpenCompany>| Hello {
        tally: TallyState { reachable: true, product: Some("prime".into()), companies: list, ..Default::default() },
        ..hello()
    };
    pc.hello(&with(vec![co("Chittam Enterprises - 2025", "g-25", Some("2026-03-31"))])).await.unwrap();
    let (st, v) = h
        .post(&format!("/w/{ws}/tally/companies"), Some(&token),
            json!({ "picks": [{ "name": "Chittam Enterprises - 2025", "guid": "g-25", "business_id": ws }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // The 2026 company is open but still empty: nothing moves.
    let o = pc
        .hello(&with(vec![co("Chittam Enterprises - 2025", "g-25", Some("2026-03-31")), co("Chittam Enterprises - 2026", "g-26", None)]))
        .await
        .unwrap();
    assert_eq!(o.company.unwrap().name, "Chittam Enterprises - 2025");
    // Another name with a later year is not the same company.
    let o = pc
        .hello(&with(vec![co("Chittam Enterprises - 2025", "g-25", Some("2026-03-31")), co("Other Traders - 2026", "g-o", Some("2026-04-02"))]))
        .await
        .unwrap();
    assert_eq!(o.company.unwrap().name, "Chittam Enterprises - 2025");
    // Once 2026 has entries, the business moves to it by itself and reads it from the start.
    let o = pc
        .hello(&with(vec![co("Chittam Enterprises - 2025", "g-25", Some("2026-03-31")), co("Chittam Enterprises - 2026", "g-26", Some("2026-04-02"))]))
        .await
        .unwrap();
    let c = o.company.unwrap();
    assert_eq!((c.name.as_str(), c.guid.as_deref()), ("Chittam Enterprises - 2026", Some("g-26")));
    assert!(o.never_synced && o.full_due);
    let (_, v) = h.get(&format!("/w/{ws}/tally"), &token).await;
    assert_eq!(v["link"]["year_switched_from"], "Chittam Enterprises - 2025", "{v}");
    assert!(v["link"]["year_switched_at"].is_i64());
}

#[tokio::test]
async fn links_of_the_same_pc_merge_into_one_and_old_secrets_keep_working() {
    let (h, ws, token, base) = owner().await;
    // The old way: a second business linked to the same PC with its own code.
    let (st, v) = h.post("/workspaces", Some(&token), json!({ "name": "Cash" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let ws2 = v["id"].as_str().unwrap().to_string();
    let a = Server::new(&base).unwrap().link(&link_req(&code(&h, &ws, &token).await)).await.unwrap();
    let b = Server::new(&base).unwrap().link(&link_req(&code(&h, &ws2, &token).await)).await.unwrap();
    for (w, name, guid) in [(&ws, "Chittam Enterprises - 2025", "g-chittam"), (&ws2, "Cash", "g-cash")] {
        let (st, v) = h
            .call(Method::PUT, &format!("/w/{w}/tally/settings"), Some(&token), Some(json!({ "company_name": name, "company_guid": guid })))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    // The upgrade step merges them (run again: nothing changes the second time).
    for _ in 0..2 {
        h.state.0.store.write(|tx| tx.execute_batch(vk_store::migrate::MERGE_PC_LINKS_SQL).map_err(vk_store::Error::from)).unwrap();
    }
    let pa = Server::new(&base).unwrap().with_credentials(&a.connector_id, &a.secret);
    let pb = Server::new(&base).unwrap().with_credentials(&b.connector_id, &b.secret);
    let oa = pa.hello(&open_three()).await.unwrap();
    assert_eq!(oa.businesses.len(), 2, "the first link feeds both businesses");
    // The second link's secret still works: on its own it acts for its own business, as before.
    let ob = pb.hello(&open_three()).await.unwrap();
    assert_eq!(ob.company.unwrap().name, "Cash");
    assert_eq!(ob.businesses.len(), 2);
    let (_, v) = h.get(&format!("/w/{ws2}/tally"), &token).await;
    assert_eq!(v["connector"]["id"], a.connector_id.as_str(), "{v}");
}

#[tokio::test]
async fn the_running_connector_syncs_ticked_companies_and_skips_a_closed_one() {
    let (h, ws, token, base) = owner().await;
    let tally = FakeTally::start(Flavor::Prime).await;
    let dir = tempfile::tempdir().unwrap();
    let shared = vk_connector::agent::Shared::new(vk_connector::config::Store::new(dir.path(), true), None);
    shared
        .set_tally(vk_connector::config::TallyAddress { host: "127.0.0.1".into(), port: tally.port })
        .unwrap();
    shared.link(&base, &code(&h, &ws, &token).await).await.unwrap();
    // This business keeps a company that is not open in Tally (it gets skipped).
    let (st, v) = h
        .call(Method::PUT, &format!("/w/{ws}/tally/settings"), Some(&token), Some(json!({ "company_name": "Closed Books", "company_guid": "g-closed" })))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let agent = tokio::spawn(vk_connector::agent::run(shared.clone()));

    let start = Instant::now();
    loop {
        let (_, v) = h.get(&format!("/w/{ws}/tally/companies"), &token).await;
        if v["open"].as_array().is_some_and(|a| a.len() == 1) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no companies reported: {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (st, v) = h
        .post(&format!("/w/{ws}/tally/companies"), Some(&token),
            json!({ "picks": [{ "name": "Demo Traders", "guid": "co-guid-1", "new_name": "Demo Traders Books" }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let new_ws = v["results"][0]["business_id"].as_str().unwrap().to_string();

    // The one loop syncs the ticked company into its business; no second link is made.
    let start = Instant::now();
    loop {
        let (_, v) = h.get(&format!("/w/{new_ws}/tally/runs"), &token).await;
        if v["runs"].as_array().is_some_and(|r| r.iter().any(|x| x["status"] == "ok")) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no sync for the ticked company: {v}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(shared.store.load().unwrap().links.len(), 1);
    // The closed company was skipped, and the page says so.
    let st = shared.snapshot();
    let home = st.links.iter().find(|l| l.workspace_id == ws).unwrap();
    assert_eq!(home.state, "skipped", "{home:?}");
    let (_, v) = h.get(&format!("/w/{ws}/tally/companies"), &token).await;
    let me = v["businesses"].as_array().unwrap().iter().find(|b| b["id"] == ws.as_str()).unwrap().clone();
    assert_eq!(me["not_reached"], true, "{v}");
    agent.abort();
}

#[tokio::test]
#[ignore = "serves a demo on port 8480 for screenshots"]
async fn demo_tally_companies_for_screenshots() {
    let (h, ws, token, base) = owner().await;
    let (_, w) = h.get(&format!("/w/{ws}"), &token).await;
    h.call(
        Method::PATCH,
        &format!("/w/{ws}"),
        Some(&token),
        Some(json!({ "name": "Chittam Enterprises", "version": w["version"] })),
    )
    .await;
    let reply = Server::new(&base)
        .unwrap()
        .link(&link_req(&code(&h, &ws, &token).await))
        .await
        .unwrap();
    let pc = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    let mut four = open_three();
    four.tally.companies.push(vk_tally::wire::OpenCompany {
        name: "Chittam Enterprises - 2024".into(),
        guid: "g-2024".into(),
        books_from: Some("2024-04-01".into()),
        last_voucher_date: None,
    });
    pc.hello(&four).await.unwrap();
    let (st, v) = h
        .call(Method::PUT, &format!("/w/{ws}/tally/settings"), Some(&token),
            Some(json!({ "company_name": "Chittam Enterprises - 2025", "company_guid": "g-chittam" })))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    tokio::spawn(async move {
        loop {
            let _ = pc.hello(&four).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    let app = vk_server::api::router(h.state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:8480")
        .await
        .expect("port 8480 is free");
    let out = std::env::var("VK_SCREENS_OUT").unwrap_or_else(|_| "screens-env.json".into());
    let (_, me) = h.get("/me", &token).await;
    std::fs::write(
        &out,
        json!({ "ws": ws, "owner": token, "device_id": me["device_id"] }).to_string(),
    )
    .unwrap();
    let serve = axum::serve(
        l,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    );
    let _ = tokio::time::timeout(Duration::from_secs(1200), serve).await;
}
