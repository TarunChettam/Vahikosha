//! A business with a linked Tally connector and a stand-in Tally, for the parties and money
//! tests: customers with bills, a supplier, cash and bank ledgers.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use vk_connector::config::TallyAddress;
use vk_connector::server::Server;
use vk_tally::TallyClient;
use vk_tally::wire::{Hello, LinkRequest, Orders};

use super::fake_tally::{FakeTally, Flavor, line};
use super::{Device, Harness};

pub struct Books {
    pub h: Harness,
    pub ws: String,
    pub owner: String,
    pub tally: FakeTally,
    pub pc: Pc,
}

pub struct Pc {
    pub server: Server,
    pub client: TallyClient,
    pub addr: TallyAddress,
}

impl Pc {
    pub async fn hello(&self) -> Orders {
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

/// Today's date in India, as the server sees it.
pub fn today() -> String {
    vk_server::api::books::india_today(vk_store::clock::now_ms())
}

pub fn days_ago(n: i64) -> String {
    vk_server::api::books::add_days(&today(), -n).unwrap()
}

impl Books {
    pub async fn new() -> Books {
        let h = Harness::new();
        let mut dev = Device::new();
        let s = h.setup(&mut dev).await;
        let ws = s["workspace_id"].as_str().unwrap().to_string();
        let (owner, _) = h.owner_full_token(&dev).await;
        let tally = FakeTally::start(Flavor::Prime).await;
        let (d100, d45, d10) = (days_ago(100), days_ago(45), days_ago(10));
        tally.with(|m| {
            m.add_master("GROUP", "Sundry Debtors", "&#4; Primary");
            m.add_master("GROUP", "Sundry Creditors", "&#4; Primary");
            m.add_master("GROUP", "Mysuru Dealers", "Sundry Debtors");
            m.add_master("GROUP", "Sales Accounts", "&#4; Primary");
            m.add_master("GROUP", "Purchase Accounts", "&#4; Primary");
            m.add_master("GROUP", "Indirect Expenses", "&#4; Primary");
            m.add_master("GROUP", "Cash-in-Hand", "&#4; Primary");
            m.add_master("GROUP", "Bank Accounts", "&#4; Primary");
            m.add_master("VOUCHERTYPE", "Sales", "Sales");
            m.add_master("VOUCHERTYPE", "Receipt", "Receipt");
            m.add_master("VOUCHERTYPE", "Payment", "Payment");
            m.add_master("VOUCHERTYPE", "Purchase", "Purchase");
            let g = m.add_master("LEDGER", "Ganesh Agencies", "Mysuru Dealers");
            g.closing = "-59000.00".into();
            g.gstin = Some("29ABCDE1234F1Z5".into());
            m.add_master("LEDGER", "Lakshmi Stores", "Sundry Debtors")
                .closing = "-11800.00".into();
            m.add_master("LEDGER", "Shree Metals", "Sundry Creditors")
                .closing = "40000.00".into();
            m.add_master("LEDGER", "Sales", "Sales Accounts");
            m.add_master("LEDGER", "Purchase", "Purchase Accounts");
            m.add_master("LEDGER", "Cash", "Cash-in-Hand");
            m.add_master("LEDGER", "HDFC Bank", "Bank Accounts");
            m.add_master("LEDGER", "Fuel", "Indirect Expenses");
            m.add_voucher(
                &d100,
                "Sales",
                "S-1",
                Some("Ganesh Agencies"),
                vec![
                    line("Ganesh Agencies", "-30000.00", Some(("S-1", "New Ref"))),
                    line("Sales", "30000.00", None),
                ],
                vec![],
            );
            m.add_voucher(
                &d45,
                "Sales",
                "S-2",
                Some("Ganesh Agencies"),
                vec![
                    line("Ganesh Agencies", "-29000.00", Some(("S-2", "New Ref"))),
                    line("Sales", "29000.00", None),
                ],
                vec![],
            );
            m.add_voucher(
                &d10,
                "Sales",
                "S-3",
                Some("Lakshmi Stores"),
                vec![
                    line("Lakshmi Stores", "-11800.00", Some(("S-3", "New Ref"))),
                    line("Sales", "11800.00", None),
                ],
                vec![],
            );
            m.add_voucher(
                &d45,
                "Purchase",
                "PB-7",
                Some("Shree Metals"),
                vec![
                    line("Shree Metals", "40000.00", Some(("PB-7", "New Ref"))),
                    line("Purchase", "-40000.00", None),
                ],
                vec![],
            );
        });
        let pc = connect(&h, &ws, &owner, &tally).await;
        let b = Books {
            h,
            ws,
            owner,
            tally,
            pc,
        };
        let run = b.sync().await;
        assert_eq!(run["status"], "ok", "{run}");
        b
    }

    pub fn p(&self, path: &str) -> String {
        format!("/w/{}{path}", self.ws)
    }

    pub async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.h.get(&self.p(path), token).await
    }
    pub async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.h.post(&self.p(path), Some(token), body).await
    }
    pub async fn patch(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.h
            .call(Method::PATCH, &self.p(path), Some(token), Some(body))
            .await
    }
    pub async fn put(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.h
            .call(Method::PUT, &self.p(path), Some(token), Some(body))
            .await
    }

    /// Press "Sync now" and let the connector do it.
    pub async fn sync(&self) -> Value {
        let (st, v) = self.post("/tally/sync", &self.owner, json!({})).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let orders = self.pc.hello().await;
        let out = vk_connector::sync::run(&self.pc.client, &self.pc.server, &orders)
            .await
            .unwrap();
        let (_, r) = self.get("/tally/runs", &self.owner).await;
        assert_eq!(r["runs"][0]["id"], out.run_id);
        r["runs"][0].clone()
    }

    /// The party with this name (as the Owner sees it).
    pub async fn party(&self, name: &str) -> Value {
        let (st, v) = self
            .get(
                &format!("/parties?q={}", name.replace(' ', "%20")),
                &self.owner,
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        v["parties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no party {name}: {v}"))
    }

    /// A member with an approved device; returns their user ID and a full token.
    pub async fn member(&self, login: &str, name: &str, role: &str) -> (String, String) {
        let (_, token) = self
            .h
            .phone_user(&self.owner, &self.ws, login, name, role)
            .await;
        let (_, me) = self.h.get("/me", &token).await;
        (me["user"]["id"].as_str().unwrap().to_string(), token)
    }
}

async fn connect(h: &Harness, ws: &str, token: &str, t: &FakeTally) -> Pc {
    connect_company(h, ws, token, t, "Demo Traders", "co-guid-1").await
}

/// Link a connector for this business to this stand-in Tally and choose its company.
pub async fn connect_company(
    h: &Harness,
    ws: &str,
    token: &str,
    t: &FakeTally,
    company: &str,
    guid: &str,
) -> Pc {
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
    let pc = Pc {
        server: Server::new(&base)
            .unwrap()
            .with_credentials(&reply.connector_id, &reply.secret),
        client: TallyClient::new("127.0.0.1", t.port, Duration::from_secs(30)).unwrap(),
        addr: TallyAddress {
            host: "127.0.0.1".into(),
            port: t.port,
        },
    };
    pc.hello().await;
    let (st, v) = h
        .call(
            Method::PUT,
            &format!("/w/{ws}/tally/settings"),
            Some(token),
            Some(json!({ "company_name": company, "company_guid": guid, "interval_s": 300 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    pc
}
