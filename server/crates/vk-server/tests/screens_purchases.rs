//! A demo business for screenshots of the Purchases screens (not part of the normal test run).
//! Run: cargo test -p vk-server --test screens_purchases -- --ignored --nocapture
//! It serves the API on 127.0.0.1:8480 (where `npm run dev` sends its calls) for 20 minutes
//! and writes the sign-in token to $VK_SCREENS_OUT (default ./screens-purchases.json).
//! Bill pages are read from $VK_SCREENS_BILLS/<name>.png when set (plain grey pages otherwise).
//! Every name, GSTIN and number here is made up. Reading uses a stand-in reader with a dummy key:
//! nothing goes to the network, and nothing is written to Tally.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::books_env::{Books, days_ago};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use vk_server::bill_read::{
    BillReader, ReadBill, ReadColumn, ReadFailure, ReadFuture, ReadLine, ReadRequest,
};

const KEY: &str = "sk-ant-api03-DEMO-not-a-real-key-000000-K7QX";
const PRAKASH: &str = "24AAKCP4821M1Z5"; // Gujarat: IGST
const SAHYADRI: &str = "27AADFS7316K1ZX"; // Maharashtra, like the buyer: CGST and SGST
const BUYER: &str = "27AAPFU0939F1ZV"; // the Demo Traders workspace

/// A reader that answers whatever was set last.
#[derive(Default)]
struct FakeReader(Mutex<Option<Result<ReadBill, ReadFailure>>>);

impl BillReader for FakeReader {
    fn read(&self, _req: ReadRequest) -> ReadFuture<'_> {
        let a = self
            .0
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Err(ReadFailure("no answer set".into())));
        Box::pin(async move { a })
    }
}

fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

fn cols(c: &[(&str, &str)]) -> Vec<ReadColumn> {
    c.iter()
        .map(|(h, f)| ReadColumn { heading: (*h).into(), field: (*f).into() })
        .collect()
}

fn line(cells: &[&str], unsure: &[&str]) -> ReadLine {
    ReadLine {
        cells: cells.iter().map(|c| if c.is_empty() { None } else { s(c) }).collect(),
        unsure: unsure.iter().map(|u| (*u).to_string()).collect(),
    }
}

/// An electrical goods bill from another state, with the supplier's own columns.
fn prakash_0418() -> ReadBill {
    ReadBill {
        kind: s("goods"),
        supplier_name: s("PRAKASH LIGHTING & ELECTRICALS PVT LTD"),
        supplier_gstin: s(PRAKASH),
        buyer_gstin: s(BUYER),
        bill_no: s("PLE/2526/0418"),
        bill_date: Some(days_ago(7)),
        taxable: s("69,350.00"),
        igst: s("12,483.00"),
        total: s("81,833.00"),
        columns: cols(&[
            ("Description", "description"),
            ("Model", "model"),
            ("Colour/Shade", "extra"),
            ("Batch", "batch"),
            ("HSN", "hsn"),
            ("MRP", "mrp"),
            ("Qty", "qty"),
            ("Rate", "rate"),
            ("Taxable", "taxable"),
        ]),
        lines: vec![
            line(&["LED Panel Light 12W Round", "LPR-12-CW", "Cool White", "B2411-07", "9405", "899.00", "40 Nos", "412.50", "16,500.00"], &[]),
            line(&["Ceiling Fan 1200mm", "AERO-1200", "Pearl Brown", "F2410-22", "8414", "3,450.00", "12 Nos", "1,980.00", "23,760.00"], &[]),
            line(&["MCB 32A Double Pole", "DP-C32", "", "M2409-15", "8536", "765.00", "25 Nos", "338.00", "8,450.00"], &["Rate"]),
            line(&["Copper Wire 1.5 sqmm 90m", "FR-1.5", "Red", "W2411-03", "8544", "2,290.00", "10 Coil", "1,365.00", "13,560.00"], &["Taxable"]),
            line(&["LED Batten 20W 4ft", "BT-20-4", "Warm White", "B2411-11", "9405", "549.00", "30 Nos", "236.00", "7,080.00"], &[]),
        ],
        unsure_fields: vec!["bill_date".into()],
        ..ReadBill::default()
    }
}

/// A second bill from the same supplier with an item Tally does not have yet.
fn prakash_0425() -> ReadBill {
    ReadBill {
        kind: s("goods"),
        supplier_name: s("PRAKASH LIGHTING & ELECTRICALS PVT LTD"),
        supplier_gstin: s(PRAKASH),
        buyer_gstin: s(BUYER),
        bill_no: s("PLE/2526/0425"),
        bill_date: Some(days_ago(4)),
        taxable: s("16,650.00"),
        igst: s("2,997.00"),
        total: s("19,647.00"),
        columns: prakash_0418().columns,
        lines: vec![
            line(&["LED Panel Light 12W Round", "LPR-12-CW", "Cool White", "B2412-02", "9405", "899.00", "20 Nos", "412.50", "8,250.00"], &[]),
            line(&["LED Spot Light 7W", "SPT-7-NW", "Neutral White", "B2412-05", "9405", "399.00", "50 Nos", "168.00", "8,400.00"], &[]),
        ],
        ..ReadBill::default()
    }
}

/// A plain local supplier's bill (CGST and SGST).
fn sahyadri(no: &str, age: i64, lines: Vec<ReadLine>, taxable: &str, half_tax: &str, total: &str) -> ReadBill {
    ReadBill {
        kind: s("goods"),
        supplier_name: s("Sahyadri Switchgear"),
        supplier_gstin: s(SAHYADRI),
        buyer_gstin: s(BUYER),
        bill_no: s(no),
        bill_date: Some(days_ago(age)),
        taxable: s(taxable),
        cgst: s(half_tax),
        sgst: s(half_tax),
        total: s(total),
        columns: cols(&[("Description", "description"), ("HSN", "hsn"), ("Qty", "qty"), ("Rate", "rate"), ("Taxable", "taxable")]),
        lines,
        ..ReadBill::default()
    }
}

fn ss_1187() -> ReadBill {
    sahyadri(
        "SS/1187",
        16,
        vec![
            line(&["Modular Switch 6A 1-Way", "8536", "200 Nos", "42.00", "8,400.00"], &[]),
            line(&["MCB 32A Double Pole", "8536", "20 Nos", "335.00", "6,700.00"], &[]),
        ],
        "15,100.00",
        "1,359.00",
        "17,818.00",
    )
}

/// A plain grey page, when no rendered bill pictures are given.
fn plain_png(shade: u8) -> Vec<u8> {
    let img = image::GrayImage::from_pixel(600, 800, image::Luma([shade]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn page(name: &str, shade: u8) -> Vec<u8> {
    match std::env::var("VK_SCREENS_BILLS") {
        Ok(dir) => std::fs::read(format!("{dir}/{name}.png")).unwrap_or_else(|e| panic!("{dir}/{name}.png: {e}")),
        Err(_) => plain_png(shade),
    }
}

struct Env {
    b: Books,
    reader: Arc<FakeReader>,
}

impl Env {
    async fn upload(&self, bill: &str, name: &str, bytes: Vec<u8>) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/w/{}/attachments?target_kind=purchase_bill&target_id={bill}", self.b.ws))
            .header("authorization", format!("Bearer {}", self.b.owner))
            .header("content-type", "image/png")
            .header("x-vk-file-name", format!("{name}.png"))
            .body(Body::from(bytes))
            .unwrap();
        let resp = self.b.h.app.clone().oneshot(req).await.unwrap();
        let st = resp.status();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    }

    /// A bill with these pages, read with this answer; returns the bill once reading is done.
    async fn bill(&self, id: &str, source: &str, pages: &[&str], answer: Result<ReadBill, ReadFailure>) -> Value {
        let (st, v) = self.b.post("/purchases/bills", &self.b.owner, json!({ "id": id, "source": source })).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        for (i, p) in pages.iter().enumerate() {
            self.upload(id, p, page(p, 200 - 20 * i as u8)).await;
        }
        *self.reader.0.lock().unwrap() = Some(answer);
        let (st, v) = self.b.post(&format!("/purchases/bills/{id}/read"), &self.b.owner, json!({})).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        for _ in 0..400 {
            let (st, v) = self.b.get(&format!("/purchases/bills/{id}"), &self.b.owner).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            if v["status"] != "reading" {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("reading {id} never finished");
    }
}

#[tokio::test]
#[ignore]
async fn purchases_for_screenshots() {
    let b = Books::new().await;
    // The company's Tally: suppliers with GSTINs, electrical stock items, godowns.
    b.tally.with(|m| {
        m.add_master("LEDGER", "Prakash Lighting & Electricals Pvt Ltd", "Sundry Creditors").gstin = Some(PRAKASH.into());
        m.add_master("LEDGER", "Sahyadri Switchgear", "Sundry Creditors").gstin = Some(SAHYADRI.into());
        m.add_master("LEDGER", "Freight Inward", "Indirect Expenses");
        m.add_master("STOCKGROUP", "Electricals", "&#4; Primary");
        for name in [
            "LED Panel Light 12W Round",
            "Ceiling Fan 1200mm",
            "MCB 32A Double Pole",
            "Copper Wire 1.5 sqmm 90m",
            "LED Batten 20W 4ft",
            "Modular Switch 6A 1-Way",
            "Industrial Cable 4 Core 2.5 sqmm",
        ] {
            m.add_master("STOCKITEM", name, "Electricals").qty = Some(" 0 Nos".into());
        }
        for g in ["Main Location", "Bhiwandi Godown"] {
            m.add_master("GODOWN", g, "&#4; Primary");
        }
    });
    let run = b.sync().await;
    assert_eq!(run["status"], "ok", "{run}");

    let reader = Arc::new(FakeReader::default());
    b.h.state.set_bill_reader(reader.clone());
    let (st, v) = b.put("/purchases/settings", &b.owner, json!({ "api_key": KEY, "reading_enabled": true })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let e = Env { b, reader };

    // Ready: a local supplier's bill, checked and marked ready.
    let r = e.bill("demo-bill-ss1187", "camera", &["ss-1187"], Ok(ss_1187())).await;
    assert_eq!(r["status"], "to_check", "{r}");
    let (st, r) = e.b.patch("/purchases/bills/demo-bill-ss1187", &e.b.owner, json!({ "version": r["version"], "godown": "Main Location" })).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    let (st, r) = e.b.post("/purchases/bills/demo-bill-ss1187/ready", &e.b.owner, json!({ "version": r["version"], "checked": true })).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["status"], "ready", "{r}");

    // Discarded: a blurred photo of another bill, scanned again later.
    let d = e
        .bill(
            "demo-bill-ss1190",
            "camera",
            &["ss-1190"],
            Ok(sahyadri("SS/1190", 9, vec![line(&["Modular Switch 6A 1-Way", "8536", "100 Nos", "42.00", "4,200.00"], &[])], "4,200.00", "378.00", "4,956.00")),
        )
        .await;
    assert_eq!(d["status"], "to_check", "{d}");
    let (st, d) = e.b.post("/purchases/bills/demo-bill-ss1190/discard", &e.b.owner, json!({ "reason": "Photo was blurred; the bill was scanned again" })).await;
    assert_eq!(st, StatusCode::OK, "{d}");

    // Could not read: a skewed, blurred page.
    let f = e
        .bill(
            "demo-bill-vc0932",
            "camera",
            &["vc-0932"],
            Err(ReadFailure("The page is too blurred to read. Take the photo again in good light, or enter the bill by hand.".into())),
        )
        .await;
    assert_eq!(f["status"], "read_failed", "{f}");

    // To check, blocked: an item Tally does not have.
    let n = e.bill("demo-bill-ple0425", "upload", &["ple-0425"], Ok(prakash_0425())).await;
    assert_eq!(n["status"], "to_check", "{n}");

    // To check, blocked: the same Sahyadri bill photographed again (the transporter's copy).
    let dup = e.bill("demo-bill-ss1187b", "camera", &["ss-1187-copy"], Ok(ss_1187())).await;
    assert!(dup["checks"].as_array().unwrap().iter().any(|c| c["code"] == "duplicate"), "{dup}");

    // To check, only warnings: two pages, the supplier's own columns, unsure values.
    let hero = e.bill("demo-bill-ple0418", "upload", &["ple-0418-1", "ple-0418-2"], Ok(prakash_0418())).await;
    assert_eq!(hero["status"], "to_check", "{hero}");
    assert!(hero["checks"].as_array().unwrap().iter().all(|c| c["level"] != "block"), "{hero}");

    let app = vk_server::api::router(e.b.h.state.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:8480").await.expect("port 8480 is free");
    let out = std::env::var("VK_SCREENS_OUT").unwrap_or_else(|_| "screens-purchases.json".into());
    std::fs::write(
        &out,
        json!({ "ws": e.b.ws, "owner": e.b.owner, "hero": "demo-bill-ple0418", "duplicate": "demo-bill-ss1187b", "unmatched": "demo-bill-ple0425", "failed": "demo-bill-vc0932" }).to_string(),
    )
    .unwrap();
    println!("serving on 127.0.0.1:8480, tokens in {out}");
    let serve = axum::serve(l, app.into_make_service_with_connect_info::<std::net::SocketAddr>());
    // The stand-in Tally PC keeps saying hello, so the screens show Tally as live.
    let pc = async {
        loop {
            e.b.pc.hello().await;
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(1200), async {
        tokio::select! {
            _ = serve => {}
            _ = pc => {}
        }
    })
    .await;
}
