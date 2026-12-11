//! Phase 5d: attachments. Files on money entries, sales documents, dispatches, visits, parties and
//! Tally vouchers: added, listed, opened and removed (never erased); a resend kept once and the
//! same file once per thing; the type decided by the file's first bytes; size and count limits;
//! photo metadata (GPS) taken out; who may see, add and remove; other businesses; Phase 3 money
//! files moved to the new table and still served by the old routes; offline photos audited.
//! Nothing is pushed to Tally.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::books_env::{Books, days_ago};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn seg(marker: u8, data: &[u8]) -> Vec<u8> {
    let mut v = vec![0xFF, marker];
    v.extend_from_slice(&((data.len() + 2) as u16).to_be_bytes());
    v.extend_from_slice(data);
    v
}

/// A small JPEG as a phone writes it: JFIF, an EXIF block with GPS tags, a frame and a scan.
/// `salt` makes each one a different file.
fn jpeg_with_gps(salt: u8) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8];
    j.extend(seg(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
    // EXIF (TIFF big-endian) with a GPS IFD pointer tag (0x8825) and GPSLatitudeRef "N".
    let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x88\x25\0\x04\0\0\0\x01\0\0\0\x1a".to_vec();
    exif.extend_from_slice(b"\0\x01\0\x01\0\x02\0\0\0\x02N\0\0\0GPSLatitude 12.3052 N GPSLongitude 76.6552 E");
    j.extend(seg(0xE1, &exif));
    j.extend(seg(0xC0, &[8, 0, 48, 0, 64, 1, 1, 0x11, 0]));
    j.extend(seg(0xDA, &[1, 1, 0, 0, 0x3F, 0]));
    j.extend([0x12, salt, 0xFF, 0x00, 0x56, 0xFF, 0xD9]);
    j
}

fn png_chunk(ty: &[u8], data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(ty);
    v.extend_from_slice(data);
    v.extend_from_slice(&[0, 0, 0, 0]);
    v
}

fn png(text: Option<&str>) -> Vec<u8> {
    let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
    p.extend(png_chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 3, 8, 6, 0, 0, 0]));
    if let Some(t) = text {
        p.extend(png_chunk(b"tEXt", format!("Comment\0{t}").as_bytes()));
        p.extend(png_chunk(b"eXIf", b"MM\0*GPSLatitude"));
    }
    p.extend(png_chunk(b"IDAT", b"pixels"));
    p.extend(png_chunk(b"IEND", b""));
    p
}

fn pdf(n: usize) -> Vec<u8> {
    let mut p = b"%PDF-1.7\n".to_vec();
    p.extend(std::iter::repeat_n(b'x', n));
    p
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

async fn upload(b: &Books, token: &str, query: &str, mime: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    upload_ws(b, &b.ws, token, query, mime, bytes).await
}

async fn upload_ws(b: &Books, ws: &str, token: &str, query: &str, mime: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/w/{ws}/attachments?{query}"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", mime)
        .body(Body::from(bytes))
        .unwrap();
    let resp = b.h.app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn ok_upload(b: &Books, token: &str, query: &str, mime: &str, bytes: Vec<u8>) -> Value {
    let (st, v) = upload(b, token, query, mime, bytes).await;
    assert_eq!(st, StatusCode::OK, "{query}: {v}");
    v
}

/// The file with its headers.
async fn file(b: &Books, ws: &str, token: &str, aid: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let req = Request::builder()
        .uri(format!("/api/v1/w/{ws}/attachments/{aid}/file"))
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = b.h.app.clone().oneshot(req).await.unwrap();
    let st = resp.status();
    let headers = resp.headers().clone();
    (st, headers, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
}

fn nothing_pushed(b: &Books) {
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM tally_push", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 0, "no tally_push rows");
    assert!(b.tally.with(|m| m.requests.iter().all(|r| !r.contains("Import Data"))));
    assert!(b.h.state.0.store.read(vk_store::audit::verify).unwrap() > 0);
}

fn audit_detail(b: &Books, action: &str, entity: &str) -> Value {
    let d: String = b
        .h
        .state
        .0
        .store
        .read(|c| c.query_row("SELECT detail FROM audit_log WHERE action = ?1 AND entity_id = ?2 ORDER BY seq DESC LIMIT 1", [action, entity], |r| r.get(0)))
        .unwrap();
    serde_json::from_str(&d).unwrap()
}

fn stored_bytes(b: &Books, aid: &str) -> (Vec<u8>, String) {
    b.h.state
        .0
        .store
        .read(|c| c.query_row("SELECT bytes, sha256 FROM attachment WHERE id = ?1", [aid], |r| Ok((r.get(0)?, r.get(1)?))))
        .unwrap()
}

/// Lakshmi Stores (Sunil the salesperson's party) and Ganesh Agencies, with a product on a list.
struct Env {
    b: Books,
    lakshmi: String,
    ganesh: String,
    product: String,
    spid: String,
    sp: String,
}

async fn env() -> Env {
    let b = Books::new().await;
    b.tally.with(|m| {
        m.add_master("STOCKGROUP", "Electricals", "&#4; Primary");
        let fan = m.add_master("STOCKITEM", "Ceiling Fan", "Electricals");
        fan.qty = Some(" 12 Nos".into());
        fan.closing = "24000.00".into();
    });
    assert_eq!(b.sync().await["status"], "ok");
    let (_, ps) = b.get("/products?limit=100", &b.owner).await;
    let product = ps["products"].as_array().unwrap().iter().find(|p| p["name"] == "Ceiling Fan").map(id).unwrap();
    let (st, l) = b.post("/price-lists", &b.owner, json!({ "name": "Dealer", "gst_mode": "before" })).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    let (st, v) = b.post(&format!("/price-lists/{}/prices", id(&l)), &b.owner, json!({ "items": [{ "product_id": product, "price_paise": 240_000 }] })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let lakshmi = id(&b.party("Lakshmi Stores").await);
    let ganesh = id(&b.party("Ganesh Agencies").await);
    let (spid, sp) = b.member("sunil", "Sunil Sales", "salesperson").await;
    let (st, v) = b.patch(&format!("/parties/{lakshmi}"), &b.owner, json!({ "salesperson_id": spid })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    Env { b, lakshmi, ganesh, product, spid, sp }
}

async fn order(e: &Env, token: &str, party: &str) -> Value {
    let (st, o) = e
        .b
        .post("/sales/docs", token, json!({ "kind": "order", "submit": true, "parts": [{ "party_id": party, "lines": [{ "product_id": e.product, "qty": 1000 }] }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{o}");
    if o["status"] == "waiting_approval" {
        let (st, a) = e.b.post(&format!("/sales/docs/{}/approve", id(&o)), &e.b.owner, json!({ "version": o["version"] })).await;
        assert_eq!(st, StatusCode::OK, "{a}");
        return a;
    }
    o
}

#[tokio::test]
async fn files_on_every_kind_of_thing_are_added_listed_opened_and_removed() {
    let e = env().await;
    let b = &e.b;
    let o = order(&e, &b.owner, &e.lakshmi).await;
    assert_eq!(o["status"], "confirmed", "{o}");
    let (st, ds) = b.post("/dispatch", &b.owner, json!({ "part_id": o["parts"][0]["id"], "lines": [{ "sales_line_id": o["parts"][0]["lines"][0]["id"], "qty": 1000 }] })).await;
    assert_eq!(st, StatusCode::OK, "{ds}");
    let (st, entry) = b
        .post("/money/entries", &b.owner, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 100, "mode": "cash", "cash_bank_ledger": "Cash" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{entry}");
    let (st, v) = b.post("/visits", &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied", "outcome": "order_taken" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, vs) = b.get("/tally/vouchers", &b.owner).await;
    let guid = vs["vouchers"].as_array().unwrap().iter().find(|v| v["number"] == "S-3").unwrap()["guid"].as_str().unwrap().to_string();

    let targets = [
        ("money_entry", id(&entry)),
        ("sales_doc", id(&o)),
        ("dispatch", id(&ds)),
        ("visit", id(&v)),
        ("party", e.ganesh.clone()),
        ("tally_voucher", guid.clone()),
    ];
    for (n, (kind, tid)) in targets.iter().enumerate() {
        let token = if *kind == "visit" { &e.sp } else { &b.owner };
        let q = format!("target_kind={kind}&target_id={tid}&file_name=Bill%20{n}.pdf&caption=Signed%20copy");
        let a = ok_upload(b, token, &q, "application/pdf", pdf(100 + n)).await;
        assert_eq!(a["file_name"], format!("Bill {n}.pdf"));
        assert_eq!(a["caption"], "Signed copy");
        assert_eq!(a["status"], "active");
        assert_eq!(a["size_bytes"], 109 + n);
        assert_eq!(a["target_kind"], *kind);
        assert_eq!(a["url"], format!("/api/v1/w/{}/attachments/{}/file", b.ws, id(&a)));
        let (st, l) = b.get(&format!("/attachments?target_kind={kind}&target_id={tid}"), token).await;
        assert_eq!(st, StatusCode::OK, "{l}");
        assert_eq!(l["attachments"].as_array().unwrap().len(), 1, "{kind}: {l}");
        assert_eq!(l["max_files"], 20);
        assert_eq!(l["limits"]["image_bytes"], 5 * 1024 * 1024);
        assert_eq!(l["can_add"], true);
        let (st, h, bytes) = file(b, &b.ws, token, &id(&a)).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(bytes, pdf(100 + n));
        assert_eq!(h["content-type"], "application/pdf");
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h["cache-control"], "private, no-store");
        assert_eq!(h["content-security-policy"], "sandbox");
        assert_eq!(h["content-disposition"], format!("inline; filename=\"Bill {n}.pdf\"; filename*=UTF-8''Bill%20{n}.pdf"));
        let audit = audit_detail(b, "attachment.added", &id(&a));
        assert_eq!(audit["target_kind"], *kind);
        assert_eq!(audit["target_id"], tid.as_str());
        assert_eq!(audit["sha256"].as_str().unwrap().len(), 64);
        assert!(audit.get("bytes").is_none());
    }

    // Counts on each thing's own page.
    let (_, d) = b.get(&format!("/money/entries/{}", id(&entry)), &b.owner).await;
    assert_eq!((d["attachments_count"].clone(), d["attachments"][0]["file_name"].clone()), (json!(1), json!("Bill 0.pdf")));
    let (_, d) = b.get(&format!("/sales/docs/{}", id(&o)), &b.owner).await;
    assert_eq!((d["attachments_count"].clone(), d["parts"][0]["attachments_count"].clone()), (json!(1), json!(1)));
    let (_, d) = b.get(&format!("/dispatch/{}", id(&ds)), &b.owner).await;
    assert_eq!(d["attachments_count"], 1);
    let (_, d) = b.get(&format!("/visits/{}", id(&v)), &e.sp).await;
    assert_eq!(d["attachments_count"], 1);
    assert_eq!(d["attachments"][0]["file_name"], "Bill 3.pdf");
    let (_, d) = b.get(&format!("/tally/vouchers/{guid}"), &b.owner).await;
    assert_eq!(d["attachments_count"], 1);

    // Removing needs a reason, hides the file and keeps it with who, when and why.
    let (_, l) = b.get(&format!("/attachments?target_kind=party&target_id={}", e.ganesh), &b.owner).await;
    let aid = id(&l["attachments"][0]);
    let (st, _) = b.post(&format!("/attachments/{aid}/remove"), &b.owner, json!({ "reason": "  " })).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, r) = b.post(&format!("/attachments/{aid}/remove"), &b.owner, json!({ "reason": "Wrong party" })).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!((r["status"].as_str(), r["remove_reason"].as_str(), r["removed_by"]["name"].as_str()), (Some("removed"), Some("Wrong party"), Some("Asha Owner")));
    let (st, _) = b.post(&format!("/attachments/{aid}/remove"), &b.owner, json!({ "reason": "again" })).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, l) = b.get(&format!("/attachments?target_kind=party&target_id={}", e.ganesh), &b.owner).await;
    assert!(l["attachments"].as_array().unwrap().is_empty());
    let (_, l) = b.get(&format!("/attachments?target_kind=party&target_id={}&include_removed=1", e.ganesh), &b.owner).await;
    assert_eq!(l["attachments"][0]["status"], "removed");
    assert_eq!(audit_detail(b, "attachment.removed", &aid)["reason"], "Wrong party");
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM attachment WHERE id = ?1", [&aid], |r| r.get(0))).unwrap();
    assert_eq!(n, 1, "never erased");
    // The same file again after removal is a new file.
    let again = ok_upload(b, &b.owner, &format!("target_kind=party&target_id={}", e.ganesh), "application/pdf", pdf(104)).await;
    assert_ne!(id(&again), aid);

    // Unknown things are 404; unknown kinds are refused.
    let (st, _) = b.get("/attachments?target_kind=party&target_id=no-such-party", &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.get("/attachments?target_kind=invoice&target_id=x", &b.owner).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    nothing_pushed(b);
}

#[tokio::test]
async fn a_resend_is_kept_once_and_the_same_file_is_never_stored_twice() {
    let e = env().await;
    let b = &e.b;
    let q = |extra: &str| format!("target_kind=party&target_id={}{extra}", e.ganesh);
    let first = ok_upload(b, &b.owner, &q("&id=phone-photo-0001"), "image/png", png(None)).await;
    assert_eq!(id(&first), "phone-photo-0001");
    let again = ok_upload(b, &b.owner, &q("&id=phone-photo-0001"), "image/png", png(None)).await;
    assert_eq!(again, first, "a resend answers with the same file");
    // The same ID with other bytes, or from someone else, is a conflict.
    let (st, _) = upload(b, &b.owner, &q("&id=phone-photo-0001"), "application/pdf", pdf(3)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (st, _) = upload(b, &acct, &q("&id=phone-photo-0001"), "image/png", png(None)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // The same file under another ID: the one already there.
    let dup = ok_upload(b, &acct, &q("&id=phone-photo-0002"), "image/png", png(None)).await;
    assert_eq!(id(&dup), "phone-photo-0001");
    let (st, _) = upload(b, &b.owner, &q("&id=bad%20id%21"), "image/png", png(Some("x"))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // At most 20 active files on one thing.
    for n in 0..19 {
        ok_upload(b, &b.owner, &q(""), "application/pdf", pdf(n)).await;
    }
    let (st, v) = upload(b, &b.owner, &q(""), "application/pdf", pdf(50)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("20 files"));
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM attachment WHERE target_id = ?1", [&e.ganesh], |r| r.get(0))).unwrap();
    assert_eq!(n, 20);
    nothing_pushed(b);
}

#[tokio::test]
async fn photos_lose_gps_and_text_and_the_type_comes_from_the_bytes() {
    let e = env().await;
    let b = &e.b;
    let q = format!("target_kind=party&target_id={}&file_name=shop.jpg", e.ganesh);
    let raw = jpeg_with_gps(1);
    assert!(has(&raw, b"Exif") && has(&raw, b"GPS"));
    let a = ok_upload(b, &b.owner, &q, "image/jpeg", raw.clone()).await;
    assert_eq!((a["width"].clone(), a["height"].clone()), (json!(64), json!(48)));
    let (stored, sha) = stored_bytes(b, &id(&a));
    assert!(!has(&stored, b"Exif"), "EXIF removed");
    assert!(!has(&stored, b"GPS") && !has(&stored, &[0x88, 0x25]), "GPS removed");
    assert!(has(&stored, b"JFIF") && stored.ends_with(&[0x12, 1, 0xFF, 0x00, 0x56, 0xFF, 0xD9]), "the picture is kept");
    assert!(stored.len() < raw.len());
    use sha2::Digest;
    assert_eq!(sha, hex::encode(sha2::Sha256::digest(&stored)), "the hash is of the cleaned bytes");
    assert_eq!(a["size_bytes"], stored.len());
    let (_, _, served) = file(b, &b.ws, &b.owner, &id(&a)).await;
    assert_eq!(served, stored);

    let p = ok_upload(b, &b.owner, &format!("target_kind=party&target_id={}", e.ganesh), "image/png", png(Some("taken at 12.30N"))).await;
    let (stored, _) = stored_bytes(b, &id(&p));
    assert!(!has(&stored, b"tEXt") && !has(&stored, b"taken at") && !has(&stored, b"eXIf") && has(&stored, b"pixels"));
    assert_eq!((p["width"].clone(), p["height"].clone()), (json!(2), json!(3)));

    // The client's word is never enough: PNG bytes called a PDF, text called a photo, a cut-off
    // JPEG, a type that is not allowed.
    let tq = format!("target_kind=party&target_id={}", e.ganesh);
    for (mime, bytes) in [
        ("application/pdf", png(None)),
        ("image/jpeg", b"hello, not a photo".to_vec()),
        ("image/jpeg", vec![0xFF, 0xD8, 0xFF, 0xE1, 0x10]),
        ("image/gif", b"GIF89a....".to_vec()),
        ("text/html", b"<script>alert(1)</script>".to_vec()),
    ] {
        let (st, v) = upload(b, &b.owner, &tq, mime, bytes).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{mime}: {v}");
    }
    nothing_pushed(b);
}

#[tokio::test]
async fn size_limits_are_five_mb_for_photos_and_ten_for_pdfs() {
    let e = env().await;
    let b = &e.b;
    let q = format!("target_kind=party&target_id={}", e.ganesh);
    // A 6 MB PDF goes through (above the API's usual 1 MB body limit).
    let big = ok_upload(b, &b.owner, &q, "application/pdf", pdf(6 * 1024 * 1024)).await;
    assert_eq!(big["size_bytes"], 6 * 1024 * 1024 + 9);
    let (st, v) = upload(b, &b.owner, &q, "application/pdf", pdf(10 * 1024 * 1024)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let mut photo = jpeg_with_gps(2);
    photo.splice(photo.len() - 2..photo.len() - 2, std::iter::repeat_n(0x11, 5 * 1024 * 1024));
    let (st, v) = upload(b, &b.owner, &q, "image/jpeg", photo).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, _) = upload(b, &b.owner, &q, "application/pdf", pdf(11 * 1024 * 1024)).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE, "past the upload route's limit");
    let (st, _) = upload(b, &b.owner, &q, "application/pdf", Vec::new()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    nothing_pushed(b);
}

#[tokio::test]
async fn who_may_see_add_and_remove() {
    let e = env().await;
    let b = &e.b;
    let (_, viewer) = b.member("vera", "Vera Viewer", "viewer").await;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;

    // The salesperson adds to his own order and his own visit.
    let mine = order(&e, &e.sp, &e.lakshmi).await;
    let a = ok_upload(b, &e.sp, &format!("target_kind=sales_doc&target_id={}", id(&mine)), "image/jpeg", jpeg_with_gps(3)).await;
    let (st, v) = b.post("/visits", &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let va = ok_upload(b, &e.sp, &format!("target_kind=visit&target_id={}", id(&v)), "image/jpeg", jpeg_with_gps(4)).await;
    assert!(va["created_at"].is_number(), "the visit's person sees the time");

    // An order of a party that is not his: as if it did not exist.
    let theirs = order(&e, &b.owner, &e.ganesh).await;
    let tq = format!("target_kind=sales_doc&target_id={}", id(&theirs));
    let ta = ok_upload(b, &b.owner, &tq, "application/pdf", pdf(1)).await;
    let (st, _) = b.get(&format!("/attachments?{tq}"), &e.sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = upload(b, &e.sp, &tq, "application/pdf", pdf(2)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = file(b, &b.ws, &e.sp, &id(&ta)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.get(&format!("/attachments?target_kind=party&target_id={}", e.ganesh), &e.sp).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // A Viewer looks but does not add or remove; others' visit times stay hidden.
    let mq = format!("target_kind=sales_doc&target_id={}", id(&mine));
    let (st, l) = b.get(&format!("/attachments?{mq}"), &viewer).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!((l["can_add"].clone(), l["can_remove"].clone()), (json!(false), json!(false)));
    let (st, _) = upload(b, &viewer, &mq, "application/pdf", pdf(3)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = file(b, &b.ws, &viewer, &id(&a)).await;
    assert_eq!(st, StatusCode::OK);
    let (st, l) = b.get(&format!("/attachments?target_kind=visit&target_id={}", id(&v)), &viewer).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert!(l["attachments"][0]["created_at"].is_null(), "times of someone else's visit are hidden: {l}");
    let (st, _) = upload(b, &viewer, &format!("target_kind=visit&target_id={}", id(&v)), "application/pdf", pdf(4)).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.post(&format!("/attachments/{}/remove", id(&a)), &viewer, json!({ "reason": "no" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = b.post(&format!("/attachments/{}/remove", id(&a)), &e.sp, json!({ "reason": "no" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Warehouse staff add to a dispatch, not to an order.
    let (st, ds) = b
        .post("/dispatch", &b.owner, json!({ "part_id": mine["parts"][0]["id"], "lines": [{ "sales_line_id": mine["parts"][0]["lines"][0]["id"], "qty": 1000 }] }))
        .await;
    assert_eq!(st, StatusCode::OK, "{ds}");
    ok_upload(b, &store, &format!("target_kind=dispatch&target_id={}", id(&ds)), "image/png", png(None)).await;
    let (st, _) = upload(b, &store, &mq, "image/png", png(Some("w"))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The Accountant removes; the file is then hidden from everyone else, bytes included.
    let (st, r) = b.post(&format!("/attachments/{}/remove", id(&a)), &acct, json!({ "reason": "Blurred photo" })).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    for t in [&e.sp, &viewer] {
        let (_, l) = b.get(&format!("/attachments?{mq}&include_removed=1"), t).await;
        assert!(l["attachments"].as_array().unwrap().is_empty(), "{l}");
        let (st, _, _) = file(b, &b.ws, t, &id(&a)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
    let (_, l) = b.get(&format!("/attachments?{mq}&include_removed=1"), &acct).await;
    assert_eq!(l["attachments"][0]["remove_reason"], "Blurred photo");
    let (st, _, _) = file(b, &b.ws, &b.owner, &id(&a)).await;
    assert_eq!(st, StatusCode::OK);
    let (_, d) = b.get(&format!("/sales/docs/{}", id(&mine)), &e.sp).await;
    assert_eq!(d["attachments_count"], 0);

    // No adding to a cancelled visit.
    let (_, cv) = b.get(&format!("/visits/{}", id(&v)), &e.sp).await;
    let (st, x) = b.post(&format!("/visits/{}/cancel", id(&v)), &e.sp, json!({ "reason": "Wrong shop", "version": cv["version"] })).await;
    assert_eq!(st, StatusCode::OK, "{x}");
    let (st, _) = upload(b, &e.sp, &format!("target_kind=visit&target_id={}", id(&v)), "image/png", png(Some("late"))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let _ = &e.spid;
    nothing_pushed(b);
}

#[tokio::test]
async fn another_business_never_sees_the_files() {
    let e = env().await;
    let b = &e.b;
    let a = ok_upload(b, &b.owner, &format!("target_kind=party&target_id={}", e.ganesh), "application/pdf", pdf(5)).await;
    let (st, w) = b.h.post("/workspaces", Some(&b.owner), json!({ "name": "Vamana Enterprises" })).await;
    assert_eq!(st, StatusCode::OK, "{w}");
    let vam = id(&w);
    let (st, _, _) = file(b, &vam, &b.owner, &id(&a)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.get(&format!("/w/{vam}/attachments?target_kind=party&target_id={}", e.ganesh), &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = upload_ws(b, &vam, &b.owner, &format!("target_kind=party&target_id={}", e.ganesh), "application/pdf", pdf(6)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.h.post(&format!("/w/{vam}/attachments/{}/remove", id(&a)), Some(&b.owner), json!({ "reason": "x" })).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // The salesperson is not a member there at all.
    let (st, _, _) = file(b, &vam, &e.sp, &id(&a)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    nothing_pushed(b);
}

#[tokio::test]
async fn phase_3_money_files_move_to_the_new_table_and_both_routes_serve_them() {
    let e = env().await;
    let b = &e.b;
    let (st, entry) = b
        .post("/money/entries", &b.owner, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 100, "mode": "cash", "cash_bank_ledger": "Cash" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{entry}");
    let eid = id(&entry);
    let owner_id: String = b.h.state.0.store.read(|c| c.query_row("SELECT created_by FROM money_entry WHERE id = ?1", [&eid], |r| r.get(0))).unwrap();
    // Two Phase 3 rows (the second a copy of the first), then the upgrade's copy step.
    let sql = include_str!("../../vk-store/migrations/0020_attachments.sql");
    b.h.state
        .0
        .store
        .write(|tx| {
            for (aid, at) in [("legacy-file-0001", 1_000), ("legacy-file-0002", 2_000)] {
                tx.execute(
                    "INSERT INTO money_attachment (id, workspace_id, entry_id, file_name, mime, size_bytes, sha256, bytes, created_at, created_by)
                     VALUES (?1, ?2, ?3, 'old bill.png', 'image/png', 7, ?4, ?5, ?6, ?7)",
                    rusqlite::params![aid, b.ws, eid, "a".repeat(64), vec![0x89u8, b'P', b'N', b'G', 1, 2, 3], at, owner_id],
                )?;
            }
            // The test database already has the unique index; the upgrade makes it after the copy.
            tx.execute_batch("DROP INDEX ux_attachment_file")?;
            for stmt in sql.split(';') {
                let s: String = stmt.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
                let s = s.trim();
                if s.starts_with("INSERT INTO attachment") || s.starts_with("UPDATE attachment") || s.starts_with("CREATE UNIQUE INDEX ux_attachment_file") {
                    tx.execute_batch(s)?;
                }
            }
            Ok::<_, vk_store::Error>(())
        })
        .unwrap();
    // The upgrade gives existing businesses' built-in roles exactly what the templates give new ones.
    let grants = |b: &Books| -> Vec<(String, String, String)> {
        b.h.state
            .0
            .store
            .read(|c| {
                c.prepare("SELECT r.code, rp.action, rp.scope FROM role_permission rp JOIN role r ON r.id = rp.role_id WHERE rp.module = 'attachments' ORDER BY 1, 2")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    };
    let from_templates = grants(b);
    assert!(!from_templates.iter().any(|(code, _, _)| code == "support"));
    b.h.state
        .0
        .store
        .write(|tx| {
            tx.execute("DELETE FROM role_permission WHERE module = 'attachments'", [])?;
            for stmt in sql.split(';') {
                let s: String = stmt.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
                if s.trim().starts_with("INSERT OR IGNORE INTO role_permission") {
                    tx.execute_batch(s.trim())?;
                }
            }
            Ok::<_, vk_store::Error>(())
        })
        .unwrap();
    assert_eq!(grants(b), from_templates);

    let (_, d) = b.get(&format!("/money/entries/{eid}"), &b.owner).await;
    assert_eq!(d["attachments_count"], 1, "{d}");
    assert_eq!(d["attachments"][0]["id"], "legacy-file-0001");
    let (st, bytes) = b.h.get_bytes(&b.p("/money/attachments/legacy-file-0001"), &b.owner).await;
    assert_eq!((st, bytes.clone()), (StatusCode::OK, vec![0x89, b'P', b'N', b'G', 1, 2, 3]));
    let (st, _, new_bytes) = file(b, &b.ws, &b.owner, "legacy-file-0001").await;
    assert_eq!((st, new_bytes), (StatusCode::OK, bytes));
    let (_, l) = b.get(&format!("/attachments?target_kind=money_entry&target_id={eid}&include_removed=1"), &b.owner).await;
    let statuses: Vec<_> = l["attachments"].as_array().unwrap().iter().map(|a| (a["id"].clone(), a["status"].clone())).collect();
    assert_eq!(statuses, vec![(json!("legacy-file-0001"), json!("active")), (json!("legacy-file-0002"), json!("removed"))]);
    // The old route adds through the new table too, and refuses a file of another kind there.
    let pngb64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png(None));
    let (st, d) = b.post(&format!("/money/entries/{eid}/attachments"), &b.owner, json!({ "file_name": "new.png", "mime": "image/png", "data": pngb64 })).await;
    assert_eq!(st, StatusCode::OK, "{d}");
    assert_eq!(d["attachments_count"], 2);
    let p = ok_upload(b, &b.owner, &format!("target_kind=party&target_id={}", e.ganesh), "application/pdf", pdf(9)).await;
    let (st, _) = b.h.get_bytes(&b.p(&format!("/money/attachments/{}", id(&p))), &b.owner).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let n: i64 = b.h.state.0.store.read(|c| c.query_row("SELECT COUNT(*) FROM money_attachment", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 2, "money_attachment is left as it was");
    nothing_pushed(b);
}

#[tokio::test]
async fn offline_photos_say_the_day_they_were_taken() {
    let e = env().await;
    let b = &e.b;
    let (st, v) = b.post("/visits", &e.sp, json!({ "id": "visit-offline-0001", "party_id": e.lakshmi, "location_status": "denied", "offline": true, "written_at": days_ago(2) })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let q = format!("target_kind=visit&target_id=visit-offline-0001&id=photo-offline-0001&offline=1&written_at={}", days_ago(2));
    let a = ok_upload(b, &e.sp, &q, "image/jpeg", jpeg_with_gps(5)).await;
    assert_eq!((a["offline"].clone(), a["written_at"].clone()), (json!(true), json!(days_ago(2))));
    let audit = audit_detail(b, "attachment.added", "photo-offline-0001");
    assert_eq!((audit["offline"].clone(), audit["written_at"].clone(), audit["delay_days"].clone()), (json!(true), json!(days_ago(2)), json!(2)));
    let (st, v) = upload(b, &e.sp, "target_kind=visit&target_id=visit-offline-0001&offline=1&written_at=2026-13-40", "image/png", png(None)).await;
    assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("bad_written_at")));
    // A photo whose visit has not arrived yet waits on the phone: the server says 404.
    let (st, _) = upload(b, &e.sp, "target_kind=visit&target_id=visit-not-yet-0001&offline=1", "image/png", png(None)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    nothing_pushed(b);
}

#[tokio::test]
async fn older_money_photos_lose_gps_once_at_start_up() {
    let e = env().await;
    let b = &e.b;
    let (st, entry) = b
        .post("/money/entries", &b.owner, json!({ "kind": "expense", "expense_ledger": "Fuel", "amount_paise": 100, "mode": "cash", "cash_bank_ledger": "Cash" }))
        .await;
    assert_eq!(st, StatusCode::OK, "{entry}");
    let eid = id(&entry);
    let store = &b.h.state.0.store;
    let owner_id: String = store.read(|c| c.query_row("SELECT created_by FROM money_entry WHERE id = ?1", [&eid], |r| r.get(0))).unwrap();
    // Phase 3 rows as migration 20 copied them: a photo with GPS, the same photo with other GPS
    // (one file once cleaned), and bytes that are not a real PNG.
    let first = jpeg_with_gps(7);
    let mut second = first.clone();
    let at = second.windows(7).position(|w| w == b"12.3052").unwrap();
    second[at..at + 7].copy_from_slice(b"13.9999");
    let fake = vec![0x89u8, b'P', b'N', b'G', 1, 2, 3];
    let org: String = store.read(|c| c.query_row("SELECT organisation_id FROM workspace WHERE id = ?1", [&b.ws], |r| r.get(0))).unwrap();
    let sql = include_str!("../../vk-store/migrations/0021_attachment_cleaning.sql");
    store
        .write(|tx| {
            for (aid, mime, bytes, at) in [("legacy-gps-0001", "image/jpeg", &first, 1_000), ("legacy-gps-0002", "image/jpeg", &second, 2_000), ("legacy-bad-0003", "image/png", &fake, 3_000)] {
                use sha2::Digest;
                let sha = hex::encode(sha2::Sha256::digest(bytes));
                tx.execute(
                    "INSERT INTO money_attachment (id, workspace_id, entry_id, file_name, mime, size_bytes, sha256, bytes, created_at, created_by)
                     VALUES (?1, ?2, ?3, 'bill', ?4, ?5, ?6, ?7, ?8, ?9)",
                    rusqlite::params![aid, b.ws, eid, mime, bytes.len() as i64, sha, bytes, at, owner_id],
                )?;
                tx.execute(
                    "INSERT INTO attachment (id, organisation_id, workspace_id, target_kind, target_id, file_name, mime, size_bytes, sha256, bytes, created_at, created_by)
                     VALUES (?1, ?2, ?3, 'money_entry', ?4, 'bill', ?5, ?6, ?7, ?8, ?9, ?10)",
                    rusqlite::params![aid, org, b.ws, eid, mime, bytes.len() as i64, sha, bytes, at, owner_id],
                )?;
            }
            // Migration 21's marking step.
            let update: String = sql.split(';').map(|s| s.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n")).find(|s| s.trim().starts_with("UPDATE attachment")).unwrap();
            tx.execute_batch(update.trim())?;
            Ok::<_, vk_store::Error>(())
        })
        .unwrap();
    // A file added since Phase 5d is never touched.
    let modern = ok_upload(b, &b.owner, &format!("target_kind=money_entry&target_id={eid}"), "image/png", png(None)).await;

    assert_eq!(vk_server::api::attachments::clean_legacy_images(store).unwrap(), 2);
    let (bytes, sha) = stored_bytes(b, "legacy-gps-0001");
    assert!(!has(&bytes, b"Exif") && !has(&bytes, b"GPS") && has(&bytes, b"JFIF"));
    use sha2::Digest;
    assert_eq!(sha, hex::encode(sha2::Sha256::digest(&bytes)));
    let row = |aid: &str| -> (i64, String, i64, Option<i64>) {
        store
            .read(|c| c.query_row("SELECT size_bytes, status, clean_state, width FROM attachment WHERE id = ?1", [aid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))))
            .unwrap()
    };
    assert_eq!(row("legacy-gps-0001"), (bytes.len() as i64, "active".into(), 0, Some(64)));
    let (_, status, state, _) = row("legacy-gps-0002");
    assert_eq!((status.as_str(), state), ("removed", 0), "the same photo once cleaned is kept as removed");
    assert_eq!(stored_bytes(b, "legacy-gps-0002").0, bytes);
    let (size, status, state, _) = row("legacy-bad-0003");
    assert_eq!((size, status.as_str(), state), (7, "active", 2), "an unreadable file is left as it was");
    assert_eq!(stored_bytes(b, &id(&modern)).0, png(None));
    let audit = audit_detail(b, "attachment.legacy_cleaned", &b.ws);
    assert_eq!((audit["cleaned"].clone(), audit["unreadable"].clone(), audit["duplicates_removed"].clone()), (json!(2), json!(1), json!(1)));
    let (st, served) = b.h.get_bytes(&b.p("/money/attachments/legacy-gps-0001"), &b.owner).await;
    assert_eq!((st, served), (StatusCode::OK, bytes));

    // It runs once.
    let entries = || -> i64 { store.read(|c| c.query_row("SELECT COUNT(*) FROM audit_log WHERE action = 'attachment.legacy_cleaned'", [], |r| r.get(0))).unwrap() };
    assert_eq!(entries(), 1);
    assert_eq!(vk_server::api::attachments::clean_legacy_images(store).unwrap(), 0);
    assert_eq!(entries(), 1);
    nothing_pushed(b);
}

#[tokio::test]
async fn people_who_remove_files_reach_visit_files_without_seeing_routes() {
    let e = env().await;
    let b = &e.b;
    let (_, acct) = b.member("acct", "Ravi Accountant", "accountant").await;
    let (_, store) = b.member("gopal", "Gopal Stores", "warehouse_staff").await;
    let (_, viewer) = b.member("vera", "Vera Viewer", "viewer").await;
    let (st, v) = b.post("/visits", &e.sp, json!({ "party_id": e.lakshmi, "location_status": "denied" })).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = b.get(&format!("/visits/{}", id(&v)), &acct).await;
    assert_eq!(st, StatusCode::NOT_FOUND, "the Accountant still cannot open the visit itself");
    let q = format!("target_kind=visit&target_id={}", id(&v));
    let a = ok_upload(b, &e.sp, &q, "image/jpeg", jpeg_with_gps(8)).await;

    let (st, l) = b.get(&format!("/attachments?{q}"), &acct).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!((l["can_add"].clone(), l["can_remove"].clone()), (json!(false), json!(true)));
    assert!(l["attachments"][0]["created_at"].is_null(), "visit times stay hidden: {l}");
    let (st, _, _) = file(b, &b.ws, &acct, &id(&a)).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = upload(b, &acct, &q, "image/png", png(None)).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "listing and removing only, never adding");
    let (st, r) = b.post(&format!("/attachments/{}/remove", id(&a)), &acct, json!({ "reason": "Customer's face in the photo" })).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert!(r["removed_at"].is_null());
    let (_, l) = b.get(&format!("/attachments?{q}&include_removed=1"), &acct).await;
    assert_eq!(l["attachments"][0]["status"], "removed");

    // Nobody else gets wider access: no routes.view and no attachments.delete is still 404.
    let (st, _) = b.get(&format!("/attachments?{q}"), &store).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = b.post(&format!("/attachments/{}/remove", id(&a)), &viewer, json!({ "reason": "x" })).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    nothing_pushed(b);
}
