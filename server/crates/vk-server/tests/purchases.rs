//! Purchase bill by scan, P1: create a bill (an ID made on the phone is kept once), upload its
//! pages, read it (the e-invoice QR code; Claude through a stand-in reader, never the network),
//! check it, remember corrections per supplier, mark it ready, reopen, discard. Who may do what.
//! The API key never comes back. Nothing is written to Tally.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use common::{Device, Harness};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use vk_server::bill_read::{
    BillReader, ReadBill, ReadColumn, ReadFailure, ReadFuture, ReadLine, ReadRequest,
};

const KEY: &str = "sk-ant-api03-TESTKEY-never-shown-0123456789-WXYZ";
const BUYER: &str = "27AAPFU0939F1ZV"; // the Demo Traders workspace
const SUPPLIER: &str = "29ABCDE1234F1ZW";

/// A reader that answers what the test says and records what it was given.
#[derive(Default)]
struct FakeReader {
    answer: Mutex<Option<Result<ReadBill, ReadFailure>>>,
    seen: Mutex<Vec<(String, String, usize)>>,
}

impl FakeReader {
    fn set(&self, a: Result<ReadBill, ReadFailure>) {
        *self.answer.lock().unwrap() = Some(a);
    }
}

impl BillReader for FakeReader {
    fn read(&self, req: ReadRequest) -> ReadFuture<'_> {
        self.seen
            .lock()
            .unwrap()
            .push((req.api_key.clone(), req.model.clone(), req.pages.len()));
        let a = self
            .answer
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Err(ReadFailure("no answer set".into())));
        Box::pin(async move { a })
    }
}

struct Env {
    h: Harness,
    ws: String,
    owner: String,
    reader: Arc<FakeReader>,
}

impl Env {
    async fn new() -> Env {
        let h = Harness::new();
        let mut dev = Device::new();
        let s = h.setup(&mut dev).await;
        let ws = s["workspace_id"].as_str().unwrap().to_string();
        let (owner, _) = h.owner_full_token(&dev).await;
        let reader = Arc::new(FakeReader::default());
        h.state.set_bill_reader(reader.clone());
        // The company's Tally copy: the supplier's ledger and two stock items, one godown.
        h.state
            .0
            .store
            .write(|tx| -> Result<(), vk_store::Error> {
                tx.execute(
                    "INSERT INTO tally_ledger (workspace_id, guid, name, parent, master_id, alter_id, gstin, synced_at)
                     VALUES (?1, 'l1', 'Shree Fans Pvt Ltd', 'Sundry Creditors', 1, 1, ?2, 0)",
                    rusqlite::params![ws, SUPPLIER],
                )?;
                tx.execute(
                    "INSERT INTO tally_ledger (workspace_id, guid, name, parent, master_id, alter_id, synced_at) VALUES (?1, 'l2', 'Freight Charges', 'Indirect Expenses', 2, 2, 0)",
                    [&ws],
                )?;
                for (g, n) in [("s1", "Ceiling Fan 1200mm"), ("s2", "Fan Regulator Deluxe")] {
                    tx.execute(
                        "INSERT INTO tally_stock_item (workspace_id, guid, name, master_id, alter_id, synced_at) VALUES (?1, ?2, ?3, 3, 3, 0)",
                        rusqlite::params![ws, g, n],
                    )?;
                }
                tx.execute(
                    "INSERT INTO tally_master (workspace_id, kind, guid, name, master_id, alter_id, synced_at) VALUES (?1, 'godown', 'g1', 'Main Location', 4, 4, 0)",
                    [&ws],
                )?;
                Ok(())
            })
            .unwrap();
        Env {
            h,
            ws,
            owner,
            reader,
        }
    }

    fn p(&self, path: &str) -> String {
        format!("/w/{}{path}", self.ws)
    }
    async fn get(&self, path: &str, t: &str) -> (StatusCode, Value) {
        self.h.get(&self.p(path), t).await
    }
    async fn post(&self, path: &str, t: &str, b: Value) -> (StatusCode, Value) {
        self.h.post(&self.p(path), Some(t), b).await
    }
    async fn put(&self, path: &str, t: &str, b: Value) -> (StatusCode, Value) {
        self.h
            .call(Method::PUT, &self.p(path), Some(t), Some(b))
            .await
    }
    async fn patch(&self, path: &str, t: &str, b: Value) -> (StatusCode, Value) {
        self.h
            .call(Method::PATCH, &self.p(path), Some(t), Some(b))
            .await
    }

    async fn upload(&self, t: &str, bill: &str, mime: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/api/v1/w/{}/attachments?target_kind=purchase_bill&target_id={bill}",
                self.ws
            ))
            .header("authorization", format!("Bearer {t}"))
            .header("content-type", mime)
            .header("x-vk-file-name", "bill.png")
            .body(Body::from(bytes))
            .unwrap();
        let resp = self.h.app.clone().oneshot(req).await.unwrap();
        let st = resp.status();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        (st, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn enable_reading(&self) {
        let (st, v) = self
            .put(
                "/purchases/settings",
                &self.owner,
                json!({ "api_key": KEY, "reading_enabled": true }),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    async fn new_bill(&self, t: &str, id: &str) -> Value {
        let (st, v) = self
            .post(
                "/purchases/bills",
                t,
                json!({ "id": id, "source": "camera" }),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        v
    }

    /// Start reading and wait for it to finish.
    async fn read(&self, t: &str, id: &str) -> Value {
        let (st, v) = self
            .post(&format!("/purchases/bills/{id}/read"), t, json!({}))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        for _ in 0..400 {
            let (st, v) = self.get(&format!("/purchases/bills/{id}"), t).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            if v["status"] != "reading" {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("reading never finished");
    }

    fn count(&self, sql: &str) -> i64 {
        self.h
            .state
            .0
            .store
            .read(|c| c.query_row(sql, [], |r| r.get(0)))
            .unwrap()
    }

    fn nothing_pushed(&self) {
        assert_eq!(
            self.count("SELECT COUNT(*) FROM tally_push"),
            0,
            "no Tally pushes"
        );
    }
}

/// A PNG picture of a QR code holding `text` (8 px per module, quiet zone of 4).
fn qr_png(text: &str) -> Vec<u8> {
    let code = qrcode::QrCode::new(text.as_bytes()).unwrap();
    let w = code.width();
    let colors = code.to_colors();
    let (scale, quiet) = (6u32, 4u32);
    let size = (w as u32 + 2 * quiet) * scale;
    let img = image::GrayImage::from_fn(size, size, |x, y| {
        let (mx, my) = (
            (x / scale) as i64 - quiet as i64,
            (y / scale) as i64 - quiet as i64,
        );
        let dark = mx >= 0
            && my >= 0
            && (mx as usize) < w
            && (my as usize) < w
            && colors[my as usize * w + mx as usize] == qrcode::Color::Dark;
        image::Luma([if dark { 0 } else { 255 }])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A plain page with no QR code (each `shade` makes a different file).
fn plain_png(shade: u8) -> Vec<u8> {
    let img = image::GrayImage::from_pixel(40, 30, image::Luma([shade]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn einvoice_jwt(doc_no: &str, date: &str, total: f64) -> String {
    let b = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let data = json!({ "SellerGstin": SUPPLIER, "BuyerGstin": BUYER, "DocNo": doc_no, "DocTyp": "INV", "DocDt": date,
        "TotInvVal": total, "ItemCnt": 2, "MainHsnCode": "8414", "Irn": "f00dfeed", "IrnDt": "2026-12-05 10:00:00" });
    let claims = json!({ "iss": "NIC", "data": data.to_string() });
    format!(
        "{}.{}.{}",
        b.encode(br#"{"alg":"RS256"}"#),
        b.encode(claims.to_string()),
        b.encode(b"sig")
    )
}

fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

/// What the stand-in reader sees on the bill: two lines, a custom column, CGST and SGST columns.
fn reading(bill_no: &str, total: &str) -> ReadBill {
    let col = |h: &str, f: &str| ReadColumn {
        heading: h.into(),
        field: f.into(),
    };
    ReadBill {
        kind: s("goods"),
        supplier_name: s("SHREE FANS PVT LTD"),
        supplier_gstin: s(SUPPLIER),
        buyer_gstin: s(BUYER),
        bill_no: s(bill_no),
        bill_date: s("2026-12-05"),
        irn: None,
        taxable: s("20,000.00"),
        cgst: s("1,800.00"),
        sgst: s("1,800.00"),
        igst: None,
        cess: None,
        other_charges: None,
        round_off: None,
        total: s(total),
        columns: vec![
            col("Description", "description"),
            col("Qty", "qty"),
            col("Rate", "rate"),
            col("Shade", "extra"),
            col("Warranty Code", "extra"),
            col("Taxable", "taxable"),
        ],
        lines: vec![
            ReadLine {
                cells: vec![
                    s("Ceiling Fan 1200mm"),
                    s("10 Nos"),
                    s("1,500.00"),
                    s("Brown"),
                    s("W-1"),
                    s("15,000.00"),
                ],
                unsure: vec![],
            },
            ReadLine {
                cells: vec![
                    s("REG-DLX regulator"),
                    s("10"),
                    s("500.00"),
                    None,
                    s("W-2"),
                    s("5,000.00"),
                ],
                unsure: vec!["Rate".into()],
            },
        ],
        unsure_fields: vec![],
    }
}

fn code_of(v: &Value, level: &str) -> Vec<String> {
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["level"] == level)
        .map(|c| c["code"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn qr_code_on_a_photo_is_read_without_ai() {
    let e = Env::new().await;
    let img = qr_png(&einvoice_jwt("INV/0042", "05/12/2026", 23600.0));
    // The picture itself decodes.
    let texts = vk_server::bill_read::qr_texts(&img);
    let q = vk_server::bill_read::decode_einvoice_qr(&texts[0]).unwrap();
    assert_eq!(q.doc_no.as_deref(), Some("INV/0042"));

    let bill = e.new_bill(&e.owner, "bill-qr-000001").await;
    assert_eq!(bill["status"], "to_check");
    let id = bill["id"].as_str().unwrap();
    // Reading before any page: refused in plain words.
    let (st, v) = e
        .post(&format!("/purchases/bills/{id}/read"), &e.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, v) = e.upload(&e.owner, id, "image/png", img).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = e.read(&e.owner, id).await;
    assert_eq!(v["status"], "to_check", "{v}");
    assert_eq!(v["from_qr"], true);
    assert_eq!(v["supplier_gstin"], SUPPLIER);
    assert_eq!(v["bill_no"], "INV/0042");
    assert_eq!(v["bill_date"], "2026-12-05");
    assert_eq!(v["total"], 2_360_000);
    assert_eq!(v["irn"], "f00dfeed");
    assert_eq!(
        v["company"]["id"],
        e.ws.as_str(),
        "company found from the buyer GSTIN"
    );
    assert_eq!(
        v["supplier_ledger"], "Shree Fans Pvt Ltd",
        "ledger found from the supplier GSTIN"
    );
    assert_eq!(v["qr"]["MainHsnCode"], "8414");
    assert_eq!(
        v["lines"].as_array().unwrap().len(),
        0,
        "no AI: lines are entered by hand"
    );
    assert!(code_of(&v, "block").contains(&"no_lines".to_string()));
    assert_eq!(v["page_count"], 1);
    assert_eq!(v["files"].as_array().unwrap().len(), 1);
    assert!(
        e.reader.seen.lock().unwrap().is_empty(),
        "reading is off: the reader is never called"
    );
    e.nothing_pushed();
}

#[tokio::test]
async fn read_check_remember_and_ready() {
    let e = Env::new().await;
    e.enable_reading().await;
    e.reader.set(Ok(reading("SF/1001", "23,600.00")));

    let bill = e.new_bill(&e.owner, "bill-a-000001").await;
    let id = bill["id"].as_str().unwrap().to_string();
    let (st, v) = e.upload(&e.owner, &id, "image/png", plain_png(200)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = e.read(&e.owner, &id).await;
    assert_eq!(v["status"], "to_check", "{v}");
    assert_eq!(v["read"]["model"], "claude-opus-5-5");
    {
        let seen = e.reader.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].0.as_str(), seen[0].1.as_str(), seen[0].2),
            (KEY, "claude-opus-5-5", 1),
            "the reader gets the saved key and model"
        );
    }
    assert_eq!(v["company"]["id"], e.ws.as_str());
    assert_eq!(v["supplier_ledger"], "Shree Fans Pvt Ltd");
    assert_eq!(v["godown"], Value::Null);
    assert_eq!(
        (
            v["taxable"].as_i64(),
            v["cgst"].as_i64(),
            v["total"].as_i64()
        ),
        (Some(2_000_000), Some(180_000), Some(2_360_000))
    );
    let cols: Vec<(String, String)> = v["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["heading"].as_str().unwrap().into(),
                c["field"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(cols[3], ("Shade".into(), "extra".into()));
    let l = &v["lines"];
    assert_eq!(l[0]["qty"], 10_000);
    assert_eq!(l[0]["unit"], "Nos");
    assert_eq!(l[0]["rate"], 150_000);
    assert_eq!(l[0]["extra"]["Shade"], "Brown");
    assert_eq!(l[0]["extra"]["Warranty Code"], "W-1");
    assert_eq!(
        l[0]["stock_item"], "Ceiling Fan 1200mm",
        "same name as in Tally"
    );
    assert_eq!(l[0]["stock_item_source"], "name");
    assert_eq!(
        l[1]["stock_item"],
        Value::Null,
        "nothing in Tally by that name"
    );
    assert_eq!(l[1]["unsure"], json!(["rate"]));
    assert!(
        code_of(&v, "block").contains(&"unmatched_item".to_string()),
        "{v}"
    );
    assert!(code_of(&v, "warn").contains(&"unsure".to_string()));
    assert_eq!(v["checks_summary"]["block"], 1);

    // Not ready while a line has no stock item.
    let (st, r) = e
        .post(
            &format!("/purchases/bills/{id}/ready"),
            &e.owner,
            json!({ "version": v["version"] }),
        )
        .await;
    assert_eq!(
        (st, r["error"].as_str()),
        (StatusCode::CONFLICT, Some("blocked")),
        "{r}"
    );

    // The person picks the stock item for line 2 and says "Shade" is the colour: both remembered.
    let mut lines = v["lines"].as_array().unwrap().clone();
    lines[1]["stock_item"] = json!("fan regulator deluxe");
    lines[1]["unsure"] = json!([]);
    let mut columns = v["columns"].as_array().unwrap().clone();
    columns[3]["field"] = json!("colour");
    let (st, v2) = e.patch(&format!("/purchases/bills/{id}"), &e.owner, json!({ "version": v["version"], "lines": lines, "columns": columns, "godown": "main location" })).await;
    assert_eq!(st, StatusCode::OK, "{v2}");
    assert_eq!(
        v2["lines"][1]["stock_item"], "Fan Regulator Deluxe",
        "Tally's own spelling is kept"
    );
    assert_eq!(v2["lines"][1]["stock_item_source"], "person");
    assert_eq!(v2["godown"], "Main Location");
    assert_eq!(e.count("SELECT COUNT(*) FROM supplier_item_map WHERE supplier_text_norm = 'reg-dlx regulator' AND stock_item = 'Fan Regulator Deluxe'"), 1);
    assert_eq!(e.count("SELECT COUNT(*) FROM supplier_column_map WHERE heading_norm = 'shade' AND field = 'colour'"), 1);
    // A stale version is refused.
    let (st, _) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": v["version"], "notes": "x" }),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    // A stock item not in Tally is refused.
    let mut bad = lines.clone();
    bad[0]["stock_item"] = json!("No Such Item");
    let (st, _) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": v2["version"], "lines": bad }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Only warnings left: ready needs the "I checked" tick.
    assert!(code_of(&v2, "block").is_empty(), "{v2}");
    // Karnataka supplier, Maharashtra buyer, CGST and SGST printed: a warning.
    assert!(
        code_of(&v2, "warn").contains(&"gst_state".to_string()),
        "{v2}"
    );
    let (st, r) = e
        .post(
            &format!("/purchases/bills/{id}/ready"),
            &e.owner,
            json!({ "version": v2["version"] }),
        )
        .await;
    assert_eq!(
        (st, r["error"].as_str()),
        (StatusCode::CONFLICT, Some("needs_check")),
        "{r}"
    );
    let (st, r) = e
        .post(
            &format!("/purchases/bills/{id}/ready"),
            &e.owner,
            json!({ "version": v2["version"], "checked": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["status"], "ready");
    assert_eq!(r["checked"]["by"]["name"], "Asha Owner");
    let (_, r) = e.get(&format!("/purchases/bills/{id}"), &e.owner).await;
    assert_eq!(r["status"], "ready");
    assert_eq!(r["can"]["edit"], false);
    let (st, x) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": r["version"], "notes": "late" }),
        )
        .await;
    assert_eq!(
        (st, x["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_editable"))
    );

    // The next bill from the same supplier: the column meaning and the stock item come back.
    let next = e.new_bill(&e.owner, "bill-b-000001").await;
    let nid = next["id"].as_str().unwrap().to_string();
    e.upload(&e.owner, &nid, "image/png", plain_png(150)).await;
    e.reader.set(Ok(reading("SF/1002", "23,600.00")));
    let n = e.read(&e.owner, &nid).await;
    assert_eq!(
        n["columns"][3]["field"], "colour",
        "saved meaning wins over the reader's"
    );
    assert_eq!(n["lines"][0]["extra"]["colour"], "Brown");
    assert_eq!(n["lines"][1]["stock_item"], "Fan Regulator Deluxe");
    assert_eq!(n["lines"][1]["stock_item_source"], "map");
    assert_eq!(n["godown"], Value::Null);

    // The same supplier's bill number again (any case or spacing) is a duplicate: blocked.
    let dup = e.new_bill(&e.owner, "bill-c-000001").await;
    let did = dup["id"].as_str().unwrap().to_string();
    e.upload(&e.owner, &did, "image/png", plain_png(100)).await;
    e.reader.set(Ok(reading("sf / 1001", "23,600.00")));
    let d = e.read(&e.owner, &did).await;
    assert!(
        code_of(&d, "block").contains(&"duplicate".to_string()),
        "{d}"
    );
    // Discarding needs a reason; afterwards the bill is kept, marked discarded.
    let (st, _) = e
        .post(
            &format!("/purchases/bills/{did}/discard"),
            &e.owner,
            json!({}),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, d) = e
        .post(
            &format!("/purchases/bills/{did}/discard"),
            &e.owner,
            json!({ "reason": "same bill photographed twice" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    assert_eq!(d["discarded"]["reason"], "same bill photographed twice");

    // Reopen a ready bill: back to checking.
    let (st, r2) = e
        .post(
            &format!("/purchases/bills/{id}/reopen"),
            &e.owner,
            json!({ "version": r["version"] }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{r2}");
    assert_eq!(r2["status"], "to_check");

    let (_, list) = e.get("/purchases/bills", &e.owner).await;
    assert_eq!(list["bills"].as_array().unwrap().len(), 3);
    let (_, list) = e.get("/purchases/bills?status=discarded", &e.owner).await;
    assert_eq!(list["bills"].as_array().unwrap().len(), 1);
    assert_eq!(list["bills"][0]["page_count"], 1);

    // Every step is in the audit log.
    for a in [
        "purchase.created",
        "purchase.read_started",
        "purchase.read",
        "purchase.edited",
        "purchase.ready",
        "purchase.discarded",
        "purchase.reopened",
        "purchase.settings_changed",
    ] {
        assert!(
            e.count(&format!(
                "SELECT COUNT(*) FROM audit_log WHERE action = '{a}'"
            )) > 0,
            "{a} audited"
        );
    }
    assert!(e.h.state.0.store.read(vk_store::audit::verify).unwrap() > 0);
    e.nothing_pushed();
}

#[tokio::test]
async fn totals_that_do_not_add_up_warn() {
    let e = Env::new().await;
    e.enable_reading().await;
    e.reader.set(Ok(reading("SF/2001", "25,000.00")));
    let id = e.new_bill(&e.owner, "bill-t-000001").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    e.upload(&e.owner, &id, "image/png", plain_png(10)).await;
    let v = e.read(&e.owner, &id).await;
    let warns = code_of(&v, "warn");
    assert!(warns.contains(&"total_mismatch".to_string()), "{v}");
    // Set CGST and SGST unequal and IGST too.
    let (st, v) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": v["version"], "cgst": 100, "igst": 500, "total": 2_180_600 }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let warns = code_of(&v, "warn");
    assert!(warns.contains(&"gst_split".to_string()), "{v}");
    assert!(
        warns.contains(&"gst_state".to_string()),
        "different states with CGST: {v}"
    );
    assert!(!warns.contains(&"total_mismatch".to_string()), "{v}");
    // A line whose quantity times rate is not its taxable value.
    let mut lines = v["lines"].as_array().unwrap().clone();
    lines[0]["taxable"] = json!(1_400_000);
    let (_, v) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": v["version"], "lines": lines }),
        )
        .await;
    let lm = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "line_math")
        .cloned()
        .unwrap();
    assert_eq!(lm["lines"], json!([1]));
    assert!(code_of(&v, "warn").contains(&"lines_vs_taxable".to_string()));
}

#[tokio::test]
async fn a_corrected_header_field_is_no_longer_unsure() {
    let e = Env::new().await;
    e.enable_reading().await;
    let mut r = reading("SF/3001", "21,240.00");
    r.unsure_fields = vec!["bill_date".into(), "irn".into()];
    e.reader.set(Ok(r));
    let id = e.new_bill(&e.owner, "bill-u-000001").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    e.upload(&e.owner, &id, "image/png", plain_png(20)).await;
    let v = e.read(&e.owner, &id).await;
    assert_eq!(v["unsure_fields"], json!(["bill_date", "irn"]), "{v}");
    let (st, v) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": v["version"], "bill_date": "2026-12-15" }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["unsure_fields"], json!(["irn"]), "{v}");
}

#[tokio::test]
async fn failed_reading_is_explained_and_can_be_fixed_by_hand() {
    let e = Env::new().await;
    e.enable_reading().await;
    e.reader.set(Err(ReadFailure(
        "Claude is busy right now. Try reading it again in a few minutes.".into(),
    )));
    let id = e.new_bill(&e.owner, "bill-f-000001").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    e.upload(&e.owner, &id, "image/png", plain_png(30)).await;
    let v = e.read(&e.owner, &id).await;
    assert_eq!(v["status"], "read_failed");
    assert_eq!(
        v["read"]["error"],
        "Claude is busy right now. Try reading it again in a few minutes."
    );
    let (st, r) = e
        .post(
            &format!("/purchases/bills/{id}/ready"),
            &e.owner,
            json!({ "version": v["version"] }),
        )
        .await;
    assert_eq!(
        (st, r["error"].as_str()),
        (StatusCode::CONFLICT, Some("wrong_status"))
    );
    let (st, v) = e.patch(&format!("/purchases/bills/{id}"), &e.owner, json!({ "version": v["version"], "bill_no": "X-1", "supplier_gstin": SUPPLIER, "buyer_gstin": BUYER })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "to_check");
    assert_eq!(
        v["company"]["id"],
        e.ws.as_str(),
        "a typed buyer GSTIN finds the company"
    );
    assert_eq!(v["supplier_ledger"], "Shree Fans Pvt Ltd");
    // Read again: works this time and replaces the lines.
    e.reader.set(Ok(reading("SF/3001", "23,600.00")));
    let v = e.read(&e.owner, &id).await;
    assert_eq!(v["status"], "to_check");
    assert_eq!(v["read"]["error"], Value::Null);
    assert_eq!(v["lines"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn the_api_key_never_comes_back() {
    let e = Env::new().await;
    // Turning reading on without a key is refused.
    let (st, _) = e
        .put(
            "/purchases/settings",
            &e.owner,
            json!({ "reading_enabled": true }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, v) = e
        .put(
            "/purchases/settings",
            &e.owner,
            json!({ "api_key": KEY, "reading_enabled": true, "model": "claude-opus-5-5",
        "default_godowns": [{ "workspace_id": e.ws, "godown": "main location" }] }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["key_set"], true);
    assert_eq!(v["key_last4"], "WXYZ");
    assert_eq!(v["reading_available"], true);
    assert_eq!(v["default_godowns"][0]["godown"], "Main Location");
    let (_, g) = e.get("/purchases/settings", &e.owner).await;
    let (_, w) = e
        .put(
            "/purchases/settings",
            &e.owner,
            json!({ "api_key": "short" }),
        )
        .await;
    for body in [&v, &g, &w] {
        assert!(!body.to_string().contains("TESTKEY"), "no key in {body}");
    }
    // A failed reading's message never holds it either, and neither does the audit log.
    e.reader.set(Err(ReadFailure(
        "The API key was refused. The Owner can save a new key in purchase settings.".into(),
    )));
    let id = e.new_bill(&e.owner, "bill-k-000001").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    e.upload(&e.owner, &id, "image/png", plain_png(60)).await;
    let r = e.read(&e.owner, &id).await;
    assert!(!r.to_string().contains("TESTKEY"));
    assert_eq!(
        e.count("SELECT COUNT(*) FROM audit_log WHERE detail LIKE '%TESTKEY%'"),
        0
    );
    let (_, a) = e.get("/audit", &e.owner).await;
    assert!(!a.to_string().contains("TESTKEY"));
    // Clearing the key turns reading off.
    let (st, v) = e
        .put(
            "/purchases/settings",
            &e.owner,
            json!({ "clear_key": true }),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        (v["key_set"].as_bool(), v["reading_enabled"].as_bool()),
        (Some(false), Some(false))
    );
    assert_eq!(
        e.count("SELECT COUNT(*) FROM purchase_settings WHERE api_key IS NOT NULL"),
        0
    );
}

#[tokio::test]
async fn who_may_do_what() {
    let e = Env::new().await;
    e.enable_reading().await;
    e.reader.set(Ok(reading("SF/4001", "23,600.00")));
    let (_, sales) =
        e.h.phone_user(&e.owner, &e.ws, "ravi", "Ravi", "salesperson")
            .await;
    let (_, wh) =
        e.h.phone_user(&e.owner, &e.ws, "gopal", "Gopal", "warehouse_staff")
            .await;
    let (_, admin) =
        e.h.phone_user(&e.owner, &e.ws, "anil", "Anil", "administrator")
            .await;
    let (_, acct) =
        e.h.phone_user(&e.owner, &e.ws, "meena", "Meena", "accountant")
            .await;

    // A salesperson has no purchases at all.
    for (st, _) in [
        e.get("/purchases/bills", &sales).await,
        e.get("/purchases/settings", &sales).await,
        e.post("/purchases/bills", &sales, json!({ "source": "camera" }))
            .await,
    ] {
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    // Warehouse staff photograph a bill, add its page and have it read; they cannot mark it ready.
    let id = e.new_bill(&wh, "bill-w-000001").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, v) = e.upload(&wh, &id, "image/png", plain_png(70)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let v = e.read(&wh, &id).await;
    assert_eq!(v["status"], "to_check");
    assert_eq!(v["can"]["ready"], false);
    assert_eq!(v["can"]["edit"], true, "the maker may correct it");
    let (st, _) = e
        .post(
            &format!("/purchases/bills/{id}/ready"),
            &wh,
            json!({ "version": v["version"], "checked": true }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, s) = e
        .put(
            "/purchases/settings",
            &wh,
            json!({ "reading_enabled": false }),
        )
        .await;
    assert_eq!(
        (st, s["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("owner_only"))
    );
    // The settings say whether reading is on, never the key.
    let (st, s) = e.get("/purchases/settings", &wh).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s["can_change"], false);
    assert!(!s.to_string().contains("TESTKEY"));

    // Another warehouse person sees the bill (Workspace scope) but may not change someone else's.
    let (_, wh2) =
        e.h.phone_user(&e.owner, &e.ws, "kiran", "Kiran", "warehouse_staff")
            .await;
    let (st, v2) = e.get(&format!("/purchases/bills/{id}"), &wh2).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v2["can"]["edit"], false);
    let (st, _) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &wh2,
            json!({ "version": v2["version"], "notes": "x" }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The Administrator may change settings? No: the Owner only. The Accountant checks the bill.
    let (st, _) = e
        .put(
            "/purchases/settings",
            &admin,
            json!({ "reading_enabled": false }),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = e.get(&format!("/purchases/bills/{id}"), &acct).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["can"]["edit"], true);
    assert_eq!(v["can"]["discard"], true);

    // Pages: a salesperson cannot see the bill's files or add one.
    let (st, _) = e.upload(&sales, &id, "image/png", plain_png(71)).await;
    assert!(
        st == StatusCode::FORBIDDEN || st == StatusCode::NOT_FOUND,
        "{st}"
    );
    let fid = v["files"][0]["id"].as_str().unwrap();
    let (st, _) =
        e.h.get_bytes(&format!("/w/{}/attachments/{fid}/file", e.ws), &sales)
            .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, bytes) =
        e.h.get_bytes(&format!("/w/{}/attachments/{fid}/file", e.ws), &acct)
            .await;
    assert_eq!(st, StatusCode::OK);
    assert!(bytes.starts_with(b"\x89PNG"));
    e.nothing_pushed();
}

#[tokio::test]
async fn an_id_made_offline_is_kept_once() {
    let e = Env::new().await;
    let (_, wh) =
        e.h.phone_user(&e.owner, &e.ws, "gopal", "Gopal", "warehouse_staff")
            .await;
    let body = json!({ "id": "phone-bill-0000001", "source": "camera", "offline": true, "written_at": "2026-12-04" });
    let (st, a) = e.post("/purchases/bills", &wh, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    let (st, b) = e.post("/purchases/bills", &wh, body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{b}");
    assert_eq!(a["id"], b["id"]);
    assert_eq!(a["offline"], true);
    assert_eq!(a["written_at"], "2026-12-04");
    assert_eq!(e.count("SELECT COUNT(*) FROM purchase_bill"), 1);
    assert_eq!(
        e.count("SELECT COUNT(*) FROM audit_log WHERE action = 'purchase.created'"),
        1
    );
    // The same page sent twice is one page.
    let id = a["id"].as_str().unwrap();
    let (s1, p1) = e.upload(&wh, id, "image/png", plain_png(90)).await;
    let (s2, p2) = e.upload(&wh, id, "image/png", plain_png(90)).await;
    assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK));
    assert_eq!(p1["id"], p2["id"]);
    // Somebody else using the same ID is refused, and does not see the bill.
    let (st, v) = e.post("/purchases/bills", &e.owner, body).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["id"].is_null());
    // A bad ID is refused.
    let (st, _) = e
        .post(
            "/purchases/bills",
            &wh,
            json!({ "id": "bad id!", "source": "camera" }),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn reading_twice_while_reading_starts_once() {
    let e = Env::new().await;
    e.enable_reading().await;
    e.reader.set(Ok(reading("SF/5001", "23,600.00")));
    let id = e.new_bill(&e.owner, "bill-r-000001").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    e.upload(&e.owner, &id, "image/png", plain_png(5)).await;
    // Mark it as being read (as if a reading were under way), then ask again: no second reading.
    e.h.state
        .0
        .store
        .write(|tx| -> Result<usize, vk_store::Error> {
            Ok(tx.execute("UPDATE purchase_bill SET status = 'reading', read_seq = 7, read_started_at = ?2 WHERE id = ?1", rusqlite::params![id, vk_store::clock::now_ms()])?)
        })
        .unwrap();
    let (st, v) = e
        .post(&format!("/purchases/bills/{id}/read"), &e.owner, json!({}))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["status"], "reading");
    let (st, x) = e
        .patch(
            &format!("/purchases/bills/{id}"),
            &e.owner,
            json!({ "version": v["version"], "notes": "x" }),
        )
        .await;
    assert_eq!(
        (st, x["error"].as_str()),
        (StatusCode::CONFLICT, Some("reading"))
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(e.reader.seen.lock().unwrap().is_empty());
    // A restart marks it failed so it can be read again.
    assert_eq!(
        vk_server::api::purchases::recover_interrupted_reads(&e.h.state.0.store),
        1
    );
    let (_, v) = e.get(&format!("/purchases/bills/{id}"), &e.owner).await;
    assert_eq!(v["status"], "read_failed");
    let v = e.read(&e.owner, &id).await;
    assert_eq!(v["status"], "to_check");
    assert_eq!(e.reader.seen.lock().unwrap().len(), 1);
}
