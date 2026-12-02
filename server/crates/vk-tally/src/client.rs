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

/// Request bytes: plain for ASCII; UTF-16 for non-English names (both products understand it).
fn encode(body: &str) -> (Vec<u8>, &'static str) {
    if body.is_ascii() {
        (body.as_bytes().to_vec(), "text/xml; charset=utf-8")
    } else {
        let mut b = vec![0xFF, 0xFE];
        for u in body.encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        (b, "text/xml; charset=utf-16")
    }
}

#[derive(Clone)]
pub struct TallyClient {
    host: String,
    port: u16,
    timeout: Duration,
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
            return Err(TallyError::Network(format!(
                "not a valid PC address: {host}"
            )));
        }
        let url = if host.contains(':') && !host.starts_with('[') {
            format!("http://[{host}]:{port}")
        } else {
            format!("http://{host}:{port}")
        };
        Ok(Self {
            host: host.trim_matches(['[', ']']).to_string(),
            port,
            timeout,
            url,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Is Tally there, and which product? Tally answers a plain GET with
    /// "<RESPONSE>TallyPrime Server is Running</RESPONSE>" (or "Tally.ERP 9 ...").
    pub async fn ping(&self) -> Result<Product> {
        let body = self.http("GET", None, &[]).await?;
        let text = xml::decode(&body).to_ascii_lowercase();
        Ok(
            if text.contains("tallyprime") || text.contains("tally prime") {
                Product::TallyPrime
            } else if text.contains("erp 9") || text.contains("erp9") {
                Product::TallyErp9
            } else if text.contains("running") {
                Product::Unknown
            } else {
                return Err(TallyError::BadReply(
                    "something answered on this port, but it is not Tally".into(),
                ));
            },
        )
    }

    /// Send one request and return the parsed reply, with Tally's own errors surfaced.
    pub async fn send(&self, body: &str, company: Option<&str>) -> Result<Node> {
        let (bytes, content_type) = encode(body);
        let raw = self.http("POST", Some(content_type), &bytes).await?;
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
        self.send(
            &request::masters(kind, product, company, after),
            Some(company),
        )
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
        Ok(parse::heads(&root, &tag)
            .into_iter()
            .map(|h| h.guid)
            .collect())
    }

    /// Name and GUID of every master of a kind.
    pub async fn master_heads(&self, kind: MasterKind, company: &str) -> Result<Vec<MasterHead>> {
        let root = self
            .send(&request::master_ids(kind, company), Some(company))
            .await?;
        Ok(parse::heads(&root, &kind.tally_type().to_ascii_uppercase()))
    }

    /// Stock in one godown, by item and batch, as Tally works it out.
    pub async fn godown_batches(&self, company: &str, godown: &str) -> Result<Vec<GodownStock>> {
        let root = self
            .send(&request::godown_batches(company, godown), Some(company))
            .await?;
        Ok(parse::godown_batches(&root, godown))
    }

    /// Send an import ("Push to Tally"). Tally's refusals come back in the result, not as errors.
    pub async fn import(&self, body: &str) -> Result<crate::push::ImportResult> {
        let bytes = encode(body);
        let raw = self.http("POST", Some(bytes.1), &bytes.0).await?;
        let root = xml::parse(&raw)?;
        Ok(crate::push::import_result(&root))
    }

    /// The Tally master ID and number of the voucher with this REMOTEID, if Tally has it.
    pub async fn find_by_remote_id(
        &self,
        company: &str,
        remote_id: &str,
    ) -> Result<Option<(i64, Option<String>)>> {
        let root = self
            .send(
                &crate::push::find_by_remote_id(company, remote_id),
                Some(company),
            )
            .await?;
        Ok(parse::records(&root, "VOUCHER").first().map(|n| {
            (
                n.text_of("MASTERID")
                    .and_then(|t| t.trim().parse().ok())
                    .unwrap_or(0),
                n.text_of("VOUCHERNUMBER")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            )
        }))
    }

    /// The GUID and master ID of the ledger with exactly this name, if Tally has it.
    pub async fn find_ledger_by_name(&self, company: &str, name: &str) -> Result<Option<(String, i64)>> {
        let root = self
            .send(&crate::push::find_ledger_by_name(company, name), Some(company))
            .await?;
        Ok(parse::records(&root, "LEDGER").first().map(|n| {
            (
                n.text_of("GUID").map(|s| s.trim().to_string()).unwrap_or_default(),
                n.text_of("MASTERID").and_then(|t| t.trim().parse().ok()).unwrap_or(0),
            )
        }))
    }

    /// One HTTP/1.1 exchange. Tally's server is plain HTTP on the office network, so a small
    /// client is enough and keeps TLS libraries (and their global settings) out of this path.
    async fn http(&self, method: &str, content_type: Option<&str>, body: &[u8]) -> Result<Vec<u8>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let addr = (self.host.as_str(), self.port);
        let mut stream = match tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        {
            Err(_) => return Err(TallyError::NotRunning(self.url.clone())),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                return Err(TallyError::NotRunning(self.url.clone()));
            }
            Ok(Err(e)) => return Err(TallyError::Network(e.to_string())),
            Ok(Ok(s)) => s,
        };
        let host_header = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut head = format!(
            "{method} / HTTP/1.1\r\nHost: {host_header}:{}\r\nConnection: close\r\nContent-Length: {}\r\n",
            self.port,
            body.len()
        );
        if let Some(ct) = content_type {
            head.push_str(&format!("Content-Type: {ct}\r\n"));
        }
        head.push_str("\r\n");
        let exchange = async {
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(body).await?;
            stream.flush().await?;
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await?;
            Ok::<_, std::io::Error>(buf)
        };
        let raw = match tokio::time::timeout(self.timeout, exchange).await {
            Err(_) => return Err(TallyError::Timeout),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionReset && body.is_empty() => {
                return Err(TallyError::NotRunning(self.url.clone()));
            }
            Ok(Err(e)) => return Err(TallyError::Network(e.to_string())),
            Ok(Ok(b)) => b,
        };
        parse_http(&raw)
    }
}

/// Split an HTTP/1.1 response into status and body, undoing chunked transfer if used.
fn parse_http(raw: &[u8]) -> Result<Vec<u8>> {
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| TallyError::BadReply("no HTTP header in Tally's reply".into()))?;
    let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
    let body = &raw[end + 4..];
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| TallyError::BadReply("no HTTP status in Tally's reply".into()))?;
    if !(200..300).contains(&status) {
        return Err(TallyError::BadReply(format!(
            "Tally answered with HTTP status {status}"
        )));
    }
    let body = if head
        .lines()
        .any(|l| l.starts_with("transfer-encoding:") && l.contains("chunked"))
    {
        dechunk(body)?
    } else if let Some(len) = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<usize>().ok())
    {
        body[..len.min(body.len())].to_vec()
    } else {
        body.to_vec()
    };
    Ok(body)
}

fn dechunk(mut b: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = b
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| TallyError::BadReply("broken chunked reply".into()))?;
        let size_text = String::from_utf8_lossy(&b[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| TallyError::BadReply("broken chunked reply".into()))?;
        b = &b[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if b.len() < size {
            return Err(TallyError::BadReply("Tally's reply was cut short".into()));
        }
        out.extend_from_slice(&b[..size]);
        b = &b[(size + 2).min(b.len())..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_bodies_plain_and_chunked() {
        let r = parse_http(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello+extra").unwrap();
        assert_eq!(r, b"hello");
        let r = parse_http(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n").unwrap();
        assert_eq!(r, b"hello world");
        assert!(parse_http(b"HTTP/1.1 503 Busy\r\n\r\n").is_err());
    }
}
