//! Talking to Tally over HTTP. Tally answers one request at a time, so callers should not
//! send requests in parallel to the same Tally; the server's sync keeps one at a time.

use std::time::Duration;

use serde::Serialize;

use crate::error::{Result, TallyError};
use crate::model::*;
use crate::parse;
use crate::request::{self, MasterKind};
use crate::xml::{self, Node};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Product {
    TallyPrime,
    TallyErp9,
    Unknown,
}

impl Product {
    pub fn label(self) -> &'static str {
        match self {
            Product::TallyPrime => "TallyPrime",
            Product::TallyErp9 => "Tally.ERP 9",
            Product::Unknown => "Tally",
        }
    }

    pub fn from_code(s: &str) -> Product {
        match s {
            "tally_prime" => Product::TallyPrime,
            "tally_erp9" => Product::TallyErp9,
            _ => Product::Unknown,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Product::TallyPrime => "tally_prime",
            Product::TallyErp9 => "tally_erp9",
            Product::Unknown => "unknown",
        }
    }
}

#[derive(Clone)]
pub struct TallyClient {
    http: reqwest::Client,
    url: String,
}

impl TallyClient {
    /// `host` is a name or IP address of the PC running Tally; `port` is Tally's
    /// connectivity port (9000 unless changed in Tally's settings).
    pub fn new(host: &str, port: u16, timeout: Duration) -> Result<Self> {
        let host = host.trim();
        if host.is_empty()
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
        {
            return Err(TallyError::Network(format!("not a valid PC address: {host}")));
        }
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .map_err(|e| TallyError::Network(e.to_string()))?;
        let url = if host.contains(':') && !host.starts_with('[') {
            format!("http://[{host}]:{port}")
        } else {
            format!("http://{host}:{port}")
        };
        Ok(Self { http, url })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Is Tally there, and which product? Tally answers a plain GET with
    /// "<RESPONSE>TallyPrime Server is Running</RESPONSE>" (or "Tally.ERP 9 ...").
    pub async fn ping(&self) -> Result<Product> {
        let res = self.http.get(&self.url).send().await.map_err(|e| self.map(e))?;
        let body = res.bytes().await.map_err(|e| self.map(e))?;
        let text = xml::decode(&body).to_ascii_lowercase();
        Ok(if text.contains("tallyprime") || text.contains("tally prime") {
            Product::TallyPrime
        } else if text.contains("erp 9") || text.contains("erp9") {
            Product::TallyErp9
        } else if text.contains("running") {
            Product::Unknown
        } else {
            return Err(TallyError::BadReply(
                "something answered on this port, but it is not Tally".into(),
            ));
        })
    }

    /// Send one request and return the parsed reply, with Tally's own errors surfaced.
    pub async fn send(&self, body: &str, company: Option<&str>) -> Result<Node> {
        let (bytes, content_type) = if body.is_ascii() {
            (body.as_bytes().to_vec(), "text/xml; charset=utf-8")
        } else {
            // Non-English company or ledger names: UTF-16 is understood by both products.
            let mut b = vec![0xFF, 0xFE];
            for u in body.encode_utf16() {
                b.extend_from_slice(&u.to_le_bytes());
            }
            (b, "text/xml; charset=utf-16")
        };
        let res = self
            .http
            .post(&self.url)
            .header("Content-Type", content_type)
            .body(bytes)
            .send()
            .await
            .map_err(|e| self.map(e))?;
        let raw = res.bytes().await.map_err(|e| self.map(e))?;
        let root = xml::parse(&raw)?;
        if let Some(err) = parse::reply_error(&root) {
            let lower = err.to_ascii_lowercase();
            if lower.contains("svcurrentcompany") || lower.contains("could not find company") {
                return Err(TallyError::CompanyNotLoaded(
                    company.unwrap_or_default().to_string(),
                ));
            }
            return Err(TallyError::Tally(err));
        }
        Ok(root)
    }

    pub async fn companies(&self) -> Result<Vec<Company>> {
        let root = self.send(&request::companies(), None).await?;
        Ok(parse::companies(&root))
    }

    /// The company by GUID (preferred) or name, if it is open in Tally.
    pub async fn company(&self, name: &str, guid: Option<&str>) -> Result<Company> {
        let list = self.companies().await?;
        list.into_iter()
            .find(|c| match guid {
                Some(g) if !g.is_empty() => c.guid == g,
                _ => c.name == name,
            })
            .ok_or_else(|| TallyError::CompanyNotLoaded(name.to_string()))
    }

    pub async fn masters_raw(
        &self,
        kind: MasterKind,
        product: Product,
        company: &str,
        after: Option<i64>,
    ) -> Result<Node> {
        self.send(&request::masters(kind, product, company, after), Some(company))
            .await
    }

    pub async fn vouchers(
        &self,
        company: &str,
        from: &str,
        to: &str,
        after: Option<i64>,
    ) -> Result<Vec<Voucher>> {
        let root = self
            .send(&request::vouchers(company, from, to, after), Some(company))
            .await?;
        Ok(parse::vouchers(&root))
    }

    pub async fn voucher_ids(&self, company: &str, from: &str, to: &str) -> Result<Vec<VoucherId>> {
        let root = self
            .send(&request::voucher_ids(company, from, to), Some(company))
            .await?;
        Ok(parse::voucher_ids(&root))
    }

    pub async fn master_guids(&self, kind: MasterKind, company: &str) -> Result<Vec<String>> {
        let root = self
            .send(&request::master_ids(kind, company), Some(company))
            .await?;
        let tag = kind.tally_type().to_ascii_uppercase();
        Ok(parse::heads(&root, &tag).into_iter().map(|h| h.guid).collect())
    }

    fn map(&self, e: reqwest::Error) -> TallyError {
        if e.is_timeout() {
            TallyError::Timeout
        } else if e.is_connect() {
            TallyError::NotRunning(self.url.clone())
        } else {
            TallyError::Network(e.to_string())
        }
    }
}
