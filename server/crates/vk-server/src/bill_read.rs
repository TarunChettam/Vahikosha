//! Reading supplier bills (purchase bill by scan, P1): the GST e-invoice QR code, and the pages
//! read by Claude through the official `anthropic` SDK.
//!
//! The reader sits behind the [`BillReader`] trait so tests use a stand-in and never call the
//! network. The API key is passed in per reading, read from the encrypted database; it is never
//! logged, never put in an error message and never returned. Bill images are never logged.
//!
//! The QR code's signature is not verified in P1: the screens say "read from QR", not "verified".

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

/// How long one reading may take before it fails with a plain message.
pub const READ_TIMEOUT: Duration = Duration::from_secs(120);
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
/// Largest pages sent for reading together (base64 grows them by a third; the API takes 32 MB).
pub const MAX_READ_BYTES: usize = 20 * 1024 * 1024;
/// Photos larger than this (long edge, pixels) or heavier than SHRINK_BYTES are made smaller
/// before reading: the API refuses very large images, and bills stay legible at this size.
pub const SHRINK_EDGE: u32 = 2400;
pub const SHRINK_BYTES: usize = 3_500_000;
/// Largest picture decoded (each side, pixels) and the most memory one decode may take. Larger
/// pictures are not decoded at all (no QR search, sent for reading as they are).
pub const MAX_DECODE_EDGE: u32 = 10_000;
pub const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;
/// Readings that run at the same time; more wait their turn.
pub const READS_AT_ONCE: usize = 2;
pub static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(READS_AT_ONCE);

/// Decode a picture within MAX_DECODE_EDGE and MAX_DECODE_ALLOC (a small file can claim a huge
/// picture). None when it cannot be decoded or is too large.
pub fn decode_image(bytes: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().ok()
}

/// The fields a printed column can mean.
pub const FIELDS: &[&str] = &[
    "description",
    "hsn",
    "qty",
    "unit",
    "rate",
    "discount",
    "gst_rate",
    "taxable",
    "tax",
    "amount",
    "batch",
    "expiry",
    "mrp",
    "free_qty",
    "serial",
    "model",
    "colour",
    "size",
    "extra",
];

/// One page of the bill: a photo (JPEG, PNG or WebP) or a PDF.
#[derive(Clone)]
pub struct Page {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// What a reading needs. Holds the API key: deliberately not `Debug`.
pub struct ReadRequest {
    pub api_key: String,
    pub model: String,
    pub pages: Vec<Page>,
}

/// A failed reading, in plain words for the person (never containing the key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFailure(pub String);

/// What the reader saw. Amounts, quantities and rates are text as printed ("1,234.50"); the server
/// turns them into paise and thousandths.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReadBill {
    pub kind: Option<String>,
    pub supplier_name: Option<String>,
    pub supplier_gstin: Option<String>,
    pub buyer_gstin: Option<String>,
    pub bill_no: Option<String>,
    pub bill_date: Option<String>,
    pub irn: Option<String>,
    pub taxable: Option<String>,
    pub cgst: Option<String>,
    pub sgst: Option<String>,
    pub igst: Option<String>,
    pub cess: Option<String>,
    pub other_charges: Option<String>,
    pub round_off: Option<String>,
    pub total: Option<String>,
    pub columns: Vec<ReadColumn>,
    pub lines: Vec<ReadLine>,
    /// Header field names the reader was unsure of.
    pub unsure_fields: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReadColumn {
    pub heading: String,
    pub field: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReadLine {
    /// One value per column, in the columns' order (null where the cell is empty).
    pub cells: Vec<Option<String>>,
    /// Headings of this line's cells the reader was unsure of.
    pub unsure: Vec<String>,
}

pub type ReadFuture<'a> = Pin<Box<dyn Future<Output = Result<ReadBill, ReadFailure>> + Send + 'a>>;

/// Reads a bill's pages. The server holds one, replaceable in tests.
pub trait BillReader: Send + Sync + 'static {
    fn read(&self, req: ReadRequest) -> ReadFuture<'_>;
}

// ---------- the prompt and the output schema ----------

pub const SYSTEM_PROMPT: &str = "You read Indian GST purchase bills (tax invoices) from photos or PDFs for a distributor's \
office. Report exactly what is printed. Never invent, guess or calculate a value that is not printed: leave it null instead. \
Copy amounts, quantities and rates as printed (digits, decimal point and commas; no currency symbols). Dates as YYYY-MM-DD.";

pub const USER_PROMPT: &str = "Read this supplier bill. All pages belong to one bill.\n\
1. Header: supplier name and GSTIN (the seller), buyer GSTIN (the bill-to party), bill (invoice) number, bill date, IRN if \
printed, and the bill totals: taxable value, CGST, SGST, IGST, cess, other charges (freight, packing and the like, together), \
round off (negative when it reduces the total) and the grand total. kind is \"goods\" for stock bought for resale or use, \
\"expense\" for services and expenses (rent, freight bills, repairs).\n\
2. The item table: list every column of the item table, including the supplier's own custom columns, in printed order. \
Keep each heading exactly as printed. Map each heading to the field it means, or \"extra\" when none fits: description, hsn, \
qty, unit, rate, discount (percent or amount), gst_rate (percent), taxable (value before tax), tax (GST amount of the line), \
amount (line total), batch, expiry, mrp, free_qty, serial, model, colour, size. Use each field for at most one column, except \
tax and extra.\n\
3. Lines: one entry per item row, with one cell per column in the same order as the columns (null for an empty cell). Do not \
include sub-total, tax summary or total rows as lines.\n\
4. Mark what you are unsure of: header field names in unsure_fields, and for each line the headings of unsure cells. A \
blurred, cut-off or handwritten value is unsure. Never fill in a value you cannot read.";

fn nullable_string() -> Value {
    json!({ "type": ["string", "null"] })
}

/// The JSON schema of the reply (structured outputs).
pub fn output_schema() -> Value {
    let mut props = serde_json::Map::new();
    props.insert(
        "kind".into(),
        json!({ "type": "string", "enum": ["goods", "expense"] }),
    );
    for f in [
        "supplier_name",
        "supplier_gstin",
        "buyer_gstin",
        "bill_no",
        "bill_date",
        "irn",
        "taxable",
        "cgst",
        "sgst",
        "igst",
        "cess",
        "other_charges",
        "round_off",
        "total",
    ] {
        props.insert(f.into(), nullable_string());
    }
    props.insert(
        "columns".into(),
        json!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": { "heading": { "type": "string" }, "field": { "type": "string", "enum": FIELDS } },
                "required": ["heading", "field"],
                "additionalProperties": false
            }
        }),
    );
    props.insert(
        "lines".into(),
        json!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "cells": { "type": "array", "items": nullable_string() },
                    "unsure": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["cells", "unsure"],
                "additionalProperties": false
            }
        }),
    );
    props.insert(
        "unsure_fields".into(),
        json!({ "type": "array", "items": { "type": "string" } }),
    );
    let required: Vec<String> = props.keys().cloned().collect();
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

// ---------- reading with Claude ----------

/// Reads bills with Claude through the official SDK.
pub struct ClaudeReader;

impl BillReader for ClaudeReader {
    fn read(&self, req: ReadRequest) -> ReadFuture<'_> {
        Box::pin(read_with_claude(req))
    }
}

async fn read_with_claude(req: ReadRequest) -> Result<ReadBill, ReadFailure> {
    use anthropic::types::messages::{
        Base64ImageSourceMediaType, ContentBlock, ContentBlockParam, DocumentBlockParam,
        DocumentBlockParamSource, EffortLevel, ImageBlockParam, ImageBlockParamSource,
        JsonOutputFormat, MessageCreateParams, MessageParam, OutputConfig, StopReason,
        TextBlockParam, ThinkingConfigAdaptive,
    };

    // The server uses rustls with the ring provider everywhere (no aws-lc). Installing it twice is
    // harmless; the first one stays.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = anthropic::Client::builder()
        .api_key(req.api_key)
        .timeout(READ_TIMEOUT)
        .total_timeout(READ_TIMEOUT + Duration::from_secs(30))
        .max_retries(1)
        .build()
        .map_err(|_| ReadFailure("The saved API key could not be used. The Owner can save it again in purchase settings.".into()))?;

    let pages = tokio::task::spawn_blocking(move || {
        req.pages
            .into_iter()
            .map(shrink_for_reading)
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|_| ReadFailure("The pages could not be prepared for reading. Try again.".into()))?;
    if pages.iter().map(|p| p.bytes.len()).sum::<usize>() > MAX_READ_BYTES {
        return Err(ReadFailure(
            "The pages are too large to read together. Use fewer or smaller pages.".into(),
        ));
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut content: Vec<ContentBlockParam> = Vec::new();
    for p in &pages {
        let data = b64.encode(&p.bytes);
        let block: ContentBlockParam = match p.mime.as_str() {
            "application/pdf" => {
                DocumentBlockParam::new(DocumentBlockParamSource::base64(data)).into()
            }
            "image/png" => ImageBlockParam::new(ImageBlockParamSource::base64(
                data,
                Base64ImageSourceMediaType::Png,
            ))
            .into(),
            "image/webp" => ImageBlockParam::new(ImageBlockParamSource::base64(
                data,
                Base64ImageSourceMediaType::WebP,
            ))
            .into(),
            _ => ImageBlockParam::new(ImageBlockParamSource::base64(
                data,
                Base64ImageSourceMediaType::Jpeg,
            ))
            .into(),
        };
        content.push(block);
    }
    content.push(TextBlockParam::new(USER_PROMPT).into());

    let params = MessageCreateParams::new(req.model.as_str(), [MessageParam::user(content)], 16000)
        .system(SYSTEM_PROMPT)
        .thinking(ThinkingConfigAdaptive::new())
        .output_config(
            OutputConfig::new()
                .effort(EffortLevel::Medium)
                .format(JsonOutputFormat::new(output_schema())),
        );

    let message = match tokio::time::timeout(
        READ_TIMEOUT + Duration::from_secs(35),
        client.messages().create(params),
    )
    .await
    {
        Err(_) => {
            return Err(ReadFailure(
                "Reading took too long and was stopped. Try reading it again.".into(),
            ));
        }
        Ok(Err(e)) => return Err(call_failure(&e)),
        Ok(Ok(m)) => m,
    };
    match message.stop_reason {
        Some(StopReason::Refusal) => {
            return Err(ReadFailure(
                "Claude declined to read this bill. Enter it by hand, or try clearer photos."
                    .into(),
            ));
        }
        Some(StopReason::MaxTokens) => {
            return Err(ReadFailure(
                "The bill has too many lines to read in one go. Enter the rest by hand.".into(),
            ));
        }
        _ => {}
    }
    let text: String = message
        .content
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect();
    serde_json::from_str::<ReadBill>(&text)
        .map_err(|_| ReadFailure("The reading came back incomplete. Try reading it again.".into()))
}

/// A plain message for a failed call, by kind only (an error's own text is never shown or logged,
/// so nothing sent with the request can leak through it).
fn call_failure(e: &anthropic::CallError) -> ReadFailure {
    use anthropic::{ApiErrorKind, CallError};
    let msg = match e {
        CallError::Api(api) => {
            tracing::warn!(
                status = api.status().as_u16(),
                "bill reading: the Claude API returned an error"
            );
            match api.kind() {
                ApiErrorKind::Authentication | ApiErrorKind::PermissionDenied => {
                    "The API key was refused. The Owner can save a new key in purchase settings."
                }
                ApiErrorKind::PaymentRequired => {
                    "The Claude account has no credit left. The Owner can check the account's billing."
                }
                ApiErrorKind::NotFound => {
                    "The model in purchase settings was not found. The Owner can choose another model."
                }
                ApiErrorKind::RateLimit
                | ApiErrorKind::Overloaded
                | ApiErrorKind::ServiceUnavailable => {
                    "Claude is busy right now. Try reading it again in a few minutes."
                }
                ApiErrorKind::ContentTooLarge => {
                    "The pages are too large to read. Use smaller photos or fewer pages."
                }
                ApiErrorKind::BadRequest | ApiErrorKind::UnprocessableEntity => {
                    "Claude could not read these pages. Check that they are clear photos or a proper PDF, then try again."
                }
                _ => "Claude could not read the bill just now. Try reading it again.",
            }
        }
        CallError::Timeout(_) => {
            tracing::warn!("bill reading: timed out");
            "Reading took too long and was stopped. Try reading it again."
        }
        CallError::Connection(_) => {
            tracing::warn!("bill reading: could not reach the Claude API");
            "The server could not reach Claude. Check the server's internet connection, then try again."
        }
        _ => {
            tracing::warn!("bill reading: the call failed");
            "Claude could not read the bill just now. Try reading it again."
        }
    };
    ReadFailure(msg.into())
}

/// A photo too large for reading, made smaller (JPEG, long edge SHRINK_EDGE). PDFs and photos
/// that are small enough, or cannot be decoded, are sent as they are.
pub fn shrink_for_reading(p: Page) -> Page {
    if !p.mime.starts_with("image/") {
        return p;
    }
    let Some(img) = decode_image(&p.bytes) else {
        return p;
    };
    let (w, h) = (img.width(), img.height());
    if w.max(h) <= SHRINK_EDGE && p.bytes.len() <= SHRINK_BYTES {
        return p;
    }
    let img = if w.max(h) > SHRINK_EDGE {
        img.resize(
            SHRINK_EDGE,
            SHRINK_EDGE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    match img.to_rgb8().write_with_encoder(enc) {
        Ok(()) => Page {
            mime: "image/jpeg".into(),
            bytes: out,
        },
        Err(_) => p,
    }
}

// ---------- the e-invoice QR code ----------

/// The fields of a GST e-invoice QR code (the signed JWT's "data"), as printed by the IRP.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QrInvoice {
    pub seller_gstin: Option<String>,
    pub buyer_gstin: Option<String>,
    pub doc_no: Option<String>,
    pub doc_type: Option<String>,
    /// YYYY-MM-DD (the QR says dd/mm/yyyy).
    pub doc_date: Option<String>,
    /// Paise.
    pub total: Option<i64>,
    pub item_count: Option<i64>,
    pub main_hsn: Option<String>,
    pub irn: Option<String>,
    pub irn_date: Option<String>,
    /// The decoded data object, kept as it was.
    pub raw: Value,
}

/// Decode an e-invoice QR's text: a JWT whose middle part (base64url JSON) has a "data" field that
/// is itself JSON. Returns None for any other QR (a UPI code, a link...). The signature is not
/// checked.
pub fn decode_einvoice_qr(text: &str) -> Option<QrInvoice> {
    let mut parts = text.trim().split('.');
    let (_, payload, _) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    let data: Value = match &claims["data"] {
        Value::String(s) => serde_json::from_str(s).ok()?,
        Value::Object(_) => claims["data"].clone(),
        _ => return None,
    };
    if !data.is_object() {
        return None;
    }
    let s = |k: &str| match &data[k] {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let q = QrInvoice {
        seller_gstin: s("SellerGstin").map(|g| g.to_uppercase()),
        buyer_gstin: s("BuyerGstin").map(|g| g.to_uppercase()),
        doc_no: s("DocNo"),
        doc_type: s("DocTyp"),
        doc_date: s("DocDt").and_then(|d| dmy_to_iso(&d)),
        total: s("TotInvVal").and_then(|t| parse_scaled(&t, 2)),
        item_count: s("ItemCnt").and_then(|n| n.parse().ok()),
        main_hsn: s("MainHsnCode"),
        irn: s("Irn"),
        irn_date: s("IrnDt"),
        raw: data.clone(),
    };
    // A JWT that is not an e-invoice: nothing useful in it.
    if q.seller_gstin.is_none() && q.doc_no.is_none() && q.irn.is_none() {
        return None;
    }
    Some(q)
}

/// dd/mm/yyyy (or dd-mm-yyyy) to YYYY-MM-DD.
pub fn dmy_to_iso(s: &str) -> Option<String> {
    let p: Vec<&str> = s.trim().split(['/', '-', '.']).collect();
    if p.len() != 3 {
        return None;
    }
    let (d, m, y): (u32, u32, i32) = (p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?);
    if p[0].len() == 4 {
        // Already year first.
        let (y, m, d): (i32, u32, u32) =
            (p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?);
        return valid_ymd(y, m, d);
    }
    valid_ymd(y, m, d)
}

fn valid_ymd(y: i32, m: u32, d: u32) -> Option<String> {
    let month = time::Month::try_from(u8::try_from(m).ok()?).ok()?;
    time::Date::from_calendar_date(y, month, u8::try_from(d).ok()?).ok()?;
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Find QR codes in an image and return their texts. Images that cannot be decoded give none.
pub fn qr_texts(bytes: &[u8]) -> Vec<String> {
    let Some(img) = decode_image(bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // Very large photos: try a smaller copy too, which finds codes the full size misses (and is
    // faster when the code is big).
    let mut tries = vec![img.to_luma8()];
    let (w, h) = (img.width(), img.height());
    if w.max(h) > 1600 {
        let scale = 1600.0 / w.max(h) as f32;
        let small = image::imageops::resize(
            &tries[0],
            ((w as f32 * scale) as u32).max(1),
            ((h as f32 * scale) as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
        tries.push(small);
    }
    for luma in tries {
        let mut prepared = rqrr::PreparedImage::prepare(luma);
        for grid in prepared.detect_grids() {
            if let Ok((_, text)) = grid.decode()
                && !out.contains(&text)
            {
                out.push(text);
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// The first e-invoice QR found on these pages (photos only; PDFs are not rasterised in P1).
pub fn find_einvoice(pages: &[Page]) -> Option<QrInvoice> {
    pages
        .iter()
        .filter(|p| p.mime.starts_with("image/"))
        .flat_map(|p| qr_texts(&p.bytes))
        .find_map(|t| decode_einvoice_qr(&t))
}

// ---------- numbers as printed ----------

/// "1,23,456.789" -> scaled integer with `digits` decimals, rounded half away from zero.
/// Currency signs, "Rs", spaces and commas are ignored; "(12.00)" and "12.00-" are negative.
pub fn parse_scaled(s: &str, digits: u32) -> Option<i64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let mut neg = false;
    let mut t = t.to_string();
    if t.starts_with('(') && t.ends_with(')') {
        neg = true;
        t = t[1..t.len() - 1].to_string();
    }
    let t = t.replace(['₹', ',', ' ', '\u{a0}'], "");
    let t = t
        .trim_start_matches("Rs.")
        .trim_start_matches("Rs")
        .trim_start_matches("INR")
        .trim();
    let mut t = t.to_string();
    if t.ends_with('-') {
        neg = !neg;
        t.pop();
    }
    if let Some(r) = t.strip_prefix('-') {
        neg = !neg;
        t = r.to_string();
    } else if let Some(r) = t.strip_prefix('+') {
        t = r.to_string();
    }
    let (int, frac) = match t.split_once('.') {
        Some((a, b)) => (a, b),
        None => (t.as_str(), ""),
    };
    if (int.is_empty() && frac.is_empty())
        || !int.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if int.len() > 15 {
        return None;
    }
    let mut v: i128 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let scale = 10i128.pow(digits);
    v *= scale;
    let f: Vec<u8> = frac.bytes().map(|b| b - b'0').collect();
    let mut add: i128 = 0;
    for i in 0..digits as usize {
        add = add * 10 + *f.get(i).unwrap_or(&0) as i128;
    }
    if f.get(digits as usize).is_some_and(|d| *d >= 5) {
        add += 1;
    }
    v += add;
    let v = i64::try_from(v).ok()?;
    Some(if neg { -v } else { v })
}

/// A quantity as printed ("10", "2.5 KG", "12 Nos") -> thousandths and the unit after it.
pub fn parse_qty(s: &str) -> (Option<i64>, Option<String>) {
    let t = s.trim();
    let end = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(t.len());
    let unit = t[end..].trim().trim_start_matches('.').trim();
    let unit = (!unit.is_empty() && unit.len() <= 30).then(|| unit.to_string());
    (parse_scaled(&t[..end], 3), unit)
}

/// A percentage as printed ("18", "18%", "2.5 %") -> basis points.
pub fn parse_percent(s: &str) -> Option<i64> {
    parse_scaled(s.trim().trim_end_matches('%').trim(), 2).filter(|v| (0..=10_000).contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_printed() {
        assert_eq!(parse_scaled("1,23,456.78", 2), Some(12_345_678));
        assert_eq!(parse_scaled("₹ 1,000", 2), Some(100_000));
        assert_eq!(parse_scaled("Rs. 99.995", 2), Some(10_000));
        assert_eq!(parse_scaled("-0.40", 2), Some(-40));
        assert_eq!(parse_scaled("(0.40)", 2), Some(-40));
        assert_eq!(parse_scaled("0.40-", 2), Some(-40));
        assert_eq!(parse_scaled("abc", 2), None);
        assert_eq!(parse_scaled("", 2), None);
        assert_eq!(parse_qty("2.5 KG"), (Some(2500), Some("KG".into())));
        assert_eq!(parse_qty("12"), (Some(12000), None));
        assert_eq!(parse_percent("18%"), Some(1800));
        assert_eq!(parse_percent("2.5 %"), Some(250));
        assert_eq!(parse_percent("180"), None);
        assert_eq!(dmy_to_iso("05/04/2026"), Some("2026-04-05".into()));
        assert_eq!(dmy_to_iso("31/02/2026"), None);
    }

    fn jwt(data: &Value) -> String {
        let b = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let claims = json!({ "iss": "NIC", "data": data.to_string() });
        format!(
            "{}.{}.{}",
            b.encode(br#"{"alg":"RS256","typ":"JWT"}"#),
            b.encode(claims.to_string()),
            b.encode(b"signature")
        )
    }

    #[test]
    fn einvoice_qr_payload_decodes() {
        let data = json!({
            "SellerGstin": "29abcde1234f1z5", "BuyerGstin": "27AAPFU0939F1ZV", "DocNo": "INV/0042", "DocTyp": "INV",
            "DocDt": "05/12/2026", "TotInvVal": 23600.5, "ItemCnt": 2, "MainHsnCode": "8414", "Irn": "abc123", "IrnDt": "2026-12-05 10:00:00"
        });
        let q = decode_einvoice_qr(&jwt(&data)).unwrap();
        assert_eq!(q.seller_gstin.as_deref(), Some("29ABCDE1234F1Z5"));
        assert_eq!(q.buyer_gstin.as_deref(), Some("27AAPFU0939F1ZV"));
        assert_eq!(q.doc_no.as_deref(), Some("INV/0042"));
        assert_eq!(q.doc_date.as_deref(), Some("2026-12-05"));
        assert_eq!(q.total, Some(2_360_050));
        assert_eq!(q.item_count, Some(2));
        assert_eq!(q.irn.as_deref(), Some("abc123"));
        assert_eq!(q.raw["MainHsnCode"], "8414");
        // Not an e-invoice: a UPI link, a JWT about something else, rubbish.
        assert!(decode_einvoice_qr("upi://pay?pa=shop@bank").is_none());
        assert!(decode_einvoice_qr(&jwt(&json!({ "hello": 1 }))).is_none());
        assert!(decode_einvoice_qr("a.b.c").is_none());
    }

    #[test]
    fn large_photos_are_made_smaller_for_reading() {
        let big = image::RgbImage::from_pixel(3000, 1000, image::Rgb([200, 200, 200]));
        let mut png = std::io::Cursor::new(Vec::new());
        big.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let p = shrink_for_reading(Page {
            mime: "image/png".into(),
            bytes: png.into_inner(),
        });
        assert_eq!(p.mime, "image/jpeg");
        let back = image::load_from_memory(&p.bytes).unwrap();
        assert_eq!((back.width(), back.height()), (2400, 800));
        let pdf = shrink_for_reading(Page {
            mime: "application/pdf".into(),
            bytes: b"%PDF-1.7".to_vec(),
        });
        assert_eq!(pdf.bytes, b"%PDF-1.7");
    }

    #[test]
    fn pictures_beyond_the_limits_are_not_decoded() {
        let png = |w: u32, h: u32| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::GrayImage::from_pixel(w, h, image::Luma([255]))
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            out.into_inner()
        };
        assert!(decode_image(&png(MAX_DECODE_EDGE, 1)).is_some());
        let wide = png(MAX_DECODE_EDGE + 1, 1);
        assert!(decode_image(&wide).is_none(), "too wide: never decoded");
        assert!(qr_texts(&wide).is_empty());
        let p = shrink_for_reading(Page {
            mime: "image/png".into(),
            bytes: wide.clone(),
        });
        assert_eq!(p.bytes, wide, "sent as it is, not decoded");
    }

    #[test]
    fn schema_lists_every_field_as_required() {
        let s = output_schema();
        assert_eq!(s["additionalProperties"], false);
        assert_eq!(
            s["required"].as_array().unwrap().len(),
            s["properties"].as_object().unwrap().len()
        );
        assert_eq!(
            s["properties"]["columns"]["items"]["properties"]["field"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            FIELDS.len()
        );
    }
}
