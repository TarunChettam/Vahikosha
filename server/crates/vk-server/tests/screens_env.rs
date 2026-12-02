//! A demo business for screenshots of the web app (not part of the normal test run).
//! Run: cargo test -p vk-server --test screens_env -- --ignored --nocapture
//! It serves the API on 127.0.0.1:8480 (where `npm run dev` sends its calls) for 20 minutes
//! and writes the sign-in tokens to $VK_SCREENS_OUT (default ./screens-env.json).
//! Every name and number here is made up.

mod common;

use axum::http::StatusCode;
use common::books_env::{Books, days_ago};
use common::fake_tally::line;
use serde_json::json;

#[tokio::test]
#[ignore]
async fn demo_business_for_screenshots() {
    let b = Books::new().await;
    let more = [
        ("Sri Durga Hardware", "Sundry Debtors", 120, "48500.00"),
        ("Kaveri Paints", "Mysuru Dealers", 75, "36200.00"),
        ("Nandi Electricals", "Sundry Debtors", 50, "22750.00"),
        ("Hampi Tiles", "Sundry Debtors", 20, "15400.00"),
        ("Chamundi Traders", "Mysuru Dealers", 5, "9800.00"),
    ];
    b.tally.with(|m| {
        for (name, group, age, amt) in more {
            m.add_master("LEDGER", name, group).closing = format!("-{amt}");
            let d = days_ago(age);
            let bill = format!("S-{}", 100 + age);
            m.add_voucher(&d, "Sales", &bill, Some(name),
                vec![line(name, &format!("-{amt}"), Some((&bill, "New Ref"))), line("Sales", amt, None)], vec![]);
        }
        // Receipts over the last month, for the collections chart.
        for (i, (age, amt)) in [(28, "6000.00"), (21, "12500.00"), (14, "4000.00"), (9, "8000.00"), (6, "9000.00"), (3, "5200.00"), (1, "7300.00")].iter().enumerate() {
            let name = more[i % more.len()].0;
            let d = days_ago(*age);
            let no = format!("R-{}", i + 1);
            m.add_voucher(&d, "Receipt", &no, Some(name),
                vec![line(name, amt, Some((&format!("S-{}", 100 + more[i % more.len()].2), "Agst Ref"))), line("Cash", &format!("-{amt}"), None)], vec![]);
        }
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");

    let (ravi, ravi_t) = b.member("ravi", "Ravi Kumar", "collection_executive").await;
    let (_, g) = b.post("/party-groups", &b.owner, json!({ "name": "Key accounts" })).await;
    let (_, t) = b.post("/territories", &b.owner, json!({ "name": "Mysuru North" })).await;
    for name in ["Ganesh Agencies", "Kaveri Paints", "Chamundi Traders"] {
        let p = b.party(name).await;
        let (st, v) = b
            .patch(&format!("/parties/{}", p["id"].as_str().unwrap()), &b.owner,
                json!({ "version": p["version"], "collector_id": ravi, "group_id": g["id"], "territory_id": t["id"] }))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let ganesh = b.party("Ganesh Agencies").await;
    let gid = ganesh["id"].as_str().unwrap();
    b.post(&format!("/parties/{gid}/contacts"), &b.owner, json!({ "name": "Prakash G", "designation": "Proprietor", "mobile": "9845012345", "is_primary": true })).await;
    let today = common::books_env::today();
    for body in [
        json!({ "party_id": gid, "kind": "promise", "promise_paise": 2_000_000, "promise_date": today, "note": "Will pay by cheque" }),
        json!({ "party_id": gid, "kind": "call", "note": "Asked for the statement of S-1", "next_date": today }),
        json!({ "party_id": b.party("Kaveri Paints").await["id"], "kind": "dispute", "bill": "S-175", "note": "Says 2 tins were damaged" }),
        json!({ "party_id": b.party("Sri Durga Hardware").await["id"], "kind": "promise", "promise_paise": 1_000_000, "promise_date": days_ago(3) }),
    ] {
        let (st, v) = b.post("/follow-ups", &b.owner, body).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    let app = vk_server::api::router(b.h.state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:8480").await.expect("port 8480 is free");
    let out = std::env::var("VK_SCREENS_OUT").unwrap_or_else(|_| "screens-env.json".into());
    std::fs::write(&out, json!({ "ws": b.ws, "owner": b.owner, "collector": ravi_t, "party": gid }).to_string()).unwrap();
    println!("serving on 127.0.0.1:8480, tokens in {out}");
    let serve = axum::serve(l, app.into_make_service_with_connect_info::<std::net::SocketAddr>());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1200), serve).await;
}
