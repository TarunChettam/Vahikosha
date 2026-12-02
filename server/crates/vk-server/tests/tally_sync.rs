//! The Tally connector end to end, over real HTTP, against a stand-in Tally: linking with a
//! one-time code, first sync, quick syncs that fetch only changes, renames, deletions found by
//! the full check, Tally being down, and the wrong company. Both TallyPrime and Tally.ERP 9.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::fake_tally::{FakeTally, Flavor, Item, line};
use common::*;
use serde_json::{Value, json};
use vk_connector::config::TallyAddress;
use vk_connector::server::Server;
use vk_tally::TallyClient;
use vk_tally::wire::{Hello, LinkRequest, Orders};

async fn ready(flavor: Flavor) -> (Harness, String, String, FakeTally) {
    let h = Harness::new();
    let mut dev = Device::new();
    let s = h.setup(&mut dev).await;
    let ws = s["workspace_id"].as_str().unwrap().to_string();
    let (token, _) = h.owner_full_token(&dev).await;
    let t = FakeTally::start(flavor).await;
    t.with(|m| {
        m.add_master("GROUP", "Sundry Debtors", "&#4; Primary");
        m.add_master("GROUP", "Sales Accounts", "&#4; Primary");
        m.add_master("UNIT", "Nos", "");
        m.add_master("GODOWN", "Main Location", "");
        m.add_master("VOUCHERTYPE", "Sales", "");
        m.add_master("VOUCHERTYPE", "Receipt", "");
        m.add_master("STOCKGROUP", "Fans", "");
        let it = m.add_master("STOCKITEM", "Ceiling Fan", "Fans");
        it.closing = "-17000.00".into();
        let g = m.add_master("LEDGER", "Ganesh Agencies", "Sundry Debtors");
        g.closing = "-59000.00".into();
        g.gstin = Some("29ABCDE1234F1Z5".into());
        g.opening_bill = Some(("OB/1".into(), "2024-03-20".into(), "-5000.00".into()));
        m.add_master("LEDGER", "Lakshmi Stores", "Sundry Debtors")
            .closing = "-11800.00".into();
        m.add_master("LEDGER", "Sales", "Sales Accounts");
        m.add_master("LEDGER", "Cash", "Cash-in-Hand");
        m.add_voucher(
            "2024-11-05",
            "Sales",
            "S-1",
            Some("Ganesh Agencies"),
            vec![
                line("Ganesh Agencies", "-54000.00", Some(("S-1", "New Ref"))),
                line("Sales", "54000.00", None),
            ],
            vec![Item {
                item: "Ceiling Fan".into(),
                qty: "20 Nos".into(),
                rate: "2700.00/Nos".into(),
                amount: "54000.00".into(),
                sales_ledger: "Sales".into(),
            }],
        );
        m.add_voucher(
            "2024-12-01",
            "Sales",
            "S-2",
            Some("Lakshmi Stores"),
            vec![
                line("Lakshmi Stores", "-11800.00", Some(("S-2", "New Ref"))),
                line("Sales", "11800.00", None),
            ],
            vec![],
        );
    });
    (h, ws, token, t)
}

/// The Tally connector as it runs on the Tally PC, pointed at this test server and fake Tally.
struct Pc {
    server: Server,
    tally: TallyClient,
    addr: TallyAddress,
}

impl Pc {
    /// Report in, like the connector's loop does, and get the server's orders.
    async fn hello(&self) -> Orders {
        let ts = vk_connector::agent::probe(&self.addr).await;
        self.server
            .hello(&Hello {
                version: "0.1.0".into(),
                os: "test".into(),
                pc_name: "TALLY-PC".into(),
                tally: ts,
            })
            .await
            .unwrap()
    }
}

/// Link the connector with a one-time code and choose the company, as the Owner would.
async fn connect(h: &Harness, ws: &str, token: &str, t: &FakeTally) -> Pc {
    let base = h.serve().await;
    let (st, code) = h
        .post(
            &format!("/w/{ws}/tally/connector/code"),
            Some(token),
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{code}");
    let reply = Server::new(&base)
        .unwrap()
        .link(&LinkRequest {
            code: code["code"].as_str().unwrap().to_string(),
            pc_name: "TALLY-PC".into(),
            version: "0.1.0".into(),
            os: "test".into(),
        })
        .await
        .unwrap();
    let server = Server::new(&base)
        .unwrap()
        .with_credentials(&reply.connector_id, &reply.secret);
    let addr = TallyAddress {
        host: "127.0.0.1".into(),
        port: t.port,
    };
    let pc = Pc {
        server,
        tally: TallyClient::new("127.0.0.1", t.port, Duration::from_secs(30)).unwrap(),
        addr,
    };
    // Before a company is chosen the connector only reports what Tally has open.
    let o = pc.hello().await;
    assert!(o.company.is_none() && !o.sync_due);
    let (_, s) = h.get(&format!("/w/{ws}/tally"), token).await;
    assert_eq!(
        s["connector"]["tally"]["companies"][0]["name"], "Demo Traders",
        "{s}"
    );
    assert_eq!(s["connector"]["online"], true);
    let (st, v) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/settings"),
            Some(token),
            Some(json!({
                "company_name": "Demo Traders", "company_guid": "co-guid-1", "interval_s": 300,
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    pc
}

fn pending(out: &Value, ledger: &str, bill: &str) -> Option<i64> {
    out["bills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["ledger"] == ledger && b["bill"] == bill)
        .and_then(|b| b["pending_paise"].as_i64())
}

async fn latest_run(h: &Harness, ws: &str, token: &str) -> Value {
    let (_, r) = h.get(&format!("/w/{ws}/tally/runs"), token).await;
    r["runs"][0].clone()
}

/// Press "Sync now" in the web app, then let the connector do what the server orders.
async fn sync(h: &Harness, ws: &str, token: &str, pc: &Pc, full: bool) -> Value {
    let (st, v) = h
        .post(
            &format!("/w/{ws}/tally/sync"),
            Some(token),
            json!({ "full": full }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let orders = pc.hello().await;
    assert!(orders.sync_due, "Sync now makes a sync due");
    match vk_connector::sync::run(&pc.tally, &pc.server, &orders).await {
        Ok(out) => {
            let run = latest_run(h, ws, token).await;
            assert_eq!(run["id"], out.run_id);
            run
        }
        Err(e) => {
            json!({ "status": "not_started", "error_code": e.code(), "error": e.to_string() })
        }
    }
}

#[tokio::test]
async fn first_sync_then_quick_syncs_fetch_only_changes() {
    let (h, ws, token, t) = ready(Flavor::Prime).await;
    let (_, s) = h.get(&format!("/w/{ws}/tally"), &token).await;
    assert_eq!(s["freshness"]["state"], "never");
    let (st, _) = h
        .post(&format!("/w/{ws}/tally/sync"), Some(&token), json!({}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "not set up yet");

    let pc = connect(&h, &ws, &token, &t).await;
    let (_, s) = h.get(&format!("/w/{ws}/tally"), &token).await;
    assert_eq!(s["connector"]["tally"]["product"], "tally_prime");

    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["status"], "ok", "{run}");
    assert_eq!(run["kind"], "first");
    assert_eq!(run["counts"]["ledgers"], 4);
    assert_eq!(run["counts"]["vouchers"], 2);

    let (_, s) = h.get(&format!("/w/{ws}/tally/summary"), &token).await;
    assert_eq!(s["ledgers"], 4);
    assert_eq!(s["stock_items"], 1);
    assert_eq!(s["vouchers"], 2);
    assert_eq!(s["debtors_closing_paise"], -7_080_000);
    assert_eq!(s["freshness"]["state"], "live");

    let (_, l) = h
        .get(&format!("/w/{ws}/tally/ledgers?q=ganesh"), &token)
        .await;
    assert_eq!(l["total"], 1);
    assert_eq!(l["ledgers"][0]["gstin"], "29ABCDE1234F1Z5");
    let (_, o) = h.get(&format!("/w/{ws}/tally/outstanding"), &token).await;
    assert_eq!(pending(&o, "Ganesh Agencies", "S-1"), Some(-5_400_000));
    assert_eq!(pending(&o, "Ganesh Agencies", "OB/1"), Some(-500_000));
    assert_eq!(o["receivable_paise"], 5_400_000 + 500_000 + 1_180_000);
    let s1 = o["bills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bill"] == "S-1")
        .unwrap();
    assert_eq!(s1["due_date"], "2024-12-05");

    // Nothing changed in Tally: the check-in and the quick sync each ask only for the company
    // list, nothing else.
    t.take_requests();
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["kind"], "quick");
    let reqs = t.take_requests();
    assert_eq!(reqs.len(), 2, "only the company list: {reqs:?}");
    assert!(reqs.iter().all(|r| r.contains("<ID>VkCompanies</ID>")));

    // Changes in Tally: a receipt against S-1, a ledger renamed, and S-2 edited.
    let s2 = t.with(|m| {
        m.add_voucher(
            "2024-12-10",
            "Receipt",
            "R-1",
            None,
            vec![
                line("Ganesh Agencies", "20000.00", Some(("S-1", "Agst Ref"))),
                line("Cash", "-20000.00", None),
            ],
            vec![],
        );
        m.rename("Lakshmi Stores", "Lakshmi Stores (Tumakuru)");
        let g = m
            .vouchers
            .iter()
            .find(|v| v.number == "S-2")
            .unwrap()
            .guid
            .clone();
        let v = m.voucher(&g);
        v.lines = vec![
            line(
                "Lakshmi Stores (Tumakuru)",
                "-12000.00",
                Some(("S-2", "New Ref")),
            ),
            line("Sales", "12000.00", None),
        ];
        g
    });
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["status"], "ok", "{run}");
    assert_eq!(
        run["counts"]["vouchers"], 2,
        "the new receipt and the edited sale only"
    );
    let reqs = t.take_requests();
    assert!(
        reqs.iter()
            .filter(|r| r.contains("<ID>VkVouchers</ID>"))
            .all(|r| r.contains("$ALTERID &gt;"))
    );

    let (_, o) = h.get(&format!("/w/{ws}/tally/outstanding"), &token).await;
    assert_eq!(pending(&o, "Ganesh Agencies", "S-1"), Some(-3_400_000));
    assert_eq!(
        pending(&o, "Lakshmi Stores (Tumakuru)", "S-2"),
        Some(-1_200_000)
    );
    assert_eq!(
        pending(&o, "Lakshmi Stores", "S-2"),
        None,
        "old name gone everywhere"
    );
    let (_, v) = h.get(&format!("/w/{ws}/tally/vouchers/{s2}"), &token).await;
    assert_eq!(v["party"], "Lakshmi Stores (Tumakuru)");
    assert_eq!(v["amount_paise"], 1_200_000);

    // A voucher deleted in Tally: a quick sync cannot see it, the full check does.
    let receipt = t.with(|m| {
        let g = m
            .vouchers
            .iter()
            .find(|v| v.number == "R-1")
            .unwrap()
            .guid
            .clone();
        m.delete_voucher(&g);
        g
    });
    sync(&h, &ws, &token, &pc, false).await;
    let (_, s) = h.get(&format!("/w/{ws}/tally/summary"), &token).await;
    assert_eq!(s["vouchers"], 3);
    let run = sync(&h, &ws, &token, &pc, true).await;
    assert_eq!(run["kind"], "full");
    assert_eq!(run["counts"]["marked_deleted"], 1, "{run}");
    let (_, s) = h.get(&format!("/w/{ws}/tally/summary"), &token).await;
    assert_eq!(
        (s["vouchers"].as_i64(), s["deleted_in_tally"].as_i64()),
        (Some(2), Some(1))
    );
    let (_, v) = h
        .get(&format!("/w/{ws}/tally/vouchers/{receipt}"), &token)
        .await;
    assert_eq!(v["deleted_in_tally"], true, "kept, marked");
    let (_, o) = h.get(&format!("/w/{ws}/tally/outstanding"), &token).await;
    assert_eq!(pending(&o, "Ganesh Agencies", "S-1"), Some(-5_400_000));

    // Tally closed: the connector says so with a plain reason; the data already copied stays.
    t.with(|m| m.down = true);
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["status"], "not_started", "{run}");
    let (_, s) = h.get(&format!("/w/{ws}/tally"), &token).await;
    assert_eq!(s["connector"]["tally"]["reachable"], false);
    assert!(s["connector"]["tally"]["error"].as_str().unwrap().len() > 5);
    assert_eq!(
        s["freshness"]["state"], "live",
        "last good sync was moments ago"
    );
    t.with(|m| m.down = false);
    // Still due, so the connector syncs as soon as Tally is back.
    let o = pc.hello().await;
    assert!(o.sync_due);
    vk_connector::sync::run(&pc.tally, &pc.server, &o)
        .await
        .unwrap();

    // Tally's counters went back (company restored from an older backup): read everything.
    t.with(|m| {
        m.alter = 3;
        for x in &mut m.masters {
            x.alter_id = x.alter_id.min(3);
        }
        for v in &mut m.vouchers {
            v.alter_id = 1;
        }
    });
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["kind"], "first", "{run}");
    assert!(run["counts"]["restarted"].is_string());

    // A different company with the same name: refused, nothing mixed in, reason on screen.
    t.with(|m| m.company_guid = "co-guid-OTHER".into());
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["error_code"], "tally_company_changed", "{run}");
    let (_, s) = h.get(&format!("/w/{ws}/tally"), &token).await;
    assert_eq!(s["link"]["last_error_code"], "tally_company_changed");

    // Switching the business to another company needs an explicit confirmation.
    let body = json!({ "company_name": "Other Co" });
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/settings"),
            Some(&token),
            Some(body.clone()),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let mut confirmed = body;
    confirmed["replace_company"] = json!(true);
    let (st, _) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/settings"),
            Some(&token),
            Some(confirmed),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (_, s) = h.get(&format!("/w/{ws}/tally/summary"), &token).await;
    assert_eq!(s["vouchers"], 0, "old company's copy cleared");
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["error_code"], "tally_company_not_loaded");

    // Every settings change and manual sync is in the audit log, and the chain verifies.
    let (_, a) = h.get(&format!("/w/{ws}/audit"), &token).await;
    let text = a.to_string();
    assert!(text.contains("tally.settings_changed") && text.contains("tally.sync_requested"));
    assert!(
        text.contains("tally.connector_linked") && text.contains("tally.connector_code_created")
    );
    assert!(h.state.0.store.read(vk_store::audit::verify).unwrap() > 0);
}

#[tokio::test]
async fn erp9_replies_give_the_same_copy() {
    let (h, ws, token, t) = ready(Flavor::Erp9).await;
    let pc = connect(&h, &ws, &token, &t).await;
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["status"], "ok", "{run}");
    let (_, s) = h.get(&format!("/w/{ws}/tally"), &token).await;
    assert_eq!(s["link"]["product"], "tally_erp9");
    let (_, o) = h.get(&format!("/w/{ws}/tally/outstanding"), &token).await;
    assert_eq!(pending(&o, "Ganesh Agencies", "S-1"), Some(-5_400_000));
    let (_, l) = h
        .get(&format!("/w/{ws}/tally/ledgers?q=ganesh"), &token)
        .await;
    assert_eq!(l["ledgers"][0]["gstin"], "29ABCDE1234F1Z5");
    // The ERP 9 invoice view puts the sales ledger inside the item; the voucher still balances.
    let (_, list) = h
        .get(&format!("/w/{ws}/tally/vouchers?q=S-1"), &token)
        .await;
    let g = list["vouchers"][0]["guid"].as_str().unwrap();
    let (_, v) = h.get(&format!("/w/{ws}/tally/vouchers/{g}"), &token).await;
    let lines = v["ledger_lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines
            .iter()
            .map(|l| l["amount_paise"].as_i64().unwrap())
            .sum::<i64>(),
        0
    );
    assert_eq!(v["item_lines"][0]["qty"], 20_000);
}

#[tokio::test]
async fn one_sync_at_a_time_and_viewing_needs_permission() {
    let (h, ws, token, t) = ready(Flavor::Prime).await;
    let pc = connect(&h, &ws, &token, &t).await;
    let company = pc.tally.companies().await.unwrap().remove(0);
    let start = vk_tally::wire::StartRun {
        kind: vk_tally::wire::RunKind::First,
        company,
        product: "tally_prime".into(),
        restarted: false,
    };
    let run = pc.server.start_run(&start).await.unwrap();
    // While it runs: no second run, and "Sync now" says one is running.
    let e = pc.server.start_run(&start).await.unwrap_err();
    assert_eq!(e.code(), "tally_sync_running");
    let (st, e) = h
        .post(&format!("/w/{ws}/tally/sync"), Some(&token), json!({}))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{e}");
    assert_eq!(e["error"], "tally_sync_running");
    let o = pc.hello().await;
    assert!(!o.sync_due, "nothing new is due while a sync runs");
    pc.server
        .finish(
            &run.run_id,
            &vk_tally::wire::Finish::Failed {
                code: "test".into(),
                error: "stopped".into(),
            },
        )
        .await
        .unwrap();
    // Uploads to a finished run are refused.
    let e = pc
        .server
        .rows(&run.run_id, &vk_tally::wire::Rows::Vouchers(vec![]))
        .await
        .unwrap_err();
    assert_eq!(e.code(), "tally_run_not_running");
    let (st, _) = h
        .call(Method::GET, &format!("/w/{ws}/tally/ledgers"), None, None)
        .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn debtor_totals_include_sub_groups_at_any_depth() {
    let (h, ws, token, t) = ready(Flavor::Prime).await;
    t.with(|m| {
        m.add_master("GROUP", "Bengaluru Debtors", "Sundry Debtors");
        m.add_master("GROUP", "Jayanagar", "Bengaluru Debtors");
        m.add_master("LEDGER", "Sri Ram Traders", "Jayanagar")
            .closing = "-1000.50".into();
        m.add_master("GROUP", "Not Debtors", "&#4; Primary");
        m.add_master("LEDGER", "Elsewhere", "Not Debtors").closing = "-999.00".into();
    });
    let pc = connect(&h, &ws, &token, &t).await;
    let run = sync(&h, &ws, &token, &pc, false).await;
    assert_eq!(run["status"], "ok", "{run}");
    let (_, s) = h.get(&format!("/w/{ws}/tally/summary"), &token).await;
    // 59,000 + 11,800 directly under Sundry Debtors, plus 1,000.50 two groups down.
    assert_eq!(s["debtors_closing_paise"], -7_080_000 - 100_050);
}
