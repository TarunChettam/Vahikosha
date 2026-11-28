//! Speed check with a big company (not part of the normal run):
//!   cargo test -p vk-server --release --test speed -- --ignored --nocapture
//! 3,000 ledgers, 5,000 stock items, 100,000 vouchers over two years (about 400,000 lines).

mod common;

use std::time::{Duration, Instant};

use common::fake_tally::{FakeTally, Flavor, Item, line};
use common::*;
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn a_big_company_syncs_in_reasonable_time() {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (token, _) = h.owner_full_token(&dev).await;
    let (_, phone) = h
        .phone_user(&token, &ws, "ravi", "Ravi Sales", "salesperson")
        .await;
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
    h.post(
        &format!("/w/{ws}/tally/test"),
        Some(&token),
        json!({ "host": "127.0.0.1", "port": t.port }),
    )
    .await;
    h.call(axum::http::Method::PUT, &format!("/w/{ws}/tally/settings"), Some(&token), Some(json!({
        "host": "127.0.0.1", "port": t.port, "company_name": "Demo Traders", "company_guid": "co-guid-1", "interval_s": 300,
    }))).await;

    let started = Instant::now();
    let (_, v) = h
        .post(&format!("/w/{ws}/tally/sync"), Some(&token), json!({}))
        .await;
    let run_id = v["run_id"].as_str().unwrap().to_string();
    let run = loop {
        let (_, r) = h.get(&format!("/w/{ws}/tally/runs"), &token).await;
        if let Some(run) = r["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == run_id.as_str())
            && run["status"] != "running"
        {
            break run.clone();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            started.elapsed() < Duration::from_secs(1800),
            "first sync took too long"
        );
    };
    let first = started.elapsed();
    assert_eq!(run["status"], "ok", "{run}");
    assert_eq!(run["counts"]["vouchers"], vouchers as u64);
    println!("first sync: {first:?} ({run})");

    // A quick sync with nothing changed.
    let started = Instant::now();
    let (_, v) = h
        .post(&format!("/w/{ws}/tally/sync"), Some(&token), json!({}))
        .await;
    let id2 = v["run_id"].as_str().unwrap().to_string();
    loop {
        let (_, r) = h.get(&format!("/w/{ws}/tally/runs"), &token).await;
        if r["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == id2.as_str() && x["status"] != "running")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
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

    // A phone's first download of parties and stock.
    let t0 = Instant::now();
    let (mut cursor, mut rows) = (0i64, 0usize);
    loop {
        let (_, p) = h
            .get(
                &format!("/w/{ws}/sync/pull?cursor={cursor}&limit=500"),
                &phone,
            )
            .await;
        rows += p["changes"].as_array().unwrap().len();
        cursor = p["cursor"].as_i64().unwrap();
        if p["more"] != true {
            break;
        }
    }
    println!("phone first download: {rows} records in {:?}", t0.elapsed());
    assert!(rows >= ledgers + items);
}
