//! Speed check with a big company (not part of the normal run):
//!   cargo test -p vk-server --release --test speed -- --ignored --nocapture
//! 3,000 ledgers, 5,000 stock items, 100,000 vouchers over two years (about 400,000 lines).

mod common;

use std::time::{Duration, Instant};

use common::fake_tally::{FakeTally, Flavor, Item, line};
use common::*;
use serde_json::json;
use vk_connector::server::Server;
use vk_tally::TallyClient;
use vk_tally::wire::{Hello, LinkRequest, TallyState};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn a_big_company_syncs_in_reasonable_time() {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (token, _) = h.owner_full_token(&dev).await;
    let t = FakeTally::start(Flavor::Prime).await;
    let (ledgers, items, vouchers) = (3_000usize, 5_000usize, 100_000usize);
    let built = Instant::now();
    t.with(|m| {
        m.add_master("GROUP", "Sundry Debtors", "&#4; Primary");
        m.add_master("GROUP", "Sales Accounts", "&#4; Primary");
        for r in 0..10 {
            m.add_master("GROUP", &format!("Region {r}"), "Sundry Debtors");
        }
        m.add_master("UNIT", "Nos", "");
        m.add_master("GODOWN", "Main Location", "");
        m.add_master("VOUCHERTYPE", "Sales", "");
        m.add_master("STOCKGROUP", "Goods", "");
        for i in 0..items {
            m.add_master("STOCKITEM", &format!("Item {i:05}"), "Goods")
                .closing = format!("-{}.00", 100 + i);
        }
        for i in 0..ledgers {
            m.add_master(
                "LEDGER",
                &format!("Customer {i:05}"),
                &format!("Region {}", i % 10),
            )
            .closing = format!("-{}.00", 1000 + i);
        }
        m.add_master("LEDGER", "Sales", "Sales Accounts");
        for v in 0..vouchers {
            let month = v % 24;
            let (y, mo) = (2024 + (3 + month) / 12, (3 + month) % 12 + 1);
            let day = 1 + v % 28;
            let party = format!("Customer {:05}", v % ledgers);
            let amt = format!("{}.00", 1000 + v % 9000);
            let num = format!("S-{v}");
            m.add_voucher(
                &format!("{y}-{mo:02}-{day:02}"),
                "Sales",
                &num,
                Some(&party),
                vec![
                    line(&party, &format!("-{amt}"), Some((&num, "New Ref"))),
                    line("Sales", &amt, None),
                ],
                vec![Item {
                    item: format!("Item {:05}", v % items),
                    qty: "2 Nos".into(),
                    rate: "500.00/Nos".into(),
                    amount: amt.clone(),
                    sales_ledger: "Sales".into(),
                }],
            );
        }
    });
    println!("built the stand-in company in {:?}", built.elapsed());

    // Link the connector over real HTTP, as on the Tally PC.
    let base = h.serve().await;
    let (_, code) = h
        .post(
            &format!("/w/{ws}/tally/connector/code"),
            Some(&token),
            json!({}),
        )
        .await;
    let reply = Server::new(&base)
        .unwrap()
        .link(&LinkRequest {
            code: code["code"].as_str().unwrap().into(),
            pc_name: "TALLY-PC".into(),
            version: "0.1.0".into(),
            os: "test".into(),
        })
        .await
        .unwrap();
    let pc = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    h.call(
        axum::http::Method::PUT,
        &format!("/w/{ws}/tally/settings"),
        Some(&token),
        Some(json!({
            "company_name": "Demo Traders", "company_guid": "co-guid-1", "interval_s": 300,
        })),
    )
    .await;
    let tally = TallyClient::new("127.0.0.1", t.port, Duration::from_secs(600)).unwrap();
    let hello = Hello {
        version: "0.1.0".into(),
        os: "test".into(),
        pc_name: "TALLY-PC".into(),
        tally: TallyState::default(),
    };

    let started = Instant::now();
    let orders = pc.hello(&hello).await.unwrap();
    let out = vk_connector::sync::run(&tally, &pc, &orders).await.unwrap();
    let first = started.elapsed();
    let (_, r) = h.get(&format!("/w/{ws}/tally/runs"), &token).await;
    let run = r["runs"][0].clone();
    assert_eq!(run["status"], "ok", "{run}");
    assert_eq!(out.vouchers, vouchers);
    println!("first sync: {first:?} ({run})");

    // A quick sync with nothing changed.
    h.post(&format!("/w/{ws}/tally/sync"), Some(&token), json!({}))
        .await;
    let started = Instant::now();
    let orders = pc.hello(&hello).await.unwrap();
    vk_connector::sync::run(&tally, &pc, &orders).await.unwrap();
    println!("quick sync, nothing changed: {:?}", started.elapsed());

    // Screens: each page answer should be quick even with this much data.
    for path in [
        "/tally/summary".to_string(),
        "/tally/ledgers?q=customer%2001&limit=50".into(),
        "/tally/vouchers?limit=50".into(),
        "/tally/vouchers?q=S-99999&limit=50".into(),
        "/tally/outstanding?limit=50".into(),
        "/tally/stock-items?limit=50".into(),
    ] {
        let t0 = Instant::now();
        let (st, _) = h.get(&format!("/w/{ws}{path}"), &token).await;
        let took = t0.elapsed();
        println!("GET {path}: {took:?}");
        assert!(st.is_success());
        assert!(took < Duration::from_secs(2), "{path} took {took:?}");
    }
}
